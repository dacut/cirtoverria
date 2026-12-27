//! What viewers ask to do, as what the edit crate can do.

use {
    cva_kicad_common::{Point, SchCoord, Uuid},
    cva_kicad_edit::{Command, Edit, NewItem},
    cva_kicad_schematic::{InstancePath, LineKind},
    cva_live::{DrawingKind, LiveProject},
    cva_protocol::{Command as Asked, Edit as AskedEdit, NewItem as AskedItem},
};

/// What a command is for.
#[derive(Debug, PartialEq)]
pub(crate) enum Action {
    Edit(Command),
    Save { overwrite: Vec<String> },
    Discard,
}

/// Finds out what a viewer that sees `project` asks for, or says why that cannot be.
pub(crate) fn action(asked: Asked, project: &LiveProject) -> Result<Action, String> {
    Ok(match asked {
        Asked::Edit { drawing, edit } => {
            let sheet = sheet(project, &drawing)?;
            Action::Edit(Command::Edit { sheet, edit: read_edit(edit)? })
        }
        Asked::Undo => Action::Edit(Command::Undo),
        Asked::Redo => Action::Edit(Command::Redo),
        Asked::Save { overwrite } => Action::Save { overwrite },
        Asked::Discard => Action::Discard,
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

fn read_edit(edit: AskedEdit) -> Result<Edit, String> {
    Ok(match edit {
        AskedEdit::Move { items, by, keep_connected } => {
            Edit::Move { items: read_ids(&items)?, by: point(by), keep_connected }
        }
        AskedEdit::Delete { items } => Edit::Delete { items: read_ids(&items)? },
        AskedEdit::Add { items } => {
            Edit::Add { items: items.into_iter().map(read_item).collect::<Result<_, _>>()? }
        }
        AskedEdit::SetField { item, name, value } => {
            Edit::SetField { item: read_id(&item)?, name, value }
        }
        AskedEdit::SetText { item, text } => Edit::SetText { item: read_id(&item)?, text },
    })
}

fn read_item(item: AskedItem) -> Result<NewItem, String> {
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
    }
}
