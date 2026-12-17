use std::{collections::BTreeMap, future::Future, task::Poll};
use ui::prelude::*;

#[derive(Default)]
struct Screen {
    hosts: BTreeMap<NodeId, Host>,
    lists: BTreeMap<Option<NodeId>, Vec<NodeId>>,
    changes: usize,
    commits: usize,
}
impl Renderer for Screen {
    fn apply(&mut self, change: Change) {
        self.changes += 1;
        match change {
            Change::Create { id, host } => assert!(self.hosts.insert(id, host).is_none()),
            Change::Update { id, host, .. } => assert!(self.hosts.insert(id, host).is_some()),
            Change::Place {
                parent,
                child,
                before,
            } => {
                if let Some(id) = parent {
                    assert!(self.hosts.contains_key(&id));
                }
                assert!(self.hosts.contains_key(&child));
                let siblings = self.lists.entry(parent).or_default();
                siblings.retain(|id| *id != child);
                let position = before.map_or(siblings.len(), |anchor| {
                    siblings.iter().position(|id| *id == anchor).unwrap()
                });
                siblings.insert(position, child);
            }
            Change::Remove { id } => {
                assert!(self.hosts.remove(&id).is_some());
                assert!(self.lists.remove(&Some(id)).unwrap_or_default().is_empty());
                for children in self.lists.values_mut() {
                    children.retain(|child| *child != id);
                }
            }
        }
    }
    fn commit(&mut self) {
        self.commits += 1;
    }
}
impl Screen {
    fn text(&self, parent: Option<NodeId>) -> Vec<String> {
        self.lists[&parent]
            .iter()
            .map(|id| self.hosts[id].props::<Text>().unwrap().0.to_string())
            .collect()
    }
}

#[derive(PartialEq)]
struct List;
host_props!(List {});

component! {
    fn Row(cx, p: { initial: i32 }) -> Element {
        let value = cx.use_state(|| p.initial);
        jsx! { <>{value.get()}"!"</> }
    }
}
fn list(ids: &[i32], offset: i32) -> Element {
    let rows = ids
        .iter()
        .map(|&id| jsx! { <Row key={id} initial={id + offset} /> })
        .collect();
    Element::host(List, rows)
}

#[test]
fn keyed_fragment_moves_preserve_state_and_native_ids() {
    let mut root = Root::new(Screen::default());
    root.render(list(&[1, 2, 3], 0));
    let list_id = root.renderer().lists[&None][0];
    let parent = Some(list_id);
    let original = root.renderer().lists[&parent].clone();
    root.renderer_mut().changes = 0;
    root.render(list(&[1, 2, 3], 10));
    assert_eq!(root.renderer().changes, 0);
    root.render(list(&[3, 1, 2], 10));
    assert_eq!(root.renderer().text(parent), ["3", "!", "1", "!", "2", "!"]);
    assert_eq!(
        root.renderer().lists[&parent],
        [
            original[4],
            original[5],
            original[0],
            original[1],
            original[2],
            original[3]
        ]
    );
    root.render(list(&[2, 4, 3], 10));
    assert_eq!(
        root.renderer().text(parent),
        ["2", "!", "14", "!", "3", "!"]
    );
    root.render(list(&[1, 3, 2, 4], 20));
    assert_eq!(
        root.renderer().text(parent),
        ["21", "!", "3", "!", "2", "!", "14", "!"]
    );
    root.unmount();
    assert!(root.renderer().hosts.is_empty());
    assert!(root.renderer().lists[&None].is_empty());
}

#[test]
fn all_subsets_and_permutations_keep_correct_host_order() {
    let mut root = Root::new(Screen::default());
    for x in 0..256 {
        let mut order = Vec::new();
        for shift in [0, 2, 4, 6] {
            let id = (x >> shift) & 3;
            if !order.contains(&id) {
                order.push(id);
            }
        }
        root.render(Element::fragment(
            order.iter().map(|&id| id.into_element().key(id)).collect(),
        ));
        let expected: Vec<_> = order.iter().map(i32::to_string).collect();
        assert_eq!(root.renderer().text(None), expected);
        assert_eq!(root.renderer().hosts.len(), order.len());
    }
}

#[test]
fn unkeyed_siblings_keep_positional_state_but_type_changes_reset() {
    component! {
        fn Other(cx, p: { initial:i32 }) {
            cx.use_state(|| p.initial).get().into_element()
        }
    }
    let mut root = Root::new(Screen::default());
    root.render(jsx! {<><Row initial=5/><Row initial=6/></>});
    root.render(jsx! {<><Row initial=6/><Row initial=5/></>});
    assert_eq!(root.renderer().text(None), ["5", "!", "6", "!"]);
    root.render(jsx! {<><Other initial=8/><Row initial=9/></>});
    assert_eq!(root.renderer().text(None), ["8", "6", "!"]);
}

#[test]
#[should_panic(expected = "duplicate sibling key")]
fn duplicate_keys_rejected() {
    Root::new(()).render(list(&[2, 2], 0));
}

#[test]
fn local_async_completion_schedules_a_flush_and_patches_existing_host() {
    use std::{
        cell::RefCell,
        rc::Rc,
        task::{Context, Waker},
    };
    type Reply = Rc<RefCell<Option<State<i32>>>>;
    component! {
        fn Fetch(cx, p: { reply: Reply }) {
            let state = cx.use_state(|| 1);
            p.reply.replace(Some(state.clone()));
            state.get().into_element()
        }
    }
    let reply = Reply::default();
    let mut root = Root::new(Screen::default());
    root.render(jsx! {<Fetch reply={reply.clone()}/>});
    let id = root.renderer().lists[&None][0];
    let state = reply.take().unwrap();
    let mut first_poll = true;
    let request = std::future::poll_fn(move |cx| {
        if first_poll {
            first_poll = false;
            cx.waker().wake_by_ref();
            Poll::Pending
        } else {
            Poll::Ready(42)
        }
    });
    let mut task = std::pin::pin!(async move {
        state.set(request.await);
    });
    let mut cx = Context::from_waker(Waker::noop());
    assert_eq!(task.as_mut().poll(&mut cx), Poll::Pending);
    assert!(!root.is_dirty());
    assert!(!root.flush());
    assert_eq!(root.renderer().commits, 1);
    assert_eq!(root.renderer().text(None), ["1"]);
    assert_eq!(task.as_mut().poll(&mut cx), Poll::Ready(()));
    assert!(root.is_dirty());
    root.renderer_mut().changes = 0;
    assert!(root.flush());
    assert_eq!(root.renderer().commits, 2);
    assert_eq!(root.renderer().changes, 1);
    assert_eq!(root.renderer().lists[&None], [id]);
    assert_eq!(root.renderer().text(None), ["42"]);
}

#[test]
fn dirty_fragments_insert_before_next_host_and_restore_context() {
    use std::{cell::RefCell, rc::Rc};
    type Reply = Rc<RefCell<Option<State<bool>>>>;
    component! {
        fn Toggle(cx, p: { reply: Reply, label: Context<&'static str> }) {
            let visible = cx.use_state(|| false);
            let label = cx.use_context(&p.label);
            p.reply.replace(Some(visible.clone()));
            if visible.get() {jsx!(<>{label}"!"</>)} else {Element::empty()}
        }
    }
    let a = Reply::default();
    let b = Reply::default();
    let label = Context::new("outer");
    let view = |swapped| {
        let mut children = vec![
            label
                .provide("A", jsx!(<Toggle reply={a.clone()} label={label.clone()}/>))
                .key("a"),
            label
                .provide("B", jsx!(<Toggle reply={b.clone()} label={label.clone()}/>))
                .key("b"),
        ];
        if swapped {
            children.reverse();
        }
        children.push("tail".into_element());
        Element::host(List, children)
    };
    let mut root = Root::new(Screen::default());
    root.render(view(false));
    let parent = Some(root.renderer().lists[&None][0]);
    let first = a.borrow().clone().unwrap();
    let second = b.borrow().clone().unwrap();
    second.set(true);
    first.set(true);
    root.flush();
    assert_eq!(root.renderer().text(parent), ["A", "!", "B", "!", "tail"]);
    root.render(view(true));
    first.set(false);
    root.flush();
    assert_eq!(root.renderer().text(parent), ["B", "!", "tail"]);
    second.set(false);
    root.flush();
    assert_eq!(root.renderer().text(parent), ["tail"]);
}

#[test]
fn pull_uses_final_values_and_only_changed_attributes() {
    #[derive(PartialEq)]
    struct Props {
        n: u32,
        hint: Option<&'static str>,
        color: u8,
    }
    host_props!(Props { n, hint, color });
    let view = |n, hint| Element::host(Props { n, hint, color: 3 }, Vec::new());
    let mut root = Root::new(Vec::new());
    let mut batch = Vec::new();
    root.request_render(view(0, None));
    root.request_render(view(1, Some("a")));
    root.pull_batch(&mut batch);
    assert!(matches!(
        batch.as_slice(),
        [Change::Create { .. }, Change::Place { before: None, .. }]
    ));
    root.request_render(view(0, Some("b")));
    root.request_render(view(5, None));
    root.pull_batch(&mut batch);
    let [Change::Update { changed, host, .. }] = batch.as_slice() else {
        panic!()
    };
    assert_eq!(changed.names().collect::<Vec<_>>(), ["n", "hint"]);
    let props = host.props::<Props>().unwrap();
    assert_eq!((props.n, props.hint), (5, None));
    root.request_render(view(6, None));
    root.request_render(view(5, None));
    root.pull_batch(&mut batch);
    assert!(batch.is_empty());
    root.unmount();
    root.pull_batch(&mut batch);
    assert!(matches!(batch.as_slice(), [Change::Remove { .. }]));
    root.pull_batch(&mut batch);
    assert!(batch.is_empty());
}

#[test]
fn dirty_parent_covers_queued_child_even_when_removed() {
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };
    type Reply = Rc<RefCell<Option<State<i32>>>>;
    type Count = Rc<Cell<usize>>;
    component! {
        fn Child(cx, p: { out: Reply, runs: Count }) {
            let value = cx.use_state(|| 1);
            p.out.replace(Some(value.clone()));
            p.runs.set(p.runs.get()+1);
            value.get().into_element()
        }
    }
    component! {
        fn Parent(cx, p: { parent: Reply, child: Reply, runs: Count }) {
            let stage = cx.use_state(|| 0);
            p.parent.replace(Some(stage.clone()));
            if stage.get()==2 {Element::empty()} else {
                jsx!(<Child out={p.child.clone()} runs={p.runs.clone()}/>)
            }
        }
    }
    let parent = Reply::default();
    let child = Reply::default();
    let runs = Count::default();
    let mut root = Root::new(Screen::default());
    root.render(jsx!(<Parent parent={parent.clone()} child={child.clone()} runs={runs.clone()}/>));
    let a = parent.take().unwrap();
    let b = child.take().unwrap();
    for n in 0..100 {
        b.set(n);
    }
    a.set(1);
    root.flush();
    assert_eq!(runs.get(), 2);
    assert_eq!(root.renderer().text(None), ["99"]);
    a.set(2);
    b.set(42);
    root.flush();
    assert_eq!(runs.get(), 2);
    assert!(root.renderer().hosts.is_empty());
    b.set(4);
    assert!(!root.is_dirty());
}

#[test]
fn direct_setters_skip_render_merge_with_component_patches_and_obey_barriers() {
    use std::{cell::Cell, rc::Rc};
    #[derive(Clone, PartialEq)]
    struct Label {
        text: Option<&'static str>,
        opacity: u8,
    }
    host_props!(Label { text, opacity });
    component! {
        fn Readout(_cx,p:{runs:Rc<Cell<u32>>,opacity:u8}){
            p.runs.set(p.runs.get()+1);
            Element::host(Label{text:Some("start"),opacity:p.opacity},Vec::new())
        }
    }
    let runs = Rc::new(Cell::new(0));
    let view = |opacity| jsx!(<Readout runs={runs.clone()} opacity={opacity}/>);
    let mut root = Root::new(MutationQueue::default());
    let mut batch = Vec::new();
    root.render(view(1));
    root.renderer_mut().pull_batch(&mut batch);
    let Change::Create { id, .. } = batch[0] else {
        panic!()
    };
    let queue = root.renderer_mut();
    assert_eq!(
        queue.set::<Text>(id, |_| panic!()),
        Err(SetError::WrongType)
    );
    assert!(!queue.has_work());
    for _ in 0..1000 {
        queue.set::<Label>(id, |p| p.text = None).unwrap();
    }
    queue.pull_batch(&mut batch);
    let [Change::Update { host, changed, .. }] = batch.as_slice() else {
        panic!()
    };
    assert_eq!(host.props::<Label>().unwrap().text, None);
    assert!(changed.names().eq(["text"]));
    assert_eq!(runs.get(), 1);
    assert!(!root.is_dirty());
    root.render(view(2));
    root.renderer_mut().pull_batch(&mut batch);
    let [Change::Update { host, changed, .. }] = batch.as_slice() else {
        panic!()
    };
    assert!(changed.names().eq(["opacity"]));
    assert_eq!(host.props::<Label>().unwrap().text, None);
    root.renderer_mut()
        .set::<Label>(id, |p| p.opacity = 7)
        .unwrap();
    root.renderer_mut()
        .set::<Label>(id, |p| p.opacity = 2)
        .unwrap();
    root.renderer_mut().pull_batch(&mut batch);
    assert!(batch.is_empty());
    root.renderer_mut()
        .set::<Label>(id, |p| p.opacity = 3)
        .unwrap();
    root.unmount();
    let queue = root.renderer_mut();
    assert_eq!(
        queue.set::<Label>(id, |_| panic!()),
        Err(SetError::UnknownNode)
    );
    queue.pull_batch(&mut batch);
    assert!(matches!(
        batch.as_slice(),
        [Change::Update { .. }, Change::Remove { .. }]
    ));
}
