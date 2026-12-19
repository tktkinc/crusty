//! Trusted test host. dyld already mapped the adjacent SDK library. The host
//! uses the same entry point contract in both versions of the platform.
use crusty_loader::{AppKey, CacheStatus, Image};
use std::io::{self, Read, Write};
unsafe extern "C" {
    fn platform_revision() -> u8;
    // Address only. The app calls through the version-specific signature.
    #[link_name = "dispatch"]
    static DISPATCH: u8;
}
fn receive() -> io::Result<Vec<u8>> {
    let mut header = [0; 4];
    io::stdin().read_exact(&mut header)?;
    let mut bytes = vec![0; u32::from_le_bytes(header) as usize];
    io::stdin().read_exact(&mut bytes)?;
    Ok(bytes)
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let revision = unsafe { platform_revision() };
    let mut source = [0; 32];
    io::stdin().read_exact(&mut source)?;
    let key = AppKey {
        platform: [revision; 32],
        source,
    };
    let mut cache = receive()?;
    let (image, status) = Image::load_cached(
        key,
        &mut cache,
        || {
            writeln!(io::stdout(), "build {revision}")?;
            io::stdout().flush()?;
            let bytes = receive()?;
            if bytes.is_empty() {
                return Err("app compilation failed".into());
            }
            Ok(bytes)
        },
        |name| (name == "dispatch").then_some((&raw const DISPATCH).cast()),
    )?;
    let entry = image.symbol("guest::start").ok_or("missing guest entry")?;
    // SAFETY: only the companion test's trusted fixture has this ABI.
    let start: extern "C-unwind" fn(i64) -> i64 = unsafe { std::mem::transmute(entry) };
    for n in [-1, 6, i64::MAX] {
        assert_eq!(start(n), n.wrapping_mul(7));
    }
    println!("result {} {}", start(6), cache.len());
    if status == CacheStatus::Rebuilt {
        io::stdout().write_all(&cache)?;
    }
    Ok(())
}
