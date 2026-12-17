# Crusty compiler

The project builds a pinned subset of the Rust frontend and the Cranelift ARM64 backend into one compiler. The build stages an isolated copy of rustc-dev under target, applies the compiler patches, and uses [Cargo.lock](Cargo.lock) and [the manifest template](Cargo.toml.in). Upstream Rust sources and downloaded dependencies stay outside the project sources.

## Use

From the project root, run `./build.sh --bootstrap` for a first build or `./build.sh` with dependencies cached. See the [root instructions](../README.md) for prerequisites.

```sh
bin/crusty --version
bin/crusty check ui/fixtures/counter.rs
bin/crusty build cases/stream_ui.rs -o target/libstream.rlib
echo 'pub fn view() -> ui::Element { ui::Element::empty() }' | bin/crusty check -
```

Supply a directory instead of a file for a multi-file app. The entry point is app.rs. The driver collects Rust modules into an in-memory source map under /app. It skips symlinks inside the directory, hidden entries, target and other platform suffixes. For a logical module foo.rs, foo.macos.rs wins over foo.rs. Defining shared props in a different module keeps the signature common. Only the selected implementation is checked. The current target is aarch64-apple-darwin.

The build CLI outputs a native Rust library named guest. A trusted host links it with the matching runtime archives. The compiler targets Rust 2024 with no_std, unsafe code forbidden, aborting panics and overflow checks. File and stdin mode supply only that source. The SDK makes alloc, ui and executor available without explicit extern crate declarations. No unrestricted tonic_std catalog is installed. The Rust language checks and in-memory source loader do not provide process isolation.

## Packaging and testing

`python3 crusty/release.py` creates a relocatable compiler archive and SHA-256 checksum under target/crusty. It unpacks to a temporary directory, checks a multi-file project, exercises diagnostics and runs native compilation with an empty tool search path. The compiler and its six metadata files travel together. The archive includes the [web preview](../web/README.md) host and scripts. Native host linking separately uses the pinned rustc and the matching LLVM archives from the same build. See [the release test](../crusty/release.py) and [the guest fixtures](../crusty/ui.py).

## On-demand project service

Run `bin/crusty serve` for one app and immutable SDK. The caller hosts a read-only view of app sources and can provide writable storage for compiler artifacts. It resolves platform suffixes, generates any policy-specific bindings and supplies a consistent view until the request completes. App files and query state stay in memory unless the host requests persistence. The executable and trusted precompiled SDK metadata are installed files.

The protocol is serial. Send one JSON line with `{"op":"check"}` or `{"op":"build"}`. Crusty sends a line such as `{"read":"app.rs"}` when it needs a logical source path. Reply with a JSON string containing the UTF-8 source or the JSON value `null` for an absent path. Repeat until a response with `ok` arrives. Each input line is limited to 64 MiB. Close stdin to end the session.

For example, in this transcript the arrows show the direction relative to Crusty.

```text
→ {"op":"check"}
← {"read":"app.rs"}
→ "mod label; pub fn count() -> i64 { label::count() }"
← {"read":"label.rs"}
→ "pub fn count() -> i64 { 1 }"
← {"read":"label/mod.rs"}
→ null
← {"ok":true,"diagnostics":[],"elapsed_us":31000,"object_bytes":0}
→ {"op":"check","invalidate":["label.rs"]}
← {"read":"label.rs"}
→ "pub fn count() -> i64 { 2 }"
← {"ok":true,"diagnostics":[],"elapsed_us":1200,"object_bytes":0}
```

Reads follow Rust module declarations, including transitive modules. Both existing files and misses are cached. Include every changed, added or removed logical path in `invalidate` on the next check or build. Use `"reset":true` to clear all source and existence entries if the changes are unknown. Use a new connection for a different app or SDK. Rust `use` imports names from the modules or external libraries already declared. Declaring every SDK file in one index would make rustc read every file.

The final JSON line includes the diagnostics described below. Protocol errors return `ok: false` and an `error` message. Always read exactly `object_bytes` raw bytes immediately after that line before reading any more JSON. Only successful builds return nonzero lengths. This is a relocatable Mach-O object for aarch64-apple-darwin. The compiler uses one Cranelift code generation unit and no assembler or external linker. Builds regenerate the guest object. Checks reuse the last successful in-memory query snapshot. The compiler catches rustc's fatal diagnostic sentinel, discards incomplete writes before the next check and keeps the connection alive. Internal compiler bugs can still end the process. Guest panic behavior remains abort.

### Precompiled libraries and the host

Pass `--extern dispatch=/trusted/libdispatch.rmeta` at startup. Repeat the flag for additional libraries. The same flag works with `check` and `build`. Use metadata from the matching Rust revision, target and sysroot. A self-contained rlib with full metadata also works as an extern input. Prefer the separate rmeta when an archive only contains a metadata stub. The host supplies the corresponding native implementation. The service does not extract arbitrary archive members into an app object.

Run `python3 crusty/serve_test.py` for the [reference client](../crusty/serve_test.py). It first builds the LLVM [dispatch library](../cases/modules/dispatch.rs) and a trusted [host](../crusty/dispatch_host.rs). Then it runs Crusty and the prebuilt host in an empty directory with no tool search path. The app imports a typed inline wrapper and passes a literal string through to the precompiled function. The host resolves imports explicitly and calls the known `guest::start` ABI. It can load the same object again without the compiler.

The [loader](../loader/src/lib.rs) is a separate host library for trusted matching objects on Apple Silicon macOS. It handles local branch calls, GOT loads, read-only constants and 64-bit symbol pointers in constant data, including Rust vtables. It ignores unwind tables. Mutable data, general archive linking and automatic runtime symbol discovery are outside this prototype.

Run `python3 crusty/counter_link.py` to [compare linking and loading](../NOTES.md#native-counter-linking). Both paths run the same JSX counter, including state, click callbacks, reconciliation and unmount. The benchmark creates an explicit export table from the optimized SDK before compiling the app. The host loads a sequence of guest objects without a linker on the edit path. The separate static comparison invokes Apple's linker for each edit.

### Cached apps and platform upgrades

The host supplies the executable mappings and the matching metadata for the selected SDK. The [cache API](../loader/src/cache.rs) keeps the app object independent of those mappings. Use `Image::load_cached` with two host-provided 32-byte IDs.

- The platform ID identifies a compatible set of compiler, target, SDK metadata and library ABIs. Change it whenever an old guest might be incompatible, even if every exported name still exists. A unique SDK build ID works as a conservative default.
- The source ID covers the app and its selected or generated inputs, including build options. A host with immutable snapshots can supply the snapshot ID directly.

The caller passes a trusted cache record or an empty vector, a build callback and an import resolver. A matching record skips compilation. Every load resolves the actual addresses for this process. On a miss, build from source using a compiler session for the matching SDK. If compilation or binding fails, propagate the error. The loader leaves the old record untouched. Persist the replacement only on `CacheStatus::Rebuilt`. The IDs check compatibility and provide no authentication. Keep all platform mappings alive while the app or its callbacks can run.

Run `python3 crusty/cache_test.py` for the [upgrade test](../crusty/cache_test.py). The same macOS host runs with two separate platform dylibs that swap argument order for the same symbol. Each launch uses one library mapped at process startup. The test uses a simple revision number for the platform ID. Production ID assignment, binary delivery and live replacement of running apps belong to the embedding host.

### Persisting a project through the VFS

Use `bin/crusty serve --platform-id HEX` for a trusted app-specific storage view. Each ID is 32 bytes encoded as 64 hexadecimal digits. The service reads source paths as usual. Only the host accesses persistent storage. Keep the two artifact paths outside the app-controlled source namespace. Use a new service session and platform ID when the compiler or SDK changes.

| Request | Effect |
| --- | --- |
| `{"op":"check"}` | Try restoring the last saved snapshot on the session's first check. Subsequent checks stay resident. |
| `{"op":"check","persist":true}` | Also write the successful incremental snapshot to `.crusty/compiler.cache`. |
| `{"op":"build","persist":true,"source_id":"<64 hex digits>"}` | Write `.crusty/app.native` with the loader's platform and source header. The final response has `object_bytes: 0`. |

Use both persistent requests against the same source view to keep both files. Each write is independent. Checkpoints do not expire. On launch, the host can pass the native record directly to `Image::load_cached` without starting the compiler on a hit. The compiler cache is for subsequent type checks, including edits. It does not accelerate native code generation. Ordinary builds still return the raw object.

The same serial connection carries binary callbacks. Each header and response is one JSON line. There is no separator after a binary payload.

- For `{"read":".crusty/compiler.cache","binary":true}`, reply with `null` for a miss or `{"bytes":N}` followed immediately by N bytes. The first check reports `snapshot` as `missing`, `discarded` or `restored`. The `graph_loaded` flag indicates whether rustc decoded a compatible dependency graph.
- For `{"write":PATH,"bytes":N}`, consume N raw bytes, atomically replace that file and reply `true`. On failure leave the previous file intact and reply `false`. The compiler reports `written_bytes` or an error. Failed compilation never requests a write. The current artifact limit is 256 MiB per record.

The snapshot groups the dependency graph, serialized queries and work product index. A checksum covers these bytes, their lengths, the format revision, target, compiler version and platform ID. A damaged or incompatible snapshot falls back to a fresh check. Only restore trusted data. The compiler copies VFS bytes into its existing in-memory cache without mapping the VFS file. See the [host example and benchmark](../crusty/persist_test.py).

## In-memory project checks

Start `bin/crusty check --project` once per app and target. Write one JSON object per line to stdin and read one JSON response per line from stdout, in order. The first request supplies the project. Subsequent requests contain only edits. An empty object rechecks the current project. Close stdin to forget it.

```jsonl
{"app.rs":"mod label; pub fn view() -> i32 { label::count() }","label.rs":"pub fn count() -> i32 { 1 }"}
{"label.rs":"pub fn count() -> i32 { false }"}
{"label.rs":"pub fn count() -> i32 { 2 }"}
{"label.rs":null}
```

Each entry replaces the complete UTF-8 source at a relative path. Null deletes it. Use slash-separated Rust paths under the virtual root, with no hidden, empty, parent or `target` components. Invalid requests return `ok: false` with an `error` string and leave the source map intact. A line over 64 MiB closes the connection. Source edits persist even when type checking fails. Only modules reachable from `app.rs` are checked. macOS overrides appear under their logical module names in diagnostics.

Responses contain `ok`, `elapsed_us` and a `diagnostics` array of rustc JSON diagnostics, including warnings. For the second edit above, look for `code.code` equal to `E0308` and the primary span's `file_name` equal to `/app/label.rs`. Lines and columns start at one. Byte offsets start at zero and exclude the ending byte.

Project mode now shares the service's in-process error recovery and incremental cache. It keeps pushed files in RAM and supports checks only. Run `python3 crusty/project_test.py` to exercise it.

## Single-source resident checks

`bin/crusty check --worker` reads one UTF-8 source per request. Prefix each with the decimal byte count followed by a newline. The reply is elapsed microseconds, a space, zero and a newline. Keep the SDK immutable while the worker lives. Checks reuse the previous in-memory query cache. Compiler errors emit diagnostics to stderr and terminate the worker. Restart after an error.

The original explicit SDK invocation is available for experiments. It takes an SDK root as the first argument and reads source on stdin. The low-level build mode writes libguest.rlib in the working directory and streams its bytes on stdout. Give each worker its own directory.
