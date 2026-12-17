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
needle='    Ok(slice_owned(mmap, Deref::deref))'
if 'CRUSTY01' not in s:
    assert s.count(needle)==1
    p.write_text(s.replace(needle,'''    if mmap.starts_with(b"CRUSTY01") {
        use std::sync::{Mutex,Arc};
        // The host pins a read-only sysroot for the lifetime of the worker.
        // Cache just core, alloc and compiler_builtins, keyed by the full path.
        type Entry = (std::path::PathBuf, Arc<Vec<u8>>);
        static SDK: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
        let mut cache = SDK.lock().unwrap();
        let fail = || MetadataError::LoadFailure(format!("bad packed metadata: {}",filename.display()));
        let len = u64::from_le_bytes(mmap.get(8..16).ok_or_else(fail)?.try_into().unwrap());
        if len > 128 << 20 { return Err(fail()); }
        let data = if let Some((_,data)) = cache.iter().find(|(path,_)| path==filename) {
            data.clone()
        } else {
            let data = zstd::bulk::decompress(&mmap[16..],len as usize).map_err(|_|fail())?;
            if data.len()!=len as usize { return Err(fail()); }
            let data=Arc::new(data);
            if cache.len()==3 {cache.remove(0);}
            cache.push((filename.to_owned(),data.clone()));
            data
        };
        return Ok(slice_owned(data, |b| b.as_slice()));
    }
'''+needle))
