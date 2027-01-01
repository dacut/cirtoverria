//! What can be done, and the names for it.

use {
    crate::ItemKind,
    std::{
        fmt::{self, Display, Formatter},
        str::FromStr,
    },
};

/// Something that somebody can do with a folder or with a project. Each has a name such as
/// `project:Edit`, which starts with what it is done with.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Action {
    /// `folder:List`: see the names of what is in the folder.
    FolderList,

    /// `folder:CreateProject`: create projects in it.
    FolderCreateProject,

    /// `folder:CreateFolder`: create folders in it.
    FolderCreateFolder,

    /// `folder:Delete`: remove the folder if it is empty.
    FolderDelete,

    /// `folder:Rename`: give it another name.
    FolderRename,

    /// `folder:Move`: put it in another folder. If it inherits, that [takes
    /// more](crate::Access::is_admin).
    FolderMove,

    /// `folder:ChangeGrants`: make grants on it and take them away.
    /// [Which grants](crate::Access::can_change) is another question, and switching whether it
    /// inherits [takes more](crate::Access::is_admin).
    FolderChangeGrants,

    /// `project:View`: see the project, with changes that are not saved and earlier versions, and
    /// download or export it.
    ProjectView,

    /// `project:Comment`: add highlights and comments, and delete one's own.
    ProjectComment,

    /// `project:Edit`: change, save, rename, delete, and restore the project.
    ProjectEdit,

    /// `project:DeleteComments`: delete anybody's comments.
    ProjectDeleteComments,

    /// `project:DiscardChanges`: discard changes that others made and that are not saved. One's
    /// own take `project:Edit`.
    ProjectDiscardChanges,

    /// `project:Move`: put it in another folder. If it inherits, that [takes
    /// more](crate::Access::is_admin).
    ProjectMove,

    /// `project:ChangeGrants`: make grants on it and take them away.
    /// [Which grants](crate::Access::can_change) is another question, and switching whether it
    /// inherits [takes more](crate::Access::is_admin).
    ProjectChangeGrants,
}

impl Action {
    /// All of them, those for folders first.
    pub const ALL: [Self; 14] = [
        Self::FolderList,
        Self::FolderCreateProject,
        Self::FolderCreateFolder,
        Self::FolderDelete,
        Self::FolderRename,
        Self::FolderMove,
        Self::FolderChangeGrants,
        Self::ProjectView,
        Self::ProjectComment,
        Self::ProjectEdit,
        Self::ProjectDeleteComments,
        Self::ProjectDiscardChanges,
        Self::ProjectMove,
        Self::ProjectChangeGrants,
    ];

    const fn bit(self) -> u16 {
        1 << self as u16
    }

    /// What it is done with.
    pub const fn kind(self) -> ItemKind {
        match self {
            Self::FolderList
            | Self::FolderCreateProject
            | Self::FolderCreateFolder
            | Self::FolderDelete
            | Self::FolderRename
            | Self::FolderMove
            | Self::FolderChangeGrants => ItemKind::Folder,
            Self::ProjectView
            | Self::ProjectComment
            | Self::ProjectEdit
            | Self::ProjectDeleteComments
            | Self::ProjectDiscardChanges
            | Self::ProjectMove
            | Self::ProjectChangeGrants => ItemKind::Project,
        }
    }

    /// What it is called.
    pub const fn name(self) -> &'static str {
        match self {
            Self::FolderList => "folder:List",
            Self::FolderCreateProject => "folder:CreateProject",
            Self::FolderCreateFolder => "folder:CreateFolder",
            Self::FolderDelete => "folder:Delete",
            Self::FolderRename => "folder:Rename",
            Self::FolderMove => "folder:Move",
            Self::FolderChangeGrants => "folder:ChangeGrants",
            Self::ProjectView => "project:View",
            Self::ProjectComment => "project:Comment",
            Self::ProjectEdit => "project:Edit",
            Self::ProjectDeleteComments => "project:DeleteComments",
            Self::ProjectDiscardChanges => "project:DiscardChanges",
            Self::ProjectMove => "project:Move",
            Self::ProjectChangeGrants => "project:ChangeGrants",
        }
    }

    /// The action that it takes to change the grants on an item of this kind.
    pub const fn change_grants(on: ItemKind) -> Self {
        match on {
            ItemKind::Folder => Self::FolderChangeGrants,
            ItemKind::Project => Self::ProjectChangeGrants,
        }
    }
}

impl Display for Action {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A name that is not that of an action, or of a bundle.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnknownName;

impl FromStr for Action {
    type Err = UnknownName;

    /// Reads a name, in upper or lower case.
    fn from_str(name: &str) -> Result<Self, UnknownName> {
        Self::ALL
            .into_iter()
            .find(|action| action.name().eq_ignore_ascii_case(name))
            .ok_or(UnknownName)
    }
}

/// Some of the [actions](Action), or none.
///
/// This has what was put into it, and not what follows from that: see [`Self::with_included`].
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct Actions(u16);

impl Actions {
    /// None of them.
    pub const NONE: Self = Self(0);

    /// All of them.
    pub const ALL: Self = Self((1 << Action::ALL.len()) - 1);

    /// Those for folders.
    pub const FOLDER: Self = Self((1 << Action::ProjectView as u16) - 1);

    /// Those for projects.
    pub const PROJECT: Self = Self(Self::ALL.0 & !Self::FOLDER.0);

    /// Those for items of a kind.
    pub const fn of(kind: ItemKind) -> Self {
        match kind {
            ItemKind::Folder => Self::FOLDER,
            ItemKind::Project => Self::PROJECT,
        }
    }

    /// The same, and `action`.
    #[must_use]
    pub const fn with(self, action: Action) -> Self {
        Self(self.0 | action.bit())
    }

    /// These and those of `other`.
    #[must_use]
    pub const fn and(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Those of these that are also in `other`.
    #[must_use]
    pub const fn only(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// Whether `action` is one of them.
    pub const fn contains(self, action: Action) -> bool {
        self.0 & action.bit() != 0
    }

    /// Whether all of `other` are among them.
    pub const fn has_all(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Whether there are none.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// These, and those that they include.
    ///
    /// Whoever can do something with a project can see it. And whoever can do something with a
    /// folder can list it, since a name that is taken would otherwise tell that something is
    /// there. Only removing a folder does not include that: it has to be empty.
    #[must_use]
    pub const fn with_included(self) -> Self {
        let mut all = self;
        if !self.only(Self::PROJECT).is_empty() {
            all = all.with(Action::ProjectView);
        }
        let but_delete = Self(Self::FOLDER.0 & !Action::FolderDelete.bit());
        if !self.only(but_delete).is_empty() {
            all = all.with(Action::FolderList);
        }
        all
    }

    /// Those that there are, those for folders first.
    pub fn iter(self) -> impl Iterator<Item = Action> {
        Action::ALL.into_iter().filter(move |action| self.contains(*action))
    }
}

impl FromIterator<Action> for Actions {
    fn from_iter<I: IntoIterator<Item = Action>>(actions: I) -> Self {
        actions.into_iter().fold(Self::NONE, Self::with)
    }
}

/// Actions that belong together, under one name. A grant has the name, so a bundle that gets
/// another action in a later version gives it to whoever has the bundle.
///
/// Each has all that the one before it has.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Bundle {
    /// `project:View`.
    Viewer,

    /// Also `project:Comment`.
    Commenter,

    /// Also `project:Edit`.
    Editor,

    /// Every action, for folders and for projects.
    Admin,
}

impl Bundle {
    /// All of them, the smallest first.
    pub const ALL: [Self; 4] = [Self::Viewer, Self::Commenter, Self::Editor, Self::Admin];

    /// The actions in it.
    pub const fn actions(self) -> Actions {
        let viewer = Actions::NONE.with(Action::ProjectView);
        match self {
            Self::Viewer => viewer,
            Self::Commenter => viewer.with(Action::ProjectComment),
            Self::Editor => viewer.with(Action::ProjectComment).with(Action::ProjectEdit),
            Self::Admin => Actions::ALL,
        }
    }

    /// What it is called.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Viewer => "Viewer",
            Self::Commenter => "Commenter",
            Self::Editor => "Editor",
            Self::Admin => "Admin",
        }
    }
}

impl Display for Bundle {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for Bundle {
    type Err = UnknownName;

    /// Reads a name, in upper or lower case.
    fn from_str(name: &str) -> Result<Self, UnknownName> {
        Self::ALL
            .into_iter()
            .find(|bundle| bundle.name().eq_ignore_ascii_case(name))
            .ok_or(UnknownName)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets_of_actions() {
        let some: Actions = [Action::ProjectEdit, Action::FolderDelete].into_iter().collect();
        let listed: Vec<_> = some.iter().collect();
        assert_eq!(listed, [Action::FolderDelete, Action::ProjectEdit]);
        assert!(!some.contains(Action::FolderList) && !some.is_empty());
        assert!(Actions::NONE.is_empty() && Actions::NONE.iter().count() == 0);

        // Each action is for folders or for projects, as its name says.
        assert_eq!(Actions::FOLDER.and(Actions::PROJECT), Actions::ALL);
        assert!(Actions::FOLDER.only(Actions::PROJECT).is_empty());
        for action in Action::ALL {
            let kind = action.kind();
            assert!(Actions::of(kind).contains(action), "{action}");
            let start = if kind == ItemKind::Folder { "folder:" } else { "project:" };
            assert!(action.name().starts_with(start), "{action}");
            assert_eq!(action.name().to_lowercase().parse(), Ok(action));
        }
        assert_eq!("project:Admin".parse::<Action>(), Err(UnknownName));
        assert_eq!("EDITOR".parse(), Ok(Bundle::Editor));
        assert_eq!("project:Edit".parse::<Bundle>(), Err(UnknownName));
    }

    #[test]
    fn what_actions_include() {
        let included = |actions: &[Action]| {
            let all: Actions = actions.iter().copied().collect();
            all.with_included().iter().collect::<Vec<_>>()
        };
        assert_eq!(included(&[Action::FolderDelete]), [Action::FolderDelete]);
        assert_eq!(
            included(&[Action::FolderDelete, Action::FolderRename]),
            [Action::FolderList, Action::FolderDelete, Action::FolderRename]
        );
        assert_eq!(included(&[Action::ProjectMove]), [Action::ProjectView, Action::ProjectMove]);
        assert_eq!(included(&[]), []);
        // A bundle has all that the one before it has, and the last has everything.
        for pair in Bundle::ALL.windows(2) {
            assert!(pair[1].actions().has_all(pair[0].actions()) && pair[0] < pair[1]);
        }
        assert_eq!(Bundle::Admin.actions(), Actions::ALL);
    }
}
