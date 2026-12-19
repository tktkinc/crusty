#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
tc=nightly-2026-11-25
case "${1:-}" in
  --bootstrap)
    rustup toolchain install "$tc" --profile minimal --component rustc-dev,rust-src
    ;;
  "") ;;
  *) echo "usage: $0 [--bootstrap]" >&2; exit 2 ;;
esac
command -v python3 >/dev/null && command -v zstd >/dev/null || {
  echo "Crusty requires python3 and zstd to assemble the SDK" >&2; exit 1;
}
version=$(rustc +"$tc" -vV)
[[ "$version" == *"host: aarch64-apple-darwin"* && "$version" == *"commit-hash: 739adecd444342128b4ef32cbbd8352856cb1651"* ]] || {
  echo "Expected $tc for aarch64-apple-darwin" >&2; exit 1;
}
root=$(rustc +"$tc" --print sysroot)/lib/rustlib/rustc-src/rust
work="$PWD/target/crusty/app"
dest="$PWD/target/clif/alloc/lib/rustlib/aarch64-apple-darwin/lib"
[[ -d "$root/compiler" && -d "$(rustc +"$tc" --print sysroot)/lib/rustlib/src/rust/library" ]] || {
  echo "Missing rustc-dev or rust-src. Run bash build.sh --bootstrap" >&2; exit 1;
}
mkdir -p "$dest"
cp "$(rustc +"$tc" --print target-libdir)"/lib{alloc,core,compiler_builtins}-*.rmeta "$dest/"
mkdir -p "$work/src"
if [[ ! -d "$work/compiler" ]]; then
  cp -R "$root/compiler" "$root/library" "$work/"

fi
cp compiler/Cargo.lock "$work/"
cp compiler/Cargo.toml.in "$work/Cargo.toml"
python3 compiler/prepare.py "$work"
python3 compiler/prepare-clif.py "$work"
python3 compiler/capture.py "$work"
python3 compiler/memory-check.py "$work"
python3 crusty/loader.py "$work"
python3 compiler/resident.py "$work"
mkdir -p "$work/loader/src"
cp loader/src/app_key.rs "$work/loader/src/"
cp compiler/android_image.rs compiler/persist.rs compiler/service.rs compiler/cli.rs compiler/input.rs "$work/src/"
cp compiler/main.rs "$work/src/main.rs"
export CARGO_PROFILE_RELEASE_LTO=off
export RUSTFLAGS="-Awarnings -Zlocation-detail=none -Zfmt-debug=shallow"
export RUSTC_BOOTSTRAP=1 CFG_RELEASE_CHANNEL=nightly CFG_RELEASE=1.102.0-nightly RUSTC_INSTALL_BINDIR=bin
export CFG_COMPILER_HOST_TRIPLE=aarch64-apple-darwin CFG_DEFAULT_CODEGEN_BACKEND=dummy
export CFG_VERSION="$(rustc +"$tc" -V | cut -d' ' -f2-)"
bootstrap=${1:-}
cd "$work"
if [[ "$bootstrap" == --bootstrap ]]; then
  cargo +"$tc" fetch --locked --target aarch64-apple-darwin
  cargo +"$tc" fetch --locked --manifest-path ../../../loader/Cargo.toml --target aarch64-apple-darwin
fi
cargo +"$tc" build --locked --release --offline --target aarch64-apple-darwin
cd ../../..
bash crusty/sysroot.sh speed
python3 crusty/pack.py speed
python3 crusty/ui.py --build-only
python3 crusty/web_build.py
