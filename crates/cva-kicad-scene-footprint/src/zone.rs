//! Zones and rule areas.

use {
    crate::{ItemPainter, painter::Frame},
    cva_kicad_board_item::Zone,
    cva_kicad_scene_shape::{Canvas, polyline},
    cva_scene::Paint,
};

impl ItemPainter<'_, '_> {
    /// Draws a zone: its fill, which the file has, and its outline on each of its layers. Fills
    /// have no outline of their own.
    pub fn zone(&self, canvas: &mut Canvas, zone: &Zone) {
        // The fills of zones in footprints are not relative to them.
        let board = Frame(None);
        if zone.rule_area.is_none() {
            for polygon in &zone.filled_polygons {
                if let Some(layer) = self.layers.zones(polygon.layer)
                    && let Some(points) = board.outline(canvas, &polygon.points)
                {
                    canvas.fill(layer, Paint::Layer, polyline(&points, true));
                }
            }
        }

        // Teardrops have the outline of their fill.
        if zone.teardrop.is_some() {
            return;
        }
        for layer in zone.layers.iter() {
            let Some(layer) = self.layers.items(layer) else { continue };
            for outline in &zone.outline {
                if let Some(points) = self.frame().outline(canvas, outline) {
                    canvas.stroke(layer, 0, Paint::Layer, polyline(&points, true));
                }
            }
        }
    }
}
