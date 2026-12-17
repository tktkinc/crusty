"""Independent replay oracle. Only the test harness uses an archive and system linker."""
from pathlib import Path
import subprocess as sp
import tempfile

from build_cache_bench import Worker, units, split_model
from verify import app, build, host, native, replay, rust


def verify(root, source, libs, oracle):
    with Worker(root, units(16), libs) as cc:
        cc.build(source.replace("36.1984", "36.1985"))
        info, bundle = cc.build(source)
    assert info["cgu_reused"] and bundle.startswith(b"CRCGU001")
    rest = bundle[8:]
    objects = []
    while rest:
        n = int.from_bytes(rest[:8], "little")
        path = root / f"unit{len(objects)}.o"
        path.write_bytes(rest[8:8+n])
        rest = rest[8+n:]
        objects.append(path)
    # Supply matching Rust metadata for the typed replay host. Remove every
    # LLVM object from the guest archive before inserting the Crusty units.
    lib = root / "libguest.rlib"
    sp.run(rust + native("speed") + libs + ["--crate-name=guest", "--crate-type=rlib",
           "-o", lib, "-"], input=b"#![no_std]\n" + source.encode(), check=True)
    names = sp.check_output(["ar", "-t", lib], text=True).splitlines()
    sp.run(["ar", "-d", lib, *[n for n in names if n.endswith(".o")]], check=True)
    sp.run(["ar", "-rs", lib, *objects], check=True)
    exe = root / "host"
    sp.run(rust + native("speed") + ["--extern", f"planes={lib}", "-L", f"dependency={root}",
           "-Aunused", "-o", exe, "-"], input=host(), check=True)
    actual, ms = replay(exe)
    assert actual == oracle
    print("Prebuilt widgets" if libs else "Full app", "matched LLVM replay,", round(ms, 2), "ms")


if __name__ == "__main__":
    oracle, _ = replay(build("stock", "llvm", False))
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        verify(root, app().decode(), [], oracle)
        verify(root, *split_model(root), oracle)
