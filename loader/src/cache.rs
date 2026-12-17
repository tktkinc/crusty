//! Compatibility of trusted app objects with a particular set of mapped libraries.
//! IDs come from the host. They do not authenticate native code.
use crate::{Image, Result};

pub use crate::app_key::AppKey;

/// The caller can persist the updated cache only when this returns Rebuilt.
#[derive(Debug, PartialEq, Eq)]
pub enum CacheStatus {
    Hit,
    Rebuilt,
}

impl Image {
    /// Rebind on every load. Recompile only on a missing/incompatible cache.
    /// The build callback must use the SDK and source snapshot named by key.
    /// Errors leave the previous bytes intact, with no fallback to stale code.
    /// An import or loader error on a matching object is reported to the host.
    pub fn load_cached(
        key: AppKey,
        cache: &mut Vec<u8>,
        build: impl FnOnce() -> Result<Vec<u8>>,
        resolve: impl FnMut(&str) -> Option<*const ()>,
    ) -> Result<(Self, CacheStatus)> {
        if let Some(bytes) = key.object(cache) {
            return Ok((Self::load(bytes, resolve)?, CacheStatus::Hit));
        }
        let obj = build()?;
        let image = Self::load(&obj, resolve)?;
        cache.clear();
        let header = key.header(obj.len());
        cache.reserve(header.len() + obj.len());
        cache.extend_from_slice(&header);
        cache.extend_from_slice(&obj);
        Ok((image, CacheStatus::Rebuilt))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const KEY: AppKey = AppKey {
        platform: [1; 32],
        source: [2; 32],
    };
    fn record() -> Vec<u8> {
        [KEY.header(1).as_slice(), &[42]].concat()
    }
    #[test]
    fn rejects_other_inputs_and_incomplete_records() {
        let mut cache = record();
        assert_eq!(KEY.object(&cache), Some(&[42][..]));
        for n in 0..cache.len() {
            assert_eq!(KEY.object(&cache[..n]), None);
        }
        assert!(
            AppKey {
                platform: [3; 32],
                ..KEY
            }
            .object(&cache)
            .is_none()
        );
        assert!(
            AppKey {
                source: [3; 32],
                ..KEY
            }
            .object(&cache)
            .is_none()
        );
        cache[7] += 1;
        assert!(KEY.object(&cache).is_none());
    }
    #[test]
    fn failed_rebuild_never_resolves_stale_imports_or_commits() {
        let mut cache = record();
        let new = AppKey {
            platform: [4; 32],
            ..KEY
        };
        for built in [Err("compile failed".into()), Ok(vec![9])] {
            assert!(
                Image::load_cached(new, &mut cache, || built, |_| panic!("stale object")).is_err()
            );
            assert_eq!(cache, record());
        }
    }
}
