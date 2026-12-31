//! Names of folders and projects.

use {
    crate::{CatalogError, CatalogErrorKind, Result},
    unicode_normalization::UnicodeNormalization as _,
};

/// The most bytes in the name of an item.
pub const MAX_NAME_BYTES: usize = 255;

/// The most bytes in a key. Some letters are many in their plainest form. A database has to be
/// able to index these, and Amazon Aurora DSQL allows 1 KiB for all columns of a key together.
const MAX_KEY_BYTES: usize = 768;

/// What is the same for all names that people would take for the same: those that only differ in
/// upper and lower case, or in how a letter is encoded, such as `é` as one character or as two.
/// Two items in a folder cannot have names with the same key.
///
/// This is in the manner of the caseless matching of the Unicode Standard (section 3.13, "Default
/// Case Algorithms"), with the upper and lower case of Rust's standard library in place of its
/// case folding.
///
/// Fails if `name` cannot be that of an item. It has to have something in it, at most
/// [`MAX_NAME_BYTES`], and cannot
///
/// - start or end with a space, as nobody would see that,
/// - have a `/`, which is between the names of a path,
/// - have control characters, or
/// - be `.` or `..`.
pub fn name_key(name: &str) -> Result<String> {
    let invalid = |why: &str| {
        CatalogError::new(
            CatalogErrorKind::InvalidName,
            format!("{name:?} cannot be a name: {why}"),
        )
    };
    if name.is_empty() {
        return Err(invalid("it is empty"));
    }
    if name.len() > MAX_NAME_BYTES {
        return Err(invalid(&format!("it has more than {MAX_NAME_BYTES} bytes")));
    }
    if name.starts_with(char::is_whitespace) || name.ends_with(char::is_whitespace) {
        return Err(invalid("it starts or ends with a space"));
    }
    if name.contains(|c: char| c == '/' || c.is_control()) {
        return Err(invalid("it has a slash or a control character"));
    }
    if matches!(name, "." | "..") {
        return Err(invalid("it would stand for a folder in a path"));
    }

    // Upper case first, as some letters have several lower-case forms, such as the sigma at the
    // end of a Greek word. A few letters that are not the same become so, such as the Turkish i
    // without a dot. That only refuses a name that could have been allowed.
    let upper = name.nfkd().flat_map(char::to_uppercase);
    let key: String = upper.flat_map(char::to_lowercase).nfkc().collect();
    if key.len() > MAX_KEY_BYTES {
        return Err(invalid("its letters are too many when they are written out"));
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_look_the_same_have_the_same_key() {
        for (one, other) in [
            ("Board", "bOARD"),
            // One character, and a letter with an accent after it.
            ("caf\u{e9}", "CAFE\u{301}"),
            ("stra\u{df}e", "STRASSE"),
            // The two lower-case forms of sigma.
            ("\u{3bf}\u{3b4}\u{3bf}\u{3c2}", "\u{39f}\u{394}\u{39f}\u{3a3}"),
            // A ligature, and letters of full width.
            ("\u{fb01}lter", "FILTER"),
            ("\u{ff21}1", "a1"),
        ] {
            assert_eq!(name_key(one).unwrap(), name_key(other).unwrap(), "{one} and {other}");
        }
        for (one, other) in [("a", "b"), ("a b", "ab"), ("a.kicad_pro", "a"), ("e", "\u{e9}")] {
            assert_ne!(name_key(one).unwrap(), name_key(other).unwrap(), "{one} and {other}");
        }
    }

    #[test]
    fn what_cannot_be_a_name() {
        let long = "a".repeat(MAX_NAME_BYTES);
        for name in ["a", "a b", ".git", "...", "a:b\\c", long.as_str()] {
            assert!(name_key(name).is_ok(), "{name:?}");
        }
        // One character that is eighteen when written out.
        let wide = "\u{fdfa}".repeat(MAX_NAME_BYTES / 3);
        let longer = format!("{long}a");
        for name in
            ["", " ", " a", "a ", "a\t", "a/b", "/", ".", "..", "a\0", "a\nb", &longer, &wide]
        {
            let error = name_key(name).unwrap_err();
            assert_eq!(error.kind, CatalogErrorKind::InvalidName, "{name:?}");
        }
    }
}
