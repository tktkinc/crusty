//! Renderer-side operations. This layer has no access to components or hooks.
use crate::{Change, Host, HostProps, NodeId, Renderer};
use alloc::{collections::BTreeMap, rc::Rc, vec::Vec};

#[derive(Debug, PartialEq, Eq)]
pub enum SetError {
    UnknownNode,
    WrongType,
}

struct Node {
    current: Host,
    before: Option<Host>,
    // Direct setters can override fields that a component does not own.
    // Remember how to copy this particular type only once it needs editing.
    copy: Option<fn(&Host) -> Host>,
}
impl Node {
    fn edit(&mut self) -> &mut dyn crate::Properties {
        if Rc::get_mut(&mut self.current.0).is_none() {
            self.current = self.copy.expect("direct setter type")(&self.current);
        }
        Rc::get_mut(&mut self.current.0).unwrap()
    }
}

/// Receives structural ops from a Root and typed writes directly from event
/// handlers or stream consumers. One queue belongs to exactly one root.
#[derive(Default)]
pub struct MutationQueue {
    nodes: BTreeMap<NodeId, Node>,
    pending: Vec<NodeId>,
    ordered: Vec<Change>,
}
impl MutationQueue {
    pub fn has_work(&self) -> bool {
        !self.pending.is_empty() || !self.ordered.is_empty()
    }

    fn touch(&mut self, id: NodeId) -> Result<&mut Node, SetError> {
        let node = self.nodes.get_mut(&id).ok_or(SetError::UnknownNode)?;
        if node.before.is_none() {
            node.before = Some(node.current.clone());
            self.pending.push(id);
        }
        Ok(node)
    }

    /// One copy on first direct write per interval. Repeated setters reuse it.
    pub fn set<P: HostProps + Clone>(
        &mut self,
        id: NodeId,
        write: impl FnOnce(&mut P),
    ) -> Result<(), SetError> {
        let node = self.nodes.get_mut(&id).ok_or(SetError::UnknownNode)?;
        if !node.current.is::<P>() {
            return Err(SetError::WrongType);
        }
        if node.before.is_none() {
            node.before = Some(node.current.clone());
            self.pending.push(id);
        }
        node.copy = Some(|h| Host(Rc::new(h.props::<P>().unwrap().clone())));
        write(node.edit().any_mut().downcast_mut().unwrap());
        Ok(())
    }

    fn seal(&mut self) {
        self.stage::<false>();
    }

    // A shared pool can refuse an allocation. Keep the starting snapshots
    // until the queue is accepted so new writes can supersede failed ones.
    pub(crate) fn stage<const PROVISIONAL: bool>(&mut self) -> (usize, &[Change]) {
        let start = self.ordered.len();
        for &id in &self.pending {
            let node = self.nodes.get_mut(&id).unwrap();
            let before = node.before.as_ref().unwrap();
            let changed = node.current.0.diff(before.0.any());
            if !PROVISIONAL {
                node.before = None;
            }
            if changed.bits() != 0 {
                self.ordered.push(Change::Update {
                    id,
                    changed,
                    host: node.current.clone(),
                });
            }
        }
        if !PROVISIONAL {
            self.pending.clear();
        }
        (start, &self.ordered)
    }
    pub(crate) fn rollback(&mut self, start: usize) {
        self.ordered.truncate(start);
    }
    pub(crate) fn accept(&mut self, out: &mut Vec<Change>) {
        for id in self.pending.drain(..) {
            self.nodes.get_mut(&id).unwrap().before = None;
        }
        core::mem::swap(out, &mut self.ordered);
    }
    pub fn pull_batch(&mut self, out: &mut Vec<Change>) {
        self.seal();
        out.clear();
        core::mem::swap(out, &mut self.ordered);
    }
}
impl Renderer for MutationQueue {
    fn apply(&mut self, change: Change) {
        if let Change::Update { id, changed, host } = change {
            let Ok(node) = self.touch(id) else { return };
            if node.copy.is_some() {
                node.edit().patch(host.0.any(), changed);
            } else {
                // Until a direct setter is used the component snapshot is complete.
                node.current = host;
            }
            return;
        }
        // Like Tonic JS, structure is an ordering barrier for attribute patches.
        self.seal();
        match &change {
            Change::Create { id, host } => {
                self.nodes.insert(
                    *id,
                    Node {
                        current: host.clone(),
                        before: None,
                        copy: None,
                    },
                );
            }
            Change::Remove { id } => {
                self.nodes.remove(id);
            }
            _ => {}
        }
        self.ordered.push(change);
    }
}
