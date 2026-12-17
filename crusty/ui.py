"""Precompile ui and executor with LLVM. Check and run native Crusty fixtures."""
from pathlib import Path
import argparse
import subprocess as sp
import tempfile

from verify import env, native, out, rel, rust

package = out / "package"
compiler = package / "bin/crusty"
work = out / "ui"


def build():
    work.mkdir(exist_ok=True)
    if not compiler.exists():
        raise SystemExit("Run bash build.sh to prepare the matching Crusty SDK.")
    # Leave these small metadata files mmap-able. The worker's three decompression
    # cache entries remain dedicated to core, alloc and compiler_builtins.
    for name in ("ui", "executor"):
        metadata = package / rel / f"lib{name}.rmeta"
        archive = work / f"lib{name}.rlib"
        sp.run(rust + native("speed") + [
            f"--crate-name={name}", "--crate-type=rlib", "-Cembed-bitcode=no",
            "--emit", f"metadata={metadata}.new,link={archive}", f"{name}/src/lib.rs",
        ], check=True)
        Path(str(metadata)+".new").replace(metadata)
        print(f"{name} metadata {metadata.stat().st_size} bytes, LLVM archive {archive.stat().st_size} bytes")


def check():
    source = Path("ui/fixtures/counter.rs").read_bytes()
    prop = b"initial={1}"
    assert source.count(prop) == 1
    with tempfile.TemporaryDirectory(dir=work) as tmp:
        cmd = [compiler, package]
        # Check two edits and a bad prop in the same in-memory worker.
        edits = [source, source.replace(prop, b"initial={8}"),
                 source.replace(prop, b'initial={"wrong"}')]
        packets = b"".join(f"{len(s)}\n".encode() + s for s in edits)
        result = sp.run(cmd + ["--worker", "--check"], input=packets,
                        env=dict(env, TONIC_MEMORY_CHECK="1"), cwd=tmp, capture_output=True)
        if (result.returncode != 1 or len(result.stdout.splitlines()) != 2
                or b"E0308" not in result.stderr or b"i32" not in result.stderr):
            raise RuntimeError(result.stderr.decode())
        print("Crusty checked both edits and rejected a string for the i32 prop.")
    run_guest("counter", source, 3)
    run_guest("stream", Path("cases/stream_ui.rs").read_bytes(), 1000)


def run_guest(name, source, expected):
    with tempfile.TemporaryDirectory(dir=work) as tmp:
        exe = Path(tmp) / name
        cmd = [compiler, package]
        sp.run(cmd, input=source, env=env, cwd=tmp, stdout=sp.DEVNULL, check=True)
        host = Path("crusty/host.rs").read_bytes() + b"""
#[unsafe(no_mangle)]
pub extern "C" fn main() -> i32 {
    assert_eq!(guest::demo(), EXPECTED);
    0
}
""".replace(b"EXPECTED", str(expected).encode())
        sp.run(rust + native("speed") + [
            "--extern", f"guest={tmp}/libguest.rlib", "-L", f"dependency={work}",
            "-Aunused", "-o", exe, "-",
        ], input=host, check=True)
        sp.run([exe], check=True)
        print(f"Native {name} passed.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build-only", action="store_true")
    args = parser.parse_args()
    build()
    if not args.build_only:
        check()
