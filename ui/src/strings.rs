//! Promote only the string fields selected for a host operation. The host
//! supplies one pool per channel. No raw pointers cross the channel.
use crate::{Change, HostProps, MutationQueue, NodeId, Renderer, SetError};
use alloc::{boxed::Box, collections::BTreeMap, rc::Rc, string::String, sync::Arc, vec::Vec};
use core::{any::Any, cell::RefCell, fmt, ops::Deref};

/// Two opaque words in the channel's string table. Copying these words
/// does not retain the range. The sender reserves a separate lease per transmitted value.
pub type StringRef = [u64; 2];

pub trait StringPool {
    /// Cloning a lease pins the allocation. Dropping it releases that pin.
    type Lease: Clone + 'static;
    type Error;
    fn insert(&self, value: &str) -> Result<Self::Lease, Self::Error>;
    /// Preserve these exact bytes. `view_utf8` must borrow the published storage.
    fn insert_utf8(&self, value: &str) -> Result<Self::Lease, Self::Error> {
        self.insert(value)
    }
    fn view_utf8(lease: &Self::Lease) -> &str;
    fn owns(&self, lease: &Self::Lease) -> bool;
    fn encoding(_lease: &Self::Lease) -> StringEncoding {
        StringEncoding::Utf8
    }
    fn reference(lease: &Self::Lease) -> StringRef;
}

/// The transport must send this tag alongside the pool reference. Some
/// pools only distinguish narrow and wide units in the descriptor itself.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StringEncoding {
    Utf8,
    Latin1,
    Utf16,
}

/// A value already in app state and every clone observe a successful
/// promotion together. Content is immutable, only its backing changes.
#[derive(Clone)]
pub struct UiString(Rc<RefCell<UiStr>>);

/// An immutable snapshot that can span a pull without blocking promotion.
#[derive(Clone)]
pub struct UiStr(Rc<dyn Backing>);

trait Backing {
    fn text(&self) -> &str;
    fn lease(&self) -> Option<&dyn Any> {
        None
    }
}
impl Backing for String {
    fn text(&self) -> &str {
        self
    }
}
struct Published<P: StringPool>(P::Lease);
impl<P: StringPool> Backing for Published<P> {
    fn text(&self) -> &str {
        P::view_utf8(&self.0)
    }
    fn lease(&self) -> Option<&dyn Any> {
        Some(&self.0)
    }
}

impl Deref for UiStr {
    type Target = str;
    fn deref(&self) -> &str {
        self.0.text()
    }
}
impl From<String> for UiString {
    fn from(value: String) -> Self {
        Self(Rc::new(RefCell::new(UiStr(Rc::new(value)))))
    }
}
impl From<&str> for UiString {
    fn from(value: &str) -> Self {
        Self::from(String::from(value))
    }
}
impl UiString {
    pub fn read(&self) -> UiStr {
        self.0.borrow().clone()
    }
    pub fn is_shared(&self) -> bool {
        self.0.borrow().0.lease().is_some()
    }
}
impl PartialEq for UiString {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0) || *self.read() == *other.read()
    }
}
impl Eq for UiString {}
impl fmt::Display for UiString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.read())
    }
}
impl fmt::Debug for UiString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&*self.read(), f)
    }
}

pub enum StringSource<'a> {
    Ui(&'a UiString),
    Borrowed(&'a str),
}

// The keys identify handles, not character data. The map owns the handles
// until commit, so a key cannot be recycled during staging.
type Promotions<L> = BTreeMap<*const RefCell<UiStr>, (UiString, L)>;
fn stage_string<P: StringPool>(
    pool: &P,
    source: StringSource<'_>,
    pending: &mut Promotions<P::Lease>,
) -> Result<P::Lease, P::Error> {
    let text = match source {
        StringSource::Borrowed(s) => return pool.insert(s),
        StringSource::Ui(text) => text,
    };
    let current = text.read();
    if let Some(lease) = current
        .0
        .lease()
        .and_then(|l| l.downcast_ref::<P::Lease>())
        .filter(|l| pool.owns(l))
    {
        return Ok(lease.clone());
    }
    let key = Rc::as_ptr(&text.0);
    if let Some((_, lease)) = pending.get(&key) {
        return Ok(lease.clone());
    }
    let lease = pool.insert_utf8(&current)?;
    pending.insert(key, (text.clone(), lease.clone()));
    Ok(lease)
}

/// One changed string attribute. None clears a nullable prop. Empty text
/// has a real descriptor and is distinct from a clear.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StringField {
    pub index: u8,
    pub value: Option<StringRef>,
    /// Ignored for a clear.
    pub encoding: StringEncoding,
}

/// Host snapshots and pins are local inputs to the platform encoder.
pub struct SharedBatch<L> {
    ops: Vec<Change>,
    fields: Vec<(usize, StringField)>,
    pins: Vec<L>,
}
impl<L> Default for SharedBatch<L> {
    fn default() -> Self {
        Self {
            ops: Vec::new(),
            fields: Vec::new(),
            pins: Vec::new(),
        }
    }
}
impl<L> SharedBatch<L> {
    pub fn operations(
        &self,
    ) -> impl Iterator<Item = (&Change, impl Iterator<Item = StringField> + '_)> {
        let mut rest = self.fields.as_slice();
        self.ops.iter().enumerate().map(move |(index, op)| {
            let n = rest.iter().take_while(|(i, _)| *i == index).count();
            let (current, next) = rest.split_at(n);
            rest = next;
            (op, current.iter().map(|(_, field)| *field))
        })
    }
    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }
    /// One pin per non-null value, in operation and field order. Reserve one
    /// transport reference per pin before publishing, then clear immediately.
    pub fn pins(&self) -> &[L] {
        &self.pins
    }
    /// Drop snapshots after encoding while retaining the pins for publication.
    pub fn encoded(&mut self) {
        self.ops.clear();
        self.fields.clear();
    }
    pub fn clear(&mut self) {
        self.encoded();
        self.pins.clear();
    }
}

/// The queue owns the current strings on behalf of mounted host nodes.
/// Outstanding batches independently pin replaced and removed values.
pub struct SharedQueue<P: StringPool> {
    queue: MutationQueue,
    pool: P,
    live: BTreeMap<(NodeId, u8), P::Lease>,
}
impl<P: StringPool + 'static> SharedQueue<P> {
    pub fn new(pool: P) -> Self {
        Self {
            queue: MutationQueue::default(),
            pool,
            live: BTreeMap::new(),
        }
    }
    pub fn has_work(&self) -> bool {
        self.queue.has_work()
    }
    pub fn set<T: HostProps + Clone>(
        &mut self,
        id: NodeId,
        write: impl FnOnce(&mut T),
    ) -> Result<(), SetError> {
        self.queue.set(id, write)
    }
    /// Pass a fresh or already transmitted batch. An allocation failure releases
    /// provisional pins, leaves mounted leases intact and preserves the queue.
    pub fn pull_batch(&mut self, out: &mut SharedBatch<P::Lease>) -> Result<(), P::Error> {
        out.clear();
        let (start, ops) = self.queue.stage::<true>();
        let mut pending = Promotions::new();
        for (i, op) in ops.iter().enumerate() {
            let (host, bits) = match op {
                Change::Create { host, .. } => (host, u64::MAX),
                Change::Update { host, changed, .. } => (host, changed.bits()),
                _ => continue,
            };
            let mut error = None;
            host.0.strings(bits, &mut |index, text| {
                if error.is_some() {
                    return;
                }
                let mut encoding = StringEncoding::Utf8;
                let value = match text {
                    None => None,
                    Some(s) => match stage_string(&self.pool, s, &mut pending) {
                        Ok(owner) => {
                            let id = P::reference(&owner);
                            encoding = P::encoding(&owner);
                            out.pins.push(owner);
                            Some(id)
                        }
                        Err(e) => {
                            error = Some(e);
                            return;
                        }
                    },
                };
                out.fields.push((
                    i,
                    StringField {
                        index,
                        value,
                        encoding,
                    },
                ));
            });
            if let Some(e) = error {
                out.clear();
                self.queue.rollback(start);
                return Err(e);
            }
        }

        // Commit only after all inserts succeed. A node can occur more than
        // once across structural barriers within this batch.
        for (text, lease) in pending.into_values() {
            // Keep the original pool if a second channel publishes this text.
            if !text.is_shared() {
                text.0.replace(UiStr(Rc::new(Published::<P>(lease))));
            }
        }
        let mut pins = out.pins.iter();
        let mut fields = out.fields.iter().peekable();
        for (i, op) in ops.iter().enumerate() {
            match op {
                Change::Create { id, .. } | Change::Update { id, .. } => {
                    while let Some((_, field)) = fields.next_if(|(n, _)| *n == i) {
                        let key = (*id, field.index);
                        if field.value.is_some() {
                            self.live.insert(key, pins.next().unwrap().clone());
                        } else {
                            self.live.remove(&key);
                        }
                    }
                }
                Change::Remove { id } => {
                    while let Some((&key, _)) = self.live.range((*id, 0)..=(*id, u8::MAX)).next() {
                        self.live.remove(&key);
                    }
                }
                Change::Place { .. } => {}
            }
        }
        self.queue.accept(&mut out.ops);
        Ok(())
    }
}
impl<P: StringPool> Renderer for SharedQueue<P> {
    fn apply(&mut self, change: Change) {
        self.queue.apply(change)
    }
}

// Expanded for each declared field by host_props!. Non-text concrete types
// reduce to a no-op when optimized. The visitor only borrows text during insert.
#[doc(hidden)]
#[inline(always)]
pub fn visit_field<T: 'static>(
    field: &T,
    index: u8,
    visit: &mut dyn FnMut(u8, Option<StringSource<'_>>),
) {
    let field = field as &dyn Any;
    if let Some(v) = field.downcast_ref::<UiString>() {
        return visit(index, Some(StringSource::Ui(v)));
    }
    if let Some(v) = field.downcast_ref::<Option<UiString>>() {
        return visit(index, v.as_ref().map(StringSource::Ui));
    }
    macro_rules! text_types {
        ($($ty:ty),*) => {$(
            if let Some(v)=field.downcast_ref::<$ty>() {return visit(index,Some(StringSource::Borrowed(v.as_ref())));}
            if let Some(v)=field.downcast_ref::<Option<$ty>>() {return visit(index,v.as_deref().map(StringSource::Borrowed));}
        )*};
    }
    text_types!(
        String,
        &'static str,
        Box<str>,
        Rc<str>,
        Arc<str>,
        alloc::borrow::Cow<'static, str>
    );
}
