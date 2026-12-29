//! The files that a project can use.

use {
    cva_kicad_project::{FileError, FileErrorKind},
    cva_storage::{Storage, StoredFile, Version, Written, check_path},
    std::sync::Arc,
};

/// Why a project cannot use something.
pub(crate) const OUTSIDE: &str =
    "outside of the project's directory, which this server does not allow";

/// A storage as one project sees it. Unless [files are shared](crate::ServerOptions::share_files),
/// it only has what is in the directory of the project. Others are refused in the same way whether
/// they are there or not.
#[derive(Clone)]
pub(crate) struct ProjectStorage {
    storage: Arc<dyn Storage>,

    /// The directory of the project, with a slash at the end unless it is the root of the storage.
    /// `None` if files are shared.
    directory: Option<String>,
}

impl ProjectStorage {
    /// The storage as the project at `project` sees it.
    pub(crate) fn new(storage: Arc<dyn Storage>, project: &str, share_files: bool) -> Self {
        let end = project.rfind('/').map_or(0, |slash| slash + 1);
        Self { storage, directory: (!share_files).then(|| project[..end].to_owned()) }
    }

    /// Whether the project can also use files outside of its directory.
    pub(crate) fn is_shared(&self) -> bool {
        self.directory.is_none()
    }

    /// Fails if the project cannot use the file at `path`, wherever that is.
    pub(crate) fn check(&self, path: &str) -> Result<(), FileError> {
        let Some(directory) = &self.directory else { return Ok(()) };
        if !path.starts_with(directory.as_str()) {
            return Err(FileError::new(path, FileErrorKind::PermissionDenied, OUTSIDE));
        }
        // Otherwise, there could be steps that lead back.
        check_path(path)
    }

    /// See [`Storage::read`].
    pub(crate) async fn read(
        &self,
        path: &str,
        max_bytes: usize,
    ) -> Result<Option<StoredFile>, FileError> {
        self.check(path)?;
        self.storage.read(path, max_bytes).await
    }

    /// See [`Storage::version`].
    pub(crate) async fn version(&self, path: &str) -> Result<Option<Version>, FileError> {
        self.check(path)?;
        self.storage.version(path).await
    }

    /// See [`Storage::write`].
    pub(crate) async fn write(
        &self,
        path: &str,
        contents: Vec<u8>,
        was: Option<&Version>,
    ) -> Result<Written, FileError> {
        self.check(path)?;
        self.storage.write(path, contents, was).await
    }
}
