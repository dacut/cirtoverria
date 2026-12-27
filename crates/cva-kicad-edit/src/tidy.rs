//! Tidying wires after a change, by the same rules as KiCad's editor: wires in one line are one
//! wire, unless something else connects where they meet, and there is a dot, at which all wires
//! end, wherever three or more things connect.

use {
    crate::{
        Rejection,
        editor::{Editor, Part},
        geometry::{Direction, opposite},
        wires::{Contact, Points, Style, Wires},
    },
    cva_kicad_common::{Point, Uuid},
    cva_kicad_net_name::is_bus_label,
    cva_kicad_schematic::{Item, Junction, LabelKind, Line, LineKind},
    std::{
        cell::OnceCell,
        collections::{BTreeMap, BTreeSet},
        hash::{DefaultHasher, Hash as _, Hasher as _},
        rc::Rc,
    },
};

/// What is at a point besides wires.
#[derive(Default)]
struct Spot {
    /// How many symbols and sheets have a pin there.
    pins: usize,
    entries: usize,

    /// Whether there is a label for a wire, or one for a bus.
    has_wire_label: bool,
    has_bus_label: bool,
    dots: Vec<Uuid>,
}

/// What connects at a point, for wires or for buses.
#[derive(Default)]
struct Exits {
    /// The directions in which wires leave.
    directions: BTreeSet<Direction>,

    /// How many of these wires end there, up to three.
    ends: usize,
}

/// The kinds that connect.
const KINDS: [LineKind; 2] = [LineKind::Wire, LineKind::Bus];

struct Tidier<'e, 'a> {
    editor: &'e mut Editor<'a>,
    wires: Wires,
    spots: BTreeMap<Point, Spot>,
}

/// Tidies the wires around what has changed. The rest of the sheet stays as it is.
pub(crate) fn tidy(editor: &mut Editor<'_>) -> Result<(), Rejection> {
    // What follows looks at the whole sheet, which fields and texts do not need.
    if editor.touched_points.is_empty() && editor.touched_segments.is_empty() {
        return Ok(());
    }
    for id in editor.touched_lines.clone() {
        if editor.line(id).is_some_and(|line| line.start == line.end) {
            editor.start_step();
            editor.remove(id)?;
        }
    }

    let mut spots: BTreeMap<Point, Spot> = BTreeMap::new();
    let mut points = Points::default();
    for item in editor.items() {
        // One item can have several pins in the same place.
        let at: BTreeSet<Point> = editor.definitions.connection_points(item).into_iter().collect();
        for point in at {
            points.insert(point);
            let spot = spots.entry(point).or_default();
            match item {
                Item::Symbol(_) | Item::Sheet(_) => spot.pins += 1,
                Item::BusEntry(_) => spot.entries += 1,
                Item::Label(label) => match label.kind {
                    LabelKind::Directive => {}
                    // As in KiCad, by the text as it is, whatever its variables stand for.
                    LabelKind::Local if is_bus_label(&label.text) => spot.has_bus_label = true,
                    _ => spot.has_wire_label = true,
                },
                Item::Junction(dot) => spot.dots.push(dot.uuid),
                _ => {}
            }
        }
    }
    let mut wires = Wires::new(std::iter::empty(), Rc::new(points));
    for item in editor.items() {
        if let Item::Line(line) = item {
            wires.insert(line, style(editor, line));
        }
    }
    let mut tidier = Tidier { editor, wires, spots };

    let mut near = tidier.editor.touched_points.clone();
    near.extend(tidier.wires.points.on_any(tidier.editor.touched_segments.iter().copied()));
    for &point in &near {
        tidier.remove_dots(point)?;
    }
    // Where a wire ends on others, it is connected to them. If it also covers one, that would be
    // lost when the two become one.
    let mut lines = tidier.editor.touched_lines.clone();
    for &point in near.difference(&tidier.editor.loosened_points.clone()) {
        if tidier.put_dot(point)? {
            // They are only split once those that cover each other are one, or else there could be
            // very many parts.
            let through = KINDS.into_iter().flat_map(|kind| tidier.wires.through((point, kind)));
            lines.extend(through.map(|(_, id)| id));
        }
    }
    let contacts = near.iter().flat_map(|&point| KINDS.map(|kind| (point, kind)));
    lines.extend(contacts.flat_map(|contact| tidier.wires.ending_at(contact)).map(|(_, id)| id));
    let mut merged = Vec::new();
    for id in lines {
        merged.extend(tidier.merge(id, &near)?);
    }
    near.extend(tidier.wires.points.on_any(merged));
    for point in near {
        tidier.join(point)?;
    }
    Ok(())
}

impl Tidier<'_, '_> {
    /// Removes the dots at a point that join nothing, and all but one of those that do.
    fn remove_dots(&mut self, point: Point) -> Result<(), Rejection> {
        let is_needed = self.needs_dot(point, true);
        let Some(spot) = self.spots.get_mut(&point) else { return Ok(()) };
        let mut kept = Vec::new();
        for id in std::mem::take(&mut spot.dots) {
            let is_wanted = is_needed && kept.is_empty();
            if is_wanted || self.editor.is_locked(id) {
                kept.push(id);
            } else {
                self.editor.start_step();
                self.editor.remove(id)?;
            }
        }
        spot.dots = kept;
        Ok(())
    }

    /// Whether a dot belongs at a point. Wires that only cross are not connected; with
    /// `joins_crossings`, a dot there is allowed, as somebody may have put it there to join them.
    fn needs_dot(&self, point: Point, joins_crossings: bool) -> bool {
        let entries = self.spots.get(&point).map_or(0, |spot| spot.entries);
        let (wire_count, bus_count, buses) = self.count(point, joins_crossings);
        if entries == 0 {
            return wire_count >= 3 || bus_count >= 3;
        }
        // Where an entry leads from a bus to a wire, they are connected without a dot. Neither has
        // one where several entries meet.
        (wire_count > 2 && bus_count == 1)
            || (buses.directions.len() >= 3 && (buses.ends > 0 || joins_crossings))
    }

    /// Whether three or more things connect at a point, with or without a dot. This keeps apart
    /// wires that could be one, such as the parts of a bus on both sides of an entry.
    fn is_busy(&self, point: Point) -> bool {
        // Where many meet, this is asked for each of them, so it should not look at all others.
        if KINDS.iter().any(|&kind| self.wires.exits_of_ends((point, kind)).nth(2).is_some()) {
            return true;
        }
        let (wire_count, bus_count, _) = self.count(point, false);
        wire_count >= 3 || bus_count >= 3
    }

    /// How many things connect to wires and to buses at a point, and what the buses there do.
    fn count(&self, point: Point, joins_crossings: bool) -> (usize, usize, Exits) {
        let none = Spot::default();
        let spot = self.spots.get(&point).unwrap_or(&none);
        let wires = self.exits(point, spot, LineKind::Wire, joins_crossings);
        let buses = self.exits(point, spot, LineKind::Bus, joins_crossings);
        // A pin counts as one more thing that a wire connects to, and an entry as one for both.
        let wire_count = wires.directions.len() + spot.pins + spot.entries;
        (wire_count, buses.directions.len() + spot.entries, buses)
    }

    /// The directions in which wires or buses leave a point where something connects.
    fn exits(&self, point: Point, spot: &Spot, kind: LineKind, joins_crossings: bool) -> Exits {
        let contact: Contact = (point, kind);
        // It does not matter whether there are more than three.
        let ends: Vec<(Direction, Uuid)> = self.wires.ending_at(contact).take(3).collect();
        let mut ends_here = ends.len();
        // Two that could as well be one do not end there.
        if let [(a, first), (b, second)] = ends[..]
            && spot.dots.is_empty()
            && a == opposite(b)
            && self.can_be_one(first, second)
        {
            ends_here = 0;
        }

        // As in KiCad, pins only make wires end, and not buses.
        let has_other = match kind {
            LineKind::Bus => spot.entries > 0 || spot.has_bus_label,
            _ => spot.pins + spot.entries > 0 || spot.has_wire_label,
        };
        let mut directions = BTreeSet::new();
        if ends_here > 0 || has_other || joins_crossings {
            directions.extend(self.wires.exits_of_ends(contact));
            directions.extend(self.wires.exits_of_others(contact));
        }
        Exits { directions, ends: ends_here }
    }

    /// Whether two wires differ in nothing but where they are.
    fn can_be_one(&self, first: Uuid, second: Uuid) -> bool {
        let (Some(a), Some(b)) = (self.editor.line(first), self.editor.line(second)) else {
            return false;
        };
        !self.editor.is_locked(first)
            && !self.editor.is_locked(second)
            && (a.kind, a.stroke) == (b.kind, b.stroke)
            && a.custom_properties == b.custom_properties
            && self.editor.group_of(first) == self.editor.group_of(second)
    }

    /// Makes a wire one with others in the same line that it touches or covers. Returns where that
    /// is, if there are any.
    ///
    /// What is connected at the points that are `known` was found out before. It would not be the
    /// same once some of the wires there are one, and then it would matter which are the first.
    fn merge(
        &mut self,
        id: Uuid,
        known: &BTreeSet<Point>,
    ) -> Result<Option<(Point, Point)>, Rejection> {
        let mut merged = None;
        let mut id = id;
        while let Some(line) = self.editor.line(id).cloned() {
            let Some((other, start, end)) = self.find_mergeable(&line) else { break };
            // Where one that is covered ends on others, they are connected, and have to stay so.
            let ends = self.editor.line(other).map(|other| [other.start, other.end]);
            let ends = ends.into_iter().flatten().chain([line.start, line.end]);
            for point in ends.filter(|&point| start < point && point < end) {
                if !known.contains(&point) {
                    self.put_dot(point)?;
                }
            }
            // The one that was there first stays, since others may be working with it.
            let is_older = self.editor.place_of(id) < self.editor.place_of(other);
            let (kept, gone) = if is_older { (id, other) } else { (other, id) };
            self.take_out(gone);
            self.editor.start_step();
            self.editor.remove(gone)?;
            self.set_ends(kept, start, end)?;
            id = kept;
            merged = Some((start, end));
        }
        Ok(merged)
    }

    /// A wire that can be one with `line`, and the ends of both together.
    fn find_mergeable(&self, line: &Line) -> Option<(Uuid, Point, Point)> {
        let (start, end) = (line.start.min(line.end), line.start.max(line.end));
        let found = style(self.editor, line).into_iter();
        let found = found.flat_map(|style| self.wires.like(line, style));
        // Many can touch it at the same end.
        let busy: [OnceCell<bool>; 2] = Default::default();
        let is_busy = |at: Point| *busy[usize::from(at == end)].get_or_init(|| self.is_busy(at));
        found.filter(|&id| id != line.uuid).find_map(|id| {
            let other = self.editor.line(id)?;
            let (first, last) = (other.start.min(other.end), other.start.max(other.end));
            let (from, to) = (start.max(first), end.min(last));
            // They only touch if this is one point, which is an end of both.
            let is_loose = || self.editor.loosened_points.contains(&from);
            let is_apart = || from > to || (from == to && !is_loose() && is_busy(from));
            (self.can_be_one(line.uuid, id) && !is_apart())
                .then(|| (id, start.min(first), end.max(last)))
        })
    }

    /// Makes a wire reach from the first of two points to the second, without turning it around.
    fn set_ends(&mut self, id: Uuid, start: Point, end: Point) -> Result<(), Rejection> {
        let Some(line) = self.editor.line(id).cloned() else { return Ok(()) };
        let (start, end) = if line.start <= line.end { (start, end) } else { (end, start) };
        self.take_out(id);
        for (part, from, to) in [(Part::Start, line.start, start), (Part::End, line.end, end)] {
            self.editor.shift_from(id, part, from, to)?;
        }
        self.put_in(id);
        Ok(())
    }

    /// Forgets where a wire is, before it changes.
    fn take_out(&mut self, id: Uuid) {
        if let Some(line) = self.editor.line(id) {
            self.wires.remove(line, style(self.editor, line));
        }
    }

    fn put_in(&mut self, id: Uuid) {
        if let Some(line) = self.editor.line(id) {
            self.wires.insert(line, style(self.editor, line));
        }
    }

    fn has_dot(&self, point: Point) -> bool {
        self.spots.get(&point).is_some_and(|spot| !spot.dots.is_empty())
    }

    /// Puts a dot at a point if one belongs there. Returns whether there is one.
    fn put_dot(&mut self, point: Point) -> Result<bool, Rejection> {
        if self.has_dot(point) {
            return Ok(true);
        }
        if !self.needs_dot(point, false) {
            return Ok(false);
        }
        self.editor.start_step();
        let id = self.editor.new_id()?;
        let dot = Junction { position: point, uuid: id, ..Junction::default() };
        self.editor.add(Item::Junction(dot))?;
        self.spots.entry(point).or_default().dots.push(id);
        Ok(true)
    }

    /// Puts a dot at a point if one belongs there, and makes all wires end at a dot.
    fn join(&mut self, point: Point) -> Result<(), Rejection> {
        if !self.put_dot(point)? {
            return Ok(());
        }
        let through = KINDS.into_iter().flat_map(|kind| self.wires.through((point, kind)));
        for (_, id) in through.collect::<Vec<_>>() {
            let Some(line) = self.editor.line(id).cloned() else { continue };
            if self.editor.is_locked(id) {
                continue;
            }
            let end = line.end;
            self.editor.start_step();
            self.take_out(id);
            self.editor.shift_from(id, Part::End, end, point)?;
            let rest = self.editor.add_like(&line, point, end)?;
            self.put_in(id);
            self.put_in(rest);
        }
        Ok(())
    }
}

/// The style of a wire, by what [`Tidier::can_be_one`] compares. Locked wires have none.
fn style(editor: &Editor<'_>, line: &Line) -> Option<Style> {
    if editor.is_locked(line.uuid) {
        return None;
    }
    let mut hasher = DefaultHasher::new();
    let color = line.stroke.color.map(|color| {
        // Zero can have a sign, which does not make a difference.
        let opacity = if color.a == 0.0 { 0.0 } else { color.a };
        ([color.r, color.g, color.b], opacity.to_bits())
    });
    (line.kind, line.stroke.width.0, line.stroke.style, color).hash(&mut hasher);
    (editor.group_of(line.uuid), &line.custom_properties.0).hash(&mut hasher);
    Some(hasher.finish())
}
