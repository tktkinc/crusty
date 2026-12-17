//! Measure steady-state writes and pulls, without platform rendering.
use std::{
    cell::{Cell, RefCell},
    hint::black_box,
    rc::Rc,
    time::Instant,
};
use ui::prelude::*;

#[derive(Clone, PartialEq)]
struct Value {
    n: usize,
}
host_props!(Value { n });
type Slot = Rc<RefCell<Option<State<usize>>>>;
struct Row {
    offset: usize,
    slot: Slot,
    renders: Rc<Cell<usize>>,
}
impl Component for Row {
    fn render(&self, cx: &mut Hooks) -> Element {
        self.renders.set(self.renders.get() + 1);
        let state = cx.use_state(|| 0);
        if self.slot.borrow().is_none() {
            self.slot.replace(Some(state.clone()));
        }
        Element::host(
            Value {
                n: self.offset + state.get(),
            },
            Children::new(),
        )
    }
}
fn run(n: usize, dirty: usize, writes: usize, frames: usize) {
    let renders = Rc::new(Cell::new(0));
    let slots: Vec<Slot> = (0..n).map(|_| Slot::default()).collect();
    let rows = slots
        .iter()
        .enumerate()
        .map(|(i, s)| {
            Row {
                offset: 0,
                slot: s.clone(),
                renders: renders.clone(),
            }
            .into_element()
            .key(i)
        })
        .collect();
    let mut root = Root::new(Vec::<Change>::new());
    root.render(Element::host((), rows));
    let mut batch = Vec::new();
    root.pull_batch(&mut batch);
    let states: Vec<_> = slots.iter().map(|s| s.borrow().clone().unwrap()).collect();
    let mut times = Vec::with_capacity(frames);
    let mut write_ns = 0;
    for f in 0..frames + 8 {
        batch.clear();
        renders.set(0);
        let start = Instant::now();
        for d in 0..dirty {
            let s = &states[(f * 17 + d * 37) % n];
            for i in 1..=writes {
                s.set(black_box(f * writes + i));
            }
        }
        let pull = Instant::now();
        root.pull_batch(&mut batch);
        let elapsed = pull.elapsed();
        assert_eq!(batch.len(), dirty);
        assert_eq!(renders.get(), dirty);
        assert!(
            batch
                .iter()
                .all(|c| matches!(c,Change::Update{changed,..} if changed.bits()==1))
        );
        if f >= 8 {
            times.push(elapsed.as_nanos());
            write_ns += (pull - start).as_nanos();
        }
    }
    times.sort_unstable();
    println!(
        "{n} rows, {dirty} dirty x {writes} writes: {} renders, mean writes {} ns, pull p50 {} ns p95 {} ns",
        renders.get(),
        write_ns / frames as u128,
        times[frames / 2],
        times[frames * 95 / 100]
    );
}
// Same tree, same final update to row 0. Only the owner of state changes.
struct List {
    slots: Vec<Slot>,
    parent: Slot,
    renders: Rc<Cell<usize>>,
}
impl Component for List {
    fn render(&self, cx: &mut Hooks) -> Element {
        let v = cx.use_state(|| 0);
        self.parent.replace(Some(v.clone()));
        let rows = self
            .slots
            .iter()
            .enumerate()
            .map(|(i, s)| {
                Row {
                    offset: if i == 0 { v.get() } else { 0 },
                    slot: s.clone(),
                    renders: self.renders.clone(),
                }
                .into_element()
                .key(i)
            })
            .collect();
        Element::host((), rows)
    }
}
fn owner_cost(n: usize) {
    let mut root = Root::new(Vec::new());
    let mut batch = Vec::new();
    let slots: Vec<Slot> = (0..n).map(|_| Slot::default()).collect();
    let leaf = slots[0].clone();
    let parent = Slot::default();
    let renders = Rc::new(Cell::new(0));
    root.request_render(
        List {
            slots,
            parent: parent.clone(),
            renders: renders.clone(),
        }
        .into_element(),
    );
    root.pull_batch(&mut batch);
    let leaf = leaf.borrow().clone().unwrap();
    let parent = parent.borrow().clone().unwrap();
    let mut times = [Vec::new(), Vec::new()];
    for i in 1..=70 {
        for (k, state) in [&leaf, &parent].into_iter().enumerate() {
            renders.set(0);
            state.set(i);
            let t = Instant::now();
            root.pull_batch(&mut batch);
            let elapsed = t.elapsed().as_nanos();
            assert!(matches!(batch.as_slice(),[Change::Update{changed,..}] if changed.bits()==1));
            assert_eq!(renders.get(), if k == 0 { 1 } else { n });
            if i > 10 {
                times[k].push(elapsed);
            }
        }
    }
    for values in &mut times {
        values.sort_unstable();
    }
    println!(
        "{n} rows, one emitted update, pull p50: leaf {} ns, list {} ns",
        times[0][30], times[1][30]
    );
}
fn direct(n: usize) {
    let mut root = Root::new(MutationQueue::default());
    let mut batch = Vec::new();
    root.render(Element::fragment(
        (0..n)
            .map(|_| Element::host(Value { n: 0 }, Vec::new()))
            .collect(),
    ));
    let queue = root.renderer_mut();
    queue.pull_batch(&mut batch);
    let ids: Vec<_> = batch
        .iter()
        .filter_map(|op| match op {
            Change::Create { id, .. } => Some(*id),
            _ => None,
        })
        .collect();
    let mut times = Vec::with_capacity(1000);
    for f in 1..=1020 {
        let id = ids[(f * 37) % n];
        let start = Instant::now();
        for v in 0..100 {
            queue
                .set::<Value>(id, |p| p.n = black_box(f * 100 + v))
                .unwrap();
        }
        queue.pull_batch(&mut batch);
        let elapsed = start.elapsed().as_nanos();
        assert!(
            matches!(batch.as_slice(),[Change::Update{id:actual,host,..}] if *actual==id && host.props::<Value>().unwrap().n==f*100+99)
        );
        if f > 20 {
            times.push(elapsed);
        }
    }
    times.sort_unstable();
    println!(
        "{n} nodes, 100 direct setters + pull, one update, no components: p50 {} ns p95 {} ns",
        times[500], times[950]
    );
}
fn main() {
    for n in [100, 1000, 10000] {
        direct(n);
    }
    for n in [100, 1000, 10000] {
        owner_cost(n);
    }
    for (n, d, w, f) in [
        (10000, 0, 0, 1000),
        (1000, 1, 100, 250),
        (10000, 1, 100, 100),
        (10000, 100, 10, 100),
        (10000, 10000, 1, 60),
    ] {
        run(n, d, w, f);
    }
}
