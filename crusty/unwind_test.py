"""Recover guest and callback panics through a precompiled LLVM library."""
import os
import shutil
from pathlib import Path
import subprocess as sp
import build_cache_bench as bench
from serve_test import loader_flags, toolchain
from verify import out, stock

root = out / "unwind-test"
src = Path("cases/unwind")
rustc = ["rustc", toolchain, "--edition=2024", "-O", "-Cpanic=unwind"]


def imports(obj):
    # Generate explicit host references to the pinned core's mangled names.
    # This is build-time setup for the fixed test program only.
    symbols = sp.check_output(["nm", "-u", obj], text=True).split()
    decls, arms = [], []
    for i, symbol in enumerate(symbols):
        name = symbol.removeprefix("_")
        if name in ("rust_eh_personality", "_Unwind_Resume"):
            continue  # supplied directly by the loader
        if "platform" in name and "invoke" in name:
            target = "platform::invoke"
        else:
            assert "4core9panicking" in name, name
            target = f"import_{i}"
            decls.append(f'#[link_name="{name}"] fn {target}();')
        arms.append(f'"{name}" => Some({target} as *const ()),')
    path = root / "imports.rs"
    path.write_text('unsafe extern "C" {\n' + "\n".join(decls) +
                    '\n}\nfn resolve(name: &str) -> Option<*const ()> { match name {\n' +
                    "\n".join(arms) + '\n_ => None }}\n')
    return path


def run():
    # Use the packaged compiler with the same stock core as the std test host.
    bench.EXE = root / "bin/crusty"
    bench.EXE.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(out / "package/bin/crusty", bench.EXE)
    shutil.copytree(stock / "lib", root / "lib", dirs_exist_ok=True)
    sp.run([*rustc, "--crate-type=rlib", "--emit=metadata,link", "--out-dir", root,
            src / "platform.rs"], check=True)
    libs = ["--extern", f"platform={root}/libplatform.rmeta"]
    source = (src / "app.rs").read_text()
    obj = root / "guest.o"
    with bench.Worker(root, {}, libs) as worker:
        _, data = worker.build(source)
        obj.write_bytes(data)
    with bench.Worker(root, bench.units(16), libs) as worker:
        first, _ = worker.build(source.replace("Guard(count, 3)", "Guard(count, 4)"))
        assert first["cgu_count"] > 1, first
        result, data = worker.build(source)
        assert 0 < result["cgu_reused"] < result["cgu_count"], result
        bundle = root / "edited.bundle"
        bundle.write_bytes(data)
    host = root / "host"
    sp.run([*rustc, src / "host.rs", "--extern", f"platform={root}/libplatform.rlib",
            *loader_flags(), "-o", host],
           env=dict(os.environ, PROBE_IMPORTS=str(imports(obj))), check=True)
    sp.run([host, obj, bundle], check=True)


if __name__ == "__main__":
    run()
