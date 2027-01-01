//! Who asks for something.

use crate::{Principal, UserId};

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

/// Somebody who asks for something: the principals that they are. A grant for any of these is one
/// for them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Who {
    principals: Vec<Principal>,
}

impl Who {
    /// Somebody who has not signed in.
    pub fn stranger(built_in: BuiltInGroups) -> Self {
        Self { principals: built_in.everyone.then_some(Principal::Everyone).into_iter().collect() }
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
        Self { principals }
    }

    /// The principals that they are.
    pub fn principals(&self) -> &[Principal] {
        &self.principals
    }

    /// Whether a grant for `principal` is one for them.
    pub fn is(&self, principal: &Principal) -> bool {
        self.principals.contains(principal)
    }

    /// Somebody who is `principal` and nothing else.
    pub(crate) fn only(principal: Principal) -> Self {
        Self { principals: vec![principal] }
    }
}
