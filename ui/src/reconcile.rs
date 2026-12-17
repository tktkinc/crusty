use crate::{
    Attributes, Component, Element, Hooks, Host, Kind, Scope,
    hooks::{Owner, Queue},
};
use alloc::{
    boxed::Box,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    vec::Vec,
};
use core::{mem, slice};

/// Stable within one root. IDs are never reused during the root's lifetime.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(u64);
impl NodeId {
    pub fn get(self) -> u64 {
        self.0
    }
}

/// Platform changes in application order. Place moves an existing child or
/// attaches a new one. None means the root for parent, or append for before.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    Create {
        id: NodeId,
        host: Host,
    },
    Update {
        id: NodeId,
        changed: Attributes,
        host: Host,
    },
    Place {
        parent: Option<NodeId>,
        child: NodeId,
        before: Option<NodeId>,
    },
    Remove {
        id: NodeId,
    },
}

pub trait Renderer {
    fn apply(&mut self, change: Change);
    /// Called once per pass. Consume the ordered changes before commit.
    fn apply_batch(&mut self, changes: &mut Vec<Change>) {
        for change in changes.drain(..) {
            self.apply(change);
        }
    }
    /// End of a batch, before effects run.
    fn commit(&mut self) {}
}

impl Renderer for () {
    fn apply(&mut self, _: Change) {}
}
impl Renderer for Vec<Change> {
    fn apply(&mut self, change: Change) {
        self.push(change)
    }
    fn apply_batch(&mut self, changes: &mut Vec<Change>) {
        if self.is_empty() {
            mem::swap(self, changes);
        } else {
            self.append(changes);
        }
    }
}

/// The host controls when a batch of updates is flushed. State, callbacks and
/// effects can schedule the next batch without re-entering a renderer.
pub struct Root<R: Renderer> {
    renderer: R,
    tree: Tree,
    input: Option<Element>,
    pending: bool,
}
impl<R: Renderer> Root<R> {
    pub fn new(renderer: R) -> Self {
        Self {
            renderer,
            input: None,
            pending: false,
            tree: Tree::default(),
        }
    }
    pub fn renderer(&self) -> &R {
        &self.renderer
    }
    pub fn renderer_mut(&mut self) -> &mut R {
        &mut self.renderer
    }
    /// Replace a pending root input. No render work until flush or pull.
    pub fn request_render(&mut self, input: Element) {
        self.input = Some(input);
        self.pending = true;
    }
    pub fn render(&mut self, input: Element) {
        self.request_render(input);
        self.flush();
    }
    pub fn is_dirty(&self) -> bool {
        self.pending || !self.tree.dirty.borrow().is_empty()
    }
    /// Process at most one batch. Effect writes wait for the next turn.
    pub fn flush(&mut self) -> bool {
        if self.input.is_none() || !self.is_dirty() {
            return false;
        }
        let full = mem::take(&mut self.pending);
        self.tree
            .render(full.then_some(self.input.as_slice()), &mut self.renderer);
        true
    }
    pub fn unmount(&mut self) {
        if self.input.take().is_some() {
            self.pending = false;
            self.tree.render(Some(&[]), &mut self.renderer);
            self.tree.dirty.borrow_mut().clear();
        }
    }
}

impl Root<Vec<Change>> {
    /// Pull once per frame credit. Recycle the caller's previous batch storage.
    /// Use request_render for root replacements between pulls.
    pub fn pull_batch(&mut self, out: &mut Vec<Change>) {
        self.flush();
        out.clear();
        mem::swap(out, &mut self.renderer);
    }
}

impl<R: Renderer> Drop for Root<R> {
    fn drop(&mut self) {
        self.unmount();
    }
}

#[derive(Default)]
struct Tree {
    nodes: Vec<Instance>,
    dirty: Rc<Queue>,
    next: u64,
    work: Vec<Rc<Owner>>,
    changes: Vec<Change>,
    path: Vec<usize>,
}
impl Tree {
    fn render(&mut self, input: Option<&[Element]>, renderer: &mut dyn Renderer) {
        // Detach this frame before invoking any app code. A new write, even
        // from a commit or cleanup, can now independently enqueue the owner.
        mem::swap(&mut self.work, &mut self.dirty.borrow_mut());
        for owner in &self.work {
            owner.queued.set(false);
        }
        let mut pass = Pass {
            dirty: &self.dirty,
            next: &mut self.next,
            changes: &mut self.changes,
            path: &mut self.path,
            retired: Vec::new(),
        };
        if let Some(input) = input {
            self.nodes = pass.host_children(None, mem::take(&mut self.nodes), input, &|| None);
        } else {
            self.work.retain(|owner| owner.mounted.get());
            // Document order places a parent before all of its descendants.
            self.work
                .sort_unstable_by(|a, b| a.path.borrow().cmp(&b.path.borrow()));
            self.work
                .dedup_by(|next, prev| next.path.borrow().starts_with(&prev.path.borrow()));
            for owner in &self.work {
                pass.refresh(&mut self.nodes, &owner.path.borrow(), None, &|| None);
            }
        }
        renderer.apply_batch(pass.changes);
        pass.changes.clear();
        renderer.commit();
        for mut hooks in pass.retired {
            hooks.unmount();
        }
        if input.is_some() {
            for node in &mut self.nodes {
                node.commit();
            }
        } else {
            for owner in &self.work {
                let path = owner.path.borrow();
                let mut node = &mut self.nodes[path[0]];
                for &i in &path[1..] {
                    node = &mut node.children[i];
                }
                node.commit();
            }
        }
        self.work.clear();
    }
}

struct Instance {
    key: Option<Rc<str>>,
    kind: Mounted,
    children: Vec<Instance>,
}
enum Mounted {
    Component(Rc<dyn Component>, Box<Hooks>),
    Host(NodeId, Host),
    Fragment,
    Provider(Rc<dyn Scope>),
}
impl Mounted {
    fn matches(&self, kind: &Kind) -> bool {
        match (self, kind) {
            (Self::Component(id, _), Kind::Component(c)) => {
                id.as_ref().type_id() == c.as_ref().type_id()
            }
            (Self::Host(_, old), Kind::Host(new, _)) => old.same_kind(new),
            (Self::Fragment, Kind::Fragment(_)) => true,
            (Self::Provider(old), Kind::Provider(new, _)) => old.identity() == new.identity(),
            _ => false,
        }
    }
}

impl Instance {
    fn commit(&mut self) {
        for child in &mut self.children {
            child.commit();
        }
        if let Mounted::Component(_, hooks) = &mut self.kind {
            hooks.commit();
        }
    }
}

fn direct_hosts(nodes: &[Instance], ids: &mut Vec<NodeId>) {
    for node in nodes {
        if let Mounted::Host(id, _) = &node.kind {
            ids.push(*id);
        } else {
            direct_hosts(&node.children, ids);
        }
    }
}

struct Pass<'a> {
    dirty: &'a Rc<Queue>,
    path: &'a mut Vec<usize>,
    next: &'a mut u64,
    changes: &'a mut Vec<Change>,
    retired: Vec<Hooks>,
}

struct Entered<'a>(&'a dyn Scope);
impl Drop for Entered<'_> {
    fn drop(&mut self) {
        self.0.exit();
    }
}

fn first_host(nodes: &[Instance]) -> Option<NodeId> {
    nodes.iter().find_map(|n| match n.kind {
        Mounted::Host(id, _) => Some(id),
        _ => first_host(&n.children),
    })
}

impl Pass<'_> {
    // Follow just the dirty route. A component may return a fragment or
    // disappear. Look up the insertion anchor only when placement needs it.
    fn refresh(
        &mut self,
        nodes: &mut [Instance],
        path: &[usize],
        parent: Option<NodeId>,
        tail: &dyn Fn() -> Option<NodeId>,
    ) {
        let i = path[0];
        self.path.push(i);
        let (prefix, rest) = nodes.split_at_mut(i + 1);
        let node = &mut prefix[i];
        let after = || first_host(rest).or_else(tail);
        if path.len() == 1 {
            let Mounted::Component(c, hooks) = &mut node.kind else {
                unreachable!()
            };
            hooks.begin();
            let result = c.render(hooks);
            hooks.finish();
            node.children = self.host_children(
                parent,
                mem::take(&mut node.children),
                slice::from_ref(&result),
                &after,
            );
        } else {
            match &node.kind {
                Mounted::Host(id, _) => {
                    self.refresh(&mut node.children, &path[1..], Some(*id), &|| None)
                }
                Mounted::Provider(scope) => {
                    scope.enter();
                    let _entered = Entered(scope.as_ref());
                    self.refresh(&mut node.children, &path[1..], parent, &after);
                }
                _ => self.refresh(&mut node.children, &path[1..], parent, &after),
            }
        }
        self.path.pop();
    }

    // Only host nodes own native child lists. Components and fragments can
    // produce any number of direct children, including zero.
    fn host_children(
        &mut self,
        parent: Option<NodeId>,
        old: Vec<Instance>,
        new: &[Element],
        tail: &dyn Fn() -> Option<NodeId>,
    ) -> Vec<Instance> {
        if old.is_empty() && new.is_empty() {
            return old;
        }
        if let ([prev], [child]) = (old.as_slice(), new)
            && matches!(prev.kind, Mounted::Host(..))
            && prev.key == child.key
            && prev.kind.matches(&child.kind)
        {
            return self.siblings(old, new);
        }
        let mut before = Vec::new();
        direct_hosts(&old, &mut before);
        let nodes = self.siblings(old, new);
        let mut after = Vec::new();
        direct_hosts(&nodes, &mut after);
        if before != after {
            // Build the final order from right to left. Retain the in-order
            // subsequence, even when insertions shift every absolute index.
            let positions: BTreeMap<_, _> = before
                .iter()
                .copied()
                .enumerate()
                .map(|(i, id)| (id, i))
                .collect();
            let mut bound = before.len();
            let mut anchor = tail();
            for &child in after.iter().rev() {
                if let Some(&index) = positions.get(&child).filter(|&&i| i < bound) {
                    bound = index;
                } else {
                    self.changes.push(Change::Place {
                        parent,
                        child,
                        before: anchor,
                    });
                }
                anchor = Some(child);
            }
        }
        nodes
    }

    fn siblings(&mut self, old: Vec<Instance>, new: &[Element]) -> Vec<Instance> {
        // A single returned child is the common path through components.
        if let [child] = new
            && old.len() == 1
            && old[0].key == child.key
        {
            let mut out = old;
            let prev = out.pop();
            self.path.push(0);
            out.push(self.node(prev, child));
            self.path.pop();
            return out;
        }
        let mut old: Vec<_> = old.into_iter().map(Some).collect();
        let mut keyed = BTreeMap::new();
        for (index, node) in old.iter().enumerate() {
            if let Some(key) = node.as_ref().unwrap().key.clone() {
                keyed.insert(key, index);
            }
        }
        let mut seen = BTreeSet::new();
        let mut out = Vec::with_capacity(new.len());
        for (i, child) in new.iter().enumerate() {
            let prev = match &child.key {
                Some(key) => {
                    assert!(seen.insert(key), "duplicate sibling key {key}");
                    keyed.remove(key).and_then(|j| old[j].take())
                }
                None => old
                    .get_mut(i)
                    .filter(|slot| slot.as_ref().is_some_and(|n| n.key.is_none()))
                    .and_then(Option::take),
            };
            self.path.push(i);
            out.push(self.node(prev, child));
            self.path.pop();
        }
        for node in old.into_iter().flatten() {
            self.remove(node);
        }
        out
    }

    fn node(&mut self, old: Option<Instance>, new: &Element) -> Instance {
        let prev = match old {
            Some(node) if node.kind.matches(&new.kind) => Some(node),
            Some(node) => {
                self.remove(node);
                None
            }
            None => None,
        };
        let (previous, children) = match prev {
            Some(node) => (Some(node.kind), node.children),
            None => (None, Vec::new()),
        };
        let (kind, children) = match new.kind.as_ref() {
            Kind::Component(c) => {
                let mut hooks = match previous {
                    Some(Mounted::Component(_, hooks)) => hooks,
                    _ => Box::new(Hooks::new(self.dirty)),
                };
                hooks.locate(self.path);
                hooks.begin();
                let result = c.render(&mut hooks);
                hooks.finish();
                let children = self.siblings(children, slice::from_ref(&result));
                (Mounted::Component(c.clone(), hooks), children)
            }
            Kind::Host(host, parts) => {
                let id = if let Some(Mounted::Host(id, prev)) = previous {
                    let changed = host.0.diff(prev.0.any());
                    if changed.bits() != 0 {
                        self.changes.push(Change::Update {
                            changed,
                            id,
                            host: host.clone(),
                        });
                    }
                    id
                } else {
                    *self.next = self.next.checked_add(1).expect("node ID overflow");
                    let id = NodeId(*self.next);
                    self.changes.push(Change::Create {
                        id,
                        host: host.clone(),
                    });
                    id
                };
                let children = self.host_children(Some(id), children, parts, &|| None);
                (Mounted::Host(id, host.clone()), children)
            }
            Kind::Fragment(parts) => (Mounted::Fragment, self.siblings(children, parts)),
            Kind::Provider(scope, child) => {
                scope.enter();
                let _entered = Entered(scope.as_ref());
                (
                    Mounted::Provider(scope.clone()),
                    self.siblings(children, slice::from_ref(child)),
                )
            }
        };
        Instance {
            key: new.key.clone(),
            kind,
            children,
        }
    }

    fn remove(&mut self, node: Instance) {
        for child in node.children {
            self.remove(child);
        }
        match node.kind {
            Mounted::Component(_, hooks) => self.retired.push(*hooks),
            Mounted::Host(id, _) => self.changes.push(Change::Remove { id }),
            _ => {}
        }
    }
}
