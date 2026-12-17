//! A tiny HTML host for Crusty development previews. The browser gets changes,
//! never Rust pointers or callbacks. The runtime owns a single shared root.
#![no_std]
extern crate alloc;
use alloc::{collections::BTreeMap, string::String, vec::Vec};
use core::fmt::Write;
use ui::prelude::*;

#[derive(Clone, PartialEq)]
struct Tag {
    name: &'static str,
    class: &'static str,
    disabled: bool,
    click: Option<Callback>,
}
host_props!(Tag {
    name,
    class,
    disabled,
    click
});
macro_rules! tags {
    ($($ty:ident => $html:literal),*) => {$(
        pub struct $ty { pub class: &'static str, pub children: Children }
        impl IntoElement for $ty {
            fn into_element(self)->Element{
                Element::host(Tag{name:$html,class:self.class,disabled:false,click:None},self.children)
            }
        }
    )*};
}
tags!(Div=>"div", Span=>"span", Heading=>"h1", Paragraph=>"p", Section=>"section", Row=>"header", Output=>"output");

pub struct Button {
    pub class: &'static str,
    pub on_click: Callback,
    pub disabled: bool,
    pub children: Children,
}
impl IntoElement for Button {
    fn into_element(self) -> Element {
        Element::host(
            Tag {
                name: "button",
                class: self.class,
                disabled: self.disabled,
                click: Some(self.on_click),
            },
            self.children,
        )
    }
}
unsafe extern "C" {
    fn preview_next() -> u64;
    fn preview_emit(p: *const u8, len: usize);
}
fn quote(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\0'..='\u{1f}' => write!(out, "\\u{:04x}", c as u32).unwrap(),
            _ => out.push(c),
        }
    }
    out.push('"');
}

#[derive(Default)]
struct Browser {
    clicks: BTreeMap<u64, Callback>,
    out: String,
}
impl Browser {
    fn emit(&mut self, changes: &mut Vec<Change>) {
        let out = &mut self.out;
        out.clear();
        out.push('[');
        for op in changes.drain(..) {
            let mark = out.len();
            if mark > 1 {
                out.push(',');
            }
            match op {
                Change::Create { id, ref host } | Change::Update { id, ref host, .. } => {
                    let id = id.get();
                    let update = match &op {
                        Change::Update { changed, .. } => Some(*changed),
                        _ => None,
                    };
                    if let Some(txt) = host.props::<Text>() {
                        write!(out, "[\"text\",{id},").unwrap();
                        quote(out, &txt.0.read());
                    } else {
                        let tag = host.props::<Tag>().expect("unsupported web host");
                        if let Some(callback) = &tag.click {
                            self.clicks.insert(id, callback.clone());
                        } else {
                            self.clicks.remove(&id);
                        }
                        if let Some(fields) = update {
                            if fields.contains("name") {
                                write!(out, "[\"replace\",{id},\"{}\",", tag.name).unwrap();
                            } else {
                                if !fields.contains("class") && !fields.contains("disabled") {
                                    out.truncate(mark);
                                    continue;
                                }
                                write!(out, "[\"update\",{id},").unwrap();
                            }
                        } else {
                            write!(out, "[\"create\",{id},\"{}\",", tag.name).unwrap();
                        }
                        let changed = |s| {
                            update
                                .is_none_or(|fields| fields.contains(s) || fields.contains("name"))
                        };
                        if changed("class") {
                            quote(out, tag.class);
                        } else {
                            out.push_str("null");
                        }
                        out.push(',');
                        if changed("disabled") {
                            write!(out, "{}", tag.disabled).unwrap();
                        } else {
                            out.push_str("null");
                        }
                    }
                }
                Change::Place {
                    parent,
                    child,
                    before,
                } => {
                    write!(out, "[\"place\",{},", child.get()).unwrap();
                    for (i, node) in [parent, before].into_iter().enumerate() {
                        if i > 0 {
                            out.push(',');
                        }
                        if let Some(n) = node {
                            write!(out, "{}", n.get()).unwrap();
                        } else {
                            out.push_str("null");
                        }
                    }
                }
                Change::Remove { id } => {
                    self.clicks.remove(&id.get());
                    write!(out, "[\"remove\",{}", id.get()).unwrap();
                }
            }
            out.push(']');
        }
        out.push_str("]\n");
        // SAFETY: the host consumes this slice synchronously before returning.
        unsafe { preview_emit(out.as_ptr(), out.len()) }
    }
}

pub fn run(view: Element) -> i32 {
    let mut root = Root::new(Vec::new());
    root.request_render(view);
    let mut browser = Browser::default();
    let mut batch = Vec::new();
    loop {
        root.pull_batch(&mut batch);
        browser.emit(&mut batch);
        if root.is_dirty() {
            continue;
        }
        // SAFETY: the host returns an opaque node ID, or MAX on EOF.
        let id = unsafe { preview_next() };
        if id == u64::MAX {
            break;
        }
        if let Some(cb) = browser.clicks.get(&id) {
            cb.call(());
        }
    }
    0
}
