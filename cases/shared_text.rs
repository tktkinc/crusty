// Ordinary app code. Only the renderer knows about string pools.
use alloc::format;
use ui::prelude::*;

#[derive(Clone, PartialEq)]
pub struct Label {
    pub title: UiString,
    pub hint: Option<&'static str>,
    pub color: u32,
}
host_props!(Label { title, hint, color });

impl IntoElement for Label {
    fn into_element(self) -> Element {
        Element::host(self, Children::new())
    }
}

pub fn view(count: u32) -> Element {
    label(format!("Café {count}").into())
}

pub fn label(title: UiString) -> Element {
    jsx!(<Label title={title} hint={Some("λ🙂")} color={5}/>)
}
