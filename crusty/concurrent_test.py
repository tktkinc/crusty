"""Two projects can both be awaiting VFS replies and finish in either order."""
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile

CACHE = ".crusty/compiler.cache"
BUILD = ".crusty/build.cache"
APP = ".crusty/app.native"


def check_concurrent(exe, cached=False):
    files = {name: '#[inline(never)] pub extern "C" fn value() -> u32 { ' + str(n) + ' }'
             for n, name in enumerate(["alpha", "beta"], 10)}
    store = {}

    def send(name, binary=b"", **msg):
        child.stdin.write(json.dumps(dict(project=name, **msg)).encode() + b"\n" + binary)
        child.stdin.flush()

    def receive():
        return json.loads(child.stdout.readline())

    def handle(msg):
        name = msg["project"]
        assert name in files, msg
        if "read" in msg:
            if msg.get("binary"):
                assert msg["read"] in (CACHE, BUILD)
                data = store.get((name, msg["read"]))
                if data is None:
                    send(name, reply=None)
                else:
                    send(name, data, reply={"bytes": len(data)})
            else:
                assert msg["read"] == "app.rs"
                send(name, reply=files[name])
        elif "write" in msg:
            path = msg["write"]
            assert path in (APP, CACHE, BUILD)
            data = child.stdout.read(msg["bytes"])
            assert len(data) == msg["bytes"]
            store[name, path] = data
            send(name, reply=True)
        else:
            msg["object"] = child.stdout.read(msg["object_bytes"])
            assert len(msg["object"]) == msg["object_bytes"]
            return msg

    def finish(count=2):
        done = {}
        while len(done) < count:
            msg = handle(receive())
            if msg:
                assert msg["project"] not in done
                done[msg["project"]] = msg
        return done

    def pair(op, reverse=False, **options):
        for name in list(files)[::-1 if reverse else 1]:
            args = options.copy()
            if op == "build" and args.get("persist"):
                args["source_id"] = hashlib.sha256(files[name].encode()).hexdigest()
            send(name, op=op, **args)
        results = finish()
        assert all(m["ok"] for m in results.values()), results
        return results

    with tempfile.TemporaryDirectory() as cwd, subprocess.Popen(
        [exe, "serve", "--jobs", "2", "--platform-id", "ab" * 32,
         *(["--build-cache", "16"] if cached else [])], cwd=cwd,
        stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        env={"PATH": "/no-tools", "TMIR_THREADS": "8"},
    ) as child:
        for name in files:
            send(name, op="check", persist=True)
        pending = [receive(), receive()]
        assert {m["project"] for m in pending} == set(files)
        assert all(m["read"] == CACHE for m in pending)
        for name in ("third", "alpha"):
            send(name, op="build")
            busy = receive()
            assert busy["busy"] and busy["project"] == name and not busy["ok"]
        # Hold one VFS callback back until the other project finishes writing.
        for msg in reversed(pending):
            handle(msg)
            result = finish(1)[msg["project"]]
            assert result["ok"] and result["snapshot"] == "missing"
        assert store["alpha", CACHE] != store["beta", CACHE]
        pair("close")
        restored = pair("check", reverse=True)
        assert all(m["graph_loaded"] and m["snapshot"] == "restored" for m in restored.values())
        initial = pair("build")
        assert initial["alpha"]["object"] != initial["beta"]["object"]
        pair("build", reverse=True, persist=True)
        for name in files:
            assert store[name, APP][80:] == initial[name]["object"]
        if cached:
            assert store["alpha", BUILD] != store["beta", BUILD]
            pair("close")
            for name, msg in pair("build", reverse=True).items():
                assert msg["snapshot"] == "restored" and msg["graph_loaded"]
                assert msg["object"] == initial[name]["object"]
        for i in range(12):
            bad, good = list(files)[::1 if i % 2 else -1]
            original = files[bad]
            files[bad] = 'pub const BAD: u32 = "' + bad + '";'
            send(bad, op="check", invalidate=["app.rs"])
            send(good, op="build")
            mixed = finish()
            assert not mixed[bad]["ok"] and "E0308" in json.dumps(mixed[bad]["diagnostics"])
            assert mixed[good]["ok"] and mixed[good]["object"] == initial[good]["object"]
            files[bad] = original
            repaired = pair("check", invalidate=["app.rs"])
            assert all(m["graph_loaded"] for m in repaired.values())
            builds = pair("build", reverse=i % 2)
            for name, msg in builds.items():
                assert msg["object"] == initial[name]["object"]
                if cached:
                    assert msg["cgu_reused"] == msg["cgu_count"]
                else:
                    assert msg["native_cache"]["hits"] == 1
        child.stdin.close()
        assert child.wait(timeout=10) == 0
        assert not list(Path(cwd).iterdir())
        print("Concurrent builds, independent VFS checkpoints, diagnostics and backpressure passed.")


if __name__ == "__main__":
    check_concurrent(Path("target/crusty/package/bin/crusty").resolve())
