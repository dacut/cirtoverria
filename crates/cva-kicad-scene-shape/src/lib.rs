//! Drawing the shapes and text in KiCad files as [`cva_scene`] shapes.
//!
//! Symbols, schematics, footprints, and boards have the same kinds of shapes and text, but on
//! different layers, in different places, and in different units. This crate has what they share:
//! outlines with dashes, fills and hatching, decorations at the ends of lines, curves, and text
//! that wraps in a box. The shapes collect in a [`Canvas`].
//!
//! ```
//! use {
//!     cva_kicad_common::{Budget, Fill, PcbCoord, Stroke},
//!     cva_kicad_scene_shape::{Body, Canvas, LineOptions, ShapeLayers, ShapeLook, draw_shape},
//! };
//!
//! let look = ShapeLook { stroke: &Stroke::<PcbCoord>::default(), fill: &Fill::default() };
//! let layers = ShapeLayers { fill: 0, outline_fill: 1, outline: 2 };
//! let circle = Body::Circle { center: [0.0; 2], radius: 1_000_000.0 };
//! let options = LineOptions { width: PcbCoord(100_000), ..LineOptions::default() };
//! let budget = Budget::unlimited();
//! let mut canvas = Canvas::new(&budget);
//! draw_shape(&mut canvas, layers, look, circle, None, &options);
//! assert_eq!(canvas.shapes[0].layer, 2);
//! ```

mod canvas;
mod curve;
mod shape;
mod text;

use cva_kicad_common::{Coord, LineStyle, SchCoord};

pub use {
    canvas::{Canvas, paint, point, polyline},
    curve::{Bezier, Ellipse, Vector, arc_points, tolerance},
    shape::{Body, ShapeLayers, ShapeLook, corners, draw_shape, rounded_rectangle},
    text::{TextArea, draw_text, is_vertical, text_bounds, text_style},
};

/// How lines are drawn where they do not say.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineOptions<C: Coord = SchCoord> {
    /// The width.
    pub width: C,

    /// The width of the thinnest lines. Those that are meant to be thinner are drawn with this. When
    /// KiCad plots schematics, this can be chosen, and is 0.0847 mm by default.
    pub min_width: C,

    /// The length of dashes, as a multiple of the line's width. The round ends of dashes count.
    pub dash_ratio: f64,

    /// The length of the gaps between dashes, as a multiple of the line's width.
    pub gap_ratio: f64,

    /// Whether the dashes of rectangles, polygons, and Bézier curves start again on each side, or
    /// on each line that a curve is made of, rather than going on around the corners. They do on
    /// boards.
    pub dashed_sides: bool,

    /// The width of hatching lines, as a multiple of the outline's width.
    pub hatch_ratio: f64,

    /// The space between hatching lines, as a multiple of their own width.
    pub hatch_spacing: f64,
}

impl<C: Coord> Default for LineOptions<C> {
    /// KiCad's defaults for schematics, with the dashes of ISO 128-2.
    fn default() -> Self {
        Self {
            width: C::from_mils(6),
            min_width: C::from_mm(0.0212),
            dash_ratio: 12.0,
            gap_ratio: 3.0,
            dashed_sides: false,
            hatch_ratio: 0.5,
            hatch_spacing: 40.0,
        }
    }
}

impl<C: Coord> LineOptions<C> {
    /// The width to draw a line with, given the one it is meant to have.
    pub fn pen_width(&self, width: u32) -> u32 {
        width.max(u32::try_from(self.min_width.iu()).unwrap_or(0))
    }

    /// The dashes KiCad draws a style of line with. The round ends of dashes add the width of the
    /// line to their length and take it from the gaps.
    pub fn dashes(&self, style: LineStyle, width: u32) -> Vec<u32> {
        let scale = |ratio: f64| (f64::from(width) * ratio).round() as u32;
        let dash = scale((self.dash_ratio - 1.0).max(1.0));
        let gap = scale((self.gap_ratio + 1.0).max(1.0));
        let dot = scale(0.2);

        match style {
            LineStyle::Default | LineStyle::Solid => Vec::new(),
            LineStyle::Dash => vec![dash, gap],
            LineStyle::Dot => vec![dot, gap],
            LineStyle::DashDot => vec![dash, gap, dot, gap],
            LineStyle::DashDotDot => vec![dash, gap, dot, gap, dot, gap],
        }
    }
}
