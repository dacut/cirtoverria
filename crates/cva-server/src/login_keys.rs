//! The keys of the login server, which say whether a token is from it.
//!
//! They are at an address of the login server, as a JSON Web Key Set (RFC 7517), and change now
//! and then. So they are fetched again when they are old, and when a token names a key that is not
//! among them.

use {
    crate::sign_in::{BadSignIn, Log},
    axum::{
        body::Bytes,
        http::{StatusCode, Uri},
    },
    cva_identity::Keys,
    http_body_util::{BodyExt as _, Empty, Limited},
    hyper_rustls::{HttpsConnector, HttpsConnectorBuilder},
    hyper_util::{
        client::legacy::{Client, ResponseFuture, connect::HttpConnector},
        rt::TokioExecutor,
    },
    std::{
        error::Error,
        net::IpAddr,
        sync::{Arc, Mutex, MutexGuard, PoisonError},
        time::Duration,
    },
    tokio::{
        sync::Mutex as Turn,
        time::{Instant, timeout},
    },
};

/// How long the login server has to send its keys.
const PATIENCE: Duration = Duration::from_secs(10);

/// The most bytes that the keys can have. Those of large login servers have some tens of KiB.
const MAX_BYTES: usize = 1 << 20;

/// How long keys are used before they are fetched again. A key that the login server no longer
/// has is not believed for longer than this, as long as the login server answers.
const MAX_AGE: Duration = Duration::from_secs(60 * 60);

/// How long keys are believed that cannot be fetched again. Otherwise, whoever keeps the server
/// from the login server could go on with a key that was taken back. No session lasts much longer
/// without the login server anyway.
const MAX_UNFETCHED: Duration = Duration::from_secs(24 * 60 * 60);

/// How long to wait before the login server is asked again because keys are old or missing, and
/// again because of what a token says. Otherwise, tokens with made-up names of keys would make
/// this server ask it all the time.
const PAUSE: Duration = Duration::from_secs(60);

/// What fetches the keys.
enum Fetcher {
    /// With HTTPS only, for the certificates that the system trusts.
    Safe(Client<HttpsConnector<HttpConnector>, Empty<Bytes>>),

    /// Without, which is only for an address of this computer.
    Local(Client<HttpConnector, Empty<Bytes>>),
}

impl Fetcher {
    fn get(&self, url: Uri) -> ResponseFuture {
        match self {
            Self::Safe(client) => client.get(url),
            Self::Local(client) => client.get(url),
        }
    }
}

struct State {
    keys: Arc<Keys>,

    /// When the keys arrived, if they ever did.
    fetched: Option<Instant>,

    /// When they were last asked for, whether or not they arrived.
    tried: Option<Instant>,

    /// When they were last asked for because of what a token said.
    asked: Option<Instant>,

    /// Whether they did not arrive the last time.
    failed: bool,

    /// How many keys were left out the last time that it was said.
    left_out: usize,
}

/// The keys of a login server, as they were when they were last fetched.
pub(crate) struct LoginKeys {
    url: Uri,
    fetcher: Fetcher,
    state: Mutex<State>,

    /// Only one asks the login server at a time.
    turn: Turn<()>,
    log: Log,
}

/// Whether this was less than `most` ago.
fn recently(time: Option<Instant>, most: Duration) -> bool {
    time.is_some_and(|time| time.elapsed() < most)
}

/// Whether this name is for the computer itself.
fn is_local(host: &str) -> bool {
    let address = host.strip_prefix('[').and_then(|host| host.strip_suffix(']')).unwrap_or(host);
    host.eq_ignore_ascii_case("localhost")
        || address.parse::<IpAddr>().is_ok_and(|address| address.is_loopback())
}

impl LoginKeys {
    /// For the keys at `url`. Nothing is fetched yet.
    pub(crate) fn new(url: &str, log: Log) -> Result<Self, BadSignIn> {
        let bad = |why: &str| BadSignIn::KeysUrl(format!("{url}: {why}"));
        let parsed: Uri = url.parse().map_err(|_| bad("this is not an address"))?;
        let host = parsed.host().ok_or_else(|| bad("there is no server in it"))?;
        let client = Client::builder(TokioExecutor::new());
        let fetcher = match parsed.scheme_str() {
            Some("https") => {
                let provider = rustls::crypto::aws_lc_rs::default_provider();
                let connector = HttpsConnectorBuilder::new()
                    .with_provider_and_native_roots(provider)
                    .map_err(|error| BadSignIn::Certificates(error.to_string()))?
                    .https_only()
                    .enable_http1()
                    .build();
                Fetcher::Safe(client.build(connector))
            }
            // Whoever can change what arrives can sign in as anybody.
            Some("http") if is_local(host) => Fetcher::Local(client.build(HttpConnector::new())),
            Some("http") => return Err(bad("without HTTPS, it has to be on this computer")),
            _ => return Err(bad("it has to begin with https://")),
        };
        let state = State {
            keys: Arc::default(),
            fetched: None,
            tried: None,
            asked: None,
            failed: false,
            left_out: 0,
        };
        Ok(Self { url: parsed, fetcher, state: Mutex::new(state), turn: Turn::new(()), log })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // Nothing can panic halfway through a change.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the keys are new enough, or were asked for a moment ago.
    fn is_settled(&self) -> bool {
        let state = self.state();
        recently(state.fetched, MAX_AGE) || recently(state.tried, PAUSE)
    }

    /// The keys as they are, or none if they are too old to be believed at all.
    fn believed(&self) -> Arc<Keys> {
        let mut state = self.state();
        if state.fetched.is_some_and(|fetched| fetched.elapsed() >= MAX_UNFETCHED) {
            state.keys = Arc::default();
            state.fetched = None;
            let url = &self.url;
            self.log.say(&format!(
                "the keys of the login server are too old, and no new ones came from {url}: \
                 nobody is let in until they do"
            ));
        }
        state.keys.clone()
    }

    /// The keys to check a token with. They are fetched first if there are none, or they are
    /// old. If that fails, these are the old ones for up to a day, and then none.
    pub(crate) async fn current(&self) -> Arc<Keys> {
        if self.is_settled() {
            return self.believed();
        }
        let has_keys = self.state().fetched.is_some();
        // Who has keys does not wait for somebody else who is fetching newer ones.
        let turn = match has_keys {
            true => self.turn.try_lock().ok(),
            false => Some(self.turn.lock().await),
        };
        // Somebody else may have fetched them in the meantime.
        if turn.is_some() && !self.is_settled() {
            self.fetch(false).await;
        }
        self.believed()
    }

    /// The keys as the login server has them now, for a token that names a key that `than` does
    /// not have. These can be the same. `None` if the login server does not say.
    pub(crate) async fn newest(&self, than: &Arc<Keys>) -> Option<Arc<Keys>> {
        let _turn = self.turn.lock().await;
        let ask = {
            let state = self.state();
            // Otherwise, somebody has fetched them since.
            let same = Arc::ptr_eq(&state.keys, than);
            // Nor if the login server did not answer a moment ago, whoever asked.
            let unanswered = state.failed && recently(state.tried, PAUSE);
            same && !recently(state.asked, PAUSE) && !unanswered
        };
        if ask {
            self.fetch(true).await;
        }
        let state = self.state();
        (!state.failed).then(|| state.keys.clone())
    }

    /// Asks the login server for its keys, and keeps them if they arrive. `asked` says that this
    /// is because of what a token said.
    async fn fetch(&self, asked: bool) {
        let fetched = timeout(PATIENCE, self.get()).await;
        let fetched = fetched.unwrap_or_else(|_| Err("it took too long".to_owned()));
        let mut state = self.state();
        state.tried = Some(Instant::now());
        // Only now: if whoever asked went away before the answer, the next one asks again.
        if asked {
            state.asked = state.tried;
        }
        state.failed = fetched.is_err();
        match fetched {
            Ok(keys) => {
                let left_out = keys.left_out();
                if left_out != state.left_out {
                    state.left_out = left_out;
                    let url = &self.url;
                    self.log.say(&format!(
                        "{left_out} of the keys at {url} cannot check a token here, and are left \
                         out"
                    ));
                }
                state.keys = Arc::new(keys);
                state.fetched = state.tried;
            }
            // This is not more often than once for each pause, as nobody asks again before.
            Err(why) => {
                let url = &self.url;
                self.log
                    .say(&format!("the keys of the login server did not come from {url}: {why}"));
            }
        }
    }

    async fn get(&self) -> Result<Keys, String> {
        let response = self.fetcher.get(self.url.clone()).await.map_err(|error| chain(&error))?;
        // Another address could be anybody's, so nothing is followed there.
        if response.status() != StatusCode::OK {
            return Err(format!("the answer was {}", response.status()));
        }
        let body = Limited::new(response.into_body(), MAX_BYTES).collect().await;
        let body = body.map_err(|error| chain(&*error))?.to_bytes();
        let keys = Keys::from_jwks(&body).map_err(|error| error.to_string())?;
        if keys.is_empty() {
            return Err("there is no key that can check a token here".to_owned());
        }
        Ok(keys)
    }
}

/// What went wrong, with what led to it. The first alone often only says that something did.
fn chain(error: &(dyn Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(error) = source {
        text = format!("{text}: {error}");
        source = error.source();
    }
    text
}
