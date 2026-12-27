//! Many random edits, which have to go together whatever they are.

mod common;

use {
    common::{
        Desk, FILE, Random, Touching, are_joined, assert_same, at, blank, dot, entry, id,
        is_unclear, label, line, load, locked, marker, nets, resistor, saved, torn, wire,
    },
    cva_kicad_common::{Point, Uuid},
    cva_kicad_edit::{Command, Edit, NewItem, Rejection, Turn},
    cva_kicad_schematic::{Item, LabelKind, LineKind, Mirror},
    std::{
        env,
        sync::{
            Arc,
            atomic::{AtomicU64, AtomicUsize, Ordering},
        },
        thread,
    },
};

/// Small enough that much is in the same place.
const SIZE: i32 = 12;

fn start() -> Vec<String> {
    vec![
        resistor(1, 5, 0),
        resistor(2, 5, 5),
        resistor(3, 5, 10),
        wire(4, [0, 0, 0, 5]),
        wire(5, [0, 5, 0, 10]),
        dot(6, 0, 5),
        wire(7, [10, 0, 12, 0]),
        wire(8, [12, 0, 12, 10]),
        wire(9, [10, 10, 12, 10]),
    ]
}

/// The same, for some seeds with groups, one of which is in another. For some, one is locked.
fn start_with_groups(seed: u64) -> Vec<String> {
    let group = |number: u32, members: &[u128]| {
        let members: Vec<String> = members.iter().map(|&n| format!(r#""{}""#, id(n))).collect();
        let members = members.join(" ");
        format!(r#"(group "G" (uuid "{}") (members {members}))"#, id(number.into()))
    };
    let mut items = start();
    if !seed.is_multiple_of(3) {
        let last = group(22, &[3, 9]);
        items.extend([group(20, &[1, 4, 6]), group(21, &[20, 2, 7])]);
        items.push(if has_locked(seed) { locked(last) } else { last });
    }
    items
}

fn has_locked(seed: u64) -> bool {
    seed % 3 == 2
}

fn some_items(desk: &Desk, random: &mut Random) -> Vec<Uuid> {
    let ids: Vec<Uuid> = desk.items().iter().filter_map(|item| item.uuid().copied()).collect();
    (0..random.within(1, 3)).filter_map(|_| random.pick(&ids).copied()).collect()
}

fn random_edit(desk: &Desk, random: &mut Random, number: u32) -> Edit {
    let mut place = || at(random.within(0, SIZE), random.within(0, SIZE));
    let (a, b) = (place(), place());
    let new = id((1 << 90) + u128::from(number));
    match random.within(0, 15) {
        0..4 => {
            // Mostly horizontal or vertical.
            let end = match random.within(0, 4) {
                0 | 1 => Point::new(a.x, b.y),
                2 | 3 => Point::new(b.x, a.y),
                _ => b,
            };
            let kind = if random.within(0, 5) == 0 { LineKind::Bus } else { LineKind::Wire };
            Edit::Add { items: vec![NewItem::Line { id: new, kind, start: a, end }] }
        }
        4 => Edit::Add { items: vec![NewItem::Junction { id: new, position: a }] },
        5 => Edit::Add { items: vec![NewItem::NoConnect { id: new, position: a }] },
        6 => Edit::Delete { items: some_items(desk, random) },
        7 => {
            let value = (random.within(0, 2) > 0).then(|| number.to_string());
            let name = if random.within(0, 1) == 0 { "Value" } else { "Note" }.to_owned();
            Edit::SetField { item: id(random.within(1, 3) as u128), name, value }
        }
        8 => {
            let turns = [Turn::Left, Turn::Right, Turn::Sideways, Turn::UpsideDown];
            let turn = turns[random.within(0, 3) as usize];
            Edit::Turn { items: some_items(desk, random), turn }
        }
        9 => {
            let kinds = [LabelKind::Local, LabelKind::Global, LabelKind::Hierarchical];
            let kind = kinds[random.within(0, 2) as usize];
            let rotation = random.within(0, 3) * 90;
            let label =
                NewItem::Label { id: new, kind, text: "A".to_owned(), position: a, rotation };
            Edit::Add { items: vec![label] }
        }
        10 => {
            // Some have the same name, but are different.
            let mut definition = desk.document.project().schematics[FILE].lib_symbols[0].clone();
            definition.name = format!("Lib:{}", random.within(0, 1));
            definition.in_bom = random.within(0, 1) == 0;
            let (definition, unit) = (Arc::new(definition), 1);
            let mirror = [Mirror::None, Mirror::X, Mirror::Y][random.within(0, 2) as usize];
            let rotation = random.within(0, 3) * 90;
            let symbol =
                NewItem::Symbol { id: new, definition, unit, position: a, rotation, mirror };
            Edit::Add { items: vec![symbol] }
        }
        _ => {
            let by = at(random.within(-3, 3), random.within(-3, 3));
            let items = some_items(desk, random);
            Edit::Move { items, by, keep_connected: random.within(0, 3) > 0 }
        }
    }
}

/// Runs a test with many seeds, or with as many as `EDIT_SEEDS` says.
fn for_seeds(count: u64, test: impl Fn(u64) + Sync) {
    let count = env::var("EDIT_SEEDS").ok().and_then(|count| count.parse().ok()).unwrap_or(count);
    let next = AtomicU64::new(0);
    thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let seed = next.fetch_add(1, Ordering::Relaxed);
                    if seed >= count {
                        break;
                    }
                    test(seed);
                }
            });
        }
    });
}

/// Whether everything is as tidy as it can be, and not only what was near an edit.
#[track_caller]
fn check_tidy(desk: &Desk, seed: u64) {
    if has_locked(seed) {
        // Then not everything can be moved.
        return;
    }
    let mut other = Desk::with(desk.document.clone());
    other.first_id <<= 1;
    let items = other.items().iter().filter_map(|item| item.uuid().copied()).collect();
    other.edit(Edit::Move { items, by: at(1, 0), keep_connected: false });
    let back = |lines: Vec<[i32; 4]>| -> Vec<[i32; 4]> {
        lines.into_iter().map(|[a, b, c, d]| [a - 1, b, c - 1, d]).collect()
    };
    for kind in [LineKind::Wire, LineKind::Bus] {
        assert_eq!(back(other.lines(kind)), desk.lines(kind), "{seed}");
    }
    let dots: Vec<_> = other.dots().into_iter().map(|[x, y]| [x - 1, y]).collect();
    assert_eq!(dots, desk.dots(), "{seed}");
}

#[test]
fn all_edits_of_one_person_can_be_undone() {
    for_seeds(30, |seed| {
        let mut random = Random(seed);
        let mut desk = Desk::new(&start_with_groups(seed));
        let mut states = vec![desk.saved()];
        for number in 0..40 {
            let edit = random_edit(&desk, &mut random, number);
            let before = desk.saved();
            match desk.try_edit(edit) {
                Ok(applied) if !applied.files.is_empty() => states.push(desk.saved()),
                _ => assert_same(&desk.saved(), &before),
            }
            check_tidy(&desk, seed);
        }
        for state in states.iter().rev().skip(1) {
            desk.undo();
            assert_same(&desk.saved(), state);
        }
        for state in &states[1..] {
            desk.redo();
            assert_same(&desk.saved(), state);
        }
    });
}

#[test]
fn the_same_commands_lead_to_the_same_document() {
    let changed_since = AtomicUsize::new(0);
    for_seeds(30, |seed| {
        let mut random = Random(seed);
        let mut desk = Desk::new(&start_with_groups(seed));
        for number in 0..80 {
            let author = random.within(1, 3) as u128;
            let command = match random.within(0, 32) {
                0..10 => Command::Undo,
                10..15 => Command::Redo,
                15 => Command::Forget,
                16 | 17 => Command::Annotate { sheet: None, reset: random.within(0, 2) == 0 },
                _ => {
                    let edit = random_edit(&desk, &mut random, number);
                    Command::Edit { sheet: desk.sheet.clone(), edit }
                }
            };
            let before = desk.saved();
            match desk.give(author, command) {
                Ok(_) => {}
                Err(error) => {
                    if matches!(error, Rejection::ChangedSince(_)) {
                        changed_since.fetch_add(1, Ordering::Relaxed);
                    }
                    assert_same(&desk.saved(), &before);
                }
            }
            check_tidy(&desk, seed);
        }

        // Some of the commands arrive several times.
        let mut again = load(&start_with_groups(seed), &[]);
        for (index, request) in desk.log.iter().enumerate() {
            let outcome = again.apply(request);
            let earlier = &desk.log[(random.next() % (index as u64 + 1)) as usize];
            let _ = again.apply(earlier);
            assert_eq!(again.apply(request), outcome);
        }
        assert_eq!(again.project(), desk.document.project(), "{seed}");
        assert_eq!(again.revision(), desk.document.revision());
        assert_same(&saved(&again), &desk.saved());
    });
    // This has to happen for the test to mean something.
    assert!(changed_since.into_inner() > 10);
}

/// Wires, buses, and what connects to them, all close together.
fn tangle(random: &mut Random) -> Vec<String> {
    let mut items = Vec::new();
    // On fewer places, more things meet.
    let size = random.within(2, 4);
    for number in 1..=random.within(4, 9) as u32 {
        let [a, b, c] = [0; 3].map(|_| random.within(0, size) * 2);
        let kind = if random.within(0, 1) == 0 { "wire" } else { "bus" };
        items.push(match random.within(0, 11) {
            0..3 if b != c => line(kind, number, [b, a, c, a]),
            3..6 if b != c => line(kind, number, [a, b, a, c]),
            6 if b != c => line(kind, number, [b, b, c, c]),
            7 => label(number, "A", a, b),
            8 => entry(number, a, b),
            9 => resistor(number, a, b),
            10 => marker(number, a, b),
            11 => blank(number, a, b),
            _ => dot(number, a, b),
        });
    }
    items
}

/// With far more seeds, this finds places where two wires in one line come to end on one that
/// crosses them. As in KiCad, these are one wire then, which is not connected to the other.
#[test]
fn wires_and_buses_stay_connected_where_they_meet() {
    for_seeds(3_000, |seed| {
        let mut random = Random(seed);
        let mut desk = Desk::new(&tangle(&mut random));
        let mut before = Touching::new(desk.items());
        // How the editor leaves it, with the dots that belong there. Files can be otherwise, but
        // in some, wires that end where others cross are one wire that only crosses these.
        let mut tidy = Desk::with(desk.document.clone());
        let items = tidy.items().iter().filter_map(|item| item.uuid().copied()).collect();
        tidy.edit(Edit::Move { items, by: at(2, 2), keep_connected: false });
        let tidied = Touching::new(tidy.items());
        if is_unclear(tidy.items()) || !before.torn(&tidied).is_empty() {
            return;
        }
        if seed % 2 == 0 {
            (desk, before) = (tidy, tidied);
        }
        let items = some_items(&desk, &mut random);
        // Labels can be moved off a wire, but what they joined stays so.
        let labels = desk.items().iter().filter(|item| matches!(item, Item::Label(_)));
        let labels = labels.filter_map(|item| item.uuid().copied());
        let moved_off: Vec<Uuid> = labels.filter(|label| items.contains(label)).collect();
        before = before.without(&moved_off);
        let by = at(random.within(-3, 3) * 2, random.within(-3, 3) * 2);
        let edit = Edit::Move { items, by, keep_connected: true };
        let shown = format!("{seed}: {edit:?} of {:#?}", desk.shown());
        desk.edit(edit);
        if is_unclear(desk.items()) {
            return;
        }
        let torn = before.torn(&Touching::new(desk.items()));
        assert!(torn.is_empty(), "{shown}: {torn:#?}, now {:#?}", desk.shown());
    });
}

#[test]
fn what_is_dragged_away_joins_nothing() {
    for_seeds(3_000, |seed| {
        let mut random = Random(seed);
        let kind = |random: &mut Random| if random.within(0, 1) == 0 { "wire" } else { "bus" };
        let mut number = 0;
        let mut items = Vec::new();
        // One or two in a row, others across it, and more where these meet.
        let row = random.within(1, 2) as u32;
        while number < row + 6 {
            number += 1;
            let x = random.within(0, 4) * 2;
            items.push(match random.within(0, 8) {
                _ if number <= row => line(kind(&mut random), number, [x.min(4), 0, x.max(6), 0]),
                0..4 => {
                    let ends = [random.within(-1, 0) * 4, random.within(1, 2) * 4];
                    line(kind(&mut random), number, [x, ends[0], x, ends[1]])
                }
                4 => entry(number, x, 0),
                5 => label(number, "A", x, 0),
                6 => resistor(number, x - 5, 0),
                7 => label(number, "A[0..7]", x, 0),
                _ => dot(number, x, 0),
            });
        }
        let mut desk = Desk::new(&items);
        // This only tidies the sheet.
        let items = desk.items().iter().filter_map(|item| item.uuid().copied()).collect();
        desk.edit(Edit::Move { items, by: at(0, 2), keep_connected: false });
        if is_unclear(desk.items()) {
            return;
        }
        let before = Touching::new(desk.items());
        // Farther than anything else is.
        let by = at(0, [-17, 17][random.within(0, 1) as usize]);
        let items = (1..=row).filter(|_| random.within(0, 2) > 0).map(|n| id(n.into()));
        let items = items.filter(|&n| desk.items().iter().any(|item| item.uuid() == Some(&n)));
        let edit = Edit::Move { items: items.collect(), by, keep_connected: true };
        let shown = format!("{seed}: {edit:?} of {:#?}", desk.shown());
        desk.edit(edit);
        let joined = before.joined(&Touching::new(desk.items()));
        assert!(joined.is_empty(), "{shown}: {joined:#?}, now {:#?}", desk.shown());
    });
}

#[test]
fn what_is_dragged_stays_connected() {
    for_seeds(300, |seed| {
        let mut random = Random(seed);
        let has_labels = seed % 2 == 0;
        let mut items = start();
        if has_labels {
            items.extend([label(11, "A", 0, 3), label(12, "B", 11, 0)]);
        } else {
            // Wires can touch these, but do not connect to them.
            items.push(line("bus", 14, [2, 3, 2, 12]));
            items.push(line("bus", 15, [2, 3, 12, 3]));
        }
        // Others have to stay where they are, whatever happens around them.
        for item in &mut items {
            if seed % 3 == 0 && random.within(0, 4) == 0 {
                *item = locked(std::mem::take(item));
            }
        }
        let mut desk = Desk::new(&items);
        for _ in 0..8 {
            let (before, touching) = (nets(desk.document.project()), Touching::new(desk.items()));
            // Labels can be moved off a wire, so those are left out.
            let mut items: Vec<Uuid> = some_items(&desk, &mut random);
            items.retain(|item| !(11..13).any(|label| id(label) == *item));
            let by = at(random.within(-9, 9), random.within(-9, 9));
            let edit = Edit::Move { items, by, keep_connected: true };
            let shown = format!("{seed}: {edit:?} of {:?} {:?}", desk.wires(), desk.dots());
            if desk.try_edit(edit).is_ok() {
                let after = nets(desk.document.project());
                let mut torn = touching.torn(&Touching::new(desk.items()));
                // Of two names, one may be lost, along with what it connected.
                if has_labels && !are_joined(&before, &after) {
                    torn.extend(self::torn(&before, &after));
                }
                assert!(torn.is_empty(), "{shown}: {torn:#?}, now {:?}", desk.wires());
            }
        }
        // There are still the same symbols.
        assert_eq!(desk.items().iter().filter(|i| matches!(i, Item::Symbol(_))).count(), 3);
    });
}
