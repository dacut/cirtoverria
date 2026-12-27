//! Where items are, and where they connect.

use {
    cva_kicad_common::{Point, Property, SchCoord, Uuid},
    cva_kicad_project::strip_virtual_root,
    cva_kicad_schematic::{Item, Line, LineKind, PlacedSymbol, ShapeKind},
    cva_kicad_symbol::{Pin, PinType, Symbol, Unit},
    std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, hash_map::Entry},
};

/// The pins of a symbol's definition, by the units that they are part of.
type Pins<'a> = BTreeMap<u32, Vec<(&'a Unit, &'a Pin)>>;

/// The definitions of the symbols on a sheet.
pub(crate) struct Definitions<'a> {
    /// The pins of each, by its name.
    symbols: HashMap<&'a str, Pins<'a>>,

    /// The paths of the sheets that show the file, without KiCad's virtual root.
    uses: HashSet<Vec<Uuid>>,
}

impl<'a> Definitions<'a> {
    pub fn new(symbols: &'a [Symbol], uses: HashSet<Vec<Uuid>>) -> Self {
        let mut definitions = HashMap::new();
        for symbol in symbols {
            // As `Schematic::lib_symbol`, which searches all of them.
            let Entry::Vacant(entry) = definitions.entry(symbol.name.as_str()) else { continue };
            let mut by_unit = Pins::new();
            for unit in &symbol.units {
                let pins = unit.items.iter().filter_map(|item| Some((unit, item.as_pin()?)));
                by_unit.entry(unit.unit).or_default().extend(pins);
            }
            entry.insert(by_unit);
        }
        Self { symbols: definitions, uses }
    }

    /// The units of a symbol that are shown. Each use of the sheet can have another one.
    fn units(&self, symbol: &PlacedSymbol) -> BTreeSet<u32> {
        let instances = symbol.instances.iter().flat_map(|project| &project.paths);
        let mut units: BTreeSet<u32> = instances
            .filter(|instance| self.uses.contains(strip_virtual_root(&instance.path)))
            .map(|instance| u32::try_from(instance.unit).unwrap_or(0))
            .collect();
        if units.is_empty() {
            units.insert(u32::try_from(symbol.unit).unwrap_or(0));
        }
        units
    }

    /// The pins of the units of a symbol that are shown, in lists. Without its definition, it has
    /// none.
    fn pins(&self, symbol: &PlacedSymbol) -> impl Iterator<Item = &[(&'a Unit, &'a Pin)]> {
        let name = symbol.lib_name.as_deref().filter(|name| !name.is_empty());
        let by_unit = self.symbols.get(name.unwrap_or(&symbol.lib_id));
        let mut units = self.units(symbol);
        // What is part of unit 0 is in all others, and unit 0 of a symbol stands for all.
        if !units.insert(0) {
            units.extend(by_unit.into_iter().flat_map(BTreeMap::keys));
        }
        // There can be many others, so this does not look at them.
        let shown = units.into_iter().filter_map(move |unit| by_unit?.get(&unit));
        shown.map(Vec::as_slice)
    }

    /// How many pins the symbols among some items have, without listing them. This includes those
    /// of body styles that are not shown.
    pub fn count_pins<'i>(&self, items: impl Iterator<Item = &'i Item>) -> usize {
        let symbols = items.filter_map(|item| match item {
            Item::Symbol(symbol) => Some(symbol),
            _ => None,
        });
        symbols.map(|symbol| self.pins(symbol).map(<[_]>::len).sum::<usize>()).sum()
    }

    /// Where the pins of a symbol are, in all uses of the sheet, and whether they can be connected.
    /// Without its definition, it has none. For those that are too far away, this gives `None`.
    fn pin_positions(&self, symbol: &PlacedSymbol) -> Vec<(Option<Point>, bool)> {
        let placement = symbol.placement();
        let body_style = u32::try_from(symbol.body_style).unwrap_or(0);
        let pins = self.pins(symbol).flatten();
        let pins = pins.filter(|(part, _)| part.is_part_of(part.unit, body_style));
        // The same as `alternate_of` gives, without searching for each of what can be many pins.
        let selected = symbol.pins.iter().filter_map(|pin| {
            let name = pin.alternate.as_deref().filter(|name| !name.is_empty())?;
            Some((pin.number.as_str(), name))
        });
        let selected: HashMap<&str, &str> = selected.collect();
        let is_connectable = |pin: &Pin| {
            let function =
                selected.get(pin.number.as_str()).and_then(|&name| pin.alternates.get(name));
            let own_type = pin.electrical_type;
            function.map_or(own_type, |function| function.electrical_type) != PinType::NoConnect
        };
        pins.map(|&(_, pin)| {
            let [x, y] = placement.place(pin.position).map(|along| along.try_into().ok());
            let position = x.zip(y).map(|(x, y)| Point::new(SchCoord(x), SchCoord(y)));
            (position, is_connectable(pin))
        })
        .collect()
    }

    /// Where other items can connect to an item, besides anywhere along a wire or bus. This leaves
    /// out where a file cannot say that something is.
    pub fn connection_points(&self, item: &Item) -> Vec<Point> {
        let found = self.all_connection_points(item).into_iter().flatten();
        found.filter(|&point| is_in_range(point)).collect()
    }

    /// The [connection points](Self::connection_points), and those of pins that connect to nothing.
    /// In KiCad's netlist, these join wires that cross there, as anything does, but are not
    /// connected to them.
    pub fn occupied_points(&self, item: &Item) -> Vec<Point> {
        let Item::Symbol(symbol) = item else { return self.connection_points(item) };
        let pins = self.pin_positions(symbol).into_iter().filter_map(|(position, _)| position);
        pins.filter(|&point| is_in_range(point)).collect()
    }

    /// Whether an item can be moved, with all that connects to it: whether a file can say where its
    /// connection points are, and where they are then.
    pub fn can_be_moved(&self, item: &Item, by: Point) -> bool {
        let found = self.all_connection_points(item);
        found.into_iter().all(|at| at.is_some_and(|at| is_in_range(at) && moved(at, by).is_some()))
    }

    fn all_connection_points(&self, item: &Item) -> Vec<Option<Point>> {
        let points = match item {
            Item::Symbol(symbol) => {
                let pins = self.pin_positions(symbol).into_iter();
                return pins.filter(|&(_, connects)| connects).map(|(at, _)| at).collect();
            }
            Item::Sheet(sheet) => sheet.pins.iter().map(|pin| pin.position).collect(),
            Item::Line(line) if is_connectable(line) => vec![line.start, line.end],
            Item::BusEntry(entry) => {
                return vec![Some(entry.position), moved(entry.position, entry.size)];
            }
            Item::Junction(junction) => vec![junction.position],
            Item::NoConnect(marker) => vec![marker.position],
            Item::Label(label) => vec![label.position],
            _ => Vec::new(),
        };
        points.into_iter().map(Some).collect()
    }
}

/// Calls a function with every position in an item, including those of its fields and pins.
pub(crate) fn for_each_position(item: &mut Item, visit: &mut impl FnMut(&mut Point)) {
    let fields = |fields: &mut Vec<Property>, visit: &mut dyn FnMut(&mut Point)| {
        fields.iter_mut().for_each(|field| visit(&mut field.position));
    };
    match item {
        Item::Symbol(symbol) => {
            visit(&mut symbol.position);
            fields(&mut symbol.properties, visit);
        }
        Item::Sheet(sheet) => {
            visit(&mut sheet.position);
            fields(&mut sheet.properties, visit);
            sheet.pins.iter_mut().for_each(|pin| visit(&mut pin.position));
        }
        Item::Label(label) => {
            visit(&mut label.position);
            fields(&mut label.properties, visit);
        }
        Item::Line(line) => {
            visit(&mut line.start);
            visit(&mut line.end);
        }
        Item::BusEntry(entry) => visit(&mut entry.position),
        Item::Junction(junction) => visit(&mut junction.position),
        Item::NoConnect(marker) => visit(&mut marker.position),
        Item::Text(text) => visit(&mut text.position),
        Item::TextBox(text) => visit(&mut text.position),
        Item::Table(table) => {
            table.cells.iter_mut().for_each(|cell| visit(&mut cell.content.position));
        }
        Item::Image(image) => visit(&mut image.position),
        Item::RuleArea(area) => area.outline.points.iter_mut().for_each(visit),
        Item::Shape(shape) => match &mut shape.kind {
            ShapeKind::Arc(arc) => {
                [&mut arc.start, &mut arc.mid, &mut arc.end].into_iter().for_each(visit);
            }
            ShapeKind::Bezier(curve) => curve.points.iter_mut().for_each(visit),
            ShapeKind::Circle(circle) => visit(&mut circle.center),
            ShapeKind::Ellipse(ellipse) => visit(&mut ellipse.center),
            ShapeKind::Polyline(line) => line.points.iter_mut().for_each(visit),
            ShapeKind::Rectangle(rectangle) => {
                visit(&mut rectangle.start);
                visit(&mut rectangle.end);
            }
        },
        Item::Group(_) | Item::Invalid(_) => {}
    }
}

/// Whether a file can say where a point is. What is farther away would be somewhere else once the
/// file is read again.
pub(crate) fn is_in_range(point: Point) -> bool {
    let limit = SchCoord::from_mm(f64::MAX).0.unsigned_abs();
    [point.x, point.y].iter().all(|coordinate| coordinate.0.unsigned_abs() <= limit)
}

/// `point`, moved, or `None` if a file cannot say where that is.
pub(crate) fn moved(point: Point, by: Point) -> Option<Point> {
    let coordinate = |from: SchCoord, by: SchCoord| from.0.checked_add(by.0).map(SchCoord);
    let point = Point::new(coordinate(point.x, by.x)?, coordinate(point.y, by.y)?);
    is_in_range(point).then_some(point)
}

/// `point`, moved by as far as it is from one place to another, or `None` if a file cannot say
/// where that is. The distance alone can be more than coordinates can say.
pub(crate) fn moved_along(point: Point, from: Point, to: Point) -> Option<Point> {
    let coordinate = |along: SchCoord, from: SchCoord, to: SchCoord| {
        let moved = i64::from(along.0) + i64::from(to.0) - i64::from(from.0);
        moved.try_into().ok().map(SchCoord)
    };
    let x = coordinate(point.x, from.x, to.x)?;
    let y = coordinate(point.y, from.y, to.y)?;
    Some(Point::new(x, y)).filter(|&point| is_in_range(point))
}

/// How far it is from one point to another, or `None` if coordinates cannot say it.
pub(crate) fn distance(from: Point, to: Point) -> Option<Point> {
    let coordinate = |from: SchCoord, to: SchCoord| to.0.checked_sub(from.0).map(SchCoord);
    Some(Point::new(coordinate(from.x, to.x)?, coordinate(from.y, to.y)?))
}

/// Whether a line connects things, which graphic lines do not.
pub(crate) fn is_connectable(line: &Line) -> bool {
    line.kind != LineKind::Graphic
}

/// A direction, as the smallest whole numbers that have it.
pub(crate) type Direction = (i64, i64);

/// The direction from one point to another, or `None` if they are the same.
pub(crate) fn direction(from: Point, to: Point) -> Option<Direction> {
    let x = i64::from(to.x.0) - i64::from(from.x.0);
    let y = i64::from(to.y.0) - i64::from(from.y.0);
    let (mut a, mut b) = (x.abs(), y.abs());
    while b != 0 {
        (a, b) = (b, a % b);
    }
    (a != 0).then(|| (x / a, y / a))
}

/// The direction the other way.
pub(crate) fn opposite((x, y): Direction) -> Direction {
    (-x, -y)
}

/// The endless line through a point in a direction. It is the same for all points on it.
pub(crate) type Carrier = (Direction, i128);

/// The endless line through a point in a direction or its opposite.
pub(crate) fn carrier(point: Point, direction: Direction) -> Carrier {
    let (x, y) = direction.max(opposite(direction));
    let offset = i128::from(point.x.0) * i128::from(y) - i128::from(point.y.0) * i128::from(x);
    ((x, y), offset)
}
