//! Turning and mirroring items.

use {
    crate::{
        Rejection, Turn,
        geometry::{for_each_position, is_in_range},
    },
    cva_kicad_common::{Angle, HorizontalAlign, Justify, Point, Property, SchCoord},
    cva_kicad_schematic::{Item, LabelKind, Mirror, PlacedSymbol, ShapeKind},
};

/// The usual grid of schematics, 1.27 mm. Pins and wires are on it, and stay so.
const GRID: i64 = 12_700;

impl Turn {
    /// The one that reverses this.
    pub(crate) fn back(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
            Self::Sideways | Self::UpsideDown => self,
        }
    }

    /// Turns a direction, with *y* pointing down.
    fn turn(self, [x, y]: [i64; 2]) -> [i64; 2] {
        match self {
            Self::Left => [y, -x],
            Self::Right => [-y, x],
            Self::Sideways => [-x, y],
            Self::UpsideDown => [x, -y],
        }
    }

    /// Where a point is after this, or `None` if a file cannot say where that is.
    fn place(self, point: Point, about: Point) -> Option<Point> {
        let from = [point.x.to_i64() - about.x.to_i64(), point.y.to_i64() - about.y.to_i64()];
        let [x, y] = self.turn(from);
        let coordinate =
            |along: i64, about: SchCoord| i32::try_from(along + about.to_i64()).ok().map(SchCoord);
        let point = Point::new(coordinate(x, about.x)?, coordinate(y, about.y)?);
        Some(point).filter(|&point| is_in_range(point))
    }
}

/// Around which point items are turned: a single one that has a position of its own around that,
/// and others around the point of the grid that is closest to their middle.
pub(crate) fn center<'a>(items: impl Iterator<Item = &'a Item>) -> Option<Point> {
    let mut points = Vec::new();
    let mut count = 0;
    for item in items {
        let before = points.len();
        match item {
            // Their fields can be anywhere.
            Item::Symbol(symbol) => points.push(symbol.position),
            Item::Label(label) => points.push(label.position),
            item => for_each_position(&mut item.clone(), &mut |point| points.push(*point)),
        }
        // Groups have none.
        count += usize::from(points.len() > before);
    }
    if let ([only], 1) = (points.as_slice(), count) {
        return Some(*only);
    }
    let middle = |along: fn(&Point) -> i64| {
        let (first, last) = (points.iter().map(along).min()?, points.iter().map(along).max()?);
        let steps = first.midpoint(last) as f64 / GRID as f64;
        i32::try_from(steps.round() as i64 * GRID).ok().map(SchCoord)
    };
    Some(Point::new(middle(|point| point.x.to_i64())?, middle(|point| point.y.to_i64())?))
}

/// Turns an item. If this fails, it can be anything.
pub(crate) fn turn_item(item: &mut Item, turn: Turn, about: Point) -> Result<(), Rejection> {
    match item {
        Item::Symbol(symbol) => turn_symbol(symbol, turn),
        Item::Label(label) => {
            // The text of these is across the line that they are drawn at.
            let is_across = label.kind == LabelKind::Directive;
            turn_label(&mut label.angle, &mut label.effects.justify, turn, is_across);
            label.properties.iter_mut().for_each(|field| turn_field(field, turn));
        }
        Item::Text(text) => turn_text(&mut text.angle, &mut text.effects.justify, turn),
        Item::BusEntry(entry) => {
            // This is a distance, and not a point.
            let size = turn.place(entry.size, Point::ORIGIN);
            entry.size = size.ok_or(Rejection::TooFar)?;
        }
        Item::Shape(shape) if matches!(shape.kind, ShapeKind::Ellipse(_)) => {
            return Err(Rejection::NotAllowed("ellipses cannot be turned here yet"));
        }
        Item::Line(_)
        | Item::Junction(_)
        | Item::NoConnect(_)
        | Item::Shape(_)
        | Item::RuleArea(_)
        | Item::Group(_) => {}
        Item::Sheet(_) => return Err(Rejection::NotAllowed("sheets cannot be turned here yet")),
        Item::TextBox(_) | Item::Table(_) | Item::Image(_) | Item::Invalid(_) => {
            return Err(Rejection::NotAllowed(
                "text boxes, tables, and images cannot be turned here yet",
            ));
        }
    }
    let mut is_too_far = false;
    for_each_position(item, &mut |point| match turn.place(*point, about) {
        Some(turned) => *point = turned,
        None => is_too_far = true,
    });
    if is_too_far { Err(Rejection::TooFar) } else { Ok(()) }
}

/// The fields of a symbol are drawn as if they were turned with it, so only their positions change.
fn turn_symbol(symbol: &mut PlacedSymbol, turn: Turn) {
    let [x1, y1, x2, y2] = symbol.placement().matrix.map(i64::from);
    // The columns are where the axes point to.
    let ([x1, x2], [y1, y2]) = (turn.turn([x1, x2]), turn.turn([y1, y2]));
    let wanted = [x1, y1, x2, y2];
    // Each can be written in two ways. KiCad writes the first of these.
    let ways = [Mirror::None, Mirror::X, Mirror::Y]
        .into_iter()
        .flat_map(|mirror| [0, 90, 180, 270].map(|rotation| (rotation, mirror)))
        .filter(|way| *way != (180, Mirror::X));
    let mut turned = PlacedSymbol::new("");
    for (rotation, mirror) in ways {
        (turned.rotation, turned.mirror) = (rotation, mirror);
        if turned.placement().matrix.map(i64::from) == wanted {
            (symbol.rotation, symbol.mirror) = (rotation, mirror);
            return;
        }
    }
}

/// How many quarters of a full turn an angle is, from 0 to 3.
fn quarters(angle: Angle) -> i64 {
    ((angle.degrees() / 90.0).round() as i64).rem_euclid(4)
}

fn flip(justify: &mut Justify) {
    justify.horizontal = match justify.horizontal {
        HorizontalAlign::Left => HorizontalAlign::Right,
        HorizontalAlign::Center => HorizontalAlign::Center,
        HorizontalAlign::Right => HorizontalAlign::Left,
    };
}

/// Labels point in one of four directions. Text is never upside down, so in two of them, it ends
/// at the label's position.
fn turn_label(angle: &mut Angle, justify: &mut Justify, turn: Turn, is_across: bool) {
    let before = quarters(*angle);
    let after = match turn {
        Turn::Left => before + 1,
        Turn::Right => before + 3,
        Turn::Sideways | Turn::UpsideDown => {
            let is_along = (before % 2 == 0) == (turn == Turn::Sideways);
            before + if is_along == is_across { 0 } else { 2 }
        }
    } % 4;
    if (before < 2) != (after < 2) {
        flip(justify);
    }
    *angle = Angle(after as f64 * 90.0);
}

/// Text is horizontal or vertical, and never upside down.
fn turn_text(angle: &mut Angle, justify: &mut Justify, turn: Turn) {
    let is_vertical = quarters(*angle) % 2 == 1;
    let is_flipped = match turn {
        Turn::Left | Turn::UpsideDown => is_vertical,
        Turn::Right | Turn::Sideways => !is_vertical,
    };
    if is_flipped {
        flip(justify);
    }
    if matches!(turn, Turn::Left | Turn::Right) {
        *angle = Angle(angle.degrees() + if is_vertical { -90.0 } else { 90.0 });
    }
}

fn turn_field(field: &mut Property, turn: Turn) {
    turn_text(&mut field.angle, &mut field.effects.justify, turn);
}
