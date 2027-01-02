//! Who somebody is on a shared server, from what the proxy in front of it sends.
//!
//! `docs/permissions.md` has the plan, in "Signing in" and "Who somebody is". A proxy signs
//! users in at a login server with OpenID Connect, and adds the login server's signed token to
//! each of their requests. [`check`] says whether such a token is one to believe, and who it is
//! for ([`Identity`]): the issuer and the subject, the groups, and when the session began and
//! ends. If not, it says why ([`Refusal`]), and whether signing in again would help.
//!
//! The server believes nothing else about a request, with one exception. A proxy can send the
//! groups of a user in a header, for login servers that leave them out of the token. A header is
//! not signed, so the proxy also sends a [secret](ProxySecret) that only it and the server know.
//! The same secret lets a token through that has expired while the session has not.
//!
//! The rules are those of OpenID Connect Core 1.0, section 3.1.3.7 (what to check in an ID
//! token), section 5.6.2 (claims that are somewhere else), and section 5.7 (which claims
//! identify a user), of RFC 7515 and RFC 7519 (signed tokens), and of RFC 7517 (key sets).
//! Microsoft's reference for the claims of ID tokens says how Entra tells that a user is in too
//! many groups to list.
//!
//! Signatures are checked by `jsonwebtoken` with AWS-LC. Only signatures with a public key are
//! accepted: RSA with 2048 bits or more, ECDSA with P-256 or P-384, and Ed25519. A token that
//! says it is signed with a shared secret, or not at all, is refused, whatever the keys are.
//!
//! Nothing here reads a clock, asks a network, or keeps anything. The server fetches the keys,
//! and says what time it is.

mod claims;
mod keys;
mod proxy;

use {
    crate::claims::Claims,
    base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD},
    jsonwebtoken::{Algorithm, crypto::aws_lc::DEFAULT_PROVIDER, decode_header},
    serde_json::{Map, Value},
    std::{
        error::Error,
        fmt::{self, Display, Formatter},
    },
};

pub use {
    keys::{Keys, NotAKeySet},
    proxy::{ProxySecret, TooShort},
};

/// The ways to sign a token that are accepted. All of them need a private key to sign, so nobody
/// can make a token from what the key set has.
const ALGORITHMS: [Algorithm; 9] = [
    Algorithm::RS256,
    Algorithm::RS384,
    Algorithm::RS512,
    Algorithm::PS256,
    Algorithm::PS384,
    Algorithm::PS512,
    Algorithm::ES256,
    Algorithm::ES384,
    Algorithm::EdDSA,
];

/// The longest that a subject can be. OpenID Connect allows 255 ASCII characters.
const MAX_SUBJECT_BYTES: usize = 255;

/// What the configuration of a server says about its login server and proxy.
#[derive(Clone, Debug)]
pub struct Options {
    /// The login server, exactly as its tokens name it (`iss`).
    pub issuer: String,

    /// Who the tokens have to be for (`aud`). This is the client ID that the proxy has at the
    /// login server.
    pub audience: String,

    /// The claim that tells users apart, together with the issuer. It is `sub`, unless the login
    /// server is Microsoft Entra. There, `sub` is another one for each application, so
    /// registering the server again would make everybody somebody new, and it has to be `oid`.
    pub subject_claim: String,

    /// Where the groups of a user are.
    pub groups: GroupsFrom,

    /// The domains of addresses that this login server is believed for, also if the token does
    /// not say that an address is verified. Entra never says so.
    pub trusted_email_domains: Vec<String>,

    /// How many seconds the clocks of the login server and this server can be apart.
    pub leeway: u64,

    /// The longest that a session lasts, in seconds, from when the token was issued. This only
    /// ends sessions if the proxy does not renew tokens.
    pub longest_session: u64,

    /// What the proxy sends with each request to show that it is the proxy.
    pub proxy_secret: Option<ProxySecret>,
}

impl Options {
    /// For a login server and the client ID that the proxy has there: the subject is `sub`, the
    /// groups are in the claim `groups`, the clocks can be a minute apart, and a session lasts
    /// for 8 hours.
    pub fn new(issuer: impl Into<String>, audience: impl Into<String>) -> Self {
        Self {
            issuer: issuer.into(),
            audience: audience.into(),
            subject_claim: "sub".into(),
            groups: GroupsFrom::Token { claim: "groups".into() },
            trusted_email_domains: Vec::new(),
            leeway: 60,
            longest_session: 8 * 60 * 60,
            proxy_secret: None,
        }
    }
}

/// Where the groups of a user are.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GroupsFrom {
    /// In a claim of the token, as a list.
    Token {
        /// Its name, such as `groups`.
        claim: String,
    },

    /// In a header that the proxy adds, with commas in between. This only counts together with
    /// the [secret](Options::proxy_secret). It must not be used where the name of a group can
    /// have a comma, as in LDAP.
    Proxy,
}

/// What a request has that says who it is from.
#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    /// The signed token.
    pub token: &'a str,

    /// What the header for the proxy's secret has, if it is there.
    pub proxy_secret: Option<&'a str>,

    /// What the header for the groups has, if it is there.
    pub proxy_groups: Option<&'a str>,
}

/// Who a request is from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Identity {
    /// The login server. Together with the subject, this is the user.
    pub issuer: String,

    /// What the login server calls the user. It never gives this to somebody else.
    pub subject: String,

    /// What to call the user where people read it. It says nothing about who they are.
    pub name: Option<String>,

    /// The address of the user, if it is one that counts: the token says that it is verified,
    /// or the login server is [believed](Options::trusted_email_domains) for its domain.
    pub email: Option<String>,

    /// The organization that the account belongs to, for login servers that say so (`hd`).
    pub domain: Option<String>,

    /// The groups that the user is in, as the login server names them.
    pub groups: Groups,

    /// When the session began, in seconds since 1970: when the token was issued.
    pub session_began: u64,

    /// When the session has to end, whether or not the proxy still has it.
    pub session_ends: u64,

    /// When the user last proved to the login server who they are, if the token says so
    /// (`auth_time`). This can be long before the session began.
    pub signed_in: Option<u64>,
}

/// The groups that somebody is in.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Groups {
    /// These, in order and each once. None, if the list is empty.
    Known(Vec<String>),

    /// Nobody said. That is not the same as none: the user may lose access without having left
    /// any group, and has to be told why.
    Unknown(WhyUnknown),
}

/// Why the groups of somebody are not known.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WhyUnknown {
    /// The login server says that they are too many for the token.
    TooMany,

    /// They are to come from the proxy, and the request did not have its secret.
    NotFromProxy,
}

/// Why a token is not believed.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Refusal {
    /// It is not a signed token at all.
    Malformed,

    /// It is signed in a way that is not accepted, or that does not fit its key.
    Algorithm,

    /// The key set has no key for it, or several that it could be.
    UnknownKey,

    /// The signature is not one of its key.
    Signature,

    /// It is from another login server.
    Issuer,

    /// It is for somebody else than this server's proxy.
    Audience,

    /// A claim that is needed is missing, or is not what it has to be.
    Claim(String),

    /// It is from the future, by more than the clocks can be apart.
    NotYet,

    /// It has expired, and the request does not show that it is from the proxy.
    Expired,

    /// The session has lasted as long as one can.
    SessionOver,

    /// The request has a secret for the proxy, and it is the wrong one.
    ProxySecret,
}

impl Refusal {
    /// Whether signing in again gives a token that is accepted. For every other refusal, it
    /// would give the same again: the configuration is wrong, or somebody made the token up.
    pub fn is_sign_in_again(&self) -> bool {
        matches!(self, Self::Expired | Self::SessionOver)
    }

    /// Whether newer keys of the login server could make the token good. Login servers change
    /// their keys now and then.
    pub fn may_need_new_keys(&self) -> bool {
        matches!(self, Self::UnknownKey)
    }
}

impl Display for Refusal {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed => f.write_str("this is not a signed token"),
            Self::Algorithm => {
                f.write_str("the token is signed in a way that is not accepted or not its key's")
            }
            Self::UnknownKey => f.write_str("the login server's keys have none for the token"),
            Self::Signature => f.write_str("the signature of the token is not that of its key"),
            Self::Issuer => f.write_str("the token is from another login server"),
            Self::Audience => f.write_str("the token is for another application"),
            Self::Claim(claim) => {
                write!(f, "the claim {claim:?} of the token is missing or not what it has to be")
            }
            Self::NotYet => f.write_str("the token is from the future"),
            Self::Expired => f.write_str("the token has expired"),
            Self::SessionOver => f.write_str("the session has lasted as long as one can"),
            Self::ProxySecret => f.write_str("the secret of the proxy is not the right one"),
        }
    }
}

impl Error for Refusal {}

/// Says who a request is from, if its token is one to believe at `now`, in seconds since 1970.
///
/// The token has to be signed with one of `keys`, be from the login server and for the proxy
/// that `options` name, and be of a session that has not ended. A token that has expired still
/// counts until then, but only if the request has the secret of the proxy. Otherwise, a token
/// that leaked would be good for as long as a session can last.
pub fn check(
    request: &Request<'_>,
    keys: &Keys,
    options: &Options,
    now: u64,
) -> Result<Identity, Refusal> {
    let is_from_proxy = match (&options.proxy_secret, request.proxy_secret) {
        (Some(secret), Some(given)) if secret.is(given) => true,
        // Somebody guesses, or the proxy and the server were told different secrets. Going on
        // without would hide the second.
        (Some(_), Some(_)) => return Err(Refusal::ProxySecret),
        _ => false,
    };
    let claims = Claims(verified(request.token, keys)?);

    if claims.text("iss") != Some(options.issuer.as_str()) {
        return Err(Refusal::Issuer);
    }
    if !claims.is_for(&options.audience) {
        return Err(Refusal::Audience);
    }

    let issued = claims.time("iat")?.ok_or_else(|| missing("iat"))?;
    let expires = claims.time("exp")?.ok_or_else(|| missing("exp"))?;
    let not_before = claims.time("nbf")?.map_or(issued, |time| time.max(issued));
    if not_before > now.saturating_add(options.leeway) {
        return Err(Refusal::NotYet);
    }
    let session_ends = issued.saturating_add(options.longest_session);
    if now >= session_ends {
        return Err(Refusal::SessionOver);
    }
    if now >= expires.saturating_add(options.leeway) && !is_from_proxy {
        return Err(Refusal::Expired);
    }

    let subject = claims.text(&options.subject_claim);
    let subject = subject.filter(|subject| (1..=MAX_SUBJECT_BYTES).contains(&subject.len()));
    let subject = subject.ok_or_else(|| missing(&options.subject_claim))?;

    let groups = match &options.groups {
        GroupsFrom::Token { claim } => claims.groups(claim)?,
        GroupsFrom::Proxy if is_from_proxy => {
            Groups::Known(sorted(request.proxy_groups.unwrap_or_default().split(',')))
        }
        GroupsFrom::Proxy => Groups::Unknown(WhyUnknown::NotFromProxy),
    };
    let name = claims.text("name").or_else(|| claims.text("preferred_username"));
    Ok(Identity {
        issuer: options.issuer.clone(),
        subject: subject.to_owned(),
        name: name.filter(|name| !name.is_empty()).map(str::to_owned),
        email: claims.email(&options.trusted_email_domains).map(str::to_owned),
        domain: claims.text("hd").map(str::to_owned),
        groups,
        session_began: issued,
        session_ends,
        signed_in: claims.time("auth_time")?,
    })
}

/// The claims of a token, if it is signed with one of the keys.
fn verified(token: &str, keys: &Keys) -> Result<Map<String, Value>, Refusal> {
    let mut parts = token.split('.');
    let (Some(head), Some(body), Some(signature), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(Refusal::Malformed);
    };
    let header = decode_header(token).map_err(|_| Refusal::Malformed)?;
    // Nothing that a header can say has to be understood (`crit`) is understood here, and
    // neither is a body that is not encoded (`b64`, RFC 7797), which needs the first.
    if header.crit.is_some() || header.extras.inner().contains_key("b64") {
        return Err(Refusal::Malformed);
    }
    if !ALGORITHMS.contains(&header.alg) {
        return Err(Refusal::Algorithm);
    }
    let key = keys.find(header.kid.as_deref(), header.alg)?;
    let signature = URL_SAFE_NO_PAD.decode(signature).map_err(|_| Refusal::Malformed)?;
    // What is signed is the text as it came, not what it decodes to.
    let signed = &token.as_bytes()[..head.len() + 1 + body.len()];
    let verifier =
        (DEFAULT_PROVIDER.verifier_factory)(&header.alg, key).map_err(|_| Refusal::Algorithm)?;
    verifier.verify(signed, &signature).map_err(|_| Refusal::Signature)?;

    let body = URL_SAFE_NO_PAD.decode(body).map_err(|_| Refusal::Malformed)?;
    serde_json::from_slice(&body).map_err(|_| Refusal::Malformed)
}

fn missing(claim: &str) -> Refusal {
    Refusal::Claim(claim.to_owned())
}

/// The names that are not empty, in order and each once.
fn sorted<'a>(names: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut names: Vec<_> = names.filter(|name| !name.is_empty()).map(str::to_owned).collect();
    names.sort();
    names.dedup();
    names
}
