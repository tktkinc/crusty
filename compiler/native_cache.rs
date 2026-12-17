//! Process-local cache for one Crusty service and its immutable SDK.
//! Cranelift keys a compiled stencil by the IR and target settings. It applies
//! the current function parameters on a hit. Module symbol IDs can still change.
use cranelift_codegen::{Context, control::ControlPlane, incremental_cache::CacheKvStore};
use cranelift_module::{FuncId, Module, ModuleReloc, ModuleResult};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

pub static BUILD_UNITS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
static ENABLED: AtomicBool = AtomicBool::new(false);
static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Default::default);

pub fn enable() {
    ENABLED.store(true, Ordering::Relaxed);
}

#[derive(Default)]
struct Cache {
    entries: BTreeMap<Vec<u8>, Vec<u8>>,
    bytes: usize,
    counts: [(usize, usize); 2],
    // Only keys touched by this project can be exported to its host.
    used: [Option<BTreeSet<Vec<u8>>>; 2],
}

// Do not hold the shared map lock while Cranelift generates machine code.
struct Shared;

impl CacheKvStore for Shared {
    fn get(&self, key: &[u8]) -> Option<Cow<'_, [u8]>> {
        let mut cache = CACHE.lock().unwrap();
        if let Some(keys) = &mut cache.used[rustc_session::crusty_slot()] {
            if keys.len() < 4096 {
                keys.insert(key.to_vec());
            }
        }
        cache.entries.get(key).cloned().map(Cow::Owned)
    }

    fn insert(&mut self, key: &[u8], value: Vec<u8>) {
        let mut cache = CACHE.lock().unwrap();
        const LIMIT: usize = 8 << 20;
        if value.len() > LIMIT {
            return;
        }
        // Bound both payload and index. A full cache starts a new generation.
        if cache.bytes + value.len() > LIMIT || cache.entries.len() >= 4096 {
            cache.entries.clear();
            cache.bytes = 0;
        }
        cache.bytes += value.len();
        if let Some(prev) = cache.entries.insert(key.to_owned(), value) {
            cache.bytes -= prev.len();
        }
    }
}

pub fn take_counts() -> (usize, usize, usize) {
    let mut cache = CACHE.lock().unwrap();
    let (hits, misses) = std::mem::take(&mut cache.counts[rustc_session::crusty_slot()]);
    (hits, misses, cache.bytes)
}

pub(crate) fn define(
    module: &mut impl Module,
    id: FuncId,
    ctx: &mut Context,
    ctrl: &mut ControlPlane,
) -> ModuleResult<()> {
    if !ENABLED.load(Ordering::Relaxed) {
        return module.define_function_with_control_plane(id, ctx, ctrl);
    }
    let (code, hit) = ctx.compile_with_cache(module.isa(), &mut Shared, ctrl)?;
    {
        let mut cache = CACHE.lock().unwrap();
        let counts = &mut cache.counts[rustc_session::crusty_slot()];
        if hit {
            counts.0 += 1;
        } else {
            counts.1 += 1;
        }
    }
    let align = code.buffer.min_alignment as u64;
    // Always rebuild relocations against this module, including on cache hits.
    let buffer = &ctx.compiled_code().unwrap().buffer;
    let relocs = buffer
        .relocs()
        .iter()
        .map(|reloc| ModuleReloc::from_mach_reloc(reloc, &ctx.func, id))
        .collect::<Vec<_>>();
    module.define_function_bytes(id, align, buffer.data(), &relocs)
}

pub type Keys = BTreeSet<Vec<u8>>;
pub fn begin(keys: Keys) {
    CACHE.lock().unwrap().used[rustc_session::crusty_slot()] = Some(keys);
}

pub fn finish() -> Keys {
    let mut cache = CACHE.lock().unwrap();
    let mut keys = cache.used[rustc_session::crusty_slot()]
        .take()
        .unwrap_or_default();
    keys.retain(|k| cache.entries.contains_key(k));
    keys
}

pub fn export(mut save: impl FnMut(&[u8], &[u8])) {
    let cache = CACHE.lock().unwrap();
    if let Some(keys) = &cache.used[rustc_session::crusty_slot()] {
        for key in keys {
            if let Some(data) = cache.entries.get(key) {
                save(key, data);
            }
        }
    }
}

pub fn import(key: &[u8], data: &[u8]) {
    Shared.insert(key, data.to_vec());
    if let Some(keys) = &mut CACHE.lock().unwrap().used[rustc_session::crusty_slot()] {
        keys.insert(key.to_vec());
    }
}
