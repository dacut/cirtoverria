//! What somebody can do with the folders and projects of a shared server.
//!
//! `docs/permissions.md` has the plan. This has the words for it: [who](Principal) a [`Grant`] is
//! for, and the [actions](Action) and [bundles](Bundle) of actions that it allows. And it has the
//! rules:
//!
//! - [`access`] works out what [somebody](Who) can do with an item, from the grants on it and on
//!   the folders that it is in. What comes of it ([`Access`]) also says which grants they can
//!   change there.
//! - [`Grant::check`] says whether a grant is one that can be made at all.
//! - [`has_admin`] says whether an item is left with somebody who can do everything with it.
//!
//! There are only grants, and they add up. Nothing takes an action away from somebody, and
//! whoever has no grant for something cannot do it.
//!
//! The words are those of AWS Identity and Access Management, as far as they fit: actions with
//! names like `project:Edit`, bundles in the place of its managed policies, and one
//! [role](Policy) that is assumed for a while. Its statements that deny, its policies on users and
//! groups, and its conditions are left out. `docs/permissions.md` says why.
//!
//! Nothing here waits, reads a clock, makes up an ID, or keeps anything. The catalog has the
//! grants, and the server asks these rules.

mod actions;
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
    actions::{Action, Actions, Bundle, UnknownName},
    rules::{Access, Step, access, has_admin},
    who::{BuiltInGroups, Policy, SystemAction, Who},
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
    /// The most that a grant for it can give.
    ///
    /// Whoever has not signed in has no name for the history, and cannot be stopped. So everyone
    /// can only look. And whoever has signed in can be a stranger with an account, who must not
    /// be able to take a project from those who made it, or a folder from where it is.
    pub(crate) fn most(&self) -> Actions {
        match self {
            Self::Everyone => Actions::NONE.with(Action::FolderList).with(Action::ProjectView),
            Self::AuthenticatedUsers => Bundle::Editor
                .actions()
                .with(Action::FolderList)
                .with(Action::FolderCreateProject)
                .with(Action::FolderCreateFolder)
                .with(Action::FolderDelete),
            Self::User(_) | Self::Group { .. } => Actions::ALL,
        }
    }
}

/// What somebody is allowed, on a folder or a project.
///
/// On a folder, the actions for folders are for it, and for the folders below it unless the
/// grant is for this folder only. Those for projects are for the projects below it. On a project,
/// only those for projects count.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Grant {
    /// Who it is for.
    pub principal: Principal,

    /// On a folder, whether this is also for everything below it, and not for the folder alone. A
    /// principal can have one grant of each kind on the same item.
    pub below: bool,

    /// The bundle of actions that it allows, if any.
    pub bundle: Option<Bundle>,

    /// The actions that it allows one by one, besides those of the bundle.
    pub actions: Actions,
}

impl Grant {
    /// What whoever creates a folder or a project gets on it: everything, also for what is in it.
    /// It is a grant like any other, which can be seen and taken away.
    pub const fn admin(principal: Principal) -> Self {
        Self { principal, below: true, bundle: Some(Bundle::Admin), actions: Actions::NONE }
    }

    /// The actions that it names, one by one or in its bundle. Which of these it gives depends
    /// on where it is, and on who it is for.
    pub fn allows(&self) -> Actions {
        self.bundle.map_or(Actions::NONE, Bundle::actions).and(self.actions)
    }

    /// What it gives after all: no more than whoever it is for [can have](Principal::most).
    /// Grants are refused that name more, but the rules do not rely on that.
    pub(crate) fn gives(&self) -> Actions {
        self.allows().only(self.principal.most())
    }

    /// Fails if this is not a grant that can be made on a folder or on a project.
    ///
    /// Whether whoever makes it is allowed to is another question ([`Access::can_change`]).
    pub fn check(&self, on: ItemKind) -> Result<(), GrantError> {
        if self.allows().is_empty() {
            return Err(GrantError::Nothing);
        }
        // A bundle has actions for projects, but not each has some for folders.
        let for_projects_only = |bundle: Bundle| bundle.actions().only(Actions::FOLDER).is_empty();
        match on {
            ItemKind::Project if !self.below || !self.actions.only(Actions::FOLDER).is_empty() => {
                return Err(GrantError::NotAFolder);
            }
            ItemKind::Folder
                if !self.below
                    && (!self.actions.only(Actions::PROJECT).is_empty()
                        || self.bundle.is_some_and(for_projects_only)) =>
            {
                return Err(GrantError::NothingForThisFolder);
            }
            ItemKind::Project | ItemKind::Folder => {}
        }
        if self.gives() != self.allows() {
            return Err(GrantError::TooMuch);
        }
        Ok(())
    }
}

/// Why a grant cannot be [made](Grant::check).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum GrantError {
    /// It allows nothing.
    Nothing,

    /// It is on a project, and has actions for folders one by one, or is for this folder only.
    NotAFolder,

    /// It is for this folder only, and has something that is only for projects. Those are in the
    /// folder and below, as a folder itself has nothing to edit.
    NothingForThisFolder,

    /// It allows more than whoever it is for can have: everyone can list folders and view
    /// projects, and whoever has signed in can also create and delete in folders, and comment on
    /// and edit projects.
    TooMuch,
}

impl Display for GrantError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Nothing => "a grant has to allow something",
            Self::NotAFolder => {
                "a project has no actions for folders, and nothing below it that a grant could \
                 leave out"
            }
            Self::NothingForThisFolder => {
                "what is for projects is for those in the folder and below, so it cannot be for \
                 this folder only: make two grants"
            }
            Self::TooMuch => {
                "everyone can list folders and view projects at most, and whoever has signed in \
                 can also create and delete in folders, and comment on and edit projects"
            }
        })
    }
}

impl Error for GrantError {}
