//! What edits do besides wires, and how they are undone and rejected.

mod common;

use {
    common::{
        Desk, FILE, assert_same, at, delete, dot, id, label, load, new_line, resistor, set_field,
        set_text, sheet, shift, wire,
    },
    cva_kicad_common::{Point, SchCoord, Uuid},
    cva_kicad_edit::{Command, Document, Edit, NewItem, Rejection},
    cva_kicad_project::{LoadOptions, MemoryFiles, Project},
    cva_kicad_schematic::{Item, LineKind},
};

fn undo(desk: &mut Desk, author: u128) -> Result<u64, Rejection> {
    desk.give(author, Command::Undo).map(|applied| applied.revision)
}

fn redo(desk: &mut Desk, author: u128) -> Result<u64, Rejection> {
    desk.give(author, Command::Redo).map(|applied| applied.revision)
}

fn field<'a>(desk: &'a Desk, item: u32, name: &str) -> Option<&'a str> {
    let fields = match desk.item(item) {
        Item::Symbol(symbol) => &symbol.properties,
        Item::Sheet(sheet) => &sheet.properties,
        Item::Label(label) => &label.properties,
        _ => return None,
    };
    fields.iter().find(|field| field.name == name).map(|field| field.value.as_str())
}

/// Rejects an edit, and checks that nothing has changed.
#[track_caller]
fn reject(desk: &mut Desk, edit: Edit, reason: &Rejection) {
    let (items, saved) = (desk.items().to_vec(), desk.saved());
    let revision = desk.document.revision();
    assert_eq!(desk.try_edit(edit).as_ref(), Err(reason));
    assert_eq!(desk.items(), items);
    assert_same(&desk.saved(), &saved);
    assert_eq!(desk.document.revision(), revision);
}

const NOT_ALLOWED: fn(&'static str) -> Rejection = Rejection::NotAllowed;

#[test]
fn commands_tell_what_they_changed() {
    let mut desk = Desk::new(&[resistor(1, 0, 0)]);
    let applied = desk.try_edit(shift(&[1], 1, 0, false)).unwrap();
    assert_eq!((applied.revision, applied.files), (1, vec![FILE.to_owned()]));
    assert_eq!(undo(&mut desk, 1), Ok(2));
    // These change nothing, so there is still the same to redo.
    let lone_dot = NewItem::Junction { id: id(8), position: at(50, 50) };
    let no_wire = new_line(LineKind::Wire, 9, [70, 70, 70, 70]);
    for edit in [
        Edit::Add { items: vec![lone_dot, no_wire] },
        shift(&[1], 0, 0, true),
        shift(&[], 1, 1, true),
        set_field(1, "Value", Some("10k")),
    ] {
        let applied = desk.try_edit(edit).unwrap();
        assert_eq!((applied.revision, applied.files), (2, Vec::new()));
    }
    assert_eq!(redo(&mut desk, 1), Ok(3));
    assert_eq!(undo(&mut desk, 1), Ok(4));
    assert_eq!(undo(&mut desk, 1), Err(Rejection::NothingLeft));
}

#[test]
fn all_of_an_item_moves() {
    let mut desk = Desk::new(&[resistor(1, 0, 0), label(2, "A", 30, 30)]);
    desk.edit(set_field(2, "Note", Some("x"))).edit(shift(&[1, 2], 3, 4, false));
    let Item::Symbol(symbol) = desk.item(1) else { panic!() };
    assert_eq!(symbol.position, at(3, 4));
    assert!(symbol.properties.iter().all(|field| field.position == at(3, 4)));
    let Item::Label(label) = desk.item(2) else { panic!() };
    assert_eq!((label.position, label.properties[0].position), (at(33, 34), at(33, 34)));
}

#[test]
fn fields_are_changed_added_and_removed() {
    let mut desk = Desk::new(&[resistor(1, 7, 8), label(2, "A", 30, 30), wire(3, [0, 0, 1, 0])]);
    let before = desk.saved();
    desk.edit(set_field(1, "Value", Some("22k"))).edit(set_field(1, "Tolerance", Some("1%")));
    assert_eq!(field(&desk, 1, "Value"), Some("22k"));
    let Item::Symbol(symbol) = desk.item(1) else { panic!() };
    let added = symbol.properties.last().unwrap();
    assert_eq!((added.value.as_str(), added.position, added.hidden), ("1%", at(7, 8), true));

    desk.edit(set_field(1, "Tolerance", None)).edit(set_field(1, "Tolerance", None));
    assert_eq!(field(&desk, 1, "Tolerance"), None);
    desk.undo();
    assert_eq!(field(&desk, 1, "Tolerance"), Some("1%"));
    desk.undo().undo();
    assert_same(&desk.saved(), &before);

    for (item, name, value, reason) in [
        (1, "", Some("x"), "a field needs a name"),
        (1, "Value", None, "this field cannot be removed"),
        (1, "Reference", None, "this field cannot be removed"),
        (1, "Reference", Some(" "), "a symbol needs a reference"),
        (3, "Value", Some("x"), "this has no fields"),
        (1, "Value", Some("a\nb"), "a field has only one line, without tabs"),
        (2, "Note", Some("a\tb"), "a field has only one line, without tabs"),
        (1, "Reference", Some("R 1"), "a reference cannot have spaces"),
    ] {
        reject(&mut desk, set_field(item, name, value), &NOT_ALLOWED(reason));
    }
}

#[test]
fn texts_are_changed() {
    let mut desk = Desk::new(&[label(1, "A", 0, 0), wire(2, [0, 0, 1, 0])]);
    desk.edit(set_text(1, "B"));
    assert!(matches!(desk.item(1), Item::Label(label) if label.text == "B"));
    reject(&mut desk, set_text(1, " "), &NOT_ALLOWED("a label needs a name"));
    reject(&mut desk, set_text(2, "x"), &NOT_ALLOWED("this has no text"));
    desk.undo();
    assert!(matches!(desk.item(1), Item::Label(label) if label.text == "A"));
    let mut desk = Desk::new(&[label(1, "A", 0, 0)]);
    let reason = NOT_ALLOWED("a label has only one line");
    reject(&mut desk, set_text(1, "A\nB"), &reason);
}

/// Files that KiCad reads as something else would be of no use.
#[test]
fn texts_are_as_kicad_writes_them() {
    let text = format!(r#"(text "x" (at 0 0 0) (uuid "{}"))"#, id(3));
    let mut desk = Desk::new(&[label(1, "A", 0, 0), resistor(2, 5, 5), text]);
    desk.edit(set_text(1, "A/B{slash}C")).edit(set_text(3, "a\r\nb\rc\nd/e"));
    assert!(matches!(desk.item(1), Item::Label(label) if label.text == "A{slash}B{slash}C"));
    assert!(matches!(desk.item(3), Item::Text(text) if text.text == "a\nb\nc\nd/e"));
    let reason = NOT_ALLOWED("a text cannot have a character with the code zero");
    for edit in [
        set_text(1, "A\0B"),
        set_text(3, "\0"),
        set_field(2, "Value", Some("\0")),
        set_field(2, "Reference", Some("R1\0")),
        set_field(2, "No\0te", Some("x")),
    ] {
        reject(&mut desk, edit, &reason);
    }
}

/// A top sheet that uses the same file two times, with a resistor in it.
fn two_uses() -> Desk {
    let use_of = |number: u32, name: &str, x: i32| {
        format!(
            r#"(sheet (at {x} 50) (size 20 20) (uuid "{}")
                (property "Sheetname" "{name}" (at {x} 50 0))
                (property "Sheetfile" "part.kicad_sch" (at {x} 70 0)))"#,
            id(number.into())
        )
    };
    let items = [use_of(11, "One", 0), use_of(12, "Two", 40)];
    let part = sheet(&[resistor(1, 0, 0)]).replace("5c0f6ac6", "6c0f6ac6");
    Desk::with(load(&items, &[("part.kicad_sch", part)]))
}

fn references(desk: &Desk) -> Vec<String> {
    let project = desk.document.project();
    let Item::Symbol(symbol) = &project.schematics["part.kicad_sch"].items[0] else { panic!() };
    let paths = symbol.instances.iter().flat_map(|project| &project.paths);
    let mut found: Vec<_> = paths.map(|i| (i.path.clone(), i.reference.clone())).collect();
    found.sort_by_key(|(path, _)| path.0.last().copied());
    found.into_iter().map(|(_, reference)| reference).collect()
}

#[test]
fn each_use_of_a_sheet_has_its_references() {
    let mut desk = two_uses();
    let top = desk.sheet.clone();
    let uses: Vec<_> = desk.document.project().hierarchy.iter().map(|s| s.path.clone()).collect();
    assert_eq!(uses.len(), 3);
    assert_eq!(references(&desk), ["R1", "R1"]);

    desk.sheet.0 = uses[2].0.clone();
    desk.edit(set_field(1, "Reference", Some("R7")));
    assert_eq!(references(&desk), ["R1", "R7"]);
    // Files have the one in the first use as a field, too, as KiCad writes it.
    let written = |desk: &Desk| {
        let Item::Symbol(symbol) = &desk.document.project().schematics["part.kicad_sch"].items[0]
        else {
            panic!("no symbol")
        };
        symbol.properties[0].value.clone()
    };
    let before = written(&desk);
    desk.sheet.0 = uses[1].0.clone();
    desk.edit(set_field(1, "Reference", Some("R8")));
    assert_eq!(references(&desk), ["R8", "R7"]);
    assert_eq!(written(&desk), "R8");
    desk.undo();
    assert_eq!(references(&desk), ["R1", "R7"]);
    assert_eq!(written(&desk), before);
    // All else is the same in both.
    desk.edit(set_field(1, "Value", Some("1k")));
    desk.undo().undo();
    assert_eq!(references(&desk), ["R1", "R1"]);
    desk.redo();
    assert_eq!(references(&desk), ["R1", "R7"]);

    // When the sheets are gone, so is what could be undone there.
    desk.sheet = top;
    desk.edit_by(2, delete(&[11, 12])).unwrap();
    assert_eq!(desk.document.project().hierarchy.len(), 1);
    assert_eq!(undo(&mut desk, 1), Err(Rejection::NoSuchSheet));
    undo(&mut desk, 2).unwrap();
    assert_eq!(desk.document.project().hierarchy.len(), 3);
    assert_eq!(references(&desk), ["R1", "R7"]);
}

#[test]
fn sheets_are_renamed_and_moved() {
    let mut desk = two_uses();
    let names = |desk: &Desk| -> Vec<String> {
        desk.document.project().hierarchy.iter().map(|sheet| sheet.name.clone()).collect()
    };
    let before = names(&desk);
    desk.edit(set_field(11, "Sheetname", Some("Uno")));
    assert!(names(&desk).contains(&"Uno".to_owned()), "{:?}", names(&desk));
    desk.undo();
    assert_eq!(names(&desk), before);
    let reason = "the file of a sheet cannot be changed here";
    for name in ["Sheetfile", "Sheet file"] {
        reject(&mut desk, set_field(11, name, Some("x.kicad_sch")), &NOT_ALLOWED(reason));
    }
    desk.edit(set_field(11, "Sheet name", Some("Uno")));
    assert!(names(&desk).contains(&"Uno".to_owned()), "{:?}", names(&desk));
    for (name, value, reason) in [
        ("Sheetname", " ", "a sheet needs a name"),
        ("Sheetname", "A/B", "the name of a sheet cannot have a slash"),
        (
            "Sheet reference suffix",
            "A?",
            "this suffix cannot have spaces, question marks, or commas",
        ),
        (
            "Sheet reference suffix",
            "A{brace}comma}",
            "this suffix cannot have spaces, question marks, or commas",
        ),
    ] {
        reject(&mut desk, set_field(11, name, Some(value)), &NOT_ALLOWED(reason));
    }
    desk.edit(set_field(11, "Sheet reference suffix", Some("_{slash}A")));
}

#[test]
fn groups_stand_for_what_is_in_them() {
    let group = format!(r#"(group "G" (uuid "{}") (members "{}" "{}"))"#, id(9), id(1), id(2));
    let mut desk = Desk::new(&[wire(1, [0, 0, 20, 0]), wire(2, [0, 5, 20, 5]), group]);
    let before = desk.saved();
    let members = |desk: &Desk| match desk.item(9) {
        Item::Group(group) => group.members.len(),
        _ => 0,
    };
    desk.edit(shift(&[9], 0, 1, false));
    assert_eq!(desk.wires(), [[0, 1, 20, 1], [0, 6, 20, 6]]);
    // Both parts of a wire are in the group.
    desk.add_wire(3, [10, 1, 10, -5]);
    assert_eq!((desk.wires().len(), members(&desk)), (4, 3));
    desk.delete(&[3]);
    assert_eq!((desk.wires().len(), members(&desk)), (2, 2));
    desk.delete(&[1]);
    assert_eq!(members(&desk), 1);
    desk.delete(&[9]);
    assert!(desk.items().is_empty());
    for _ in 0..5 {
        desk.undo();
    }
    assert_same(&desk.saved(), &before);
}

#[test]
fn what_is_in_a_locked_group_is_locked() {
    let group = |number: u32, members: &[u32]| {
        let members: String = members.iter().map(|&n| format!(r#" "{}""#, id(n.into()))).collect();
        format!(r#"(group "" (uuid "{}") (members{members}))"#, id(number.into()))
    };
    let mut desk = Desk::new(&[
        resistor(1, 0, 0),
        wire(2, [5, 0, 20, 0]),
        wire(3, [20, 0, 40, 0]),
        // This one is in a group in a locked group, and these name each other.
        group(8, &[2, 9]),
        group(9, &[8]).replace("(uuid", "(locked yes) (uuid"),
    ]);
    for item in [2, 8, 9] {
        let locked = Rejection::Locked(id(item.into()));
        reject(&mut desk, shift(&[item], 1, 0, false), &locked);
        reject(&mut desk, delete(&[item]), &locked);
    }
    // A drag leaves it where it is, and it does not become one with others.
    desk.drag(&[1], 0, 10);
    assert_eq!(desk.wires(), [[5, 0, 5, 10], [5, 0, 20, 0], [20, 0, 40, 0]]);
    desk.add_wire(4, [10, 0, 10, 9]);
    assert!(desk.wires().contains(&[5, 0, 20, 0]));
}

#[test]
fn what_cannot_be_done_changes_nothing() {
    let locked = wire(3, [0, 9, 20, 9]).replace("(uuid", "(locked yes) (uuid");
    let mut desk = Desk::new(&[resistor(1, 0, 0), wire(2, [5, 0, 20, 0]), locked, dot(4, 60, 60)]);
    let unknown = id(77);
    // The first item could be changed.
    reject(&mut desk, shift(&[1, 77], 0, 5, true), &Rejection::NoSuchItem(unknown));
    reject(&mut desk, delete(&[1, 77]), &Rejection::NoSuchItem(unknown));
    reject(&mut desk, delete(&[1, 3]), &Rejection::Locked(id(3)));
    reject(&mut desk, shift(&[1, 3], 0, 5, false), &Rejection::Locked(id(3)));

    let add = |number| new_line(LineKind::Wire, number, [5, 0, 5, 30]);
    let new = |items| Edit::Add { items };
    reject(&mut desk, new(vec![add(8), add(2)]), &Rejection::IdTaken(id(2)));
    reject(&mut desk, new(vec![add(8), add(8)]), &Rejection::IdTaken(id(8)));
    reject(&mut desk, new(vec![add(0)]), &Rejection::IdTaken(Uuid::NIL));

    // The last of these fits into a coordinate, but not into a file.
    for by in [i32::MAX, i32::MIN, 2_000_000_000] {
        for keep_connected in [false, true] {
            let by = Point::new(SchCoord(by), SchCoord(0));
            let items = vec![id(2), id(1)];
            reject(&mut desk, Edit::Move { items, by, keep_connected }, &Rejection::TooFar);
        }
    }

    let position = Point::new(SchCoord(2_000_000_000), SchCoord(0));
    let far = NewItem::NoConnect { id: id(8), position };
    reject(&mut desk, new(vec![far]), &Rejection::TooFar);

    desk.sheet.0.push(id(5));
    reject(&mut desk, delete(&[1]), &Rejection::NoSuchSheet);
}

#[test]
fn sending_a_command_again_does_nothing() {
    let mut desk = Desk::new(&[resistor(1, 0, 0)]);
    desk.edit(shift(&[1], 1, 0, false));
    let failed = desk.try_edit(delete(&[7]));
    desk.edit(shift(&[1], 1, 0, false));
    desk.undo();
    let (saved, log) = (desk.saved(), desk.log.clone());
    assert_eq!(desk.document.apply(&log[0]).unwrap().revision, 1);
    assert_eq!(desk.document.apply(&log[1]), failed);
    assert_eq!(desk.document.apply(&log[3]).unwrap().revision, 3);
    assert_same(&desk.saved(), &saved);
    assert_eq!(desk.document.revision(), 3);
}

#[test]
fn undo_goes_back_step_by_step() {
    let mut desk = Desk::new(&[resistor(1, 0, 0), wire(2, [5, 0, 20, 0])]);
    let mut states = vec![desk.saved()];
    desk.add_wire(3, [10, 0, 10, 10]);
    states.push(desk.saved());
    desk.drag(&[1], -3, 7);
    states.push(desk.saved());
    desk.delete(&[3]);
    states.push(desk.saved());
    for _ in 0..2 {
        for state in states.iter().rev().skip(1) {
            assert_same(&desk.undo().saved(), state);
        }
        assert_eq!(undo(&mut desk, 1), Err(Rejection::NothingLeft));
        for state in &states[1..] {
            assert_same(&desk.redo().saved(), state);
        }
        assert_eq!(redo(&mut desk, 1), Err(Rejection::NothingLeft));
    }

    // After something new, there is nothing to redo.
    desk.undo().edit(set_field(1, "Value", Some("1")));
    assert_eq!(redo(&mut desk, 1), Err(Rejection::NothingLeft));
}

#[test]
fn undo_leaves_alone_what_others_did() {
    let mut desk = Desk::new(&[resistor(1, 0, 0), resistor(2, 0, 50)]);
    desk.edit_by(1, shift(&[1], 10, 0, true)).unwrap();
    desk.edit_by(2, shift(&[2], 10, 0, true)).unwrap();
    // The value is something else than where the symbol is.
    desk.edit_by(2, set_field(1, "Value", Some("1M"))).unwrap();
    undo(&mut desk, 1).unwrap();
    let position = |desk: &Desk, item| match desk.item(item) {
        Item::Symbol(symbol) => symbol.position,
        _ => panic!(),
    };
    assert_eq!((position(&desk, 1), position(&desk, 2)), (at(0, 0), at(10, 50)));
    assert_eq!(field(&desk, 1, "Value"), Some("1M"));
    redo(&mut desk, 1).unwrap();
    assert_eq!(position(&desk, 1), at(10, 0));
    undo(&mut desk, 2).unwrap();
    undo(&mut desk, 2).unwrap();
    assert_eq!((position(&desk, 1), position(&desk, 2)), (at(10, 0), at(0, 50)));
    assert_eq!(field(&desk, 1, "Value"), Some("10k"));
}

#[test]
fn what_others_changed_since_is_not_undone() {
    let mut desk = Desk::new(&[resistor(1, 0, 0), resistor(2, 0, 50), label(3, "A", 90, 90)]);
    desk.edit(set_text(3, "B"));
    desk.edit(shift(&[2, 1], 10, 0, true));
    desk.edit(set_field(1, "Value", Some("1M")));
    desk.edit(delete(&[2]));
    desk.edit_by(2, set_field(1, "Value", Some("2M"))).unwrap();
    desk.edit_by(2, shift(&[1], 0, 5, false)).unwrap();

    undo(&mut desk, 1).unwrap();
    let before = desk.saved();
    let changed = Err(Rejection::ChangedSince(id(1)));
    // One of the two symbols could go back, but it is both or none.
    assert_eq!(undo(&mut desk, 1), changed);
    assert_eq!(undo(&mut desk, 1), changed);
    assert_same(&desk.saved(), &before);
    // This goes on with what came before.
    undo(&mut desk, 1).unwrap();
    assert!(matches!(desk.item(3), Item::Label(label) if label.text == "A"));
    assert_eq!(undo(&mut desk, 1), Err(Rejection::NothingLeft));
}

#[test]
fn dots_that_others_need_stay() {
    let mut desk = Desk::new(&[wire(1, [0, 0, 20, 0])]);
    let add = |number, ends| Edit::Add { items: vec![new_line(LineKind::Wire, number, ends)] };
    desk.edit_by(1, add(2, [10, 0, 10, 10])).unwrap();
    desk.edit_by(2, add(3, [10, 0, 10, -10])).unwrap();
    undo(&mut desk, 1).unwrap();
    assert_eq!(desk.dots(), [[10, 0]]);
    assert_eq!(desk.wires(), [[0, 0, 10, 0], [10, -10, 10, 0], [10, 0, 20, 0]]);
    undo(&mut desk, 2).unwrap();
    assert!(desk.dots().is_empty());
    assert_eq!(desk.wires(), [[0, 0, 20, 0]]);

    // One that somebody put on a crossing goes with the undo of that.
    desk.edit_by(1, add(4, [5, -5, 5, 5])).unwrap();
    let dot = NewItem::Junction { id: id(5), position: at(5, 0) };
    desk.edit_by(1, Edit::Add { items: vec![dot] }).unwrap();
    desk.edit_by(2, add(6, [0, 50, 5, 50])).unwrap();
    assert_eq!(desk.dots(), [[5, 0]]);
    undo(&mut desk, 1).unwrap();
    assert!(desk.dots().is_empty());
    assert_eq!(desk.wires(), [[0, 0, 20, 0], [0, 50, 5, 50], [5, -5, 5, 5]]);
}

#[test]
fn undo_has_a_limit() {
    let mut desk = Desk::new(&[resistor(1, 0, 0)]);
    for _ in 0..250 {
        desk.edit(shift(&[1], 1, 0, false));
    }
    for _ in 0..200 {
        desk.undo();
    }
    assert_eq!(undo(&mut desk, 1), Err(Rejection::NothingLeft));
    assert!(matches!(desk.item(1), Item::Symbol(symbol) if symbol.position == at(50, 0)));

    desk.give(1, Command::Forget).unwrap();
    assert_eq!(redo(&mut desk, 1), Err(Rejection::NothingLeft));
}

#[test]
fn undo_has_a_limit_for_large_edits() {
    let text = |n: u32| format!(r#"(text "A" (at 0 0 0) (uuid "{}"))"#, id(n.into()));
    let count_undos = |desk: &mut Desk| (0..).take_while(|_| undo(desk, 1).is_ok()).count();

    // Each of these keeps two large texts.
    let mut desk = Desk::new(&[text(1)]);
    for number in 0..60 {
        desk.edit(set_text(1, &format!("{number}{}", "A".repeat(1_000_000))));
    }
    // This has to be the same everywhere.
    assert_eq!(count_undos(&mut desk), 33);

    // The last edit can always be undone.
    desk.edit(set_text(1, &"A".repeat(80_000_000)));
    assert_eq!(count_undos(&mut desk), 1);

    // Many small changes are a lot as well.
    let mut desk = Desk::new(&(1..=20_000).map(text).collect::<Vec<_>>());
    let all: Vec<u32> = (1..=20_000).collect();
    for _ in 0..60 {
        desk.edit(shift(&all, 1, 0, false));
    }
    assert_eq!(count_undos(&mut desk), 20);

    // Whole items count with all that is in them.
    let note = |n: u32| text(n).replace("\"A\"", &format!("\"{}\"", "A".repeat(4_000_000)));
    let mut desk = Desk::new(&(1..=20).map(note).collect::<Vec<_>>());
    (1..=20).for_each(|number| {
        desk.delete(&[number]);
    });
    assert_eq!(count_undos(&mut desk), 16);
}

#[test]
fn the_list_of_sheets_has_a_limit() {
    let mut desk = two_uses();
    desk.document = desk.document.with_max_hierarchy_bytes(5_000);
    let rename = |sheet, length| set_field(sheet, "Sheetname", Some(&"A".repeat(length)));
    desk.edit(rename(11, 10));
    let (before, items) = (desk.saved(), desk.items().to_vec());
    let hierarchy = desk.document.project().hierarchy.clone();
    reject(&mut desk, rename(11, 500), &Rejection::TooLarge);
    assert_same(&desk.saved(), &before);
    assert_eq!(desk.items(), items);
    assert_eq!(desk.document.project().hierarchy, hierarchy);

    // Without the other use, there is room for it, but then the other cannot come back.
    desk.delete(&[12]);
    desk.edit_by(2, rename(11, 500)).unwrap();
    assert_eq!(undo(&mut desk, 1), Err(Rejection::TooLarge));
    assert_eq!(desk.items().len(), 1);
    assert_eq!(desk.document.project().hierarchy.len(), 2);
}

#[test]
fn no_connect_markers_are_added_and_come_along() {
    let mut desk = Desk::new(&[resistor(1, 0, 0)]);
    desk.edit(Edit::Add { items: vec![NewItem::NoConnect { id: id(2), position: at(5, 0) }] });
    desk.drag(&[1], 0, 5);
    assert!(matches!(desk.item(2), Item::NoConnect(marker) if marker.position == at(5, 5)));
}

#[test]
fn new_items_need_new_ids() {
    // These are of the file, a pin, and something that a group names, but that is not there.
    let file: Uuid = "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e".parse().unwrap();
    let pin = format!(r#"(pin "1" (uuid "{}")) (property "Value""#, id(20));
    let symbol = resistor(1, 0, 0).replace(r#"(property "Value""#, &pin);
    let group = format!(r#"(group "G" (uuid "{}") (members "{}" "{}"))"#, id(9), id(1), id(21));
    let mut desk = Desk::new(&[symbol, group]);
    for id in [file, id(20), id(21)] {
        let items = vec![NewItem::NoConnect { id, position: at(0, 0) }];
        reject(&mut desk, Edit::Add { items }, &Rejection::IdTaken(id));
    }
    // Those of pins that the file does not mention are always the same, and have a form that none
    // of the new ones can have.
    let Item::Symbol(symbol) = desk.item(1) else { panic!() };
    let definition = &desk.document.project().schematics[FILE].lib_symbols[0];
    let pin = symbol.placed_pins(definition).iter().map(|pin| pin.uuid).find(|p| *p != id(20));
    let pin = pin.unwrap();
    let add = || Edit::Add { items: vec![NewItem::NoConnect { id: pin, position: at(0, 0) }] };
    reject(&mut desk, add(), &Rejection::IdTaken(pin));
    let mut other = Desk::with(desk.document.clone());
    other.first_id <<= 1;
    // They are not free even if the symbol is gone, since it can come back.
    other.delete(&[1]);
    assert_eq!(other.edit_by(2, add()), Err(Rejection::IdTaken(pin)));

    // With the symbol, its pin comes back.
    let before = desk.saved();
    desk.delete(&[1]).undo();
    assert_same(&desk.saved(), &before);
}

#[test]
fn what_comes_back_does_not_meet_others() {
    let group = format!(r#"(group "G" (uuid "{}") (members "{}" "{}"))"#, id(9), id(1), id(21));
    let mut desk = Desk::new(&[wire(1, [0, 0, 20, 0]), group]);
    let before = desk.saved();
    let marker = |id| Edit::Add { items: vec![NewItem::NoConnect { id, position: at(0, 9) }] };
    // The group names 21, and would have it once it is back.
    desk.delete(&[9]);
    assert_eq!(desk.edit_by(2, marker(id(21))), Err(Rejection::IdTaken(id(21))));
    assert_eq!(desk.edit_by(2, marker(id(1))), Err(Rejection::IdTaken(id(1))));
    desk.undo();
    assert_same(&desk.saved(), &before);

    // What was rejected has used no IDs.
    let items = [22, 21].map(|n| NewItem::NoConnect { id: id(n), position: at(0, 9) }).to_vec();
    reject(&mut desk, Edit::Add { items }, &Rejection::IdTaken(id(21)));
    desk.edit_by(2, marker(id(22))).unwrap();
}

#[test]
fn a_file_in_which_a_pin_has_the_id_of_an_item_can_be_edited() {
    let desk = Desk::new(&[resistor(1, 0, 0)]);
    let Item::Symbol(symbol) = desk.item(1) else { panic!() };
    let definition = &desk.document.project().schematics[FILE].lib_symbols[0];
    let pin = symbol.placed_pins(definition)[0].uuid;
    let other = wire(2, [0, 9, 9, 9]).replace(&id(2).to_string(), &pin.to_string());
    let mut desk = Desk::new(&[resistor(1, 0, 0), other]);
    let before = desk.saved();
    desk.delete(&[1]).undo();
    assert_same(&desk.saved(), &before);
}

#[test]
fn cells_of_tables_are_changed() {
    let cell = |n: u32, text: &str| {
        format!(
            r#"(table_cell "{text}" (at 0 0 0) (size 9 9) (margins 1 1 1 1) (span 1 1)
                (uuid "{}"))"#,
            id(n.into())
        )
    };
    let table = format!(
        r#"(table (column_count 2) (column_widths 9 9) (row_heights 9) (uuid "{}")
            (cells {} {}))"#,
        id(1),
        cell(2, "A"),
        cell(3, "B")
    );
    let texts = |desk: &Desk| -> Vec<String> {
        let Item::Table(table) = desk.item(1) else { panic!() };
        table.cells.iter().map(|cell| cell.content.text.clone()).collect()
    };
    let mut desk = Desk::new(&[table, wire(4, [0, 0, 9, 0])]);
    let before = desk.saved();
    desk.edit(set_text(3, "C\nD"));
    assert_eq!(texts(&desk), ["A", "C\nD"]);
    desk.edit_by(2, set_text(2, "E")).unwrap();
    desk.undo();
    assert_eq!(texts(&desk), ["E", "B"]);
    undo(&mut desk, 2).unwrap();
    assert_same(&desk.saved(), &before);
    desk.redo();
    assert_eq!(texts(&desk), ["A", "C\nD"]);

    // Somebody else has changed it since, or it is gone with its table.
    desk.edit_by(2, set_text(3, "F")).unwrap();
    assert_eq!(undo(&mut desk, 1), Err(Rejection::ChangedSince(id(3))));
    desk.edit(delete(&[1]));
    reject(&mut desk, set_text(3, "G"), &Rejection::NoSuchItem(id(3)));
    assert_eq!(undo(&mut desk, 2), Err(Rejection::ChangedSince(id(3))));
    desk.undo().edit(set_text(3, "G"));
    assert_eq!(texts(&desk), ["A", "G"]);
}

#[test]
fn what_comes_back_is_where_it_was_among_the_others() {
    let shape = |n: u32| {
        format!(
            r#"(circle (center {n} 0) (radius 5) (fill (type color)) (uuid "{}"))"#,
            id(n.into())
        )
    };
    let mut desk = Desk::new(&(1..=6).map(shape).collect::<Vec<_>>());
    let order = |desk: &Desk| -> Vec<u8> {
        desk.items().iter().map(|item| item.uuid().unwrap().0[15]).collect()
    };
    desk.delete(&[2, 5]).undo();
    assert_eq!(order(&desk), [1, 2, 3, 4, 5, 6]);

    // What others add or delete in between does not matter.
    desk.delete(&[3, 1, 6]);
    desk.edit_by(2, Edit::Add { items: vec![new_line(LineKind::Wire, 7, [0, 9, 9, 9])] }).unwrap();
    desk.edit_by(3, delete(&[2])).unwrap();
    desk.undo();
    assert_eq!(order(&desk), [1, 3, 4, 5, 6, 7]);
    undo(&mut desk, 3).unwrap();
    assert_eq!(order(&desk), [1, 2, 3, 4, 5, 6, 7]);

    // The same goes for what was added.
    desk.add_wire(8, [0, 20, 9, 20]).add_wire(9, [0, 30, 9, 30]);
    desk.edit_by(2, delete(&[8])).unwrap();
    undo(&mut desk, 2).unwrap();
    assert_eq!(order(&desk), [1, 2, 3, 4, 5, 6, 7, 8, 9]);
    desk.undo().undo().redo().redo();
    assert_eq!(order(&desk), [1, 2, 3, 4, 5, 6, 7, 8, 9]);
}

#[test]
fn what_comes_back_is_where_it_was_among_those_without_an_id() {
    let invalid = wire(8, [0, 5, 20, 5]).replace("(pts", "(bogus)(pts");
    let y = |n: u32| wire(n, [0, 10 * n as i32, 20, 10 * n as i32]);
    let items = [y(1), invalid.clone(), y(2), y(3), invalid, y(4)];
    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", "{}");
    files.insert(FILE, sheet(&items));
    let options = LoadOptions::default().lenient(true);
    let project = Project::load(&files, "demo.kicad_pro", &options).unwrap();
    let mut desk = Desk::with(Document::new(project));
    let before = desk.items().to_vec();
    assert_eq!(before.len(), 6);
    for numbers in [&[1][..], &[2], &[3], &[4], &[1, 3], &[2, 4], &[4, 2, 3, 1]] {
        desk.delete(numbers).undo();
        assert_eq!(desk.items(), before, "{numbers:?}");
    }
}

#[test]
fn sheets_with_too_many_pins_are_not_edited() {
    let symbol = |pins: usize| {
        let pin = r#"(pin passive line (at 0 0 0) (length 1) (name "") (number "1"))"#;
        // Only those of the units that are shown count.
        format!(
            r#"(symbol "M" (symbol "M_1_1" {}) (symbol "M_2_1" {}))"#,
            pin.repeat(pins),
            pin.repeat(3_000)
        )
    };
    let load = |pins| {
        let placed = (0..100).map(|n| resistor(1 + n, 0, 0).replacen(r#""R""#, r#""M""#, 1));
        let items: Vec<String> = placed.chain([wire(500, [50, 0, 60, 0])]).collect();
        let text = sheet(&items).replace("(lib_symbols", &format!("(lib_symbols {}", symbol(pins)));
        let mut files = MemoryFiles::new();
        files.insert("demo.kicad_pro", "{}");
        files.insert(FILE, text);
        let options = LoadOptions::default();
        Desk::with(Document::new(Project::load(&files, "demo.kicad_pro", &options).unwrap()))
    };
    load(2_000).drag(&[500], 0, 5);
    let mut desk = load(2_001);
    reject(&mut desk, shift(&[500], 0, 5, true), &Rejection::TooLarge);
    reject(&mut desk, delete(&[1]), &Rejection::TooLarge);
}

#[test]
fn what_could_not_be_read_keeps_its_id() {
    let files: MemoryFiles = [
        ("demo.kicad_pro", "{}".to_owned()),
        (
            FILE,
            sheet(&[
                wire(1, [0, 0, 20, 0]),
                wire(2, [0, 5, 20, 5]).replace("(pts", "(bogus)(pts"),
                format!(r#"(group "" (uuid "{}") (members "{}" "{}"))"#, id(9), id(1), id(2)),
                resistor(3, 0, 50).replace(
                    "(unit 1)",
                    &format!(r#"(bogus) (unit 1) (pin "1" (uuid "{}"))"#, id(20)),
                ),
                format!(r#"(group "" (bogus) (uuid "{}") (members "{}"))"#, id(8), id(21)),
            ]),
        ),
    ]
    .iter()
    .map(|(name, text)| (*name, text.as_str()))
    .collect();
    let options = LoadOptions::default().lenient(true);
    let mut desk =
        Desk::with(Document::new(Project::load(&files, "demo.kicad_pro", &options).unwrap()));
    let is_invalid = |item: &&Item| matches!(item, Item::Invalid(_));
    assert_eq!(desk.items().iter().filter(is_invalid).count(), 3);
    // This includes its parts, and what it names.
    for number in [2, 3, 20, 8, 21] {
        let items = vec![new_line(LineKind::Wire, number, [0, 9, 20, 9])];
        reject(&mut desk, Edit::Add { items }, &Rejection::IdTaken(id(number.into())));
    }

    // It would stay behind if its group was moved.
    let reason = Rejection::NotAllowed("something in the group could not be read");
    reject(&mut desk, shift(&[9], 1, 0, false), &reason);
    reject(&mut desk, delete(&[9]), &reason);
    desk.edit(shift(&[1], 1, 0, false));
}

#[test]
fn undo_does_not_put_back_a_part_that_others_deleted() {
    let mut desk = Desk::new(&[wire(1, [0, 0, 20, 0])]);
    desk.add_wire(2, [10, 0, 10, 10]);
    let half = desk.items().iter().find_map(|item| match item {
        Item::Line(line) if line.end == at(20, 0) => Some(line.uuid),
        _ => None,
    });
    desk.edit_by(2, Edit::Delete { items: vec![half.unwrap()] }).unwrap();
    desk.undo();
    assert_eq!(desk.wires(), [[0, 0, 10, 0]]);
    assert!(desk.dots().is_empty());
}

#[test]
fn undo_goes_by_what_is_there() {
    // Somebody has changed the value, but taken that back.
    let mut desk = Desk::new(&[resistor(1, 0, 0)]);
    desk.edit(set_field(1, "Value", Some("1M")));
    desk.edit_by(2, set_field(1, "Value", Some("2M"))).unwrap();
    desk.edit_by(2, set_field(1, "Value", Some("1M"))).unwrap();
    desk.undo();
    assert_eq!(field(&desk, 1, "Value"), Some("10k"));
}

#[test]
fn fields_come_back_next_to_their_item() {
    let mut desk = Desk::new(&[resistor(1, 0, 0)]);
    desk.edit(set_field(1, "Note", Some("x"))).edit(set_field(1, "Note", None));
    desk.edit_by(2, shift(&[1], 10, 0, false)).unwrap();
    desk.undo();
    let Item::Symbol(symbol) = desk.item(1) else { panic!() };
    assert_eq!(symbol.properties.last().unwrap().position, at(10, 0));
}

#[test]
fn fields_are_undone_however_far_their_item_went() {
    // From one end of what a file can say to the other is more than coordinates can be.
    let mut desk = Desk::new(&[label(1, "A", -150_000, 0)]);
    let note = |value| set_field(1, "Note", value);
    desk.edit(note(Some("x"))).edit(note(Some("y"))).edit(note(None));
    for _ in 0..2 {
        desk.edit_by(2, shift(&[1], 150_000, 0, false)).unwrap();
    }
    desk.undo().undo();
    let Item::Label(label) = desk.item(1) else { panic!() };
    let field = label.properties.last().unwrap();
    assert_eq!((field.value.as_str(), field.position), ("x", at(150_000, 0)));
}

#[test]
fn fields_with_the_same_name_are_not_changed() {
    let two = r#"(property "Netclass" "A" (at 0 0 0)) (property "Netclass" "B" (at 0 0 0)) (uuid"#;
    let mut desk = Desk::new(&[label(1, "A", 0, 0).replace("(uuid", two)]);
    let reason = NOT_ALLOWED("there are several fields with this name");
    reject(&mut desk, set_field(1, "Netclass", None), &reason);
    reject(&mut desk, set_field(1, "Netclass", Some("C")), &reason);
}

#[test]
fn a_drag_to_the_same_place_changes_nothing() {
    // Nobody has tidied this.
    let mut desk = Desk::new(&[resistor(1, 0, 0), wire(2, [5, 0, 20, 0]), resistor(3, 15, 0)]);
    assert_eq!(desk.try_edit(shift(&[1], 0, 0, true)).unwrap().revision, 0);
    assert_eq!(desk.wires(), [[5, 0, 20, 0]]);
}

#[test]
fn the_last_reference_for_a_sheet_counts() {
    let path = "/5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e";
    let of = |name, reference| {
        format!(r#"(project "{name}" (path "{path}" (reference "{reference}") (unit 1)))"#)
    };
    let instances = format!("(instances {} {}) (property", of("demo", "R8"), of("other", "R9"));
    let mut desk = Desk::new(&[resistor(1, 0, 0).replacen("(property", &instances, 1)]);
    let references = |project: &Project| -> Vec<String> {
        let Item::Symbol(symbol) = &project.schematics[FILE].items[0] else { panic!() };
        let paths = symbol.instances.iter().flat_map(|project| &project.paths);
        paths.map(|instance| instance.reference.clone()).collect()
    };
    assert_eq!(references(desk.document.project()), ["R9"]);
    desk.edit(set_field(1, "Reference", Some("R5")));
    assert_eq!(references(&read_again(&desk)), ["R5"]);
    desk.undo();
    assert_eq!(references(&read_again(&desk)), ["R9"]);
}

/// The project, saved and loaded.
fn read_again(desk: &Desk) -> Project {
    let mut project = desk.document.project().clone();
    project.normalize();
    let files = project.to_kicad_files().unwrap();
    let files: MemoryFiles = files.iter().map(|(name, text)| (&**name, &**text)).collect();
    Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap()
}

#[test]
fn known_fields_are_found_however_they_are_written() {
    let global = label(2, "A", 9, 9)
        .replace("(label", "(global_label")
        .replace("(uuid", r#"(property "Intersheetrefs" "x" (at 0 0 0)) (uuid"#);
    let mut desk = Desk::new(&[resistor(1, 0, 0), global]);
    desk.edit(set_field(2, "Intersheet References", Some("y")));
    desk.edit(set_field(1, "value", Some("1k"))).edit(set_field(1, "REFERENCE", Some("R5")));
    let fields = |project: &Project| -> Vec<Vec<(String, String)>> {
        let fields = |item: &Item| match item {
            Item::Symbol(symbol) => symbol.properties.clone(),
            Item::Label(label) => label.properties.clone(),
            _ => Vec::new(),
        };
        let items = project.schematics[FILE].items.iter();
        items.map(|i| fields(i).into_iter().map(|f| (f.name, f.value)).collect()).collect()
    };
    let read = fields(&read_again(&desk));
    let has = |name: &str, value: &str| {
        let all = read.iter().flatten().filter(|(other, _)| other.eq_ignore_ascii_case(name));
        assert_eq!(all.collect::<Vec<_>>(), [&(name.to_owned(), value.to_owned())]);
    };
    has("Intersheetrefs", "y");
    has("Value", "1k");
    has("Reference", "R5");
    assert!(!read.iter().flatten().any(|(name, _)| name == "Intersheet References"));

    let reason = NOT_ALLOWED("KiCad does not read this as a field");
    reject(&mut desk, set_field(1, "Sim.Enable", Some("0")), &reason);
    let reason = NOT_ALLOWED("this field cannot be removed");
    reject(&mut desk, set_field(2, "intersheet references", None), &reason);
}

#[test]
fn the_order_in_a_group_does_not_matter() {
    let group = |number: u32, members: [u32; 2]| {
        let [a, b] = members.map(|member| id(member.into()));
        format!(r#"(group "G" (uuid "{}") (members "{a}" "{b}" "{a}"))"#, id(number.into()))
    };
    let wires = [wire(1, [0, 0, 20, 0]), wire(2, [0, 5, 20, 5])];
    let mut desk = Desk::new(&[&wires[..], &[group(9, [1, 2])]].concat());
    let before = desk.saved();
    desk.edit(Edit::Delete { items: vec![id(9)] }).undo();
    desk.edit_by(2, delete(&[1])).unwrap();
    undo(&mut desk, 2).unwrap();
    assert_same(&desk.saved(), &before);
    desk.redo();
    assert!(desk.items().is_empty());

    // If several groups name an item, it is in the last of them.
    let mut desk = Desk::new(&[&wires[..], &[group(8, [1, 2]), group(9, [1, 1])]].concat());
    desk.edit(shift(&[9], 0, 1, false));
    assert_eq!(desk.wires(), [[0, 1, 20, 1], [0, 5, 20, 5]]);
    desk.edit(delete(&[8]));
    assert_eq!(desk.wires(), [[0, 1, 20, 1]]);
}

#[test]
fn references_of_a_sheet_that_is_gone_are_not_undone() {
    let mut desk = two_uses();
    let top = desk.sheet.clone();
    let of_second = desk.document.project().hierarchy.iter().find(|s| s.path.0.contains(&id(12)));
    desk.sheet.0 = of_second.unwrap().path.0.clone();
    desk.edit(set_field(1, "Reference", Some("R7")));
    desk.sheet = top;
    desk.edit_by(2, delete(&[12])).unwrap();
    // The other sheet still shows the file.
    assert_eq!(undo(&mut desk, 1), Err(Rejection::NoSuchSheet));
    undo(&mut desk, 2).unwrap();
    assert_eq!(references(&desk), ["R1", "R7"]);
}
