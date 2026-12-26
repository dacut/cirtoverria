//! Small boards that take a lot of memory to read, if that is not limited.

use {
    cva_kicad_board::Board,
    cva_kicad_sexpr::ReadError,
    cva_memory_counter::{Counter, most_memory},
};

// This counts the whole program, so there must be only one test in this file.
#[global_allocator]
static COUNTER: Counter = Counter;

/// How long the texts are, in bytes.
const BYTES: usize = 100_000;

fn board(items: &str) -> String {
    format!("(kicad_pcb (version 20261031) (generator \"pcbnew\") {items})")
}

/// Reads a board within ever higher limits, until one is enough. Gives that limit.
fn read(what: &str, text: &str) -> u64 {
    let mut limit = 200_000;

    loop {
        let (board, taken) = most_memory(|| Board::parse_within(text, true, limit));
        assert!(taken <= limit as usize, "{what}: {taken} of {limit} bytes");

        match board {
            Ok((board, counted)) => {
                let (_, kept) = most_memory(|| board.clone());
                assert!(kept as u64 <= counted, "{what}: {kept} of {counted} bytes");
                return limit;
            }
            Err(ReadError::TooLarge) => limit += limit / 10,
            // This is not an item, which are kept.
            Err(_) => return limit,
        }
    }
}

#[test]
fn memory_is_limited() {
    let repeat = |text: &str| text.repeat(BYTES / text.len());

    // Most of these cannot be read, and are kept as they are.
    let deep = format!("{}{}", "(".repeat(100), ")".repeat(100));
    let deep = format!("(a {deep})");
    let at = "(at 0 0)";
    let line = "(start 0 0) (end 1 1)";
    let points = "(pts (xy 0 0) (xy 1 1) (xy 2 0))";
    for item in [
        "(a)",
        "(a a a a a)",
        "(a \"\")",
        &deep,
        "(net 1 \"\")",
        "(property \"\" \"\")",
        "(segment)",
        &format!("(segment {line} (width 1) (layer F.Cu))"),
        &format!("(segment {line} (width 1) (layer F.Cu) (net \"a\"))"),
        &format!("(arc {line} (mid 1 0) (width 1) (layer F.Cu))"),
        "(via)",
        &format!("(via {at} (size 1) (drill 1) (layers F.Cu B.Cu))"),
        "(zone)",
        &format!("(zone (layer F.Cu) (polygon {points}))"),
        &format!("(zone (layer F.Cu) (polygon {points}) (filled_polygon (layer F.Cu) {points}))"),
        "(footprint)",
        "(footprint \"\")",
        "(footprint \"\" (layer F.Cu))",
        "(module \"\" (layer F.Cu))",
        "(gr_line)",
        &format!("(gr_line {line} (layer F.Cu))"),
        &format!("(gr_rect {line} (layer F.Cu))"),
        "(gr_circle (center 0 0) (end 1 1) (layer F.Cu))",
        &format!("(gr_arc {line} (mid 1 0) (layer F.Cu))"),
        &format!("(gr_poly {points} (layer F.Cu))"),
        "(gr_text \"\" (at 0 0) (layer F.Cu))",
        &format!("(gr_text_box \"\" {line} (layer F.Cu))"),
        "(gr_vector)",
        "(dimension)",
        &format!("(dimension (type aligned) (layer F.Cu) {points} (height 1))"),
        "(image)",
        "(image (at 0 0) (layer F.Cu) (data \"\"))",
        "(barcode)",
        "(barcode (at 0 0) (layer F.Cu) (size 1 1) (text \"\"))",
        "(table)",
        "(table (column_count 1) (layer F.Cu) (cells))",
        "(stackup_table (a (xy \"\") b))",
        "(drill_chart)",
        "(generated (uuid \"\") (type a) (at 1) (start 1) (mid 1) (end 1) (center 1) (size 1)
            (width 1) (drill 1) (thickness 1) (stroke 1) (net 1) (pad 1) (via 1) (arc 1))",
        "(target)",
        "(target plus (at 0 0) (size 1) (width 1) (layer F.Cu))",
        "(point)",
        "(point (at 0 0) (size 1) (layer F.Cu))",
        "(group)",
        "(group \"\" (members))",
        "(generated)",
        "(constraint)",
        "(net_chains (net_chain (name \"\")))",
        "(variants (variant (name \"\")))",
        "(embedded_files (file (name \"\")))",
        "(net_class \"\" \"\")",
        "(title_block (comment 1 \"\"))",
        "(general)",
        "(layers (0 F.Cu signal))",
        "(setup (stackup (layer \"\" (type \"\"))))",
    ] {
        read(item, &board(&repeat(item)));
    }

    // Others that hold many.
    let footprint = |inside: &str| format!("(footprint \"\" (layer F.Cu) {inside} ");
    let pad = "(pad \"\" smd custom (at 0 0) (size 1 1) (layers F.Cu) ";
    for (start, text, end) in [
        ("(a ", "a ", ")"),
        ("(gr_poly (layer F.Cu) (pts ", "(xy 1 2)", "))"),
        ("(gr_poly (layer F.Cu) (pts ", "(arc (start 0 0) (mid 1 1) (end 2 0))", "))"),
        ("(zone (layer F.Cu) (polygon (pts ", "(xy 1 2)", ")))"),
        ("(zone (layer F.Cu) ", "(polygon (pts (xy 1 2)))", ")"),
        ("(zone (layer F.Cu) ", "(filled_polygon (layer F.Cu) (pts (xy 1 2)))", ")"),
        ("(zone (layers ", "F.Cu ", "))"),
        ("(zone (layer F.Cu) ", "(property (layer F.Cu) (hatch_position (xy 0 0)))", ")"),
        ("(group \"\" (members ", "a ", "))"),
        ("(group \"\" (members ", "\"00000000-0000-0000-0000-000000000001\" ", "))"),
        ("(layers ", "(0 F.Cu signal)", ")"),
        ("(layers ", "(0 F.Cu signal \"a\")", ")"),
        ("(setup (stackup ", "(layer \"F.Cu\" (type \"\"))", "))"),
        ("(setup (stackup (layer \"dielectric 1\" (type \"\") ", "addsublayer ", ")))"),
        ("(gr_text \"", "a", "\" (at 0 0) (layer F.Cu))"),
        ("(segment (start 0 0) (end 1 1) (width 1) (layer F.Cu) (net \"", "a", "\"))"),
        ("(segment (uuid \"", "\x7f", "\"))"),
        ("(segment (", "a", "))"),
        ("(segment (width ", "1", "))"),
        ("(segment ", "(net \"a\")", ")"),
        ("(segment ", "(start 0 0)", ")"),
        ("(segment ", "(uuid \"\")", ")"),
        ("(table (column_count 1) (layer F.Cu) (cells ", "(table_cell \"\")", "))"),
        (
            "(table (column_count 1) (layer F.Cu) (cells ",
            "(table_cell \"\" (start 0 0) (end 1 1) (layer F.Cu))",
            "))",
        ),
        ("(table (column_count 1) (layer F.Cu) (column_widths ", "1 ", ") (cells))"),
        ("(generated (uuid \"\") (type a) ", "(a a)", ")"),
        ("(generated (uuid \"\") (type a) ", "(a (pts (xy 1 2)))", ")"),
        ("(net_chains (net_chain (members ", "(net \"\")", ")))"),
        ("(net_chains (net_chain ", "(xy a)", "))"),
        ("(net_chains (net_chain ", "(xy 1 2)", "))"),
        ("(stackup_table ", "(xy 1 2)", ")"),
        ("(stackup_table ", "a ", ")"),
        ("(net_chains (net_chain (members ", "(member (net \"a\"))", ")))"),
        ("(embedded_files (file (name \"\") (data |", "aaaaaaa ", "|)))"),
        ("(image (at 0 0) (layer F.Cu) (data ", "\"aaaa\" ", "))"),
        (&footprint(""), "(pad \"\" smd rect (at 0 0) (size 1 1) (layers F.Cu))", ")"),
        (&footprint(""), "(pad \"\" smd rect)", ")"),
        (&footprint(""), "(fp_line (start 0 0) (end 1 1) (layer F.Cu))", ")"),
        (&footprint(""), "(fp_text user \"\" (at 0 0) (layer F.Cu))", ")"),
        (&footprint(""), "(property \"\" \"\")", ")"),
        (&footprint(""), "(property \"a\" \"\" (at 0 0) (layer F.Cu))", ")"),
        (&footprint(""), "(model \"\")", ")"),
        (&footprint(""), "(zone (layer F.Cu) (polygon (pts (xy 1 2))))", ")"),
        (&footprint(""), "(group \"\" (members))", ")"),
        (&footprint("(variants"), "(variant (name \"a\"))", "))"),
        (&footprint("(units"), "(unit (name \"\") (pins))", "))"),
        (&footprint("(units (unit (name \"\") (pins"), "\"1\" ", "))))"),
        (&footprint("(net_tie_pad_groups"), "\"1\" ", "))"),
        (&footprint("(jumper_pad_groups"), "(\"1\")", "))"),
        (&footprint("(component_classes"), "(class \"1\")", "))"),
        (&footprint("(private_layers"), "F.Cu ", "))"),
        (&footprint("(tags \""), "a", "\"))"),
        (&footprint(&format!("{pad} (primitives")), "(gr_line)", ")))"),
        (
            &footprint(&format!("{pad} (primitives")),
            "(gr_line (start 0 0) (end 1 1) (width 1))",
            ")))",
        ),
        (&footprint(&format!("{pad} (primitives (gr_poly (pts")), "(xy 1 2)", ")))))"),
        (
            &footprint(&format!("{pad} (padstack (mode custom)")),
            "(layer In1.Cu (shape circle) (size 1 1))",
            ")))",
        ),
    ] {
        read(start, &board(&format!("{start}{}{end}", repeat(text))));
    }

    let numbered = |start: &str, item: &dyn Fn(usize) -> String, end: &str| {
        board(&format!("{start}{}{end}", (0..BYTES / 20).map(item).collect::<String>()))
    };
    let property = |n| format!("(property \"{n}\" \"\")");
    read("properties with names", &numbered("", &property, ""));
    read("fields with names", &numbered(&footprint(""), &property, ")"));
    let file = |n| format!("(file (name \"{n}\") (data ||))");
    read("files", &numbered("(embedded_files ", &file, ")"));
    read("files of footprints", &numbered(&footprint("(embedded_files"), &file, "))"));
    read("nets", &numbered("", &|n| format!("(net {n} \"\")"), ""));
    let class = |n| format!("(class \"{n}\")");
    read("component classes", &numbered(&footprint("(component_classes"), &class, "))"));

    // Points in the wrong place, with text that is kept.
    let long = "a".repeat(BYTES / 10);
    for start in ["(generated (uuid \"\") (type a)", "(net_chains (net_chain", "(stackup_table"] {
        let end = ")".repeat(start.matches('(').count() - start.matches(')').count());
        let item = format!("{start} (xy \"{long}\"){end}");
        assert!(read(start, &board(&item.repeat(20))) > 20 * long.len() as u64);
    }

    // Layers of a padstack get copies of the shapes that they do not have themselves.
    let layers = (1..31).map(|n| format!("(layer \"In{n}.Cu\" (shape custom))"));
    let layers: String = layers.collect();
    for stack in [
        format!("(primitives (gr_poly (pts {}))) (padstack (mode custom)", repeat("(xy 1 2)")),
        format!(
            "(padstack (mode custom) (layer \"F.Cu\" (primitives (gr_poly (pts {}))))",
            repeat("(xy 1 2)")
        ),
        "(padstack (mode custom)".to_owned(),
    ] {
        read("padstacks", &board(&format!("{}{pad} {stack} {layers})))", footprint(""))));
    }
    // Vias get the size of each copper layer of the board.
    let copper = (1..31).map(|n| format!("({} \"In{n}.Cu\" signal)", 2 * n + 2));
    let copper = format!("(layers (0 F.Cu signal) {} (2 B.Cu signal))", copper.collect::<String>());
    let via = "(via (at 0 0) (layers F.Cu B.Cu) (padstack (mode custom)))";
    read("vias with a padstack", &board(&format!("{copper} {}", repeat(via))));

    let variant = |n| format!("(variants (variant (name \"\u{23a}{n}\")))");
    read("variants", &numbered("", &variant, ""));
    let variant = |n| format!("(variant (name \"\u{23a}{n}\"))");
    read("variants of footprints", &numbered(&footprint(""), &variant, ")"));
    let hidden = |_| "(fp_text user \"\" (at 0 0) (layer F.Cu) (hide yes))".to_owned();
    read("hidden text", &numbered(&footprint(""), &hidden, ")"));
    let uuid = |n: usize| format!("00000000-0000-0000-0000-{n:012}");
    let group = |n| format!("(group \"\" (uuid \"{}\") (members \"{}\"))", uuid(n), uuid(n + 1));
    read("groups in groups", &numbered("", &group, ""));

    // Each of these gets a copy of the net's name.
    let old = |items: &str| board(items).replace("20261031", "20221018");
    let track = "(segment (start 0 0) (end 1 1) (width 1) (layer F.Cu) (net 1))";
    let text = old(&format!("(net 1 \"{long}\") {}", track.repeat(1_000)));
    assert!(read("nets with long names", &text) > 5_000_000);

    // What KiCad writes takes much less than any of these.
    let track = |n: usize| {
        format!(
            "\t(segment\n\t\t(start {n}.27 20.32)\n\t\t(end {n}.27 25.4)\n\t\t(width 0.25)
            (layer \"F.Cu\")\n\t\t(net \"GND\")\n\t\t(uuid \"00000000-0000-0000-0000-{n:012}\")\n\t)\n"
        )
    };
    let text = board(&(0..BYTES / 50).map(track).collect::<String>());
    let memory = read("tracks", &text);
    assert!(memory < 12 * text.len() as u64, "{memory} for {}", text.len());
}
