//! Small boards that would take a lot of memory to draw, if that were not limited.

use {
    cva_kicad_board::Board,
    cva_kicad_scene_board::BoardInfo,
    cva_live::BoardView,
    cva_memory_counter::{Counter, most_memory},
    std::{collections::BTreeMap, fmt::Write as _},
};

// This counts the whole program, so there must be only one test in this file.
#[global_allocator]
static COUNTER: Counter = Counter;

/// What drawing the boards here may take.
const LIMITS: [usize; 3] = [1 << 20, 2 << 20, 6 << 20];

/// How many times the limit it may take in fact. Not all is counted, such as the room that lists
/// have for more, and some is only there for a short time.
const MOST_ALLOWED: usize = 2;

/// Text made of parts for each of the numbers below `count`.
fn repeat(count: usize, part: impl Fn(usize) -> String) -> String {
    (0..count).fold(String::new(), |mut all, index| {
        let _ = write!(all, "{}", part(index));
        all
    })
}

fn text(text: &str, options: &str) -> String {
    format!(
        r#"(gr_text "{text}" (at 50 50 30) (layer "F.SilkS" {options})
            (effects (font (size 1 1) (thickness 0.1))))"#
    )
}

/// A footprint with a reference and these items.
fn footprint(reference: &str, items: &str) -> String {
    format!(
        r#"(footprint "a" (layer "F.Cu") (at 10 10 45) (property "Reference" "{reference}" (at 0 0)
            (layer "F.SilkS") (hide yes) (effects (font (size 1 1) (thickness 0.1)))) {items})"#
    )
}

/// What each board has much of, and its items.
fn boards() -> Vec<(&'static str, String)> {
    let long = "x".repeat(50_000);
    let points = repeat(20_000, |i| format!("(xy {} {})", f64::from(i as u32) / 100.0, i % 2));
    let stroke = |width: &str, kind: &str| format!("(stroke (width {width}) (type {kind}))");
    vec![
        (
            "tracks",
            repeat(40_000, |i| {
                format!(r#"(segment (start {i} 0) (end {i} 1) (width 0.2) (layer "F.Cu"))"#)
            }),
        ),
        (
            "vias through many layers",
            repeat(5_000, |i| {
                format!(r#"(via (at {i} 0) (size 0.8) (drill 0.4) (layers "F.Cu" "B.Cu"))"#)
            }),
        ),
        (
            "pads on many layers",
            footprint(
                "U1",
                &repeat(5_000, |i| {
                    format!(
                        r#"(pad "{i}" thru_hole roundrect (at {i} 0) (size 2 1) (drill 0.5)
                        (layers "*.Cu" "*.Mask") (roundrect_rratio 0.25))"#
                    )
                }),
            ),
        ),
        (
            "a custom pad with many points on many layers",
            footprint(
                "U1",
                &format!(
                    r#"(pad "1" thru_hole custom (at 0 0) (size 1 1) (drill 0.5) (layers "*.Cu")
                    (options (clearance outline) (anchor circle)) (primitives
                    (gr_poly (pts {points}) (width 0.1) (fill yes))))"#
                ),
            ),
        ),
        (
            "a zone on many layers",
            format!(r#"(zone (layers "*.Cu") (hatch edge 0.5) (polygon (pts {points})))"#),
        ),
        (
            "a zone with fine hatching",
            r#"(zone (layer "F.Cu") (hatch full 0.0001)
                (polygon (pts (xy 0 0) (xy 200 0) (xy 200 200) (xy 0 200))))"#
                .to_owned(),
        ),
        (
            "a filled zone",
            format!(
                r#"(zone (layer "F.Cu") (polygon (pts (xy 0 0) (xy 9 0) (xy 9 9)))
                    (filled_polygon (layer "F.Cu") (pts {points})))"#
            ),
        ),
        (
            "a line with short dashes",
            format!(
                r#"(gr_line (start 0 0) (end 2000 0) {} (layer "F.SilkS"))"#,
                stroke("0.0001", "dot")
            ),
        ),
        (
            "a circle with short dashes",
            format!(
                r#"(gr_circle (center 0 0) (end 1000 0) {} (layer "F.SilkS"))"#,
                stroke("0.0001", "dash")
            ),
        ),
        (
            "a shape with narrow hatching",
            format!(
                r#"(gr_rect (start 0 0) (end 1000 1000) {} (fill cross_hatch) (layer "F.SilkS"))"#,
                stroke("0.0001", "solid")
            ),
        ),
        (
            "a curve",
            repeat(5_000, |i| {
                format!(
                    r#"(gr_curve (pts (xy 0 0) (xy 1000 {i}) (xy 0 1000) (xy 1000 1000)) {}
                        (layer "F.SilkS"))"#,
                    stroke("0.0001", "solid")
                )
            }),
        ),
        ("long text", text(&long, "")),
        ("long knocked-out text", text(&long, "knockout")),
        (
            "long text in many places",
            footprint("U1", "") + &repeat(1_000, |_| text("${U1:LONG}", "")),
        ),
        (
            "a text variable in many places",
            repeat(1_000, |_| text("${LONG}${LONG}${LONG}${LONG}", "")),
        ),
        (
            "footprints that text can refer to",
            repeat(20_000, |i| footprint(&format!("U{i}"), "")) + &text("${U1:VALUE}", ""),
        ),
        (
            "text that refers to longer text each time",
            footprint(&"${LONG}".repeat(10_000), "")
                + &footprint("U1", "").replace("\"U1\"", &format!("\"{}\"", "${LONG}".repeat(100)))
                + &text(&"${LONG}".repeat(10_000), ""),
        ),
        (
            "text boxes",
            repeat(2_000, |_| {
                r#"(gr_text_box "a few words that take several lines" (start 0 0) (end 5 5)
                    (layer "F.SilkS") (effects (font (size 1 1) (thickness 0.1))))"#
                    .to_owned()
            }),
        ),
        (
            "a table",
            format!(
                r#"(table (column_count 100) (layer "F.SilkS")
                    (border (external yes) (header yes) {0}) (separators (rows yes) (cols yes) {0})
                    (column_widths {1}) (row_heights {1}) (cells {2}))"#,
                stroke("0.1", "dot"),
                "10 ".repeat(100),
                repeat(5_000, |_| {
                    r#"(table_cell "a" (start 0 0) (end 9 9) (margins 1 1 1 1) (span 1 1)
                        (layer "F.SilkS") (effects (font (size 1 1) (thickness 0.1))))"#
                        .to_owned()
                }),
            ),
        ),
        (
            "nets of tracks",
            repeat(10_000, |i| {
                format!(
                    r#"(via (at {i} 0) (size 0.8) (drill 0.4) (layers "F.Cu" "B.Cu")
                        (remove_unused_layers yes) (net "N{i}"))"#
                )
            }),
        ),
        ("items that cannot be read", format!(r#"(gr_line "{long}")"#).repeat(200)),
        (
            "footprints",
            repeat(3_000, |_| {
                footprint(
                    "U1",
                    r#"(fp_line (start 0 0) (end 1 1) (stroke (width 0.1) (type solid))
                    (layer "F.SilkS"))"#,
                )
            }),
        ),
    ]
}

#[test]
fn memory_is_limited() {
    let copper: String =
        (1..=30).map(|i| format!(r#"({} "In{i}.Cu" signal)"#, 2 * i + 2)).collect();
    let variables = BTreeMap::from([("LONG".to_owned(), "x".repeat(50_000))]);
    let info = BoardInfo { path: "a.kicad_pcb", project_name: "a", text_variables: &variables };
    let mut refused = 0;
    for (what, items) in boards() {
        let source = format!(
            r#"(kicad_pcb (version 20261031) (generator "pcbnew") (paper "A4")
                (layers (0 "F.Cu" signal) {copper} (2 "B.Cu" signal) (5 "F.SilkS" user)
                    (1 "F.Mask" user) (3 "B.Mask" user)) {items})"#
        );
        let board = Board::parse_lenient(&source).unwrap();
        let is_bad = what == "items that cannot be read";
        assert_eq!(board.invalid_items.is_empty(), !is_bad, "{what}");
        for limit in LIMITS {
            let (view, taken) = most_memory(|| BoardView::new(&board, &info, limit as u64));
            refused += usize::from(view.is_err());
            assert!(taken <= limit * MOST_ALLOWED, "{what}: {taken} of {limit} bytes");
        }
    }
    assert!(refused > 20, "only {refused} were refused");
}
