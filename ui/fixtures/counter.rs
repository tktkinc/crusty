// Consumed directly by Crusty. The application defines this host's typed API.
extern crate ui;
use ui::prelude::*;

#[derive(Clone, PartialEq)]
struct Button {
    value: i32,
    on_click: Callback,
}

host_props!(Button { value, on_click });

impl IntoElement for Button {
    fn into_element(self) -> Element {
        Element::host(self, Children::new())
    }
}

component! {
    fn Counter(cx, props: { initial: i32 }) {
        let count = cx.use_state(|| props.initial);
        let value = count.get();
        let increment = cx.use_callback((), move |()| count.update(|n| n + 1));
        jsx! { <Button value={value} on_click={increment} /> }
    }
}

#[derive(Default)]
struct Screen {
    button: Option<Button>,
    updates: u32,
}

impl Renderer for Screen {
    fn apply(&mut self, change: Change) {
        match change {
            Change::Create { host, .. } | Change::Update { host, .. } => {
                self.button = Some(host.props::<Button>().unwrap().clone());
                self.updates += 1;
            }
            Change::Remove { .. } => self.button = None,
            Change::Place { .. } => {}
        }
    }
}

pub fn demo() -> i32 {
    let mut root = Root::new(Screen::default());
    root.render(jsx! { <Counter initial={1} /> });
    let button = root.renderer().button.as_ref().unwrap();
    let start = button.value;
    button.on_click.call(());
    button.on_click.call(());
    assert!(root.flush());
    assert!(!root.flush());
    assert_eq!(root.renderer().updates, 2);
    let result = root.renderer().button.as_ref().unwrap().value;
    assert_eq!(result, start + 2);
    root.unmount();
    assert!(root.renderer().button.is_none());
    result
}
