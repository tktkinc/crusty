use std::{cell::Cell, rc::Rc};
use ui::{StringField, StringPool, prelude::*};

// Stand-in for a host table, tracking the last owner of each allocation.
#[derive(Default, Clone)]
struct Pool {
    inserts: Rc<Cell<u64>>,
    live: Rc<Cell<usize>>,
    fail_at: Rc<Cell<Option<u64>>>,
}
struct Lease {
    text: String,
    id: u64,
    live: Rc<Cell<usize>>,
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.live.set(self.live.get() - 1);
    }
}
impl StringPool for Pool {
    type Lease = Rc<Lease>;
    type Error = ();
    fn insert(&self, s: &str) -> Result<Self::Lease, ()> {
        let id = self.inserts.get() + 1;
        if self.fail_at.get() == Some(id) {
            return Err(());
        }
        self.inserts.set(id);
        self.live.set(self.live.get() + 1);
        Ok(Rc::new(Lease {
            text: s.into(),
            id,
            live: self.live.clone(),
        }))
    }
    fn view_utf8(owner: &Self::Lease) -> &str {
        &owner.text
    }
    fn owns(&self, owner: &Self::Lease) -> bool {
        Rc::ptr_eq(&owner.live, &self.live)
    }
    fn reference(owner: &Self::Lease) -> [u64; 2] {
        [owner.id, owner.text.len() as u64]
    }
}

#[derive(Clone, PartialEq)]
struct Label {
    value: String,
    color: u32,
    hint: Option<&'static str>,
}
host_props!(Label { value, color, hint });
impl IntoElement for Label {
    fn into_element(self) -> Element {
        Element::host(self, vec![])
    }
}
fn label() -> Element {
    jsx!(<Label value={format!("Count {}",1)} color={0} hint={Some("hint")}/>)
}
fn fields(batch: &SharedBatch<Rc<Lease>>) -> Vec<StringField> {
    batch.operations().flat_map(|(_, fields)| fields).collect()
}

#[test]
fn only_final_host_strings_are_promoted_and_inflight_batches_pin_values() {
    let pool = Pool::default();
    let mut root = Root::new(SharedQueue::new(pool.clone()));
    root.request_render("never mounted".into_element());
    root.request_render(label());
    root.flush();
    assert_eq!(pool.inserts.get(), 0);
    let mut first = SharedBatch::default();
    let q = root.renderer_mut();
    q.pull_batch(&mut first).unwrap();
    let (Change::Create { id, .. }, _) = first.operations().next().unwrap() else {
        panic!()
    };
    let id = *id;
    assert_eq!(
        fields(&first),
        [
            StringField {
                encoding: ui::StringEncoding::Utf8,
                index: 0,
                value: Some([1, 7])
            },
            StringField {
                encoding: ui::StringEncoding::Utf8,
                index: 2,
                value: Some([2, 4])
            }
        ]
    );
    let mut next = SharedBatch::default();
    q.set::<Label>(id, |p| p.color = 7).unwrap();
    q.pull_batch(&mut next).unwrap();
    assert!(!next.is_empty());
    assert!(fields(&next).is_empty());
    for n in 1..=100 {
        q.set::<Label>(id, |p| p.value = format!("v{n}")).unwrap();
    }
    q.set::<Label>(id, |p| p.hint = None).unwrap();
    assert_eq!(pool.inserts.get(), 2);
    q.pull_batch(&mut next).unwrap();
    assert_eq!(
        fields(&next),
        [
            StringField {
                encoding: ui::StringEncoding::Utf8,
                index: 0,
                value: Some([3, 4])
            },
            StringField {
                encoding: ui::StringEncoding::Utf8,
                index: 2,
                value: None
            }
        ]
    );
    assert_eq!(pool.live.get(), 3);
    root.unmount();
    let mut removed = SharedBatch::default();
    root.renderer_mut().pull_batch(&mut removed).unwrap();
    assert_eq!(pool.live.get(), 3);
    drop(first);
    assert_eq!(pool.live.get(), 1);
    drop(next);
    assert_eq!(pool.live.get(), 0);
}

#[test]
fn pool_pressure_rolls_back_and_retries_without_losing_operations() {
    let pool = Pool::default();
    let mut root = Root::new(SharedQueue::new(pool.clone()));
    root.render(label());
    let mut out = SharedBatch::default();
    pool.fail_at.set(Some(2));
    assert_eq!(root.renderer_mut().pull_batch(&mut out), Err(()));
    assert!(out.is_empty() && root.renderer().has_work());
    assert_eq!(pool.live.get(), 0);
    pool.fail_at.set(None);
    root.renderer_mut().pull_batch(&mut out).unwrap();
    assert_eq!(fields(&out).len(), 2);
    out.clear();
    assert_eq!(pool.live.get(), 2);
    root.unmount();
    root.renderer_mut().pull_batch(&mut out).unwrap();
    assert_eq!(pool.live.get(), 0);
}

#[test]
fn text_children_empty_and_unicode_cross_as_references() {
    let pool = Pool::default();
    let mut root = Root::new(SharedQueue::new(pool.clone()));
    root.render(jsx!(<>"" "λ🙂" {123}</>));
    let mut batch = SharedBatch::default();
    root.renderer_mut().pull_batch(&mut batch).unwrap();
    let values: Vec<_> = fields(&batch).into_iter().map(|f| f.value).collect();
    assert_eq!(values, [Some([1, 0]), Some([2, 6]), Some([3, 3])]);
    batch.clear();
    root.render(jsx!(<>"" "λ🙂" {123}</>));
    root.renderer_mut().pull_batch(&mut batch).unwrap();
    assert!(batch.is_empty());
    assert_eq!(pool.inserts.get(), 3);
}

#[test]
fn failed_update_can_be_superseded_before_retry() {
    let pool = Pool::default();
    let mut root = Root::new(SharedQueue::new(pool.clone()));
    root.render(label());
    let mut batch = SharedBatch::default();
    let q = root.renderer_mut();
    q.pull_batch(&mut batch).unwrap();
    let id = match batch.operations().next().unwrap().0 {
        Change::Create { id, .. } => *id,
        _ => panic!(),
    };
    q.set::<Label>(id, |p| p.value = "will not fit".into())
        .unwrap();
    pool.fail_at.set(Some(3));
    assert_eq!(q.pull_batch(&mut batch), Err(()));
    assert_eq!(pool.live.get(), 2);
    q.set::<Label>(id, |p| p.value = "Count 1".into()).unwrap();
    q.pull_batch(&mut batch).unwrap();
    assert!(batch.is_empty());
    assert!(!q.has_work());
}

#[derive(Clone, PartialEq)]
struct Caption {
    title: UiString,
    hint: Option<UiString>,
}
host_props!(Caption { title, hint });

#[test]
fn shared_backing_replaces_the_local_string_for_every_clone_after_commit() {
    let pool = Pool::default();
    let mut root = Root::new(SharedQueue::new(pool.clone()));
    let title = UiString::from("Café λ🙂");
    let old_read = title.read();
    let copy = title.clone();
    root.render(Element::host(
        Caption {
            title: copy.clone(),
            hint: Some(title.clone()),
        },
        vec![title.clone().into_element()],
    ));
    assert!(!title.is_shared());
    let mut batch = SharedBatch::default();
    root.renderer_mut().pull_batch(&mut batch).unwrap();
    assert_eq!(pool.inserts.get(), 1);
    assert!(copy.is_shared());
    assert_eq!(batch.pins().len(), 3);
    for pin in batch.pins() {
        assert_eq!(pin.text.as_ptr(), title.read().as_ptr());
        assert_eq!(pin.text.as_ptr(), copy.read().as_ptr());
    }
    let shared = title.read();
    assert_ne!(old_read.as_ptr(), shared.as_ptr());
    assert_eq!(&*shared, &*old_read);
    root.unmount();
    root.renderer_mut().pull_batch(&mut batch).unwrap();
    root.render(title.clone().into_element());
    root.renderer_mut().pull_batch(&mut batch).unwrap();
    assert_eq!(pool.inserts.get(), 1);
    drop((title, copy, root, batch));
    assert_eq!(pool.live.get(), 1);
    assert_eq!(&*shared, "Café λ🙂");
    drop(shared);
    assert_eq!(pool.live.get(), 0);
}

#[test]
fn failed_pull_leaves_all_handles_local_and_other_channels_use_their_own_pool() {
    let a = Pool::default();
    let b = Pool::default();
    let mut root = Root::new(SharedQueue::new(a.clone()));
    let one = UiString::from("first");
    let two = UiString::from("second");
    root.render(jsx!(<> {one.clone()} {two.clone()} </>));
    let mut batch = SharedBatch::default();
    a.fail_at.set(Some(2));
    assert_eq!(root.renderer_mut().pull_batch(&mut batch), Err(()));
    assert!(!one.is_shared() && !two.is_shared());
    assert_eq!(a.live.get(), 0);
    a.fail_at.set(None);
    root.renderer_mut().pull_batch(&mut batch).unwrap();
    assert!(one.is_shared() && two.is_shared());
    let original = one.read().as_ptr();
    let mut other = Root::new(SharedQueue::new(b.clone()));
    other.render(one.clone().into_element());
    other.renderer_mut().pull_batch(&mut batch).unwrap();
    assert_eq!(b.live.get(), 1);
    assert!(b.owns(&batch.pins()[0]));
    assert_ne!(batch.pins()[0].text.as_ptr(), original);
    assert_eq!(one.read().as_ptr(), original);
    drop((other, batch));
    assert_eq!(b.live.get(), 0);
    drop((one, two, root));
    assert_eq!(a.live.get(), 0);
}
