"""Assemble the standalone compiler archive, relocate it and exercise the CLI."""
import hashlib
from pathlib import Path
import subprocess as sp
import tarfile
import tempfile

from concurrent_test import check_concurrent
from multi_project_test import check_projects
from project_test import check_project
from script_test import check_scripts
from verify import native, out, rel, rust, triple

package = out / "package"
artifacts = [Path("bin/crusty")] + [
    rel / f"lib{name}.rmeta"
    for name in ("core", "alloc", "compiler_builtins", "ui", "executor", "web", "script")
]


artifacts += sorted(p.relative_to(package) for p in (package / "web").rglob("*") if p.is_file())


def smoke(tmp):
    exe = tmp / "crusty/bin/crusty"

    def run(*args, data=b"", error=None):
        cmd = [exe, *args]
        result = sp.run(cmd, input=data, cwd=tmp, env={"PATH": "/nonexistent"},
                        capture_output=True)
        if error is None:
            assert result.returncode == 0, (cmd, result.stderr[:1200])
        else:
            assert result.returncode in (1, 2) and error in result.stderr, result.stderr[:1200]
        return result.stdout

    print(run("--version").decode().strip())
    assert b"check" in run("--help")
    starter = tmp / "starter"
    sp.run([exe, "new", starter], check=True)
    run("check", starter)
    check_project(exe)
    check_scripts(exe)
    check_projects(exe)
    check_concurrent(exe)
    check_concurrent(exe, cached=True)
    for file in ["ui/fixtures/counter.rs", "cases/stream_ui.rs"]:
        run("check", Path(file).resolve())
    app = tmp / "project"
    (app / "widgets").mkdir(parents=True)
    (app / "app.rs").write_text("mod widgets; pub fn demo()->i32 { widgets::demo() }")
    (app / "widgets/mod.rs").write_text("mod counter; pub use counter::demo;")
    (app / "widgets/counter.rs").write_text('compile_error!("unselected fallback");')
    counter = Path("ui/fixtures/counter.rs").read_text().replace("extern crate ui;", "")
    selected = app / "widgets/counter.macos.rs"
    selected.write_text(counter)
    run("check", app)
    archive = tmp / "libexample.rlib"
    run("build", app, "-o", archive)
    assert archive.read_bytes().startswith(b"!<arch>\n")
    assert not (tmp / "libguest.rlib").exists()
    selected.write_text(counter.replace("initial={1}", 'initial={"bad"}'))
    run("check", app, error=b"E0308")
    run("build", app, "-o", archive, error=b"E0308")
    run("check", "-", data=b"pub unsafe fn bad() {}", error=b"unsafe")
    run("check", "-", data=b"extern crate std;", error=b"E0463")
    run("check", "-", data=b"pub fn bad()->u8 {false}", error=b"app.rs>:1:")
    run("check", "--worker", data=b"oops\n", error=b"byte count")
    edits = [f"pub fn version()->u32{{{n}}}".encode() for n in range(4)]
    frames = b"".join(f"{len(e)}\n".encode() + e for e in edits)
    replies = run("check", "--worker", data=frames).splitlines()
    assert len(replies) == len(edits) and all(r.split()[1] == b"0" for r in replies)
    print("Relocated check, project build, diagnostics and warm checks passed.")
    # Only the trusted host link uses rustc. Run the emitted archive as a component.
    host = Path("crusty/host.rs").read_bytes() + b"""
#[unsafe(no_mangle)]
pub extern "C" fn main() -> i32 { assert_eq!(guest::demo(), 3); 0 }
"""
    sp.run(rust + native("speed") + [
        "--extern", f"guest={archive}", "-L", f"dependency={out / 'ui'}",
        "-Aunused", "-o", tmp / "host", "-",
    ], input=host, check=True)
    sp.run([tmp / "host"], check=True)
    print("Native project returned 3 after two clicks.")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir=out) as temp:
        tmp = Path(temp)
        name = f"crusty-{triple}.tar.gz"
        with tarfile.open(tmp / name, "w:gz", compresslevel=6) as tar:
            for path in artifacts:
                tar.add(package / path, arcname=f"crusty/{path}")
        with tarfile.open(tmp / name) as tar:
            tar.extractall(tmp, filter="data")
        smoke(tmp)
        dest = out / name
        (tmp / name).replace(dest)
        digest = hashlib.sha256(dest.read_bytes()).hexdigest()
        (out / (name + ".sha256")).write_text(f"{digest}  {name}\n")
        total = sum((package / path).stat().st_size for path in artifacts)
        print(f"{dest}: {dest.stat().st_size/2**20:.2f} MiB packed, {total/2**20:.2f} MiB installed")
