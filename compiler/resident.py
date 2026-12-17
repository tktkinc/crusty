"""Adapt only the staged compiler. One compiler invocation at a time per service."""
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
// Only the serial project service selects JSON diagnostics.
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
