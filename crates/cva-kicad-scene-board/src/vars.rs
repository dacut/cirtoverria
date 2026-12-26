//! The variables of boards.

use {
    crate::BoardInfo,
    cva_kicad_board::Board,
    cva_kicad_common::{Budget, Uuid},
    cva_kicad_footprint::Footprint,
    cva_kicad_layer::Layer,
    cva_kicad_scene_footprint::footprint_var,
    cva_kicad_text_vars::{MAX_REFERENCE_DEPTH, TextBudget, title_block_var},
    std::{borrow::Cow, cell::OnceCell, collections::HashMap},
};

/// Finds the values of a board's variables (KiCad's `BOARD::ResolveTextVar`).
pub(crate) struct Variables<'a> {
    board: &'a Board,
    info: &'a BoardInfo<'a>,

    /// The footprints by reference, in lower case, found when they are first needed. Text variables
    /// name them by UUID or reference.
    footprints: OnceCell<HashMap<String, &'a Footprint>>,

    budget: &'a Budget,
}

/// What a footprint takes in [`Variables::footprints`], besides its reference: two entries, for
/// which the map has room for up to twice as many, and more while it grows, and a UUID.
const FOOTPRINT_BYTES: usize = 2 * 4 * size_of::<(String, &Footprint)>() + 36;

impl<'a> Variables<'a> {
    pub(crate) fn new(board: &'a Board, info: &'a BoardInfo<'a>, budget: &'a Budget) -> Self {
        Self { board, info, budget, footprints: OnceCell::new() }
    }

    fn footprint(&self, name: &str) -> Option<&'a Footprint> {
        let footprints = self.footprints.get_or_init(|| {
            let mut footprints = HashMap::new();
            for footprint in &self.board.footprints {
                // Lowercase letters can take more bytes. If there is no room, the budget tells.
                let reference = footprint.reference();
                if self
                    .budget
                    .spend_all([FOOTPRINT_BYTES, reference.len(), reference.len()])
                    .is_err()
                {
                    break;
                }
                // Of those with the same reference, KiCad takes the first.
                let reference = reference.to_lowercase();
                footprints.entry(reference).or_insert(footprint);
                if let Some(uuid) = footprint.uuid {
                    footprints.insert(uuid.to_string(), footprint);
                }
            }
            footprints
        });
        let uuid = name.parse().map(|uuid: Uuid| uuid.to_string()).ok();
        let by_uuid = uuid.and_then(|uuid| footprints.get(&uuid));
        by_uuid.or_else(|| footprints.get(&name.to_lowercase())).copied()
    }

    pub(crate) fn get(
        &self,
        token: &str,
        depth: usize,
        budget: &TextBudget<'_>,
        layer_name: &dyn Fn(Layer) -> Cow<'a, str>,
    ) -> Option<Cow<'a, str>> {
        if let Some((name, token)) = token.split_once(':') {
            let footprint = self.footprint(name).filter(|_| depth < MAX_REFERENCE_DEPTH);
            let value = footprint.and_then(|footprint| {
                let board = |token: &str, depth: usize, budget: &TextBudget<'_>| {
                    self.get(token, depth, budget, layer_name)
                };
                footprint_var(footprint, token, depth + 1, budget, layer_name, &board)
            });
            let unresolved = || budget.join(["<Unresolved: ", name, ":", token, ">"]).into();
            return Some(value.unwrap_or_else(unresolved));
        }

        let info = self.info;
        let project_var = |token: &str| match token {
            "PROJECTNAME" => Some(info.project_name.into()),
            _ => info.text_variables.get(token).map(|value| value.as_str().into()),
        };
        match token {
            "FILENAME" => return Some(info.path.rsplit('/').next().unwrap_or_default().into()),
            "FILEPATH" => return Some(info.path.into()),
            "VARIANT" | "VARIANT_DESC" => return Some("".into()),
            _ => {}
        }
        title_block_var(&self.board.title_block, token, budget, &project_var)
            .map(Cow::from)
            .or_else(|| project_var(token))
            .or_else(|| self.board.properties.get(token).map(|value| value.as_str().into()))
    }
}
