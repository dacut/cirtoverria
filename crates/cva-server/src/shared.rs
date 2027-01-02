//! What a server for several users needs from where it runs.

use {
    crate::ids::random_uuid,
    std::{
        fs::{self, OpenOptions},
        io,
        path::Path,
    },
    uuid::Uuid,
};

/// Whether this directory tells upper from lower case in the names of files. Where it does not,
/// two spellings of a path are the same file, and somebody could reach a file by a name that
/// nobody checked.
///
/// To find out, this makes a file there, looks for it with its name in upper case, and removes
/// it again. So it fails where no file can be made. It says nothing about other directories, also
/// not those below, as each can be different.
pub fn tells_case(directory: &Path) -> io::Result<bool> {
    let id = random_uuid().map_err(|error| io::Error::other(error.message))?;
    let name = format!(".cirtoverria-case-{}", Uuid::from_bytes(id.0).as_simple());
    let file = directory.join(&name);
    OpenOptions::new().write(true).create_new(true).open(&file)?;
    // A name that nobody else has, so whatever is there in upper case is the same file.
    let other = fs::symlink_metadata(directory.join(name.to_uppercase()));
    fs::remove_file(&file)?;
    match other {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(error),
    }
}
