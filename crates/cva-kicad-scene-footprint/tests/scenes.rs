//! What footprints are drawn as, for systems without KiCad to compare with.

use {
    cva_kicad_common::{Angle, Budget, PcbCoord, Uuid},
    cva_kicad_footprint::{Footprint, FootprintFile},
    cva_kicad_layer::Layer,
    cva_kicad_scene_footprint::{
        BoardLayers, BoardOptions, FootprintPart, HoleKind, footprint_scene, has_copper, pad_area,
    },
    cva_scene::{Geometry, Item, Point, Shape},
};

fn footprint(body: &str) -> Footprint {
    let source = format!(
        "(footprint \"F\" (version 20261031) (generator \"test\") (layer \"F.Cu\") {body})"
    );
    FootprintFile::parse(&source).unwrap().footprint
}

fn items(body: &str) -> Vec<Item> {
    let budget = Budget::unlimited();
    footprint_scene(&footprint(body), &BoardOptions::default(), &budget).items
}

fn shapes(body: &str) -> Vec<Shape> {
    items(body).into_iter().flat_map(|item| item.shapes).collect()
}

/// The shapes on one layer.
fn on(shapes: &[Shape], layer: Layer) -> Vec<&Shape> {
    let layer = BoardLayers::default().items(layer).unwrap();
    shapes.iter().filter(|shape| shape.layer == layer).collect()
}

fn holes(shapes: &[Shape], kind: HoleKind) -> Vec<&Shape> {
    let layer = BoardLayers::default().holes(kind);
    shapes.iter().filter(|shape| shape.layer == layer).collect()
}

/// The points of a shape in micrometers, if it has some.
fn points(shape: &Shape) -> Vec<[i32; 2]> {
    let Geometry::Polyline { points, .. } = &shape.geometry else { panic!("{shape:?}") };
    points.iter().map(|point| [point.x / 1000, point.y / 1000]).collect()
}

/// The least and greatest coordinates of a shape's points in micrometers.
fn bounds(shape: &Shape) -> [[i32; 2]; 2] {
    let points = points(shape);
    let range = |axis: usize| {
        let values = points.iter().map(|point| point[axis]);
        [values.clone().min().unwrap(), values.max().unwrap()]
    };
    let ([left, right], [top, bottom]) = (range(0), range(1));
    [[left, top], [right, bottom]]
}

fn circle(shape: &Shape) -> ([i32; 2], u32) {
    let Geometry::Circle { center, radius } = shape.geometry else { panic!("{shape:?}") };
    ([center.x / 1000, center.y / 1000], radius / 1000)
}

#[test]
fn round_pad_with_a_hole() {
    let shapes = shapes(
        "(pad \"1\" thru_hole circle (at 1 2) (size 2 2) (drill 1 (offset 0.5 0))
            (layers \"*.Cu\" \"*.Mask\") (solder_mask_margin 0.1))",
    );
    for (layer, radius) in [(Layer::F_CU, 1000), (Layer::B_CU, 1000), (Layer::F_MASK, 1100)] {
        let [pad] = on(&shapes, layer)[..] else { panic!("{shapes:?}") };
        assert_eq!(circle(pad), ([1500, 2000], radius));
        assert!(pad.fill.is_some() && pad.stroke.is_none());
    }
    // The hole stays where the pad is.
    let [hole] = holes(&shapes, HoleKind::Plated)[..] else { panic!("{shapes:?}") };
    assert_eq!(circle(hole), ([1000, 2000], 500));
}

#[test]
fn pads_with_straight_sides() {
    let pad = |shape: &str| {
        let body = format!(
            "(pad \"1\" smd {shape} (layers \"F.Cu\" \"F.Mask\" \"F.Paste\")
                (solder_mask_margin 0.1) (solder_paste_margin_ratio -0.1))"
        );
        shapes(&body)
    };

    let shapes = pad("rect (at 0 0) (size 2 1)");
    let corners = [[-1000, -500], [1000, -500], [1000, 500], [-1000, 500]];
    assert_eq!(points(on(&shapes, Layer::F_CU)[0]), corners);
    assert_eq!(bounds(on(&shapes, Layer::F_MASK)[0]), [[-1100, -600], [1100, 600]]);
    // On each side, a tenth of the pad's size in that direction.
    assert_eq!(bounds(on(&shapes, Layer::F_PASTE)[0]), [[-800, -400], [800, 400]]);

    let shapes = pad("rect (at 0 0 90) (size 2 1)");
    assert_eq!(bounds(on(&shapes, Layer::F_CU)[0]), [[-500, -1000], [500, 1000]]);

    let shapes = pad("trapezoid (at 0 0) (size 2 1) (rect_delta 0.4 0)");
    let corners = [[-1000, 700], [1000, 300], [1000, -300], [-1000, -700]];
    assert_eq!(points(on(&shapes, Layer::F_CU)[0]), corners);
}

#[test]
fn chamfered_pad() {
    let shapes = shapes(
        "(pad \"1\" smd roundrect (at 0 0) (size 2 1) (layers \"F.Cu\")
            (roundrect_rratio 0) (chamfer_ratio 0.2) (chamfer top_left bottom_right))",
    );
    let corners =
        [[-1000, -300], [-800, -500], [1000, -500], [1000, 300], [800, 500], [-1000, 500]];
    assert_eq!(points(&shapes[0]), corners);
}

#[test]
fn oval_pad_is_a_thick_line() {
    let shapes = shapes("(pad \"1\" smd oval (at 0 0 90) (size 3 1) (layers \"F.Cu\"))");
    assert_eq!(bounds(&shapes[0]), [[0, -1000], [0, 1000]]);
    assert_eq!(shapes[0].stroke.as_ref().unwrap().width, 1_000_000);
}

#[test]
fn custom_pad() {
    let shapes = shapes(
        "(pad \"1\" smd custom (at 1 1) (size 0.5 0.5) (layers \"F.Cu\" \"F.Mask\")
            (solder_mask_margin 0.1) (options (clearance outline) (anchor circle))
            (primitives (gr_line (start 0 0) (end 2 0) (width 0.2))))",
    );
    let [anchor, line] = on(&shapes, Layer::F_CU)[..] else { panic!("{shapes:?}") };
    assert_eq!(circle(anchor), ([1000, 1000], 250));
    assert_eq!(points(line), [[1000, 1000], [3000, 1000]]);
    assert_eq!(line.stroke.as_ref().unwrap().width, 200_000);
    let [anchor, line] = on(&shapes, Layer::F_MASK)[..] else { panic!("{shapes:?}") };
    assert_eq!(circle(anchor).1, 350);
    assert_eq!(line.stroke.as_ref().unwrap().width, 400_000);
}

#[test]
fn holes_that_leave_nothing_of_the_pad() {
    let hole = |pad: &str| shapes(&format!("(pad \"\" np_thru_hole {pad} (layers \"*.Cu\"))"));

    let shapes = hole("circle (at 0 0) (size 2 2) (drill 2)");
    assert_eq!(on(&shapes, Layer::F_CU), <[&Shape; 0]>::default());
    assert_eq!(holes(&shapes, HoleKind::NonPlated).len(), 1);

    let shapes = hole("circle (at 0 0) (size 2.5 2.5) (drill 2)");
    assert_eq!(on(&shapes, Layer::F_CU).len(), 1);
    let shapes = hole("rect (at 0 0) (size 2 2) (drill 2)");
    assert_eq!(on(&shapes, Layer::F_CU).len(), 1);

    let copper = |pad: &str| on(&hole(&format!("oval (at 0 0) {pad}")), Layer::F_CU).len();
    assert_eq!(copper("(size 2 1) (drill oval 2 1)"), 0);
    assert_eq!(copper("(size 2 1) (drill oval 2 0.9)"), 1);
    assert_eq!(copper("(size 2 1) (drill 2)"), 1);
    assert_eq!(copper("(size 1 1) (drill 1)"), 0);
    assert_eq!(copper("(size 1 1) (drill 1 (offset 0.1 0))"), 1);
}

/// The shapes of a footprint that is turned by an angle and has a scale.
fn scaled(angle: f64, [x, y]: [f64; 2], body: &str) -> Vec<Shape> {
    let mut footprint = footprint(body);
    footprint.orientation = Angle(angle);
    footprint.scale = [x, y];
    let options = BoardOptions::default();
    let scene = footprint_scene(&footprint, &options, &Budget::unlimited());
    scene.items.into_iter().flat_map(|item| item.shapes).collect()
}

#[test]
fn scale_of_shapes() {
    let shape = |angle: f64, scale: [f64; 2], shape: &str| {
        let line = "(stroke (width 0.2) (type solid)) (layer \"F.Fab\")";
        scaled(angle, scale, &format!("({shape} {line})")).remove(0)
    };
    let width = |shape: &Shape| shape.stroke.as_ref().unwrap().width;
    // The lines that a curve is made of are up to 2.5 µm inside of it.
    let is_near = |shape: &Shape, expected: [[i32; 2]; 2]| {
        let bounds = bounds(shape);
        let pairs = bounds.iter().flatten().zip(expected.iter().flatten());
        assert!(pairs.into_iter().all(|(a, b)| (a - b).abs() <= 3), "{bounds:?} {expected:?}");
    };

    let disk = "fp_circle (center 1 0) (end 2 0)";
    let even = shape(0.0, [2.0, 2.0], disk);
    assert_eq!((circle(&even), width(&even)), (([2000, 0], 2000), 400_000));
    // An ellipse, if the scale is not the same in all directions.
    let uneven = shape(0.0, [2.0, 1.0], disk);
    is_near(&uneven, [[0, -1000], [4000, 1000]]);
    assert_eq!(width(&uneven), 300_000);
    let turned = shape(90.0, [2.0, 1.0], disk);
    is_near(&turned, [[-1000, -4000], [1000, 0]]);

    let arc = shape(0.0, [2.0, 1.0], "fp_arc (start 1 0) (mid 0 1) (end -1 0)");
    let ends = points(&arc);
    assert_eq!((ends[0], ends[ends.len() - 1]), ([2000, 0], [-2000, 0]));
    is_near(&arc, [[-2000, 0], [2000, 1000]]);
    // This is almost straight, with a center that is too far away for a coordinate.
    let shallow = "fp_arc (start -5 0) (mid 0 0.001) (end 5 0)";
    is_near(&shape(0.0, [2.0, 1.0], shallow), [[-10_000, 0], [10_000, 1]]);
    is_near(&shape(90.0, [1.0, 2.0], shallow), [[0, -5000], [2, 5000]]);

    // Also in outlines, where it does not become another circle's.
    let half = "fp_poly (pts (arc (start 1 0) (mid 0 1) (end -1 0))) (fill yes)";
    is_near(&shape(0.0, [2.0, 1.0], half), [[-2000, 0], [2000, 1000]]);
    is_near(&shape(90.0, [1.0, 2.0], half), [[0, -1000], [2000, 1000]]);
    is_near(&shape(0.0, [2.0, 2.0], half), [[-2000, 0], [2000, 2000]]);

    let ellipse = |angle: f64, scale: [f64; 2], rotation: u32, [x, y]: [i32; 2]| {
        let radii = "(center 0 0) (major_radius 2) (minor_radius 1)";
        let ellipse = format!("fp_ellipse {radii} (rotation_angle {rotation})");
        is_near(&shape(angle, scale, &ellipse), [[-x, -y], [x, y]]);
    };
    ellipse(0.0, [3.0, 1.0], 0, [6000, 1000]);
    ellipse(0.0, [3.0, 1.0], 90, [3000, 2000]);
    ellipse(90.0, [3.0, 1.0], 90, [2000, 3000]);
    // One whose radii have other directions afterwards.
    ellipse(0.0, [2.0, 1.0], 45, [3162, 1581]);

    // The corners of rectangles stay round.
    let rounded = "fp_rect (start 0 0) (end 4 2) (radius 1)";
    assert_eq!(bounds(&shape(0.0, [2.0, 1.0], rounded)), [[0, 0], [8000, 2000]]);
    assert!(!points(&shape(0.0, [2.0, 1.0], rounded)).contains(&[0, 0]));
}

/// The ends of arcs are decorated, whether they are parts of circles or of ellipses.
#[test]
fn ends_of_arcs() {
    let arrow = "(end_shape arrow (length 0.4) (width 0.2))";
    let options = format!("{arrow} (stroke (width 0.1) (type solid)) (layer \"F.Fab\")");
    // Where the arrow is, and which way it points.
    let arrow = |scale: [f64; 2], arc: &str| {
        let shapes = scaled(0.0, scale, &format!("({arc} {options})"));
        assert_eq!(shapes.len(), 2, "{shapes:?}");
        let points = points(&shapes[1]);
        let [tip, a, b] = points[..] else { panic!("{points:?}") };
        [tip, [0, 1].map(|axis| tip[axis] - (a[axis] + b[axis]) / 2)]
    };

    let circle = "fp_arc (start 1 0) (mid 0 1) (end -1 0)";
    assert_eq!(arrow([1.0, 1.0], circle), [[-1000, 0], [0, -400]]);
    assert_eq!(arrow([2.0, 1.0], circle), [[-2000, 0], [0, -400]]);
    let back = "fp_arc (start -1 0) (mid 0 1) (end 1 0)";
    assert_eq!(arrow([2.0, 1.0], back), [[2000, 0], [0, -400]]);
    let quarter = "fp_arc (start 1 0) (mid 0.70710678 0.70710678) (end 0 1)";
    assert_eq!(arrow([2.0, 1.0], quarter), [[0, 1000], [-400, 0]]);

    let ellipse = "fp_ellipse_arc (center 0 0) (major_radius 2) (minor_radius 1)
        (rotation_angle 90) (start_angle 0) (end_angle 180)";
    assert_eq!(arrow([1.0, 1.0], ellipse), [[0, -2000], [400, 0]]);
}

/// Pads with round corners connect to what their corners reach.
#[test]
fn corners_of_pads() {
    let footprint = footprint(
        "(pad \"1\" smd roundrect (at 0 0) (size 4 2) (roundrect_rratio 0.5) (layers \"F.Cu\"))
         (pad \"2\" smd circle (at 1.707 0.707) (size 0.002 0.002) (layers \"F.Cu\"))
         (pad \"3\" smd circle (at 1.709 0.709) (size 0.002 0.002) (layers \"F.Cu\"))
         (pad \"4\" smd circle (at -1.9 0) (size 0.002 0.002) (layers \"F.Cu\"))",
    );
    let budget = Budget::unlimited();
    let area = |pad: usize| pad_area(&footprint, &footprint.pads[pad], Layer::F_CU, &budget);
    assert_eq!(area(0).bounds(), Some([[-2e6, -1e6], [2e6, 1e6]]));
    assert_eq!([1, 2, 3].map(|pad| area(0).touches(&area(pad))), [true, false, true]);
}

#[test]
fn scale_of_pads_and_text() {
    let pad = |angle: f64, kind: &str| {
        let pad = format!("(pad \"1\" {kind} (layers \"F.Cu\"))");
        scaled(0.0, [2.0, 1.0], &pad.replace("ANGLE", &angle.to_string()))
    };
    let side = |shapes: &[Shape]| bounds(on(shapes, Layer::F_CU)[0])[1];
    let rect = "smd rect (at 0 0 ANGLE) (size 2 1)";
    assert_eq!(side(&pad(0.0, rect)), [2000, 500]);
    // Along the pad's own sides.
    assert_eq!(side(&pad(90.0, rect)), [1000, 1000]);

    // What is round stays round.
    let round = pad(0.0, "thru_hole circle (at 1 0) (size 1 1) (drill 0.6 (offset 0.5 0))");
    assert_eq!(circle(on(&round, Layer::F_CU)[0]), ([3000, 0], 750));
    assert_eq!(circle(holes(&round, HoleKind::Plated)[0]), ([2000, 0], 450));

    let text = "(fp_text user \"H\" (at 0 0 0) (layer \"F.SilkS\")
        (effects (font (size 1 1) (thickness 0.1))))";
    let size = |scale: [f64; 2]| {
        let shapes = scaled(0.0, scale, text);
        let Geometry::Lines(lines) = &shapes[0].geometry else { panic!("{shapes:?}") };
        let points = || lines.iter().flatten();
        let height = points().map(|p| p.y).max().unwrap() - points().map(|p| p.y).min().unwrap();
        (height, shapes[0].stroke.as_ref().unwrap().width)
    };
    let (height, width) = size([1.0; 2]);
    assert_eq!(width, 100_000);
    let (larger, wider) = size([1.0, 2.0]);
    assert!((larger - 2 * height).abs() <= 2, "{larger} {height}");
    assert_eq!(wider, 150_000);
}

#[test]
fn copper_that_is_removed() {
    let pad = |options: &str| {
        let body = format!(
            "(pad \"1\" thru_hole circle (at 0 0) (size 2 2) (drill 1) (layers \"*.Cu\") {options})"
        );
        footprint(&body).pads.remove(0)
    };
    let inner = Layer::inner_copper(1).unwrap();

    let all = pad("(remove_unused_layers no)");
    assert!(has_copper(&all, inner, || false));
    let ends = pad("(remove_unused_layers yes) (keep_end_layers yes)");
    assert!(has_copper(&ends, Layer::F_CU, || false));
    assert!(!has_copper(&ends, inner, || false));
    assert!(has_copper(&ends, inner, || true));
    let none = pad("(remove_unused_layers yes) (keep_end_layers no)");
    assert!(!has_copper(&none, Layer::F_CU, || false));
    let zone =
        pad("(remove_unused_layers yes) (keep_end_layers no) (zone_layer_connections \"In1.Cu\")");
    assert!(has_copper(&zone, inner, || false));
}

#[test]
fn text_and_its_variables() {
    let field = |name: &str, text: &str, options: &str| {
        format!(
            "(property \"{name}\" \"{text}\" (at 0 0 0) (layer \"F.SilkS\") {options}
                (effects (font (size 1 1) (thickness 0.1))))"
        )
    };
    let text = |text: &str| {
        let hidden = field("Reference", "R1", "(hide yes)") + &field("Value", "1k", "(hide yes)");
        shapes(&format!(
            "{hidden} (fp_text user \"{text}\" (at 0 0 0) (layer \"F.SilkS\")
                (effects (font (size 1 1) (thickness 0.1))))"
        ))
    };
    let plain = text("R1 1k F.SilkS");
    assert_eq!(plain.len(), 1);
    assert_eq!(text("${REFERENCE} ${VALUE} ${LAYER}"), plain);
    assert_ne!(text("${NOTHING}"), text(""));
    // These are for KiCad's checks.
    assert_eq!(text("R1${DRC_ERROR here}"), text("R1"));
    assert_eq!(shapes(&field("Reference", "R1", "(hide yes)")), []);
}

#[test]
fn dashes_start_again_on_each_side() {
    let shapes = shapes(
        "(fp_rect (start 0 0) (end 2 1) (stroke (width 0.1) (type dash)) (fill yes)
            (layer \"F.Fab\"))",
    );
    let [fill, outline] = &shapes[..] else { panic!("{shapes:?}") };
    assert!(fill.fill.is_some() && fill.stroke.is_none());
    let Geometry::Lines(sides) = &outline.geometry else { panic!("{outline:?}") };
    assert_eq!(sides.len(), 4);
    assert_eq!(sides[3], [Point { x: 0, y: 1_000_000 }, Point { x: 0, y: 0 }]);
    assert_eq!(outline.stroke.as_ref().unwrap().dashes, [1_100_000, 400_000]);

    // Round corners have dashes of their own.
    let shapes = self::shapes(
        "(fp_rect (start 0 0) (end 4 2) (radius 1) (stroke (width 0.1) (type dash)) (fill no)
            (layer \"F.Fab\"))",
    );
    let Geometry::Lines(lines) = &shapes[0].geometry else { panic!("{shapes:?}") };
    // The shorter sides have nothing left between the corners.
    let straight: Vec<_> = lines.iter().filter(|line| line.len() == 2).collect();
    let point = |x: i32, y: i32| Point { x: x * 1_000_000, y: y * 1_000_000 };
    assert_eq!(straight, [&[point(1, 0), point(3, 0)], &[point(3, 2), point(1, 2)]]);
    assert_eq!(lines.len(), 6);
    assert_eq!((lines[2][0], lines[2][lines[2].len() - 1]), (point(0, 1), point(1, 0)));
}

#[test]
fn hatching_is_closer_than_in_schematics() {
    let shapes = shapes(
        "(fp_rect (start 0 0) (end 10 10) (stroke (width 0.1) (type solid)) (fill hatch)
            (layer \"F.Fab\"))",
    );
    let Geometry::Lines(lines) = &shapes[0].geometry else { panic!("{shapes:?}") };
    // Lines are 1 mm apart along each side, except for those that only touch a corner.
    assert_eq!(lines.len(), 19);
    assert_eq!(shapes[0].stroke.as_ref().unwrap().width, 100_000);
}

#[test]
fn shapes_open_the_solder_mask() {
    let line = |options: &str| {
        shapes(&format!(
            "(fp_line (start 0 0) (end 1 0) (stroke (width 0.2) (type solid)) {options})"
        ))
    };
    let shapes = line("(layers \"F.Cu\" \"F.Mask\") (solder_mask_margin 0.1)");
    assert_eq!(on(&shapes, Layer::F_CU)[0].stroke.as_ref().unwrap().width, 200_000);
    assert_eq!(on(&shapes, Layer::F_MASK)[0].stroke.as_ref().unwrap().width, 400_000);
    assert_eq!(line("(layer \"F.Cu\")").len(), 1);
}

#[test]
fn openings_that_are_smaller() {
    let opening = |shape: &str, width: f64| {
        let shapes = shapes(&format!(
            "({shape} (stroke (width {width}) (type solid)) (fill yes)
                (layers \"F.Cu\" \"F.Mask\") (solder_mask_margin -0.1))"
        ));
        on(&shapes, Layer::F_MASK).into_iter().cloned().collect::<Vec<_>>()
    };
    // The line around it is wide enough.
    let disk = &opening("fp_circle (center 0 0) (end 1 0)", 0.3)[0];
    assert_eq!((circle(disk).1, disk.stroke.as_ref().unwrap().width), (1000, 100_000));
    let disk = &opening("fp_circle (center 0 0) (end 1 0)", 0.0)[0];
    assert_eq!((circle(disk).1, &disk.stroke), (900, &None));
    let polygon = &opening("fp_poly (pts (xy 0 0) (xy 2 0) (xy 2 1) (xy 0 1))", 0.0)[0];
    assert_eq!(bounds(polygon), [[100, 100], [1900, 900]]);
    // KiCad takes the margin from these twice.
    let rectangle = &opening("fp_rect (start 0 0) (end 2 1)", 0.0)[0];
    assert_eq!(bounds(rectangle), [[200, 200], [1800, 800]]);

    for shape in ["fp_circle (center 0 0) (end 0.1 0)", "fp_rect (start 0 0) (end 1 0.3)"] {
        assert_eq!(opening(shape, 0.0), []);
    }
}

#[test]
fn text_boxes_without_a_border() {
    let text_box = |options: &str| {
        shapes(&format!(
            "(fp_text_box \"\" (start 0 0) (end 4 2) (layer \"F.SilkS\") {options}
                (effects (font (size 1 1) (thickness 0.1))))"
        ))
    };
    assert_eq!(text_box("(border no)"), []);
    let line = |shapes: Vec<Shape>| shapes[0].stroke.as_ref().unwrap().width;
    let stroke = |width: f64| format!("(border yes) (stroke (width {width}) (type solid))");
    assert_eq!(line(text_box(&stroke(0.2))), 200_000);
    // What the text is cut out of can be seen all the same.
    assert_eq!(line(text_box("(border no) (knockout yes)")), 100_000);
}

#[test]
fn private_layers_are_left_out() {
    let line =
        "(fp_line (start 0 0) (end 1 0) (stroke (width 0.2) (type solid)) (layer \"F.Fab\"))";
    assert_eq!(shapes(line).len(), 1);
    assert_eq!(shapes(&format!("(private_layers \"F.Fab\") {line}")).len(), 0);
}

#[test]
fn ids() {
    let id: Uuid = "11111111-2222-4333-8444-555555555555".parse().unwrap();
    let own = "aaaaaaaa-2222-4333-8444-555555555555";
    let mut footprint = footprint(&format!(
        "(pad \"1\" smd rect (at 0 0) (size 1 1) (layers \"F.Cu\"))
            (pad \"2\" smd rect (at 0 0) (size 1 1) (layers \"F.Cu\") (uuid \"{own}\"))"
    ));
    // Footprints in libraries have none.
    footprint.uuid = Some(id);
    let scene = footprint_scene(&footprint, &BoardOptions::default(), &Budget::unlimited());
    let items = scene.items;
    let own: Uuid = own.parse().unwrap();
    let ids: Vec<_> = items.iter().map(|item| item.id).collect();
    assert_eq!(ids[0], FootprintPart::Pad(0).id(id));
    assert_eq!(ids[1].0, own.0);
    assert!(items.iter().all(|item| item.parent.unwrap().0 == id.0));
    assert_ne!(FootprintPart::Pad(0).id(id), FootprintPart::Pad(1).id(id));
    assert_ne!(FootprintPart::Pad(0).id(id), FootprintPart::Zone(0).id(id));
}

#[test]
fn margins_of_the_board() {
    let footprint =
        footprint("(pad \"1\" smd circle (at 0 0) (size 1 1) (layers \"F.Cu\" \"F.Mask\"))");
    let options = BoardOptions { mask_margin: PcbCoord(50_000), ..BoardOptions::default() };
    let scene = footprint_scene(&footprint, &options, &Budget::unlimited());
    let shapes: Vec<_> = scene.items.into_iter().flat_map(|item| item.shapes).collect();
    assert_eq!(circle(on(&shapes, Layer::F_MASK)[0]).1, 550);

    // Never so small that it would have a negative size.
    let options = BoardOptions { mask_margin: PcbCoord(-900_000), ..options };
    let scene = footprint_scene(&footprint, &options, &Budget::unlimited());
    assert_eq!(scene.items[0].shapes.len(), 1);
}

#[test]
fn memory_is_limited() {
    let footprint = footprint(
        "(fp_text user \"A rather long text\" (at 0 0 0) (layer \"F.SilkS\")
            (effects (font (size 1 1) (thickness 0.1))))
        (fp_circle (center 0 0) (end 5 0) (stroke (width 0.1) (type solid)) (fill cross_hatch)
            (layer \"F.Fab\"))
        (pad \"1\" smd roundrect (at 0 0) (size 9 9) (layers \"F.Cu\") (roundrect_rratio 0.2))",
    );
    let all = Budget::unlimited();
    let whole = footprint_scene(&footprint, &BoardOptions::default(), &all);
    let spent = all.spent();
    assert!(spent > 0);
    for limit in (0..spent).step_by(97) {
        let budget = Budget::new(limit);
        let scene = footprint_scene(&footprint, &BoardOptions::default(), &budget);
        assert!(budget.is_exceeded() && scene != whole, "{limit} of {spent}");
    }
    let budget = Budget::new(spent);
    assert_eq!(footprint_scene(&footprint, &BoardOptions::default(), &budget), whole);
}
