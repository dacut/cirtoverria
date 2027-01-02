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
//! many groups to list. RFC 7518, section 3.3, has the smallest RSA key. A login server signs
//! other things with the same keys, which must not pass for an ID token: RFC 8725, sections 3.11
//! and 3.12, says to tell them apart by `typ` and by what only they have, RFC 9068 has the `typ`
//! of an access token, and OpenID Connect Back-Channel Logout 1.0, section 2.4, has the `events`
//! of a token that says that somebody signed out. Not every login server says what its access
//! tokens are. Those are told apart by who they are for.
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
    jsonwebtoken::{Algorithm, DecodingKey, crypto::aws_lc::DEFAULT_PROVIDER},
    serde_json::{Map, Value},
    std::{
        error::Error,
        fmt::{self, Debug, Display, Formatter},
        str::FromStr as _,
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

    /// Says what is wrong with these, if they can never work. The server should ask before it
    /// starts, as [`check`] does not.
    pub fn problem(&self) -> Option<BadOptions> {
        let claim = match &self.groups {
            GroupsFrom::Token { claim } => Some(claim),
            GroupsFrom::Proxy if self.proxy_secret.is_none() => {
                return Some(BadOptions::GroupsWithoutSecret);
            }
            GroupsFrom::Proxy => None,
        };
        let mut texts =
            [&self.issuer, &self.audience, &self.subject_claim].into_iter().chain(claim);
        texts.any(|text| text.is_empty()).then_some(BadOptions::Empty)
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
    ///
    /// The secret shows that the request came through the proxy, and not that the proxy wrote
    /// this header. So the proxy has to replace or remove one that a client made up, also for
    /// a user who is in no group.
    Proxy,
}

/// Why [`Options`] cannot be used.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BadOptions {
    /// The issuer, the audience, or the name of a claim is empty.
    Empty,

    /// Groups are to come from the proxy, and there is no secret that shows that they do. So
    /// nobody's groups would ever be known.
    GroupsWithoutSecret,
}

impl Display for BadOptions {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Empty => "the issuer, the audience, and the names of claims cannot be empty",
            Self::GroupsWithoutSecret => {
                "groups from the proxy need a secret that shows that they are from the proxy"
            }
        })
    }
}

impl Error for BadOptions {}

/// What a request has that says who it is from.
#[derive(Clone, Copy)]
pub struct Request<'a> {
    /// The signed token.
    pub token: &'a str,

    /// What the header for the proxy's secret has, if it is there.
    pub proxy_secret: Option<&'a str>,

    /// What the header for the groups has, if it is there.
    pub proxy_groups: Option<&'a str>,
}

// Whoever has the token or the secret can be the user, or make up groups. So neither ends up in
// a log.
impl Debug for Request<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let hidden = |secret: Option<&str>| secret.map(|_| "..");
        f.debug_struct("Request")
            .field("token", &"..")
            .field("proxy_secret", &hidden(self.proxy_secret))
            .field("proxy_groups", &self.proxy_groups)
            .finish()
    }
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

    /// Until when a request like this one is believed, so when the user has to sign in again at
    /// the latest. That is when the session ends, or before, when the token expires and the
    /// request does not have the secret of the proxy.
    pub good_until: u64,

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

    /// It is something else that the login server signs, and not what says who signed in.
    Kind,

    /// The key set has no key for it.
    UnknownKey,

    /// The key set has no key for it, and it says that it has expired. Nobody has checked who
    /// says so.
    ExpiredUnknownKey,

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
        matches!(self, Self::UnknownKey | Self::ExpiredUnknownKey)
    }

    /// The same as [`is_sign_in_again`](Self::is_sign_in_again), for a server that has just
    /// fetched the keys of the login server. An expired token still counts for the proxy, for
    /// hours, and the login server may have dropped its key since. A new token is signed with a
    /// key that it has. Somebody who made the token up is told the same, which gets them nothing.
    pub fn is_sign_in_again_with_newest_keys(&self) -> bool {
        self.is_sign_in_again() || matches!(self, Self::ExpiredUnknownKey)
    }
}

impl Display for Refusal {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed => f.write_str("this is not a signed token"),
            Self::Algorithm => {
                f.write_str("the token is signed in a way that is not accepted or not its key's")
            }
            Self::Kind => f.write_str("the token is not one that says who signed in"),
            Self::UnknownKey => f.write_str("the login server's keys have none for the token"),
            Self::ExpiredUnknownKey => f.write_str(
                "the login server's keys have none for the token, which says that it has expired",
            ),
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
    let claims = match verified(request.token, keys) {
        Ok(claims) => Claims(claims),
        // The server has to fetch the keys before this means anything, as for any key that
        // is not known. After that, it is not the mistake in the configuration that it is for
        // a token that has not expired.
        Err(Refusal::UnknownKey) if says_expired(request.token, now, options.leeway) => {
            return Err(Refusal::ExpiredUnknownKey);
        }
        Err(refusal) => return Err(refusal),
    };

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
    let good_until = match is_from_proxy {
        true => session_ends,
        false => session_ends.min(expires.saturating_add(options.leeway)),
    };
    if now >= good_until {
        return Err(Refusal::Expired);
    }

    let subject = claims.text(&options.subject_claim);
    let subject = subject.filter(|subject| (1..=MAX_SUBJECT_BYTES).contains(&subject.len()));
    let subject = subject.ok_or_else(|| missing(&options.subject_claim))?;

    let groups = match &options.groups {
        GroupsFrom::Token { claim } => claims.groups(claim)?,
        GroupsFrom::Proxy if is_from_proxy => {
            let names = request.proxy_groups.unwrap_or_default().split(',');
            Groups::Known(sorted(names.map(str::trim)))
        }
        GroupsFrom::Proxy => Groups::Unknown(WhyUnknown::NotFromProxy),
    };
    let named = |claim| claims.text(claim).filter(|name| !name.is_empty());
    let name = named("name").or_else(|| named("preferred_username"));
    Ok(Identity {
        issuer: options.issuer.clone(),
        subject: subject.to_owned(),
        name: name.map(str::to_owned),
        email: claims.email(&options.trusted_email_domains).map(str::to_owned),
        domain: claims.text("hd").map(str::to_owned),
        groups,
        session_began: issued,
        session_ends,
        good_until,
        // Nothing here depends on it, so one that is not a time is as good as none.
        signed_in: claims.time("auth_time").ok().flatten(),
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
    let header = decoded(head)?;
    // Nothing that a header can say has to be understood (`crit`) is understood here, and
    // neither is a body that is not encoded (`b64`, RFC 7797), which needs the first.
    if header.contains_key("crit") || header.contains_key("b64") {
        return Err(Refusal::Malformed);
    }
    // A login server signs other things with the same keys, such as the word that somebody has
    // signed out. Those that say what they are must not pass for somebody who signed in. The
    // kind is a media type, which can be without its "application/" (RFC 7515, section 4.1.9).
    let is_plain = match header.get("typ") {
        None => true,
        Some(kind) => kind.as_str().is_some_and(|kind| {
            kind.eq_ignore_ascii_case("JWT") || kind.eq_ignore_ascii_case("application/jwt")
        }),
    };
    if !is_plain {
        return Err(Refusal::Kind);
    }
    let algorithm = header.get("alg").and_then(Value::as_str).ok_or(Refusal::Malformed)?;
    let algorithm = Algorithm::from_str(algorithm).map_err(|_| Refusal::Algorithm)?;
    if !ALGORITHMS.contains(&algorithm) {
        return Err(Refusal::Algorithm);
    }
    let id = match header.get("kid") {
        None => None,
        Some(id) => Some(id.as_str().ok_or(Refusal::Malformed)?),
    };
    let signature = URL_SAFE_NO_PAD.decode(signature).map_err(|_| Refusal::Malformed)?;
    // What is signed is the text as it came, not what it decodes to.
    let signed = &token.as_bytes()[..head.len() + 1 + body.len()];
    let is_signed_with = |key: &DecodingKey| {
        let verifier = (DEFAULT_PROVIDER.verifier_factory)(&algorithm, key);
        verifier.is_ok_and(|verifier| verifier.verify(signed, &signature).is_ok())
    };
    // Several keys can have the same name, or none.
    if !keys.fitting(id, algorithm)?.into_iter().any(is_signed_with) {
        return Err(match id {
            Some(_) => Refusal::Signature,
            // Nothing says which key it was, so it may be one that is not here yet.
            None => Refusal::UnknownKey,
        });
    }
    let claims = decoded(body)?;
    if claims.contains_key("events") {
        return Err(Refusal::Kind);
    }
    Ok(claims)
}

/// A part of a token, which is a JSON object in Base64. If a name is there twice, the last one
/// counts, which RFC 7515 allows. Nothing else reads the part, so nothing can read it otherwise.
fn decoded(part: &str) -> Result<Map<String, Value>, Refusal> {
    let json = URL_SAFE_NO_PAD.decode(part).map_err(|_| Refusal::Malformed)?;
    serde_json::from_slice(&json).map_err(|_| Refusal::Malformed)
}

/// Whether a token says that it has expired. Nobody has checked who says so, so this is only
/// good for choosing between two ways to refuse it.
fn says_expired(token: &str, now: u64, leeway: u64) -> bool {
    let claims = token.split('.').nth(1).and_then(|body| decoded(body).ok()).map(Claims);
    let expires = claims.and_then(|claims| claims.time("exp").ok().flatten());
    expires.is_some_and(|expires| now >= expires.saturating_add(leeway))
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
