use planes::{
    scene::{Key::*, *},
    *,
};
fn reports(step: usize) -> Vec<Report> {
    (0..48)
        .map(|i| Report {
            hex: format!("{i:06x}"),
            callsign: format!("TST{i:03}"),
            position: Some(Geo {
                lat: HOME.lat + (i / 8) as f64 * 0.085 - 0.2125 + step as f64 * 0.001,
                lon: HOME.lon + (i % 8) as f64 * 0.105 - 0.3675,
            }),
            heading: Some((i * 17 % 360) as f64),
            speed: Some(120. + i as f64 * 4.),
            pressure_ft: Some(4000 + i * 200),
            wind: Some((260., 16.)),
            code: ["C172", "A320", "B738", "R44"][i as usize % 4].into(),
            ..Default::default()
        })
        .collect()
}
fn tree(dom: &Dom) -> &Tree {
    dom.root.as_ref().unwrap()
}
fn slot<'a>(root: &'a Tree, name: &'static str) -> &'a Tree {
    root.find(&Slot(name)).unwrap()
}
fn commit(dom: &mut Dom, next: Tree, label: &str) {
    let before = dom.root.as_ref().map_or(0, Tree::count);
    let changes = dom.commit(next);
    let after = tree(dom).count();
    assert_eq!(after + changes.removed, before + changes.created);
    println!("{label:12} {after:4} nodes  {changes:?}");
}
mod replay;
fn main() {
    let mut app = App::new(Math {
        sin: f64::sin,
        cos: f64::cos,
        log: f64::ln,
        exp: f64::exp,
        sqrt: f64::sqrt,
        atan2: f64::atan2,
        pow: f64::powf,
    });
    let mut layers = Layers {
        ready: [false; 24],
        revealed: false,
        airports: vec![Point { x: 250., y: 220. }, Point { x: 820., y: 350. }],
        home: Some(Point { x: 512., y: 384. }),
    };
    if std::env::args().nth(1).as_deref() == Some("--replay") {
        return replay::run(app, layers);
    }
    let mut dom = Dom::default();
    commit(&mut dom, layers.window(app.window(0)), "loading");
    assert!(tree(&dom).find(&Slot("loading")).is_some());
    let frame = app.frame(0);
    app.dispatch(Event::Progress(24, 24), &frame);
    layers.ready.fill(true);
    layers.revealed = true;
    app.receive(Ok(reports(0)), 0);
    commit(&mut dom, layers.window(app.window(0)), "mount");
    assert_eq!(slot(tree(&dom), "tiles").children.len(), 24);
    assert!(tree(&dom).find(&Slot("loading")).is_none());
    let planes = slot(tree(&dom), "planes");
    assert_eq!(planes.children.len(), 48);
    let first = planes.children[0].id;
    let first_key = planes.children[0].key.clone();
    let tile = slot(tree(&dom), "tiles").children[0].id;
    let start = format!("{:?}", planes.children[0].element);
    commit(&mut dom, layers.window(app.window(1000)), "motion");
    let moved = slot(tree(&dom), "planes").find(&first_key).unwrap();
    assert_eq!(moved.id, first);
    assert_ne!(start, format!("{:?}", moved.element));
    for step in 1..=3 {
        app.receive(Ok(reports(step)), 12000 * step as i64);
    }
    let mut frame = app.frame(36000);
    let b = frame.cards[0].bounds;
    let selected = Flight(frame.cards[0].id.clone());
    app.dispatch(
        Event::Tap(Point {
            x: b.x + 2.,
            y: b.y + 2.,
        }),
        &frame,
    );
    commit(&mut dom, layers.window(app.window(36000)), "select");
    let root = tree(&dom);
    assert!(!slot(root, "sheet").children.is_empty());
    assert!(!slot(root, "rainbow").children.is_empty());
    assert!(matches!(
        slot(slot(root, "cards").find(&selected).unwrap(), "box").element,
        Element::Rect {
            paint: Paint::Card { selected: true },
            ..
        }
    ));
    assert_eq!(slot(root, "tiles").children[0].id, tile);
    assert_eq!(slot(root, "planes").find(&first_key).unwrap().id, first);
    println!(
        "{} aircraft, {} cards, {} leaders, {} trails",
        frame.markers.len(),
        frame.cards.len(),
        slot(root, "leaders").children.len(),
        slot(root, "trails").children.len()
    );
    app.dispatch(Event::Dismiss, &frame);
    commit(&mut dom, layers.window(app.window(36000)), "dismiss");
    assert!(tree(&dom).find(&Slot("sheet")).is_none());
    let mut isolated = Dom::default();
    isolated.commit(layers.svg(&frame, None));
    assert_eq!(
        isolated.commit(layers.svg(&frame, None)),
        Changes::default()
    );
    let id = slot(tree(&isolated), "planes").children[0].id;
    frame.markers.reverse();
    let delta = isolated.commit(layers.svg(&frame, None));
    assert_eq!((delta.created, delta.removed), (0, 0));
    assert!(delta.moved > 0);
    assert_eq!(
        slot(tree(&isolated), "planes").children.last().unwrap().id,
        id
    );
    app.receive(Ok(vec![]), 360000);
    commit(&mut dom, layers.window(app.window(360000)), "expire");
    for name in ["planes", "trails", "leaders", "tips"] {
        assert!(slot(tree(&dom), name).children.is_empty());
    }
    assert_eq!(slot(tree(&dom), "tiles").children[0].id, tile);
}
