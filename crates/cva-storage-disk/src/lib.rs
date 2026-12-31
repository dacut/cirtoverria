//! KiCad projects in a directory on a local disk, as a [`Storage`]. It has to be used from a Tokio
//! runtime.
//!
//! The directory and those in it are ordinary: KiCad can open the projects, and changes that KiCad
//! or others make show up as new [versions](Version) of the files.
//!
//! Symbolic links are treated as if they were not there, even those that lead to somewhere else in
//! the directory, and so are junctions on Windows. Only the directory itself can be reached through
//! one. So nothing outside of it can be read or written, and nothing has two paths because of a
//! link. This is also so if somebody puts a link in place of something while the server runs: each
//! step of a path is opened from the directory before it, and opening refuses links.
//!
//! On macOS, this needs the permission to list a directory, and not only the one to enter it. On
//! Windows, the directory cannot be on a network drive yet, and while the server looks at a
//! directory, others cannot rename it.
//!
//! Files are written beside the old ones, with names such as `.cirtoverria-0123456789abcdef.tmp`,
//! and then take their places. One can be left over if the computer stops meanwhile. The new file
//! has the permissions of the old one, but belongs to whoever runs the server. Changes that others
//! make are noticed up to the moment before the old file is replaced.

use {
    cap_fs_ext::{DirExt as _, FollowSymlinks, OpenOptionsFollowExt as _, OpenOptionsSyncExt as _},
    cap_std::{
        ambient_authority,
        fs::{Dir, Metadata, OpenOptions},
        time::SystemTime,
    },
    cva_kicad_project::{FileError, FileErrorKind},
    cva_storage::{
        BoxFuture, Storage, StoredFile, Version, Written, check_path, is_project, too_large,
    },
    std::{
        fs,
        hash::{BuildHasher as _, RandomState},
        io::{self, ErrorKind, Read as _, Write as _},
        path::{Component, Path, PathBuf, Prefix},
        sync::{Arc, Mutex, PoisonError},
        time::UNIX_EPOCH,
    },
    tokio::task::spawn_blocking,
};

/// How many files and directories to look at for projects, so that a directory that is much too
/// large, such as a whole disk, is an error and does not take forever.
const MAX_ENTRIES: usize = 500_000;

/// How often to read a file again that changes while it is read.
const MAX_TRIES: usize = 3;

/// Projects in a directory.
#[derive(Clone, Debug)]
pub struct DiskStorage {
    root: Arc<Root>,
}

/// The directory that a storage is.
#[derive(Debug)]
struct Root {
    /// Where it is, without symbolic links.
    path: PathBuf,

    /// What tells it from another directory in its place.
    id: Option<u64>,

    /// Held from checking the version of a file until it is replaced, so that of two that write
    /// over the same version, one finds it changed.
    replacing: Mutex<()>,
}

impl Root {
    fn new(path: &Path) -> io::Result<Self> {
        let path = fs::canonicalize(path)?;
        if is_on_network(&path) {
            let message = "directories on network drives cannot be used on Windows yet";
            return Err(io::Error::new(ErrorKind::Unsupported, message));
        }
        let id = directory_id(&open_root(&path)?.dir_metadata()?);
        Ok(Self { path, id, replacing: Mutex::new(()) })
    }

    /// Opens the directory, if it is still there. If it is not, such as when a disk was removed and
    /// only the empty directory where it was mounted is left, no file is known to be missing.
    /// `path` is what was looked for.
    ///
    /// It is not kept open, as its disk could not be removed then.
    fn open(&self, path: &str) -> Result<Dir, FileError> {
        let opened = open_root(&self.path).and_then(|root| Ok((root.dir_metadata()?, root)));
        let message = match opened {
            Ok((metadata, root)) if directory_id(&metadata) == self.id => return Ok(root),
            Ok(_) => "the directory of this storage was replaced".to_owned(),
            Err(error) => format!("the directory of this storage cannot be found: {error}"),
        };
        Err(FileError::new(path, FileErrorKind::Unavailable, message))
    }
}

/// Whether a path is one on a network drive on Windows. There, `cap-std` would look for what is in
/// it below the current directory, as it takes the beginning off such paths.
fn is_on_network(path: &Path) -> bool {
    match path.components().next() {
        Some(Component::Prefix(prefix)) => {
            matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..))
        }
        _ => false,
    }
}

fn open_root(path: &Path) -> io::Result<Dir> {
    Dir::open_ambient_dir(path, ambient_authority())
}

/// The number of a directory on its disk, on Unix. The number of the disk is left out, as it can be
/// another one when the same disk is mounted again, and the storage should work again then.
/// Elsewhere, nothing tells directories apart.
fn directory_id(metadata: &Metadata) -> Option<u64> {
    #[cfg(unix)]
    let id = Some(cap_std::fs::MetadataExt::ino(metadata));
    #[cfg(not(unix))]
    let id = {
        let _ = metadata;
        None
    };
    id
}

impl DiskStorage {
    /// The projects in the directory `root`, which has to exist. On Windows, it cannot be on a
    /// network drive. If it is removed or, on Unix, replaced by another, the storage is unavailable
    /// until it is back.
    pub fn new(root: impl AsRef<Path>) -> io::Result<Self> {
        Ok(Self { root: Root::new(root.as_ref())?.into() })
    }

    /// The directory, without symbolic links.
    pub fn root(&self) -> &Path {
        &self.root.path
    }

    /// Runs `work` where it can wait for the disk, if the directory is there. If it no longer is
    /// afterwards, whatever came of the work, errors included, says nothing about this storage.
    fn run<'a, T: Send + 'static>(
        &self,
        path: &'a str,
        work: impl FnOnce(&Dir, &str) -> Result<T, FileError> + Send + 'static,
    ) -> BoxFuture<'a, Result<T, FileError>> {
        let root = self.root.clone();
        Box::pin(async move {
            let owned = path.to_owned();
            let work = move || {
                let result = work(&root.open(&owned)?, &owned);
                root.open(&owned)?;
                result
            };
            spawn_blocking(work).await.unwrap_or_else(|error| {
                Err(FileError::new(path, FileErrorKind::Other, error.to_string()))
            })
        })
    }
}

impl Storage for DiskStorage {
    fn projects(&self) -> BoxFuture<'_, Result<Vec<String>, FileError>> {
        self.run("", |root, _| find_projects(root, "", true, MAX_ENTRIES))
    }

    fn projects_in<'a>(
        &'a self,
        directory: &'a str,
    ) -> BoxFuture<'a, Result<Vec<String>, FileError>> {
        self.run(directory, |root, directory| {
            check_path(directory)?;
            // Nothing in a hidden directory is a project, here as in the list of all.
            if directory.split('/').any(|step| step.starts_with('.')) {
                return Ok(Vec::new());
            }
            find_projects(root, directory, false, MAX_ENTRIES)
        })
    }

    fn read<'a>(
        &'a self,
        path: &'a str,
        max_bytes: usize,
    ) -> BoxFuture<'a, Result<Option<StoredFile>, FileError>> {
        self.run(path, move |root, path| read(root, path, max_bytes))
    }

    fn version<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<Option<Version>, FileError>> {
        self.run(path, |root, path| Ok(find(root, path)?.map(|found| version(&found.metadata))))
    }

    fn write<'a>(
        &'a self,
        path: &'a str,
        contents: Vec<u8>,
        was: Option<&'a Version>,
    ) -> BoxFuture<'a, Result<Written, FileError>> {
        let was = was.cloned();
        let shared = self.root.clone();
        self.run(path, move |root, path| {
            write(root, &shared.replacing, path, &contents, was.as_ref())
        })
    }
}

/// A file that is there.
struct Found<'a> {
    /// What it is in.
    directory: Dir,

    name: &'a str,
    metadata: Metadata,
}

/// Finds the file at `path`. Gives `None` if there is none, or a link.
fn find<'a>(root: &Dir, path: &'a str) -> Result<Option<Found<'a>>, FileError> {
    let Some((directory, name)) = open_parent(root, path)? else { return Ok(None) };
    let metadata = find_in(&directory, name, path)?;
    Ok(metadata.map(|metadata| Found { directory, name, metadata }))
}

/// The same for the file `name` in a directory. `path` is where that is.
fn find_in(directory: &Dir, name: &str, path: &str) -> Result<Option<Metadata>, FileError> {
    match directory.symlink_metadata(name) {
        Ok(metadata) if metadata.is_symlink() => Ok(None),
        Ok(metadata) if metadata.is_file() => Ok(Some(metadata)),
        // Others, such as pipes, are not what anybody keeps a design in.
        Ok(_) => Err(not_a_file(path)),
        Err(error) if is_missing(&error) => Ok(None),
        Err(error) => Err(FileError::from_io(path, &error)),
    }
}

fn not_a_file(path: &str) -> FileError {
    FileError::new(path, FileErrorKind::InvalidPath, "not a file")
}

/// Opens the directory that `path` is in, and gives it with the last step of the path. Gives `None`
/// if it is not there, or if there is a link on the way.
fn open_parent<'a>(root: &Dir, path: &'a str) -> Result<Option<(Dir, &'a str)>, FileError> {
    check_path(path)?;
    let (directory, name) = path.rsplit_once('/').unwrap_or(("", path));
    let opened = open_directory(root, directory);
    let opened = opened.map_err(|error| FileError::from_io(path, &error))?;
    Ok(opened.map(|directory| (directory, name)))
}

/// Opens the directory at `path`, which is `root` if that is empty. Gives `None` if it is not
/// there, or if there is a link on the way.
fn open_directory(root: &Dir, path: &str) -> io::Result<Option<Dir>> {
    let mut at = root.try_clone()?;
    // Opening it all at once would follow the links before the last step.
    for step in path.split('/').filter(|step| !step.is_empty()) {
        at = match at.open_dir_nofollow(step) {
            Ok(next) => next,
            Err(error) if is_missing(&error) || is_link(&at, step) => return Ok(None),
            Err(error) => return Err(error),
        };
    }
    Ok(Some(at))
}

fn is_link(directory: &Dir, name: &str) -> bool {
    directory.symlink_metadata(name).is_ok_and(|metadata| metadata.is_symlink())
}

fn is_missing(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}

fn read(root: &Dir, path: &str, max_bytes: usize) -> Result<Option<StoredFile>, FileError> {
    let mut options = OpenOptions::new();
    // Somebody could put a pipe in its place, which opening would wait for.
    options.read(true).follow(FollowSymlinks::No).nonblock(true);

    for _ in 0..MAX_TRIES {
        let Some(Found { directory, name, metadata }) = find(root, path)? else { return Ok(None) };
        let limit = u64::try_from(max_bytes).unwrap_or(u64::MAX);
        if metadata.len() > limit {
            return Err(too_large(path, max_bytes));
        }

        let read = || {
            let mut contents = Vec::with_capacity(metadata.len() as usize);
            let file = directory.open_with(name, &options)?;
            // The file can have grown since.
            (&file).take(limit.saturating_add(1)).read_to_end(&mut contents)?;
            io::Result::Ok((contents, version(&file.metadata()?)))
        };
        let (contents, after) = match read() {
            Ok(result) => result,
            Err(error) if is_missing(&error) || is_link(&directory, name) => continue,
            Err(error) => return Err(FileError::from_io(path, &error)),
        };

        // If this is not so, some of the contents may be from before a change and some from after
        // it. If the path leads to another file by now, this is still a version that was there, and
        // asking for the version again shows the change.
        if after == version(&metadata) {
            if contents.len() > max_bytes {
                return Err(too_large(path, max_bytes));
            }
            return Ok(Some(StoredFile { contents, version: after }));
        }
    }
    let message = "the file kept changing while it was read";
    Err(FileError::new(path, FileErrorKind::Unavailable, message))
}

/// `replacing` is [`Root::replacing`].
fn write(
    root: &Dir,
    replacing: &Mutex<()>,
    path: &str,
    contents: &[u8],
    was: Option<&Version>,
) -> Result<Written, FileError> {
    let from_io = |error: io::Error| FileError::from_io(path, &error);
    let Some((directory, name)) = open_parent(root, path)? else {
        return match was {
            Some(_) => Ok(Written::Changed),
            None => Err(from_io(ErrorKind::NotFound.into())),
        };
    };
    let old = find_in(&directory, name, path)?;
    let is_same = |now: Option<&Metadata>| now.map(version).as_ref() == was;
    if !is_same(old.as_ref()) {
        return Ok(Written::Changed);
    }
    if old.is_some() {
        // A file that is not to be written to could still be replaced, so this has to be asked.
        let mut options = OpenOptions::new();
        options.write(true).follow(FollowSymlinks::No).nonblock(true);
        directory.open_with(name, &options).map_err(from_io)?;
    } else if is_link(&directory, name) {
        // It would be replaced, and not what it leads to. But it is somebody's.
        return Err(not_a_file(path));
    }

    let temporary = format!(".cirtoverria-{:016x}.tmp", RandomState::new().hash_one(path));
    let replace = || {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        if old.is_some() {
            // Until it has the permissions of the old one, nobody else can open it.
            cap_std::fs::OpenOptionsExt::mode(&mut options, 0o600);
        }
        let mut file = directory.open_with(&temporary, &options)?;
        if let Some(metadata) = &old {
            file.set_permissions(metadata.permissions())?;
        }
        file.write_all(contents)?;
        file.sync_all()?;

        let _replacing = replacing.lock().unwrap_or_else(PoisonError::into_inner);
        let now = match directory.symlink_metadata(name) {
            Ok(metadata) => Some(metadata),
            Err(error) if is_missing(&error) => None,
            Err(error) => return Err(error),
        };
        if !is_same(now.as_ref()) {
            return Ok(None);
        }
        let before = file.metadata()?;
        directory.rename(&temporary, &directory, name)?;
        // Moving it can change the version. This is asked of the file itself, as another one can
        // be in its place already.
        let after = file.metadata()?;
        let is_same = |a: &Metadata, b: &Metadata| {
            a.len() == b.len() && a.modified().ok() == b.modified().ok()
        };
        // Somebody else can have written into it since. Then this is not the version it has, so
        // they are noticed.
        Ok(Some(version(if is_same(&before, &after) { &after } else { &before })))
    };
    let written = replace();
    if !matches!(written, Ok(Some(_))) {
        // If it was never there or has been moved, there is nothing to remove.
        let _ = directory.remove_file(&temporary);
    }
    let Some(version) = written.map_err(from_io)? else { return Ok(Written::Changed) };

    // The file is in place either way, and not every file system can do this for directories.
    #[cfg(unix)]
    let _ = sync_directory(&directory);
    Ok(Written::Done(version))
}

/// Makes sure that new names in a directory have reached the disk.
#[cfg(unix)]
fn sync_directory(directory: &Dir) -> io::Result<()> {
    // On Linux, `directory` was only opened to find things in it, which is not enough for this.
    directory.open(".")?.sync_all()
}

/// The version of a file: when it was modified and its size, and what tells if it was replaced by
/// one where these are the same. On Unix, that is its number and when anything about it changed.
/// Elsewhere, it is when the file was created, which is less certain: Windows can give a file the
/// time of the one it replaces.
///
/// Changes that none of these show go unnoticed. On Linux, those are writes through a memory map to
/// a part that was just written to, and writes so soon after another that the clock of the file
/// system has not moved on. KiCad does not write designs through memory maps.
fn version(metadata: &Metadata) -> Version {
    let nanoseconds = |time: io::Result<SystemTime>| {
        let time = time.ok().and_then(|time| time.into_std().duration_since(UNIX_EPOCH).ok());
        time.map_or(0, |time| time.as_nanos())
    };
    let modified = nanoseconds(metadata.modified());
    #[cfg(unix)]
    let replaced = {
        use cap_std::fs::MetadataExt as _;
        format!("{}-{}.{}", metadata.ino(), metadata.ctime(), metadata.ctime_nsec())
    };
    #[cfg(not(unix))]
    let replaced = nanoseconds(metadata.created());
    Version::new(format!("{modified}-{}-{replaced}", metadata.len()))
}

/// Finds the project files in the directory at `start`, which is `root` if that is empty, and in
/// the directories in it if `below` says so. Hidden files and those in hidden directories are left
/// out, and so is what cannot be read from this storage. On some disks, macOS puts a hidden file
/// `._x.kicad_pro` beside `x.kicad_pro`, for one.
fn find_projects(
    root: &Dir,
    start: &str,
    below: bool,
    max_entries: usize,
) -> Result<Vec<String>, FileError> {
    let mut projects = Vec::new();
    let mut entries = 0;
    // They are only opened one after another, as there can be more than can be open. Links are not
    // followed, so this ends.
    let mut directories = vec![start.to_owned()];

    while let Some(path) = directories.pop() {
        let listing = open_directory(root, &path)
            .and_then(|directory| directory.map(|directory| directory.entries()).transpose());
        if let (Err(error), true) = (&listing, path == start) {
            return Err(FileError::from_io(start, error));
        }
        let prefix = if path.is_empty() { path } else { path + "/" };

        for entry in or_skip(&prefix, listing)?.flatten().into_iter().flatten() {
            let Some(entry) = or_skip(&prefix, entry)? else { continue };
            entries += 1;
            if entries > max_entries {
                let message = format!("more than {max_entries} files to look for projects in");
                return Err(FileError::new(start, FileErrorKind::TooLarge, message));
            }

            // Paths are text, so others cannot be named.
            let name = entry.file_name();
            let Some(name) = name.to_str().filter(|name| !name.starts_with('.')) else { continue };
            let path = format!("{prefix}{name}");
            // Nothing in a directory with such a path could be read either.
            if check_path(&path).is_err() {
                continue;
            }
            let Some(mut kind) = or_skip(&path, entry.file_type())? else { continue };
            if !kind.is_dir() && !kind.is_file() && !kind.is_symlink() {
                // Not all file systems say in a list what something is.
                let metadata = or_skip(&path, entry.metadata())?;
                let Some(metadata) = metadata else { continue };
                kind = metadata.file_type();
            }
            if kind.is_dir() {
                if below && can_hold_projects(&path) {
                    directories.push(path);
                }
            } else if kind.is_file() && is_project(&path) {
                projects.push(path);
            }
        }
    }

    projects.sort_unstable();
    Ok(projects)
}

/// Whether the path of a project in the directory at `path` can be short enough.
fn can_hold_projects(path: &str) -> bool {
    check_path(&format!("{path}/x.kicad_pro")).is_ok()
}

/// Gives `None` for what is gone by now or not ours to read, such as `lost+found` on a disk of its
/// own.
fn or_skip<T>(path: &str, result: io::Result<T>) -> Result<Option<T>, FileError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if is_missing(&error) => Ok(None),
        Err(error) => match FileError::from_io(path, &error) {
            error if is_unreadable(error.kind) => Ok(None),
            error => Err(error),
        },
    }
}

/// Whether an error says that a file cannot be read from this storage at all.
fn is_unreadable(kind: FileErrorKind) -> bool {
    matches!(kind, FileErrorKind::PermissionDenied | FileErrorKind::InvalidPath)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Directories whose names are not allowed do not count, however much is in them.
    #[cfg(unix)]
    #[test]
    fn names_that_are_not_allowed() {
        let root = std::env::temp_dir().join(format!("cva-storage-disk-{}", std::process::id()));
        fs::create_dir_all(root.join("a:b")).unwrap();
        for index in 0..10 {
            fs::write(root.join(format!("a:b/{index}.kicad_pro")), "{}").unwrap();
        }
        fs::write(root.join("x.kicad_pro"), "{}").unwrap();
        let projects = find_projects(&open_root(&root).unwrap(), "", true, 5);
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(projects.unwrap(), ["x.kicad_pro"]);
    }

    /// Whether this worked is not looked at when a file is written.
    #[cfg(unix)]
    #[test]
    fn syncing_directories() {
        let root = open_root(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        sync_directory(&open_directory(&root, "src").unwrap().unwrap()).unwrap();
    }

    #[test]
    fn long_directories() {
        let longest = cva_storage::MAX_PATH_BYTES - "/x.kicad_pro".len();
        assert!(can_hold_projects(&"a".repeat(longest)));
        assert!(!can_hold_projects(&"a".repeat(longest + 1)));
    }

    #[test]
    fn too_many_files() {
        let root = open_root(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        assert_eq!(find_projects(&root, "", true, 100), Ok(Vec::new()));
        assert_eq!(find_projects(&root, "", true, 2).unwrap_err().kind, FileErrorKind::TooLarge);
    }
}
