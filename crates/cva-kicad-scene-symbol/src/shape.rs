//! The shapes that symbols and schematics have.

use {
    cva_kicad_common::{Point as KicadPoint, SchCoord},
    cva_kicad_scene_shape::{
        Bezier, Body, Canvas, Ellipse, LineOptions, ShapeLayers, ShapeLook, Vector, corners,
        draw_shape,
    },
    cva_kicad_symbol::{
        Arc, Bezier as KicadBezier, Circle, Ellipse as KicadEllipse, Polyline, Rectangle,
        ShapeStyle,
    },
    cva_scene::Point,
    std::f64::consts::TAU,
};

/// How a shape with a style looks.
pub fn look(style: &ShapeStyle) -> ShapeLook<'_, SchCoord> {
    ShapeLook { stroke: &style.stroke, fill: &style.fill }
}

/// A shape in a file.
#[derive(Clone, Copy, Debug)]
pub enum FileShape<'a> {
    /// An arc.
    Arc(&'a Arc),

    /// A Bézier curve.
    Bezier(&'a KicadBezier),

    /// A circle.
    Circle(&'a Circle),

    /// An ellipse, or part of one.
    Ellipse(&'a KicadEllipse),

    /// Connected lines.
    Polyline(&'a Polyline),

    /// A rectangle.
    Rectangle(&'a Rectangle),
}

impl FileShape<'_> {
    /// Draws the shape. `at` turns a point in the file into one in the drawing, which may mirror
    /// it. Shapes that are private to a library are left out.
    pub fn draw(
        self,
        canvas: &mut Canvas,
        layers: ShapeLayers,
        at: impl Fn(KicadPoint) -> Vector,
        options: &LineOptions,
    ) {
        let size = |length: SchCoord| f64::from(length.iu());

        let (style, endings, body) = match self {
            Self::Arc(arc) => {
                // KiCad swaps the ends of an arc that turns counterclockwise from its start, but
                // not their decorations.
                let mut points = [at(arc.start), at(arc.mid), at(arc.end)];
                let [[x1, y1], [x2, y2]] =
                    [[0, 1], [1, 2]].map(|[a, b]| [0, 1].map(|i| points[b][i] - points[a][i]));
                if x1 * y2 < y1 * x2 {
                    points.swap(0, 2);
                }
                (&arc.style, Some([&arc.start_ending, &arc.end_ending]), Body::Arc(points))
            }
            Self::Bezier(bezier) => (
                &bezier.style,
                Some([&bezier.start_ending, &bezier.end_ending]),
                Body::Bezier(Bezier(bezier.points.map(at))),
            ),
            Self::Circle(circle) => (
                &circle.style,
                None,
                Body::Circle { center: at(circle.center), radius: size(circle.radius).abs() },
            ),
            Self::Ellipse(ellipse) => {
                // KiCad does not mirror the angles, though *y* points up in symbols.
                let shape = Ellipse {
                    center: at(ellipse.center),
                    radii: [size(ellipse.major_radius), size(ellipse.minor_radius)],
                    rotation: ellipse.rotation.degrees().to_radians(),
                };
                let body = match ellipse.arc_angles {
                    None => Body::Ellipse(shape),
                    Some((start, end)) => {
                        let sweep = (end.degrees() - start.degrees()).rem_euclid(360.0);
                        let sweep = if sweep == 0.0 { TAU } else { sweep.to_radians() };
                        let start = start.degrees().to_radians();
                        Body::EllipseArc { ellipse: shape, start, sweep }
                    }
                };
                (&ellipse.style, None, body)
            }
            Self::Polyline(line) => {
                // Until it is drawn, there are up to two copies as numbers and two as points. Other
                // shapes have a limited number of points.
                let bytes = 2 * (size_of::<Vector>() + size_of::<Point>());
                if line.style.private || !canvas.has_room_for(line.points.len(), bytes) {
                    return;
                }
                (
                    &line.style,
                    Some([&line.start_ending, &line.end_ending]),
                    Body::Polyline(line.points.iter().copied().map(at).collect()),
                )
            }
            Self::Rectangle(rectangle) => {
                let corners = corners(at(rectangle.start), at(rectangle.end));
                let radius = size(rectangle.corner_radius);
                (&rectangle.style, None, Body::Rectangle { corners, radius })
            }
        };

        if !style.private {
            draw_shape(canvas, layers, look(style), body, endings, options);
        }
    }
}
