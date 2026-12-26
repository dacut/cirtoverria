//! Loading projects from a storage.

use {
    crate::{Limits, error::ApiError},
    axum::http::StatusCode,
    cva_kicad_board::Board,
    cva_kicad_design::DesignOptions,
    cva_kicad_project::{FileError, FileErrorKind, LoadOptions, Problem, ProjectLoader, into_text},
    cva_kicad_scene_board::BoardInfo,
    cva_live::{BoardView, View},
    cva_storage::{Storage, Version, too_large},
    std::collections::{BTreeMap, BTreeSet},
    tokio::task::spawn_blocking,
};

/// The files of a project as they were at some time: the version of each, `None` for one that did
/// not exist, or why it could not be read.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Files(BTreeMap<String, Result<Option<Version>, FileErrorKind>>);

impl Files {
    /// The same files as they are now.
    pub(crate) async fn now(&self, storage: &dyn Storage) -> Result<Self, ApiError> {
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
}

/// What a file is like now (see [`Files`]). It is an error if that cannot be told.
async fn version(
    storage: &dyn Storage,
    path: &str,
) -> Result<Result<Option<Version>, FileErrorKind>, FileError> {
    match storage.version(path).await {
        Err(error) if error.kind == FileErrorKind::Unavailable => Err(error),
        version => Ok(version.map_err(|error| error.kind)),
    }
}

/// A project that was read and drawn.
pub(crate) struct Loaded {
    pub(crate) view: View,

    /// The schematics that could be read, and the board if it could.
    pub(crate) read: BTreeSet<String>,

    /// Those that are there but could not be read, and why.
    pub(crate) broken: BTreeMap<String, String>,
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
pub(crate) async fn load(
    storage: &dyn Storage,
    path: &str,
    limits: &Limits,
    board: &mut Option<LoadedBoard>,
) -> (Files, Result<Loaded, ApiError>) {
    let bytes_left = limits.project_bytes;
    let mut reader = Reader { storage, limits, bytes_left, files: Files::default() };
    let loaded = load_files(&mut reader, path, board).await;
    (reader.files, loaded)
}

/// Reads the files of a project as far as its limits allow.
struct Reader<'a> {
    storage: &'a dyn Storage,
    limits: &'a Limits,
    bytes_left: usize,

    /// Those that were read.
    files: Files,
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
                let contents = file.map(|file| file.contents);
                self.bytes_left -= contents.as_ref().map_or(0, Vec::len);
                Ok(Ok(contents))
            }
            Err(error) if error.kind == FileErrorKind::Unavailable => Err(error.into()),
            Err(error) => Ok(Err(error)),
        }
    }
}

async fn load_files(
    reader: &mut Reader<'_>,
    path: &str,
    board: &mut Option<LoadedBoard>,
) -> Result<Loaded, ApiError> {
    let limits = reader.limits;
    // A sheet that is not quite right should not keep the others from being seen.
    let options = LoadOptions::default().lenient(true).limits(limits.design);
    let mut loader = ProjectLoader::new(path, &options);

    while !loader.wanted().is_empty() {
        let mut supplies = Vec::new();
        for wanted in loader.wanted().to_vec() {
            reader.check_count()?;
            let contents = reader.read(&wanted).await?;
            match &contents {
                Err(error) if error.kind == FileErrorKind::TooLarge => {
                    return Err(too_large(path, limits.project_bytes).into());
                }
                Ok(None) if wanted == path => {
                    return Err(ApiError::new(StatusCode::NOT_FOUND, "there is no such project"));
                }
                _ => supplies.push((wanted, contents)),
            }
        }
        loader = compute(move || supply(loader, supplies)).await?;
    }

    let design_options = DesignOptions::default().max_bytes(limits.drawing_bytes);
    let draw = move || {
        let project = loader.finish()?;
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
        };
        let board = BoardOf {
            path: project.board_path(),
            text_variables: project.file.text_variables(),
            project_name: project.name,
        };
        Ok::<_, ApiError>((loaded, board))
    };
    let (mut loaded, of) = compute(draw).await??;

    let path = of.path.clone();
    if let Some(DrawnBoard { view, error }) = load_board(reader, of, board).await? {
        loaded.view = loaded.view.with_board(view);
        match error {
            Some(error) => drop(loaded.broken.insert(path, error)),
            None => drop(loaded.read.insert(path)),
        }
    }
    Ok(loaded)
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
    use {super::*, cva_storage::MemoryStorage};

    /// What is kept of a board takes memory, so it has to go when there is no such board any
    /// longer.
    #[tokio::test]
    async fn boards_that_are_gone_are_not_kept() {
        const PROJECT: &str = "a.kicad_pro";
        const BOARD: &str = "a.kicad_pcb";
        let storage = MemoryStorage::default();
        let limits = Limits::default();
        let mut kept = None;
        let sheet = r#"{"uuid": "00000000-0000-0000-0000-000000000001", "name": "a",
            "filename": "a.kicad_pcb"}"#;
        let same_name = format!(r#"{{"schematic": {{"top_level_sheets": [{sheet}]}}}}"#);
        for (project, has_board) in [("{}", false), (&*same_name, true)] {
            storage.insert(PROJECT, "{}");
            storage.insert(BOARD, r#"(kicad_pcb (version 20261031) (generator "a"))"#);
            let (_, loaded) = load(&storage, PROJECT, &limits, &mut kept).await;
            assert!(loaded.is_ok_and(|loaded| loaded.broken.is_empty()) && kept.is_some());

            storage.insert(PROJECT, project);
            if !has_board {
                storage.remove(BOARD);
            }
            let (_, loaded) = load(&storage, PROJECT, &limits, &mut kept).await;
            assert!(loaded.is_ok() && kept.is_none());
        }
    }
}
