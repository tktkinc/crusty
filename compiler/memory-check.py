"""Apply once to the pinned compiler source copy in the memcheck build tree."""
from pathlib import Path
import sys
root=Path(sys.argv[1])/'compiler'
def patch(file,*edits):
    path=root/file
    src=path.read_text()
    if '// TONIC_MEMCHECK' in src:return
    for a,b in edits:
        assert src.count(a)==1,(file,a)
        src=src.replace(a,b)
    path.write_text(src+'\n// TONIC_MEMCHECK\n')

patch('rustc_serialize/src/opaque.rs',
('    file: File,','''    file: Option<File>,
    memory: Vec<u8>,
    publish: Option<fn(&Path, Vec<u8>)>,'''),
('            file,','''            file: Some(file),
            memory: Vec::new(),
            publish: None,'''),
('    pub fn with_flush_strategy', '''    /// Collect the same encoded stream in process for a single worker.
    pub fn in_memory(path: &Path, publish: fn(&Path, Vec<u8>)) -> Self {
        Self {
            buf: vec![0u8; BUF_SIZE].into_boxed_slice().try_into().unwrap(),
            path: path.to_owned(), buffered: 0, flushed: 0,
            file: None, memory: Vec::new(), publish: Some(publish),
            res: Ok(()), flush_strategy: None,
            #[cfg(debug_assertions)]
            finished: false,
        }
    }

    pub fn with_flush_strategy'''),
('self.res = self.file.write_all(&self.buf[..self.buffered]);','''if let Some(file) = &mut self.file {
                self.res = file.write_all(&self.buf[..self.buffered]);
            } else { self.memory.extend_from_slice(&self.buf[..self.buffered]); }'''),
('        &self.file\n','        self.file.as_ref().expect("not a file-backed stream")\n'),
('self.res = self.file.write_all(buf);','''if let Some(file) = &mut self.file {
                    self.res = file.write_all(buf);
                } else { self.memory.extend_from_slice(buf); }'''),
('        match std::mem::replace(&mut self.res, Ok(())) {','''        if let Some(publish) = self.publish.take() {
            publish(&self.path, std::mem::take(&mut self.memory));
        }
        match std::mem::replace(&mut self.res, Ok(())) {'''))
patch('rustc_data_structures/src/flock.rs',
('    _lock_file: Lock,','    _lock_file: Option<Lock>,'),
('impl LockedDir {','''impl LockedDir {
    /// A virtual directory used only by the in-process query cache.
    pub fn virtual_dir(dir: PathBuf) -> Self { Self { dir, _lock_file: None } }
'''),
('_lock_file: Lock::try_lock(lock_file, create, exclusive)?','_lock_file: Some(Lock::try_lock(lock_file, create, exclusive)?)'))
patch('rustc_metadata/src/rmeta/encoder.rs',('pub struct EncodedMetadata {','#[derive(Default)]\npub struct EncodedMetadata {'))
base='rustc_incremental/src/persist/'
patch(base+'file_format.rs',
('/// The first few bytes', '''// One fixed crate per serial compact worker. Readers take ownership
// of the last successful snapshot. A failed check ends this worker.
type Snapshot = std::collections::BTreeMap<String, Mmap>;
static PREVIOUS: std::sync::Mutex<Snapshot> = std::sync::Mutex::new(Snapshot::new());
static STAGED: std::sync::Mutex<Snapshot> = std::sync::Mutex::new(Snapshot::new());

pub(super) fn memory(sess: &Session) -> bool {
    sess.opts.incremental.as_deref() == Some(Path::new("@tonic-ram"))
        && !sess.opts.output_types.should_codegen()
}

pub(super) fn has_previous() -> bool {
    !PREVIOUS.lock().unwrap().is_empty()
}

pub(super) fn stage(path: &Path, data: Vec<u8>) {
    let mut map = rustc_data_structures::memmap::MmapMut::map_anon(data.len()).unwrap();
    map.copy_from_slice(&data);
    let key = path.file_name().unwrap().to_str().unwrap();
    let key = if key == "dep-graph.part.bin" { "dep-graph.bin" } else { key };
    assert!(STAGED.lock().unwrap().insert(key.to_owned(), map.make_read_only().unwrap()).is_none());
}

pub(super) fn commit() {
    let mut staged = STAGED.lock().unwrap();
    for name in ["dep-graph.bin","query-cache.bin","work-products.bin"] {
        assert!(staged.contains_key(name), "missing {name}");
    }
    if env::var_os("TONIC_CACHE_STATS").is_some() {
        eprintln!("cache bytes {}",staged.values().map(|m|m.len()).sum::<usize>());
    }
    *PREVIOUS.lock().unwrap() = std::mem::take(&mut *staged);
}

/// The first few bytes'''),
('    // Delete the old file, if any.', '''    if memory(sess) {
        let mut encoder = FileEncoder::in_memory(&path_buf, stage);
        write_file_header(&mut encoder, sess);
        encode(encoder).unwrap();
        return;
    }
    // Delete the old file, if any.'''),
('    let file = fs::File::open(path)', '''    let mmap = if memory(sess) {
        PREVIOUS.lock().unwrap().remove(path.file_name().unwrap().to_str().unwrap())
            .ok_or(OpenFileError::NotFoundOrHeaderMismatch)?
    } else {
    let file = fs::File::open(path)'''),
('    let mmap = unsafe { Mmap::map(file) }?;', '    unsafe { Mmap::map(file) }?\n    };'))
patch(base+'fs.rs',
('    let _timer = sess.timer("incr_comp_prepare_session_directory");','''    if super::file_format::memory(sess) {
        let dir = || flock::LockedDir::virtual_dir("@tonic-ram".into());
        return IncrCompSession::new(super::file_format::has_previous().then(dir),dir());
    }
    let _timer = sess.timer("incr_comp_prepare_session_directory");'''),
('    let mut incr_comp_session = incr_comp_session.unwrap();','''    if super::file_format::memory(sess) {
        super::file_format::commit();
        return;
    }
    let mut incr_comp_session = incr_comp_session.unwrap();'''),
('    if let Some(old_incr_comp_session_dir) = incr_comp_session.old_session_directory.take() {','''    if super::file_format::memory(sess) {
        incr_comp_session.old_session_directory = None;
        return;
    }
    if let Some(old_incr_comp_session_dir) = incr_comp_session.old_session_directory.take() {'''))
patch(base+'load.rs',
('        if let Err(e) = garbage_collect_session_directories', '''        if file_format::memory(sess) { return; }
        if let Err(e) = garbage_collect_session_directories'''),
('    let mut encoder = FileEncoder::new(&path_buf).unwrap_or_else(|err| {','''    let mut encoder = if file_format::memory(sess) {
        FileEncoder::in_memory(&path_buf, file_format::stage)
    } else { FileEncoder::new(&path_buf).unwrap_or_else(|err| {'''),
('    });\n\n    file_format::write_file_header', '    }) };\n\n    file_format::write_file_header'))
patch(base+'save.rs',
('                    if let Err(err) = fs::rename(','''                    if file_format::memory(sess) { return; }
                    if let Err(err) = fs::rename('''))
