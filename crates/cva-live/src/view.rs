use {
    cva_kicad_board::Board,
    cva_kicad_common::{Budget, InvalidItem, OverBudget, PcbCoord},
    cva_kicad_connectivity::Connectivity,
    cva_kicad_design::{Design, DesignOptions, Nets},
    cva_kicad_project::{Problem, Project},
    cva_kicad_scene_board::{BoardInfo, board_scene},
    cva_kicad_scene_schematic::{SheetOptions, SheetScenes},
    cva_kicad_schematic::{InstancePath, SHEET_NAME_FIELD},
    cva_kicad_symbol::InvalidSymbol,
    cva_scene::Scene,
    std::{
        borrow::Cow,
        collections::HashSet,
        fmt::{self, Write as _},
        sync::Arc,
    },
};

/// The most problems that are described. A broken file can have one for each of its items.
const MAX_PROBLEMS: usize = 100;

/// How long UUIDs are as text.
const UUID_LENGTH: usize = 36;

/// What there is to see of a project.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    /// The project's name.
    pub(crate) name: String,

    pub(crate) status: Status,

    /// What went wrong while the project was loaded, as text.
    pub(crate) problems: Vec<String>,

    /// Which of the problems is that there is no schematic, if the project file does not say that
    /// there is one. It is none for a project with a board.
    pub(crate) no_schematic: Option<String>,

    /// The uses of sheets, in the order of their pages, and then the board, with their encoded
    /// scenes.
    pub(crate) drawings: Vec<(DrawingInfo, Arc<[u8]>)>,
}

/// What there is to say about a project besides what is in its files.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Status {
    /// Why the project could not be loaded again when it last changed, if so. Everything that is
    /// shown is then from before that.
    pub error: Option<String>,

    /// Other things that went wrong, which are shown after those of the files.
    pub problems: Vec<String>,

    /// The files with changes that are not saved.
    pub unsaved: Vec<String>,

    /// Those of them that somebody else has changed where they are stored, so that saving would
    /// overwrite that.
    pub conflicts: Vec<String>,

    /// The files with changes that are set aside: they were made to other files than those that
    /// are stored now, and are not in what is shown.
    pub set_aside: Vec<String>,
}

/// What is known of a drawing besides its scene.
#[derive(Clone, Debug, PartialEq)]
pub struct DrawingInfo {
    /// What tells the drawing from others of the project. It stays the same if drawings are added,
    /// removed, renamed, or put in another order.
    ///
    /// For a sheet, this is the file of the top-level sheet that it is in, and then the UUIDs of
    /// the sheets from there to this one. For a board, it is the file.
    pub id: String,

    /// The name to show. If a sheet has none, this is the name of its file, as in KiCad. Boards
    /// always have that.
    pub name: String,

    /// The path of the file, relative to the root of the storage.
    pub file: String,

    /// The width and height of the page in millimeters, or `None` if the file could not be read.
    /// The scene is empty then.
    pub size_mm: Option<[f64; 2]>,

    /// What kind of drawing it is.
    pub kind: DrawingKind,
}

/// The kind of a drawing, with what is known of those of that kind.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DrawingKind {
    /// One use of a sheet. If a design uses a file several times, each use is a sheet of its own.
    Sheet {
        /// The page number, which can be any text.
        page: String,

        /// The ID of the sheet that this one is in, or `None` for a top-level sheet.
        parent: Option<String>,

        /// Which use of the sheet it is, for commands that change it.
        path: InstancePath,
    },

    /// A board.
    Board,
}

impl View {
    /// Draws all sheets of a project. Its board can be [added](Self::with_board). This fails if it
    /// takes more memory than [allowed](DesignOptions::max_bytes).
    pub fn new(project: &Project, options: &DesignOptions) -> Result<Self, OverBudget> {
        let design = Design::new(project, options);
        let connectivity = Connectivity::new(&design);
        let budget = design.budget();
        budget.check()?;
        let sheet_options = SheetOptions::from_project_file(&project.file, design.budget());
        let text = design.text(Nets::Known(&connectivity));

        let scenes = SheetScenes::new(&design, &connectivity, &sheet_options);
        let ids = sheet_ids(&design)?;

        budget.spend_each(design.sheets.len(), size_of::<(DrawingInfo, Arc<[u8]>)>())?;
        let mut drawings = Vec::with_capacity(design.sheets.len());
        for (index, sheet) in design.sheets.iter().enumerate() {
            // Top-level sheets have no fields.
            let path = sheet.path;
            let mut name = match sheet.sheet {
                Some(_) => Cow::Owned(text.shown_sheet_field(index, SHEET_NAME_FIELD)),
                None => Cow::Borrowed(path.name.as_str()),
            };
            if name.is_empty() {
                name = Cow::Borrowed(file_stem(&path.file));
            }
            // Each use of a file has a copy of this. The IDs are charged already.
            let steps = size_of_val(path.path.0.as_slice());
            budget.spend_all([name.len(), path.page.len(), path.file.len(), steps])?;
            let info = DrawingInfo {
                id: ids[index].clone(),
                name: name.into_owned(),
                file: path.file.clone(),
                size_mm: sheet.schematic.map(|schematic| schematic.paper.size_mm()),
                kind: DrawingKind::Sheet {
                    page: path.page.clone(),
                    parent: sheet.parent.map(|parent| ids[parent].clone()),
                    path: path.path.clone(),
                },
            };
            drawings.push((info, encode(&scenes.scene(index), budget)?));
        }
        budget.spend(project.name.len())?;
        let no_schematic = project.problems.iter().find(|problem| {
            matches!(problem, Problem::MissingFile { file, referenced_by: None }
                if !project.lists_top_level && project.top_level.contains(file))
        });
        Ok(Self {
            name: project.name.clone(),
            status: Status::default(),
            problems: project_problems(project, budget)?,
            no_schematic: no_schematic.map(Problem::to_string),
            drawings,
        })
    }

    /// The same with something else to say about the project.
    pub fn with_status(self, status: Status) -> Self {
        Self { status, ..self }
    }

    /// The same with the project's board, after the sheets. If the project has no schematic and its
    /// project file does not say that it has one, that is no problem then.
    pub fn with_board(mut self, board: BoardView) -> Self {
        let BoardView { mut info, scene, problems } = board;
        // A project can have a schematic whose file has the name of the board's.
        info.id = unique_id(info.id, |id| self.drawings.iter().any(|(info, _)| info.id == id));
        self.drawings.push((info, scene));
        if let Some(none) = self.no_schematic.take() {
            self.problems.retain(|problem| *problem != none);
        }
        self.problems.extend(problems);
        self
    }
}

/// What there is to see of a board. It is drawn on its own, so that it can be kept when only the
/// schematic of a project changes: a copy shares its scene.
#[derive(Clone, Debug, PartialEq)]
pub struct BoardView {
    info: DrawingInfo,
    scene: Arc<[u8]>,
    problems: Vec<String>,
}

impl BoardView {
    /// Draws a board, whose file is at `info.path`. This fails if it takes more than about
    /// `max_bytes` of memory.
    pub fn new(board: &Board, info: &BoardInfo<'_>, max_bytes: u64) -> Result<Self, OverBudget> {
        let budget = &Budget::new(max_bytes);
        let scene = encode(&board_scene(board, info, budget), budget)?;
        let items = board.invalid_items.iter().map(|item| LoadProblem::Item(info.path, item));
        let problems = describe(items, budget, |more| format!("and {more} more in {}", info.path))?;
        let info = Self::info(info.path, Some(board.paper.size_mm()));
        Ok(Self { info, scene, problems })
    }

    /// An empty drawing for a board that could not be read or drawn. `problem` says why, and has to
    /// name the file.
    pub fn unreadable(file: &str, problem: impl Into<String>) -> Self {
        let scene = Scene { units_per_mm: PcbCoord::IU_PER_MM as u32, ..Scene::default() };
        Self {
            info: Self::info(file, None),
            scene: scene.encode().into(),
            problems: vec![problem.into()],
        }
    }

    fn info(file: &str, size_mm: Option<[f64; 2]>) -> DrawingInfo {
        DrawingInfo {
            id: file.to_owned(),
            name: file_stem(file).to_owned(),
            file: file.to_owned(),
            size_mm,
            kind: DrawingKind::Board,
        }
    }
}

/// Encodes a scene, unless what `budget` allows was not enough to make it or is not for this.
fn encode(scene: &Scene, budget: &Budget) -> Result<Arc<[u8]>, OverBudget> {
    budget.check()?;
    // This is encoded first, and then copied to be shared.
    let length = scene.encoded_len();
    let _loan = budget.lend(length)?;
    budget.spend(length)?;
    Ok(scene.encode().into())
}

/// The IDs of the sheets (see [`DrawingInfo::id`]).
///
/// Top-level sheets can have the same UUID, as copies of a file do, so their files tell them apart.
fn sheet_ids(design: &Design<'_>) -> Result<Vec<String>, OverBudget> {
    // Sheets come after those they are in.
    let mut order: Vec<usize> = (0..design.sheets.len()).collect();
    order.sort_by_key(|&index| design.sheets[index].path.virtual_page);

    let mut ids = vec![String::new(); design.sheets.len()];
    let mut used = HashSet::new();
    for index in order {
        let sheet = &design.sheets[index];
        let parent = sheet.parent.zip(sheet.path.path.0.last());
        // This is in two lists here, in what is known of the sheet, and in that of each sheet in it.
        let bytes = match parent {
            Some((parent, _)) => ids[parent].len().saturating_add(UUID_LENGTH + 1),
            None => sheet.path.file.len(),
        };
        design.budget().spend_each(4, bytes)?;
        let id = match parent {
            Some((parent, uuid)) => format!("{}/{uuid}", ids[parent]),
            None => sheet.path.file.clone(),
        };
        // A project can also have the same file several times.
        let id = unique_id(id, |id| used.contains(id));
        used.insert(id.clone());
        ids[index] = id;
    }
    Ok(ids)
}

/// `id`, or if that is used, the same with the first number after it that makes it another.
fn unique_id(id: String, is_used: impl Fn(&str) -> bool) -> String {
    let mut unique = id.clone();
    let mut count = 1;
    while is_used(&unique) {
        count += 1;
        unique = format!("{id}#{count}");
    }
    unique
}

/// Something that went wrong while the project was loaded, shown as the text for it.
enum LoadProblem<'a> {
    Project(&'a Problem),

    /// What could not be read in a file that was otherwise read.
    Symbol(&'a str, &'a InvalidSymbol),
    Item(&'a str, &'a InvalidItem),
}

impl fmt::Display for LoadProblem<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (file, location) = match self {
            Self::Project(problem) => return problem.fmt(f),
            Self::Symbol(file, symbol) => (file, symbol.location),
            Self::Item(file, item) => (file, item.location),
        };
        f.write_str(file)?;
        if let Some(location) = location {
            write!(f, ":{location}")?;
        }
        match self {
            Self::Symbol(_, symbol) => {
                let name = symbol.name.as_deref().unwrap_or("without a name");
                write!(f, ": the library symbol {name} could not be read: {}", symbol.error)
            }
            Self::Item(_, item) => write!(f, ": an item could not be read: {}", item.error),
            Self::Project(_) => Ok(()),
        }
    }
}

/// Counts the bytes of the text that is written to it.
struct Length(usize);

impl fmt::Write for Length {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.0 = self.0.saturating_add(text.len());
        Ok(())
    }
}

/// What went wrong while the project was loaded, including what could not be read in files that
/// were otherwise read.
fn project_problems(project: &Project, budget: &Budget) -> Result<Vec<String>, OverBudget> {
    let in_files = project.schematics.iter().flat_map(|(file, schematic)| {
        let symbols = schematic.invalid_lib_symbols.iter();
        let symbols = symbols.map(move |symbol| LoadProblem::Symbol(file, symbol));
        symbols.chain(schematic.invalid_items().map(move |item| LoadProblem::Item(file, item)))
    });

    let all = project.problems.iter().map(LoadProblem::Project).chain(in_files);
    describe(all, budget, |more| format!("and {more} more"))
}

/// Problems as text. If there are too many, the last is what `and_more` says of the number of those
/// left out.
fn describe<'a>(
    mut all: impl Iterator<Item = LoadProblem<'a>>,
    budget: &Budget,
    and_more: impl Fn(usize) -> String,
) -> Result<Vec<String>, OverBudget> {
    let mut problems = Vec::new();
    for problem in all.by_ref().take(MAX_PROBLEMS) {
        // Each can have the text of what could not be read in it.
        let mut length = Length(0);
        let _ = write!(length, "{problem}");
        budget.spend_all([size_of::<String>(), length.0])?;
        let mut text = String::with_capacity(length.0);
        let _ = write!(text, "{problem}");
        problems.push(text);
    }
    let more = all.count();
    if more > 0 {
        problems.push(and_more(more));
    }
    Ok(problems)
}

/// The name of a file without directories and extension.
fn file_stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}
