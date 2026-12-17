//! A trusted host scopes this VFS to a single app and supplies an immutable
//! SDK identity. Only the host decides where or how to store these bytes.
use crate::{app_key::AppKey, service::line};
use serde_json::{Value, json};
use std::io::{self, Read, Write};

const CHECK: &str = ".crusty/compiler.cache";
const APP: &str = ".crusty/app.native";
const LIMIT: usize = 256 << 20;
const FORMAT: &[u8] =
    concat!("crusty-check-v1/aarch64-apple-darwin/", env!("CFG_VERSION")).as_bytes();

pub fn id(s: &str) -> Result<[u8; 32], String> {
    blake3::Hash::from_hex(s)
        .map(|h| *h.as_bytes())
        .map_err(|_| "expected a 64-digit hex ID".into())
}

fn answer() -> io::Result<Value> {
    let data = line()?.ok_or_else(|| io::Error::other("missing artifact response"))?;
    Ok(serde_json::from_slice(&data)?)
}

fn read_snapshot() -> io::Result<Option<Vec<u8>>> {
    println!("{}", json!({"read":CHECK,"binary":true}));
    io::stdout().flush()?;
    let reply = answer()?;
    if reply.is_null() {
        return Ok(None);
    }
    let n = reply["bytes"]
        .as_u64()
        .filter(|&n| n <= LIMIT as u64)
        .ok_or_else(|| io::Error::other("invalid cache length or larger than 256 MiB"))?;
    let mut record = vec![0; n as usize];
    io::stdin().lock().read_exact(&mut record)?;
    Ok(Some(record))
}

fn write(path: &str, parts: &[&[u8]]) -> io::Result<usize> {
    let n: usize = parts.iter().map(|p| p.len()).sum();
    if n > LIMIT {
        return Ok(0);
    }
    {
        let mut out = io::stdout().lock();
        writeln!(out, "{}", json!({"write":path,"bytes":n}))?;
        for part in parts {
            out.write_all(part)?;
        }
        out.flush()?;
    }
    match answer()?.as_bool() {
        Some(true) => Ok(n),
        Some(false) => Ok(0),
        None => Err(io::Error::other("expected boolean VFS write result")),
    }
}

// The checksum covers the format, SDK identity, lengths and all three opaque
// rustc buffers. It detects corruption, not a malicious cache provider.
fn checksum(platform: &[u8; 32], parts: &[&[u8]]) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    h.update(FORMAT);
    h.update(platform);
    for p in parts {
        h.update(p);
    }
    *h.finalize().as_bytes()
}

fn decode<'a>(platform: &[u8; 32], record: &'a [u8]) -> Option<[&'a [u8]; 3]> {
    let (hash, body) = record.split_at_checked(32)?;
    if hash != checksum(platform, &[body]) {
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

pub fn restore(platform: &[u8; 32]) -> io::Result<&'static str> {
    let Some(record) = read_snapshot()? else {
        return Ok("missing");
    };
    let Some(parts) = decode(platform, &record) else {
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
    pub fn save(self, object: &mut Vec<u8>, reply: &mut Value) -> io::Result<()> {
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
                let hash = checksum(&platform, &[&sizes, &dep, &query, &work]);
                write(CHECK, &[&hash, &sizes, &dep, &query, &work])?
            }
            Self::Native(key) => {
                let count = write(APP, &[&key.header(object.len()), object])?;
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
