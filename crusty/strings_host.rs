//! Native integration test only. Map the same storage at distinct addresses.
#![feature(rustc_private)]
extern crate libc;
mod tonic_strings;
mod transfer;
use std::{fs::File, os::fd::AsRawFd, ptr::NonNull};
use tonic_string_pool::{Error, Pool, StringRef, Text, counter_bytes};
use tonic_strings::TonicStrings;
use ui::{Change, Root, SharedBatch, SharedQueue, StringEncoding, UiString};
const BYTES: usize = 65536;
struct Mapping(NonNull<u8>);
impl Mapping {
    fn new(file: &File, write: bool) -> Self {
        let prot = if write {
            libc::PROT_READ | libc::PROT_WRITE
        } else {
            libc::PROT_READ
        };
        // SAFETY: test files have BYTES bytes, remain open, and are never truncated.
        let p = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                BYTES,
                prot,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                0,
            )
        };
        assert_ne!(p, libc::MAP_FAILED);
        Self(NonNull::new(p.cast()).unwrap())
    }
}
impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: the mapping has one owner and outlives all pool references.
        unsafe {
            libc::munmap(self.0.as_ptr().cast(), BYTES);
        }
    }
}
fn storage(name: &str) -> File {
    let file = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(name)
        .unwrap();
    file.set_len(BYTES as u64).unwrap();
    file
}
fn main() {
    let chars = storage("chars");
    let counters = storage("counts");
    let src = Mapping::new(&chars, true);
    let dst = Mapping::new(&chars, false);
    let a = Mapping::new(&counters, true);
    let b = Mapping::new(&counters, true);
    assert_ne!(src.0, dst.0);
    // SAFETY: fresh zeroed page-aligned mappings, disjoint characters and
    // atomic counts, exactly one allocator. All pools/leases drop before maps.
    let (writer, reader) = unsafe {
        let attach = |data: &Mapping, counts: &Mapping, alloc| {
            Pool::from_mappings(data.0, BYTES, counts.0, counter_bytes(BYTES), alloc).unwrap()
        };
        (attach(&src, &a, true), attach(&dst, &b, false))
    };
    // SAFETY: the two mappings refer to the same pool.
    unsafe { transfer::check(&writer, &reader) };
    let mut root = Root::new(SharedQueue::new(TonicStrings(writer.clone())));
    let local = UiString::from("Café 🙂");
    let before = local.read();
    root.render(guest::label(local.clone()));
    assert!(!local.is_shared());
    let mut sent = SharedBatch::default();
    root.renderer_mut().pull_batch(&mut sent).unwrap();
    let (Change::Create { id, .. }, fields) = sent.operations().next().unwrap() else {
        panic!()
    };
    let id = *id;
    let fields: Vec<_> = fields.collect();
    assert_eq!(fields.len(), 2);
    assert_eq!(fields[0].encoding, StringEncoding::Utf8);
    assert_eq!(fields[1].encoding, StringEncoding::Utf16);
    let first = StringRef::from_words(fields[0].value.unwrap());
    assert!(local.is_shared());
    let after = local.read();
    assert_eq!(&*before, &*after);
    assert_ne!(before.as_ptr(), after.as_ptr());
    assert_eq!(
        after.as_ptr(),
        src.0.as_ptr().wrapping_add(first.offset as usize)
    );
    assert_eq!(sent.pins()[0].owner().strong_count(), 1);
    let tickets: Vec<_> = sent
        .pins()
        .iter()
        .zip(&fields)
        .map(|(pin, field)| {
            let ticket = transfer::send(pin.owner());
            assert_eq!(ticket.words(), field.value.unwrap());
            ticket
        })
        .collect();
    let [title, hint]: [_; 2] = tickets.try_into().ok().unwrap();
    sent.clear();
    // SAFETY: each ticket is consumed once on the matching reader mapping.
    let (title, hint) = unsafe { (title.receive(&reader), hint.receive(&reader)) };
    assert_eq!(title.strong_count(), 2);
    let Text::Latin1(bytes) = title.text() else {
        panic!()
    };
    assert_eq!(
        bytes.as_ptr(),
        dst.0.as_ptr().wrapping_add(first.offset as usize)
    );
    assert_eq!(std::str::from_utf8(bytes).unwrap(), &*after);
    assert_eq!(hint.text(), Text::Utf16(&[0x3bb, 0xd83d, 0xde42]));
    for i in 1..=100 {
        root.renderer_mut()
            .set::<guest::Label>(id, |p| p.title = format!("Count {i}").into())
            .unwrap();
    }
    assert_eq!(writer.live_count(), 2);
    root.renderer_mut().pull_batch(&mut sent).unwrap();
    let mut ops = sent.operations();
    let (Change::Update { .. }, mut fields) = ops.next().unwrap() else {
        panic!()
    };
    let field = fields.next().unwrap();
    assert_eq!(field.index, 0);
    assert!(fields.next().is_none() && ops.next().is_none());
    let last = StringRef::from_words(field.value.unwrap());
    drop(fields);
    drop(ops);
    assert_eq!(field.encoding, StringEncoding::Utf8);
    let ticket = transfer::send(sent.pins()[0].owner());
    assert_eq!(ticket.words(), last.words());
    let words = ticket.publish();
    sent.clear();
    assert_eq!(writer.live_count(), 3);
    drop((title, hint));
    assert_eq!(&*local.read(), "Café 🙂");
    drop(local);
    assert_eq!(&*after, "Café 🙂");
    drop(after);
    // The reconciler still owns the initial props until unmount.

    root.unmount();
    root.renderer_mut()
        .pull_batch(&mut SharedBatch::default())
        .unwrap();
    assert!(matches!(reader.retain(first), Err(Error::Stale)));
    assert_eq!(writer.live_count(), 1);
    // SAFETY: one queued reference, consumed once on its matching mapping.
    let received = unsafe { transfer::receive(words, &reader) };
    assert_eq!(received.strong_count(), 1);
    assert_eq!(received.text(), Text::Latin1(b"Count 100"));
    drop(received);
    assert_eq!(writer.live_count(), 0);
    assert!(matches!(reader.retain(last), Err(Error::Stale)));
    println!(
        "Crusty guest and Tonic pool passed: shared UTF-8 pointer, UTF-16 fallback, 100 writes -> one transferred reference, zero live slots without batch acknowledgement."
    );
}
