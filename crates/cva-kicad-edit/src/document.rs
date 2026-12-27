//! A project that several people edit.

use {
    crate::{
        Command, Edit, NewItem, Rejection, Request,
        cut::cut_under,
        editor::{Change, Editor, Known, Part},
        geometry::{for_each_position, is_in_range},
        place::{Place, Placing, check_name, check_symbol, new_label, new_symbol},
        stretch::move_connected,
        tidy::tidy,
        turn::center,
    },
    cva_kicad_annotate::{AnnotateError, AnnotateOptions, Scope, annotate},
    cva_kicad_common::{Budget, Point, Property, Uuid, unescape},
    cva_kicad_design::{Design, DesignOptions},
    cva_kicad_net_name::escape_net_name,
    cva_kicad_project::{Project, strip_virtual_root},
    cva_kicad_schematic::{
        INTERSHEET_REFS_FIELD, InstancePath, Item, Junction, LabelKind, Line, NoConnect,
        SHEET_FILE_FIELD, SHEET_NAME_FIELD, SHEET_REF_SUFFIX_FIELD, SYMBOL_FIELDS, Schematic,
    },
    std::collections::{BTreeMap, HashMap, HashSet, VecDeque},
};

/// How many edits each author can undo, or do again.
const MAX_UNDO: usize = 200;

/// About how much memory the edits can take that each author can undo, or do again. One can take a
/// lot, such as when somebody moves all of a large sheet, or deletes it.
const MAX_UNDO_BYTES: usize = 1 << 26;

/// The same for all authors together. Anybody can call themselves by many IDs.
const MAX_ALL_UNDO_BYTES: usize = 1 << 28;

/// For how many commands it is known what came of them.
const MAX_REMEMBERED: usize = 4_096;

/// What a command did.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Applied {
    /// The document's revision since the command. It is the one from before if nothing changed.
    pub revision: u64,

    /// The files of the schematics that changed.
    pub files: Vec<String>,
}

/// A project that several people edit. It carries out their commands one after another.
///
/// The same commands on the same project always lead to the same result, so a list of them is
/// enough to restore it.
#[derive(Clone, Debug)]
pub struct Document {
    project: Project,
    revision: u64,
    histories: HashMap<Uuid, History>,

    /// What came of the last commands, by their IDs, the oldest first in `remembered`.
    outcomes: HashMap<Uuid, Result<Applied, Rejection>>,
    remembered: VecDeque<Uuid>,

    /// Stands for what is in each file that was edited. If it is the same, so are the items.
    states: HashMap<String, u64>,
    last_state: u64,

    /// What is known of each file besides what is in it. This includes all IDs that something has
    /// or had. New items cannot have them, since undo can bring back what is gone, and what others
    /// added must not be in its way.
    known: HashMap<String, Known>,

    max_hierarchy_bytes: u64,
}

/// What an author can undo and redo, the last one at the end.
#[derive(Clone, Debug, Default)]
struct History {
    undo: Entries,
    redo: Entries,
}

#[derive(Clone, Debug, Default)]
struct Entries(VecDeque<Entry>);

impl Entries {
    /// Adds the last one, and drops the oldest if there are too many, or if they take too much
    /// memory. The last one always stays.
    fn push(&mut self, entry: Entry) {
        self.0.push_back(entry);
        let mut bytes: usize = self.0.iter().map(|entry| entry.bytes).sum();
        while self.0.len() > MAX_UNDO || (bytes > MAX_UNDO_BYTES && self.0.len() > 1) {
            bytes -= self.0.pop_front().map_or(0, |entry| entry.bytes);
        }
    }
}

/// Drops the oldest of all entries if they take more than `max_bytes` together. The last one always
/// stays. Authors with nothing left are forgotten.
fn drop_oldest(histories: &mut HashMap<Uuid, History>, max_bytes: usize) {
    let entries = || histories.values().flat_map(|history| [&history.undo, &history.redo]);
    let mut all: Vec<(u64, usize)> =
        entries().flat_map(|entries| &entries.0).map(|e| (e.revision, e.bytes)).collect();
    let mut bytes: usize = all.iter().map(|(_, bytes)| bytes).sum();
    if bytes > max_bytes {
        all.sort_unstable();
        // Each is from another revision.
        let mut first_kept = 0;
        for &(revision, size) in &all[..all.len() - 1] {
            if bytes <= max_bytes {
                break;
            }
            bytes -= size;
            first_kept = revision + 1;
        }
        for history in histories.values_mut() {
            for entries in [&mut history.undo, &mut history.redo] {
                entries.0.retain(|entry| entry.revision >= first_kept);
            }
        }
    }
    histories.retain(|_, history| !history.undo.0.is_empty() || !history.redo.0.is_empty());
}

/// What one command changed.
#[derive(Clone, Debug)]
struct Entry {
    files: Vec<ChangedFile>,

    /// The document's revision since the command.
    revision: u64,

    /// About how much memory the changes take.
    bytes: usize,
}

/// What a command changed in one file.
#[derive(Clone, Debug)]
struct ChangedFile {
    file: String,
    changes: Vec<Change>,

    /// The [state](Document::states) of the file before and after.
    before: u64,
    after: u64,
}

impl Entry {
    fn new(files: Vec<ChangedFile>, revision: u64) -> Self {
        let changes = files.iter().flat_map(|file| &file.changes);
        Self { bytes: changes.map(Change::memory).sum(), files, revision }
    }
}

impl Document {
    /// A document that nobody has edited yet, with revision 0.
    pub fn new(mut project: Project) -> Self {
        project.schematics.values_mut().for_each(put_in_one_group);
        let schematics = project.schematics.iter();
        let known = schematics.map(|(file, found)| (file.clone(), Known::new(found)));
        let known = known.collect();
        Self {
            project,
            revision: 0,
            histories: HashMap::new(),
            outcomes: HashMap::new(),
            remembered: VecDeque::new(),
            states: HashMap::new(),
            last_state: 0,
            known,
            max_hierarchy_bytes: u64::MAX,
        }
    }

    /// Limits about how much memory the project's [hierarchy](Project::hierarchy) can take. An edit
    /// after which it would take more is [rejected](Rejection::TooLarge). Without this, there is no
    /// limit, and a new name for a sheet in a file with many uses can take a lot.
    ///
    /// All others that work on the same commands need the same limit, or else they can end up with
    /// something different. It should be enough for the project as it is.
    pub fn with_max_hierarchy_bytes(mut self, bytes: u64) -> Self {
        self.max_hierarchy_bytes = bytes;
        self
    }

    /// The project as it is now.
    pub fn project(&self) -> &Project {
        &self.project
    }

    /// How many commands have changed the project.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// A number that stands for what is in a file. It is 0 at first, and another after each edit.
    /// When undo or redo leads back to what was there, so does this, so it tells whether a file is
    /// as it was when it was saved.
    pub fn file_state(&self, file: &str) -> u64 {
        self.states.get(file).copied().unwrap_or(0)
    }

    /// Carries out a command. If it is rejected, nothing has changed.
    ///
    /// A command that was sent before is not carried out again; this returns what came of it then.
    /// That is known for the last 4,096 commands.
    pub fn apply(&mut self, request: &Request) -> Result<Applied, Rejection> {
        if let Some(outcome) = self.outcomes.get(&request.id) {
            return outcome.clone();
        }
        let outcome = match &request.command {
            Command::Edit { sheet, edit } => self.edit(request, sheet, edit),
            Command::Annotate { sheet, reset } => self.annotate(request, sheet.as_ref(), *reset),
            Command::Undo => self.go_back(request, false),
            Command::Redo => self.go_back(request, true),
            Command::Forget => {
                self.histories.remove(&request.author);
                Ok(Vec::new())
            }
        };
        let outcome = outcome.map(|files| Applied { revision: self.revision, files });

        if self.remembered.len() == MAX_REMEMBERED
            && let Some(oldest) = self.remembered.pop_front()
        {
            self.outcomes.remove(&oldest);
        }
        self.remembered.push_back(request.id);
        self.outcomes.insert(request.id, outcome.clone());
        outcome
    }

    /// Edits a sheet. Returns the files that changed.
    fn edit(
        &mut self,
        request: &Request,
        sheet: &InstancePath,
        edit: &Edit,
    ) -> Result<Vec<String>, Rejection> {
        let path = strip_virtual_root(sheet);
        let found = self.project.hierarchy.iter().find(|found| found.path.0 == path);
        let file = found.ok_or(Rejection::NoSuchSheet)?.file.clone();
        let placing = self.prepare(&file, edit)?;
        let changes = self.change(&file, request.id, |editor| {
            carry_out(editor, sheet, edit, &placing)?;
            tidy(editor)
        });
        let is_unchanged = changes.as_ref().map_or(true, Vec::is_empty);
        if is_unchanged
            && !placing.names.is_empty()
            && let Some(known) = self.known.get_mut(&file)
            && let Some(schematic) = self.project.schematics.get_mut(&file)
        {
            known.definitions.go_back(schematic, placing.known);
        }
        let changes = changes?;
        if is_unchanged {
            return Ok(Vec::new());
        }
        Ok(self.remember(request.author, vec![(file, changes)]))
    }

    /// Gets the definitions of new symbols into the schematic.
    fn prepare(&mut self, file: &str, edit: &Edit) -> Result<Placing, Rejection> {
        let mut placing = Placing::default();
        let Edit::Add { items } = edit else { return Ok(placing) };
        let symbols = items.iter().filter_map(|item| match item {
            NewItem::Symbol { id, definition, .. } => {
                Some((*id, definition, check_symbol(definition, &place_of(item)?)))
            }
            _ => None,
        });
        let symbols: Vec<_> = symbols.collect();
        if symbols.is_empty() {
            return Ok(placing);
        }
        symbols.iter().try_for_each(|(_, _, check)| check.clone())?;
        placing.project.clone_from(&self.project.name);
        let uses = self.project.hierarchy.iter().filter(|sheet| sheet.file == file);
        placing.uses = uses.map(|sheet| sheet.path.clone()).collect();
        let schematic = self.project.schematics.get_mut(file).ok_or(Rejection::NoSuchSheet)?;
        let known = self.known.get_mut(file).ok_or(Rejection::NoSuchSheet)?;
        let histories = self.histories.values();
        let entries = histories.flat_map(|history| history.undo.0.iter().chain(&history.redo.0));
        let files = entries.flat_map(|entry| &entry.files).filter(|changed| changed.file == file);
        let could_come_back = files.flat_map(|file| &file.changes).filter_map(Change::own_item);
        known.definitions.forget(schematic, could_come_back);
        known.definitions.put_in(schematic);
        placing.known = known.definitions.count();
        for (id, definition, _) in symbols {
            placing.names.insert(id, known.definitions.name_for(schematic, definition));
        }
        Ok(placing)
    }

    /// Takes note of what an author has changed, so that they can undo it. Returns the files.
    fn remember(&mut self, author: Uuid, changed: Vec<(String, Vec<Change>)>) -> Vec<String> {
        let names = changed.iter().map(|(file, _)| file.clone()).collect();
        let mut files = Vec::new();
        for (file, changes) in changed {
            self.last_state += 1;
            let after = self.last_state;
            let before = self.states.insert(file.clone(), after).unwrap_or(0);
            files.push(ChangedFile { file, changes, before, after });
        }
        let history = self.histories.entry(author).or_default();
        history.redo.0.clear();
        history.undo.push(Entry::new(files, self.revision));
        drop_oldest(&mut self.histories, MAX_ALL_UNDO_BYTES);
        names
    }

    /// Gives symbols references. Returns the files that changed.
    fn annotate(
        &mut self,
        request: &Request,
        sheet: Option<&InstancePath>,
        reset: bool,
    ) -> Result<Vec<String>, Rejection> {
        let design = Design::new(&self.project, &DesignOptions::default());
        let mut options = AnnotateOptions::from_project_file(&self.project.file).reset(reset);
        if let Some(sheet) = sheet {
            let path = strip_virtual_root(sheet);
            let found = self.project.hierarchy.iter().position(|found| found.path.0 == path);
            let sheet = found.ok_or(Rejection::NoSuchSheet)?;
            options = options.scope(Scope::Sheet { sheet, recursive: false });
        }
        let annotation = annotate(&design, &options).map_err(|error| match error {
            AnnotateError::ReusedSheetSuffixes => Rejection::NotAllowed(
                "this project gives reused sheets suffixes, which cannot be annotated here yet",
            ),
            _ => Rejection::NotAllowed("the symbols of this project cannot be annotated"),
        })?;
        let mut by_file: BTreeMap<String, Vec<_>> = BTreeMap::new();
        let sheets = self.project.hierarchy.iter().map(|sheet| (&sheet.path, &sheet.file));
        let files: HashMap<_, _> = sheets.collect();
        for change in annotation.changes {
            let file = *files.get(&change.sheet_path).ok_or(Rejection::NoSuchSheet)?;
            by_file.entry(file.clone()).or_default().push(change);
        }
        let changed = self.change_all(by_file, |document, file, changes| {
            document.change(file, request.id, |editor| {
                changes.into_iter().try_for_each(|change| {
                    editor.set_reference(change.uuid, &change.sheet_path, change.reference)
                })
            })
        })?;
        if changed.is_empty() {
            return Ok(Vec::new());
        }
        Ok(self.remember(request.author, changed))
    }

    /// Changes several files, or none of them if that fails for one. This is one revision.
    fn change_all<T>(
        &mut self,
        files: impl IntoIterator<Item = (String, T)>,
        mut change: impl FnMut(&mut Self, &str, T) -> Result<Vec<Change>, Rejection>,
    ) -> Result<Vec<(String, Vec<Change>)>, Rejection> {
        let revision = self.revision;
        let mut done: Vec<(String, Vec<Change>)> = Vec::new();
        for (file, what) in files {
            // What this makes up is for one file, so several can have the same IDs.
            self.revision = revision;
            match change(self, &file, what) {
                Ok(changes) if changes.is_empty() => {}
                Ok(changes) => done.push((file, changes)),
                Err(error) => {
                    for (file, changes) in done.iter().rev() {
                        let back = self.change(file, Uuid::NIL, |e| e.reverse_all(changes));
                        debug_assert!(back.is_ok(), "{file}: {back:?}");
                    }
                    self.revision = revision;
                    return Err(error);
                }
            }
        }
        self.revision = revision + u64::from(!done.is_empty());
        Ok(done)
    }

    /// Reverses the last of an author's edits, or the last one that they reversed. Returns the
    /// files that changed.
    fn go_back(&mut self, request: &Request, is_redo: bool) -> Result<Vec<String>, Rejection> {
        let history = self.histories.get_mut(&request.author).ok_or(Rejection::NothingLeft)?;
        let entries = if is_redo { &mut history.redo } else { &mut history.undo };
        // If this one does not work, the next time is for the one before it.
        let Entry { files, .. } = entries.0.pop_back().ok_or(Rejection::NothingLeft)?;
        for ChangedFile { file, changes, .. } in &files {
            // Nobody sees a file that is not in use, so nothing in it is changed.
            self.project.ordinal_path(file).ok_or(Rejection::NoSuchSheet)?;
            let mut sheets = changes.iter().filter_map(Change::sheet);
            if !sheets.all(|sheet| self.project.is_path_in_hierarchy(sheet)) {
                return Err(Rejection::NoSuchSheet);
            }
        }

        let mut states = HashMap::new();
        let files = files.into_iter().map(|changed| (changed.file.clone(), changed));
        let reversed = self.change_all(files, |document, file, changed| {
            // If nothing else has changed since, this leads back to exactly what was there.
            let current = document.file_state(file);
            let is_exact = current == changed.after;
            states.insert(file.to_owned(), (current, is_exact.then_some(changed.before)));
            document.change(file, request.id, |editor| {
                editor.reverse_all(&changed.changes)?;
                if is_exact { Ok(()) } else { tidy(editor) }
            })
        })?;
        if reversed.is_empty() {
            return Ok(Vec::new());
        }

        let names = reversed.iter().map(|(file, _)| file.clone()).collect();
        let mut files = Vec::new();
        for (file, changes) in reversed {
            let (before, exact) = states[&file];
            let after = exact.unwrap_or_else(|| {
                self.last_state += 1;
                self.last_state
            });
            self.states.insert(file.clone(), after);
            files.push(ChangedFile { file, changes, before, after });
        }
        let history = self.histories.entry(request.author).or_default();
        let entries = if is_redo { &mut history.undo } else { &mut history.redo };
        // This can take more than what it reverses, such as if others have changed it since.
        entries.push(Entry::new(files, self.revision));
        drop_oldest(&mut self.histories, MAX_ALL_UNDO_BYTES);
        Ok(names)
    }

    /// Changes a file, or leaves it as it is if `change` fails.
    fn change(
        &mut self,
        file: &str,
        command: Uuid,
        change: impl FnOnce(&mut Editor<'_>) -> Result<(), Rejection>,
    ) -> Result<Vec<Change>, Rejection> {
        let sheets = self.project.hierarchy.iter().filter(|sheet| sheet.file == file);
        let paths = sheets.map(|sheet| sheet.path.0.clone()).collect();
        let first_use = self.project.ordinal_path(file).map(|sheet| sheet.path.clone());
        let schematic = self.project.schematics.get_mut(file).ok_or(Rejection::NoSuchSheet)?;
        let known = self.known.get_mut(file).ok_or(Rejection::NoSuchSheet)?;
        known.definitions.put_in(schematic);
        let mut editor = Editor::new(schematic, paths, known, command, self.revision);
        editor.first_use = first_use.map(|path| strip_virtual_root(&path).to_vec());
        let is_too_large = editor.is_too_large();
        let done = if is_too_large { Err(Rejection::TooLarge) } else { change(&mut editor) };
        if let Err(error) = done {
            editor.roll_back();
            known.definitions.take_out(schematic);
            return Err(error);
        }
        let before = editor.affects_hierarchy().then(|| editor.before());
        let changes = editor.finish();
        known.definitions.take_out(schematic);
        if let Some(before) = before {
            let memory = Budget::new(self.max_hierarchy_bytes);
            if self.project.rebuild_hierarchy_within(&memory).is_err() {
                if let Some(schematic) = self.project.schematics.get_mut(file) {
                    schematic.items = known.go_back(before);
                    known.definitions.put_in(schematic);
                    known.definitions.take_out(schematic);
                }
                return Err(Rejection::TooLarge);
            }
        }
        self.revision += u64::from(!changes.is_empty());
        Ok(changes)
    }
}

/// Leaves each item in only one group, and once. KiCad does the same when it reads a file: the last
/// group with an item has it.
fn put_in_one_group(schematic: &mut Schematic) {
    let mut seen = HashSet::new();
    for item in schematic.items.iter_mut().rev() {
        if let Item::Group(group) = item {
            group.members.retain(|&member| seen.insert(member));
        }
    }
}

fn carry_out(
    editor: &mut Editor<'_>,
    sheet: &InstancePath,
    edit: &Edit,
    placing: &Placing,
) -> Result<(), Rejection> {
    match edit {
        Edit::Move { items, by, keep_connected } => {
            let items = editor.with_members(items)?;
            if *by == Point::ORIGIN {
                return Ok(());
            }
            if *keep_connected {
                move_connected(editor, &items, *by)?;
            } else {
                items.iter().try_for_each(|&id| editor.shift(id, Part::Whole, *by))?;
            }
            cut_under(editor, &items)
        }
        Edit::Turn { items, turn } => {
            let items = editor.with_members(items)?;
            let about = center(items.iter().filter_map(|&id| editor.item(id).ok()));
            let Some(about) = about else { return Ok(()) };
            items.iter().try_for_each(|&id| editor.turn(id, *turn, about))?;
            cut_under(editor, &items)
        }
        Edit::Delete { items } => {
            let items = editor.with_members(items)?;
            items.into_iter().try_for_each(|id| editor.remove(id))
        }
        Edit::Add { items } => {
            items.iter().try_for_each(|item| add(editor, item, placing))?;
            if editor.is_too_large() {
                return Err(Rejection::TooLarge);
            }
            let mut symbols: Vec<Uuid> = placing.names.keys().copied().collect();
            symbols.sort_unstable();
            cut_under(editor, &symbols)
        }
        Edit::SetField { item, name, value } => set_field(editor, sheet, *item, name, value),
        Edit::SetText { item, text } => {
            check_text(text)?;
            // Cells of tables are not found here.
            let is_label = matches!(editor.item(*item), Ok(Item::Label(_)));
            if is_label {
                check_name(text)?;
            }
            // KiCad writes them like this as well.
            let text = if is_label {
                escape_net_name(text)
            } else {
                text.replace("\r\n", "\n").replace('\r', "\n")
            };
            editor.set_text(*item, text)
        }
    }
}

fn add(editor: &mut Editor<'_>, item: &NewItem, placing: &Placing) -> Result<(), Rejection> {
    let mut item = new_item(item, placing)?;
    let id = item.uuid().copied().unwrap_or(Uuid::NIL);
    if id.is_derived() || !editor.is_free(id) {
        return Err(Rejection::IdTaken(id));
    }
    let mut is_too_far = false;
    for_each_position(&mut item, &mut |point| is_too_far |= !is_in_range(*point));
    if is_too_far || !editor.definitions.can_be_moved(&item, Point::ORIGIN) {
        return Err(Rejection::TooFar);
    }
    // Nobody could see a line without a length, or select it.
    let is_empty = matches!(&item, Item::Line(line) if line.start == line.end);
    if is_empty { Ok(()) } else { editor.add(item) }
}

/// Where a new symbol goes, if it is one.
fn place_of(item: &NewItem) -> Option<Place> {
    match *item {
        NewItem::Symbol { id, unit, position, rotation, mirror, .. } => {
            Some(Place { id, unit, position, rotation, mirror })
        }
        _ => None,
    }
}

fn new_item(item: &NewItem, placing: &Placing) -> Result<Item, Rejection> {
    Ok(match item {
        &NewItem::Line { id: uuid, kind, start, end } => {
            Item::Line(Line { kind, start, end, uuid, ..Line::default() })
        }
        &NewItem::Junction { id: uuid, position } => {
            Item::Junction(Junction { position, uuid, ..Junction::default() })
        }
        &NewItem::NoConnect { id: uuid, position } => {
            Item::NoConnect(NoConnect { position, uuid, ..NoConnect::default() })
        }
        NewItem::Label { id, kind, text, position, rotation } => {
            new_label(*id, *kind, text, *position, *rotation)?
        }
        NewItem::Symbol { id, definition, unit, position, rotation, mirror } => {
            let (unit, position) = (*unit, *position);
            let place = Place { id: *id, unit, position, rotation: *rotation, mirror: *mirror };
            new_symbol(definition, &place, placing)?
        }
    })
}

/// Whether KiCad can read a text from a file. It would leave out what comes after this character,
/// so a label could get the name of another.
pub(crate) fn check_text(text: &str) -> Result<(), Rejection> {
    if text.contains('\0') {
        return Err(Rejection::NotAllowed("a text cannot have a character with the code zero"));
    }
    Ok(())
}

/// Whether a text has any of these characters, or escapes that stand for them. What escapes stand
/// for can make up others. Nobody needs many of those, so if there are, this says that it has.
fn has_any(text: &str, characters: &[char]) -> bool {
    let mut text = text.to_owned();
    for _ in 0..8 {
        if text.contains(characters) {
            return true;
        }
        let next = unescape(&text);
        if next == text {
            return false;
        }
        text = next;
    }
    true
}

/// Whether a field can have a value, by the rules of KiCad's `FIELD_VALIDATOR`.
fn check_characters(item: &Item, name: &str, value: &str) -> Result<(), Rejection> {
    check_text(value)?;
    if value.contains(['\r', '\n', '\t']) {
        return Err(Rejection::NotAllowed("a field has only one line, without tabs"));
    }
    match item {
        // Around a reference, they do not matter.
        Item::Symbol(_) if name == SYMBOL_FIELDS[0] && value.trim().contains(' ') => {
            Err(Rejection::NotAllowed("a reference cannot have spaces"))
        }
        Item::Sheet(_) if name == SHEET_NAME_FIELD && value.contains('/') => {
            Err(Rejection::NotAllowed("the name of a sheet cannot have a slash"))
        }
        Item::Sheet(_)
            if name == SHEET_REF_SUFFIX_FIELD
                && has_any(value, &[' ', '?', ',', '\r', '\n', '\t']) =>
        {
            Err(Rejection::NotAllowed("this suffix cannot have spaces, question marks, or commas"))
        }
        _ => Ok(()),
    }
}

fn set_field(
    editor: &mut Editor<'_>,
    sheet: &InstancePath,
    id: Uuid,
    name: &str,
    value: &Option<String>,
) -> Result<(), Rejection> {
    let item = editor.item(id)?;
    let (own_fields, fields): (&[&str], _) = match item {
        Item::Symbol(symbol) => (&SYMBOL_FIELDS, &symbol.properties),
        Item::Sheet(sheet) => (&[SHEET_NAME_FIELD, SHEET_FILE_FIELD], &sheet.properties),
        Item::Label(label) if label.kind == LabelKind::Global => {
            (&[INTERSHEET_REFS_FIELD], &label.properties)
        }
        Item::Label(label) => (&[], &label.properties),
        _ => return Err(Rejection::NotAllowed("this has no fields")),
    };
    if name.trim().is_empty() {
        return Err(Rejection::NotAllowed("a field needs a name"));
    }
    check_text(name)?;
    let is_there = fields.iter().any(|field| field.name == name);
    // Otherwise, a field that is there would be lost once the file is read again.
    let known = if is_there { Some(name) } else { item.field_name(name) };
    let name = known.ok_or(Rejection::NotAllowed("KiCad does not read this as a field"))?;
    if matches!(item, Item::Sheet(_)) && name == SHEET_FILE_FIELD {
        return Err(Rejection::NotAllowed("the file of a sheet cannot be changed here"));
    }
    let Some(value) = value else {
        if own_fields.contains(&name) {
            return Err(Rejection::NotAllowed("this field cannot be removed"));
        }
        return editor.set_field(id, name, None);
    };
    check_characters(item, name, value)?;
    if matches!(item, Item::Symbol(_)) && name == SYMBOL_FIELDS[0] {
        if value.trim().is_empty() {
            return Err(Rejection::NotAllowed("a symbol needs a reference"));
        }
        // Each use of the sheet has its own.
        return editor.set_reference(id, sheet, value.trim().to_owned());
    }
    if matches!(item, Item::Sheet(_)) && name == SHEET_NAME_FIELD && value.trim().is_empty() {
        return Err(Rejection::NotAllowed("a sheet needs a name"));
    }
    let field = match fields.iter().find(|field| field.name == name) {
        Some(field) => Property { value: value.clone(), ..field.clone() },
        None => {
            // Somebody can still show it, and place it where there is room.
            let mut position = None;
            for_each_position(&mut item.clone(), &mut |point| {
                position = position.or(Some(*point));
            });
            let position = position.unwrap_or_default();
            Property { position, hidden: true, ..Property::new(name, value.clone()) }
        }
    };
    editor.set_field(id, name, Some(field))
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        cva_kicad_common::SchCoord,
        cva_kicad_project::{LoadOptions, MemoryFiles},
        cva_kicad_schematic::{LineKind, Mirror},
        cva_kicad_symbol::Symbol,
    };

    /// Each time, a dot appears and wires are split, and then it is undone.
    #[test]
    fn what_commands_make_up_is_not_kept() {
        let mut files = MemoryFiles::new();
        files.insert("demo.kicad_pro", "{}");
        let sheet = r#"(kicad_sch (version 20261123) (generator "eeschema")
            (uuid "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e") (paper "A4") (lib_symbols)
            (wire (pts (xy 0 0) (xy 20 0)) (uuid "00000000-0000-0000-0000-000000000001"))
            (sheet_instances (path "/" (page "1"))))"#;
        files.insert("demo.kicad_sch", sheet);
        let project = Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap();
        let mut document = Document::new(project);
        let sheet = document.project().hierarchy[0].path.clone();
        let id = |number: u128| Uuid(number.to_be_bytes());
        let mut made_up: HashSet<Uuid> = HashSet::new();
        for number in 0..10 {
            let (start, end) = (Point::from_mm(5.0, 0.0), Point::from_mm(5.0, 5.0));
            let wire = NewItem::Line { id: id(100 + number), kind: LineKind::Wire, start, end };
            let edit = Edit::Add { items: vec![wire] };
            // Even if somebody gives a command the ID of another.
            document.outcomes.clear();
            let edit = Command::Edit { sheet: sheet.clone(), edit };
            document.apply(&Request { id: id(50), author: id(1), command: edit }).unwrap();
            let items = document.project().schematics["demo.kicad_sch"].items.iter();
            made_up.extend(items.filter_map(Item::uuid).copied().filter(|id| id.is_derived()));
            let undo = Request { id: id(200 + number), author: id(1), command: Command::Undo };
            document.apply(&undo).unwrap();
        }
        // A dot, and the other part of the wire.
        assert_eq!(made_up.len(), 2 * 10);
        // The file, its wire, and what was added.
        assert_eq!(document.known["demo.kicad_sch"].count_ids(), 2 + 10);
    }

    /// Somebody tries one symbol after another.
    #[test]
    fn definitions_that_nobody_needs_are_forgotten() {
        let mut files = MemoryFiles::new();
        files.insert("demo.kicad_pro", "{}");
        let sheet = r#"(kicad_sch (version 20261123) (generator "eeschema")
            (uuid "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e") (paper "A4") (lib_symbols)
            (sheet_instances (path "/" (page "1"))))"#;
        files.insert("demo.kicad_sch", sheet);
        let project = Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap();
        let mut document = Document::new(project);
        let sheet = document.project().hierarchy[0].path.clone();
        let id = |number: u128| Uuid(number.to_be_bytes());
        let mut last = 0;
        let mut give = |document: &mut Document, command| {
            last += 1;
            document.apply(&Request { id: id(last), author: id(1), command }).unwrap();
        };
        let edit = |edit| Command::Edit { sheet: sheet.clone(), edit };
        for number in 0..1_000 {
            let definition = Symbol::new(format!("Lib:{number}")).into();
            let (id, position) = (id(10_000 + number), Point::ORIGIN);
            let (unit, rotation, mirror) = (1, 0, Mirror::None);
            let symbol = NewItem::Symbol { id, definition, unit, position, rotation, mirror };
            // One that is refused leaves nothing behind.
            let definition = Symbol::new(format!("Lib:refused{number}")).into();
            let position = Point::new(SchCoord(i32::MAX), SchCoord(0));
            let refused = NewItem::Symbol { id, definition, unit, position, rotation, mirror };
            let command = edit(Edit::Add { items: vec![refused] });
            let request_id = Uuid((20_000 + number).to_be_bytes());
            let request = Request { id: request_id, author: Uuid::NIL, command };
            assert_eq!(document.apply(&request), Err(Rejection::TooFar));
            give(&mut document, edit(Edit::Add { items: vec![symbol] }));
            give(&mut document, edit(Edit::Delete { items: vec![id] }));
        }
        assert!(document.known["demo.kicad_sch"].definitions.count() < 300);
        // Those that can come back do.
        for _ in 0..MAX_UNDO {
            give(&mut document, Command::Undo);
        }
        for _ in 0..MAX_UNDO - 1 {
            give(&mut document, Command::Redo);
        }
        let symbols = &document.project().schematics["demo.kicad_sch"].lib_symbols;
        assert_eq!(symbols.iter().map(|symbol| &symbol.name).collect::<Vec<_>>(), ["Lib:999"]);
    }

    /// This is for what can be undone, and also for what was.
    #[test]
    fn the_oldest_are_dropped() {
        let mut entries = Entries::default();
        let entry = |bytes, after| Entry { bytes, ..Entry::new(Vec::new(), after) };
        let numbers =
            |entries: &Entries| -> Vec<u64> { entries.0.iter().map(|e| e.revision).collect() };
        (0..210).for_each(|number| entries.push(entry(0, number)));
        assert_eq!(numbers(&entries), Vec::from_iter(10..210));
        entries.push(entry(MAX_UNDO_BYTES, 210));
        assert_eq!(numbers(&entries), Vec::from_iter(11..=210));
        entries.push(entry(1, 211));
        assert_eq!(numbers(&entries), [211]);
        entries.push(entry(MAX_UNDO_BYTES + 1, 212));
        assert_eq!(numbers(&entries), [212]);

        // The same for all authors, however old the last ones of each are.
        let entries = |numbers: &[u64]| Entries(numbers.iter().map(|&n| entry(10, n)).collect());
        let mut histories = HashMap::from([
            (Uuid([1; 16]), History { undo: entries(&[1, 4]), redo: entries(&[2]) }),
            (Uuid([2; 16]), History { undo: entries(&[3]), redo: entries(&[]) }),
            (Uuid([3; 16]), History { undo: entries(&[5]), redo: entries(&[]) }),
        ]);
        let left = |histories: &HashMap<Uuid, History>| {
            let entries = histories.values().flat_map(|h| [&h.undo, &h.redo]);
            let mut left: Vec<u64> = entries.flat_map(numbers).collect();
            left.sort_unstable();
            (histories.len(), left)
        };
        for (max_bytes, authors, expected) in
            [(50, 3, &[1, 2, 3, 4, 5][..]), (49, 3, &[2, 3, 4, 5]), (20, 2, &[4, 5]), (0, 1, &[5])]
        {
            drop_oldest(&mut histories, max_bytes);
            assert_eq!(left(&histories), (authors, expected.to_vec()));
        }
    }
}
