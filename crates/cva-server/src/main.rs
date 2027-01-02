//! `cva-server`: serves the KiCad projects in a directory.

use {
    cva_catalog::Catalog,
    cva_server::{RecoveryStore, ServerOptions, serve, serve_with_catalog},
    cva_storage_disk::DiskStorage,
    std::{
        env,
        net::{IpAddr, SocketAddr},
        path::PathBuf,
        process::ExitCode,
        sync::Arc,
    },
    tokio::net::TcpListener,
};

const USAGE: &str = "\
Usage: cva-server [--listen ADDRESS:PORT] [--host NAME]... [--https] [--web DIRECTORY]
                    [--edit DIRECTORY] [--symbols DIRECTORY] [--share-files]
                    [--catalog URL [--schema NAME] [--dsql]]
                    [--no-sign-in | --issuer URL --audience ID --keys URL [SIGN-IN OPTION]...]
                    DIRECTORY

Serves the KiCad projects in DIRECTORY to web viewers. Without --edit, files are only read.

  --listen ADDRESS:PORT  Where to listen (default: 127.0.0.1:8017). For an address that other
                         computers can reach, say who may use the server: --no-sign-in or --issuer.
  --host NAME            Another name by which browsers reach the server, such as that of this
                         computer, without a port. Requests for other names are refused, except
                         for localhost and the address to listen on. This is for others too, so
                         say who may use the server: --no-sign-in or --issuer.
  --no-sign-in           Nobody signs in. Whoever can reach the server can see all projects, and
                         also change them with --edit.
  --https                Browsers reach the server with HTTPS, through a proxy. It only has HTTP
                         itself.
  --web DIRECTORY        The web viewer to serve, as `npm run build` makes it in web/dist.
  --edit DIRECTORY       Lets everyone edit and save projects. Changes are kept in this directory
                         until they are saved, so that they are not lost if the server stops. It
                         is made if there is none, and should not be among the projects. The next
                         time, use the same one.
  --symbols DIRECTORY    The symbol libraries (.kicad_sym) that can be used in all projects, such as
                         those that come with KiCad. Projects can also have their own next to them.
  --share-files          Lets projects use schematics and symbol libraries that are in DIRECTORY but
                         outside of their own directories. Whoever can add or edit a project can
                         then read those of all others, and change their schematics with --edit.
  --catalog URL          The PostgreSQL database with the catalog of a shared server, such as
                         postgres://user@host/database. Leave the password out of it: PGPASSWORD
                         or ~/.pgpass can have it. The projects are then those of the catalog,
                         which `cva-admin import` adds, and DIRECTORY only has their files. The
                         grants of the catalog are not looked at yet.
  --schema NAME          The schema with the tables of the catalog (default: cirtoverria).
  --dsql                 The catalog is in an Amazon Aurora DSQL cluster, which signs in with AWS
                         credentials and no password.

Where users sign in, a proxy such as oauth2-proxy signs them in at a login server (OpenID Connect),
and adds the token that it gets there to their requests. Only the proxy may reach the server then.
This needs --catalog, which keeps who has signed in, and only runs on Linux, in a DIRECTORY that
tells upper from lower case. Grants are not looked at yet: whoever signs in sees every project.

  --issuer URL           The login server, exactly as its tokens name it (iss).
  --audience ID          Who the tokens have to be for (aud): the client ID that the proxy has at
                         the login server.
  --keys URL             Where the keys of the login server are, as a JSON Web Key Set (jwks_uri).
                         With https://, or on this computer.
  --token-header NAME    The header that the proxy puts the token in, alone or after `Bearer`
                         (default: Authorization).
  --subject-claim NAME   The claim that tells users apart (default: sub). For Microsoft Entra, it
                         has to be oid.
  --groups-claim NAME    The claim with the groups of a user (default: groups).
  --groups-header NAME   The groups are not in the token. The proxy puts them in this header, with
                         commas in between, such as X-Forwarded-Groups. Needs --proxy-secret-file.
  --proxy-secret-file FILE
                         A file with a secret of at least 32 bytes, which the proxy sends with each
                         request to show that it is the proxy. Then its groups are believed, and a
                         token that has expired is, until the session ends.
  --proxy-secret-header NAME
                         The header that the proxy puts the secret in (default:
                         Cirtoverria-Proxy-Secret).
  --trust-email-domain DOMAIN
                         The login server is believed for addresses in this domain, also where its
                         token does not say that an address is verified. Can be given several
                         times.
  --session-hours HOURS  How long a session lasts at most, from when the token was issued (default:
                         8). The proxy should end it then, and must not renew it.

Symbolic links in DIRECTORY and in that of --symbols are treated as if they were not there.
";

struct Arguments {
    listen: SocketAddr,
    hosts: Vec<String>,
    https: bool,
    web: Option<PathBuf>,
    edit: Option<PathBuf>,
    symbols: Option<PathBuf>,
    share_files: bool,
    catalog: Option<CatalogArguments>,

    /// How users sign in, if they do.
    sign_in: Option<SignInArguments>,
    directory: String,
}

/// How users sign in, as far as the command line says.
#[derive(Debug, Default, Eq, PartialEq)]
struct SignInArguments {
    issuer: Option<String>,
    audience: Option<String>,
    keys: Option<String>,
    token_header: Option<String>,
    subject_claim: Option<String>,
    groups_claim: Option<String>,
    groups_header: Option<String>,
    secret_file: Option<PathBuf>,
    secret_header: Option<String>,
    trusted_domains: Vec<String>,
    session_hours: Option<u64>,
}

impl SignInArguments {
    /// Says what is wrong with these, if they do not fit each other.
    fn problem(&self) -> Option<&'static str> {
        if self.issuer.is_none() {
            return Some("where users sign in, --issuer says at which login server");
        }
        if self.audience.is_none() {
            return Some("where users sign in, --audience says who their tokens are for");
        }
        if self.keys.is_none() {
            return Some("where users sign in, --keys says where the keys of the login server are");
        }
        if self.groups_claim.is_some() && self.groups_header.is_some() {
            return Some(
                "groups are in the token (--groups-claim) or from the proxy (--groups-header)",
            );
        }
        if self.secret_file.is_none() && self.groups_header.is_some() {
            return Some("groups from the proxy (--groups-header) need --proxy-secret-file");
        }
        if self.secret_file.is_none() && self.secret_header.is_some() {
            return Some("--proxy-secret-header is for a secret, which needs --proxy-secret-file");
        }
        None
    }
}

/// Where the catalog is.
struct CatalogArguments {
    url: String,

    /// The schema, if not the usual one.
    schema: Option<String>,
    dsql: bool,
}

/// Reads the arguments, or gives `None` if they ask for help.
fn arguments(mut arguments: impl Iterator<Item = String>) -> Result<Option<Arguments>, String> {
    let mut listen = SocketAddr::from(([127, 0, 0, 1], 8017));
    let (mut hosts, mut https, mut share_files) = (Vec::new(), false, false);
    let (mut web, mut edit, mut symbols, mut directory) = (None, None, None, None);
    let (mut catalog, mut schema, mut dsql) = (None, None, false);
    let (mut sign_in, mut no_sign_in) = (SignInArguments::default(), false);
    while let Some(argument) = arguments.next() {
        let mut value = || arguments.next().ok_or(format!("{argument} needs a value"));
        match argument.as_str() {
            "-h" | "--help" => return Ok(None),
            "--listen" => {
                let value = value()?;
                listen = value.parse().map_err(|_| format!("not an address and port: {value}"))?;
            }
            "--host" => {
                let value = value()?;
                // An IPv6 address has colons too, but is in brackets.
                if value.contains(':') && !value.ends_with(']') {
                    return Err(format!("not a name without a port: {value}"));
                }
                hosts.push(value);
            }
            "--https" => https = true,
            "--web" => web = Some(value()?.into()),
            "--edit" => edit = Some(value()?.into()),
            "--symbols" => symbols = Some(value()?.into()),
            "--share-files" => share_files = true,
            "--catalog" => catalog = Some(value()?),
            "--schema" => schema = Some(value()?),
            "--dsql" => dsql = true,
            "--no-sign-in" => no_sign_in = true,
            "--issuer" => sign_in.issuer = Some(value()?),
            "--audience" => sign_in.audience = Some(value()?),
            "--keys" => sign_in.keys = Some(value()?),
            "--token-header" => sign_in.token_header = Some(value()?),
            "--subject-claim" => sign_in.subject_claim = Some(value()?),
            "--groups-claim" => sign_in.groups_claim = Some(value()?),
            "--groups-header" => sign_in.groups_header = Some(value()?),
            "--proxy-secret-file" => sign_in.secret_file = Some(value()?.into()),
            "--proxy-secret-header" => sign_in.secret_header = Some(value()?),
            "--trust-email-domain" => sign_in.trusted_domains.push(value()?),
            "--session-hours" => {
                let value = value()?;
                let hours = value.parse().ok().filter(|hours| (1..=24 * 366).contains(hours));
                sign_in.session_hours =
                    Some(hours.ok_or(format!("not a number of hours for a session: {value}"))?);
            }
            option if option.starts_with('-') => return Err(format!("unknown option: {option}")),
            _ if directory.is_some() => return Err("only one directory can be served".to_owned()),
            _ => directory = Some(argument),
        }
    }
    let directory = directory.ok_or("no directory given")?;
    let catalog = match catalog {
        Some(url) => Some(CatalogArguments { url, schema, dsql }),
        None if schema.is_some() || dsql => {
            return Err("--schema and --dsql are for a catalog, which needs --catalog".to_owned());
        }
        None => None,
    };
    // Each project of a catalog only has its own files, or the grants on one would be for all.
    if catalog.is_some() && share_files {
        return Err("with --catalog, projects cannot share files (--share-files)".to_owned());
    }
    let sign_in = (sign_in != SignInArguments::default()).then_some(sign_in);
    if let Some(sign_in) = &sign_in {
        if no_sign_in {
            return Err("either nobody signs in (--no-sign-in), or users do (--issuer)".to_owned());
        }
        if let Some(problem) = sign_in.problem() {
            return Err(problem.to_owned());
        }
        if catalog.is_none() {
            return Err("where users sign in, a catalog keeps who they are (--catalog)".to_owned());
        }
    }
    // A server that others reach must not let everybody in only because nothing was said.
    if sign_in.is_none() && !no_sign_in && (!listen.ip().is_loopback() || !hosts.is_empty()) {
        let message = "others can reach a server with --host, or with --listen for an address of \
                       more than this computer. Say who may use it: everybody who can reach it \
                       (--no-sign-in), or those who sign in (--issuer, --audience, and --keys)";
        return Err(message.to_owned());
    }
    Ok(Some(Arguments {
        listen,
        hosts,
        https,
        web,
        edit,
        symbols,
        share_files,
        catalog,
        sign_in,
        directory,
    }))
}

/// An address as it is in the URLs that lead to it.
fn host(address: IpAddr) -> String {
    match address {
        IpAddr::V4(address) => address.to_string(),
        IpAddr::V6(address) => format!("[{address}]"),
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let line: Result<Vec<String>, _> = env::args_os().skip(1).map(|a| a.into_string()).collect();
    let line = line.map_err(|argument| format!("not Unicode: {}", argument.display()));
    let arguments = match line.and_then(|line| arguments(line.into_iter())) {
        Ok(Some(arguments)) => arguments,
        Ok(None) => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            eprintln!("{error}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(arguments).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

/// Connects to the catalog, and makes sure that its tables are those that this server knows.
async fn connect(arguments: CatalogArguments) -> Result<Arc<dyn Catalog>, String> {
    let CatalogArguments { url, schema, dsql } = arguments;
    #[cfg(feature = "catalog")]
    {
        use cva_catalog_postgres::{DEFAULT_SCHEMA, PostgresCatalog};

        let schema = schema.as_deref().unwrap_or(DEFAULT_SCHEMA);
        let failed = |error| format!("the catalog: {error}");
        let catalog = PostgresCatalog::connect_to(&url, schema, dsql).await.map_err(failed)?;
        catalog.check().await.map_err(failed)?;
        Ok(Arc::new(catalog))
    }
    #[cfg(not(feature = "catalog"))]
    {
        let _ = (url, schema, dsql);
        let message = "this cva-server was built without catalogs: build it with the feature \
                       `catalog`, or `dsql` for Amazon Aurora DSQL";
        Err(message.to_owned())
    }
}

/// How users sign in, with the server that is for them.
#[cfg(feature = "sign-in")]
mod shared {
    use {
        super::SignInArguments,
        cva_catalog::Catalog,
        cva_identity::{GroupsFrom, Options, ProxySecret},
        cva_server::{Log, ServerOptions, SignInOptions, serve_with_sign_in, tells_case},
        cva_storage_disk::DiskStorage,
        std::{fs, path::Path, sync::Arc},
        tokio::net::TcpListener,
    };

    pub(super) type Prepared = SignInOptions;

    /// Reads what the command line leaves in files, and fails if the server cannot be shared
    /// where it runs, with the projects in `root`.
    pub(super) fn prepare(arguments: SignInArguments, root: &Path) -> Result<Prepared, String> {
        if !cfg!(target_os = "linux") {
            let message = "a server where users sign in only runs on Linux. Elsewhere, it can \
                           run in a container or a virtual machine with Linux, with its \
                           directory inside";
            return Err(message.to_owned());
        }
        let shown = root.display();
        let tells = tells_case(root).map_err(|error| {
            format!("{shown}: cannot find out whether upper and lower case differ here: {error}")
        })?;
        if !tells {
            return Err(format!(
                "{shown} does not tell upper from lower case in the names of files, so a server \
                 where users sign in cannot keep its projects there"
            ));
        }
        options(arguments)
    }

    pub(super) fn options(arguments: SignInArguments) -> Result<SignInOptions, String> {
        let missing = || "sign-in needs --issuer, --audience, and --keys".to_owned();
        let issuer = arguments.issuer.ok_or_else(missing)?;
        let audience = arguments.audience.ok_or_else(missing)?;
        let keys = arguments.keys.ok_or_else(missing)?;
        let mut tokens = Options::new(issuer, audience);
        if let Some(claim) = arguments.subject_claim {
            tokens.subject_claim = claim;
        }
        if let Some(claim) = arguments.groups_claim {
            tokens.groups = GroupsFrom::Token { claim };
        }
        if arguments.groups_header.is_some() {
            tokens.groups = GroupsFrom::Proxy;
        }
        tokens.trusted_email_domains = arguments.trusted_domains;
        if let Some(hours) = arguments.session_hours {
            tokens.longest_session = hours.saturating_mul(60 * 60);
        }
        if let Some(file) = arguments.secret_file {
            let shown = file.display();
            let secret = fs::read_to_string(&file).map_err(|error| format!("{shown}: {error}"))?;
            // Programs that write such a file tend to end it with a new line.
            let secret = secret.trim_end_matches(['\r', '\n']);
            let secret = ProxySecret::new(secret).map_err(|error| format!("{shown}: {error}"))?;
            tokens.proxy_secret = Some(secret);
        }
        let log = Log::new(|line| eprintln!("{line}"));
        let mut options = SignInOptions::new(tokens, keys, log);
        if let Some(name) = arguments.token_header {
            options.token_header = name;
        }
        if let Some(name) = arguments.secret_header {
            options.secret_header = name;
        }
        if let Some(name) = arguments.groups_header {
            options.groups_header = name;
        }
        Ok(options)
    }

    pub(super) async fn serve(
        listener: TcpListener,
        storage: DiskStorage,
        catalog: Arc<dyn Catalog>,
        options: ServerOptions,
        sign_in: Prepared,
    ) -> Result<(), String> {
        let root = storage.root().display().to_string();
        let address = listener.local_addr().map_err(|error| error.to_string())?;
        let issuer = sign_in.tokens.issuer.clone();
        let edit = if options.editing.is_some() { ", and can change it" } else { "" };
        // Nothing is said to be served before it is known that users can sign in like this.
        let serving = serve_with_sign_in(listener, Arc::new(storage), catalog, options, sign_in);
        let serving = serving.map_err(|error| error.to_string())?;
        println!(
            "Serving the projects of the catalog, with their files in {root}, on \
             http://{address}, to those who sign in at {issuer}"
        );
        println!(
            "Grants are not looked at yet: whoever signs in sees every project{edit}. Do not \
             share this server before they are."
        );
        serving.await;
        Ok(())
    }
}

/// Without sign-in, nothing of this can be done.
#[cfg(not(feature = "sign-in"))]
mod shared {
    use {
        super::SignInArguments,
        cva_catalog::Catalog,
        cva_server::ServerOptions,
        cva_storage_disk::DiskStorage,
        std::{path::Path, sync::Arc},
        tokio::net::TcpListener,
    };

    pub(super) type Prepared = ();

    const MISSING: &str = "this cva-server was built without sign-in: build it with the feature \
                           `sign-in`, and `catalog` for the catalog that it needs";

    pub(super) fn prepare(_: SignInArguments, _: &Path) -> Result<Prepared, String> {
        Err(MISSING.to_owned())
    }

    pub(super) async fn serve(
        _: TcpListener,
        _: DiskStorage,
        _: Arc<dyn Catalog>,
        _: ServerOptions,
        (): Prepared,
    ) -> Result<(), String> {
        Err(MISSING.to_owned())
    }
}

async fn run(arguments: Arguments) -> Result<(), String> {
    let Arguments {
        listen,
        hosts,
        https,
        web,
        edit,
        symbols,
        share_files,
        catalog,
        sign_in,
        directory,
    } = arguments;
    let storage = DiskStorage::new(&directory).map_err(|e| format!("{directory}: {e}"))?;
    let root = storage.root().display().to_string();
    let sign_in = sign_in.map(|sign_in| shared::prepare(sign_in, storage.root())).transpose()?;
    // Otherwise every page would just be missing.
    if let Some(web) = &web
        && !web.join("index.html").is_file()
    {
        return Err(format!("{} does not have the web viewer; build it first", web.display()));
    }
    if let Some(symbols) = &symbols
        && !symbols.is_dir()
    {
        return Err(format!("{} is not a directory with symbol libraries", symbols.display()));
    }
    let open = |edit: PathBuf| {
        RecoveryStore::open(&edit, &root).map_err(|error| format!("{}: {error}", edit.display()))
    };
    let editing = edit.map(open).transpose()?;
    let mut options =
        ServerOptions { https, web, editing, symbols, share_files, ..ServerOptions::default() };
    options.hosts.push(host(listen.ip()));
    options.hosts.extend(hosts);

    let failed = |error| format!("cannot listen on {listen}: {error}");
    let listener = TcpListener::bind(listen).await.map_err(failed)?;
    let address = listener.local_addr().map_err(failed)?;
    let Some(catalog) = catalog else {
        println!("Serving the projects in {root} on http://{address}");
        serve(listener, Arc::new(storage), options).await;
        return Ok(());
    };
    let catalog = connect(catalog).await?;
    if let Some(sign_in) = sign_in {
        return shared::serve(listener, storage, catalog, options, sign_in).await;
    }
    println!(
        "Serving the projects of the catalog, with their files in {root}, on http://{address}"
    );
    println!(
        "Nobody signs in yet, so grants are not looked at: whoever can reach this server sees \
         every project."
    );
    serve_with_catalog(listener, Arc::new(storage), catalog, options).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str) -> Result<Option<Arguments>, String> {
        arguments(line.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn command_line() {
        let read_all = |line| read(line).unwrap().unwrap();
        let plain = read_all("designs");
        assert_eq!((plain.listen.to_string(), plain.hosts.len()), ("127.0.0.1:8017".into(), 0));
        let all = read_all(
            "--host a --listen [::]:80 designs --host b --web c --edit d --symbols e --no-sign-in",
        );
        assert_eq!((all.listen.to_string(), all.directory), ("[::]:80".into(), "designs".into()));
        assert_eq!((all.hosts, all.web), (vec!["a".into(), "b".into()], Some("c".into())));
        assert_eq!((all.edit, plain.edit), (Some("d".into()), None));
        assert_eq!((all.symbols, plain.symbols), (Some("e".into()), None));
        assert!(!all.https && read_all("--https a").https);
        assert!(!all.share_files && read_all("--share-files a").share_files);
        assert!(all.catalog.is_none());
        let cataloged = read_all("--catalog postgres://h/d --dsql a --schema s").catalog.unwrap();
        assert_eq!((cataloged.url.as_str(), cataloged.dsql), ("postgres://h/d", true));
        assert_eq!(cataloged.schema.as_deref(), Some("s"));
        let usual = read_all("a --catalog postgres://h/d").catalog.unwrap();
        assert!(usual.schema.is_none() && !usual.dsql);
        assert_eq!(read_all("--host [::2] a --no-sign-in").hosts, ["[::2]"]);
        assert_eq!(host(all.listen.ip()), "[::]");
        assert_eq!(host(plain.listen.ip()), "127.0.0.1");
        assert!(read("designs --help").unwrap().is_none());
        for bad in [
            "",
            "--listen",
            "designs --web",
            "designs --edit",
            "designs --symbols",
            "--listen x designs",
            "--port 1 designs",
            "a b",
            "--host a:1 b",
            "--catalog",
            "--schema s a",
            "--dsql a",
            "--catalog c --share-files a",
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }

    /// A server that others can reach does not start until somebody says who may use it.
    #[test]
    fn who_may_use_the_server_has_to_be_said() {
        let sign_in = "--issuer https://l --audience p --keys https://l/keys --catalog c";
        for alone in ["a", "--listen 127.0.0.1:1 a", "--listen [::1]:1 a", "--no-sign-in a"] {
            assert!(read(alone).unwrap().unwrap().sign_in.is_none(), "{alone}");
        }
        for open in ["--listen 0.0.0.0:1 a", "--listen 192.0.2.1:1 a", "--host n a"] {
            assert!(read(open).is_err(), "{open}");
            assert!(read(&format!("{open} --catalog c")).is_err(), "{open}");
            assert!(read(&format!("{open} --no-sign-in")).unwrap().unwrap().sign_in.is_none());
            assert!(read(&format!("{open} {sign_in}")).unwrap().unwrap().sign_in.is_some());
        }

        let all = format!(
            "{sign_in} a --token-header t --subject-claim oid --groups-header g \
             --proxy-secret-file f --proxy-secret-header s --trust-email-domain x.example \
             --trust-email-domain y.example --session-hours 2"
        );
        let all = read(&all).unwrap().unwrap().sign_in.unwrap();
        assert_eq!(
            (all.issuer.as_deref(), all.audience.as_deref()),
            (Some("https://l"), Some("p"))
        );
        assert_eq!(
            (all.keys.as_deref(), all.token_header.as_deref()),
            (Some("https://l/keys"), Some("t"))
        );
        assert_eq!(
            (all.subject_claim.as_deref(), all.groups_header.as_deref()),
            (Some("oid"), Some("g"))
        );
        assert_eq!((all.secret_file, all.secret_header), (Some("f".into()), Some("s".into())));
        assert_eq!((all.trusted_domains.len(), all.session_hours), (2, Some(2)));
        let claim = read(&format!("{sign_in} a --groups-claim roles")).unwrap().unwrap();
        assert_eq!(claim.sign_in.unwrap().groups_claim.as_deref(), Some("roles"));

        for bad in [
            // Users are kept in a catalog.
            "--issuer https://l --audience p --keys https://l/keys a",
            "--audience p --keys https://l/keys --catalog c a",
            "--issuer https://l --keys https://l/keys --catalog c a",
            "--issuer https://l --audience p --catalog c a",
            "--subject-claim oid --catalog c a",
            &format!("{sign_in} a --no-sign-in"),
            &format!("{sign_in} a --groups-header g"),
            &format!("{sign_in} a --groups-header g --groups-claim c --proxy-secret-file f"),
            &format!("{sign_in} a --proxy-secret-header s"),
            &format!("{sign_in} a --session-hours 0"),
            &format!("{sign_in} a --session-hours x"),
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }

    /// What the command line says about sign-in reaches the server, with the secret of the proxy
    /// as its file has it.
    #[cfg(feature = "sign-in")]
    #[test]
    fn flags_become_options() {
        use {cva_identity::GroupsFrom, std::fs};

        let name = format!("cva-sign-in-flags-{}", std::process::id());
        let directory = env::temp_dir().join(name);
        fs::create_dir_all(&directory).unwrap();
        let file = |name: &str, contents: &str| {
            let file = directory.join(name);
            fs::write(&file, contents).unwrap();
            file.to_str().unwrap().to_owned()
        };
        let read_options = |line: &str| {
            let line =
                format!("--issuer https://l --audience p --keys https://l/k --catalog c a {line}");
            shared::options(read(&line).unwrap().unwrap().sign_in.unwrap())
        };

        let usual = read_options("").unwrap();
        let tokens = &usual.tokens;
        assert_eq!((tokens.issuer.as_str(), tokens.audience.as_str()), ("https://l", "p"));
        assert_eq!(
            (usual.keys_url.as_str(), tokens.subject_claim.as_str()),
            ("https://l/k", "sub")
        );
        assert!(tokens.proxy_secret.is_none() && tokens.trusted_email_domains.is_empty());

        let secret = file("secret", &format!("{}\r\n", "s".repeat(32)));
        let all = read_options(&format!(
            "--token-header t --subject-claim oid --groups-header g --proxy-secret-file {secret} \
             --proxy-secret-header s --trust-email-domain x.example --session-hours 2"
        ));
        let all = all.unwrap();
        assert_eq!((all.token_header.as_str(), all.secret_header.as_str()), ("t", "s"));
        assert_eq!(
            (all.groups_header.as_str(), all.tokens.groups.clone()),
            ("g", GroupsFrom::Proxy)
        );
        assert_eq!((all.tokens.subject_claim.as_str(), all.tokens.longest_session), ("oid", 7_200));
        assert!(all.tokens.proxy_secret.is_some());
        assert_eq!(all.tokens.trusted_email_domains, ["x.example"]);
        assert!(all.token_header != usual.token_header && all.secret_header != usual.secret_header);
        let claim = read_options("--groups-claim roles").unwrap().tokens.groups;
        assert_eq!(claim, GroupsFrom::Token { claim: "roles".to_owned() });

        // The end of the line is not part of the secret, so this one is too short.
        let short = file("short", &format!("{}\n", "s".repeat(31)));
        assert!(read_options(&format!("--proxy-secret-file {short}")).is_err());
        let missing = directory.join("missing").to_str().unwrap().to_owned();
        assert!(read_options(&format!("--proxy-secret-file {missing}")).is_err());
        fs::remove_dir_all(&directory).unwrap();
    }
}
