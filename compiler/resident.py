"""Adapt only the staged compiler. One compiler invocation at a time per slot."""
from pathlib import Path
import sys
root=Path(sys.argv[1])/'compiler'
def patch(name, edits, extra=''):
    path=root/name
    src=path.read_text()
    if '// CRUSTY_RESIDENT' in src: return
    for before,after in edits:
        assert before in src,(name,before)
        src=src.replace(before,after)
    path.write_text(src+'\n// CRUSTY_RESIDENT\n'+extra)

# A recoverable diagnostic unwinds through rustc's own catch_fatal_errors.
# Leave the newest complete snapshot intact while checking an edit.
# Older staged trees replaced this sentinel with process::exit.
if 'std::process::exit(1)' in (root/'rustc_span/src/fatal_error.rs').read_text():
    patch('rustc_span/src/fatal_error.rs',[
        ('std::process::exit(1)','std::panic::resume_unwind(Box::new(FatalErrorMarker))')])
patch('rustc_data_structures/src/memmap.rs',[
    ('pub struct Mmap(memmap2::Mmap);','#[derive(Clone)]\npub struct Mmap(std::sync::Arc<memmap2::Mmap>);'),
    ('pub struct Mmap(Vec<u8>);','#[derive(Clone)]\npub struct Mmap(Vec<u8>);'),
    ('.map(Mmap)','.map(|m| Mmap(std::sync::Arc::new(m)))'),
    ('Ok(Mmap(mmap))','Ok(Mmap(std::sync::Arc::new(mmap)))')])
patch('rustc_incremental/src/persist/file_format.rs',[
    ('PREVIOUS.lock().unwrap().remove(path.file_name().unwrap().to_str().unwrap())','PREVIOUS.lock().unwrap().get(path.file_name().unwrap().to_str().unwrap()).cloned()'),
    ('pub(super) fn has_previous() -> bool {','pub(super) fn has_previous() -> bool {\n    STAGED.lock().unwrap().clear();'),
    ('Readers take ownership\n// of the last successful snapshot. A failed check ends this worker.', 'Readers share\n// the last complete snapshot. Drop unfinished writes at the next check.')])
patch('rustc_session/src/session.rs',[
    ('Box::new(io::BufWriter::new(io::stderr()))','Box::new(io::BufWriter::new(CrustyDiagnostics))')],'''
// Only the project service selects JSON diagnostics.
pub static CRUSTY_JSON: std::sync::Mutex<Vec<u8>> = std::sync::Mutex::new(Vec::new());
struct CrustyDiagnostics;
impl io::Write for CrustyDiagnostics {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        CRUSTY_JSON.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}
''')
# Cranelift emits one Mach-O object in memory. Do not ask rustc to package or
# link it. Explicitly reject assembly instead of invoking a system assembler.
patch('rustc_codegen_cranelift/src/lib.rs',[],'''
pub static CRUSTY_OBJECT: std::sync::Mutex<Option<Vec<u8>>> = std::sync::Mutex::new(None);
''')
patch('rustc_codegen_cranelift/src/driver/aot.rs',[
    ('    let tmp_file = output_filenames.temp_path_for_cgu(OutputType::Object, &name);','''    if output_filenames.outputs.contains_key(&OutputType::Object) {
        let bytes = product.object.write().map_err(|e| e.to_string())?;
        let mut out = crate::CRUSTY_OBJECT.lock().unwrap();
        if out.is_some() { return Err("expected one object".into()); }
        *out = Some(bytes);
        return Ok(CompiledModule { name, kind, object: None, global_asm_object: None,
            dwarf_object: None, bytecode: None, assembly: None, llvm_ir: None });
    }
    let tmp_file = output_filenames.temp_path_for_cgu(OutputType::Object, &name);'''),
    ('            let global_asm_object_file = output_filenames.temp_path_ext_for_cgu', '''            if output_filenames.outputs.contains_key(&OutputType::Object) {
                return Err("assembly unavailable for guest objects".into());
            }
            let global_asm_object_file = output_filenames.temp_path_ext_for_cgu''')])
patch('rustc_codegen_ssa/src/back/write.rs',[
    ('    let mut user_wants_bitcode = false;', '''    if crate_output.outputs.contains_key(&OutputType::Object)
        && compiled_modules.modules.iter().all(|m| m.object.is_none()) { return; }
    let mut user_wants_bitcode = false;''')])

# Only completed snapshots cross the service boundary. Keep rustc's serialized
# files opaque. Import all three into fresh in-process storage before publishing.
def persistence(path, extra, edits=()):
    p=root/path
    text=p.read_text()
    if '// CRUSTY_PERSIST' in text: return
    for old,new in edits:
        assert text.count(old)==1,old
        text=text.replace(old,new)
    p.write_text(text+'\n// CRUSTY_PERSIST\n'+extra)

persistence('rustc_incremental/src/persist/file_format.rs','''
const PARTS: [&str;3]=["dep-graph.bin","query-cache.bin","work-products.bin"];

/// Borrow the last complete immutable incremental state for serialization.
pub fn crusty_snapshot() -> Option<[Mmap;3]> {
    let cache=PREVIOUS.lock().unwrap();
    Some([cache.get(PARTS[0])?.clone(),cache.get(PARTS[1])?.clone(),cache.get(PARTS[2])?.clone()])
}

/// Import trusted bytes from the matching compiler and SDK before analysis.
pub fn crusty_restore(files:[&[u8];3]) -> io::Result<()> {
    let mut snapshot=Snapshot::new();
    for (key,bytes) in PARTS.into_iter().zip(files) {
        let mut map=rustc_data_structures::memmap::MmapMut::map_anon(bytes.len())?;
        map.copy_from_slice(bytes);
        snapshot.insert(key.into(),map.make_read_only()?);
    }
    *PREVIOUS.lock().unwrap()=snapshot;
    Ok(())
}
''')
persistence('rustc_incremental/src/persist/load.rs','''
/// Whether the last check decoded a compatible dependency graph.
pub static CRUSTY_GRAPH_LOADED: std::sync::atomic::AtomicBool=std::sync::atomic::AtomicBool::new(false);
''',[('let prev_graph = SerializedDepGraph::decode(&mut decoder, &sess.prof);',
      '''let prev_graph = SerializedDepGraph::decode(&mut decoder, &sess.prof);
            CRUSTY_GRAPH_LOADED.store(true,std::sync::atomic::Ordering::Relaxed);''')])
persistence('rustc_incremental/src/persist/mod.rs','''
pub use file_format::{crusty_snapshot,crusty_restore};
pub use load::CRUSTY_GRAPH_LOADED;
''')
persistence('rustc_incremental/src/lib.rs','''
pub use persist::{crusty_snapshot,crusty_restore,CRUSTY_GRAPH_LOADED};
''')

# rustc workers may run on different threads within one compilation. Install
# exactly one project's incremental buffers for the duration of a serial check.
def projects(path, extra):
    p = root / path
    text = p.read_text()
    updated = text.split('\n// CRUSTY_PROJECTS\n')[0] + '\n// CRUSTY_PROJECTS\n' + extra
    if updated != text:
        p.write_text(updated)

projects('rustc_incremental/src/persist/file_format.rs', '''
/// Number of CGUs taken from the previous successful build.
pub static CRUSTY_REUSED: rustc_session::CrustySlots<std::sync::atomic::AtomicUsize> =
    rustc_session::CrustySlots::new();

/// Publish a new in-memory object during codegen.
pub fn crusty_emit(name: &str, object: Vec<u8>) {
    stage(Path::new(&format!("cgu-{name}")), object);
}

/// Retain an object that rustc has proved reusable.
pub fn crusty_reuse(name: &str) {
    let key = format!("cgu-{name}");
    let object = PREVIOUS.lock().unwrap()[&key].clone();
    STAGED.lock().unwrap().insert(key, object);
    CRUSTY_REUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// Enumerate the active project's completed objects in stable order.
pub fn crusty_objects() -> Vec<(String, Mmap)> {
    PREVIOUS.lock().unwrap().iter().filter(|(k,_)| k.starts_with("cgu-"))
        .map(|(k,v)| (k.clone(), v.clone())).collect()
}

/// Restore object bytes from a trusted snapshot of this project's graph.
pub fn crusty_import(name: &str, bytes: &[u8]) -> io::Result<()> {
    let mut map = rustc_data_structures::memmap::MmapMut::map_anon(bytes.len())?;
    map.copy_from_slice(bytes);
    PREVIOUS.lock().unwrap().insert(name.to_owned(), map.make_read_only()?);
    Ok(())
}

/// Last successful incremental buffers for a single resident project.
#[derive(Default)]
pub struct CrustyProject(Snapshot);

impl CrustyProject {
    /// Install this project for one serial compilation, including its worker threads.
    pub fn with_active<R>(&mut self, run: impl FnOnce() -> R) -> R {
        struct Active<'a>(&'a mut Snapshot);
        impl Drop for Active<'_> {
            fn drop(&mut self) {
                STAGED.lock().unwrap().clear();
                *self.0 = std::mem::take(&mut *PREVIOUS.lock().unwrap());
            }
        }

        *PREVIOUS.lock().unwrap() = std::mem::take(&mut self.0);
        let _active = Active(&mut self.0);
        run()
    }
}
''')
projects('rustc_incremental/src/persist/mod.rs','pub use file_format::{CrustyProject,crusty_emit,crusty_reuse,crusty_objects,crusty_import,CRUSTY_REUSED};\n')
projects('rustc_incremental/src/lib.rs','pub use persist::{CrustyProject,crusty_emit,crusty_reuse,crusty_objects,crusty_import,CRUSTY_REUSED};\n')

# Each service slot owns one frontend and its backend work. rustc creates fresh
# worker threads, so propagate the slot explicitly at the two handoff points.
def slots(path, edits, extra=''):
    p = root / path
    text = p.read_text()
    for before, after in edits:
        if after in text:
            continue
        assert text.count(before) == 1, (path, before)
        text = text.replace(before, after)
    if extra and extra not in text:
        text += extra
    if text != p.read_text():
        p.write_text(text)

slots('rustc_session/src/session.rs', [
    ('pub static CRUSTY_JSON: std::sync::Mutex<Vec<u8>> = std::sync::Mutex::new(Vec::new());',
     'pub static CRUSTY_JSON: CrustySlots<std::sync::Mutex<Vec<u8>>> = CrustySlots::new();'),
    ('struct CrustyDiagnostics;', 'struct CrustyDiagnostics(usize);'),
    ('CRUSTY_JSON.lock()', 'CRUSTY_JSON.0[self.0].get_or_init(Default::default).lock()')
], '''
thread_local! {
    static SLOT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
/// Select the resident service slot on a newly started worker.
pub fn crusty_set_slot(slot: usize) { assert!(slot < 2); SLOT.set(slot); }
/// Slot zero is also used by standalone CLI commands.
pub fn crusty_slot() -> usize { SLOT.get() }
/// Per-compilation mutable state, including work handed to backend threads.
pub struct CrustySlots<T>([std::sync::OnceLock<T>; 2]);
impl<T> CrustySlots<T> {
    /// Start with two empty slots.
    pub const fn new() -> Self { Self([const {std::sync::OnceLock::new()}; 2]) }
}
impl<T: Default> std::ops::Deref for CrustySlots<T> {
    type Target = T;
    fn deref(&self) -> &T { self.0[crusty_slot()].get_or_init(T::default) }
}
''')
p = root/'rustc_session/src/session.rs'
s = p.read_text().replace('BufWriter::new(CrustyDiagnostics)', 'BufWriter::new(CrustyDiagnostics(crusty_slot()))')
if s != p.read_text(): p.write_text(s)

slots('rustc_interface/src/util.rs', [
    ('    let builder = thread::Builder::new().name("rustc".to_string())',
     '    let slot = rustc_session::crusty_slot();\n    let builder = thread::Builder::new().name("rustc".to_string())'),
    ('.spawn_scoped(s, move || {', '.spawn_scoped(s, move || {\n                rustc_session::crusty_set_slot(slot);')])
slots('rustc_codegen_cranelift/src/driver/aot.rs', [
    ('pub(crate) struct AotModule {','pub(crate) struct AotModule {\n    slot: usize,'),
    ('    AotModule {\n        producer,','    AotModule {\n        slot: rustc_session::crusty_slot(),\n        producer,'),
    ('    prof.generic_activity_with_arg("compile functions",',
     '    rustc_session::crusty_set_slot(aot_module.slot);\n    prof.generic_activity_with_arg("compile functions",')])
slots('rustc_codegen_cranelift/src/lib.rs', [
    ('pub static CRUSTY_OBJECT: std::sync::Mutex<Option<Vec<u8>>> = std::sync::Mutex::new(None);',
     'pub static CRUSTY_OBJECT: rustc_session::CrustySlots<std::sync::Mutex<Option<Vec<u8>>>> = rustc_session::CrustySlots::new();')])
slots('rustc_incremental/src/persist/file_format.rs', [
    (f'static {key}: std::sync::Mutex<Snapshot> = std::sync::Mutex::new(Snapshot::new());',
     f'static {key}: rustc_session::CrustySlots<std::sync::Mutex<Snapshot>> = rustc_session::CrustySlots::new();')
    for key in ('PREVIOUS','STAGED')])
slots('rustc_incremental/src/persist/load.rs', [
    ('pub static CRUSTY_GRAPH_LOADED: std::sync::atomic::AtomicBool=std::sync::atomic::AtomicBool::new(false);',
     'pub static CRUSTY_GRAPH_LOADED: rustc_session::CrustySlots<std::sync::atomic::AtomicBool> = rustc_session::CrustySlots::new();')])

# Keep native work products in the same per-project transaction as the graph.
# Only rustc's own green dependency check can authorize skipping a CGU.
slots('rustc_incremental/src/persist/file_format.rs', [
    ('sess.opts.incremental.as_deref() == Some(Path::new("@tonic-ram"))\n        && !sess.opts.output_types.should_codegen()',
     'sess.opts.incremental.as_deref() == Some(Path::new("@tonic-ram")) /* checks and builds */')])
slots('rustc_codegen_ssa/src/base.rs', [
    ('            CguReuse::PostLto => {\n                submit_post_lto_module_to_llvm(',
     '''            CguReuse::PostLto => {
                if tcx.sess.opts.incremental.as_deref() == Some(std::path::Path::new("@tonic-ram")) {
                    rustc_incremental::crusty_reuse(cgu.name().as_str());
                }
                submit_post_lto_module_to_llvm(''')], '''
pub use rustc_incremental::crusty_emit;
''')
slots('rustc_codegen_ssa/src/back/write.rs', [
    ('    let load_from_incr_comp_dir = |output_path:', '''    if old_incr_comp_session_dir == Path::new("@tonic-ram") {
        return CompiledModule {
            kind: ModuleKind::Regular, name: module.name, object: None,
            global_asm_object: None, dwarf_object: None, bytecode: None, assembly: None, llvm_ir: None,
        };
    }
    let load_from_incr_comp_dir = |output_path:''')])
slots('rustc_codegen_cranelift/src/driver/aot.rs', [
    ('        let mut out = crate::CRUSTY_OBJECT.lock().unwrap();', '''        if crate::native_cache::BUILD_UNITS.get().is_some() {
            rustc_codegen_ssa::base::crusty_emit(&name, bytes);
        } else {
        let mut out = crate::CRUSTY_OBJECT.lock().unwrap();'''),
    ('        *out = Some(bytes);','        *out = Some(bytes);\n        }')])
# Opt-in probe for how many monomorphization queries actually run.
slots('rustc_monomorphize/src/collector.rs', [
    ('    let (used_items, mentioned_items) = collect_items_of_instance(tcx, instance, mode)?;',
     '''    MONO_QUERIES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let (used_items, mentioned_items) = collect_items_of_instance(tcx, instance, mode)?;''')], '''
pub(crate) static MONO_QUERIES: rustc_session::CrustySlots<std::sync::atomic::AtomicUsize> =
    rustc_session::CrustySlots::new();
''')
slots('rustc_monomorphize/src/partitioning.rs', [
    ('    let (items, usage_map) = collector::collect_crate_mono_items(tcx, collection_strategy);',
     '''    let mono_start = std::time::Instant::now();
    let (items, usage_map) = collector::collect_crate_mono_items(tcx, collection_strategy);
    if std::env::var_os("CRUSTY_MONO_STATS").is_some() {
        eprintln!("mono {} {} {}", items.len(),
            collector::MONO_QUERIES.swap(0, std::sync::atomic::Ordering::Relaxed),
            mono_start.elapsed().as_micros());
    }''')])
