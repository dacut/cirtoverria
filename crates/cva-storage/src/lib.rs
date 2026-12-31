//! Where a server keeps designs: on a local disk, in object storage, or elsewhere.
//!
//! [`Storage`] is the interface. It is asynchronous but needs no particular runtime.
//! `cva-storage-disk` has the one for local disks, and [`MemoryStorage`] is for tests.
//!
//! Every file has a [`Version`], which changes when the file does, as far as the storage can tell.
//! It tells whether a design has to be loaded again.
//!
//! # Paths
//!
//! Paths are relative to the root of the storage and use `/` between their steps, whatever the
//! platform. They cannot lead out of the root ([`check_path`]), even though KiCad allows that: the
//! files that a design refers to can be anything its author wrote.
//!
//! If there are symbolic links where a storage keeps its files, it treats them as if they were not
//! there. Otherwise, they could lead out of the root, or give a file two paths.
//!
//! Every file in the storage can be asked for. That a design does not get those of another one is
//! up to whoever uses the storage.
//!
//! # Projects by ID
//!
//! A server with a catalog knows projects by their IDs, and keeps each in a
//! [directory](project_directory) that is named by its ID alone. `docs/permissions.md` has this
//! layout, and why it is so.

mod memory;

use {
    cva_kicad_project::{FileError, FileErrorKind},
    std::{fmt, pin::Pin},
    uuid::Uuid,
};

pub use memory::MemoryStorage;

/// What the methods of [`Storage`] return, so that it can be used as `dyn Storage`.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A place where designs are kept.
pub trait Storage: Send + Sync {
    /// The paths of the project files (`.kicad_pro`), sorted. A storage can leave out those that
    /// are hidden, those it is not allowed to read, and those whose paths are not
    /// [allowed](check_path). If it cannot look for others, that is an error.
    fn projects(&self) -> BoxFuture<'_, Result<Vec<String>, FileError>>;

    /// The same for the directory at `directory` alone, without those in it. If there is no such
    /// directory, there are none.
    ///
    /// A storage that can list one directory should do so. Otherwise, this looks through all of
    /// [`projects`](Self::projects).
    fn projects_in<'a>(
        &'a self,
        directory: &'a str,
    ) -> BoxFuture<'a, Result<Vec<String>, FileError>> {
        Box::pin(async move {
            check_path(directory)?;
            let is_in = |path: &String| {
                let name = path.strip_prefix(directory).and_then(|rest| rest.strip_prefix('/'));
                name.is_some_and(|name| !name.contains('/'))
            };
            Ok(self.projects().await?.into_iter().filter(is_in).collect())
        })
    }

    /// Reads the file at `path`, or gives `Ok(None)` if there is no such file. If the storage
    /// itself is gone, that is an error ([`FileErrorKind::Unavailable`]), here and in the other
    /// methods.
    ///
    /// A file of more than `max_bytes` is an error ([`FileErrorKind::TooLarge`]), without reading
    /// all of it.
    fn read<'a>(
        &'a self,
        path: &'a str,
        max_bytes: usize,
    ) -> BoxFuture<'a, Result<Option<StoredFile>, FileError>>;

    /// The version of the file at `path`, or `Ok(None)` if there is no such file. This does not
    /// read it.
    fn version<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<Option<Version>, FileError>>;

    /// Replaces the file at `path` if it still has the version `was`, or adds it if that is `None`
    /// and there still is no such file. Otherwise, nothing is written.
    ///
    /// Whoever reads the file gets either the old or the new one, and never a part, even if the
    /// server stops at any time.
    fn write<'a>(
        &'a self,
        path: &'a str,
        contents: Vec<u8>,
        was: Option<&'a Version>,
    ) -> BoxFuture<'a, Result<Written, FileError>>;
}

/// What came of [writing](Storage::write) a file.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Written {
    /// It was written, and this is its version now.
    Done(Version),

    /// It was not, since somebody else has changed, added, or removed it.
    Changed,
}

/// A file as it was read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoredFile {
    /// What is in it.
    pub contents: Vec<u8>,

    /// Which version of the file this is.
    pub version: Version,
}

/// Which version of a file something is. Two are equal if the file has not changed between them,
/// and differ if it has, as far as the storage can tell without reading it. A file system does not
/// record every change, so equal versions are no proof of equal contents. They say nothing else,
/// such as which is newer.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Version(String);

impl Version {
    /// A version that is told from others of the same file by `text`.
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    /// The text that tells the version from others.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The most bytes a path can have. This is the limit of S3, and that of macOS.
pub const MAX_PATH_BYTES: usize = 1024;

/// Checks that `path` is a path in a storage: one or more names with `/` between them, of at most
/// [`MAX_PATH_BYTES`] in all. It cannot be absolute or have the steps `.` and `..`. It also cannot
/// have characters that separate steps, or name drives or streams, on some platforms only (`\` and
/// `:`), or that end names (NUL).
pub fn check_path(path: &str) -> Result<(), FileError> {
    let is_name =
        |step: &str| !matches!(step, "" | "." | "..") && !step.contains(['\\', ':', '\0']);
    if path.len() <= MAX_PATH_BYTES && path.split('/').all(is_name) {
        Ok(())
    } else {
        Err(FileError::new(path, FileErrorKind::InvalidPath, "not a path in this storage"))
    }
}

/// The directory of the project with this ID, where a catalog says which projects there are:
/// `v1/projects/<id>`, with the ID as a UUID in lower case. Nothing else is in the path, so it
/// stays the same when the project is renamed or moved to another folder. The project file is the
/// one that is in this directory [itself](Storage::projects_in).
pub fn project_directory(id: Uuid) -> String {
    format!("v1/projects/{}", id.as_hyphenated())
}

/// Whether `path` is that of a project file.
pub fn is_project(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.len()
        .checked_sub(PROJECT_EXTENSION.len())
        .and_then(|at| name.get(at..))
        .is_some_and(|end| end.eq_ignore_ascii_case(PROJECT_EXTENSION))
}

const PROJECT_EXTENSION: &str = ".kicad_pro";

/// The error for a file of more than `max_bytes`.
pub fn too_large(path: &str, max_bytes: usize) -> FileError {
    let message = format!("larger than the limit of {max_bytes} bytes");
    FileError::new(path, FileErrorKind::TooLarge, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        for path in ["a.kicad_pro", "a/b c/d.kicad_sch", "..a/b..", "é/~"] {
            assert_eq!(check_path(path), Ok(()), "{path}");
        }
        let bad = [
            "", "/", "/a", "a/", "a//b", ".", "..", "../a", "a/../b", "a/./b", "a\\b", "C:/a",
            "C:a", "a:b", "a\0",
        ];
        for path in bad {
            let error = check_path(path).unwrap_err();
            assert_eq!((error.path.as_str(), error.kind), (path, FileErrorKind::InvalidPath));
        }
    }

    #[test]
    fn long_paths() {
        assert_eq!(check_path(&"a".repeat(MAX_PATH_BYTES)), Ok(()));
        assert!(check_path(&"a/".repeat(MAX_PATH_BYTES / 2 + 1)[1..]).is_err());
        assert!(check_path(&"a".repeat(MAX_PATH_BYTES + 1)).is_err());
    }

    #[test]
    fn directories_of_projects() {
        // Projects on disks are found by exactly this, so it cannot change.
        let id = Uuid::from_u128(0x8A4B_2C1E_3D5F_4A6B_9C7D_0E1F_2A3B_4C5D);
        let directory = project_directory(id);
        assert_eq!(directory, "v1/projects/8a4b2c1e-3d5f-4a6b-9c7d-0e1f2a3b4c5d");
        assert_eq!(check_path(&directory), Ok(()));
    }

    #[test]
    fn projects() {
        assert!(
            is_project("a/b.kicad_pro") && is_project("B.KICAD_PRO") && is_project("é.kicad_pro")
        );
        assert!(!is_project("a.kicad_pro/b") && !is_project("kicad_pro") && !is_project("ééééé"));
    }
}
