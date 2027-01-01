//! The rules again, in a way that is much simpler and slower, to compare the real ones with.
//!
//! This does what Windows does: every item gets a list of its own, with a copy of each grant that
//! it inherits. What somebody can do with an item is then looked up in its list alone, in tables
//! that are written out from `docs/permissions.md`. What somebody can do below a folder is asked
//! of made-up items in it.

use {
    cva_access::{
        Action::{self, *},
        Actions, Bundle, Grant, ItemKind, Principal, UserId, Who,
    },
    uuid::Uuid,
};

/// A folder or a project in a tree. An item comes after the folder that it is in.
pub struct Item {
    /// Where the folder that it is in is among the items. Only the root has none.
    pub parent: Option<usize>,
    pub kind: ItemKind,
    pub inherits: bool,
    pub grants: Vec<Grant>,
}

/// Somebody who asks, and what the role that they have assumed allows everywhere.
#[derive(Clone, Copy)]
pub struct Asker<'a> {
    pub who: &'a Who,
    pub role: Actions,
}

const FOR_FOLDERS: [Action; 7] = [
    FolderList,
    FolderCreateProject,
    FolderCreateFolder,
    FolderDelete,
    FolderRename,
    FolderMove,
    FolderChangeGrants,
];

const FOR_PROJECTS: [Action; 7] = [
    ProjectView,
    ProjectComment,
    ProjectEdit,
    ProjectDeleteComments,
    ProjectDiscardChanges,
    ProjectMove,
    ProjectChangeGrants,
];

fn actions_for(kind: ItemKind) -> [Action; 7] {
    match kind {
        ItemKind::Folder => FOR_FOLDERS,
        ItemKind::Project => FOR_PROJECTS,
    }
}

/// The grants that count for each item: its own, and a copy of those that it inherits.
pub fn lists(items: &[Item]) -> Vec<Vec<Grant>> {
    let mut lists: Vec<Vec<Grant>> = Vec::new();
    for item in items {
        let mut list = item.grants.clone();
        if let Some(parent) = item.parent.filter(|_| item.inherits) {
            list.extend(for_below(&lists[parent]));
        }
        lists.push(list);
    }
    lists
}

/// What an item that inherits gets from the list of the folder that it is in.
pub fn for_below(list: &[Grant]) -> Vec<Grant> {
    list.iter().filter(|grant| grant.below).cloned().collect()
}

/// Whether a grant in the list of an item of a kind names an action, one by one or in its bundle,
/// and whoever it is for can have it.
fn has(grant: &Grant, kind: ItemKind, action: Action) -> bool {
    let in_bundle = match grant.bundle {
        None => false,
        // A grant for this folder only gives nothing of a bundle.
        Some(_) if kind == ItemKind::Folder && !grant.below => false,
        Some(Bundle::Viewer) => action == ProjectView,
        Some(Bundle::Commenter) => matches!(action, ProjectView | ProjectComment),
        Some(Bundle::Editor) => matches!(action, ProjectView | ProjectComment | ProjectEdit),
        Some(Bundle::Admin) => true,
    };
    let can_have = match grant.principal {
        Principal::Everyone => matches!(action, FolderList | ProjectView),
        Principal::AuthenticatedUsers => matches!(
            action,
            FolderList
                | FolderCreateProject
                | FolderCreateFolder
                | FolderDelete
                | ProjectView
                | ProjectComment
                | ProjectEdit
        ),
        Principal::User(_) | Principal::Group { .. } => true,
    };
    can_have && (in_bundle || grant.actions.contains(action))
}

/// Whether a grant in the list of an item lets whoever it is for do something with the item.
fn gives(grant: &Grant, kind: ItemKind, action: Action) -> bool {
    if !actions_for(kind).contains(&action) {
        return false;
    }
    match action {
        // Whoever can do something with a project can see it.
        ProjectView => FOR_PROJECTS.into_iter().any(|other| has(grant, kind, other)),
        // And whoever can do something with a folder can list it, unless that is only to remove
        // it.
        FolderList => {
            FOR_FOLDERS.into_iter().any(|other| other != FolderDelete && has(grant, kind, other))
        }
        _ => has(grant, kind, action),
    }
}

/// Whether somebody can do something with an item of a kind that has this list.
pub fn can(list: &[Grant], kind: ItemKind, asker: Asker<'_>, action: Action) -> bool {
    // What a role allows is like a grant on every item.
    let by_role = Grant {
        principal: Principal::User(UserId(Uuid::nil())),
        below: true,
        bundle: None,
        actions: asker.role,
    };
    gives(&by_role, kind, action)
        || list.iter().any(|grant| asker.who.is(&grant.principal) && gives(grant, kind, action))
}

fn can_all(list: &[Grant], kind: ItemKind, asker: Asker<'_>) -> bool {
    actions_for(kind).into_iter().all(|action| can(list, kind, asker, action))
}

/// Whether somebody is an Admin of an item: they can do everything with it, and with a new
/// folder and a new project in it, if those inherit.
pub fn is_admin(list: &[Grant], kind: ItemKind, asker: Asker<'_>) -> bool {
    let below = for_below(list);
    can_all(list, kind, asker)
        && (kind == ItemKind::Project
            || (can_all(&below, ItemKind::Folder, asker)
                && can_all(&below, ItemKind::Project, asker)))
}

fn change_grants(kind: ItemKind) -> Action {
    match kind {
        ItemKind::Folder => FolderChangeGrants,
        ItemKind::Project => ProjectChangeGrants,
    }
}

/// Whether somebody can make a grant on an item, or take it away: they have to be able to change
/// grants on the item, and to do whatever it gives, wherever it gives it, and to change grants
/// there.
pub fn can_change(list: &[Grant], kind: ItemKind, asker: Asker<'_>, grant: &Grant) -> bool {
    let has_what_it_gives = |list: &[Grant], kind: ItemKind| {
        let given: Vec<Action> =
            actions_for(kind).into_iter().filter(|action| gives(grant, kind, *action)).collect();
        given.is_empty()
            || (can(list, kind, asker, change_grants(kind))
                && given.into_iter().all(|action| can(list, kind, asker, action)))
    };
    if !can(list, kind, asker, change_grants(kind)) || !has_what_it_gives(list, kind) {
        return false;
    }
    if kind == ItemKind::Project || !grant.below {
        return true;
    }
    let below = for_below(list);
    has_what_it_gives(&below, ItemKind::Folder) && has_what_it_gives(&below, ItemKind::Project)
}

/// Whether an item has an Admin who is somebody: whoever makes the change, as they are in no role
/// and in no built-in group, or one of the users who have signed in, by the grants for them
/// alone.
pub fn has_admin(list: &[Grant], kind: ItemKind, named: &Who, signed_in: &[UserId]) -> bool {
    let alone = |id: &UserId| Who::user(*id, "", [], crate::NO_GROUPS);
    let is_one = |who: &Who| is_admin(list, kind, Asker { who, role: Actions::NONE });
    is_one(named) || signed_in.iter().any(|id| is_one(&alone(id)))
}
