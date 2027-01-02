//! The catalog of a shared server: its folders, its projects, who was granted what on them, and
//! who has signed in.
//!
//! [`Catalog`] is the interface. It is asynchronous but needs no particular runtime.
//! `cva-catalog-postgres` has the one for PostgreSQL, and [`MemoryCatalog`] is for tests.
//! `docs/permissions.md` has the plan that this is a part of.
//!
//! The storage only has what is in projects. Where a project is, what it is called, and who can
//! use it are here, so a project can be renamed and moved without touching its files.
//!
//! # Items
//!
//! Folders and projects are [items](Item). Each has a random [ID](ItemId), which never changes, and
//! all but the [root](ItemId::ROOT) are in a folder. The root is a folder like any other, but
//! cannot be renamed, moved, or put in the trash.
//!
//! Folders are at most [`MAX_DEPTH`] deep. No two items in a folder have the same name, whichever
//! kind they are, and names that only differ in case or in how a letter is encoded are the same
//! ([`name_key`]). An item in the trash keeps its place, but gives up its name, so that another can
//! have it.
//!
//! # Users
//!
//! A catalog cannot list who could sign in, but it remembers who has: each [`User`] with an
//! [ID](UserId) of our own, what login servers know them by ([`Identity`]), and what the login
//! server said when their latest session began. The server tells it with
//! [`sign_in`](Catalog::sign_in).
//!
//! # What a catalog does not do
//!
//! It keeps [grants](Grant), and does not ask whether whoever makes a change is allowed to. That is
//! for `cva-access` and the server. It also takes the IDs of new items and users and the times
//! of changes from its caller. And it believes what it is told about who signed in: checking that
//! is for `cva-identity`.
//!
//! # Changes at the same time
//!
//! Each change is made as a whole or not at all. Two that do not go together, such as moving two
//! folders into each other, are never both made, whoever makes them and from wherever. One of them
//! then sees what the other did, and fails for that reason.

mod memory;
mod name;
mod users;

use {
    cva_access::{Grant, Principal, UserId},
    std::{
        error::Error,
        fmt::{self, Display, Formatter},
        pin::Pin,
        time::SystemTime,
    },
    uuid::Uuid,
};

pub use {
    cva_access::ItemKind,
    memory::MemoryCatalog,
    name::{MAX_NAME_BYTES, name_key},
    users::{
        Identity, MAX_ADDRESS_BYTES, MAX_USER_GROUPS, MAX_USER_NAME_BYTES, SignIn, User,
        address_key, check_time,
    },
};

/// The most folders that anything can be in, one inside the other. With this, a mistake in the
/// data cannot make a check run forever.
pub const MAX_DEPTH: usize = 32;

/// The most bytes in the issuer of a group, and in its ID. A database has both in keys, and Amazon
/// Aurora DSQL allows 1 KiB for all columns of a key together.
pub const MAX_PRINCIPAL_BYTES: usize = 400;

/// Fails if no grant can be for `principal`: a group needs an issuer and an ID of 1 to
/// [`MAX_PRINCIPAL_BYTES`] each, without NUL.
pub fn check_principal(principal: &Principal) -> Result<()> {
    let Principal::Group { issuer, id } = principal else { return Ok(()) };
    let is_valid =
        |text: &str| !text.is_empty() && text.len() <= MAX_PRINCIPAL_BYTES && !text.contains('\0');
    if is_valid(issuer) && is_valid(id) {
        return Ok(());
    }
    let message =
        format!("the issuer and the ID of a group need 1 to {MAX_PRINCIPAL_BYTES} bytes each");
    Err(CatalogError::new(CatalogErrorKind::InvalidPrincipal, message))
}

/// What the methods of [`Catalog`] return, so that it can be used as `dyn Catalog`.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// What tells a folder or project from all others. It is random, stays the same when the item is
/// renamed or moved, and is never used again.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ItemId(pub Uuid);

impl ItemId {
    /// The folder that all others are in.
    pub const ROOT: Self = Self(Uuid::nil());
}

impl Display for ItemId {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// A folder or a project.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Item {
    /// What tells it from others.
    pub id: ItemId,

    /// What it is.
    pub kind: ItemKind,

    /// The folder that it is in. Only the root has none.
    pub parent: Option<ItemId>,

    /// Its name, as it was given. That of the root is empty.
    pub name: String,

    /// Whether the grants on the folders that it is in are for it too.
    pub inherits: bool,

    /// Whether it is in the trash. Its name can then be that of another item in the folder.
    pub in_trash: bool,
}

/// A folder or a project to create.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewItem {
    /// A new random ID.
    pub id: ItemId,

    /// What it is.
    pub kind: ItemKind,

    /// The folder to create it in.
    pub parent: ItemId,

    /// Its name.
    pub name: String,
}

/// An item with the grants on it, as a step on the [way](Catalog::path) to the root.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Node {
    /// The item.
    pub item: Item,

    /// The grants on the item itself, in no particular order.
    pub grants: Vec<Grant>,
}

/// Who changes a grant or a switch, and when. This goes to the record of changes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Change {
    /// A new random ID.
    pub id: Uuid,

    /// When. A catalog may only keep this to the microsecond.
    pub at: SystemTime,

    /// Who.
    pub by: Actor,

    /// Why, if they had to say so.
    pub reason: Option<String>,
}

/// Who makes a [`Change`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Actor {
    /// A user.
    User(UserId),

    /// Whoever runs the server, with the command for that.
    Command,
}

/// An entry in the record of changes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Recorded {
    /// Who made the change, and when.
    pub change: Change,

    /// The item that it was made to.
    pub item: ItemId,

    /// What it was.
    pub what: Changed,
}

/// What a [recorded](Recorded) change was.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Changed {
    /// This grant was made, or took the place of the one for the same principal.
    Granted(Grant),

    /// This grant was taken away.
    Revoked(Grant),

    /// Whether the item inherits was set to this.
    Inherits(bool),
}

/// Why a catalog could not do something.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CatalogError {
    /// What kind of error it is, for deciding what to do about it.
    pub kind: CatalogErrorKind,

    /// What went wrong, for people. It can have names of items, so it is not for everybody.
    pub message: String,
}

/// The kinds of [`CatalogError`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum CatalogErrorKind {
    /// There is no such item, no such grant, or no such user.
    NotFound,

    /// The item is a project, where only a folder will do.
    NotAFolder,

    /// The item is in the trash, or the folder that it would be in is.
    InTrash,

    /// The item is not in the trash.
    NotInTrash,

    /// The folder has something in it that is not in the trash.
    NotEmpty,

    /// The root cannot be renamed, moved, or put in the trash, and has nothing to inherit.
    Root,

    /// The name is not one that an item can have.
    InvalidName,

    /// Another item in the folder has the name.
    NameTaken,

    /// There is an item, a change, or a user with the ID already.
    IdTaken,

    /// A folder cannot be moved into itself, or into something that is in it.
    Inside,

    /// It would be in more than [`MAX_DEPTH`] folders, or something in it would.
    TooDeep,

    /// The issuer or the ID of a group is empty or too long, or the issuer or the subject of a
    /// user is.
    InvalidPrincipal,

    /// The time is not one that a catalog can keep.
    InvalidTime,

    /// Others kept changing the same things. The same may work later.
    Busy,

    /// The catalog could not be reached or did not answer. The same may work later.
    Unavailable,

    /// Anything else.
    Other,
}

impl CatalogError {
    /// Creates an error.
    pub fn new(kind: CatalogErrorKind, message: impl Into<String>) -> Self {
        Self { kind, message: message.into() }
    }
}

impl Display for CatalogError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Error for CatalogError {}

/// What the methods of [`Catalog`] give.
pub type Result<T> = std::result::Result<T, CatalogError>;

/// Where a shared server keeps its folders, its projects, the grants on them, and its users.
pub trait Catalog: Send + Sync {
    /// The item with this ID, or `Ok(None)` if there is none.
    fn item(&self, id: ItemId) -> BoxFuture<'_, Result<Option<Item>>>;

    /// What is in a folder and not in the trash, in the order of the [keys](name_key) of the
    /// names.
    fn children(&self, folder: ItemId) -> BoxFuture<'_, Result<Vec<Item>>>;

    /// An item, the folder that it is in, and so on up to the root, each with the grants on it.
    /// Which of these count for the item is for `cva-access` to say.
    fn path(&self, id: ItemId) -> BoxFuture<'_, Result<Vec<Node>>>;

    /// The grants for any of `principals`, each with the item that it is on, in no particular
    /// order. Each is there once, also if a principal is given more than once. Items in the trash
    /// are among them.
    fn shared_with<'a>(
        &'a self,
        principals: &'a [Principal],
    ) -> BoxFuture<'a, Result<Vec<(ItemId, Grant)>>>;

    /// Creates a folder or a project, which inherits and has no grants of its own.
    fn create<'a>(&'a self, item: &'a NewItem) -> BoxFuture<'a, Result<()>>;

    /// Gives an item another name. It cannot be in the trash.
    fn rename<'a>(&'a self, id: ItemId, name: &'a str) -> BoxFuture<'a, Result<()>>;

    /// Moves an item to another folder, with all that is in it. Neither can be in the trash. To
    /// move it to where it is does nothing.
    fn move_to(&self, id: ItemId, folder: ItemId) -> BoxFuture<'_, Result<()>>;

    /// Puts an item in the trash. A folder has to be empty but for what is in the trash too.
    fn trash(&self, id: ItemId) -> BoxFuture<'_, Result<()>>;

    /// Takes an item out of the trash, to where it was. That folder cannot be in the trash, and
    /// the name cannot be another's by now.
    fn restore(&self, id: ItemId) -> BoxFuture<'_, Result<()>>;

    /// Sets whether the grants on the folders that an item is in are for it too, and records it.
    fn set_inherits<'a>(
        &'a self,
        id: ItemId,
        inherits: bool,
        change: &'a Change,
    ) -> BoxFuture<'a, Result<()>>;

    /// Makes a grant on an item, in place of the one that its principal may have there with the
    /// same [`below`](Grant::below), and records it.
    fn grant<'a>(
        &'a self,
        item: ItemId,
        grant: &'a Grant,
        change: &'a Change,
    ) -> BoxFuture<'a, Result<()>>;

    /// Takes away the grant that a principal has on an item, and records it.
    fn revoke<'a>(
        &'a self,
        item: ItemId,
        principal: &'a Principal,
        below: bool,
        change: &'a Change,
    ) -> BoxFuture<'a, Result<()>>;

    /// The record of the changes to the grants and the switch of an item, the oldest first.
    fn changes(&self, item: ItemId) -> BoxFuture<'_, Result<Vec<Recorded>>>;

    /// Notes that somebody has signed in, and gives the user that they are.
    ///
    /// Whoever has the [identity](SignIn::identity) is that user. If nobody has, they are a new
    /// one with [`new_id`](SignIn::new_id), also when two ask at the same time. The user gets the
    /// name, the address, and the groups of this session in place of what was known, as far as
    /// a catalog [keeps](SignIn::kept) them. But if a later session of theirs is known already,
    /// nothing changes.
    ///
    /// To do the same again changes nothing, so this can be tried again when the answer was lost.
    /// Somebody who is blocked stays so.
    fn sign_in<'a>(&'a self, sign_in: &'a SignIn) -> BoxFuture<'a, Result<User>>;

    /// The user with this ID, or `Ok(None)` if there is none.
    fn user(&self, id: UserId) -> BoxFuture<'_, Result<Option<User>>>;

    /// Everybody who has signed in, in the order of their IDs.
    fn users(&self) -> BoxFuture<'_, Result<Vec<User>>>;

    /// The users who have this address, in the order of their IDs. Addresses that only differ in
    /// case are the same ([`address_key`]).
    fn users_with_address<'a>(&'a self, address: &'a str) -> BoxFuture<'a, Result<Vec<User>>>;

    /// Blocks a user from `since` on, or no longer with `None`. Whoever is blocked already stays
    /// so since when they were. Fails if the [time](check_time) cannot be kept.
    fn set_blocked(&self, id: UserId, since: Option<SystemTime>) -> BoxFuture<'_, Result<()>>;
}
