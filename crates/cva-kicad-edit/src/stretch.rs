//! Moving items without taking them off what they are connected to.

use {
    crate::{
        Rejection,
        editor::{Editor, Part},
        geometry::{Carrier, carrier, direction, is_connectable, moved},
        wires::{Contact, Meets, Points, Wires, along_x, along_y},
    },
    cva_kicad_common::{Point, SchCoord, Uuid},
    cva_kicad_net_name::is_bus_label,
    cva_kicad_schematic::{Item, Junction, LabelKind, Line, LineKind},
    std::{
        cell::{OnceCell, RefCell},
        collections::{BTreeMap, BTreeSet, HashMap, HashSet, hash_map::Entry},
        ops::Bound,
        rc::Rc,
    },
};

/// What is at the connection points of a sheet. This also has the points of pins that connect to
/// nothing, since these still join wires that cross there.
struct Connections {
    wires: Wires,

    /// What comes along if something at its place moves: labels, markers, dots, and bus entries.
    followers: BTreeMap<Point, Vec<Uuid>>,

    /// The symbols and sheets with a pin at each point.
    pins: BTreeMap<Point, Vec<Uuid>>,

    /// Where pins of symbols are, which only connect to wires.
    symbol_pins: HashSet<Point>,

    /// Where the name of a label or of a sheet's pin is one for a bus. As with labels where wires
    /// cross, this goes by the names as they are, whatever their variables stand for.
    bus_names: HashSet<Point>,

    /// What was already looked up. Many wires can meet at one point, and each asks for the others.
    found: RefCell<HashMap<Contact, Rc<Lines>>>,

    /// The same for the endless lines that wires are on. Many can cover each other, and each asks
    /// for what is on it.
    along: RefCell<HashMap<(Carrier, LineKind), Rc<Along>>>,
}

/// What is on an endless line, for the wires or the buses on it.
struct Along {
    /// Where something is that cannot move along.
    fixed: BTreeSet<Point>,

    /// Where labels are that can.
    labels: BTreeSet<Point>,
}

/// What is known of the wires or buses at a contact. This does not list them, as files can have
/// many that cover each other, and each of them would be in the list of each point.
struct Lines {
    /// Whether there are any, and whether there are several.
    has_one: bool,
    has_several: bool,

    /// Whether some of different directions meet. They are joined there: by a dot, or because one
    /// of them ends on the others. Even if they only cross, KiCad's netlist joins them if anything
    /// at all has a connection point there, such as a marker, or a bus that ends where wires cross.
    do_meet: bool,

    /// Whether one ends there.
    has_end: bool,

    has_any: OnceCell<bool>,
    is_fixed: OnceCell<bool>,
    has_free_label: OnceCell<bool>,
}

impl Connections {
    fn new(editor: &Editor<'_>) -> Self {
        let mut points = Points::default();
        let mut followers: BTreeMap<Point, Vec<Uuid>> = BTreeMap::new();
        let mut pins: BTreeMap<Point, Vec<Uuid>> = BTreeMap::new();
        let mut symbol_pins = HashSet::new();
        let mut bus_names = HashSet::new();
        for item in editor.items() {
            editor.definitions.occupied_points(item).into_iter().for_each(|at| points.insert(at));
            match item {
                Item::Symbol(_) => symbol_pins.extend(editor.definitions.connection_points(item)),
                Item::Sheet(sheet) => {
                    let for_buses = sheet.pins.iter().filter(|pin| is_bus_label(&pin.name));
                    bus_names.extend(for_buses.map(|pin| pin.position));
                }
                Item::Label(label)
                    if label.kind != LabelKind::Directive && is_bus_label(&label.text) =>
                {
                    bus_names.insert(label.position);
                }
                _ => {}
            }
            let Some(&id) = item.uuid() else { continue };
            for point in editor.definitions.connection_points(item) {
                match item {
                    Item::Symbol(_) | Item::Sheet(_) => pins.entry(point).or_default().push(id),
                    Item::Line(_) => {}
                    _ => followers.entry(point).or_default().push(id),
                }
            }
        }
        let wires = Wires::new(editor.items(), Rc::new(points));
        let (found, along) = Default::default();
        Self { wires, followers, pins, symbol_pins, bus_names, found, along }
    }
}

/// The kinds that connect. Wires come first.
const KINDS: [LineKind; 2] = [LineKind::Wire, LineKind::Bus];

impl Connections {
    /// The points where anything connects.
    fn points(&self) -> &Points {
        &self.wires.points
    }

    fn lines_at(&self, contact: Contact) -> Rc<Lines> {
        if let Some(lines) = self.found.borrow().get(&contact) {
            return Rc::clone(lines);
        }
        let lines = Rc::new(Lines {
            has_one: self.wires.at(contact).next().is_some(),
            has_several: self.wires.at(contact).nth(1).is_some(),
            do_meet: self.wires.do_meet(contact),
            has_end: self.wires.exits_of_ends(contact).next().is_some(),
            has_any: OnceCell::new(),
            is_fixed: OnceCell::new(),
            has_free_label: OnceCell::new(),
        });
        self.found.borrow_mut().insert(contact, Rc::clone(&lines));
        lines
    }

    /// Whether something connects to a wire or bus at a contact. A wire that only touches a bus, or
    /// the end of one, does not connect to it.
    fn has_any(&self, editor: &Editor<'_>, contact: Contact) -> bool {
        let lines = self.lines_at(contact);
        *lines.has_any.get_or_init(|| {
            lines.do_meet
                || lines.has_end
                || !self.pins_at(editor, contact).is_empty()
                || !self.followers_at(editor, contact).is_empty()
        })
    }

    /// Whether something at a contact cannot move along a wire that goes through there.
    fn is_fixed(&self, editor: &Editor<'_>, contact: Contact) -> bool {
        let lines = self.lines_at(contact);
        *lines.is_fixed.get_or_init(|| {
            // Lines can be on top of each other, and a label only moves along one.
            let is_fixed = |id: Uuid| lines.has_several || !is_free_label(editor, id);
            lines.has_end
                || lines.do_meet
                || !self.pins_at(editor, contact).is_empty()
                || self.followers_at(editor, contact).into_iter().any(is_fixed)
        })
    }

    /// Whether there is a label at a contact that can move along a wire.
    fn has_free_label(&self, editor: &Editor<'_>, contact: Contact) -> bool {
        *self.lines_at(contact).has_free_label.get_or_init(|| {
            let followers = self.followers_at(editor, contact);
            followers.into_iter().any(|id| is_free_label(editor, id))
        })
    }

    /// What is on the endless line that a wire is on.
    fn along(&self, editor: &Editor<'_>, line: &Line) -> Rc<Along> {
        let towards = direction(line.start, line.end).unwrap_or((1, 0));
        let key = (carrier(line.start, towards), line.kind);
        if let Some(along) = self.along.borrow().get(&key) {
            return Rc::clone(along);
        }
        let points = self.points().in_line(line.start, towards);
        let those = |is_such: &dyn Fn(Contact) -> bool| {
            points.iter().copied().filter(|&point| is_such((point, line.kind))).collect()
        };
        let along = Rc::new(Along {
            fixed: those(&|contact| self.is_fixed(editor, contact)),
            labels: those(&|contact| self.has_free_label(editor, contact)),
        });
        self.along.borrow_mut().insert(key, Rc::clone(&along));
        along
    }

    fn dot_at<'e>(&self, editor: &'e Editor<'_>, point: Point) -> Option<&'e Junction> {
        self.followers.get(&point)?.iter().find_map(|&id| match editor.item(id) {
            Ok(Item::Junction(dot)) => Some(dot),
            _ => None,
        })
    }

    /// What an item that is not a wire connects to at a point: the wires or the buses there, or
    /// for sheets, both. Without any, this says what it takes to connect them.
    fn kinds_at(&self, item: &Item, point: Point) -> Vec<LineKind> {
        if matches!(item, Item::Symbol(_)) {
            return vec![LineKind::Wire];
        }
        let mut found = KINDS.to_vec();
        found.retain(|&kind| self.lines_at((point, kind)).has_one);
        if found.is_empty() {
            // Then the names say what it takes.
            let is_for_bus = self.bus_names.contains(&point) && !self.symbol_pins.contains(&point);
            return vec![if is_for_bus { LineKind::Bus } else { LineKind::Wire }];
        }
        if found.len() == 1 {
            return found;
        }
        // Most is only for one of a wire and a bus that cross.
        let is_for_bus = match item {
            Item::Sheet(_) => return found,
            // It leads from the bus to a wire that starts at its other end.
            Item::BusEntry(_) => true,
            Item::Label(label) => is_bus_label(&label.text),
            Item::Junction(_) => self.lines_at((point, LineKind::Bus)).do_meet,
            _ => false,
        };
        vec![if is_for_bus { LineKind::Bus } else { LineKind::Wire }]
    }

    /// The labels, markers, dots, and bus entries at a contact.
    fn followers_at(&self, editor: &Editor<'_>, (point, kind): Contact) -> Vec<Uuid> {
        let mut followers = self.followers.get(&point).cloned().unwrap_or_default();
        followers.retain(|&id| {
            editor.item(id).is_ok_and(|item| self.kinds_at(item, point).contains(&kind))
        });
        followers
    }

    /// The symbols and sheets with a pin at a contact. Buses only connect to sheets.
    fn pins_at(&self, editor: &Editor<'_>, (point, kind): Contact) -> Vec<Uuid> {
        let pins = self.pins.get(&point).into_iter().flatten().copied();
        let is_possible =
            |&id: &Uuid| kind == LineKind::Wire || matches!(editor.item(id), Ok(Item::Sheet(_)));
        pins.filter(is_possible).collect()
    }
}

/// What moves with the items that somebody moves.
struct Moving {
    /// The items that move as a whole.
    whole: BTreeSet<Uuid>,

    /// Where these connect. The ends of wires that are there move as well.
    contacts: BTreeSet<(Point, bool)>,
}

impl Moving {
    fn insert(&mut self, (point, kind): Contact) -> bool {
        self.contacts.insert((point, kind == LineKind::Bus))
    }

    fn has(&self, (point, kind): Contact) -> bool {
        self.contacts.contains(&(point, kind == LineKind::Bus))
    }

    /// Whether an end of a line moves along.
    fn has_end(&self, line: &Line, end: Point) -> bool {
        self.has((end, line.kind))
    }

    fn contacts(&self) -> impl Iterator<Item = Contact> {
        let kind = |is_bus| if is_bus { LineKind::Bus } else { LineKind::Wire };
        self.contacts.iter().map(move |&(point, is_bus)| (point, kind(is_bus)))
    }
}

/// Finds all that moves along with `items`.
fn find_moving(editor: &Editor<'_>, items: &[Uuid], connections: &Connections) -> Moving {
    let mut moving = Moving { whole: items.iter().copied().collect(), contacts: BTreeSet::new() };
    let mut added = items.to_vec();
    while !added.is_empty() {
        let mut contacts = contacts_of(editor, connections, &added);
        contacts.retain(|&contact| moving.insert(contact));
        added.clear();
        for contact in contacts {
            // A wire with both ends at something that moves is moved, not stretched.
            let ending = connections.wires.ending_at(contact).map(|(_, id)| id).filter(|&id| {
                let line = editor.line(id);
                line.is_some_and(|l| moving.has_end(l, l.start) && moving.has_end(l, l.end))
            });
            let ending: Vec<Uuid> = ending.collect();
            for id in connections.followers_at(editor, contact).into_iter().chain(ending) {
                // A dot that comes along with a wire has nothing to do with a bus there.
                let is_dot = matches!(editor.item(id), Ok(Item::Junction(_)));
                if !editor.is_locked(id) && moving.whole.insert(id) && !is_dot {
                    added.push(id);
                }
            }
        }
    }
    moving
}

/// Where items connect to others.
fn contacts_of(editor: &Editor<'_>, connections: &Connections, items: &[Uuid]) -> Vec<Contact> {
    let mut found = Vec::new();
    let mut lines = KINDS.map(|_| Vec::new());
    for &id in items {
        match editor.item(id) {
            // These can be moved along what they are for, or off it.
            Ok(Item::Label(_) | Item::NoConnect(_)) | Err(_) => {}
            Ok(Item::Line(line)) => {
                for (kind, lines) in KINDS.into_iter().zip(&mut lines) {
                    lines.extend((line.kind == kind).then_some((line.start, line.end)));
                }
            }
            Ok(item) => {
                for point in editor.definitions.connection_points(item) {
                    found.extend(connections.kinds_at(item, point).into_iter().map(|k| (point, k)));
                }
            }
        }
    }
    for (kind, lines) in KINDS.into_iter().zip(lines) {
        // Where a wire only touches a bus, or the end of one, nothing connects to it.
        let contacts = connections.points().on_any(lines).into_iter().map(|point| (point, kind));
        found.extend(contacts.filter(|&contact| connections.has_any(editor, contact)));
    }
    found
}

/// Whether a line is horizontal, or vertical, or neither.
fn is_straight(line: &Line) -> (bool, bool) {
    (line.start.y == line.end.y, line.start.x == line.end.x)
}

/// Moves items, and makes the wires at them longer or shorter.
///
/// Wires that are horizontal or vertical stay so. If the other end of one is only a corner, the
/// corner moves with it, as far as the next wire allows. Otherwise, the wire gets a new corner. Of
/// the two places for that, it is the one where the wire runs into less that it is not connected
/// to.
pub(crate) fn move_connected(
    editor: &mut Editor<'_>,
    items: &[Uuid],
    by: Point,
) -> Result<(), Rejection> {
    let mut connections = Connections::new(editor);
    let mut moving = find_moving(editor, items, &connections);
    let mut stretched = find_stretched(editor, &connections, &moving);
    if split_where_connected(editor, &connections, &moving, &stretched)? {
        connections = Connections::new(editor);
        moving = find_moving(editor, items, &connections);
        stretched = find_stretched(editor, &connections, &moving);
    }

    // What stays where something moves away from needs a wire to it.
    let stays = |id: &Uuid| !moving.whole.contains(id);
    let staying = editor.items().filter(|item| item.uuid().is_some_and(stays));
    let staying = Wires::new(staying, Rc::clone(&connections.wires.points));
    let mut obstacles = Obstacles::new(editor, &connections, &moving, &staying, by);

    // How far corners move. Each of the wires at one only moves it across its own direction.
    let mut corners: BTreeMap<Point, Point> = BTreeMap::new();
    let mut changed = stretched.clone();
    for line in stretched.values() {
        let far = if moving.has_end(line, line.start) { line.end } else { line.start };
        let across = match is_straight(line) {
            (true, false) => along_y(by),
            (false, true) => along_x(by),
            _ => continue,
        };
        if across == Point::ORIGIN || moving.has_end(line, far) {
            continue;
        }
        if let Some(next) = next_at_corner(editor, &connections, line, far) {
            let near = if far == line.end { line.start } else { line.end };
            let other = if next.start == far { next.end } else { next.start };
            if let (Some(near), Some(moved_far)) = (moved(near, by), moved(far, across)) {
                let with_corner = obstacles.count(&[moved_far, near], &[line, &next], line.kind)
                    + obstacles.count(&[other, moved_far], &[line, &next], line.kind);
                let bends = bends(far, near)
                    .map(|bend| obstacles.count(&[far, bend, near], &[line], line.kind));
                if bends.into_iter().min().is_some_and(|least| least < with_corner) {
                    continue;
                }
            }
            changed.insert(next.uuid, next);
            let corner = corners.entry(far).or_default();
            *corner = Point::new(corner.x + across.x, corner.y + across.y);
        }
    }

    let has_left = |contact| {
        staying
            .at(contact)
            .any(|met| matches!(met.how, Meets::Through(_)) || !stretched.contains_key(&met.id))
    };
    let links: Vec<Contact> = moving
        .contacts()
        .filter(|&contact| {
            connections.pins_at(editor, contact).iter().any(stays)
                || connections.followers_at(editor, contact).iter().any(stays)
                || has_left(contact)
        })
        .collect();

    // What is joined stays so, both what moves and what is left, even if wires turn into one there
    // that others only cross. A dot can also be there for wires and buses, of which some stay.
    let mut dots: Vec<Junction> = Vec::new();
    let positions: BTreeSet<Point> = moving.contacts().map(|(position, _)| position).collect();
    for position in positions {
        let dot = connections.dot_at(editor, position);
        let new_dot = |position| {
            let dot = dot.cloned().unwrap_or_default();
            Junction { position, uuid: Uuid::NIL, locked: false, ..dot }
        };
        let contacts = KINDS.map(|kind| (position, kind)).into_iter();
        for contact in contacts.filter(|&contact| connections.lines_at(contact).do_meet) {
            let has_dot_that = |stays_there| dot.is_some_and(|dot| stays(&dot.uuid) == stays_there);
            if moving.has(contact) && !has_dot_that(false) {
                dots.push(new_dot(moved(position, by).ok_or(Rejection::TooFar)?));
            }
            if !has_dot_that(true) && has_left(contact) {
                dots.push(new_dot(position));
            }
        }
    }

    // Labels, markers, and pins that connect to nothing leave wires behind that they did not take
    // along. Labels also slide along wires that change, and corners move. If wires cross there, and
    // only this joined them, they need a dot as well.
    let left = moving.whole.iter().filter_map(|&id| editor.item(id).ok());
    let left = left.flat_map(|item| editor.definitions.occupied_points(item));
    let along = connections.points().on_any(changed.values().map(|line| (line.start, line.end)));
    for position in left.chain(along).collect::<BTreeSet<_>>() {
        // This also counts wires that change. Where they meet others, they were split, and the end
        // stays: only two meet at a corner, and what moves as a contact was looked at above.
        let has_dot = connections.dot_at(editor, position).is_some_and(|dot| stays(&dot.uuid));
        let do_meet = |kind| {
            let contact = (position, kind);
            !moving.has(contact) && staying.do_meet(contact)
        };
        if !has_dot && KINDS.into_iter().any(do_meet) {
            dots.push(Junction { position, ..Junction::default() });
        }
    }

    // Where all of this goes, before anything is moved.
    let mut paths = Vec::new();
    for (id, line) in changed {
        let shift = |end: Point| match corners.get(&end) {
            _ if moving.has_end(&line, end) => by,
            Some(&corner) => corner,
            None => Point::ORIGIN,
        };
        let ends = [line.start, line.end];
        let [Some(start), Some(end)] = ends.map(|end| moved(end, shift(end))) else {
            return Err(Rejection::TooFar);
        };
        // A new corner is next to what moved.
        let is_start = moving.has_end(&line, line.start);
        let (near, far) = if is_start { (start, end) } else { (end, start) };
        let corner = match is_straight(&line) {
            (true, false) if start.y != end.y => {
                obstacles.bend([far, Point::new(near.x, far.y), near], &[&line], line.kind)
            }
            (false, true) if start.x != end.x => {
                obstacles.bend([far, Point::new(far.x, near.y), near], &[&line], line.kind)
            }
            _ => {
                obstacles.lay(&[far, near], line.kind);
                near
            }
        };
        paths.push((id, line, is_start, [far, corner, near]));
    }
    let mut new_paths = Vec::new();
    for (point, kind) in links {
        let to = moved(point, by).ok_or(Rejection::TooFar)?;
        let corner = obstacles.bend([point, Point::new(to.x, point.y), to], &[], kind);
        new_paths.push((kind, [point, corner, to]));
    }

    for &id in &moving.whole {
        editor.shift(id, Part::Whole, by)?;
    }
    for dot in dots {
        let uuid = editor.new_id()?;
        editor.add(Item::Junction(Junction { uuid, ..dot }))?;
    }
    // Dots go with the wires at them, and nobody took them away.
    editor.loosened_points.clear();
    for (id, line, is_start, [far, corner, near]) in paths {
        let ends = [line.start, line.end];
        // Without this, nothing would be left of the wire.
        let corner = if corner == far { near } else { corner };
        let near_part = if is_start { Part::Start } else { Part::End };
        let far_part = if is_start { Part::End } else { Part::Start };
        let from = if is_start { ends } else { [ends[1], ends[0]] };
        for (part, from, to) in [(near_part, from[0], corner), (far_part, from[1], far)] {
            editor.shift_from(id, part, from, to)?;
        }
        if corner != near {
            editor.add_like(&line, corner, near)?;
        }
        for &point in inside(&connections.along(editor, &line).labels, line.start, line.end) {
            // Labels stay on the wire, and where they are if they can. At all else, it was split.
            let to = match is_straight(&line) {
                (true, false) if corner.y == far.y => slide(point, far, corner),
                (false, true) if corner.x == far.x => slide(point, far, corner),
                _ if is_closer(point, from) => corner,
                _ => far,
            };
            for id in connections.followers_at(editor, (point, line.kind)) {
                if is_free_label(editor, id) && !moving.whole.contains(&id) {
                    editor.shift_from(id, Part::Whole, point, to)?;
                }
            }
        }
    }
    for (kind, [point, corner, to]) in new_paths {
        for (start, end) in [(point, corner), (corner, to)] {
            if direction(start, end).is_some() {
                let uuid = editor.new_id()?;
                editor.add(Item::Line(Line { kind, start, end, uuid, ..Line::default() }))?;
            }
        }
    }
    Ok(())
}

/// The two places where a wire can bend so that both parts are horizontal or vertical.
fn bends(from: Point, to: Point) -> [Point; 2] {
    [Point::new(to.x, from.y), Point::new(from.x, to.y)]
}

/// Whether a point is on a line.
fn is_on(point: Point, line: &Line) -> bool {
    let from_point = |to: Point| {
        let along = |a: SchCoord, b: SchCoord| i128::from(a.0) - i128::from(b.0);
        (along(to.x, point.x), along(to.y, point.y))
    };
    let (start, end) = (from_point(line.start), from_point(line.end));
    // The ends are in opposite directions from it, or it is at one of them.
    start.0 * end.1 == start.1 * end.0 && start.0 * end.0 <= 0 && start.1 * end.1 <= 0
}

/// What wires that change could run into, which would connect them to it.
struct Obstacles<'a> {
    editor: &'a Editor<'a>,
    connections: &'a Connections,
    moving: &'a Moving,

    /// The wires that do not move as a whole.
    staying: &'a Wires,

    /// Those of them that are neither horizontal nor vertical, and have no end that moves.
    slanted: Vec<&'a Line>,

    /// Where things that move connect afterwards.
    arriving: Points,

    /// Where the wires that were already looked at start, bend, and end.
    laid: [Points; 2],
}

impl<'a> Obstacles<'a> {
    fn new(
        editor: &'a Editor<'_>,
        connections: &'a Connections,
        moving: &'a Moving,
        staying: &'a Wires,
        by: Point,
    ) -> Self {
        let mut arriving = Points::default();
        let items = moving.whole.iter().filter_map(|&id| editor.item(id).ok());
        let of_items = items.flat_map(|item| editor.definitions.connection_points(item));
        let of_wires = moving.contacts().map(|(point, _)| point);
        for point in of_items.chain(of_wires).filter_map(|point| moved(point, by)) {
            arriving.insert(point);
        }
        let mut slanted: Vec<&Line> = editor
            .items()
            .filter_map(|item| match item {
                Item::Line(line) if is_connectable(line) => Some(line),
                _ => None,
            })
            .filter(|line| {
                !moving.whole.contains(&line.uuid) && is_straight(line) == (false, false)
            })
            .filter(|line| ![line.start, line.end].iter().any(|&end| moving.has_end(line, end)))
            .collect();
        // Sheets have few of these, if any. More would take too long, as each corner is compared
        // with all of them.
        slanted.truncate(1000);
        let laid = Default::default();
        Self { editor, connections, moving, staying, slanted, arriving, laid }
    }

    /// How much there is on a wire with these corners that it would connect to, besides what is at
    /// its ends.
    ///
    /// What is on the wires that this is made of was on them before.
    fn count(&self, path: &[Point], own: &[&Line], kind: LineKind) -> usize {
        let ends = [path[0], path[path.len() - 1]];
        let corners = &path[1..path.len() - 1];
        let is_between =
            |point: &Point| !ends.contains(point) && !own.iter().any(|line| is_on(*point, line));
        let lines = || path.windows(2).map(|line| (line[0], line[1]));
        let old = self.connections.points().on_any(lines()).into_iter().filter(is_between);
        let old = old.filter(|&point| self.is_there(point, kind)).count();
        // Slanted wires connect to a corner wherever they have it on them. Of others, the end would
        // also be on this. Those that are at an end of this are connected already.
        let is_on_slanted = |corner: &&Point| {
            let mut slanted = self.slanted.iter().filter(|line| line.kind == kind);
            slanted.any(|line| is_on(**corner, line) && !ends.iter().any(|&end| is_on(end, line)))
        };
        let on_wires = corners.iter().filter(|c| is_between(c)).filter(is_on_slanted).count();
        let laid = &self.laid[usize::from(kind == LineKind::Bus)];
        let new = [&self.arriving, laid]
            .map(|points| points.on_any(lines()).iter().filter(|point| is_between(point)).count());
        old + on_wires + new[0] + new[1]
    }

    /// Whether something that stays connects to a wire at a point.
    fn is_there(&self, point: Point, kind: LineKind) -> bool {
        let contact = (point, kind);
        let stays = |id: &Uuid| !self.moving.whole.contains(id);
        let ends_there =
            |id: Uuid| self.editor.line(id).is_some_and(|line| !self.moving.has_end(line, point));
        self.connections.pins_at(self.editor, contact).iter().any(stays)
            || self.connections.followers_at(self.editor, contact).iter().any(stays)
            || self.staying.ending_at(contact).any(|(_, id)| ends_there(id))
    }

    /// Chooses where a wire bends: at `usual`, unless there is less in the way at the other place.
    fn bend(&mut self, [from, usual, to]: [Point; 3], own: &[&Line], kind: LineKind) -> Point {
        let mut best = (self.count(&[from, usual, to], own, kind), usual);
        if best.0 > 0 {
            for bend in bends(from, to) {
                let count = self.count(&[from, bend, to], own, kind);
                if count < best.0 {
                    best = (count, bend);
                }
            }
        }
        self.lay(&[from, best.1, to], kind);
        best.1
    }

    /// Takes note of a wire, so that others keep off it.
    fn lay(&mut self, path: &[Point], kind: LineKind) {
        let laid = &mut self.laid[usize::from(kind == LineKind::Bus)];
        path.iter().for_each(|&point| laid.insert(point));
    }
}

/// The wires that have an end at something that moves, but do not move as a whole.
fn find_stretched(
    editor: &Editor<'_>,
    connections: &Connections,
    moving: &Moving,
) -> BTreeMap<Uuid, Line> {
    let ending = moving.contacts().flat_map(|(point, kind)| {
        connections.wires.ending_at((point, kind)).filter_map(|(_, id)| editor.line(id))
    });
    ending
        .filter(|line| !editor.is_locked(line.uuid) && !moving.whole.contains(&line.uuid))
        .map(|line| (line.uuid, line.clone()))
        .collect()
}

/// Whether an item is a label that can move along a wire.
fn is_free_label(editor: &Editor<'_>, id: Uuid) -> bool {
    matches!(editor.item(id), Ok(Item::Label(_))) && !editor.is_locked(id)
}

/// Those of some points on a line that are between two others on it, without these.
fn inside(
    points: &BTreeSet<Point>,
    start: Point,
    end: Point,
) -> impl DoubleEndedIterator<Item = &Point> {
    // Points on a line have the same order as on the line.
    let (first, last) = (start.min(end), start.max(end));
    let is_between = (first != last).then_some((Bound::Excluded(first), Bound::Excluded(last)));
    is_between.into_iter().flat_map(|range| points.range(range))
}

/// The one of those [`inside`] that is next to `at`.
fn next_to(at: Point, points: &BTreeSet<Point>, other: Point) -> Option<Point> {
    let mut points = inside(points, at, other);
    if at < other { points.next() } else { points.next_back() }.copied()
}

/// Splits wires where something connects to the middle of them, so that this can stay where it is.
/// What is behind it stays as well, so only the part that moves and the one that changes are split
/// off. Returns whether there was anything to split.
fn split_where_connected(
    editor: &mut Editor<'_>,
    connections: &Connections,
    moving: &Moving,
    lines: &BTreeMap<Uuid, Line>,
) -> Result<bool, Rejection> {
    let mut is_split = false;
    let mut staying: HashMap<(Carrier, LineKind), BTreeSet<Point>> = HashMap::new();
    for line in lines.values() {
        let is_start = moving.has_end(line, line.start);
        let (end, other) = if is_start { (line.start, line.end) } else { (line.end, line.start) };
        let Some(towards) = direction(end, other) else { continue };
        let along = connections.along(editor, line);
        let staying = match staying.entry((carrier(end, towards), line.kind)) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let points = along.fixed.iter().copied();
                entry.insert(points.filter(|&point| !moving.has((point, line.kind))).collect())
            }
        };
        // Several things that move can be on it, such as two pins of one symbol.
        let first_staying = next_to(end, staying, other);
        let last_moving = next_to(first_staying.unwrap_or(other), &along.fixed, end);

        let mut from = end;
        for point in [last_moving, first_staying].into_iter().flatten() {
            let (start, end) = if is_start { (from, point) } else { (point, from) };
            editor.add_like(line, start, end)?;
            from = point;
        }
        if from != end {
            let part = if is_start { Part::Start } else { Part::End };
            editor.shift_from(line.uuid, part, end, from)?;
            is_split = true;
        }
    }
    Ok(is_split)
}

/// The place on a horizontal or vertical line that is closest to where a point was along it.
fn slide(point: Point, start: Point, end: Point) -> Point {
    let (first, last) = (start.min(end), start.max(end));
    Point::new(point.x.clamp(first.x, last.x), point.y.clamp(first.y, last.y))
}

/// Whether a point is closer to the first of two others.
fn is_closer(point: Point, [first, second]: [Point; 2]) -> bool {
    let to = |other: Point| {
        let along = |a: SchCoord, b: SchCoord| i128::from(a.0) - i128::from(b.0);
        along(point.x, other.x).pow(2) + along(point.y, other.y).pow(2)
    };
    to(first) < to(second)
}

/// The other wire at the far end of `line`, if there is nothing there but a corner of the two, and
/// nothing on it that has to stay.
fn next_at_corner(
    editor: &Editor<'_>,
    connections: &Connections,
    line: &Line,
    corner: Point,
) -> Option<Line> {
    let has_others = [&connections.followers, &connections.pins];
    if has_others.iter().any(|others| others.contains_key(&corner)) {
        return None;
    }
    let met = KINDS.into_iter().flat_map(|kind| connections.wires.at((corner, kind)));
    let [first, second] = met.take(3).collect::<Vec<_>>()[..] else { return None };
    let next = if first.id == line.uuid { second } else { first };
    let next = editor.line(next.id).filter(|_| matches!(next.how, Meets::End(_)))?;
    let (horizontal, vertical) = is_straight(line);
    let is_corner = is_straight(next) == (vertical, horizontal);
    let can_change = is_corner && next.kind == line.kind && !editor.is_locked(next.uuid);
    let is_free =
        || inside(&connections.along(editor, next).fixed, next.start, next.end).next().is_none();
    (can_change && is_free()).then(|| next.clone())
}
