//! Tests of the rules: what `docs/permissions.md` says, as examples, and a comparison with a
//! version that is much simpler and slower, for many random folders and grants.

mod model;

use {
    cva_access::{
        Access, BuiltInGroups, FolderPermission, FolderPermissions, Grant, GrantError, ItemKind,
        Principal, ProjectPermission, Role, Step, UserId, Who, access, has_admin,
    },
    model::{Can, Item},
    uuid::Uuid,
};

const NO_GROUPS: BuiltInGroups = BuiltInGroups { everyone: false, authenticated_users: false };
const BOTH_GROUPS: BuiltInGroups = BuiltInGroups { everyone: true, authenticated_users: true };
const ISSUERS: [&str; 2] = ["https://login.example", "https://other.example"];
const GROUPS: [&str; 2] = ["hardware", "software"];

fn user(number: u128) -> UserId {
    UserId(Uuid::from_u128(number))
}

fn group(issuer: &str, id: &str) -> Principal {
    Principal::Group { issuer: issuer.to_owned(), id: id.to_owned() }
}

/// A user who is in no group of a login server.
fn alone(number: u128, built_in: BuiltInGroups) -> Who {
    Who::user(user(number), ISSUERS[0], [], built_in)
}

/// A user who is in the first group of the first login server.
fn in_hardware(number: u128) -> Who {
    Who::user(user(number), ISSUERS[0], [GROUPS[0].to_owned()], BuiltInGroups::default())
}

fn grant(
    principal: Principal,
    below: bool,
    folder: &[FolderPermission],
    role: Option<Role>,
) -> Grant {
    Grant { principal, below, folder: folder.iter().copied().collect(), role }
}

fn folder(inherits: bool, grants: &[Grant]) -> Step<'_> {
    Step { kind: ItemKind::Folder, inherits, grants }
}

fn project(inherits: bool, grants: &[Grant]) -> Step<'_> {
    Step { kind: ItemKind::Project, inherits, grants }
}

/// What somebody can do with a project, and with a folder.
fn all_of(access: &Access) -> (Vec<ProjectPermission>, Vec<FolderPermission>) {
    use ProjectPermission::{Admin, Comment, Edit, View};
    let project = [View, Comment, Edit, Admin].into_iter().filter(|can| access.can(*can));
    let folder = FolderPermission::ALL.into_iter().filter(|can| access.can_in_folder(*can));
    (project.collect(), folder.collect())
}

fn nothing() -> (Vec<ProjectPermission>, Vec<FolderPermission>) {
    (Vec::new(), Vec::new())
}

/// The usual first grant: whoever has signed in sees what is at the top, and nothing of what is
/// inside.
#[test]
fn a_grant_for_this_folder_only_stops_there() {
    let on_root = [grant(Principal::AuthenticatedUsers, false, &[FolderPermission::List], None)];
    let root = folder(true, &on_root);
    let inside = [folder(true, &[]), root];
    let somebody = alone(1, BuiltInGroups::default());

    assert!(access(&somebody, &[root]).can_in_folder(FolderPermission::List));
    assert_eq!(all_of(&access(&somebody, &inside)), nothing());
    assert_eq!(all_of(&access(&somebody, &[project(true, &[]), root])), nothing());

    // Whoever has not signed in is not one of them, and neither is anybody if the server does not
    // use the group.
    assert_eq!(all_of(&access(&Who::stranger(BOTH_GROUPS), &[root])), nothing());
    assert_eq!(all_of(&access(&alone(1, NO_GROUPS), &[root])), nothing());
}

/// Grants add up on the way down, and stop at what does not inherit, which keeps its own.
#[test]
fn what_does_not_inherit_only_has_its_own_grants() {
    let hardware = group(ISSUERS[0], GROUPS[0]);
    let on_folder = [
        grant(hardware.clone(), true, &[FolderPermission::CreateProject], Some(Role::Editor)),
        Grant::admin(Principal::User(user(1)), ItemKind::Folder),
    ];
    let on_project = [grant(Principal::User(user(2)), true, &[], Some(Role::Viewer))];
    let boards = folder(true, &on_folder);
    let root = folder(true, &[]);
    let (member, admin) = (in_hardware(2), alone(1, BuiltInGroups::default()));

    // In the folder, the group can create projects, and so can list it, and edits what is in it.
    let in_folder = access(&member, &[boards, root]);
    assert!(in_folder.can_in_folder(FolderPermission::CreateProject));
    assert!(in_folder.can_in_folder(FolderPermission::List));
    assert!(!in_folder.can_in_folder(FolderPermission::Delete) && !in_folder.is_admin());
    let shared = access(&member, &[project(true, &on_project), boards, root]);
    assert!(shared.can(ProjectPermission::Edit) && !shared.can(ProjectPermission::Admin));
    assert!(access(&admin, &[project(true, &on_project), boards, root]).is_admin());

    // A project that does not inherit shuts out the group, and the Admin of the folder too.
    let private = [project(false, &on_project), boards, root];
    let seen = access(&member, &private);
    assert!(seen.can(ProjectPermission::View) && !seen.can(ProjectPermission::Comment));
    assert_eq!(all_of(&access(&in_hardware(3), &private)), nothing());
    assert_eq!(all_of(&access(&admin, &private)), nothing());

    // A group of the same name at another login server is another group.
    let elsewhere =
        Who::user(user(4), ISSUERS[1], [GROUPS[0].to_owned()], BuiltInGroups::default());
    assert_eq!(all_of(&access(&elsewhere, &[boards, root])), nothing());
}

/// The built-in groups get no more than they can have, whatever a grant says.
#[test]
fn strangers_cannot_take_over() {
    let all: Vec<FolderPermission> = FolderPermission::ALL.to_vec();
    let grants = [
        grant(Principal::Everyone, true, &all, Some(Role::Admin)),
        grant(Principal::AuthenticatedUsers, true, &all, Some(Role::Admin)),
    ];
    let (root, stranger) = (folder(true, &[]), Who::stranger(BOTH_GROUPS));
    let signed_in = alone(1, BOTH_GROUPS);

    let public = access(&stranger, &[project(true, &grants), root]);
    assert_eq!(all_of(&public).0, [ProjectPermission::View]);
    assert_eq!(
        all_of(&access(&stranger, &[folder(true, &grants), root])).1,
        [FolderPermission::List]
    );
    let theirs = access(&signed_in, &[project(true, &grants), root]);
    assert!(theirs.can(ProjectPermission::Edit) && !theirs.is_admin());
    let in_folder = access(&signed_in, &[folder(true, &grants), root]);
    assert!(in_folder.can_in_folder(FolderPermission::Delete) && !in_folder.is_admin());

    // Such grants are also refused when they are made.
    for stored in &grants {
        assert_eq!(stored.check(ItemKind::Folder), Err(GrantError::TooMuch));
    }
    let most = [
        grant(Principal::Everyone, true, &[FolderPermission::List], Some(Role::Viewer)),
        grant(Principal::AuthenticatedUsers, true, &all[..4], Some(Role::Editor)),
    ];
    for allowed in &most {
        assert_eq!(allowed.check(ItemKind::Folder), Ok(()));
    }
}

#[test]
fn grants_that_cannot_be_made() {
    let somebody = Principal::User(user(1));
    let list = [FolderPermission::List];
    let viewer = Some(Role::Viewer);
    let cases = [
        (grant(somebody.clone(), true, &[], None), ItemKind::Folder, GrantError::Nothing),
        (grant(somebody.clone(), true, &list, viewer), ItemKind::Project, GrantError::NotAFolder),
        (grant(somebody.clone(), false, &[], viewer), ItemKind::Project, GrantError::NotAFolder),
        (
            grant(somebody.clone(), false, &list, viewer),
            ItemKind::Folder,
            GrantError::RoleForThisFolderOnly,
        ),
    ];
    for (refused, on, why) in cases {
        assert_eq!(refused.check(on), Err(why), "{refused:?}");
    }
    assert_eq!(grant(somebody.clone(), false, &list, None).check(ItemKind::Folder), Ok(()));
    for on in [ItemKind::Folder, ItemKind::Project] {
        assert_eq!(Grant::admin(somebody.clone(), on).check(on), Ok(()));
    }

    // A role for this folder only gives nothing if it is there all the same.
    let stored = [grant(somebody, false, &list, Some(Role::Editor))];
    let who = alone(1, BuiltInGroups::default());
    let below = access(&who, &[project(true, &[]), folder(true, &stored)]);
    assert_eq!(all_of(&below), nothing());
}

/// An Admin of the root decides who sees and creates what is at the top, but not what is in it.
#[test]
fn nobody_gives_more_than_they_have() {
    let admin_here = [grant(Principal::User(user(1)), false, &[FolderPermission::Admin], None)];
    let root = folder(true, &admin_here);
    let who = alone(1, BuiltInGroups::default());
    let other = Principal::User(user(2));
    let here = grant(other.clone(), false, &[FolderPermission::CreateSubfolder], None);
    let below = grant(other.clone(), true, &[FolderPermission::List], None);

    let at_top = access(&who, &[root]);
    assert!(at_top.is_admin() && at_top.can_change(&here) && !at_top.can_change(&below));
    assert!(!access(&who, &[folder(true, &[]), root]).is_admin());

    // An Admin of the folders below is not one of the projects in them.
    let of_folders = [grant(Principal::User(user(1)), true, &[FolderPermission::Admin], None)];
    let top = access(&who, &[folder(true, &of_folders)]);
    let role = grant(other.clone(), true, &[], Some(Role::Viewer));
    assert!(top.can_change(&below) && !top.can_change(&role));
    let of_both = [Grant::admin(Principal::User(user(1)), ItemKind::Folder)];
    assert!(access(&who, &[folder(true, &of_both)]).can_change(&role));

    // Whoever is not an Admin changes no grants, however little they give.
    let editor = [grant(Principal::User(user(1)), true, &[], Some(Role::Editor))];
    assert!(!access(&who, &[project(true, &editor), root]).can_change(&role));
}

/// An item is not left with nobody who can change its grants, or with somebody who may be nobody.
#[test]
fn everything_has_an_admin() {
    let hardware = group(ISSUERS[0], GROUPS[0]);
    let root = folder(true, &[]);
    let nobody_yet = |_| false;
    let (member, outsider) = (in_hardware(1), alone(2, BuiltInGroups::default()));

    // A group counts if whoever makes the change is in it.
    let by_group = [Grant::admin(hardware, ItemKind::Folder)];
    let way = [project(true, &[]), folder(true, &by_group), root];
    assert!(has_admin(&member, &way, nobody_yet));
    assert!(!has_admin(&outsider, &way, nobody_yet));

    // A user counts if they have signed in before, and whoever makes the change has.
    let by_user = [Grant::admin(Principal::User(user(3)), ItemKind::Project)];
    let way = [project(false, &by_user), folder(true, &by_group), root];
    assert!(!has_admin(&member, &way, nobody_yet));
    assert!(has_admin(&member, &way, |id| id == user(3)));
    assert!(has_admin(&alone(3, BuiltInGroups::default()), &way, nobody_yet));

    // For a folder, an Admin of this folder only is not enough, as what is in it would have none.
    let here_only = [grant(Principal::User(user(1)), false, &[FolderPermission::Admin], None)];
    assert!(!has_admin(&member, &[folder(false, &here_only), root], nobody_yet));
    let of_all = [Grant::admin(Principal::User(user(1)), ItemKind::Folder)];
    assert!(has_admin(&member, &[folder(false, &of_all), root], nobody_yet));

    // The root needs none.
    assert!(has_admin(&outsider, &[root], nobody_yet));
}

/// A way that cannot be gives nothing.
#[test]
fn ways_that_are_broken() {
    let admin = [Grant::admin(Principal::User(user(1)), ItemKind::Project)];
    let who = alone(1, BuiltInGroups::default());
    assert!(access(&who, &[project(true, &admin)]).is_admin());
    let in_a_project = [project(true, &admin), project(true, &[]), folder(true, &[])];
    assert_eq!(all_of(&access(&who, &in_a_project)), nothing());
    assert_eq!(all_of(&access(&who, &[])), nothing());
    assert!(!has_admin(&who, &[], |_| true));
}

/// Numbers that look random, and are the same each time.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        // SplitMix64, which is in the public domain.
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, count: usize) -> usize {
        (self.next() % count as u64) as usize
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }

    fn principal(&mut self) -> Principal {
        match self.below(8) {
            0 => Principal::Everyone,
            1 => Principal::AuthenticatedUsers,
            number @ 2..=4 => Principal::User(user(number as u128 - 1)),
            _ => group(ISSUERS[self.below(2)], GROUPS[self.below(2)]),
        }
    }

    /// A grant, which need not be one that can be made.
    fn grant(&mut self) -> Grant {
        let folder: FolderPermissions = if self.chance(40) {
            FolderPermissions::NONE
        } else {
            FolderPermission::ALL.into_iter().filter(|_| self.chance(40)).collect()
        };
        let roles = [Role::Viewer, Role::Commenter, Role::Editor, Role::Admin];
        let role = (!self.chance(40)).then(|| roles[self.below(4)]);
        Grant { principal: self.principal(), below: self.chance(70), folder, role }
    }

    /// Folders and projects in each other, with the root first.
    fn items(&mut self) -> Vec<Item> {
        let mut items =
            vec![Item { parent: None, kind: ItemKind::Folder, inherits: true, grants: Vec::new() }];
        for _ in 0..self.below(10) {
            let folders: Vec<usize> =
                (0..items.len()).filter(|at| items[*at].kind == ItemKind::Folder).collect();
            let parent = Some(folders[self.below(folders.len())]);
            let kind = if self.chance(60) { ItemKind::Folder } else { ItemKind::Project };
            items.push(Item { parent, kind, inherits: self.chance(75), grants: Vec::new() });
        }
        for item in &mut items {
            item.grants = (0..self.below(4)).map(|_| self.grant()).collect();
        }
        items
    }

    /// Somebody who asks, and the same without the built-in groups.
    fn who(&mut self) -> (Who, Who) {
        let built_in =
            BuiltInGroups { everyone: self.chance(50), authenticated_users: self.chance(70) };
        if self.chance(15) {
            return (Who::stranger(built_in), Who::stranger(NO_GROUPS));
        }
        let (id, issuer) = (user(self.below(3) as u128 + 1), ISSUERS[self.below(2)]);
        let groups: Vec<String> =
            GROUPS.iter().filter(|_| self.chance(50)).map(|id| (*id).to_owned()).collect();
        (Who::user(id, issuer, groups.clone(), built_in), Who::user(id, issuer, groups, NO_GROUPS))
    }
}

/// The steps from an item up to the root.
fn way(items: &[Item], mut at: usize) -> Vec<Step<'_>> {
    let mut way = Vec::new();
    loop {
        let Item { parent, kind, inherits, grants } = &items[at];
        way.push(Step { kind: *kind, inherits: *inherits, grants });
        let Some(parent) = parent else { return way };
        at = *parent;
    }
}

/// How often each answer was compared, so that the comparison is known to be of both.
#[derive(Default)]
struct Seen(Vec<(String, [usize; 2])>);

impl Seen {
    fn same(&mut self, what: &str, real: bool, simple: bool, about: &dyn Fn() -> String) {
        assert_eq!(real, simple, "{what}: {}", about());
        match self.0.iter_mut().find(|(name, _)| name == what) {
            Some((_, counts)) => counts[usize::from(real)] += 1,
            None => {
                let mut counts = [0; 2];
                counts[usize::from(real)] = 1;
                self.0.push((what.to_owned(), counts));
            }
        }
    }
}

/// The rules give what the simple version gives, for whoever asks about whatever.
#[test]
fn the_rules_agree_with_a_simple_version() {
    let mut seen = Seen::default();
    for seed in 0..3000 {
        let mut random = Random(seed);
        let items = random.items();
        let lists = model::lists(&items);
        for _ in 0..4 {
            let (who, named) = random.who();
            let signed_in: Vec<UserId> = (1..=3).filter(|_| random.chance(30)).map(user).collect();
            let probes: Vec<Grant> = (0..3).map(|_| random.grant()).collect();
            for (at, item) in items.iter().enumerate() {
                let (way, list) = (way(&items, at), &lists[at]);
                let about = || format!("seed {seed}, item {at}, {who:?}");
                let real = access(&who, &way);
                for can in Can::ALL {
                    let allowed = match can {
                        Can::View => real.can(ProjectPermission::View),
                        Can::Comment => real.can(ProjectPermission::Comment),
                        Can::Edit => real.can(ProjectPermission::Edit),
                        Can::Admin => real.can(ProjectPermission::Admin),
                        Can::List => real.can_in_folder(FolderPermission::List),
                        Can::CreateProject => real.can_in_folder(FolderPermission::CreateProject),
                        Can::CreateSubfolder => {
                            real.can_in_folder(FolderPermission::CreateSubfolder)
                        }
                        Can::Delete => real.can_in_folder(FolderPermission::Delete),
                        Can::FolderAdmin => real.can_in_folder(FolderPermission::Admin),
                    };
                    let simple = model::can(list, item.kind, &who, can);
                    seen.same(&format!("{can:?}"), allowed, simple, &about);
                }
                let simple = model::is_admin(list, item.kind, &who);
                seen.same("is an Admin", real.is_admin(), simple, &about);
                for probe in &probes {
                    let simple = model::can_change(list, item.kind, &who, probe);
                    let about = || format!("{}, {probe:?}", about());
                    seen.same("can change", real.can_change(probe), simple, &about);
                }
                let real = has_admin(&who, &way, |id| signed_in.contains(&id));
                let simple = model::has_admin(item, list, &named, &signed_in);
                let about = || format!("{}, signed in: {signed_in:?}", about());
                seen.same("has an Admin", real, simple, &about);
            }
        }
    }
    assert_eq!(seen.0.len(), Can::ALL.len() + 3);
    for (what, [no, yes]) in &seen.0 {
        assert!(*no > 100 && *yes > 100, "{what}: {no} times no and {yes} times yes");
    }
}
