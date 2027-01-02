//! The command of whoever runs a shared server, for its catalog: the folders, the projects, and
//! who was granted what on them. `docs/permissions.md` has the plan that this is a part of.
//!
//! It talks to the catalog itself, and not to the server. So it works without anybody who can sign
//! in, and whoever can run it can change everything. What it does to grants goes to the record of
//! changes, as done by [the command](Actor::Command).
//!
//! So far, it makes the tables, shows what there is, creates folders, adds projects from
//! directories, makes grants, shows who has signed in, and blocks users. The server does not look
//! at grants yet, and does not ask who somebody is.
//!
//! [`run`] does all but the tables, for any [`Catalog`]. The program is for the one in PostgreSQL.

mod arguments;
mod import;

use {
    cva_access::{Action, Bundle, Grant, GrantError, Principal, UserId},
    cva_catalog::{
        Actor, Catalog, CatalogError, Change, Item, ItemId, ItemKind, MAX_DEPTH, NewItem, User,
        name_key,
    },
    std::time::SystemTime,
    time::OffsetDateTime,
    uuid::{Builder, Uuid},
};

pub use {
    arguments::{Arguments, Command, GrantArguments, USAGE, arguments},
    import::import,
};

/// Says that grants do nothing yet, so that nobody takes a server for protected.
pub const NOT_CHECKED: &str =
    "The server does not look at grants yet: whoever can reach it sees every project.";

/// Says that nobody is kept out yet, so that nobody takes a user for blocked.
pub const NOT_ASKED: &str =
    "The server does not ask who somebody is yet: nobody is kept out by this.";

fn failed(error: CatalogError) -> String {
    error.to_string()
}

/// A UUID that nobody can guess.
fn random_id() -> Result<Uuid, String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|error| format!("no random numbers: {error}"))?;
    Ok(Builder::from_random_bytes(bytes).into_uuid())
}

/// Carries out a command on a catalog, and gives what to tell whoever asked for it.
///
/// [`Command::Tables`] is not for this, as only a database has tables.
pub async fn run(catalog: &dyn Catalog, command: &Command) -> Result<String, String> {
    match command {
        Command::Tables => Err("only a catalog in a database has tables".to_owned()),
        Command::List => list(catalog).await,
        Command::Folder { name, parent } => {
            let parent = find(catalog, parent).await?;
            let new = NewItem {
                id: ItemId(random_id()?),
                kind: ItemKind::Folder,
                parent: parent.id,
                name: name.clone(),
            };
            catalog.create(&new).await.map_err(failed)?;
            Ok(format!("Created the folder {} as {}.", path_of(catalog, new.id).await, new.id))
        }
        Command::Import { source, storage, name, parent } => {
            let parent = find(catalog, parent).await?;
            let id = ItemId(random_id()?);
            let imported = import(catalog, storage, source, name.as_deref(), parent.id, id).await?;
            let path = path_of(catalog, id).await;
            Ok(format!("Added the project {path} as {id}, with {imported}."))
        }
        Command::Grant(arguments) => {
            let item = find(catalog, &arguments.item).await?;
            let grant = checked_grant(&item, arguments)?;
            let change = Change {
                id: random_id()?,
                at: SystemTime::now(),
                by: Actor::Command,
                reason: arguments.reason.clone(),
            };
            catalog.grant(item.id, &grant, &change).await.map_err(failed)?;
            let path = path_of(catalog, item.id).await;
            Ok(format!("Granted on {path}: {}\n{NOT_CHECKED}", described(&grant)))
        }
        Command::Users => {
            let users = catalog.users().await.map_err(failed)?;
            if users.is_empty() {
                return Ok("Nobody has signed in yet.".to_owned());
            }
            Ok(users.iter().map(shown).collect::<Vec<_>>().join("\n"))
        }
        Command::Block { user, blocked } => {
            let not_an_id = || format!("{user:?} is not the ID of a user: `users` shows them");
            let id = UserId(Uuid::try_parse(user).map_err(|_| not_an_id())?);
            let since = blocked.then(SystemTime::now);
            catalog.set_blocked(id, since).await.map_err(failed)?;
            let done = if *blocked { "Blocked" } else { "No longer blocked" };
            Ok(format!("{done}: the user {id}.\n{NOT_ASKED}"))
        }
    }
}

/// A time, for people: to the minute, and in UTC, as a server and whoever reads this can be in
/// different places.
fn time(time: SystemTime) -> String {
    let time = OffsetDateTime::from(time);
    let (date, month) = (time.date(), u8::from(time.month()));
    let (year, day, hour, minute) = (date.year(), date.day(), time.hour(), time.minute());
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02} UTC")
}

/// A user, for people: the ID and the name on a line, and the rest below.
///
/// What a login server said is in quotes, with what is not a letter written out. Otherwise, a
/// name with a line break in it could look like another user, or like somebody who is blocked.
fn shown(user: &User) -> String {
    let name = user.name.as_ref().map_or("(no name)".to_owned(), |name| format!("{name:?}"));
    let address = user.address.as_ref().map(|address| format!("  <{address:?}>"));
    let mut lines = vec![format!("{}  {name}{}", user.id, address.unwrap_or_default())];
    let identities = user.identities.iter();
    lines.extend(
        identities.map(|identity| format!("    - {:?} at {:?}", identity.subject, identity.issuer)),
    );
    let groups = match &user.groups {
        None => "the login server did not say".to_owned(),
        Some(groups) if groups.is_empty() => "none".to_owned(),
        Some(groups) => {
            groups.iter().map(|name| format!("{name:?}")).collect::<Vec<_>>().join(", ")
        }
    };
    lines.push(format!(
        "    latest session: {} at {:?}; groups then: {groups}",
        time(user.signed_in),
        user.signed_in_with
    ));
    lines.extend(user.blocked_since.map(|since| format!("    blocked since {}", time(since))));
    lines.join("\n")
}

/// The folder or project that the command line names: by its ID, or by names from the top with a
/// `/` before each. Those in the trash are only found by their IDs.
async fn find(catalog: &dyn Catalog, reference: &str) -> Result<Item, String> {
    let Some(names) = reference.strip_prefix('/') else {
        let not_an_item =
            || format!("{reference:?} is neither an ID nor names with a / before each");
        let id = ItemId(Uuid::try_parse(reference).map_err(|_| not_an_item())?);
        let found = catalog.item(id).await.map_err(failed)?;
        return found.ok_or(format!("there is no folder or project {id}"));
    };
    let root = catalog.item(ItemId::ROOT).await.map_err(failed)?;
    let mut item = root.ok_or("the catalog has no folder at the top")?;
    for name in names.split('/').filter(|_| !names.is_empty()) {
        let key = name_key(name).map_err(failed)?;
        let children = catalog.children(item.id).await.map_err(failed)?;
        let is_it = |child: &Item| name_key(&child.name).is_ok_and(|other| other == key);
        let missing = || format!("there is no {name:?} in {reference:?}");
        item = children.into_iter().find(is_it).ok_or_else(missing)?;
    }
    Ok(item)
}

/// The names from the top to an item, with a `/` before each, as [`find`] takes them.
///
/// This is to say what was done to the item. So if the catalog fails now, it is the ID of the
/// item, and not an error, which would say that nothing was done.
async fn path_of(catalog: &dyn Catalog, id: ItemId) -> String {
    let Ok(nodes) = catalog.path(id).await else { return id.to_string() };
    let mut path = String::new();
    for node in nodes.iter().rev().skip(1) {
        path.push('/');
        path.push_str(&node.item.name);
    }
    if path.is_empty() { "/".to_owned() } else { path }
}

/// The grant that the command line asks for, if it is one that can be on `item`.
fn checked_grant(item: &Item, arguments: &GrantArguments) -> Result<Grant, String> {
    let GrantArguments { principal, bundle, actions, this_folder_only, .. } = arguments;
    let grant = Grant {
        principal: principal.clone(),
        below: !this_folder_only,
        bundle: *bundle,
        actions: *actions,
    };
    // The rules say why not. This says it with the words of the command line.
    let refused = |error: GrantError| match (error, principal) {
        (GrantError::Nothing, _) => "a grant has to allow something: use --allow".to_owned(),
        (GrantError::NotAFolder, _) => {
            format!(
                "{:?} is a project: actions for folders and --this-folder-only are for folders",
                item.name
            )
        }
        (GrantError::NotForThisFolderOnly, _) => {
            "with --this-folder-only, --allow can only have single actions for folders: a bundle, \
             and what is for projects, is for what is in the folder and below"
                .to_owned()
        }
        (GrantError::TooMuch, Principal::Everyone) => {
            "everyone can list folders and view projects at most".to_owned()
        }
        (GrantError::TooMuch, Principal::AuthenticatedUsers) => {
            "whoever has signed in can list and create in folders, delete empty ones, and view, \
             comment on, and edit projects at most"
                .to_owned()
        }
        (error, _) => error.to_string(),
    };
    grant.check(item.kind).map_err(refused)?;
    Ok(grant)
}

/// A grant, for people.
fn described(grant: &Grant) -> String {
    let who = match &grant.principal {
        Principal::User(id) => format!("the user {id}"),
        Principal::Group { issuer, id } => format!("the group {id:?} of {issuer}"),
        Principal::AuthenticatedUsers => "whoever has signed in".to_owned(),
        Principal::Everyone => "everyone".to_owned(),
    };
    let mut what: Vec<&str> = grant.bundle.map(Bundle::name).into_iter().collect();
    what.extend(grant.actions.iter().map(Action::name));
    let reach = if grant.below { "" } else { "; this folder only" };
    format!("{who}: {}{reach}", what.join(", "))
}

/// Everything in the catalog that is not in the trash, with the grants on it: each item on a line
/// of its own, under the folder that it is in.
async fn list(catalog: &dyn Catalog) -> Result<String, String> {
    let root = catalog.item(ItemId::ROOT).await.map_err(failed)?;
    let root = root.ok_or("the catalog has no folder at the top")?;
    let mut lines = Vec::new();
    // What is still to be shown of each folder on the way down.
    let mut open = vec![vec![root].into_iter()];
    while let Some(items) = open.last_mut() {
        let Some(item) = items.next() else {
            open.pop();
            continue;
        };
        let indent = "  ".repeat(open.len() - 1);
        let name = match item.kind {
            ItemKind::Folder => format!("{}/", item.name),
            ItemKind::Project => item.name.clone(),
        };
        let alone = if item.inherits { "" } else { "  (does not inherit)" };
        lines.push(format!("{indent}{name}  {}{alone}", item.id));
        let path = catalog.path(item.id).await.map_err(failed)?;
        let mut grants = path.into_iter().next().map(|node| node.grants).unwrap_or_default();
        grants.sort_by_key(|grant| (grant.principal.clone(), grant.below));
        lines.extend(grants.iter().map(|grant| format!("{indent}    - {}", described(grant))));
        // A catalog has no folders that are deeper: twice as deep as they should be is the most
        // that a move can leave, when something is created in the folder meanwhile. If it does
        // after all, this still ends.
        if item.kind == ItemKind::Folder && open.len() <= 2 * MAX_DEPTH + 1 {
            open.push(catalog.children(item.id).await.map_err(failed)?.into_iter());
        }
    }
    Ok(lines.join("\n"))
}
