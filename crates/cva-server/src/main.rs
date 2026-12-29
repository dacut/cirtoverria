//! `cva-server`: serves the KiCad projects in a directory.

use {
    cva_server::{RecoveryStore, ServerOptions, serve},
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
                    [--edit DIRECTORY] [--symbols DIRECTORY] [--share-files] DIRECTORY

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
    directory: String,
}

/// Reads the arguments, or gives `None` if they ask for help.
fn arguments(mut arguments: impl Iterator<Item = String>) -> Result<Option<Arguments>, String> {
    let mut listen = SocketAddr::from(([127, 0, 0, 1], 8017));
    let (mut hosts, mut https, mut share_files) = (Vec::new(), false, false);
    let (mut web, mut edit, mut symbols, mut directory) = (None, None, None, None);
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
            option if option.starts_with('-') => return Err(format!("unknown option: {option}")),
            _ if directory.is_some() => return Err("only one directory can be served".to_owned()),
            _ => directory = Some(argument),
        }
    }
    let directory = directory.ok_or("no directory given")?;
    Ok(Some(Arguments { listen, hosts, https, web, edit, symbols, share_files, directory }))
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

async fn run(arguments: Arguments) -> Result<(), String> {
    let Arguments { listen, hosts, https, web, edit, symbols, share_files, directory } = arguments;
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
    println!("Serving the projects in {root} on http://{address}");
    serve(listener, Arc::new(storage), options).await;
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
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }
}
