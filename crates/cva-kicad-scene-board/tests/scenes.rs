//! What boards are drawn as, for systems without KiCad to compare with.

use {
    cva_kicad_board::Board,
    cva_kicad_common::{Budget, Uuid},
    cva_kicad_layer::Layer,
    cva_kicad_scene_board::{BoardInfo, BoardPart, board_layers, board_scene},
    cva_kicad_scene_footprint::{FootprintPart, HoleKind},
    cva_scene::{Geometry, ItemId, Point, Scene, Shape},
    std::collections::BTreeMap,
};

/// A board with four copper layers.
fn board(body: &str) -> Board {
    let source = format!(
        "(kicad_pcb (version 20261031) (generator \"test\")
            (layers (0 \"F.Cu\" signal \"Top\") (4 \"In1.Cu\" signal) (6 \"In2.Cu\" signal)
                (2 \"B.Cu\" signal) (5 \"F.SilkS\" user) (1 \"F.Mask\" user) (3 \"B.Mask\" user))
            {body})"
    );
    Board::parse(&source).unwrap()
}

fn scene(board: &Board) -> Scene {
    board_scene(board, &BoardInfo::default(), &Budget::unlimited())
}

/// The names of the layers with something on them.
fn used_layers(body: &str) -> Vec<String> {
    let scene = scene(&board(body));
    let shapes = scene.items.iter().flat_map(|item| &item.shapes);
    let mut layers: Vec<_> = shapes.map(|shape| shape.layer).collect();
    layers.sort();
    layers.dedup();
    layers.into_iter().map(|layer| scene.layers[layer as usize].name.clone()).collect()
}

fn shapes_on(body: &str, layer: Layer) -> Vec<Shape> {
    let board = board(body);
    let layer = board_layers(&board).items(layer).unwrap();
    let shapes = scene(&board).items.into_iter().flat_map(|item| item.shapes);
    shapes.filter(|shape| shape.layer == layer).collect()
}

fn radius(shape: &Shape) -> u32 {
    let Geometry::Circle { radius, .. } = shape.geometry else { panic!("{shape:?}") };
    radius / 1000
}

#[test]
fn tracks() {
    let line = "(segment (start 1 1) (end 2 1) (width 0.2) (layer \"F.Cu\") (net \"A\"))";
    assert_eq!(used_layers(line), ["Top"]);

    let open = "(segment (start 1 1) (end 2 1) (width 0.2) (layers \"F.Cu\" \"F.Mask\")
        (solder_mask_margin 0.05) (net \"A\"))";
    assert_eq!(used_layers(open), ["Top", "F.Mask"]);
    let mask = shapes_on(open, Layer::F_MASK);
    assert_eq!(mask[0].stroke.as_ref().unwrap().width, 300_000);

    let arc = "(arc (start 1 0) (mid 0 1) (end -1 0) (width 0.2) (layer \"F.Cu\") (net \"A\"))";
    let [start, mid, end] =
        [[1, 0], [0, 1], [-1, 0]].map(|[x, y]| Point { x: x * 1_000_000, y: y * 1_000_000 });
    assert_eq!(shapes_on(arc, Layer::F_CU)[0].geometry, Geometry::Arc { start, mid, end });

    // Points on a line are not an arc.
    let flat = "(arc (start 0 0) (mid 1 0) (end 2 0) (width 0.2) (layer \"F.Cu\") (net \"A\"))";
    let geometry = &shapes_on(flat, Layer::F_CU)[0].geometry;
    assert!(matches!(geometry, Geometry::Polyline { points, .. } if points.len() == 2));
}

fn via(options: &str) -> String {
    format!("(via {options} (net \"A\"))")
}

#[test]
fn layers_of_vias() {
    let through = via("(at 0 0) (size 0.8) (drill 0.4) (layers \"F.Cu\" \"B.Cu\")");
    assert_eq!(used_layers(&through), ["B.Cu", "In2.Cu", "In1.Cu", "Top", "Via holes"]);
    let blind = via("blind (at 0 0) (size 0.8) (drill 0.4) (layers \"F.Cu\" \"In1.Cu\")");
    assert_eq!(used_layers(&blind), ["In1.Cu", "Top", "Via holes"]);

    let open = "(at 0 0) (size 0.8) (drill 0.4) (layers \"F.Cu\" \"B.Cu\")
        (tenting (front no) (back yes))";
    let mask = shapes_on(&via(open), Layer::F_MASK);
    assert_eq!((mask.len(), radius(&mask[0])), (1, 400));
    assert_eq!(shapes_on(&via(open), Layer::B_MASK), []);

    // The hole is on a layer of its own.
    let board = board(&through);
    let hole = board_layers(&board).holes(HoleKind::Via);
    let shapes = &scene(&board).items[0].shapes;
    assert_eq!(radius(shapes.iter().find(|shape| shape.layer == hole).unwrap()), 200);
}

#[test]
fn sizes_of_vias() {
    let sizes = "(at 0 0) (size 0.8) (drill 0.2) (layers \"F.Cu\" \"B.Cu\")
        (padstack (mode front_inner_back) (layer \"Inner\" (size 0.4)) (layer \"B.Cu\" (size 0.6)))";
    let size = |layer: Layer| radius(&shapes_on(&via(sizes), layer)[0]);
    let inner = [1, 2].map(|n| size(Layer::inner_copper(n).unwrap()));
    assert_eq!((size(Layer::F_CU), inner, size(Layer::B_CU)), (400, [200; 2], 300));
}

/// The layers on which a via has copper that has none where nothing is connected.
fn connected(others: &str, zones: &str) -> Vec<String> {
    let via = via(&format!(
        "(at 0 0) (size 0.8) (drill 0.4) (layers \"F.Cu\" \"B.Cu\") (remove_unused_layers yes)
            (keep_end_layers yes) (zone_layer_connections {zones})"
    ));
    let board = board(&format!("{via} {others}"));
    let layers = board_layers(&board);
    let scene = scene(&board);
    let shapes = &scene.items[0].shapes;
    let copper = [Layer::F_CU, Layer::inner_copper(1).unwrap(), Layer::inner_copper(2).unwrap()];
    let has = |layer: &Layer| shapes.iter().any(|shape| Some(shape.layer) == layers.items(*layer));
    copper.into_iter().filter(has).map(|layer| layer.name()).collect()
}

#[test]
fn copper_of_vias_that_is_removed() {
    let track = |start: &str, net: &str| {
        format!(
            "(segment (start {start}) (end 5 0) (width 0.2) (layer \"In1.Cu\") (net \"{net}\"))"
        )
    };
    assert_eq!(connected("", ""), ["F.Cu"]);
    assert_eq!(connected("", "\"In2.Cu\""), ["F.Cu", "In2.Cu"]);
    assert_eq!(connected(&track("0 0", "A"), ""), ["F.Cu", "In1.Cu"]);
    assert_eq!(connected(&track("0 0", "B"), ""), ["F.Cu"]);
    // This reaches the copper that is there with it, but not the hole.
    assert_eq!(connected(&track("0.35 0", "A"), ""), ["F.Cu"]);
    // A line does not touch a hole that it is exactly as far from as it is wide.
    assert_eq!(connected(&track("0.3 0", "A"), ""), ["F.Cu"]);
    assert_eq!(connected(&track("0.299 0", "A"), ""), ["F.Cu", "In1.Cu"]);

    let pad = |options: &str| {
        format!(
            "(footprint \"F\" (layer \"F.Cu\") (at 0.4 0) (pad \"1\" thru_hole circle (at 0 0)
                (size 1 1) (drill 0.3) (layers \"*.Cu\") (net \"A\") {options}))"
        )
    };
    assert_eq!(connected(&pad(""), ""), ["F.Cu", "In1.Cu", "In2.Cu"]);
    assert_eq!(connected(&pad("(remove_unused_layers yes)"), ""), ["F.Cu"]);
}

#[test]
fn copper_of_pads_that_is_removed() {
    let pads = |x: f64, options: &str| {
        let pad = |x: f64, options: &str| {
            format!(
                "(footprint \"F\" (layer \"F.Cu\") (at {x} 0) (pad \"1\" thru_hole circle (at 0 0)
                    (size 1 1) (drill 0.5) (layers \"*.Cu\") (net \"A\") {options}))"
            )
        };
        let removed = "(remove_unused_layers yes) (keep_end_layers yes)";
        let body = pad(0.0, removed) + &pad(x, options);
        shapes_on(&body, Layer::inner_copper(1).unwrap()).len()
    };
    // Those with copper on all layers are drawn too.
    assert_eq!(pads(0.7, ""), 2);
    assert_eq!(pads(0.8, ""), 1);
    // Two that have none do not give each other some.
    assert_eq!(pads(0.1, "(remove_unused_layers yes)"), 0);
}

#[test]
fn variables() {
    let variables = BTreeMap::from([("OWN".to_owned(), "${TITLE}!".to_owned())]);
    let info = BoardInfo { path: "/a/b.kicad_pcb", project_name: "b", text_variables: &variables };
    let geometry = |text: &str| {
        let board = board(&format!(
            "(title_block (title \"T\") (rev \"2\"))
            (property \"P\" \"p\")
            (footprint \"L:F\" (layer \"F.Cu\") (at 9 9)
                (uuid \"aaaaaaaa-2222-4333-8444-555555555555\")
                (property \"Reference\" \"R1\" (at 0 0 0) (layer \"F.SilkS\") (hide yes))
                (property \"Value\" \"1k\" (at 0 0 0) (layer \"F.SilkS\") (hide yes))
                (pad \"2\" smd rect (at 0 0) (size 1 1) (layers \"F.Cu\") (net \"/x/GND\")))
            (gr_text \"{text}\" (at 0 0 0) (layer \"F.SilkS\")
                (effects (font (size 1 1) (thickness 0.1))))"
        ));
        let layer = board_layers(&board).items(Layer::F_SILKS).unwrap();
        let scene = board_scene(&board, &info, &Budget::unlimited());
        let mut shapes = scene.items.into_iter().flat_map(|item| item.shapes);
        shapes.find(|shape| shape.layer == layer).unwrap().geometry
    };

    for (text, shown) in [
        ("${TITLE} ${REVISION}", "T 2"),
        ("${OWN}", "T!"),
        ("${P}", "p"),
        ("${FILENAME} ${PROJECTNAME}", "b.kicad_pcb b"),
        ("${LAYER}", "F.SilkS"),
        ("${r1:VALUE}", "1k"),
        ("${aaaaaaaa-2222-4333-8444-555555555555:REFERENCE}", "R1"),
        ("${R1:FOOTPRINT_LIBRARY}:${R1:FOOTPRINT_NAME}", "L:F"),
        ("${R1:NET_NAME(2)} ${R1:SHORT_NET_NAME(2)}", "/x/GND GND"),
        ("${R9:VALUE}", "<Unresolved: R9:VALUE>"),
        ("${R1:R1:TITLE}", "T"),
    ] {
        assert_eq!(geometry(text), geometry(shown), "{text}");
    }
    assert_ne!(geometry("${OTHER}"), geometry("OTHER"));
}

/// References can go through very many others by name, without any text to run out of.
#[test]
fn long_chains_of_references() {
    let text = "R1:".repeat(100_000);
    let board = board(&format!(
        "(footprint \"F\" (layer \"F.Cu\") (at 0 0)
            (property \"Reference\" \"R1\" (at 0 0 0) (layer \"F.SilkS\")))
        (gr_text \"${{{text}VALUE}}\" (at 0 0 0) (layer \"F.SilkS\")
            (effects (font (size 1 1) (thickness 0.1))))"
    ));
    assert!(!scene(&board).items.is_empty());
}

#[test]
fn ids() {
    let own = "aaaaaaaa-2222-4333-8444-555555555555";
    let board = board(&format!(
        "(segment (start 1 1) (end 2 1) (width 0.2) (layer \"F.Cu\") (net \"A\"))
            (segment (start 1 1) (end 2 1) (width 0.2) (layer \"F.Cu\") (net \"A\") (uuid \"{own}\"))
            (footprint \"F\" (layer \"F.Cu\") (at 0 0) (uuid \"{own}\")
                (pad \"1\" smd rect (at 0 0) (size 1 1) (layers \"F.Cu\")))"
    ));
    let own: Uuid = own.parse().unwrap();
    let ids: Vec<_> = scene(&board).items.iter().map(|item| (item.id, item.parent)).collect();
    let expected = [
        (BoardPart::Track(0).id(), None),
        (ItemId(own.0), None),
        (FootprintPart::Pad(0).id(own), Some(ItemId(own.0))),
    ];
    assert_eq!(ids, expected);
}

#[test]
fn margins_from_the_setup() {
    let body = "(setup (pad_to_mask_clearance 0.1)) (footprint \"F\" (layer \"F.Cu\") (at 0 0)
        (pad \"1\" smd circle (at 0 0) (size 1 1) (layers \"F.Cu\" \"F.Mask\")))";
    assert_eq!(radius(&shapes_on(body, Layer::F_MASK)[0]), 600);
}

#[test]
fn zones_are_behind_the_rest_of_their_layer() {
    let zone = "(zone (net \"A\") (layer \"F.Cu\") (hatch edge 0.5)
        (polygon (pts (xy 0 0) (xy 9 0) (xy 9 9)))
        (filled_polygon (layer \"F.Cu\") (pts (xy 1 1) (xy 8 1) (xy 8 8))))";
    assert_eq!(used_layers(zone), ["Top zones", "Top"]);
}

#[test]
fn memory_for_finding_things() {
    let spent = |body: &str| {
        let budget = Budget::unlimited();
        board_scene(&board(body), &BoardInfo::default(), &budget);
        budget.spent()
    };

    // Pads are only looked for on the layers of the board, whatever they say.
    let pad = |layers: &str| {
        format!(
            "(footprint \"F\" (layer \"F.Cu\") (at 0 0) (pad \"1\" thru_hole circle (at 0 0)
                (size 1 1) (drill 0.3) (layers {layers}) (net \"A\")
                (remove_unused_layers yes) (keep_end_layers yes)))"
        )
    };
    let four = "\"F.Cu\" \"In1.Cu\" \"In2.Cu\" \"B.Cu\"";
    assert_eq!(spent(&pad("\"*.Cu\"")), spent(&pad(four)));

    // Text that names a footprint needs a list of all.
    let others = |text: &str| {
        let footprint = "(footprint \"F\" (layer \"F.Cu\") (at 0 0))";
        let text = format!(
            "(gr_text \"{text}\" (at 0 0) (layer \"F.SilkS\") (effects (font (size 1 1))))"
        );
        spent(&(footprint.repeat(1000) + &text)) - spent(&text)
    };
    assert!(others("${R1:VALUE}") > others("R1") + 100_000);
}

#[test]
fn memory_for_names_of_layers() {
    let mut board = board("(gr_text \"A\" (at 0 0 0) (layer \"F.Cu\"))");
    board.layers[0].user_name = Some("Top".repeat(1000));
    let budget = Budget::new(12_000);
    let scene = board_scene(&board, &BoardInfo::default(), &budget);
    assert!(budget.is_exceeded());
    // Without memory for its name, a layer has the usual one.
    assert!(scene.layers.iter().any(|layer| layer.name == "F.Cu"));
    assert!(scene.layers.iter().all(|layer| layer.name.len() < 20));

    let budget = Budget::new(20_000);
    let scene = board_scene(&board, &BoardInfo::default(), &budget);
    assert!(scene.layers.iter().any(|layer| layer.name.len() == 3000));
    assert!(!budget.is_exceeded(), "{}", budget.spent());
}

#[test]
fn memory_is_limited() {
    let board = board(
        "(gr_text \"A rather long text\" (at 0 0 0) (layer \"F.SilkS\")
            (effects (font (size 1 1) (thickness 0.1))))
        (via (at 0 0) (size 0.8) (drill 0.4) (layers \"F.Cu\" \"B.Cu\") (remove_unused_layers yes)
            (net \"A\"))
        (segment (start 0 0) (end 2 1) (width 0.2) (layer \"In1.Cu\") (net \"A\"))",
    );
    let all = Budget::unlimited();
    let whole = board_scene(&board, &BoardInfo::default(), &all);
    let spent = all.spent();
    for limit in (0..spent).step_by(97) {
        let budget = Budget::new(limit);
        board_scene(&board, &BoardInfo::default(), &budget);
        assert!(budget.is_exceeded(), "{limit} of {spent}");
    }
    let budget = Budget::new(spent);
    assert_eq!(board_scene(&board, &BoardInfo::default(), &budget), whole);
}
