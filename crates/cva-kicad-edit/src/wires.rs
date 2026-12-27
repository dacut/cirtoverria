//! Finding the wires at a point, and the points on a wire.

use {
    crate::geometry::{Carrier, Direction, carrier, direction, is_connectable, opposite},
    cva_kicad_common::{Point, SchCoord, Uuid},
    cva_kicad_schematic::{Item, Line, LineKind},
    cva_point_tree::{PointTree, Position, turn},
    std::{
        cell::OnceCell,
        collections::{BTreeMap, BTreeSet, HashMap},
        ops::Bound,
        rc::Rc,
    },
};

/// How a wire or bus is at a point.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Meets {
    /// One of its ends is there. It leaves in this direction.
    End(Direction),

    /// It goes through, in this direction and its opposite.
    Through(Direction),
}

/// A wire or bus at a point.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Met {
    pub id: Uuid,
    pub how: Meets,
}

/// The wires on one endless line, to find those that touch a part of it.
#[derive(Default)]
struct InLine {
    /// Both ends of each, by the one that comes first, which is also their order on the line.
    ///
    /// They are kept apart by size: those of size *n* are shorter than 2ⁿ along the axis that is
    /// looked at. So those that start farther away from a point do not get to it, and nobody has
    /// to look at them, even if there are also some that are much longer.
    by_size: BTreeMap<u32, BTreeSet<(Point, Point, Uuid)>>,
}

/// How long a line is along the x-axis, or along the y-axis if it is vertical, as a power of two.
fn size(first: Point, last: Point) -> u32 {
    let along = |a: SchCoord, b: SchCoord| i64::from(a.0).abs_diff(i64::from(b.0));
    let x = along(first.x, last.x);
    u64::BITS - (if x == 0 { along(first.y, last.y) } else { x }).leading_zeros()
}

impl InLine {
    /// Those that a part of the line touches.
    fn touching(&self, towards: Direction, start: Point, end: Point) -> impl Iterator<Item = Uuid> {
        let (first, last) = (start.min(end), start.max(end));
        let is_vertical = towards.0 == 0;
        self.by_size.iter().flat_map(move |(&size, lines)| {
            let least = |from: SchCoord| {
                let least = (i64::from(from.0) - (1_i64 << size)).max(i32::MIN.into());
                SchCoord(i32::try_from(least).unwrap_or(from.0))
            };
            let least = if is_vertical {
                Point::new(first.x, least(first.y))
            } else {
                // Then *x* alone says where a point is.
                Point::new(least(first.x), SchCoord(i32::MIN))
            };
            let none = Point::new(SchCoord(i32::MIN), SchCoord(i32::MIN));
            let near = lines.range((least, none, Uuid::NIL)..);
            near.take_while(move |(start, ..)| *start <= last)
                .filter(move |(_, end, _)| *end >= first)
                .map(|&(.., id)| id)
        })
    }
}

/// The wires on one endless line, to find those that go through a point. This does not look at
/// those that only end there, of which there can be many.
#[derive(Default)]
struct Crossing {
    /// By size, as in [`InLine`]. There are marks on the line, 2ⁿ⁻¹ apart for size *n*, so each
    /// wire of this size goes over one of them, or a few. It is kept with the first of these.
    by_mark: BTreeMap<u32, BTreeMap<i64, Marked>>,
}

/// The wires that go over a mark.
#[derive(Default)]
struct Marked {
    /// By the end that comes first on the line, and by the other one.
    by_first: BTreeSet<(Point, Uuid)>,
    by_last: BTreeSet<(Point, Uuid)>,
}

impl Crossing {
    /// How far apart the marks for wires of a size are.
    fn step(size: u32) -> i64 {
        1 << size.saturating_sub(1)
    }

    /// The size of a wire, and its mark. Mark *k* is half a unit behind *k* steps, so that no wire
    /// ends at one.
    fn mark(towards: Direction, first: Point, last: Point) -> (u32, i64) {
        let size = size(first, last);
        (size, -(-place(towards, first)).div_euclid(Self::step(size)))
    }

    fn insert(&mut self, towards: Direction, first: Point, last: Point, id: Uuid) {
        let (size, mark) = Self::mark(towards, first, last);
        let marked = self.by_mark.entry(size).or_default().entry(mark).or_default();
        marked.by_first.insert((first, id));
        marked.by_last.insert((last, id));
    }

    fn remove(&mut self, towards: Direction, first: Point, last: Point, id: Uuid) {
        let (size, mark) = Self::mark(towards, first, last);
        let Some(marks) = self.by_mark.get_mut(&size) else { return };
        let Some(marked) = marks.get_mut(&mark) else { return };
        marked.by_first.remove(&(first, id));
        marked.by_last.remove(&(last, id));
        if marked.by_first.is_empty() {
            marks.remove(&mark);
        }
    }

    fn through(&self, towards: Direction, point: Point) -> impl Iterator<Item = Uuid> {
        let at = place(towards, point);
        self.by_mark.iter().flat_map(move |(&size, marks)| {
            // Wires of this size are shorter than two steps.
            let step = Self::step(size);
            let near = at.div_euclid(step) - 2..=at.div_euclid(step) + 3;
            marks.range(near).flat_map(move |(mark, marked)| {
                // All of them go over the mark, so only the end on the other side of the point
                // matters.
                let is_behind = mark * step >= at;
                let (firsts, lasts) = if is_behind {
                    (Some(&marked.by_first), None)
                } else {
                    (None, Some(&marked.by_last))
                };
                let firsts = firsts.into_iter().flatten().take_while(move |(end, _)| *end < point);
                let lasts = lasts.into_iter().flat_map(|lasts| lasts.iter().rev());
                let lasts = lasts.take_while(move |(end, _)| *end > point);
                firsts.chain(lasts).map(|&(_, id)| id)
            })
        })
    }
}

/// Where a point is on an endless line, along the axis that [`size`] looks at.
fn place(towards: Direction, point: Point) -> i64 {
    i64::from(if towards.0 == 0 { point.y.0 } else { point.x.0 })
}

/// The wires and buses of a sheet, by where they are. Those without a length are left out.
#[derive(Default)]
pub(crate) struct Wires {
    /// Where anything connects.
    pub points: Rc<Points>,

    lines: HashMap<Uuid, (Point, Point)>,
    by_carrier: HashMap<(Carrier, LineKind), Crossing>,

    /// Those that end at a point, by the direction in which they leave it.
    by_end: HashMap<Contact, BTreeMap<Direction, BTreeSet<Uuid>>>,

    /// Those that can be one with others in the same line, by their [style](Style).
    by_style: HashMap<(Carrier, Style), InLine>,

    /// For each of the points, the directions of the wires that can go through it and are neither
    /// horizontal nor vertical. Each can have a direction of its own, so there is no other way to
    /// tell without looking at all of them.
    slanted: HashMap<Contact, Vec<Direction>>,
}

/// A point where wires connect, or one where buses do. Those that only touch each other do not.
pub(crate) type Contact = (Point, LineKind);

/// Stands for all but the places of a wire. If it is not the same for two, they cannot be one.
pub(crate) type Style = u64;

/// The directions along the axes, as they are in a [`Carrier`].
const AXES: [Direction; 2] = [(0, 1), (1, 0)];

impl Wires {
    /// The wires among some items. The points are those where anything connects.
    pub fn new<'a>(items: impl Iterator<Item = &'a Item>, points: Rc<Points>) -> Self {
        let mut wires = Self { points, ..Self::default() };
        for item in items {
            if let Item::Line(line) = item {
                wires.insert(line, None);
            }
        }
        wires
    }

    /// Adds a wire. Without a style, it is not one that others can be [one](Self::like) with.
    pub fn insert(&mut self, line: &Line, style: Option<Style>) {
        let Some(towards) = direction(line.start, line.end).filter(|_| is_connectable(line)) else {
            return;
        };
        let carrier = carrier(line.start, towards);
        self.lines.insert(line.uuid, (line.start, line.end));
        let (first, last) = (line.start.min(line.end), line.start.max(line.end));
        let is_slanted = !AXES.contains(&carrier.0);
        let in_line = self.by_carrier.entry((carrier, line.kind)).or_insert_with(|| {
            // This is for all wires on the endless line, so that many that cover each other do not
            // take longer.
            let points = is_slanted.then(|| self.points.in_line(line.start, carrier.0));
            for point in points.into_iter().flatten() {
                self.slanted.entry((point, line.kind)).or_default().push(carrier.0);
            }
            Crossing::default()
        });
        in_line.insert(carrier.0, first, last, line.uuid);
        if let Some(style) = style {
            let in_line = self.by_style.entry((carrier, style)).or_default();
            in_line.by_size.entry(size(first, last)).or_default().insert((first, last, line.uuid));
        }
        for (end, exit) in [(line.start, towards), (line.end, opposite(towards))] {
            let ending = self.by_end.entry((end, line.kind)).or_default();
            ending.entry(exit).or_default().insert(line.uuid);
        }
    }

    /// Removes a wire that was added with this style.
    pub fn remove(&mut self, line: &Line, style: Option<Style>) {
        let Some((start, end)) = self.lines.remove(&line.uuid) else { return };
        let Some(towards) = direction(start, end) else { return };
        let carrier = carrier(start, towards);
        let (first, last) = (start.min(end), start.max(end));
        if let Some(in_line) = self.by_carrier.get_mut(&(carrier, line.kind)) {
            in_line.remove(carrier.0, first, last, line.uuid);
        }
        if let Some(in_line) = style.and_then(|style| self.by_style.get_mut(&(carrier, style)))
            && let Some(lines) = in_line.by_size.get_mut(&size(first, last))
        {
            lines.remove(&(first, last, line.uuid));
        }
        for (end, exit) in [(start, towards), (end, opposite(towards))] {
            if let Some(ending) = self.by_end.get_mut(&(end, line.kind))
                && let Some(lines) = ending.get_mut(&exit)
            {
                lines.remove(&line.uuid);
                if lines.is_empty() {
                    ending.remove(&exit);
                }
            }
        }
    }

    /// The wires that end at a point, with the direction in which they leave it.
    pub fn ending_at(&self, contact: Contact) -> impl Iterator<Item = (Direction, Uuid)> {
        let ending = self.by_end.get(&contact).into_iter().flatten();
        ending.flat_map(|(&exit, lines)| lines.iter().map(move |&id| (exit, id)))
    }

    /// The directions in which wires leave a point where they end.
    pub fn exits_of_ends(&self, contact: Contact) -> impl Iterator<Item = Direction> {
        self.by_end.get(&contact).into_iter().flat_map(|ending| ending.keys().copied())
    }

    /// The directions in which wires leave a point that they go through.
    pub fn exits_of_others(&self, contact: Contact) -> impl Iterator<Item = Direction> {
        // Of those that cover each other, one is enough.
        let found = self.directions_at(contact.0, contact.1).filter(move |&towards| {
            self.through_towards(contact.0, contact.1, towards).next().is_some()
        });
        found.flat_map(|towards| Meets::Through(towards).exits())
    }

    /// Whether wires of different directions meet at a point, so that there are more than one could
    /// have.
    pub fn do_meet(&self, contact: Contact) -> bool {
        let exits = self.exits_of_ends(contact).chain(self.exits_of_others(contact));
        exits.collect::<BTreeSet<_>>().len() >= 3
    }

    /// The wires on the same endless line as one that touch it and have the same style, including
    /// itself.
    pub fn like(&self, line: &Line, style: Style) -> impl Iterator<Item = Uuid> {
        let (start, end) = (line.start, line.end);
        direction(start, end).into_iter().flat_map(move |towards| {
            let in_line = self.by_style.get(&(carrier(start, towards), style)).into_iter();
            in_line.flat_map(move |in_line| in_line.touching(towards, start, end))
        })
    }

    /// The directions of wires that can go through a point.
    fn directions_at(&self, point: Point, kind: LineKind) -> impl Iterator<Item = Direction> {
        let slanted = self.slanted.get(&(point, kind)).into_iter().flatten().copied();
        AXES.into_iter().chain(slanted)
    }

    fn through_towards(
        &self,
        point: Point,
        kind: LineKind,
        towards: Direction,
    ) -> impl Iterator<Item = Uuid> {
        let in_line = self.by_carrier.get(&(carrier(point, towards), kind)).into_iter();
        in_line.flat_map(move |in_line| in_line.through(towards, point))
    }

    /// The wires that go through a point, with their directions.
    pub fn through(&self, (point, kind): Contact) -> impl Iterator<Item = (Direction, Uuid)> {
        self.directions_at(point, kind).flat_map(move |towards| {
            self.through_towards(point, kind, towards).map(move |id| (towards, id))
        })
    }

    /// All wires that end at a point or go through it, those that end there first. The point has to
    /// be one of the [points](Self::points): at others, slanted wires that go through are left out.
    ///
    /// Files can have many that cover each other, so nobody should keep these for many points.
    pub fn at(&self, contact: Contact) -> impl Iterator<Item = Met> {
        let ending = self.ending_at(contact);
        let through = self.through(contact);
        let ending = ending.map(move |(exit, id)| Met { id, how: Meets::End(exit) });
        ending.chain(through.map(move |(towards, id)| Met { id, how: Meets::Through(towards) }))
    }
}

impl Meets {
    /// The directions in which the wire leaves.
    pub fn exits(self) -> impl Iterator<Item = Direction> {
        let (first, second) = match self {
            Self::End(direction) => (direction, None),
            Self::Through(direction) => (direction, Some(opposite(direction))),
        };
        std::iter::once(first).chain(second)
    }
}

/// Points, to find those on a wire.
#[derive(Default)]
pub(crate) struct Points {
    /// By *x* first.
    columns: BTreeSet<Point>,

    /// The same with *x* and *y* swapped, and so by *y* first.
    rows: BTreeSet<Point>,

    /// The same once more, if anybody asked for those on a line that goes along neither axis.
    tree: OnceCell<PointTree>,
}

fn position(point: Point) -> Position {
    (i64::from(point.x.0), i64::from(point.y.0))
}

fn swapped(point: Point) -> Point {
    Point::new(point.y, point.x)
}

impl Points {
    pub fn insert(&mut self, point: Point) {
        self.columns.insert(point);
        self.rows.insert(swapped(point));
        self.tree.take();
    }

    /// Those on a line between two points, including these.
    fn between(&self, start: Point, end: Point) -> Vec<Point> {
        let (first, last) = (start.min(end), start.max(end));
        if first.y == last.y {
            range(&self.rows, swapped(first), swapped(last)).map(swapped).collect()
        } else if first.x == last.x {
            range(&self.columns, first, last).collect()
        } else {
            self.on_slanted(position(first), position(last))
        }
    }

    /// Those on any of some lines. Where these cover each other, this only looks once.
    pub fn on_any(&self, lines: impl IntoIterator<Item = (Point, Point)>) -> BTreeSet<Point> {
        let mut by_carrier: HashMap<Carrier, Vec<(Point, Point)>> = HashMap::new();
        let mut found = BTreeSet::new();
        for (start, end) in lines {
            match direction(start, end) {
                Some(towards) => {
                    let in_line = by_carrier.entry(carrier(start, towards)).or_default();
                    in_line.push((start.min(end), start.max(end)));
                }
                None => found.extend(self.between(start, end)),
            }
        }
        for mut in_line in by_carrier.into_values() {
            in_line.sort_unstable();
            in_line.dedup_by(|next, last| {
                let do_touch = next.0 <= last.1;
                if do_touch {
                    last.1 = last.1.max(next.1);
                }
                do_touch
            });
            found.extend(in_line.into_iter().flat_map(|(start, end)| self.between(start, end)));
        }
        found
    }

    /// Those on the endless line through a point in a direction.
    pub fn in_line(&self, through: Point, towards: Direction) -> Vec<Point> {
        let [least, most] = [i32::MIN, i32::MAX].map(SchCoord);
        if towards.0 == 0 {
            let column = [least, most].map(|y| Point::new(through.x, y));
            return range(&self.columns, column[0], column[1]).collect();
        }
        if towards.1 == 0 {
            let row = [least, most].map(|x| Point::new(through.y, x));
            return range(&self.rows, row[0], row[1]).map(swapped).collect();
        }
        let ends = |points: &BTreeSet<Point>| Some((*points.first()?, *points.last()?));
        let (Some((left, right)), Some((top, bottom))) = (ends(&self.columns), ends(&self.rows))
        else {
            return Vec::new();
        };
        // How many steps lead to where the first and last of all points are, along each axis.
        let steps = |from: SchCoord, step: i64, least: SchCoord, most: SchCoord| {
            let to = |end: SchCoord| (i64::from(end.0) - i64::from(from.0)) * step.signum();
            let (low, high) = if step > 0 { (least, most) } else { (most, least) };
            (-(-to(low)).div_euclid(step.abs()), to(high).div_euclid(step.abs()))
        };
        let along_x = steps(through.x, towards.0, left.x, right.x);
        // The rows have *x* and *y* swapped.
        let along_y = steps(through.y, towards.1, top.x, bottom.x);
        let (first, last) = (along_x.0.max(along_y.0), along_x.1.min(along_y.1));
        if first > last {
            return Vec::new();
        }
        let (x, y) = position(through);
        let at = |steps: i64| (x + steps * towards.0, y + steps * towards.1);
        let (from, to) = (at(first), at(last));
        self.on_slanted(from.min(to), from.max(to))
    }

    /// Those on a line between two places, the first of which has to be the lesser one.
    fn on_slanted(&self, from: Position, to: Position) -> Vec<Point> {
        let tree = self.tree.get_or_init(|| {
            let points: Vec<Position> = self.columns.iter().copied().map(position).collect();
            PointTree::new(points.into_iter())
        });
        let mut found = Vec::new();
        tree.near(from, to, &mut |at, _| {
            if turn(from, to, at) == 0 && (from..=to).contains(&at) {
                // They were made from these.
                let [x, y] = [at.0, at.1].map(|along| SchCoord(along as i32));
                found.push(Point::new(x, y));
            }
        });
        found
    }
}

fn range(points: &BTreeSet<Point>, first: Point, last: Point) -> impl Iterator<Item = Point> {
    points.range((Bound::Included(first), Bound::Included(last))).copied()
}

/// The part of a distance along the *x* axis.
pub(crate) fn along_x(by: Point) -> Point {
    Point::new(by.x, SchCoord(0))
}

/// The part of a distance along the *y* axis.
pub(crate) fn along_y(by: Point) -> Point {
    Point::new(SchCoord(0), by.y)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(x: i32, y: i32) -> Point {
        Point::new(SchCoord(x), SchCoord(y))
    }

    #[test]
    fn as_if_all_were_looked_at() {
        let mut state = 1_u64;
        let mut random = |size: i32| {
            state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (state >> 33) as i32 % (2 * size + 1) - size
        };
        // The last is as far apart as coordinates can be.
        for (size, scale) in [(3, 1), (8, 1), (8, 1_000), (3, i32::MAX / 3)] {
            let mut place = || point(random(size) * scale, random(size) * scale);
            let places: Vec<[Point; 3]> = (0..200).map(|_| [place(), place(), place()]).collect();
            let mut points = Points::default();
            places.iter().for_each(|&[start, _, at]| {
                points.insert(start);
                points.insert(at);
            });
            let mut wires = Wires { points: Rc::new(points), ..Wires::default() };
            let mut lines: Vec<Line> = Vec::new();
            for (number, [start, end, at]) in (0_u128..).zip(places) {
                let uuid = Uuid(number.to_be_bytes());
                let line = Line { kind: LineKind::Wire, start, end, uuid, ..Line::default() };
                wires.insert(&line, Some(0));
                lines.push(line);
                if number % 3 == 0 {
                    wires.remove(&lines.remove(lines.len() / 2), Some(0));
                }

                let is_on = |line: &&Line| {
                    let ends = [line.start, line.end];
                    let is_through = direction(line.start, at) == direction(at, line.end);
                    line.start != line.end && (ends.contains(&at) || is_through)
                };
                let contact = (at, LineKind::Wire);
                let mut found: Vec<Uuid> = wires.at(contact).map(|met| met.id).collect();
                found.sort_unstable();
                let mut all: Vec<Uuid> = lines.iter().filter(is_on).map(|line| line.uuid).collect();
                all.sort_unstable();
                assert_eq!(found, all, "{at:?}");

                let is_between = |&&point: &&Point| {
                    [start, end].contains(&point)
                        || direction(start, point) == direction(point, end)
                };
                let exits: BTreeSet<Direction> =
                    wires.at(contact).flat_map(|met| met.how.exits()).collect();
                let summary = wires.exits_of_ends(contact).chain(wires.exits_of_others(contact));
                assert_eq!(summary.collect::<BTreeSet<_>>(), exits);

                let points = &wires.points;
                let between: Vec<Point> =
                    points.columns.iter().filter(is_between).copied().collect();
                let mut found = points.between(start, end);
                found.sort_unstable();
                assert_eq!(found, between, "{start:?} {end:?}");

                let Some(towards) = direction(start, end) else { continue };
                let is_in_line =
                    |&&point: &&Point| carrier(point, towards) == carrier(start, towards);
                let in_line: Vec<Point> =
                    points.columns.iter().filter(is_in_line).copied().collect();
                let mut found = points.in_line(start, towards);
                found.sort_unstable();
                assert_eq!(found, in_line, "{start:?} {end:?}");

                let ends = || lines.iter().map(|line| (line.start, line.end));
                let each = ends().flat_map(|(start, end)| points.between(start, end));
                assert_eq!(points.on_any(ends()), each.collect());
            }
        }
    }

    /// Many wires can each have a direction of their own, but only those at a point matter.
    #[test]
    fn many_directions() {
        const COUNT: i32 = 3_000;
        let ends = (0..COUNT).map(|index| [point(0, 0), point(100_000 + index % 7, index)]);
        let mut points = Points::default();
        ends.clone().flatten().for_each(|end| points.insert(end));
        let mut wires = Wires { points: Rc::new(points), ..Wires::default() };
        for (number, [start, end]) in (0_u128..).zip(ends) {
            let uuid = Uuid(number.to_be_bytes());
            let line = Line { kind: LineKind::Wire, start, end, uuid, ..Line::default() };
            wires.insert(&line, None);
        }
        let counts: Vec<usize> = wires.slanted.values().map(Vec::len).collect();
        assert_eq!(counts.len(), COUNT as usize);
        assert!(counts.iter().sum::<usize>() < 3 * COUNT as usize);
    }
}
