//! Groups and geometric constraints: `(group ...)` and `(constraint ...)` (KiCad's `PCB_GROUP`
//! and `PCB_CONSTRAINT`), which refer to other items by UUID.

use {
    crate::util::{decode_uuid, push_flag, push_uuid},
    cva_kicad_common::{CustomProperties, Uuid},
    cva_kicad_sexpr::{
        Atom, AtomKind, Context, DecodeError, EncodeError, FromSexpr, List, ListDecoder, ToSexpr,
        Value, pair,
    },
    std::collections::{HashMap, HashSet},
};

/// A group of items: `(group "name" (uuid ...) (members "uuid" ...))`.
///
/// Members are the UUIDs of other items on the same board or in the same footprint. KiCad drops
/// members it cannot find, and does not write a group left with none; the board or footprint
/// that owns the group does the same.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Group {
    /// The group's name; empty for none.
    pub name: String,

    /// The group's UUID. KiCad gives a group without one (or with one it cannot read) a random
    /// UUID when loading it.
    pub uuid: Option<Uuid>,

    /// Whether the group is locked. `(locked yes)`.
    pub locked: bool,

    /// The design block the group came from, as a library ID (`lib:name`). `(lib_id "...")`.
    pub lib_id: Option<String>,

    /// The members' UUIDs, sorted as KiCad writes them. A member whose UUID cannot be read gets a
    /// random one in KiCad, which matches nothing, so it is dropped here.
    pub members: Vec<Uuid>,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

/// Reads `(group ...)` as KiCad's `parseGROUP` does.
impl FromSexpr for Group {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "group")?;
        let mut group = Self::default();

        // A quoted name and a bare `locked`, in any order, before the first list.
        while let Some(atom) = d.peek().and_then(Value::as_atom) {
            match (atom.kind(), atom.text()) {
                (AtomKind::String, name) => group.name = name.to_owned(),
                (AtomKind::Symbol, "locked") => group.locked = true,
                _ => {
                    return Err(DecodeError::expected(
                        "group name or locked",
                        d.peek().unwrap_or(value),
                    ));
                }
            }

            d.next_value();
        }

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                // From 20200811 to 20231215, `id` was used for `uuid`.
                "uuid" | "id" => group.uuid = decode_uuid(child, ctx)?,
                "lib_id" => {
                    let lib_id: String = child.single(ctx)?;
                    group.lib_id = Some(lib_id.replace("{slash}", "/"));
                }
                "locked" => group.locked = child.single(ctx)?,
                "members" => {
                    while let Some(member) = child.next_value() {
                        let text = String::from_sexpr(member, ctx)?;

                        if let Ok(uuid) = text.parse() {
                            group.members.push(uuid);
                        }
                    }
                }
                "custom_property" => group.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        // In the order they are written.
        group.members.sort_by_cached_key(Uuid::to_string);
        Ok(group)
    }
}

/// Something that has other items as members, such as a group, for [`resolve_members`].
#[derive(Debug)]
pub struct MemberList<'a> {
    /// Its own UUID, with which others can have it as a member.
    pub uuid: Option<Uuid>,

    /// The UUIDs of its members.
    pub members: &'a mut Vec<Uuid>,

    /// Whether it stays if it has no members.
    pub can_be_empty: bool,
}

/// Drops members that do not exist, and then what has none left, which can be a member of something
/// else in turn. Gives for each of `lists` whether it stays.
///
/// `items` are the UUIDs of everything that is not in `lists`. Members are left sorted, each of
/// them once.
pub fn resolve_members(
    items: impl IntoIterator<Item = Uuid>,
    lists: &mut [MemberList<'_>],
) -> Vec<bool> {
    let mut stays = vec![true; lists.len()];
    if lists.is_empty() {
        return stays;
    }

    // Several can have the same one.
    let mut counts: HashMap<Uuid, u32> = HashMap::new();
    let own: HashSet<Uuid> = lists.iter().filter_map(|list| list.uuid).collect();
    for uuid in items.into_iter().chain(lists.iter().filter_map(|list| list.uuid)) {
        *counts.entry(uuid).or_default() += 1;
    }

    // Which lists have another as a member, by the UUID of that one.
    let mut users = Vec::new();
    let mut left = Vec::with_capacity(lists.len());
    let mut dropped = Vec::new();
    for (index, list) in lists.iter_mut().enumerate() {
        list.members.retain(|member| counts.contains_key(member));
        // This is also the order of their text.
        list.members.sort_unstable();
        list.members.dedup();
        let nested = list.members.iter().filter(|member| own.contains(member));
        users.extend(nested.map(|&member| (member, index)));
        left.push(list.members.len());
        if list.members.is_empty() && !list.can_be_empty {
            dropped.push(index);
        }
    }
    users.sort_unstable();

    let mut any_dropped = false;
    while let Some(index) = dropped.pop() {
        (stays[index], any_dropped) = (false, true);
        let Some(uuid) = lists[index].uuid else { continue };
        let count = counts.entry(uuid).or_default();
        *count = count.saturating_sub(1);
        if *count > 0 {
            continue;
        }
        counts.remove(&uuid);
        let first = users.partition_point(|&(member, _)| member < uuid);
        for &(_, user) in users[first..].iter().take_while(|&&(member, _)| member == uuid) {
            left[user] -= 1;
            if left[user] == 0 && !lists[user].can_be_empty {
                dropped.push(user);
            }
        }
    }

    if any_dropped {
        for list in lists {
            list.members.retain(|member| counts.contains_key(member));
        }
    }
    stays
}

/// Writes `(group ...)` as KiCad's writer does, with the members sorted.
impl ToSexpr for Group {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("group")?.with(self.name.to_sexpr(ctx)?);
        push_uuid(&mut list, self.uuid, ctx)?;
        push_flag(&mut list, "locked", self.locked, ctx)?;

        if let Some(lib_id) = &self.lib_id {
            list.push(pair("lib_id", lib_id, ctx)?);
        }

        let mut members: Vec<String> = self.members.iter().map(Uuid::to_string).collect();
        members.sort();
        list.push(
            members
                .into_iter()
                .fold(List::named("members")?, |list, member| list.with(Atom::string(member))),
        );
        self.custom_properties.encode_into(&mut list, ctx)?;
        Ok(list.into())
    }
}

/// Defines an enum of keywords, with an `Undefined` or other fallback for unknown ones.
macro_rules! keywords {
    ($(#[$meta:meta])* $name:ident, fallback $fallback:ident { $($(#[$vmeta:meta])* $variant:ident = $keyword:literal),* $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
        pub enum $name {
            $($(#[$vmeta])* $variant,)*
        }

        impl $name {
            /// The keyword written for this value.
            pub const fn keyword(self) -> &'static str {
                match self {
                    $(Self::$variant => $keyword,)*
                }
            }

            /// The value for `keyword`, or the fallback for an unknown one, as KiCad reads it.
            pub fn from_keyword(keyword: &str) -> Self {
                match keyword {
                    $($keyword => Self::$variant,)*
                    _ => Self::$fallback,
                }
            }
        }
    };
}

keywords! {
    /// What a geometric constraint requires. Unknown types are read as
    /// [`Undefined`](Self::Undefined), as in KiCad.
    ConstraintType, fallback Undefined {
        /// No known type. `undefined`.
        #[default]
        Undefined = "undefined",
        /// Two points coincide. `coincident`.
        Coincident = "coincident",
        /// A segment (or two points) is horizontal. `horizontal`.
        Horizontal = "horizontal",
        /// A segment (or two points) is vertical. `vertical`.
        Vertical = "vertical",
        /// Two segments are parallel. `parallel`.
        Parallel = "parallel",
        /// Two segments are perpendicular. `perpendicular`.
        Perpendicular = "perpendicular",
        /// Two segments lie on one line. `collinear`.
        Collinear = "collinear",
        /// Two points mirror each other about an axis. `symmetric`.
        Symmetric = "symmetric",
        /// Two segments have the same length. `equal_length`.
        EqualLength = "equal_length",
        /// Two arcs or circles have the same radius. `equal_radius`.
        EqualRadius = "equal_radius",
        /// A point lies on a segment's line. `point_on_line`.
        PointOnLine = "point_on_line",
        /// A point is a segment's midpoint. `midpoint`.
        Midpoint = "midpoint",
        /// A point stays where it is. `fixed_position`.
        FixedPosition = "fixed_position",
        /// A segment has a set length. `fixed_length`.
        FixedLength = "fixed_length",
        /// Two arcs or circles share a center. `concentric`.
        Concentric = "concentric",
        /// An arc or circle has a set radius. `fixed_radius`.
        FixedRadius = "fixed_radius",
        /// An angle between members. `angular_dimension`.
        AngularDimension = "angular_dimension",
        /// A line and a curve, or two curves, touch. `tangent`.
        Tangent = "tangent",
        /// An arc spans a set angle. `arc_angle`.
        ArcAngle = "arc_angle",
    }
}

impl ConstraintType {
    /// Whether the constraint's value is a length in millimeters (rather than an angle in
    /// degrees).
    pub const fn value_is_length(self) -> bool {
        matches!(self, Self::FixedLength | Self::FixedRadius)
    }
}

keywords! {
    /// The part of an item a constraint refers to. Unknown anchors are read as
    /// [`Whole`](Self::Whole), as in KiCad.
    ConstraintAnchor, fallback Whole {
        /// The whole item. `whole`.
        #[default]
        Whole = "whole",
        /// Its start. `start`.
        Start = "start",
        /// Its end. `end`.
        End = "end",
        /// Its midpoint. `mid`.
        Mid = "mid",
        /// Its center. `center`.
        Center = "center",
        /// Its radius. `radius`.
        Radius = "radius",
        /// One of its vertices. `vertex`.
        Vertex = "vertex",
    }
}

/// One item a constraint applies to: `(member "uuid" start)` or `(member "uuid" vertex 2)`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ConstraintMember {
    /// The item's UUID, or `None` if it could not be read (KiCad gives it a random UUID, which
    /// matches nothing). `None` is written as the nil UUID, which reads back as `None`.
    pub item: Option<Uuid>,

    /// The part of the item.
    pub anchor: ConstraintAnchor,

    /// For [`ConstraintAnchor::Vertex`], which vertex; -1 when not given.
    pub index: i32,
}

/// A geometric constraint between items: `(constraint (type parallel) (uuid ...) (members ...))`.
///
/// Like a [`Group`], it refers to items by UUID. KiCad does not write a constraint with no
/// members, but keeps members whose items are missing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Constraint {
    /// What the constraint requires.
    pub constraint_type: ConstraintType,

    /// The constraint's UUID. KiCad gives a constraint without one (or with one it cannot read) a
    /// random UUID when loading it.
    pub uuid: Option<Uuid>,

    /// The items it applies to.
    pub members: Vec<ConstraintMember>,

    /// The value of a dimensional constraint: millimeters when
    /// [`ConstraintType::value_is_length`], otherwise degrees.
    pub value: Option<f64>,

    /// Whether the constraint drives the geometry (rather than measuring it). Written only when
    /// not, as `(driving no)`.
    pub driving: bool,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

/// Reads `(constraint ...)` as KiCad's `parseCONSTRAINT` does.
impl FromSexpr for Constraint {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "constraint")?;
        let mut constraint = Self { driving: true, ..Self::default() };

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                "type" => {
                    constraint.constraint_type =
                        ConstraintType::from_keyword(&child.single::<String>(ctx)?)
                }
                "uuid" => constraint.uuid = decode_uuid(child, ctx)?,
                "members" => {
                    for member in child.children() {
                        let mut member = member?;

                        if member.head() != "member" {
                            return Err(member.unexpected());
                        }

                        // The nil UUID is how a missing reference is written.
                        let item = member
                            .next::<String>(ctx)?
                            .parse()
                            .ok()
                            .filter(|uuid: &Uuid| !uuid.is_nil());
                        let anchor = ConstraintAnchor::from_keyword(&member.next::<String>(ctx)?);

                        // Only a vertex may have an index.
                        let index = if anchor == ConstraintAnchor::Vertex {
                            member.next_atom::<i32>(ctx)?.unwrap_or(-1)
                        } else {
                            -1
                        };

                        member.finish()?;
                        constraint.members.push(ConstraintMember { item, anchor, index });
                    }
                }
                "value" => constraint.value = Some(child.single(ctx)?),
                "driving" => constraint.driving = child.single(ctx)?,
                "custom_property" => constraint.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        Ok(constraint)
    }
}

/// Writes `(constraint ...)` as KiCad's writer does.
impl ToSexpr for Constraint {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("constraint")?
            .with(List::named("type")?.with(Atom::symbol(self.constraint_type.keyword())?));
        push_uuid(&mut list, self.uuid, ctx)?;

        let mut members = List::named("members")?;

        for member in &self.members {
            let item = member.item.unwrap_or(Uuid::NIL);
            let mut entry = List::named("member")?
                .with(item.to_sexpr(ctx)?)
                .with(Atom::symbol(member.anchor.keyword())?);

            if member.anchor == ConstraintAnchor::Vertex {
                entry.push(member.index.to_sexpr(ctx)?);
            }

            members.push(entry);
        }

        list.push(members);

        if let Some(value) = &self.value {
            list.push(pair("value", value, ctx)?);
        }

        if !self.driving {
            list.push(pair("driving", &false, ctx)?);
        }

        self.custom_properties.encode_into(&mut list, ctx)?;
        Ok(list.into())
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        cva_kicad_common::BOARD_VERSION,
        cva_kicad_sexpr::{FileFormat, parse},
    };

    const BOARD: Context = Context::for_format(FileFormat::Board, BOARD_VERSION);
    const A: &str = "11111111-1111-1111-1111-111111111111";
    const B: &str = "22222222-2222-2222-2222-222222222222";

    #[test]
    fn members_that_are_left() {
        let id = |n: u32| {
            let mut uuid = Uuid::NIL;
            uuid.0[12..].copy_from_slice(&n.to_be_bytes());
            uuid
        };
        let resolve = |items: &[u32], lists: &[(u32, &[u32], bool)]| {
            let mut members: Vec<Vec<Uuid>> = lists
                .iter()
                .map(|(_, members, _)| members.iter().map(|&n| id(n)).collect())
                .collect();
            let mut all: Vec<MemberList<'_>> = lists
                .iter()
                .zip(&mut members)
                .map(|(&(uuid, _, can_be_empty), members)| MemberList {
                    uuid: (uuid != 0).then(|| id(uuid)),
                    members,
                    can_be_empty,
                })
                .collect();
            let stays = resolve_members(items.iter().map(|&n| id(n)), &mut all);
            stays.into_iter().zip(members).map(|(stays, m)| stays.then_some(m)).collect::<Vec<_>>()
        };
        let kept = |members: &[u32]| Some(members.iter().map(|&n| id(n)).collect::<Vec<_>>());

        assert_eq!(resolve(&[1, 2], &[(9, &[2, 3, 1, 2], false)]), [kept(&[1, 2])]);
        // 10 has nothing, so 11 has nothing left, but 12 has.
        let nested: &[(u32, &[u32], bool)] =
            &[(12, &[11, 1], false), (11, &[10], false), (10, &[5], false), (0, &[], false)];
        assert_eq!(resolve(&[1], nested), [kept(&[1]), None, None, None]);
        // Some do not need members.
        assert_eq!(resolve(&[], &[(11, &[10], false), (10, &[5], true)]), [kept(&[10]), kept(&[])]);
        assert_eq!(resolve(&[], &[(11, &[10], true), (10, &[5], false)]), [kept(&[]), None]);
        // Two with the same UUID, of which one is left, and one in itself.
        let same: &[(u32, &[u32], bool)] =
            &[(9, &[10], false), (10, &[5], false), (10, &[1], false)];
        assert_eq!(resolve(&[1], same), [kept(&[10]), None, kept(&[1])]);
        assert_eq!(resolve(&[], &[(9, &[9], false)]), [kept(&[9])]);

        // Looking at all of these for each that is dropped would take minutes.
        let chain: Vec<[u32; 1]> = (2..50_002).map(|n| [n]).collect();
        let chain: Vec<(u32, &[u32], bool)> =
            chain.iter().map(|next| (next[0] - 1, &next[..], false)).collect();
        assert!(resolve(&[], &chain).iter().all(Option::is_none));
        assert!(resolve(&[50_001], &chain).iter().all(Option::is_some));
    }

    #[test]
    fn groups() {
        let src = format!(
            "(group \"G\" (uuid \"{A}\") (locked yes) (lib_id \"lib:block\") (members \"{A}\" \"{B}\"))"
        );
        let group = Group::from_sexpr(&parse(&src).unwrap(), &BOARD).unwrap();
        assert_eq!(group.to_sexpr(&BOARD).unwrap().to_string(), src);

        // Legacy forms: a bare `locked`, `id`, escaped slashes, unsorted and malformed members.
        let legacy = format!(
            "(group locked \"\" (id {B}) (lib_id \"a{{slash}}b:c\") (members \"{B}\" \"x\" \"{A}\"))"
        );
        let group = Group::from_sexpr(&parse(&legacy).unwrap(), &BOARD).unwrap();
        assert!(group.locked);
        assert_eq!(group.lib_id.as_deref(), Some("a/b:c"));
        assert_eq!(group.members, [A.parse().unwrap(), B.parse().unwrap()]);
        let written = group.to_sexpr(&BOARD).unwrap();
        assert!(written.to_string().contains(&format!("(members \"{A}\" \"{B}\")")));
        assert_eq!(Group::from_sexpr(&written, &BOARD).unwrap(), group);

        assert!(Group::from_sexpr(&parse("(group name)").unwrap(), &BOARD).is_err());
        assert!(Group::from_sexpr(&parse("(group (layer \"F.Cu\"))").unwrap(), &BOARD).is_err());
    }

    #[test]
    fn constraints() {
        let src = format!(
            "(constraint (type fixed_length) (uuid \"{A}\") (members (member \"{A}\" start) (member \"{B}\" \
             vertex 2) (member \"{B}\" vertex -1)) (value 2.5) (driving no))"
        );
        let constraint = Constraint::from_sexpr(&parse(&src).unwrap(), &BOARD).unwrap();
        assert!(constraint.constraint_type.value_is_length());
        assert_eq!(constraint.members[2].index, -1);
        assert_eq!(constraint.to_sexpr(&BOARD).unwrap().to_string(), src);

        // Unknown types and anchors read as KiCad reads them; only vertices have an index.
        let odd = format!(
            "(constraint (type twisted) (members (member \"{A}\" side) (member \"{A}\" vertex)))"
        );
        let constraint = Constraint::from_sexpr(&parse(&odd).unwrap(), &BOARD).unwrap();
        assert_eq!(constraint.constraint_type, ConstraintType::Undefined);
        assert_eq!(constraint.members[0].anchor, ConstraintAnchor::Whole);
        assert_eq!(constraint.members[1].index, -1);
        assert!(constraint.driving);

        // A member that could not be read is written as the nil UUID and reads back the same.
        let malformed = "(constraint (type parallel) (members (member \"invalid\" start)))";
        let constraint = Constraint::from_sexpr(&parse(malformed).unwrap(), &BOARD).unwrap();
        assert_eq!(constraint.members[0].item, None);
        let written = constraint.to_sexpr(&BOARD).unwrap();
        assert_eq!(Constraint::from_sexpr(&written, &BOARD).unwrap(), constraint);

        let bad = format!("(constraint (members (member \"{A}\" start 2)))");
        assert!(Constraint::from_sexpr(&parse(&bad).unwrap(), &BOARD).is_err());
    }
}
