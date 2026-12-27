//! Changing the items of a sheet, and taking the changes back.

use {
    crate::{
        Rejection, Turn,
        geometry::{Definitions, distance, for_each_position, is_connectable, moved, moved_along},
        place::Added,
        turn::turn_item,
    },
    cva_kicad_common::{Point, Property, SCHEMATIC_VERSION, SchCoord, Uuid},
    cva_kicad_project::{find_symbol_instance, strip_virtual_root},
    cva_kicad_schematic::{
        Group, InstancePath, Item, Line, Mirror, SHEET_NAME_FIELD, SYMBOL_FIELDS, Schematic, Table,
    },
    cva_kicad_sexpr::{Context, FileFormat, ToSexpr},
    std::collections::{BTreeSet, HashMap, HashSet},
};

/// For how many items a command can make up an ID. A wire is split at each pin on it, so if there
/// are many of both, and all wires are different, there would be too many parts.
const MAX_MADE_UP: u64 = 100_000;

/// How many pins the symbols on a sheet can have so that it can be edited. A large symbol can be
/// there many times, so a small file can have very many.
const MAX_PINS: usize = 200_000;

/// About how much memory a change takes, without what it refers to.
const CHANGE: usize = 160;

/// About how much memory an item takes, besides the texts and lists in it.
const ITEM: usize = 800;

/// About how much memory a field takes, besides its texts.
const FIELD: usize = 400;

/// A part of an item that is moved.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Part {
    /// All of it.
    Whole,

    /// The start of a line.
    Start,

    /// The end of a line.
    End,
}

/// One change to a sheet, with what it takes to reverse it.
#[derive(Clone, Debug)]
pub(crate) struct Change {
    /// Which step of tidying this is part of, or `None` if the author asked for it. A step is only
    /// reversed as a whole, such as to make one wire of two again. Nobody asked for it, so if that
    /// is not possible, it can stay.
    step: Option<usize>,

    kind: ChangeKind,
}

#[derive(Clone, Debug)]
enum ChangeKind {
    Added(Box<Item>),

    /// This also has the [rank](Known::ranks) that the item had.
    Removed(Box<Item>, u64),
    Shifted {
        id: Uuid,
        part: Part,
        by: Point,

        /// Where that part is since.
        to: Anchor,
    },
    Turned {
        id: Uuid,
        turn: Turn,

        /// The point that stayed where it was.
        about: Point,

        /// How it was turned before, if it is a symbol. That can be said in two ways.
        before: Option<(i32, Mirror)>,

        /// Where it is since, and how it is turned.
        to: Pose,
    },
    Field {
        id: Uuid,
        name: String,
        before: Option<Box<Property>>,
        after: Option<Box<Property>>,

        /// Where it is among the fields.
        place: usize,

        /// Where the item was then.
        owner: Point,
    },
    Text {
        id: Uuid,
        before: String,
        after: String,
    },
    Reference {
        id: Uuid,
        path: InstancePath,
        before: String,
        after: String,

        /// What was in the field, if that was changed as well.
        field: Option<String>,
    },
    /// An item was put into a group, or taken out of it.
    Member {
        group: Uuid,
        id: Uuid,
        is_in: bool,
    },
}

/// Where an item, or a part of it, is. This is enough to tell whether it was moved.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Anchor(Point, Option<Point>);

impl Anchor {
    fn new(item: &mut Item, part: Part) -> Option<Self> {
        match (item, part) {
            (Item::Line(line), Part::Whole) => Some(Self(line.start, Some(line.end))),
            (Item::Line(line), Part::Start) => Some(Self(line.start, None)),
            (Item::Line(line), Part::End) => Some(Self(line.end, None)),
            (item, Part::Whole) => {
                let mut first = None;
                for_each_position(item, &mut |point| first = first.or(Some(*point)));
                first.map(|point| Self(point, None))
            }
            _ => None,
        }
    }
}

/// Where an item is, and how it is turned: the rotation of symbols, labels, and texts in degrees,
/// and how symbols are mirrored.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pose(Option<Anchor>, f64, Mirror);

impl Pose {
    fn new(item: &mut Item) -> Self {
        let anchor = Anchor::new(item, Part::Whole);
        match item {
            Item::Symbol(symbol) => Self(anchor, symbol.rotation.into(), symbol.mirror),
            Item::Label(label) => Self(anchor, label.angle.degrees(), Mirror::None),
            Item::Text(text) => Self(anchor, text.angle.degrees(), Mirror::None),
            _ => Self(anchor, 0.0, Mirror::None),
        }
    }
}

/// A sheet while a command changes it.
pub(crate) struct Editor<'a> {
    /// The first use of the sheet, without the virtual root. In files, symbols have their
    /// references there as a field as well, as KiCad saves them.
    pub first_use: Option<Vec<Uuid>>,

    /// Where the items are from, and go to again.
    source: &'a mut Vec<Item>,
    pub definitions: Definitions<'a>,

    /// The items. Those that are gone leave a gap, so that the others stay where they are, and they
    /// can come back.
    items: Vec<Option<Item>>,
    places: HashMap<Uuid, usize>,

    /// The [rank](Known::ranks) of each item, or of what was there.
    ranks: Vec<u64>,

    /// The table of each cell, and its place there.
    cells: HashMap<Uuid, (Uuid, usize)>,

    /// The group of each item that is in one.
    groups: HashMap<Uuid, (Uuid, usize)>,

    /// What is in locked groups, or in groups in these, which makes it locked as well.
    in_locked_groups: HashSet<Uuid>,

    /// The IDs of what could not be read. Groups can still name them.
    unreadable: HashSet<Uuid>,

    changes: Vec<Change>,

    /// The items that have changed, as they were before, or `None` for those that are new.
    originals: HashMap<Uuid, Option<Item>>,

    /// The IDs that were ever used in the file, and which of them are new.
    known: &'a mut Known,
    new_ids: Vec<Uuid>,

    /// The step of tidying that comes next changes are part of, and how many there were.
    step: Option<usize>,
    steps: usize,

    /// The command, the document's revision before it, and how many IDs it has made up.
    command: Uuid,
    revision: u64,
    made_up: u64,

    /// The connection points of items that have changed, before and after.
    pub touched_points: BTreeSet<Point>,

    /// The wires and buses that have changed.
    pub touched_lines: BTreeSet<Uuid>,

    /// Where wires and buses were that have changed, and where they are since.
    pub touched_segments: Vec<(Point, Point)>,

    /// Where somebody took away a dot. Wires that go on behind it go through there again.
    pub loosened_points: BTreeSet<Point>,
}

impl<'a> Editor<'a> {
    pub fn new(
        schematic: &'a mut Schematic,
        uses: HashSet<Vec<Uuid>>,
        known: &'a mut Known,
        command: Uuid,
        revision: u64,
    ) -> Self {
        let source = &mut schematic.items;
        let items: Vec<Option<Item>> = std::mem::take(source).into_iter().map(Some).collect();
        let mut places = HashMap::new();
        let mut cells = HashMap::new();
        let mut groups = HashMap::new();
        let mut unreadable = HashSet::new();
        for (place, item) in items.iter().flatten().enumerate() {
            if let Some(id) = item.uuid() {
                places.entry(*id).or_insert(place);
            }
            match item {
                Item::Group(group) => groups.extend(places_in(group)),
                Item::Table(table) => cells.extend(cells_of(table)),
                Item::Invalid(invalid) => unreadable.extend(invalid.uuid()),
                _ => {}
            }
        }
        let in_locked_groups = in_locked_groups(&items, &places);
        Self {
            source,
            first_use: None,
            definitions: Definitions::new(&schematic.lib_symbols, uses),
            ranks: std::mem::take(&mut known.ranks),
            items,
            places,
            cells,
            groups,
            in_locked_groups,
            unreadable,
            changes: Vec::new(),
            originals: HashMap::new(),
            known,
            new_ids: Vec::new(),
            step: None,
            steps: 0,
            command,
            revision,
            made_up: 0,
            touched_points: BTreeSet::new(),
            touched_lines: BTreeSet::new(),
            touched_segments: Vec::new(),
            loosened_points: BTreeSet::new(),
        }
    }

    /// Puts the items back into the sheet, and returns what has changed. That is nothing if all of
    /// it was taken back, such as a dot that was added where it joins nothing.
    pub fn finish(self) -> Vec<Change> {
        let is_same = |(id, before): (&Uuid, &Option<Item>)| match (self.item(*id), before) {
            (Ok(item), Some(before)) => is_same(item, before),
            (item, before) => item.is_err() && before.is_none(),
        };
        let is_unchanged = self.originals.iter().all(is_same);
        let ranked = self.ranks.into_iter().zip(self.items);
        let mut ranked: Vec<(u64, Item)> =
            ranked.filter_map(|(rank, item)| Some((rank, item?))).collect();
        // What came back goes to where it was, since what comes later is drawn on top.
        if !ranked.is_sorted_by_key(|(rank, _)| *rank) {
            ranked.sort_by_key(|(rank, _)| *rank);
        }
        (self.known.ranks, *self.source) = ranked.into_iter().unzip();
        if !is_unchanged {
            return self.changes;
        }
        self.known.remove(&self.new_ids);
        Vec::new()
    }

    /// The items as they were before, with their ranks, and the IDs that are only in use since.
    pub fn before(&self) -> (Vec<(u64, Item)>, Vec<Uuid>) {
        let mut items = self.items.clone();
        for (id, item) in &self.originals {
            if let Some(&place) = self.places.get(id) {
                items[place].clone_from(item);
            }
        }
        let ranked = self.ranks.iter().zip(items);
        let ranked = ranked.filter_map(|(&rank, item)| Some((rank, item?)));
        (ranked.collect(), self.new_ids.clone())
    }

    /// Puts everything back as it was.
    pub fn roll_back(mut self) {
        self.roll_back_to(0);
        self.finish();
    }

    /// Takes back all but the first `count` changes.
    fn roll_back_to(&mut self, count: usize) {
        while self.changes.len() > count
            && let Some(change) = self.changes.pop()
        {
            let left = self.changes.len();
            let done = self.reverse(&change);
            debug_assert!(done.is_ok(), "{change:?}: {done:?}");
            // That was recorded as well.
            self.changes.truncate(left);
        }
    }

    /// Starts a step of tidying. What changes next only follows from what changed before.
    pub fn start_step(&mut self) {
        self.step = Some(self.steps);
        self.steps += 1;
    }

    /// Whether an ID can be given to a new item. One that is gone could come back, so its ID
    /// cannot.
    pub fn is_free(&self, id: Uuid) -> bool {
        !id.is_nil() && !self.known.ids.contains(&id) && !self.places.contains_key(&id)
    }

    /// Whether there are so many pins that it would take too much to work with them.
    pub fn is_too_large(&self) -> bool {
        self.definitions.count_pins(self.items()) > MAX_PINS
    }

    pub fn items(&self) -> impl Iterator<Item = &Item> {
        self.items.iter().flatten()
    }

    pub fn item(&self, id: Uuid) -> Result<&Item, Rejection> {
        let place = self.places.get(&id).ok_or(Rejection::NoSuchItem(id))?;
        self.items[*place].as_ref().ok_or(Rejection::NoSuchItem(id))
    }

    /// Where an item is among the others. New ones come last.
    pub fn place_of(&self, id: Uuid) -> Option<usize> {
        self.places.get(&id).copied()
    }

    /// Adds a line that is like another, but somewhere else.
    pub fn add_like(&mut self, line: &Line, start: Point, end: Point) -> Result<Uuid, Rejection> {
        let id = self.new_id()?;
        self.add(Item::Line(Line { start, end, uuid: id, ..line.clone() }))?;
        if let Some(group) = self.group_of(line.uuid) {
            self.set_member(group, id, true)?;
        }
        Ok(id)
    }

    /// The wire or bus with an ID.
    pub fn line(&self, id: Uuid) -> Option<&Line> {
        match self.item(id) {
            Ok(Item::Line(line)) if is_connectable(line) => Some(line),
            _ => None,
        }
    }

    /// Whether an item is new, or was changed by the command.
    pub fn has_changed(&self, id: Uuid) -> bool {
        self.originals.contains_key(&id)
    }

    /// Whether an item is locked, or a group that it is in, as in KiCad.
    pub fn is_locked(&self, id: Uuid) -> bool {
        self.in_locked_groups.contains(&id) || self.item(id).is_ok_and(is_locked)
    }

    pub fn group_of(&self, id: Uuid) -> Option<Uuid> {
        self.groups.get(&id).map(|&(group, _)| group)
    }

    /// An ID for an item that the command makes, which is always the same for the same command at
    /// the same revision. After a change, there is another revision, so what is gone cannot have
    /// had it either.
    pub fn new_id(&mut self) -> Result<Uuid, Rejection> {
        while self.made_up < MAX_MADE_UP {
            let key = [self.revision, self.made_up].map(u64::to_be_bytes);
            let id = self.command.derive(key.into_iter().flatten());
            self.made_up += 1;
            if self.is_free(id) {
                return Ok(id);
            }
        }
        Err(Rejection::TooLarge)
    }

    /// Remembers what an item is before it changes.
    fn remember(&mut self, id: Uuid) {
        if !self.originals.contains_key(&id) {
            self.originals.insert(id, self.item(id).ok().cloned());
        }
    }

    fn item_mut(&mut self, id: Uuid) -> Result<&mut Item, Rejection> {
        self.remember(id);
        let place = self.places.get(&id).ok_or(Rejection::NoSuchItem(id))?;
        self.items[*place].as_mut().ok_or(Rejection::NoSuchItem(id))
    }

    fn record(&mut self, kind: ChangeKind) {
        self.changes.push(Change { step: self.step, kind });
    }

    /// Remembers that a dot is about to be gone from where it is.
    fn loosen(&mut self, id: Uuid) {
        if let Ok(Item::Junction(dot)) = self.item(id)
            && self.step.is_none()
        {
            let position = dot.position;
            self.loosened_points.insert(position);
        }
    }

    /// Remembers that the wires around an item may have to change.
    fn touch(&mut self, id: Uuid) {
        let Some(item) = self.places.get(&id).and_then(|&place| self.items[place].as_ref()) else {
            return;
        };
        self.touched_points.extend(self.definitions.connection_points(item));
        if let Some(line) = self.line(id) {
            let segment = (line.start, line.end);
            self.touched_segments.push(segment);
            self.touched_lines.insert(id);
        }
    }

    /// Adds a new item, with an ID that [is free](Self::is_free).
    pub fn add(&mut self, item: Item) -> Result<(), Rejection> {
        let rank = self.known.next_rank;
        self.known.next_rank += 1;
        self.put(item, rank)
    }

    /// Adds an item with a rank, which is a new one, or one that comes back.
    fn put(&mut self, item: Item, rank: u64) -> Result<(), Rejection> {
        let id = item.uuid().copied().unwrap_or(Uuid::NIL);
        if id.is_nil() || self.item(id).is_ok() {
            return Err(Rejection::IdTaken(id));
        }
        self.remember(id);
        // New items cannot have those of this form anyway, and a drag can make many.
        if !id.is_derived() && self.known.ids.insert(id) {
            self.new_ids.push(id);
        }
        match &item {
            Item::Group(group) => self.groups.extend(places_in(group)),
            Item::Table(table) => self.cells.extend(cells_of(table)),
            _ => {}
        }
        self.record(ChangeKind::Added(Box::new(item.clone())));
        match self.places.get(&id) {
            Some(&place) => {
                self.items[place] = Some(item);
                self.ranks[place] = rank;
            }
            None => {
                self.places.insert(id, self.items.len());
                self.items.push(Some(item));
                self.ranks.push(rank);
            }
        }
        self.touch(id);
        Ok(())
    }

    pub fn remove(&mut self, id: Uuid) -> Result<(), Rejection> {
        self.item(id)?;
        if let Some(group) = self.group_of(id).filter(|&group| self.item(group).is_ok()) {
            self.set_member(group, id, false)?;
        }
        self.touch(id);
        self.loosen(id);
        self.remember(id);
        let place = *self.places.get(&id).ok_or(Rejection::NoSuchItem(id))?;
        let item = self.items[place].take().ok_or(Rejection::NoSuchItem(id))?;
        if let Item::Group(group) = &item {
            for member in &group.members {
                self.groups.remove(member);
            }
        }
        self.touched_lines.remove(&id);
        self.record(ChangeKind::Removed(Box::new(item), self.ranks[place]));
        Ok(())
    }

    /// Moves an item, or a part of it, by as far as it is from one point to another. Between two
    /// that a file can have, this can be too far for a single distance.
    pub fn shift_from(
        &mut self,
        id: Uuid,
        part: Part,
        from: Point,
        to: Point,
    ) -> Result<(), Rejection> {
        // It has to be possible to go back.
        let is_possible = |by: &Point| distance(*by, Point::ORIGIN).is_some();
        if let Some(by) = distance(from, to).filter(is_possible) {
            return self.shift(id, part, by);
        }
        let middle =
            Point::new(SchCoord(from.x.0.midpoint(to.x.0)), SchCoord(from.y.0.midpoint(to.y.0)));
        for (from, to) in [(from, middle), (middle, to)] {
            self.shift(id, part, distance(from, to).ok_or(Rejection::TooFar)?)?;
        }
        Ok(())
    }

    /// Moves an item, or a part of it.
    pub fn shift(&mut self, id: Uuid, part: Part, by: Point) -> Result<(), Rejection> {
        if by == Point::ORIGIN {
            return Ok(());
        }
        // It has to be possible to go back.
        distance(by, Point::ORIGIN).ok_or(Rejection::TooFar)?;
        if part == Part::Whole && !self.definitions.can_be_moved(self.item(id)?, by) {
            return Err(Rejection::TooFar);
        }
        self.touch(id);
        self.loosen(id);
        let item = self.item_mut(id)?;
        // Items without a position, such as groups, have nothing to move.
        if Anchor::new(item, part).is_none() {
            return Ok(());
        }
        let mut is_too_far = false;
        let mut for_each = |visit: &mut dyn FnMut(&mut Point)| match (&mut *item, part) {
            (Item::Line(line), Part::Start) => visit(&mut line.start),
            (Item::Line(line), Part::End) => visit(&mut line.end),
            (item, _) => for_each_position(item, &mut |point| visit(point)),
        };
        for_each(&mut |point| is_too_far |= moved(*point, by).is_none());
        if is_too_far {
            return Err(Rejection::TooFar);
        }
        for_each(&mut |point| *point = moved(*point, by).unwrap_or(*point));
        if let Some(to) = Anchor::new(item, part) {
            self.record(ChangeKind::Shifted { id, part, by, to });
        }
        self.touch(id);
        Ok(())
    }

    /// Turns an item around a point.
    pub fn turn(&mut self, id: Uuid, turn: Turn, about: Point) -> Result<(), Rejection> {
        let mut item = self.item(id)?.clone();
        let before = match &item {
            Item::Symbol(symbol) => Some((symbol.rotation, symbol.mirror)),
            _ => None,
        };
        turn_item(&mut item, turn, about)?;
        self.put_turned(id, item, turn, about, before)
    }

    /// Puts an item in the place of what it was before it was turned.
    fn put_turned(
        &mut self,
        id: Uuid,
        mut item: Item,
        turn: Turn,
        about: Point,
        before: Option<(i32, Mirror)>,
    ) -> Result<(), Rejection> {
        if !self.definitions.can_be_moved(&item, Point::ORIGIN) {
            return Err(Rejection::TooFar);
        }
        let to = Pose::new(&mut item);
        self.touch(id);
        self.loosen(id);
        *self.item_mut(id)? = item;
        // Groups have nothing to turn.
        if to.0.is_some() {
            self.record(ChangeKind::Turned { id, turn, about, before, to });
        }
        self.touch(id);
        Ok(())
    }

    /// Gives a field a value, adds it with `field`, or removes it without.
    pub fn set_field(
        &mut self,
        id: Uuid,
        name: &str,
        value: Option<Property>,
    ) -> Result<(), Rejection> {
        let mut fields = self.fields(id)?.iter();
        let place = fields.position(|field| field.name == name);
        if fields.any(|field| field.name == name) {
            return Err(Rejection::NotAllowed("there are several fields with this name"));
        }
        self.put_field(id, name, value.map(Box::new), place.unwrap_or(usize::MAX))
    }

    fn fields(&self, id: Uuid) -> Result<&Vec<Property>, Rejection> {
        match self.item(id)? {
            Item::Symbol(symbol) => Ok(&symbol.properties),
            Item::Sheet(sheet) => Ok(&sheet.properties),
            Item::Label(label) => Ok(&label.properties),
            _ => Err(Rejection::NotAllowed("this has no fields")),
        }
    }

    /// Replaces the field at a place, puts one there, or removes it.
    fn put_field(
        &mut self,
        id: Uuid,
        name: &str,
        after: Option<Box<Property>>,
        place: usize,
    ) -> Result<(), Rejection> {
        let owner = self.position(id)?;
        let fields = match self.item_mut(id)? {
            Item::Symbol(symbol) => &mut symbol.properties,
            Item::Sheet(sheet) => &mut sheet.properties,
            Item::Label(label) => &mut label.properties,
            _ => return Err(Rejection::NotAllowed("this has no fields")),
        };
        let current = fields.iter().position(|field| field.name == name);
        let place = current.unwrap_or(place.min(fields.len()));
        let before = match (current, after.clone()) {
            (Some(place), Some(after)) => Some(std::mem::replace(&mut fields[place], *after)),
            (Some(place), None) => Some(fields.remove(place)),
            (None, Some(after)) => {
                fields.insert(place, *after);
                None
            }
            (None, None) => None,
        };
        let before = before.map(Box::new);
        if before != after {
            let name = name.to_owned();
            self.record(ChangeKind::Field { id, name, before, after, place, owner });
        }
        Ok(())
    }

    /// Where an item is.
    fn position(&mut self, id: Uuid) -> Result<Point, Rejection> {
        let anchor = Anchor::new(self.item_mut(id)?, Part::Whole);
        Ok(anchor.map_or(Point::ORIGIN, |Anchor(position, _)| position))
    }

    pub fn set_text(&mut self, id: Uuid, after: String) -> Result<(), Rejection> {
        let text = self.text_mut(id)?;
        if *text != after {
            let before = std::mem::replace(text, after.clone());
            self.record(ChangeKind::Text { id, before, after });
            // Labels for buses connect other things than those for wires.
            self.touch(id);
        }
        Ok(())
    }

    fn text_mut(&mut self, id: Uuid) -> Result<&mut String, Rejection> {
        if self.item(id).is_err()
            && let Some(&(table, place)) = self.cells.get(&id)
        {
            let Ok(Item::Table(table)) = self.item_mut(table) else {
                return Err(Rejection::NoSuchItem(id));
            };
            return Ok(&mut table.cells[place].content.text);
        }
        match self.item_mut(id)? {
            Item::Text(text) => Ok(&mut text.text),
            Item::TextBox(text) => Ok(&mut text.text),
            Item::Label(label) => Ok(&mut label.text),
            _ => Err(Rejection::NotAllowed("this has no text")),
        }
    }

    /// Sets the reference of a symbol in one use of the sheet.
    pub fn set_reference(
        &mut self,
        id: Uuid,
        path: &InstancePath,
        after: String,
    ) -> Result<(), Rejection> {
        let is_first = self.first_use.as_deref() == Some(strip_virtual_root(path));
        let field = is_first.then(|| after.clone());
        self.put_reference(id, path, after, field)
    }

    /// Gives a symbol a reference in one use of the sheet, and its field a value if `field` is one.
    fn put_reference(
        &mut self,
        id: Uuid,
        path: &InstancePath,
        after: String,
        field: Option<String>,
    ) -> Result<(), Rejection> {
        let reference = self.reference_mut(id, path)?;
        if *reference == after {
            return Ok(());
        }
        let before = std::mem::replace(reference, after.clone());
        let field = match (self.item_mut(id)?, field) {
            (Item::Symbol(symbol), Some(value)) => symbol
                .properties
                .iter_mut()
                .find(|field| field.name == SYMBOL_FIELDS[0])
                .map(|field| std::mem::replace(&mut field.value, value)),
            _ => None,
        };
        self.record(ChangeKind::Reference { id, path: path.clone(), before, after, field });
        Ok(())
    }

    fn reference_mut(&mut self, id: Uuid, path: &InstancePath) -> Result<&mut String, Rejection> {
        self.remember(id);
        let place = self.places.get(&id).ok_or(Rejection::NoSuchItem(id))?;
        let symbol = match self.items[*place].as_mut() {
            Some(Item::Symbol(symbol)) => symbol,
            Some(_) => return Err(Rejection::NotAllowed("only symbols have references")),
            None => return Err(Rejection::NoSuchItem(id)),
        };
        // Loading a project gives symbols an instance for each use of their sheet.
        let (project, index) = find_symbol_instance(symbol, path).ok_or(Rejection::NoSuchSheet)?;
        Ok(&mut symbol.instances[project].paths[index].reference)
    }

    /// Puts an item into a group, or takes it out.
    pub fn set_member(&mut self, group: Uuid, id: Uuid, is_in: bool) -> Result<(), Rejection> {
        let place = self.groups.get(&id).filter(|(other, _)| *other == group).map(|(_, at)| *at);
        let Item::Group(found) = self.item_mut(group)? else {
            return Err(Rejection::NoSuchItem(group));
        };
        match place {
            None if is_in => {
                found.members.push(id);
                let place = found.members.len() - 1;
                self.groups.insert(id, (group, place));
            }
            // The order of the members does not matter.
            Some(place) if !is_in => {
                found.members.swap_remove(place);
                let last = found.members.get(place).copied();
                self.groups.remove(&id);
                self.groups.extend(last.map(|last| (last, (group, place))));
            }
            _ => return Ok(()),
        }
        self.record(ChangeKind::Member { group, id, is_in });
        Ok(())
    }

    /// Reverses changes, the last one first. If that is not possible for one that the author asked
    /// for, this stops, and [`roll_back`](Self::roll_back) has to follow.
    pub fn reverse_all(&mut self, changes: &[Change]) -> Result<(), Rejection> {
        for step in changes.chunk_by(|a, b| a.step == b.step).rev() {
            let is_asked = step[0].step.is_none();
            if is_asked {
                self.step = None;
            } else {
                self.start_step();
            }
            let count = self.changes.len();
            match step.iter().rev().try_for_each(|change| self.reverse(change)) {
                Err(error) if is_asked => return Err(error),
                Err(_) => self.roll_back_to(count),
                Ok(()) => {}
            }
        }
        Ok(())
    }

    /// Reverses a change, unless what it changed has been changed again since.
    fn reverse(&mut self, change: &Change) -> Result<(), Rejection> {
        let id = change.item();
        self.reverse_kind(&change.kind).map_err(|error| match error {
            // Such as when somebody has deleted the item, or moved something else there.
            Rejection::NoSuchItem(_) | Rejection::IdTaken(_) => Rejection::ChangedSince(id),
            error => error,
        })
    }

    fn reverse_kind(&mut self, kind: &ChangeKind) -> Result<(), Rejection> {
        match kind {
            ChangeKind::Added(item) => {
                let id = item.uuid().copied().unwrap_or(Uuid::NIL);
                if !is_same(self.item(id)?, item) {
                    return Err(Rejection::ChangedSince(id));
                }
                self.remove(id)
            }
            ChangeKind::Removed(item, rank) => self.put((**item).clone(), *rank),
            ChangeKind::Shifted { id, part, by, to } => {
                if Anchor::new(self.item_mut(*id)?, *part) != Some(*to) {
                    return Err(Rejection::ChangedSince(*id));
                }
                let back = distance(*by, Point::ORIGIN).ok_or(Rejection::TooFar)?;
                self.shift(*id, *part, back)
            }
            ChangeKind::Turned { id, turn, about, before, to } => {
                let mut item = self.item(*id)?.clone();
                if Pose::new(&mut item) != *to {
                    return Err(Rejection::ChangedSince(*id));
                }
                let mut own = None;
                if let Item::Symbol(symbol) = &item {
                    own = Some((symbol.rotation, symbol.mirror));
                }
                turn_item(&mut item, turn.back(), *about)?;
                if let (Item::Symbol(symbol), Some(before)) = (&mut item, before) {
                    (symbol.rotation, symbol.mirror) = *before;
                }
                self.put_turned(*id, item, turn.back(), *about, own)
            }
            ChangeKind::Field { id, name, before, after, place, owner } => {
                let position = self.position(*id)?;
                let current = self.fields(*id)?.iter().find(|field| field.name == *name);
                // Where the field is and how it looks is not part of what was changed.
                if current.map(|field| &field.value) != after.as_ref().map(|field| &field.value) {
                    return Err(Rejection::ChangedSince(*id));
                }
                let field = match (current, before) {
                    (Some(current), Some(before)) => {
                        let value = before.value.clone();
                        Some(Box::new(Property { value, ..current.clone() }))
                    }
                    // It comes back to the same place next to its item.
                    (None, Some(before)) => {
                        let position = moved_along(before.position, *owner, position);
                        let position = position.ok_or(Rejection::TooFar)?;
                        Some(Box::new(Property { position, ..(**before).clone() }))
                    }
                    (_, None) => None,
                };
                self.put_field(*id, name, field, *place)
            }
            ChangeKind::Text { id, before, after } => {
                if self.text_mut(*id)? != after {
                    return Err(Rejection::ChangedSince(*id));
                }
                self.set_text(*id, before.clone())
            }
            ChangeKind::Reference { id, path, before, after, field } => {
                if self.reference_mut(*id, path)? != after {
                    return Err(Rejection::ChangedSince(*id));
                }
                self.put_reference(*id, path, before.clone(), field.clone())
            }
            ChangeKind::Member { group, id, is_in } => self.set_member(*group, *id, !is_in),
        }
    }

    /// Whether what has changed can matter for which sheets there are, what they are called, or
    /// their order. That depends on where they are.
    pub fn affects_hierarchy(&self) -> bool {
        self.changes.iter().any(|change| match &change.kind {
            ChangeKind::Added(item) | ChangeKind::Removed(item, _) => {
                matches!(**item, Item::Sheet(_))
            }
            ChangeKind::Shifted { id, .. } | ChangeKind::Turned { id, .. } => {
                matches!(self.item(*id), Ok(Item::Sheet(_)))
            }
            ChangeKind::Field { id, name, .. } => {
                name == SHEET_NAME_FIELD && matches!(self.item(*id), Ok(Item::Sheet(_)))
            }
            _ => false,
        })
    }

    /// The items to change for `ids`: these, and what is in those that are groups.
    pub fn with_members(&self, ids: &[Uuid]) -> Result<Vec<Uuid>, Rejection> {
        let mut seen = HashSet::new();
        let mut found = Vec::new();
        let mut left: Vec<Uuid> = ids.iter().rev().copied().collect();
        ids.iter().try_for_each(|id| self.item(*id).map(drop))?;
        while let Some(id) = left.pop() {
            // Groups can name items that are gone.
            let Ok(item) = self.item(id) else {
                if self.unreadable.contains(&id) {
                    return Err(Rejection::NotAllowed("something in the group could not be read"));
                }
                continue;
            };
            if !seen.insert(id) {
                continue;
            }
            if self.is_locked(id) {
                return Err(Rejection::Locked(id));
            }
            if let Item::Group(group) = item {
                left.extend(group.members.iter().rev());
            }
            found.push(id);
        }
        Ok(found)
    }
}

/// How long something is in a file.
fn written_length(value: &impl ToSexpr) -> usize {
    let context = Context::for_format(FileFormat::Schematic, SCHEMATIC_VERSION);
    // What cannot be written cannot be saved either.
    value.to_sexpr(&context).map_or(0, |value| value.to_string().len())
}

/// Whether two items are the same. The order of what is in a group does not matter.
fn is_same(left: &Item, right: &Item) -> bool {
    let (Item::Group(a), Item::Group(b)) = (left, right) else { return left == right };
    let sorted = |group: &Group| {
        let mut group = group.clone();
        group.members.sort_unstable();
        group
    };
    a.members.len() == b.members.len() && sorted(a) == sorted(b)
}

/// All that is in locked groups, and in groups in these.
fn in_locked_groups(items: &[Option<Item>], places: &HashMap<Uuid, usize>) -> HashSet<Uuid> {
    let mut found = HashSet::new();
    let mut left: Vec<&Item> = items.iter().flatten().filter(|item| is_locked(item)).collect();
    while let Some(item) = left.pop() {
        let Item::Group(group) = item else { continue };
        for &id in &group.members {
            if found.insert(id) {
                left.extend(places.get(&id).and_then(|&place| items[place].as_ref()));
            }
        }
    }
    found
}

/// What is in a group, with the group and the place in it.
fn places_in(group: &Group) -> impl Iterator<Item = (Uuid, (Uuid, usize))> {
    let members = group.members.iter().enumerate();
    members.map(|(place, &member)| (member, (group.uuid, place)))
}

/// The cells of a table, with the table and the place in it.
fn cells_of(table: &Table) -> impl Iterator<Item = (Uuid, (Uuid, usize))> {
    let cells = table.cells.iter().enumerate();
    cells.map(|(place, cell)| (cell.content.uuid, (table.uuid, place)))
}

/// What is known of a file besides what is in it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Known {
    /// All IDs that something has or had, which new items cannot have: those of items and their
    /// parts, and what groups name. That can be gone, and something new should not get into a group
    /// that way.
    ///
    /// New items cannot have [derived](Uuid::derive) IDs either. Those that are not in the file as
    /// it was at first are not listed: those of pins that it does not mention, since a symbol with
    /// many pins can be there many times, and those that commands make up.
    ids: HashSet<Uuid>,

    /// A number for each item, which rises in their order. If one is gone, the change that did it
    /// has its number, so that it can come back to the same place.
    ranks: Vec<u64>,
    next_rank: u64,

    /// The definitions that new symbols came with.
    pub definitions: Added,
}

impl Known {
    pub fn new(schematic: &Schematic) -> Self {
        let items = &schematic.items;
        let mut ids = HashSet::from([schematic.uuid]);
        ids.extend(items.iter().filter_map(Item::uuid));
        ids.extend(items.iter().flat_map(parts_of));
        let next_rank = items.len() as u64;
        Self { ids, ranks: (0..next_rank).collect(), next_rank, definitions: Added::default() }
    }

    #[cfg(test)]
    pub fn count_ids(&self) -> usize {
        self.ids.len()
    }

    fn remove(&mut self, ids: &[Uuid]) {
        ids.iter().for_each(|id| {
            self.ids.remove(id);
        });
    }

    /// Goes back to what [`Editor::before`] gave. Returns the items.
    pub fn go_back(&mut self, (ranked, new_ids): (Vec<(u64, Item)>, Vec<Uuid>)) -> Vec<Item> {
        self.remove(&new_ids);
        let items;
        (self.ranks, items) = ranked.into_iter().unzip();
        items
    }
}

/// The IDs of the parts of an item, and those that it names.
fn parts_of(item: &Item) -> Vec<Uuid> {
    match item {
        Item::Symbol(symbol) => symbol.pins.iter().map(|pin| pin.uuid).collect(),
        Item::Sheet(sheet) => sheet.pins.iter().map(|pin| pin.uuid).collect(),
        Item::Table(table) => table.cells.iter().map(|cell| cell.content.uuid).collect(),
        Item::Group(group) => group.members.clone(),
        // It is written back as it was, so this is everything in it that looks like an ID.
        Item::Invalid(invalid) => {
            let mut found = Vec::new();
            let mut left = vec![&invalid.value];
            while let Some(value) = left.pop() {
                found.extend(value.as_atom().and_then(|atom| atom.text().parse::<Uuid>().ok()));
                left.extend(value.as_list().into_iter().flat_map(|list| &list.items));
            }
            found
        }
        _ => Vec::new(),
    }
}

impl Change {
    /// The item that this added or removed, if so.
    pub fn own_item(&self) -> Option<&Item> {
        match &self.kind {
            ChangeKind::Added(item) | ChangeKind::Removed(item, _) => Some(item),
            _ => None,
        }
    }

    /// About how much memory this takes. It decides on what can be undone, so it has to be the same
    /// everywhere, whatever the size of things is there.
    pub fn memory(&self) -> usize {
        let contents = match &self.kind {
            ChangeKind::Added(item) | ChangeKind::Removed(item, _) => {
                ITEM + written_length(&**item)
            }
            ChangeKind::Field { name, before, after, .. } => {
                let fields = [before, after].into_iter().flatten();
                name.len() + fields.map(|field| FIELD + written_length(&**field)).sum::<usize>()
            }
            ChangeKind::Text { before, after, .. } => before.len() + after.len(),
            ChangeKind::Reference { path, before, after, field, .. } => {
                let texts = before.len() + after.len() + field.as_ref().map_or(0, String::len);
                path.0.len() * size_of::<Uuid>() + texts
            }
            ChangeKind::Shifted { .. } | ChangeKind::Turned { .. } | ChangeKind::Member { .. } => 0,
        };
        CHANGE + contents
    }

    /// The use of the sheet that this is about, if it is not about all.
    pub fn sheet(&self) -> Option<&InstancePath> {
        match &self.kind {
            ChangeKind::Reference { path, .. } => Some(path),
            _ => None,
        }
    }

    /// The item that was changed.
    fn item(&self) -> Uuid {
        match &self.kind {
            ChangeKind::Added(item) | ChangeKind::Removed(item, _) => {
                item.uuid().copied().unwrap_or(Uuid::NIL)
            }
            ChangeKind::Shifted { id, .. }
            | ChangeKind::Turned { id, .. }
            | ChangeKind::Field { id, .. }
            | ChangeKind::Text { id, .. }
            | ChangeKind::Reference { id, .. }
            | ChangeKind::Member { group: id, .. } => *id,
        }
    }
}

fn is_locked(item: &Item) -> bool {
    match item {
        Item::Symbol(item) => item.locked,
        Item::Sheet(item) => item.locked,
        Item::Line(item) => item.locked,
        Item::BusEntry(item) => item.locked,
        Item::Junction(item) => item.locked,
        Item::NoConnect(item) => item.locked,
        Item::Shape(item) => item.locked,
        Item::RuleArea(item) => item.locked,
        Item::Text(item) => item.locked,
        Item::Label(item) => item.locked,
        Item::TextBox(item) => item.locked,
        Item::Table(item) => item.locked,
        Item::Image(item) => item.locked,
        Item::Group(item) => item.locked,
        Item::Invalid(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// They are the same everywhere, so they have to be enough where pointers are large.
    #[test]
    fn sizes_are_enough() {
        assert!(size_of::<Change>() <= CHANGE, "{}", size_of::<Change>());
        assert!(size_of::<Item>() <= ITEM, "{}", size_of::<Item>());
        assert!(size_of::<Property>() <= FIELD, "{}", size_of::<Property>());
    }
}
