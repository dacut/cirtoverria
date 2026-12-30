//! What viewers ask to do, as what the edit crate can do.

use {
    crate::symbols::Definitions,
    cva_kicad_common::{Point, SchCoord, Uuid},
    cva_kicad_edit::{Command, Edit, NewItem, Turn},
    cva_kicad_schematic::{InstancePath, LabelKind, LineKind, Mirror},
    cva_live::{DrawingKind, LiveProject},
    cva_protocol::{
        Command as Asked, Edit as AskedEdit, LabelKind as AskedLabel, Mirror as AskedMirror,
        NewItem as AskedItem, Turn as AskedTurn,
    },
    std::collections::BTreeSet,
};

/// What a command is for.
#[derive(Debug, PartialEq)]
pub(crate) enum Action {
    Edit(Command),
    Save { overwrite: Vec<String> },
    Discard,
    Restore,
}

/// The symbols that a command adds, by library and name.
pub(crate) fn wanted_symbols(asked: &Asked) -> BTreeSet<(String, String)> {
    let Asked::Edit { edit: AskedEdit::Add { items }, .. } = asked else { return BTreeSet::new() };
    items.iter().filter_map(wanted_symbol).collect()
}

/// The library and name of a symbol to add.
pub(crate) fn wanted_symbol(item: &AskedItem) -> Option<(String, String)> {
    match item {
        AskedItem::Symbol { library, name, .. } => Some((library.clone(), name.clone())),
        _ => None,
    }
}

/// Finds out what a viewer that sees `project` asks for, or says why that cannot be.
/// `definitions` has to have the [symbols](wanted_symbols) that this adds.
pub(crate) fn action(
    asked: Asked,
    project: &LiveProject,
    definitions: &Definitions,
) -> Result<Action, String> {
    Ok(match asked {
        Asked::Edit { drawing, edit } => {
            let sheet = sheet(project, &drawing)?;
            Action::Edit(Command::Edit { sheet, edit: read_edit(edit, definitions)? })
        }
        Asked::Annotate { drawing, reset } => {
            let sheet = drawing.map(|drawing| sheet(project, &drawing)).transpose()?;
            Action::Edit(Command::Annotate { sheet, reset })
        }
        Asked::Undo => Action::Edit(Command::Undo),
        Asked::Redo => Action::Edit(Command::Redo),
        Asked::Save { overwrite } => Action::Save { overwrite },
        Asked::Discard => Action::Discard,
        Asked::Restore => Action::Restore,
    })
}

fn sheet(project: &LiveProject, drawing: &str) -> Result<InstancePath, String> {
    let drawing = project.drawing(drawing).ok_or("the sheet is no longer there")?;
    match &drawing.info().kind {
        DrawingKind::Sheet { path, .. } => Ok(path.clone()),
        DrawingKind::Board => Err("boards cannot be edited yet".to_owned()),
    }
}

pub(crate) fn read_id(id: &str) -> Result<Uuid, String> {
    id.parse().map_err(|_| "an ID is not a UUID".to_owned())
}

fn read_ids(ids: &[String]) -> Result<Vec<Uuid>, String> {
    ids.iter().map(|id| read_id(id)).collect()
}

/// Sheets and their scenes have the same units.
fn point([x, y]: [i32; 2]) -> Point {
    Point::new(SchCoord(x), SchCoord(y))
}

fn read_edit(edit: AskedEdit, definitions: &Definitions) -> Result<Edit, String> {
    Ok(match edit {
        AskedEdit::Move { items, by, keep_connected } => {
            Edit::Move { items: read_ids(&items)?, by: point(by), keep_connected }
        }
        AskedEdit::Delete { items } => Edit::Delete { items: read_ids(&items)? },
        AskedEdit::Add { items } => {
            let items = items.into_iter().map(|item| read_item(item, definitions));
            Edit::Add { items: items.collect::<Result<_, _>>()? }
        }
        AskedEdit::Turn { items, turn } => {
            let turn = match turn {
                AskedTurn::Left => Turn::Left,
                AskedTurn::Right => Turn::Right,
                AskedTurn::Sideways => Turn::Sideways,
                AskedTurn::UpsideDown => Turn::UpsideDown,
            };
            Edit::Turn { items: read_ids(&items)?, turn }
        }
        AskedEdit::SetField { item, name, value } => {
            Edit::SetField { item: read_id(&item)?, name, value }
        }
        AskedEdit::SetText { item, text } => Edit::SetText { item: read_id(&item)?, text },
    })
}

pub(crate) fn read_item(item: AskedItem, definitions: &Definitions) -> Result<NewItem, String> {
    let line = |id: String, kind, start, end| {
        let id = read_id(&id)?;
        Ok(NewItem::Line { id, kind, start: point(start), end: point(end) })
    };
    match item {
        AskedItem::Wire { id, start, end } => line(id, LineKind::Wire, start, end),
        AskedItem::Bus { id, start, end } => line(id, LineKind::Bus, start, end),
        AskedItem::Line { id, start, end } => line(id, LineKind::Graphic, start, end),
        AskedItem::Junction { id, position } => {
            Ok(NewItem::Junction { id: read_id(&id)?, position: point(position) })
        }
        AskedItem::NoConnect { id, position } => {
            Ok(NewItem::NoConnect { id: read_id(&id)?, position: point(position) })
        }
        AskedItem::Label { id, kind, text, position, rotation } => {
            let kind = match kind {
                AskedLabel::Local => LabelKind::Local,
                AskedLabel::Global => LabelKind::Global,
                AskedLabel::Hierarchical => LabelKind::Hierarchical,
            };
            let (id, position) = (read_id(&id)?, point(position));
            Ok(NewItem::Label { id, kind, text, position, rotation })
        }
        AskedItem::Symbol { id, library, name, unit, position, rotation, mirror } => {
            let mirror = match mirror {
                None => Mirror::None,
                Some(AskedMirror::X) => Mirror::X,
                Some(AskedMirror::Y) => Mirror::Y,
            };
            let definition = definitions.get(&(library, name));
            let definition = definition.ok_or("there is no such symbol")?.clone();
            let (id, position) = (read_id(&id)?, point(position));
            Ok(NewItem::Symbol { id, definition, unit, position, rotation, mirror })
        }
    }
}
