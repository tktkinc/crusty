//! One shared pin per string occurrence in a reliable, trusted channel.
//! Only the two words cross the boundary. A failed enqueue drops the ticket.
//! After publication the queue owns the pin. A discarded entry must be
//! adopted and dropped just like a delivered one. Peer death needs channel
//! teardown or recovery of outstanding entries.
use tonic_string_pool::{Error, Pool, SharedString, StringRef, Text};

#[must_use]
pub struct Ticket(SharedString);

pub fn send(value: &SharedString) -> Ticket {
    Ticket(value.clone())
}

impl Ticket {
    pub fn words(&self) -> [u64; 2] {
        self.0.as_ref_id().words()
    }

    /// Commit only after securing a queue slot. No fallible steps may
    /// intervene before publishing the slot.
    #[must_use]
    pub fn publish(self) -> [u64; 2] {
        self.0.into_transit().words()
    }

    /// Immediate queue handoff for the two-mapping test.
    ///
    /// # Safety
    /// Both mappings must refer to the very same pool.
    pub unsafe fn receive(self, reader: &Pool) -> SharedString {
        // SAFETY: unique ticket, same pool, consumed immediately.
        unsafe { receive(self.publish(), reader) }
    }
}

/// # Safety
/// Consume a published queue entry exactly once on the receiving mapping
/// of the same pool. Never accept arbitrary or replayed words.
pub unsafe fn receive(words: [u64; 2], reader: &Pool) -> SharedString {
    // SAFETY: the trusted queue transfers one pin to this consumer.
    unsafe { reader.adopt_transit(StringRef::from_words(words)) }
}

/// # Safety
/// The pools must be matching writer/reader mappings.
pub unsafe fn check(writer: &Pool, reader: &Pool) {
    let value = writer.insert_str("λ🙂").unwrap();
    let id = value.as_ref_id();
    let failed = send(&value);
    assert_eq!(value.strong_count(), 2);
    drop(failed);
    assert_eq!(value.strong_count(), 1);
    let first = send(&value);
    assert_eq!(first.words(), id.words());
    let queued = first.publish();
    let discarded = send(&value).publish();
    let last = send(&value);
    assert_eq!(value.strong_count(), 4);
    drop(value);
    // SAFETY: each of the three tickets is consumed once on the same pool.
    let adopted = unsafe { receive(queued, reader) };
    assert!(adopted.belongs_to(reader));
    assert_eq!(adopted.strong_count(), 3);
    drop(unsafe { receive(discarded, reader) });
    let another = unsafe { last.receive(reader) };
    assert_eq!(adopted.strong_count(), 2);
    drop(another);
    assert_eq!(adopted.strong_count(), 1);
    assert_eq!(adopted.text(), Text::Utf16(&[0x3bb, 0xd83d, 0xde42]));
    drop(adopted);
    assert!(matches!(writer.retain(id), Err(Error::Stale)));
}
