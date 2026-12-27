//! Tests against the projects in a KiCad source checkout.
//!
//! KiCad's files are GPL-licensed, so they are not copied into this repository. Point
//! `KICAD_SOURCE_DIR` at a KiCad checkout (it defaults to a `kicad` directory next to this
//! workspace). These tests are skipped, with a message, when it cannot be found.

mod common;

use {
    common::{Desk, Random, Touching, are_joined, assert_same, at, id, nets, saved, torn_items},
    cva_kicad_common::{Point, SchCoord, Uuid},
    cva_kicad_edit::{Command, Document, Edit, Request},
    cva_kicad_project::{DirectoryFiles, LoadOptions, Project},
    cva_kicad_schematic::{InstancePath, Item, Line, LineKind, Schematic},
    std::{
        collections::BTreeSet,
        env, fs,
        path::{Path, PathBuf},
        sync::{
            Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        thread,
    },
};

const SEARCH_DIRS: &[&str] = &["qa/data", "demos"];

/// How many failures are described.
const MAX_SHOWN: usize = 15;

fn kicad_dir() -> Option<PathBuf> {
    let dir = match env::var_os("KICAD_SOURCE_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../kicad"),
    };

    if dir.join("qa/data").is_dir() {
        Some(dir)
    } else {
        eprintln!("skipping: no KiCad checkout at {} (set KICAD_SOURCE_DIR)", dir.display());
        None
    }
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    entries.sort();

    for path in entries {
        if path.is_dir() {
            collect(&path, out);
        } else if path.extension().is_some_and(|e| e == "kicad_pro") {
            out.push(path);
        }
    }
}

/// Runs a test with each project that can be read and written and has schematics, along with a name
/// to show.
fn for_each_project(test: impl Fn(&str, Project) + Sync) {
    let Some(kicad) = kicad_dir() else { return };
    let mut paths = Vec::new();
    for dir in SEARCH_DIRS {
        collect(&kicad.join(dir), &mut paths);
    }
    let options = LoadOptions::default().lenient(true);
    let load = |path: &PathBuf| {
        let files = DirectoryFiles::new(path.parent()?);
        let project = Project::load(&files, path.file_name()?.to_str()?, &options).ok()?;
        let is_writable = project.schematics.values().all(|s| s.check_writable().is_ok());
        (is_writable && !project.schematics.is_empty()).then_some(project)
    };
    let next = AtomicUsize::new(0);
    thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let shown = path.strip_prefix(&kicad).unwrap_or(path).display().to_string();
                    if let Some(project) = load(path) {
                        test(&shown, project);
                    }
                }
            });
        }
    });
}

/// The first use of each file that is there.
fn sheets(project: &Project) -> Vec<(String, InstancePath)> {
    let mut seen = BTreeSet::new();
    let there = project.hierarchy.iter().filter(|s| project.schematics.contains_key(&s.file));
    let first = there.filter(|sheet| seen.insert(sheet.file.clone()));
    first.map(|sheet| (sheet.file.clone(), InstancePath(sheet.path.0.clone()))).collect()
}

fn all_ids(schematic: &Schematic) -> Vec<Uuid> {
    schematic.items.iter().filter_map(|item| item.uuid().copied()).collect()
}

/// All that connects on a sheet, except symbols.
fn without_pins(desk: &Desk, file: &str) -> Vec<Item> {
    let items = desk.document.project().schematics[file].items.iter();
    items.filter(|item| !matches!(item, Item::Symbol(_))).cloned().collect()
}

/// Whether the middle of a symbol is on a wire.
fn is_on_wire(items: &[Item], symbol: Uuid) -> bool {
    let middle = items.iter().find_map(|item| match item {
        Item::Symbol(found) if found.uuid == symbol => Some(found.position),
        _ => None,
    });
    let Some(middle) = middle else { return false };
    items.iter().any(|item| match item {
        Item::Line(Line { kind: LineKind::Wire, start, end, .. }) => {
            let is_within = |from: SchCoord, to: SchCoord, at: SchCoord| {
                (from.min(to)..=from.max(to)).contains(&at)
            };
            // Slanted wires are rare, and not cut in KiCad's files.
            (start.x == end.x || start.y == end.y)
                && is_within(start.x, end.x, middle.x)
                && is_within(start.y, end.y, middle.y)
        }
        _ => false,
    })
}

/// Wires, buses, and dots, as they would be without a move.
fn connections(schematic: &Schematic, by: Point) -> BTreeSet<(String, Point, Point)> {
    let back = |p: Point| Point::new(p.x - by.x, p.y - by.y);
    let shown = |item: &Item| match item {
        Item::Line(Line { kind, start, end, .. }) if *kind != LineKind::Graphic => {
            let (start, end) = (back(*start), back(*end));
            Some((format!("{kind:?}"), start.min(end), start.max(end)))
        }
        Item::Junction(dot) => Some(("Dot".to_owned(), back(dot.position), back(dot.position))),
        _ => None,
    };
    schematic.items.iter().filter_map(shown).collect()
}

/// KiCad tidies wires as we do, so there is nothing to tidy in what it has saved. Files that were
/// not saved after the last change to its rules, or not by KiCad, can differ.
#[test]
fn sheets_that_kicad_saved_are_tidy() {
    let (tidy, untidy) = (AtomicUsize::new(0), Mutex::new(Vec::new()));
    for_each_project(|shown, project| {
        let sheets = sheets(&project);
        let mut document = Document::new(project);
        for (index, (file, sheet)) in sheets.into_iter().enumerate() {
            let schematic = &document.project().schematics[&file];
            let before = connections(schematic, Point::ORIGIN);
            let by = Point::new(SchCoord(12_700), SchCoord(25_400));
            let edit = Edit::Move { items: all_ids(schematic), by, keep_connected: false };
            let command = Command::Edit { sheet, edit };
            let request = Request { id: id(index as u128 + 1), author: id(1), command };
            // Locked items cannot be moved.
            if document.apply(&request).is_err() {
                continue;
            }
            let after = connections(&document.project().schematics[&file], by);
            if before == after {
                tidy.fetch_add(1, Ordering::Relaxed);
            } else {
                let gone = before.difference(&after).take(3).collect::<Vec<_>>();
                let new = after.difference(&before).take(3).collect::<Vec<_>>();
                untidy.lock().unwrap().push(format!("{shown} {file}: gone {gone:?}, new {new:?}"));
            }
        }
    });
    let (tidy, untidy) = (tidy.into_inner(), untidy.into_inner().unwrap());
    println!("{tidy} sheets of KiCad are tidy, {} are not", untidy.len());
    for line in untidy.iter().take(MAX_SHOWN) {
        println!("{line}");
    }
    assert!(untidy.len() * 10 <= tidy, "too many are not tidy");
}

/// Dragging symbols and wires leaves all pins connected that were, and undo leads back.
#[test]
fn what_is_dragged_stays_connected() {
    let failures = Mutex::new(Vec::new());
    let (count, joined, rejected) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
    let cut = AtomicUsize::new(0);
    for_each_project(|shown, project| {
        let mut random = Random(shown.bytes().map(u64::from).sum());
        let sheets = sheets(&project);
        let mut desk = Desk::with(Document::new(project));
        let original = saved(&desk.document);
        let mut before = nets(desk.document.project());
        let mut done = 0;
        for _ in 0..6 {
            let Some((file, sheet)) = random.pick(&sheets).cloned() else { continue };
            desk.sheet = sheet;
            // Labels can be moved off a wire, so those are left out.
            let items = desk.document.project().schematics[&file].items.iter();
            let items = items.filter(|item| !matches!(item, Item::Label(_)));
            let ids: Vec<Uuid> = items.filter_map(|item| item.uuid().copied()).collect();
            let Some(&item) = random.pick(&ids) else { continue };
            let old_items = desk.document.project().schematics[&file].items.clone();
            let touching = Touching::new(&without_pins(&desk, &file));
            // In steps of KiCad's usual grid.
            let by = at(random.within(-20, 20) * 127, random.within(-20, 20) * 127);
            let by = Point::new(SchCoord(by.x.0 / 100), SchCoord(by.y.0 / 100));
            let edit = Edit::Move { items: vec![item], by, keep_connected: true };
            match desk.try_edit(edit) {
                Ok(applied) if applied.files.is_empty() => continue,
                Ok(_) => done += 1,
                Err(_) => {
                    rejected.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
            }
            let after = nets(desk.document.project());
            // A symbol with two pins on a wire is put into it, which is meant to separate things.
            let new_items = &desk.document.project().schematics[&file].items;
            let moved = new_items.iter().find(|new| new.uuid() == Some(&item)).cloned();
            let with_moved = old_items.into_iter().map(|old| match &moved {
                Some(moved) if old.uuid() == Some(&item) => moved.clone(),
                _ => old,
            });
            if is_on_wire(&with_moved.collect::<Vec<_>>(), item) && !is_on_wire(new_items, item) {
                cut.fetch_add(1, Ordering::Relaxed);
                before = after;
                continue;
            }
            // The netlist leaves out what has no pin, such as most buses.
            let torn = touching.torn(&Touching::new(&without_pins(&desk, &file)));
            if !torn.is_empty() {
                let failure = format!("{shown} {file}: {item} by {by:?}: {} (wires)", torn[0]);
                failures.lock().unwrap().push(failure);
            }
            let torn = torn_items(&before, &after);
            // If nets with names become one, only one of the names stays, and what was connected by
            // the other is not any longer.
            if are_joined(&before, &after) {
                joined.fetch_add(1, Ordering::Relaxed);
            } else if !torn.is_empty() {
                let failure = format!("{shown} {file}: {item} by {by:?}: {}", torn[0]);
                failures.lock().unwrap().push(failure);
            }
            before = after;
        }
        for _ in 0..done {
            desk.undo();
        }
        assert_same(&saved(&desk.document), &original);
        count.fetch_add(done, Ordering::Relaxed);
    });
    let failures = failures.into_inner().unwrap();
    let (count, joined, rejected) =
        (count.into_inner(), joined.into_inner(), rejected.into_inner());
    println!(
        "dragged {count} things on sheets of KiCad, {joined} to others, {} into wires; {rejected} \
         are locked",
        cut.into_inner()
    );
    let shown = failures.iter().take(MAX_SHOWN).cloned().collect::<Vec<_>>().join("\n");
    assert!(failures.is_empty(), "{} tore something:\n{shown}", failures.len());
}
