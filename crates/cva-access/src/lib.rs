//! What somebody can do with the folders and projects of a shared server.
//!
//! `docs/permissions.md` has the plan. This has the words for it: [who](Principal) a [`Grant`] is
//! for, and what it gives. And it has the rules:
//!
//! - [`access`] works out what [somebody](Who) can do with an item, from the grants on it and on
//!   the folders that it is in. What comes of it ([`Access`]) also says which grants they can
//!   change there.
//! - [`Grant::check`] says whether a grant is one that can be made at all.
//! - [`has_admin`] says whether an item is left with somebody who can change its grants.
//!
//! There are only grants. Nothing takes a permission away from somebody.
//!
//! Nothing here waits, reads a clock, makes up an ID, or keeps anything. The catalog has the
//! grants, and the server asks these rules.

mod rules;
mod who;

use {
    std::{
        error::Error,
        fmt::{self, Display, Formatter},
    },
    uuid::Uuid,
};

pub use {
    rules::{Access, Step, access, has_admin},
    who::{BuiltInGroups, Who},
};

/// What something that grants can be on is.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ItemKind {
    /// Something that items are in.
    Folder,

    /// A design. For permissions, there is nothing inside it.
    Project,
}

/// Our own ID for a user. Whoever signs in is known by an issuer and a subject, and those can
/// change when a company moves to another login server. Grants are for this ID, so they stay.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct UserId(pub Uuid);

impl Display for UserId {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Who a [`Grant`] is for. A group cannot be taken for a user with the same name, as they are of
/// different kinds.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Principal {
    /// One user.
    User(UserId),

    /// Whoever the login server says is in a group.
    Group {
        /// The login server, as its tokens name it (`iss`). The same group ID means something else
        /// at another one.
        issuer: String,

        /// What the login server calls the group. This should be an ID and not a name, where there
        /// is one, as a name can be given to another group.
        id: String,
    },

    /// Whoever has signed in.
    AuthenticatedUsers,

    /// The same, and whoever has not signed in.
    Everyone,
}

impl Principal {
    /// The most that a grant for it can give: permissions for folders, and a role.
    ///
    /// Whoever has not signed in has no name for the history, and cannot be stopped. So everyone
    /// can only look. And whoever has signed in can be a stranger with an account, who must not
    /// be able to take a project from those who made it.
    pub(crate) fn most(&self) -> (FolderPermissions, Role) {
        match self {
            Self::Everyone => (FolderPermissions::NONE.with(FolderPermission::List), Role::Viewer),
            Self::AuthenticatedUsers => {
                let but_admin =
                    FolderPermission::ALL.into_iter().filter(|p| *p != FolderPermission::Admin);
                (but_admin.collect(), Role::Editor)
            }
            Self::User(_) | Self::Group { .. } => (FolderPermissions::ALL, Role::Admin),
        }
    }
}

/// Something that somebody can do with a project.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ProjectPermission {
    /// See the project, with changes that are not saved and earlier versions, and download or
    /// export it.
    View,

    /// Add highlights and comments, and delete one's own.
    Comment,

    /// Change, save, rename, delete, and restore the project.
    Edit,

    /// Change grants, move the project, and delete anybody's comments.
    Admin,
}

/// What somebody can do with a project. Each role includes those before it.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Role {
    /// See the project, with changes that are not saved and earlier versions, and download or
    /// export it.
    Viewer,

    /// Also add highlights and comments, and delete one's own.
    Commenter,

    /// Also change, save, rename, delete, and restore the project.
    Editor,

    /// Also change grants, move the project, and delete anybody's comments.
    Admin,
}

impl Role {
    /// Whether somebody with the role can do this.
    pub fn allows(self, permission: ProjectPermission) -> bool {
        let needed = match permission {
            ProjectPermission::View => Self::Viewer,
            ProjectPermission::Comment => Self::Commenter,
            ProjectPermission::Edit => Self::Editor,
            ProjectPermission::Admin => Self::Admin,
        };
        self >= needed
    }
}

/// Something that somebody can do with a folder.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum FolderPermission {
    /// See the names of what is in the folder.
    List,

    /// Create projects in it.
    CreateProject,

    /// Create folders in it.
    CreateSubfolder,

    /// Remove the folder if it is empty.
    Delete,

    /// All of the above, and rename it, move it, and change its grants.
    Admin,
}

impl FolderPermission {
    /// All of them.
    pub const ALL: [Self; 5] =
        [Self::List, Self::CreateProject, Self::CreateSubfolder, Self::Delete, Self::Admin];

    const fn bit(self) -> u8 {
        1 << self as u8
    }
}

/// Some of the [permissions for a folder](FolderPermission), or none. This has what a grant says,
/// not what follows from it: a set with [`Admin`](FolderPermission::Admin) alone does not
/// [contain](Self::contains) the others.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct FolderPermissions(u8);

impl FolderPermissions {
    /// None of them.
    pub const NONE: Self = Self(0);

    /// All of them.
    pub const ALL: Self = Self((1 << FolderPermission::ALL.len()) - 1);

    /// The same, and `permission`.
    #[must_use]
    pub const fn with(self, permission: FolderPermission) -> Self {
        Self(self.0 | permission.bit())
    }

    /// Whether `permission` is one of them.
    pub const fn contains(self, permission: FolderPermission) -> bool {
        self.0 & permission.bit() != 0
    }

    /// Whether there are none.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// These, and those that they include. [`Admin`](FolderPermission::Admin) includes all.
    /// Whoever can create something in a folder can also list it, since a name that is taken
    /// would otherwise tell that something is there.
    #[must_use]
    pub const fn with_included(self) -> Self {
        if self.contains(FolderPermission::Admin) {
            Self::ALL
        } else if self.contains(FolderPermission::CreateProject)
            || self.contains(FolderPermission::CreateSubfolder)
        {
            self.with(FolderPermission::List)
        } else {
            self
        }
    }

    /// These and those of `other`.
    pub(crate) const fn and(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Those of these that are also in `other`.
    pub(crate) const fn only(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// Those that there are.
    pub fn iter(self) -> impl Iterator<Item = FolderPermission> {
        FolderPermission::ALL.into_iter().filter(move |permission| self.contains(*permission))
    }
}

impl FromIterator<FolderPermission> for FolderPermissions {
    fn from_iter<I: IntoIterator<Item = FolderPermission>>(permissions: I) -> Self {
        permissions.into_iter().fold(Self::NONE, Self::with)
    }
}

/// What somebody is allowed, on a folder or a project.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Grant {
    /// Who it is for.
    pub principal: Principal,

    /// On a folder, whether this is also for everything below it, and not for the folder alone. A
    /// principal can have one grant of each kind on the same item.
    pub below: bool,

    /// What they can do with the folder, and with those below it if this is for them too.
    pub folder: FolderPermissions,

    /// What they can do with the project, or with the projects below the folder.
    pub role: Option<Role>,
}

impl Grant {
    /// What whoever creates a folder or a project gets on it: everything, also for what is in it.
    /// It is a grant like any other, which can be seen and taken away.
    pub fn admin(principal: Principal, on: ItemKind) -> Self {
        let folder = match on {
            ItemKind::Folder => FolderPermissions::NONE.with(FolderPermission::Admin),
            ItemKind::Project => FolderPermissions::NONE,
        };
        Self { principal, below: true, folder, role: Some(Role::Admin) }
    }

    /// Fails if this is not a grant that can be made on a folder or on a project.
    ///
    /// Whether whoever makes it is allowed to is another question ([`Access::can_change`]).
    pub fn check(&self, on: ItemKind) -> Result<(), GrantError> {
        if self.folder.is_empty() && self.role.is_none() {
            return Err(GrantError::Nothing);
        }
        if on == ItemKind::Project && !(self.folder.is_empty() && self.below) {
            return Err(GrantError::NotAFolder);
        }
        if !self.below && self.role.is_some() {
            return Err(GrantError::RoleForThisFolderOnly);
        }
        let (folder, role) = self.principal.most();
        if self.folder.only(folder) != self.folder || self.role.is_some_and(|given| given > role) {
            return Err(GrantError::TooMuch);
        }
        Ok(())
    }
}

/// Why a grant cannot be [made](Grant::check).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum GrantError {
    /// It gives nothing.
    Nothing,

    /// It is on a project, and has permissions for folders or is for this folder only.
    NotAFolder,

    /// It has a role and is for this folder only. A role is for the projects in a folder and
    /// below, as a folder itself has nothing to edit.
    RoleForThisFolderOnly,

    /// It gives more than whoever it is for can have: everyone can list a folder and be a viewer,
    /// and whoever has signed in can be an editor, and cannot have the permission `admin`.
    TooMuch,
}

impl Display for GrantError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Nothing => "a grant has to give something",
            Self::NotAFolder => {
                "a project has no permissions for folders, and nothing below it that a grant \
                 could leave out"
            }
            Self::RoleForThisFolderOnly => {
                "a role is for the projects in the folder and below, so it cannot be for this \
                 folder only: make two grants"
            }
            Self::TooMuch => {
                "everyone can be a viewer and list a folder at most, and whoever has signed in \
                 can be an editor at most and cannot have the folder permission admin"
            }
        })
    }
}

impl Error for GrantError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets_of_permissions() {
        let some: FolderPermissions =
            [FolderPermission::Delete, FolderPermission::List].into_iter().collect();
        let listed: Vec<_> = some.iter().collect();
        assert_eq!(listed, [FolderPermission::List, FolderPermission::Delete]);
        assert!(!some.contains(FolderPermission::Admin) && !some.is_empty());
        let all: FolderPermissions = FolderPermission::ALL.into_iter().collect();
        assert_eq!(all.iter().count(), FolderPermission::ALL.len());
        assert!(FolderPermissions::NONE.is_empty() && FolderPermissions::NONE.iter().count() == 0);
    }
}
