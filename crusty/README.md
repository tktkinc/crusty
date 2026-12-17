# Crusty SDK

Run from the project root on Apple ARM64 with the pinned Rust source, cached compiler dependencies and zstd CLI.

```sh
bash build.sh
root="$PWD/target/crusty/package"
echo 'pub fn first<T: Copy>(a: &[T]) -> T { a[0] }' | "$root/bin/crusty" "$root" --check
```

Omit --check for Cranelift output in libguest.rlib. The compiler package contains the executable, three packed metadata files and metadata for UI, executor and web. The native host links matching LLVM archives from `target/crusty/speed/native` and `target/crusty/ui/` separately. Rebuild platform libraries against this sysroot. Stock std and prebuilt crates from other sysroots are incompatible.

Use trusted immutable absolute SDK paths. The loader decompresses whole files once and retains three entries per process. For lower peak memory and faster startup use the unpacked target/crusty/speed as the sysroot. The speed profile strips docs, MIR debug details and location information, removes architecture intrinsics, uses generic ASCII and drops an ARM __isb hint. The guest stays no_std with alloc. The test host supplies allocation, math and timing.

## Optional SDK benchmarks

```sh
d=target/clif/alloc/lib/rustlib/aarch64-apple-darwin/lib
mkdir -p "$d"
cp "$(rustc +nightly-2026-11-25 --print target-libdir)"/lib{alloc,core,compiler_builtins}-*.rmeta "$d/"
bash crusty/sysroot.sh lean
bash crusty/sysroot.sh check
python3 crusty/pack.py stock lean check speed
python3 crusty/verify.py --packed stock speed lean
python3 crusty/bench.py stock stock-packed speed package lean-packed check-packed
python3 crusty/generics.py
```

All worker rows use the same loader-enabled compiler. First means a fresh worker with a warm filesystem. Warm is the median of seven edits. Checks use in-memory incremental queries, native builds recompile the guest. Times exclude process launch, IPC and final linking. RSS covers the worker lifetime. The check SDK only supports checking. It still includes 5.81 MiB of uncompressed MIR versus 17.53 MiB for speed, according to the three rustc metadata logs.

The replay compares the serialized projection with stock LLVM and measures feed, layout and simulated commit CPU time. No rendering or real IPC. The dashboard test changes the accent constant and checks the final build against LLVM for every masked seed. Archive size includes metadata. This measures specialization cost in one synthetic example, not a general rule for arbitrary Rust programs.
