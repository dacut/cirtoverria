//! How items, grants, and changes are written in rows.
//!
//! The numbers are written out here, and not taken from the order of an `enum`, so that they stay
//! the same when something is added elsewhere. A number that is not known is an error: it may be
//! from a later version, and nobody should get access because it was read as something else.

use {
    crate::Failure,
    cva_access::{FolderPermission, FolderPermissions, Grant, Principal, Role, UserId},
    cva_catalog::{
        Actor, CatalogError, CatalogErrorKind, Change, Changed, Item, ItemId, ItemKind, Recorded,
    },
    sqlx::{Row as _, postgres::PgRow, types::time::OffsetDateTime},
    std::borrow::Cow,
    uuid::Uuid,
};

/// The most bytes in the issuer of a group, and in its ID. Both are in keys, and Aurora DSQL allows
/// 1 KiB for all columns of a key together.
const MAX_PRINCIPAL_BYTES: usize = 400;

/// The columns of an item, in the order in which [`item`] reads them from `first` on.
pub(crate) const ITEM: &str = "id, kind, parent, name, name_key IS NULL, inherits";

/// The columns of a grant, in the order in which [`grant`] reads them.
pub(crate) const GRANT: &str = "principal_kind, issuer, principal, below, folder, role";

pub(crate) fn damaged(what: impl Into<String>) -> Failure {
    let message =
        format!("the catalog has something that this version cannot read: {}", what.into());
    Failure::Refused(CatalogError::new(CatalogErrorKind::Other, message))
}

pub(crate) const fn kind_number(kind: ItemKind) -> i16 {
    match kind {
        ItemKind::Folder => 0,
        ItemKind::Project => 1,
    }
}

/// Reads an item from the columns of [`ITEM`], which start at `first`.
pub(crate) fn item(row: &PgRow, first: usize) -> Result<Item, Failure> {
    let kind = match row.try_get::<i16, _>(first + 1)? {
        0 => ItemKind::Folder,
        1 => ItemKind::Project,
        other => return Err(damaged(format!("an item of kind {other}"))),
    };
    Ok(Item {
        id: ItemId(row.try_get(first)?),
        kind,
        parent: row.try_get::<Option<Uuid>, _>(first + 2)?.map(ItemId),
        name: row.try_get(first + 3)?,
        in_trash: row.try_get(first + 4)?,
        inherits: row.try_get(first + 5)?,
    })
}

/// The kind, issuer, and ID of a principal. Fails for a group that cannot be in a key.
pub(crate) fn principal_columns(
    principal: &Principal,
) -> Result<(i16, &str, Cow<'_, str>), CatalogError> {
    Ok(match principal {
        Principal::User(UserId(id)) => (0, "", id.to_string().into()),
        Principal::Group { issuer, id } => {
            let is_valid = |text: &str| {
                !text.is_empty() && text.len() <= MAX_PRINCIPAL_BYTES && !text.contains('\0')
            };
            if !is_valid(issuer) || !is_valid(id) {
                let message = format!(
                    "the issuer and the ID of a group need 1 to {MAX_PRINCIPAL_BYTES} bytes each"
                );
                return Err(CatalogError::new(CatalogErrorKind::InvalidPrincipal, message));
            }
            (1, issuer, id.as_str().into())
        }
        Principal::AuthenticatedUsers => (2, "", "".into()),
        Principal::Everyone => (3, "", "".into()),
    })
}

fn principal(kind: i16, issuer: String, id: String) -> Result<Principal, Failure> {
    Ok(match kind {
        0 => {
            let id = id.parse().map_err(|_| damaged("a user whose ID is not a UUID"))?;
            Principal::User(UserId(id))
        }
        1 => Principal::Group { issuer, id },
        2 => Principal::AuthenticatedUsers,
        3 => Principal::Everyone,
        other => return Err(damaged(format!("a principal of kind {other}"))),
    })
}

const fn permission_bit(permission: FolderPermission) -> i16 {
    match permission {
        FolderPermission::List => 1,
        FolderPermission::CreateProject => 2,
        FolderPermission::CreateSubfolder => 4,
        FolderPermission::Delete => 8,
        FolderPermission::Admin => 16,
    }
}

pub(crate) fn folder_number(permissions: FolderPermissions) -> i16 {
    permissions.iter().map(permission_bit).sum()
}

fn folder(number: i16) -> Result<FolderPermissions, Failure> {
    let known = FolderPermission::ALL.into_iter();
    let permissions: FolderPermissions =
        known.filter(|permission| number & permission_bit(*permission) != 0).collect();
    if folder_number(permissions) == number {
        Ok(permissions)
    } else {
        Err(damaged(format!("the permissions {number} for a folder")))
    }
}

pub(crate) fn role_number(role: Option<Role>) -> Option<i16> {
    role.map(|role| match role {
        Role::Viewer => 1,
        Role::Commenter => 2,
        Role::Editor => 3,
        Role::Admin => 4,
    })
}

fn role(number: Option<i16>) -> Result<Option<Role>, Failure> {
    Ok(Some(match number {
        None => return Ok(None),
        Some(1) => Role::Viewer,
        Some(2) => Role::Commenter,
        Some(3) => Role::Editor,
        Some(4) => Role::Admin,
        Some(other) => return Err(damaged(format!("the role {other}"))),
    }))
}

/// Reads a grant from the columns of [`GRANT`], which start at `first`. Gives `None` if they are
/// all `NULL`, as they are for an item without grants in an outer join.
pub(crate) fn grant(row: &PgRow, first: usize) -> Result<Option<Grant>, Failure> {
    let Some(kind) = row.try_get::<Option<i16>, _>(first)? else { return Ok(None) };
    Ok(Some(Grant {
        principal: principal(kind, row.try_get(first + 1)?, row.try_get(first + 2)?)?,
        below: row.try_get(first + 3)?,
        folder: folder(row.try_get(first + 4)?)?,
        role: role(row.try_get(first + 5)?)?,
    }))
}

/// What a change was, as the number in `what`, with the grant that it was about.
pub(crate) fn changed_columns(what: &Changed) -> (i16, Option<&Grant>) {
    match what {
        Changed::Granted(grant) => (0, Some(grant)),
        Changed::Revoked(grant) => (1, Some(grant)),
        Changed::Inherits(true) => (2, None),
        Changed::Inherits(false) => (3, None),
    }
}

pub(crate) const fn actor_columns(actor: Actor) -> (i16, Option<Uuid>) {
    match actor {
        Actor::User(UserId(id)) => (0, Some(id)),
        Actor::Command => (1, None),
    }
}

/// The columns of a change, in the order in which [`recorded`] reads them.
pub(crate) const RECORDED: &str = "id, item, at, actor_kind, actor, reason, what, principal_kind, \
    issuer, principal, below, folder, role";

pub(crate) fn recorded(row: &PgRow) -> Result<Recorded, Failure> {
    let by = match (row.try_get::<i16, _>(3)?, row.try_get::<Option<Uuid>, _>(4)?) {
        (0, Some(id)) => Actor::User(UserId(id)),
        (1, None) => Actor::Command,
        (other, _) => return Err(damaged(format!("a change by an actor of kind {other}"))),
    };
    let what = match (row.try_get::<i16, _>(6)?, grant(row, 7)?) {
        (0, Some(grant)) => Changed::Granted(grant),
        (1, Some(grant)) => Changed::Revoked(grant),
        (2, None) => Changed::Inherits(true),
        (3, None) => Changed::Inherits(false),
        (other, _) => return Err(damaged(format!("a change of kind {other}"))),
    };
    let at: OffsetDateTime = row.try_get(2)?;
    let change = Change { id: row.try_get(0)?, at: at.into(), by, reason: row.try_get(5)? };
    Ok(Recorded { change, item: ItemId(row.try_get(1)?), what })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_that_are_not_known_are_refused() {
        let all: FolderPermissions = FolderPermission::ALL.into_iter().collect();
        assert_eq!(folder(folder_number(all)).ok(), Some(all));
        assert_eq!(folder(0).ok(), Some(FolderPermissions::NONE));
        assert!(folder(32).is_err() && folder(-1).is_err() && folder(1 | 64).is_err());
        assert!(role(Some(0)).is_err() && role(Some(5)).is_err());
        for known in [None, Some(Role::Viewer), Some(Role::Admin)] {
            assert_eq!(role(role_number(known)).ok(), Some(known));
        }
        assert!(principal(4, String::new(), String::new()).is_err());
        assert!(principal(0, String::new(), "not a UUID".into()).is_err());
    }

    #[test]
    fn groups_that_cannot_be_in_a_key_are_refused() {
        let group = |issuer: &str, id: &str| {
            let principal = Principal::Group { issuer: issuer.into(), id: id.into() };
            principal_columns(&principal).map(|(kind, ..)| kind).map_err(|error| error.kind)
        };
        let long = "a".repeat(MAX_PRINCIPAL_BYTES);
        assert_eq!(group(&long, &long), Ok(1));
        for (issuer, id) in [("", "a"), ("a", ""), ("a\0", "a"), ("a", "a\0")] {
            assert_eq!(group(issuer, id), Err(CatalogErrorKind::InvalidPrincipal));
        }
        let longer = format!("{long}a");
        assert_eq!(group(&longer, "a"), Err(CatalogErrorKind::InvalidPrincipal));
        assert_eq!(group("a", &longer), Err(CatalogErrorKind::InvalidPrincipal));
    }
}
