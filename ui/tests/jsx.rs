use std::{cell::Cell, rc::Rc};
use ui::{Callback, Children, Element, IntoElement, jsx};

struct Panel {
    count: usize,
    children: Children,
}

impl IntoElement for Panel {
    fn into_element(self) -> Element {
        assert_eq!(self.children.len(), self.count);
        Element::fragment(self.children)
    }
}

mod controls {
    use super::*;

    pub struct Button {
        pub value: i32,
        pub on_click: Callback<i32>,
        pub children: Children,
    }

    impl IntoElement for Button {
        fn into_element(self) -> Element {
            assert_eq!(self.children.len(), 1);
            self.on_click.call(self.value);
            Element::fragment(self.children)
        }
    }

    pub struct Label {
        pub text: &'static str,
    }

    impl IntoElement for Label {
        fn into_element(self) -> Element {
            self.text.into_element()
        }
    }
}

#[test]
fn nested_paths_fragments_and_typed_handlers() {
    let clicks = Rc::new(Cell::new(0));
    let sink = clicks.clone();
    let label = "Add";
    let extra = Some(controls::Label { text: "Extra" });
    let _: Element = jsx! {
        <Panel count={2 + 2}>
            <controls::Button
                key="submit"
                value={40 + 2}
                on_click={Callback::new(move |value| sink.set(value))}
            >
                {label}
            </controls::Button>
            <><controls::Label text="Ready" key={1}/>"!"</>
            {extra}
            <Panel count=0></Panel>
        </Panel>
    };
    assert_eq!(clicks.get(), 42);
}

#[test]
fn props_key_and_children_are_evaluated_once() {
    let evaluations = Cell::new(0);
    let once = |value| {
        evaluations.set(evaluations.get() + 1);
        value
    };
    let _: Element = jsx! {
        <Panel count={once(2)} key={once(1)}>
            {once(21)}
            {once(42)}
        </Panel>
    };
    assert_eq!(evaluations.get(), 4);
}

#[test]
fn dynamic_children_and_empty_fragment() {
    let list: Children = (0..3)
        .map(|id| jsx! { <controls::Label key={id} text="row" /> })
        .collect();
    // A computed list is one fragment, preserving a boundary between lists.
    let _: Element = jsx! { <Panel count=2>{list}<></></Panel> };
}
