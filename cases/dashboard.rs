// A tree of statically specialized lists. Each list owns stable keyed hook
// state. The host sees a checksum of typed view updates, never a DOM.
trait Component {
    type Props: Copy;
    type State: Copy;
    type View: Copy;
    fn props(key: usize, reading: i64, selected: bool) -> Self::Props;
    fn same(a: Self::Props, b: Self::Props) -> bool;
    fn initial(key: usize) -> Self::State;
    fn render(p: Self::Props, state: &mut Self::State) -> Self::View;
    fn patch(old: Self::View, new: Self::View) -> i64;
    fn blank() -> Self::View;
}
#[derive(Copy, Clone)]
struct Props<const ID: usize> {
    key: usize,
    reading: i64,
    selected: bool,
}
#[derive(Copy, Clone)]
struct Hooks<const ID: usize> {
    count: i64,
    smooth: i64,
}
#[derive(Copy, Clone)]
struct Card<const ID: usize> {
    level: i64,
    accent: i64,
    badge: i64,
}
struct Row<const ID: usize, const SCALE: i64>;
impl<const ID: usize, const SCALE: i64> Component for Row<ID, SCALE> {
    type Props = Props<ID>;
    type State = Hooks<ID>;
    type View = Card<ID>;
    fn props(key: usize, reading: i64, selected: bool) -> Props<ID> {
        Props {
            key,
            reading,
            selected,
        }
    }
    fn same(a: Props<ID>, b: Props<ID>) -> bool {
        a.reading == b.reading && a.selected == b.selected && a.key == b.key
    }
    fn initial(key: usize) -> Hooks<ID> {
        Hooks {
            count: 0,
            smooth: key as i64,
        }
    }
    fn render(p: Props<ID>, s: &mut Hooks<ID>) -> Card<ID> {
        s.count += 1;
        s.smooth = (3 * s.smooth + p.reading) / 4;
        Card {
            level: s.smooth * SCALE,
            accent: if p.selected { 100 + ID as i64 } else { 0 },
            badge: s.count + p.key as i64,
        }
    }
    fn patch(old: Card<ID>, new: Card<ID>) -> i64 {
        let mut out = 0;
        if old.level != new.level {
            out += new.level * 3;
        }
        if old.accent != new.accent {
            out += new.accent * 5 + 1;
        }
        if old.badge != new.badge {
            out += new.badge * 7;
        }
        out
    }
    fn blank() -> Card<ID> {
        Card {
            level: 0,
            accent: 0,
            badge: 0,
        }
    }
}
#[derive(Copy, Clone)]
struct Fiber<P: Copy, S: Copy, V: Copy> {
    props: P,
    state: S,
    view: V,
    position: usize,
    mounted: bool,
}
fn reconcile<C: Component>(
    node: &mut Fiber<C::Props, C::State, C::View>,
    p: C::Props,
    position: usize,
) -> i64 {
    let mut delta = 0;
    if node.mounted && node.position != position {
        delta = position as i64 + 1;
    }
    node.position = position;
    if node.mounted && C::same(node.props, p) {
        return delta;
    }
    node.mounted = true;
    node.props = p;
    let view = C::render(p, &mut node.state);
    delta += C::patch(node.view, view);
    node.view = view;
    delta
}
fn list<C: Component, const N: usize>(seed: i64, frames: usize) -> i64 {
    let first = Fiber {
        props: C::props(0, 0, false),
        state: C::initial(0),
        view: C::blank(),
        position: 0,
        mounted: false,
    };
    let mut nodes = [first; N];
    let mut readings = [seed; N];
    let mut k = 0;
    while k < N {
        nodes[k].state = C::initial(k);
        readings[k] += k as i64;
        k += 1;
    }
    let mut total = 0;
    let mut t = 0;
    while t < frames {
        let selected = (t * 3 + seed as usize) % N;
        readings[(t * 7) % N] += t as i64 + 2;
        let mut pos = 0;
        while pos < N {
            let key = (pos + t / 3) % N;
            let props = C::props(key, readings[key], key == selected);
            total += reconcile::<C>(&mut nodes[key], props, pos);
            pos += 1;
        }
        t += 1;
    }
    total
}
fn panel<const ID: usize>(seed: i64, frames: usize) -> i64 {
    list::<Row<ID, 2>, 8>(seed + ID as i64, frames)
        + list::<Row<ID, 5>, 16>(seed + 2 * ID as i64, frames)
}

macro_rules! dashboard {
 ($n:expr, $frames:expr; $($id:literal),*) => {0 $(+ panel::<$id>($n,$frames))*};
}

pub fn run(seed: i64) -> i64 {
    let seed = seed & 1023;
    dashboard!(seed,12;0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15)
}
