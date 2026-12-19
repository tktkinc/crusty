#!/bin/bash
# The Tonic test host uses std, so precompile the same ui source against the
# pinned stock sysroot for this test only. No platform dependency in the guest.
set -euo pipefail
cd "$(dirname "$0")/.."
rust=(rustc +nightly-2026-11-25 --edition 2024 -O -Cpanic=unwind)
root=$(mktemp -d "$PWD/target/crusty/strings.XXXXXX")
lib=lib/rustlib/aarch64-apple-darwin/lib
mkdir -p "$root/$lib"
cp target/clif/alloc/"$lib"/*.rmeta "$root/$lib/"
# Compile a private copy with the proposed move-only IPC handoff methods.
cat ../tonic/core/string-pool/src/lib.rs crusty/transfer_pool.rs > "$root/pool.rs"
"${rust[@]}" --crate-name tonic_string_pool --crate-type rlib "$root/pool.rs" -o "$root/libtonic_string_pool.rlib"
"${rust[@]}" --crate-name ui --crate-type rlib ui/src/lib.rs --emit "metadata=$root/$lib/libui.rmeta,link=$root/libui.rlib"
exe="$PWD/target/crusty/package/bin/crusty"
{ printf 'extern crate alloc;\nextern crate ui;\n'; cat cases/shared_text.rs; } | (cd "$root" && PATH=/nonexistent CLIF_OPT=1 "$exe" "$root" >/dev/null)
libc=("$(rustc +nightly-2026-11-25 --print target-libdir)"/liblibc-*.rlib)
"${rust[@]}" crusty/strings_host.rs --extern "libc=${libc[0]%.rlib}.rmeta" -L "dependency=$root" --extern "guest=$root/libguest.rlib" --extern "ui=$root/libui.rlib" --extern "tonic_string_pool=$root/libtonic_string_pool.rlib" -o "$root/host"
(cd "$root" && ./host)
