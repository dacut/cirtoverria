//! What it takes to edit an open project.

use {
    crate::{
        MAX_REMEMBERED,
        error::ApiError,
        load::{Files, Source},
        recovery::{EditedFile, EditedFiles, ProjectRecovery, Unsaved},
    },
    axum::http::StatusCode,
    cva_kicad_common::Uuid,
    cva_kicad_design::DesignOptions,
    cva_kicad_edit::{Command, Document, Request},
    cva_kicad_project::{Problem, Project, strip_virtual_root},
    cva_kicad_schematic::InstancePath,
    cva_live::{BoardView, View},
    std::{
        collections::{BTreeMap, BTreeSet, HashMap},
        sync::Arc,
        time::Duration,
    },
    tokio::time::Instant,
};

/// Never the [state](Document::file_state) of a file.
const NOT_SAVED: u64 = u64::MAX;

/// A project that can be edited, and what of it is not saved.
pub(crate) struct Editing {
    now: Edited,

    /// Where [`Edited::unsaved`] is kept in case the server stops. `None` if writing it failed by a
    /// mistake in the server.
    recovery: Option<ProjectRecovery>,

    /// Why that does not have what is not saved, if it could not be written.
    problem: Option<String>,

    /// When it was last tried to write it.
    tried: Instant,
}

/// What edits change. A copy is cheap, and is there to go back to.
#[derive(Clone)]
pub(crate) struct Edited {
    /// The project as it is now.
    document: Arc<Document>,

    /// Whether the next edit is one of all files (see [`Source::is_whole`]).
    is_whole: bool,

    /// The files that the document has, as they were stored, without what is not saved.
    loaded: Files,

    /// The [states](Document::file_state) of files when they were last saved. Those that are not
    /// here are saved if nobody has edited them.
    saved_states: HashMap<String, u64>,

    /// How many bytes the files have, besides the board.
    sizes: BTreeMap<String, usize>,

    board: Option<BoardView>,
    unsaved: Unsaved,

    /// The files that were not saved when the project was last open, if they were made from
    /// others than those that were stored when it was opened again. They are not in the document.
    /// As long as there are any, nothing is edited, so [`Unsaved::files`] is empty.
    set_aside: EditedFiles,

    /// Whether what is not saved was written to where it is found again.
    is_recoverable: bool,
}

/// Some edits to work out.
pub(crate) struct Batch {
    document: Arc<Document>,
    is_whole: bool,
    sizes: BTreeMap<String, usize>,
    board: Option<BoardView>,
}

/// What came of some edits.
pub(crate) struct Worked {
    pub(crate) document: Document,
    pub(crate) sizes: BTreeMap<String, usize>,

    /// For each command, why it was rejected, if it was.
    pub(crate) outcomes: Vec<Result<(), String>>,

    /// The files that changed, as they would be saved.
    pub(crate) texts: Vec<(String, Arc<str>)>,

    /// The project afterwards, if it changed.
    pub(crate) view: Option<View>,
}

impl Batch {
    /// Carries out commands on a copy of the project. If this fails, not all of them are possible,
    /// as a project that is too large could not be opened again.
    pub(crate) fn work(
        self,
        requests: &[Request],
        max_bytes: usize,
        options: &DesignOptions,
    ) -> Result<Worked, ApiError> {
        let Self { document, is_whole, mut sizes, board } = self;
        let mut document = Document::clone(&document);
        let mut changed = BTreeSet::new();
        let mut apply = |request: &Request| {
            check_writable(document.project(), &request.command, is_whole)?;
            let applied = document.apply(request).map_err(|rejection| rejection.to_string())?;
            changed.extend(applied.files);
            Ok(())
        };
        let outcomes = requests.iter().map(&mut apply).collect();
        if changed.is_empty() {
            return Ok(Worked { document, sizes, outcomes, texts: Vec::new(), view: None });
        }

        let project = document.project();
        let failed = |error| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, format!("{error}"));
        let texts = if is_whole {
            project.to_kicad_files().map_err(failed)?
        } else {
            let schematics = changed.into_iter().filter_map(|file| {
                let schematic = project.schematics.get(&file)?;
                Some(schematic.to_kicad_string().map(|text| (file, text)))
            });
            schematics.collect::<Result<_, _>>().map_err(failed)?
        };
        sizes.extend(texts.iter().map(|(file, text)| (file.clone(), text.len())));
        if sizes.values().sum::<usize>() > max_bytes {
            let message = format!("the project would have more than {max_bytes} bytes");
            return Err(ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, message));
        }

        let mut view = View::new(project, options)?;
        if let Some(board) = board {
            view = view.with_board(board);
        }
        let texts = texts.into_iter().map(|(file, text)| (file, text.into())).collect();
        Ok(Worked { document, sizes, outcomes, texts, view: Some(view) })
    }
}

/// Fails if what a command changes could not be saved.
fn check_writable(project: &Project, command: &Command, is_whole: bool) -> Result<(), String> {
    if is_whole {
        // What the root has for the sheets in these files would be lost.
        let unread = project.problems.iter().find_map(|problem| match problem {
            Problem::MissingFile { file, .. }
            | Problem::Unreadable { file, .. }
            | Problem::Invalid { file, .. } => Some(file),
            _ => None,
        });
        if let Some(file) = unread {
            return Err(format!(
                "this project is from an old version of KiCad, so all of its files have to be \
                 saved together, and {file} could not be read"
            ));
        }
    }

    let of_sheet = |sheet: &InstancePath| {
        let path = strip_virtual_root(sheet);
        let found = project.hierarchy.iter().find(|found| found.path.0 == path);
        found.and_then(|found| project.schematics.get_key_value(&found.file))
    };
    let mut changes: Vec<_> = match command {
        _ if is_whole => project.schematics.iter().collect(),
        Command::Edit { sheet, .. } | Command::Annotate { sheet: Some(sheet), .. } => {
            of_sheet(sheet).into_iter().collect()
        }
        Command::Annotate { sheet: None, .. } => project.schematics.iter().collect(),
        // Those were possible before.
        _ => Vec::new(),
    };
    changes.retain(|(_, schematic)| schematic.check_writable().is_err());
    match changes.first() {
        None => Ok(()),
        Some((file, _)) => Err(format!(
            "{file} is from an old version of KiCad, and has parts that could not be read. It \
             could not be saved without changing what they mean"
        )),
    }
}

impl Editing {
    /// `source` was loaded together with `files`. `unsaved` is what `recovery` has, but its files
    /// are in `set_aside` if they are not in `source`.
    pub(crate) fn new(
        recovery: ProjectRecovery,
        unsaved: Unsaved,
        set_aside: EditedFiles,
        source: Source,
        files: &Files,
    ) -> Self {
        let Source { document, is_whole, edited, sizes, board } = source;
        let mut now = Edited {
            document: document.into(),
            is_whole,
            loaded: Files::default(),
            saved_states: not_saved(&edited),
            sizes,
            board,
            unsaved,
            set_aside,
            is_recoverable: true,
        };
        now.set_unsaved(edited, files);
        Self { now, recovery: Some(recovery), problem: None, tried: Instant::now() }
    }

    /// Goes on with the project as it was just loaded again, with what is not saved. If only the
    /// board or the file at `library_table` is another one, everybody can still undo what they did.
    pub(crate) fn update(&mut self, source: Source, files: &Files, library_table: &str) {
        let now = &mut self.now;
        let project = now.document.project();
        let board = project.board_path();
        // A sheet can have the name that the board would have.
        let has_board = !project.hierarchy.iter().any(|sheet| sheet.file == board);
        let has_table = !project.hierarchy.iter().any(|sheet| sheet.file == library_table);
        let is_same = files.is_same_except(&now.loaded, |path| {
            has_board && path == board
                || has_table && path == library_table
                || now.unsaved.files.contains_key(path)
        });
        if !is_same {
            return self.replace(source, files);
        }
        // These turned out to be saved.
        for path in now.unsaved.files.keys().filter(|&path| !source.edited.contains_key(path)) {
            now.saved_states.insert(path.clone(), now.document.file_state(path));
        }
        now.board = source.board;
        now.set_unsaved(source.edited, files);
    }

    /// Goes on with another project.
    pub(crate) fn replace(&mut self, source: Source, files: &Files) {
        let Source { document, is_whole, edited, sizes, board } = source;
        let now = &mut self.now;
        (now.document, now.is_whole) = (document.into(), is_whole);
        (now.sizes, now.board) = (sizes, board);
        now.saved_states = not_saved(&edited);
        now.set_unsaved(edited, files);
    }

    /// The project as it is now.
    pub(crate) fn document(&self) -> Arc<Document> {
        self.now.document.clone()
    }

    /// The files with changes that are not saved.
    pub(crate) fn edited(&self) -> &EditedFiles {
        &self.now.unsaved.files
    }

    /// The files with changes that are set aside.
    pub(crate) fn set_aside(&self) -> &EditedFiles {
        &self.now.set_aside
    }

    /// Forgets the changes that are set aside, to discard them or to go on with them as what is
    /// not saved.
    pub(crate) fn clear_set_aside(&mut self) {
        self.now.is_recoverable &= self.now.set_aside.is_empty();
        self.now.set_aside.clear();
    }

    /// The files with changes that are not saved, but were changed by somebody else. `files` are
    /// those in the storage.
    pub(crate) fn conflicts<'a>(&'a self, files: &Files) -> impl Iterator<Item = &'a String> {
        let edited = self.now.unsaved.files.iter();
        edited.filter(|(path, file)| !files.has(path, &Ok(file.base.clone()))).map(|(path, _)| path)
    }

    /// Why what is not saved would be lost if the server stopped, if so.
    pub(crate) fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// Whether a command was done before.
    pub(crate) fn is_done(&self, command: Uuid) -> bool {
        self.now.unsaved.commands.contains(&command)
    }

    /// Takes note of commands that were done.
    pub(crate) fn remember(&mut self, commands: impl IntoIterator<Item = Uuid>) {
        let all = &mut self.now.unsaved.commands;
        let before = all.len();
        all.extend(commands);
        self.now.is_recoverable &= all.len() == before;
        all.drain(..all.len().saturating_sub(MAX_REMEMBERED));
    }

    /// Hands over the project to be edited. This stays as it is until [`finish`](Self::finish).
    pub(crate) fn start(&self) -> Batch {
        Batch {
            document: self.now.document.clone(),
            is_whole: self.now.is_whole,
            sizes: self.now.sizes.clone(),
            board: self.now.board.clone(),
        }
    }

    /// The project as it is now, to [go back](Self::go_back) to.
    pub(crate) fn now(&self) -> Edited {
        self.now.clone()
    }

    /// Goes back to what was there before something that did not work.
    pub(crate) fn go_back(&mut self, before: Edited) {
        self.now = before;
    }

    /// Goes on after edits. `files` are those in the storage. Gives whether the project has to be
    /// loaded again, since what was undone is not what is stored by now.
    pub(crate) fn finish(
        &mut self,
        document: Document,
        sizes: BTreeMap<String, usize>,
        texts: Vec<(String, Arc<str>)>,
        files: &Files,
    ) -> bool {
        let now = &mut self.now;
        (now.document, now.sizes) = (document.into(), sizes);
        let is_whole = now.is_whole && !texts.is_empty();
        now.is_whole &= !is_whole;
        now.is_recoverable &= texts.is_empty();
        let mut is_outdated = false;
        for (path, text) in texts {
            if is_whole {
                now.saved_states.insert(path.clone(), NOT_SAVED);
            }
            let saved_state = now.saved_states.get(&path).copied().unwrap_or(0);
            let base = match now.unsaved.files.remove(&path) {
                Some(file) => file.base,
                // Not what is stored by now. If somebody else has changed it and it was not loaded
                // again yet, this has to be a conflict.
                None => now.loaded.version(&path),
            };
            if now.document.file_state(&path) == saved_state {
                is_outdated |= !files.has(&path, &Ok(base));
            } else {
                now.unsaved.files.insert(path, EditedFile { base, text });
            }
        }
        is_outdated
    }

    /// Takes note that a file was saved.
    pub(crate) fn saved(&mut self, path: &str, files: &Files) {
        let now = &mut self.now;
        now.saved_states.insert(path.to_owned(), now.document.file_state(path));
        now.loaded.set(path, Ok(files.version(path)));
        now.unsaved.files.remove(path);
        now.is_recoverable = false;
    }

    /// Takes note that a file was written, but does not count as saved yet, since others that
    /// belong to it are not. They may need what has moved to it. So it stays among the files with
    /// changes, and if somebody else changes it until all are saved, that is a conflict.
    pub(crate) fn saved_in_part(&mut self, path: &str, files: &Files) {
        let now = &mut self.now;
        let version = files.version(path);
        now.loaded.set(path, Ok(version.clone()));
        if let Some(file) = now.unsaved.files.get_mut(path) {
            file.base = version;
        }
        // Whatever is undone, it does not become a file without changes.
        now.saved_states.insert(path.to_owned(), NOT_SAVED);
        now.is_recoverable = false;
    }

    /// Hands over what to write for when the server stops, unless that is there already.
    /// Afterwards, [`written`](Self::written) has to be called.
    pub(crate) fn start_writing(&mut self) -> Option<(ProjectRecovery, Unsaved)> {
        if self.now.is_recoverable {
            return None;
        }
        self.tried = Instant::now();
        let mut unsaved = self.now.unsaved.clone();
        if !self.now.set_aside.is_empty() {
            // Until somebody says what to do with them, these are what is found again.
            unsaved.files.clone_from(&self.now.set_aside);
        }
        Some((self.recovery.take()?, unsaved))
    }

    /// Takes note of whether that could be written. Without `recovery`, it is gone.
    pub(crate) fn written(&mut self, recovery: Option<ProjectRecovery>, error: Option<String>) {
        self.recovery = recovery;
        self.now.is_recoverable = error.is_none();
        self.problem = error.map(|error| {
            format!(
                "the server cannot keep the changes that are not saved, so they are lost if it \
                 stops: {error}"
            )
        });
    }

    /// Whether it is too early to write what is not saved, as that has just failed.
    pub(crate) fn has_to_wait(&self, wait: Duration) -> bool {
        self.problem.is_some() && self.tried.elapsed() < wait
    }

    /// Whether nothing is lost if the project is closed.
    pub(crate) fn can_close(&self) -> bool {
        self.now.is_recoverable
    }
}

/// The [`Edited::saved_states`] for files that are not saved.
fn not_saved(edited: &EditedFiles) -> HashMap<String, u64> {
    edited.keys().map(|path| (path.clone(), NOT_SAVED)).collect()
}

impl Edited {
    fn set_unsaved(&mut self, edited: EditedFiles, files: &Files) {
        self.loaded = files.clone();
        for (path, file) in &edited {
            self.loaded.set(path, Ok(file.base.clone()));
        }
        if edited != self.unsaved.files {
            self.unsaved.files = edited;
            self.is_recoverable = false;
        }
    }
}
