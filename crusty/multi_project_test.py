"""One host multiplexes separate VFS views on one serial compiler connection."""
import hashlib
import json
from pathlib import Path
import statistics
import subprocess
import tempfile

CACHE = ".crusty/compiler.cache"
APP = ".crusty/app.native"


def check_projects(exe):
    files = {
        name: {
            "app.rs": "mod label; #[inline(never)] pub extern \"C\" fn answer() -> u32 { label::VALUE } "
                      "#[inline(never)] pub extern \"C\" fn common(x: u32) -> u32 { x.wrapping_mul(17) }",
            "label.rs": f"pub const VALUE: u32 = {n};",
        }
        for name, n in [("a", 41), ("b", 42), (None, 43)]
    }
    store = {}
    reads = []

    def request(name, op="check", ok=True, **extra):
        reads.clear()
        reply = dict(op=op, **extra)
        if name is not None:
            reply["project"] = name
        binary = b""
        while True:
            child.stdin.write(json.dumps(reply).encode() + b"\n" + binary)
            child.stdin.flush()
            binary = b""
            msg = json.loads(child.stdout.readline())
            assert msg.get("project") == name and ("project" in msg) == (name is not None), msg
            if "read" in msg:
                path = msg["read"]
                reads.append(path)
                if msg.get("binary"):
                    assert path == CACHE
                    binary = store.get((name, path), b"")
                    reply = {"bytes": len(binary)} if binary else None
                else:
                    reply = files[name].get(path)
            elif "write" in msg:
                path = msg["write"]
                assert path == (CACHE if op == "check" else APP)
                data = child.stdout.read(msg["bytes"])
                assert len(data) == msg["bytes"]
                store[name, path] = data
                reply = True
            else:
                assert msg["ok"] == ok, msg
                msg["object"] = child.stdout.read(msg["object_bytes"])
                assert len(msg["object"]) == msg["object_bytes"]
                return msg

    with tempfile.TemporaryDirectory() as cwd, subprocess.Popen(
        [exe, "serve", "--platform-id", "01" * 32], cwd=cwd,
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, env={"PATH": "/no-tools"}
    ) as child:
        for n, name in enumerate(files):
            msg = request(name, persist=True)
            assert msg["snapshot"] == "missing" and not msg["graph_loaded"]
            assert CACHE in reads and "app.rs" in reads and "label.rs" in reads
            if name is not None:
                assert msg["source_pool"]["texts"] == n + 2
                assert msg["source_pool"]["reused"] == n
        first = request("a", "build")
        second = request("b", "build")
        assert first["object"] and second["object"] and first["object"] != second["object"]
        assert first["native_cache"]["misses"] and second["native_cache"]["hits"]
        assert not reads
        files["b"]["label.rs"] = "pub const VALUE: u32 = false;"
        bad = request("b", invalidate=["label.rs"], ok=False)
        assert reads == ["label.rs"] and "E0308" in json.dumps(bad["diagnostics"])
        assert request("a")["graph_loaded"] and not reads
        assert request(None)["graph_loaded"] and not reads
        assert request("a", "build")["object"] == first["object"]
        files["b"]["label.rs"] = "pub const VALUE: u32 = 42;"
        assert request("b", reset=True)["graph_loaded"] and "app.rs" in reads
        source = hashlib.sha256(json.dumps(files["b"]).encode()).hexdigest()
        assert not request("b", "build", persist=True, source_id=source)["object"]
        assert store["b", APP][80:] == second["object"]
        assert request("a", "close", ok=False, reset=True)["error"]
        assert request("a")["graph_loaded"] and not reads
        for _ in range(2):
            assert request("a", "close")["source_pool"]["texts"] == 3
        assert request("b")["graph_loaded"] and not reads
        restored = request("a")
        assert "app.rs" in reads and restored["snapshot"] == "restored" and restored["graph_loaded"]
        request("b", "close")
        store["b", CACHE] = store["a", CACHE]
        wrong = request("b")
        assert wrong["snapshot"] == "discarded" and not wrong["graph_loaded"]
        times = []
        for name in ["a", "b"] * 10:
            msg = request(name)
            assert msg["graph_loaded"] and not reads
            times.append(msg["elapsed_us"])
        request(None, "close")
        request("a", "close")
        pool = request("b", "close")["source_pool"]
        assert pool["bytes"] == pool["texts"] == 0
        child.stdin.close()
        assert child.wait(timeout=10) == 0
        print(f"One compiler, three VFS views. Alternating warm check median "
              f"{statistics.median(times)/1000:.2f} ms. Second build {second['native_cache']}")


if __name__ == "__main__":
    check_projects(Path("target/crusty/package/bin/crusty").resolve())
