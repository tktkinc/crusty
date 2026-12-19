"""Build the standalone preview runtime once, with the same SDK as Crusty."""
import hashlib
import shutil
import tempfile
from pathlib import Path
from verify import native, out, rel, rust, sp
from counter_link import runtime

package = out / "package"
sdk = package / rel


def install(source, dest):
    dest.parent.mkdir(parents=True, exist_ok=True)
    tmp = dest.with_suffix(dest.suffix + ".new")
    shutil.copy2(source, tmp)
    tmp.replace(dest)


def build():
    with tempfile.TemporaryDirectory(dir=out) as folder:
        work = Path(folder)
        sp.run(rust + native("speed") + ["--crate-name=script", "-Cembed-bitcode=no", "--crate-type=rlib",
               "--emit", "metadata,link", "--out-dir", work, "crusty/script.rs"], check=True)
        meta = work / "libweb.rmeta"
        sp.run(rust + native("speed") + ["--crate-name=web", "-Cembed-bitcode=no", "--crate-type=rlib",
               "--extern", f"ui={sdk}/libui.rmeta", "--extern", f"ui={out}/ui/libui.rlib",
               "--emit", f"metadata={meta},link={work}/libweb.rlib", "web/lib.rs"], check=True)
        _, host, bridge = runtime(work, web=True)
        install(work / "libscript.rmeta", sdk / "libscript.rmeta")
        install(meta, sdk / meta.name)
        install(host, package / "web/host")
        install(bridge, package / "web/libloader.dylib")
        digest = hashlib.sha256()
        for p in [package/"bin/crusty", *sorted(sdk.glob("*.rmeta")), host, bridge]:
            digest.update(p.read_bytes())
        (work/"platform").write_text(digest.hexdigest())
        install(work/"platform", package/"web/platform")
    for f in Path("web").rglob("*"):
        if f.is_file() and (f.suffix in (".py",".js",".html",".css") or f == Path("web/starter/app.rs")):
            install(f,package/f)


if __name__ == "__main__":
    build()
