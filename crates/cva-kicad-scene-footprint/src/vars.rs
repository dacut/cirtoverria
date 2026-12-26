//! Variables in text.

use {
    crate::ItemPainter,
    cva_kicad_board_item::NetRef,
    cva_kicad_common::{Budget, unescape_within},
    cva_kicad_footprint::{Footprint, REFERENCE_FIELD, VALUE_FIELD},
    cva_kicad_layer::Layer,
    cva_kicad_text_vars::{TextBudget, finalize, resolve_text_vars},
    std::borrow::Cow,
};

/// Finds the value of a variable of the board: given its name, how deep in other variables it is,
/// and what can still be spent on this text.
pub type BoardVars<'a, 'v> = dyn Fn(&str, usize, &TextBudget<'_>) -> Option<Cow<'v, str>> + 'a;

/// Text with its variables replaced by what they stand for, as it is shown. `${LAYER}` is `layer`,
/// and `resolve` finds the others. Everything is charged to `budget`.
pub fn shown_text<'t, 'v>(
    text: &'t str,
    layer: &str,
    depth: usize,
    budget: &TextBudget<'_>,
    resolve: &dyn Fn(&str, usize) -> Option<Cow<'v, str>>,
) -> Cow<'t, str> {
    let text = unescape_within(text, budget.all());
    let resolved = resolve_text_vars(text, depth, budget, &|token, depth| match token {
        "LAYER" => budget.charge(layer.to_owned().into()),
        _ => resolve(token, depth + 1),
    });
    finalize(resolved, budget.all())
}

/// The value of a variable of a footprint, or else of the board (KiCad's
/// `FOOTPRINT::ResolveTextVar`).
pub fn footprint_var<'a, 'v: 'a>(
    footprint: &'a Footprint,
    token: &str,
    depth: usize,
    budget: &TextBudget<'_>,
    layer_name: &dyn Fn(Layer) -> Cow<'v, str>,
    board: &BoardVars<'_, 'v>,
) -> Option<Cow<'a, str>> {
    let field = |name: &str| {
        let text = &footprint.field(name)?.text;
        let resolve = |token: &str, depth: usize| {
            footprint_var(footprint, token, depth, budget, layer_name, board)
        };
        let layer = layer_name(text.layer);
        Some(shown_text(&text.text, &layer, depth + 1, budget, &resolve))
    };
    let when = |set: bool, text: &'static str| Some(if set { text } else { "" }.into());
    let attributes = &footprint.attributes;

    match token {
        "REFERENCE" => return Some(field(REFERENCE_FIELD).unwrap_or_default()),
        "VALUE" => return Some(field(VALUE_FIELD).unwrap_or_default()),
        "LAYER" => return Some(layer_name(footprint.layer)),
        "FOOTPRINT_LIBRARY" => return Some(footprint.lib_id.library.as_str().into()),
        "FOOTPRINT_NAME" => return Some(footprint.lib_id.name.as_str().into()),
        "EXCLUDE_FROM_BOM" => return when(attributes.exclude_from_bom, "Excluded from BOM"),
        "EXCLUDE_FROM_POS_FILES" => {
            return when(attributes.exclude_from_pos_files, "Excluded from position files");
        }
        "EXCLUDE_FROM_BOARD" => return when(false, ""),
        "EXCLUDE_FROM_SIM" => {
            return when(attributes.exclude_from_sim, "Excluded from simulation");
        }
        "DNP" => return when(attributes.dnp, "DNP"),
        _ => {}
    }

    if let Some((function, number)) = token.split_once('(')
        && matches!(function, "SHORT_NET_NAME" | "NET_NAME" | "PIN_NAME")
    {
        let number = number.rsplit_once(')').map_or(number, |(number, _)| number);
        if let Some(pad) = footprint.pads.iter().find(|pad| pad.number == number) {
            let net = match &pad.net {
                Some(NetRef::Name(name)) => name.as_str(),
                _ => "",
            };
            return Some(match function {
                "PIN_NAME" => pad.pin_function.as_str().into(),
                "NET_NAME" => net.into(),
                _ => net.rsplit('/').next().unwrap_or(net).into(),
            });
        }
    }

    field(token).or_else(|| board(token, depth + 1, budget))
}

impl ItemPainter<'_, '_> {
    /// Text on a layer as it is shown.
    pub(crate) fn shown<'t>(&self, text: &'t str, layer: Layer, budget: &Budget) -> Cow<'t, str> {
        let budget = TextBudget::new(budget);
        let resolve = |token: &str, depth: usize| match self.footprint {
            Some(footprint) => {
                footprint_var(footprint, token, depth, &budget, self.layer_name, self.vars)
            }
            None => (self.vars)(token, depth, &budget),
        };
        shown_text(text, &(self.layer_name)(layer), 0, &budget, &resolve)
    }
}
