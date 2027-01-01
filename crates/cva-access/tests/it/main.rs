//! Tests of the rules: what `docs/permissions.md` says, as examples, and a comparison with a
//! version that is much simpler and slower, for many random folders and grants.

mod model;

use {
    cva_access::{
        Access,
        Action::{self, *},
        Actions, BuiltInGroups, Bundle, Grant, GrantError, ItemKind, Policy, Principal, Step,
        SystemAction, UserId, Who, access, has_admin,
    },
    model::{Asker, Item},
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

fn grant(principal: Principal, below: bool, bundle: Option<Bundle>, actions: &[Action]) -> Grant {
    Grant { principal, below, bundle, actions: actions.iter().copied().collect() }
}

/// The root.
fn top(grants: &[Grant]) -> Step<'_> {
    Step { kind: ItemKind::Folder, is_root: true, inherits: true, grants }
}

fn folder(inherits: bool, grants: &[Grant]) -> Step<'_> {
    Step { kind: ItemKind::Folder, is_root: false, inherits, grants }
}

fn project(inherits: bool, grants: &[Grant]) -> Step<'_> {
    Step { kind: ItemKind::Project, is_root: false, inherits, grants }
}

/// What somebody can do with an item.
fn all_of(access: &Access) -> Vec<Action> {
    Action::ALL.into_iter().filter(|action| access.can(*action)).collect()
}

/// The usual first grant: whoever has signed in sees what is at the top, and nothing of what is
/// inside.
#[test]
fn a_grant_for_this_folder_only_stops_there() {
    let on_root = [grant(Principal::AuthenticatedUsers, false, None, &[FolderList])];
    let root = top(&on_root);
    let inside = [folder(true, &[]), root];
    let somebody = alone(1, BuiltInGroups::default());

    assert_eq!(all_of(&access(&somebody, &[root])), [FolderList]);
    assert_eq!(all_of(&access(&somebody, &inside)), []);
    assert_eq!(all_of(&access(&somebody, &[project(true, &[]), root])), []);

    // Whoever has not signed in is not one of them, and neither is anybody if the server does not
    // use the group.
    assert_eq!(all_of(&access(&Who::stranger(BOTH_GROUPS), &[root])), []);
    assert_eq!(all_of(&access(&alone(1, NO_GROUPS), &[root])), []);
}

/// Grants add up on the way down, and stop at what does not inherit, which keeps its own.
#[test]
fn what_does_not_inherit_only_has_its_own_grants() {
    let hardware = group(ISSUERS[0], GROUPS[0]);
    let on_folder = [
        grant(hardware.clone(), true, Some(Bundle::Editor), &[FolderCreateProject]),
        Grant::admin(Principal::User(user(1))),
    ];
    let on_project = [grant(Principal::User(user(2)), true, Some(Bundle::Viewer), &[])];
    let boards = folder(true, &on_folder);
    let root = top(&[]);
    let (member, admin) = (in_hardware(2), alone(1, BuiltInGroups::default()));

    // In the folder, the group can create projects, and so can list it, and edits what is in it.
    let in_folder = access(&member, &[boards, root]);
    assert_eq!(all_of(&in_folder), [FolderList, FolderCreateProject]);
    assert!(!in_folder.is_admin());
    let shared = access(&member, &[project(true, &on_project), boards, root]);
    assert_eq!(all_of(&shared), [ProjectView, ProjectComment, ProjectEdit]);
    assert!(access(&admin, &[project(true, &on_project), boards, root]).is_admin());
    assert!(access(&admin, &[boards, root]).is_admin());

    // A project that does not inherit shuts out the group, and the Admin of the folder too.
    let private = [project(false, &on_project), boards, root];
    assert_eq!(all_of(&access(&member, &private)), [ProjectView]);
    assert_eq!(all_of(&access(&in_hardware(3), &private)), []);
    assert_eq!(all_of(&access(&admin, &private)), []);

    // A group of the same name at another login server is another group.
    let elsewhere =
        Who::user(user(4), ISSUERS[1], [GROUPS[0].to_owned()], BuiltInGroups::default());
    assert_eq!(all_of(&access(&elsewhere, &[boards, root])), []);
}

/// The built-in groups get no more than they can have, whatever a grant says.
#[test]
fn strangers_cannot_take_over() {
    let grants = [Grant::admin(Principal::Everyone), Grant::admin(Principal::AuthenticatedUsers)];
    let (root, stranger) = (top(&[]), Who::stranger(BOTH_GROUPS));
    let signed_in = alone(1, BOTH_GROUPS);

    assert_eq!(all_of(&access(&stranger, &[project(true, &grants), root])), [ProjectView]);
    assert_eq!(all_of(&access(&stranger, &[folder(true, &grants), root])), [FolderList]);
    let theirs = access(&signed_in, &[project(true, &grants), root]);
    assert_eq!(all_of(&theirs), [ProjectView, ProjectComment, ProjectEdit]);
    let in_folder = access(&signed_in, &[folder(true, &grants), root]);
    assert_eq!(
        all_of(&in_folder),
        [FolderList, FolderCreateProject, FolderCreateFolder, FolderDelete]
    );
    assert!(!theirs.is_admin() && !in_folder.is_admin());

    // Such grants are also refused when they are made, for a bundle or an action alone too.
    let too_much = [
        grant(Principal::Everyone, true, Some(Bundle::Commenter), &[]),
        grant(Principal::Everyone, true, None, &[FolderCreateProject]),
        grant(Principal::AuthenticatedUsers, true, None, &[ProjectDiscardChanges]),
        grant(Principal::AuthenticatedUsers, false, None, &[FolderRename]),
    ];
    for refused in grants.iter().chain(&too_much) {
        assert_eq!(refused.check(ItemKind::Folder), Err(GrantError::TooMuch), "{refused:?}");
    }
    let most = [
        grant(Principal::Everyone, true, Some(Bundle::Viewer), &[FolderList]),
        grant(
            Principal::AuthenticatedUsers,
            true,
            Some(Bundle::Editor),
            &[FolderList, FolderCreateProject, FolderCreateFolder, FolderDelete],
        ),
    ];
    for allowed in &most {
        assert_eq!(allowed.check(ItemKind::Folder), Ok(()));
    }
}

#[test]
fn grants_that_cannot_be_made() {
    let somebody = Principal::User(user(1));
    let viewer = Some(Bundle::Viewer);
    let cases = [
        (grant(somebody.clone(), true, None, &[]), ItemKind::Folder, GrantError::Nothing),
        (
            grant(somebody.clone(), true, viewer, &[FolderList]),
            ItemKind::Project,
            GrantError::NotAFolder,
        ),
        (grant(somebody.clone(), false, viewer, &[]), ItemKind::Project, GrantError::NotAFolder),
        (
            grant(somebody.clone(), false, viewer, &[FolderList]),
            ItemKind::Folder,
            GrantError::NotForThisFolderOnly,
        ),
        (
            grant(somebody.clone(), false, None, &[FolderList, ProjectView]),
            ItemKind::Folder,
            GrantError::NotForThisFolderOnly,
        ),
        // Whoever has the bundle Admin is an Admin, so it is not for this folder only either.
        (
            Grant { below: false, ..Grant::admin(somebody.clone()) },
            ItemKind::Folder,
            GrantError::NotForThisFolderOnly,
        ),
    ];
    for (refused, on, why) in cases {
        assert_eq!(refused.check(on), Err(why), "{refused:?}");
    }
    assert_eq!(grant(somebody.clone(), false, None, &[FolderList]).check(ItemKind::Folder), Ok(()));
    let mixed = grant(somebody.clone(), true, viewer, &[FolderList, ProjectMove]);
    assert_eq!(mixed.check(ItemKind::Folder), Ok(()));
    for on in [ItemKind::Folder, ItemKind::Project] {
        assert_eq!(Grant::admin(somebody.clone()).check(on), Ok(()));
    }

    // Every action for folders can be for this folder only. That gives nothing for what is in it.
    let here = [grant(somebody.clone(), false, None, &Action::ALL[..7])];
    assert_eq!(here[0].check(ItemKind::Folder), Ok(()));
    let who = alone(1, BuiltInGroups::default());
    assert_eq!(all_of(&access(&who, &[top(&here)])), Action::ALL[..7]);
    assert_eq!(all_of(&access(&who, &[project(true, &[]), top(&here)])), []);
    assert_eq!(all_of(&access(&who, &[folder(true, &[]), top(&here)])), []);

    // A bundle, and what is for projects, gives nothing in a grant for this folder only, if it is
    // there all the same. Neither does what is for folders in a grant on a project.
    let stored = [grant(somebody.clone(), false, Some(Bundle::Admin), &[FolderDelete])];
    assert_eq!(all_of(&access(&who, &[top(&stored)])), [FolderDelete]);
    assert_eq!(all_of(&access(&who, &[project(true, &[]), top(&stored)])), []);
    let stored = [grant(somebody, false, Some(Bundle::Editor), &[FolderList])];
    assert_eq!(all_of(&access(&who, &[project(true, &stored), top(&[])])), Action::ALL[7..10]);
}

/// Whoever looks after the root decides who sees and creates what is at the top, but not what is
/// in it.
#[test]
fn nobody_gives_more_than_they_have() {
    let me = Principal::User(user(1));
    let folders: Vec<Action> = Actions::FOLDER.iter().collect();
    let here_only = [grant(me.clone(), false, None, &folders)];
    let root = top(&here_only);
    let who = alone(1, BuiltInGroups::default());
    let other = Principal::User(user(2));
    let here = grant(other.clone(), false, None, &[FolderCreateFolder]);
    let below = grant(other.clone(), true, None, &[FolderList]);

    let at_top = access(&who, &[root]);
    assert!(at_top.can(FolderChangeGrants) && !at_top.is_admin());
    assert!(at_top.can_change(&here) && !at_top.can_change(&below));
    assert_eq!(all_of(&access(&who, &[folder(true, &[]), root])), []);

    // Whoever can do everything with the folders below cannot share the projects in them.
    let of_folders = [grant(me.clone(), true, None, &folders)];
    let shared = access(&who, &[folder(true, &of_folders), root]);
    let viewer = grant(other.clone(), true, Some(Bundle::Viewer), &[]);
    assert!(shared.can_change(&below) && !shared.can_change(&viewer));
    let of_both = [Grant::admin(me.clone())];
    assert!(access(&who, &[folder(true, &of_both), root]).can_change(&viewer));

    // Whoever can change grants gives no action that they do not have themselves.
    let shares = [grant(me.clone(), true, Some(Bundle::Commenter), &[ProjectChangeGrants])];
    let editor = grant(other.clone(), true, Some(Bundle::Editor), &[]);
    let passed_on = grant(other.clone(), true, Some(Bundle::Commenter), &[ProjectChangeGrants]);
    for way in
        [&[project(true, &shares), root][..], &[project(true, &[]), folder(true, &shares), root]]
    {
        let sharing = access(&who, way);
        assert!(sharing.can_change(&viewer) && sharing.can_change(&passed_on));
        assert!(!sharing.can_change(&editor) && !sharing.is_admin());
        // A new grant takes the place of the old one, so they take away no more than they have
        // either: an Admin does not become a Viewer.
        let admin = Grant::admin(other.clone());
        assert!(sharing.can_replace(&passed_on, &viewer) && !sharing.can_replace(&admin, &viewer));
        assert!(!sharing.can_replace(&viewer, &editor));
    }
    // On the folder, that takes changing its grants as well.
    assert!(!access(&who, &[folder(true, &shares), root]).can_change(&viewer));

    // Whether a folder inherits is for an Admin. Somebody who has everything for this folder
    // only, or for the folders and not the projects, would otherwise let the grants from above
    // in, or shut them out, where they are nobody.
    assert!(!access(&who, &[folder(false, &here_only), root]).is_admin());
    assert!(!shared.is_admin());
    assert!(access(&who, &[folder(false, &of_both), root]).is_admin());

    // Whoever cannot change grants changes none, however little they give.
    let edits = [grant(me, true, Some(Bundle::Editor), &[])];
    assert!(!access(&who, &[project(true, &edits), root]).can_change(&viewer));
}

/// An item is not left with nobody who can change its grants, or with somebody who may be nobody.
#[test]
fn everything_has_an_admin() {
    let hardware = group(ISSUERS[0], GROUPS[0]);
    let root = top(&[]);
    let nobody_yet = |_| false;
    let (member, outsider) = (in_hardware(1), alone(2, BuiltInGroups::default()));

    // A group counts if whoever makes the change is in it.
    let by_group = [Grant::admin(hardware)];
    let way = [project(true, &[]), folder(true, &by_group), root];
    assert!(has_admin(&member, &way, nobody_yet));
    assert!(!has_admin(&outsider, &way, nobody_yet));

    // A user counts if they have signed in before, and whoever makes the change has.
    let by_user = [Grant::admin(Principal::User(user(3)))];
    let way = [project(false, &by_user), folder(true, &by_group), root];
    assert!(!has_admin(&member, &way, nobody_yet));
    assert!(has_admin(&member, &way, |id| id == user(3)));
    assert!(has_admin(&alone(3, BuiltInGroups::default()), &way, nobody_yet));

    // For a folder, everything for this folder only is not enough, as what is in it would have
    // no Admin. Neither is everything but one action.
    let of_all = [Grant::admin(Principal::User(user(1)))];
    let here_only = [grant(Principal::User(user(1)), false, None, &Action::ALL)];
    assert!(!has_admin(&member, &[folder(false, &here_only), root], nobody_yet));
    assert!(has_admin(&member, &[folder(false, &of_all), root], nobody_yet));
    let but_one: Vec<Action> =
        Action::ALL.into_iter().filter(|action| *action != ProjectDeleteComments).collect();
    let nearly = [grant(Principal::User(user(1)), true, None, &but_one)];
    assert!(!has_admin(&member, &[folder(false, &nearly), root], nobody_yet));

    // What whoever makes the change has as one of a built-in group does not count: a switch in
    // the configuration turns those off, and the item would have nobody.
    let but_comment: Vec<Action> =
        Action::ALL.into_iter().filter(|action| *action != ProjectComment).collect();
    let with_others = [
        grant(Principal::User(user(1)), true, None, &but_comment),
        grant(Principal::AuthenticatedUsers, true, Some(Bundle::Editor), &[]),
        grant(Principal::User(user(1)), true, None, &[ProjectComment]),
    ];
    for grants in [&with_others[..2], &with_others[..]] {
        let way = [project(false, grants), root];
        assert!(access(&member, &way).is_admin());
        assert_eq!(has_admin(&member, &way, nobody_yet), grants.len() == 3);
    }

    // The root needs none. But what is in it and inherits can have its only one from there, so
    // that has to be asked about when a grant on the root goes.
    let (before, after) = (top(&of_all), top(&[]));
    assert!(has_admin(&member, &[before], nobody_yet) && !has_admin(&member, &[after], nobody_yet));
    assert!(has_admin(&member, &[folder(true, &[]), before], nobody_yet));
    assert!(!has_admin(&member, &[folder(true, &[]), after], nobody_yet));
    assert!(has_admin(&member, &[folder(true, &of_all), after], nobody_yet));
}

/// The built-in groups are whoever the server says, and nobody if it does not use them.
#[test]
fn built_in_groups_can_be_off() {
    let public = [grant(Principal::Everyone, true, Some(Bundle::Viewer), &[])];
    let internal = [grant(Principal::AuthenticatedUsers, true, Some(Bundle::Viewer), &[])];
    let root = top(&[]);
    let sees =
        |who: &Who, grants: &[Grant]| access(who, &[project(true, grants), root]).can(ProjectView);
    let only = |everyone, authenticated_users| BuiltInGroups { everyone, authenticated_users };

    // Everyone is whoever has not signed in, and whoever has.
    assert!(sees(&Who::stranger(only(true, false)), &public));
    assert!(sees(&alone(1, only(true, false)), &public));
    assert!(!sees(&Who::stranger(only(false, true)), &public));
    assert!(!sees(&alone(1, only(false, true)), &public));

    // Whoever has not signed in is never one of those who have.
    assert!(sees(&alone(1, only(false, true)), &internal));
    assert!(!sees(&alone(1, only(true, false)), &internal));
    assert!(!sees(&Who::stranger(BOTH_GROUPS), &internal));

    // A server is not for the public unless somebody says so.
    assert!(!sees(&Who::stranger(BuiltInGroups::default()), &public));
    assert!(sees(&alone(1, BuiltInGroups::default()), &internal));
}

/// What a role allows is for every folder and project, and only while somebody acts in it.
#[test]
fn a_role_is_for_everything() {
    let owner = [Grant::admin(Principal::User(user(2)))];
    let root = top(&[]);
    let private = [folder(false, &owner), root];
    let design = [project(false, &owner), folder(false, &owner), root];
    let plain = alone(1, BuiltInGroups::default());
    let acting = plain.clone().in_role(Policy::system_administrators());

    // SystemAdministrators see the names of everything, also of what does not inherit. They
    // cannot open a project, or change grants as others do.
    assert_eq!(all_of(&access(&plain, &private)), []);
    assert_eq!(all_of(&access(&acting, &private)), [FolderList]);
    assert_eq!(all_of(&access(&acting, &design)), []);
    let viewer = grant(Principal::User(user(3)), true, Some(Bundle::Viewer), &[]);
    assert!(!access(&acting, &private).can_change(&viewer));
    assert!(acting.can(SystemAction::GrantAdmin) && !plain.can(SystemAction::GrantAdmin));
    // A policy allows the actions for the server that it names, and no others.
    let sees = Policy { actions: Actions::NONE, system: vec![SystemAction::SeeUsers] };
    let seeing = plain.clone().in_role(sees);
    assert!(seeing.can(SystemAction::SeeUsers) && !seeing.can(SystemAction::GrantAdmin));

    // A role that allows more gives that everywhere, with what it includes.
    let more = Policy {
        actions: [ProjectEdit, ProjectChangeGrants].into_iter().collect(),
        system: vec![],
    };
    let editing = access(&plain.clone().in_role(more), &design);
    assert_eq!(all_of(&editing), [ProjectView, ProjectEdit, ProjectChangeGrants]);
    assert!(editing.can_change(&viewer) && !editing.is_admin());

    // Whoever has everything by a role is no Admin that an item can be left with: the role ends.
    let all = plain.clone().in_role(Policy { actions: Actions::ALL, system: vec![] });
    let nobody = [folder(false, &[]), root];
    assert!(access(&all, &nobody).is_admin() && !has_admin(&all, &nobody, |_| false));
}

/// A way that cannot be gives nothing, whatever the grants on it are.
#[test]
fn ways_that_are_broken() {
    let admin = [Grant::admin(Principal::User(user(1)))];
    let who = alone(1, BuiltInGroups::default());
    let in_role = who.clone().in_role(Policy { actions: Actions::ALL, system: vec![] });
    let root = top(&[]);
    assert!(access(&who, &[project(false, &admin), folder(true, &[]), root]).is_admin());
    assert!(has_admin(&who, &[project(false, &admin), folder(true, &[]), root], |_| false));

    let lone_root = Step { kind: ItemKind::Project, ..top(&admin) };
    let broken: [&[Step<'_>]; 7] = [
        &[],
        // It does not reach the root, even if nothing above the item would count.
        &[project(false, &admin)],
        &[project(false, &admin), folder(true, &[])],
        &[folder(false, &admin)],
        // Something is in a project.
        &[project(false, &admin), project(true, &[]), root],
        &[folder(false, &admin), project(true, &[]), root],
        // The root is in something, or is a project.
        &[project(false, &admin), root, root],
    ];
    for way in broken.into_iter().chain([&[lone_root][..]]) {
        for who in [&who, &in_role] {
            let allowed = access(who, way);
            assert_eq!(all_of(&allowed), [], "{way:?}");
            assert!(!allowed.is_admin() && !allowed.can_change(&admin[0]), "{way:?}");
            assert!(!has_admin(who, way, |_| true), "{way:?}");
        }
    }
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
        let bundle = (!self.chance(40)).then(|| Bundle::ALL[self.below(4)]);
        Grant {
            principal: self.principal(),
            below: self.chance(70),
            bundle,
            actions: self.actions(),
        }
    }

    /// A few actions, often none.
    fn actions(&mut self) -> Actions {
        if self.chance(40) {
            return Actions::NONE;
        }
        let share = [10, 30, 90][self.below(3)];
        Action::ALL.into_iter().filter(|_| self.chance(share)).collect()
    }

    /// Folders and projects in each other, with the root first.
    fn items(&mut self) -> Vec<Item> {
        let mut items =
            vec![Item { parent: None, kind: ItemKind::Folder, inherits: true, grants: Vec::new() }];
        for _ in 0..self.below(16) {
            let folders: Vec<usize> =
                (0..items.len()).filter(|at| items[*at].kind == ItemKind::Folder).collect();
            // Often in the newest folder, so that some are deep in each other.
            let newest = folders.len() - 1;
            let parent =
                Some(folders[if self.chance(50) { newest } else { self.below(newest + 1) }]);
            let kind = if self.chance(60) { ItemKind::Folder } else { ItemKind::Project };
            items.push(Item { parent, kind, inherits: self.chance(75), grants: Vec::new() });
        }
        for item in &mut items {
            item.grants = (0..self.below(4)).map(|_| self.grant()).collect();
        }
        items
    }

    /// Somebody who asks, what their role allows everywhere, and the same one in no role and in
    /// no built-in group.
    fn who(&mut self) -> (Who, Actions, Who) {
        let built_in =
            BuiltInGroups { everyone: self.chance(50), authenticated_users: self.chance(70) };
        let role = if self.chance(25) { self.actions() } else { Actions::NONE };
        let policy = Policy { actions: role, system: Vec::new() };
        if self.chance(15) {
            return (Who::stranger(built_in).in_role(policy), role, Who::stranger(NO_GROUPS));
        }
        let (id, issuer) = (user(self.below(3) as u128 + 1), ISSUERS[self.below(2)]);
        let groups: Vec<String> =
            GROUPS.iter().filter(|_| self.chance(50)).map(|id| (*id).to_owned()).collect();
        let named = Who::user(id, issuer, groups.clone(), NO_GROUPS);
        (Who::user(id, issuer, groups, built_in).in_role(policy), role, named)
    }
}

/// The steps from an item up to the root.
fn way(items: &[Item], mut at: usize) -> Vec<Step<'_>> {
    let mut way = Vec::new();
    loop {
        let Item { parent, kind, inherits, grants } = &items[at];
        way.push(Step { kind: *kind, is_root: parent.is_none(), inherits: *inherits, grants });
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
            let (who, role, named) = random.who();
            let asker = Asker { who: &who, role };
            let signed_in: Vec<UserId> = (1..=3).filter(|_| random.chance(30)).map(user).collect();
            let probes: Vec<Grant> = (0..3).map(|_| random.grant()).collect();
            for (at, item) in items.iter().enumerate() {
                let (way, list) = (way(&items, at), &lists[at]);
                let about = || format!("seed {seed}, item {at}, {who:?}");
                let real = access(&who, &way);
                for action in Action::ALL {
                    let simple = model::can(list, item.kind, asker, action);
                    seen.same(action.name(), real.can(action), simple, &about);
                }
                let simple = model::is_admin(list, item.kind, asker);
                seen.same("is an Admin", real.is_admin(), simple, &about);
                for probe in &probes {
                    let simple = model::can_change(list, item.kind, asker, probe);
                    let about = || format!("{}, {probe:?}", about());
                    seen.same("can change", real.can_change(probe), simple, &about);
                }
                let real = has_admin(&who, &way, |id| signed_in.contains(&id));
                let simple = model::has_admin(list, item.kind, &named, &signed_in);
                let about = || format!("{}, signed in: {signed_in:?}", about());
                seen.same("has an Admin", real, simple, &about);
            }
        }
    }
    assert_eq!(seen.0.len(), Action::ALL.len() + 3);
    for (what, [no, yes]) in &seen.0 {
        assert!(*no > 100 && *yes > 100, "{what}: {no} times no and {yes} times yes");
    }
}
