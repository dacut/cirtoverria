//! What happens to wires when something at them changes.

mod common;

use {
    common::{
        Desk, assert_same, at, blank, dot, entry, id, label, line, locked, marker, nets, new_line,
        resistor, set_text, shift, torn, wire,
    },
    cva_kicad_edit::{Edit, NewItem, Rejection},
    cva_kicad_schematic::{Item, LineKind},
};

fn new_dot(number: u32, x: i32, y: i32) -> Edit {
    Edit::Add { items: vec![NewItem::Junction { id: id(number.into()), position: at(x, y) }] }
}

#[test]
fn a_wire_that_ends_on_another_is_joined_with_a_dot() {
    let mut desk = Desk::new(&[wire(1, [0, 0, 20, 0])]);
    desk.add_wire(2, [10, 0, 10, 10]);
    assert_eq!(desk.wires(), [[0, 0, 10, 0], [10, 0, 10, 10], [10, 0, 20, 0]]);
    assert_eq!(desk.dots(), [[10, 0]]);
    // The part at the start is still the same wire.
    assert!(matches!(desk.item(1), Item::Line(line) if line.end == at(10, 0)));

    desk.delete(&[2]);
    assert_eq!(desk.wires(), [[0, 0, 20, 0]]);
    assert!(desk.dots().is_empty());
}

#[test]
fn wires_that_cross_are_only_joined_if_somebody_says_so() {
    let mut desk = Desk::new(&[wire(1, [0, 0, 20, 0])]);
    desk.add_wire(2, [10, -10, 10, 10]);
    assert_eq!(desk.wires(), [[0, 0, 20, 0], [10, -10, 10, 10]]);
    assert!(desk.dots().is_empty());

    desk.edit(new_dot(3, 10, 0));
    assert_eq!(desk.wires().len(), 4);
    assert_eq!(desk.dots(), [[10, 0]]);

    // Something else at the wires does not take it away.
    desk.add_wire(4, [15, 0, 15, 5]);
    assert_eq!(desk.dots(), [[10, 0], [15, 0]]);

    desk.delete(&[3]);
    assert_eq!(desk.dots(), [[15, 0]]);
    assert!(desk.wires().contains(&[10, -10, 10, 10]));

    // The same if the dot is moved away. One that has to be there comes back.
    desk.edit(new_dot(5, 10, 0)).edit(shift(&[5], 1, 1, false));
    assert_eq!(desk.dots(), [[15, 0]]);
    let dot = desk.items().iter().find(|item| matches!(item, Item::Junction(_))).unwrap();
    let items = vec![*dot.uuid().unwrap()];
    desk.edit(Edit::Delete { items });
    assert_eq!(desk.dots(), [[15, 0]]);
}

#[test]
fn a_dot_that_joins_nothing_goes_away() {
    let mut desk = Desk::new(&[wire(1, [0, 0, 20, 0])]);
    desk.edit(new_dot(2, 5, 0)).edit(new_dot(3, 50, 50));
    assert_eq!(desk.wires(), [[0, 0, 20, 0]]);
    assert!(desk.dots().is_empty());
}

#[test]
fn two_dots_become_one() {
    let mut desk = Desk::new(&[
        wire(1, [0, 0, 10, 0]),
        wire(2, [10, 0, 20, 0]),
        wire(3, [10, 0, 10, 10]),
        dot(4, 10, 0),
    ]);
    desk.edit(new_dot(5, 10, 0));
    assert_eq!(desk.dots(), [[10, 0]]);
}

#[test]
fn wires_in_line_become_one() {
    // They touch, cover each other, or one is within the other, in any direction.
    for ends in [[10, 0, 20, 0], [20, 0, 10, 0], [5, 0, 20, 0], [0, 0, 20, 0], [-5, 0, 20, 0]] {
        let mut desk = Desk::new(&[wire(1, [10, 0, 0, 0])]);
        desk.add_wire(2, ends);
        assert_eq!(desk.wires(), [[ends[0].min(0), 0, 20, 0]], "{ends:?}");
        // The one that was there stays.
        desk.item(1);
    }
    let mut desk = Desk::new(&[wire(1, [0, 0, 20, 0])]);
    desk.add_wire(2, [5, 0, 10, 0]);
    assert_eq!(desk.wires(), [[0, 0, 20, 0]]);

    // Many at once.
    let mut desk =
        Desk::new(&[0, 1, 2, 3].map(|n| wire(n + 1, [20 * n as i32, 0, 20 * n as i32 + 10, 0])));
    desk.add_wire(9, [5, 0, 65, 0]);
    assert_eq!(desk.wires(), [[0, 0, 70, 0]]);

    // Those next to each other, or apart, do not.
    let mut desk = Desk::new(&[wire(1, [0, 0, 10, 0])]);
    desk.add_wire(2, [0, 1, 10, 1]).add_wire(3, [11, 0, 20, 0]);
    assert_eq!(desk.wires().len(), 3);
}

#[test]
fn lines_of_different_kinds_stay_apart() {
    let mut desk = Desk::new(&[line("bus", 1, [0, 0, 10, 0])]);
    desk.add_wire(2, [10, 0, 20, 0]).add_wire(3, [5, 0, 5, 10]);
    let add = |n, ends| Edit::Add { items: vec![new_line(LineKind::Graphic, n, ends)] };
    desk.edit(add(4, [10, 0, 10, 10])).edit(add(5, [10, 10, 10, 20]));
    assert_eq!(desk.wires(), [[5, 0, 5, 10], [10, 0, 20, 0]]);
    assert_eq!(desk.lines(LineKind::Bus), [[0, 0, 10, 0]]);
    assert_eq!(desk.lines(LineKind::Graphic).len(), 2);
    assert!(desk.dots().is_empty());
}

#[test]
fn pins_count_for_dots() {
    // A wire that goes through a pin has a dot there. One that ends there, or goes on, has none.
    let mut desk = Desk::new(&[resistor(1, 0, 0)]);
    desk.add_wire(2, [5, -10, 5, 10]);
    assert_eq!(desk.dots(), [[5, 0]]);
    assert_eq!(desk.wires(), [[5, -10, 5, 0], [5, 0, 5, 10]]);
    desk.delete(&[1]);
    assert_eq!(desk.wires(), [[5, -10, 5, 10]]);
    assert!(desk.dots().is_empty());

    let mut desk = Desk::new(&[resistor(1, 0, 0), resistor(2, 20, 0)]);
    desk.add_wire(3, [5, 0, 5, 10]);
    assert!(desk.dots().is_empty());
    // Here, three things meet: two pins and a wire.
    desk.edit(shift(&[2], -10, 0, false));
    assert_eq!(desk.dots(), [[5, 0]]);
}

#[test]
fn labels_do_not_split_wires() {
    let mut desk = Desk::new(&[wire(1, [0, 0, 10, 0]), label(2, "A", 10, 0)]);
    desk.add_wire(3, [10, 0, 20, 0]);
    assert_eq!(desk.wires(), [[0, 0, 20, 0]]);
    assert!(desk.dots().is_empty());
}

#[test]
fn wires_without_a_length_go_away() {
    let mut desk = Desk::new(&[resistor(1, 0, 0)]);
    desk.add_wire(2, [5, 0, 5, 0]);
    assert!(desk.wires().is_empty());
    // Nobody could see the others either.
    for kind in [LineKind::Bus, LineKind::Graphic] {
        desk.edit(Edit::Add { items: vec![new_line(kind, 3, [5, 0, 5, 0])] });
        assert!(desk.lines(kind).is_empty(), "{kind:?}");
    }
}

#[test]
fn slanted_wires_are_joined_as_well() {
    let mut desk = Desk::new(&[wire(1, [0, 0, 20, 10])]);
    desk.add_wire(2, [10, 5, 10, 20]);
    assert_eq!(desk.wires(), [[0, 0, 10, 5], [10, 5, 10, 20], [10, 5, 20, 10]]);
    assert_eq!(desk.dots(), [[10, 5]]);
    desk.delete(&[2]);
    assert_eq!(desk.wires(), [[0, 0, 20, 10]]);
}

#[test]
fn locked_wires_stay_as_they_are() {
    let mut desk = Desk::new(&[locked(wire(1, [0, 0, 20, 0]))]);
    desk.add_wire(2, [10, 0, 10, 10]).add_wire(3, [20, 0, 30, 0]);
    assert_eq!(desk.wires(), [[0, 0, 20, 0], [10, 0, 10, 10], [20, 0, 30, 0]]);
    assert_eq!(desk.dots(), [[10, 0]]);
}

#[test]
fn the_rest_of_the_sheet_is_not_tidied() {
    // Elsewhere, two wires could be one.
    let mut desk = Desk::new(&[wire(1, [0, 50, 10, 50]), wire(2, [10, 50, 20, 50])]);
    desk.add_wire(3, [0, 0, 10, 0]);
    assert_eq!(desk.wires().len(), 3);
}

#[test]
fn wires_get_longer_and_shorter() {
    let mut desk = Desk::new(&[resistor(1, 0, 0), wire(2, [5, 0, 20, 0])]);
    desk.drag(&[1], -10, 0);
    assert_eq!(desk.wires(), [[-5, 0, 20, 0]]);
    desk.drag(&[1], 20, 0);
    assert_eq!(desk.wires(), [[15, 0, 20, 0]]);
    // Nothing is left of the wire if the pin is at its other end.
    desk.drag(&[1], 5, 0);
    assert!(desk.wires().is_empty());
}

#[test]
fn moving_without_connections_leaves_the_wires() {
    let mut desk = Desk::new(&[resistor(1, 0, 0), wire(2, [5, 0, 20, 0])]);
    desk.edit(shift(&[1], 0, 10, false));
    assert_eq!(desk.wires(), [[5, 0, 20, 0]]);
}

#[test]
fn corners_move_along() {
    // From the pin to the right, and then down.
    let items = [resistor(1, 0, 0), wire(2, [5, 0, 20, 0]), wire(3, [20, 0, 20, 30])];
    let mut desk = Desk::new(&items);
    desk.drag(&[1], 0, 10);
    assert_eq!(desk.wires(), [[5, 10, 20, 10], [20, 10, 20, 30]]);
    desk.drag(&[1], 3, -20);
    assert_eq!(desk.wires(), [[8, -10, 20, -10], [20, -10, 20, 30]]);
}

#[test]
fn wires_get_corners_where_their_other_end_stays() {
    for other in [resistor(3, 25, 0), wire(3, [20, 0, 30, 0]).replace("(wire", "(bus")] {
        let mut desk = Desk::new(&[resistor(1, 0, 0), wire(2, [5, 0, 20, 0]), other]);
        desk.drag(&[1], 0, 10);
        assert_eq!(desk.wires(), [[5, 0, 5, 10], [5, 0, 20, 0]]);
    }
    // A slanted wire is just another slanted wire then.
    let mut desk = Desk::new(&[resistor(1, 0, 0), wire(2, [5, 0, 20, 7]), resistor(3, 25, 7)]);
    desk.drag(&[1], 0, 10);
    assert_eq!(desk.wires(), [[5, 10, 20, 7]]);
}

#[test]
fn wires_between_things_that_move_come_along() {
    let mut desk = Desk::new(&[
        resistor(1, 0, 0),
        resistor(2, 20, 0),
        wire(3, [5, 0, 15, 0]),
        label(4, "A", 10, 0),
        wire(5, [10, 0, 10, 20]),
        dot(6, 10, 0),
    ]);
    desk.drag(&[1, 2], 0, 5);
    // With the wire, all that is on it.
    assert_eq!(desk.dots(), [[10, 5]]);
    assert!(matches!(desk.item(4), Item::Label(label) if label.position == at(10, 5)));
    assert_eq!(desk.wires(), [[5, 5, 10, 5], [10, 5, 10, 20], [10, 5, 15, 5]]);
}

#[test]
fn labels_at_pins_come_along() {
    let mut desk = Desk::new(&[resistor(1, 0, 0), label(2, "A", 5, 0), label(3, "B", 6, 0)]);
    desk.drag(&[1], 0, 5);
    assert!(matches!(desk.item(2), Item::Label(label) if label.position == at(5, 5)));
    assert!(matches!(desk.item(3), Item::Label(label) if label.position == at(6, 0)));
    // They can be moved on their own, though.
    desk.drag(&[2], 0, 1);
    assert!(matches!(desk.item(1), Item::Symbol(symbol) if symbol.position == at(0, 5)));
}

#[test]
fn pins_that_touch_get_a_wire_between_them() {
    let mut desk = Desk::new(&[resistor(1, 0, 0), resistor(2, 10, 0)]);
    desk.drag(&[2], 10, 10);
    assert_eq!(desk.wires(), [[5, 0, 15, 0], [15, 0, 15, 10]]);

    // The same with a wire that goes through.
    let mut desk = Desk::new(&[
        resistor(1, 0, 0),
        wire(2, [5, -10, 5, 0]),
        wire(3, [5, 0, 5, 10]),
        locked(wire(4, [5, 0, 8, 0])),
        dot(5, 5, 0),
    ]);
    desk.drag(&[1], -10, 0);
    assert!(desk.wires().contains(&[-5, 0, 5, 0]));
    assert!(desk.wires().contains(&[5, 0, 8, 0]));
}

#[test]
fn wires_that_are_moved_stay_connected() {
    // The middle of three wires, between two pins.
    let mut desk = Desk::new(&[
        resistor(1, 0, 0),
        wire(2, [5, 0, 20, 0]),
        wire(3, [20, 0, 20, 30]),
        wire(4, [20, 30, 40, 30]),
        resistor(5, 45, 30),
    ]);
    desk.drag(&[3], 5, 0);
    assert_eq!(desk.wires(), [[5, 0, 25, 0], [25, 0, 25, 30], [25, 30, 40, 30]]);
    // One that is at a pin does not take the symbol along.
    desk.drag(&[2], 0, 10);
    assert_eq!(desk.wires(), [[5, 0, 5, 10], [5, 10, 25, 10], [25, 10, 25, 30], [25, 30, 40, 30]]);
    assert!(matches!(desk.item(1), Item::Symbol(symbol) if symbol.position == at(0, 0)));
}

#[test]
fn labels_stay_on_wires_that_change() {
    let place = |desk: &Desk| match desk.item(3) {
        Item::Label(label) => label.position,
        _ => panic!(),
    };
    let label = label(3, "A", 10, 0);
    let mut desk = Desk::new(&[resistor(1, 0, 0), wire(2, [5, 0, 20, 0]), label.clone()]);
    // It only moves if the wire gets too short.
    desk.drag(&[1], 3, 0);
    assert_eq!(place(&desk), at(10, 0));
    desk.drag(&[1], 6, 0);
    assert_eq!(place(&desk), at(14, 0));
    // Now it is at the pin, and goes with it.
    desk.drag(&[1], -14, 5);
    assert_eq!(place(&desk), at(0, 5));

    // With a new corner, it stays on the part that is in line, even if that is on the other side.
    let items = [resistor(1, 0, 0), wire(2, [5, 0, 20, 0]), label.clone(), resistor(4, 25, 0)];
    for (by, x) in [(0, 10), (8, 13), (30, 20)] {
        let mut desk = Desk::new(&items);
        desk.drag(&[1], by, 5);
        assert_eq!(place(&desk), at(x, 0));
    }

    // With a corner that moves along, it does so too.
    let items = [resistor(1, 0, 0), wire(2, [5, 0, 20, 0]), label, wire(4, [20, 0, 20, 9])];
    let mut desk = Desk::new(&items);
    desk.drag(&[1], 0, 3);
    assert_eq!(place(&desk), at(10, 3));
}

#[test]
fn what_connects_to_the_middle_of_a_wire_stays_connected() {
    // Nobody has tidied this: there is no dot where the pin of the other resistor is.
    let mut desk =
        Desk::new(&[resistor(1, 0, 0), wire(2, [5, 0, 20, 0]), resistor(3, 15, 0), dot(4, 0, 90)]);
    desk.drag(&[1], 0, 5);
    assert_eq!(desk.wires(), [[5, 0, 5, 5], [5, 0, 10, 0], [10, 0, 20, 0]]);
    assert_eq!(desk.dots(), [[0, 90], [10, 0]]);
}

/// A bus with entries, and a sheet that it goes to.
#[test]
fn buses_are_not_wires() {
    let entry = |number: u32, x: i32, y: i32| {
        let id = id(number.into());
        format!(r#"(bus_entry (at {x} {y}) (size 2 2) (uuid "{id}"))"#)
    };
    // Its parts on both sides of an entry stay apart, without a dot. A wire goes on at the entry.
    let parts = [line("bus", 1, [0, 0, 0, 10]), line("bus", 2, [0, 10, 0, 20]), entry(3, 0, 10)];
    let mut desk = Desk::new(&parts);
    desk.add_wire(4, [2, 12, 9, 12]);
    desk.edit(shift(&[1, 2, 3], 1, 0, true));
    assert_eq!(desk.lines(LineKind::Bus), [[1, 0, 1, 10], [1, 10, 1, 20]]);
    assert_eq!(desk.wires(), [[3, 12, 9, 12]]);
    assert!(desk.dots().is_empty());
    desk.delete(&[3]);
    assert_eq!(desk.lines(LineKind::Bus), [[1, 0, 1, 20]]);

    // One entry and two wires get a dot, but not two entries and a wire.
    let mut desk = Desk::new(&[entry(1, 0, 0), wire(2, [2, 2, 9, 2])]);
    desk.add_wire(3, [2, 2, 2, 9]);
    assert_eq!(desk.dots(), [[2, 2]]);
    let mut desk = Desk::new(&[entry(1, 0, 0), entry(3, 2, 2)]);
    desk.add_wire(2, [2, 2, 9, 2]);
    assert!(desk.dots().is_empty());
}

#[test]
fn buses_stay_buses_at_sheet_pins() {
    let sheet = format!(
        r#"(sheet (at 0 0) (size 10 10) (uuid "{}") (property "Sheetname" "S" (at 0 0 0))
            (property "Sheetfile" "s.kicad_sch" (at 0 10 0))
            (pin "D[0..3]" input (at 10 5 0) (uuid "{}")))"#,
        id(1),
        id(2)
    );
    let others = [("s.kicad_sch", common::sheet(&[]).replace("5c0f6ac6", "6c0f6ac6"))];
    let items = [sheet, line("bus", 3, [10, 5, 10, 20])];
    let mut desk = Desk::with(common::load(&items, &others));
    desk.drag(&[3], 5, 0);
    assert_eq!(desk.lines(LineKind::Bus), [[10, 5, 15, 5], [15, 5, 15, 20]]);
    assert!(desk.wires().is_empty());
}

#[test]
fn wires_and_buses_that_touch_are_not_connected() {
    let items = [line("bus", 1, [-10, 0, 10, 0]), wire(2, [0, -10, 0, 0]), wire(3, [5, -5, 5, 5])];
    let mut desk = Desk::new(&items);
    desk.drag(&[1], 0, 5);
    assert_eq!(desk.wires(), [[0, -10, 0, 0], [5, -5, 5, 5]]);
    assert_eq!(desk.lines(LineKind::Bus), [[-10, 5, 10, 5]]);
    desk.drag(&[2], 0, 15);
    assert_eq!(desk.wires(), [[0, 5, 0, 15], [5, -5, 5, 5]]);
    assert_eq!(desk.lines(LineKind::Bus), [[-10, 5, 10, 5]]);

    // Where they cross, a label or a dot is for the wire.
    let crossing = [
        line("bus", 1, [-10, 0, 10, 0]),
        wire(2, [0, -10, 0, 10]),
        wire(3, [0, 0, 5, 9]),
        dot(4, 0, 0),
        label(5, "A", 0, 0),
    ];
    let mut desk = Desk::new(&crossing);
    desk.drag(&[1], 0, 5);
    assert_eq!(desk.dots(), [[0, 0]]);
    assert!(matches!(desk.item(5), Item::Label(label) if label.position == at(0, 0)));
}

#[test]
fn locked_things_stay_connected() {
    // On the wire, and where it ends at the pin.
    let label_on = |x| locked(label(3, "A", x, 0));
    let mut desk = Desk::new(&[resistor(1, 0, 0), wire(2, [5, 0, 20, 0]), label_on(10)]);
    desk.drag(&[1], 8, 0);
    assert_eq!(desk.wires(), [[10, 0, 13, 0], [13, 0, 20, 0]]);
    desk.drag(&[1], 0, 5);
    assert_eq!(desk.wires(), [[10, 0, 13, 0], [13, 0, 13, 5], [13, 0, 20, 0]]);
    assert!(matches!(desk.item(3), Item::Label(label) if label.position == at(10, 0)));

    let mut desk = Desk::new(&[resistor(1, 0, 0), label_on(5)]);
    desk.drag(&[1], 3, 0);
    assert_eq!(desk.wires(), [[5, 0, 8, 0]]);

    let entry = format!(r#"(bus_entry (at 5 0) (size 2 2) (uuid "{}"))"#, id(3));
    let mut desk = Desk::new(&[line("bus", 1, [5, -9, 5, 9]), locked(entry)]);
    desk.drag(&[1], 3, 0);
    assert_eq!(desk.lines(LineKind::Bus), [[5, 0, 8, 0], [8, -9, 8, 0], [8, 0, 8, 9]]);
}

#[test]
fn corners_do_not_leave_pins_behind() {
    let mut desk = Desk::new(&[
        resistor(1, 0, 0),
        wire(2, [5, 0, 20, 0]),
        wire(3, [20, 0, 20, 30]),
        resistor(4, 25, 10),
    ]);
    desk.drag(&[1], 0, 20);
    assert_eq!(desk.wires(), [[5, 0, 5, 20], [5, 0, 20, 0], [20, 0, 20, 30]]);
}

/// Loads a sheet with a symbol whose units have their right pin in different places.
fn with_symbol(unit_pins: &str, uses: &str, items: &[String]) -> Desk {
    let source = common::sheet(items)
        .replace("(lib_symbols", &format!("(lib_symbols (symbol \"U\" {unit_pins})"))
        .replace("(unit 1)", &format!("(unit 1) {uses}"));
    let mut files = cva_kicad_project::MemoryFiles::new();
    files.insert("demo.kicad_pro", "{}");
    files.insert(common::FILE, source);
    let options = cva_kicad_project::LoadOptions::default();
    let project = cva_kicad_project::Project::load(&files, "demo.kicad_pro", &options).unwrap();
    Desk::with(cva_kicad_edit::Document::new(project))
}

#[test]
fn pins_that_do_not_connect_have_no_wires() {
    let pins = r#"(symbol "U_1_1"
            (pin no_connect line (at 5 0 180) (length 1) (name "") (number "1")
        (alternate "X" passive line)))"#;
    let symbol = resistor(1, 0, 0).replace(r#""R")"#, r#""U")"#);
    let items = [symbol.clone(), wire(2, [5, 0, 20, 0]), wire(3, [5, -5, 5, 5])];
    let mut desk = with_symbol(pins, "", &items);
    desk.drag(&[1], 0, 20);
    assert_eq!(desk.wires(), [[5, -5, 5, 0], [5, 0, 5, 5], [5, 0, 20, 0]]);

    // With its other function, it does.
    let symbol =
        symbol.replace("(property \"Value\"", "(pin \"1\" (alternate \"X\")) (property \"Value\"");
    let mut desk = with_symbol(pins, "", &[symbol, wire(2, [5, 0, 20, 0])]);
    desk.drag(&[1], 0, 20);
    assert_eq!(desk.wires(), [[5, 0, 5, 20], [5, 0, 20, 0]]);
}

#[test]
fn the_unit_of_each_use_counts() {
    let pins = r#"
        (symbol "U_1_1" (pin passive line (at 5 0 180) (length 1) (name "") (number "1")))
        (symbol "U_2_1" (pin passive line (at 7 0 180) (length 1) (name "") (number "2")))"#;
    let uses = r#"(instances (project "demo"
        (path "/5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e" (reference "U1") (unit 2))))"#;
    let symbol = resistor(1, 0, 0).replace(r#""R")"#, r#""U")"#);
    let mut desk =
        with_symbol(pins, uses, &[symbol, wire(2, [7, 0, 20, 0]), wire(3, [5, 0, 5, 9])]);
    desk.drag(&[1], 0, 20);
    assert_eq!(desk.wires(), [[5, 0, 5, 9], [7, 0, 7, 20], [7, 0, 20, 0]]);
}

#[test]
fn many_wires_in_one_line_are_quick_to_move() {
    let count = 10_000;
    let items: Vec<String> =
        (0..count).map(|n| wire(n + 1, [2 * n as i32, 0, 2 * n as i32 + 1, 0])).collect();
    let all: Vec<u32> = (1..=count).collect();
    let group = format!(r#"(group "G" (uuid "{}") (members"#, id(1 << 40));
    let members: String = all.iter().map(|n| format!(r#" "{}""#, id((*n).into()))).collect();
    // One that is much longer does not change that.
    let bus = line("bus", count + 1, [0, 2, 2 * count as i32, 2]);
    let mut desk = Desk::new(&[&items[..], &[bus, format!("{group}{members}))")]].concat());
    let start = std::time::Instant::now();
    desk.edit(shift(&all, 0, 1, false)).drag(&all, 0, 1);
    assert_eq!(desk.wires().len(), items.len());
    desk.delete(&all).undo();
    assert_eq!(desk.wires().len(), items.len());
    // If each looked at all others, this would take much longer.
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}

#[test]
fn what_moves_can_be_at_several_points_of_a_wire() {
    // Both ends of 1 are on 2, which others end on farther away.
    let mut desk = Desk::new(&[
        entry(1, 0, 0),
        wire(2, [0, 0, 9, 9]),
        wire(3, [4, 4, 9, 4]),
        wire(4, [6, 6, 9, 6]),
    ]);
    desk.drag(&[1], -4, 0);
    assert_eq!(desk.dots(), [[-2, 2], [4, 4], [6, 6]]);
    let expected =
        [[-4, 0, -2, 2], [-2, 2, 4, 4], [4, 4, 6, 6], [4, 4, 9, 4], [6, 6, 9, 6], [6, 6, 9, 9]];
    assert_eq!(desk.wires(), expected);
}

#[test]
fn wires_can_be_as_long_as_a_file_can_say() {
    // Their lengths are more than coordinates can be.
    let far = 150_000;
    let mut desk = Desk::new(&[
        wire(1, [-far, 0, far, 0]),
        wire(2, [-140_000, -5, -140_000, 5]),
        resistor(3, far + 5, 0),
    ]);
    let before = desk.saved();
    desk.edit(new_dot(4, -140_000, 0));
    assert_eq!(desk.wires().len(), 4);
    desk.delete(&[4]);
    assert_eq!(desk.wires(), [[-far, 0, far, 0], [-140_000, -5, -140_000, 5]]);
    desk.edit(new_dot(5, -140_000, 0)).drag(&[3], 0, 5);
    assert!(desk.wires().contains(&[far, 0, far, 5]));
    for _ in 0..4 {
        desk.undo();
    }
    common::assert_same(&desk.saved(), &before);

    // This one is split where the label is at the crossing.
    let mut desk = Desk::new(&[
        wire(1, [-far, 0, far, 0]),
        wire(2, [140_000, -5, 140_000, 5]),
        label(4, "A", 140_000, 0),
        resistor(3, -far - 5, 0),
    ]);
    let before = desk.saved();
    desk.drag(&[3], 0, 5);
    assert_eq!(desk.dots(), [[140_000, 0]]);
    desk.undo();
    common::assert_same(&desk.saved(), &before);
}

#[test]
fn wires_that_cover_each_other_are_quick_to_move() {
    let count = 4_000;
    // All have one end in common, or each is inside of the one before.
    let row = |n: u32| [0, 0, n as i32, 0];
    let nested = |n: u32| [n as i32, 0, 2 * count as i32 + 1 - n as i32, 0];
    let ends: [&dyn Fn(u32) -> [i32; 4]; 2] = [&row, &nested];
    for ends in ends {
        for is_locked in [false, true] {
            let wires = (1..=count).map(|n| wire(n, ends(n)));
            let wires = wires.map(|wire| if is_locked { locked(wire) } else { wire });
            let first = ends(1)[0];
            let items: Vec<String> = wires.chain([resistor(9_999, first - 5, 0)]).collect();
            let mut desk = Desk::new(&items);
            let start = std::time::Instant::now();
            desk.drag(&[9_999], 0, 5);
            assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
            let expected = if is_locked { count as usize + 1 } else { 2 };
            assert_eq!(desk.wires().len(), expected);
        }
    }
}

#[test]
fn many_wires_at_one_point_are_quick_to_move() {
    // Each pair is in one line, and each line has a direction of its own.
    let count = 3_000;
    let items = (1..=count).flat_map(|n| {
        let y = n as i32;
        [wire(n, [0, 0, 200, y]), wire(count + n, [0, 0, -200, -y])]
    });
    let items: Vec<String> = items.chain([resistor(20_000, 5, 0)]).collect();
    let all: Vec<u32> = (1..=2 * count).collect();
    for (dragged, by) in [(&[20_000][..], [0, 10]), (&all, [0, 10]), (&[1], [3, 3])] {
        let mut desk = Desk::new(&items);
        let start = std::time::Instant::now();
        desk.drag(dragged, by[0], by[1]);
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    }
}

#[test]
fn entries_only_connect_to_the_bus_where_one_is() {
    let entry = format!(r#"(bus_entry (at 0 0) (size 2 2) (uuid "{}"))"#, id(1));
    let bus = line("bus", 2, [0, -10, 0, 10]);
    let mut desk = Desk::new(&[entry, bus, wire(3, [-10, 0, 0, 0]), wire(4, [2, 2, 20, 2])]);
    desk.drag(&[3], 0, 5);
    assert_eq!(desk.wires(), [[-10, 5, 0, 5], [2, 2, 20, 2]]);
    desk.drag(&[1], 0, 3);
    assert_eq!(desk.wires(), [[-10, 5, 0, 5], [2, 2, 2, 5], [2, 2, 20, 2]]);
}

#[test]
fn sheet_pins_are_linked_once() {
    let sheet = format!(
        r#"(sheet (at 0 0) (size 10 10) (uuid "{}") (property "Sheetname" "S" (at 0 0 0))
            (property "Sheetfile" "s.kicad_sch" (at 0 0 0))
            (pin "A" input (at 10 5 0) (uuid "{}")))"#,
        id(1),
        id(2)
    );
    let others = [("s.kicad_sch", common::sheet(&[]).replace("5c0f6ac6", "6c0f6ac6"))];
    let items = [sheet, locked(label(3, "A", 10, 5))];
    let mut desk = Desk::with(common::load(&items, &others));
    desk.drag(&[1], 5, 0);
    assert_eq!(desk.wires(), [[10, 5, 15, 5]]);
    assert_eq!(desk.lines(LineKind::Bus), [] as [[i32; 4]; 0]);
}

#[test]
fn sheet_pins_for_buses_get_a_bus_between_them() {
    let sheet = |number: u32, x: i32, name: &str| {
        format!(
            r#"(sheet (at {x} 0) (size 10 10) (uuid "{}") 
                (property "Sheetname" "S{number}" (at 0 0 0))
                (property "Sheetfile" "s.kicad_sch" (at 0 0 0))
                (pin "{name}" input (at 10 5 0) (uuid "{}")))"#,
            id(number.into()),
            id((number + 10).into())
        )
    };
    let others = [("s.kicad_sch", common::sheet(&[]).replace("5c0f6ac6", "6c0f6ac6"))];
    for (name, is_bus) in [("D[0..3]", true), ("D0", false)] {
        let mut desk = Desk::with(common::load(&[sheet(1, 0, name), sheet(2, 10, name)], &others));
        desk.drag(&[2], 5, 0);
        let (there, not_there) =
            if is_bus { (LineKind::Bus, LineKind::Wire) } else { (LineKind::Wire, LineKind::Bus) };
        assert_eq!(desk.lines(there), [[10, 5, 15, 5]]);
        assert_eq!(desk.lines(not_there), [] as [[i32; 4]; 0]);
    }

    // The pins of symbols are only for wires.
    let items = [sheet(1, 0, "D[0..3]"), resistor(3, 15, 5)];
    let mut desk = Desk::with(common::load(&items, &others));
    desk.drag(&[3], 5, 0);
    assert_eq!(desk.wires(), [[10, 5, 15, 5]]);
}

#[test]
fn what_connects_too_far_away_does_not_move() {
    // Files can say positions up to about 151,850 mm. The item itself could move there, but not
    // its pin, or its end.
    let items = [resistor(1, 151_840, 0), wire(2, [151_845, 0, 151_845, 9]), entry(3, 151_845, 20)];
    let mut desk = Desk::new(&items);
    let before = desk.items().to_vec();
    for (item, x) in [(1, 8), (3, 4)] {
        for keep_connected in [true, false] {
            assert_eq!(desk.try_edit(shift(&[item], x, 0, keep_connected)), Err(Rejection::TooFar));
            assert_eq!(desk.items(), before);
        }
        desk.edit(shift(&[item], 1, 0, true)).undo();
    }
}

#[test]
fn labels_of_a_wire_stay_when_a_bus_gets_shorter() {
    let mut desk = Desk::new(&[
        line("bus", 1, [0, 0, 20, 0]),
        line("bus", 2, [20, 0, 20, 10]),
        wire(3, [15, -5, 15, 5]),
        label(4, "A", 15, 0),
    ]);
    desk.drag(&[2], -10, 0);
    assert_eq!(desk.lines(LineKind::Bus), [[0, 0, 10, 0], [10, 0, 10, 10]]);
    assert!(matches!(desk.item(4), Item::Label(label) if label.position == at(15, 0)));
}

/// Two buses that cross at (0, 0).
fn crossing_buses() -> [String; 2] {
    [line("bus", 1, [-20, 0, 20, 0]), line("bus", 2, [0, -20, 0, 20])]
}

#[test]
fn a_dot_stays_with_the_buses_that_it_joins() {
    let others = [dot(3, 0, 0), wire(4, [0, 0, 9, 9])];
    let items = [&crossing_buses()[..], &others].concat();
    let mut desk = Desk::new(&items);
    desk.drag(&[4], 0, 30);
    assert!(matches!(desk.item(3), Item::Junction(dot) if dot.position == at(0, 0)));
    assert_eq!(desk.wires(), [[0, 30, 9, 39]]);

    // All of the parts that a dot makes of them.
    let mut desk = Desk::new(&items);
    desk.drag(&[1, 2], 1, 2);
    assert!(matches!(desk.item(3), Item::Junction(dot) if dot.position == at(1, 2)));
}

#[test]
fn a_dot_that_joins_wires_and_buses_is_for_both() {
    let wires = [wire(4, [-9, -9, 9, 9]), wire(5, [-9, 9, 9, -9])];
    let mut desk = Desk::new(&[&crossing_buses()[..], &[dot(3, 0, 0)], &wires].concat());
    desk.drag(&[4, 5], 30, 30);
    assert_eq!(desk.dots(), [[0, 0], [30, 30]]);
    assert_eq!(desk.wires().len(), 4);

    // If the buses move, the wires keep one.
    let mut desk = Desk::new(&[&crossing_buses()[..], &[dot(3, 0, 0)], &wires].concat());
    desk.drag(&[1, 2], 30, 30);
    assert_eq!(desk.dots(), [[0, 0], [30, 30]]);
    assert_eq!(desk.lines(LineKind::Bus).len(), 4);

    // It holds a wire that gets shorter past it.
    let wires_there = [wire(4, [-20, 0, 20, 0]), wire(5, [0, -10, 0, 10]), resistor(6, -25, 0)];
    let mut desk = Desk::new(&[&crossing_buses()[..], &[dot(3, 0, 0)], &wires_there].concat());
    desk.drag(&[6], 35, 10);
    assert_eq!(desk.dots(), [[0, 0], [15, 0]]);
    assert_eq!(desk.lines(LineKind::Wire).len(), 5);

    // Buses in one line are not joined by it, however many there are.
    let buses = [line("bus", 1, [-20, 0, 20, 0]), locked(line("bus", 2, [-10, 0, 10, 0]))];
    let mut desk = Desk::new(&[&buses[..], &[dot(3, 0, 0)], &wires].concat());
    desk.drag(&[4, 5], 30, 30);
    assert_eq!(desk.dots(), [[30, 30]]);
}

/// KiCad's netlist joins wires or buses that cross without a dot if anything else is there. This
/// was checked with `kicad-cli sch export netlist`.
#[test]
fn a_drag_leaves_the_netlist_as_it_was() {
    let flag = r#"(netclass_flag "" (length 2) (shape round) (at 0 0 0)"#;
    let others = [
        entry(9, 0, 0),
        marker(9, 0, 0),
        // The pin connects to nothing, but the wires are joined.
        blank(9, 0, 0),
        format!(r#"{flag} (uuid "{}"))"#, id(9)),
        label(9, "X[0..1]", 0, 0),
        // Its text looks like a bus, whatever it stands for.
        label(9, "${NET}", 0, 0),
        dot(9, 0, 0),
    ];
    for kind in ["wire", "bus"] {
        let end_of_other = line(if kind == "wire" { "bus" } else { "wire" }, 9, [0, 0, 9, 9]);
        let mut others = others.to_vec();
        others.push(end_of_other);
        for other in std::iter::once(None).chain(others.iter().map(Some)) {
            let mut items = vec![line(kind, 1, [-40, 0, 40, 0]), line(kind, 2, [0, -40, 0, 40])];
            if kind == "wire" {
                items.extend([resistor(3, -45, 0), resistor(4, 5, -40)]);
            } else {
                items.extend([label(3, "D[0..1]", -40, 0), label(4, "E[0..1]", 0, -40)]);
                items.extend([resistor(5, -65, -50), label(6, "D0", -60, -50)]);
                items.extend([resistor(7, -65, -30), label(8, "E0", -60, -30)]);
            }
            items.extend(other.cloned());
            // What joins them can be moved off as well, and they stay joined.
            for dragged in [1, 9].into_iter().take(1 + usize::from(other.is_some())) {
                let mut desk = Desk::new(&items);
                let before = nets(desk.document.project());
                desk.drag(&[dragged], 3, 5);
                let after = nets(desk.document.project());
                let changed = [torn(&before, &after), torn(&after, &before)].concat();
                assert!(changed.is_empty(), "{kind}, {other:?}, {dragged}: {changed:?}");
                // Now it can be seen.
                let has_dot = [[0, 0], [3, 5]].iter().any(|dot| desk.dots().contains(dot));
                assert_eq!(has_dot, other.is_some(), "{kind}, {other:?}, {dragged}");
            }
        }
    }
}

#[test]
fn what_is_joined_without_a_dot_stays_joined() {
    // Files can have places without the dot that belongs there. Here, 1 becomes longer, so that it
    // no longer ends on 2.
    let mut desk =
        Desk::new(&[wire(1, [0, 0, 0, -10]), wire(2, [-9, -9, 9, 9]), wire(3, [-20, 0, 20, 0])]);
    desk.drag(&[1, 2], 5, -20);
    assert_eq!(desk.dots(), [[5, -20], [5, 0]]);

    // The same happens with a dot that is locked.
    let mut desk = Desk::new(&[
        wire(1, [0, 0, 0, -10]),
        wire(2, [-9, -9, 9, 9]),
        wire(3, [-20, 0, 20, 0]),
        locked(dot(4, 0, 0)),
    ]);
    desk.drag(&[1, 2], 5, -20);
    assert!(desk.dots().contains(&[5, -20]));
}

#[test]
fn wires_that_become_one_stay_joined_to_others() {
    // What 1 covers of 2 ends on 3, far from what moves.
    let mut desk = Desk::new(&[
        wire(1, [0, 0, 20, 0]),
        wire(2, [5, 0, 20, 0]),
        wire(3, [5, -5, 5, 5]),
        resistor(4, 40, 0),
    ]);
    desk.drag(&[4], -15, 0);
    assert_eq!(desk.dots(), [[5, 0]]);
}

#[test]
fn a_label_that_joins_wires_stays_where_they_cross() {
    let mut desk = Desk::new(&[
        resistor(1, 0, 0),
        wire(2, [5, 0, 20, 0]),
        wire(3, [10, -5, 10, 5]),
        label(4, "A", 10, 0),
    ]);
    desk.drag(&[1], 8, 0);
    assert!(matches!(desk.item(4), Item::Label(label) if label.position == at(10, 0)));
    assert_eq!(desk.dots(), [[10, 0], [13, 0]]);
}

#[test]
fn only_what_is_for_buses_joins_them() {
    let buses = crossing_buses();
    let with = |other: String| {
        let mut desk = Desk::new(&[&buses[..], &[other]].concat());
        // This is only there so that something near the place changes.
        desk.edit(new_dot(9, 0, 0)).delete(&[9]);
        desk.dots().len()
    };
    let entry = || format!(r#"(bus_entry (at 0 0) (size 2 2) (uuid "{}"))"#, id(3));
    assert_eq!(with(resistor(3, 5, 0)), 0);
    assert_eq!(with(label(3, "A", 0, 0)), 0);
    assert_eq!(with(entry()), 0);
    assert_eq!(with(label(3, "A[0..7]", 0, 0)), 1);

    // Or once a label is for them.
    let mut desk = Desk::new(&[&buses[..], &[label(3, "A", 0, 0)]].concat());
    desk.edit(set_text(3, "A[0..7]"));
    assert_eq!(desk.dots(), [[0, 0]]);
    desk.undo();
    assert!(desk.dots().is_empty());

    // Somebody can still join them where there is an entry.
    let mut desk = Desk::new(&[&buses[..], &[entry()]].concat());
    desk.edit(new_dot(9, 0, 0));
    assert_eq!(desk.dots(), [[0, 0]]);
    assert_eq!(desk.lines(LineKind::Bus).len(), 4);
}

#[test]
fn many_pins_can_be_put_on_many_wires() {
    // All wires cover each other, and are split at each pin once they are one.
    const WIRES: u32 = 330;
    const SYMBOLS: u32 = 320;
    // Upright, so that only one pin of each gets there.
    let upright = |symbol: String| symbol.replacen(" 0) (unit", " 90) (unit", 1);
    let symbols = (0..SYMBOLS).map(|n| upright(resistor(1 + n, 12 * n as i32, 55)));
    let wires = |width: fn(u32) -> u32| {
        (0..WIRES).map(move |n| {
            let stroke = format!("(stroke (width 0.{:03}) (type default)) (uuid", width(n));
            wire(1_000 + n, [-100, 0, 4_000 + n as i32, 0]).replace("(uuid", &stroke)
        })
    };
    let onto = shift(&(1..=SYMBOLS).collect::<Vec<_>>(), 0, -50, false);
    let mut desk = Desk::new(&symbols.clone().chain(wires(|_| 100)).collect::<Vec<_>>());
    desk.edit(onto.clone());
    assert_eq!(desk.wires().len(), SYMBOLS as usize + 1);

    // If they all look different, none of them become one.
    let mut desk = Desk::new(&symbols.chain(wires(|n| 100 + n)).collect::<Vec<_>>());
    let before = desk.saved();
    assert_eq!(desk.try_edit(onto), Err(Rejection::TooLarge));
    assert_same(&desk.saved(), &before);
}

#[test]
fn the_ids_of_wires_do_not_matter_for_what_is_joined() {
    // Two wires end against each other on one that crosses them, and a third covers them. As in
    // KiCad, all of these become one, which only crosses the other.
    let orders = [[1, 2, 3], [1, 3, 2], [2, 1, 3], [2, 3, 1], [3, 1, 2], [3, 2, 1]];
    for [first, second, third] in orders {
        let mut desk = Desk::new(&[wire(4, [-10, 0, 10, 0]), wire(first, [0, -10, 0, 0])]);
        let lines = [(second, [0, 0, 0, 20]), (third, [0, -10, 0, 10])];
        let items = lines.map(|(number, ends)| new_line(LineKind::Wire, number, ends));
        desk.edit(Edit::Add { items: items.to_vec() });
        assert_eq!(desk.wires(), [[-10, 0, 10, 0], [0, -10, 0, 20]], "{first} {second} {third}");
        assert!(desk.dots().is_empty());
    }
}

/// Drags 1, and checks that this neither joins nor separates pins.
fn drag_alone(items: &[String], x: i32, y: i32) -> Vec<[i32; 4]> {
    let mut desk = Desk::new(items);
    let before = nets(desk.document.project());
    desk.drag(&[1], x, y);
    let after = nets(desk.document.project());
    let changed = [torn(&before, &after), torn(&after, &before)].concat();
    assert!(changed.is_empty(), "{items:?}: {changed:?}");
    desk.wires()
}

#[test]
fn stretched_wires_keep_off_what_they_are_not_connected_to() {
    // The end at the top is a pin, so the wire has to bend. Usually, it goes on straight.
    let items = [resistor(1, 0, 0), resistor(2, 10, -20), wire(3, [5, 0, 5, -20])];
    assert_eq!(drag_alone(&items, -30, 10), [[-25, 10, 5, 10], [5, -20, 5, 10]]);
    // Something can be in the way: a pin, a label, the end of a wire, or a wire at the corner.
    let others = [
        vec![resistor(4, 10, 5)],
        vec![label(4, "A", 5, 5), resistor(5, 60, 0), label(6, "A", 65, 0)],
        vec![wire(4, [5, 5, 25, 5]), resistor(5, 30, 5)],
        vec![wire(4, [0, 5, 10, 15]), resistor(5, 15, 15)],
    ];
    for others in others {
        let wires = drag_alone(&[items.to_vec(), others].concat(), -30, 10);
        for part in [[-25, -20, 5, -20], [-25, -20, -25, 10]] {
            assert!(wires.contains(&part), "{wires:?}");
        }
    }
    // So can the other pin of what is dragged.
    let items = [resistor(1, 0, 0), resistor(2, 0, -20), wire(3, [5, 0, 5, -20])];
    assert_eq!(drag_alone(&items, 10, 10), [[5, -20, 15, -20], [15, -20, 15, 10]]);
}

#[test]
fn a_corner_does_not_move_into_something() {
    let mut items = vec![
        resistor(1, 0, 0),
        wire(2, [5, 0, 5, -20]),
        wire(3, [5, -20, 40, -20]),
        resistor(4, 45, -20),
    ];
    assert_eq!(drag_alone(&items, 8, 0), [[13, -20, 13, 0], [13, -20, 40, -20]]);
    items.push(resistor(5, 18, -10));
    assert_eq!(drag_alone(&items, 8, 0), [[5, -20, 5, 0], [5, -20, 40, -20], [5, 0, 13, 0]]);
}

#[test]
fn symbols_are_put_into_wires() {
    // Two pins are on the wire, and a label is between them.
    let items = [wire(1, [0, 0, 30, 0]), label(2, "A", 0, 0), label(3, "B", 30, 0)];
    let mut desk = Desk::new(&[&items[..], &[resistor(4, 15, 20)]].concat());
    let before = desk.saved();
    for keep_connected in [false, true] {
        desk.edit(shift(&[4], 0, -20, keep_connected));
        assert_eq!(desk.wires(), [[0, 0, 10, 0], [20, 0, 30, 0]]);
        assert!(desk.dots().is_empty());
        desk.undo();
        assert_same(&desk.saved(), &before);
        desk.redo();
        assert_eq!(desk.wires(), [[0, 0, 10, 0], [20, 0, 30, 0]]);
        desk.undo();
    }

    // At one end, and just as long as the symbol.
    desk.edit(shift(&[4], -10, -20, false));
    assert_eq!(desk.wires(), [[10, 0, 30, 0]]);
    let mut desk = Desk::new(&[wire(1, [10, 0, 0, 0]), resistor(4, 5, 20)]);
    desk.edit(shift(&[4], 0, -20, false));
    assert!(desk.wires().is_empty());

    // Several at once, on wires that go in either direction, and one that is only half on it.
    let items = [wire(1, [60, 0, 0, 0]), resistor(4, 15, 20), resistor(5, 35, 20)];
    let mut desk = Desk::new(&[&items[..], &[resistor(6, 60, 20)]].concat());
    desk.edit(shift(&[6, 5, 4], 0, -20, false));
    assert_eq!(desk.wires(), [[0, 0, 10, 0], [20, 0, 30, 0], [40, 0, 55, 0], [55, 0, 60, 0]]);
    assert_eq!(desk.dots(), [[55, 0]]);
}

#[test]
fn wires_stay_under_what_they_are_moved_with() {
    // Somebody connected the pins of this one.
    let shorted = [wire(1, [0, 0, 10, 0]), resistor(2, 5, 0)];
    let mut desk = Desk::new(&shorted);
    desk.edit(shift(&[1, 2], 0, 10, false));
    assert_eq!(desk.wires(), [[0, 10, 10, 10]]);
    // Those that are drawn over a symbol stay as well.
    let mut desk = Desk::new(&[resistor(2, 5, 0)]);
    desk.add_wire(1, [0, 0, 10, 0]);
    assert_eq!(desk.wires(), [[0, 0, 10, 0]]);

    // Locked ones cannot change.
    let mut desk = Desk::new(&[locked(wire(1, [0, 0, 30, 0])), resistor(2, 15, 20)]);
    desk.edit(shift(&[2], 0, -20, false));
    assert_eq!(desk.wires(), [[0, 0, 30, 0]]);
}
