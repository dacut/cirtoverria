//! A server for viewers of electronic designs.
//!
//! [`serve`] answers the requests that [`cva_protocol`] describes, for the projects in a
//! [`Storage`]. When files of an open project change, its viewers get the changes.
//!
//! Projects are opened when somebody first asks for them and closed when nobody has for a while.
//!
//! Viewers know a project by an ID. Without a catalog, the server makes one up when it first lists
//! the project, and only keeps it until it stops.
//!
//! # With a catalog
//!
//! [`serve_with_catalog`] is for a server whose projects are in a [`Catalog`], which says what
//! they are called and which folders they are in. Their IDs are those of the catalog, and stay the
//! same for good. The storage then only has their files, each project in a directory for its ID
//! ([`cva_storage::project_directory`]), and nothing else in it is a project.
//!
//! Unless users sign in, the grants of the catalog are not looked at, and whoever can reach the
//! server can see all its projects, as without a catalog.
//!
//! # Where users sign in
//!
//! With the feature `sign-in`, [`serve_with_sign_in`] is for a server that several people share.
//! A proxy in front of it signs them in at a login server, and adds the token that it got there
//! to their requests. The server checks the token of each request with [`cva_identity`], for which
//! it fetches the keys of the login server, and tells the catalog who has signed in. This follows
//! the plan in `docs/permissions.md`.
//!
//! - Only somebody who is signed in gets an answer to a request under `/api`. Everybody else
//!   gets the status 401, which says to sign in, and the page if the server has one.
//! - A token that is wrong, and would be after signing in again, is a mistake in how the server
//!   is set up. The answer says so, with the status 500, and so does the log.
//! - Somebody who is blocked in the catalog gets the status 403 for new requests, within a few
//!   seconds.
//!
//! **The grants of the catalog are not looked at yet.** Whoever is signed in sees every project,
//! and can edit them all if anybody can.
//!
//! **A connection that follows a project has to be renewed** there, as the proxy only looks at
//! who somebody is when it opens. The viewer is told what to renew it by, and does so with an
//! ordinary request every five minutes, which only arrives if the proxy still has a session for
//! the user. The server ends a connection that was not renewed for 15 minutes, or whose user has
//! to sign in again, and says so first. It also ends those of somebody who is blocked, once it
//! notices: when they next ask for something, as a viewer does with each renewal. It does not
//! look by itself yet.
//!
//! # Editing
//!
//! With a [`RecoveryStore`], viewers can edit the schematics of projects, several at the same time.
//! Their changes are for all of them, and nobody has to save before somebody else can go on. They
//! are only written to the storage when somebody saves the project.
//!
//! Until then, the changed files are kept in the recovery store. If the server stops, or if nobody
//! has the project open for a while, they are there when it is opened again. Only what each user
//! could undo is forgotten then.
//!
//! They are kept by the path of the project, and another project can be there when it is opened
//! again. So if a file in the storage is not the one that its changes were made to, they are set
//! aside: the project is shown as it is stored, and nobody can edit it until somebody
//! [restores](cva_protocol::Command::Restore) or discards them.
//!
//! If somebody else changes other files of the project in the storage, such as with KiCad, the
//! project is loaded again with both changes. If they change a file that also has changes here,
//! those stay, and it is for the users to decide which to keep: saving then has to
//! [overwrite](cva_protocol::Command::Save) the file. This also happens if KiCad has the project
//! open at the same time. The files that KiCad makes to tell others about that are not looked at.
//!
//! # Security
//!
//! Unless [users sign in](crate#where-users-sign-in), whoever can reach the server can see all
//! projects in the storage, and also change them if there is a recovery store. It only answers
//! requests for the
//! names in [`ServerOptions::hosts`], and WebSockets only from its own pages. Without that, any web
//! page that its user visits could do the same.
//!
//! A project can name any file as one of its sheets or libraries. Only those in its own directory
//! are used, unless [`ServerOptions::share_files`] says otherwise. Otherwise, whoever can add a
//! project could read and overwrite the schematics of others with it.
//!
//! Projects can come from strangers. [`Limits`] keep them from using too much memory. Viewers
//! cannot either: what is sent to many is shared, and connections that do not accept it are closed.
//!
//! Nothing is compressed, since that would take work and memory for each of them. The proxy that a
//! server needs for HTTPS can do so, also for scenes, which are `application/octet-stream`.
//!
//! There is no limit on the time that it takes to load a project. Usually, that only depends on its
//! size, but strangers can make projects that take much longer, and others have to wait for them
//! ([`Limits::loading_projects`]).

mod api;
mod commands;
mod connection;
mod editing;
mod error;
mod ids;
mod item;
mod known;
mod listing;
mod live_socket;
mod load;
#[cfg(feature = "sign-in")]
mod login_keys;
mod open;
mod preview;
mod project_storage;
mod recovery;
mod renewal;
#[cfg(feature = "sign-in")]
mod shared;
#[cfg(feature = "sign-in")]
mod sign_in;
mod symbols;
mod task;

use {
    crate::{
        connection::serve_connections, ids::ProjectIds, known::Known, listing::Listing,
        open::Projects, renewal::Renewals, symbols::Symbols,
    },
    axum::{
        Router,
        http::{HeaderName, HeaderValue, header},
        middleware,
        routing::{any, get, post},
    },
    cva_catalog::Catalog,
    cva_kicad_project::DesignLimits,
    cva_storage::Storage,
    std::{path::PathBuf, sync::Arc, time::Duration},
    tokio::{net::TcpListener, sync::Semaphore},
    tower_http::{services::ServeDir, set_header::SetResponseHeaderLayer},
};

pub use recovery::RecoveryStore;
#[cfg(feature = "sign-in")]
pub use {
    shared::tells_case,
    sign_in::{BadSignIn, Log, SignInOptions},
};

/// What tells who sent a request, on a server where users sign in.
#[cfg(feature = "sign-in")]
type Gate = Arc<sign_in::Gate>;

/// Without sign-in, nothing makes one.
#[cfg(not(feature = "sign-in"))]
type Gate = ();

/// For how many of the last commands of a project it is known that they were done.
const MAX_REMEMBERED: usize = 1_000;

/// How a server works.
#[derive(Clone, Debug)]
pub struct ServerOptions {
    /// The names or addresses, without ports, by which browsers can reach the server. IPv6 addresses
    /// are in brackets.
    pub hosts: Vec<String>,

    /// Whether browsers reach the server with HTTPS, through a proxy, as it only has HTTP itself.
    /// Only pages from there can then follow projects, and only those with HTTP otherwise.
    pub https: bool,

    /// How often to look for changes to the files of open projects. A change is shown once the
    /// files stay the same for as long, so that they are not read while a program is still writing
    /// them.
    pub poll_interval: Duration,

    /// How long to keep a project open that nobody looks at.
    pub idle_time: Duration,

    /// Where to keep changes to projects until they are saved. With this, all who can reach the
    /// server can edit and save projects. Without, they can only look at them.
    pub editing: Option<RecoveryStore>,

    /// The directory with the symbol libraries (`.kicad_sym`) for all projects, such as those that
    /// come with KiCad. Projects can also have their own next to them. As long as nobody can edit,
    /// nobody needs them. Symbolic links in it are treated as if they were not there.
    pub symbols: Option<PathBuf>,

    /// Whether projects can use schematics and symbol libraries outside of their own directories,
    /// anywhere in the storage. Saving a project then also changes such schematics. This is for a
    /// server whose users can all change every project anyway. With a catalog, no project can.
    ///
    /// Without this, such files are refused, whether they are there or not. The directory of a
    /// project is the one that its project file is in, with all that is below, so a project at the
    /// root of the storage can still use everything.
    pub share_files: bool,

    /// How much projects can use.
    pub limits: Limits,

    /// The directory with the web viewer, as `npm run build` in `web` makes it. Without it, the
    /// server only answers requests for data.
    pub web: Option<PathBuf>,
}

/// What the web viewer's page can do. It only needs what is on this server, so if a name in a
/// design ever got into the page as code, it would not run.
const CONTENT_POLICY: &str = "default-src 'none'; connect-src 'self'; img-src 'self'; \
    script-src 'self'; style-src 'self'; base-uri 'none'; form-action 'none'; \
    frame-ancestors 'self'";

/// How much projects can use.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// The most bytes in the files of a project.
    pub project_bytes: usize,

    /// The most files of a project, besides its board.
    pub project_files: usize,

    /// The largest design, which is the schematics of a project.
    pub design: DesignLimits,

    /// The most bytes of memory that reading the board of a project can take, which comes after the
    /// schematics. This is counted before the memory is used, and is two or three times what most
    /// boards need.
    pub board_memory: u64,

    /// The most bytes of memory that drawing the schematics of a project can take, roughly, and
    /// then drawing its board. This is only needed while the project is loaded.
    pub drawing_bytes: u64,

    /// The most bytes in the symbol libraries of a project, and in each of those that all projects
    /// have. It takes several times as much memory to read them, one after another.
    pub symbol_bytes: usize,

    /// The most bytes in the description of a project, which has the names of all drawings and what
    /// is wrong with the project.
    pub info_bytes: usize,

    /// The most projects that are open at the same time.
    pub open_projects: usize,

    /// The most projects that are loaded at the same time.
    pub loading_projects: usize,

    /// The most projects that are edited at the same time, which includes drawing them again. This
    /// can take as much memory as drawing them after they were loaded.
    pub editing_projects: usize,

    /// The most bytes in the commands of all viewers that wait to be carried out. There should be
    /// room for one of 1 MiB, which is the most that one can have.
    pub command_bytes: usize,

    /// The most connections at the same time. More have to wait.
    pub connections: usize,

    /// The most viewers that can follow projects at the same time. Each needs one connection, and
    /// another now and then. If they can edit, each can also take 1 MiB for a message that is still
    /// arriving.
    pub viewers: usize,
}

/// For a server that only the computer it runs on can reach.
impl Default for ServerOptions {
    fn default() -> Self {
        Self {
            hosts: ["localhost", "127.0.0.1", "[::1]"].map(str::to_owned).into(),
            https: false,
            poll_interval: Duration::from_millis(500),
            idle_time: Duration::from_secs(60),
            editing: None,
            symbols: None,
            share_files: false,
            limits: Limits::default(),
            web: None,
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            project_bytes: 256 << 20,
            project_files: 10_000,
            design: DesignLimits { bytes: 512 << 20, sheets: 2_000, depth: 100, memory: 1 << 30 },
            board_memory: 2 << 30,
            drawing_bytes: 1 << 30,
            symbol_bytes: 64 << 20,
            info_bytes: 16 << 20,
            open_projects: 64,
            loading_projects: 2,
            editing_projects: 4,
            command_bytes: 64 << 20,
            connections: 2_000,
            viewers: 1_000,
        }
    }
}

/// What all requests share.
#[derive(Clone)]
struct Server {
    listing: Listing,
    projects: Projects,
    symbols: Symbols,
    limits: Limits,
    hosts: Arc<[String]>,
    https: bool,

    /// Whether everybody can edit projects.
    can_edit: bool,

    /// Whether a project keeps its ID for good, which it does in a catalog.
    ids_last: bool,

    /// One for each viewer that can still connect.
    viewers: Arc<Semaphore>,

    /// One for each byte that commands can still have.
    command_room: Arc<Semaphore>,

    /// The connections that their viewers have to renew, which are those of users who signed in.
    renewals: Renewals,
}

/// Serves the projects in `storage` to all who connect, for as long as this is polled.
///
/// A connection is closed when
///
/// - the headers of the next request do not arrive within 30 seconds,
/// - nothing was sent on it either way for five minutes, or
/// - the other side accepts less than 64 KiB in a minute although there is more.
pub async fn serve(listener: TcpListener, storage: Arc<dyn Storage>, options: ServerOptions) {
    let connections = options.limits.connections;
    serve_connections(listener, connections, router(storage, options)).await;
}

/// The same for the projects of `catalog`, whose files are in `storage`. See
/// [the crate](crate#with-a-catalog).
pub async fn serve_with_catalog(
    listener: TcpListener,
    storage: Arc<dyn Storage>,
    catalog: Arc<dyn Catalog>,
    options: ServerOptions,
) {
    let connections = options.limits.connections;
    let router = router_with_catalog(storage, catalog, options);
    serve_connections(listener, connections, router).await;
}

/// The same for a server where [users sign in](crate#where-users-sign-in) as `sign_in` says.
///
/// This fails at once if they never could, and anywhere but on Linux, before anybody is served.
/// Otherwise, what it returns serves for as long as it is polled. It has to be called in a Tokio
/// runtime.
///
/// Whoever calls this also has to make sure that the directory of the storage
/// [tells upper from lower case](tells_case). Elsewhere, two spellings of a path are the same
/// file, and the storage does not keep the files of users apart as well.
#[cfg(feature = "sign-in")]
pub fn serve_with_sign_in(
    listener: TcpListener,
    storage: Arc<dyn Storage>,
    catalog: Arc<dyn Catalog>,
    options: ServerOptions,
    sign_in: SignInOptions,
) -> Result<impl Future<Output = ()>, BadSignIn> {
    if !cfg!(target_os = "linux") {
        return Err(BadSignIn::NotLinux);
    }
    let connections = options.limits.connections;
    let router = router_with_sign_in(storage, catalog, options, sign_in)?;
    Ok(serve_connections(listener, connections, router))
}

/// What [`serve`] answers requests with. It has to run in a Tokio runtime with a clock. This does
/// not see connections, so whoever uses it without [`serve`] has to limit those, and how long they
/// last.
pub fn router(storage: Arc<dyn Storage>, options: ServerOptions) -> Router {
    router_for(storage, options, Known::Listed(ProjectIds::default()), None)
}

/// What [`serve_with_catalog`] answers requests with, which is to it what [`router`] is to
/// [`serve`].
pub fn router_with_catalog(
    storage: Arc<dyn Storage>,
    catalog: Arc<dyn Catalog>,
    mut options: ServerOptions,
) -> Router {
    // Each project only has its own directory. Otherwise, the grants on one would be for the files
    // of all.
    options.share_files = false;
    router_for(storage, options, Known::Cataloged(catalog), None)
}

/// What [`serve_with_sign_in`] answers requests with, which is to it what [`router`] is to
/// [`serve`]. This does not look at where it runs.
#[cfg(feature = "sign-in")]
pub fn router_with_sign_in(
    storage: Arc<dyn Storage>,
    catalog: Arc<dyn Catalog>,
    mut options: ServerOptions,
    sign_in: SignInOptions,
) -> Result<Router, BadSignIn> {
    options.share_files = false;
    let renewals = Renewals::default();
    let gate = Arc::new(sign_in::Gate::new(sign_in, catalog.clone(), renewals.clone())?);
    let prepared = gate.clone();
    tokio::spawn(async move { prepared.prepare().await });
    Ok(router_for(storage, options, Known::Cataloged(catalog), Some((gate, renewals))))
}

/// Lets only those requests through to `api` that `gate` knows the sender of, whatever `api`
/// would answer them.
#[cfg(feature = "sign-in")]
fn gated(api: Router<Server>, gate: Gate) -> Router<Server> {
    api.layer(middleware::from_fn_with_state(gate, sign_in::identify))
}

/// Without sign-in, nothing can tell who sent a request, so none gets through.
#[cfg(not(feature = "sign-in"))]
fn gated(_: Router<Server>, (): Gate) -> Router<Server> {
    Router::new()
}

fn router_for(
    storage: Arc<dyn Storage>,
    options: ServerOptions,
    known: Known,
    gate: Option<(Gate, Renewals)>,
) -> Router {
    let hosts = options.hosts.clone().into();
    let web = options.web.clone();
    let viewers = Arc::new(Semaphore::new(options.limits.viewers));
    let command_room = Arc::new(Semaphore::new(options.limits.command_bytes));
    let (https, can_edit) = (options.https, options.editing.is_some());
    let ids_last = matches!(known, Known::Cataloged(_));
    let listing = Listing::new(storage.clone(), known.clone());
    let limits = options.limits;
    let symbols = Symbols::new(storage.clone(), &options);
    if can_edit && options.symbols.is_some() {
        let symbols = symbols.clone();
        tokio::spawn(async move { symbols.prepare().await });
    }
    let projects = Projects::new(storage, options, known);
    let (gate, renewals) = gate.unzip();
    let renewals = renewals.unwrap_or_default();
    let server = Server {
        listing,
        projects,
        symbols,
        limits,
        hosts,
        https,
        can_edit,
        ids_last,
        viewers,
        command_room,
        renewals,
    };
    let same_origin = HeaderName::from_static("cross-origin-resource-policy");
    let header =
        |name, value| SetResponseHeaderLayer::overriding(name, HeaderValue::from_static(value));
    let router = Router::new()
        .route("/api/session", get(api::session))
        .route("/api/projects", get(api::projects))
        .route("/api/project", get(api::project))
        .route("/api/scene", get(api::scene))
        .route("/api/item", get(api::item))
        .route("/api/symbols", get(api::symbols))
        .route("/api/preview", get(api::preview))
        .route("/api/live", get(live_socket::live))
        .route("/api/renew", post(api::renew))
        .route("/api/{*path}", any(api::not_found))
        .method_not_allowed_fallback(api::method_not_allowed);
    // This is all that there is under `/api`. The page, which comes after this, is for everybody,
    // so that it can say who has to sign in.
    let router = match gate {
        Some(gate) => gated(router, gate),
        None => router,
    };
    let router = match web {
        Some(web) => router.fallback_service(ServeDir::new(web).fallback(get(api::not_found))),
        None => router.fallback(api::not_found),
    };
    router
        .layer(middleware::from_fn_with_state(server.clone(), api::check_host))
        // The next request may get another answer.
        .layer(header(header::CACHE_CONTROL, "no-store"))
        .layer(header(header::X_CONTENT_TYPE_OPTIONS, "nosniff"))
        .layer(header(header::CONTENT_SECURITY_POLICY, CONTENT_POLICY))
        .layer(header(same_origin, "same-origin"))
        .with_state(server)
}
