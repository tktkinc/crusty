#!/usr/bin/env bash
set -euo pipefail

upstream=$(cd "$(dirname "$0")/.." && pwd)
toolchain=nightly-2026-11-25
target=aarch64-linux-android
host=$(rustc +"$toolchain" -vV | sed -n 's/^host: //p')
commit=$(rustc +"$toolchain" -vV | sed -n 's/^commit-hash: //p')
compiler_host="$target"
if [[ ${1:-} == --host ]]; then
    compiler_host="$host"
    shift
fi
if [[ $# != 2 || "$commit" != 739adecd444342128b4ef32cbbd8352856cb1651 ]]; then
    echo "usage: $0 [--host] ANDROID_NDK OUTPUT (requires $toolchain)" >&2
    exit 2
fi
ndk=$(cd "$1" && pwd)
mkdir -p "$2"
output=$(cd "$2" && pwd)
case "$host" in
    aarch64-apple-darwin|x86_64-apple-darwin) ndk_host=darwin-x86_64 ;;
    x86_64-unknown-linux-gnu) ndk_host=linux-x86_64 ;;
    *) echo "unsupported Android NDK host $host" >&2; exit 2 ;;
esac
llvm="$ndk/toolchains/llvm/prebuilt/$ndk_host/bin"
clang="$llvm/aarch64-linux-android28-clang"
sysroot=$(rustc +"$toolchain" --print sysroot)
src="$sysroot/lib/rustlib/rustc-src/rust"
libs=$(rustc +"$toolchain" --target "$target" --print target-libdir)
[[ -x "$clang" && -d "$src/compiler" && -d "$libs" ]] || {
    echo "missing NDK, rustc-dev, or Android Rust target" >&2
    exit 2
}
export CC_aarch64_linux_android="$clang"
export AR_aarch64_linux_android="$llvm/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$clang"
export CARGO_PROFILE_RELEASE_LTO=off
rustflags="-Awarnings -Zlocation-detail=none -Zfmt-debug=shallow"
if [[ "$compiler_host" == "$target" ]]; then
    rustflags+=" -Clink-arg=-Wl,-z,max-page-size=16384"
fi
export RUSTFLAGS="$rustflags"
export RUSTC_BOOTSTRAP=1 CFG_RELEASE_CHANNEL=nightly CFG_RELEASE=1.102.0-nightly RUSTC_INSTALL_BINDIR=bin
export CFG_DEFAULT_CODEGEN_BACKEND=dummy
export CFG_VERSION
CFG_VERSION=$(rustc +"$toolchain" -V | cut -d' ' -f2-)

# Use the prepared compiler tree for exactly these preparation scripts.
# The driver is copied afresh below, so editing it only recompiles the driver.
preparation_id=$(
    cat "$upstream/compiler/"{Cargo.lock,Cargo.toml.in,prepare.py,prepare-clif.py,capture.py,memory-check.py,resident.py,native_cache.rs} \
        "$upstream/crusty/loader.py" "$upstream/compiler/build-android.sh" | shasum -a 256 | cut -c1-64
)
work="$output/compile-$preparation_id/app"
if [[ ! -d "$work/compiler" ]]; then
    # Do not leave a partially prepared tree at the cache path.
    mkdir -p "$(dirname "$work")"
    temporary=$(mktemp -d "$(dirname "$work")/.prepare.XXXXXXXX")
    trap 'rm -rf -- "$temporary"' EXIT
    build_app="$temporary/app"
    mkdir "$build_app"
    cp -R "$src/compiler" "$src/library" "$build_app/"
    cp "$upstream/compiler/Cargo.lock" "$build_app/"
    cp "$upstream/compiler/Cargo.toml.in" "$build_app/Cargo.toml"
    # In an enclosing workspace leave the path dependencies out of the
    # workspace, as they are when the compiler is built standalone.
    python3 - "$build_app" <<'PYTHON'
from pathlib import Path
import json
import sys

work = Path(sys.argv[1])
dependencies = sorted(
    str(path.parent.relative_to(work))
    for folder in ("compiler", "library")
    for path in (work / folder).rglob("Cargo.toml")
)
with (work / "Cargo.toml").open("a") as manifest:
    manifest.write("\n[workspace]\nexclude = " + json.dumps(dependencies) + "\n")
PYTHON
    python3 "$upstream/compiler/prepare.py" "$build_app"
    python3 "$upstream/compiler/prepare-clif.py" "$build_app"
    python3 "$upstream/compiler/capture.py" "$build_app"
    python3 "$upstream/compiler/memory-check.py" "$build_app"
    python3 "$upstream/crusty/loader.py" "$build_app"
    python3 "$upstream/compiler/resident.py" "$build_app"
    mv "$build_app" "$work"
fi
mkdir -p "$work/src" "$work/loader/src"
cp "$upstream/loader/src/app_key.rs" "$work/loader/src/"
cp "$upstream/compiler/"{main,cli,input,persist,service,android_image}.rs "$work/src/"
sdk="$output/sdk"
[[ "$compiler_host" == "$target" ]] || sdk="$output/host-sdk"
mkdir -p "$sdk/bin" "$sdk/lib/rustlib/$target/lib"
for crate in core alloc compiler_builtins; do
    metadata=("$libs"/lib"$crate"-*.rmeta)
    if [[ ${#metadata[@]} != 1 || ! -s "${metadata[0]}" ]]; then
        echo "expected exactly one $target $crate metadata file in $libs" >&2
        exit 2
    fi
    cp "${metadata[0]}" "$sdk/lib/rustlib/$target/lib/"
done
cd "$work"
export CFG_COMPILER_HOST_TRIPLE="$compiler_host"
cargo +"$toolchain" build --locked --release --offline --target "$compiler_host"
cp "target/$compiler_host/release/crusty" "$sdk/bin/crusty"
