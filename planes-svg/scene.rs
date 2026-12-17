// Appended to the existing no_std Planes model by check.sh.
pub mod scene {
    use super::*;
    use core::mem;

    #[derive(Debug, PartialEq)]
    pub enum Element {
        Window(&'static str, String),
        PlaceControl(Vec<String>, usize),
        FlightMap,
        Loading(usize, usize),
        Sheet(String, String),
        Table,
        Cell(&'static str, String),
        Svg(f64, f64),
        G {
            opacity: f64,
            transform: Transform,
        },
        Rect {
            bounds: [f64; 4],
            paint: Paint,
        },
        Circle(f64, f64, f64, u32),
        Image {
            tile: usize,
            bounds: [f64; 4],
        },
        Path {
            shape: Shape,
            color: u32,
            width: f64,
        },
        Text {
            at: [f64; 2],
            value: String,
            color: u32,
        },
    }
    #[derive(Debug, PartialEq)]
    pub enum Paint {
        Background,
        Card { selected: bool },
    }
    #[derive(Debug, PartialEq)]
    pub enum Transform {
        None,
        Translate(f64, f64),
        RotateScale(f64, f64),
    }
    #[derive(Debug, PartialEq)]
    pub enum Shape {
        Segment([f64; 4]),
        Dashed([f64; 4]),
        Glyph(Kind, usize),
    }
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
    pub enum Key {
        Slot(&'static str),
        Index(usize),
        Flight(String),
    }
    use Element::{Rect, *};
    use Key::{Flight, Index, Slot};
    pub struct Tree {
        pub key: Key,
        pub element: Element,
        pub children: Vec<Tree>,
        pub id: u64,
    }
    impl Tree {
        fn new(key: Key, element: Element, children: Vec<Self>) -> Self {
            Self {
                key,
                element,
                children,
                id: 0,
            }
        }
        fn leaf(key: Key, element: Element) -> Self {
            Self::new(key, element, Vec::new())
        }
        pub fn find(&self, key: &Key) -> Option<&Self> {
            if self.key == *key {
                Some(self)
            } else {
                self.children.iter().find_map(|c| c.find(key))
            }
        }
        pub fn count(&self) -> usize {
            1 + self.children.iter().map(Self::count).sum::<usize>()
        }
    }
    fn group(key: Key, children: Vec<Tree>) -> Tree {
        Tree::new(
            key,
            G {
                opacity: 1.,
                transform: Transform::None,
            },
            children,
        )
    }
    fn rgb([r, g, b]: [u8; 3]) -> u32 {
        u32::from_be_bytes([0, r, g, b])
    }
    fn segment(a: Point, b: Point) -> [f64; 4] {
        [a.x, a.y, b.x, b.y]
    }
    fn path(key: Key, shape: Shape, color: u32, width: f64) -> Tree {
        Tree::leaf(
            key,
            Path {
                shape,
                color,
                width,
            },
        )
    }
    fn glyph(kind: Kind, color: u32, heading: f64, scale: f64) -> Tree {
        let widths: &[f64] = if kind == Kind::Helicopter {
            &[3.2, 2.6, 0., 1.6, 0.]
        } else {
            &[2.5, 0.]
        };
        let outlines = if kind == Kind::Helicopter { 3 } else { 1 };
        let parts = widths
            .iter()
            .enumerate()
            .map(|(i, &width)| {
                path(
                    Index(i),
                    Shape::Glyph(kind, i),
                    if i < outlines { 0 } else { color },
                    width,
                )
            })
            .collect();
        Tree::new(
            Slot("heading"),
            G {
                opacity: 1.,
                transform: Transform::RotateScale(heading, scale),
            },
            vec![group(Slot("shapes"), parts)],
        )
    }
    fn card(label: &Label, selected: bool, record: bool, marker: Option<&Marker>) -> Tree {
        let r = label.bounds;
        let c = &label.card;
        let mut children = vec![Tree::leaf(
            Slot("box"),
            Rect {
                bounds: [r.x, r.y, r.w, r.h],
                paint: Paint::Card { selected },
            },
        )];
        let mut x = r.x + 6.;
        if record {
            if let Some(m) = marker {
                children.push(Tree::new(
                    Slot("icon"),
                    G {
                        opacity: 1.,
                        transform: Transform::Translate(x, r.y + r.h / 2.),
                    },
                    vec![glyph(m.kind, rgb(m.color), m.heading, 0.8)],
                ));
                x += 24.;
            }
        }
        let mut lines = Vec::new();
        let mut y = r.y + 12.;
        let text = |name, value, x, y, color| {
            Tree::leaf(
                Slot(name),
                Text {
                    at: [x, y],
                    value,
                    color,
                },
            )
        };
        if record {
            lines.push(text("header", "Record".into(), x, y, 0xaaaaaa));
            y += 12.;
        }
        lines.push(text(
            "ident",
            c.ident.clone(),
            x,
            y,
            if c.watched { 0xffb547 } else { 0xffffff },
        ));
        y += 13.;
        let mut stats = Vec::new();
        if let Some(alt) = &c.altitude {
            stats.push(text("alt", alt.clone(), x, y, 0x99ddff))
        }
        if let Some(gs) = c.speed {
            stats.push(text(
                "speed",
                format!("{gs:.0} kt"),
                if c.altitude.is_some() {
                    r.x + r.w - 6.
                } else {
                    x
                },
                y,
                rgb(speed_color(gs)),
            ))
        }
        if !stats.is_empty() {
            lines.push(group(Slot("stats"), stats));
            y += 12.;
        }
        if let (Some(wind), Some(_)) = (c.wind, c.speed) {
            lines.push(text(
                "wind",
                format!("wind {wind:+} kt"),
                x,
                y,
                if wind > 0 { 0x44dd99 } else { 0xff6655 },
            ));
            y += 11.;
        }
        if !c.aircraft.is_empty() {
            lines.push(text("type", c.aircraft.clone(), x, y, 0xaaaaaa))
        }
        children.push(group(Slot("lines"), lines));
        Tree::new(
            if record {
                Slot("record-card")
            } else {
                Flight(label.id.clone())
            },
            G {
                opacity: label.alpha,
                transform: Transform::None,
            },
            children,
        )
    }

    pub struct Layers {
        pub ready: [bool; 24],
        pub revealed: bool,
        pub airports: Vec<Point>,
        pub home: Option<Point>,
    }
    impl Layers {
        // Two synthetic 4x3 tile grids. Reference tiles appear above the base layer.
        pub fn svg(&self, frame: &Frame, selected: Option<&str>) -> Tree {
            let w = frame.size.x.max(1.);
            let h = frame.size.y.max(1.);
            let tiles = (0..24)
                .filter(|&i| self.ready[i])
                .map(|i| {
                    Tree::leaf(
                        Index(i),
                        Image {
                            tile: i,
                            bounds: [
                                (i % 4) as f64 * w / 4.,
                                (i % 12 / 4) as f64 * h / 3.,
                                w / 4. + 0.5,
                                h / 3. + 0.5,
                            ],
                        },
                    )
                })
                .collect();
            let mut points: Vec<_> = self
                .airports
                .iter()
                .enumerate()
                .map(|(i, p)| Tree::leaf(Index(i), Circle(p.x, p.y, 3., 0xaaaaaa)))
                .collect();
            if let Some(p) = self.home {
                points.push(Tree::leaf(Slot("ring"), Circle(p.x, p.y, 5., 0xffffff)));
                points.push(Tree::leaf(Slot("home"), Circle(p.x, p.y, 3.5, 0xffb547)));
            }
            let mut planes = Vec::new();
            let mut tips = Vec::new();
            let mut trails = Vec::new();
            let mut by_id = BTreeMap::new();
            for m in &frame.markers {
                if !(m.point.x.is_finite() && m.point.y.is_finite()) {
                    continue;
                }
                by_id.insert(m.id.as_str(), m);
                let key = || Flight(m.id.clone());
                let color = rgb(m.color);
                if let Some(&end) = m.trail.last() {
                    let parts = m
                        .trail
                        .windows(2)
                        .enumerate()
                        .map(|(i, p)| {
                            path(Index(i), Shape::Segment(segment(p[0], p[1])), color, 1.5)
                        })
                        .collect();
                    trails.push(Tree::new(
                        key(),
                        G {
                            opacity: m.opacity,
                            transform: Transform::None,
                        },
                        parts,
                    ));
                    tips.push(path(
                        key(),
                        Shape::Segment(segment(end, m.point)),
                        color,
                        1.5,
                    ));
                }
                planes.push(Tree::new(
                    key(),
                    G {
                        opacity: m.opacity,
                        transform: Transform::Translate(m.point.x, m.point.y),
                    },
                    vec![glyph(m.kind, color, m.heading, 1.)],
                ));
            }
            let mut layers = vec![
                group(Slot("tiles"), tiles),
                group(Slot("airports"), points),
                group(Slot("trails"), trails),
                group(Slot("tips"), tips),
            ];
            let record = frame
                .record
                .as_ref()
                .and_then(|r| by_id.get(r.id.as_str()).copied());
            if let Some(m) = record {
                let mut pieces = Vec::new();
                for (pass, width) in [6., 2.].into_iter().enumerate() {
                    for (i, p) in m.trail.windows(2).enumerate() {
                        pieces.push(path(
                            Index(2 * i + pass),
                            Shape::Segment(segment(p[0], p[1])),
                            [0xff5544, 0xffbb22, 0x55ee88, 0x5599ff][i % 4],
                            width,
                        ))
                    }
                }
                layers.push(group(Slot("rainbow"), pieces));
            }
            let mut leaders = Vec::new();
            let mut cards = Vec::new();
            for c in &frame.cards {
                if let Some(m) = by_id.get(c.id.as_str()) {
                    let r = c.bounds;
                    leaders.push(path(
                        Flight(c.id.clone()),
                        Shape::Dashed([m.point.x, m.point.y, r.x + r.w / 2., r.y + r.h / 2.]),
                        rgb(m.color),
                        1.,
                    ));
                }
                cards.push(card(c, selected == Some(c.id.as_str()), false, None));
            }
            if let Some(c) = &frame.record {
                cards.push(card(c, false, true, record))
            }
            layers.push(group(Slot("leaders"), leaders));
            layers.push(group(Slot("planes"), planes));
            if frame.size.x > 0. {
                layers.push(group(Slot("cards"), cards))
            }
            Tree::new(
                Slot("svg"),
                Svg(w, h),
                vec![
                    Tree::leaf(
                        Slot("background"),
                        Rect {
                            bounds: [0., 0., w, h],
                            paint: Paint::Background,
                        },
                    ),
                    Tree::new(
                        Slot("layers"),
                        G {
                            opacity: if self.revealed { 1. } else { 0. },
                            transform: Transform::None,
                        },
                        layers,
                    ),
                ],
            )
        }
        pub fn window(&self, node: Node) -> Tree {
            match node {
                Node::Window {
                    title,
                    status,
                    children,
                } => Tree::new(
                    Slot("window"),
                    Window(title, status),
                    children.into_iter().map(|n| self.window(n)).collect(),
                ),
                Node::PlaceControl { choices, active } => {
                    Tree::leaf(Slot("places"), PlaceControl(choices, active))
                }
                Node::FlightMap {
                    frame,
                    selected,
                    children,
                } => {
                    let mut parts = vec![self.svg(&frame, selected.as_deref())];
                    parts.extend(children.into_iter().map(|n| self.window(n)));
                    Tree::new(Slot("map"), FlightMap, parts)
                }
                Node::Loading { done, total } => Tree::leaf(Slot("loading"), Loading(done, total)),
                Node::FlightDetails {
                    title,
                    model,
                    facts,
                } => Tree::new(
                    Slot("sheet"),
                    Sheet(title, model),
                    vec![Tree::new(
                        Slot("table"),
                        Table,
                        facts
                            .into_iter()
                            .map(|f| Tree::leaf(Slot(f.name), Cell(f.name, f.value)))
                            .collect(),
                    )],
                ),
            }
        }
    }

    #[derive(Default, Debug, PartialEq)]
    pub struct Changes {
        pub created: usize,
        pub removed: usize,
        pub updated: usize,
        pub moved: usize,
    }
    #[derive(Default)]
    pub struct Dom {
        pub root: Option<Tree>,
        last_id: u64,
    }
    impl Dom {
        pub fn commit(&mut self, mut next: Tree) -> Changes {
            let mut changes = Changes::default();
            let old = self.root.take();
            self.visit(old, &mut next, &mut changes);
            self.root = Some(next);
            changes
        }
        fn visit(&mut self, old: Option<Tree>, next: &mut Tree, changes: &mut Changes) {
            let mut previous = Vec::new();
            match old {
                Some(tree)
                    if tree.key == next.key
                        && mem::discriminant(&tree.element) == mem::discriminant(&next.element) =>
                {
                    next.id = tree.id;
                    if tree.element != next.element {
                        changes.updated += 1
                    }
                    previous = tree.children;
                }
                other => {
                    if let Some(tree) = other {
                        changes.removed += tree.count()
                    }
                    self.last_id += 1;
                    next.id = self.last_id;
                    changes.created += 1;
                }
            }
            // The common ordered case doesn't build an index. Only a reordered suffix does.
            let mut old = previous.into_iter().enumerate().peekable();
            let mut index = None;
            let mut last = 0;
            for child in &mut next.children {
                let found = if index.is_none() && old.peek().is_none_or(|(_, n)| n.key == child.key)
                {
                    old.next()
                } else {
                    let lookup = index.get_or_insert_with(|| {
                        old.by_ref()
                            .map(|(i, mut n)| (mem::replace(&mut n.key, Slot("")), (i, n)))
                            .collect::<BTreeMap<_, _>>()
                    });
                    lookup.remove_entry(&child.key).map(|(key, (i, mut n))| {
                        n.key = key;
                        (i, n)
                    })
                };
                if let Some((i, _)) = &found {
                    if *i < last {
                        changes.moved += 1
                    } else {
                        last = *i
                    }
                }
                self.visit(found.map(|(_, n)| n), child, changes);
            }
            for (_, n) in old {
                changes.removed += n.count()
            }
            if let Some(lookup) = index {
                for (_, n) in lookup.into_values() {
                    changes.removed += n.count()
                }
            }
        }
    }
}
