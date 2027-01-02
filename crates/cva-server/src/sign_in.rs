//! Who sent a request, on a server where users sign in.
//!
//! The server does not sign anybody in itself. A proxy in front of it does, and adds the token
//! that the login server made for the user to each of their requests. [`cva_identity`] says
//! whether a token can be believed. This reads the headers, keeps the keys of the login server,
//! and tells the catalog who has signed in.

use {
    crate::{error::ApiError, ids::random_uuid, login_keys::LoginKeys, renewal::Renewals},
    axum::{
        Json,
        extract::{Request, State},
        http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
        middleware::Next,
        response::{IntoResponse, Response},
    },
    cva_access::UserId,
    cva_catalog::{Catalog, CatalogErrorKind, Identity, SignIn},
    cva_identity::{BadOptions, Groups, GroupsFrom, Options, Refusal, WhyUnknown, check},
    cva_protocol::{ErrorInfo, UserInfo},
    std::{
        collections::HashMap,
        error::Error,
        fmt::{self, Debug, Display, Formatter},
        hash::{DefaultHasher, Hash as _, Hasher as _},
        sync::{Arc, Mutex, MutexGuard, PoisonError},
        time::{Duration, SystemTime},
    },
    tokio::{sync::Mutex as Turn, time::Instant},
    uuid::Uuid,
};

/// How long it can take until somebody who was blocked is refused. The catalog is not asked
/// more often than this about the same session.
const BLOCK_CHECK: Duration = Duration::from_secs(5);

/// The most sessions that are remembered. The others are looked up in the catalog again.
const MAX_SESSIONS: usize = 10_000;

/// How often the same thing is said to whoever runs the server.
const SAY_AGAIN: Duration = Duration::from_secs(60);

/// How many sessions can begin at the same time. Requests that may be of the same session wait
/// for each other, so that the catalog is told once.
const BEGINNINGS: usize = 64;

/// How users sign in: through a proxy, which adds the token of a login server to their requests.
///
/// The proxy has to replace or remove each of these headers in what it passes on, or users could
/// make them up. Only the proxy may reach the server.
#[derive(Clone, Debug)]
pub struct SignInOptions {
    /// How the tokens are checked.
    pub tokens: Options,

    /// Where the keys of the login server are, as a JSON Web Key Set. It has to be an address
    /// with HTTPS, or one of this computer.
    pub keys_url: String,

    /// The header that the proxy puts the token in, alone or after `Bearer`.
    pub token_header: String,

    /// The header that the proxy puts [its secret](Options::proxy_secret) in, if it has one.
    pub secret_header: String,

    /// The header that the proxy puts the groups of the user in, if they are
    /// [from there](GroupsFrom::Proxy).
    pub groups_header: String,

    /// Gets what whoever runs the server should know.
    pub log: Log,
}

impl SignInOptions {
    /// With the headers that oauth2-proxy uses for the token and the groups, and
    /// `Cirtoverria-Proxy-Secret` for the secret.
    pub fn new(tokens: Options, keys_url: impl Into<String>, log: Log) -> Self {
        Self {
            tokens,
            keys_url: keys_url.into(),
            token_header: "Authorization".to_owned(),
            secret_header: "Cirtoverria-Proxy-Secret".to_owned(),
            groups_header: "X-Forwarded-Groups".to_owned(),
            log,
        }
    }
}

/// Where lines go that whoever runs the server should read. No token or secret is in them, and
/// users are named by their IDs.
#[derive(Clone)]
pub struct Log(Arc<dyn Fn(&str) + Send + Sync>);

impl Log {
    /// One that gives each line to `write`.
    pub fn new(write: impl Fn(&str) + Send + Sync + 'static) -> Self {
        Self(Arc::new(write))
    }

    pub(crate) fn say(&self, line: &str) {
        (self.0)(line);
    }
}

impl Debug for Log {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str("Log")
    }
}

/// Why users cannot sign in as [`SignInOptions`] say.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum BadSignIn {
    /// The tokens cannot be checked like this.
    Tokens(BadOptions),

    /// This is not the name of a header, or it is there for two things.
    Header(String),

    /// The keys cannot be fetched from there. This says why.
    KeysUrl(String),

    /// The certificates that the system trusts cannot be read. This says why.
    Certificates(String),

    /// This is not Linux. Only there, the storage keeps the files of users apart.
    NotLinux,
}

impl Display for BadSignIn {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tokens(bad) => write!(f, "{bad}"),
            Self::Header(name) => {
                write!(f, "{name:?} is not the name of a header, or is there for two things")
            }
            Self::KeysUrl(why) => write!(f, "the keys of the login server cannot be at {why}"),
            Self::Certificates(why) => {
                write!(f, "the certificates that this system trusts cannot be read: {why}")
            }
            Self::NotLinux => f.write_str("a server where users sign in only runs on Linux"),
        }
    }
}

impl Error for BadSignIn {}

/// What a request has that says who it is from.
struct Sent {
    token: Option<String>,
    secret: Option<String>,
    groups: Option<String>,
}

/// A session that a token was seen of.
#[derive(Clone)]
struct Session {
    user: UserInfo,

    /// Whether the user is blocked, as of when the catalog was last asked.
    blocked: bool,
    asked: Instant,
}

/// The subject of a token and when it was issued, which is one session.
type SessionKey = (String, u64);

/// What tells who sent a request.
pub(crate) struct Gate {
    options: Options,
    token_header: HeaderName,
    secret_header: HeaderName,
    groups_header: HeaderName,
    keys: LoginKeys,
    catalog: Arc<dyn Catalog>,

    /// The connections that follow projects, which end for somebody who is blocked.
    renewals: Renewals,
    sessions: Mutex<HashMap<SessionKey, Session>>,

    /// One for the sessions that are beginning, by what their keys hash to.
    beginnings: [Turn<()>; BEGINNINGS],

    /// What was said to whoever runs the server, and when.
    said: Mutex<HashMap<String, Instant>>,
    log: Log,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // Nothing can panic halfway through a change.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The answer to somebody who is not signed in, or not any more. Only this has the status 401.
fn sign_in_first(message: &str) -> Response {
    let error = Json(ErrorInfo { error: message.to_owned() });
    // An answer with this status has to say how to sign in (RFC 9110, section 15.5.2).
    let how = [(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"))];
    (StatusCode::UNAUTHORIZED, how, error).into_response()
}

fn failed(status: StatusCode, message: impl Into<String>) -> Response {
    ApiError::new(status, message).into_response()
}

impl Gate {
    /// Fails if users can never sign in like this. It has to run in a Tokio runtime.
    pub(crate) fn new(
        options: SignInOptions,
        catalog: Arc<dyn Catalog>,
        renewals: Renewals,
    ) -> Result<Self, BadSignIn> {
        let SignInOptions { tokens, keys_url, token_header, secret_header, groups_header, log } =
            options;
        if let Some(bad) = tokens.problem() {
            return Err(BadSignIn::Tokens(bad));
        }
        let name = |name: &str| {
            HeaderName::from_bytes(name.as_bytes()).map_err(|_| BadSignIn::Header(name.to_owned()))
        };
        let names = [name(&token_header)?, name(&secret_header)?, name(&groups_header)?];
        let [token_header, secret_header, groups_header] = names;
        // Otherwise, one could be read as the other.
        for (one, other) in [
            (&token_header, &secret_header),
            (&token_header, &groups_header),
            (&secret_header, &groups_header),
        ] {
            if one == other {
                return Err(BadSignIn::Header(one.to_string()));
            }
        }
        Ok(Self {
            options: tokens,
            token_header,
            secret_header,
            groups_header,
            keys: LoginKeys::new(&keys_url, log.clone())?,
            catalog,
            renewals,
            sessions: Mutex::default(),
            beginnings: [(); BEGINNINGS].map(|()| Turn::new(())),
            said: Mutex::default(),
            log,
        })
    }

    /// Fetches the keys of the login server, so that whoever starts the server reads at once if
    /// they do not arrive.
    pub(crate) async fn prepare(&self) {
        self.keys.current().await;
    }

    /// Says this to whoever runs the server, unless it was said a moment ago.
    fn say(&self, line: String) {
        {
            let mut said = locked(&self.said);
            if said.get(&line).is_some_and(|at| at.elapsed() < SAY_AGAIN) {
                return;
            }
            // What is said can have the name of a claim, which a token could choose.
            if said.len() >= 100 {
                said.clear();
            }
            said.insert(line.clone(), Instant::now());
        }
        self.log.say(&line);
    }

    /// Reads the headers of a request. Fails if one that should be there once is there twice.
    fn sent(&self, headers: &HeaderMap) -> Result<Sent, Response> {
        let once = |name: &HeaderName| {
            let mut values = headers.get_all(name).iter();
            let value = values.next();
            if values.next().is_some() {
                let message = format!("the header {name} is there twice");
                return Err(failed(StatusCode::BAD_REQUEST, message));
            }
            // What is not text is never right, and stays wrong like this.
            Ok(value.map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned()))
        };
        let token = once(&self.token_header)?.map(|token| {
            let bearer = token.get(..7).filter(|scheme| scheme.eq_ignore_ascii_case("bearer "));
            bearer.map_or(token.as_str(), |_| token[7..].trim_start_matches(' ')).to_owned()
        });
        let secret = match self.options.proxy_secret {
            Some(_) => once(&self.secret_header)?,
            None => None,
        };
        // The proxy removes the header for somebody who is in no group.
        let from_proxy = self.options.groups == GroupsFrom::Proxy;
        let groups = (from_proxy && headers.contains_key(&self.groups_header)).then(|| {
            // A list in several headers is the same as in one (RFC 9110, section 5.3).
            let values = headers.get_all(&self.groups_header).iter();
            let values: Vec<_> =
                values.map(|value| String::from_utf8_lossy(value.as_bytes())).collect();
            values.join(",")
        });
        Ok(Sent { token, secret, groups })
    }

    /// Who sent a request with these headers, or what to answer in its place.
    async fn who(&self, sent: Sent) -> Result<UserInfo, Response> {
        let Some(token) = &sent.token else {
            return Err(sign_in_first("sign in to use this server"));
        };
        let request = cva_identity::Request {
            token,
            proxy_secret: sent.secret.as_deref(),
            proxy_groups: sent.groups.as_deref(),
        };
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        let Ok(now) = now.map(|now| now.as_secs()) else {
            let message = "the clock of the server is wrong";
            return Err(failed(StatusCode::INTERNAL_SERVER_ERROR, message));
        };
        let keys = self.keys.current().await;
        let identity = match check(&request, &keys, &self.options, now) {
            Ok(identity) => identity,
            Err(refusal) if refusal.may_need_new_keys() => {
                let Some(newest) = self.keys.newest(&keys).await else {
                    let message = "nobody can be told apart for now: the keys of the login \
                                   server cannot be fetched";
                    return Err(failed(StatusCode::SERVICE_UNAVAILABLE, message));
                };
                match check(&request, &newest, &self.options, now) {
                    Ok(identity) => identity,
                    Err(refusal) if refusal.is_sign_in_again_with_newest_keys() => {
                        return Err(sign_in_first("your session has ended: sign in again"));
                    }
                    Err(refusal) => return Err(self.refused(&refusal)),
                }
            }
            Err(refusal) if refusal.is_sign_in_again() => {
                return Err(sign_in_first("your session has ended: sign in again"));
            }
            Err(refusal) => return Err(self.refused(&refusal)),
        };
        let session = self.session(identity, now).await?;
        if session.blocked {
            self.renewals.end_all_of(&session.user.id);
            let user = User(&session.user);
            let message = format!("you are signed in as {user}, who is blocked on this server");
            return Err(failed(StatusCode::FORBIDDEN, message));
        }
        Ok(session.user)
    }

    /// The answer to a token that is wrong, and would be after signing in again too. So this
    /// is not the answer to somebody who is not signed in, or they would be sent to the login
    /// server and back forever.
    fn refused(&self, refusal: &Refusal) -> Response {
        self.say(format!(
            "a token was refused: {refusal}. Either sign-in is not configured as the proxy and \
             the login server are, or something other than the proxy reaches this server"
        ));
        let message = format!(
            "this server cannot tell who you are: {refusal}. Signing in again does not help: \
             whoever runs the server has to correct how it is set up"
        );
        failed(StatusCode::INTERNAL_SERVER_ERROR, message)
    }

    /// The session that a token is of, which the catalog is told about when it is first seen.
    async fn session(
        &self,
        identity: cva_identity::Identity,
        now: u64,
    ) -> Result<Session, Response> {
        let key = (identity.subject.clone(), identity.session_began);
        let known = locked(&self.sessions).get(&key).cloned();
        let session = match known {
            Some(session) if session.asked.elapsed() < BLOCK_CHECK => return Ok(session),
            Some(session) => self.asked_again(session).await?,
            None => None,
        };
        if let Some(session) = session {
            self.remember(key, &session, now);
            return Ok(session);
        }
        // A page sends several requests at once, which are all the first of its session. The
        // others wait here until the first has told the catalog, and then find what it remembers.
        let mut hasher = DefaultHasher::new();
        key.hash(&mut hasher);
        let turn = &self.beginnings[hasher.finish() as usize % BEGINNINGS];
        let _turn = turn.lock().await;
        let known = locked(&self.sessions).get(&key).cloned();
        // Not one that is there from before, whose user the catalog no longer has.
        if let Some(session) = known.filter(|session| session.asked.elapsed() < BLOCK_CHECK) {
            return Ok(session);
        }
        let session = self.begun(identity, now).await?;
        self.remember(key, &session, now);
        Ok(session)
    }

    fn remember(&self, key: SessionKey, session: &Session, now: u64) {
        let mut sessions = locked(&self.sessions);
        if sessions.len() >= MAX_SESSIONS {
            sessions.retain(|_, session| session.user.session_ends > now);
        }
        if sessions.len() >= MAX_SESSIONS {
            sessions.clear();
        }
        sessions.insert(key, session.clone());
    }

    /// Asks the catalog whether the user of a session is blocked by now. `None` if the catalog
    /// does not have the user any more.
    async fn asked_again(&self, mut session: Session) -> Result<Option<Session>, Response> {
        let id = session.user.id.parse().map(UserId).ok();
        let user = match id {
            Some(id) => {
                self.catalog.user(id).await.map_err(|e| ApiError::from(e).into_response())?
            }
            None => None,
        };
        Ok(user.map(|user| {
            session.blocked = user.blocked_since.is_some();
            session.asked = Instant::now();
            session
        }))
    }

    /// Tells the catalog that a session began, and who that is.
    async fn begun(&self, identity: cva_identity::Identity, now: u64) -> Result<Session, Response> {
        let (groups, unknown) = match identity.groups {
            Groups::Known(groups) => (Some(groups), None),
            Groups::Unknown(WhyUnknown::TooMany) => {
                (None, Some("the login server says that there are too many for its token"))
            }
            Groups::Unknown(WhyUnknown::NotFromProxy) => {
                (None, Some("the request did not have the secret of the proxy"))
            }
        };
        let new_id = random_uuid().map_err(IntoResponse::into_response)?;
        let new_id = UserId(Uuid::from_bytes(new_id.0));
        // A clock that is a little behind that of the login server must not make this the
        // session that counts until a later one is as old.
        let began = Duration::from_secs(identity.session_began.min(now));
        let session = SignIn {
            new_id,
            identity: Identity { issuer: identity.issuer, subject: identity.subject },
            name: identity.name,
            address: identity.email,
            at: SystemTime::UNIX_EPOCH + began,
            groups,
        };
        let unkept = |error: cva_catalog::CatalogError| match error.kind {
            CatalogErrorKind::InvalidPrincipal | CatalogErrorKind::InvalidTime => {
                self.say(format!("somebody could not sign in: {error}"));
                let message = format!(
                    "this server cannot keep who you are: {error}. Signing in again does not help"
                );
                failed(StatusCode::INTERNAL_SERVER_ERROR, message)
            }
            _ => ApiError::from(error).into_response(),
        };
        // What the catalog does not keep is not shown either.
        let session = session.kept().map_err(unkept)?;
        let user = self.catalog.sign_in(&session).await.map_err(unkept)?;
        let id = user.id.0;
        match unknown {
            Some(why) => self.say(format!(
                "the groups of user {id} are not known: {why}. What is shared with groups is \
                 not for them until they are"
            )),
            // What they can do is decided with the groups of their token all the same.
            None if session.groups.is_none() => self.say(format!(
                "user {id} is in more groups than the catalog keeps, so it keeps none of them"
            )),
            None => {}
        }
        let user_info = UserInfo {
            id: user.id.0.to_string(),
            name: session.name,
            address: session.address,
            // A token that has expired is only believed from the proxy.
            session_ends: identity.good_until,
            groups_known: unknown.is_none(),
        };
        let blocked = user.blocked_since.is_some();
        Ok(Session { user: user_info, blocked, asked: Instant::now() })
    }
}

/// How a message names somebody.
struct User<'a>(&'a UserInfo);

impl Display for User<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match (&self.0.name, &self.0.address) {
            (Some(name), Some(address)) => write!(f, "{name} ({address})"),
            (Some(one), None) | (None, Some(one)) => write!(f, "{one}"),
            (None, None) => write!(f, "user {}", self.0.id),
        }
    }
}

/// Lets a request through if somebody who is signed in sent it, and says who.
pub(crate) async fn identify(
    State(gate): State<Arc<Gate>>,
    mut request: Request,
    next: Next,
) -> Response {
    let sent = match gate.sent(request.headers()) {
        Ok(sent) => sent,
        Err(response) => return response,
    };
    match gate.who(sent).await {
        Ok(user) => {
            request.extensions_mut().insert(user);
            next.run(request).await
        }
        Err(response) => response,
    }
}
