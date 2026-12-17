"""Host-side VFS example, cross-process snapshot tests and edit benchmark."""
import hashlib
import json
import os
from pathlib import Path
import statistics
import subprocess as sp
import tempfile
import time

import cache_test
from verify import app, out

CACHE = ".crusty/compiler.cache"
APP = ".crusty/app.native"
PLATFORM = bytes([1]) * 32


def source_id(files):
    return hashlib.sha256(json.dumps(files, sort_keys=True).encode()).digest()


class Session:
    """Only this host knows where the output store lives."""
    def __init__(self, cwd, files, store, platform=PLATFORM, libs=()):
        self.files = files
        self.store = store
        self.accept = True
        cmd = [out / "package/bin/crusty", "serve", "--platform-id", platform.hex(), *libs]
        self.child = sp.Popen(cmd, cwd=cwd, stdin=sp.PIPE, stdout=sp.PIPE,
                              env={"PATH": "/no-tools"})

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.child.stdin.close()
        if exc[0]:
            self.child.kill()
        _, status, usage = os.wait4(self.child.pid, 0)
        self.child.returncode = os.waitstatus_to_exitcode(status)
        self.child.stdout.close()
        self.rss = usage.ru_maxrss / 2**20  # macOS bytes
        if not exc[0]:
            assert not self.child.returncode

    def request(self, op="check", persist=False, invalidate=(), ok=True):
        reply = {"op": op, "persist": persist, "invalidate": invalidate}
        if persist and op == "build":
            reply["source_id"] = source_id(self.files).hex()
        binary = b""
        while True:
            self.child.stdin.write(json.dumps(reply).encode() + b"\n")
            if binary:
                self.child.stdin.write(binary)
                binary = b""
            self.child.stdin.flush()
            msg = json.loads(self.child.stdout.readline())
            if "read" in msg:
                name = msg["read"]
                if msg.get("binary"):
                    assert name == CACHE
                    path = self.store / name
                    if path.exists():
                        binary = path.read_bytes()
                        reply = {"bytes": len(binary)}
                    else:
                        reply = None
                else:
                    reply = self.files.get(name)
            elif "write" in msg:
                name = msg["write"]
                assert persist and name == (CACHE if op == "check" else APP)
                data = self.child.stdout.read(msg["bytes"])
                assert len(data) == msg["bytes"]
                if self.accept:
                    path = self.store / name
                    temp = path.with_suffix(".tmp")
                    temp.write_bytes(data)
                    temp.replace(path)
                reply = self.accept
            else:
                assert msg["ok"] == ok and msg["object_bytes"] == 0, msg
                if persist and ok:
                    assert msg["written_bytes"] == (self.store / (CACHE if op == "check" else APP)).stat().st_size
                return msg


def verify(cwd, store):
    cache_test.prepare(store)
    files = {name: (cache_test.sources / name).read_text()
             for name in ("app.rs", "label.rs", "label/types.rs")}
    sdk = store / "1"
    libs = ["--extern", f"dispatch={sdk}/libdispatch.rmeta"]
    with Session(cwd, files, store, libs=libs) as cc:
        r = cc.request(persist=True)
        assert r["snapshot"] == "missing" and not r["graph_loaded"]
        cc.request("build", persist=True)
    cache = (store / CACHE).read_bytes()
    native = (store / APP).read_bytes()
    # New process, no compiler or source. The loader must take the hit path.
    result = sp.run([sdk / "host"], input=source_id(files) + cache_test.frame(native),
                    env=cache_test.env, cwd=cwd, check=True, capture_output=True, timeout=5)
    assert result.stdout == f"result 42 {len(native)}\n".encode()
    path = "label/types.rs"
    valid = files[path]
    files[path] = 'pub const SCALE: u32 = "wrong";'
    with Session(cwd, files, store, libs=libs) as cc:
        r = cc.request(persist=True, ok=False)
        assert r["snapshot"] == "restored" and r["graph_loaded"]
        assert r["diagnostics"][0]["code"]["code"] == "E0308"
        cc.request("build", persist=True, ok=False)
        files[path] = valid.replace("7", "8")
        cc.accept = False
        r = cc.request(persist=True, invalidate=[path], ok=False)
        assert r["graph_loaded"] and r["written_bytes"] == 0
        cc.request("build", persist=True, ok=False)
    assert (store / CACHE).read_bytes() == cache and (store / APP).read_bytes() == native
    with Session(cwd, files, store, bytes([2])*32, libs) as cc:
        r = cc.request()
        assert r["snapshot"] == "discarded" and not r["graph_loaded"]
    for bad in (cache[:-1], cache[:50] + bytes([cache[50] ^ 1]) + cache[51:]):
        (store / CACHE).write_bytes(bad)
        with Session(cwd, files, store, libs=libs) as cc:
            r = cc.request(persist=True)
            assert r["snapshot"] == "discarded" and not r["graph_loaded"]
    print("VFS native launch, dependency edit, type errors, refused writes, stale SDK and damaged snapshots passed.")


def bench(label, cwd, store, edit, rounds=9):
    files = {"app.rs": edit(0)}
    def launch(kind):
        return Session(cwd, files, store / kind)
    for name in ["cold", "saved", "live", "save"]:
        (store / name / ".crusty").mkdir(parents=True)
    with launch("saved") as seed:
        seed.request(persist=True)
        seed.request("build", persist=True)
    rows = {"cold": [], "saved": [], "live": [], "save": []}
    rss = {"cold": [], "saved": []}
    with launch("live") as live, launch("save") as writer:
        live.request()
        writer.request()
        for i in range(1, rounds+1):
            files["app.rs"] = edit(i)
            for mode in (["saved","cold"] if i%2 else ["cold","saved"]):
                start = time.perf_counter_ns()
                with launch(mode) as cc:
                    result = cc.request()
                    rows[mode].append((time.perf_counter_ns()-start)/1e6)
                    assert result["graph_loaded"] == (mode=="saved"), result
                rss[mode].append(cc.rss)
            start = time.perf_counter_ns()
            assert live.request(invalidate=["app.rs"])["graph_loaded"]
            rows["live"].append((time.perf_counter_ns()-start)/1e6)
            start = time.perf_counter_ns()
            assert writer.request(persist=True, invalidate=["app.rs"])["graph_loaded"]
            rows["save"].append((time.perf_counter_ns()-start)/1e6)
    sizes = [(store/"saved"/p).stat().st_size for p in (APP,CACHE)]
    print(label, "native/cache bytes", sizes, "median wall ms",
          {k: round(statistics.median(v),2) for k,v in rows.items()},
          "peak RSS MiB", {k: round(statistics.median(v),1) for k,v in rss.items()},
          "live", round(live.rss,1), "save", round(writer.rss,1))


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        cwd = root / "empty"
        cwd.mkdir()
        (root / ".crusty").mkdir()
        verify(cwd, root)
        counter = Path("ui/fixtures/counter.rs").read_text()
        bench("counter", cwd, root/"counter", lambda i: counter.replace("initial={1}", f"initial={{{i+1}}}"))
        planes = app().decode()
        bench("planes", cwd, root/"planes", lambda i: planes.replace("36.1984", f"36.1984{i}"))
        assert not list(cwd.iterdir())
