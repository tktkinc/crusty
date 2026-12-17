"""Teach the pinned compiler copy to read packed, trusted SDK metadata."""
import sys
from pathlib import Path
root=Path(sys.argv[1])/'compiler/rustc_metadata'
manifest=root/'Cargo.toml'
s=manifest.read_text()
if 'zstd =' not in s:
    manifest.write_text(s.replace('[dependencies]', '[dependencies]\nzstd = { version = "=0.13.6", default-features = false }'))
p=root/'src/locator.rs'
s=p.read_text()
# All sessions in a process use one immutable SDK, target and extern set.
# Retain only the backing bytes. Rustc's decoded types belong to each session.
if 'CRUSTY_SHARED_SDK' not in s:
    end = '    Ok(slice_owned(mmap, Deref::deref))'
    assert s.count(end) == 1
    # Replace the old three-entry packed metadata cache in existing build trees.
    i = s.find('    if mmap.starts_with(b"CRUSTY01")')
    if i >= 0:
        s = s[:i] + s[s.index(end):]
    s = s.replace(end, '''    if mmap.starts_with(b"CRUSTY01") {
        let fail = || MetadataError::LoadFailure(format!("bad packed metadata: {}",filename.display()));
        let len = u64::from_le_bytes(mmap.get(8..16).ok_or_else(fail)?.try_into().unwrap());
        if len > 128 << 20 { return Err(fail()); }
        let data = zstd::bulk::decompress(&mmap[16..],len as usize).map_err(|_|fail())?;
        if data.len()!=len as usize { return Err(fail()); }
        return Ok(slice_owned(data, |b| b.as_slice()));
    }
''' + end)
    start = '    if !filename.exists() {\n        return Err(MetadataError::NotPresent(filename));\n    }\n    let raw_bytes = match flavor {'
    finish = '    let Ok(blob) = MetadataBlob::new(raw_bytes) else {'
    assert s.count(start) == s.count(finish) == 1
    s = s.replace(start, '''    // CRUSTY_SHARED_SDK
    static SDK: std::sync::Mutex<std::collections::BTreeMap<std::path::PathBuf, OwnedSlice>> =
        std::sync::Mutex::new(std::collections::BTreeMap::new());
    let shared = matches!(flavor, CrateFlavor::Rmeta | CrateFlavor::Rlib);
    let cached = if shared { SDK.lock().unwrap().get(filename).cloned() } else { None };
    let raw_bytes = if let Some(bytes) = cached { bytes } else {
''' + start.replace('let raw_bytes', 'let loaded'))
    s = s.replace(finish, '''        if shared {
            SDK.lock().unwrap().entry(filename.to_owned()).or_insert(loaded).clone()
        } else {
            loaded
        }
    };
''' + finish)
    p.write_text(s)

# Two cold workers must not both decompress core. Hold the lock only for
# lookup and first load. Readers use immutable OwnedSlice clones afterwards.
s = p.read_text()
if 'let mut sdk_guard' not in s:
    s = s.replace('let cached = if shared { SDK.lock().unwrap().get(filename).cloned() } else { None };',
                  '''let mut sdk_guard = shared.then(|| SDK.lock().unwrap());
    let cached = sdk_guard.as_ref().and_then(|sdk| sdk.get(filename).cloned());''')
    s = s.replace('SDK.lock().unwrap().entry(filename.to_owned()).or_insert(loaded).clone()',
                  'sdk_guard.as_mut().unwrap().entry(filename.to_owned()).or_insert(loaded).clone()')
    p.write_text(s.replace('    let Ok(blob) = MetadataBlob::new(raw_bytes) else {',
                           '    drop(sdk_guard);\n    let Ok(blob) = MetadataBlob::new(raw_bytes) else {'))
