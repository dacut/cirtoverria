//! Placing symbols and labels, turning things, and giving symbols references.

mod common;

use {
    common::{
        Desk, FILE, assert_same, at, delete, id, label, load, resistor, saved, sheet, shift, wire,
    },
    cva_kicad_common::{HorizontalAlign, Point, SchCoord, Uuid},
    cva_kicad_edit::{Command, Edit, NewItem, Rejection, Turn},
    cva_kicad_project::{LoadOptions, MemoryFiles, Project},
    cva_kicad_schematic::{InstancePath, Item, Label, LabelKind, Mirror, PlacedSymbol, Schematic},
    cva_kicad_symbol::{Symbol, SymbolLib},
    std::sync::Arc,
};

const LIBRARY: &str = r#"(kicad_symbol_lib (version 20251024) (generator "test")
    (symbol "R" (property "Reference" "R" (at 1 2 0)) (property "Value" "R" (at 0 -3 90))
        (property "Footprint" "Lib:0603" (at 0 0 0) (hide yes)) (property "Tolerance" "1%")
        (symbol "R_1_1"
            (pin passive line (at -5 0 0) (length 1) (name "") (number "1"))
            (pin passive line (at 5 0 180) (length 1) (name "") (number "2"))))
    (symbol "Gates" (property "Reference" "U12") (property "Value" "Gates")
        (symbol "Gates_1_1" (pin passive line (at -5 0 0) (length 1) (name "") (number "1")))
        (symbol "Gates_2_1" (pin passive line (at -5 0 0) (length 1) (name "") (number "2"))))
    (symbol "Child" (extends "R") (property "Value" "Child")))"#;

/// A definition as somebody who places symbols has it.
fn definition(library: &str, name: &str) -> Arc<Symbol> {
    let lib = SymbolLib::parse(LIBRARY).unwrap();
    let flat = lib.flatten(lib.symbol(name).unwrap()).unwrap();
    let name = if library.is_empty() { name.to_owned() } else { format!("{library}:{name}") };
    Arc::new(Symbol { name, ..flat })
}

fn symbol(number: u32, definition: &Arc<Symbol>, x: i32, y: i32) -> NewItem {
    NewItem::Symbol {
        id: id(number.into()),
        definition: definition.clone(),
        unit: 1,
        position: at(x, y),
        rotation: 0,
        mirror: Mirror::None,
    }
}

fn add(item: NewItem) -> Edit {
    Edit::Add { items: vec![item] }
}

fn new_label(number: u32, kind: LabelKind, text: &str, x: i32, y: i32, rotation: i32) -> NewItem {
    let (id, text) = (id(number.into()), text.to_owned());
    NewItem::Label { id, kind, text, position: at(x, y), rotation }
}

fn turn(items: &[u32], turn: Turn) -> Edit {
    Edit::Turn { items: items.iter().map(|&n| id(n.into())).collect(), turn }
}

fn placed(desk: &Desk, number: u32) -> &PlacedSymbol {
    let Item::Symbol(symbol) = desk.item(number) else { panic!("{number} is no symbol") };
    symbol
}

fn placed_label(desk: &Desk, number: u32) -> &Label {
    let Item::Label(label) = desk.item(number) else { panic!("{number} is no label") };
    label
}

/// The names of the definitions in the schematic, sorted.
fn definitions(desk: &Desk) -> Vec<&str> {
    let symbols = &desk.document.project().schematics[FILE].lib_symbols;
    let mut names: Vec<&str> = symbols.iter().map(|symbol| symbol.name.as_str()).collect();
    names.sort_unstable();
    names
}

/// The file is the same after it is read again, and so KiCad sees what we do.
#[track_caller]
fn check_file(desk: &Desk) {
    let text = &desk.saved().into_iter().find(|(name, _)| name == FILE).unwrap().1;
    let read = Schematic::parse(text).unwrap();
    let mut own = desk.document.project().schematics[FILE].clone();
    own.sort_like_kicad();
    assert_eq!(read.lib_symbols, own.lib_symbols);
    assert_eq!(read.to_kicad_string().unwrap(), *text);
}

#[test]
fn symbols_come_with_their_definitions() {
    let mut desk = Desk::new(&[]);
    let before = desk.saved();
    let r = definition("Lib", "R");
    let item = NewItem::Symbol {
        id: id(1),
        definition: r.clone(),
        unit: 1,
        position: at(10, 20),
        rotation: 90,
        mirror: Mirror::None,
    };
    desk.edit(add(item));
    assert_eq!(definitions(&desk), ["Lib:R", "N", "R"]);
    let new = placed(&desk, 1);
    assert_eq!((new.lib_id.as_str(), new.lib_name.as_deref()), ("Lib:R", None));
    assert_eq!((new.position, new.rotation, new.unit), (at(10, 20), 90, 1));
    let fields = new.properties.iter().map(|field| (field.name.as_str(), field.value.as_str()));
    assert_eq!(
        fields.collect::<Vec<_>>(),
        [
            ("Reference", "R?"),
            ("Value", "R"),
            ("Footprint", "Lib:0603"),
            ("Datasheet", ""),
            ("Description", ""),
            ("Tolerance", "1%"),
        ]
    );
    // In libraries, *y* points up. Turned to the left, right becomes up, and up becomes left.
    assert_eq!(new.properties[0].position, at(8, 19));
    assert_eq!((new.properties[1].position, new.properties[1].angle.degrees()), (at(13, 20), 90.0));
    assert!(new.properties[2].hidden && !new.properties[1].hidden);
    assert_eq!(new.instances[0].paths[0].reference, "R?");
    check_file(&desk);

    // The next one has the same definition.
    desk.edit(add(symbol(2, &r, 50, 20)));
    assert_eq!(definitions(&desk), ["Lib:R", "N", "R"]);
    let with_both = desk.saved();
    // It is there as long as somebody uses it, as in KiCad.
    desk.delete(&[1]);
    assert_eq!(definitions(&desk), ["Lib:R", "N", "R"]);
    desk.delete(&[2]);
    assert_eq!(definitions(&desk), ["N", "R"]);
    assert_same(&desk.saved(), &before);
    desk.undo().undo();
    assert_same(&desk.saved(), &with_both);
    desk.undo().undo();
    assert_same(&desk.saved(), &before);
    desk.redo().redo();
    assert_same(&desk.saved(), &with_both);
}

#[test]
fn definitions_with_the_same_name_stay_apart() {
    // The schematic has another "R" already, which has no library, and later one with it.
    let mut desk = Desk::new(&[resistor(1, 0, 0)]);
    desk.edit(add(symbol(2, &definition("", "R"), 50, 0)));
    assert_eq!(definitions(&desk), ["N", "R", "R_1"]);
    assert_eq!(placed(&desk, 2).lib_name.as_deref(), Some("R_1"));
    assert_eq!(placed(&desk, 2).lib_id, "R");
    let changed = |value: &str| {
        let mut changed = Symbol::clone(&definition("Lib", "R"));
        changed.properties[1].value = value.to_owned();
        Arc::new(changed)
    };
    desk.edit(add(symbol(3, &changed("a"), 50, 10)));
    desk.edit(add(symbol(4, &changed("b"), 50, 20)));
    desk.edit(add(symbol(5, &changed("a"), 50, 30)));
    desk.edit(add(symbol(6, &changed("b"), 50, 40)));
    assert_eq!(definitions(&desk), ["Lib:R", "N", "R", "R_1", "R_2"]);
    let names = [3, 4, 5, 6].map(|number| placed(&desk, number).lib_name.as_deref());
    assert_eq!(names, [None, Some("R_2"), None, Some("R_2")]);
    check_file(&desk);

    // What is gone keeps its name, as it can come back.
    desk.delete(&[3, 5]);
    assert_eq!(definitions(&desk), ["N", "R", "R_1", "R_2"]);
    desk.edit_by(2, add(symbol(7, &changed("c"), 50, 50))).unwrap();
    assert_eq!(placed(&desk, 7).lib_name.as_deref(), Some("R_3"));
    desk.undo();
    assert_eq!(definitions(&desk), ["Lib:R", "N", "R", "R_1", "R_2", "R_3"]);
    assert_eq!(placed(&desk, 3).lib_name, None);
}

#[test]
fn symbols_are_new_in_all_uses_of_a_sheet() {
    let child = |number: u32, y: i32| {
        let id = id(number.into());
        format!(
            r#"(sheet (at 100 {y}) (size 10 5) (uuid "{id}")
                (property "Sheetname" "S{number}") (property "Sheetfile" "child.kicad_sch"))"#
        )
    };
    let others = [("child.kicad_sch", sheet(&[]).replace("5c0f6ac6", "5c0f6ac7"))];
    let mut desk = Desk::with(load(&[child(1, 0), child(2, 50)], &others));
    let paths: Vec<_> = desk.document.project().hierarchy.iter().map(|s| s.path.clone()).collect();
    assert_eq!(paths.len(), 3);
    let units = [(11, 1), (12, 2), (13, 1)].map(|(number, unit)| {
        let definition = definition("Lib", "Gates");
        let position = at(20 * number, 0);
        let (id, rotation, mirror) = (id(number as u128), 0, Mirror::None);
        NewItem::Symbol { id, definition, unit, position, rotation, mirror }
    });
    desk.sheet = InstancePath(paths[1].0.clone());
    desk.edit(Edit::Add { items: units.to_vec() });
    desk.sheet = InstancePath(paths[0].0.clone());
    desk.edit(add(symbol(14, &definition("Lib", "R"), 0, 0)));
    let references = |desk: &Desk| -> Vec<String> {
        let schematics = &desk.document.project().schematics;
        let items = schematics["child.kicad_sch"].items.iter().chain(&schematics[FILE].items);
        let symbols = items.filter_map(|item| match item {
            Item::Symbol(symbol) => Some(symbol),
            _ => None,
        });
        let all = symbols.map(|symbol| {
            let mut paths = symbol.instances[0].paths.iter().collect::<Vec<_>>();
            paths.sort_by(|a, b| a.path.cmp(&b.path));
            let shown = paths.iter().map(|path| path.reference.as_str()).collect::<Vec<_>>();
            shown.join(" ")
        });
        all.collect()
    };
    assert_eq!(references(&desk), ["U? U?", "U? U?", "U? U?", "R?"]);

    // One sheet first, then the rest. Units that go together get the same.
    let with_all = desk.saved();
    let annotate = |sheet: Option<usize>, reset| {
        let sheet = sheet.map(|sheet| InstancePath(paths[sheet].0.clone()));
        Command::Annotate { sheet, reset }
    };
    let applied = desk.give(1, annotate(Some(1), false)).unwrap();
    assert_eq!(applied.files, ["child.kicad_sch"]);
    assert_eq!(references(&desk), ["U1 U?", "U1 U?", "U2 U?", "R?"]);
    let revision = desk.document.revision();
    let applied = desk.give(1, annotate(None, false)).unwrap();
    assert_eq!(applied.files, ["child.kicad_sch", FILE]);
    assert_eq!(applied.revision, revision + 1);
    // In the other sheet, the second unit goes to one that still lacks it.
    assert_eq!(references(&desk), ["U1 U3", "U1 U2", "U2 U4", "R1"]);
    let annotated = desk.saved();
    assert_eq!(placed(&desk, 14).properties[0].value, "R1");
    // There is nothing left to do.
    let applied = desk.give(1, annotate(None, false)).unwrap();
    assert_eq!((applied.files.len(), applied.revision), (0, revision + 1));

    // This is one step, although it changed two files.
    desk.undo();
    assert_eq!(references(&desk), ["U1 U?", "U1 U?", "U2 U?", "R?"]);
    desk.undo();
    assert_same(&desk.saved(), &with_all);
    desk.redo().redo();
    assert_same(&desk.saved(), &annotated);

    // If somebody has changed one of them, all stays as it is.
    let change = |value: &str| Edit::SetField {
        item: id(14),
        name: "Reference".to_owned(),
        value: Some(value.to_owned()),
    };
    desk.edit_by(2, change("R7")).unwrap();
    let changed = desk.saved();
    let revision = desk.document.revision();
    assert_eq!(desk.give(1, Command::Undo), Err(Rejection::ChangedSince(id(14))));
    assert_same(&desk.saved(), &changed);
    assert_eq!(desk.document.revision(), revision);
    desk.give(2, Command::Undo).unwrap();
    assert_same(&desk.saved(), &annotated);

    // All again, whatever they were.
    desk.edit(change("R7"));
    desk.give(1, annotate(None, false)).unwrap();
    assert_eq!(references(&desk)[3], "R7");
    desk.give(1, annotate(None, true)).unwrap();
    assert_eq!(references(&desk)[3], "R1");
    let nowhere = Command::Annotate { sheet: Some(InstancePath(vec![id(99)])), reset: false };
    assert_eq!(desk.give(1, nowhere), Err(Rejection::NoSuchSheet));
}

#[test]
fn new_symbols_connect_and_go_into_wires() {
    let mut desk = Desk::new(&[wire(1, [0, 0, 40, 0]), wire(2, [15, 10, 15, 20])]);
    let before = desk.saved();
    desk.edit(add(symbol(3, &definition("Lib", "R"), 20, 0)));
    assert_eq!(desk.wires(), [[0, 0, 15, 0], [15, 10, 15, 20], [25, 0, 40, 0]]);
    desk.undo();
    assert_same(&desk.saved(), &before);
    desk.redo();
    // Turned around its own position, its pins are at the top and bottom.
    desk.edit(turn(&[3], Turn::Left)).edit(shift(&[3], -5, 10, false));
    assert_eq!(desk.wires(), [[0, 0, 15, 0], [15, 10, 15, 15], [15, 15, 15, 20], [25, 0, 40, 0]]);
    assert_eq!(desk.dots(), [[15, 15]]);
}

#[test]
fn labels_are_like_those_of_kicad() {
    let mut desk = Desk::new(&[wire(1, [0, 0, 10, 0])]);
    let before = desk.saved();
    desk.edit(add(new_label(2, LabelKind::Local, "A/B{slash}C", 0, 0, 0)));
    desk.edit(add(new_label(3, LabelKind::Global, "VBUS", 10, 0, 180)));
    desk.edit(add(new_label(4, LabelKind::Hierarchical, "~{RESET}", 5, 0, 90)));
    let label = placed_label(&desk, 2);
    assert_eq!((label.text.as_str(), label.angle.degrees()), ("A{slash}B{slash}C", 0.0));
    assert_eq!(label.effects.justify.horizontal, HorizontalAlign::Left);
    let global = placed_label(&desk, 3);
    assert_eq!(global.effects.justify.horizontal, HorizontalAlign::Right);
    assert_eq!(global.properties[0].value, "${INTERSHEET_REFS}");
    assert!(global.properties[0].hidden);
    assert_eq!(placed_label(&desk, 4).angle.degrees(), 90.0);
    check_file(&desk);
    desk.undo().undo().undo();
    assert_same(&desk.saved(), &before);
}

#[test]
fn what_cannot_be_placed_is_rejected() {
    let mut desk = Desk::new(&[resistor(1, 0, 0)]);
    let before = desk.saved();
    let r = definition("Lib", "R");
    let child = {
        let lib = SymbolLib::parse(LIBRARY).unwrap();
        Arc::new(lib.symbol("Child").unwrap().clone())
    };
    let with = |change: fn(&mut i32, &mut u32, &mut Arc<Symbol>)| {
        let (mut rotation, mut unit, mut definition) = (0, 1, r.clone());
        change(&mut rotation, &mut unit, &mut definition);
        let (id, position, mirror) = (id(9), at(0, 0), Mirror::None);
        NewItem::Symbol { id, definition, unit, position, rotation, mirror }
    };
    let far = NewItem::NoConnect {
        id: id(8),
        position: Point::new(SchCoord(2_000_000_000), SchCoord(0)),
    };
    let not_allowed = [
        with(|rotation, _, _| *rotation = 45),
        with(|_, unit, _| *unit = 0),
        with(|_, unit, _| *unit = 2),
        with(|_, _, definition| Arc::make_mut(definition).name = "Lib:".to_owned()),
        with(|_, _, definition| Arc::make_mut(definition).name = "Lib:a\0".to_owned()),
        symbol(9, &child, 0, 0),
        new_label(9, LabelKind::Local, " ", 0, 0, 0),
        new_label(9, LabelKind::Local, "a\nb", 0, 0, 0),
        new_label(9, LabelKind::Local, "a", 0, 0, 30),
        new_label(9, LabelKind::Directive, "a", 0, 0, 0),
    ];
    for item in not_allowed {
        let outcome = desk.try_edit(add(item.clone()));
        assert!(matches!(outcome, Err(Rejection::NotAllowed(_))), "{item:?}: {outcome:?}");
    }
    // One that is fine does not help the others.
    let both = Edit::Add { items: vec![symbol(9, &r, 0, 0), far] };
    assert_eq!(desk.try_edit(both), Err(Rejection::TooFar));
    assert_eq!(desk.try_edit(add(symbol(1, &r, 0, 0))), Err(Rejection::IdTaken(id(1))));
    assert_eq!(desk.try_edit(turn(&[7], Turn::Left)), Err(Rejection::NoSuchItem(id(7))));
    assert_same(&desk.saved(), &before);
    assert_eq!(desk.document.revision(), 0);
}

/// All that can be turned, away from each other.
fn all_kinds() -> Vec<String> {
    let id = |number: u32| id(number.into());
    let labels = [("label", 0), ("global_label", 90), ("hierarchical_label", 180)];
    let labels = labels.into_iter().enumerate().map(|(index, (kind, angle))| {
        let shape = if kind == "label" { "" } else { "(shape input)" };
        let align = if angle < 180 { "left" } else { "right" };
        format!(
            r#"({kind} "L{index}" {shape} (at 100 {} {angle})
                (effects (font (size 1.27 1.27)) (justify {align})) (uuid "{}"))"#,
            index * 20,
            id(20 + index as u32)
        )
    });
    let mut items = vec![
        resistor(1, 0, 0),
        wire(2, [20, 0, 30, 10]),
        format!(r#"(bus_entry (at 40 0) (size 2 -2) (uuid "{}"))"#, id(3)),
        format!(
            r#"(text "T" (at 50 0 90) (effects (font (size 1 1)) (justify left)) (uuid "{}"))"#,
            id(4)
        ),
        format!(r#"(rectangle (start 60 0) (end 70 5) (uuid "{}"))"#, id(5)),
        format!(r#"(circle (center 80 0) (radius 5) (uuid "{}"))"#, id(6)),
        format!(r#"(arc (start 0 50) (mid 5 45) (end 10 50) (uuid "{}"))"#, id(7)),
        format!(
            r#"(netclass_flag "" (length 2) (shape round) (at 30 50 0) (uuid "{}")
                (property "Netclass" "A" (at 32 50 0)))"#,
            id(8)
        ),
        format!(r#"(no_connect (at 40 50) (uuid "{}"))"#, id(9)),
    ];
    items.extend(labels);
    items
}

const ALL_KINDS: [u32; 12] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 20, 21, 22];

#[test]
fn turns_go_together() {
    use Turn::{Left, Right, Sideways, UpsideDown};
    let all = |desk: &mut Desk, turns: &[Turn]| {
        for &way in turns {
            desk.edit(turn(&ALL_KINDS, way));
        }
        desk.saved()
    };
    let start = || Desk::new(&all_kinds());
    let before = start().saved();
    // The first of these normalizes nothing, so each has to lead back exactly.
    for turns in [
        &[Left, Right][..],
        &[Right, Left],
        &[Sideways, Sideways],
        &[UpsideDown, UpsideDown],
        &[Left; 4],
        &[Right; 4],
        &[Sideways, Left, Left, UpsideDown],
    ] {
        assert_same(&all(&mut start(), turns), &before);
    }
    for (one, other) in [
        (&[Left, Left][..], &[Sideways, UpsideDown][..]),
        (&[Left, Sideways], &[UpsideDown, Left]),
        (&[Right, Sideways], &[Left, UpsideDown]),
    ] {
        assert_same(&all(&mut start(), one), &all(&mut start(), other));
    }
    // Undo leads back from each.
    let mut desk = start();
    let mut states = vec![desk.saved()];
    for way in [Left, Sideways, Right, Right, UpsideDown, Left] {
        desk.edit(turn(&ALL_KINDS, way));
        states.push(desk.saved());
    }
    for state in states.iter().rev().skip(1) {
        desk.undo();
        assert_same(&desk.saved(), state);
    }
    for state in &states[1..] {
        desk.redo();
        assert_same(&desk.saved(), state);
    }
}

#[test]
fn turning_goes_around_the_middle_or_the_position() {
    let mut desk =
        Desk::new(&[resistor(1, 10, 10), label(2, "A", 30, 10), wire(3, [50, 0, 60, 0])]);
    desk.edit(turn(&[1], Turn::Left)).edit(turn(&[2], Turn::Left)).edit(turn(&[3], Turn::Left));
    assert_eq!((placed(&desk, 1).position, placed(&desk, 1).rotation), (at(10, 10), 90));
    let label = placed_label(&desk, 2);
    assert_eq!((label.position, label.angle.degrees()), (at(30, 10), 90.0));
    let Item::Line(line) = desk.item(3) else { panic!() };
    // On the grid, not at exactly 55 mm.
    assert_eq!(line.start.x, line.end.x);
    assert_eq!(line.start.x.0, 43 * 12_700);

    // Symbols are written as KiCad does it: with X and 180 degrees, this would be the same.
    let ways = |turns: &[Turn]| {
        let mut desk = Desk::new(&[resistor(1, 0, 0)]);
        for &way in turns {
            desk.edit(turn(&[1], way));
        }
        (placed(&desk, 1).rotation, placed(&desk, 1).mirror)
    };
    assert_eq!(ways(&[Turn::Sideways]), (0, Mirror::Y));
    assert_eq!(ways(&[Turn::UpsideDown]), (0, Mirror::X));
    assert_eq!(ways(&[Turn::Left, Turn::Left]), (180, Mirror::None));

    // If somebody has moved it since, turning it back would put it elsewhere.
    let mut desk = Desk::new(&[resistor(1, 10, 10)]);
    desk.edit(turn(&[1], Turn::Left));
    desk.edit_by(2, turn(&[1], Turn::Left)).unwrap();
    assert_eq!(desk.give(1, Command::Undo), Err(Rejection::ChangedSince(id(1))));
}

#[test]
fn some_things_cannot_be_turned() {
    let sheet = format!(
        r#"(sheet (at 100 0) (size 10 5) (uuid "{}") (property "Sheetname" "S")
            (property "Sheetfile" "child.kicad_sch"))"#,
        id(1)
    );
    let text_box =
        format!(r#"(text_box "T" (at 0 0 0) (size 10 5) (margins 1 1 1 1) (uuid "{}"))"#, id(2));
    let mut desk =
        Desk::new(&[sheet, text_box, common::locked(resistor(3, 0, 50)), resistor(4, 0, 70)]);
    let before = desk.saved();
    for number in [1, 2] {
        let outcome = desk.try_edit(turn(&[4, number], Turn::Left));
        assert!(matches!(outcome, Err(Rejection::NotAllowed(_))), "{outcome:?}");
    }
    assert_eq!(desk.try_edit(turn(&[3], Turn::Left)), Err(Rejection::Locked(id(3))));
    assert_same(&desk.saved(), &before);
    // Without anything, nothing happens.
    assert_eq!(desk.try_edit(turn(&[], Turn::Left)).unwrap().files, Vec::<String>::new());
}

#[test]
fn what_is_placed_can_be_read_again() {
    let mut desk = Desk::new(&[]);
    desk.edit(add(symbol(1, &definition("Lib", "Child"), 0, 0)));
    desk.edit(add(new_label(2, LabelKind::Global, "A", 5, 0, 0)));
    desk.give(1, Command::Annotate { sheet: None, reset: false }).unwrap();
    let files = desk.saved();
    let files: MemoryFiles = files.iter().map(|(n, text)| (n.as_str(), text.as_str())).collect();
    let read = Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap();
    let mut again = Desk::with(cva_kicad_edit::Document::new(read));
    assert_same(&saved(&again.document), &desk.saved());
    // The definition is the same after that, so it does not get another name.
    again.edit(add(symbol(3, &definition("Lib", "Child"), 0, 20)));
    assert_eq!(definitions(&again), ["Lib:Child", "N", "R"]);
    again.edit(delete(&[1, 3]));
    let known: Vec<Uuid> = again.items().iter().filter_map(|item| item.uuid().copied()).collect();
    assert_eq!(known, [id(2)]);
}
