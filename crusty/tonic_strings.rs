//! Trusted host adapter. The guest's ui crate has no dependency on std or Tonic.
use std::rc::Rc;
use tonic_string_pool::{Pool, SharedString, Text};
use ui::StringEncoding;

pub struct TonicStrings(pub Pool);

// The UI owns one shared pin. Local clones only touch the Rc.
#[derive(Clone)]
pub struct Lease {
    owner: Rc<SharedString>,
    encoding: StringEncoding,
}

impl Lease {
    pub fn owner(&self) -> &SharedString {
        &self.owner
    }
}

impl ui::StringPool for TonicStrings {
    type Lease = Lease;
    type Error = tonic_string_pool::Error;
    fn insert(&self, value: &str) -> Result<Lease, Self::Error> {
        let owner = self.0.insert_str(value)?;
        let encoding = if owner.as_ref_id().is_utf16() {
            StringEncoding::Utf16
        } else {
            StringEncoding::Latin1
        };
        Ok(Lease {
            owner: Rc::new(owner),
            encoding,
        })
    }
    fn insert_utf8(&self, value: &str) -> Result<Lease, Self::Error> {
        // Tonic has narrow and wide buffers. The separate UI tag distinguishes
        // UTF-8 from Latin-1. Never send these untagged words to a V8 reader.
        let owner = self.0.insert(Text::Latin1(value.as_bytes()))?;
        Ok(Lease {
            owner: Rc::new(owner),
            encoding: StringEncoding::Utf8,
        })
    }
    fn view_utf8(lease: &Lease) -> &str {
        assert_eq!(lease.encoding, StringEncoding::Utf8);
        let Text::Latin1(bytes) = lease.owner.text() else {
            unreachable!()
        };
        // SAFETY: only insert_utf8 creates this tag, from a valid str. The
        // trusted pool keeps the exact bytes immutable while the lease lives.
        unsafe { std::str::from_utf8_unchecked(bytes) }
    }
    fn owns(&self, lease: &Lease) -> bool {
        lease.owner.belongs_to(&self.0)
    }
    fn encoding(lease: &Lease) -> StringEncoding {
        lease.encoding
    }
    fn reference(lease: &Self::Lease) -> ui::StringRef {
        lease.owner.as_ref_id().words()
    }
}
