//! The rules again, in a way that is much simpler and slower, to compare the real ones with.
//!
//! This does what Windows does: every item gets a list of its own, with a copy of each grant that
//! it inherits. What somebody can do with an item is then looked up in its list alone, in tables
//! that are written out from `docs/permissions.md`. What somebody can do below a folder is asked
//! of made-up items in it.

use cva_access::{FolderPermission, Grant, ItemKind, Principal, Role, UserId, Who};

/// A folder or a project in a tree. An item comes after the folder that it is in.
pub struct Item {
    /// Where the folder that it is in is among the items. Only the root has none.
    pub parent: Option<usize>,
    pub kind: ItemKind,
    pub inherits: bool,
    pub grants: Vec<Grant>,
}

/// Something that somebody can do with a project or with a folder.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Can {
    View,
    Comment,
    Edit,
    Admin,
    List,
    CreateProject,
    CreateSubfolder,
    Delete,
    FolderAdmin,
}

impl Can {
    pub const ALL: [Self; 9] = [
        Self::View,
        Self::Comment,
        Self::Edit,
        Self::Admin,
        Self::List,
        Self::CreateProject,
        Self::CreateSubfolder,
        Self::Delete,
        Self::FolderAdmin,
    ];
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

/// Whether a grant in the list of an item lets whoever it is for do something with the item.
fn gives(grant: &Grant, kind: ItemKind, can: Can) -> bool {
    let everyone = grant.principal == Principal::Everyone;
    let signed_in = grant.principal == Principal::AuthenticatedUsers;
    match kind {
        ItemKind::Project => {
            // View, comment, edit, admin.
            let allows = match grant.role {
                None => [false, false, false, false],
                Some(Role::Viewer) => [true, false, false, false],
                Some(Role::Commenter) => [true, true, false, false],
                Some(Role::Editor) => [true, true, true, false],
                Some(Role::Admin) => [true, true, true, true],
            };
            match can {
                Can::View => allows[0],
                Can::Comment => allows[1] && !everyone,
                Can::Edit => allows[2] && !everyone,
                Can::Admin => allows[3] && !everyone && !signed_in,
                _ => false,
            }
        }
        ItemKind::Folder => {
            let has = |permission: FolderPermission| {
                let can_have = match permission {
                    FolderPermission::List => true,
                    FolderPermission::Admin => !everyone && !signed_in,
                    _ => !everyone,
                };
                can_have && grant.folder.contains(permission)
            };
            let admin = has(FolderPermission::Admin);
            let creates =
                has(FolderPermission::CreateProject) || has(FolderPermission::CreateSubfolder);
            match can {
                Can::List => has(FolderPermission::List) || creates || admin,
                Can::CreateProject => has(FolderPermission::CreateProject) || admin,
                Can::CreateSubfolder => has(FolderPermission::CreateSubfolder) || admin,
                Can::Delete => has(FolderPermission::Delete) || admin,
                Can::FolderAdmin => admin,
                _ => false,
            }
        }
    }
}

/// Whether somebody can do something with an item of a kind that has this list.
pub fn can(list: &[Grant], kind: ItemKind, who: &Who, can: Can) -> bool {
    list.iter().any(|grant| who.is(&grant.principal) && gives(grant, kind, can))
}

/// Whether somebody is an Admin of an item.
pub fn is_admin(list: &[Grant], kind: ItemKind, who: &Who) -> bool {
    match kind {
        ItemKind::Folder => can(list, kind, who, Can::FolderAdmin),
        ItemKind::Project => can(list, kind, who, Can::Admin),
    }
}

/// Whether somebody would be an Admin of a new folder in the folder with this list, and of a new
/// project in it, if those inherit.
fn is_admin_below(list: &[Grant], who: &Who) -> (bool, bool) {
    let below = for_below(list);
    (
        can(&below, ItemKind::Folder, who, Can::FolderAdmin),
        can(&below, ItemKind::Project, who, Can::Admin),
    )
}

/// Whether somebody can make a grant on an item, or take it away: they have to be an Admin of the
/// item, and of whatever in it the grant gives something for.
pub fn can_change(list: &[Grant], kind: ItemKind, who: &Who, grant: &Grant) -> bool {
    if !is_admin(list, kind, who) {
        return false;
    }
    if kind == ItemKind::Project || !grant.below {
        return true;
    }
    let (of_folders, of_projects) = is_admin_below(list, who);
    (grant.folder.is_empty() || of_folders) && (grant.role.is_none() || of_projects)
}

/// Whether somebody is an Admin of an item and of whatever inherits from it.
pub fn is_admin_of_all(list: &[Grant], kind: ItemKind, who: &Who) -> bool {
    match kind {
        ItemKind::Project => is_admin(list, kind, who),
        ItemKind::Folder => is_admin_below(list, who) == (true, true),
    }
}

/// Whether an item has an Admin who is somebody: `who` without the built-in groups, or one of the
/// users who have signed in.
pub fn has_admin(list: &[Grant], kind: ItemKind, who: &Who, signed_in: &[UserId]) -> bool {
    let alone = |id: &UserId| Who::user(*id, "", [], crate::NO_GROUPS);
    let is_one = |who: &Who| is_admin_of_all(list, kind, who);
    is_one(who) || signed_in.iter().any(|id| is_one(&alone(id)))
}
