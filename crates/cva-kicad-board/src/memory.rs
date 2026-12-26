//! How much memory a board takes.

use {
    crate::{BoardDrawing, StackupSublayer, TrackItem},
    cva_kicad_common::InvalidItem,
    cva_kicad_footprint::{Field, Footprint},
    cva_kicad_layer::Layer,
    cva_kicad_pad::Pad,
    cva_kicad_sexpr::{Atom, AtomKind, List, Value},
    std::slice,
};

/// The most memory that one of something takes in a list that is growing: there is the old room and
/// the new, which is twice as large.
const fn in_list<T>() -> u64 {
    3 * size_of::<T>() as u64
}

/// What a board takes without any items.
pub(crate) const BOARD: u64 = 20_000;

/// The most that an item takes, besides what is in it.
const ITEM: u64 = in_list::<BoardDrawing>() + 200;

/// The same for a track or via.
const TRACK: u64 = in_list::<TrackItem>();

/// The same for a pad, on a footprint or in a list of its shapes.
const PAD: u64 = in_list::<Pad>() + 200;

/// The same for a footprint, all of which have some fields.
const FOOTPRINT: u64 = in_list::<Footprint>() + 5 * in_list::<Field>() + 1_000;

/// The most that a list takes that is none of these, besides what is in it.
const LIST: u64 = 400;

/// The most that a point of an outline takes.
const POINT: u64 = 100;

/// The most that a net takes, besides its name. Old boards have a list of them.
const NET: u64 = 100;

/// The most that an atom takes, besides its text. Some are in lists of their own.
const ATOM: u64 = 72;

/// The most that text takes besides what is in it, if it is kept.
const TEXT: u64 = 32;

/// The most that a value takes that is kept as it was read, besides its text.
const VALUE: u64 = size_of::<Value>() as u64 + 16;

/// The most memory that an item of `(kicad_pcb ...)` takes on the board if it can be read, in
/// bytes, roughly.
pub(crate) fn item_memory(item: &Value) -> u64 {
    // What is copied is counted again. That is only so for lists that are directly in an item:
    // doing this for others inside of them could take very long.
    let copies = match item.as_list() {
        Some(list) if list.is("footprint") || list.is("module") => {
            lists(list, "pad").map(inherited_memory).sum()
        }
        // These are kept as they were read, and read from that at the end.
        Some(list) if list.is("net_chains") => raw_memory(&list.items),
        _ => 0,
    };
    copies + value_memory(item)
}

/// The same for anything in an item.
fn value_memory(value: &Value) -> u64 {
    match value {
        Value::Atom(atom) => ATOM + atom_memory(atom),
        Value::List(list) => list_memory(list),
    }
}

/// What an atom takes besides what there always is for it. While it is read, there can be several
/// copies of its text.
fn atom_memory(atom: &Atom) -> u64 {
    // Each of these starts another sublayer.
    let sublayer = if atom.text() == "addsublayer" { in_list::<StackupSublayer>() } else { 0 };
    sublayer + 3 * atom.text().len() as u64
}

fn list_memory(list: &List) -> u64 {
    let items = || list.items.iter().map(value_memory).sum::<u64>();

    match list.head().unwrap_or_default() {
        "xy" if is_point(list) => POINT,
        "net" => NET + items(),
        // These are parts of what they are in, which has room for them whether they are there or
        // not. Most of what is in a board's file are such.
        "at" | "start" | "mid" | "end" | "center" | "size" | "width" | "drill" | "uuid"
        | "tstamp" | "thickness" | "layer" | "stroke" | "type" => {
            let part = |item: &Value| match item {
                Value::Atom(atom) => TEXT + atom_memory(atom),
                Value::List(list) => list_memory(list),
            };
            list.items.iter().skip(1).map(part).sum()
        }
        "footprint" | "module" => FOOTPRINT + items(),
        "pad" => PAD + items(),
        "segment" | "arc" | "via" => TRACK + items(),
        // These are kept as they were read.
        "stackup_table" | "drill_chart" => ITEM + raw_memory(&list.items),
        head if is_item(head) => ITEM + items(),
        _ => LIST + items(),
    }
}

/// Whether this has two numbers, as points do. Generators can have other properties of that name.
fn is_point(list: &List) -> bool {
    let is_number = |item: &Value| item.as_atom().is_some_and(|a| a.kind() == AtomKind::Number);
    matches!(list.args(), [x, y] if is_number(x) && is_number(y))
}

/// The lists with a name that are directly in another.
fn lists<'a>(list: &'a List, head: &'static str) -> impl Iterator<Item = &'a List> {
    list.items.iter().filter_map(Value::as_list).filter(move |list| list.is(head))
}

/// What the copies of a pad's own shapes take, which each layer of its padstack gets that has none
/// itself.
fn inherited_memory(pad: &List) -> u64 {
    let layers = || lists(pad, "padstack").flat_map(|padstack| lists(padstack, "layer"));
    let inheriting = layers().filter(|layer| layer.child("primitives").is_none()).count();
    if inheriting == 0 {
        return 0;
    }

    // Those of the front layer are the pad's own as well, which is any without a mode.
    let shapes = lists(pad, "primitives").chain(layers().flat_map(|l| lists(l, "primitives")));
    let copies = inheriting.min(usize::from(Layer::MAX_COPPER));
    shapes.map(list_memory).sum::<u64>().saturating_mul(copies as u64)
}

/// What values take that are kept as they were read.
fn raw_memory(values: &[Value]) -> u64 {
    let memory = |value: &Value| match value {
        Value::Atom(atom) => VALUE + atom.text().len() as u64,
        Value::List(list) => VALUE + raw_memory(&list.items),
    };
    values.iter().map(memory).sum()
}

/// Whether the lists with this head are items, or something else that is as large.
fn is_item(head: &str) -> bool {
    matches!(
        head,
        "zone"
            | "point"
            | "group"
            | "generated"
            | "constraint"
            | "dimension"
            | "target"
            | "image"
            | "barcode"
            | "table"
            | "table_cell"
            | "property"
            | "model"
            | "variant"
            | "grid_item"
            | "drill_map"
    ) || head.starts_with("gr_")
        || head.starts_with("fp_")
}

/// The most memory that an item takes that cannot be read. It is kept as it was read, with an error
/// that can have some of its text.
pub(crate) fn invalid_item_memory(item: &Value) -> u64 {
    in_list::<InvalidItem>() + 200 + raw_memory(slice::from_ref(item))
}

/// How many nets there are in an item. In old boards, these are numbers, and each gets a copy of
/// its name.
pub(crate) fn net_count(value: &Value) -> u64 {
    let Value::List(list) = value else { return 0 };
    u64::from(list.is("net")) + list.items.iter().map(net_count).sum::<u64>()
}

#[cfg(test)]
mod tests {
    use {super::*, cva_kicad_sexpr::parse};

    /// Everything is looked at a few times at most, however deep it is.
    #[test]
    fn deep_items() {
        for (start, end) in [
            ("(pad (padstack (layer)) (primitives ", "))"),
            ("(footprint (pad (padstack (layer)) (primitives ", ")))"),
            ("(net_chains (net_chain ", "))"),
        ] {
            let text = format!("(footprint {}{})", start.repeat(60), end.repeat(60));
            let memory = item_memory(&parse(&text).unwrap());
            // Each time would be another copy.
            assert!(memory < 10_000_000, "{start}: {memory}");
        }
    }
}
