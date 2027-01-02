//! The task of an open project: it loads and edits the project, saves it, and looks for changes
//! that others make to its files.

use {
    crate::{
        Limits,
        commands::Action,
        editing::{Editing, Worked},
        error::ApiError,
        ids::{directory_of, file_name, file_path, random_uuid},
        load::{Files, Loaded, LoadedBoard, compute, design_options, is_stored, load, version},
        open::{Entry, Revision, Shared, State, is_used},
        project_storage::ProjectStorage,
        recovery::EditedFiles,
        symbols::table_path,
    },
    axum::http::StatusCode,
    cva_kicad_common::Uuid,
    cva_kicad_edit::Request,
    cva_live::{LiveProject, Status, View},
    cva_storage::Written,
    std::{
        collections::BTreeSet,
        mem::{replace, take},
        sync::Arc,
    },
    tokio::{
        select,
        sync::{
            OwnedSemaphorePermit,
            mpsc::{UnboundedReceiver, UnboundedSender},
            watch,
        },
        time::{Instant, MissedTickBehavior, interval_at},
    },
};

/// The most commands that are carried out before the project is drawn again.
const MAX_BATCH: usize = 64;

/// Something that a viewer asks for.
pub(crate) struct Work {
    pub(crate) id: Uuid,
    pub(crate) author: Uuid,
    pub(crate) action: Action,

    /// Where the answer goes.
    pub(crate) answers: UnboundedSender<Answer>,

    /// The room that this takes, which is free again once it is done.
    pub(crate) _room: OwnedSemaphorePermit,
}

/// What came of something that a viewer asked for.
#[derive(Debug)]
pub(crate) struct Answer {
    pub(crate) id: Uuid,

    /// A revision that has it, or why it was not done.
    pub(crate) result: Result<u64, String>,
}

impl Work {
    fn answer(&self, result: Result<u64, String>) {
        // Nobody waits for it if the viewer is gone.
        let _ = self.answers.send(Answer { id: self.id, result });
    }
}

/// An open project. The files that were read are those of the last revision without an error.
struct Task {
    shared: Arc<Shared>,
    path: String,

    /// What the project is called, if that is not the name of its project file.
    name: Option<Arc<str>>,

    /// The files that the project can use.
    storage: ProjectStorage,

    state: watch::Sender<State>,
    latest: Arc<Revision>,

    /// The board as it was last loaded.
    board: Option<LoadedBoard>,

    /// The files as they were when they were last loaded or saved.
    files: Files,

    /// Those that could be read.
    read: BTreeSet<String>,

    /// The files as they were when others were last found to have changed them. The project is
    /// loaded again once they stay as they are.
    changed: Option<Files>,

    /// Whether to load the project even if the files are the same.
    try_again: bool,

    /// Why the project could not be loaded again.
    error: Option<String>,

    /// Whether that says something about the project, so that what is shown is out of date.
    is_outdated: bool,

    /// What to say about symbol libraries that the project cannot use.
    library_problem: Option<String>,

    /// What it takes to edit the project, if somebody can.
    editing: Option<Editing>,
}

/// Runs the task of the project at `entry` until nobody has it open any longer.
pub(crate) async fn run(
    mut entry: Entry,
    state: watch::Sender<State>,
    mut works: UnboundedReceiver<Work>,
) {
    let shared = entry.shared.clone();
    let (path, name) = (entry.path.clone(), entry.name.clone());
    let mut task = match Task::open(shared.clone(), path, name, &state).await {
        Ok(task) => task,
        Err(error) => {
            // Whoever comes after this tries again.
            drop(entry);
            state.send_replace(State::Failed(error));
            return;
        }
    };

    let options = &shared.options;
    let mut last_used = Instant::now();
    let mut polls = interval_at(last_used + options.poll_interval, options.poll_interval);
    polls.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        select! {
            biased;
            _ = polls.tick() => {
                if is_used(&task.state) {
                    last_used = Instant::now();
                } else if last_used.elapsed() >= options.idle_time
                    && works.is_empty()
                    && task.editing.as_ref().is_none_or(Editing::can_close)
                    && entry.leave(&task.state)
                {
                    return;
                }
                task.poll().await;
            }
            Some(work) = works.recv() => {
                let mut batch = vec![work];
                while batch.len() < MAX_BATCH && let Ok(work) = works.try_recv() {
                    batch.push(work);
                }
                task.carry_out(batch).await;
            }
        }
    }
}

impl Task {
    /// Loads the project for the first time, with what was not saved when it was last open.
    async fn open(
        shared: Arc<Shared>,
        path: String,
        name: Option<Arc<str>>,
        state: &watch::Sender<State>,
    ) -> Result<Self, ApiError> {
        let storage = shared.storage(&path);
        let turn = shared.loading.acquire().await;
        let mut recovered = None;
        if let Some(store) = &shared.options.editing {
            let mut recovery = store.project(&path);
            let (unsaved, recovery) = compute(move || (recovery.read(), recovery)).await?;
            let unsaved = unsaved.map_err(|error| {
                let name = recovery.name();
                let message = format!("the changes in {name} that are not saved: {error}");
                ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, message)
            })?;
            recovered = Some((unsaved, recovery));
        }

        // Only the path says that these changes are of this project, and another one can be there
        // by now. So they only go on as they are if they were made to the files that are there.
        let mut set_aside = EditedFiles::new();
        if let Some((unsaved, _)) = &mut recovered
            && is_of_others(&storage, &unsaved.files).await?
        {
            set_aside = take(&mut unsaved.files);
        }

        let mut board = None;
        let edited = recovered.as_ref().map(|(unsaved, _)| &unsaved.files);
        let limits = &shared.options.limits;
        let (files, loaded, error) =
            load_unsaved(&storage, &path, limits, &mut board, edited).await?;

        let mut editing = None;
        if let (Some(source), Some((unsaved, recovery))) = (loaded.source, recovered) {
            editing = Some(Editing::new(recovery, unsaved, set_aside, source, &files));
        }
        let library_problem = loaded.library_problem;
        let libraries = library_problem.as_deref();
        let status = status_of(&storage, error.as_deref(), libraries, editing.as_ref(), &files);
        let (view, instance) = (loaded.view.with_status(status), random_uuid()?);
        let max_info = limits.info_bytes;
        let (of, called) = (path.clone(), name.clone());
        let latest = move || {
            Revision::new(LiveProject::new(instance, view), &of, called.as_deref(), max_info)
        };
        let latest = Arc::new(compute(latest).await??);
        // All of this takes time and memory.
        drop(turn);

        let mut task = Self {
            shared: shared.clone(),
            path,
            name,
            storage,
            state: state.clone(),
            latest,
            board,
            files,
            read: loaded.read,
            changed: None,
            try_again: false,
            is_outdated: error.is_some(),
            error,
            library_problem,
            editing,
        };
        task.share();
        task.keep_unsaved().await;
        Ok(task)
    }

    async fn load(&mut self, edited: Option<&EditedFiles>) -> (Files, Result<Loaded, ApiError>) {
        let limits = &self.shared.options.limits;
        load(&self.storage, &self.path, limits, &mut self.board, edited).await
    }

    /// Looks for changes that others made to the files, and loads the project again once they are
    /// done.
    async fn poll(&mut self) {
        let shared = self.shared.clone();
        let wait = shared.options.poll_interval * 10;
        if !self.editing.as_ref().is_some_and(|editing| editing.has_to_wait(wait)) {
            // It may work by now.
            self.keep_unsaved().await;
        }

        let now = match self.files.now(&self.storage).await {
            Ok(now) => now,
            Err(error) => {
                // This can be so for all projects at once, and each makes a new description.
                let _turn = shared.loading.acquire().await;
                (self.changed, self.try_again) = (None, true);
                return self.fail(error).await;
            }
        };
        if now == self.files && !self.try_again {
            self.changed = None;
            return;
        }
        // Others may still be writing.
        if self.changed.as_ref() != Some(&now) {
            self.changed = Some(now);
            return;
        }

        // Until it is compared with the last revision, which takes time as well.
        let _turn = shared.loading.acquire().await;
        // That can take long, and somebody may be writing again by now. If the files cannot be
        // looked at, loading them says why.
        if let Ok(later) = self.files.now(&self.storage).await
            && later != now
        {
            self.changed = Some(later);
            return;
        }
        self.reload(&now).await;
    }

    /// Loads the project again, with what is not saved. If it has files that `expected` does not,
    /// others may still be writing them, so it is loaded again once all are as they were read.
    async fn reload(&mut self, expected: &Files) {
        let edited = self.editing.as_ref().map(|editing| editing.edited().clone());
        let (files, loaded) = self.load(edited.as_ref()).await;
        self.try_again = loaded.as_ref().is_err_and(ApiError::is_temporary);
        if !self.try_again {
            // Otherwise, it may not have looked at all of them.
            self.files = files;
        }
        if !self.try_again && !self.files.are_among(expected) {
            (self.changed, self.try_again) = (Some(self.files.clone()), true);
            return;
        }
        self.changed = None;
        let shown = match loaded {
            Ok(loaded) => self.show(loaded, false).await,
            Err(error) => Err(error),
        };
        if let Err(error) = shown {
            self.fail(error).await;
        }
        self.keep_unsaved().await;
    }

    /// Shows the project as it was just loaded.
    ///
    /// Refuses it if a file could be read before but no longer can. Otherwise, its drawings would
    /// be empty until somebody repairs it.
    async fn show(&mut self, loaded: Loaded, is_discarded: bool) -> Result<(), ApiError> {
        let Loaded { view, read, broken, library_problem, source } = loaded;
        if let Some((_, problem)) = broken.iter().find(|(file, _)| self.read.contains(*file)) {
            return Err(ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, problem));
        }
        if let (Some(editing), Some(source)) = (&mut self.editing, source) {
            // If it is out of date, it may not be what the changes are for.
            if is_discarded || self.is_outdated {
                editing.replace(source, &self.files);
            } else {
                editing.update(source, &self.files, &table_path(&self.path));
            }
        }
        let libraries = replace(&mut self.library_problem, library_problem);
        let before = (self.error.take(), self.is_outdated, libraries);
        self.is_outdated = false;
        if let Err(error) = self.publish(Some(view)).await {
            (self.error, self.is_outdated, self.library_problem) = before;
            return Err(error);
        }
        // The drawings can be the same even if something else is not.
        self.share();
        // As long as projects are refused, viewers see the last one that was not, so what could be
        // read stays that.
        self.read = read;
        Ok(())
    }

    /// Says why the project could not be loaded again.
    async fn fail(&mut self, error: ApiError) {
        self.is_outdated |= !error.is_temporary();
        self.error = Some(error.message);
        // Without a view, this always works.
        let _ = self.publish(None).await;
    }

    /// Makes a revision with `view`, or with what was drawn last, if there is anything new.
    async fn publish(&mut self, view: Option<View>) -> Result<(), ApiError> {
        if let Some(next) = self.next_revision(view).await? {
            self.send(next);
        }
        Ok(())
    }

    async fn next_revision(&self, view: Option<View>) -> Result<Option<Revision>, ApiError> {
        let (error, libraries) = (self.error.as_deref(), self.library_problem.as_deref());
        let status = status_of(&self.storage, error, libraries, self.editing.as_ref(), &self.files);
        // Without a view, this is only longer than that of the last revision by the status, which
        // is short.
        let max_info =
            if view.is_some() { self.shared.options.limits.info_bytes } else { usize::MAX };
        let (latest, path, name) = (self.latest.clone(), self.path.clone(), self.name.clone());
        compute(move || {
            let next = match view {
                Some(view) => latest.live.updated(view.with_status(status)),
                None => latest.live.with_status(status),
            };
            next.map(|next| Revision::new(next, &path, name.as_deref(), max_info)).transpose()
        })
        .await?
    }

    fn send(&mut self, next: Revision) {
        self.latest = Arc::new(next);
        self.share();
    }

    /// Lets others see what there is now.
    fn share(&self) {
        let document = self.editing.as_ref().map(Editing::document);
        self.state.send_replace(State::Open(self.latest.clone(), document));
    }

    fn revision(&self) -> u64 {
        self.latest.live.position().revision
    }

    /// Writes what is not saved to where it is found again if the server stops, unless it is there
    /// already.
    async fn write_recovery(&mut self) {
        let Some(editing) = &mut self.editing else { return };
        let Some((mut recovery, unsaved)) = editing.start_writing() else { return };
        match compute(move || (recovery.write(&unsaved).err(), recovery)).await {
            Ok((error, recovery)) => {
                editing.written(Some(recovery), error.map(|error| error.to_string()));
            }
            Err(error) => editing.written(None, Some(error.message)),
        }
    }

    /// The same, and says so if it did not work, or does again.
    async fn keep_unsaved(&mut self) {
        self.write_recovery().await;
        let _ = self.publish(None).await;
    }

    /// Does what viewers ask for, in this order, and answers them.
    async fn carry_out(&mut self, works: Vec<Work>) {
        let mut edits = Vec::new();
        for work in works {
            if let Action::Edit(_) = work.action {
                edits.push(work);
                continue;
            }
            self.edit(take(&mut edits)).await;
            let result = if self.is_done(&work) {
                Ok(())
            } else {
                match &work.action {
                    Action::Save { overwrite } => self.save(work.id, overwrite).await,
                    Action::Discard => self.discard(work.id).await,
                    Action::Restore => self.restore(work.id).await,
                    Action::Edit(_) => unreachable!("these are carried out together"),
                }
            };
            work.answer(result.map(|()| self.revision()));
        }
        self.edit(edits).await;
    }

    fn is_done(&self, work: &Work) -> bool {
        self.editing.as_ref().is_some_and(|editing| editing.is_done(work.id))
    }

    /// Edits the project. What is not saved is where it can be found again before anybody hears
    /// that it is done.
    async fn edit(&mut self, works: Vec<Work>) {
        let (done, works): (Vec<_>, Vec<_>) =
            works.into_iter().partition(|work| self.is_done(work));
        for work in done {
            work.answer(Ok(self.revision()));
        }
        if works.is_empty() {
            return;
        }

        let shared = self.shared.clone();
        let _turn = shared.editing.acquire().await;
        // Mostly, all go together, so that the project is only drawn once.
        if let Err(error) = self.edit_at_once(&works).await {
            if let [work] = &works[..] {
                return work.answer(Err(error));
            }
            // One that is not possible does not keep others from being carried out.
            for work in works {
                if let Err(error) = self.edit_at_once(std::slice::from_ref(&work)).await {
                    work.answer(Err(error));
                }
            }
        }
    }

    /// Carries out edits and answers them, or fails without any change.
    async fn edit_at_once(&mut self, works: &[Work]) -> Result<(), String> {
        let Some(editing) = &self.editing else { return Err("this cannot be edited".into()) };
        if !editing.set_aside().is_empty() {
            // Otherwise, there would be two sets of changes, and no way to have both.
            return Err("nothing can be changed until the changes that were set aside are \
                        restored or discarded"
                .into());
        }
        if self.is_outdated {
            let error = self.error.as_deref().unwrap_or_default();
            return Err(format!(
                "nothing can be changed until the project can be loaded again: {error}"
            ));
        }
        let limits = self.shared.options.limits;
        let request = |work: &Work| match &work.action {
            Action::Edit(command) => {
                Some(Request { id: work.id, author: work.author, command: command.clone() })
            }
            _ => None,
        };
        let requests: Vec<_> = works.iter().filter_map(request).collect();
        let batch = editing.start();
        let worked = move || batch.work(&requests, limits.project_bytes, &design_options(&limits));
        let worked = compute(worked).await.flatten().map_err(|error| error.message)?;

        let Some(editing) = &mut self.editing else { return Ok(()) };
        let before = editing.now();
        let Worked { document, sizes, outcomes, texts, view } = worked;
        let is_outdated = editing.finish(document, sizes, texts, &self.files);
        let done = works.iter().zip(&outcomes).filter(|(_, outcome)| outcome.is_ok());
        editing.remember(done.map(|(work, _)| work.id));
        if view.is_some() {
            match self.next_revision(view).await {
                Ok(next) => {
                    self.write_recovery().await;
                    match next {
                        Some(next) => self.send(next),
                        // Such as if it is about a field that is hidden.
                        None => self.share(),
                    }
                }
                Err(error) => {
                    if let Some(editing) = &mut self.editing {
                        editing.go_back(before);
                    }
                    return Err(error.message);
                }
            }
        }
        self.try_again |= is_outdated;
        // Also if nothing has changed, since then it is still known that these were done.
        self.keep_unsaved().await;
        for (work, outcome) in works.iter().zip(outcomes) {
            work.answer(outcome.map(|()| self.revision()));
        }
        Ok(())
    }

    /// Writes what is not saved to the storage.
    async fn save(&mut self, id: Uuid, overwrite: &[String]) -> Result<(), String> {
        let storage = &self.storage;
        // Viewers name files from the directory of the project.
        let directory = &directory_of(&self.path).to_owned();
        let overwrite: BTreeSet<String> =
            overwrite.iter().filter_map(|name| file_path(directory, name)).collect();
        let Some(editing) = &self.editing else { return Err("this cannot be saved".into()) };
        let edited = editing.edited().clone();
        // Files can belong together: in old projects, the root has the references of all symbols
        // until all files are saved. So the others are not saved either.
        if let Some(error) = edited.keys().find_map(|path| storage.check(path).err()) {
            return Err(format!(
                "nothing was saved: {error}. Discard the changes, or ask whoever runs the server to \
                 allow it"
            ));
        }
        let document = editing.document();
        let order = document.project().save_order(edited.keys().map(String::as_str));
        let mut conflicts = Vec::new();
        let mut writes = Vec::new();
        for (path, file) in order.into_iter().filter_map(|path| edited.get_key_value(path)) {
            let now = version(storage, path).await.map_err(|error| error.to_string())?;
            let is_known = now == Ok(file.base.clone())
                // Only what the user could know of is overwritten.
                || overwrite.contains(path) && self.files.has(path, &now);
            match now {
                Ok(version) if is_known => writes.push((path, &file.text, version)),
                _ => conflicts.push(file_name(directory, path)),
            }
        }
        if !conflicts.is_empty() {
            let conflicts = conflicts.join(", ");
            return Err(format!("somebody else has changed these files: {conflicts}"));
        }

        let (mut written, mut errors) = (Vec::new(), Vec::new());
        // Whether the files belong together, which matters once one of them is not saved.
        let mut is_together = None;
        let mut writes = writes.into_iter();
        while let Some((path, text, was)) = writes.next() {
            match self.storage.write(path, text.as_bytes().to_vec(), was.as_ref()).await {
                Ok(Written::Done(version)) => {
                    self.files.set(path, Ok(Some(version)));
                    written.push(path);
                    continue;
                }
                Ok(Written::Changed) => {
                    let name = file_name(directory, path);
                    errors.push(format!("somebody else has just changed {name}"));
                }
                Err(error) => errors.push(error.to_string()),
            }
            // The project file only has changes if the project had to be saved as a whole when it
            // was edited, whatever others have made of it since.
            let together = match is_together {
                Some(together) => together,
                None => edited.contains_key(&self.path) || self.is_stored_as_a_whole().await,
            };
            is_together = Some(together);
            // What is stored of the others may have something that was to move to this file.
            if together && writes.len() > 0 {
                errors.push(
                    "The rest was not tried, since files can depend on each other in projects from \
                     old versions of KiCad"
                        .into(),
                );
                break;
            }
        }
        let is_together = is_together == Some(true);
        if let Some(editing) = &mut self.editing {
            for path in &written {
                if is_together {
                    // The others may need what has moved to these. Until they are saved too, it
                    // is a conflict if somebody else changes one of these.
                    editing.saved_in_part(path, &self.files);
                } else {
                    editing.saved(path, &self.files);
                }
            }
        }
        if is_together && !written.is_empty() {
            errors.push(
                "The files of a project from an old version of KiCad only count as saved once all \
                 of them are, so these are saved again with the rest"
                    .into(),
            );
        }
        let saved = written.len();
        let result = if errors.is_empty() {
            // If this is sent again, others may have changed the same files again.
            if let Some(editing) = &mut self.editing {
                editing.remember([id]);
            }
            Ok(())
        } else {
            Err(format!("{saved} of {} files were saved. {}", edited.len(), errors.join(". ")))
        };
        // Without what was not saved, it may be possible to load the project again.
        (self.changed, self.try_again) = (None, self.try_again || self.is_outdated);
        self.keep_unsaved().await;
        result
    }

    /// Whether the files in the storage can only be saved together (see
    /// [`is_saved_as_a_whole`](cva_kicad_project::Project::is_saved_as_a_whole)). If the project
    /// cannot be loaded, this is taken to be so. It stays so until the last of them is saved, while
    /// the project with what is not saved counts as new after the first edit.
    async fn is_stored_as_a_whole(&mut self) -> bool {
        let shared = self.shared.clone();
        let _turn = shared.loading.acquire().await;
        let (_, loaded) = self.load(Some(&EditedFiles::new())).await;
        loaded.map_or(true, |loaded| loaded.source.is_none_or(|source| source.is_whole))
    }

    /// Loads the project as it is stored, without what is not saved or set aside.
    async fn discard(&mut self, id: Uuid) -> Result<(), String> {
        let shared = self.shared.clone();
        let _turn = shared.loading.acquire().await;
        let Some(editing) = &mut self.editing else { return Err("this cannot be edited".into()) };
        let before = editing.now();
        editing.clear_set_aside();
        let (files, loaded) = self.load(Some(&EditedFiles::new())).await;
        let loaded = match loaded {
            Ok(loaded) => loaded,
            Err(error) => {
                if let Some(editing) = &mut self.editing {
                    editing.go_back(before);
                }
                return Err(error.message);
            }
        };
        let files = replace(&mut self.files, files);
        let shown = self.show(loaded, true).await;
        let Some(editing) = &mut self.editing else { return Ok(()) };
        if let Err(error) = shown {
            self.files = files;
            editing.go_back(before);
            return Err(error.message);
        }
        // To discard what others did since would be another command.
        editing.remember([id]);
        (self.changed, self.try_again) = (None, false);
        self.keep_unsaved().await;
        Ok(())
    }

    /// Goes on with the changes that were set aside, as changes to this project that are not
    /// saved. Where the files are others than those that they were made to, these are conflicts.
    async fn restore(&mut self, id: Uuid) -> Result<(), String> {
        let shared = self.shared.clone();
        let _turn = shared.loading.acquire().await;
        let Some(editing) = &mut self.editing else { return Err("this cannot be edited".into()) };
        let (before, set_aside) = (editing.now(), editing.set_aside().clone());
        if set_aside.is_empty() {
            // Somebody else may have just answered.
            return Err("no changes are set aside any longer".into());
        }
        editing.clear_set_aside();
        let limits = &shared.options.limits;
        let (storage, board) = (&self.storage, &mut self.board);
        let loaded = load_unsaved(storage, &self.path, limits, board, Some(&set_aside)).await;
        let shown = match loaded {
            Ok((files, loaded, error)) => {
                let files = replace(&mut self.files, files);
                match self.show(loaded, true).await {
                    Ok(()) => Ok(error),
                    Err(error) => {
                        self.files = files;
                        Err(error)
                    }
                }
            }
            Err(error) => Err(error),
        };
        let Some(editing) = &mut self.editing else { return Ok(()) };
        let error = match shown {
            Ok(error) => error,
            Err(error) => {
                // They stay set aside, so that nothing is lost.
                editing.go_back(before);
                return Err(error.message);
            }
        };
        editing.remember([id]);
        // As when a project is opened that cannot be loaded with what is not saved.
        (self.is_outdated, self.error) = (error.is_some(), error);
        (self.changed, self.try_again) = (None, false);
        self.keep_unsaved().await;
        Ok(())
    }
}

/// Whether what is not saved was made to other files than those that are stored now. It may be of
/// another project then, which is where this one was.
///
/// A file that is stored as it would be saved is not another one: the server stopped after it had
/// saved the file, and before it could take note of that.
async fn is_of_others(storage: &ProjectStorage, edited: &EditedFiles) -> Result<bool, ApiError> {
    for (path, file) in edited {
        // What the project cannot use any longer is not read, so it does not tell.
        if storage.check(path).is_ok()
            && version(storage, path).await? != Ok(file.base.clone())
            && !is_stored(storage, path, &file.text).await?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Loads a project with `edited`, which was not saved when it was last open.
///
/// If it cannot be loaded because of that, it is loaded without, and comes with why. Somebody has
/// to see the project to decide whether to save the changes anyway or to discard them.
async fn load_unsaved(
    storage: &ProjectStorage,
    path: &str,
    limits: &Limits,
    board: &mut Option<LoadedBoard>,
    edited: Option<&EditedFiles>,
) -> Result<(Files, Loaded, Option<String>), ApiError> {
    let (mut files, mut loaded) = load(storage, path, limits, board, edited).await;
    let mut error = None;
    if let (Err(failed), Some(edited)) = (&loaded, edited)
        && !edited.is_empty()
        && !failed.is_temporary()
    {
        let failed = format!("with the changes that are not saved: {}", failed.message);
        let without = Some(&EditedFiles::new());
        (files, loaded) = load(storage, path, limits, board, without).await;
        if let Ok(Loaded { source: Some(source), .. }) = &mut loaded {
            source.edited = edited.clone();
            for path in edited.keys() {
                if !files.contains(path) {
                    files.set(path, version(storage, path).await?);
                }
            }
            error = Some(failed);
        }
    }
    Ok((files, loaded?, error))
}

/// What there is to say about a project besides what is in its files.
fn status_of(
    storage: &ProjectStorage,
    error: Option<&str>,
    library_problem: Option<&str>,
    editing: Option<&Editing>,
    files: &Files,
) -> Status {
    let mut status = Status { error: error.map(str::to_owned), ..Status::default() };
    if let Some(editing) = editing {
        status.problems =
            [editing.problem(), library_problem].into_iter().flatten().map(str::to_owned).collect();
        status.unsaved = editing.edited().keys().cloned().collect();
        // Nobody has changed those that the project cannot use, and they cannot be overwritten.
        let conflicts = editing.conflicts(files).filter(|path| storage.check(path).is_ok());
        status.conflicts = conflicts.cloned().collect();
        status.set_aside = editing.set_aside().keys().cloned().collect();
    }
    status
}
