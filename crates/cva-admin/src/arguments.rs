//! The command line.

use {
    cva_access::{Action, Actions, Bundle, Principal},
    cva_catalog_postgres::DEFAULT_SCHEMA,
    std::{collections::BTreeMap, path::PathBuf},
};

/// How to use the command.
pub const USAGE: &str = "\
Usage: cva-admin [--catalog URL] [--schema NAME] [--dsql] COMMAND

Looks after the catalog of a shared server: its folders, its projects, and who was granted what.
It talks to the database and not to the server, so whoever can run it can change everything there.

  --catalog URL  The PostgreSQL database with the catalog, such as postgres://user@host/database.
                 Without this, it is taken from the environment variable CVA_CATALOG. Leave the
                 password out of it: PGPASSWORD or ~/.pgpass can have it.
  --schema NAME  The schema with the tables (default: cirtoverria).
  --dsql         The database is an Amazon Aurora DSQL cluster, which signs in with AWS credentials
                 and no password.

Commands:

  tables
      Makes the tables, or brings those of an older version up to date.

  list
      Shows the folders and projects, each with its ID and the grants on it.

  folder NAME [--in FOLDER]
      Creates a folder, at the top or in FOLDER.

  import DIRECTORY --storage DIRECTORY [--name NAME] [--in FOLDER]
      Adds the KiCad project in DIRECTORY as a new project, at the top or in FOLDER. Its files are
      copied to the directory that the server is started with (--storage). It is called NAME, or
      what its project file is called.

  grant ITEM (--everyone | --signed-in | --group ID --issuer URL) --allow NAME,...
        [--this-folder-only] [--reason TEXT]
      Makes a grant on a folder or project, in place of the one that the same people may have
      there, and adds it to the record of changes.
        --everyone          For everybody, signed in or not. They can list folders and view
                            projects at most.
        --signed-in         For everybody who has signed in. They can list and create in
                            folders, delete empty ones, and view, comment on, and edit projects
                            at most.
        --group ID          For those who the login server says are in this group, and
        --issuer URL        the login server, as its tokens name it (iss).
        --allow NAME,...    What they can do: a bundle, single actions, or both, with commas
                            between them. On a folder, what is for projects is for those in it
                            and below.
        --this-folder-only  The grant is not for what is below the folder. It can only have
                            single actions for folders, and no bundle.
        --reason TEXT       Why, for the record.

  users
      Shows who has signed in: each with their ID, who the login server says they are, when
      their latest session began, and the groups that they were in then.

  block USER
  unblock USER
      Blocks the user with this ID, or no longer. Whoever is blocked is treated like somebody
      who has not signed in, whatever they have grants for.

Bundles: Viewer (project:View), Commenter (also project:Comment), Editor (also project:Edit), and
Admin (every action, for folders and projects).

Actions for folders: folder:List, folder:CreateProject, folder:CreateFolder, folder:Delete,
folder:Rename, folder:Move, and folder:ChangeGrants.

Actions for projects: project:View, project:Comment, project:Edit, project:DeleteComments,
project:DiscardChanges, project:Move, and project:ChangeGrants.

ITEM and FOLDER are IDs, or names from the top with a / before each, such as /Boards/Amplifier.
A / alone is the folder that all others are in.

The server does not look at grants yet: until it does, whoever can reach it sees every project.
It does not ask who somebody is either, so nobody is a user yet, and nobody is kept out.
";

/// What the command line asks for.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Arguments {
    /// The URL of the database, if the command line has it.
    pub catalog: Option<String>,

    /// The schema with the tables.
    pub schema: String,

    /// Whether the database is an Aurora DSQL cluster.
    pub dsql: bool,

    /// What to do.
    pub command: Command,
}

/// Something that the command can do.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Command {
    /// Make the tables, or bring them up to date.
    Tables,

    /// Show what the catalog has.
    List,

    /// Create a folder.
    Folder {
        /// What it is called.
        name: String,

        /// The folder to create it in.
        parent: String,
    },

    /// Add a project.
    Import {
        /// The directory with the KiCad project.
        source: PathBuf,

        /// The directory that the server is started with.
        storage: PathBuf,

        /// What it is called, if not what its project file is.
        name: Option<String>,

        /// The folder to add it to.
        parent: String,
    },

    /// Make a grant.
    Grant(GrantArguments),

    /// Show who has signed in.
    Users,

    /// Block a user, or no longer.
    Block {
        /// Their ID.
        user: String,

        /// Whether they are blocked from now on.
        blocked: bool,
    },
}

/// A grant to make, as the command line has it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GrantArguments {
    /// The folder or project.
    pub item: String,

    /// Who it is for.
    pub principal: Principal,

    /// The bundle of actions that it allows, if any.
    pub bundle: Option<Bundle>,

    /// The actions that it allows one by one.
    pub actions: Actions,

    /// Whether it is not for what is below the folder.
    pub this_folder_only: bool,

    /// Why.
    pub reason: Option<String>,
}

/// The options that take a value.
const WITH_VALUE: [&str; 9] = [
    "--catalog",
    "--schema",
    "--in",
    "--storage",
    "--name",
    "--group",
    "--issuer",
    "--allow",
    "--reason",
];

/// Those that do not.
const SWITCHES: [&str; 4] = ["--dsql", "--everyone", "--signed-in", "--this-folder-only"];

/// The options and the other words of a command line.
struct Words {
    options: BTreeMap<&'static str, String>,
    others: Vec<String>,
}

impl Words {
    fn read(mut words: impl Iterator<Item = String>) -> Result<Option<Self>, String> {
        let (mut options, mut others) = (BTreeMap::new(), Vec::new());
        while let Some(word) = words.next() {
            let option = if let Some(option) = WITH_VALUE.iter().find(|option| **option == word) {
                (*option, words.next().ok_or(format!("{word} needs a value"))?)
            } else if let Some(option) = SWITCHES.iter().find(|option| **option == word) {
                (*option, String::new())
            } else if matches!(word.as_str(), "-h" | "--help") {
                return Ok(None);
            } else if word.len() > 1 && word.starts_with('-') {
                return Err(format!("unknown option: {word}"));
            } else {
                others.push(word);
                continue;
            };
            if options.insert(option.0, option.1).is_some() {
                return Err(format!("{word} is there twice"));
            }
        }
        others.reverse();
        Ok(Some(Self { options, others }))
    }

    fn take(&mut self, option: &str) -> Option<String> {
        self.options.remove(option)
    }

    fn has(&mut self, option: &str) -> bool {
        self.take(option).is_some()
    }

    /// The next word that is not an option, which is `what`.
    fn next(&mut self, what: &str) -> Result<String, String> {
        self.others.pop().ok_or(format!("{what} is missing"))
    }

    /// Fails if anything was not asked for.
    fn end(self, command: &str) -> Result<(), String> {
        if let Some(option) = self.options.keys().next() {
            return Err(format!("{option} is not an option of {command}"));
        }
        match self.others.last() {
            Some(word) => Err(format!("{word:?} is one word too many for {command}")),
            None => Ok(()),
        }
    }
}

/// The bundle and the actions that `--allow` names.
fn allowed(names: &str) -> Result<(Option<Bundle>, Actions), String> {
    let (mut bundle, mut actions) = (None, Actions::NONE);
    for name in names.split(',') {
        if let Ok(action) = name.parse::<Action>() {
            actions = actions.with(action);
        } else if let Ok(named) = name.parse::<Bundle>() {
            if bundle.replace(named).is_some() {
                return Err("one bundle is enough: each has all that those before it have".into());
            }
        } else {
            return Err(format!("{name:?} is neither a bundle nor an action: --help lists them"));
        }
    }
    Ok((bundle, actions))
}

fn principal(words: &mut Words) -> Result<Principal, String> {
    let (everyone, signed_in) = (words.has("--everyone"), words.has("--signed-in"));
    let (group, issuer) = (words.take("--group"), words.take("--issuer"));
    let one_of = "use one of --everyone, --signed-in, and --group with --issuer";
    match (everyone, signed_in, group, issuer) {
        (true, false, None, None) => Ok(Principal::Everyone),
        (false, true, None, None) => Ok(Principal::AuthenticatedUsers),
        (false, false, Some(id), Some(issuer)) => Ok(Principal::Group { issuer, id }),
        (false, false, Some(_), None) => {
            Err("--group needs --issuer: the same ID is another group elsewhere".to_owned())
        }
        (false, false, None, None) => Err(format!("who the grant is for is missing: {one_of}")),
        _ => Err(format!("a grant is for one of them: {one_of}")),
    }
}

/// Reads the arguments, or gives `None` if they ask for help.
pub fn arguments(words: impl Iterator<Item = String>) -> Result<Option<Arguments>, String> {
    let Some(mut words) = Words::read(words)? else { return Ok(None) };
    let catalog = words.take("--catalog");
    let schema = words.take("--schema").unwrap_or_else(|| DEFAULT_SCHEMA.to_owned());
    let dsql = words.has("--dsql");
    let name = words.next("the command")?;
    let top = || "/".to_owned();
    let command = match name.as_str() {
        "tables" => Command::Tables,
        "list" => Command::List,
        "folder" => Command::Folder {
            name: words.next("the name of the folder")?,
            parent: words.take("--in").unwrap_or_else(top),
        },
        "import" => Command::Import {
            source: words.next("the directory of the project")?.into(),
            storage: words.take("--storage").ok_or("--storage is missing")?.into(),
            name: words.take("--name"),
            parent: words.take("--in").unwrap_or_else(top),
        },
        "grant" => {
            let (item, principal) = (words.next("the folder or project")?, principal(&mut words)?);
            let allow = words.take("--allow");
            let (bundle, actions) = allow.as_deref().map(allowed).transpose()?.unwrap_or_default();
            Command::Grant(GrantArguments {
                item,
                principal,
                bundle,
                actions,
                this_folder_only: words.has("--this-folder-only"),
                reason: words.take("--reason"),
            })
        }
        "users" => Command::Users,
        "block" | "unblock" => {
            Command::Block { user: words.next("the ID of the user")?, blocked: name == "block" }
        }
        other => return Err(format!("unknown command: {other}")),
    };
    words.end(&name)?;
    Ok(Some(Arguments { catalog, schema, dsql, command }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &[&str]) -> Result<Option<Arguments>, String> {
        arguments(line.iter().map(|word| (*word).to_owned()))
    }

    #[test]
    fn command_line() {
        let command = |line: &[&str]| read(line).unwrap().unwrap().command;
        let plain = read(&["list"]).unwrap().unwrap();
        assert_eq!(
            (plain.catalog, plain.schema.as_str(), plain.dsql),
            (None, DEFAULT_SCHEMA, false)
        );
        let all = read(&["--dsql", "tables", "--schema", "s", "--catalog", "c"]).unwrap().unwrap();
        assert_eq!((all.catalog.as_deref(), all.schema.as_str(), all.dsql), (Some("c"), "s", true));
        assert_eq!(all.command, Command::Tables);

        let folder = Command::Folder { name: "a b".into(), parent: "/".into() };
        assert_eq!(command(&["folder", "a b"]), folder);
        let import = Command::Import {
            source: "d".into(),
            storage: "s".into(),
            name: Some("n".into()),
            parent: "/f".into(),
        };
        assert_eq!(
            command(&["import", "--in", "/f", "d", "--storage", "s", "--name", "n"]),
            import
        );

        let granted = command(&[
            "grant",
            "/",
            "--group",
            "g",
            "--issuer",
            "https://i",
            "--allow",
            "folder:List,editor,PROJECT:MOVE",
            "--this-folder-only",
            "--reason",
            "r",
        ]);
        let expected = GrantArguments {
            item: "/".into(),
            principal: Principal::Group { issuer: "https://i".into(), id: "g".into() },
            bundle: Some(Bundle::Editor),
            actions: [Action::FolderList, Action::ProjectMove].into_iter().collect(),
            this_folder_only: true,
            reason: Some("r".into()),
        };
        assert_eq!(granted, Command::Grant(expected));
        let Command::Grant(everyone) = command(&["grant", "/a", "--everyone"]) else { panic!() };
        assert_eq!((everyone.principal, everyone.bundle), (Principal::Everyone, None));
        assert!(everyone.actions.is_empty() && !everyone.this_folder_only);

        assert_eq!(command(&["users"]), Command::Users);
        for (word, blocked) in [("block", true), ("unblock", false)] {
            assert_eq!(command(&[word, "id"]), Command::Block { user: "id".into(), blocked });
        }

        assert!(read(&["grant", "--help"]).unwrap().is_none());
        for bad in [
            &[][..],
            &["--catalog"],
            &["remove"],
            &["list", "more"],
            &["list", "--in", "/"],
            &["tables", "--unknown"],
            &["--dsql", "--dsql", "list"],
            &["folder"],
            &["import", "d"],
            &["grant", "/"],
            &["grant", "--everyone"],
            &["grant", "/", "--everyone", "--signed-in"],
            &["grant", "/", "--group", "g"],
            &["grant", "/", "--issuer", "i"],
            &["grant", "/", "--everyone", "--allow", "owner"],
            &["grant", "/", "--everyone", "--allow", "folder:List,"],
            &["grant", "/", "--everyone", "--allow", "list"],
            &["grant", "/", "--everyone", "--allow", "viewer,editor"],
            &["grant", "/", "--everyone", "--role", "viewer"],
            &["users", "more"],
            &["block"],
            &["unblock", "one", "two"],
        ] {
            assert!(read(bad).is_err(), "{bad:?}");
        }
    }
}
