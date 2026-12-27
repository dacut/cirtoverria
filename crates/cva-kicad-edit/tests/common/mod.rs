//! What the tests share.

#![allow(dead_code, reason = "not every test uses all of it")]

use {
    cva_kicad_common::{Point, SchCoord, Uuid},
    cva_kicad_connectivity::Connectivity,
    cva_kicad_design::{Design, DesignOptions},
    cva_kicad_edit::{Applied, Command, Document, Edit, NewItem, Rejection, Request},
    cva_kicad_net_name::is_bus_label,
    cva_kicad_project::{LoadOptions, MemoryFiles, Project},
    cva_kicad_schematic::{BusEntry, InstancePath, Item, Line, LineKind},
    std::collections::{BTreeMap, BTreeSet},
};

pub const FILE: &str = "demo.kicad_sch";

/// An ID for tests.
pub fn id(number: u128) -> Uuid {
    Uuid(number.to_be_bytes())
}

pub fn at(x: i32, y: i32) -> Point {
    Point::from_mm(x.into(), y.into())
}

pub fn line(kind: &str, number: u32, [x1, y1, x2, y2]: [i32; 4]) -> String {
    format!(r#"({kind} (pts (xy {x1} {y1}) (xy {x2} {y2})) (uuid "{}"))"#, id(number.into()))
}

pub fn wire(number: u32, ends: [i32; 4]) -> String {
    line("wire", number, ends)
}

pub fn locked(item: String) -> String {
    item.replacen("(uuid", "(locked yes) (uuid", 1)
}

pub fn dot(number: u32, x: i32, y: i32) -> String {
    format!(r#"(junction (at {x} {y}) (uuid "{}"))"#, id(number.into()))
}

pub fn label(number: u32, name: &str, x: i32, y: i32) -> String {
    format!(r#"(label "{name}" (at {x} {y} 0) (uuid "{}"))"#, id(number.into()))
}

pub fn entry(number: u32, x: i32, y: i32) -> String {
    format!(r#"(bus_entry (at {x} {y}) (size 2 2) (uuid "{}"))"#, id(number.into()))
}

/// A resistor, with pins 5 mm to the left and right.
pub fn resistor(number: u32, x: i32, y: i32) -> String {
    let id = id(number.into());
    format!(
        r#"(symbol (lib_id "R") (at {x} {y} 0) (unit 1) (uuid "{id}")
            (property "Reference" "R{number}" (at {x} {y} 0))
            (property "Value" "10k" (at {x} {y} 0)))"#
    )
}

/// A symbol with one pin, which connects to nothing.
pub fn blank(number: u32, x: i32, y: i32) -> String {
    resistor(number, x, y).replacen(r#""R""#, r#""N""#, 1)
}

/// A marker for what is left open.
pub fn marker(number: u32, x: i32, y: i32) -> String {
    format!(r#"(no_connect (at {x} {y}) (uuid "{}"))"#, id(number.into()))
}

/// A schematic file with these items.
pub fn sheet(items: &[String]) -> String {
    format!(
        r#"(kicad_sch (version 20261123) (generator "eeschema")
            (uuid "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e") (paper "A4")
            (lib_symbols (symbol "R" (property "Reference" "R") (property "Value" "R")
                (symbol "R_1_1"
                    (pin passive line (at -5 0 0) (length 1) (name "") (number "1"))
                    (pin passive line (at 5 0 180) (length 1) (name "") (number "2"))))
                (symbol "N" (property "Reference" "N") (property "Value" "N")
                    (symbol "N_1_1" (pin no_connect line (at 0 0 0) (length 1)
                        (name "") (number "1")))))
            {} (sheet_instances (path "/" (page "1"))))"#,
        items.join("\n")
    )
}

/// Loads a project whose top sheet has these items, along with other files.
pub fn load(items: &[String], others: &[(&str, String)]) -> Document {
    let mut files = MemoryFiles::new();
    files.insert("demo.kicad_pro", "{}");
    files.insert(FILE, sheet(items));
    for (name, contents) in others {
        files.insert(*name, contents.as_str());
    }
    Document::new(Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap())
}

/// Gives commands to a document, each with an ID of its own.
pub struct Desk {
    pub document: Document,
    pub sheet: InstancePath,
    pub log: Vec<Request>,

    /// The ID of the first command.
    pub first_id: u128,
}

impl Desk {
    pub fn new(items: &[String]) -> Self {
        Self::with(load(items, &[]))
    }

    pub fn with(document: Document) -> Self {
        let sheet = document.project().hierarchy[0].path.clone();
        Self { document, sheet: InstancePath(sheet.0), log: Vec::new(), first_id: 1 << 100 }
    }

    pub fn give(&mut self, author: u128, command: Command) -> Result<Applied, Rejection> {
        let id = id(self.first_id + self.log.len() as u128);
        let request = Request { id, author: self::id(author), command };
        self.log.push(request.clone());
        self.document.apply(&request)
    }

    pub fn try_edit(&mut self, edit: Edit) -> Result<Applied, Rejection> {
        self.edit_by(1, edit)
    }

    pub fn edit_by(&mut self, author: u128, edit: Edit) -> Result<Applied, Rejection> {
        self.give(author, Command::Edit { sheet: self.sheet.clone(), edit })
    }

    pub fn edit(&mut self, edit: Edit) -> &mut Self {
        self.try_edit(edit).unwrap();
        self
    }

    pub fn drag(&mut self, items: &[u32], x: i32, y: i32) -> &mut Self {
        self.edit(shift(items, x, y, true))
    }

    pub fn add_wire(&mut self, number: u32, ends: [i32; 4]) -> &mut Self {
        self.edit(Edit::Add { items: vec![new_line(LineKind::Wire, number, ends)] })
    }

    pub fn delete(&mut self, items: &[u32]) -> &mut Self {
        self.edit(delete(items))
    }

    pub fn undo(&mut self) -> &mut Self {
        self.give(1, Command::Undo).unwrap();
        self
    }

    pub fn redo(&mut self) -> &mut Self {
        self.give(1, Command::Redo).unwrap();
        self
    }

    pub fn items(&self) -> &[Item] {
        &self.document.project().schematics[FILE].items
    }

    pub fn item(&self, number: u32) -> &Item {
        let id = id(number.into());
        self.items().iter().find(|item| item.uuid() == Some(&id)).unwrap()
    }

    /// Where lines of a kind are, sorted.
    pub fn lines(&self, kind: LineKind) -> Vec<[i32; 4]> {
        let lines = self.items().iter().filter_map(|item| match item {
            Item::Line(line) if line.kind == kind => Some(line),
            _ => None,
        });
        let mut found: Vec<[i32; 4]> = lines
            .map(|line| {
                let (start, end) = (line.start.min(line.end), line.start.max(line.end));
                [start.x, start.y, end.x, end.y].map(|c| c.0.div_euclid(10_000))
            })
            .collect();
        found.sort();
        found
    }

    pub fn wires(&self) -> Vec<[i32; 4]> {
        self.lines(LineKind::Wire)
    }

    /// Where dots are, sorted.
    pub fn dots(&self) -> Vec<[i32; 2]> {
        let mut found: Vec<[i32; 2]> = self
            .items()
            .iter()
            .filter_map(|item| match item {
                Item::Junction(dot) => {
                    Some([dot.position.x, dot.position.y].map(|c| c.0.div_euclid(10_000)))
                }
                _ => None,
            })
            .collect();
        found.sort();
        found
    }

    /// What is where, for messages.
    pub fn shown(&self) -> Vec<String> {
        let place = |point: Point| [point.x, point.y].map(|c| c.0.div_euclid(10_000));
        let show = |item: &Item| match item {
            Item::Line(l) => format!("{:?} {:?} {:?}", l.kind, place(l.start), place(l.end)),
            Item::Junction(dot) => format!("dot {:?}", place(dot.position)),
            Item::Label(label) => format!("label {:?}", place(label.position)),
            Item::BusEntry(entry) => format!("entry {:?}", place(entry.position)),
            Item::Symbol(symbol) => format!("symbol {:?}", place(symbol.position)),
            _ => "other".to_owned(),
        };
        let number = |item: &Item| item.uuid().map_or(0, |id| id.0[15]);
        self.items().iter().map(|item| format!("{} {}", number(item), show(item))).collect()
    }

    /// All files, as they would be saved.
    pub fn saved(&self) -> Vec<(String, String)> {
        saved(&self.document)
    }
}

/// Compares files, and shows the lines that differ.
#[track_caller]
pub fn assert_same(left: &[(String, String)], right: &[(String, String)]) {
    for ((name, left), (_, right)) in left.iter().zip(right) {
        let pairs = left.lines().zip(right.lines()).enumerate();
        let differing: Vec<_> = pairs.filter(|(_, (l, r))| l != r).take(12).collect();
        assert!(left == right, "{name}: {differing:#?}");
    }
    assert_eq!(left.len(), right.len());
}

/// The files of a document as text. The order of items does not matter, so they are sorted.
pub fn saved(document: &Document) -> Vec<(String, String)> {
    let mut project = document.project().clone();
    project.schematics.values_mut().for_each(|schematic| schematic.sort_like_kicad());
    project.to_kicad_files().unwrap()
}

/// Numbers that look random, but are the same each time (SplitMix64).
pub struct Random(pub u64);

impl Random {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A number from `first` to `last`.
    pub fn within(&mut self, first: i32, last: i32) -> i32 {
        first + (self.next() % (last - first + 1) as u64) as i32
    }

    pub fn pick<'a, T>(&mut self, list: &'a [T]) -> Option<&'a T> {
        (!list.is_empty()).then(|| &list[(self.next() % list.len() as u64) as usize])
    }
}

/// A pin: the path of its symbol, its number, and which of those with that number it is.
pub type Pin = (InstancePath, String, usize);

/// What is connected in a project.
pub struct Nets {
    /// For each pin, the first of those in the same net.
    pins: BTreeMap<Pin, Pin>,

    /// The nets of all items, by the number of their sheet and their ID.
    items: BTreeMap<(usize, Uuid), usize>,
}

pub fn nets(project: &Project) -> Nets {
    let design = Design::new(project, &DesignOptions::default());
    let connectivity = Connectivity::new(&design);
    let mut nets = Nets { pins: BTreeMap::new(), items: BTreeMap::new() };
    for (index, net) in connectivity.nets.iter().enumerate() {
        nets.items.extend(net.items.iter().map(|item| ((item.sheet, item.uuid), index)));
        let mut pins: Vec<Pin> = Vec::new();
        for pin in &net.pins {
            let path = &design.symbols[pin.symbol].path;
            let is_same = |other: &&Pin| other.0 == *path && other.1 == pin.number;
            let count = pins.iter().filter(is_same).count();
            pins.push((path.clone(), pin.number.clone(), count));
        }
        if let Some(first) = pins.iter().min().cloned() {
            nets.pins.extend(pins.into_iter().map(|pin| (pin, first.clone())));
        }
    }
    nets
}

/// The pins that were connected before, but are not any longer.
pub fn torn(before: &Nets, after: &Nets) -> Vec<String> {
    let is_torn = |(pin, first): &(&Pin, &Pin)| {
        let now = after.pins.get(pin);
        now.is_none() || now != after.pins.get(first)
    };
    let torn = before.pins.iter().filter(is_torn);
    torn.map(|(pin, first)| format!("{pin:?} from {first:?}")).collect()
}

/// The items that were connected before, but are not any longer.
pub fn torn_items(before: &Nets, after: &Nets) -> Vec<String> {
    let mut first = BTreeMap::new();
    let mut torn = Vec::new();
    for (item, net) in &before.items {
        let Some(now) = after.items.get(item) else { continue };
        let (other, there) = *first.entry(net).or_insert((item, now));
        if there != now {
            torn.push(format!("{item:?} from {other:?}"));
        }
    }
    torn
}

/// Whether things are connected that were not before.
pub fn are_joined(before: &Nets, after: &Nets) -> bool {
    let mut origins = BTreeMap::new();
    after.items.iter().any(|(item, net)| {
        let origin = before.items.get(item);
        origin.is_some_and(|origin| origins.entry(net).or_insert(origin) != &origin)
    })
}

pub fn ids(numbers: &[u32]) -> Vec<Uuid> {
    numbers.iter().map(|&number| id(number.into())).collect()
}

pub fn shift(items: &[u32], x: i32, y: i32, keep_connected: bool) -> Edit {
    Edit::Move { items: ids(items), by: at(x, y), keep_connected }
}

pub fn delete(items: &[u32]) -> Edit {
    Edit::Delete { items: ids(items) }
}

pub fn new_line(kind: LineKind, number: u32, [x1, y1, x2, y2]: [i32; 4]) -> NewItem {
    NewItem::Line { id: id(number.into()), kind, start: at(x1, y1), end: at(x2, y2) }
}

pub fn set_field(item: u32, name: &str, value: Option<&str>) -> Edit {
    let (name, value) = (name.to_owned(), value.map(str::to_owned));
    Edit::SetField { item: id(item.into()), name, value }
}

pub fn set_text(item: u32, text: &str) -> Edit {
    Edit::SetText { item: id(item.into()), text: text.to_owned() }
}

/// An item, and which of its ends.
type PartId = (Uuid, usize);

/// What touches in the editor, worked out from where things are and nothing else. The netlist is
/// not enough for this, as it leaves out what has no pin, and counts a symbol's pin on a bus as
/// connected. Each thing has the number of its group, and the kind of what it is on.
pub struct Touching(BTreeMap<PartId, (usize, Option<LineKind>)>);

impl Touching {
    /// For wires, buses, dots, labels, bus entries, markers, [resistors](resistor), and
    /// [symbols that connect to nothing](blank).
    pub fn new(items: &[Item]) -> Self {
        // An item can have two ends that are not connected, and a line has one part.
        let mut points: Vec<(Point, Option<PartId>, &Item)> = Vec::new();
        let mut lines: Vec<&Line> = Vec::new();
        for item in items {
            match item {
                Item::Line(line) => {
                    lines.push(line);
                    points.extend([line.start, line.end].map(|end| (end, None, item)));
                }
                // This joins others, but is no part of what it joins.
                Item::Junction(dot) => points.push((dot.position, None, item)),
                Item::NoConnect(marker) => points.push((marker.position, None, item)),
                Item::Symbol(symbol) if symbol.lib_id == "N" => {
                    points.push((symbol.position, None, item));
                }
                Item::Label(label) => points.push((label.position, Some((label.uuid, 0)), item)),
                Item::BusEntry(entry) => {
                    let ends = ends_of(entry).into_iter().enumerate();
                    points.extend(ends.map(|(n, end)| (end, Some((entry.uuid, n)), item)));
                }
                Item::Symbol(symbol) => points.extend([0, 1].map(|pin| {
                    let to = [-50_000, 50_000][pin];
                    (moved(symbol.position, to, 0), Some((symbol.uuid, pin)), item)
                })),
                _ => {}
            }
        }

        let parts = points.iter().filter_map(|(_, part, _)| *part);
        let parts = parts.chain(lines.iter().map(|line| (line.uuid, 0)));
        let mut groups: BTreeMap<_, _> =
            parts.enumerate().map(|(n, part)| (part, (n, None))).collect();
        for (at, ..) in &points {
            let here = || points.iter().filter(|(point, ..)| point == at);
            let on = |kind| lines.iter().filter(move |l| l.kind == kind && is_on(l, *at));
            let is_there = |kind| on(kind).next().is_some();
            for kind in [LineKind::Wire, LineKind::Bus] {
                let is_for = |item: &Item| match item {
                    Item::Line(line) => line.kind == kind,
                    Item::Junction(_) => true,
                    Item::Symbol(_) => kind == LineKind::Wire,
                    Item::BusEntry(_) => (kind == LineKind::Bus) == is_there(LineKind::Bus),
                    // Without either, they are connected as if there was a wire.
                    Item::Label(label) => {
                        let is_for_bus = is_there(LineKind::Bus)
                            && (!is_there(LineKind::Wire) || is_bus_label(&label.text));
                        (kind == LineKind::Bus) == is_for_bus
                    }
                    _ => false,
                };
                let others = here().filter(|(_, _, item)| is_for(item)).filter_map(|(_, p, _)| *p);
                // Anything that is there joins all wires, and all buses.
                let joined: Vec<_> = others.chain(on(kind).map(|line| (line.uuid, 0))).collect();
                if joined.is_empty() {
                    continue;
                }
                let numbers: Vec<usize> = joined.iter().map(|part| groups[part].0).collect();
                let kind = is_there(kind).then_some(kind);
                joined.iter().for_each(|part| groups.get_mut(part).unwrap().1 = kind);
                for (number, _) in groups.values_mut().filter(|(n, _)| numbers.contains(n)) {
                    *number = numbers[0];
                }
            }
        }
        Self(groups)
    }

    /// Leaves out items, but not what they join.
    pub fn without(mut self, items: &[Uuid]) -> Self {
        self.0.retain(|(id, _), _| !items.contains(id));
        self
    }

    /// What was together with something else, but is not any longer.
    pub fn torn(&self, after: &Self) -> Vec<String> {
        let both = || self.0.iter().filter_map(|(part, old)| Some((part, old, after.0.get(part)?)));
        // What a wire is put on is for that, and does not join buses there any longer.
        let changed = both().filter(|(_, (_, kind), (_, now))| now.is_some() && now != kind);
        let changed: BTreeSet<usize> = changed.map(|(_, (group, _), _)| *group).collect();
        let same = both().filter(|(_, (group, _), _)| !changed.contains(group));
        not_together(same.map(|(part, (group, _), (now, _))| (part, *group, *now)))
    }

    /// What is together with something else, but was not before.
    pub fn joined(&self, after: &Self) -> Vec<String> {
        let both = after.0.iter().filter_map(|(part, now)| Some((part, now, self.0.get(part)?)));
        // Something at both a wire and a bus is for the other if one moves away.
        let same = both.filter(|(_, (_, now), (_, kind))| now == kind);
        not_together(same.map(|(part, (group, _), (before, _))| (part, *group, *before)))
    }
}

/// The parts of a group that are not all in one other group.
fn not_together<'a>(parts: impl Iterator<Item = (&'a PartId, usize, usize)>) -> Vec<String> {
    let mut first = BTreeMap::new();
    let mut found = Vec::new();
    for (part, group, other_group) in parts {
        let (first, first_group) = *first.entry(group).or_insert((part, other_group));
        if first_group != other_group {
            found.push(format!("{part:?} from {first:?}"));
        }
    }
    found
}

/// Whether several wires meet a bus at the end of an entry. KiCad does not allow a dot there, so
/// nothing says whether the wires are connected.
pub fn is_unclear(items: &[Item]) -> bool {
    let lines = || items.iter().filter_map(|i| if let Item::Line(l) = i { Some(l) } else { None });
    let count = |kind, end| lines().filter(|l| l.kind == kind && is_on(l, end)).count();
    items.iter().any(|item| {
        let Item::BusEntry(entry) = item else { return false };
        let mut ends = ends_of(entry).into_iter();
        ends.any(|end| count(LineKind::Wire, end) > 1 && count(LineKind::Bus, end) > 0)
    })
}

fn ends_of(entry: &BusEntry) -> [Point; 2] {
    [entry.position, moved(entry.position, entry.size.x.0, entry.size.y.0)]
}

fn moved(point: Point, x: i32, y: i32) -> Point {
    Point::new(SchCoord(point.x.0 + x), SchCoord(point.y.0 + y))
}

fn is_on(line: &Line, point: Point) -> bool {
    let from_start = |p: Point| [p.x.0 - line.start.x.0, p.y.0 - line.start.y.0].map(i64::from);
    let ([ax, ay], [bx, by]) = (from_start(line.end), from_start(point));
    ax * by == ay * bx && (0..=ax * ax + ay * ay).contains(&(ax * bx + ay * by))
}
