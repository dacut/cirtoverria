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
                    [--catalog URL [--schema NAME] [--dsql]] DIRECTORY

Serves the KiCad projects in DIRECTORY to web viewers. Without --edit, files are only read.

  --listen ADDRESS:PORT  Where to listen (default: 127.0.0.1:8017). There is no sign-in: anyone who
                         can reach another address can see all projects, and also change them with
                         --edit.
  --host NAME            Another name by which browsers reach the server, such as that of this
                         computer, without a port. Requests for other names are refused, except
                         for localhost and the address to listen on.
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
                         which `cva-admin import` adds, and DIRECTORY only has their files. Nobody
                         signs in yet, so the grants of the catalog are not looked at.
  --schema NAME          The schema with the tables of the catalog (default: cirtoverria).
  --dsql                 The catalog is in an Amazon Aurora DSQL cluster, which signs in with AWS
                         credentials and no password.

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
    directory: String,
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
    Ok(Some(Arguments {
        listen,
        hosts,
        https,
        web,
        edit,
        symbols,
        share_files,
        catalog,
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
        let not_ready = |error| {
            format!("the catalog: {error}\nMake or update its tables first: cva-admin tables")
        };
        catalog.check().await.map_err(not_ready)?;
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

async fn run(arguments: Arguments) -> Result<(), String> {
    let Arguments { listen, hosts, https, web, edit, symbols, share_files, catalog, directory } =
        arguments;
    let storage = DiskStorage::new(&directory).map_err(|e| format!("{directory}: {e}"))?;
    let root = storage.root().display().to_string();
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
        let all =
            read_all("--host a --listen [::]:80 designs --host b --web c --edit d --symbols e");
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
        assert_eq!(read_all("--host [::2] a").hosts, ["[::2]"]);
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
}
