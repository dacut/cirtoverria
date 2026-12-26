//! What copper covers.

use {
    crate::{
        painter::{add, resize, subtract},
        polygon::contains,
    },
    cva_kicad_common::PcbCoord,
    cva_kicad_scene_shape::{Vector, arc_points, tolerance},
    cva_scene::{ArcCircle, Bounds, Geometry, Point, Shape},
    std::f64::consts::TAU,
};

/// What some shapes cover together, to find out what touches it.
#[derive(Clone, Debug, Default)]
pub struct Area {
    parts: Vec<Part>,
}

/// One thing that is covered, with a line of some width along or around it.
#[derive(Clone, Debug)]
struct Part {
    form: Form,

    /// Half the width of the line.
    reach: f64,

    bounds: [Vector; 2],
}

#[derive(Clone, Debug)]
enum Form {
    /// Connected lines. There is at least one point, which is a circle if it is the only one.
    Lines(Vec<Vector>),

    /// The same with what is inside of them.
    Filled(Vec<Vector>),

    /// Part of a circle, or all of it. As lines, it would be up to their tolerance away from where
    /// it is, which can be enough not to touch something.
    Arc(ArcCircle),
}

/// A part of a [`Form`].
#[derive(Clone, Copy, Debug)]
enum Edge {
    Line([Vector; 2]),
    Arc(ArcCircle),
}

impl Area {
    /// What `shapes` cover, on whatever layers they are. Images cover nothing.
    pub fn new(shapes: &[Shape]) -> Self {
        Self { parts: shapes.iter().flat_map(Part::new).collect() }
    }

    /// The smallest rectangle around it, as its least and greatest coordinates, or `None` if
    /// nothing is covered.
    pub fn bounds(&self) -> Option<[Vector; 2]> {
        self.parts.iter().map(|part| part.bounds).reduce(union)
    }

    /// Whether this overlaps something else. As in KiCad, circles and lines with a width do not if
    /// they only touch.
    pub fn touches(&self, other: &Self) -> bool {
        self.parts.iter().any(|part| other.parts.iter().any(|other| part.touches(other)))
    }
}

impl Part {
    fn new(shape: &Shape) -> Vec<Self> {
        let vector = |point: &Point| [f64::from(point.x), f64::from(point.y)];
        let is_filled = shape.fill.is_some();
        let reach = shape.stroke.as_ref().map_or(0.0, |stroke| f64::from(stroke.width) / 2.0);
        let part = |form: Form, reach: f64| {
            let bounds = match &form {
                Form::Lines(points) | Form::Filled(points) => {
                    points.iter().map(|&point| [point; 2]).reduce(union)?
                }
                Form::Arc(_) => {
                    let Bounds { left, top, right, bottom } = shape.geometry.bounds()?;
                    [[left as f64, top as f64], [right as f64, bottom as f64]]
                }
            };
            Some(Self { form, reach, bounds: grow(bounds, reach) })
        };

        let parts = match &shape.geometry {
            Geometry::Circle { center, radius } if is_filled => {
                [part(Form::Lines(vec![vector(center)]), f64::from(*radius) + reach), None]
            }
            Geometry::Circle { center, radius } => {
                let (center, radius) = (vector(center), f64::from(*radius));
                let circle = ArcCircle { center, radius, start: 0.0, sweep: TAU };
                [part(Form::Arc(circle), reach), None]
            }
            Geometry::Polyline { points, closed } => {
                let first = points.first().filter(|_| *closed || is_filled);
                let points = points.iter().chain(first).map(vector).collect();
                [
                    part(if is_filled { Form::Filled(points) } else { Form::Lines(points) }, reach),
                    None,
                ]
            }
            Geometry::Arc { start, mid, end } => {
                let [start, mid, end] = [start, mid, end].map(vector);
                let line = match shape.geometry.arc_circle() {
                    Some(arc) => Form::Arc(arc),
                    None => Form::Lines(vec![start, end]),
                };
                let inside = is_filled.then(|| {
                    let mut points = arc_points([start, mid, end], tolerance::<PcbCoord>());
                    points.push(start);
                    points
                });
                [part(line, reach), inside.and_then(|points| part(Form::Filled(points), reach))]
            }
            Geometry::Lines(lines) => {
                let lines = lines.iter().map(|line| line.iter().map(vector).collect());
                return lines.filter_map(|line| part(Form::Lines(line), reach)).collect();
            }
            Geometry::Image { .. } => [None, None],
        };
        parts.into_iter().flatten().collect()
    }

    fn touches(&self, other: &Self) -> bool {
        if !overlap(self.bounds, other.bounds) {
            return false;
        }
        if self.is_around(other) || other.is_around(self) {
            return true;
        }

        let reach = self.reach + other.reach;
        // The bounds of arcs are those of the whole part.
        let bounds = |edge: Edge, part: &Self| match edge {
            Edge::Line([a, b]) => union([a; 2], [b; 2]),
            Edge::Arc(_) => part.bounds,
        };
        self.edges().any(|edge| {
            let around = grow(bounds(edge, self), reach);
            overlap(around, other.bounds)
                && other
                    .edges()
                    .filter(|&other_edge| overlap(around, bounds(other_edge, other)))
                    .any(|other| matches!(distance(edge, other), d if d == 0.0 || d < reach))
        })
    }

    /// Whether the other starts inside of this.
    fn is_around(&self, other: &Self) -> bool {
        let start = match &other.form {
            Form::Lines(points) | Form::Filled(points) => points[0],
            Form::Arc(arc) => ends(*arc)[0],
        };
        matches!(&self.form, Form::Filled(points) if contains(points, start))
    }

    fn edges(&self) -> impl Iterator<Item = Edge> {
        let (points, arc) = match &self.form {
            Form::Lines(points) | Form::Filled(points) => (&points[..], None),
            Form::Arc(arc) => (&[][..], Some(Edge::Arc(*arc))),
        };
        let point = points.first().filter(|_| points.len() == 1);
        let lines = points.windows(2).map(|line| [line[0], line[1]]);
        lines.chain(point.map(|&point| [point; 2])).map(Edge::Line).chain(arc)
    }
}

/// A rectangle with each side moved out by a distance.
fn grow([least, greatest]: [Vector; 2], distance: f64) -> [Vector; 2] {
    [least.map(|v| v - distance), greatest.map(|v| v + distance)]
}

/// The smallest rectangle around two others.
pub fn union([a, b]: [Vector; 2], [c, d]: [Vector; 2]) -> [Vector; 2] {
    [[a[0].min(c[0]), a[1].min(c[1])], [b[0].max(d[0]), b[1].max(d[1])]]
}

/// Whether two rectangles touch or overlap.
pub fn overlap([a, b]: [Vector; 2], [c, d]: [Vector; 2]) -> bool {
    (0..2).all(|axis| a[axis] <= d[axis] && c[axis] <= b[axis])
}

/// The distance between two lines or arcs.
fn distance(a: Edge, b: Edge) -> f64 {
    match (a, b) {
        (Edge::Line(a), Edge::Line(b)) => line_to_line(a, b),
        (Edge::Line(line), Edge::Arc(arc)) | (Edge::Arc(arc), Edge::Line(line)) => {
            line_to_arc(line, arc)
        }
        (Edge::Arc(a), Edge::Arc(b)) => arc_to_arc(a, b),
    }
}

fn line_to_line([a, b]: [Vector; 2], [c, d]: [Vector; 2]) -> f64 {
    let side = |[x1, y1]: Vector, [x2, y2]: Vector, [x, y]: Vector| {
        (x2 - x1) * (y - y1) - (y2 - y1) * (x - x1)
    };
    let are_split = |line: [Vector; 2], p, q| {
        let sides = [p, q].map(|point| side(line[0], line[1], point));
        sides[0] * sides[1] < 0.0
    };
    if are_split([a, b], c, d) && are_split([c, d], a, b) {
        return 0.0;
    }

    let ends = [(a, [c, d]), (b, [c, d]), (c, [a, b]), (d, [a, b])];
    ends.map(|(end, line)| length(subtract(nearest(end, line), end)))
        .into_iter()
        .fold(f64::MAX, f64::min)
}

fn line_to_arc(line: [Vector; 2], arc: ArcCircle) -> f64 {
    // Where the line crosses the circle is as far as this from the point nearest to the center.
    let foot = nearest_on_whole(arc.center, line);
    let from_center = length(subtract(foot, arc.center));
    // A line without length is only a point.
    if from_center < arc.radius && line[0] != line[1] {
        let half = (arc.radius * arc.radius - from_center * from_center).sqrt();
        let along = resize(subtract(line[1], line[0]), half);
        let crosses = |point: Vector| {
            let sides = line.map(|end| subtract(end, point));
            let is_on_line = sides[0][0] * sides[1][0] + sides[0][1] * sides[1][1] <= 0.0;
            is_on_line && arc.contains(angle(arc.center, point))
        };
        if crosses(add(foot, along)) || crosses(subtract(foot, along)) {
            return 0.0;
        }
    }

    let [start, end] = line;
    let of_line = [start, end, nearest(arc.center, line)].map(|point| to_arc(point, arc));
    let of_arc = ends(arc).map(|end| length(subtract(nearest(end, line), end)));
    of_line.into_iter().chain(of_arc).fold(f64::MAX, f64::min)
}

fn arc_to_arc(a: ArcCircle, b: ArcCircle) -> f64 {
    let between = subtract(b.center, a.center);
    let apart = length(between);
    if apart > 0.0 {
        // Where the circles cross is on a line across the one between their centers.
        let along = (apart * apart + a.radius * a.radius - b.radius * b.radius) / (2.0 * apart);
        let half = a.radius * a.radius - along * along;
        if half >= 0.0 {
            let foot = add(a.center, resize(between, along));
            let [x, y] = resize(between, half.sqrt());
            let crosses =
                |point: Vector| [a, b].iter().all(|arc| arc.contains(angle(arc.center, point)));
            if crosses(add(foot, [-y, x])) || crosses(add(foot, [y, -x])) {
                return 0.0;
            }
        }
    }

    // Otherwise, they are nearest at an end of one of them, or on the line between the centers. With
    // the same center, they are as far apart wherever they are next to each other, which is at an
    // end too.
    let of = |a: ArcCircle, b: ArcCircle, between: Vector| {
        let [x, y] = resize(between, a.radius);
        let sides = [[x, y], [-x, -y]].map(|side| add(a.center, side));
        let sides =
            sides.into_iter().filter(move |&side| apart > 0.0 && a.contains(angle(a.center, side)));
        ends(a).into_iter().chain(sides).map(move |point| to_arc(point, b))
    };
    let distances = of(a, b, between).chain(of(b, a, between));
    distances.fold(f64::MAX, f64::min)
}

/// The distance from a point to an arc.
fn to_arc(point: Vector, arc: ArcCircle) -> f64 {
    let from_center = subtract(point, arc.center);
    if from_center == [0.0; 2] || arc.contains(angle(arc.center, point)) {
        return (length(from_center) - arc.radius).abs();
    }
    ends(arc).map(|end| length(subtract(end, point))).into_iter().fold(f64::MAX, f64::min)
}

/// The ends of an arc.
fn ends(arc: ArcCircle) -> [Vector; 2] {
    [arc.start, arc.start + arc.sweep].map(|angle| {
        let (sin, cos) = angle.sin_cos();
        add(arc.center, [arc.radius * cos, arc.radius * sin])
    })
}

/// The angle of the direction from one point to another, clockwise from the right.
fn angle(from: Vector, to: Vector) -> f64 {
    let [x, y] = subtract(to, from);
    y.atan2(x)
}

fn length([x, y]: Vector) -> f64 {
    x.hypot(y)
}

/// The point of a line that is nearest to another.
fn nearest(point: Vector, line: [Vector; 2]) -> Vector {
    at(line, part_along(point, line).clamp(0.0, 1.0))
}

/// The same for a line that goes on beyond its ends.
fn nearest_on_whole(point: Vector, line: [Vector; 2]) -> Vector {
    at(line, part_along(point, line))
}

fn at([start, end]: [Vector; 2], t: f64) -> Vector {
    add(start, subtract(end, start).map(|v| v * t))
}

/// How far along a line the point nearest to another is, from 0 at its start to 1 at its end.
fn part_along(point: Vector, [start, end]: [Vector; 2]) -> f64 {
    let ([dx, dy], [x, y]) = (subtract(end, start), subtract(point, start));
    let squared = dx * dx + dy * dy;
    (x * dx + y * dy) / if squared > 0.0 { squared } else { 1.0 }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        cva_kicad_common::Budget,
        cva_kicad_scene_shape::{Canvas, point, polyline},
        cva_scene::Paint,
    };

    fn area(draw: impl Fn(&mut Canvas)) -> Area {
        let budget = Budget::unlimited();
        let mut canvas = Canvas::new(&budget);
        draw(&mut canvas);
        Area::new(&canvas.shapes)
    }

    #[test]
    fn touching() {
        let square = |x: f64| {
            let points = [[x, 0.0], [x + 100.0, 0.0], [x + 100.0, 100.0], [x, 100.0]];
            area(|canvas| canvas.fill(0u32, Paint::Layer, polyline(&points, true)))
        };
        let track = |points: [Vector; 2], width: u32| {
            area(|canvas| canvas.stroke(0u32, width, Paint::Layer, polyline(&points, false)))
        };
        let circle = |x: i32, y: i32, radius: u32| {
            let center = Point { x, y };
            let circle = Geometry::Circle { center, radius };
            area(|canvas| canvas.fill(0u32, Paint::Layer, circle.clone()))
        };

        let near = square(0.0);
        assert_eq!(near.bounds(), Some([[0.0, 0.0], [100.0, 100.0]]));
        assert!(near.touches(&square(100.0)));
        assert!(!near.touches(&square(110.0)));

        // One inside of the other, either way.
        assert!(near.touches(&circle(50, 50, 5)));
        assert!(circle(50, 50, 5).touches(&near));
        assert!(near.touches(&circle(50, 50, 500)));

        // Through, but with both ends elsewhere, and past a corner.
        assert!(near.touches(&track([[-50.0, 50.0], [150.0, 50.0]], 2)));
        assert!(near.touches(&track([[-50.0, 40.0], [40.0, -50.0]], 20)));
        assert!(!near.touches(&track([[-50.0, 40.0], [40.0, -50.0]], 8)));

        // Circles are not their bounds.
        assert!(!circle(0, 0, 50).touches(&circle(80, 80, 50)));
        assert!(circle(0, 0, 50).touches(&circle(70, 70, 50)));
        assert!(!Area::default().touches(&near));
    }

    /// Arcs are where they are, and not where lines in place of them would be.
    #[test]
    fn arcs() {
        const MM: f64 = 1e6;
        let arc = |center: Vector, radius: f64, angles: [f64; 3], width: f64| {
            let [start, mid, end] = angles.map(|degrees: f64| {
                let (sin, cos) = degrees.to_radians().sin_cos();
                point([center[0] + radius * cos, center[1] + radius * sin].map(|v| v * MM))
            });
            let arc = Geometry::Arc { start, mid, end };
            let width = (width * MM) as u32;
            area(|canvas| canvas.stroke(0u32, width, Paint::Layer, arc.clone()))
        };
        let circle = |center: Vector, radius: f64| {
            let center = point(center.map(|v| v * MM));
            let circle = Geometry::Circle { center, radius: (radius * MM) as u32 };
            area(|canvas| canvas.fill(0u32, Paint::Layer, circle.clone()))
        };
        let ring = |center: Vector, radius: f64, width: f64| {
            let center = point(center.map(|v| v * MM));
            let circle = Geometry::Circle { center, radius: (radius * MM) as u32 };
            let width = (width * MM) as u32;
            area(|canvas| canvas.stroke(0u32, width, Paint::Layer, circle.clone()))
        };
        let line = |points: [Vector; 2], width: f64| {
            let points = points.map(|point| point.map(|v| v * MM));
            let width = (width * MM) as u32;
            area(|canvas| canvas.stroke(0u32, width, Paint::Layer, polyline(&points, false)))
        };

        // The upper or lower half of a circle, drawn either way.
        for (angles, side) in
            [([180.0, 270.0, 360.0], -1.0), ([0.0, -90.0, -180.0], -1.0), ([0.0, 90.0, 180.0], 1.0)]
        {
            let half = arc([0.0; 2], 1.0, angles, 0.2);
            let touches = |other: &Area| {
                assert_eq!(half.touches(other), other.touches(&half));
                half.touches(other)
            };

            // Each reaches 1 µm less or more than what is between them, at any angle.
            for degrees in [1.0_f64, 7.5, 33.3, 90.0, 101.0, 179.0] {
                let (sin, cos) = degrees.to_radians().sin_cos();
                let at = |distance: f64| [distance * cos, side * distance * sin];
                for (inner, outer, is_near) in [(0.601, 1.399, true), (0.599, 1.401, false)] {
                    assert_eq!(touches(&circle(at(outer), 0.3)), is_near, "{degrees}");
                    assert_eq!(touches(&circle(at(inner), 0.3)), is_near, "{degrees}");
                    let across = [-0.5 * sin, side * 0.5 * cos];
                    let tangent = [1.0, -1.0].map(|v| add(at(outer), across.map(|c| c * v)));
                    // Only as long as it is next to the arc.
                    if (45.0..135.0).contains(&degrees) {
                        assert_eq!(touches(&line(tangent, 0.6)), is_near, "{degrees}");
                    }
                }
                for (distance, is_near) in [(2.099, true), (2.101, false), (0.0, true)] {
                    assert_eq!(touches(&ring(at(distance), 0.8, 0.4)), is_near, "{degrees}");
                }
            }

            // The other half is not there, and what is inside is not covered.
            assert!(!touches(&circle([0.0, -side], 0.3)));
            assert!(!touches(&circle([0.0, 0.0], 0.8)));
            assert!(!touches(&line([[-0.5, 0.0], [0.5, 0.0]], 0.2)));
            // The ends are round.
            assert!(touches(&circle([1.0, -side * 0.399], 0.3)));
            assert!(!touches(&circle([1.0, -side * 0.401], 0.3)));

            // Through it, without an end near it.
            assert!(touches(&line([[0.0, 0.0], [0.0, 3.0 * side]], 0.01)));
            assert!(touches(&line([[0.0, 3.0 * side], [0.0, 0.0]], 0.01)));
            assert!(!touches(&line([[0.0, 0.0], [0.0, -3.0 * side]], 0.01)));
            assert!(touches(&ring([1.0, side], 1.0, 0.01)));
            assert!(!touches(&ring([1.0, -side * 1.2], 1.0, 0.01)));
        }

        // Whole circles around the same center, and a filled piece.
        assert!(ring([0.0; 2], 1.0, 0.2).touches(&ring([0.0; 2], 1.19, 0.2)));
        assert!(!ring([0.0; 2], 1.0, 0.2).touches(&ring([0.0; 2], 1.21, 0.2)));
        let ends = [[1.0, 0.0], [0.0, 1.0], [-1.0, 0.0]].map(|end| point(end.map(|v| v * MM)));
        let geometry = Geometry::Arc { start: ends[0], mid: ends[1], end: ends[2] };
        let filled = area(|canvas| canvas.fill(0u32, Paint::Layer, geometry.clone()));
        assert!(filled.touches(&circle([0.0, 0.5], 0.1)));
        assert!(filled.touches(&circle([0.0, -0.09], 0.1)));
        assert!(!filled.touches(&circle([0.0, -0.11], 0.1)));
    }

    #[test]
    fn arcs_around_the_same_center() {
        // Quarters of circles, from an angle in degrees.
        let quarter = |radius: f64, start: f64| ArcCircle {
            center: [7.0, 9.0],
            radius,
            start: start.to_radians(),
            sweep: TAU / 4.0,
        };
        let is_apart = |a: ArcCircle, b: ArcCircle, expected: f64| {
            for distance in [arc_to_arc(a, b), arc_to_arc(b, a)] {
                assert!((distance - expected).abs() < 1e-9, "{distance} {expected}");
            }
        };
        // Next to each other, and on opposite sides.
        is_apart(quarter(5.0, 0.0), quarter(5.0, 45.0), 0.0);
        is_apart(quarter(5.0, 45.0), quarter(8.0, 0.0), 3.0);
        is_apart(quarter(5.0, 0.0), quarter(5.0, 180.0), 50.0_f64.sqrt());
        is_apart(quarter(3.0, 180.0), quarter(4.0, 0.0), 5.0);
    }
}
