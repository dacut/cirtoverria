//! The changes to the catalog. Each is carried out in a transaction of its own.
//!
//! Two transactions can each check something that the other is about to change, and then both
//! succeed. So changes that must not both be made write to the same row, even if there is nothing
//! to change in it. The database then refuses one of the two, which is tried again and sees what
//! the other did:
//!
//! - Every move writes to the row of the root. Two folders cannot be moved into each other.
//! - What puts something into a folder writes to the row of the folder, and so does putting the
//!   folder in the trash. Nothing ends up in a folder that is gone.
//! - Every change to the grants of an item, or to whether it inherits, writes to the row of the
//!   item. Two users who each check that the other is still an Admin cannot both remove the other.
//!
//! Two items in a folder cannot get the same name because of a unique key. For the same reason,
//! two who sign in for the first time with the same identity, at the same time, become one user:
//! the database refuses the second, which then finds the user that the first made.

use {
    crate::{
        Failure, Sql,
        columns::{
            self, GRANT, ITEM, actions_number, actor_columns, bundle_number, changed_columns, item,
            kind_number, principal_columns,
        },
        schema,
    },
    cva_access::{Grant, Principal, UserId},
    cva_catalog::{
        CatalogError, CatalogErrorKind, Change, Changed, Item, ItemId, ItemKind, MAX_DEPTH,
        NewItem, SignIn, address_key, check_time, name_key,
    },
    sqlx::{PgConnection, Row as _, types::time::OffsetDateTime},
    std::time::SystemTime,
    uuid::Uuid,
};

/// How many folders are looked at on the way to the root or down from an item, at most.
///
/// This is more than [`MAX_DEPTH`]. Something can be created in a folder while that is moved
/// further down, and each only looks at the folders as they were before. The item is then in more
/// folders than it should be, but in fewer than twice as many.
pub(crate) const MAX_STEPS: i32 = 2 * MAX_DEPTH as i32;

/// The start of a query for an item and the folders that it is in, up to the root. `$1` is the
/// item, and `$2` is [`MAX_STEPS`].
pub(crate) const UP: &str = "WITH RECURSIVE up AS (
        SELECT i.id, i.kind, i.parent, i.name, i.name_key IS NULL AS in_trash, i.inherits,
            0 AS step
        FROM @.items i WHERE i.id = $1
    UNION ALL
        SELECT i.id, i.kind, i.parent, i.name, i.name_key IS NULL, i.inherits, up.step + 1
        FROM @.items i JOIN up ON i.id = up.parent WHERE up.step < $2
    )";

/// A change to the catalog.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Op<'a> {
    /// The item, and the key of its name.
    Create(&'a NewItem, &'a str),
    Rename {
        id: ItemId,
        name: &'a str,
        key: &'a str,
    },
    Move {
        id: ItemId,
        folder: ItemId,
    },
    Trash(ItemId),
    Restore(ItemId),
    SetInherits(ItemId, bool, &'a Change),
    Grant(ItemId, &'a Grant, &'a Change),
    Revoke {
        item: ItemId,
        principal: &'a Principal,
        below: bool,
        change: &'a Change,
    },

    /// Somebody signed in. This is what a catalog [keeps](SignIn::kept) of it.
    SignIn(&'a SignIn),
    SetBlocked(UserId, Option<SystemTime>),

    /// The tables were brought to this version.
    Updated(i32),
}

fn refused(kind: CatalogErrorKind, message: impl Into<String>) -> Failure {
    Failure::Refused(CatalogError::new(kind, message))
}

fn not_found(id: ItemId) -> Failure {
    refused(CatalogErrorKind::NotFound, format!("there is no item {id}"))
}

/// Makes a change in the transaction that `connection` has open, which is then to be committed.
pub(crate) async fn run(
    connection: &mut PgConnection,
    sql: &Sql,
    op: Op<'_>,
) -> Result<(), Failure> {
    match op {
        Op::Create(new, key) => create(connection, sql, new, key).await,
        Op::Rename { id, name, key } => rename(connection, sql, id, name, key).await,
        Op::Move { id, folder } => move_to(connection, sql, id, folder).await,
        Op::Trash(id) => trash(connection, sql, id).await,
        Op::Restore(id) => restore(connection, sql, id).await,
        Op::SetInherits(id, inherits, change) => {
            set_inherits(connection, sql, id, inherits, change).await
        }
        Op::Grant(id, new, change) => grant(connection, sql, id, new, change).await,
        Op::Revoke { item, principal, below, change } => {
            revoke(connection, sql, item, principal, below, change).await
        }
        Op::SignIn(new) => sign_in(connection, sql, new).await,
        Op::SetBlocked(id, since) => set_blocked(connection, sql, id, since).await,
        Op::Updated(version) => updated(connection, sql, version).await,
    }
}

/// Makes the root if there is none, and notes the version of the tables.
async fn updated(connection: &mut PgConnection, sql: &Sql, version: i32) -> Result<(), Failure> {
    let root = sqlx::query(sql.text(schema::ROOT)).bind(ItemId::ROOT.0);
    root.execute(&mut *connection).await?;
    let insert = sql.text("INSERT INTO @.versions (version) VALUES ($1) ON CONFLICT DO NOTHING");
    sqlx::query(insert).bind(version).execute(connection).await?;
    Ok(())
}

/// The item as this transaction sees it.
async fn get(
    connection: &mut PgConnection,
    sql: &Sql,
    id: ItemId,
) -> Result<Option<Item>, Failure> {
    let select = sql.text(&format!("SELECT {ITEM} FROM @.items WHERE id = $1"));
    let row = sqlx::query(select).bind(id.0).fetch_optional(connection).await?;
    row.map(|row| item(&row, 0)).transpose()
}

async fn existing(connection: &mut PgConnection, sql: &Sql, id: ItemId) -> Result<Item, Failure> {
    get(connection, sql, id).await?.ok_or_else(|| not_found(id))
}

/// Writes to the row of an item, so that this transaction is not carried out together with another
/// that does so. Gives whether there is such an item.
async fn touch(connection: &mut PgConnection, sql: &Sql, id: ItemId) -> Result<bool, Failure> {
    let update = sql.text("UPDATE @.items SET writes = writes + 1 WHERE id = $1");
    Ok(sqlx::query(update).bind(id.0).execute(connection).await?.rows_affected() > 0)
}

/// The same for a folder that something is put into. Fails if there is no such folder, or if it is
/// in the trash.
async fn open_folder(connection: &mut PgConnection, sql: &Sql, id: ItemId) -> Result<(), Failure> {
    let update = sql.text(
        "UPDATE @.items SET writes = writes + 1
        WHERE id = $1 AND kind = 0 AND name_key IS NOT NULL",
    );
    if sqlx::query(update).bind(id.0).execute(&mut *connection).await?.rows_affected() > 0 {
        return Ok(());
    }
    let folder = existing(connection, sql, id).await?;
    Err(if folder.kind != ItemKind::Folder {
        refused(CatalogErrorKind::NotAFolder, format!("{:?} is not a folder", folder.name))
    } else {
        refused(CatalogErrorKind::InTrash, format!("the folder {:?} is in the trash", folder.name))
    })
}

/// The IDs of an item and of the folders that it is in, up to the root.
async fn way_up(
    connection: &mut PgConnection,
    sql: &Sql,
    id: ItemId,
) -> Result<Vec<ItemId>, Failure> {
    let select = sql.text(&format!("{UP} SELECT id, parent FROM up ORDER BY step"));
    let rows = sqlx::query(select).bind(id.0).bind(MAX_STEPS).fetch_all(connection).await?;
    let ids = rows.iter().map(|row| row.try_get(0).map(ItemId));
    let ids: Vec<ItemId> = ids.collect::<Result<_, _>>()?;
    let ends_at_root = match rows.last() {
        Some(last) => last.try_get::<Option<Uuid>, _>(1)?.is_none(),
        None => return Err(not_found(id)),
    };
    if ends_at_root { Ok(ids) } else { Err(too_deep()) }
}

fn too_deep() -> Failure {
    let message = format!("nothing can be in more than {MAX_DEPTH} folders");
    refused(CatalogErrorKind::TooDeep, message)
}

/// How many levels there are below an item: 0 if nothing is in it.
async fn height(connection: &mut PgConnection, sql: &Sql, id: ItemId) -> Result<usize, Failure> {
    let select = sql.text(
        "WITH RECURSIVE down AS (
            SELECT i.id, 0 AS level FROM @.items i WHERE i.id = $1
        UNION ALL
            SELECT i.id, down.level + 1
            FROM @.items i JOIN down ON i.parent = down.id WHERE down.level < $2
        )
        SELECT max(level) FROM down",
    );
    let row = sqlx::query(select).bind(id.0).bind(MAX_STEPS).fetch_one(connection).await?;
    Ok(usize::try_from(row.try_get::<Option<i32>, _>(0)?.unwrap_or(0)).unwrap_or(usize::MAX))
}

async fn create(
    connection: &mut PgConnection,
    sql: &Sql,
    new: &NewItem,
    key: &str,
) -> Result<(), Failure> {
    open_folder(connection, sql, new.parent).await?;
    // The folders that the new item is in.
    if way_up(connection, sql, new.parent).await?.len() > MAX_DEPTH {
        return Err(too_deep());
    }
    let insert = sql.text(
        "INSERT INTO @.items (id, kind, parent, name, name_key, inherits, writes)
        VALUES ($1, $2, $3, $4, $5, true, 0)",
    );
    let insert = sqlx::query(insert).bind(new.id.0).bind(kind_number(new.kind));
    insert.bind(new.parent.0).bind(&new.name).bind(key).execute(connection).await?;
    Ok(())
}

async fn rename(
    connection: &mut PgConnection,
    sql: &Sql,
    id: ItemId,
    name: &str,
    key: &str,
) -> Result<(), Failure> {
    let update = sql.text(
        "UPDATE @.items SET name = $2, name_key = $3, writes = writes + 1
        WHERE id = $1 AND name_key IS NOT NULL AND parent IS NOT NULL",
    );
    let update = sqlx::query(update).bind(id.0).bind(name).bind(key);
    if update.execute(&mut *connection).await?.rows_affected() > 0 {
        return Ok(());
    }
    let item = existing(connection, sql, id).await?;
    Err(if item.parent.is_none() {
        refused(CatalogErrorKind::Root, "the root has no name")
    } else {
        refused(CatalogErrorKind::InTrash, format!("{:?} is in the trash", item.name))
    })
}

async fn move_to(
    connection: &mut PgConnection,
    sql: &Sql,
    id: ItemId,
    folder: ItemId,
) -> Result<(), Failure> {
    if id == ItemId::ROOT {
        return Err(refused(CatalogErrorKind::Root, "the root cannot be moved"));
    }
    // One move at a time. Otherwise, each of two could put a folder into what the other is
    // putting into it.
    touch(connection, sql, ItemId::ROOT).await?;
    let item = existing(connection, sql, id).await?;
    if item.in_trash {
        let message = format!("{:?} is in the trash", item.name);
        return Err(refused(CatalogErrorKind::InTrash, message));
    }
    if item.parent == Some(folder) {
        return Ok(());
    }
    open_folder(connection, sql, folder).await?;
    let above = way_up(connection, sql, folder).await?;
    if above.contains(&id) {
        let message = format!("the folder {:?} cannot be moved into itself", item.name);
        return Err(refused(CatalogErrorKind::Inside, message));
    }
    if above.len() + height(connection, sql, id).await? > MAX_DEPTH {
        return Err(too_deep());
    }
    let update = sql.text("UPDATE @.items SET parent = $2, writes = writes + 1 WHERE id = $1");
    sqlx::query(update).bind(id.0).bind(folder.0).execute(connection).await?;
    Ok(())
}

async fn trash(connection: &mut PgConnection, sql: &Sql, id: ItemId) -> Result<(), Failure> {
    let item = existing(connection, sql, id).await?;
    if item.parent.is_none() {
        return Err(refused(CatalogErrorKind::Root, "the root cannot be put in the trash"));
    }
    if item.in_trash {
        let message = format!("{:?} is in the trash already", item.name);
        return Err(refused(CatalogErrorKind::InTrash, message));
    }
    if item.kind == ItemKind::Folder {
        let select =
            sql.text("SELECT 1 FROM @.items WHERE parent = $1 AND name_key IS NOT NULL LIMIT 1");
        if sqlx::query(select).bind(id.0).fetch_optional(&mut *connection).await?.is_some() {
            let message = format!("the folder {:?} is not empty", item.name);
            return Err(refused(CatalogErrorKind::NotEmpty, message));
        }
    }
    let update = sql.text("UPDATE @.items SET name_key = NULL, writes = writes + 1 WHERE id = $1");
    sqlx::query(update).bind(id.0).execute(connection).await?;
    Ok(())
}

async fn restore(connection: &mut PgConnection, sql: &Sql, id: ItemId) -> Result<(), Failure> {
    let item = existing(connection, sql, id).await?;
    let Some(parent) = item.parent.filter(|_| item.in_trash) else {
        let message = format!("{:?} is not in the trash", item.name);
        return Err(refused(CatalogErrorKind::NotInTrash, message));
    };
    open_folder(connection, sql, parent).await?;
    let key = name_key(&item.name)?;
    let update = sql.text("UPDATE @.items SET name_key = $2, writes = writes + 1 WHERE id = $1");
    sqlx::query(update).bind(id.0).bind(key).execute(connection).await?;
    Ok(())
}

async fn set_inherits(
    connection: &mut PgConnection,
    sql: &Sql,
    id: ItemId,
    inherits: bool,
    change: &Change,
) -> Result<(), Failure> {
    if id == ItemId::ROOT {
        return Err(refused(CatalogErrorKind::Root, "the root has nothing to inherit"));
    }
    let item = existing(connection, sql, id).await?;
    let update = sql.text("UPDATE @.items SET inherits = $2, writes = writes + 1 WHERE id = $1");
    sqlx::query(update).bind(id.0).bind(inherits).execute(&mut *connection).await?;
    if item.inherits != inherits {
        record(connection, sql, id, change, &Changed::Inherits(inherits)).await?;
    }
    Ok(())
}

async fn grant(
    connection: &mut PgConnection,
    sql: &Sql,
    id: ItemId,
    new: &Grant,
    change: &Change,
) -> Result<(), Failure> {
    let (kind, issuer, principal) = principal_columns(&new.principal)?;
    if !touch(connection, sql, id).await? {
        return Err(not_found(id));
    }
    let insert = sql.text(
        "INSERT INTO @.grants
            (item, principal_kind, issuer, principal, below, folder, role, project)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
        ON CONFLICT (item, principal_kind, issuer, principal, below)
        DO UPDATE SET folder = EXCLUDED.folder, role = EXCLUDED.role, project = EXCLUDED.project",
    );
    let insert = sqlx::query(insert).bind(id.0).bind(kind).bind(issuer).bind(&*principal);
    let insert = insert.bind(new.below).bind(actions_number(new.actions, ItemKind::Folder));
    let insert = insert.bind(bundle_number(new.bundle));
    let insert = insert.bind(actions_number(new.actions, ItemKind::Project));
    insert.execute(&mut *connection).await?;
    record(connection, sql, id, change, &Changed::Granted(new.clone())).await
}

async fn revoke(
    connection: &mut PgConnection,
    sql: &Sql,
    id: ItemId,
    principal: &Principal,
    below: bool,
    change: &Change,
) -> Result<(), Failure> {
    let (kind, issuer, name) = principal_columns(principal)?;
    if !touch(connection, sql, id).await? {
        return Err(not_found(id));
    }
    let delete = sql.text(&format!(
        "DELETE FROM @.grants
        WHERE item = $1 AND principal_kind = $2 AND issuer = $3 AND principal = $4 AND below = $5
        RETURNING {}",
        GRANT
    ));
    let delete = sqlx::query(delete).bind(id.0).bind(kind).bind(issuer).bind(&*name).bind(below);
    let Some(row) = delete.fetch_optional(&mut *connection).await? else {
        return Err(refused(CatalogErrorKind::NotFound, "there is no such grant"));
    };
    let Some(revoked) = columns::grant(&row, 0)? else {
        return Err(columns::damaged("a grant without a principal"));
    };
    record(connection, sql, id, change, &Changed::Revoked(revoked)).await
}

/// Adds to the record of changes.
async fn record(
    connection: &mut PgConnection,
    sql: &Sql,
    item: ItemId,
    change: &Change,
    what: &Changed,
) -> Result<(), Failure> {
    let (what, about) = changed_columns(what);
    let (actor_kind, actor) = actor_columns(change.by);
    let principal = about.map(|grant| principal_columns(&grant.principal)).transpose()?;
    let insert = sql.text(
        "INSERT INTO @.changes (id, item, at, actor_kind, actor, reason, what, principal_kind,
            issuer, principal, below, folder, role, project)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
    );
    let insert = sqlx::query(insert).bind(change.id).bind(item.0);
    let insert = insert.bind(OffsetDateTime::from(change.at)).bind(actor_kind).bind(actor);
    let insert = insert.bind(change.reason.as_deref()).bind(what);
    let insert = insert.bind(principal.as_ref().map(|(kind, ..)| *kind));
    let insert = insert.bind(principal.as_ref().map(|(_, issuer, _)| *issuer));
    let insert = insert.bind(principal.as_ref().map(|(.., id)| &**id));
    let insert = insert.bind(about.map(|grant| grant.below));
    let insert = insert.bind(about.map(|grant| actions_number(grant.actions, ItemKind::Folder)));
    let insert = insert.bind(about.and_then(|grant| bundle_number(grant.bundle)));
    let insert = insert.bind(about.map(|grant| actions_number(grant.actions, ItemKind::Project)));
    insert.execute(connection).await?;
    Ok(())
}

/// Notes that somebody signed in: as the user who has the identity, or as a new one.
async fn sign_in(connection: &mut PgConnection, sql: &Sql, new: &SignIn) -> Result<(), Failure> {
    let SignIn { new_id, identity, name, address, at, groups } = new;
    let select = sql.text("SELECT user_id FROM @.identities WHERE issuer = $1 AND subject = $2");
    let select = sqlx::query(select).bind(&identity.issuer).bind(&identity.subject);
    let known = select.fetch_optional(&mut *connection).await?;
    let id: Uuid = match &known {
        Some(row) => row.try_get(0)?,
        None => new_id.0,
    };
    // For a user who is known, this only counts if no later session of theirs does.
    //
    // If somebody else has just made a user for this identity, or with this ID, the database
    // refuses this here or when it is committed, and it is tried again. Without `ON CONFLICT`,
    // PostgreSQL would say that there is such a row already, which is not a reason to try again.
    // The same session can be noted twice at the same time, with the same new ID.
    check_time(*at)?;
    let write = sql.text(if known.is_some() {
        "UPDATE @.users SET name = $2, address = $3, address_key = $4, signed_in = $5,
            signed_in_with = $6, groups_known = $7
        WHERE id = $1 AND signed_in <= $5"
    } else {
        "INSERT INTO @.users
            (id, name, address, address_key, signed_in, signed_in_with, groups_known)
        VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT (id) DO NOTHING"
    });
    let write = sqlx::query(write).bind(id).bind(name.as_deref()).bind(address.as_deref());
    let write = write.bind(address.as_deref().map(address_key)).bind(OffsetDateTime::from(*at));
    let write = write.bind(&identity.issuer).bind(groups.is_some());
    if write.execute(&mut *connection).await?.rows_affected() == 0 {
        return match known {
            Some(_) => Ok(()),
            // Another user, whom this transaction can see, has the ID.
            None => Err(refused(CatalogErrorKind::IdTaken, "there is a user with this ID already")),
        };
    }
    if known.is_none() {
        let insert = sql.text(
            "INSERT INTO @.identities (issuer, subject, user_id) VALUES ($1, $2, $3)
            ON CONFLICT (issuer, subject) DO NOTHING",
        );
        let insert = sqlx::query(insert).bind(&identity.issuer).bind(&identity.subject).bind(id);
        if insert.execute(&mut *connection).await?.rows_affected() == 0 {
            return Err(columns::damaged("an identity that is there and cannot be found"));
        }
    }

    // Most of the time, the groups are those of the session before, and nothing is written.
    let select = sql.text("SELECT name FROM @.user_groups WHERE user_id = $1");
    let rows = sqlx::query(select).bind(id).fetch_all(&mut *connection).await?;
    let mut before = rows.iter().map(|row| row.try_get(0)).collect::<Result<Vec<String>, _>>()?;
    before.sort();
    let now = groups.as_deref().unwrap_or_default();
    if before != now {
        let delete = sql.text("DELETE FROM @.user_groups WHERE user_id = $1");
        sqlx::query(delete).bind(id).execute(&mut *connection).await?;
        let insert = sql.text(
            "INSERT INTO @.user_groups (user_id, name)
            SELECT $1, g.name FROM unnest($2::text[]) AS g (name)",
        );
        sqlx::query(insert).bind(id).bind(now).execute(connection).await?;
    }
    Ok(())
}

async fn set_blocked(
    connection: &mut PgConnection,
    sql: &Sql,
    id: UserId,
    since: Option<SystemTime>,
) -> Result<(), Failure> {
    since.map_or(Ok(()), check_time)?;
    // Whoever is blocked already stays so since then.
    let update = sql.text(
        "UPDATE @.users SET blocked_since = CASE WHEN $2::timestamptz IS NULL THEN NULL
            ELSE coalesce(blocked_since, $2) END
        WHERE id = $1",
    );
    let update = sqlx::query(update).bind(id.0).bind(since.map(OffsetDateTime::from));
    if update.execute(connection).await?.rows_affected() == 0 {
        return Err(refused(CatalogErrorKind::NotFound, format!("there is no user {id}")));
    }
    Ok(())
}
