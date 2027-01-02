//! Tests of a server where users sign in. The tokens are signed here, and a server that is started
//! here has the keys, in place of a login server.

#![cfg(feature = "sign-in")]

mod common;

use {
    crate::common::*,
    aws_lc_rs::signature::Ed25519KeyPair,
    axum::{
        Router,
        body::Body,
        http::{Request, Response, StatusCode},
        response::Redirect,
        routing::get as on_get,
    },
    base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD},
    cva_catalog::{Catalog as _, ItemId, ItemKind, MemoryCatalog, NewItem, User},
    cva_identity::{GroupsFrom, Options, ProxySecret},
    cva_protocol::{ErrorInfo, ProjectEntry, ServerMessage, SessionInfo},
    cva_server::{BadSignIn, Log, ServerOptions, SignInOptions, router_with_sign_in, tells_case},
    cva_storage::{MemoryStorage, project_directory},
    futures_util::{SinkExt as _, StreamExt as _},
    jsonwebtoken::{Algorithm, EncodingKey, crypto::sign, jwk::Jwk},
    serde_json::{Value, json},
    std::{
        fs,
        path::Path,
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        time::{Duration, SystemTime},
    },
    tokio::{net::TcpListener, time},
    tokio_tungstenite::{
        connect_async,
        tungstenite::{Message, client::IntoClientRequest as _},
    },
    tower::ServiceExt as _,
    uuid::Uuid,
};

const ISSUER: &str = "https://login.example";
const AUDIENCE: &str = "cirtoverria-proxy";
const SECRET: &str = "a secret that only the proxy and the server know";
const HOUR: u64 = 60 * 60;

/// Somebody who signs tokens, as a login server does.
struct Signer {
    key: EncodingKey,
    id: &'static str,
}

impl Signer {
    /// Makes a new key, which tokens and key sets call `id`.
    fn new(id: &'static str) -> Self {
        let pair = Ed25519KeyPair::generate().unwrap();
        Self { key: EncodingKey::from_ed_der(pair.to_pkcs8v1().unwrap().as_ref()), id }
    }

    fn token(&self, claims: &Value) -> String {
        let header = json!({ "alg": "EdDSA", "kid": self.id, "typ": "JWT" });
        let encoded = |part: &Value| URL_SAFE_NO_PAD.encode(part.to_string());
        let signed = format!("{}.{}", encoded(&header), encoded(claims));
        let signature = sign(signed.as_bytes(), &self.key, Algorithm::EdDSA).unwrap();
        format!("{signed}.{signature}")
    }

    /// The public keys of these, as a login server publishes them.
    fn key_set(signers: &[&Self]) -> String {
        let key = |signer: &&Self| {
            let mut key = json!(Jwk::from_encoding_key(&signer.key, Algorithm::EdDSA).unwrap());
            key["kid"] = json!(signer.id);
            key
        };
        json!({ "keys": signers.iter().map(key).collect::<Vec<_>>() }).to_string()
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs()
}

/// What a token says about `subject`, in a session that began so many seconds ago. `changes`
/// replace claims or add some.
fn claims(subject: &str, ago: u64, changes: Value) -> Value {
    let mut claims = json!({
        "iss": ISSUER,
        "aud": AUDIENCE,
        "sub": subject,
        "iat": now() - ago,
        "exp": now() - ago + HOUR,
        "name": "Ada",
    });
    for (name, value) in changes.as_object().unwrap() {
        claims[name] = value.clone();
    }
    claims
}

/// What stands in for the login server: it has the keys, and counts how often they are fetched.
#[derive(Clone)]
struct KeyServer {
    keys: Arc<Mutex<String>>,
    fetched: Arc<AtomicUsize>,

    /// How long it takes to answer.
    delay: Arc<Mutex<Duration>>,
    url: String,
}

impl KeyServer {
    async fn start(signers: &[&Signer]) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/keys", listener.local_addr().unwrap());
        let keys = Arc::new(Mutex::new(Signer::key_set(signers)));
        let fetched = Arc::new(AtomicUsize::new(0));
        let delay = Arc::new(Mutex::new(Duration::ZERO));
        let (sent, counted, slow) = (keys.clone(), fetched.clone(), delay.clone());
        let send = move || {
            counted.fetch_add(1, Ordering::SeqCst);
            let (keys, delay) = (sent.lock().unwrap().clone(), *slow.lock().unwrap());
            async move {
                time::sleep(delay).await;
                keys
            }
        };
        let (elsewhere, refused) = (url.clone(), Signer::key_set(signers));
        let router = Router::new()
            .route("/keys", on_get(send))
            .route("/moved", on_get(move || async move { Redirect::temporary(&elsewhere) }))
            .route("/refused", on_get(move || async move { (StatusCode::FORBIDDEN, refused) }))
            .route("/large", on_get(|| async { " ".repeat(2 << 20) }));
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self { keys, fetched, delay, url }
    }

    fn set(&self, signers: &[&Signer]) {
        *self.keys.lock().unwrap() = Signer::key_set(signers);
    }

    fn fetched(&self) -> usize {
        self.fetched.load(Ordering::SeqCst)
    }
}

/// A server where users sign in, with what the tests look at.
struct Shared {
    router: Router,
    catalog: Arc<MemoryCatalog>,

    /// What the server said to whoever runs it.
    log: Arc<Mutex<Vec<String>>>,
}

const DEMO: Uuid = Uuid::from_u128(0xABCD_EF00_0000_4000_8000_0000_0000_0001);

impl Shared {
    fn new(keys_url: &str, change: impl FnOnce(&mut SignInOptions)) -> Self {
        Self::with(keys_url, options(), change).unwrap()
    }

    fn with(
        keys_url: &str,
        options: ServerOptions,
        change: impl FnOnce(&mut SignInOptions),
    ) -> Result<Self, BadSignIn> {
        let log = Arc::new(Mutex::new(Vec::new()));
        let lines = log.clone();
        let write = Log::new(move |line| lines.lock().unwrap().push(line.to_owned()));
        let mut sign_in = SignInOptions::new(Options::new(ISSUER, AUDIENCE), keys_url, write);
        change(&mut sign_in);
        let catalog = Arc::new(MemoryCatalog::new());
        let storage = MemoryStorage::new();
        let directory = project_directory(DEMO);
        storage.insert(format!("{directory}/demo.kicad_pro"), "{}");
        storage.insert(format!("{directory}/demo.kicad_sch"), schematic(&[10; 3]).as_str());
        let router = router_with_sign_in(Arc::new(storage), catalog.clone(), options, sign_in)?;
        Ok(Self { router, catalog, log })
    }

    async fn add_project(&self) {
        let project = NewItem {
            id: ItemId(DEMO),
            kind: ItemKind::Project,
            parent: ItemId::ROOT,
            name: "demo".to_owned(),
        };
        self.catalog.create(&project).await.unwrap();
    }

    /// Asks as the proxy does for somebody with this token, with these other headers.
    async fn ask(
        &self,
        path: &str,
        token: Option<&str>,
        headers: &[(&str, &str)],
    ) -> Response<Body> {
        self.ask_with("GET", path, token, headers).await
    }

    async fn ask_with(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        headers: &[(&str, &str)],
    ) -> Response<Body> {
        let mut request = Request::builder().method(method).uri(path).header("host", "localhost");
        if let Some(token) = token {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        self.router.clone().oneshot(request.body(Body::empty()).unwrap()).await.unwrap()
    }

    /// The status of the answer to such a request, and what it says went wrong, if it does.
    async fn status(&self, token: Option<&str>, headers: &[(&str, &str)]) -> (u16, String) {
        let response = self.ask("/api/session", token, headers).await;
        let status = response.status().as_u16();
        let error = serde_json::from_slice::<ErrorInfo>(&body(response).await);
        (status, error.map(|error| error.error).unwrap_or_default())
    }

    async fn session(&self, token: &str, headers: &[(&str, &str)]) -> SessionInfo {
        let response = self.ask("/api/session", Some(token), headers).await;
        assert_eq!(response.status(), StatusCode::OK);
        serde_json::from_slice(&body(response).await).unwrap()
    }

    /// The status of the answer to a page that renews the connection that the server calls this.
    async fn renew(&self, token: Option<&str>, connection: &str, headers: &[(&str, &str)]) -> u16 {
        let path = format!("/api/renew?connection={connection}");
        self.ask_with("POST", &path, token, headers).await.status().as_u16()
    }

    async fn users(&self) -> Vec<User> {
        self.catalog.users().await.unwrap()
    }

    fn said(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
}

/// Only somebody who is signed in gets data, and the catalog then knows them. Everybody gets the
/// page, which has to be there to say that somebody has to sign in.
#[tokio::test]
async fn who_is_signed_in_gets_data() {
    let login = Signer::new("a");
    let keys = KeyServer::start(&[&login]).await;
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join("sign-in-web");
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("index.html"), "<!doctype html>").unwrap();
    let with_page = ServerOptions { web: Some(directory), ..options() };
    let shared = Shared::with(&keys.url, with_page, |_| {}).unwrap();
    shared.add_project().await;

    for path in ["/api/session", "/api/projects", "/api/project?project=x", "/api/live", "/api/x"] {
        let response = shared.ask(path, None, &[]).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path}");
        assert!(response.headers().contains_key("www-authenticate"), "{path}");
    }
    // Also for what the server would refuse anyway, so that a page knows to sign in first.
    for method in ["POST", "PUT", "DELETE", "OPTIONS", "HEAD"] {
        let request =
            Request::builder().method(method).uri("/api/session").header("host", "localhost");
        let request = request.body(Body::empty()).unwrap();
        let response = shared.router.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{method}");
    }
    assert_eq!(shared.ask("/", None, &[]).await.status(), StatusCode::OK);
    assert!(shared.users().await.is_empty());

    let ada = login.token(&claims("ada", 60, json!({})));
    let session = shared.session(&ada, &[]).await;
    let user = session.user.expect("who is signed in");
    assert_eq!((user.name.as_deref(), user.address.as_deref()), (Some("Ada"), None));
    assert!(user.groups_known && user.session_ends > now());
    let response = shared.ask("/api/projects", Some(&ada), &[]).await;
    let projects: Vec<ProjectEntry> = serde_json::from_slice(&body(response).await).unwrap();
    assert_eq!(projects.len(), 1);

    // The token alone is as good as after `Bearer`, as some proxies send it.
    let alone =
        Request::get("/api/session").header("host", "localhost").header("authorization", &ada);
    let response = shared.router.clone().oneshot(alone.body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    // One user, however many requests and sessions, and another for another subject.
    let users = shared.users().await;
    assert_eq!(users.len(), 1);
    assert_eq!(users[0].id.0.to_string(), user.id);
    let later = login.token(&claims("ada", 30, json!({ "name": "Ada L." })));
    assert_eq!(shared.session(&later, &[]).await.user.unwrap().id, user.id);
    let users = shared.users().await;
    assert_eq!((users.len(), users[0].name.as_deref()), (1, Some("Ada L.")));
    let grace = login.token(&claims("grace", 60, json!({ "email": "g@x.example" })));
    let other = shared.session(&grace, &[]).await.user.unwrap();
    // The token does not say that the address is hers.
    assert!(other.id != user.id && other.address.is_none());
    assert_eq!(shared.users().await.len(), 2);

    // The clock of the login server can be a little ahead. The session still did not begin later
    // than now, or the catalog would take it for the latest one for too long.
    let ahead = json!({ "iat": now() + 30, "exp": now() + HOUR });
    let early = login.token(&claims("mary", 0, ahead));
    let mary = shared.session(&early, &[]).await.user.unwrap().id;
    let users = shared.users().await;
    let mary = users.iter().find(|user| user.id.0.to_string() == mary).unwrap();
    assert!(mary.signed_in <= SystemTime::now());

    // Following a project needs the same.
    let address = listen(shared.router.clone()).await;
    assert_eq!(connect(&address, None).await.err(), Some(401));
    let mut request =
        format!("ws://{address}/api/live?project={DEMO}").into_client_request().unwrap();
    request.headers_mut().insert("authorization", format!("Bearer {ada}").parse().unwrap());
    request.headers_mut().insert("origin", format!("http://{address}").parse().unwrap());
    connect_async(request).await.expect("a connection for who is signed in");
}

/// A token that signing in again would not make right is a mistake in how the server is set up.
/// The answer must not say to sign in, or the page would go to the login server and back forever.
#[tokio::test]
async fn a_wrong_token_is_a_mistake_and_not_nobody() {
    let (login, other) = (Signer::new("a"), Signer::new("a"));
    let keys = KeyServer::start(&[&login]).await;
    let shared = Shared::new(&keys.url, |_| {});
    let wrong = [
        login.token(&claims("ada", 60, json!({ "aud": "another" }))),
        login.token(&claims("ada", 60, json!({ "iss": "https://other.example" }))),
        other.token(&claims("ada", 60, json!({}))),
        "not a token".to_owned(),
    ];
    for token in &wrong {
        for _ in 0..3 {
            let (status, message) = shared.status(Some(token), &[]).await;
            assert_eq!(status, 500, "{message}");
            assert!(message.contains("does not help"), "{message}");
        }
    }
    assert!(shared.users().await.is_empty());
    // Whoever runs the server reads why, and not once for each request.
    let said = shared.said();
    assert!(!said.is_empty() && said.len() <= wrong.len(), "{said:?}");
    assert!(said.iter().all(|line| !wrong.iter().any(|token| line.contains(token.as_str()))));

    let twice = [("authorization", "Bearer x")];
    assert_eq!(shared.status(Some(&wrong[0]), &twice).await.0, 400);
}

/// When a session has ended, the answer is to sign in again. A token expires before its session
/// does, and is then only believed from the proxy.
#[tokio::test]
async fn an_ended_session_says_to_sign_in_again() {
    let login = Signer::new("a");
    let keys = KeyServer::start(&[&login]).await;
    let plain = Shared::new(&keys.url, |_| {});
    let with_secret = Shared::new(&keys.url, |sign_in| {
        sign_in.tokens.proxy_secret = Some(ProxySecret::new(SECRET).unwrap());
    });
    let secret = [("cirtoverria-proxy-secret", SECRET)];

    let expired = login.token(&claims("ada", 2 * HOUR, json!({})));
    assert_eq!(plain.status(Some(&expired), &[]).await.0, 401);
    assert_eq!(with_secret.status(Some(&expired), &[]).await.0, 401);
    assert_eq!(with_secret.status(Some(&expired), &secret).await.0, 200);

    // A page is told when its user has to sign in again, which is when the token expires
    // unless the proxy goes on with it.
    let soon = login.token(&claims("grace", HOUR - 600, json!({})));
    let ends = plain.session(&soon, &[]).await.user.unwrap().session_ends;
    assert!(now() < ends && ends < now() + HOUR, "{}", ends - now());
    let ends = with_secret.session(&soon, &secret).await.user.unwrap().session_ends;
    assert!(ends > now() + 6 * HOUR, "{}", ends - now());

    let over = login.token(&claims("ada", 9 * HOUR, json!({})));
    assert_eq!(plain.status(Some(&over), &[]).await.0, 401);
    assert_eq!(with_secret.status(Some(&over), &secret).await.0, 401);

    // The proxy and the server were told different secrets, which signing in does not change.
    let wrong = [("cirtoverria-proxy-secret", "another secret, which is just as long as that")];
    let current = login.token(&claims("ada", 60, json!({})));
    assert_eq!(with_secret.status(Some(&current), &wrong).await.0, 500);
    assert!(with_secret.said().iter().all(|line| !line.contains(SECRET)));
}

/// The login server gets new keys now and then. The server fetches them when a token names one
/// that it does not have, but not for every such token, and stops believing those that are gone.
#[tokio::test]
async fn keys_of_the_login_server_are_fetched_again() {
    let (old, new, unknown) = (Signer::new("old"), Signer::new("new"), Signer::new("unknown"));
    let keys = KeyServer::start(&[&old]).await;
    let shared = Shared::new(&keys.url, |_| {});
    let token = |signer: &Signer, ago| signer.token(&claims("ada", ago, json!({})));
    assert_eq!(shared.status(Some(&token(&old, 60)), &[]).await.0, 200);

    keys.set(&[&new]);
    assert_eq!(shared.status(Some(&token(&new, 60)), &[]).await.0, 200);
    let fetched = keys.fetched();
    for _ in 0..5 {
        assert_eq!(shared.status(Some(&token(&unknown, 60)), &[]).await.0, 500);
    }
    assert_eq!(keys.fetched(), fetched);
    // A key that is gone may have signed a token of a session that has ended since.
    assert_eq!(shared.status(Some(&token(&unknown, 2 * HOUR)), &[]).await.0, 401);

    // The clock only stands still while nothing is fetched, or that would seem to take too long.
    time::pause();
    time::advance(Duration::from_secs(2 * HOUR)).await;
    time::resume();
    assert_eq!(shared.status(Some(&token(&new, 60)), &[]).await.0, 200);
    assert!(keys.fetched() > fetched);
    keys.set(&[&old, &unknown]);
    time::pause();
    time::advance(Duration::from_secs(2 * HOUR)).await;
    time::resume();
    assert_eq!(shared.status(Some(&token(&unknown, 60)), &[]).await.0, 200);
    assert_eq!(shared.status(Some(&token(&new, 60)), &[]).await.0, 500);
}

/// Without the keys, nobody can be told apart. That passes, so the answer is not to sign in, and
/// not that the server is set up wrongly.
#[tokio::test]
async fn without_keys_nobody_is_let_in_for_now() {
    let login = Signer::new("a");
    // Nothing listens there any more.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/keys", listener.local_addr().unwrap());
    drop(listener);
    let shared = Shared::new(&url, |_| {});
    let token = login.token(&claims("ada", 60, json!({})));
    for _ in 0..3 {
        assert_eq!(shared.status(Some(&token), &[]).await.0, 503);
    }
    assert_eq!(shared.status(None, &[]).await.0, 401);
    // Whoever runs the server reads why, once.
    let said = shared.said();
    assert!(said[0].contains(&url) && said.len() == 1, "{said:?}");

    // What is there has no key that can be used, or is not a set of keys. The login server is not
    // asked again for each request.
    let keys = KeyServer::start(&[]).await;
    let shared = Shared::new(&keys.url, |_| {});
    for _ in 0..3 {
        assert_eq!(shared.status(Some(&token), &[]).await.0, 503);
    }
    assert_eq!(keys.fetched(), 1);
    *keys.keys.lock().unwrap() = "<html>".to_owned();
    assert_eq!(Shared::new(&keys.url, |_| {}).status(Some(&token), &[]).await.0, 503);

    // Nor if the answer is not that all is well, is elsewhere, which could be anybody's, or is
    // too much.
    let keys = KeyServer::start(&[&login]).await;
    assert_eq!(Shared::new(&keys.url, |_| {}).status(Some(&token), &[]).await.0, 200);
    for other in ["/none", "/refused", "/moved", "/large"] {
        let url = keys.url.replace("/keys", other);
        assert_eq!(Shared::new(&url, |_| {}).status(Some(&token), &[]).await.0, 503, "{other}");
    }
}

/// Keys that cannot be fetched again are still believed for a while, as the login server can be
/// away for a moment, but not for good: it may have taken one back.
#[tokio::test]
async fn old_keys_are_not_believed_for_good() {
    let login = Signer::new("a");
    let keys = KeyServer::start(&[&login]).await;
    let shared = Shared::new(&keys.url, |_| {});
    let token = || login.token(&claims("ada", 60, json!({})));
    assert_eq!(shared.status(Some(&token()), &[]).await.0, 200);

    *keys.keys.lock().unwrap() = "<html>".to_owned();
    let later = |hours: u64| async move {
        time::pause();
        time::advance(Duration::from_secs(hours * HOUR)).await;
        time::resume();
    };
    later(2).await;
    assert_eq!(shared.status(Some(&token()), &[]).await.0, 200);
    later(30).await;
    assert_eq!(shared.status(Some(&token()), &[]).await.0, 503);
    assert!(shared.said().iter().any(|line| line.contains("too old")), "{:?}", shared.said());

    keys.set(&[&login]);
    later(1).await;
    assert_eq!(shared.status(Some(&token()), &[]).await.0, 200);
}

/// Somebody whose request made the server ask for new keys can go away before the answer. The
/// next one then asks again, and is not told that the server is set up wrongly.
#[tokio::test]
async fn keys_are_asked_for_again_after_who_asked_went_away() {
    let (old, new) = (Signer::new("old"), Signer::new("new"));
    let keys = KeyServer::start(&[&old]).await;
    let shared = Shared::new(&keys.url, |_| {});
    let token = |signer: &Signer| signer.token(&claims("ada", 60, json!({})));
    assert_eq!(shared.status(Some(&token(&old)), &[]).await.0, 200);

    keys.set(&[&new]);
    *keys.delay.lock().unwrap() = Duration::from_millis(500);
    let fetched = keys.fetched();
    let newer = token(&new);
    let gone = time::timeout(Duration::from_millis(100), shared.status(Some(&newer), &[]));
    assert!(gone.await.is_err());
    assert_eq!(keys.fetched(), fetched + 1);
    *keys.delay.lock().unwrap() = Duration::ZERO;
    assert_eq!(shared.status(Some(&token(&new)), &[]).await.0, 200);
}

/// Somebody who is blocked is refused within a few seconds, with an answer that does not send
/// them to sign in, and let in again when they no longer are.
#[tokio::test]
async fn somebody_who_is_blocked_is_refused() {
    let login = Signer::new("a");
    let keys = KeyServer::start(&[&login]).await;
    let shared = Shared::new(&keys.url, |_| {});
    let token = login.token(&claims("ada", 60, json!({})));
    assert_eq!(shared.status(Some(&token), &[]).await.0, 200);
    let id = shared.users().await[0].id;

    let wait = || async {
        time::pause();
        time::advance(Duration::from_secs(10)).await;
        time::resume();
    };
    shared.catalog.set_blocked(id, Some(SystemTime::now())).await.unwrap();
    wait().await;
    let (status, message) = shared.status(Some(&token), &[]).await;
    assert_eq!(status, 403);
    assert!(message.contains("Ada") && message.contains("blocked"), "{message}");
    // A new session does not change that.
    let again = login.token(&claims("ada", 0, json!({})));
    assert_eq!(shared.status(Some(&again), &[]).await.0, 403);

    shared.catalog.set_blocked(id, None).await.unwrap();
    wait().await;
    assert_eq!(shared.status(Some(&token), &[]).await.0, 200);
}

/// A token for a session that began a minute ago, and that is good for as long as the session.
fn token_of(login: &Signer, subject: &str) -> String {
    login.token(&claims(subject, 60, json!({ "exp": now() + 8 * HOUR })))
}

/// Follows the project as a page of whoever has this token. Gives the connection, what the server
/// calls it, and how often it wants it renewed.
async fn follow(address: &str, token: &str) -> (Socket, String, Duration) {
    let mut request =
        format!("ws://{address}/api/live?project={DEMO}").into_client_request().unwrap();
    request.headers_mut().insert("authorization", format!("Bearer {token}").parse().unwrap());
    let (mut socket, _) = connect_async(request).await.unwrap();
    let ServerMessage::Connection { id, renew_every } = receive_message(&mut socket).await else {
        panic!("the first message says how to renew the connection");
    };
    assert!(matches!(receive_message(&mut socket).await, ServerMessage::Project(_)));
    // The server also looks at once whether the page is there.
    assert_eq!(next(&mut socket).await, None);
    (socket, id, Duration::from_secs(renew_every))
}

/// Lets this much time pass for the server, but not for the clock that it checks tokens with.
async fn pass(duration: Duration) {
    time::pause();
    time::advance(duration).await;
    time::resume();
}

/// What the server says next on a connection. `None` if that is only that it looks whether the
/// page is still there, which it does when some time has passed. The page answers that.
async fn next(socket: &mut Socket) -> Option<ServerMessage> {
    let message = time::timeout(LONG, socket.next()).await.expect("a message in time");
    match message.unwrap().unwrap() {
        Message::Ping(_) => {
            socket.flush().await.unwrap();
            None
        }
        Message::Text(text) => Some(serde_json::from_str(&text).unwrap()),
        other => panic!("{other:?}"),
    }
}

/// A connection lasts for as long as its page shows that there still is a session, with requests
/// of the user that it belongs to. What is on the way to the server only looks at who somebody is
/// when a connection opens.
#[tokio::test]
async fn a_connection_ends_unless_it_is_renewed() {
    let login = Signer::new("a");
    let keys = KeyServer::start(&[&login]).await;
    let shared = Shared::new(&keys.url, |_| {});
    shared.add_project().await;
    let address = listen(shared.router.clone()).await;
    let (ada, grace) = (token_of(&login, "ada"), token_of(&login, "grace"));

    let (mut socket, connection, every) = follow(&address, &ada).await;
    let renewed = 6;
    for _ in 0..renewed {
        pass(every).await;
        assert_eq!(next(&mut socket).await, None);
        assert_eq!(shared.renew(Some(&ada), &connection, &[]).await, 204);
    }

    // Only a request of its user counts, from a page of the server, that can change something.
    let (_other, hers, _) = follow(&address, &grace).await;
    assert_eq!(shared.renew(Some(&grace), &hers, &[]).await, 204);
    assert_eq!(shared.renew(Some(&grace), &connection, &[]).await, 404);
    assert_eq!(shared.renew(Some(&ada), &hers, &[]).await, 404);
    assert_eq!(shared.renew(Some(&ada), "none", &[]).await, 404);
    assert_eq!(shared.renew(None, &connection, &[]).await, 401);
    let elsewhere = [("origin", "https://other.example")];
    assert_eq!(shared.renew(Some(&ada), &connection, &elsewhere).await, 403);
    let path = format!("/api/renew?connection={connection}");
    assert_eq!(shared.ask(&path, Some(&ada), &[]).await.status(), 405);
    assert_eq!(shared.ask_with("POST", "/api/renew", Some(&ada), &[]).await.status(), 400);

    // Nobody renews it any more. A request or two can get lost, but then the connection ends
    // sooner than it lasted above, and the server says why first.
    let mut lost = 0;
    let last = loop {
        // The page can have sent something just before. The reason still has to arrive, and
        // not only that the connection broke.
        socket.send(Message::Pong(Vec::new().into())).await.unwrap();
        pass(every).await;
        match next(&mut socket).await {
            None => lost += 1,
            Some(message) => break message,
        }
        assert!(lost < renewed, "it only lasted this long when it was renewed");
    };
    assert!(lost >= 2, "{lost}");
    assert_eq!(last, ServerMessage::SignInAgain);
    // Nothing can renew it from then on.
    assert_eq!(shared.renew(Some(&ada), &connection, &[]).await, 404);
    assert!(matches!(receive(&mut socket).await, Message::Close(_)));

    // Nor one that its page closed, once the server has noticed.
    let (other, hers, _) = follow(&address, &grace).await;
    assert_eq!(shared.renew(Some(&grace), &hers, &[]).await, 204);
    drop(other);
    let forgotten = async {
        while shared.renew(Some(&grace), &hers, &[]).await != 404 {
            time::sleep(Duration::from_millis(5)).await;
        }
    };
    time::timeout(LONG, forgotten).await.expect("no such connection after it closed");
}

/// A connection ends when the session of its user does, also when it would not have to be
/// renewed yet. A request with a newer token shows that there is a newer session.
#[tokio::test]
async fn a_connection_ends_with_its_session() {
    let login = Signer::new("a");
    let keys = KeyServer::start(&[&login]).await;
    let shared = Shared::new(&keys.url, |_| {});
    shared.add_project().await;
    let address = listen(shared.router.clone()).await;

    // The session ends after the page would renew a connection for the first time, and before
    // the second. A connection lasts longer than that when nothing renews it, as the test above
    // shows.
    let (_, _, every) = follow(&address, &token_of(&login, "ada")).await;
    let left = every.as_secs() * 3 / 2;
    let old = login.token(&claims("ada", 8 * HOUR - left, json!({ "exp": now() + HOUR })));
    let (mut renewed, connection, _) = follow(&address, &old).await;
    let (mut other, ..) = follow(&address, &old).await;
    // She signed in again since, which only one of the pages shows the server.
    assert_eq!(shared.renew(Some(&token_of(&login, "ada")), &connection, &[]).await, 204);

    pass(every).await;
    assert_eq!(next(&mut renewed).await, None);
    assert_eq!(next(&mut other).await, None);
    pass(every).await;
    assert_eq!(next(&mut renewed).await, None);
    assert_eq!(next(&mut other).await, Some(ServerMessage::SignInAgain));
    assert!(matches!(receive(&mut other).await, Message::Close(_)));
}

/// Whoever runs the server can set any limit for a session, also one that no clock reaches.
#[tokio::test]
async fn a_session_can_be_without_an_end_in_reach() {
    let login = Signer::new("a");
    let keys = KeyServer::start(&[&login]).await;
    let shared = Shared::new(&keys.url, |sign_in| sign_in.tokens.longest_session = u64::MAX);
    shared.add_project().await;
    let address = listen(shared.router.clone()).await;
    let ada = login.token(&claims("ada", 60, json!({ "exp": u64::MAX })));
    assert_eq!(shared.session(&ada, &[]).await.user.unwrap().session_ends, u64::MAX);

    let (mut socket, connection, every) = follow(&address, &ada).await;
    assert_eq!(shared.renew(Some(&ada), &connection, &[]).await, 204);
    pass(every).await;
    assert_eq!(next(&mut socket).await, None);
}

/// Somebody who is blocked loses the connections that they have, once the server notices, and
/// nobody else does.
#[tokio::test]
async fn connections_of_somebody_who_is_blocked_end() {
    let login = Signer::new("a");
    let keys = KeyServer::start(&[&login]).await;
    let shared = Shared::new(&keys.url, |_| {});
    shared.add_project().await;
    let address = listen(shared.router.clone()).await;
    let (ada, grace) = (token_of(&login, "ada"), token_of(&login, "grace"));
    let (mut first, connection, every) = follow(&address, &ada).await;
    let (mut second, ..) = follow(&address, &ada).await;
    let (mut other, hers, _) = follow(&address, &grace).await;

    let users = shared.users().await;
    let id = users.iter().find(|user| user.identities[0].subject == "ada").unwrap().id;
    shared.catalog.set_blocked(id, Some(SystemTime::now())).await.unwrap();
    // The server does not ask the catalog about somebody each time.
    pass(Duration::from_secs(10)).await;
    assert_eq!(shared.renew(Some(&ada), &connection, &[]).await, 403);
    for socket in [&mut first, &mut second] {
        let ServerMessage::NoLongerAllowed { error } = receive_message(socket).await else {
            panic!("the server says why the connection ends");
        };
        assert!(!error.is_empty());
        assert!(matches!(receive(socket).await, Message::Close(_)));
    }

    assert_eq!(shared.renew(Some(&grace), &hers, &[]).await, 204);
    pass(every).await;
    assert_eq!(next(&mut other).await, None);
}

/// Groups from the proxy are only believed with its secret. Without, nobody said which groups
/// somebody is in, which is not the same as none, and whoever runs the server reads so.
#[tokio::test]
async fn groups_come_from_the_proxy_with_its_secret() {
    let login = Signer::new("a");
    let keys = KeyServer::start(&[&login]).await;
    let shared = Shared::new(&keys.url, |sign_in| {
        sign_in.tokens.proxy_secret = Some(ProxySecret::new(SECRET).unwrap());
        sign_in.tokens.groups = GroupsFrom::Proxy;
        sign_in.groups_header = "Groups".to_owned();
    });
    let secret = ("cirtoverria-proxy-secret", SECRET);
    let groups = |subject: &str| {
        let users = shared.catalog.users();
        let subject = subject.to_owned();
        async move {
            let users = users.await.unwrap();
            let user = users.into_iter().find(|user| user.identities[0].subject == subject);
            user.unwrap().groups
        }
    };

    let ada = login.token(&claims("ada", 60, json!({ "groups": ["from the token"] })));
    let session = shared.session(&ada, &[secret, ("groups", "a,b"), ("groups", "c")]).await;
    assert!(session.user.unwrap().groups_known);
    assert_eq!(groups("ada").await.unwrap(), ["a", "b", "c"]);

    // In no group, as the proxy says, is not the same as what nobody said.
    let grace = login.token(&claims("grace", 60, json!({})));
    assert!(shared.session(&grace, &[secret, ("groups", "")]).await.user.unwrap().groups_known);
    assert_eq!(groups("grace").await.unwrap(), [""; 0]);
    // The proxy can also take the header away for her.
    let joan = login.token(&claims("joan", 60, json!({})));
    assert!(shared.session(&joan, &[secret]).await.user.unwrap().groups_known);
    assert_eq!(groups("joan").await.unwrap(), [""; 0]);
    assert!(shared.said().is_empty());

    // More than the catalog keeps are still known, as what somebody can do is decided with
    // those of the token.
    let many: Vec<String> = (0..501).map(|number| format!("g{number}")).collect();
    let many = many.join(",");
    let lise = login.token(&claims("lise", 60, json!({})));
    let session = shared.session(&lise, &[secret, ("groups", many.as_str())]).await;
    assert!(session.user.unwrap().groups_known);
    assert!(groups("lise").await.is_none());
    assert_eq!(shared.said().len(), 1);

    let mary = login.token(&claims("mary", 60, json!({})));
    let session = shared.session(&mary, &[("groups", "a")]).await;
    assert!(!session.user.unwrap().groups_known);
    assert!(groups("mary").await.is_none());
    let users = shared.users().await;
    let id = users.iter().find(|user| user.identities[0].subject == "mary").unwrap().id.0;
    let said = shared.said();
    assert!(said.iter().any(|line| line.contains(&id.to_string()) && line.contains("not known")));
}

/// Users cannot sign in with options that could never work, and the server says so at once.
#[tokio::test]
async fn options_that_cannot_work_are_refused() {
    let bad = |keys_url: &str, change: fn(&mut SignInOptions)| {
        Shared::with(keys_url, options(), change).err()
    };
    let local = "http://127.0.0.1:1/keys";
    assert_eq!(bad(local, |_| {}), None);
    assert_eq!(bad("http://[::1]:1/keys", |_| {}), None);
    for url in ["http://login.example/keys", "ftp://127.0.0.1/keys", "/keys", "not an address"] {
        assert!(matches!(bad(url, |_| {}), Some(BadSignIn::KeysUrl(_))), "{url}");
    }
    let tokens = bad(local, |sign_in| sign_in.tokens.groups = GroupsFrom::Proxy);
    assert!(matches!(tokens, Some(BadSignIn::Tokens(_))));
    let header = bad(local, |sign_in| sign_in.token_header = "two words".to_owned());
    assert!(matches!(header, Some(BadSignIn::Header(_))));
    // One header cannot be both the token and the secret, however it is spelled.
    let same = bad(local, |sign_in| sign_in.secret_header = "AUTHORIZATION".to_owned());
    assert!(matches!(same, Some(BadSignIn::Header(_))));
}

/// Looking whether a directory tells upper from lower case leaves nothing behind in it.
#[test]
fn looking_at_case_leaves_nothing_behind() {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join("sign-in-case");
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).unwrap();
    let tells = tells_case(&directory).unwrap();
    assert_eq!(fs::read_dir(&directory).unwrap().count(), 0);
    // What the system itself says about two spellings of a name.
    fs::write(directory.join("name"), "").unwrap();
    assert_eq!(tells, !directory.join("NAME").exists());
    assert!(tells_case(&directory.join("missing")).is_err());
}
