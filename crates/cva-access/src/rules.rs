//! What somebody can do with an item, from the grants on it and on the folders that it is in.

use crate::{Action, Actions, Grant, ItemKind, Principal, UserId, Who};

/// A folder or a project with the grants on it, as a step on the way from an item up to the root.
///
/// A way has the item first, then the folder that it is in, and so on, with the root last. It has
/// all of them, also those above an item that does not inherit. A way that does not end at the
/// root, or that cannot be for another reason, allows nothing.
#[derive(Clone, Copy, Debug)]
pub struct Step<'a> {
    /// What it is. Only the first of a way can be a project.
    pub kind: ItemKind,

    /// Whether it is the root, which is the one folder that is in no other. The last of a way
    /// is, and no other. This has to come from the item, and not from where it is in the way.
    pub is_root: bool,

    /// Whether the grants on the folders that it is in are for it too.
    pub inherits: bool,

    /// The grants on it, in any order.
    pub grants: &'a [Grant],
}

/// What somebody can do with an item. [`access`] works it out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Access {
    kind: ItemKind,

    /// What they can do with the item, with what that includes.
    here: Actions,

    /// What they can do with whatever is in the folder and inherits: with the folders, and with
    /// the projects. None for a project, which has nothing in it.
    below: Actions,
}

impl Access {
    /// Nothing at all.
    const fn none(kind: ItemKind) -> Self {
        Self { kind, here: Actions::NONE, below: Actions::NONE }
    }

    /// Whether they can do this with the item. Nobody can do with a folder what is for projects,
    /// or the other way around.
    pub const fn can(&self, action: Action) -> bool {
        self.here.contains(action)
    }

    /// Whether they are an Admin of the item: whether they can do everything with it and with
    /// whatever inherits from it. That is the folder, the folders in it, and the projects in
    /// these. It is what the bundle Admin gives, and what whoever creates something gets.
    ///
    /// This is what it takes to switch whether the item inherits, and to move it if it does.
    /// Both change who can do what with everything below it, as a grant for everything below
    /// does, and whoever has less would give or take what they do not have. It is asked of the
    /// item as it is before the change: afterwards, they may be an Admin by the grants that the
    /// change let in.
    pub const fn is_admin(&self) -> bool {
        match self.kind {
            ItemKind::Folder => self.below.has_all(Actions::ALL),
            ItemKind::Project => self.here.has_all(Actions::PROJECT),
        }
    }

    /// Whether they can make `grant` on the item, or take it away.
    ///
    /// They have to be able to change grants on the item. And nobody can give more than they
    /// have: they have to be able to do whatever the grant gives, wherever it gives it, and to
    /// change grants there too. For a grant on a folder that is for everything below, that is
    /// the folders below if it has actions for folders, and the projects below if it has actions
    /// for projects. So somebody who can do everything with this folder only can only change
    /// grants for this folder only. Otherwise, whoever looks after the root could give themselves
    /// everything.
    ///
    /// What their [role](Who::in_role) allows counts as theirs here too, while they have it. A
    /// grant that they make with it stays.
    ///
    /// A new grant takes the place of the one that the same principal has there with the same
    /// reach, which takes that one away: see [`Self::can_replace`]. Whether it is a grant that can
    /// be made at all is another question ([`Grant::check`]).
    pub fn can_change(&self, grant: &Grant) -> bool {
        if !self.can(Action::change_grants(self.kind)) {
            return false;
        }
        let gives = grant.gives(self.kind);
        match self.kind {
            // A project has nothing below it, and a grant for this folder only gives nothing
            // there.
            ItemKind::Project => self.here.has_all(gives),
            ItemKind::Folder if !grant.below => self.here.has_all(gives),
            ItemKind::Folder => {
                let folders = gives.only(Actions::FOLDER).is_empty()
                    || self.below.contains(Action::FolderChangeGrants);
                let projects = gives.only(Actions::PROJECT).is_empty()
                    || self.below.contains(Action::ProjectChangeGrants);
                self.below.has_all(gives) && folders && projects
            }
        }
    }

    /// Whether they can make `new` on the item in the place of `old`, which the same principal
    /// has there with the same reach. That takes `old` away, so they have to be able to change
    /// both. Otherwise, whoever can only give little could make an Admin a Viewer.
    pub fn can_replace(&self, old: &Grant, new: &Grant) -> bool {
        self.can_change(old) && self.can_change(new)
    }
}

/// What `who` can do with the first item of `way`.
///
/// Actions add up: they have whatever any grant gives them, as a user or through any group. The
/// grants on the item count, whatever they say about what is below. As long as an item inherits,
/// those on the folder that it is in count as well, if they are for what is below. A grant for
/// this folder only gives the actions for folders that it names one by one, and nothing else.
///
/// What their [role](Who::in_role) allows with every folder and project comes on top, whether
/// the item inherits or not.
///
/// If the way [cannot be](Step), the answer is nothing, whatever the grants on it are and
/// whatever their role is.
pub fn access(who: &Who, way: &[Step<'_>]) -> Access {
    let Some(item) = way.first() else { return Access::none(ItemKind::Project) };
    let mut access = Access::none(item.kind);
    if !is_whole(way) {
        return access;
    }
    let mut given = who.everywhere();
    let mut here_only = Actions::NONE;
    for (above, step) in way.iter().enumerate() {
        for grant in step.grants.iter().filter(|grant| who.is(&grant.principal)) {
            // A grant on a project is for it, whatever it says about what is below.
            if grant.below || step.kind == ItemKind::Project {
                given = given.and(grant.gives(step.kind));
            } else if above == 0 {
                here_only = here_only.and(grant.gives(step.kind));
            }
        }
        if !step.inherits {
            break;
        }
    }
    match item.kind {
        ItemKind::Project => access.here = given.only(Actions::PROJECT).with_included(),
        ItemKind::Folder => {
            access.here = given.and(here_only).only(Actions::FOLDER).with_included();
            access.below = given.with_included();
        }
    }
    access
}

/// Whether a way can be: it ends at the root and has it nowhere else, and all in it but the first
/// are folders.
fn is_whole(way: &[Step<'_>]) -> bool {
    let last = way.len().saturating_sub(1);
    let fits = |(at, step): (usize, &Step<'_>)| {
        let is_folder = step.kind == ItemKind::Folder;
        step.is_root == (at == last) && (is_folder || (at == 0 && !step.is_root))
    };
    !way.is_empty() && way.iter().enumerate().all(fits)
}

/// Whether the first item of `way` has an [Admin](Access::is_admin) who is somebody.
///
/// Everything but the root has to have one, so that somebody can always change its grants. This
/// is asked of the way as it would be after a change: without a grant, with a smaller grant in
/// its place, with an item that no longer inherits, or in another folder. A change that would
/// leave no Admin is refused. Only the item that is changed has to be asked about, as an Admin of
/// it is one of whatever inherits from it too.
///
/// The root needs none itself. So if the answer for it is no after a grant on it is taken away,
/// the change can still be made if each item in the root that inherits has an Admin then. That is
/// for the caller to ask, with the root as it would be.
///
/// A grant for this folder only never counts here. So taking one away needs no asking, for the
/// root or for any other folder.
///
/// The Admin has to be somebody. A grant for a user who never signed in, or for a group with a
/// mistake in its name, may be for nobody at all. So it has to be `who`, who makes the change, as
/// the user and through the groups of the login server that they are in, or another user for
/// whom `has_signed_in` says yes. That should say no for a user who is blocked or disabled, too.
/// Groups that `who` is not in do not count, as nobody knows who is in them.
///
/// What somebody has through the built-in groups does not count, for `who` either: a switch in
/// the configuration turns those off. And the [role](Who::in_role) of `who` does not count, as
/// they only have it for a while.
pub fn has_admin(who: &Who, way: &[Step<'_>], has_signed_in: impl Fn(UserId) -> bool) -> bool {
    if access(&who.named(), way).is_admin() {
        return true;
    }
    // Users with a grant anywhere on the way. Whether it counts for the item is for `access`.
    let mut users = Vec::new();
    for grant in way.iter().flat_map(|step| step.grants) {
        if let Principal::User(id) = grant.principal
            && !users.contains(&id)
        {
            users.push(id);
        }
    }
    users
        .into_iter()
        .any(|id| has_signed_in(id) && access(&Who::only(Principal::User(id)), way).is_admin())
}
