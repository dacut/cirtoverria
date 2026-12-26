//! Comparing what drawings cover, however that is made of shapes.

use {
    crate::{Drawing, Line, Look, UNITS, Vector, lerp, pieces},
    std::collections::HashMap,
};

/// How far apart the edges of what two drawings cover may be. Both draw curves as lines, and are up
/// to 5 µm off.
const TOLERANCE: f64 = 60.0;

/// The distance between the points along each edge that are compared.
const SPACING: f64 = 2500.0;

/// How far inside of its edge something filled is also looked for, since it can be thinner than the
/// tolerance. This is not the edge itself, as that can have parts without anything filled at them,
/// such as lines that lead to holes.
const INSIDE: f64 = 5.0;

/// The size of the squares that things are sorted into to find them.
const CELL: f64 = 5000.0;

/// The height of the rows that the edges of large fills are sorted into.
const ROW: f64 = 500.0;

/// What a drawing covers in some of its colors.
#[derive(Debug, Default)]
pub struct Region {
    edges: Vec<Edge>,

    /// The edges that are in each square, or close to it.
    edges_in: HashMap<[i32; 2], Vec<u32>>,

    fills: Vec<Fill>,

    /// Of the small fills, those in each square.
    fills_in: HashMap<[i32; 2], Vec<u32>>,

    /// The edges of the large fills at each height, as the indices of the fill and the edge.
    rows: HashMap<i32, Vec<[u32; 2]>>,
}

/// A line, and how far around it is covered. That is 0 for the edges of what is filled.
#[derive(Clone, Copy, Debug)]
struct Edge {
    ends: [Vector; 2],
    reach: f64,

    /// How far its place may be off because the file has rounded numbers.
    rounding: f64,
}

/// The edges of something filled.
#[derive(Clone, Copy, Debug)]
struct Fill {
    first: usize,
    count: usize,
}

fn cell(v: f64) -> i32 {
    (v / CELL).floor() as i32
}

/// The squares from one coordinate to another.
fn cells(a: f64, b: f64, reach: f64) -> impl Iterator<Item = i32> + Clone {
    cell(a.min(b) - reach)..=cell(a.max(b) + reach)
}

fn row(y: f64) -> i32 {
    (y / ROW).floor() as i32
}

impl Region {
    /// What is covered in the colors that `is_wanted` chooses. Lines without a width cover nothing.
    pub fn new(drawing: &Drawing, is_wanted: impl Fn(&str) -> bool) -> Self {
        let mut region = Self::default();
        for (look, lines) in &drawing.0 {
            match look {
                Look::Stroke { color, width, dashes } if is_wanted(color) && *width > 0 => {
                    let dashed: Vec<Line>;
                    let lines = if dashes.is_empty() {
                        lines
                    } else {
                        dashed = lines.iter().flat_map(|line| cut(line, dashes)).collect();
                        &dashed
                    };
                    for line in lines {
                        for ends in pieces(line) {
                            region.edge(ends, *width as f64 / 2.0, line.rounding);
                        }
                    }
                }
                Look::Fill { color } if is_wanted(color) => {
                    lines.iter().for_each(|line| region.fill(line));
                }
                _ => {}
            }
        }
        region
    }

    fn edge(&mut self, (a, b): (Vector, Vector), reach: f64, rounding: f64) {
        let index = self.edges.len() as u32;
        let margin = reach + TOLERANCE + rounding;
        let length = (b[0] - a[0]).hypot(b[1] - a[1]);
        for x in cells(a[0], b[0], margin) {
            // Slanted lines are far from most squares around them, so that only those are looked at
            // that are near the part of the line in this column.
            let height = |x: f64| {
                let t = if a[0] == b[0] { 0.0 } else { (x - a[0]) / (b[0] - a[0]) };
                a[1] + (b[1] - a[1]) * t.clamp(0.0, 1.0)
            };
            let left = f64::from(x) * CELL - margin;
            let right = left + CELL + 2.0 * margin;
            let (from, to) =
                if a[0] == b[0] { (a[1], b[1]) } else { (height(left), height(right)) };
            for y in cells(from, to, margin) {
                let middle = [x, y].map(|v| (f64::from(v) + 0.5) * CELL);
                if length < CELL || distance(middle, [a, b]) <= margin + CELL * 0.71 {
                    self.edges_in.entry([x, y]).or_default().push(index);
                }
            }
        }
        self.edges.push(Edge { ends: [a, b], reach, rounding });
    }

    fn fill(&mut self, line: &Line) {
        let first = self.edges.len();
        pieces(line).filter(|(a, b)| a != b).for_each(|ends| self.edge(ends, 0.0, line.rounding));
        let (index, count) = (self.fills.len() as u32, self.edges.len() - first);
        self.fills.push(Fill { first, count });
        if count == 0 {
            return;
        }

        let bounds = |axis: usize| {
            let coordinates = line.points.iter().map(move |point| point[axis]);
            let least = coordinates.clone().fold(f64::MAX, f64::min);
            cells(least, coordinates.fold(f64::MIN, f64::max), 0.0)
        };
        let (columns, rows) = (bounds(0), bounds(1));
        if columns.clone().count() * rows.clone().count() <= 16 {
            for x in columns {
                for y in rows.clone() {
                    self.fills_in.entry([x, y]).or_default().push(index);
                }
            }
        } else {
            for edge in first..first + count {
                let [a, b] = self.edges[edge].ends;
                for row in row(a[1].min(b[1]))..=row(a[1].max(b[1])) {
                    self.rows.entry(row).or_default().push([index, edge as u32]);
                }
            }
        }
    }

    /// Whether a point is covered, or at most `margin` from what is.
    fn covers(&self, point: Vector, margin: f64) -> bool {
        // Edges are in all squares that are no farther than the tolerance from them.
        let beyond = (margin - TOLERANCE).max(0.0);
        let near = |axis: usize| cells(point[axis], point[axis], beyond);
        for x in near(0) {
            for y in near(1) {
                let edges = self.edges_in.get(&[x, y]).into_iter().flatten();
                let mut edges = edges.map(|&edge| self.edges[edge as usize]);
                if edges.any(|edge| distance(point, edge.ends) <= edge.reach + margin) {
                    return true;
                }
            }
        }

        let square = point.map(cell);
        let mut fills = self.fills_in.get(&square).into_iter().flatten();
        let is_in = |&fill: &u32| {
            let Fill { first, count } = self.fills[fill as usize];
            let edges = &self.edges[first..first + count];
            edges.iter().filter(|edge| is_right_of(edge.ends, point)).count() % 2 == 1
        };
        if fills.any(is_in) {
            return true;
        }

        let row = self.rows.get(&row(point[1])).map_or(&[][..], |row| row);
        row.chunk_by(|[a, _], [b, _]| a == b).any(|edges| {
            let edges = edges.iter().map(|&[_, edge]| self.edges[edge as usize].ends);
            edges.filter(|&ends| is_right_of(ends, point)).count() % 2 == 1
        })
    }

    /// How far the end of what is covered may be off near a point because of rounded numbers.
    fn rounding(&self, point: Vector) -> f64 {
        let edges = self.edges_in.get(&point.map(cell)).into_iter().flatten();
        let near = edges.map(|&edge| self.edges[edge as usize]).filter(|edge| {
            let distance = distance(point, edge.ends) - edge.reach;
            distance.abs() <= TOLERANCE + edge.rounding
        });
        near.map(|edge| edge.rounding).fold(0.0, f64::max)
    }

    /// Points on both sides of all edges.
    fn samples(&self) -> impl Iterator<Item = Vector> {
        self.edges.iter().flat_map(|&Edge { ends: [a, b], reach, .. }| {
            let [dx, dy] = [b[0] - a[0], b[1] - a[1]];
            let length = dx.hypot(dy);
            let along = if length > 0.0 { [dx / length, dy / length] } else { [1.0, 0.0] };

            // Lines that are thinner than the tolerance are looked for in their middle. Either side
            // of the edges of what is filled can be the inner one.
            let away = TOLERANCE + 5.0;
            let inner = if reach > 0.0 { (reach - away).max(0.0) } else { INSIDE };
            let sides = [-reach - away, -inner, inner, reach + away];
            let count = (length / SPACING).ceil().max(1.0);
            let beside = (0..count as u32).flat_map(move |index| {
                let on = lerp(a, b, (f64::from(index) + 0.5) / count);
                sides.map(|side| [on[0] - along[1] * side, on[1] + along[0] * side])
            });
            let ends = [(a, sides[0]), (a, sides[1]), (b, sides[2]), (b, sides[3])];
            let ends = ends.into_iter().filter(move |_| reach > 0.0);
            beside.chain(
                ends.map(move |(end, side)| [end[0] + along[0] * side, end[1] + along[1] * side]),
            )
        })
    }

    /// Describes where only one of two regions covers something.
    pub fn difference(&self, ours: &Self) -> Option<String> {
        let mut wrong = [Vec::new(), Vec::new()];
        for point in self.samples().chain(ours.samples()) {
            // Most points are the same in both, which is all that matters for them.
            let (index, other) = match (self.covers(point, 0.0), ours.covers(point, 0.0)) {
                (true, false) => (0, ours),
                (false, true) => (1, self),
                _ => continue,
            };
            let rounding = || self.rounding(point).max(ours.rounding(point));
            if !other.covers(point, TOLERANCE) && !other.covers(point, TOLERANCE + rounding()) {
                wrong[index].push(point);
            }
        }

        let describe = |who: &str, points: &[Vector]| {
            let [x, y] = points.first()?.map(|v| v / UNITS);
            Some(format!("{who} drew something at ({x:.4}, {y:.4}) ({} points)", points.len()))
        };
        let differences = [describe("only KiCad", &wrong[0]), describe("only we", &wrong[1])];
        let differences: Vec<String> = differences.into_iter().flatten().collect();
        (!differences.is_empty()).then(|| differences.join(", "))
    }
}

/// Cuts a line into its dashes.
fn cut(line: &Line, dashes: &[i64]) -> Vec<Line> {
    let mut lengths = dashes.iter().map(|&length| length as f64).cycle();
    let mut left = lengths.next().unwrap_or(f64::MAX);
    let mut is_drawn = true;
    let start = |point: Vector| Line { points: vec![point], ..*line };
    let mut cut = Vec::new();
    let mut dash = line.points.first().map(|&point| start(point));

    for (a, b) in pieces(line) {
        let length = (b[0] - a[0]).hypot(b[1] - a[1]);
        let mut at = 0.0;
        while length - at > left {
            at += left;
            let point = lerp(a, b, at / length);
            if is_drawn && let Some(mut dash) = dash.take() {
                dash.points.push(point);
                cut.push(dash);
            }
            is_drawn = !is_drawn;
            dash = is_drawn.then(|| start(point));
            left = lengths.next().unwrap_or(f64::MAX).max(1.0);
        }
        left -= length - at;
        if let Some(dash) = &mut dash {
            dash.points.push(b);
        }
    }
    cut.extend(dash);
    cut
}

/// Whether a line crosses the one that goes from a point to the right.
fn is_right_of([[x1, y1], [x2, y2]]: [Vector; 2], [x, y]: Vector) -> bool {
    (y1 > y) != (y2 > y) && x < x1 + (y - y1) / (y2 - y1) * (x2 - x1)
}

/// The distance of a point from a line.
fn distance([x, y]: Vector, [[x1, y1], [x2, y2]]: [Vector; 2]) -> f64 {
    let (dx, dy) = (x2 - x1, y2 - y1);
    let squared = dx * dx + dy * dy;
    let t = if squared > 0.0 { ((x - x1) * dx + (y - y1) * dy) / squared } else { 0.0 };
    let t = t.clamp(0.0, 1.0);
    (x1 + dx * t - x).hypot(y1 + dy * t - y)
}

#[cfg(test)]
mod tests {
    use {super::*, crate::circle, std::f64::consts::TAU};

    fn region(strokes: &[(&[Vector], i64)], fills: &[&[Vector]]) -> Region {
        let color = String::new();
        let mut drawing = Drawing::default();
        for &(points, width) in strokes {
            let look = Look::Stroke { color: color.clone(), width, dashes: Vec::new() };
            drawing.add(look, Line::new(points.to_vec(), 0.0));
        }
        for points in fills {
            let line = Line::new(points.to_vec(), 0.0).close();
            drawing.add(Look::Fill { color: color.clone() }, line);
        }
        Region::new(&drawing, |_| true)
    }

    fn rectangle([x1, y1]: Vector, [x2, y2]: Vector) -> [Vector; 4] {
        [[x1, y1], [x2, y1], [x2, y2], [x1, y2]]
    }

    fn differ(a: &Region, b: &Region) -> bool {
        let result = a.difference(b);
        assert_eq!(result.is_some(), b.difference(a).is_some());
        result.is_some()
    }

    #[test]
    fn the_same_in_other_pieces() {
        // Both small ones and ones across many squares.
        for size in [2000.0, 100_000.0] {
            let whole = region(&[], &[&rectangle([0.0, 0.0], [size, size])]);
            let [left, right] = [[0.0, size * 0.3], [size * 0.3, size]]
                .map(|[a, b]| rectangle([a, 0.0], [b, size]));
            assert!(!differ(&whole, &region(&[], &[&left, &right])));
            assert!(differ(&whole, &region(&[], &[&left])));

            // One hole that only one of them has, and one that is too small to count.
            let hole = |hole: f64| {
                let [near, far] = [size / 2.0 - hole, size / 2.0 + hole];
                let mut points = rectangle([0.0, 0.0], [size, size]).to_vec();
                points.push([0.0, 0.0]);
                points.extend(rectangle([near, near], [far, far]));
                points.push([near, near]);
                region(&[], &[&points])
            };
            assert!(differ(&whole, &hole(200.0)));
            assert!(!differ(&whole, &hole(40.0)));

            // A line with round ends is not a rectangle.
            let middle: &[Vector] = &[[0.0, size / 2.0], [size, size / 2.0]];
            assert!(differ(&whole, &region(&[(middle, size as i64)], &[])));
        }
    }

    #[test]
    fn lines_and_circles() {
        let dot = region(&[(&[[7000.0, 7000.0]; 2], 6000)], &[]);
        let circle = |radius: f64| circle([7000.0, 7000.0], radius, 0.0, TAU);
        assert!(!differ(&dot, &region(&[], &[&circle(3000.0)])));
        assert!(!differ(&dot, &region(&[], &[&circle(3040.0)])));
        assert!(differ(&dot, &region(&[], &[&circle(3100.0)])));

        // Thin lines, which are missing, elsewhere, or too short.
        let line = |from: f64, to: f64, y: f64| region(&[(&[[from, y], [to, y]], 50)], &[]);
        let whole = line(0.0, 50_000.0, 0.0);
        assert!(!differ(&whole, &line(0.0, 50_000.0, 30.0)));
        assert!(differ(&whole, &line(0.0, 50_000.0, 300.0)));
        assert!(differ(&whole, &line(0.0, 49_000.0, 0.0)));
        assert!(differ(&whole, &Region::default()));
    }

    #[test]
    fn thin_fills() {
        // A ring with a wall that is thinner than the tolerance, as one outline.
        let ring = |wall: f64| {
            let mut points = circle([0.0; 2], 5000.0, 0.0, TAU);
            points.extend(circle([0.0; 2], 5000.0 - wall, TAU, -TAU));
            region(&[], &[&points])
        };
        assert!(differ(&ring(50.0), &Region::default()));
        assert!(!differ(&ring(50.0), &ring(30.0)));

        // This has no area.
        let line: &[Vector] = &[[0.0, 0.0], [9000.0, 0.0]];
        assert!(!differ(&region(&[], &[line]), &Region::default()));
    }

    #[test]
    fn rounded_numbers() {
        // An arc whose place may be off by more than the tolerance.
        let arc = |radius: f64, rounding: f64| {
            let points = circle([0.0; 2], radius, 0.0, 1.0);
            let mut drawing = Drawing::default();
            let look = Look::Stroke { color: String::new(), width: 50, dashes: Vec::new() };
            drawing.add(look, Line { rounding, ..Line::new(points, 0.0) });
            Region::new(&drawing, |_| true)
        };
        let rounded = arc(100_000.0, 9000.0);
        assert!(!differ(&rounded, &arc(108_000.0, 0.0)));
        assert!(differ(&arc(100_000.0, 0.0), &arc(108_000.0, 0.0)));
        assert!(differ(&rounded, &arc(112_000.0, 0.0)));
        // It still has to be there.
        assert!(differ(&rounded, &Region::default()));
    }

    #[test]
    fn long_lines_are_only_in_squares_near_them() {
        let far = CELL * 20_000.0;
        let line = region(&[(&[[0.0, 0.0], [far, far / 2.0]], 50)], &[]);
        assert!((20_000..80_000).contains(&line.edges_in.len()));
        assert!(line.covers([far / 2.0, far / 4.0], 0.0));
        let steep = region(&[(&[[0.0, 0.0], [far / 1000.0, -far]], 50)], &[]);
        assert!((20_000..80_000).contains(&steep.edges_in.len()));
        assert!(steep.covers([far / 2000.0, -far / 2.0], 0.0));
        assert!(!steep.covers([far / 2000.0 + 200.0, -far / 2.0], 0.0));
    }

    #[test]
    fn dashes() {
        let line = |points: &[Vector]| Line::new(points.to_vec(), 0.0);
        let dashes = cut(&line(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]]), &[8, 1]);
        let dashes: Vec<_> = dashes.into_iter().map(|dash| dash.points).collect();
        let expected: [&[Vector]; 3] = [
            &[[0.0, 0.0], [8.0, 0.0]],
            &[[9.0, 0.0], [10.0, 0.0], [10.0, 7.0]],
            &[[10.0, 8.0], [10.0, 10.0], [10.0, 10.0]],
        ];
        assert_eq!(dashes, expected);
    }
}
