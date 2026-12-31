//! What somebody can do with an item, from the grants on it and on the folders that it is in.

use crate::{
    FolderPermission, FolderPermissions, Grant, ItemKind, Principal, ProjectPermission, Role,
    UserId, Who,
};

/// A folder or a project with the grants on it, as a step on the way from an item up to the root.
///
/// A way has the item first, then the folder that it is in, and so on, with the root last. It has
/// all of them, also those above an item that does not inherit. If some are missing at the end,
/// their grants are missing, and nothing more is allowed for that.
#[derive(Clone, Copy, Debug)]
pub struct Step<'a> {
    /// What it is. Only the first of a way can be a project.
    pub kind: ItemKind,

    /// Whether the grants on the folders that it is in are for it too.
    pub inherits: bool,

    /// The grants on it, in any order.
    pub grants: &'a [Grant],
}

/// What somebody can do with an item. [`access`] works it out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Access {
    kind: ItemKind,

    /// What they are for the project, or for the projects in the folder that inherit.
    role: Option<Role>,

    /// What they can do with the folder, with what that includes.
    here: FolderPermissions,

    /// Whether they are also an Admin of the folders in it that inherit.
    admin_below: bool,
}

impl Access {
    /// Nothing at all.
    const fn none(kind: ItemKind) -> Self {
        Self { kind, role: None, here: FolderPermissions::NONE, admin_below: false }
    }

    /// Whether they can do this with the project. Nobody can with a folder.
    pub fn can(&self, permission: ProjectPermission) -> bool {
        self.kind == ItemKind::Project && self.role.is_some_and(|role| role.allows(permission))
    }

    /// Whether they can do this with the folder. Nobody can with a project.
    pub fn can_in_folder(&self, permission: FolderPermission) -> bool {
        self.here.contains(permission)
    }

    /// Whether they can change the grants on the item at all, and whether it inherits.
    pub fn is_admin(&self) -> bool {
        match self.kind {
            ItemKind::Folder => self.here.contains(FolderPermission::Admin),
            ItemKind::Project => self.role == Some(Role::Admin),
        }
    }

    /// Whether they are an Admin of the item and of whatever inherits from it: of the folder, of
    /// the folders in it, and of the projects in these.
    fn is_admin_of_all(&self) -> bool {
        match self.kind {
            ItemKind::Folder => self.admin_below && self.role == Some(Role::Admin),
            ItemKind::Project => self.is_admin(),
        }
    }

    /// Whether they can make `grant` on the item, or take it away.
    ///
    /// Nobody can give more than they have. So this takes being an Admin wherever the grant gives
    /// something, as that includes everything else: of the item, of the folders below it if the
    /// grant has permissions for those, and of the projects below it if the grant has a role.
    /// Somebody who is an Admin of this folder only can only change grants for this folder only.
    /// Otherwise, an Admin of the root could give themselves everything.
    ///
    /// Whether it is a grant that can be made at all is another question ([`Grant::check`]).
    pub fn can_change(&self, grant: &Grant) -> bool {
        if !self.is_admin() {
            return false;
        }
        match self.kind {
            ItemKind::Project => true,
            ItemKind::Folder if !grant.below => true,
            ItemKind::Folder => {
                let folders = grant.folder.is_empty() || self.admin_below;
                let projects = grant.role.is_none() || self.role == Some(Role::Admin);
                folders && projects
            }
        }
    }
}

/// What a grant gives after all: no more than whoever it is for [can have](Principal::most).
/// Grants are refused that give more, but the rules do not rely on that.
fn given(grant: &Grant) -> (FolderPermissions, Option<Role>) {
    let (folder, role) = grant.principal.most();
    (grant.folder.only(folder), grant.role.map(|given| given.min(role)))
}

/// What `who` can do with the first item of `way`.
///
/// Permissions add up: they have whatever any grant gives them, as a user or through any group.
/// The grants on the item count, whatever they say about what is below. As long as an item
/// inherits, those on the folder that it is in count as well, if they are for what is below.
/// A role in a grant for this folder only gives nothing, as a folder itself has nothing to edit.
///
/// If the way is empty, or has a project where a folder has to be, the answer is nothing.
pub fn access(who: &Who, way: &[Step<'_>]) -> Access {
    let Some(item) = way.first() else { return Access::none(ItemKind::Project) };
    let mut access = Access::none(item.kind);
    for (above, step) in way.iter().enumerate() {
        if above > 0 && step.kind != ItemKind::Folder {
            return Access::none(item.kind);
        }
        for grant in step.grants.iter().filter(|grant| who.is(&grant.principal)) {
            let (folder, role) = given(grant);
            match item.kind {
                // A project has nothing below it, so what its grants say about that means nothing.
                ItemKind::Project if above == 0 || grant.below => {
                    access.role = access.role.max(role);
                }
                ItemKind::Folder if grant.below => {
                    access.role = access.role.max(role);
                    access.here = access.here.and(folder);
                    access.admin_below |= folder.contains(FolderPermission::Admin);
                }
                ItemKind::Folder if above == 0 => access.here = access.here.and(folder),
                ItemKind::Project | ItemKind::Folder => {}
            }
        }
        if !step.inherits {
            break;
        }
    }
    access.here = access.here.with_included();
    access
}

/// Whether the first item of `way` has an Admin, so that somebody can change its grants and
/// those of whatever inherits from it. The root needs none.
///
/// This is asked of the way as it would be after a change: without a grant, with an item that no
/// longer inherits, or in another folder. A change that would leave no Admin is refused. Only the
/// item that is changed has to be asked about, as an Admin of it is one of whatever inherits from
/// it: for a folder, they have to have `admin` for it and the folders below, and be Admin of the
/// projects below.
///
/// The Admin has to be somebody. A grant for a user who never signed in, or for a group with a
/// mistake in its name, may be for nobody at all. So it has to be `who`, who makes the change, as
/// the user and through the groups that they are in, or another user for whom `has_signed_in`
/// says yes. Groups that `who` is not in do not count, as nobody knows who is in them. The
/// built-in groups never do, as they cannot be Admin.
pub fn has_admin(who: &Who, way: &[Step<'_>], has_signed_in: impl Fn(UserId) -> bool) -> bool {
    if way.len() == 1 {
        return true;
    }
    if access(who, way).is_admin_of_all() {
        return true;
    }
    let mut users = Vec::new();
    for step in way {
        for grant in step.grants {
            if let Principal::User(id) = grant.principal
                && !users.contains(&id)
            {
                users.push(id);
            }
        }
        if !step.inherits {
            break;
        }
    }
    users.into_iter().any(|id| {
        has_signed_in(id) && access(&Who::only(Principal::User(id)), way).is_admin_of_all()
    })
}
