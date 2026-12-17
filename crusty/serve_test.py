"""Build trusted prerequisites once, then run an app with no external tools."""
import json
from pathlib import Path
import statistics
import subprocess as sp
import tempfile
from verify import native, out, rust

sources = Path("cases/modules")
toolchain = "+nightly-2026-11-25"


def loader_flags():
    built = sp.check_output(["cargo", toolchain, "build", "--manifest-path", "loader/Cargo.toml",
            "--offline", "--locked", "--release", "--message-format=json"])
    artifacts = [json.loads(row) for row in built.splitlines()]
    lib, = [f for a in artifacts if a.get("target", {}).get("name") == "crusty_loader"
            for f in a.get("filenames", []) if f.endswith(".rlib")]
    deps = sorted({Path(f).parent for a in artifacts for f in a.get("filenames", [])
                   if f.endswith(".rlib")})
    return ["--extern", f"crusty_loader={lib[:-5]}.rmeta", "--extern", f"crusty_loader={lib}",
            *[arg for d in deps for arg in ("-L", f"dependency={d}")]]


def prepare(work):
    # This is equivalent to a platform SDK release. Compile the implementation
    # and metadata from the same crate invocation, before seeing the app.
    metadata = work / "libdispatch.rmeta"
    obj = work / "dispatch.o"
    sp.run(rust + native("speed") + ["--crate-type=rlib", "--emit",
           f"metadata={metadata},obj={obj}", sources / "dispatch.rs"], check=True)
    host = work / "host"
    sp.run(["rustc", toolchain, "--edition", "2024", "-O", "crusty/dispatch_host.rs",
            *loader_flags(),
            "-C", f"link-arg={obj}", "-o", host], check=True)
    return metadata, host


def exercise(exe, metadata, host, cwd):
    # The caller owns suffix selection and generated files. Never put app
    # sources on disk or give the service paths to them.
    files = {name: (sources / name).read_text() for name in
             ("app.rs", "label.rs", "label/types.rs")}
    counter = Path("ui/fixtures/counter.rs").read_text()
    files["unused.rs"] = 'compile_error!("unexpected module");'
    env = {"PATH": "/no-tools"}
    with sp.Popen([exe, "serve", "--extern", f"dispatch={metadata}"], cwd=cwd,
                  env=env, stdin=sp.PIPE, stdout=sp.PIPE) as service:
        def request(op="check", invalidate=(), ok=True, reset=False):
            msg = {"op": op, "invalidate": invalidate, "reset": reset}
            reads = []
            while True:
                service.stdin.write(json.dumps(msg).encode() + b"\n")
                service.stdin.flush()
                reply = json.loads(service.stdout.readline())
                if "read" not in reply:
                    break
                name = reply["read"]
                assert name not in reads and name != "unused.rs", name
                reads.append(name)
                msg = files.get(name)
            assert reply["ok"] == ok and "error" not in reply, reply
            size = reply["object_bytes"]
            assert bool(size) == (op == "build" and ok)
            artifact = service.stdout.read(size)
            assert len(artifact) == size
            return reply, reads, artifact

        first, reads, _ = request()
        assert set(reads) == {"app.rs", "label.rs", "label/mod.rs",
                              "label/types.rs", "label/types/mod.rs"}, reads
        assert not request()[1]
        key = "label/types.rs"
        original = files[key]
        warm, repaired = [], []
        for i in range(10):
            files[key] = original.replace("7", str(i))
            r, reads, _ = request(invalidate=[key])
            assert reads == [key]
            warm.append(r["elapsed_us"])
            files[key] = original.replace("7", "false")
            error, reads, _ = request(invalidate=[key], ok=False)
            assert reads == [key] and error["diagnostics"][0]["code"]["code"] == "E0308"
            files[key] = original
            r, reads, _ = request(invalidate=[key])
            assert reads == [key]
            repaired.append(r["elapsed_us"])
        files[key] = "pub fn bad( {"
        request("build", [key], ok=False)
        del files[key]
        request(invalidate=[key], ok=False)
        files[key] = original
        request(invalidate=[key])
        files["label/types/mod.rs"] = original
        request(invalidate=["label/types/mod.rs"], ok=False)
        del files["label/types/mod.rs"]
        request(reset=True)
        built, reads, obj = request("build")
        assert not reads
        assert not request()[1]
        files["app.rs"] = counter
        checked, _, _ = request(reset=True)
        emitted, reads, counter_obj = request("build")
        assert not reads and counter_obj.startswith(bytes.fromhex("cffaedfe"))
        files["app.rs"] = counter.replace("initial={1}", "initial={42}")
        edited, _, new_obj = request("build", ["app.rs"])
        assert new_obj != counter_obj and edited["native_cache"]["hits"] > 0
        assert edited["native_cache"]["misses"] > 0
        files["app.rs"] = counter.replace("initial={1}", 'initial={"bad"}')
        request("build", ["app.rs"], ok=False)
        files["app.rs"] = counter
        restored, _, restored_obj = request("build", ["app.rs"])
        assert restored_obj == counter_obj and restored["native_cache"]["hits"] > 0
        print(f"JSX counter check {checked['elapsed_us']} us, object {len(counter_obj)} bytes "
              f"in {emitted['elapsed_us']} us (compile only).")
        service.stdin.close()
        assert service.wait(timeout=5) == 0
    assert not list(cwd.iterdir()), list(cwd.iterdir())
    for _ in range(2):
        result = sp.run([host], input=obj, env=env, cwd=cwd,
                        check=True, capture_output=True, timeout=5)
        assert result.stdout == b"42\n"
    print(f"First check {first['elapsed_us']} us, median warm edit {statistics.median(warm)} us, "
          f"median repair {statistics.median(repaired)} us, build {built['elapsed_us']} us, "
          f"{len(obj)} bytes. Two fresh precompiled hosts returned 42.")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        metadata, host = prepare(work)
        cwd = work / "empty"
        cwd.mkdir()
        exercise(out / "package/bin/crusty", metadata, host, cwd)
