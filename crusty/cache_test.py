"""Use identical hosts and app sources across incompatible SDK builds."""
from hashlib import sha256
import json
from pathlib import Path
import shutil
import struct
import subprocess as sp
import tempfile

from serve_test import loader_flags, sources, toolchain
from verify import native, out, rust

env = {"PATH": "/no-tools"}


def prepare(work):
    for version in [1, 2]:
        sdk = work / str(version)
        sdk.mkdir()
        flags = ["--cfg", "platform_v2"] if version == 2 else []
        sp.run(rust + native("speed") + flags + ["--crate-type=rlib", "--emit",
               f"metadata={sdk}/libdispatch.rmeta,obj={sdk}/dispatch.o",
               sources / "dispatch.rs"], check=True)
        lib = sdk / "libdispatch.dylib"
        sp.run(["clang", "-dynamiclib", sdk / "dispatch.o", "-install_name",
                "@loader_path/libdispatch.dylib", "-o", lib], check=True)
    sp.run(["rustc", toolchain, "--edition", "2024", "-O", "crusty/cache_host.rs",
            *loader_flags(), "-C", f"link-arg={work}/1/libdispatch.dylib",
            "-o", work / "1/host"], check=True)
    shutil.copy2(work / "1/host", work / "2/host")


def build(sdk, files, cwd):
    # Open a new session with metadata paired with the mapped SDK.
    cmd = [out / "package/bin/crusty", "serve", "--extern", f"dispatch={sdk}/libdispatch.rmeta"]
    with sp.Popen(cmd, stdin=sp.PIPE, stdout=sp.PIPE, cwd=cwd, env=env) as cc:
        request = {"op": "build"}
        while True:
            cc.stdin.write(json.dumps(request).encode() + b"\n")
            cc.stdin.flush()
            response = json.loads(cc.stdout.readline())
            if "read" not in response:
                break
            request = files.get(response["read"])
        obj = cc.stdout.read(response["object_bytes"])
        cc.stdin.close()
        assert cc.wait(timeout=5) == 0
        if not response["ok"]:
            assert response["diagnostics"]
            return b""
        return obj


def frame(data):
    return struct.pack("<I", len(data)) + data


def run(work):
    prepare(work)
    cwd = work / "empty"
    cwd.mkdir()
    files = {name: (sources / name).read_text() for name in ("app.rs", "label.rs", "label/types.rs")}
    built = []

    def launch(version, cached, expect, fail=False):
        sdk = work / str(version)
        source_id = sha256(json.dumps(files, sort_keys=True).encode()).digest()
        with sp.Popen([sdk / "host"], cwd=cwd, env=env, stdin=sp.PIPE,
                      stdout=sp.PIPE, stderr=sp.PIPE) as host:
            host.stdin.write(source_id + frame(cached))
            host.stdin.flush()
            first = host.stdout.readline()
            assert first.startswith(b"build ") == expect, first
            if expect:
                assert first == f"build {version}\n".encode()
                obj = build(sdk, files, cwd)
                assert bool(obj) != fail
                built.append(obj)
                host.stdin.write(frame(obj))
                host.stdin.flush()
                first = host.stdout.readline()
            if fail:
                assert not first and host.wait(timeout=5) != 0
                assert b"app compilation failed" in host.stderr.read()
                return
            status, result, size = first.split()
            assert status == b"result" and result == b"42"
            cache = host.stdout.read(int(size)) if expect else cached
            assert len(cache) == int(size)
            assert host.wait(timeout=5) == 0 and not host.stdout.read()
            return cache

    old = launch(1, b"", True)
    launch(1, old, False)
    new = launch(2, old, True)
    assert built[0] != built[1]
    launch(2, new, False)
    files["app.rs"] += "\n// source edit\n"
    edited = launch(2, new, True)
    launch(2, edited, False)
    files["label/types.rs"] = 'pub const SCALE: u32 = "bad";'
    launch(2, edited, True, fail=True)
    assert not list(cwd.iterdir())
    print("Two SDK dylibs, one host binary. Rebuilt on ABI and source changes, "
          "reused all three matching caches, rejected broken source without fallback.")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        run(Path(tmp))
