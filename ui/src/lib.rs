//! Typed declarative UI for Crusty. No platform APIs or global hook dispatcher.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
use alloc::{
    rc::Rc,
    string::{String, ToString},
    vec::Vec,
};
use core::{
    any::{Any, type_name},
    fmt,
};

mod attributes;
pub use attributes::{Attributes, HostProps};
mod hooks;
mod jsx;
mod mutations;
mod reconcile;
pub mod strings;
pub use mutations::{MutationQueue, SetError};
pub use strings::{
    SharedBatch, SharedQueue, StringEncoding, StringField, StringPool, StringRef, UiStr, UiString,
};

pub use hooks::*;
pub use reconcile::{Change, NodeId, Renderer, Root};

pub mod prelude {
    pub use crate::{
        Attributes, Callback, Change, Children, Component, Context, Element, Hooks, Host,
        HostProps, IntoElement, MutationQueue, NodeId, Renderer, Root, SetError, SharedBatch,
        SharedQueue, State, Text, UiString, component, host_props, jsx,
    };
}

/// Nested JSX children. Each child has a concrete return type, independent of its tree.
pub type Children = Vec<Element>;

#[doc(hidden)]
pub fn children() -> Children {
    Vec::new()
}

/// The props struct itself identifies the component. Borrowed props may be
/// shared by several instances, each of which owns a separate Hooks value.
pub trait Component: Any {
    fn render(&self, cx: &mut Hooks) -> Element;
}

/// Declare a function component with an ordinary Rust props struct.
/// The visibility of its fields matches that of the component.
///
/// Missing fields, misspelled props and incompatible events fail during type checking.
///
/// ```compile_fail,E0063
/// use ui::prelude::*;
/// component! { fn Badge(_cx, p: { text: String }) { p.text.clone().into_element() } }
/// let _ = jsx! { <Badge /> };
/// ```
///
/// ```compile_fail,E0560
/// use ui::prelude::*;
/// component! { fn Badge(_cx, _p: {}) { Element::empty() } }
/// let _ = jsx! { <Badge colour="red" /> };
/// ```
///
/// ```compile_fail,E0308
/// use ui::prelude::*;
/// component! { fn Button(_cx, _p: { on_click: Callback<u32> }) { Element::empty() } }
/// let _ = jsx! { <Button on_click={Callback::new(|_: String| {})} /> };
/// ```
#[macro_export]
macro_rules! component {
    ($(#[$meta:meta])* $vis:vis fn $name:ident($cx:ident, $props:ident: { $($field:ident: $ty:ty),* $(,)? }) $(-> Element)? $body:block) => {
        $(#[$meta])*
        $vis struct $name { $($vis $field: $ty,)* }
        impl $crate::Component for $name {
            fn render(&self, $cx: &mut $crate::Hooks) -> $crate::Element {
                let $props = self;
                $body
            }
        }
    };
}

pub trait IntoElement {
    fn into_element(self) -> Element;
}

impl<T: Component> IntoElement for T {
    fn into_element(self) -> Element {
        Element::new(Kind::Component(Rc::new(self)))
    }
}

impl IntoElement for Element {
    fn into_element(self) -> Element {
        self
    }
}

impl<T: IntoElement> IntoElement for Option<T> {
    fn into_element(self) -> Element {
        self.map_or_else(Element::empty, IntoElement::into_element)
    }
}

impl IntoElement for Children {
    fn into_element(self) -> Element {
        Element::fragment(self)
    }
}

impl IntoElement for bool {
    fn into_element(self) -> Element {
        Element::empty()
    }
}

/// Shared primitive for string and numeric children.
#[derive(Clone, Debug, PartialEq)]
pub struct Text(pub UiString);

impl IntoElement for String {
    fn into_element(self) -> Element {
        UiString::from(self).into_element()
    }
}
impl IntoElement for UiString {
    fn into_element(self) -> Element {
        Element::host(Text(self), children())
    }
}

macro_rules! text {
    ($($ty:ty),*) => {$(
        impl IntoElement for $ty {
            fn into_element(self) -> Element { self.to_string().into_element() }
        }
    )*};
}
text!(
    &str, &String, char, u8, u16, u32, u64, u128, usize, i8, i16, i32, i64, i128, isize, f32, f64
);

/// Owned host properties and handlers. Renderers downcast only at this boundary.
#[derive(Clone)]
pub struct Host(Rc<dyn Properties>);

trait Properties {
    fn any(&self) -> &dyn Any;
    fn strings(&self, bits: u64, visit: &mut dyn FnMut(u8, Option<strings::StringSource<'_>>));
    fn any_mut(&mut self) -> &mut dyn Any;
    fn patch(&mut self, next: &dyn Any, fields: Attributes);
    fn same(&self, other: &dyn Any) -> bool;
    fn diff(&self, old: &dyn Any) -> Attributes;
    fn name(&self) -> &'static str;
}
impl<T: HostProps> Properties for T {
    fn strings(&self, bits: u64, visit: &mut dyn FnMut(u8, Option<strings::StringSource<'_>>)) {
        self.visit_strings(bits, visit);
    }
    fn any_mut(&mut self) -> &mut dyn Any {
        self
    }
    fn patch(&mut self, next: &dyn Any, fields: Attributes) {
        self.apply_fields(next.downcast_ref().unwrap(), fields);
    }
    fn diff(&self, old: &dyn Any) -> Attributes {
        self.changed(old.downcast_ref::<T>().unwrap())
    }
    fn any(&self) -> &dyn Any {
        self
    }
    fn same(&self, other: &dyn Any) -> bool {
        other.downcast_ref::<T>() == Some(self)
    }
    fn name(&self) -> &'static str {
        type_name::<T>()
    }
}
impl Host {
    pub fn props<P: 'static>(&self) -> Option<&P> {
        self.0.any().downcast_ref()
    }
    pub fn is<P: 'static>(&self) -> bool {
        self.0.any().is::<P>()
    }
    fn same_kind(&self, other: &Host) -> bool {
        self.0.any().type_id() == other.0.any().type_id()
    }
}
impl PartialEq for Host {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0) || self.0.same(other.0.any())
    }
}
impl fmt::Debug for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0.name())
    }
}

trait Scope {
    fn identity(&self) -> *const ();
    fn enter(&self);
    fn exit(&self);
}

/// Immutable description of one UI subtree. Cloning shares its contents.
#[derive(Clone)]
pub struct Element {
    key: Option<Rc<str>>,
    kind: Rc<Kind>,
}
enum Kind {
    Component(Rc<dyn Component>),
    Host(Host, Children),
    Fragment(Children),
    Provider(Rc<dyn Scope>, Element),
}
impl Element {
    fn new(kind: Kind) -> Self {
        Self {
            key: None,
            kind: Rc::new(kind),
        }
    }
    pub fn host<P: HostProps>(props: P, children: Children) -> Self {
        Self::new(Kind::Host(Host(Rc::new(props)), children))
    }
    pub fn fragment(children: Children) -> Self {
        Self::new(Kind::Fragment(children))
    }
    pub fn empty() -> Self {
        Self::fragment(children())
    }
    pub fn key(mut self, key: impl ToString) -> Self {
        self.key = Some(Rc::from(key.to_string()));
        self
    }
    fn provider(scope: Rc<dyn Scope>, child: Element) -> Self {
        Self::new(Kind::Provider(scope, child))
    }
}

impl Default for Element {
    fn default() -> Self {
        Self::empty()
    }
}
