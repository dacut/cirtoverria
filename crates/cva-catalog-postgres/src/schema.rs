//! The tables, and how they are made.

/// The version of the tables that this crate works with.
pub(crate) const VERSION: i32 = 2;

/// The table that says which versions the tables have been brought to.
pub(crate) const VERSIONS: &str =
    "CREATE TABLE IF NOT EXISTS @.versions (version integer PRIMARY KEY)";

/// What makes each version from the one before, the first from nothing. `@.` stands for the
/// schema.
///
/// Aurora DSQL takes one such statement in a transaction, and none together with changes to rows.
/// So each is carried out on its own, and has to do no harm when it is carried out again after the
/// server stopped halfway.
///
/// Indexes are part of their tables here. One that is added later needs `CREATE INDEX ASYNC` in
/// Aurora DSQL, which PostgreSQL does not have, and is then built in the background.
pub(crate) const UPDATES: [&[&str]; VERSION as usize] = [VERSION_1, VERSION_2];

const VERSION_1: &[&str] = &[
    // Folders and projects. `name_key` is what names are compared by, and is `NULL` in the trash,
    // so that the name is free for another item: `NULL`s are not equal to each other. Changes that
    // must not both be made each add to `writes` in the same row.
    "CREATE TABLE IF NOT EXISTS @.items (
        id uuid PRIMARY KEY,
        kind smallint NOT NULL,
        parent uuid REFERENCES @.items,
        name text NOT NULL,
        name_key text,
        inherits boolean NOT NULL,
        writes bigint NOT NULL,
        CONSTRAINT items_name UNIQUE (parent, name_key)
    )",
    // The second key finds what is shared with somebody.
    "CREATE TABLE IF NOT EXISTS @.grants (
        item uuid NOT NULL REFERENCES @.items,
        principal_kind smallint NOT NULL,
        issuer text NOT NULL,
        principal text NOT NULL,
        below boolean NOT NULL,
        folder smallint NOT NULL,
        role smallint,
        PRIMARY KEY (item, principal_kind, issuer, principal, below),
        CONSTRAINT grants_principal UNIQUE (principal_kind, issuer, principal, item, below)
    )",
    // The record of changes. It does not refer to the items, as it outlasts them.
    "CREATE TABLE IF NOT EXISTS @.changes (
        id uuid PRIMARY KEY,
        item uuid NOT NULL,
        at timestamptz NOT NULL,
        actor_kind smallint NOT NULL,
        actor uuid,
        reason text,
        what smallint NOT NULL,
        principal_kind smallint,
        issuer text,
        principal text,
        below boolean,
        folder smallint,
        role smallint,
        CONSTRAINT changes_item UNIQUE (item, at, id)
    )",
];

/// What a grant allows one by one: `folder` has the actions for folders, and `project` has those
/// for projects. `role` has the bundle. Rows of version 1 have no value in `project`, and are read
/// as what they meant then.
const VERSION_2: &[&str] = &[
    "ALTER TABLE @.grants ADD COLUMN IF NOT EXISTS project smallint",
    "ALTER TABLE @.changes ADD COLUMN IF NOT EXISTS project smallint",
];

/// Makes the root, if there is none.
pub(crate) const ROOT: &str =
    "INSERT INTO @.items (id, kind, parent, name, name_key, inherits, writes)
    VALUES ($1, 0, NULL, '', '', true, 0) ON CONFLICT (id) DO NOTHING";

/// The constraint on the names in a folder.
pub(crate) const ITEMS_NAME: &str = "items_name";

/// Whether `name` can be that of a schema without quotes: lower-case letters, digits, and `_`, not
/// starting with a digit, and at most 63 bytes. It goes into the statements as it is.
pub(crate) fn is_schema_name(name: &str) -> bool {
    let is_start = |c: char| c.is_ascii_lowercase() || c == '_';
    name.len() <= 63
        && name.starts_with(is_start)
        && name.chars().all(|c| is_start(c) || c.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_names() {
        for name in ["public", "cva", "_a1", &"a".repeat(63)] {
            assert!(is_schema_name(name), "{name}");
        }
        for name in ["", "1a", "A", "a b", "a.b", "a\"", "a;", "é", "a-b", &"a".repeat(64)] {
            assert!(!is_schema_name(name), "{name}");
        }
    }
}
