//! Tracks and vias.

use {
    crate::connection::{Conductor, Connections},
    cva_kicad_board::Setup,
    cva_kicad_board_item::{Track, Via, ViaPadstack, ViaUnusedLayers},
    cva_kicad_common::{PcbCoord, PcbPoint},
    cva_kicad_layer::Layer,
    cva_kicad_scene_footprint::{BoardLayers, HoleKind},
    cva_kicad_scene_shape::{Canvas, Vector, point, polyline},
    cva_scene::{Geometry, Paint},
};

fn vector(point: PcbPoint) -> Vector {
    [point.x, point.y].map(|v| f64::from(v.iu()))
}

/// How wide a track is: on copper, or, with some margin on each side, where it is free of solder
/// mask.
pub(crate) fn track_width(track: &Track, margin: Option<PcbCoord>) -> i64 {
    let width = i64::from(track.width.iu());
    width + 2 * margin.map_or(0, |margin| i64::from(margin.iu()).max(-width / 2))
}

pub(crate) fn draw_track(canvas: &mut Canvas, layer: u32, track: &Track, width: i64) {
    let Some(width) = u32::try_from(width).ok().filter(|&width| width > 0) else { return };
    let [start, end] = [track.start, track.end].map(vector);
    let line = polyline(&[start, end], false);
    let geometry = match track.mid {
        Some(mid) => {
            let [start, mid, end] = [start, vector(mid), end].map(point);
            let arc = Geometry::Arc { start, mid, end };
            if arc.arc_circle().is_some() { arc } else { line }
        }
        None => line,
    };
    canvas.stroke(layer, width, Paint::Layer, geometry);
}

pub(crate) fn draw_circle(canvas: &mut Canvas, layer: u32, center: PcbPoint, diameter: i64) {
    if let Some(radius) = u32::try_from(diameter / 2).ok().filter(|&radius| radius > 0) {
        let center = point(vector(center));
        canvas.fill(layer, Paint::Layer, Geometry::Circle { center, radius });
    }
}

/// Draws a track.
pub(crate) fn track(canvas: &mut Canvas, layers: &BoardLayers, setup: &Setup, track: &Track) {
    if let Some(layer) = layers.items(track.layer) {
        draw_track(canvas, layer, track, track_width(track, None));
    }

    let mask = match track.layer {
        Layer::F_CU => Layer::F_MASK,
        Layer::B_CU => Layer::B_MASK,
        _ => return,
    };
    if let Some(layer) = layers.items(mask).filter(|_| track.solder_mask) {
        let margin = track.solder_mask_margin.unwrap_or(setup.pad_to_mask_clearance);
        draw_track(canvas, layer, track, track_width(track, Some(margin)));
    }
}

/// How deep in the board a copper layer is.
fn depth(layer: Layer) -> u8 {
    match layer {
        Layer::F_CU => 0,
        Layer::B_CU => u8::MAX,
        _ => layer.id(),
    }
}

/// Whether a via goes to or through a copper layer.
pub(crate) fn via_has_layer(via: &Via, layer: Layer) -> bool {
    (depth(via.top)..=depth(via.bottom)).contains(&depth(layer))
}

/// The diameter of the copper that a via has on a layer.
pub(crate) fn via_size(via: &Via, layer: Layer) -> i64 {
    let size = match &via.padstack {
        ViaPadstack::FrontInnerBack { back, .. } if layer == Layer::B_CU => *back,
        ViaPadstack::FrontInnerBack { inner, .. } if layer != Layer::F_CU => *inner,
        ViaPadstack::Custom(sizes) => sizes.get(&layer).copied().unwrap_or(via.size),
        _ => via.size,
    };
    size.iu().into()
}

/// Whether the copper of a via on a layer may be removed (KiCad's `PCB_VIA::ConditionallyFlashed`).
pub(crate) fn via_is_removable(via: &Via, layer: Layer) -> bool {
    match via.unused_layers {
        ViaUnusedLayers::KeepAll => false,
        ViaUnusedLayers::RemoveAll => true,
        ViaUnusedLayers::RemoveExceptEnds | ViaUnusedLayers::StartEndOnly => {
            layer != via.top && layer != via.bottom
        }
    }
}

/// Whether a via has copper on a copper layer that it goes to or through (KiCad's
/// `PCB_VIA::FlashLayer`).
fn has_copper(via: &Via, layer: Layer, connections: &Connections) -> bool {
    !via_is_removable(via, layer)
        || (via.unused_layers != ViaUnusedLayers::StartEndOnly
            && (via.zone_layer_connections.contains(layer)
                || connections.is_connected(Conductor::Via(via), layer)))
}

/// Draws a via: its copper, its hole, and the openings in the solder mask if it is not tented.
pub(crate) fn via(
    canvas: &mut Canvas,
    layers: &BoardLayers,
    copper: impl IntoIterator<Item = Layer>,
    setup: &Setup,
    via: &Via,
    connections: &Connections,
) {
    for layer in copper {
        if let Some(scene_layer) = layers.items(layer)
            && via_has_layer(via, layer)
            && has_copper(via, layer, connections)
        {
            draw_circle(canvas, scene_layer, via.position, via_size(via, layer));
        }
    }

    let sides = [
        (via.top, Layer::F_CU, Layer::F_MASK, via.tenting.front, setup.tenting.front),
        (via.bottom, Layer::B_CU, Layer::B_MASK, via.tenting.back, setup.tenting.back),
    ];
    for (end, copper, mask, tented, tented_by_default) in sides {
        if end == copper
            && !tented.unwrap_or(tented_by_default)
            && let Some(layer) = layers.items(mask)
        {
            // KiCad limits a margin that makes it smaller by the size on the front.
            let margin = i64::from(setup.pad_to_mask_clearance.iu());
            let margin = margin.max(-via_size(via, via.top) / 2);
            draw_circle(canvas, layer, via.position, via_size(via, copper) + 2 * margin);
        }
    }

    if let Some(drill) = via.drill {
        draw_circle(canvas, layers.holes(HoleKind::Via), via.position, drill.iu().into());
    }
}
