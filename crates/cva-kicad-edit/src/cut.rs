//! Cutting out wires under symbols.

use {
    crate::{
        Rejection,
        editor::{Editor, Part},
        geometry::distance,
        wires::{Points, Wires},
    },
    cva_kicad_common::{Point, Uuid},
    cva_kicad_schematic::{Item, LineKind},
    std::{
        collections::{BTreeMap, BTreeSet},
        rc::Rc,
    },
};

/// On how many wires pins can be, a wire counting once for each pin. Files can have many wires that
/// cover each other.
const MAX_CONTACTS: usize = 1_000_000;

/// Cuts out the part of each wire that is between two pins of one of these symbols, so that they
/// are put into the wire instead of being bridged by it. If a wire has more than two of a symbol's
/// pins on it, it stays, as in KiCad.
///
/// This is only for wires that were there before. Those that this command has changed belong to
/// what was moved.
pub(crate) fn cut_under(editor: &mut Editor<'_>, symbols: &[Uuid]) -> Result<(), Rejection> {
    let mut pins: Vec<BTreeSet<Point>> = Vec::new();
    for &id in symbols {
        if let Ok(item @ Item::Symbol(_)) = editor.item(id) {
            pins.push(editor.definitions.connection_points(item).into_iter().collect());
        }
    }
    pins.retain(|pins| pins.len() > 1);
    if pins.is_empty() {
        return Ok(());
    }
    let mut points = Points::default();
    pins.iter().flatten().for_each(|&pin| points.insert(pin));
    let wires = Wires::new(editor.items(), Rc::new(points));

    // Where each wire is cut, from the pin that is closer to its start.
    let mut cuts: BTreeMap<Uuid, Vec<[Point; 2]>> = BTreeMap::new();
    let mut contacts = 0;
    for pins in &pins {
        let mut on_wires: BTreeMap<Uuid, Vec<Point>> = BTreeMap::new();
        for &pin in pins {
            for met in wires.at((pin, LineKind::Wire)) {
                if editor.has_changed(met.id) || editor.is_locked(met.id) {
                    continue;
                }
                contacts += 1;
                if contacts > MAX_CONTACTS {
                    return Err(Rejection::TooLarge);
                }
                on_wires.entry(met.id).or_default().push(pin);
            }
        }
        for (wire, pins) in on_wires {
            if let &[first, second] = pins.as_slice() {
                cuts.entry(wire).or_default().push([first, second]);
            }
        }
    }
    for (id, mut cuts) in cuts {
        let Some(wire) = editor.line(id).cloned() else { continue };
        // Points in one line are in the order of the line, or in the opposite one.
        let is_reversed = wire.start > wire.end;
        for cut in &mut cuts {
            cut.sort_unstable();
        }
        cuts.sort_unstable();
        let mut left = Vec::new();
        let mut start = wire.start.min(wire.end);
        for [first, second] in cuts {
            // Symbols can cover each other.
            if first > start {
                left.push([start, first]);
            }
            start = start.max(second);
        }
        if start < wire.start.max(wire.end) {
            left.push([start, wire.start.max(wire.end)]);
        }
        if is_reversed {
            left.reverse();
            left.iter_mut().for_each(|ends| ends.reverse());
        }
        let mut left = left.into_iter();
        let Some([start, end]) = left.next() else {
            editor.remove(id)?;
            continue;
        };
        for (part, from, to) in [(Part::Start, wire.start, start), (Part::End, wire.end, end)] {
            if distance(from, to) != Some(Point::ORIGIN) {
                editor.shift_from(id, part, from, to)?;
            }
        }
        for [start, end] in left {
            editor.add_like(&wire, start, end)?;
        }
    }
    Ok(())
}
