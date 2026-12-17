/// Sorted Mach-O units, each prefixed by its little-endian u64 length.
pub const BUNDLE: &[u8; 8] = b"CRCGU001";
// Format revision and target. Native object bytes follow the two 32-byte IDs
// and an exact little-endian payload length. No addresses survive a reload.
const MAGIC: &[u8; 8] = b"CRMA64\0\x01";
const HEADER: usize = MAGIC.len() + 32 + 32 + 8;

/// The host identifies a whole compatible SDK (including compiler, target,
/// library metadata and runtime ABI) and a snapshot of all app inputs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AppKey {
    pub platform: [u8; 32],
    pub source: [u8; 32],
}

impl AppKey {
    pub(crate) fn header(self, len: usize) -> [u8; HEADER] {
        let mut bytes = [0; HEADER];
        bytes[..8].copy_from_slice(MAGIC);
        bytes[8..40].copy_from_slice(&self.platform);
        bytes[40..72].copy_from_slice(&self.source);
        bytes[72..].copy_from_slice(&(len as u64).to_le_bytes());
        bytes
    }

    pub fn object(self, cache: &[u8]) -> Option<&[u8]> {
        let payload = cache.get(HEADER..)?;
        (!payload.is_empty() && cache.starts_with(&self.header(payload.len()))).then_some(payload)
    }
}
