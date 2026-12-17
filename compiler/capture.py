"""Add optional single-CGU CLIF and native sidecars to an isolated backend copy."""
import sys
from pathlib import Path
cg=Path(sys.argv[1])/'compiler/rustc_codegen_cranelift'
manifest=cg/'Cargo.toml'
s=manifest.read_text()
if 'enable-serde' not in s:
    s=s.replace('"arm64"','"arm64", "enable-serde"').replace('[dependencies]', '''[dependencies]
bincode = {version="=2.0.1", default-features=false, features=["std","serde"]}''')
    manifest.write_text(s)
p=cg/'src/base.rs'
s=p.read_text()
if 'TONIC_CAPTURE' not in s:
    def insert(anchor, extra):
        global s
        assert s.count(anchor)==1,anchor
        s=s.replace(anchor,extra+'\n'+anchor)
    insert('    // Verify function', '''
    if let Some(dir) = std::env::var_os("TONIC_CAPTURE") {
        let stem = std::path::PathBuf::from(dir).join(func_id.as_u32().to_string());
        let bytes = bincode::serde::encode_to_vec(&func, bincode::config::standard()).unwrap();
        std::fs::write(stem.with_extension("clif"), bytes).unwrap();
        std::fs::write(stem.with_extension("symbol"), &symbol_name).unwrap();
    }''')
    insert('        if !reachable_blocks.contains(bb) {','''
        if fx.debug_context.is_none() {
            fx.bcx.set_srcloc(SourceLoc::new(bb.index() as u32));
        }''')
    insert('    // Define debuginfo for function','''
    if let Some(dir) = std::env::var_os("TONIC_CAPTURE") {
        let stem = std::path::PathBuf::from(dir).join(codegened_func.func_id.as_u32().to_string());
        let buf = &context.compiled_code().unwrap().buffer;
        if buf.relocs().is_empty() && buf.traps().is_empty() {
            let mut map = Vec::new();
            for loc in buf.get_srclocs_sorted() {
                if loc.loc.is_abs() {
                    map.extend_from_slice(&loc.start.to_le_bytes());
                    map.extend_from_slice(&loc.end.to_le_bytes());
                    map.extend_from_slice(&loc.loc.as_abs().bits().to_le_bytes());
                }
            }
            std::fs::write(stem.with_extension("map"),map).unwrap();
            std::fs::write(stem.with_extension("arm"),buf.data()).unwrap();
        }
    }''')
    p.write_text(s)

# Opt-in AArch64 experiment for fixed-size aggregate moves. Keep the existing
# fallback for other widths and for every non-aggregate memory operation.
p=cg/'src/value_and_place.rs'
s=p.read_text()
# Replace an earlier installation of this patch on repeated tier builds.
if 'TONIC_COPY_LIMIT' in s:
    a=s.index('                        static LIMIT:')
    b=s.index('                        fx.bcx.emit_small_memory_copy(\n                            fx.target_config,',a)
    s=s[:a]+s[b:]
if 'TONIC_COPY_LIMIT' not in s:
    anchor='                        fx.bcx.emit_small_memory_copy('
    assert s.count(anchor)==1
    s=s.replace(anchor,'''                        static LIMIT: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
                        let limit = *LIMIT.get_or_init(|| std::env::var("TONIC_COPY_LIMIT")
                            .ok().and_then(|v| v.parse().ok()).unwrap_or(0).min(256));
                        if size > 32 && size <= limit && size % 8 == 0 {
                            static TRAIN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
                            static HOT: std::sync::OnceLock<Option<std::collections::BTreeSet<u64>>> =
                                std::sync::OnceLock::new();
                            let train = *TRAIN.get_or_init(|| std::env::var_os("TONIC_COPY_TRAIN").is_some());
                            let hot = HOT.get_or_init(|| std::env::var_os("TONIC_COPY_HOT").map(|file| {
                                std::fs::read_to_string(file).unwrap().lines()
                                    .map(|s| s.parse::<u64>().unwrap()).collect()
                            }));
                            // Hash collisions can only change the cost heuristic.
                            if train || hot.is_some() {
                                use std::hash::{Hash, Hasher};
                                let mut hash = std::collections::hash_map::DefaultHasher::new();
                                (fx.symbol_name.as_str(), size).hash(&mut hash);
                                let id = hash.finish();
                                if train {
                                    eprintln!("COPY {id} {size} {}", fx.symbol_name);
                                    let key = fx.bcx.ins().iconst(types::I64, id as i64);
                                    let _ = fx.lib_call("tonic_count_copy", vec![AbiParam::new(types::I64)], vec![], &[key]);
                                }
                                if train || !hot.as_ref().unwrap().contains(&id) {
                                    fx.bcx.emit_small_memory_copy(fx.target_config, to_addr, from_addr,
                                        size, dst_align, src_align, true, flags);
                                    return;
                                }
                            }
                            // No alignment assumptions beyond the original copy.
                            let mut chunks = Vec::with_capacity(size.div_ceil(16) as usize);
                            for offset in (0..size as i32).step_by(16) {
                                let ty = if size - offset as u64 >= 16 {
                                    cranelift_codegen::ir::types::I8X16
                                } else {
                                    cranelift_codegen::ir::types::I64
                                };
                                chunks.push((offset, fx.bcx.ins().load(ty, flags, from_addr, offset)));
                            }
                            for (offset, val) in chunks {
                                fx.bcx.ins().store(flags, val, to_addr, offset);
                            }
                            return;
                        }
'''+anchor)
    p.write_text(s)
