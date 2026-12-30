//! What somebody can do with the folders and projects of a shared server.
//!
//! `docs/permissions.md` has the plan. So far, this only has the words for it: [who](Principal) a
//! [`Grant`] is for, and what it gives. The rules that work out what somebody can do from the grants
//! on an item and on the folders that it is in come later.
//!
//! There are only grants. Nothing takes a permission away from somebody.
//!
//! Nothing here waits, reads a clock, or makes up an ID.

use {
    std::fmt::{self, Display, Formatter},
    uuid::Uuid,
};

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
