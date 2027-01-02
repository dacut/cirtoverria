//! Tries the catalog on real databases, which these tests do not start themselves:
//!
//! - `CVA_TEST_POSTGRES` is the URL of a PostgreSQL database, such as
//!   `postgres://localhost/postgres`.
//! - `CVA_TEST_DSQL` is the URL of an Aurora DSQL cluster, such as
//!   `postgres://admin@id.dsql.us-east-1.on.aws/postgres`. These need the feature `dsql`, and AWS
//!   credentials where the AWS SDK looks for them.
//!
//! Each test makes a schema of its own there, and removes it at the end if it passes. The tests
//! are the same for both, and are left out unless they are asked for. Those that do not depend on
//! the database are always run for the catalog in memory of `cva-catalog`, which has to do the
//! same:
//!
//! ```text
//! CVA_TEST_POSTGRES=... cargo test -p cva-catalog-postgres -- --include-ignored postgres
//! CVA_TEST_DSQL=... cargo test -p cva-catalog-postgres --features dsql -- \
//!     --include-ignored dsql --test-threads 1
//! ```
//!
//! Those for Aurora DSQL are run one at a time. It refuses whatever runs while somebody changes a
//! table of the cluster, and each test makes and removes its own. The catalog tries again, so
//! they mostly pass together as well. But the tests for two changes at the same time hold their
//! transactions open themselves, and expect that exactly one of the two is refused.
//!
//! They are here and not in `tests`, as those for changes at the same time have to hold two
//! transactions open, which the catalog itself never does.

use {
    crate::{
        BEGIN, Failure, PostgresCatalog,
        ops::{self, Op},
    },
    cva_access::{Action, Actions, Bundle, Grant, Principal, UserId},
    cva_catalog::{
        Actor, Catalog, CatalogError, CatalogErrorKind, Change, Changed, Identity, Item, ItemId,
        ItemKind, MAX_DEPTH, MAX_PRINCIPAL_BYTES, MAX_USER_GROUPS, MemoryCatalog, NewItem, Result,
        SignIn, User,
    },
    std::{
        cell::Cell,
        env, process,
        time::{Duration, SystemTime},
    },
    tokio::sync::oneshot,
    uuid::Uuid,
};

/// A catalog in a schema of its own.
struct Database(PostgresCatalog);

impl Database {
    /// A name for a schema that no other test and no other run has. It starts like the test, as
    /// names of schemas are short.
    fn schema(test: &str) -> String {
        let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
        let test: String = test.chars().take(24).collect();
        format!("t_{test}_{}_{}", process::id(), since.as_nanos())
    }

    fn url(variable: &str) -> String {
        env::var(variable).unwrap_or_else(|_| panic!("set {variable} to the URL of the database"))
    }

    async fn postgres(test: &str) -> Self {
        let url = Self::url("CVA_TEST_POSTGRES");
        Self::prepared(PostgresCatalog::connect(&url, &Self::schema(test)).unwrap()).await
    }

    #[cfg(feature = "dsql")]
    async fn dsql(test: &str) -> Self {
        let url = Self::url("CVA_TEST_DSQL");
        let catalog = PostgresCatalog::connect_dsql(&url, &Self::schema(test)).await.unwrap();
        Self::prepared(catalog).await
    }

    async fn prepared(catalog: PostgresCatalog) -> Self {
        let before = catalog.check().await.unwrap_err();
        // It says what to do, which is not so for tables that are newer than this.
        assert!(before.message.contains("cva-admin tables"), "{before}");
        catalog.update_tables().await.unwrap();
        catalog.check().await.unwrap();
        Self(catalog)
    }

    async fn remove(self) {
        drop_tables(&self.0).await;
        self.0.alone("DROP SCHEMA @").await.unwrap();
    }
}

/// Removes the tables, those that refer to others first.
async fn drop_tables(catalog: &PostgresCatalog) {
    for table in ["user_groups", "identities", "users", "grants", "changes", "items", "versions"] {
        catalog.alone(&format!("DROP TABLE @.{table}")).await.unwrap();
    }
}

macro_rules! on_each_database {
    ($($test:ident),* $(,)?) => {
        mod postgres {
            $(
                #[tokio::test(flavor = "multi_thread")]
                #[ignore = "needs a PostgreSQL database: set CVA_TEST_POSTGRES to its URL"]
                async fn $test() {
                    let database = super::Database::postgres(stringify!($test)).await;
                    super::$test(&database.0).await;
                    database.remove().await;
                }
            )*
        }

        #[cfg(feature = "dsql")]
        mod dsql {
            $(
                #[tokio::test(flavor = "multi_thread")]
                #[ignore = "needs an Aurora DSQL cluster: set CVA_TEST_DSQL to its URL"]
                async fn $test() {
                    let database = super::Database::dsql(stringify!($test)).await;
                    super::$test(&database.0).await;
                    database.remove().await;
                }
            )*
        }
    };
}

on_each_database!(
    tables_are_made_once,
    tables_of_version_1_are_brought_up_to_date,
    items_have_names_and_places,
    the_trash_gives_up_names,
    moves_keep_the_folders_a_tree,
    grants_are_kept_and_recorded,
    moves_into_each_other_are_not_both_made,
    nothing_is_created_in_a_folder_that_goes_to_the_trash,
    two_grants_are_not_taken_away_at_the_same_time,
    two_items_do_not_get_the_same_name,
    users_are_who_signed_in,
    users_can_be_blocked,
    two_who_sign_in_first_at_the_same_time_are_one_user,
    changes_that_are_refused_for_others_are_made_again,
    tables_of_others_can_change_meanwhile,
);

/// What does not depend on the database is also so for the catalog in memory, which tests of
/// other crates use in its place.
macro_rules! in_memory {
    ($($test:ident),* $(,)?) => {
        mod memory {
            $(
                #[tokio::test]
                async fn $test() {
                    super::$test(&super::MemoryCatalog::new()).await;
                }
            )*
        }
    };
}

in_memory!(
    items_have_names_and_places,
    the_trash_gives_up_names,
    moves_keep_the_folders_a_tree,
    grants_are_kept_and_recorded,
    users_are_who_signed_in,
    users_can_be_blocked,
);

const ROOT: ItemId = ItemId::ROOT;

fn id(number: u128) -> ItemId {
    ItemId(Uuid::from_u128(number))
}

fn new(number: u128, kind: ItemKind, parent: ItemId, name: &str) -> NewItem {
    NewItem { id: id(number), kind, parent, name: name.to_owned() }
}

async fn folder(catalog: &dyn Catalog, number: u128, parent: ItemId, name: &str) -> Result<()> {
    catalog.create(&new(number, ItemKind::Folder, parent, name)).await
}

async fn project(catalog: &dyn Catalog, number: u128, parent: ItemId, name: &str) -> Result<()> {
    catalog.create(&new(number, ItemKind::Project, parent, name)).await
}

/// The kind of the error, or `None` if there is none.
fn kind<T>(result: Result<T>) -> Option<CatalogErrorKind> {
    result.err().map(|error| error.kind)
}

async fn names(catalog: &dyn Catalog, folder: ItemId) -> Vec<String> {
    catalog.children(folder).await.unwrap().into_iter().map(|item| item.name).collect()
}

fn change(number: u64) -> Change {
    Change {
        id: Uuid::from_u128(u128::from(number)),
        at: SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + number),
        by: Actor::Command,
        reason: None,
    }
}

fn user(number: u128) -> Principal {
    Principal::User(UserId(Uuid::from_u128(number)))
}

fn group(issuer: &str, id: &str) -> Principal {
    Principal::Group { issuer: issuer.to_owned(), id: id.to_owned() }
}

fn admin(principal: Principal) -> Grant {
    Grant::admin(principal)
}

async fn tables_are_made_once(catalog: &PostgresCatalog) {
    folder(catalog, 1, ROOT, "kept").await.unwrap();
    // To update them again changes nothing, and another server can do so at the same time.
    let (one, other) = tokio::join!(catalog.update_tables(), catalog.update_tables());
    one.unwrap();
    other.unwrap();
    catalog.check().await.unwrap();
    assert_eq!(names(catalog, ROOT).await, ["kept"]);

    // Tables that a later version made are not used.
    let later = "INSERT INTO @.versions (version) VALUES (1000000)";
    sqlx::query(catalog.sql.text(later)).execute(&catalog.pool).await.unwrap();
    for refused in [catalog.check().await, catalog.update_tables().await] {
        assert!(refused.unwrap_err().message.contains("only knows"));
    }
    sqlx::query(catalog.sql.text("DELETE FROM @.versions WHERE version = 1000000"))
        .execute(&catalog.pool)
        .await
        .unwrap();

    assert!(PostgresCatalog::connect("postgres://localhost/none", "Not A Schema").is_err());
}

/// Version 1 had permissions for folders and a role for projects, each with one called admin. What
/// it wrote still means the same after the tables are brought up to date, and new grants can be
/// made next to it.
async fn tables_of_version_1_are_brought_up_to_date(catalog: &PostgresCatalog) {
    drop_tables(catalog).await;
    catalog.update_tables_to(1).await.unwrap();
    assert!(catalog.check().await.unwrap_err().message.contains("cva-admin tables"));
    // A grant as its creator got it, and one for a group: the permissions `list` and
    // `createProject`, and the role Editor.
    let grants = "INSERT INTO @.grants
            (item, principal_kind, issuer, principal, below, folder, role)
        VALUES ($1, 0, '', $2, true, 16, 4),
            ($1, 1, 'https://login.example', 'hardware', false, 3, 3)";
    let creator = Uuid::from_u128(7);
    let grants = sqlx::query(catalog.sql.text(grants)).bind(ROOT.0).bind(creator.to_string());
    grants.execute(&catalog.pool).await.unwrap();
    let changes = "INSERT INTO @.changes (id, item, at, actor_kind, what, principal_kind, issuer,
            principal, below, folder, role)
        VALUES ($1, $2, now(), 1, 0, 0, '', $3, true, 16, 4)";
    let changes = sqlx::query(catalog.sql.text(changes)).bind(Uuid::from_u128(1)).bind(ROOT.0);
    changes.bind(creator.to_string()).execute(&catalog.pool).await.unwrap();

    // The server may have stopped halfway the last time. What it did then is not in the way.
    catalog.alone("ALTER TABLE @.grants ADD COLUMN project smallint").await.unwrap();
    catalog.update_tables().await.unwrap();
    catalog.check().await.unwrap();
    let everything = Grant { bundle: None, actions: Actions::ALL, ..admin(user(7)) };
    let hardware = Grant {
        principal: group("https://login.example", "hardware"),
        below: false,
        bundle: Some(Bundle::Editor),
        actions: [Action::FolderList, Action::FolderCreateProject].into_iter().collect(),
    };
    let mut on_root = catalog.path(ROOT).await.unwrap().remove(0).grants;
    on_root.sort_by_key(|grant| grant.principal.clone());
    assert_eq!(on_root, [everything.clone(), hardware]);
    let record = catalog.changes(ROOT).await.unwrap();
    assert_eq!(record.len(), 1);
    assert_eq!(record[0].what, Changed::Granted(everything));

    let new = Grant { actions: Actions::NONE.with(Action::ProjectMove), ..admin(user(8)) };
    catalog.grant(ROOT, &new, &change(2)).await.unwrap();
    assert!(catalog.path(ROOT).await.unwrap()[0].grants.contains(&new));
    // Version 1 had no users.
    let user = catalog.sign_in(&session(1, "ada", 0)).await.unwrap();
    assert_eq!(catalog.users().await.unwrap(), [user]);
}

async fn items_have_names_and_places(catalog: &dyn Catalog) {
    let root = catalog.item(ROOT).await.unwrap().unwrap();
    assert_eq!((root.kind, root.parent, root.in_trash), (ItemKind::Folder, None, false));
    assert_eq!(names(catalog, ROOT).await, [""; 0]);

    folder(catalog, 1, ROOT, "Boards").await.unwrap();
    project(catalog, 2, id(1), "caf\u{e9}").await.unwrap();
    project(catalog, 3, id(1), "Amplifier").await.unwrap();
    folder(catalog, 4, id(1), "b").await.unwrap();
    assert_eq!(names(catalog, id(1)).await, ["Amplifier", "b", "caf\u{e9}"]);
    let expected = Item {
        id: id(2),
        kind: ItemKind::Project,
        parent: Some(id(1)),
        name: "caf\u{e9}".into(),
        inherits: true,
        in_trash: false,
    };
    assert_eq!(catalog.item(id(2)).await.unwrap(), Some(expected));
    assert_eq!(catalog.item(id(99)).await.unwrap(), None);

    // Names that look the same are the same, whatever the items are.
    for (kind_of_item, name) in [
        (ItemKind::Folder, "AMPLIFIER"),
        (ItemKind::Project, "CAFE\u{301}"),
        (ItemKind::Project, "B"),
    ] {
        let taken = catalog.create(&new(5, kind_of_item, id(1), name)).await;
        assert_eq!(kind(taken), Some(CatalogErrorKind::NameTaken), "{name}");
    }
    // In another folder, they are free.
    project(catalog, 5, ROOT, "amplifier").await.unwrap();

    use CatalogErrorKind::*;
    assert_eq!(kind(project(catalog, 5, id(1), "other").await), Some(IdTaken));
    assert_eq!(kind(project(catalog, 6, id(2), "inside").await), Some(NotAFolder));
    assert_eq!(kind(project(catalog, 6, id(99), "nowhere").await), Some(NotFound));
    assert_eq!(kind(project(catalog, 6, id(1), "a/b").await), Some(InvalidName));
    assert_eq!(kind(catalog.children(id(2)).await), Some(NotAFolder));
    assert_eq!(kind(catalog.children(id(99)).await), Some(NotFound));

    catalog.rename(id(3), "Preamplifier").await.unwrap();
    // Only the case differs from what it is called now.
    catalog.rename(id(3), "PREAMPLIFIER").await.unwrap();
    assert_eq!(names(catalog, id(1)).await, ["b", "caf\u{e9}", "PREAMPLIFIER"]);
    assert_eq!(kind(catalog.rename(id(3), "B").await), Some(NameTaken));
    assert_eq!(kind(catalog.rename(id(3), "").await), Some(InvalidName));
    assert_eq!(kind(catalog.rename(ROOT, "top").await), Some(Root));
    assert_eq!(kind(catalog.rename(id(99), "none").await), Some(NotFound));
}

async fn the_trash_gives_up_names(catalog: &dyn Catalog) {
    use CatalogErrorKind::*;
    folder(catalog, 1, ROOT, "old").await.unwrap();
    project(catalog, 2, id(1), "design").await.unwrap();
    assert_eq!(kind(catalog.trash(id(1)).await), Some(NotEmpty));
    assert_eq!(kind(catalog.trash(ROOT).await), Some(Root));
    assert_eq!(kind(catalog.trash(id(99)).await), Some(NotFound));

    catalog.trash(id(2)).await.unwrap();
    assert_eq!(kind(catalog.trash(id(2)).await), Some(InTrash));
    let trashed = catalog.item(id(2)).await.unwrap().unwrap();
    assert_eq!(
        (trashed.in_trash, trashed.parent, trashed.name.as_str()),
        (true, Some(id(1)), "design")
    );
    assert_eq!(names(catalog, id(1)).await, [""; 0]);
    assert_eq!(kind(catalog.rename(id(2), "other").await), Some(InTrash));
    assert_eq!(kind(catalog.move_to(id(2), ROOT).await), Some(InTrash));

    // Another item can have the name, and then the first cannot come back as it is.
    project(catalog, 3, id(1), "Design").await.unwrap();
    assert_eq!(kind(catalog.restore(id(2)).await), Some(NameTaken));
    assert_eq!(kind(catalog.restore(id(3)).await), Some(NotInTrash));
    assert_eq!(kind(catalog.restore(ROOT).await), Some(NotInTrash));
    assert_eq!(kind(catalog.restore(id(99)).await), Some(NotFound));
    catalog.rename(id(3), "second design").await.unwrap();
    catalog.restore(id(2)).await.unwrap();
    assert_eq!(names(catalog, id(1)).await, ["design", "second design"]);

    // A folder with only the trash in it can go there too, and nothing can come out of it or go
    // into it while it is there.
    catalog.trash(id(2)).await.unwrap();
    catalog.trash(id(3)).await.unwrap();
    catalog.trash(id(1)).await.unwrap();
    assert_eq!(names(catalog, ROOT).await, [""; 0]);
    assert_eq!(kind(catalog.restore(id(2)).await), Some(InTrash));
    assert_eq!(kind(project(catalog, 4, id(1), "new").await), Some(InTrash));
    folder(catalog, 5, ROOT, "elsewhere").await.unwrap();
    assert_eq!(kind(catalog.move_to(id(5), id(1)).await), Some(InTrash));
    catalog.restore(id(1)).await.unwrap();
    catalog.restore(id(2)).await.unwrap();
    assert_eq!(names(catalog, id(1)).await, ["design"]);
}

async fn moves_keep_the_folders_a_tree(catalog: &dyn Catalog) {
    use CatalogErrorKind::*;
    folder(catalog, 1, ROOT, "a").await.unwrap();
    folder(catalog, 2, id(1), "b").await.unwrap();
    folder(catalog, 3, id(2), "c").await.unwrap();
    project(catalog, 4, id(3), "p").await.unwrap();
    project(catalog, 5, ROOT, "p").await.unwrap();

    for (item, into) in [(1, 1), (1, 2), (1, 3)] {
        assert_eq!(kind(catalog.move_to(id(item), id(into)).await), Some(Inside), "{item}");
    }
    assert_eq!(kind(catalog.move_to(ROOT, id(1)).await), Some(Root));
    assert_eq!(kind(catalog.move_to(id(1), id(4)).await), Some(NotAFolder));
    assert_eq!(kind(catalog.move_to(id(1), id(99)).await), Some(NotFound));
    assert_eq!(kind(catalog.move_to(id(99), id(1)).await), Some(NotFound));
    assert_eq!(kind(catalog.move_to(id(4), ROOT).await), Some(NameTaken));

    catalog.move_to(id(3), ROOT).await.unwrap();
    // It is there already.
    catalog.move_to(id(3), ROOT).await.unwrap();
    assert_eq!(names(catalog, ROOT).await, ["a", "c", "p"]);
    assert_eq!(names(catalog, id(2)).await, [""; 0]);
    let path = catalog.path(id(4)).await.unwrap();
    let way: Vec<_> = path.iter().map(|node| node.item.id).collect();
    assert_eq!(way, [id(4), id(3), ROOT]);
    // What was above can now go below.
    catalog.move_to(id(1), id(3)).await.unwrap();
    let path = catalog.path(id(2)).await.unwrap();
    let way: Vec<_> = path.iter().map(|node| node.item.name.as_str()).collect();
    assert_eq!(way, ["b", "a", "c", ""]);
    assert_eq!(kind(catalog.path(id(99)).await), Some(NotFound));

    // Folders are only so deep, also for what is moved with something in it.
    let mut deepest = ROOT;
    for depth in 1..=MAX_DEPTH {
        let next = 100 + depth as u128;
        folder(catalog, next, deepest, "deep").await.unwrap();
        deepest = id(next);
    }
    assert_eq!(catalog.path(deepest).await.unwrap().len(), MAX_DEPTH + 1);
    assert_eq!(kind(folder(catalog, 200, deepest, "deeper").await), Some(TooDeep));
    assert_eq!(kind(project(catalog, 200, deepest, "deeper").await), Some(TooDeep));
    assert_eq!(kind(catalog.move_to(id(5), deepest).await), Some(TooDeep));
    // "c" has two levels below it: "a", and "b" in that.
    let high = 100 + MAX_DEPTH as u128 - 2;
    assert_eq!(kind(catalog.move_to(id(3), id(high)).await), Some(TooDeep));
    catalog.move_to(id(3), id(high - 1)).await.unwrap();
    assert_eq!(catalog.path(id(2)).await.unwrap().len(), MAX_DEPTH + 1);
}

async fn grants_are_kept_and_recorded(catalog: &dyn Catalog) {
    use CatalogErrorKind::*;
    folder(catalog, 1, ROOT, "team").await.unwrap();
    project(catalog, 2, id(1), "design").await.unwrap();
    let hardware = group("https://login.example", "hardware");
    let elsewhere = group("https://other.example", "hardware");
    let list = Actions::NONE.with(Action::FolderList);
    let here = Grant { principal: hardware.clone(), below: false, bundle: None, actions: list };
    let some = [Action::FolderCreateProject, Action::FolderChangeGrants, Action::ProjectMove];
    let below = Grant {
        principal: hardware.clone(),
        below: true,
        bundle: Some(Bundle::Editor),
        actions: some.into_iter().collect(),
    };
    let viewer = Grant {
        principal: Principal::Everyone,
        below: true,
        bundle: Some(Bundle::Viewer),
        actions: list,
    };

    catalog.grant(ROOT, &here, &change(1)).await.unwrap();
    catalog.grant(id(1), &here, &change(2)).await.unwrap();
    catalog.grant(id(1), &below, &change(3)).await.unwrap();
    catalog.grant(id(1), &admin(user(7)), &change(4)).await.unwrap();
    catalog.grant(id(2), &viewer, &change(5)).await.unwrap();
    catalog.grant(id(2), &admin(elsewhere.clone()), &change(6)).await.unwrap();
    catalog.grant(id(2), &admin(Principal::AuthenticatedUsers), &change(7)).await.unwrap();

    let path = catalog.path(id(2)).await.unwrap();
    let on = |step: usize| {
        let mut grants = path[step].grants.clone();
        grants.sort_by_key(|grant| (grant.principal.clone(), grant.below));
        grants
    };
    assert_eq!(path.len(), 3);
    assert_eq!(
        on(0),
        [admin(elsewhere.clone()), admin(Principal::AuthenticatedUsers), viewer.clone()]
    );
    assert_eq!(on(1), [admin(user(7)), here.clone(), below.clone()]);
    assert_eq!(on(2), std::slice::from_ref(&here));

    // A grant takes the place of the one for the same principal and the same reach, with all
    // that it has: the bundle, and the actions for folders and for projects.
    let more = Grant {
        bundle: Some(Bundle::Commenter),
        actions: [Action::FolderCreateFolder, Action::ProjectMove].into_iter().collect(),
        ..viewer.clone()
    };
    catalog.grant(id(2), &more, &change(8)).await.unwrap();
    let on_project = &catalog.path(id(2)).await.unwrap()[0].grants;
    assert!(on_project.contains(&more) && !on_project.contains(&viewer) && on_project.len() == 3);

    // What is shared with somebody is found by who they are and the groups that they are in. The
    // same group of another login server is another group.
    let mut shared = catalog.shared_with(&[user(7), hardware.clone()]).await.unwrap();
    shared.sort_by_key(|(item, grant)| (*item, grant.below, grant.principal.clone()));
    let expected = [
        (ROOT, here.clone()),
        (id(1), here.clone()),
        (id(1), admin(user(7))),
        (id(1), below.clone()),
    ];
    assert_eq!(shared, expected);
    // A login server can name a group twice. What is shared with it is still found once.
    let twice = [hardware.clone(), user(7), hardware.clone(), user(7)];
    let mut again = catalog.shared_with(&twice).await.unwrap();
    again.sort_by_key(|(item, grant)| (*item, grant.below, grant.principal.clone()));
    assert_eq!(again, expected);
    let of_everyone = catalog.shared_with(&[Principal::Everyone, user(8)]).await.unwrap();
    assert_eq!(of_everyone, [(id(2), more.clone())]);
    assert_eq!(catalog.shared_with(&[]).await.unwrap(), []);
    assert_eq!(catalog.shared_with(&[group("", "hardware")]).await.unwrap(), []);

    assert_eq!(kind(catalog.grant(id(99), &here, &change(9)).await), Some(NotFound));
    let nobody = admin(group("https://login.example", ""));
    assert_eq!(kind(catalog.grant(id(1), &nobody, &change(9)).await), Some(InvalidPrincipal));
    // A change is recorded once.
    assert_eq!(kind(catalog.grant(id(1), &admin(user(8)), &change(8)).await), Some(IdTaken));
    assert!(!catalog.path(id(1)).await.unwrap()[0].grants.contains(&admin(user(8))));

    catalog.revoke(id(1), &hardware, false, &change(10)).await.unwrap();
    assert_eq!(kind(catalog.revoke(id(1), &hardware, false, &change(11)).await), Some(NotFound));
    assert_eq!(kind(catalog.revoke(id(99), &hardware, false, &change(11)).await), Some(NotFound));
    let left = &catalog.path(id(1)).await.unwrap()[0].grants;
    assert!(left.contains(&below) && !left.contains(&here) && left.len() == 2);

    let why = Change {
        by: Actor::User(UserId(Uuid::from_u128(7))),
        reason: Some("It is private".into()),
        ..change(12)
    };
    catalog.set_inherits(id(2), false, &why).await.unwrap();
    // It is so already.
    catalog.set_inherits(id(2), false, &change(13)).await.unwrap();
    assert!(!catalog.item(id(2)).await.unwrap().unwrap().inherits);
    assert!(!catalog.path(id(2)).await.unwrap()[0].item.inherits);
    assert_eq!(kind(catalog.set_inherits(ROOT, false, &change(13)).await), Some(Root));
    assert_eq!(kind(catalog.set_inherits(id(99), false, &change(13)).await), Some(NotFound));

    let record = catalog.changes(id(1)).await.unwrap();
    let what: Vec<_> = record.iter().map(|recorded| recorded.what.clone()).collect();
    let expected = [
        Changed::Granted(here.clone()),
        Changed::Granted(below),
        Changed::Granted(admin(user(7))),
        Changed::Revoked(here),
    ];
    assert_eq!(what, expected);
    assert_eq!(record[3].change, change(10));
    let record = catalog.changes(id(2)).await.unwrap();
    let last = record.last().unwrap();
    assert_eq!((last.item, &last.what, &last.change), (id(2), &Changed::Inherits(false), &why));
    assert_eq!(record.len(), 5);
}

const LOGIN: &str = "https://login.example";

fn user_id(number: u128) -> UserId {
    UserId(Uuid::from_u128(number))
}

fn time(seconds: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + seconds)
}

/// A session of `subject` at [`LOGIN`] that began at `seconds`, with nothing else said about
/// them. `number` is for the ID that they get if they are new.
fn session(number: u128, subject: &str, seconds: u64) -> SignIn {
    SignIn {
        new_id: user_id(number),
        identity: Identity { issuer: LOGIN.to_owned(), subject: subject.to_owned() },
        name: None,
        address: None,
        at: time(seconds),
        groups: None,
    }
}

fn groups(names: &[&str]) -> Option<Vec<String>> {
    Some(names.iter().map(|name| (*name).to_owned()).collect())
}

async fn users_are_who_signed_in(catalog: &dyn Catalog) {
    assert_eq!(catalog.users().await.unwrap(), []);
    assert_eq!(catalog.user(user_id(2)).await.unwrap(), None);

    // Groups that no grant can be for are not kept, and neither is a name that a database
    // cannot keep. Nobody is kept out for those.
    let too_long = "g".repeat(MAX_PRINCIPAL_BYTES + 1);
    let first = SignIn {
        name: Some("Ada\0".to_owned()),
        address: Some("Ada@Example.com".to_owned()),
        groups: groups(&["b", "a", "", "b", &too_long, "with\0"]),
        ..session(2, "ada", 10)
    };
    let ada = catalog.sign_in(&first).await.unwrap();
    let expected = User {
        id: user_id(2),
        identities: vec![first.identity.clone()],
        name: None,
        address: first.address.clone(),
        signed_in: time(10),
        signed_in_with: LOGIN.to_owned(),
        groups: groups(&["a", "b"]),
        blocked_since: None,
    };
    assert_eq!(ada, expected);
    assert_eq!(catalog.user(user_id(2)).await.unwrap(), Some(expected.clone()));
    // The same again, as when the answer was lost.
    assert_eq!(catalog.sign_in(&first).await.unwrap(), expected);

    // The next session is of the same user, whatever ID it brings, and says what is known of
    // them from then on. That the login server does not say the groups is not that there are none.
    let second = SignIn {
        name: Some("Ada L.".to_owned()),
        address: Some("not an address".to_owned()),
        ..session(3, "ada", 20)
    };
    let later = catalog.sign_in(&second).await.unwrap();
    assert_eq!((later.id, later.signed_in), (ada.id, time(20)));
    assert_eq!(
        (later.name.as_deref(), &later.address, &later.groups),
        (Some("Ada L."), &None, &None)
    );
    let in_none = SignIn { groups: groups(&[]), ..second.clone() };
    assert_eq!(catalog.sign_in(&in_none).await.unwrap().groups, groups(&[]));
    // A session from before says nothing new, so one that is still open changes nothing.
    assert_eq!(catalog.sign_in(&first).await.unwrap().signed_in, time(20));
    assert_eq!(catalog.user(ada.id).await.unwrap().unwrap().name.as_deref(), Some("Ada L."));

    // Somebody else, and the same name at another login server, which is somebody else too.
    let grace = catalog.sign_in(&session(1, "grace", 30)).await.unwrap();
    let elsewhere = SignIn {
        identity: Identity { issuer: "https://other.example".to_owned(), subject: "ada".into() },
        groups: groups(&["a"]),
        ..session(4, "", 30)
    };
    let other = catalog.sign_in(&elsewhere).await.unwrap();
    assert_eq!((grace.id, other.id), (user_id(1), user_id(4)));
    assert_eq!(other.signed_in_with, "https://other.example");
    let all = catalog.users().await.unwrap();
    let ids: Vec<_> = all.iter().map(|user| user.id).collect();
    assert_eq!(ids, [user_id(1), user_id(2), user_id(4)]);
    assert_eq!(all[2], other);

    // Two can have the same address, however it is written. Whoever had it before has not.
    let with = async |address: &str| {
        let users = catalog.users_with_address(address).await.unwrap();
        users.into_iter().map(|user| user.id).collect::<Vec<_>>()
    };
    assert_eq!(with("ada@example.com").await, []);
    let grace_again =
        SignIn { address: Some("Shared@Example.com".into()), ..session(1, "grace", 50) };
    let other_again =
        SignIn { address: Some("shared@example.COM".into()), at: time(50), ..elsewhere.clone() };
    for session in [&grace_again, &other_again] {
        catalog.sign_in(session).await.unwrap();
    }
    assert_eq!(with("SHARED@example.com").await, [user_id(1), user_id(4)]);
    assert_eq!(with("other@example.com").await, []);
    // Lower case has two ways to write a sigma, and upper case has one. They are the same
    // letter, wherever they are.
    let greek =
        SignIn { address: Some("\u{3bf}\u{3b4}\u{3bf}\u{3c3}@example.com".into()), ..grace_again };
    catalog.sign_in(&greek).await.unwrap();
    assert_eq!(with("\u{39f}\u{394}\u{39f}\u{3a3}@example.com").await, [user_id(1)]);

    // Too many groups to keep are not known, and not some of them as if that were all.
    let many: Vec<String> =
        (0..=MAX_USER_GROUPS).map(|number| format!("group {number:04}")).collect();
    let in_many = SignIn { groups: Some(many.clone()), ..session(1, "grace", 60) };
    assert_eq!(catalog.sign_in(&in_many).await.unwrap().groups, None);
    let in_fewer = SignIn { groups: Some(many[1..].to_vec()), ..in_many };
    assert_eq!(catalog.sign_in(&in_fewer).await.unwrap().groups.as_deref(), Some(&many[1..]));
    // As many others in their place is the most that a sign-in changes. Aurora DSQL has a limit
    // for that.
    let others: Vec<String> =
        (0..MAX_USER_GROUPS).map(|number| format!("other {number:04}")).collect();
    let in_others = SignIn { groups: Some(others.clone()), ..in_fewer };
    assert_eq!(catalog.sign_in(&in_others).await.unwrap().groups, Some(others));

    // Nobody becomes a user who is there already, and no user is made of what cannot be kept.
    let taken = catalog.sign_in(&session(1, "new", 40)).await;
    assert_eq!(kind(taken), Some(CatalogErrorKind::IdTaken));
    for (issuer, subject) in [("", "a"), (LOGIN, ""), (LOGIN, &*too_long), (LOGIN, "a\0")] {
        let identity = Identity { issuer: issuer.to_owned(), subject: subject.to_owned() };
        let refused = catalog.sign_in(&SignIn { identity, ..session(5, "", 40) }).await;
        assert_eq!(kind(refused), Some(CatalogErrorKind::InvalidPrincipal), "{subject}");
    }
    // Neither of a time that cannot be kept.
    let far = SystemTime::UNIX_EPOCH + Duration::from_secs(400_000_000_000);
    for at in [far, SystemTime::UNIX_EPOCH - Duration::from_secs(1)] {
        let refused = catalog.sign_in(&SignIn { at, ..session(5, "new", 0) }).await;
        assert_eq!(kind(refused), Some(CatalogErrorKind::InvalidTime));
        let refused = catalog.set_blocked(user_id(1), Some(at)).await;
        assert_eq!(kind(refused), Some(CatalogErrorKind::InvalidTime));
    }
    assert_eq!(catalog.users().await.unwrap().len(), 3);
    assert_eq!(catalog.user(user_id(1)).await.unwrap().unwrap().blocked_since, None);
}

async fn users_can_be_blocked(catalog: &dyn Catalog) {
    let ada = catalog.sign_in(&session(1, "ada", 0)).await.unwrap();
    let grace = catalog.sign_in(&session(2, "grace", 0)).await.unwrap();
    let blocked_since = async |id: UserId| catalog.user(id).await.unwrap().unwrap().blocked_since;

    catalog.set_blocked(ada.id, Some(time(10))).await.unwrap();
    assert_eq!(blocked_since(ada.id).await, Some(time(10)));
    assert_eq!(blocked_since(grace.id).await, None);
    // To block again does not make it look as if it had just happened, and to sign in again
    // does not undo it.
    catalog.set_blocked(ada.id, Some(time(20))).await.unwrap();
    assert_eq!(blocked_since(ada.id).await, Some(time(10)));
    let again = catalog.sign_in(&session(3, "ada", 30)).await.unwrap();
    assert_eq!((again.id, again.blocked_since), (ada.id, Some(time(10))));

    catalog.set_blocked(ada.id, None).await.unwrap();
    assert_eq!(blocked_since(ada.id).await, None);
    let nobody = catalog.set_blocked(user_id(9), Some(time(40))).await;
    assert_eq!(kind(nobody), Some(CatalogErrorKind::NotFound));
}

/// A page asks for several things when it opens, so the first requests of somebody new arrive
/// together.
async fn two_who_sign_in_first_at_the_same_time_are_one_user(catalog: &PostgresCatalog) {
    let sessions = [session(1, "ada", 0), session(2, "ada", 0)];
    let made = at_the_same_time(catalog, Op::SignIn(&sessions[0]), Op::SignIn(&sessions[1])).await;
    one_was_refused(&made, &[CatalogErrorKind::Busy]);

    // The catalog tries the one that was refused again, and it finds the user of the other.
    let mut ids = Vec::new();
    for session in &sessions {
        ids.push(catalog.sign_in(session).await.unwrap().id);
    }
    assert_eq!(ids[0], ids[1]);
    assert_eq!(catalog.users().await.unwrap().len(), 1);

    // The server notes a session once for each of these requests, with the same new ID. That
    // is not an ID that somebody else has.
    let same = session(3, "grace", 0);
    let made = at_the_same_time(catalog, Op::SignIn(&same), Op::SignIn(&same)).await;
    one_was_refused(&made, &[CatalogErrorKind::Busy]);
    let other = session(4, "edsger", 0);
    let again = session(5, "edsger", 0);
    let (one, two, three, four) = tokio::join!(
        catalog.sign_in(&other),
        catalog.sign_in(&other),
        catalog.sign_in(&again),
        catalog.sign_in(&other)
    );
    let ids = [one, two, three, four].map(|user| user.unwrap().id);
    assert!(ids.iter().all(|id| *id == ids[0]), "{ids:?}");
    assert_eq!(catalog.users().await.unwrap().len(), 3);
}

/// Makes two changes in transactions that are open at the same time, and gives what came of each.
/// The second starts when the first has done all but commit, and the first commits once the second
/// has looked at the tables.
async fn at_the_same_time(
    catalog: &PostgresCatalog,
    first: Op<'_>,
    second: Op<'_>,
) -> [Result<()>; 2] {
    let (first_is_done, wait_for_first) = oneshot::channel();
    let (second_has_looked, wait_for_second) = oneshot::channel();
    let one = async {
        let mut transaction = catalog.pool.begin_with(BEGIN).await?;
        ops::run(&mut transaction, &catalog.sql, first).await?;
        first_is_done.send(()).unwrap();
        wait_for_second.await.unwrap();
        Ok::<_, Failure>(transaction.commit().await?)
    };
    let other = async {
        wait_for_first.await.unwrap();
        let mut transaction = catalog.pool.begin_with(BEGIN).await?;
        // PostgreSQL only now decides what this transaction sees.
        let look = catalog.sql.text("SELECT count(*) FROM @.items");
        sqlx::query(look).execute(&mut *transaction).await?;
        second_has_looked.send(()).unwrap();
        ops::run(&mut transaction, &catalog.sql, second).await?;
        Ok::<_, Failure>(transaction.commit().await?)
    };
    let (one, other) = tokio::join!(one, other);
    [one.map_err(CatalogError::from), other.map_err(CatalogError::from)]
}

/// Checks that one of two changes was made and that the other was refused because of it.
fn one_was_refused(results: &[Result<()>; 2], because: &[CatalogErrorKind]) {
    let refused: Vec<_> = results.iter().filter_map(|result| result.as_ref().err()).collect();
    assert_eq!(refused.len(), 1, "{results:?}");
    assert!(because.contains(&refused[0].kind), "{results:?}");
}

async fn moves_into_each_other_are_not_both_made(catalog: &PostgresCatalog) {
    // Each of the two goes into a folder in the other, so that they have no row in common but
    // that of the root.
    folder(catalog, 1, ROOT, "a").await.unwrap();
    folder(catalog, 2, ROOT, "b").await.unwrap();
    folder(catalog, 3, id(1), "in a").await.unwrap();
    folder(catalog, 4, id(2), "in b").await.unwrap();
    let moves = [Op::Move { id: id(1), folder: id(4) }, Op::Move { id: id(2), folder: id(3) }];
    let made = at_the_same_time(catalog, moves[0], moves[1]).await;
    one_was_refused(&made, &[CatalogErrorKind::Busy]);

    // The one that was refused sees why when it is tried again.
    let again = [catalog.move_to(id(1), id(4)).await, catalog.move_to(id(2), id(3)).await];
    for (made, again) in made.iter().zip(again) {
        let expected = made.is_err().then_some(CatalogErrorKind::Inside);
        assert_eq!(kind(again), expected);
    }
    for folder in 1..=4 {
        let path = catalog.path(id(folder)).await.unwrap();
        assert_eq!(path.last().unwrap().item.id, ROOT);
    }
}

async fn nothing_is_created_in_a_folder_that_goes_to_the_trash(catalog: &PostgresCatalog) {
    folder(catalog, 1, ROOT, "old").await.unwrap();
    let design = new(2, ItemKind::Project, id(1), "design");
    let made = at_the_same_time(catalog, Op::Trash(id(1)), Op::Create(&design, "design")).await;
    one_was_refused(&made, &[CatalogErrorKind::Busy]);

    let folder = catalog.item(id(1)).await.unwrap().unwrap();
    let created = catalog.item(id(2)).await.unwrap();
    assert_eq!(folder.in_trash, created.is_none());
    if folder.in_trash {
        assert_eq!(kind(catalog.create(&design).await), Some(CatalogErrorKind::InTrash));
    } else {
        assert_eq!(kind(catalog.trash(id(1)).await), Some(CatalogErrorKind::NotEmpty));
    }
}

async fn two_grants_are_not_taken_away_at_the_same_time(catalog: &PostgresCatalog) {
    project(catalog, 1, ROOT, "design").await.unwrap();
    let (one, other) = (user(1), user(2));
    catalog.grant(id(1), &admin(one.clone()), &change(1)).await.unwrap();
    catalog.grant(id(1), &admin(other.clone()), &change(2)).await.unwrap();

    // Each of two Admins removes the other. Whoever is second has to look again, and then finds
    // that they are no Admin any longer.
    let (first, second) = (change(3), change(4));
    let revoke = |principal, change| Op::Revoke { item: id(1), principal, below: true, change };
    let made = at_the_same_time(catalog, revoke(&one, &first), revoke(&other, &second)).await;
    one_was_refused(&made, &[CatalogErrorKind::Busy]);
    assert_eq!(catalog.path(id(1)).await.unwrap()[0].grants.len(), 1);
    assert_eq!(catalog.changes(id(1)).await.unwrap().len(), 3);
}

async fn two_items_do_not_get_the_same_name(catalog: &PostgresCatalog) {
    project(catalog, 1, ROOT, "one").await.unwrap();
    project(catalog, 2, ROOT, "other").await.unwrap();
    let rename = |number, name| Op::Rename { id: id(number), name, key: "new" };
    let made = at_the_same_time(catalog, rename(1, "new"), rename(2, "NEW")).await;
    // A database can also say that the two are in each other's way.
    one_was_refused(&made, &[CatalogErrorKind::NameTaken, CatalogErrorKind::Busy]);

    let again = [catalog.rename(id(1), "new").await, catalog.rename(id(2), "NEW").await];
    for (made, again) in made.iter().zip(again) {
        let expected = made.is_err().then_some(CatalogErrorKind::NameTaken);
        assert_eq!(kind(again), expected);
    }
    let names = names(catalog, ROOT).await;
    assert_eq!(names.iter().filter(|name| name.eq_ignore_ascii_case("new")).count(), 1);
}

async fn changes_that_are_refused_for_others_are_made_again(catalog: &PostgresCatalog) {
    folder(catalog, 1, ROOT, "busy").await.unwrap();
    // All of these write to the row of the folder, so all but one are refused at first.
    let (a, b, c, d) = tokio::join!(
        project(catalog, 2, id(1), "a"),
        project(catalog, 3, id(1), "b"),
        project(catalog, 4, id(1), "c"),
        project(catalog, 5, id(1), "d"),
    );
    for created in [a, b, c, d] {
        created.unwrap();
    }
    assert_eq!(names(catalog, id(1)).await, ["a", "b", "c", "d"]);
}

/// Aurora DSQL refuses whatever runs while somebody changes a table, also one that has nothing to
/// do with it. Nobody who uses the catalog should hear of that. Here, it happens to the changes
/// each time, and to what is read only now and then, as that takes less time.
async fn tables_of_others_can_change_meanwhile(catalog: &PostgresCatalog) {
    folder(catalog, 1, ROOT, "a").await.unwrap();
    let is_changing = Cell::new(true);
    let others = async {
        for _ in 0..8 {
            catalog.alone("CREATE TABLE @.others (id integer PRIMARY KEY)").await.unwrap();
            catalog.alone("DROP TABLE @.others").await.unwrap();
        }
        is_changing.set(false);
    };
    let used = async {
        let mut number = 1;
        while is_changing.get() {
            number += 1;
            folder(catalog, number, id(1), &number.to_string()).await.unwrap();
            assert_eq!(catalog.path(id(number)).await.unwrap().len(), 3);
            assert_eq!(catalog.children(id(1)).await.unwrap().len() as u128, number - 1);
            assert!(catalog.item(id(number)).await.unwrap().is_some());
        }
    };
    tokio::join!(others, used);
}
