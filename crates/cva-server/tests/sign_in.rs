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
        routing::get as on_get,
    },
    base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD},
    cva_catalog::{Catalog as _, ItemId, ItemKind, MemoryCatalog, NewItem, User},
    cva_identity::{GroupsFrom, Options, ProxySecret},
    cva_protocol::{ErrorInfo, ProjectEntry, SessionInfo},
    cva_server::{BadSignIn, Log, ServerOptions, SignInOptions, router_with_sign_in, tells_case},
    cva_storage::{MemoryStorage, project_directory},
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
    tokio_tungstenite::{connect_async, tungstenite::client::IntoClientRequest as _},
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
    url: String,
}

impl KeyServer {
    async fn start(signers: &[&Signer]) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/keys", listener.local_addr().unwrap());
        let keys = Arc::new(Mutex::new(Signer::key_set(signers)));
        let fetched = Arc::new(AtomicUsize::new(0));
        let (sent, counted) = (keys.clone(), fetched.clone());
        let send = move || {
            counted.fetch_add(1, Ordering::SeqCst);
            let keys = sent.lock().unwrap().clone();
            async move { keys }
        };
        let router = Router::new().route("/keys", on_get(send));
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self { keys, fetched, url }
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
        let mut request = Request::get(path).header("host", "localhost");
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
    let said = shared.said();
    assert!(said.iter().any(|line| line.contains(&url)), "{said:?}");
    assert!(said.len() <= 2, "{said:?}");

    // What is there is not a set of keys, or has none that can be used.
    let keys = KeyServer::start(&[]).await;
    let shared = Shared::new(&keys.url, |_| {});
    assert_eq!(shared.status(Some(&token), &[]).await.0, 503);
    *keys.keys.lock().unwrap() = "<html>".to_owned();
    assert_eq!(shared.status(Some(&token), &[]).await.0, 503);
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

    let mary = login.token(&claims("mary", 60, json!({})));
    let session = shared.session(&mary, &[("groups", "a")]).await;
    assert!(!session.user.unwrap().groups_known);
    assert!(groups("mary").await.is_none());
    let id = shared.users().await.into_iter().find(|user| user.groups.is_none()).unwrap().id.0;
    assert!(shared.said().iter().any(|line| line.contains(&id.to_string())));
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
