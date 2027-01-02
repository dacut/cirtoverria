//! Loading projects from a storage.

use {
    crate::{
        Limits,
        error::ApiError,
        project_storage::{OUTSIDE, ProjectStorage},
        recovery::EditedFiles,
        symbols::{MAX_TABLE_BYTES, Table, table_path},
    },
    axum::http::StatusCode,
    cva_kicad_board::Board,
    cva_kicad_design::DesignOptions,
    cva_kicad_edit::Document,
    cva_kicad_project::{FileError, FileErrorKind, LoadOptions, Problem, ProjectLoader, into_text},
    cva_kicad_scene_board::BoardInfo,
    cva_live::{BoardView, View},
    cva_storage::{Version, too_large},
    std::collections::{BTreeMap, BTreeSet},
    tokio::task::spawn_blocking,
};

/// The files of a project as they were at some time: the version of each, `None` for one that did
/// not exist, or why it could not be read.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Files(BTreeMap<String, FileState>);

impl Files {
    /// The same files as they are now.
    pub(crate) async fn now(&self, storage: &ProjectStorage) -> Result<Self, ApiError> {
        let mut files = BTreeMap::new();
        for path in self.0.keys() {
            files.insert(path.clone(), version(storage, path).await?);
        }
        Ok(Self(files))
    }

    /// Whether these are the same in `others`, which can have more.
    pub(crate) fn are_among(&self, others: &Self) -> bool {
        self.0.iter().all(|(path, file)| others.0.get(path) == Some(file))
    }

    /// Whether `others` has the same files, and in the same versions unless `is_exempt` says that
    /// it does not matter for one.
    pub(crate) fn is_same_except(&self, others: &Self, is_exempt: impl Fn(&str) -> bool) -> bool {
        self.0.len() == others.0.len()
            && self.0.iter().all(|(path, file)| {
                others.0.get(path).is_some_and(|other| other == file || is_exempt(path))
            })
    }

    /// The version of a file, or `None` if there was none, or none that could be read.
    pub(crate) fn version(&self, path: &str) -> Option<Version> {
        self.0.get(path)?.as_ref().ok()?.clone()
    }

    /// Whether a file was as `file` says.
    pub(crate) fn has(&self, path: &str, file: &FileState) -> bool {
        self.0.get(path) == Some(file)
    }

    pub(crate) fn contains(&self, path: &str) -> bool {
        self.0.contains_key(path)
    }

    /// Makes a file one that is as `file` says.
    pub(crate) fn set(&mut self, path: &str, file: FileState) {
        self.0.insert(path.to_owned(), file);
    }
}

/// What is known of a file (see [`Files`]).
pub(crate) type FileState = Result<Option<Version>, FileErrorKind>;

/// What a file is like now. It is an error if that cannot be told.
pub(crate) async fn version(storage: &ProjectStorage, path: &str) -> Result<FileState, FileError> {
    match storage.version(path).await {
        Err(error) if error.kind == FileErrorKind::Unavailable => Err(error),
        version => Ok(version.map_err(|error| error.kind)),
    }
}

/// Whether a file is stored with exactly this text.
pub(crate) async fn is_stored(
    storage: &ProjectStorage,
    path: &str,
    text: &str,
) -> Result<bool, FileError> {
    match storage.read(path, text.len()).await {
        Ok(stored) => Ok(stored.is_some_and(|stored| stored.contents == text.as_bytes())),
        Err(error) if error.kind == FileErrorKind::Unavailable => Err(error),
        Err(_) => Ok(false),
    }
}

/// A project that was read and drawn.
pub(crate) struct Loaded {
    pub(crate) view: View,

    /// The schematics that could be read, and the board if it could.
    pub(crate) read: BTreeSet<String>,

    /// Those that are there but could not be read, and why.
    pub(crate) broken: BTreeMap<String, String>,

    /// What to say about symbol libraries that the project [cannot use](OUTSIDE), if somebody can
    /// edit it.
    pub(crate) library_problem: Option<String>,

    /// What it takes to edit the project, if somebody can.
    pub(crate) source: Option<Source>,
}

/// What it takes to edit a project.
pub(crate) struct Source {
    pub(crate) document: Document,

    /// Whether all files have to be saved together (see
    /// [`is_saved_as_a_whole`](cva_kicad_project::Project::is_saved_as_a_whole)).
    pub(crate) is_whole: bool,

    /// The files with changes that are still not saved.
    pub(crate) edited: EditedFiles,

    /// How many bytes the files of the project have, besides its board.
    pub(crate) sizes: BTreeMap<String, usize>,

    /// The board, to be added when the sheets are drawn again.
    pub(crate) board: Option<BoardView>,
}

/// What a board looks like depends on this and what is in its file.
#[derive(Eq, PartialEq)]
struct BoardOf {
    path: String,
    project_name: String,
    text_variables: BTreeMap<String, String>,
}

/// A board that was read and drawn. Both take long for large boards, so this is kept for when only
/// other files of the project change.
pub(crate) struct LoadedBoard {
    of: BoardOf,
    version: Version,

    /// How many bytes the file has.
    bytes: usize,

    drawn: DrawnBoard,
}

#[derive(Clone)]
struct DrawnBoard {
    view: BoardView,

    /// Why the board could not be read or drawn, if so. The view is empty then.
    error: Option<String>,
}

impl DrawnBoard {
    /// `error` has to name the file.
    fn broken(path: &str, error: String) -> Self {
        Self { view: BoardView::unreadable(path, &error), error: Some(error) }
    }
}

/// Reads a project and draws it. Gives the files that this depended on, even if it failed.
///
/// `board` is what is kept of the project's board from one time to the next, and `None` at first.
/// If the project can be edited, `edited` has the files that are not saved, which take the place of
/// those in the storage.
pub(crate) async fn load(
    storage: &ProjectStorage,
    path: &str,
    limits: &Limits,
    board: &mut Option<LoadedBoard>,
    edited: Option<&EditedFiles>,
) -> (Files, Result<Loaded, ApiError>) {
    let mut reader = Reader {
        storage,
        limits,
        bytes_left: limits.project_bytes,
        files: Files::default(),
        sizes: BTreeMap::new(),
        edited: edited.cloned(),
        is_together: edited.is_some_and(|edited| edited.contains_key(path)),
        stored: BTreeSet::new(),
    };
    let loaded = load_files(&mut reader, path, board).await;
    (reader.files, loaded)
}

/// Reads the files of a project as far as its limits allow.
struct Reader<'a> {
    storage: &'a ProjectStorage,
    limits: &'a Limits,
    bytes_left: usize,

    /// Those that were read.
    files: Files,

    /// How many bytes each of them has.
    sizes: BTreeMap<String, usize>,

    /// The files that are not saved. One that is stored as it would be saved, but was not when
    /// it was edited, is no longer among them, unless they are [together](Self::is_together).
    edited: Option<EditedFiles>,

    /// Whether those only count as saved once all of them are. That is so if the project file is
    /// among them: it only has changes if the project had to be saved as a whole when it was
    /// edited, and then things have moved between the files.
    is_together: bool,

    /// Those of them that are stored as they would be saved, but by now and not when they were
    /// edited, if they are together.
    stored: BTreeSet<String>,
}

type Contents = Result<Option<Vec<u8>>, FileError>;

impl Reader<'_> {
    /// Whether the project can have one more file.
    fn check_count(&self) -> Result<(), ApiError> {
        let most = self.limits.project_files;
        if self.files.0.len() < most {
            return Ok(());
        }
        let message = format!("the project has more than {most} files");
        Err(ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, message))
    }

    /// Reads a file. If it cannot be read, that is in the contents, unless it says nothing about
    /// the project.
    async fn read(&mut self, path: &str) -> Result<Contents, ApiError> {
        let contents = match self.read_edited(path).await? {
            Some(contents) => contents,
            None => self.read_stored(path).await?,
        };
        if let Ok(Some(contents)) = &contents {
            self.bytes_left -= contents.len();
            self.sizes.insert(path.to_owned(), contents.len());
        }
        Ok(contents)
    }

    /// Gives what is not saved of a file, if there is something.
    async fn read_edited(&mut self, path: &str) -> Result<Option<Contents>, ApiError> {
        if self.storage.check(path).is_err() {
            // It could be used when it was edited, but nobody should see it here now.
            return Ok(None);
        }
        let Some(edited) = &mut self.edited else { return Ok(None) };
        let Some(file) = edited.get_mut(path) else { return Ok(None) };
        let now = version(self.storage, path).await?;
        // Somebody else has changed it, or the server stopped after it was saved and before it
        // could take note of that.
        if now != Ok(file.base.clone()) && is_stored(self.storage, path, &file.text).await? {
            match &now {
                // The others may still need what has moved to it. So if somebody changes it
                // before they are saved, that has to be a conflict.
                Ok(version) if self.is_together => {
                    file.base.clone_from(version);
                    self.stored.insert(path.to_owned());
                }
                _ => {
                    edited.remove(path);
                    return Ok(None);
                }
            }
        }
        self.files.0.insert(path.to_owned(), now);
        Ok(Some(if file.text.len() > self.bytes_left {
            Err(too_large(path, self.bytes_left))
        } else {
            Ok(Some(file.text.as_bytes().to_vec()))
        }))
    }

    /// Whether all files that are not saved are stored as they would be saved.
    async fn are_all_stored(&self) -> Result<bool, ApiError> {
        for (path, file) in self.edited.iter().flatten() {
            if self.stored.contains(path) {
                continue;
            }
            if self.storage.check(path).is_err()
                || version(self.storage, path).await? != Ok(file.base.clone())
                || !is_stored(self.storage, path, &file.text).await?
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    async fn read_stored(&mut self, path: &str) -> Result<Contents, ApiError> {
        let mut read = self.storage.read(path, self.bytes_left).await;
        if read.is_err() {
            // The version of a file that cannot be read may still be known. It has to be from
            // before the file is read, so that a change after that is noticed.
            self.files.0.insert(path.to_owned(), version(self.storage, path).await?);
            read = self.storage.read(path, self.bytes_left).await;
        }
        match read {
            Ok(file) => {
                let version = file.as_ref().map(|file| file.version.clone());
                self.files.0.insert(path.to_owned(), Ok(version));
                Ok(Ok(file.map(|file| file.contents)))
            }
            Err(error) if error.kind == FileErrorKind::Unavailable => Err(error.into()),
            Err(error) => Ok(Err(error)),
        }
    }
}

async fn load_files(
    reader: &mut Reader<'_>,
    project_path: &str,
    board: &mut Option<LoadedBoard>,
) -> Result<Loaded, ApiError> {
    let limits = reader.limits;
    // A sheet that is not quite right should not keep the others from being seen.
    let options = LoadOptions::default().lenient(true).limits(limits.design);
    let mut loader = ProjectLoader::new(project_path, &options);

    while !loader.wanted().is_empty() {
        let mut supplies = Vec::new();
        for wanted in loader.wanted().to_vec() {
            reader.check_count()?;
            let contents = reader.read(&wanted).await?;
            match &contents {
                Err(error) if error.kind == FileErrorKind::TooLarge => {
                    return Err(too_large(project_path, limits.project_bytes).into());
                }
                Ok(None) if wanted == project_path => {
                    return Err(ApiError::new(StatusCode::NOT_FOUND, "there is no such project"));
                }
                _ => supplies.push((wanted, contents)),
            }
        }
        loader = compute(move || supply(loader, supplies)).await?;
    }

    // Files can be out of use since somebody else has changed others. What was edited in them is
    // still not saved.
    let edited = reader.edited.iter().flat_map(EditedFiles::keys);
    let unused = edited.filter(|&path| !reader.files.0.contains_key(path));
    for path in unused.cloned().collect::<Vec<_>>() {
        // What is in it does not matter here, only whether it is stored.
        reader.read(&path).await?.ok();
    }
    // The last of those that belong together was saved, but the server could not take note of it.
    if !reader.stored.is_empty() && reader.are_all_stored().await? {
        reader.edited = Some(EditedFiles::new());
    }

    let can_edit = reader.edited.is_some();
    let design_options = design_options(limits);
    let memory = limits.design.memory;
    let draw = move || {
        let mut project = loader.finish()?;
        let is_whole = project.is_saved_as_a_whole();
        if can_edit && is_whole {
            // Saving can stop after any of the files.
            project.normalize_to_save_in_order();
        }
        // There is a problem for each use of a file, but they are the same.
        let mut broken = BTreeMap::new();
        for problem in &project.problems {
            if let Problem::Unreadable { file, .. } | Problem::Invalid { file, .. } = problem
                && !broken.contains_key(file)
            {
                broken.insert(file.clone(), problem.to_string());
            }
        }
        let loaded = Loaded {
            view: View::new(&project, &design_options)?,
            read: project.schematics.keys().cloned().collect(),
            broken,
            library_problem: None,
            source: None,
        };
        let board = BoardOf {
            path: project.board_path(),
            text_variables: project.file.text_variables(),
            project_name: project.name.clone(),
        };
        // This is not needed otherwise, and takes a lot of memory.
        let document = can_edit.then(|| Document::new(project).with_max_hierarchy_bytes(memory));
        Ok::<_, ApiError>((loaded, board, document, is_whole))
    };
    let (mut loaded, of, document, is_whole) = compute(draw).await??;

    if can_edit {
        loaded.library_problem = library_problem(reader, project_path).await?;
    }
    let sizes = reader.sizes.clone();
    let path = of.path.clone();
    let drawn = load_board(reader, of, board).await?;
    if let (Some(document), Some(edited)) = (document, reader.edited.take()) {
        let board = drawn.as_ref().map(|drawn| drawn.view.clone());
        loaded.source = Some(Source { document, is_whole, edited, sizes, board });
    }
    if let Some(DrawnBoard { view, error }) = drawn {
        loaded.view = loaded.view.with_board(view);
        match error {
            Some(error) => drop(loaded.broken.insert(path, error)),
            None => drop(loaded.read.insert(path)),
        }
    }
    Ok(loaded)
}

/// Says which symbol libraries a project [cannot use](OUTSIDE), if there are any. Nobody would know
/// why their symbols are not found otherwise.
async fn library_problem(
    reader: &mut Reader<'_>,
    project: &str,
) -> Result<Option<String>, ApiError> {
    /// More would be hard to read, and strangers can choose the names.
    const MAX_NAMES: usize = 5;
    const MAX_NAME_CHARS: usize = 50;

    let path = table_path(project);
    // A sheet can have any name.
    if reader.storage.is_shared() || reader.files.contains(&path) {
        return Ok(None);
    }
    // This is not a part of the design, so it does not count towards its size.
    let before = version(reader.storage, &path).await?;
    let read = reader.storage.read(&path, MAX_TABLE_BYTES).await;
    let (state, contents) = match read {
        Ok(Some(file)) => (Ok(Some(file.version)), file.contents),
        Ok(None) => (Ok(None), Vec::new()),
        Err(error) if error.kind == FileErrorKind::Unavailable => return Err(error.into()),
        // It is not tried again until it changes.
        Err(_) => (before, Vec::new()),
    };
    reader.files.set(&path, state);
    let (storage, project) = (reader.storage.clone(), project.to_owned());
    let table = compute(move || Table::parse(&storage, &project, contents)).await?;
    let shorten = |name: &String| match name.char_indices().nth(MAX_NAME_CHARS) {
        Some((end, _)) => format!("{}…", &name[..end]),
        None => name.clone(),
    };
    let mut names: Vec<_> = table.outside.iter().take(MAX_NAMES).map(shorten).collect();
    if names.is_empty() {
        return Ok(None);
    }
    if table.outside.len() > MAX_NAMES {
        names.push(format!("and {} more", table.outside.len() - MAX_NAMES));
    }
    Ok(Some(format!("these symbol libraries are {OUTSIDE}: {}", names.join(", "))))
}

/// How to draw the sheets of a project.
pub(crate) fn design_options(limits: &Limits) -> DesignOptions {
    DesignOptions::default().max_bytes(limits.drawing_bytes)
}

/// Reads and draws the board of a project, if it has one, unless `kept` still does. Whatever is
/// wrong with the board does not keep the schematics from being seen.
async fn load_board(
    reader: &mut Reader<'_>,
    of: BoardOf,
    kept: &mut Option<LoadedBoard>,
) -> Result<Option<DrawnBoard>, ApiError> {
    // A sheet can have the name that the board would have.
    if reader.files.0.contains_key(&of.path) {
        *kept = None;
        return Ok(None);
    }

    if let Some(kept) = kept
        && kept.of == of
        && kept.bytes <= reader.bytes_left
        && let Ok(Some(version)) = version(reader.storage, &of.path).await?
        && version == kept.version
    {
        reader.files.0.insert(of.path, Ok(Some(version)));
        return Ok(Some(kept.drawn.clone()));
    }

    let contents = reader.read(&of.path).await?;
    // Whatever there is now, this one is not needed any longer. Two scenes of a board can take a
    // lot of memory.
    *kept = None;
    let contents = match contents {
        Ok(Some(contents)) => contents,
        Ok(None) => return Ok(None),
        Err(error) if error.kind == FileErrorKind::TooLarge => {
            let most = reader.limits.project_bytes;
            let error = format!("{}: the project has more than {most} bytes with this", of.path);
            return Ok(Some(DrawnBoard::broken(&of.path, error)));
        }
        Err(error) => return Ok(Some(DrawnBoard::broken(&of.path, error.to_string()))),
    };
    // It was just read.
    let Some(Ok(Some(version))) = reader.files.0.get(&of.path).cloned() else { return Ok(None) };

    let (memory, drawing_bytes) = (reader.limits.board_memory, reader.limits.drawing_bytes);
    let draw = move || {
        let bytes = contents.len();
        let drawn = match draw_board(&of, contents, memory, drawing_bytes) {
            Ok(view) => DrawnBoard { view, error: None },
            Err(error) => DrawnBoard::broken(&of.path, error),
        };
        LoadedBoard { of, version, bytes, drawn }
    };
    Ok(Some(kept.insert(compute(draw).await?).drawn.clone()))
}

/// Draws a board, or says why it cannot be drawn.
fn draw_board(
    of: &BoardOf,
    contents: Vec<u8>,
    memory: u64,
    drawing_bytes: u64,
) -> Result<BoardView, String> {
    let BoardOf { path, project_name, text_variables } = of;
    let text = into_text(path, contents).map_err(|error| error.to_string())?;
    let (board, _) =
        Board::parse_within(&text, true, memory).map_err(|e| format!("{path}: {e}"))?;
    drop(text);
    BoardView::new(&board, &BoardInfo { path, project_name, text_variables }, drawing_bytes)
        .map_err(|error| format!("{path}: the board cannot be drawn: {error}"))
}

fn supply(mut loader: ProjectLoader, supplies: Vec<(String, Contents)>) -> ProjectLoader {
    for (path, contents) in supplies {
        loader.supply(&path, contents);
    }
    loader
}

/// Runs what takes long, but does not wait for anything, where it does not hold up others.
pub(crate) async fn compute<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ApiError> {
    spawn_blocking(work).await.map_err(|_| {
        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "the server failed to do this")
    })
}

#[cfg(test)]
mod tests {
    use {super::*, cva_storage::MemoryStorage, std::sync::Arc};

    /// What is kept of a board takes memory, so it has to go when there is no such board any
    /// longer.
    #[tokio::test]
    async fn boards_that_are_gone_are_not_kept() {
        const PROJECT: &str = "a.kicad_pro";
        const BOARD: &str = "a.kicad_pcb";
        let files = Arc::new(MemoryStorage::default());
        let storage = ProjectStorage::new(files.clone(), PROJECT, false);
        let limits = Limits::default();
        let mut kept = None;
        let sheet = r#"{"uuid": "00000000-0000-0000-0000-000000000001", "name": "a",
            "filename": "a.kicad_pcb"}"#;
        let same_name = format!(r#"{{"schematic": {{"top_level_sheets": [{sheet}]}}}}"#);
        for (project, has_board) in [("{}", false), (&*same_name, true)] {
            files.insert(PROJECT, "{}");
            files.insert(BOARD, r#"(kicad_pcb (version 20261031) (generator "a"))"#);
            let (_, loaded) = load(&storage, PROJECT, &limits, &mut kept, None).await;
            assert!(loaded.is_ok_and(|loaded| loaded.broken.is_empty()) && kept.is_some());

            files.insert(PROJECT, project);
            if !has_board {
                files.remove(BOARD);
            }
            let (_, loaded) = load(&storage, PROJECT, &limits, &mut kept, None).await;
            assert!(loaded.is_ok() && kept.is_none());
        }
    }
}
