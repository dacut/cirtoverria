//! What there is to know about one item, for a viewer that lets its user change it.

use {
    crate::{commands::read_id, error::ApiError},
    axum::http::StatusCode,
    cva_kicad_common::{Property, Uuid},
    cva_kicad_project::{Project, find_symbol_instance, strip_virtual_root},
    cva_kicad_schematic::{Item, LineKind, Schematic},
    cva_live::{DrawingKind, LiveProject},
    cva_protocol::{FieldInfo, ItemInfo},
};

/// Finds an item on one of the sheets of `project`, which `live` shows.
pub(crate) fn item_info(
    project: &Project,
    live: &LiveProject,
    drawing: &str,
    item: &str,
) -> Result<ItemInfo, ApiError> {
    let none =
        |what: &str| ApiError::new(StatusCode::NOT_FOUND, format!("there is no such {what}"));
    let id = read_id(item).map_err(|error| ApiError::new(StatusCode::BAD_REQUEST, error))?;
    let drawing = live.drawing(drawing).ok_or_else(|| none("drawing"))?;
    let DrawingKind::Sheet { path, .. } = &drawing.info().kind else {
        return Err(none("item"));
    };
    let plain = strip_virtual_root(path);
    let sheet = project.hierarchy.iter().find(|sheet| sheet.path.0 == plain);
    let schematic = sheet.and_then(|sheet| project.schematics.get(&sheet.file));
    let found = schematic.and_then(|schematic| find(schematic, id));
    let mut info = match found.ok_or_else(|| none("item"))? {
        Found::Item(item) => of_item(item),
        Found::Cell(text) => ItemInfo { text: Some(text.to_owned()), ..named("tableCell") },
    };
    if let Some(Found::Item(Item::Symbol(symbol))) = found
        && let Some((project, index)) = find_symbol_instance(symbol, path)
        && let Some(reference) = info.fields.iter_mut().find(|field| field.name == "Reference")
    {
        // Each use of the sheet has its own.
        reference.value.clone_from(&symbol.instances[project].paths[index].reference);
    }
    info.position = crate::api::position(live.position());
    Ok(info)
}

#[derive(Clone, Copy)]
enum Found<'a> {
    Item(&'a Item),
    Cell(&'a str),
}

fn find(schematic: &Schematic, id: Uuid) -> Option<Found<'_>> {
    let item = schematic.items.iter().find(|item| item.uuid() == Some(&id));
    item.map(Found::Item).or_else(|| {
        let tables = schematic.items.iter().filter_map(|item| match item {
            Item::Table(table) => Some(table),
            _ => None,
        });
        let mut cells = tables.flat_map(|table| &table.cells);
        let cell = cells.find(|cell| cell.content.uuid == id)?;
        Some(Found::Cell(&cell.content.text))
    })
}

fn named(kind: &str) -> ItemInfo {
    ItemInfo { kind: kind.to_owned(), ..ItemInfo::default() }
}

fn of_item(item: &Item) -> ItemInfo {
    let fields = |properties: &[Property]| {
        let field = |property: &Property| FieldInfo {
            name: property.name.clone(),
            value: property.value.clone(),
        };
        properties.iter().map(field).collect()
    };
    let with_text = |kind, text: &String| ItemInfo { text: Some(text.clone()), ..named(kind) };
    match item {
        Item::Symbol(symbol) => ItemInfo { fields: fields(&symbol.properties), ..named("symbol") },
        Item::Sheet(sheet) => ItemInfo { fields: fields(&sheet.properties), ..named("sheet") },
        Item::Label(label) => {
            // As people write it, and as it is drawn. Changing it turns it back.
            let text = label.text.replace("{slash}", "/");
            ItemInfo { fields: fields(&label.properties), ..with_text("label", &text) }
        }
        Item::Text(text) => with_text("text", &text.text),
        Item::TextBox(text) => with_text("textBox", &text.text),
        Item::Line(line) => named(match line.kind {
            LineKind::Wire => "wire",
            LineKind::Bus => "bus",
            _ => "line",
        }),
        Item::BusEntry(_) => named("busEntry"),
        Item::Junction(_) => named("junction"),
        Item::NoConnect(_) => named("noConnect"),
        Item::Shape(_) => named("shape"),
        Item::RuleArea(_) => named("ruleArea"),
        Item::Table(_) => named("table"),
        Item::Image(_) => named("image"),
        Item::Group(_) => named("group"),
        Item::Invalid(_) => named("unknown"),
    }
}
