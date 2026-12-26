//! What is connected to pads and vias. Where nothing is, they may have no copper.

use {
    crate::{
        boxes::Boxes,
        track::{draw_circle, draw_track, track_width, via_has_layer, via_is_removable, via_size},
    },
    cva_kicad_board::{Board, TrackItem},
    cva_kicad_board_item::{NetRef, Track, Via},
    cva_kicad_common::{Budget, OverBudget},
    cva_kicad_footprint::Footprint,
    cva_kicad_layer::{Layer, LayerSet},
    cva_kicad_pad::{Pad, PadKind, UnusedLayers},
    cva_kicad_scene_footprint::{Area, pad_area},
    cva_kicad_scene_shape::{Canvas, Vector},
    std::{
        cell::OnceCell,
        collections::{HashMap, hash_map::Entry},
        ptr,
    },
};

/// Something made of copper, other than a zone.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Conductor<'a> {
    Track(&'a Track),
    Via(&'a Via),
    Pad(&'a Footprint, &'a Pad),
}

impl<'a> Conductor<'a> {
    fn net(self) -> Option<&'a NetRef> {
        match self {
            Self::Track(track) => track.net.as_ref(),
            Self::Via(via) => via.net.as_ref(),
            Self::Pad(_, pad) => pad.net.as_ref(),
        }
    }

    fn layers(self) -> LayerSet {
        match self {
            Self::Track(track) => LayerSet::of(&[track.layer]),
            Self::Via(via) => {
                let layers = LayerSet::ALL_COPPER.iter();
                layers.filter(|&layer| via_has_layer(via, layer)).collect()
            }
            Self::Pad(_, pad) => pad.layers & LayerSet::ALL_COPPER,
        }
    }

    /// Where it connects to what touches it on a layer (KiCad's `ItemsTouchOnLayer`). For pads and
    /// vias, that is only their hole where their copper may be removed.
    fn area(self, layer: Layer, budget: &Budget) -> Area {
        let mut canvas = Canvas::new(budget);
        match self {
            Self::Track(track) => {
                draw_track(&mut canvas, 0, track, track_width(track, None));
            }
            Self::Via(via) => {
                let drill = via.drill.filter(|_| via_is_removable(via, layer));
                let size = drill.map_or(via_size(via, layer), |drill| drill.iu().into());
                draw_circle(&mut canvas, 0, via.position, size);
            }
            Self::Pad(footprint, pad) => return pad_area(footprint, pad, layer, budget),
        }
        Area::new(&canvas.shapes)
    }

    /// Whether the other, if it touches this, is a reason for this to have copper there.
    fn is_reason_for(self, other: Self) -> bool {
        match (self, other) {
            (Self::Via(a), Self::Via(b)) => !ptr::eq(a, b),
            (Self::Pad(footprint, pad), Self::Pad(other_footprint, other_pad)) => {
                let is_removed = |pad: &Pad| {
                    pad.kind == PadKind::ThroughHole && pad.unused_layers != UnusedLayers::KeepAll
                };
                !ptr::eq(footprint, other_footprint) && !(is_removed(pad) && is_removed(other_pad))
            }
            _ => true,
        }
    }
}

/// Conductors by layer and net.
type ByNet<'a> = HashMap<(Layer, Option<&'a NetRef>), Boxes<Conductor<'a>>>;

/// What a net on a layer takes in [`ByNet`] and in the map that it is made from, besides its
/// conductors. Maps have room for up to twice as many, and more while they grow.
const MAP_ENTRY_BYTES: usize = 4 * size_of::<((Layer, Option<&NetRef>), Boxes<Conductor<'_>>)>();

/// The conductors of a board.
#[derive(Debug)]
pub(crate) struct Connections<'a> {
    board: &'a Board,
    budget: &'a Budget,

    /// Found when they are first needed, which on most boards is never.
    conductors: OnceCell<ByNet<'a>>,
}

impl<'a> Connections<'a> {
    pub(crate) fn new(board: &'a Board, budget: &'a Budget) -> Self {
        Self { board, budget, conductors: OnceCell::new() }
    }

    /// Whether something other than a zone is connected to a pad or via on a layer.
    pub(crate) fn is_connected(&self, conductor: Conductor, layer: Layer) -> bool {
        let conductors = self.conductors.get_or_init(|| self.find().unwrap_or_default());
        let area = conductor.area(layer, self.budget);
        let near = area.bounds().zip(conductors.get(&(layer, conductor.net())));
        near.is_some_and(|(bounds, conductors)| {
            conductors.any(bounds, |&other| {
                other.is_reason_for(conductor) && area.touches(&other.area(layer, self.budget))
            })
        })
    }

    fn find(&self) -> Result<ByNet<'a>, OverBudget> {
        let tracks = self.board.tracks.iter().map(|item| match item {
            TrackItem::Track(track) => Conductor::Track(track),
            TrackItem::Via(via) => Conductor::Via(via),
        });
        let pads = self.board.footprints.iter().flat_map(|footprint| {
            footprint.pads.iter().map(move |pad| Conductor::Pad(footprint, pad))
        });

        // Pads can be on all copper layers there could be.
        let on_board: LayerSet = self.board.layers.iter().map(|layer| layer.layer).collect();
        let mut found: HashMap<_, Vec<([Vector; 2], Conductor)>> = HashMap::new();
        for conductor in tracks.chain(pads) {
            for layer in (conductor.layers() & on_board).iter() {
                if let Some(bounds) = conductor.area(layer, self.budget).bounds() {
                    let list = match found.entry((layer, conductor.net())) {
                        Entry::Occupied(entry) => entry.into_mut(),
                        Entry::Vacant(entry) => {
                            self.budget.spend(MAP_ENTRY_BYTES)?;
                            entry.insert(Vec::new())
                        }
                    };
                    self.budget.push(list, (bounds, conductor))?;
                }
            }
        }
        Ok(found.into_iter().map(|(key, boxes)| (key, Boxes::new(boxes))).collect())
    }
}
