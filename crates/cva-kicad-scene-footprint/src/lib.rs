//! Drawings of KiCad footprints, as [`cva_scene`] scenes.
//!
//! [`footprint_scene`] draws a footprint from a library, following `BRDITEMS_PLOTTER` and what it
//! calls:
//!
//! ```
//! use {
//!     cva_kicad_common::Budget,
//!     cva_kicad_footprint::FootprintFile,
//!     cva_kicad_layer::Layer,
//!     cva_kicad_scene_footprint::{BoardLayers, BoardOptions, footprint_scene},
//! };
//!
//! let file = FootprintFile::parse(r#"(footprint "R" (version 20261031) (generator "pcbnew")
//!     (layer "F.Cu")
//!     (pad "1" smd rect (at -0.5 0) (size 0.6 0.5) (layers "F.Cu" "F.Mask")))"#).unwrap();
//! let options = BoardOptions::default();
//! let scene = footprint_scene(&file.footprint, &options, &Budget::unlimited());
//! let layers = BoardLayers::default();
//! assert_eq!(scene.items[0].shapes[0].layer, layers.items(Layer::F_CU).unwrap());
//! ```
//!
//! The rest is for drawing whole boards, which have the same kinds of items outside of footprints:
//! an [`ItemPainter`] draws those, and a [`FootprintPainter`] all of a footprint that is on a
//! board.
//!
//! # Differences from KiCad
//!
//! - The outlines of zones and rule areas are drawn as the thinnest lines, without hatching.
//! - Text that is cut out of a filled box is drawn as text with an outline around it.
//! - Openings in the solder mask or paste that are smaller than the copper of a custom pad are only
//!   drawn smaller where the pad is made of lines, circles, rectangles, and convex polygons.
//! - Hatching goes on behind text and other shapes on the same layer, around which KiCad leaves
//!   some space. Crossed lines are as they are on KiCad's screen, which plots them closer together.
//! - Chinese characters are drawn as boxes (see [`cva_stroke_font`]).
//! - The colors are not KiCad's.
//!
//! # Not yet handled
//!
//! - Reference images and barcodes.
//! - Text in outline fonts is drawn with KiCad's own font.
//! - Expressions in text (`@{...}`) are drawn as they are written.
//! - The text variable `${NET_CLASS(pad)}`.
//! - Margins of the solder mask and paste that come from custom design rules.
//! - Variants.

mod area;
mod dimension;
mod footprint;
mod layer;
mod pad;
mod painter;
mod polygon;
mod shape;
mod table;
mod text;
mod vars;
mod zone;

pub use {
    area::{Area, overlap, union},
    footprint::{FootprintPainter, FootprintPart, footprint_scene},
    layer::{BoardLayers, HoleKind},
    pad::{has_copper, pad_area},
    painter::{BoardOptions, ItemPainter},
    vars::{BoardVars, footprint_var, shown_text},
};
