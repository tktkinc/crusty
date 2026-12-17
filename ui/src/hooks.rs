//! Component-local hooks. A renderer lends each component its own ordered
//! slots, so there is no global dispatcher or thread-local runtime.
use crate::{Element, Scope};
use alloc::{
    boxed::Box,
    rc::{Rc, Weak},
    vec::Vec,
};
use core::{
    any::Any,
    cell::{Cell, RefCell},
    fmt,
};

/// An owned, single-threaded event handler. Equality tests handler identity.
pub struct Callback<T = ()>(Rc<dyn Fn(T)>);

impl<T> Callback<T> {
    pub fn new(f: impl Fn(T) + 'static) -> Self {
        Self(Rc::new(f))
    }
    pub fn call(&self, arg: T) {
        (self.0)(arg)
    }
}
impl<T> Clone for Callback<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<T> PartialEq for Callback<T> {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}
impl<T> Eq for Callback<T> {}
impl<T> fmt::Debug for Callback<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Callback(..)")
    }
}

// A state handle may outlive its component. Keep the value readable but
// invalidate all its setters together before running unmount cleanups.
pub(crate) type Queue = RefCell<Vec<Rc<Owner>>>;

pub(crate) struct Owner {
    pub(crate) mounted: Cell<bool>,
    pub(crate) path: RefCell<Vec<usize>>,
    pub(crate) queued: Cell<bool>,
    dirty: Weak<Queue>,
}
impl Owner {
    fn schedule(self: &Rc<Self>) {
        if !self.queued.replace(true)
            && let Some(queue) = self.dirty.upgrade()
        {
            queue.borrow_mut().push(self.clone());
        }
    }
}

/// Shared live state. Writes update the cell immediately and request a root
/// render. Multiple writes before the next flush share one render.
pub struct State<T> {
    value: Rc<RefCell<T>>,
    owner: Weak<Owner>,
}
impl<T> Clone for State<T> {
    fn clone(&self) -> Self {
        Self {
            value: self.value.clone(),
            owner: self.owner.clone(),
        }
    }
}
impl<T> fmt::Debug for State<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("State(..)")
    }
}
impl<T> State<T> {
    fn new(value: T, owner: Weak<Owner>) -> Self {
        Self {
            value: Rc::new(RefCell::new(value)),
            owner,
        }
    }
    /// Read a value without cloning. Do not mutate this state during the read.
    pub fn with<R>(&self, read: impl FnOnce(&T) -> R) -> R {
        read(&self.value.borrow())
    }

    pub fn get(&self) -> T
    where
        T: Clone,
    {
        self.value.borrow().clone()
    }

    fn dirty(&self) -> Option<Rc<Owner>> {
        let owner = self.owner.upgrade()?;
        if !owner.mounted.get() {
            return None;
        }
        Some(owner)
    }
    pub fn set(&self, next: T) {
        if let Some(dirty) = self.dirty() {
            self.value.replace(next);
            dirty.schedule();
        }
    }
    pub fn update(&self, f: impl FnOnce(T) -> T)
    where
        T: Clone,
    {
        if let Some(dirty) = self.dirty() {
            self.value.replace(f(self.get()));
            dirty.schedule();
        }
    }
}

/// Typed context identity. Clone the handle to read or override the same
/// context; two independently created contexts of type T stay separate.
pub struct Context<T>(Rc<RefCell<Vec<Rc<T>>>>);

impl<T> Clone for Context<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<T: 'static> Context<T> {
    pub fn new(default: T) -> Self {
        Self(Rc::new(RefCell::new(alloc::vec![Rc::new(default)])))
    }
    pub fn provide(&self, value: T, child: Element) -> Element {
        Element::provider(Rc::new(Provider(self.clone(), Rc::new(value))), child)
    }
}
struct Provider<T>(Context<T>, Rc<T>);
impl<T: 'static> Scope for Provider<T> {
    fn identity(&self) -> *const () {
        Rc::as_ptr(&self.0.0).cast::<()>()
    }
    fn enter(&self) {
        self.0.0.borrow_mut().push(self.1.clone());
    }
    fn exit(&self) {
        self.0.0.borrow_mut().pop();
    }
}

trait Slot: Any {
    fn cleanup(&mut self, _unmount: bool) {}
    fn setup(&mut self) {}
}
impl<T: 'static> Slot for State<T> {}
struct Reference<T>(Rc<RefCell<T>>);
impl<T: 'static> Slot for Reference<T> {}
struct Memo<D, T>(Option<(D, T)>);
impl<D: 'static, T: 'static> Slot for Memo<D, T> {}
struct Handler<D, T>(Option<(D, Callback<T>)>);
impl<D: 'static, T: 'static> Slot for Handler<D, T> {}

type Reduce<T, A> = Rc<dyn Fn(T, A) -> T>;
struct Reducer<T, A> {
    state: State<T>,
    reduce: Rc<RefCell<Reduce<T, A>>>,
    dispatch: Callback<A>,
}
impl<T: 'static, A: 'static> Slot for Reducer<T, A> {}

type Cleanup = Box<dyn FnOnce()>;
type Setup = Box<dyn FnOnce() -> Option<Cleanup>>;

/// A setup function may return either unit or a cleanup closure.
#[doc(hidden)]
pub trait EffectResult<Kind> {
    fn into_cleanup(self) -> Option<Cleanup>;
}
impl EffectResult<()> for () {
    fn into_cleanup(self) -> Option<Cleanup> {
        None
    }
}
impl<F: FnOnce() + 'static> EffectResult<fn()> for F {
    fn into_cleanup(self) -> Option<Cleanup> {
        Some(Box::new(self))
    }
}

struct Effect<D> {
    deps: Option<D>,
    pending: Option<Setup>,
    active: Option<Cleanup>,
}
impl<D: 'static> Slot for Effect<D> {
    fn cleanup(&mut self, unmount: bool) {
        if (unmount || self.pending.is_some())
            && let Some(cleanup) = self.active.take()
        {
            cleanup();
        }
    }
    fn setup(&mut self) {
        if let Some(setup) = self.pending.take() {
            self.active = setup();
        }
    }
}

/// The hook slots of one mounted component. Call hooks unconditionally in
/// the same order on every render. Context reads do not consume a slot.
pub struct Hooks {
    owner: Rc<Owner>,
    slots: Vec<Box<dyn Slot>>,
    cursor: usize,
    initialized: bool,
}
impl Hooks {
    pub(crate) fn new(dirty: &Rc<Queue>) -> Self {
        Self {
            owner: Rc::new(Owner {
                mounted: Cell::new(true),
                path: RefCell::default(),
                queued: Cell::new(false),
                dirty: Rc::downgrade(dirty),
            }),
            slots: Vec::new(),
            cursor: 0,
            initialized: false,
        }
    }
    pub(crate) fn locate(&self, path: &[usize]) {
        let mut old = self.owner.path.borrow_mut();
        if *old != path {
            old.clear();
            old.extend_from_slice(path);
        }
    }
    pub(crate) fn begin(&mut self) {
        self.cursor = 0;
    }
    pub(crate) fn finish(&mut self) {
        assert_eq!(
            self.cursor,
            self.slots.len(),
            "fewer hooks than last render"
        );
        self.initialized = true;
    }
    pub(crate) fn commit(&mut self) {
        for slot in &mut self.slots {
            slot.cleanup(false);
        }
        for slot in &mut self.slots {
            slot.setup();
        }
    }
    pub(crate) fn unmount(&mut self) {
        if self.owner.mounted.replace(false) {
            for slot in &mut self.slots {
                slot.cleanup(true);
            }
            self.slots.clear();
        }
    }
    fn slot<S: Slot>(&mut self, init: impl FnOnce() -> S) -> &mut S {
        let i = self.cursor;
        self.cursor += 1;
        if i == self.slots.len() {
            assert!(!self.initialized, "more hooks than last render");
            self.slots.push(Box::new(init()));
        }
        let slot: &mut dyn Any = self.slots[i].as_mut();
        slot.downcast_mut()
            .unwrap_or_else(|| panic!("hook type changed at slot {i}"))
    }

    pub fn use_state<T: 'static>(&mut self, init: impl FnOnce() -> T) -> State<T> {
        let owner = Rc::downgrade(&self.owner);
        self.slot(|| State::new(init(), owner)).clone()
    }

    /// Keep dispatch identity stable while using the latest render's reducer.
    pub fn use_reducer<T: Clone + 'static, A: 'static>(
        &mut self,
        initial: T,
        reducer: impl Fn(T, A) -> T + 'static,
    ) -> (T, Callback<A>) {
        let owner = Rc::downgrade(&self.owner);
        let reduce: Reduce<T, A> = Rc::new(reducer);
        let slot = self.slot(|| {
            let state = State::new(initial, owner);
            let reduce = Rc::new(RefCell::new(reduce.clone()));
            let weak = Rc::downgrade(&reduce);
            let target = state.clone();
            let dispatch = Callback::new(move |action| {
                if let Some(reducer) = weak.upgrade() {
                    let f = reducer.borrow().clone();
                    target.update(|old| f(old, action));
                }
            });
            Reducer {
                state,
                reduce,
                dispatch,
            }
        });
        slot.reduce.replace(reduce);
        (slot.state.get(), slot.dispatch.clone())
    }

    /// A mutable cell whose writes do not schedule a render.
    pub fn use_ref<T: 'static>(&mut self, initial: T) -> Rc<RefCell<T>> {
        self.slot(|| Reference(Rc::new(RefCell::new(initial))))
            .0
            .clone()
    }

    /// For large memoized values prefer Rc<T> so returning a clone is cheap.
    pub fn use_memo<D: PartialEq + 'static, T: Clone + 'static>(
        &mut self,
        deps: D,
        compute: impl FnOnce() -> T,
    ) -> T {
        let cache = self.slot(|| Memo::<D, T>(None));
        if let Some((previous, value)) = &cache.0
            && *previous == deps
        {
            return value.clone();
        }
        let value = compute();
        cache.0 = Some((deps, value.clone()));
        value
    }

    pub fn use_callback<D: PartialEq + 'static, T: 'static>(
        &mut self,
        deps: D,
        f: impl Fn(T) + 'static,
    ) -> Callback<T> {
        let slot = self.slot(|| Handler::<D, T>(None));
        if let Some((previous, callback)) = &slot.0
            && *previous == deps
        {
            return callback.clone();
        }
        let callback = Callback::new(f);
        slot.0 = Some((deps, callback.clone()));
        callback
    }

    /// Run after commit on mount and when dependencies change. Use () for
    /// mount-only setup. Cleanup runs before replacement and on unmount.
    pub fn use_effect<D: PartialEq + 'static, R: EffectResult<K>, K>(
        &mut self,
        deps: D,
        setup: impl FnOnce() -> R + 'static,
    ) {
        let effect = self.slot(|| Effect::<D> {
            deps: None,
            pending: None,
            active: None,
        });
        if effect.deps.as_ref() != Some(&deps) {
            effect.deps = Some(deps);
            effect.pending = Some(Box::new(move || setup().into_cleanup()));
        }
    }

    pub fn use_context<T: Clone>(&self, context: &Context<T>) -> T {
        let value = context.0.borrow().last().unwrap().clone();
        value.as_ref().clone()
    }
}

impl Drop for Hooks {
    fn drop(&mut self) {
        self.unmount();
    }
}
