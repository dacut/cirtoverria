//! The [catalog](cva_catalog) of a shared server in PostgreSQL, or in Amazon Aurora DSQL, which
//! understands the same language and only charges for use.
//!
//! [`PostgresCatalog::connect`] is for PostgreSQL, and `connect_dsql` for Aurora DSQL, which signs
//! in with AWS credentials. It needs the feature `dsql`. The statements are the same for both, so
//! they keep to what both can do. This is from PostgreSQL's documentation and the Aurora DSQL
//! User Guide. The tests here pass with PostgreSQL 17, and with an Aurora DSQL cluster in
//! `us-west-2` in January 2027, as its role `admin`. No other role was tried there.
//!
//! # The tables
//!
//! [`update_tables`](PostgresCatalog::update_tables) makes them, or brings those of an older
//! version up to date. It is for the command on the server, and not for the server itself, which
//! only [checks](PostgresCatalog::check) that they are as it expects.
//!
//! All tables are in one schema. In Aurora DSQL, only the role `admin` can use `public`, and a
//! server should not be that.
//!
//! # Changes at the same time
//!
//! Each change is a transaction of the isolation level `REPEATABLE READ`. Aurora DSQL has no other,
//! and with it PostgreSQL refuses the same transactions, so that tests there find the same
//! mistakes. When the database refuses a transaction because of another one, the change is tried
//! again from the start, a few times.
//!
//! PostgreSQL makes the second of two such transactions wait and then refuses it. Aurora DSQL lets
//! both go on and refuses the one that is committed second.
//!
//! Aurora DSQL also refuses whatever runs while somebody changes a table of the cluster, even one
//! in another schema: changes to rows, changes to tables, and now and then what is only read. All
//! of these are tried again, more times, and after a wait that grows and is left to chance.

mod columns;
mod ops;
mod schema;
#[cfg(test)]
mod tests;

use {
    crate::{
        columns::{GRANT, ITEM, RECORDED, grant, item, principal_columns, recorded},
        ops::{MAX_STEPS, Op, UP},
    },
    cva_access::{Grant, Principal, UserId},
    cva_catalog::{
        BoxFuture, Catalog, CatalogError, CatalogErrorKind, Change, Identity, Item, ItemId,
        ItemKind, NewItem, Node, Recorded, Result, SignIn, User, address_key, name_key,
    },
    sqlx::{
        AssertSqlSafe, PgPool, Row as _,
        postgres::{PgPoolOptions, PgRow},
        types::time::OffsetDateTime,
    },
    std::{
        collections::BTreeMap,
        hash::{BuildHasher as _, RandomState},
        time::{Duration, SystemTime},
    },
    tokio::time::sleep,
    uuid::Uuid,
};

/// The schema for the tables of the catalog, unless whoever runs the server wants another.
pub const DEFAULT_SCHEMA: &str = "cirtoverria";

/// How to start a transaction. Aurora DSQL has this level only.
const BEGIN: &str = "BEGIN ISOLATION LEVEL REPEATABLE READ";

/// How many times a change is tried before others are said to be in its way. Each time that it is
/// refused, another change was made, so this is only reached when many change the same thing.
const ATTEMPTS: u32 = 8;

/// The same for a change to the tables. Aurora DSQL refuses one whenever anybody has changed any
/// table of the cluster since it started, also in another schema. So this takes more attempts when
/// several servers, or others who use the cluster, do so at the same time. It refuses changes to
/// rows for that reason too, and those are tried as many times.
const TABLE_ATTEMPTS: u32 = 24;

/// The longest [wait](wait) before the second attempt, which doubles with each one after that,
/// and the longest of all.
const FIRST_WAIT: Duration = Duration::from_millis(10);
const MAX_WAIT: Duration = Duration::from_secs(2);

/// The most connections to the database at the same time.
const MAX_CONNECTIONS: u32 = 8;

/// How long a connection is used. Aurora DSQL ends them after an hour.
const CONNECTION_LIFETIME: Duration = Duration::from_secs(45 * 60);

/// A catalog in the tables of a PostgreSQL database.
#[derive(Clone, Debug)]
pub struct PostgresCatalog {
    pool: PgPool,
    sql: Sql,
}

/// Makes statements for the tables of one schema.
#[derive(Clone, Debug)]
pub(crate) struct Sql {
    schema: String,
}

impl Sql {
    /// `text` with the name of the schema in place of each `@`.
    pub(crate) fn text(&self, text: &str) -> AssertSqlSafe<String> {
        // The name was checked, and all else in statements is written in this crate.
        AssertSqlSafe(text.replace('@', &self.schema))
    }
}

/// Which users to read.
#[derive(Clone, Copy, Debug)]
enum Only<'a> {
    All,
    Id(UserId),

    /// Those with an address, by its [key](address_key).
    Address(&'a str),
}

/// Why something could not be done in a transaction.
#[derive(Debug)]
pub(crate) enum Failure {
    /// The catalog does not allow it.
    Refused(CatalogError),

    /// The database did not do it.
    Database(sqlx::Error),
}

impl From<CatalogError> for Failure {
    fn from(error: CatalogError) -> Self {
        Self::Refused(error)
    }
}

impl From<sqlx::Error> for Failure {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

/// Whether the database refused a transaction because of another one, so that the same may work
/// when it is tried again from the start. `40001` is a serialization failure, which Aurora DSQL
/// also has for a change to the tables, and `40P01` a deadlock.
fn is_conflict(error: &sqlx::Error) -> bool {
    let code = error.as_database_error().and_then(|error| error.code());
    code.is_some_and(|code| matches!(&*code, "40001" | "40P01"))
}

/// Whether Aurora DSQL refused a transaction because somebody changed a table of the cluster
/// while it ran, whichever table that was. It says so with `OC001` in the message, and has the
/// same code as when rows were changed.
fn is_table_conflict(error: &sqlx::Error) -> bool {
    error.as_database_error().is_some_and(|error| error.message().contains("OC001"))
}

impl From<Failure> for CatalogError {
    fn from(failure: Failure) -> Self {
        let error = match failure {
            Failure::Refused(error) => return error,
            Failure::Database(error) => error,
        };
        if is_conflict(&error) {
            return busy();
        }
        if let Some(database) = error.as_database_error()
            && database.is_unique_violation()
        {
            return if database.constraint() == Some(schema::ITEMS_NAME) {
                let message = "another item in the folder has this name";
                Self::new(CatalogErrorKind::NameTaken, message)
            } else {
                Self::new(CatalogErrorKind::IdTaken, "there is something with this ID already")
            };
        }
        let kind = match &error {
            sqlx::Error::Io(_)
            | sqlx::Error::Tls(_)
            | sqlx::Error::PoolTimedOut
            | sqlx::Error::PoolClosed
            | sqlx::Error::WorkerCrashed => CatalogErrorKind::Unavailable,
            _ => CatalogErrorKind::Other,
        };
        Self::new(kind, format!("the database of the catalog: {error}"))
    }
}

fn pool_options() -> PgPoolOptions {
    // None are kept open while nobody uses the server. That is what makes Aurora DSQL cheap.
    PgPoolOptions::new()
        .min_connections(0)
        .max_connections(MAX_CONNECTIONS)
        .max_lifetime(CONNECTION_LIFETIME)
}

fn sql(schema: &str) -> Result<Sql> {
    if schema::is_schema_name(schema) {
        Ok(Sql { schema: schema.to_owned() })
    } else {
        let message = format!(
            "{schema:?} cannot be the schema of the catalog: use lower-case letters, digits, and _"
        );
        Err(CatalogError::new(CatalogErrorKind::Other, message))
    }
}

impl PostgresCatalog {
    /// Connects to the PostgreSQL database at `url`, such as `postgres://user@host/database`, for
    /// the catalog in `schema`. Nothing is asked of the database until the catalog is used.
    pub fn connect(url: &str, schema: &str) -> Result<Self> {
        let sql = sql(schema)?;
        let pool = pool_options().connect_lazy(url).map_err(Failure::Database)?;
        Ok(Self { pool, sql })
    }

    /// Connects to the Aurora DSQL cluster at `url`, such as
    /// `postgres://role@id.dsql.us-east-1.on.aws/postgres`, for the catalog in `schema`. The AWS
    /// credentials are looked for where the AWS SDK does. They are used to sign in again and again,
    /// as that only lasts for some minutes.
    ///
    /// This has to run in a Tokio runtime, and connects once to see that it works.
    #[cfg(feature = "dsql")]
    pub async fn connect_dsql(url: &str, schema: &str) -> Result<Self> {
        let sql = sql(schema)?;
        let unavailable = |error: aurora_dsql_sqlx_connector::DsqlError| {
            let message = format!("the database of the catalog: {error}");
            CatalogError::new(CatalogErrorKind::Unavailable, message)
        };
        let options = aurora_dsql_sqlx_connector::DsqlConnectOptions::from_connection_string(url)
            .map_err(unavailable)?;
        let pool = aurora_dsql_sqlx_connector::pool::connect_with(&options, pool_options())
            .await
            .map_err(unavailable)?;
        Ok(Self { pool, sql })
    }

    /// Connects to the PostgreSQL database at `url`, or to the Aurora DSQL cluster there if `dsql`
    /// says so. That fails without the feature `dsql`, and has to run in a Tokio runtime. See
    /// [`connect`](Self::connect) and `connect_dsql`.
    pub async fn connect_to(url: &str, schema: &str, dsql: bool) -> Result<Self> {
        if !dsql {
            return Self::connect(url, schema);
        }
        #[cfg(feature = "dsql")]
        let connected = Self::connect_dsql(url, schema).await;
        #[cfg(not(feature = "dsql"))]
        let connected = Err(CatalogError::new(
            CatalogErrorKind::Other,
            "this program was built without Amazon Aurora DSQL: build it with the feature `dsql`",
        ));
        connected
    }

    /// Makes the tables of the catalog and its root, or brings the tables of an older version up
    /// to date. To do so again does nothing. Fails if they are of a later version.
    pub async fn update_tables(&self) -> Result<()> {
        self.update_tables_to(schema::VERSION).await
    }

    /// Brings the tables to a version that is not later than the one of this crate.
    async fn update_tables_to(&self, last: i32) -> Result<()> {
        if self.sql.schema != "public" {
            self.alone("CREATE SCHEMA IF NOT EXISTS @").await?;
        }
        self.alone(schema::VERSIONS).await?;
        let version = self.version().await?;
        if version > schema::VERSION {
            return Err(self.other_version(version));
        }
        let updates = schema::UPDATES.iter().zip(1..).take(last as usize);
        for (statements, next) in updates.skip(version as usize) {
            for statement in *statements {
                self.alone(statement).await?;
            }
            // The statements above cannot be in this transaction in Aurora DSQL. If the server
            // stops before it, they are carried out again the next time.
            self.change(Op::Updated(next)).await?;
        }
        Ok(())
    }

    /// Fails if the tables are not of the version that this crate works with.
    pub async fn check(&self) -> Result<()> {
        let version = match self.version().await {
            Ok(version) => version,
            // There is no such table.
            Err(Failure::Database(error))
                if error.as_database_error().and_then(|error| error.code()).as_deref()
                    == Some("42P01") =>
            {
                0
            }
            Err(failure) => return Err(failure.into()),
        };
        if version == schema::VERSION { Ok(()) } else { Err(self.other_version(version)) }
    }

    fn other_version(&self, version: i32) -> CatalogError {
        let (schema, expected) = (&self.sql.schema, schema::VERSION);
        let message = if version > expected {
            format!(
                "the tables in the schema {schema} are of version {version}, and this program \
                 only knows {expected}"
            )
        } else if version == 0 {
            format!("the schema {schema} has no tables yet: make them with `cva-admin tables`")
        } else {
            format!(
                "the tables in the schema {schema} are of version {version}, and have to be \
                 brought to {expected} with `cva-admin tables`"
            )
        };
        CatalogError::new(CatalogErrorKind::Other, message)
    }

    /// The version that the tables were brought to, or 0.
    async fn version(&self) -> std::result::Result<i32, Failure> {
        self.read(|| async move {
            let select = self.sql.text("SELECT max(version) FROM @.versions");
            let row = sqlx::query(select).fetch_one(&self.pool).await?;
            Ok(row.try_get::<Option<i32>, _>(0)?.unwrap_or(0))
        })
        .await
    }

    /// Reads something. Aurora DSQL also refuses that if somebody changes a table of the cluster
    /// meanwhile, and it is then read again.
    async fn read<T, F>(&self, read: impl Fn() -> F) -> std::result::Result<T, Failure>
    where
        F: Future<Output = std::result::Result<T, Failure>>,
    {
        for attempt in 0..TABLE_ATTEMPTS {
            match read().await {
                Err(Failure::Database(error)) if is_conflict(&error) => wait(attempt).await,
                result => return result,
            }
        }
        Err(busy_tables().into())
    }

    /// Carries out one statement that changes tables, in a transaction of its own.
    async fn alone(&self, statement: &str) -> Result<()> {
        for attempt in 0..TABLE_ATTEMPTS {
            match sqlx::query(self.sql.text(statement)).execute(&self.pool).await {
                Ok(_) => return Ok(()),
                // Aurora DSQL does so when somebody else has just changed the tables.
                Err(error) if is_conflict(&error) => wait(attempt).await,
                Err(error) => return Err(Failure::Database(error).into()),
            }
        }
        Err(busy_tables())
    }

    /// Makes a change in a transaction. If the database refuses that because of another one, it
    /// is made again from the start.
    async fn change(&self, op: Op<'_>) -> Result<()> {
        let mut for_rows = 0;
        for attempt in 0..TABLE_ATTEMPTS {
            match self.attempt(op).await {
                Err(Failure::Database(error)) if is_conflict(&error) => {
                    // A change to tables says nothing about who changes these rows.
                    for_rows += u32::from(!is_table_conflict(&error));
                    if for_rows == ATTEMPTS {
                        return Err(busy());
                    }
                    wait(attempt).await;
                }
                Err(failure) => return Err(failure.into()),
                Ok(()) => return Ok(()),
            }
        }
        Err(busy_tables())
    }

    async fn attempt(&self, op: Op<'_>) -> std::result::Result<(), Failure> {
        let mut transaction = self.pool.begin_with(BEGIN).await?;
        ops::run(&mut transaction, &self.sql, op).await?;
        Ok(transaction.commit().await?)
    }
}

/// Waits before something is tried again after `attempt`, which is 0 for the first. Each wait can
/// be longer than the one before. How long it is, is left to chance: otherwise, those who were in
/// each other's way would all try again at the same moment.
///
/// This is the "full jitter" of "Exponential Backoff And Jitter" in the AWS Architecture Blog.
async fn wait(attempt: u32) {
    let most = FIRST_WAIT.saturating_mul(1 << attempt.min(16)).min(MAX_WAIT);
    // The standard library has no other random numbers. Each of these states has its own.
    let chance = RandomState::new().hash_one(attempt) % 1024;
    sleep(most.mul_f64(chance as f64 / 1024.0)).await;
}

fn busy() -> CatalogError {
    let message = "others kept changing the same things in the catalog; try again";
    CatalogError::new(CatalogErrorKind::Busy, message)
}

/// The same when it was the tables that others kept changing, which only Aurora DSQL minds.
fn busy_tables() -> CatalogError {
    let message = "others kept changing tables in the database of the catalog; try again";
    CatalogError::new(CatalogErrorKind::Busy, message)
}

fn not_found(id: ItemId) -> CatalogError {
    CatalogError::new(CatalogErrorKind::NotFound, format!("there is no item {id}"))
}

impl PostgresCatalog {
    async fn fetch_all<'a>(
        &self,
        query: sqlx::query::Query<'a, sqlx::Postgres, sqlx::postgres::PgArguments>,
    ) -> std::result::Result<Vec<PgRow>, Failure> {
        Ok(query.fetch_all(&self.pool).await?)
    }

    async fn read_item(&self, id: ItemId) -> std::result::Result<Option<Item>, Failure> {
        let select = self.sql.text(&format!("SELECT {ITEM} FROM @.items WHERE id = $1"));
        let row = sqlx::query(select).bind(id.0).fetch_optional(&self.pool).await?;
        row.map(|row| item(&row, 0)).transpose()
    }

    async fn read_children(&self, folder: ItemId) -> std::result::Result<Vec<Item>, Failure> {
        // The folder comes with what is in it, so that both are as they were at one time.
        let select = self.sql.text(&format!(
            "SELECT {ITEM}, name_key FROM @.items
            WHERE id = $1 OR (parent = $1 AND name_key IS NOT NULL)"
        ));
        let rows = self.fetch_all(sqlx::query(select).bind(folder.0)).await?;
        let mut children = Vec::with_capacity(rows.len());
        let mut found = None;
        for row in &rows {
            let item = item(row, 0)?;
            if item.id == folder {
                found = Some(item);
            } else {
                children.push((row.try_get::<String, _>(6)?, item));
            }
        }
        match found {
            Some(Item { kind: ItemKind::Folder, .. }) => {}
            Some(item) => {
                let message = format!("{:?} is not a folder", item.name);
                return Err(CatalogError::new(CatalogErrorKind::NotAFolder, message).into());
            }
            None => return Err(not_found(folder).into()),
        }
        // Here, as the order of texts in a database depends on how it was set up.
        children.sort_unstable_by(|(one, _), (other, _)| one.cmp(other));
        Ok(children.into_iter().map(|(_, item)| item).collect())
    }

    async fn read_path(&self, id: ItemId) -> std::result::Result<Vec<Node>, Failure> {
        let select = self.sql.text(&format!(
            "{UP} SELECT up.id, up.kind, up.parent, up.name, up.in_trash, up.inherits, up.step,
                g.principal_kind, g.issuer, g.principal, g.below, g.folder, g.role, g.project
            FROM up LEFT JOIN @.grants g ON g.item = up.id ORDER BY up.step"
        ));
        let rows = self.fetch_all(sqlx::query(select).bind(id.0).bind(MAX_STEPS)).await?;
        let mut path: Vec<Node> = Vec::new();
        for row in &rows {
            let item = item(row, 0)?;
            if path.last().is_none_or(|node| node.item.id != item.id) {
                path.push(Node { item, grants: Vec::new() });
            }
            if let (Some(grant), Some(node)) = (grant(row, 7)?, path.last_mut()) {
                node.grants.push(grant);
            }
        }
        match path.last() {
            None => Err(not_found(id).into()),
            Some(Node { item: Item { parent: None, .. }, .. }) => Ok(path),
            // Nobody gets access through folders that could not all be looked at.
            Some(_) => {
                Err(columns::damaged(format!("the folders that {id} is in do not end at the root")))
            }
        }
    }

    async fn read_shared(
        &self,
        principals: &[Principal],
    ) -> std::result::Result<Vec<(ItemId, Grant)>, Failure> {
        let (mut kinds, mut issuers, mut ids) = (Vec::new(), Vec::new(), Vec::new());
        for (at, principal) in principals.iter().enumerate() {
            // One that was given before would find its grants again.
            if principals[..at].contains(principal) {
                continue;
            }
            // A group that no grant can be for has none.
            if let Ok((kind, issuer, id)) = principal_columns(principal) {
                kinds.push(kind);
                issuers.push(issuer.to_owned());
                ids.push(id.into_owned());
            }
        }
        let select = self.sql.text(&format!(
            "SELECT g.item, {GRANT} FROM @.grants g
            JOIN unnest($1::smallint[], $2::text[], $3::text[]) AS p (p_kind, p_issuer, p_id)
            ON g.principal_kind = p_kind AND g.issuer = p_issuer AND g.principal = p_id"
        ));
        let rows = self.fetch_all(sqlx::query(select).bind(kinds).bind(issuers).bind(ids)).await?;
        let shared = rows.iter().map(|row| {
            let grant = grant(row, 1)?.ok_or_else(|| columns::damaged("a grant without a kind"))?;
            Ok((ItemId(row.try_get(0)?), grant))
        });
        shared.collect()
    }

    /// The users, in the order of their IDs: all of them, the one with an ID, or those with an
    /// address.
    async fn read_users(&self, only: Only<'_>) -> std::result::Result<Vec<User>, Failure> {
        let select = |columns: &str, table: &str, id: &str| {
            let only = match only {
                Only::All => String::new(),
                Only::Id(_) => format!("WHERE {id} = $1"),
                Only::Address(_) => {
                    format!("WHERE {id} IN (SELECT id FROM @.users WHERE address_key = $1)")
                }
            };
            self.sql.text(&format!("SELECT {columns} FROM @.{table} {only}"))
        };
        // In one transaction, so that all three are as they were at one time.
        let mut transaction = self.pool.begin_with(BEGIN).await?;
        let mut rows = Vec::new();
        for (columns, table, id) in [
            (
                "id, name, address, signed_in, signed_in_with, groups_known, blocked_since",
                "users",
                "id",
            ),
            ("user_id, issuer, subject", "identities", "user_id"),
            ("user_id, name", "user_groups", "user_id"),
        ] {
            let query = sqlx::query(select(columns, table, id));
            let query = match only {
                Only::All => query,
                Only::Id(UserId(id)) => query.bind(id),
                Only::Address(key) => query.bind(key),
            };
            rows.push(query.fetch_all(&mut *transaction).await?);
        }
        transaction.commit().await?;

        let mut users = BTreeMap::new();
        for row in &rows[0] {
            let signed_in: OffsetDateTime = row.try_get(3)?;
            let blocked_since: Option<OffsetDateTime> = row.try_get(6)?;
            let user = User {
                id: UserId(row.try_get(0)?),
                identities: Vec::new(),
                name: row.try_get(1)?,
                address: row.try_get(2)?,
                signed_in: signed_in.into(),
                signed_in_with: row.try_get(4)?,
                groups: row.try_get::<bool, _>(5)?.then(Vec::new),
                blocked_since: blocked_since.map(SystemTime::from),
            };
            users.insert(user.id, user);
        }
        // A row without its user is left out.
        for row in &rows[1] {
            if let Some(user) = users.get_mut(&UserId(row.try_get::<Uuid, _>(0)?)) {
                let identity = Identity { issuer: row.try_get(1)?, subject: row.try_get(2)? };
                user.identities.push(identity);
            }
        }
        for row in &rows[2] {
            let user = users.get_mut(&UserId(row.try_get::<Uuid, _>(0)?));
            if let Some(groups) = user.and_then(|user| user.groups.as_mut()) {
                groups.push(row.try_get(1)?);
            }
        }
        // Here, as the order of texts in a database depends on how it was set up.
        for user in users.values_mut() {
            user.identities.sort();
            if let Some(groups) = &mut user.groups {
                groups.sort();
            }
        }
        Ok(users.into_values().collect())
    }

    /// The user who has an identity.
    async fn read_user_of(&self, identity: &Identity) -> std::result::Result<User, Failure> {
        let select =
            self.sql.text("SELECT user_id FROM @.identities WHERE issuer = $1 AND subject = $2");
        let select = sqlx::query(select).bind(&identity.issuer).bind(&identity.subject);
        let gone = || columns::damaged("a user who has signed in and cannot be found");
        let row = select.fetch_optional(&self.pool).await?.ok_or_else(gone)?;
        let users = self.read_users(Only::Id(UserId(row.try_get(0)?))).await?;
        users.into_iter().next().ok_or_else(gone)
    }

    async fn read_changes(&self, item: ItemId) -> std::result::Result<Vec<Recorded>, Failure> {
        let select = self
            .sql
            .text(&format!("SELECT {RECORDED} FROM @.changes WHERE item = $1 ORDER BY at, id"));
        let rows = self.fetch_all(sqlx::query(select).bind(item.0)).await?;
        rows.iter().map(recorded).collect()
    }
}

impl Catalog for PostgresCatalog {
    fn item(&self, id: ItemId) -> BoxFuture<'_, Result<Option<Item>>> {
        Box::pin(async move { Ok(self.read(|| self.read_item(id)).await?) })
    }

    fn children(&self, folder: ItemId) -> BoxFuture<'_, Result<Vec<Item>>> {
        Box::pin(async move { Ok(self.read(|| self.read_children(folder)).await?) })
    }

    fn path(&self, id: ItemId) -> BoxFuture<'_, Result<Vec<Node>>> {
        Box::pin(async move { Ok(self.read(|| self.read_path(id)).await?) })
    }

    fn shared_with<'a>(
        &'a self,
        principals: &'a [Principal],
    ) -> BoxFuture<'a, Result<Vec<(ItemId, Grant)>>> {
        Box::pin(async move { Ok(self.read(|| self.read_shared(principals)).await?) })
    }

    fn create<'a>(&'a self, item: &'a NewItem) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let key = name_key(&item.name)?;
            self.change(Op::Create(item, &key)).await
        })
    }

    fn rename<'a>(&'a self, id: ItemId, name: &'a str) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let key = name_key(name)?;
            self.change(Op::Rename { id, name, key: &key }).await
        })
    }

    fn move_to(&self, id: ItemId, folder: ItemId) -> BoxFuture<'_, Result<()>> {
        Box::pin(self.change(Op::Move { id, folder }))
    }

    fn trash(&self, id: ItemId) -> BoxFuture<'_, Result<()>> {
        Box::pin(self.change(Op::Trash(id)))
    }

    fn restore(&self, id: ItemId) -> BoxFuture<'_, Result<()>> {
        Box::pin(self.change(Op::Restore(id)))
    }

    fn set_inherits<'a>(
        &'a self,
        id: ItemId,
        inherits: bool,
        change: &'a Change,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.change(Op::SetInherits(id, inherits, change)))
    }

    fn grant<'a>(
        &'a self,
        item: ItemId,
        grant: &'a Grant,
        change: &'a Change,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.change(Op::Grant(item, grant, change)))
    }

    fn revoke<'a>(
        &'a self,
        item: ItemId,
        principal: &'a Principal,
        below: bool,
        change: &'a Change,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.change(Op::Revoke { item, principal, below, change }))
    }

    fn changes(&self, item: ItemId) -> BoxFuture<'_, Result<Vec<Recorded>>> {
        Box::pin(async move { Ok(self.read(|| self.read_changes(item)).await?) })
    }

    fn sign_in<'a>(&'a self, sign_in: &'a SignIn) -> BoxFuture<'a, Result<User>> {
        Box::pin(async move {
            let kept = sign_in.kept()?;
            self.change(Op::SignIn(&kept)).await?;
            Ok(self.read(|| self.read_user_of(&kept.identity)).await?)
        })
    }

    fn user(&self, id: UserId) -> BoxFuture<'_, Result<Option<User>>> {
        Box::pin(async move {
            let users = self.read(|| self.read_users(Only::Id(id))).await?;
            Ok(users.into_iter().next())
        })
    }

    fn users(&self) -> BoxFuture<'_, Result<Vec<User>>> {
        Box::pin(async move { Ok(self.read(|| self.read_users(Only::All)).await?) })
    }

    fn users_with_address<'a>(&'a self, address: &'a str) -> BoxFuture<'a, Result<Vec<User>>> {
        Box::pin(async move {
            let key = address_key(address);
            Ok(self.read(|| self.read_users(Only::Address(&key))).await?)
        })
    }

    fn set_blocked(&self, id: UserId, since: Option<SystemTime>) -> BoxFuture<'_, Result<()>> {
        Box::pin(self.change(Op::SetBlocked(id, since)))
    }
}
