"""Compare installed macOS arm64 artifacts using an existing Tonic dist build."""
import json
from pathlib import Path
import subprocess as sp
from tempfile import TemporaryDirectory

root = Path(__file__).resolve().parents[1]
tonic = root.parent / "tonic/target"
dist = tonic / "dist/build"
compiler = json.loads((tonic / "compiler/compiler.json").read_text())
ts = tonic / "compiler" / compiler["fingerprint"] / "darwin-arm64/guest"
v8, = dist.glob("v8/*/out/libv8-*.rlib")
deps = sorted({p.parent for p in dist.glob("*/*/out/lib*")})
package = root / "target/crusty/package"
with TemporaryDirectory() as tmp:
    exe = Path(tmp) / "v8"
    sp.run(["rustc", "+1.100.0", "--edition=2024", "-O", "-Clto=thin",
            "-Cembed-bitcode=yes", "-Cstrip=symbols", "-Cpanic=abort",
            "--extern", f"v8={v8}", "--extern", f"v8={v8.with_suffix('.rmeta')}",
            *[f"-Ldependency={d}" for d in deps], "-lc++", root / "crusty/v8_size.rs",
            "-o", exe], check=True)
    sp.run([exe], check=True)
    host = exe.stat().st_size
ts_size = ts.stat().st_size
cc = (package / "bin/crusty").stat().st_size
metadata = sum(p.stat().st_size for p in (package / "lib").rglob("*.rmeta"))
for label, size in [("V8 host", host), ("TypeScript guest", ts_size),
                    ("Combined", host + ts_size), ("Crusty", cc),
                    ("Crusty with metadata", cc + metadata)]:
    print(f"{label}: {size} bytes ({size / 2**20:.2f} MiB)")
