//! Making new symbols and labels.

use {
    crate::{Rejection, document::check_text, geometry::is_in_range},
    cva_kicad_common::{
        Angle, HorizontalAlign, Justify, Point, Property, SchCoord, Uuid, VerticalAlign, unescape,
    },
    cva_kicad_net_name::escape_net_name,
    cva_kicad_schematic::{
        INTERSHEET_REFS_FIELD, InstancePath, Item, Label, LabelKind, Mirror, PlacedSymbol,
        ProjectInstances, SYMBOL_FIELDS, Schematic, SymbolInstance,
    },
    cva_kicad_symbol::Symbol,
    std::{
        collections::{HashMap, HashSet},
        sync::Arc,
    },
};

/// What symbols that are added need to know.
#[derive(Default)]
pub(crate) struct Placing {
    /// The name of the project, and all uses of the sheet that the symbols are on.
    pub project: String,
    pub uses: Vec<InstancePath>,

    /// Under which name the definition of each new symbol is in the schematic.
    pub names: HashMap<Uuid, String>,

    /// How many definitions were known before these.
    pub known: usize,
}

/// Where a symbol goes, and how.
pub(crate) struct Place {
    pub id: Uuid,
    pub unit: u32,
    pub position: Point,
    pub rotation: i32,
    pub mirror: Mirror,
}

/// The symbol definitions that commands have added to a schematic. They stay here when no symbol
/// has them, as undo can bring one back, but are only in the schematic if one does.
#[derive(Clone, Debug, Default)]
pub(crate) struct Added {
    definitions: Vec<Arc<Symbol>>,

    /// How many there were after those that nobody needs were last [forgotten](Self::forget).
    kept: usize,
}

/// How many definitions can be there before it is worth looking for those that nobody needs.
const MIN_FORGOTTEN: usize = 32;

impl Added {
    /// Finds the name for a definition, and adds it unless there is the same already. As in KiCad,
    /// it gets another name if there is something else with its own.
    ///
    /// The definitions have to be [in the schematic](Self::put_in).
    pub fn name_for(&mut self, schematic: &mut Schematic, definition: &Arc<Symbol>) -> String {
        let base = &definition.name;
        let short = definition.item_name();
        let names = std::iter::once(base.clone()).chain((1..).map(|n| format!("{short}_{n}")));
        for name in names {
            let is_invalid = |name: &str| {
                let mut invalid = schematic.invalid_lib_symbols.iter();
                invalid.any(|symbol| symbol.name.as_deref() == Some(name))
            };
            let named = Symbol { name, ..Symbol::clone(definition) };
            match schematic.lib_symbols.iter().find(|symbol| symbol.name == named.name) {
                Some(found) if *found == named => return named.name,
                Some(_) => {}
                None if is_invalid(&named.name) => {}
                None => {
                    let name = named.name.clone();
                    self.definitions.push(Arc::new(named.clone()));
                    put(schematic, named);
                    return name;
                }
            }
        }
        unreachable!("there are more names than symbols")
    }

    /// How many there are, to [go back](Self::go_back) to.
    pub fn count(&self) -> usize {
        self.definitions.len()
    }

    /// Forgets all but the first of them.
    pub fn go_back(&mut self, schematic: &mut Schematic, count: usize) {
        for definition in self.definitions.drain(count..) {
            schematic.lib_symbols.retain(|symbol| symbol.name != definition.name);
        }
    }

    /// Puts all of them into the schematic.
    pub fn put_in(&self, schematic: &mut Schematic) {
        for definition in &self.definitions {
            if !schematic.lib_symbols.iter().any(|symbol| symbol.name == definition.name) {
                put(schematic, Symbol::clone(definition));
            }
        }
    }

    /// Takes those out again that no symbol has.
    pub fn take_out(&self, schematic: &mut Schematic) {
        if self.definitions.is_empty() {
            return;
        }
        let in_use = names_of(&schematic.items);
        let unused = self.definitions.iter().map(|definition| definition.name.as_str());
        let unused: HashSet<&str> = unused.filter(|name| !in_use.contains(name)).collect();
        schematic.lib_symbols.retain(|symbol| !unused.contains(symbol.name.as_str()));
    }

    /// Forgets those that no symbol has, and that none of `others` has, which are the items that
    /// could come back. This is only worth it now and then.
    pub fn forget<'a>(
        &mut self,
        schematic: &mut Schematic,
        others: impl IntoIterator<Item = &'a Item>,
    ) {
        if self.definitions.len() < (2 * self.kept).max(MIN_FORGOTTEN) {
            return;
        }
        self.take_out(schematic);
        let mut needed = names_of(&schematic.items);
        needed.extend(names_of(others));
        self.definitions.retain(|definition| needed.contains(definition.name.as_str()));
        self.kept = self.definitions.len();
    }
}

/// The names of the definitions of all symbols among some items.
fn names_of<'a>(items: impl IntoIterator<Item = &'a Item>) -> HashSet<&'a str> {
    let symbols = items.into_iter().filter_map(|item| match item {
        Item::Symbol(symbol) => Some(definition_name(symbol)),
        _ => None,
    });
    symbols.collect()
}

/// The name under which the definition of a symbol is in its schematic.
pub(crate) fn definition_name(symbol: &PlacedSymbol) -> &str {
    let name = symbol.lib_name.as_deref().filter(|name| !name.is_empty());
    name.unwrap_or(&symbol.lib_id)
}

/// KiCad sorts them by name.
fn put(schematic: &mut Schematic, definition: Symbol) {
    let symbols = &mut schematic.lib_symbols;
    let place = symbols.iter().position(|symbol| symbol.name > definition.name);
    symbols.insert(place.unwrap_or(symbols.len()), definition);
}

/// Whether a definition can be used, and a symbol be made of it like this.
pub(crate) fn check_symbol(definition: &Symbol, place: &Place) -> Result<(), Rejection> {
    let reason = if definition.extends.is_some() {
        "the symbol is derived from another"
    } else if definition.item_name().trim().is_empty() {
        "the symbol has no name"
    } else if !(1..=definition.unit_count().max(1)).contains(&place.unit) {
        "the symbol has no such unit"
    } else if !matches!(place.rotation, 0 | 90 | 180 | 270) {
        "symbols can only be turned by 0, 90, 180, or 270 degrees"
    } else {
        return check_text(&definition.name);
    };
    Err(Rejection::NotAllowed(reason))
}

/// Makes a symbol as KiCad does when somebody places it, with the fields where the library has
/// them.
pub(crate) fn new_symbol(
    definition: &Symbol,
    place: &Place,
    placing: &Placing,
) -> Result<Item, Rejection> {
    let mut symbol = PlacedSymbol::new(definition.name.clone());
    symbol.uuid = place.id;
    (symbol.position, symbol.rotation) = (place.position, place.rotation);
    symbol.mirror = place.mirror;
    symbol.unit = i32::try_from(place.unit).map_err(|_| Rejection::TooLarge)?;
    symbol.exclude_from_sim = definition.exclude_from_sim;
    symbol.in_bom = definition.in_bom;
    symbol.on_board = definition.on_board;
    symbol.in_pos_files = definition.in_pos_files;
    let name = placing.names.get(&place.id);
    symbol.lib_name = name.filter(|name| **name != definition.name).cloned();

    let placement = symbol.placement();
    for field in &definition.properties {
        let [x, y] = placement.place(field.position).map(i32::try_from);
        let position = x.ok().zip(y.ok()).map(|(x, y)| Point::new(SchCoord(x), SchCoord(y)));
        let position = position.filter(|&at| is_in_range(at)).ok_or(Rejection::TooFar)?;
        let mut field = Property { position, ..field.clone() };
        if field.name == SYMBOL_FIELDS[0] {
            field.value = unnumbered(&field.value);
        } else if field.name == SYMBOL_FIELDS[1] {
            field.value = unescape(&field.value);
        }
        match symbol.properties.iter_mut().find(|own| own.name == field.name) {
            Some(own) => *own = field,
            None => symbol.properties.push(field),
        }
    }

    let reference = symbol.properties[0].value.clone();
    let of_use = |path: &InstancePath| SymbolInstance {
        path: path.clone(),
        reference: reference.clone(),
        unit: symbol.unit,
        ..SymbolInstance::default()
    };
    let paths = placing.uses.iter().map(of_use).collect();
    symbol.instances = vec![ProjectInstances { name: placing.project.clone(), paths }];
    Ok(Item::Symbol(symbol))
}

/// The reference of a symbol that has none yet: the letters, and a question mark.
fn unnumbered(reference: &str) -> String {
    let letters = reference.trim_end_matches(|c: char| c.is_ascii_digit() || c == '?');
    format!("{}?", if letters.is_empty() { "U" } else { letters })
}

/// Makes a label as KiCad does.
pub(crate) fn new_label(
    id: Uuid,
    kind: LabelKind,
    text: &str,
    position: Point,
    rotation: i32,
) -> Result<Item, Rejection> {
    if kind == LabelKind::Directive {
        return Err(Rejection::NotAllowed("directive labels cannot be added here yet"));
    }
    if !matches!(rotation, 0 | 90 | 180 | 270) {
        return Err(Rejection::NotAllowed("labels can only point in four directions"));
    }
    check_name(text)?;
    let mut label = Label::new(kind, escape_net_name(text));
    (label.uuid, label.position) = (id, position);
    label.angle = Angle(f64::from(rotation));
    label.effects.justify = Justify {
        horizontal: if rotation < 180 { HorizontalAlign::Left } else { HorizontalAlign::Right },
        // The others are centered on what they are attached to.
        vertical: match kind {
            LabelKind::Local => VerticalAlign::Bottom,
            _ => VerticalAlign::Center,
        },
        ..Justify::default()
    };
    label.fields_autoplaced = true;
    if kind == LabelKind::Global {
        // KiCad shows the pages here that have the same label, if the project asks for that.
        let mut field = Property::new(INTERSHEET_REFS_FIELD, "${INTERSHEET_REFS}");
        (field.position, field.hidden) = (position, true);
        field.effects.justify.horizontal = label.effects.justify.horizontal;
        label.properties.push(field);
    }
    Ok(Item::Label(label))
}

/// Whether a label can have a name.
pub(crate) fn check_name(name: &str) -> Result<(), Rejection> {
    check_text(name)?;
    if name.trim().is_empty() {
        return Err(Rejection::NotAllowed("a label needs a name"));
    }
    if name.contains(['\r', '\n']) {
        return Err(Rejection::NotAllowed("a label has only one line"));
    }
    Ok(())
}
