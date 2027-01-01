//! How items, grants, and changes are written in rows.
//!
//! The numbers are written out here, and not taken from the order of an `enum`, so that they stay
//! the same when something is added elsewhere. A number that is not known is an error: it may be
//! from a later version, and nobody should get access because it was read as something else.

use {
    crate::Failure,
    cva_access::{Action, Actions, Bundle, Grant, Principal, UserId},
    cva_catalog::{
        Actor, CatalogError, CatalogErrorKind, Change, Changed, Item, ItemId, ItemKind, Recorded,
        check_principal,
    },
    sqlx::{Row as _, postgres::PgRow, types::time::OffsetDateTime},
    std::borrow::Cow,
    uuid::Uuid,
};

/// The columns of an item, in the order in which [`item`] reads them from `first` on.
pub(crate) const ITEM: &str = "id, kind, parent, name, name_key IS NULL, inherits";

/// The columns of a grant, in the order in which [`grant`] reads them. `folder` and `project`
/// have the actions that it allows one by one, and `role` has its bundle.
pub(crate) const GRANT: &str = "principal_kind, issuer, principal, below, folder, role, project";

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
    check_principal(principal)?;
    Ok(match principal {
        Principal::User(UserId(id)) => (0, "", id.to_string().into()),
        Principal::Group { issuer, id } => (1, issuer, id.as_str().into()),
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

/// What version 1 wrote in `folder` for its permission `admin`: everything for folders. No
/// action has this bit.
const FOLDER_ADMIN_OF_VERSION_1: i16 = 16;

/// What version 1 wrote in `role` for its role Admin: everything for projects, and nothing for
/// folders. No bundle has this number.
const ROLE_ADMIN_OF_VERSION_1: i16 = 4;

/// The bit of an action, in `folder` or in `project`.
const fn action_bit(action: Action) -> i16 {
    match action {
        Action::FolderList | Action::ProjectView => 1,
        Action::FolderCreateProject | Action::ProjectComment => 2,
        Action::FolderCreateFolder | Action::ProjectEdit => 4,
        Action::FolderDelete | Action::ProjectDeleteComments => 8,
        Action::ProjectDiscardChanges => 16,
        Action::FolderRename | Action::ProjectMove => 32,
        Action::FolderMove | Action::ProjectChangeGrants => 64,
        Action::FolderChangeGrants => 128,
    }
}

/// The actions for items of a kind among `actions`, as the number in `folder` or in `project`.
pub(crate) fn actions_number(actions: Actions, kind: ItemKind) -> i16 {
    actions.only(Actions::of(kind)).iter().map(action_bit).sum()
}

fn actions(number: i16, kind: ItemKind) -> Result<Actions, Failure> {
    let is_of_version_1 = kind == ItemKind::Folder && number & FOLDER_ADMIN_OF_VERSION_1 != 0;
    let (rest, all) = if is_of_version_1 {
        (number & !FOLDER_ADMIN_OF_VERSION_1, Actions::FOLDER)
    } else {
        (number, Actions::NONE)
    };
    let known = Actions::of(kind).iter();
    let actions: Actions = known.filter(|action| rest & action_bit(*action) != 0).collect();
    if actions_number(actions, kind) == rest {
        Ok(actions.and(all))
    } else {
        Err(damaged(format!("the actions {number} for a {}", kind_name(kind))))
    }
}

const fn kind_name(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Folder => "folder",
        ItemKind::Project => "project",
    }
}

pub(crate) fn bundle_number(bundle: Option<Bundle>) -> Option<i16> {
    bundle.map(|bundle| match bundle {
        Bundle::Viewer => 1,
        Bundle::Commenter => 2,
        Bundle::Editor => 3,
        Bundle::Admin => 5,
    })
}

/// The bundle with a number, and the actions that the number stood for in version 1 instead.
fn bundle(number: Option<i16>) -> Result<(Option<Bundle>, Actions), Failure> {
    let bundle = match number {
        None => return Ok((None, Actions::NONE)),
        Some(1) => Bundle::Viewer,
        Some(2) => Bundle::Commenter,
        Some(3) => Bundle::Editor,
        Some(ROLE_ADMIN_OF_VERSION_1) => return Ok((None, Actions::PROJECT)),
        Some(5) => Bundle::Admin,
        Some(other) => return Err(damaged(format!("the bundle {other}"))),
    };
    Ok((Some(bundle), Actions::NONE))
}

/// Reads a grant from the columns of [`GRANT`], which start at `first`. Gives `None` if they are
/// all `NULL`, as they are for an item without grants in an outer join.
pub(crate) fn grant(row: &PgRow, first: usize) -> Result<Option<Grant>, Failure> {
    let Some(kind) = row.try_get::<Option<i16>, _>(first)? else { return Ok(None) };
    let (bundle, of_version_1) = bundle(row.try_get(first + 5)?)?;
    let folder = actions(row.try_get(first + 4)?, ItemKind::Folder)?;
    // Rows of version 1 have nothing here.
    let project = row.try_get::<Option<i16>, _>(first + 6)?.unwrap_or(0);
    let project = actions(project, ItemKind::Project)?;
    Ok(Some(Grant {
        principal: principal(kind, row.try_get(first + 1)?, row.try_get(first + 2)?)?,
        below: row.try_get(first + 3)?,
        bundle,
        actions: folder.and(project).and(of_version_1),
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
    issuer, principal, below, folder, role, project";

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
    use {super::*, cva_catalog::MAX_PRINCIPAL_BYTES};

    #[test]
    fn numbers_that_are_not_known_are_refused() {
        for kind in [ItemKind::Folder, ItemKind::Project] {
            let all = Actions::of(kind);
            assert_eq!(actions(actions_number(all, kind), kind).ok(), Some(all));
            assert_eq!(actions(0, kind).ok(), Some(Actions::NONE));
            assert!(actions(256, kind).is_err() && actions(-1, kind).is_err());
            // Each action has a bit of its own.
            let bits = all.iter().map(action_bit).fold(0, |bits, bit| bits | bit);
            assert_eq!(bits.count_ones() as usize, all.iter().count());
        }
        assert!(
            actions(128, ItemKind::Project).is_err() && actions(1 | 512, ItemKind::Folder).is_err()
        );
        assert!(bundle(Some(0)).is_err() && bundle(Some(6)).is_err());
        for known in [None, Some(Bundle::Viewer), Some(Bundle::Editor), Some(Bundle::Admin)] {
            assert_eq!(bundle(bundle_number(known)).ok(), Some((known, Actions::NONE)));
        }
        assert!(principal(4, String::new(), String::new()).is_err());
        assert!(principal(0, String::new(), "not a UUID".into()).is_err());
    }

    /// The numbers are in tables that stay, so an action keeps its bit and a bundle its number,
    /// whatever is added or put in another order.
    #[test]
    fn numbers_stay_what_they_are() {
        let in_tables = [
            (Action::FolderList, 1),
            (Action::FolderCreateProject, 2),
            (Action::FolderCreateFolder, 4),
            (Action::FolderDelete, 8),
            (Action::FolderRename, 32),
            (Action::FolderMove, 64),
            (Action::FolderChangeGrants, 128),
            (Action::ProjectView, 1),
            (Action::ProjectComment, 2),
            (Action::ProjectEdit, 4),
            (Action::ProjectDeleteComments, 8),
            (Action::ProjectDiscardChanges, 16),
            (Action::ProjectMove, 32),
            (Action::ProjectChangeGrants, 64),
        ];
        assert_eq!(in_tables.len(), Action::ALL.len());
        for (action, number) in in_tables {
            let alone = Actions::NONE.with(action);
            assert_eq!(actions_number(alone, action.kind()), number, "{action}");
        }
        let bundles =
            [(Bundle::Viewer, 1), (Bundle::Commenter, 2), (Bundle::Editor, 3), (Bundle::Admin, 5)];
        assert_eq!(bundles.len(), Bundle::ALL.len());
        for (known, number) in bundles {
            assert_eq!(bundle_number(Some(known)), Some(number), "{known:?}");
        }
    }

    /// Version 1 had a permission `admin` for folders and a role Admin for projects, which were
    /// everything for the one and for the other. Rows from then still mean that.
    #[test]
    fn numbers_of_version_1_mean_what_they_did() {
        let list_and_admin = actions(1 | FOLDER_ADMIN_OF_VERSION_1, ItemKind::Folder).ok();
        assert_eq!(list_and_admin, Some(Actions::FOLDER));
        assert_eq!(bundle(Some(ROLE_ADMIN_OF_VERSION_1)).ok(), Some((None, Actions::PROJECT)));
        // Nothing that is written now can be taken for them.
        let written = actions_number(Actions::ALL, ItemKind::Folder);
        assert_eq!(written & FOLDER_ADMIN_OF_VERSION_1, 0);
        assert!(
            Bundle::ALL.iter().all(|b| bundle_number(Some(*b)) != Some(ROLE_ADMIN_OF_VERSION_1))
        );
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
