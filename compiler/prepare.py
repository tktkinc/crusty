from pathlib import Path
import sys
root=Path(sys.argv[1])
# rustc-dev omits tests/ui, including files used by rustdoc attributes.
p=root/'compiler/rustc_attr_ir/src/attribute_docs.rs'
source=p.read_text()
updated=''.join(l for l in source.splitlines(keepends=True)
                if not l.startswith(('#[doc = include_example!', '#[doc = include_str!("../../../tests/')))
if updated!=source:
    p.write_text(updated)

if root.name in ("slim","compact","app"):
    # Specialize built-in targets in the disposable source tree.
    p=root/"compiler/rustc_target/src/spec/mod.rs"
    s=p.read_text()
    start=s.index("\nsupported_targets! {")
    end=s.index("\n}",start)
    updated=s[:start]+'\nsupported_targets! {\n    ("aarch64-apple-darwin", aarch64_apple_darwin),\n    ("aarch64-linux-android", aarch64_linux_android),\n    ("wasm32-wasip2", wasm32_wasip2),'+s[end:]
    if updated!=s:
        p.write_text(updated)
    # Remove the long explanations used by rustc --explain.
    p=root/"compiler/rustc_errors/src/codes.rs"
    s=p.read_text()
    if 'include_str!' in s:
        start=s.index('include_str!')
        end=s.index('\n                ), )*',start)
        p.write_text(s[:start]+'""'+s[end:])
    p=root/"compiler/rustc_target/src/spec/base/mod.rs"
    s=p.read_text()
    if 'mod qtee;' in s:
        p.write_text(''.join(line for line in s.splitlines(keepends=True) if 'mod qtee;' not in line))
    p=root/"Cargo.toml"
    p.write_text(p.read_text().replace('[dependencies]', '[dependencies]\ntracing = {version="0.1",features=["release_max_level_off"]}'))

if root.name == "compact":
    # This is a single-shot process. Normal rustc raises this sentinel
    # with resume_unwind, which aborts under panic=abort.
    p=root/"compiler/rustc_span/src/fatal_error.rs"
    s=p.read_text()
    old='std::panic::resume_unwind(Box::new(FatalErrorMarker))'
    if old in s:
        p.write_text(s.replace(old, 'std::process::exit(1)'))
if root.name == "app":
    # The in-memory checker's env! and option_env! see no host environment.
    p=root/"compiler/rustc_builtin_macros/src/env.rs"
    s=p.read_text()
    if 'Ok(Symbol::intern(&env::var(var)?))' in s:
        p.write_text(s.replace('Ok(Symbol::intern(&env::var(var)?))', 'Err(VarError::NotPresent)'))

p=root/"compiler/rustc_interface/src/util.rs"
s=p.read_text()
# Apple's std metadata expects fp-armv8. The dummy backend enables
# only the architecture's mandatory features by default.
old='abi_required_features.required.contains(&feature)'
if old in s and 'feature == "fp-armv8"' not in s:
    p.write_text(s.replace(old, 'feature == "fp-armv8" || '+old))
