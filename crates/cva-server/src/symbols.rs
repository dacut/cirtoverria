//! Symbol libraries: what somebody can place on a sheet.
//!
//! A project has those in its `sym-lib-table` that are stored next to it, and all projects have
//! those in the server's directory. As in KiCad, a library of the project hides another one with
//! the same name. Unless [files are shared](ServerOptions::share_files), those outside of the
//! project's directory are left out.

use {
    crate::{
        ServerOptions,
        error::ApiError,
        load::compute,
        project_storage::{OUTSIDE, ProjectStorage},
    },
    axum::http::StatusCode,
    cva_kicad_lib_table::{LibTable, LibTableKind},
    cva_kicad_project::{FileError, FileErrorKind, into_text, resolve_path},
    cva_kicad_symbol::{Symbol, SymbolLib},
    cva_kicad_symbol_search::{Index, search},
    cva_protocol::SymbolInfo,
    cva_storage::{Storage, Version, check_path},
    std::{
        collections::{BTreeSet, HashMap, HashSet, VecDeque},
        fs, io,
        path::{Path, PathBuf},
        sync::Arc,
        time::SystemTime,
    },
    tokio::sync::Mutex,
};

/// How many symbols a search finds at most.
const MAX_FOUND: usize = 100;

/// How many libraries of a project are looked at.
const MAX_LIBRARIES: usize = 1_000;

/// The most bytes in the table of a project's libraries.
pub(crate) const MAX_TABLE_BYTES: usize = 1 << 20;

/// For how many projects it is known what is in their libraries.
const MAX_PROJECTS: usize = 8;

/// How many definitions are kept for when somebody places the same symbol again.
const MAX_DEFINITIONS: usize = 64;

/// How many different symbols one command can add. Each can be in a large library of its own.
const MAX_WANTED: usize = 16;

/// What libraries call their files.
const EXTENSION: &str = "kicad_sym";

/// The definitions of symbols by library and name, each flat and named `library:name`.
pub(crate) type Definitions = HashMap<(String, String), Arc<Symbol>>;

/// The libraries for all projects.
#[derive(Clone)]
pub(crate) struct Symbols(Arc<Shared>);

struct Shared {
    storage: Arc<dyn Storage>,
    share_files: bool,

    /// Where the libraries are that all projects have.
    directory: Option<PathBuf>,

    /// The most bytes in one of these, and in all those of a project.
    max_bytes: usize,

    /// Reading libraries can take a lot of memory, so only one is read at a time.
    kept: Arc<Mutex<Kept>>,
}

/// What is known of libraries, as long as their files stay the same.
#[derive(Default)]
struct Kept {
    shared: Vec<Indexed>,

    /// By the path of the project, the last that was used at the end.
    projects: VecDeque<(String, Vec<Indexed>)>,

    /// The last that was used is at the end.
    definitions: VecDeque<(Library, String, Arc<Symbol>)>,
}

struct Indexed {
    library: Library,

    /// How many bytes the file has, or `None` if it could not be read, which may work the next
    /// time.
    bytes: Option<usize>,

    /// This is empty if the library could not be read, or if there is something else in the file.
    index: Arc<Index>,
}

/// A library as it is at some time.
#[derive(Clone, Debug, PartialEq)]
struct Library {
    name: String,
    place: Place,
}

#[derive(Clone, Debug, PartialEq)]
enum Place {
    /// A file in the server's directory.
    Shared { path: PathBuf, modified: Option<SystemTime>, bytes: u64 },

    /// A file of a project.
    Stored { path: String, version: Version },
}

/// The libraries of a project.
struct Libraries {
    /// Those that are there, its own first.
    usable: Vec<Library>,

    /// The names of those that it [cannot use](OUTSIDE), whether they are there or not.
    outside: Vec<String>,
}

/// What a project has in the table of its libraries.
pub(crate) struct Table {
    /// The names and paths of those that it can use, whether they are there or not.
    usable: Vec<(String, String)>,

    /// The names of those that it [cannot use](OUTSIDE).
    pub(crate) outside: Vec<String>,
}

impl Symbols {
    pub(crate) fn new(storage: Arc<dyn Storage>, options: &ServerOptions) -> Self {
        Self(Arc::new(Shared {
            storage,
            share_files: options.share_files,
            directory: options.symbols.clone(),
            max_bytes: options.limits.symbol_bytes,
            kept: Arc::default(),
        }))
    }

    /// Reads the server's own libraries, so that nobody has to wait for that later.
    pub(crate) async fn prepare(&self) {
        // If this fails, it does so again for whoever asks.
        let _ = self.indexes("").await;
    }

    /// The best symbols for what somebody typed, in the libraries of the project at `project`.
    pub(crate) async fn search(
        &self,
        project: &str,
        text: String,
    ) -> Result<Vec<SymbolInfo>, ApiError> {
        let indexes = self.indexes(project).await?;
        let find = move || {
            let found = search(indexes.iter().map(|index| &**index), &text, MAX_FOUND);
            let info = |entry: &cva_kicad_symbol_search::Entry| SymbolInfo {
                library: entry.library.clone(),
                name: entry.name.clone(),
                description: entry.description.clone(),
                units: entry.units,
            };
            found.map(info).collect()
        };
        compute(find).await
    }

    /// The definitions of these symbols, given by library and name.
    pub(crate) async fn definitions(
        &self,
        project: &str,
        wanted: BTreeSet<(String, String)>,
    ) -> Result<Definitions, ApiError> {
        let mut found = HashMap::new();
        if wanted.is_empty() {
            return Ok(found);
        }
        if wanted.len() > MAX_WANTED {
            let message =
                format!("more than {MAX_WANTED} different symbols cannot be added at once");
            return Err(ApiError::new(StatusCode::BAD_REQUEST, message));
        }
        let storage = self.0.storage(project);
        let Libraries { usable, outside } = self.0.libraries(&storage, project).await?;
        for (library, name) in wanted {
            let Some(of) = usable.iter().find(|of| of.name == library) else {
                let message = if outside.contains(&library) {
                    format!("the library {library} is {OUTSIDE}")
                } else {
                    format!("there is no library {library}")
                };
                return Err(ApiError::new(StatusCode::NOT_FOUND, message));
            };
            let definition = self.definition(&storage, of, &name).await?;
            found.insert((library, name), definition);
        }
        Ok(found)
    }

    async fn definition(
        &self,
        storage: &ProjectStorage,
        library: &Library,
        name: &str,
    ) -> Result<Arc<Symbol>, ApiError> {
        let mut kept = self.0.kept.clone().lock_owned().await;
        let known = kept.definitions.iter().position(|(of, own, _)| of == library && own == name);
        if let Some(known) = known.and_then(|known| kept.definitions.remove(known)) {
            let definition = known.2.clone();
            kept.definitions.push_back(known);
            return Ok(definition);
        }
        let contents = self.0.read(storage, library, self.0.max_bytes).await?;
        let (library, name) = (library.clone(), name.to_owned());
        // This goes on if whoever asked is gone, so that no other starts before it is done.
        compute(move || {
            let symbols = parse(&library, contents)?;
            let symbol = symbols.symbol(&name).and_then(|symbol| symbols.flatten(symbol));
            let Some(symbol) = symbol else {
                let message = format!("there is no symbol {name} in the library {}", library.name);
                return Err(ApiError::new(StatusCode::NOT_FOUND, message));
            };
            let definition =
                Arc::new(Symbol { name: format!("{}:{name}", library.name), ..symbol });
            if kept.definitions.len() == MAX_DEFINITIONS {
                kept.definitions.pop_front();
            }
            kept.definitions.push_back((library, name, definition.clone()));
            Ok(definition)
        })
        .await?
    }

    /// What is in all libraries of a project, its own first.
    async fn indexes(&self, project: &str) -> Result<Vec<Arc<Index>>, ApiError> {
        let (shared, project) = (self.0.clone(), project.to_owned());
        // In a task of its own, this goes on if whoever asked gives up. Others need it as well.
        let look = tokio::spawn(async move {
            let mut kept = shared.kept.clone().lock_owned().await;
            let storage = shared.storage(&project);
            let libraries = shared.libraries(&storage, &project).await?.usable;
            let is_own = |library: &Library| matches!(library.place, Place::Stored { .. });
            let (own, others): (Vec<_>, Vec<_>) = libraries.into_iter().partition(is_own);

            // Libraries that others hide are left out here, but still there for other projects.
            let hidden = std::mem::take(&mut kept.shared);
            let (others, rest) = shared.index(&storage, others, hidden, None).await?;
            let mut indexes: Vec<Arc<Index>> = Vec::new();
            let old = kept.projects.iter().position(|(path, _)| *path == project);
            let old = old.and_then(|old| kept.projects.remove(old));
            let old = old.map_or_else(Vec::new, |(_, old)| old);
            let own = shared.index(&storage, own, old, Some(shared.max_bytes)).await;
            let shown = others.iter().map(|indexed| indexed.index.clone()).collect::<Vec<_>>();
            kept.shared = others;
            kept.shared.extend(rest.into_iter().filter(Indexed::is_there));
            let (own, _) = own?;
            indexes.extend(own.iter().map(|indexed| indexed.index.clone()));
            indexes.extend(shown);
            if !own.is_empty() {
                if kept.projects.len() == MAX_PROJECTS {
                    kept.projects.pop_front();
                }
                kept.projects.push_back((project, own));
            }
            Ok(indexes)
        });
        look.await.unwrap_or_else(|_| {
            let message = "the server failed to look through the libraries";
            Err(ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, message))
        })
    }
}

impl Indexed {
    /// Whether the file is still as it was, for one in the server's directory.
    fn is_there(&self) -> bool {
        match &self.library.place {
            Place::Shared { path, .. } => {
                shared_place(path).is_ok_and(|now| now == self.library.place)
            }
            Place::Stored { .. } => false,
        }
    }
}

impl Shared {
    /// The files that the project at `path` can use.
    fn storage(&self, path: &str) -> ProjectStorage {
        ProjectStorage::new(self.storage.clone(), path, self.share_files)
    }

    /// The libraries of a project as they are now. For no project, the path is empty.
    async fn libraries(
        &self,
        storage: &ProjectStorage,
        project: &str,
    ) -> Result<Libraries, ApiError> {
        let (mut libraries, mut outside) = (Vec::new(), Vec::new());
        if !project.is_empty() {
            let table = match storage.read(&table_path(project), MAX_TABLE_BYTES).await {
                Ok(file) => file.map(|file| file.contents),
                Err(error) if error.kind == FileErrorKind::Unavailable => return Err(error.into()),
                Err(_) => None,
            };
            let table = Table::parse(storage, project, table.unwrap_or_default());
            outside = table.outside;
            for (name, path) in table.usable {
                match storage.version(&path).await {
                    Ok(Some(version)) => {
                        libraries.push(Library { name, place: Place::Stored { path, version } });
                    }
                    Err(error) if error.kind == FileErrorKind::Unavailable => {
                        return Err(error.into());
                    }
                    // Projects often name libraries that are gone, as they work without them.
                    Ok(None) | Err(_) => {}
                }
            }
        }
        if let Some(directory) = self.directory.clone() {
            let shared = compute(move || shared_libraries(&directory)).await?;
            let shared = shared.map_err(|error| {
                let message = format!("the server cannot read its symbol libraries: {error}");
                ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, message)
            })?;
            let own: HashSet<String> = libraries.iter().map(|of| of.name.clone()).collect();
            libraries.extend(shared.into_iter().filter(|library| !own.contains(&library.name)));
        }
        Ok(Libraries { usable: libraries, outside })
    }

    /// Finds out what is in some libraries. `old` are those that are known, of which this gives
    /// back those that it did not use. All together, these can have at most `max_bytes`, and those
    /// after that are empty.
    async fn index(
        &self,
        storage: &ProjectStorage,
        libraries: Vec<Library>,
        old: Vec<Indexed>,
        max_bytes: Option<usize>,
    ) -> Result<(Vec<Indexed>, Vec<Indexed>), ApiError> {
        let mut old: HashMap<String, Indexed> =
            old.into_iter().map(|indexed| (indexed.library.name.clone(), indexed)).collect();
        let mut left = max_bytes;
        let mut all = Vec::new();
        for library in libraries {
            let known = old.remove(&library.name).filter(|known| known.library == library);
            let known = known.filter(|known| {
                known.bytes.is_some_and(|bytes| left.is_none_or(|left| bytes <= left))
            });
            let indexed = match known {
                Some(known) => known,
                None => {
                    let contents =
                        match self.read(storage, &library, left.unwrap_or(self.max_bytes)).await {
                            Err(error) if error.is_temporary() => return Err(error),
                            contents => contents.ok(),
                        };
                    let bytes = contents.as_ref().map(Vec::len);
                    compute(move || {
                        let index = parse(&library, contents.unwrap_or_default());
                        let index = index.map(|symbols| Index::new(&library.name, &symbols));
                        Indexed { library, bytes, index: index.unwrap_or_default().into() }
                    })
                    .await?
                }
            };
            left = left.map(|left| left - indexed.bytes.unwrap_or(0));
            all.push(indexed);
        }
        Ok((all, old.into_values().collect()))
    }

    async fn read(
        &self,
        storage: &ProjectStorage,
        library: &Library,
        max_bytes: usize,
    ) -> Result<Vec<u8>, ApiError> {
        match &library.place {
            Place::Stored { path, .. } => {
                let file = storage.read(path, max_bytes).await?;
                let gone = || {
                    let message = format!("the library {} is gone", library.name);
                    ApiError::new(StatusCode::NOT_FOUND, message)
                };
                Ok(file.ok_or_else(gone)?.contents)
            }
            Place::Shared { path, bytes, .. } => {
                if *bytes > max_bytes as u64 {
                    let message = format!("the library {} is too large", library.name);
                    return Err(ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, message));
                }
                let (name, path) = (library.name.clone(), path.clone());
                compute(move || {
                    fs::read(path).map_err(|error| {
                        let message = format!("the library {name} cannot be read: {error}");
                        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, message)
                    })
                })
                .await?
            }
        }
    }
}

/// Where the table of a project's libraries is.
pub(crate) fn table_path(project: &str) -> String {
    resolve_path(directory(project), LibTableKind::Symbol.file_name())
}

fn directory(project: &str) -> &str {
    project.rsplit_once('/').map_or("", |(directory, _)| directory)
}

impl Table {
    /// Reads the table of the project at `project`. One that is broken has nothing, as that does
    /// not keep anybody from using the server's libraries.
    pub(crate) fn parse(storage: &ProjectStorage, project: &str, contents: Vec<u8>) -> Self {
        let text = into_text(project, contents).ok();
        let table = text.and_then(|text| LibTable::parse(&text).ok());
        let rows = table.into_iter().flat_map(|table| table.rows);
        let stored = rows.filter_map(|row| {
            if row.disabled || row.library_type != "KiCad" {
                return None;
            }
            let file = row.uri.strip_prefix("${KIPRJMOD}")?.trim_start_matches(['/', '\\']);
            let path = resolve_path(directory(project), file);
            let is_library = Path::new(&path).extension().is_some_and(|end| end == EXTENSION);
            is_library.then_some((row.name, path))
        });
        let (mut names, mut outside) = (HashSet::new(), HashSet::new());
        let mut table = Self { usable: Vec::new(), outside: Vec::new() };
        for (name, path) in stored.take(MAX_LIBRARIES) {
            match storage.check(&path) {
                Err(error) if error.kind == FileErrorKind::PermissionDenied => {
                    if outside.insert(name.clone()) {
                        table.outside.push(name);
                    }
                }
                // The first with a name counts.
                Ok(()) if check_path(&path).is_ok() && names.insert(name.clone()) => {
                    table.usable.push((name, path));
                }
                _ => {}
            }
        }
        // One with the same name is used in its place.
        table.outside.retain(|name| !names.contains(name));
        table
    }
}

fn parse(library: &Library, contents: Vec<u8>) -> Result<SymbolLib, ApiError> {
    let failed = |error: String| {
        let message = format!("the library {} cannot be read: {error}", library.name);
        ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, message)
    };
    let text = into_text(&library.name, contents);
    let text = text.map_err(|error: FileError| failed(error.to_string()))?;
    SymbolLib::parse_lenient(&text).map_err(|error| failed(error.to_string()))
}

/// The libraries in a directory, sorted by name.
fn shared_libraries(directory: &Path) -> io::Result<Vec<Library>> {
    let mut libraries = Vec::new();
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.extension().is_none_or(|end| end != EXTENSION) {
            continue;
        }
        let Some(name) = path.file_stem().and_then(|name| name.to_str()) else { continue };
        // It can be gone by now, or be a directory.
        if let Ok(place) = shared_place(&path) {
            libraries.push(Library { name: name.to_owned(), place });
        }
    }
    libraries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(libraries)
}

/// Fails for links, as if they were not there. Whoever can change this directory could still put
/// one there before the file is read, but only those who run the server should be able to.
fn shared_place(path: &Path) -> io::Result<Place> {
    let file = fs::symlink_metadata(path)?;
    if !file.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let (modified, bytes) = (file.modified().ok(), file.len());
    Ok(Place::Shared { path: path.to_owned(), modified, bytes })
}
