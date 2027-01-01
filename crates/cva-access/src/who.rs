//! Who asks for something.

use crate::{Action, Actions, Principal, UserId};

/// Which of the built-in groups a server uses. When one is off, the grants for it do nothing. So
/// one switch closes a server to the public.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct BuiltInGroups {
    /// Whether there is [`Principal::Everyone`].
    pub everyone: bool,

    /// Whether there is [`Principal::AuthenticatedUsers`].
    pub authenticated_users: bool,
}

impl Default for BuiltInGroups {
    /// A server is not for the public unless somebody says so, and is for whoever can sign in.
    fn default() -> Self {
        Self { everyone: false, authenticated_users: true }
    }
}

/// Something that is done with the server as a whole, and not with one folder or project. No
/// grant allows these: only a [role](Policy) does. Each has a name such as `system:BlockUsers`.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum SystemAction {
    /// `system:SeeGrants`: see who has which grants on any folder or project.
    SeeGrants,

    /// `system:SeeUsers`: see the users, when they last signed in, and what they have grants for.
    SeeUsers,

    /// `system:BlockUsers`: block a user and let them in again, and enable one who was disabled,
    /// with or without the grants that were removed then.
    BlockUsers,

    /// `system:GrantAdmin`: give somebody the bundle Admin on any folder or project, without
    /// having it.
    GrantAdmin,
}

impl SystemAction {
    /// What it is called.
    pub const fn name(self) -> &'static str {
        match self {
            Self::SeeGrants => "system:SeeGrants",
            Self::SeeUsers => "system:SeeUsers",
            Self::BlockUsers => "system:BlockUsers",
            Self::GrantAdmin => "system:GrantAdmin",
        }
    }
}

/// What a role allows whoever has assumed it, wherever they are. The one role so far is
/// SystemAdministrators.
///
/// This is not a grant. It is for every folder and project, whether they inherit or not, and it
/// is only there while somebody acts in the role.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Policy {
    /// What they can do with every folder and project.
    pub actions: Actions,

    /// What they can do with the server.
    pub system: Vec<SystemAction>,
}

impl Policy {
    /// What SystemAdministrators can do unless the configuration says otherwise: see the names of
    /// everything and who has which grants, look after users, and give somebody the bundle Admin.
    /// They cannot open a project, or change one.
    pub fn system_administrators() -> Self {
        Self {
            actions: Actions::NONE.with(Action::FolderList),
            system: vec![
                SystemAction::SeeGrants,
                SystemAction::SeeUsers,
                SystemAction::BlockUsers,
                SystemAction::GrantAdmin,
            ],
        }
    }
}

/// Somebody who asks for something: the principals that they are, and the role that they have
/// assumed, if any. A grant for any of these principals is one for them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Who {
    principals: Vec<Principal>,
    role: Policy,
}

impl Who {
    /// Somebody who has not signed in.
    pub fn stranger(built_in: BuiltInGroups) -> Self {
        Self::of(built_in.everyone.then_some(Principal::Everyone).into_iter().collect())
    }

    /// A user who has signed in at the login server `issuer`, which says that they are in
    /// `groups`.
    pub fn user(
        id: UserId,
        issuer: &str,
        groups: impl IntoIterator<Item = String>,
        built_in: BuiltInGroups,
    ) -> Self {
        let mut principals = vec![Principal::User(id)];
        let groups =
            groups.into_iter().map(|id| Principal::Group { issuer: issuer.to_owned(), id });
        principals.extend(groups);
        if built_in.authenticated_users {
            principals.push(Principal::AuthenticatedUsers);
        }
        if built_in.everyone {
            principals.push(Principal::Everyone);
        }
        Self::of(principals)
    }

    /// The same, acting in a role with this policy. Whether they may assume the role, and for how
    /// long, is for whoever calls this.
    #[must_use]
    pub fn in_role(self, policy: Policy) -> Self {
        Self { role: policy, ..self }
    }

    /// The same as the user and the groups of the login server alone: in no role, and not as one
    /// of a built-in group.
    pub(crate) fn named(&self) -> Self {
        let is_named = |principal: &&Principal| {
            matches!(principal, Principal::User(_) | Principal::Group { .. })
        };
        Self::of(self.principals.iter().filter(is_named).cloned().collect())
    }

    /// The principals that they are.
    pub fn principals(&self) -> &[Principal] {
        &self.principals
    }

    /// Whether a grant for `principal` is one for them.
    pub fn is(&self, principal: &Principal) -> bool {
        self.principals.contains(principal)
    }

    /// Whether their role allows this with the server.
    pub fn can(&self, action: SystemAction) -> bool {
        self.role.system.contains(&action)
    }

    /// What their role allows with every folder and project.
    pub(crate) const fn everywhere(&self) -> Actions {
        self.role.actions
    }

    /// Somebody who is `principal` and nothing else.
    pub(crate) fn only(principal: Principal) -> Self {
        Self::of(vec![principal])
    }

    fn of(principals: Vec<Principal>) -> Self {
        Self { principals, role: Policy::default() }
    }
}
