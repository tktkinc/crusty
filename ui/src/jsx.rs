//! Typed JSX without a procedural macro or a second compiler.

/// Construct one element, checking props with ordinary Rust struct literals.
///
/// ```
/// use ui::prelude::*;
/// component! {
///     fn Panel(_cx, props: { children: Children }) {
///         Element::fragment(props.children.clone())
///     }
/// }
/// component! {
///     fn Label(_cx, props: { text: &'static str }) {
///         props.text.into_element()
///     }
/// }
/// let status = "ready";
/// let view: Element = jsx! {
///     <Panel>
///         <Label key="title" text="Status" />
///         {status}
///     </Panel>
/// };
/// ```
///
/// Tags are struct paths. Attributes use literals or Rust expressions in braces.
/// A paired tag supplies a `children` field, including for an empty pair. A
/// self-closing tag supplies only its explicit props. `key` belongs to the
/// element and is never forwarded as a prop. Use `<>...</>` for a fragment.
///
/// Closing names must match, even when both components have the same props.
///
/// ```compile_fail
/// use ui::prelude::*;
/// component! { fn A(_cx, _p: { children: Children }) { Element::empty() } }
/// component! { fn B(_cx, _p: { children: Children }) { Element::empty() } }
/// let _ = jsx! { <A>"text"</B> };
/// ```
///
/// Only one key can be attached to an element.
///
/// ```compile_fail
/// use ui::prelude::*;
/// component! { fn A(_cx, _p: {}) { Element::empty() } }
/// let _ = jsx! { <A key="one" key="two" /> };
/// ```
#[macro_export]
macro_rules! jsx {
    (< $($input:tt)*) => { $crate::__ui_jsx!(@open [] $($input)*) };
    ($value:expr) => { $crate::IntoElement::into_element($value) };
}

/// Implementation of [`jsx!`]. The stack stores each parent's opening tag,
/// props, key and children while parsing a nested tag.
#[doc(hidden)]
#[macro_export]
macro_rules! __ui_jsx {
    (@open $stack:tt > $($rest:tt)*) => {
        $crate::__ui_jsx!(@children [$stack] [] $($rest)*)
    };
    (@open $stack:tt $tag:ident $($rest:tt)*) => {
        $crate::__ui_jsx!(@props $stack [$tag] [] [] $($rest)*)
    };

    (@props $stack:tt [$($tag:tt)+] [] [] :: $name:ident $($rest:tt)*) => {
        $crate::__ui_jsx!(@props $stack [$($tag)+ :: $name] [] [] $($rest)*)
    };
    (@props $stack:tt $tag:tt $fields:tt [] key = $key:tt $($rest:tt)*) => {
        $crate::__ui_jsx!(@props $stack $tag $fields [.key($crate::__ui_jsx!(@value $key))] $($rest)*)
    };
    (@props $stack:tt $tag:tt $fields:tt $key:tt key = $($rest:tt)*) => {
        compile_error!("duplicate JSX key")
    };
    (@props $stack:tt $tag:tt [$($fields:tt)*] $key:tt $name:ident = $value:tt $($rest:tt)*) => {
        $crate::__ui_jsx!(@props $stack $tag [$($fields)* $name: $crate::__ui_jsx!(@value $value),] $key $($rest)*)
    };
    (@props $stack:tt [$($tag:tt)+] [$($fields:tt)*] [$($key:tt)*] / > $($rest:tt)*) => {
        $crate::__ui_jsx!(@emit $stack [
            $crate::IntoElement::into_element($($tag)+ { $($fields)* }) $($key)*
        ] $($rest)*)
    };
    (@props $stack:tt $tag:tt $fields:tt $key:tt > $($rest:tt)*) => {
        $crate::__ui_jsx!(@children [$stack $tag $fields $key] [] $($rest)*)
    };
    (@props $($bad:tt)*) => {
        compile_error!("expected a JSX prop such as name={value}, '>' or '/>'")
    };
    (@value { $value:expr }) => { $value };
    (@value $value:tt) => { $value };

    (@children [$stack:tt] $items:tt < / > $($rest:tt)*) => {
        $crate::__ui_jsx!(@emit $stack [
            $crate::Element::fragment($crate::__ui_jsx!(@list $items))
        ] $($rest)*)
    };
    (@children [$stack:tt [$($tag:tt)+] [$($fields:tt)*] [$($key:tt)*]] $items:tt
        < / $($end:ident)::+ > $($rest:tt)*) => {
        $crate::__ui_jsx!(@emit $stack [{
            // A literal matcher checks the complete closing path at expansion time.
            macro_rules! __ui_expect_tag { ($($tag)+) => {}; }
            __ui_expect_tag!($($end)::+);
            $crate::IntoElement::into_element($($tag)+ {
                $($fields)* children: $crate::__ui_jsx!(@list $items),
            }) $($key)*
        }] $($rest)*)
    };
    (@children $parent:tt $items:tt < / $($rest:tt)*) => {
        compile_error!("expected matching JSX closing tag or fragment")
    };
    (@children $parent:tt $items:tt < $($rest:tt)*) => {
        $crate::__ui_jsx!(@open [$parent $items] $($rest)*)
    };
    (@children $parent:tt [$($items:tt)*] { $value:expr } $($rest:tt)*) => {
        $crate::__ui_jsx!(@children $parent [$($items)* $crate::IntoElement::into_element($value),] $($rest)*)
    };
    (@children $parent:tt [$($items:tt)*] $value:literal $($rest:tt)*) => {
        $crate::__ui_jsx!(@children $parent [$($items)* $crate::IntoElement::into_element($value),] $($rest)*)
    };
    (@children $($bad:tt)*) => {
        compile_error!("expected a child tag, quoted text, {expression} or closing tag")
    };

    (@list []) => { $crate::children() };
    (@list [$($item:expr,)+]) => {{
        let mut children = $crate::children();
        $(children.push($item);)+
        children
    }};
    (@emit [$parent:tt [$($items:tt)*]] [$node:expr] $($rest:tt)*) => {
        $crate::__ui_jsx!(@children $parent [$($items)* $node,] $($rest)*)
    };
    (@emit [] [$node:expr]) => { $node };
    (@emit [] [$node:expr] $($rest:tt)+) => {
        compile_error!("wrap multiple JSX roots in <>...</>")
    };
}
