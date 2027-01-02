//! A catalog in memory.

use {
    crate::{
        BoxFuture, Catalog, CatalogError, CatalogErrorKind, Change, Changed, Identity, Item,
        ItemId, ItemKind, MAX_DEPTH, NewItem, Node, Recorded, Result, SignIn, User, address_key,
        check_principal, check_time, name_key,
    },
    cva_access::{Grant, Principal, UserId},
    std::{
        collections::{BTreeMap, HashMap, HashSet},
        future::ready,
        sync::{Mutex, MutexGuard, PoisonError},
        time::SystemTime,
    },
    uuid::Uuid,
};

/// A catalog in memory, for tests. It is gone when this is dropped.
///
/// It does what `cva-catalog-postgres` does, whose tests it also has to pass. Each change is made
/// while no other is, so none has to be tried again.
///
/// The work is done when a method is called, and not when what it gives is awaited. And the time
/// of a change is kept as it was given, where PostgreSQL keeps microseconds.
#[derive(Debug)]
pub struct MemoryCatalog(Mutex<State>);

#[derive(Clone, Debug)]
struct State {
    items: HashMap<ItemId, Kept>,

    /// The grants on each item that has any.
    grants: HashMap<ItemId, Vec<Grant>>,

    /// The record of changes, in the order in which they were made.
    changes: Vec<Recorded>,
    change_ids: HashSet<Uuid>,

    /// Who has signed in, and the user that each identity is.
    users: BTreeMap<UserId, User>,
    identities: HashMap<Identity, UserId>,

    /// What every call fails with, if so.
    error: Option<CatalogError>,

    /// Whether the next change that is made is said to have failed.
    loses_answer: bool,
}

#[derive(Clone, Debug)]
struct Kept {
    item: Item,

    /// The [key](name_key) of its name.
    key: String,
}

fn refused<T>(kind: CatalogErrorKind, message: impl Into<String>) -> Result<T> {
    Err(CatalogError::new(kind, message))
}

fn not_found<T>(id: ItemId) -> Result<T> {
    refused(CatalogErrorKind::NotFound, format!("there is no item {id}"))
}

fn no_user(id: UserId) -> CatalogError {
    CatalogError::new(CatalogErrorKind::NotFound, format!("there is no user {id}"))
}

fn too_deep<T>() -> Result<T> {
    let message = format!("nothing can be in more than {MAX_DEPTH} folders");
    refused(CatalogErrorKind::TooDeep, message)
}

impl Default for MemoryCatalog {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryCatalog {
    /// A catalog with nothing but the root.
    pub fn new() -> Self {
        let root = Item {
            id: ItemId::ROOT,
            kind: ItemKind::Folder,
            parent: None,
            name: String::new(),
            inherits: true,
            in_trash: false,
        };
        let items = [(ItemId::ROOT, Kept { item: root, key: String::new() })].into();
        Self(Mutex::new(State {
            items,
            grants: HashMap::new(),
            changes: Vec::new(),
            change_ids: HashSet::new(),
            users: BTreeMap::new(),
            identities: HashMap::new(),
            error: None,
            loses_answer: false,
        }))
    }

    /// Makes every call fail with `error` from now on, as when a database cannot be reached, or
    /// work again with `None`.
    pub fn fail_with(&self, error: Option<CatalogError>) {
        self.state().error = error;
    }

    /// Makes the next change that works fail all the same
    /// ([`Unavailable`](CatalogErrorKind::Unavailable)), with the change made: as when a database
    /// goes away right after it kept the change, and before it said so.
    pub fn lose_answer(&self) {
        self.state().loses_answer = true;
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // A change is made to a copy, which only takes the place of this when it is whole.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Reads something.
    fn read<'a, T: Send + 'a>(
        &self,
        read: impl FnOnce(&State) -> Result<T>,
    ) -> BoxFuture<'a, Result<T>> {
        let state = self.state();
        let result = match &state.error {
            Some(error) => Err(error.clone()),
            None => read(&state),
        };
        Box::pin(ready(result))
    }

    /// Makes a change as a whole, or not at all if it fails.
    fn change<'a>(
        &self,
        change: impl FnOnce(&mut State) -> Result<()>,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(ready(self.changed(change)))
    }

    /// The same, when there is more to do before the answer.
    fn changed(&self, change: impl FnOnce(&mut State) -> Result<()>) -> Result<()> {
        let mut state = self.state();
        if let Some(error) = &state.error {
            return Err(error.clone());
        }
        let mut changed = state.clone();
        let mut result = change(&mut changed);
        if result.is_ok() {
            if changed.loses_answer {
                changed.loses_answer = false;
                result =
                    refused(CatalogErrorKind::Unavailable, "the answer of the catalog was lost");
            }
            *state = changed;
        }
        result
    }
}

impl State {
    fn existing(&self, id: ItemId) -> Result<&Item> {
        self.items.get(&id).map_or_else(|| not_found(id), |kept| Ok(&kept.item))
    }

    /// Fails if there is no such folder, or if it is in the trash, so that nothing can be put
    /// into it.
    fn open_folder(&self, id: ItemId) -> Result<()> {
        let folder = self.existing(id)?;
        if folder.kind != ItemKind::Folder {
            return refused(
                CatalogErrorKind::NotAFolder,
                format!("{:?} is not a folder", folder.name),
            );
        }
        if folder.in_trash {
            let message = format!("the folder {:?} is in the trash", folder.name);
            return refused(CatalogErrorKind::InTrash, message);
        }
        Ok(())
    }

    /// An item and the folders that it is in, up to the root.
    fn way_up(&self, id: ItemId) -> Result<Vec<&Item>> {
        let mut way = vec![self.existing(id)?];
        while let Some(parent) = way.last().and_then(|item| item.parent) {
            // Nothing here makes a loop, but nothing should run forever if something does.
            if way.len() > 2 * MAX_DEPTH {
                return too_deep();
            }
            way.push(self.existing(parent)?);
        }
        Ok(way)
    }

    /// How many levels there are below an item: 0 if nothing is in it.
    fn height(&self, id: ItemId) -> usize {
        let children = self.items.values().filter(|kept| kept.item.parent == Some(id));
        children.map(|kept| 1 + self.height(kept.item.id)).max().unwrap_or(0)
    }

    /// Fails if another item in `folder` that is not in the trash has a name with this key.
    fn check_name(&self, id: ItemId, folder: ItemId, key: &str) -> Result<()> {
        let is_taken = self.items.values().any(|kept| {
            let item = &kept.item;
            item.id != id && item.parent == Some(folder) && !item.in_trash && kept.key == key
        });
        if is_taken {
            let message = "another item in the folder has this name";
            return refused(CatalogErrorKind::NameTaken, message);
        }
        Ok(())
    }

    fn kept(&mut self, id: ItemId) -> Result<&mut Kept> {
        self.items.get_mut(&id).map_or_else(|| not_found(id), Ok)
    }

    fn record(&mut self, item: ItemId, change: &Change, what: Changed) -> Result<()> {
        if !self.change_ids.insert(change.id) {
            return refused(CatalogErrorKind::IdTaken, "there is something with this ID already");
        }
        self.changes.push(Recorded { change: change.clone(), item, what });
        Ok(())
    }

    fn create(&mut self, new: &NewItem) -> Result<()> {
        let key = name_key(&new.name)?;
        self.open_folder(new.parent)?;
        // The folders that the new item is in.
        if self.way_up(new.parent)?.len() > MAX_DEPTH {
            return too_deep();
        }
        if self.items.contains_key(&new.id) {
            return refused(CatalogErrorKind::IdTaken, "there is something with this ID already");
        }
        self.check_name(new.id, new.parent, &key)?;
        let item = Item {
            id: new.id,
            kind: new.kind,
            parent: Some(new.parent),
            name: new.name.clone(),
            inherits: true,
            in_trash: false,
        };
        self.items.insert(new.id, Kept { item, key });
        Ok(())
    }

    fn rename(&mut self, id: ItemId, name: &str) -> Result<()> {
        let key = name_key(name)?;
        let item = self.existing(id)?;
        let Some(parent) = item.parent else {
            return refused(CatalogErrorKind::Root, "the root has no name");
        };
        if item.in_trash {
            return refused(CatalogErrorKind::InTrash, format!("{:?} is in the trash", item.name));
        }
        self.check_name(id, parent, &key)?;
        let kept = self.kept(id)?;
        (kept.item.name, kept.key) = (name.to_owned(), key);
        Ok(())
    }

    fn move_to(&mut self, id: ItemId, folder: ItemId) -> Result<()> {
        if id == ItemId::ROOT {
            return refused(CatalogErrorKind::Root, "the root cannot be moved");
        }
        let item = self.existing(id)?;
        if item.in_trash {
            return refused(CatalogErrorKind::InTrash, format!("{:?} is in the trash", item.name));
        }
        if item.parent == Some(folder) {
            return Ok(());
        }
        self.open_folder(folder)?;
        let above = self.way_up(folder)?;
        if above.iter().any(|step| step.id == id) {
            let message = format!("the folder {:?} cannot be moved into itself", item.name);
            return refused(CatalogErrorKind::Inside, message);
        }
        if above.len() + self.height(id) > MAX_DEPTH {
            return too_deep();
        }
        let key = self.kept(id)?.key.clone();
        self.check_name(id, folder, &key)?;
        self.kept(id)?.item.parent = Some(folder);
        Ok(())
    }

    fn trash(&mut self, id: ItemId) -> Result<()> {
        let item = self.existing(id)?;
        if item.parent.is_none() {
            return refused(CatalogErrorKind::Root, "the root cannot be put in the trash");
        }
        if item.in_trash {
            let message = format!("{:?} is in the trash already", item.name);
            return refused(CatalogErrorKind::InTrash, message);
        }
        let is_in_it = |kept: &Kept| kept.item.parent == Some(id) && !kept.item.in_trash;
        if self.items.values().any(is_in_it) {
            let message = format!("the folder {:?} is not empty", item.name);
            return refused(CatalogErrorKind::NotEmpty, message);
        }
        self.kept(id)?.item.in_trash = true;
        Ok(())
    }

    fn restore(&mut self, id: ItemId) -> Result<()> {
        let item = self.existing(id)?;
        let Some(parent) = item.parent.filter(|_| item.in_trash) else {
            let message = format!("{:?} is not in the trash", item.name);
            return refused(CatalogErrorKind::NotInTrash, message);
        };
        self.open_folder(parent)?;
        let key = self.kept(id)?.key.clone();
        self.check_name(id, parent, &key)?;
        self.kept(id)?.item.in_trash = false;
        Ok(())
    }

    fn set_inherits(&mut self, id: ItemId, inherits: bool, change: &Change) -> Result<()> {
        if id == ItemId::ROOT {
            return refused(CatalogErrorKind::Root, "the root has nothing to inherit");
        }
        let item = &mut self.kept(id)?.item;
        if item.inherits == inherits {
            return Ok(());
        }
        item.inherits = inherits;
        self.record(id, change, Changed::Inherits(inherits))
    }

    fn grant(&mut self, id: ItemId, new: &Grant, change: &Change) -> Result<()> {
        check_principal(&new.principal)?;
        self.existing(id)?;
        let grants = self.grants.entry(id).or_default();
        grants.retain(|grant| grant.principal != new.principal || grant.below != new.below);
        grants.push(new.clone());
        self.record(id, change, Changed::Granted(new.clone()))
    }

    fn revoke(
        &mut self,
        id: ItemId,
        principal: &Principal,
        below: bool,
        change: &Change,
    ) -> Result<()> {
        check_principal(principal)?;
        self.existing(id)?;
        let grants = self.grants.entry(id).or_default();
        let is_it = |grant: &Grant| grant.principal == *principal && grant.below == below;
        let Some(at) = grants.iter().position(is_it) else {
            return refused(CatalogErrorKind::NotFound, "there is no such grant");
        };
        let revoked = grants.swap_remove(at);
        self.record(id, change, Changed::Revoked(revoked))
    }

    fn children(&self, folder: ItemId) -> Result<Vec<Item>> {
        let found = self.existing(folder)?;
        if found.kind != ItemKind::Folder {
            return refused(
                CatalogErrorKind::NotAFolder,
                format!("{:?} is not a folder", found.name),
            );
        }
        let is_in_it = |kept: &&Kept| kept.item.parent == Some(folder) && !kept.item.in_trash;
        let mut children: Vec<&Kept> = self.items.values().filter(is_in_it).collect();
        children.sort_unstable_by(|one, other| one.key.cmp(&other.key));
        Ok(children.into_iter().map(|kept| kept.item.clone()).collect())
    }

    fn path(&self, id: ItemId) -> Result<Vec<Node>> {
        let node = |item: &Item| Node {
            item: item.clone(),
            grants: self.grants.get(&item.id).cloned().unwrap_or_default(),
        };
        Ok(self.way_up(id)?.into_iter().map(node).collect())
    }

    fn shared_with(&self, principals: &[Principal]) -> Vec<(ItemId, Grant)> {
        let grants = self
            .grants
            .iter()
            .flat_map(|(item, grants)| grants.iter().map(move |grant| (*item, grant.clone())));
        grants.filter(|(_, grant)| principals.contains(&grant.principal)).collect()
    }

    fn changes(&self, item: ItemId) -> Vec<Recorded> {
        let of_item = self.changes.iter().filter(|recorded| recorded.item == item);
        let mut changes: Vec<Recorded> = of_item.cloned().collect();
        changes.sort_by_key(|recorded| (recorded.change.at, recorded.change.id));
        changes
    }

    /// `new` is what a catalog [keeps](SignIn::kept).
    fn sign_in(&mut self, new: SignIn) -> Result<()> {
        let SignIn { new_id, identity, name, address, at, groups } = new;
        let signed_in_with = identity.issuer.clone();
        if let Some(id) = self.identities.get(&identity) {
            let user = self.users.get_mut(id).ok_or_else(|| no_user(*id))?;
            if at >= user.signed_in {
                (user.name, user.address, user.groups) = (name, address, groups);
                (user.signed_in, user.signed_in_with) = (at, signed_in_with);
            }
            return Ok(());
        }
        if self.users.contains_key(&new_id) {
            return refused(CatalogErrorKind::IdTaken, "there is something with this ID already");
        }
        self.identities.insert(identity.clone(), new_id);
        let user = User {
            id: new_id,
            identities: vec![identity],
            name,
            address,
            signed_in: at,
            signed_in_with,
            groups,
            blocked_since: None,
        };
        self.users.insert(new_id, user);
        Ok(())
    }

    fn set_blocked(&mut self, id: UserId, since: Option<SystemTime>) -> Result<()> {
        since.map_or(Ok(()), check_time)?;
        let user = self.users.get_mut(&id).ok_or_else(|| no_user(id))?;
        // Whoever is blocked already stays so since then.
        user.blocked_since = since.map(|since| user.blocked_since.unwrap_or(since));
        Ok(())
    }
}

impl Catalog for MemoryCatalog {
    fn item(&self, id: ItemId) -> BoxFuture<'_, Result<Option<Item>>> {
        self.read(|state| Ok(state.items.get(&id).map(|kept| kept.item.clone())))
    }

    fn children(&self, folder: ItemId) -> BoxFuture<'_, Result<Vec<Item>>> {
        self.read(|state| state.children(folder))
    }

    fn path(&self, id: ItemId) -> BoxFuture<'_, Result<Vec<Node>>> {
        self.read(|state| state.path(id))
    }

    fn shared_with<'a>(
        &'a self,
        principals: &'a [Principal],
    ) -> BoxFuture<'a, Result<Vec<(ItemId, Grant)>>> {
        self.read(|state| Ok(state.shared_with(principals)))
    }

    fn create<'a>(&'a self, item: &'a NewItem) -> BoxFuture<'a, Result<()>> {
        self.change(|state| state.create(item))
    }

    fn rename<'a>(&'a self, id: ItemId, name: &'a str) -> BoxFuture<'a, Result<()>> {
        self.change(|state| state.rename(id, name))
    }

    fn move_to(&self, id: ItemId, folder: ItemId) -> BoxFuture<'_, Result<()>> {
        self.change(|state| state.move_to(id, folder))
    }

    fn trash(&self, id: ItemId) -> BoxFuture<'_, Result<()>> {
        self.change(|state| state.trash(id))
    }

    fn restore(&self, id: ItemId) -> BoxFuture<'_, Result<()>> {
        self.change(|state| state.restore(id))
    }

    fn set_inherits<'a>(
        &'a self,
        id: ItemId,
        inherits: bool,
        change: &'a Change,
    ) -> BoxFuture<'a, Result<()>> {
        self.change(|state| state.set_inherits(id, inherits, change))
    }

    fn grant<'a>(
        &'a self,
        item: ItemId,
        grant: &'a Grant,
        change: &'a Change,
    ) -> BoxFuture<'a, Result<()>> {
        self.change(|state| state.grant(item, grant, change))
    }

    fn revoke<'a>(
        &'a self,
        item: ItemId,
        principal: &'a Principal,
        below: bool,
        change: &'a Change,
    ) -> BoxFuture<'a, Result<()>> {
        self.change(|state| state.revoke(item, principal, below, change))
    }

    fn changes(&self, item: ItemId) -> BoxFuture<'_, Result<Vec<Recorded>>> {
        self.read(|state| Ok(state.changes(item)))
    }

    fn sign_in<'a>(&'a self, sign_in: &'a SignIn) -> BoxFuture<'a, Result<User>> {
        let user = sign_in.kept().and_then(|new| {
            let identity = new.identity.clone();
            self.changed(|state| state.sign_in(new))?;
            let state = self.state();
            let user = state.identities.get(&identity).and_then(|id| state.users.get(id));
            user.cloned().ok_or_else(|| no_user(sign_in.new_id))
        });
        Box::pin(ready(user))
    }

    fn user(&self, id: UserId) -> BoxFuture<'_, Result<Option<User>>> {
        self.read(|state| Ok(state.users.get(&id).cloned()))
    }

    fn users(&self) -> BoxFuture<'_, Result<Vec<User>>> {
        self.read(|state| Ok(state.users.values().cloned().collect()))
    }

    fn users_with_address<'a>(&'a self, address: &'a str) -> BoxFuture<'a, Result<Vec<User>>> {
        let key = address_key(address);
        let has_it = |user: &&User| user.address.as_deref().map(address_key).as_ref() == Some(&key);
        self.read(|state| Ok(state.users.values().filter(has_it).cloned().collect()))
    }

    fn set_blocked(&self, id: UserId, since: Option<SystemTime>) -> BoxFuture<'_, Result<()>> {
        self.change(|state| state.set_blocked(id, since))
    }
}
