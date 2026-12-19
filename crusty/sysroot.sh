#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
rust=(rustc +nightly-2026-11-25)
lib="$("${rust[@]}" --print sysroot)/lib/rustlib/src/rust/library"
root="$PWD/target/crusty"
src="$root/src"
mkdir -p "$root"
if [[ ! -f "$src/alloc/src/lib.rs" ]]; then
  python3 compiler/trim.py "$lib" "$src"
fi
kind=${1:-speed}
d="$root/$kind"
dest="$d/lib/rustlib/aarch64-apple-darwin/lib"
mkdir -p "$dest" "$d/native"
flags=(-Zmir-strip-debuginfo=all-locals -Zlocation-detail=none -Zcross-crate-inline-threshold=never -Zinline-mir=no)
features=(--cfg 'feature="optimize_for_size"')
case $kind in
  lean) ;;
  speed|check)
    features=(-Copt-level=3)
    flags=(-Zmir-strip-debuginfo=all-locals -Zlocation-detail=none) ;;
  *) echo "unknown variant"; exit 1 ;;
esac
build(){
  name="$1"
  shift
  emit="metadata=$dest/lib$name.rmeta"
  if [[ $kind != check ]]; then emit="$emit,link=$d/native/lib$name.rlib"; fi
  "${rust[@]}" --sysroot "$d" --crate-type rlib --crate-name "$name" --edition 2024 --cap-lints allow \
    --emit "$emit" -Cpanic=unwind -O -Cembed-bitcode=no -Zembed-metadata=no -Zmeta-stats "${flags[@]}" "$@" >"$d/$name.log" 2>&1 || { head -30 "$d/$name.log"; exit 1; }
  ls -lh "$dest/lib$name.rmeta"
}
build core "${features[@]}" "$src/core/src/lib.rs"
build compiler_builtins --cfg 'feature="compiler-builtins"' "$lib/compiler-builtins/compiler-builtins/src/lib.rs"
build alloc "${features[@]}" "$src/alloc/src/lib.rs"
