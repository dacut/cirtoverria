//! Who has signed in.

use {
    crate::{CatalogError, CatalogErrorKind, MAX_PRINCIPAL_BYTES, Result},
    cva_access::UserId,
    std::time::SystemTime,
};

/// The most bytes in the name of a user.
pub const MAX_USER_NAME_BYTES: usize = 400;

/// The most bytes in the address of a user. No address that mail gets to is longer (RFC 5321,
/// section 4.5.3.1.3, less the two brackets).
pub const MAX_ADDRESS_BYTES: usize = 254;

/// What a login server knows somebody by: its own name, and the one that it has for them. Nothing
/// else in a token tells a user from all others for good.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Identity {
    /// The login server, as its tokens name it (`iss`).
    pub issuer: String,

    /// The user there (`sub`, or what the server is told to take in its place).
    pub subject: String,
}

/// Somebody who has signed in at least once.
///
/// Grants are for the [ID](UserId), which is ours, and not for an [`Identity`], so they stay when
/// a company moves to another login server and its users are linked to the new one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct User {
    /// What tells them from others here.
    pub id: UserId,

    /// What login servers know them by, in order. There is at least one.
    pub identities: Vec<Identity>,

    /// What they are called, if the login server said so the last time.
    pub name: Option<String>,

    /// Their address, if the login server said the last time that it is theirs.
    pub address: Option<String>,

    /// When the latest of their sessions began. A catalog may only keep this to the microsecond.
    pub signed_in: SystemTime,

    /// The login server of that session, which the groups are of.
    pub signed_in_with: String,

    /// The groups that they were in then, in order and each once, or `None` if the login server
    /// did not say. That is not the same as being in none.
    pub groups: Option<Vec<String>>,

    /// Since when they are blocked, if they are. Whoever is blocked is treated like somebody who
    /// has not signed in.
    pub blocked_since: Option<SystemTime>,
}

/// Somebody has signed in, and a session began.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SignIn {
    /// A new random ID, which becomes theirs if nobody has the identity yet.
    pub new_id: UserId,

    /// Who the login server says that it is.
    pub identity: Identity,

    /// What they are called, if the login server says so.
    pub name: Option<String>,

    /// Their address. Only one that the login server can be believed for belongs here.
    pub address: Option<String>,

    /// When the session began.
    pub at: SystemTime,

    /// The groups that they are in, or `None` if the login server did not say.
    pub groups: Option<Vec<String>>,
}

fn is_kept(text: &str, most: usize) -> bool {
    !text.is_empty() && text.len() <= most && !text.contains('\0')
}

impl Identity {
    /// Fails if a catalog cannot keep this: the issuer and the subject need 1 to
    /// [`MAX_PRINCIPAL_BYTES`] each, without NUL. A database has both in keys.
    pub fn check(&self) -> Result<()> {
        if is_kept(&self.issuer, MAX_PRINCIPAL_BYTES) && is_kept(&self.subject, MAX_PRINCIPAL_BYTES)
        {
            return Ok(());
        }
        let message = format!(
            "the issuer and the subject of a user need 1 to {MAX_PRINCIPAL_BYTES} bytes each"
        );
        Err(CatalogError::new(CatalogErrorKind::InvalidPrincipal, message))
    }
}

impl SignIn {
    /// What a catalog keeps of this. Fails if the [identity](Identity::check) cannot be kept.
    ///
    /// The rest is not a reason to keep somebody out, so what cannot be kept of it is left out: a
    /// name with more than [`MAX_USER_NAME_BYTES`], an address with more than
    /// [`MAX_ADDRESS_BYTES`] or without an `@`, either if it is empty or has a NUL, and groups
    /// that [no grant can be for](crate::check_principal). The groups are put in order, each once.
    pub fn kept(&self) -> Result<Self> {
        self.identity.check()?;
        let is_address =
            |address: &String| is_kept(address, MAX_ADDRESS_BYTES) && address.contains('@');
        let groups = self.groups.as_ref().map(|groups| {
            let mut groups: Vec<String> =
                groups.iter().filter(|name| is_kept(name, MAX_PRINCIPAL_BYTES)).cloned().collect();
            groups.sort();
            groups.dedup();
            groups
        });
        Ok(Self {
            new_id: self.new_id,
            identity: self.identity.clone(),
            name: self.name.clone().filter(|name| is_kept(name, MAX_USER_NAME_BYTES)),
            address: self.address.clone().filter(is_address),
            at: self.at,
            groups,
        })
    }
}

/// What addresses are compared by: two that only differ in case are the same.
pub fn address_key(address: &str) -> String {
    address.to_lowercase()
}
