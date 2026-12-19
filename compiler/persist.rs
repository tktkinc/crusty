//! A trusted host routes each VFS callback to its project and supplies an immutable
//! SDK identity. Only the host decides where or how to store these bytes.
use crate::{
    app_key::AppKey,
    service::{Remote, tagged},
};
use serde_json::{Value, json};
use std::io::{self, Read, Write};

const CHECK: &str = ".crusty/compiler.cache";
const BUILD: &str = ".crusty/build.cache";
const APP: &str = ".crusty/app.native";
pub(crate) const LIMIT: usize = 256 << 20;
const FORMAT: &[u8] =
    concat!("crusty-check-v2-unwind/aarch64-apple-darwin/", env!("CFG_VERSION")).as_bytes();

pub fn id(s: &str) -> Result<[u8; 32], String> {
    blake3::Hash::from_hex(s)
        .map(|h| *h.as_bytes())
        .map_err(|_| "expected a 64-digit hex ID".into())
}

fn read_snapshot(remote: &Remote, path: &str) -> io::Result<Option<Vec<u8>>> {
    println!(
        "{}",
        tagged(remote.id.as_deref(), json!({"read":path,"binary":true}))
    );
    io::stdout().flush()?;
    let answer = remote.answer()?;
    let reply = answer.value;
    if reply.is_null() {
        return Ok(None);
    }
    let n = reply["bytes"]
        .as_u64()
        .filter(|&n| n <= LIMIT as u64)
        .ok_or_else(|| io::Error::other("invalid cache length or larger than 256 MiB"))?;
    if n == 0 || !answer.bytes.is_empty() {
        return Ok(Some(answer.bytes));
    }
    let mut record = vec![0; n as usize];
    io::stdin().lock().read_exact(&mut record)?;
    Ok(Some(record))
}

fn write(remote: &Remote, path: &str, parts: &[&[u8]]) -> io::Result<usize> {
    let n: usize = parts.iter().map(|p| p.len()).sum();
    if n > LIMIT {
        return Ok(0);
    }
    {
        let mut out = io::stdout().lock();
        writeln!(
            out,
            "{}",
            tagged(remote.id.as_deref(), json!({"write":path,"bytes":n}))
        )?;
        for part in parts {
            out.write_all(part)?;
        }
        out.flush()?;
    }
    match remote.answer()?.value.as_bool() {
        Some(true) => Ok(n),
        Some(false) => Ok(0),
        None => Err(io::Error::other("expected boolean VFS write result")),
    }
}

// The checksum covers the format, SDK identity, lengths and all three opaque
// rustc buffers. It detects corruption, not a malicious cache provider.
fn checksum(project: Option<&str>, platform: &[u8; 32], parts: &[&[u8]]) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    h.update(FORMAT);
    if let Some(id) = project {
        h.update(b"/project/");
        h.update(&(id.len() as u64).to_le_bytes());
        h.update(id.as_bytes());
    }
    h.update(platform);
    for p in parts {
        h.update(p);
    }
    *h.finalize().as_bytes()
}

fn decode<'a>(
    project: Option<&str>,
    platform: &[u8; 32],
    record: &'a [u8],
) -> Option<[&'a [u8]; 3]> {
    let (hash, body) = record.split_at_checked(32)?;
    if hash != checksum(project, platform, &[body]) {
        return None;
    }
    let (sizes, mut rest) = body.split_at_checked(24)?;
    let mut files = [&[][..]; 3];
    for (file, n) in files.iter_mut().zip(sizes.chunks_exact(8)) {
        let n = usize::try_from(u64::from_le_bytes(n.try_into().ok()?)).ok()?;
        (*file, rest) = rest.split_at_checked(n)?;
        if !file.starts_with(b"RSIC") {
            return None;
        }
    }
    rest.is_empty().then_some(files)
}

pub fn restore(platform: &[u8; 32], remote: &Remote) -> io::Result<&'static str> {
    let Some(record) = read_snapshot(remote, CHECK)? else {
        return Ok("missing");
    };
    let Some(parts) = decode(remote.id.as_deref(), platform, &record) else {
        return Ok("discarded");
    };
    rustc_incremental::crusty_restore(parts)?;
    Ok("restored")
}

pub enum Save {
    None,
    Snapshot([u8; 32]),
    Native(AppKey),
}
impl Save {
    pub fn parse(request: &Value, platform: Option<[u8; 32]>) -> Result<Self, String> {
        let persist = match request.get("persist") {
            None => false,
            Some(v) => v.as_bool().ok_or("persist must be a boolean")?,
        };
        if request.get("source_id").is_some() && !(persist && request["op"] == "build") {
            return Err("source_id requires a persistent build".into());
        }
        if !persist {
            return Ok(Self::None);
        }
        let platform = platform.ok_or("persist requires serve --platform-id")?;
        if request["op"] == "check" {
            return Ok(Self::Snapshot(platform));
        }
        let source = id(request["source_id"]
            .as_str()
            .ok_or("persistent build requires source_id")?)?;
        Ok(Self::Native(AppKey { platform, source }))
    }
    pub fn save(self, object: &mut Vec<u8>, reply: &mut Value, remote: &Remote) -> io::Result<()> {
        let n = match self {
            Self::None => return Ok(()),
            Self::Snapshot(platform) => {
                let [dep, query, work] = rustc_incremental::crusty_snapshot()
                    .ok_or_else(|| io::Error::other("no successful snapshot"))?;
                let mut sizes = [0; 24];
                for (slot, n) in sizes
                    .chunks_exact_mut(8)
                    .zip([dep.len(), query.len(), work.len()])
                {
                    slot.copy_from_slice(&(n as u64).to_le_bytes());
                }
                let hash = checksum(
                    remote.id.as_deref(),
                    &remote.cache_id(platform),
                    &[&sizes, &dep, &query, &work],
                );
                write(remote, CHECK, &[&hash, &sizes, &dep, &query, &work])?
            }
            Self::Native(key) => {
                if crate::build_graph() {
                    let n = save_build(&remote.cache_id(key.platform), remote)?;
                    reply["build_cache_bytes"] = json!(n);
                    if n == 0 {
                        reply["ok"] = json!(false);
                        reply["error"] = json!("build cache write rejected or exceeds 256 MiB");
                        object.clear();
                        return Ok(());
                    }
                }
                let count = write(remote, APP, &[&key.header(object.len()), object])?;
                object.clear();
                count
            }
        };
        reply["written_bytes"] = json!(n);
        if n == 0 {
            reply["ok"] = json!(false);
            reply["error"] = json!("artifact write rejected or exceeds 256 MiB");
        }
        Ok(())
    }
}

// The complete native graph and its exact matching objects form one checkpoint.
// Never restore an object independently of rustc's dependency tracking.
const BUILD_VERSION: &[u8] = b"crusty-build-v2-unwind";

fn save_build(platform: &[u8; 32], remote: &Remote) -> io::Result<usize> {
    let graph = rustc_incremental::crusty_snapshot()
        .ok_or_else(|| io::Error::other("missing build graph"))?;
    let objects = rustc_incremental::crusty_objects();
    // Borrow the large graph and object buffers directly. Only pack the
    // small Cranelift entries, avoiding thousands of short writes to the VFS.
    let mut fields: Vec<&[u8]> = graph.iter().map(|m| &m[..]).collect();
    for (name, data) in &objects {
        fields.extend([name.as_bytes(), &data[..]]);
    }
    fields.push(&[]);
    let sizes: Vec<_> = fields
        .iter()
        .map(|v| (v.len() as u64).to_le_bytes())
        .collect();
    let mut functions = Vec::new();
    rustc_codegen_cranelift::native_cache::export(|key, data| {
        for value in [key, data] {
            functions.extend_from_slice(&(value.len() as u64).to_le_bytes());
            functions.extend_from_slice(value);
        }
    });
    let units = build_units();
    let mut parts: Vec<&[u8]> = vec![BUILD_VERSION, &units];
    for (len, data) in sizes.iter().zip(fields) {
        parts.push(len);
        parts.push(data);
    }
    parts.push(&functions);
    let hash = checksum(remote.id.as_deref(), platform, &parts);
    parts[0] = &hash;
    write(remote, BUILD, &parts)
}

fn build_units() -> [u8; 8] {
    (*rustc_codegen_cranelift::native_cache::BUILD_UNITS
        .get()
        .unwrap() as u64)
        .to_le_bytes()
}

fn field<'a>(bytes: &mut &'a [u8]) -> Option<&'a [u8]> {
    let (size, payload) = bytes.split_at_checked(8)?;
    let n = usize::try_from(u64::from_le_bytes(size.try_into().ok()?)).ok()?;
    let (value, rest) = payload.split_at_checked(n)?;
    *bytes = rest;
    Some(value)
}

struct BuildSnapshot<'a> {
    graph: [&'a [u8]; 3],
    objects: Vec<(&'a str, &'a [u8])>,
    functions: Vec<(&'a [u8], &'a [u8])>,
}

fn decode_build<'a>(
    record: &'a [u8],
    platform: &[u8; 32],
    project: Option<&str>,
) -> Option<BuildSnapshot<'a>> {
    let (hash, mut data) = record.split_at_checked(32)?;
    if hash != checksum(project, platform, &[BUILD_VERSION, data]) {
        return None;
    }
    data = data.strip_prefix(&build_units())?;
    let graph = [field(&mut data)?, field(&mut data)?, field(&mut data)?];
    if !graph.iter().all(|p| p.starts_with(b"RSIC")) {
        return None;
    }
    let mut objects = Vec::new();
    loop {
        let name = std::str::from_utf8(field(&mut data)?).ok()?;
        if name.is_empty() {
            break;
        }
        let object = field(&mut data)?;
        if !name.starts_with("cgu-")
            || !object.starts_with(&[0xcf, 0xfa, 0xed, 0xfe])
            || objects.len() >= 256
        {
            return None;
        }
        objects.push((name, object));
    }
    if objects.is_empty() {
        return None;
    }
    let mut functions = Vec::new();
    while !data.is_empty() {
        if functions.len() >= 4096 {
            return None;
        }
        functions.push((field(&mut data)?, field(&mut data)?));
    }
    Some(BuildSnapshot {
        graph,
        objects,
        functions,
    })
}

pub fn restore_build(platform: &[u8; 32], remote: &Remote) -> io::Result<&'static str> {
    let Some(record) = read_snapshot(remote, BUILD)? else {
        return Ok("missing");
    };
    let Some(snapshot) = decode_build(&record, platform, remote.id.as_deref()) else {
        return Ok("discarded");
    };
    rustc_incremental::crusty_restore(snapshot.graph)?;
    for (name, data) in snapshot.objects {
        rustc_incremental::crusty_import(name, data)?;
    }
    for (key, data) in snapshot.functions {
        rustc_codegen_cranelift::native_cache::import(key, data);
    }
    Ok("restored")
}
