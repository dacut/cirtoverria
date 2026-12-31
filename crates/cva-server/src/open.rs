//! Open projects.

use {
    crate::{
        ServerOptions,
        api::project_info,
        error::ApiError,
        ids::directory_of,
        known::{Known, catalog_id, catalog_project, no_such_project},
        project_storage::ProjectStorage,
        task::{self, Work},
    },
    axum::{body::Bytes, http::StatusCode},
    cva_kicad_edit::Document,
    cva_live::LiveProject,
    cva_storage::{Storage, check_path, is_project},
    std::{
        collections::HashMap,
        sync::{Arc, Mutex, MutexGuard, PoisonError},
    },
    tokio::{
        sync::{
            Semaphore, SemaphorePermit,
            mpsc::{UnboundedSender, unbounded_channel},
            watch,
        },
        time::Instant,
    },
    uuid::Uuid,
};

/// The projects that are open. Each has a [task](task) that loads it, edits it, looks for changes
/// that others make, and closes it.
#[derive(Clone)]
pub(crate) struct Projects(Arc<Shared>);

pub(crate) struct Shared {
    storage: Arc<dyn Storage>,
    known: Known,
    pub(crate) options: ServerOptions,

    /// One for each project that can still be loaded at the same time.
    pub(crate) loading: Semaphore,

    /// One for each project that can still be edited at the same time.
    pub(crate) editing: Semaphore,

    open: Mutex<HashMap<String, Listed>>,
}

struct Listed {
    project: OpenProject,
    last_joined: Instant,

    /// The ID of the project in the catalog, if there is one.
    id: Option<Uuid>,
}

#[derive(Clone)]
pub(crate) enum State {
    Loading,

    /// The latest revision, and the project that can be edited, if so. That can change in ways that
    /// nobody sees in the drawings.
    Open(Arc<Revision>, Option<Arc<Document>>),

    Failed(ApiError),
}

/// A revision of an open project.
pub(crate) struct Revision {
    pub(crate) live: LiveProject,

    /// The [`ProjectInfo`](cva_protocol::ProjectInfo) as JSON, which is the same for all who ask.
    pub(crate) info: Bytes,
}

impl Revision {
    /// A revision of the project at `path`, which is called `name` if that is not the name of its
    /// project file. Fails if there is more to say about it than `max_bytes`.
    pub(crate) fn new(
        live: LiveProject,
        path: &str,
        name: Option<&str>,
        max_bytes: usize,
    ) -> Result<Self, ApiError> {
        Ok(Self { info: project_info(&live, directory_of(path), name, max_bytes)?, live })
    }
}

/// An open project, which stays open while this exists.
#[derive(Clone)]
pub(crate) struct OpenProject {
    path: Arc<str>,
    state: watch::Receiver<State>,
    works: UnboundedSender<Work>,
}

impl Projects {
    /// The projects that `known` says there are can be opened.
    pub(crate) fn new(storage: Arc<dyn Storage>, options: ServerOptions, known: Known) -> Self {
        let loading = Semaphore::new(options.limits.loading_projects);
        let editing = Semaphore::new(options.limits.editing_projects);
        let open = Mutex::default();
        Self(Arc::new(Shared { storage, known, options, loading, editing, open }))
    }

    /// Opens the project with this ID, or joins those who have it open.
    pub(crate) async fn open(&self, id: &str) -> Result<OpenProject, ApiError> {
        let mut project = match &self.0.known {
            Known::Listed(ids) => {
                // Only what the storage listed as a project has an ID, so nothing else can be
                // asked for.
                let path = ids.path(id).ok_or_else(no_such_project)?;
                self.join(&path, None, None)?
            }
            Known::Cataloged(catalog) => {
                let id = catalog_id(id).ok_or_else(no_such_project)?;
                match self.joined(id) {
                    Some(project) => project,
                    // The catalog is only asked when the project is not open.
                    None => {
                        let (path, name) =
                            catalog_project(&**catalog, &*self.0.storage, id).await?;
                        self.join(&path, Some(id), Some(name.into()))?
                    }
                }
            }
        };
        let closed = |_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "the project was closed");
        let loaded = project.state.wait_for(|state| !matches!(state, State::Loading)).await;
        if let State::Failed(error) = &*loaded.map_err(closed)? {
            return Err(error.clone());
        }
        Ok(project)
    }

    /// Waits for a turn to work on something that takes as much as an edit.
    pub(crate) async fn turn(&self) -> Option<SemaphorePermit<'_>> {
        self.0.editing.acquire().await.ok()
    }

    /// Gives the project with this ID in the catalog, which may still be loading, if it is open.
    fn joined(&self, id: Uuid) -> Option<OpenProject> {
        let mut open = self.0.open();
        let listed = open.values_mut().find(|listed| listed.id == Some(id))?;
        listed.last_joined = Instant::now();
        Some(listed.project.clone())
    }

    /// Gives the project at `path`, which may still be loading, after starting its task if there
    /// is none. `id` and `name` are those that it has in the catalog, if there is one.
    fn join(
        &self,
        path: &str,
        id: Option<Uuid>,
        name: Option<Arc<str>>,
    ) -> Result<OpenProject, ApiError> {
        // A storage should not list anything else. If it does, that is still not asked for.
        if check_path(path).is_err() || !is_project(path) {
            return Err(no_such_project());
        }
        let mut open = self.0.open();
        if let Some(listed) = open.get_mut(path) {
            listed.last_joined = Instant::now();
            return Ok(listed.project.clone());
        }
        if open.len() >= self.0.options.limits.open_projects {
            return Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "too many projects are open; try again later",
            ));
        }

        let (sender, state) = watch::channel(State::Loading);
        let (works, received) = unbounded_channel();
        let project = OpenProject { path: path.into(), state, works };
        let listed = Listed { project: project.clone(), last_joined: Instant::now(), id };
        open.insert(path.to_owned(), listed);
        let entry = Entry { shared: self.0.clone(), path: path.to_owned(), name, is_listed: true };
        tokio::spawn(task::run(entry, sender, received));
        Ok(project)
    }
}

impl Shared {
    /// The files that the project at `path` can use.
    pub(crate) fn storage(&self, path: &str) -> ProjectStorage {
        ProjectStorage::new(self.storage.clone(), path, self.options.share_files)
    }

    fn open(&self) -> MutexGuard<'_, HashMap<String, Listed>> {
        // Nothing can panic halfway through a change.
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The place of a project among those that are open, which it leaves when this is dropped.
pub(crate) struct Entry {
    pub(crate) shared: Arc<Shared>,
    pub(crate) path: String,

    /// What the project is called, if that is not the name of its project file.
    pub(crate) name: Option<Arc<str>>,

    /// Whether it has not left yet. After that, the place can be another's.
    is_listed: bool,
}

impl Drop for Entry {
    fn drop(&mut self) {
        if self.is_listed {
            self.shared.open().remove(&self.path);
        }
    }
}

impl Entry {
    /// Leaves, unless somebody has the project open or has opened it lately.
    pub(crate) fn leave(&mut self, state: &watch::Sender<State>) -> bool {
        let mut open = self.shared.open();
        // Nobody can join while the list is locked.
        let was_joined = open
            .get(&self.path)
            .is_some_and(|listed| listed.last_joined.elapsed() < self.shared.options.idle_time);
        if was_joined || is_used(state) {
            return false;
        }
        open.remove(&self.path);
        self.is_listed = false;
        true
    }
}

/// Whether anybody has a project open. One receiver is that in the list.
pub(crate) fn is_used(state: &watch::Sender<State>) -> bool {
    state.receiver_count() > 1
}

impl OpenProject {
    /// Where the project file is in the storage.
    pub(crate) fn path(&self) -> &str {
        &self.path
    }

    /// The latest revision that there is. It takes memory for as long as it is kept, so nobody
    /// should while waiting for something.
    pub(crate) fn latest(&mut self) -> Arc<Revision> {
        self.latest_with_document().0
    }

    /// The same, with the project that can be edited, if so.
    pub(crate) fn latest_with_document(&mut self) -> (Arc<Revision>, Option<Arc<Document>>) {
        match &*self.state.borrow_and_update() {
            State::Open(latest, document) => (latest.clone(), document.clone()),
            State::Loading | State::Failed(_) => unreachable!("a project that was open stays so"),
        }
    }

    /// Waits for a revision after the last one that this gave. Gives whether there will be more.
    pub(crate) async fn changed(&mut self) -> bool {
        self.state.changed().await.is_ok()
    }

    /// Hands over something to do. The answer comes later.
    pub(crate) fn send(&self, work: Work) {
        // The task ends only after all of these are gone.
        let _ = self.works.send(work);
    }
}
