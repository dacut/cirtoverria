# KiCad designs as entities and components

This document describes a data model for an electronics design program that does not work the way
KiCad does inside, but leaves room for reading and writing KiCad's files. It follows the idea of an
*entity-component system* (ECS): an object is only an ID, and all that is known about it is attached
to this ID in separate pieces. So a later feature, a plugin, or another program can attach something
new to a resistor, a net, or a pad, and the code for resistors, nets, and pads does not have to
know.

It is for people who design such a program. It assumes no particular language, though there is one
sketch in Rust. It builds on two other documents:

- [KiCad file formats](kicad-file-formats.md) says what is in the files.
- [How KiCad's editors behave](kicad-behavior-quirks.md) says what KiCad does on the screen.

Facts about KiCad that matter for an import or export, or that explain why this design does
something in another way, are marked like this:

> **Quirk:** Something that KiCad does, and that you would not expect.

## Contents

1. [About this document](#1-about-this-document)
2. [The idea in short](#2-the-idea-in-short)
3. [Entities](#3-entities)
4. [Components](#4-components)
5. [Attaching something new](#5-attaching-something-new)
6. [Changes and systems](#6-changes-and-systems)
7. [Schematics, boards, and revisions](#7-schematics-boards-and-revisions)
8. [Design rules and fabrication lines](#8-design-rules-and-fabrication-lines)
9. [How KiCad's data maps to it](#9-how-kicads-data-maps-to-it)
10. [Importing from and exporting to KiCad](#10-importing-from-and-exporting-to-kicad)
11. [Storage and code](#11-storage-and-code)
12. [What this design costs](#12-what-this-design-costs)
13. [Where to start](#13-where-to-start)

## 1. About this document

### What is given

These are requirements. Everything else here is a proposal for how to meet them:

- **Anything can be attached to anything**, now or later, without a change to what it is attached
  to.
- **Schematic and board are separate**, and one schematic can have several boards, for example for
  different form factors.
- **A board stays with the revision of the schematic that it was made from.** Years later, somebody
  has to be able to take a device that came back under warranty and see what is on it.
- **Design rules are objects of their own.** Each fabrication line has a set of them, which is
  stored outside of the project. The project has a copy for when there is no connection.
- **A board is made for one fabrication line at a time**, and inherits its rules. The project can
  add rules of its own. They can also allow more than the line does, if the rule itself is marked as
  doing so. A board can be moved to another line, and whatever breaks the rules there is then
  reported as a violation.
- **KiCad is at most a format for import and export.** Whether there will be either is open. Nothing
  may depend on it, and nobody expects that KiCad's files can carry all of a design.

### How far to trust it

**This design has not been built.** It is a proposal. Only the sketch in [section
11](#a-sketch-in-rust) has been compiled and run. What is said about KiCad has a better base: it
comes from the two documents above, and from reading KiCad's source as it was at the end of November
2026, shortly before the release of KiCad 11. The table about [what happens to an
item](#if-somebody-wants-to-go-back-and-forth) when it is edited in KiCad and the remark about "Save
As" come only from the source, and were not tried out in the program.

Names of component types, such as `core.transform`, are suggestions.

### Words

Two words have another meaning in electronics than in software. This matters, because both meanings
come up in the same program:

| Word | Meaning here |
|---|---|
| entity | Something with an identity. It is only an ID |
| component | A piece of data that is attached to an entity. **Never** a resistor or a chip |
| component type | What kind of data it is, such as `core.transform`. It has a name and a [descriptor](#descriptors) |
| part | A resistor, a chip, or a connector: what has a reference such as `R1` |
| system | Code that works on all entities with certain components |
| extension | Component types and systems that the rest of the program does not know |
| placement | A symbol, wire, or label that is drawn in a schematic file |
| page | One use of a schematic file in a design. A file that is used twice makes two pages |
| occurrence | A placement as it is on one page |
| terminal | A numbered pin of a part, such as pin 3 of `U1` |
| revision | The state of a schematic or a board at one time. It never changes |
| device | One board that was built, which somebody can hold in the hand. It has a serial number |
| rule set | Design rules that belong together and come from one place |
| fabrication line | One way to have a board made: a product or service of a manufacturer that has its own rules. One manufacturer can have many |

Use "part" and "component" like this in the code too, from the first day. KiCad's own "component
classes" are classes of parts.

### Notation

Entities are shown with their components below them. `→` is a reference to another entity:

```text
r1
    part.reference      R1
    acme.supplier       → supplier-17
```

IDs are shortened to names such as `r1`. `acme.` stands for an extension from somebody else.

## 2. The idea in short

### What gets in the way in KiCad's model

In KiCad, a pad is an object with everything in it that a pad can have. This is easy to understand,
but each new idea has to go through all of the program:

| In KiCad | What follows from it |
|---|---|
| An item has a fixed list of properties, both in memory and in the file | Something new, such as delays in pads or protection of vias, changes the item, the reader, the writer, and the format version |
| Files with an unknown element are refused | Nobody else can add anything, except as text in fields and custom properties |
| The same idea is built once for each kind of item. A schematic symbol has `in_bom`, a footprint has `exclude_from_bom` | Two implementations with opposite meanings |
| What differs between uses is a fixed list too. A [variant](kicad-file-formats.md#variants) can change `dnp` and fields, but not a position | Each new property raises the question whether variants can change it, and mostly the answer is no |
| Some things exist only as text that several items have in common. Two units belong to one part because both say `U1` | There is no object to attach something to |

The last one is the most important. An ECS alone does not solve it: if there is no entity for a part
or a net, nothing can be attached to it. So this design adds entities where KiCad only has names.

### The rules

1. **An entity is only an ID.** It has no type. What it is follows from what is attached to it.
2. **A component is a value.** It is replaced as a whole, and has no identity of its own.
3. **There is at most one component of each type on an entity.** If there can be several, they are
   [entities of their own](#several-of-the-same-kind).
4. **Component types are named and described at run time.** The descriptor says what happens when an
   entity is copied, deleted, split, or merged. General code only looks at the descriptor.
5. **Unknown component types are kept.** They are copied, undone, and saved like all others.
6. **Not there means not set.** The default comes from somewhere else, and is not filled in.
7. **References go in one direction.** The other direction is an index that can be made again.
8. **What can be worked out is not part of the design.** It is kept apart, and can be thrown away.
9. **All changes are transactions** of components that are set or removed.
10. **Old revisions never change.** A board refers to a revision of its schematic, and not to what
    the schematic is now.
11. **KiCad stays at the edge.** Only the code for import and export knows it, and the rest works
    without that code.

Rules 4 and 5 are what makes the design open for later. The others are there to keep this from
turning into chaos.

### How it differs from an ECS in a game

Most writing about ECS is about games, where it is used for speed: thousands of objects change 60
times a second. Here, the reason is that things can be attached. Some of the usual advice does not
apply:

| In a game | Here |
|---|---|
| Entities live while the game runs, and IDs are used again | Entities live for years. IDs are saved, and never used again |
| Systems run all the time | Systems run after a change, and only on what changed |
| How components are laid out in memory is the main topic | It hardly matters at first. See [storage](#how-to-store-it) |
| The program knows all component types | It does not |
| There is no undo, and mostly no second author | Both are needed from the start |

## 3. Entities

### IDs

Use 128 bits, and never use an ID twice. **Do not use KiCad's UUID as the ID of your entity**, even
though it looks made for it. Keep it in a component (`kicad.origin`), and look it up there:

> **Quirk:** KiCad's UUIDs are not unique enough. Two items in one file can have the same one, two
> schematic files have the same ones after somebody copied a file, and so do two projects after
> "Save As". Text that is not a UUID gets a new random one each time that the file is read. Items
> in symbol libraries have none at all.

When you import something for the first time, make the ID from the project's ID, the path of the
file in the project, and KiCad's UUID, with a UUID of version 5 (a hash of a name). For library
items, use the name of the library and the symbol, and the place in the file. Parts and nets, which
have no UUID in KiCad, get theirs from their first occurrence or terminal. Then two imports of the
same project give the same IDs. Repair [duplicates](kicad-file-formats.md#repairs-after-loading)
first. From then on, the ID has no meaning, and is **not** computed again when the file is renamed.
What is made later in your program gets a random ID, except where this document says that it is a
hash.

### What is an entity, and what is not

Something is an entity if one of these is true:

- Somebody can select it, point to it, or talk about it.
- There can be several of it on the same owner.
- Something else refers to it.
- You can imagine that somebody wants to attach something to it.

| Entity | Not an entity |
|---|---|
| Parts, nets, terminals, pages | The number of a pin |
| Symbols, wires, labels, sheets, texts | The two ends of a wire |
| Fields of a symbol, as each has a position and can be selected | The size and font of a text |
| Pads, tracks, vias, zones, footprints | The corners of a zone, and the pieces of its fill |
| Library symbols, footprint definitions, net classes, layers, design rules | A color |
| Variants, comments, violations that somebody accepted | The list of what is selected |

A zone can have a hundred thousand corners. Keep them in one component. If something has to refer
to a corner, as KiCad's [constraints](kicad-file-formats.md#constraints) do, use the entity and the
number of the corner.

### Placement, occurrence, part

This is the hardest part of KiCad's data, and the one where a good choice of entities helps most. A
schematic file can be used several times in a design. A symbol in it is then several parts. On the
other hand, several symbols can be the units of one part. So there are three levels:

| Level | How many | What belongs here |
|---|---|---|
| **Placement**: the symbol as it is drawn in the file | One for each symbol in a file | Position, library symbol, fields, `dnp` |
| **Occurrence**: the placement on one page | One for each placement and page | Which part it is, and which unit |
| **Part**: what is `R1` in this circuit | One for each reference | The reference, and all that is only true for this one part |

For example, a file with one amplifier `U?` that has two units, used on two pages, has two
placements, four occurrences, and two parts.

An occurrence points to its placement and to its page. **A page is itself an occurrence**, namely
that of a sheet symbol on the page above:

```text
page-root
    sch.occurrence      placement → root file
page-a
    sch.occurrence      placement → sheet symbol A, page → page-root
o1
    sch.occurrence      placement → symbol, page → page-a
    sch.unit_of         part → u1, unit 1
```

With this, KiCad's paths such as `/ROOT/SHEET_A` are nothing special. They are what you get if you
go up from an occurrence and collect the UUIDs. One set of functions works for symbols and sheets.

**Do not create all occurrences.** Symbols and sheets need them. A wire on a page only needs one
when somebody attaches something to it. To make this possible at any time, the ID of an occurrence
is a hash of the IDs of its page and its placement. Then everybody who needs this occurrence gets
the same ID, even if two people attach something at the same time.

> **Quirk:** KiCad has no parts. Symbols are units of one part if they have the same reference. When
> you import a design, make one part from all occurrences with the same reference, if they have
> different units of the same library symbol. If the same unit comes up twice, make two parts and
> report it: this is an error in the design, but a common one. Symbols without a number (`U?`)
> cannot be grouped, so each is a part of its own.

Symbols whose reference starts with `#`, such as power symbols, are not parts. They have occurrences
without a part. Keep their references in a component of the occurrence, for exports to KiCad.

A part belongs to the schematic. The `R1` on one of its boards is a footprint, and the `R1` on a
device is a piece of ceramic. All three are different entities. See
[section 7](#7-schematics-boards-and-revisions).

### Terminals

A schematic symbol has pins, and a footprint has pads. What they have in common is the number: pin 3
of the symbol is pad 3 of the footprint, unless there is a pin map. Make this an entity: a
**terminal** is a part and a pin number. Its ID is a hash of both, so that it does not have to be
created before somebody needs it.

Nets are sets of terminals. Something that is attached to a terminal, such as "at most 20 mA", is
found from the schematic and from the board, and stays when the symbol is replaced with another one
that has the same number.

> **Quirk:** A number of a pin is any text. Several pins of a symbol can have the same number, and
> one [stacked pin](kicad-file-formats.md#pins) can have several numbers, such as `[1,3]`. The first
> case is one terminal, and the second is several.

### Nets

Nets are what people most want to attach something to: a voltage, a maximum current, a comment. They
are also the worst thing to attach something to, because they are not in the file. They follow from
wires and labels, and are found again after each change. A net called `Net-(R1-Pad2)` changes its
name if somebody renames `R1`.

So a net has to be an entity that outlives this. Each net entity remembers its **anchors**: the
terminals and label names that it had last. They are saved with the design. After each change to
connections:

1. Work out the groups of connected things, as if there were no nets yet.
2. Count for each net and each group how many terminals they have in common.
3. Go through the pairs, those with the most in common first, and give the group to the net if both
   are still free. If two are equal, a net with the same name as the group comes first, then the one
   with the lower ID. Do this for active nets, and after that for dormant ones (see step 6).
4. Give groups that are left to nets that are left and have the same name from a label.
5. Groups that are still left are new nets. If most of its terminals come from another net, this was
   a **split**.
6. Nets that are left have no group any more. If there is something attached to them, keep them as
   **dormant** nets with the anchors that they had. If their terminals are now on another net, this
   was a **merge**. If nothing is attached, delete them.
7. Set the anchors of all active nets to what they have now.

Dormant nets are there for accidents. Somebody drags a wire over a pin, and `SDA` is on `GND`. `GND`
has more terminals and stays, and `SDA` becomes dormant with everything that is attached to it. When
the wire is moved away, `SDA` gets its terminals back in step 3, and is what it was before. Show
dormant nets somewhere, so that people can delete them or move what is attached.

Do all of this in the same transaction as the change that caused it. Then undo brings back the
anchors too.

### Relations

A relation is a component with a reference in it. These are enough for KiCad's data:

| Component | Meaning | If the target is deleted |
|---|---|---|
| `core.parent` | It is a piece of the target, and moves with it. A pad and its footprint, a field and its symbol | Delete it too |
| `core.about` | It says something about the target. A comment and its part | Its descriptor decides |
| `core.member_of` | It is in a group | Remove this component |
| `sch.occurrence` | See [above](#placement-occurrence-part) | Delete it too |
| `sch.unit_of` | Which part it is | Remove this component |
| `pcb.footprint_of` | Which part a footprint is | Cannot happen: the part is in a [revision](#a-board-and-its-schematic) |
| `pcb.net` | Which net copper belongs to | Cannot happen either, except for nets that only the board has |

- Store only the direction from the many to the one: the pad knows its footprint. The list of pads
  of a footprint is an index.
- KiCad's groups are the other way around: the group has a list. An item can only be in one group,
  so `core.member_of` on the item says the same, and two people can add items to the same group
  without a conflict.
- Check for loops when `core.parent`, `core.member_of`, or `sch.occurrence` change. Two changes
  that are both fine can make a loop together.
- If a relation has something to say itself, such as "the replacement for, but only up to 50 °C",
  make it an entity with two references.

## 4. Components

### Descriptors

Each component type has a descriptor. It is data, and not code, so that a program can work with
types whose code it does not have:

| Entry | Meaning |
|---|---|
| Name | `namespace.name`. The namespace belongs to whoever defines it. Never use a name for something else later |
| Version | Counts up when the meaning of the value changes |
| Shape | The fields of the value and their types, with units. JSON Schema or something like it |
| References | Which fields refer to entities, if they mean the current state or [a revision](#references-to-a-revision), and what happens when the target is deleted: delete the entity, remove this component, or keep |
| Level | What it belongs on: placement, occurrence, part, terminal, net, and so on. For checking, and for menus |
| On copy | Copy it, leave it out, or make a new value |
| On split | Both get it, or only the one that keeps the ID |
| On merge | See [below](#what-happens-during-edits) |
| Lookup | Where to look if it is not there. See [below](#not-there-default-and-inherited) |
| Kind | Part of the design, derived, or only on this screen |

**Store the descriptors of extensions in the design**, next to the data. Somebody who opens the
design without the extension can then still copy and delete things correctly.

### How to cut them

If components are too large, you are back at KiCad's items. If they are too small, each function has
to put them together again. Two questions help:

- **Can it be there without the other?** A width makes sense without a net. A drill size does not
  make sense without a shape of the drill.
- **Would two people change them independently?** Somebody moves a part while somebody else changes
  its value. If these are different components, there is no conflict.

And the other way around: **values that are only right together belong in one component.** The
start, middle, and end of an arc are one. If they were three, two people could change one each, and
the result would be an arc that nobody has drawn.

Do not make a component "symbol" with the data of a symbol in it. Make `sch.symbol`, which only says
which library symbol is shown, and take the rest from components that others use too.

### Components that most things share

| Component | Contents | KiCad's elements |
|---|---|---|
| `core.transform` | Position relative to the parent, angle, mirrored or not | `at`, `mirror`, `transform` |
| `core.shape` | A line, arc, circle, rectangle, curve, or polygon with holes | `start`, `mid`, `end`, `center`, `pts` |
| `core.stroke`, `core.fill` | Width, style, and color | `stroke`, `fill`, `width` |
| `core.text` | The text as it was typed, with its variables | Value of a field, `text`, name of a label |
| `core.text_style` | Font, size, thickness, justification | `effects` |
| `core.name` | A name that others use to find it | Names of groups, zones, layers |
| `core.field` | That it is a field, and its name | `property` |
| `core.layers` | Set of layers | `layer`, `layers` |
| `core.hidden`, `core.locked` | | `hide`, `locked` |
| `part.reference` | Prefix, number, and whether it was given by hand | `reference` in `instances` |
| `part.dnp`, `part.in_bom`, `part.on_board`, `part.in_pos_files`, `part.in_simulation` | Yes or no. One component each, since variants change them one by one | `dnp`, `in_bom`, `exclude_from_bom`, and so on |

Notice what is **not** in this list: there is no "text of a label" and "text of a field". Both are
`core.text`. A function that searches, replaces, or expands variables works on both, and also on the
text of an extension that does not exist yet.

### Positions

`core.transform` is the only place for positions, directions, and anything else that has to move.
This one rule saves a lot of trouble: moving, turning, and mirroring do not need to know extensions.

- An extension that needs a place on the sheet, such as a test point or a note with an arrow, makes
  an entity with `core.transform` and a `core.parent`. It does **not** put coordinates in its own
  component.
- Positions are relative to the parent. Positions on the sheet or the board are derived.
- Use integers in [KiCad's internal units](kicad-file-formats.md#units-and-coordinates), 100 nm for
  schematics and 1 nm for boards. Using 1 nm for both is fine too, as this is exact. Coordinates of
  schematics then do not fit in 32 bits, so use 64.
- Angles can be floats, but multiples of 90° should be exact.

> **Quirk:** KiCad mixes coordinates that are relative with ones that are not. Positions of fields
> in schematics are absolute, but their angles are relative. In footprints it is the other way
> around: positions of pads are relative, and their angles are absolute. The fills of zones in
> footprints are in board coordinates. Change all of this to one convention when reading, and back
> when writing.

### Not there, default, and inherited

A component that is not there means that nothing was said about this. It does not mean "no", "0", or
the default. This fits KiCad well, where many settings have
[three states](kicad-file-formats.md#booleans).

To get the value that applies, ask a **lookup** function, and not the entity itself. It takes an
entity, a component type, and a variant, and returns the value *and where it comes from*. The user
interface needs the second to show "0.2 mm, from the board" and to offer to go there.

The descriptor says where to look:

| Example | Where to look, one after another |
|---|---|
| Solder mask margin of a pad | Pad, footprint, board |
| Value of an occurrence | [Override](#variants) for the variant, occurrence, placement |
| Value of a part | Its occurrences, in the order of their units. The first that is not empty |
| Value of a footprint | Override for the [board](#a-board-and-its-schematic), then the value of the part in the revision that the board implements |
| Width for a new track | All [design rules](#how-rules-come-together) that apply here |

And how several values come together:

- **The nearest one wins.** This is the normal case.
- **Any "yes" wins**, or **any "no" wins**. If a sheet is marked `dnp`, all that is in it is not
  populated, whatever the symbols say. The same holds for `in_bom no`, for `on_board no`, for
  exclusion from simulation, and for [rule areas](kicad-file-formats.md#rule-areas).
- **The strictest one wins.** [Limits](#how-rules-come-together) are like this, such as the smallest
  clearance.
- **All are kept.** A net has all classes that anybody gave it.

An extension can use the same: a maximum temperature can be on a part, on a sheet, or on the
project, without any new code.

> **Quirk:** Each unit of a part has its own fields in KiCad, and they can disagree. The netlist
> takes each field from the unit with the lowest number in which it is not empty. If two symbols
> have the same unit, the lower UUID wins. Do the same when you look up a value, and warn if the
> units have different ones.

### Variants

A variant is an entity with a name. What is different in it is in **override** entities, which have
the same types of components as what they change:

```text
low-cost
    core.name           Low cost
    design.variant
x1
    core.override       of → o2, in → low-cost
    part.dnp            yes
```

"In the variant Low cost, `o2` is not populated." The ID is again a hash, of the target and the
variant. The lookup function goes to overrides first. Nothing else has to know about variants, and
**each** component type can be overridden, also those of extensions: a supplier that is only used in
one variant needs no new code.

A variant is not a revision and not another board. See
[the difference](#variant-board-or-revision). KiCad can only store
[some of these](kicad-file-formats.md#variants).

An override can also have to say that something is *not* there. Have a special value for "removed"
in the storage. Do not leave it to each component type.

### Several of the same kind

A part can have three suppliers, and a net two comments. There are two ways:

- **A list in one component**, if the entries mean nothing on their own, their order matters, and
  one person usually changes all of them at once. The corners of a polygon are like this.
- **An entity for each**, with `core.about`, in all other cases. Each can then have its own author,
  can be deleted on its own, and can have things attached to it.

If in doubt, use entities. A list that has to become entities later is a change to the format.

### Derived data

Net names, positions on the board, bounding boxes, fills of zones, and violations follow from other
data. Keep them in components too, so that systems and extensions can use them in the same way, but
keep them apart:

- They are not saved with the design, are not part of undo, and are not sent as changes. A cache on
  disk is fine if it can be deleted without loss.
- Nobody but the system that makes them may write them.
- Each needs a rule for when it is out of date.

> **Quirk:** Fills of zones are derived, but KiCad saves them, and they are what gets manufactured.
> They can be out of date without notice. So take them from the file as they are, together with a
> hash of what they depend on at that moment. Show and export them unchanged, and only replace them
> when the user fills the zones again. Your own algorithm will not give exactly the same result.
> This makes fills an exception: save them with the design.

### What makes a symbol a symbol

An entity has no type, but code needs to know what it can count on. A **profile** is a list of
component types that belong together:

| Profile | Must have | Often has |
|---|---|---|
| Track | `pcb.track`, `core.shape` (line or arc), `core.layers`, `pcb.width` | `pcb.net`, `core.locked` |
| Placed symbol | `sch.symbol`, `core.transform`, `core.parent` | `sch.body_style`, `part.dnp` |
| Field | `core.field`, `core.text`, `core.parent` | `core.transform`, `core.text_style`, `core.hidden` |

`pcb.track` and `sch.symbol` say what is meant. A line on a copper layer with a width can also be a
drawing, so do not guess it from the other components.

Profiles are for checking, for menus, and for creating things. They do **not** forbid anything:
other components are always allowed. If something is missing, report it, and have systems skip the
entity. Do not crash: with several authors and with extensions, this will happen.

## 5. Attaching something new

### An example

Somebody writes an extension that checks if resistors get too hot. It needs a limit for each part,
and a measured value for some of them. It defines two component types:

```text
thermal.max_power
    version             1
    shape               { watts: number }
    level               part, placement
    on copy             copy
    on merge            keep both and ask
    lookup              part, then its occurrences and their placements
thermal.measurement
    version             1
    shape               { watts: number, ambient: number, on: date }
    level               its own entity, with core.about
    on copy             leave out
```

A user sets a limit for the resistor in the file, which is used on two pages, and measures one of
the two parts on a board. The measurement refers to the footprint on that board, since the same
resistor gets hotter on a smaller board:

```text
symbol                                  the placement
    sch.symbol              Device:R
    thermal.max_power       0.25 W
r1                                      the part on the first page
    part.reference          R1
f1                                      its footprint on the small board
    pcb.footprint_of        → r1
m1                                      a measurement
    core.about              → f1, in revision 3 of the small board
    thermal.measurement     0.19 W at 25 °C
```

The extension finds a limit of 0.25 W for `R1` and for `R101`, and a measurement for only one of
them. A system goes through all parts, compares, and makes violations, which appear in the same list
as all others.

These parts of the program did **not** change, and do not know that this extension exists:

- The definition of symbols and parts.
- Copy and paste, which copies the limit and leaves out the measurement.
- Undo, saving, and working together.
- Variants. The limit can be different in one of them.
- The list of properties in the user interface, which can show a simple form from the shape.
- Boards and revisions. A new revision has the limit too, and old ones stay as they are.

### What to attach it to

This is the most important decision for an extension. Attach something to what it is **about**, and
not to what is easy to click on:

| It is about | Attach it to | Not to |
|---|---|---|
| This one resistor in the circuit, on whatever board | The part | The symbol, which can be several parts |
| This resistor on this board, such as its temperature or a note about its place | The footprint | The part, which other boards have too |
| A piece that was built, such as a repair | The [device](#devices) | The board, of which there are a thousand |
| Every use of this circuit, such as "must be a film capacitor" | The placement | The part, since the next use would not have it |
| All resistors of this type | The library symbol, or an entity for the type | Each part |
| A signal, such as its voltage | The net | A wire or track. They are split, merged, and replaced all the time |
| One end of a signal, such as its current | The terminal | The pin that is drawn, or the pad |
| How something looks in the schematic | The placement | |
| A place on the board, such as "keep this area cool" | An entity of its own with `core.shape` | The parts that are there now |
| A piece of copper, such as a fixed width | The track, with a policy for splitting | |
| The design as a whole | The entity of the design | A text that is somewhere on the first page |

When the user clicks on a wire and wants to add a comment, ask or show whether this is about the
wire or about the net. Most often it is the net.

### What happens during edits

General commands ask the descriptor what to do. Extensions do not get called:

| Command | Policies | If the descriptor says nothing |
|---|---|---|
| Copy, paste, duplicate | Copy, leave out, new value | Copy |
| Delete the target of a reference | Delete the entity, remove the component, keep | Keep, and report it |
| Split, such as a wire that gets a junction | Both, or only the one that keeps the ID | Both |
| Merge of two wires or tracks | See below | Keep both and ask |
| Replace, such as another library symbol for the same part | Keep, remove | Keep |

For merging, there are four cases. If only one of the two has the component, or if both are equal,
there is nothing to decide. If they differ:

- **Refuse to merge.** This is right for all that can be seen or that has a meaning for
  manufacturing. KiCad does not merge wires with different colors either.
- **Union**, for sets.
- **The one that stays wins**, if it does not matter.
- **Keep both and ask.** Attach the second one to an entity with `core.about` and a mark, and show
  it to the user. This is the right choice if you know nothing, since nothing is lost.

When something is copied, references within the copied things point to the copies, and all others
stay as they are. This works for unknown types too, as the descriptor says where the references are.

### Unknown component types

A program will read designs with component types whose code it does not have. It should:

- Keep the value as it is, byte for byte if possible. Do not sort keys or round numbers.
- Use the descriptor that is stored in the design for copying, deleting, splitting, and merging. If
  there is none, use the last column of the table above.
- Show that something is there: "2 more properties from *thermal*".
- Never change the value, except to replace IDs when copying.

The same holds for a **known type with a newer version**. Treat it like an unknown one, and do not
try to understand half of it.

### Rules for extensions

- Only define types in your own namespace. Read those of others, but only write them through
  commands that their owner offers.
- Do not depend on a component being there. Skip entities where it is not.
- Do not store what can be worked out, and do not copy values of others into your own component. The
  copy will be wrong soon.
- No coordinates and no lists of entity IDs that are not declared as references. General code cannot
  see them.
- If your data makes no sense without the extension, say so in the descriptor. The program can then
  warn before somebody edits without it.
- To change a shape, count up the version, and have a function that converts the old one. To change
  a meaning, use a new name.

## 6. Changes and systems

### Transactions

Everything that changes the design is a list of these steps:

```text
set      ENTITY  COMPONENT_TYPE  VALUE
remove   ENTITY  COMPONENT_TYPE
delete   ENTITY
```

There is no "create": an entity exists as soon as it has a component. There are few steps, and they
are the same for all types, so all that works on transactions also works for extensions.

A **command** is what the user wants, such as "drag these by 5 mm". Code turns it into a
transaction, with all that follows from it: wires that become longer, junctions, and net entities.
Check the transaction as a whole before it is applied, and refuse it if it would break a rule such
as "no loops". States in between are not checked, and nobody sees them.

### Undo

For each step, remember the value that was there before. Undo is a transaction that sets these
values again. This is all, and it includes extensions.

- One command is one step to undo, together with its
  [consequences](kicad-behavior-quirks.md#tidying-up-after-edits).
- What is deleted comes back with the same ID, so that references to it are right again.
- A new revision is not undone. It is a fact that it was made.
- Derived data is worked out again and not restored. The exception is the anchors of
  [nets](#nets), which are part of the design for this reason.

### Several people at once

The unit of a conflict is one component on one entity. If one person moves `R1`, another changes its
value, and a third attaches a comment, all three changes are fine in any order.

- If two people change the same component, the later one wins, or is refused. Decide this once and
  for all types. To merge the inside of a value is only worth it for long texts and large polygons.
- Undo of a person sets back only components that still have the value that this person gave them.
- Some rules are about several entities: two parts with the same reference, or a loop of parents.
  These can be broken by two changes that are fine alone. Either check them in one place that all
  transactions go through, or allow the state and report it. Allow it for duplicate references, and
  do not allow it for loops.
- Send transactions, or commands, but not whole entities. A whole entity overwrites what somebody
  else attached a moment ago.

### Systems

A system reads some component types and writes others. Say which ones, for each system. Then the
program can work out the order, run only what is needed, and find two systems that write the same
type.

| System | Reads | Writes (all derived, except where noted) |
|---|---|---|
| Absolute positions | `core.transform`, `core.parent` | `core.world_transform` |
| Connection points | Positions, library pins, wires, labels | `sch.connection_points` |
| Connections | Connection points, pages | Groups of terminals |
| Net identity | Groups, anchors | Net entities and `net.anchors`, both **part of the design** |
| Net names | Groups, labels, references | `net.name` |
| Net classes | Names, patterns, directives | `net.classes` |
| Shown text | `core.text`, variables, variant | `core.shown_text` |
| Zone fill, only when asked | Zones, copper, rules | `pcb.zone_fill`, which is [saved](#derived-data) |
| Checks | Most of it | Violations |

- **Keep track of what changed**, by entity and component type. A counter for each change is enough:
  a system remembers up to where it has seen. If only `acme.` components changed, connections do not
  have to be worked out again.
- **The result must not depend on the order** in which entities are stored or visited. Sort by
  something that means something, and by ID at the end. Otherwise, two computers get different net
  names from the same design.
- **Do not make everything a system.** To add an ordinary function that is called by a command is
  fine. A system is for what has to be true after each change, whoever made it.

### Violations

A violation is an entity with `core.about` for the things that it is about. It is derived, so it
disappears when its reason does. When somebody accepts it, this is a new entity that is part of the
design, with the name of the check, the things it is about, the comment, and the author. If it is
about a design rule, it also has the rule and its limit. The next run compares the two. So what was
accepted for one [fabrication line](#changing-the-fabrication-line) is reported again for another.

KiCad's [exclusions](kicad-file-formats.md#exclusions) are the same idea, with UUIDs and a position.
An extension that has checks of its own gets this for free.

## 7. Schematics, boards, and revisions

KiCad has one board for each schematic, with the same file name, and knows a revision only as a text
in the title block. This is the place where a new model gains the most, so do not take over KiCad's
idea here.

### Variant, board, or revision

There are three ways in which two products can be different, and they are easy to confuse:

| | What is different | Example |
|---|---|---|
| **Variant** | Which parts are fitted, or their values. The copper is the same | A cheap version without the radio |
| **Board** | The layout. The circuit is the same | A round board and a long one |
| **Revision** | The time. Something was changed or repaired | Rev. B, with a larger capacitor |

They are independent of each other. "Rev. B of the round board, in the cheap variant, from revision
7 of the schematic" is what a factory gets.

### What a revision is

A revision is a snapshot of all entities and components of one schematic, or of one board, that
never changes. It is itself an entity:

```text
sch-7
    rev.of              → schematic
    rev.parent          → sch-6
    rev.content         HASH
    core.name           7
    rev.released        2027-03-02, by somebody
```

**Entities have the same ID in all revisions.** This is the most important rule here. `R17` in
revision 4 and `R17` in revision 9 are the same entity with different components, even if it is
called `R21` by then. So:

- To compare two revisions, compare components by entity and type. This works for all types, also
  for those of extensions.
- "What has happened to this resistor since?" has an answer, whatever it was called.
- IDs must never be used again, not even when the entity is gone from the current state.

A revision has to be complete. All that has an influence on the result belongs in it: the library
symbols and footprints as they were, net classes, variables, variants, [rule
sets](#the-source-and-the-copy), and [net entities](#nets). A reference from a revision to something
outside, such as a library, must say which revision of it is meant.

Make a revision when somebody asks for it, and each time that a board is connected to the schematic.
It costs little, since what did not change can be [shared](#storing-revisions).

**Revisions are a graph, and not a line.** The old board needs a small repair, while the schematic
has gone on. The repair starts from the old revision, so there are two branches from there on. Allow
this from the beginning, by having each revision know its parents. How to merge two branches can
wait. When it comes, it is again a comparison component by component.

### A board and its schematic

A board says which schematic it implements, and which revision:

```text
round-board
    pcb.board
    core.name           Round
    pcb.implements      → schematic, revision sch-7
long-board
    pcb.board
    core.name           Long
    pcb.implements      → schematic, revision sch-9
```

The schematic does not know its boards. There can be none, or ten. If one board can have several
circuits on it, or the same one four times, make an entity for each use of a schematic, and have
the footprints refer to it. You only need this when somebody asks for it, but do not write code that
depends on there being just one.

Everything on the board that refers to the schematic means **that revision**: the part of a
footprint, the net of a track, the value that is printed. So a board needs no copies of references,
values, or net names. It looks them up in its revision, where nobody can change them. What the
schematic is now has no influence on it, and the board is always complete and consistent.

KiCad copies these values to the board instead. This also keeps the board as it was, but nobody can
tell afterwards which schematic it came from.

**To update a board** is to move it to another revision:

1. Compare the two revisions. Parts and nets are found by their IDs, and not by their names. So a
   part with a new number keeps its footprint, its place, and all that is attached.
2. Show what follows for the board: new parts, parts that are gone, other footprints, other nets at
   terminals.
3. Let the user look at it, and do all of it in one transaction, together with the new
   `pcb.implements`.

Each board is updated on its own. The long board can go to revision 9 while the round one stays at
7, forever if need be.

**Differences on purpose.** Sometimes a board should not do what its schematic says. Call this a
**deviation**. For something that is different, it is an [override](#variants) like that of a
variant, but it holds for a board:

```text
d1
    core.override       of → c4-value, in → long-board
    core.text           8.2 pF
    core.reason         The trace is longer here, which adds capacitance
```

`c4-value` is the field with the value of `C4`. The lookup for this board goes to the override
first, and other boards do not see it. The other two kinds of deviations are a part that the board
does not have, which is marked in the same way, and something that only the board has, such as a
mounting hole. The latter is a footprint without `pcb.footprint_of`.

A deviation stays when the board is updated, until somebody removes it. Everything that differs
between a board and its revision is a deviation, or an error that a check reports. There is nothing
in between, so nobody has to guess what was meant.

If a deviation makes sense for each board, it should be a change to the schematic. If it is only
about which parts are fitted, it should be a variant.

### Where things belong

With several boards, it matters more on which side something is:

| Belongs to the schematic | Belongs to the board |
|---|---|
| Parts, nets, and terminals | Footprints, tracks, vias, zones |
| Values, limits, and purposes: "3.3 V", "at most 2 A", "keep short" | What was done about it: width, length, place |
| Net classes: "this is a high-speed signal" | Which [fabrication line](#a-fabrication-line) it is made for |
| What the circuit needs: 50 Ω, 3 A, 2.5 mm to the mains | Layers and stackup |
| Variants | [Rules](#8-design-rules-and-fabrication-lines) for this board, such as the width of a class |
| | Nets that only exist here, such as copper for shielding |

A net class is only a name for a kind of net. It has no widths and no clearances. These follow from
what the circuit needs, from the stackup, and from the fabrication line, and the last two can be
different for each board.

### References to a revision

A reference can mean two things, and the descriptor has to say which:

- **Current**: the entity as it is now. References inside of a schematic are like this. If the whole
  is looked at in an old revision, they mean the entity in this revision.
- **Pinned**: the entity as it was in a certain revision. It is an ID and a revision. The references
  from a board to its schematic get the revision from `pcb.implements`, so that it is only in one
  place. A measurement, a comment in a review, or an approval has it itself.

**A revision cannot be changed, but things can still be attached to it.** "C4 is too small in this
revision" is found out later. This is an entity outside of the revision with a pinned reference to
`c4`. This is what the design is good at: the revision does not have to know, and its hash stays the
same. It can also say for which revisions it holds, such as "from 3 on, repaired in 8".

### Devices

A device is one built board. It is what comes back from a customer. It can be an entity like all
others, in the same storage or in another program that refers to these IDs:

```text
sn-004211
    device.serial       004211
    device.built_from   → round-board, revision 3, variant low-cost
    device.lot          → lot-88
lot-88
    build.date          2027-05-11
    build.made_with     → fabrication line standard-4, revision 12
swap-1
    core.about          → lot-88
    build.replaced      part → c4, with another manufacturer's number
repair-1
    core.about          → sn-004211
    build.replaced      part → u2
```

From the serial number, everything follows:

1. The device leads to revision 3 of the round board, and to the variant.
2. This revision of the board leads to revision 7 of the schematic.
3. The value of `C4` on this device: look for something at the device, then at its lot, then at the
   deviations of the board, then at the variant, and then in the schematic, all in these revisions.
4. Since IDs stay the same: what was changed about `C4` in later revisions, which comments there
   are, and which other devices had the same fault.

For step 4, results of a warranty case are attached to the device, with a reference to the part. All
devices in which the same part failed are then a simple query, over all boards that have it.

What the model needs for this now is little: IDs that stay, revisions that never change, and pinned
references. The rest can be added by an extension.

### Keep what was made

A revision that was sent to a factory has to look the same in ten years. Programs change until then:

- **Keep the results with it**: Gerber files, drill files, the bill of materials, the netlist, and
  the fills of zones. These are otherwise [derived](#derived-data), but a later version of your
  program would make slightly different ones.
- **Keep the version of the program** and of extensions that made them.
- **Do not convert old revisions on disk.** Convert them when they are read. If they were written
  again, their hash would change, and nobody could prove that they are the same.
- So keep the code that converts old versions of components, and never remove it. It should be
  small, and tested with a real file of each version.
- An extension that is no longer there must not keep anybody from opening a revision. This follows
  from the rules for [unknown types](#unknown-component-types).

## 8. Design rules and fabrication lines

How narrow a track can be is not a property of a net, and not of a project. It is what a certain
**fabrication line** can make. This is not the same as a manufacturer: one manufacturer often sells
many products, such as a cheap one with two layers, one with six, and a flexible one, and each has
other numbers. KiCad has no object for this. People read the numbers on a web page and type them
into the settings of a project, and nobody can see later where they came from, or if they are still
right.

Here, the rules of a fabrication line are a set that is stored outside of all projects. A board
chooses one line, and inherits its rules. The project adds what is special about it.

> **Quirk:** In KiCad, the numbers in a net class look alike, but mean different things. `clearance`
> is a limit that is checked. `track_width` and the sizes of vias are only what new items get. What
> is checked for them is the minimum of the board. A custom rule can even allow a track that is
> narrower than this minimum, since later rules win. Only the minimum clearance always holds.

### Where rules come from

Keep these apart, since different people decide about them, and they change at different times:

| Source | Example | Who decides | Where it lives |
|---|---|---|---|
| **Fabrication line** | Tracks on outer layers are at least 0.1 mm wide | The manufacturer | [Outside of the project](#the-source-and-the-copy), with a copy in it |
| **Standard**, or the rules of a company | 0.5 mm between copper and the edge of the board | A committee, or a colleague | The same |
| **Project rule** | 0.2 mm between all tracks, on all boards of this project | Whoever is responsible for the project | The project |
| **Requirement** | `VBUS` carries 3 A. This pair has 90 Ω | Whoever designs the circuit | The schematic, on nets, classes, and terminals |
| **Board rule** | High-speed signals are 0.15 mm wide on the round board | Whoever does the layout | The board |

The first two have the same form, a **rule set**. A board has at most one fabrication line, while a
project can use any number of standards, or none. Assembly has rule sets too: distances between
parts, the smallest size of a part, marks for the cameras. They are chosen separately, since boards
are often fitted by somebody else.

### A rule

Each rule is an entity, so that somebody can attach a reason, a price, or a link to it:

```text
rule-17
    core.parent         → standard-4
    rule.quantity       track.width
    rule.min            0.15 mm
    rule.where          layer: outer, copper: at least 70 µm
```

- **Limits and preferences are different components.** `rule.min` and `rule.max` say what is
  allowed. `rule.preferred` says what to take for something new. A rule can have all three.
- **Not every limit is equally hard.** Some rules of a manufacturer are only advice: "we recommend
  0.2 mm". Such a rule has `rule.strength recommended`, and the check gives a warning and not an
  error. Without this component, a limit is required. Do not guess: if the manufacturer does not
  say that it is advice, it is not.
- **A quantity has a name and a descriptor**, like a component type: the unit, and what is measured,
  such as one track, or the distance between two things. Extensions can add quantities.
- **`rule.where` is data, and not code.** It is a list of facts that have to be true: kind of
  layer, thickness of the copper, kind of item, net class, area, and for distances the same for the
  second item. Then two rules can be compared, and shown in a table like that of the manufacturer.
  A free expression, as in KiCad, can do more, but nobody can tell what it means without running it.
- If a program does not know a quantity or a condition, it has to say "**not checked**". It must
  never look like "no errors".

Tracks keep their own width in `pcb.width`. It was chosen when the track was drawn. A new rule does
not change copper. It only changes what the check reports, and what new tracks get.

### How rules come together

To ask what applies, give a quantity and a place (the items, their nets, and the layer). Then:

1. **Limits: the strictest wins**, from all sources. The largest minimum and the smallest maximum
   count. So a project or a board can simply be stricter than its fabrication line. Do this for
   required and for recommended limits separately: a track can be fine for the first and still get a
   warning for the second.
2. **Within one rule set**, a rule can replace another one, with a reference: `rule.replaces →
   rule-16`. Manufacturers need this, for example if they allow smaller distances under a BGA. The
   order of the rules has no meaning.
3. **A rule of the project or the board can [loosen a limit](#loosening-a-limit)** of another
   source, if it says so itself, with `rule.loosens`.
4. **Preferences: the most specific rule wins**, first of the board, then of the project, then of
   the fabrication line. If there is none, take the limit.
5. If a preference breaks a limit, or if a minimum is above a maximum, **the rules contradict each
   other**. Report this once, with both sources. Tracks that break a limit are still reported, each
   on its own.

**To inherit does not mean to copy.** The rules of the line are looked up through the board each
time. The project stores only what it adds. If it had the numbers of the line among its own rules,
they would stay there when the board is moved to another one, and nobody could tell which were
meant.

The answer has the value and the rules that it comes from: "at least 0.15 mm: *Standard, 4 layers*,
revision 12, copper from 70 µm". This is the first thing that somebody asks who sees an error.

### Loosening a limit

A rule set cannot say everything that a manufacturer knows. Some limits are meant for the usual
case, some are more careful than they need to be, and sometimes the manufacturer agrees to more when
asked. So a project or a board may allow more than its fabrication line. The rule that does this is
marked:

```text
rule-88
    core.parent         → round-board
    rule.quantity       track.width
    rule.min            0.09 mm
    rule.where          layer: outer, area: under U3
    rule.loosens        → rule-16
    core.reason         Short piece between the pads. Agreed by mail
```

- **The mark names the limit that it loosens.** In the place that `rule.where` says, `rule-16` no
  longer counts, and `rule-88` does. All other limits still hold, so nobody loosens more than they
  meant to. A rule can name several limits.
- **Without the mark, nothing is loosened.** The strictest limit wins, so a rule that allows more
  has no effect. This is easily a typing error, or a surprise after a change of the line. Report it
  at the rule, and offer to add the mark.
- **Ask for a reason, but do not insist on one.** People who have to write something write "ok".
- **What it allows is not a violation.** But show that a limit was loosened: in the list of rules,
  in the answer to "what applies here?", such as "at least 0.09 mm: board rule, loosens 0.1 mm of
  *Standard, 4 layers*", and in a list before an order. The manufacturer still has its own limit,
  and may ask.
- **It holds for the rule that it names**, and not for one of another fabrication line that is about
  the same thing. After a [change of the line](#changing-the-fabrication-line), somebody has to
  decide again. Only if both lines share the rule, through `rule.based_on`, does the mark hold for
  both.

This is different from accepting a [violation](#violations). That is about one place, after the
check has found it. A rule that loosens a limit is made on purpose, and also holds for what is drawn
later.

### From a requirement to a number

A requirement is not a width. `VBUS` carries 3 A on all boards, but how wide this has to be depends
on the thickness of the copper and on the layer. 90 Ω depends on the whole stackup. So the
requirement stays with the schematic, and a system makes rules from it for each board:

```text
req-1                                   in the schematic
    core.about          → VBUS
    need.current        3 A
rule-201                                derived, for one board
    rule.quantity       track.width
    rule.min            1.1 mm
    rule.where          net: VBUS, layer: outer
    rule.because        → req-1, → stackup-2
```

The numbers here are only examples. A manufacturer can also have a table with widths for common
impedances. It then replaces the calculation for its stackups.

### A fabrication line

```text
standard-4
    rule.set            fabrication
    core.name           Standard, 4 layers
    rule.offered_by     → manufacturer
    rule.valid_from     2027-01-15
    core.link           the page or document that it was taken from
```

Besides its rules, a fabrication line can have as entities with `core.parent`:

- The **stackups** that it offers, with materials, thicknesses, and tolerances. The board chooses
  one of them.
- Choices such as finishes, colors, and the largest size of a board.

If a manufacturer makes the same thing in a cheaper and a more expensive way, these are two lines.
The second has `rule.based_on` → the first, and only the rules that are different.

A board says for which line it is made:

```text
round-board
    pcb.board
    core.name           Round
    pcb.implements      → schematic, revision sch-7
    pcb.made_for        → standard-4, revision 12
```

- An entity has each component type at most once, so a board cannot have two lines. Two boards of a
  project can have different ones.
- A new board can be without a line. Then all other rules are still checked, and the program has to
  say that no line is chosen. Do not take one silently.
- Each [revision](#what-a-revision-is) of a board keeps the line that it was made for. If revision 3
  went to one manufacturer and revision 4 to another, both can still be checked.

### Changing the fabrication line

A board can be moved to another line at any time: to another manufacturer, or to another product of
the same one. The first two steps are one transaction, and one step of undo. The others follow from
it:

1. `pcb.made_for` gets the new line. If the project has no copy of its rule set yet, it gets one.
2. The board needs a stackup that the new line offers. Suggest the closest one with as many copper
   layers. If there is none, keep the old one. The check then says that the line does not offer it.
3. Rules that come from requirements are derived again, since they depend on the stackup.
4. The check runs. **Whatever does not fit is an ordinary violation**, such as "0.08 mm wide, but at
   least 0.1 mm: *Standard, 4 layers*, revision 12".

**The copper stays as it is.** Do not make tracks wider, move vias, or refuse the change because of
violations. Somebody may only want to see if a cheaper line could make the board. If it could not,
they undo the change, and all is as before.

What was decided about the board stays, but may no longer be right:

- Project and board rules hold as before. They may now contradict a limit of the new line, for
  example with a preferred width that is too narrow. This is reported once, as a problem of the
  rules.
- Rules that loosen a limit of the old line do not loosen those of the new one, so what is too
  narrow there is reported. Show such rules next to the violations, and offer to let them loosen the
  new limit too. Do not delete the old mark. It counts again if the board goes back.
- Accepted violations of the old line's rules do not hide those of the new one.

### The source and the copy

The rule set of a fabrication line belongs to no project. It is stored in a **source**, where all
projects can use it. This can be a public one, one of a company, or a directory on the user's own
computer. Not every manufacturer will offer its rules in this form, so users need a way to write a
rule set themselves, and to give it to others.

A project refers to the rule sets that it uses. It has a **complete copy** of each, and works only
with this copy:

```text
standard-4
    source.id           example-boards/standard-4
    source.at           https://rules.example.com/
    source.revision     12
    source.hash         HASH
    source.checked      2027-04-02
```

- **The copy is not a cache that can be cleared.** It is part of the project, is in version control
  with it, and is in each [revision](#what-a-revision-is) of a board. A board from ten years ago has
  the rules that it was checked with, even if the manufacturer no longer exists.
- **The source is only asked two things:** what there is, and if there is something newer. Without a
  connection, everything works as always. The program only shows when it last asked.
- **Never update without asking.** A source has revisions, and the board refers to one of them, as
  it does with its schematic. To update, compare the two revisions, run the check with the new one,
  show both results, and let the user decide. This is one transaction.
- **Do not hide that something is newer**, either. An old copy can allow what the manufacturer can
  no longer make. Warn at the latest when a board is released: "revision 14 is out", or "not asked
  for 200 days".
- **Nobody edits the copy.** What is different for this project is a rule of its own next to
  it, and stays when the copy is updated. The hash shows if somebody has changed the copy anyway.
- **Rules keep their IDs** from one revision of the source to the next. Then they can be compared,
  and a rule that loosens one of them still finds it. If the limit has another value in the new
  revision, or the rule is gone, show this when updating, and ask.
- Remember the source by an ID, and not only by an address. Addresses change.
- Passwords and keys for a source belong to the user, and never in the project.
- What comes from a source is data from strangers. It has no code in it. Set limits to its size, and
  check a signature if there is one.

A source can also offer a choice from others: a company can have one with the fabrication lines that
it uses, corrections, and its own rules. For the project, this is a source like any other.

**Build this only once.** Library symbols, footprints, 3D models, and data about parts come from
elsewhere too, get new revisions, and have to be there without a connection. The `source.`
components and the commands to compare and update can be the same for all of them.

## 9. How KiCad's data maps to it

These tables say what becomes an entity, and which components it gets. All that comes from a file
also has `kicad.origin`, and whatever is not listed can go to [`kicad.unknown`](#importing).

### Schematics

| In the file | Entity | Components |
|---|---|---|
| The file | Schematic file | `sch.file`, `core.name`, paper and title block |
| `symbol` | Placement | `sch.symbol` → library symbol, `core.transform`, `sch.body_style`, `part.dnp` and the like |
| `property` in it | One each, with `core.parent` | `core.field`, `core.text`, `core.transform`, `core.text_style`, `core.hidden` |
| `pin` in it | One only if it says something: an alternate function | `sch.alternate_function` |
| `instances` in it | Occurrences and parts | `sch.occurrence`, `sch.unit_of`, `part.reference` |
| `variant` in it | Overrides of the occurrence, and of the occurrence of a field | `core.override` and what differs |
| `sheet` | Placement | `sch.sheet` → file, `core.transform`, `core.shape`, colors |
| `pin` of a sheet | One each, with `core.parent` | `sch.sheet_pin`, `core.text`, `core.transform` |
| `wire`, `bus`, `bus_entry` | Placement | `sch.wire` with its kind, `core.shape`, `core.stroke` |
| `junction`, `no_connect` | Placement | `sch.junction` or `sch.no_connect`, `core.transform` |
| Labels | Placement | `sch.label` with its scope and direction, `core.text`, `core.transform` |
| `netclass_flag` | Placement | `sch.directive`, `core.transform`, and its fields |
| `rule_area` | Placement | `sch.rule_area`, `core.shape`, `part.dnp` and the like |
| Shapes, texts, images, tables | Placement | `core.shape`, `core.text`, `core.image`, `core.table` |
| `group` | Group | `core.name`. The members get `core.member_of` |
| `net_chain` | Net chain | `net.chain` with two terminals, `core.name` |

- All placements have `core.parent` → the file.
- The text of the `Reference` field is not imported as text, since it is only right for one of the
  occurrences. Only its position and style are. The text is derived from `part.reference`.
- Table cells are entities if you want to attach something to them. If not, one component with the
  whole table is simpler.
- An import has to connect things by [KiCad's rules](kicad-file-formats.md#wires-buses-and-lines).
  Your own editor can store connections in another way, such as by a reference from the end of a
  wire to a pin. An export then has to write coordinates that mean the same to KiCad.

### Libraries

| In the file | Entity | Components |
|---|---|---|
| Library | Library | `lib.library`, `core.name` |
| Library symbol | Library symbol | `lib.symbol`, `core.name`, `lib.extends`, defaults for `part.dnp` and the like |
| Copy in `lib_symbols` | Another library symbol | The same, and `lib.copy_of` with the name of the original |
| Unit and body style | Drawing | `lib.drawing` with the numbers of both, `core.parent` → symbol |
| `pin` in a symbol | Pin | `lib.pin` with type and shape, `core.name`, `core.transform`, `lib.pin_number` |
| Shapes and texts in it | One each | `core.shape`, `core.text`, and so on |
| `pin_map` | Pin map | `lib.pin_map` → symbol |

> **Quirk:** A schematic has its own copy of each library symbol, and one file can have two
> different copies of the same one. A placed symbol does not change when the library does. If you
> want symbols that follow their library, this is a decision for each symbol that you have to store
> yourself. KiCad always gets a full copy.

Y points up in symbol libraries, and down everywhere else. Change this when reading, and back when
writing.

### Boards

| In the file | Entity | Components |
|---|---|---|
| The file | Board | `pcb.board`, thickness, and defaults such as `pcb.mask_margin` |
| `stackup` | Stackup, and one for each layer in it | `pcb.stackup`, `core.parent` → board |
| `layers` | One for each layer | `pcb.layer` with its kind and place, `core.name` |
| `footprint` | Footprint | `pcb.footprint`, `core.transform`, `pcb.side`, `pcb.footprint_of` → part |
| `property` in it | One each | As in schematics |
| `pad` | Pad, with `core.parent` | `pcb.pad` with number and kind, `pcb.copper_shape`, `pcb.drill`, `core.layers`, `pcb.net` |
| `segment`, `arc` | Track | `pcb.track`, `core.shape`, `pcb.width`, `core.layers`, `pcb.net` |
| `via` | Via | `pcb.via` with its kind, `pcb.copper_shape`, `pcb.drill`, `pcb.layer_span`, `pcb.net` |
| `zone` | Zone | `pcb.zone`, `core.shape`, `core.layers`, `pcb.net`, `pcb.zone_priority`, `pcb.zone_fill` |
| `zone` with `keepout` | Rule area | `pcb.rule_area`, `core.shape`, `core.layers` |
| `generated` | Generator | `pcb.generator` with its settings. The members get `core.member_of` |
| `constraint` | Constraint | `pcb.constraint` with references to its members |
| `model` in a footprint | One each | `pcb.model_3d`, `core.parent`. Its position has three dimensions, so it has a component of its own |
| Teardrops, tenting, plugging, margins | None | One component each, on whatever has it |
| Clearances of a pad, footprint, or zone | [Rule](#a-rule) | `rule.min`, with this item in `rule.where` |

Zones and net classes both have a priority, but a higher number comes first for zones, and a lower
one for net classes. So these are two component types. Only share a type if it means the same.

The row about teardrops and margins shows what the design is good for. `pcb.mask_margin` is the same
component on a pad, on a footprint, and on the board, where it is the default. `pcb.tenting` is the
same on a pad, on a via, and on the board, where it is the default. When KiCad adds something like
this, you add a component type, and not a field in four structures.

> **Quirk:** The items of a footprint on the back of a board are already mirrored in the file, with
> their layers swapped. Leave them so, and use `pcb.side` only to know on which side the part is. If
> you mirror when drawing, you do it twice.

> **Quirk:** Each footprint on a board is a full copy, and people do change single pads in it. So do
> not replace the items with a reference to the library.

**A board from KiCad does not say which revision it belongs to**, and it can disagree with the
schematic next to it: it has its own copies of references, values, and net names, and only follows
when somebody updates it. So an import has to find this out:

1. Compare the board with the schematic: `path`, references, values, library names, and the nets of
   pads.
2. If they agree, the board implements this revision.
3. If not, look for an older state that fits better, if there is one. Many KiCad projects are in
   version control. If one of the last commits agrees with the board, import that one too, and
   connect the board to it.
4. If none fits, take the closest one. Make a deviation from each difference, with a mark that it
   comes from the import, and show the list. Do not repair anything silently.

- `pcb.footprint_of` comes from the `path` of the footprint, which ends with the UUID of a symbol.
  Any unit of the part can be the one.
- Footprints that have no symbol, such as mounting holes, have no part. They are deviations: the
  board has something that the schematic does not. All that you want to attach goes to the
  footprint.
- Nets of pads are compared by what they connect, and not by their names. A net name that only
  exists on the board makes a net that belongs to the board.

> **Quirk:** Two boards for one schematic are two projects in KiCad, usually made by copying the
> first. Their schematics then have the same UUIDs. When you import the second, look if you already
> have a schematic in which most UUIDs of symbols are the same. If so, ask whether it is another
> revision or another board of it. If you make new entities instead, nobody can compare them later.

### Projects

| In the file | Entity | Components |
|---|---|---|
| The project | Design | `design.project`, `core.name` |
| `text_variables` | One each | `design.variable`, `core.name`, `core.text` |
| `net_settings.classes` | Net class, and [rules](#design-rules) | `net.class`, `core.name`, `net.class_priority` |
| `board.design_settings.rules` | One rule for each value | See [design rules](#design-rules) |
| `.kicad_dru` | One rule for each constraint | See [design rules](#design-rules) |
| `netclass_patterns` | One each | `net.class_pattern` → class |
| Component classes | Part class | `part.class`, and one entity for each assignment |
| `variants` | Variant | `design.variant`, `core.name` |
| `bus_aliases` | One each | `net.bus_alias`, `core.name` |
| `erc_exclusions`, `drc_exclusions` | Accepted violation | `check.accepted`, `core.about` |
| `rule_severities` | None | One component on the design |
| Plot settings, last paths, dialogs | None | `kicad.unknown` is enough |

### Design rules

KiCad's rules have no source, so an import cannot know which fabrication line they are from. They
all become board rules, and the board has no line until the user chooses one:

| In KiCad | Here |
|---|---|
| Minimum values in `board.design_settings.rules` | Board rules with `rule.min`, marked as imported. Compare them with the fabrication lines in your sources, and suggest the ones that fit. When one is chosen, offer to remove those that it covers |
| `clearance` of a net class | A board rule with `rule.min`, for this class |
| `track_width`, `via_diameter`, and `via_drill` of a net class | Board rules with `rule.preferred`, for this class. They are **not** limits |
| `diff_pair_width`, `diff_pair_gap` | The same, for coupled pairs of this class |
| `wire_width`, `line_style`, and colors of a net class | Components of the class. They are about drawing, and stay in the schematic |
| A rule in `.kicad_dru` | One rule for each constraint, with `min`, `opt`, and `max` as `rule.min`, `rule.preferred`, and `rule.max`. With `(severity warning)`, it is `recommended` |
| `condition` of such a rule | `rule.where`, if it can be said in this way. If not, keep the text, and report "not checked" |
| Tuning profiles | A requirement for the impedance, and a rule for each layer |

> **Quirk:** In KiCad, a later rule replaces an earlier one, also if it allows more. With "the
> strictest wins", the result would be different. So where a later rule is looser than an earlier
> one, the import has to set `rule.replaces`, except for the minimum clearance of the board, which
> always holds. The clearance of a pad or a footprint also replaces that of the net class, and can be
> smaller. For the clearance of a zone, the larger of the two counts, so there is nothing to do.

An export goes the other way: the strictest limits that hold everywhere become the minimum values of
the board, preferences for classes go into the net classes, and all others into `.kicad_dru`,
general ones first. Rules that loosen a limit come last, since later ones win in KiCad. The minimum
clearance of the board always holds there, so it has to be the smallest that any rule allows, with a
custom rule for the usual one. Write the name of the fabrication line and the revision of its rules
in a comment.

### A symbol from start to end

This symbol is in a file that is used on two pages. Text effects are left out:

```text
(symbol
	(lib_id "Device:R")
	(at 101.6 63.5 90)
	(unit 1)
	(body_style 1)
	(exclude_from_sim no)
	(in_bom yes)
	(on_board yes)
	(in_pos_files yes)
	(dnp no)
	(uuid "3f0c5c0e-6d0b-4d5e-9a53-0d1f6f0b7a11")
	(property "Reference" "R1" (at 104.14 62.23 90) ...)
	(property "Value" "10k" (at 104.14 64.77 90) ...)
	(custom_property "acme.lot" "B7")
	(instances
		(project "amplifier"
			(path "/ROOT/SHEET_A" (reference "R1") (unit 1))
			(path "/ROOT/SHEET_B" (reference "R101") (unit 1)
				(variant (name "Low cost") (dnp yes))
			)
		)
	)
)
```

Together with the variant, this makes nine entities. Two of them are parts, which the file does not
have as such. The pages `page-a` and `page-b` come from the sheet symbols:

```text
s                               the placement
    core.parent                 → file
    core.transform              (101.6, 63.5) mm, 90°
    sch.symbol                  → copy of Device:R
    kicad.origin                3f0c5c0e-...
    kicad.custom_properties     acme.lot = B7
s-ref                           where the reference is shown
    core.parent                 → s
    core.field                  Reference
    core.transform              (1.27, 2.54) mm, 90°
s-value
    core.parent                 → s
    core.field                  Value
    core.text                   10k
    core.transform              (-1.27, 2.54) mm, 90°
o-a                             on the first page
    sch.occurrence              placement → s, page → page-a
    sch.unit_of                 part → r1, unit 1
o-b                             on the second page
    sch.occurrence              placement → s, page → page-b
    sch.unit_of                 part → r101, unit 1
r1
    part.reference              R1
r101
    part.reference              R101
low-cost
    design.variant
    core.name                   Low cost
o-b-low-cost
    core.override               of → o-b, in → low-cost
    part.dnp                    yes
```

- The fields are relative to the symbol, and turn with it. On the sheet, the reference is 2.54 mm to
  the right of the symbol and 1.27 mm above it. The symbol is turned by 90° counterclockwise, so in
  its own frame this is (1.27, 2.54), with Y down. Angles of fields are already relative in the
  file, so they stay. Together with that of the symbol, this one is 180°, which is horizontal. KiCad
  never draws text upside down, and you should do the same when drawing.
- `in_bom yes` and the others have the default value, and KiCad writes them always. So nothing is
  attached. In places where KiCad makes a difference between "default" and "not set", keep it.
- What is the value of `R101`? The part has the occurrence `o-b`. It has no override for a field and
  no field of its own, so the answer comes from the placement: `10k`, from `s-value`.
- Is `R101` populated in "Low cost"? The override says no. In all other cases, yes.

## 10. Importing from and exporting to KiCad

### What KiCad is here

KiCad's files are a format in which a design can come in, or in which something can be given to
others. They are never where the design is kept. An export is like a PDF: it shows a state, for a
purpose, and it does not have everything in it.

Whether there will be an import, an export, both, or none, is for whoever builds the program to
decide. This section says what to do now so that all of this stays possible, and what to know if
somebody does it.

### How to keep it possible

These cost almost nothing at the beginning, and a lot later:

| Do this | Because |
|---|---|
| Use integers for coordinates, in nanometers | Both of KiCad's units fit in exactly |
| Have shapes for all of KiCad's shapes, or for what they can be made of | An import that turns arcs into many short lines cannot be undone |
| Make each connection visible in the drawing, with a wire, a label, or a pin on a pin | KiCad only knows connections from where things are. One that is only in your data cannot be exported |
| Have a reference for each part, and a unique name for each net. Derive the name if nobody gave one | KiCad finds parts and nets by them |
| Leave the drawings of symbols and footprints to be used without their library | KiCad wants a full copy in each file |
| Use the ID of your entity as KiCad's UUID when you export, or the one in `kicad.origin` if it came from KiCad | Both have 128 bits. Two exports of the same design then have the same UUIDs, and only differ where the design does |

And do **not** do these for KiCad:

- Leave something out because KiCad cannot store it. The export leaves it out. The design does not.
- Copy KiCad's structure "because it will be needed for the export". The exporter can put things
  together that are separate in the model. This is its job.
- Have anything outside of the importer and exporter that knows about KiCad. A good test: the
  program can be built without the two, and all other tests pass.

### Importing

1. Read the text into a tree. Convert old versions, so that only the newest meaning is left. Do the
   [repairs](kicad-file-formats.md#repairs-after-loading).
2. Make entities for library symbols, layers, net classes, rules, and other things that are referred
   to.
3. Make the placements, with their components.
4. Go through the pages, and make occurrences. Group them to parts.
5. Work out connections, and make net entities.
6. Make a revision of the schematic.
7. Make the board, and [find out which revision it implements](#boards).
8. Report what you did not understand, and what does not fit together.

This is one transaction with one author, "import". Give everything a `kicad.origin`, with the file
and the UUID. It costs little, and is the only way to recognize something if a newer state of the
same project is imported later.

**What you do not model** should not disappear without a word. The least is a list in the report. It
is better to keep it: put the trees that you did not use in a component `kicad.unknown`, on the
entity to which they belong. An item that you do not know at all becomes an entity with only this
and its origin. Then a later version of your program can still make use of them, without a new
import. It also shows what is still missing in your importer.

> **Quirk:** Such trees can have UUIDs of other items in them. If you ever write them back, items
> that they mean can be gone. KiCad drops members of groups that do not exist, but do not count on
> this for all elements.

### Exporting

Write the files from the current components, and not by changing old files:

1. Choose **a board in one revision**, or a schematic alone. The schematic comes from the revision
   that the board implements, so the two always fit together. KiCad has one board for each project,
   so several boards become several projects.
2. Put together what KiCad has in one place: the paths and `instances` from occurrences and parts,
   the copies of library symbols, the copies of values and net names on the board.
3. Apply deviations to the board. Its values then differ from those in the schematic, as they do in
   KiCad when somebody changes a footprint by hand.
4. Follow the [rules for saving](kicad-file-formats.md#rules-for-saving), for example for the
   `Reference` in a symbol that is used twice.
5. Write a **loss report**: a list of what could not be written, with links to the entities.

The loss report can be made by general code: it has all components that no exporter asked for. The
descriptor of a component type can say how much it matters, so that a missing comment does not hide
a missing clearance.

If somebody in KiCad should see one of your own values, such as a manufacturer's number or a limit,
write it as a field. Fields are in all versions of KiCad, and get to its bill of materials. The
exporter should have a list of types for which the user wants this.

### What gets lost

| In your design | In KiCad's files |
|---|---|
| Revisions, their history, and which one a board implements | Only one state. The name of the revision can go in the title block |
| Several boards | One project for each |
| Deviations with their reasons | Only the result: a board that differs from the schematic. An update in KiCad can take them away |
| Components on terminals and nets | Nothing |
| Components on parts, footprints, and symbols | Text in fields, if you want |
| A value on an occurrence that is not the reference, the unit, or in a variant | The value of the placement. If the uses differ, write a copy of the sheet file for each |
| Overrides that KiCad does not have, such as another position in a variant | Nothing. Export one project for each variant if it matters |
| Symbols that follow their library | A copy as it is now |
| Angles of symbols that are not a multiple of 90° | Not possible |
| Rules with a condition | Maybe a [custom design rule](kicad-file-formats.md#custom-design-rules-kicad_dru) |
| The fabrication line, and where a rule comes from | Only the numbers that result |
| The mark that a rule loosens a limit, and the reason | A later rule, with a comment |
| Recommended limits | A rule with `(severity warning)`, but not where a required one applies too, since only one rule wins |
| Requirements, such as a current | Only the width that follows from it |
| Relations, comments, authors, devices | Nothing |

### If somebody wants to go back and forth

To let some people work in KiCad and others in your program, on the same design, is much more than
an import and an export. **This design does not plan for it.** But if somebody asks, this is what
they should know, since it took some time to find out.

> **Quirk:** KiCad refuses files with unknown elements. The only places for data that it does not
> know are fields, `custom_property` (since KiCad 11), and unknown keys in `.kicad_pro`.

This is what happens to the UUID of an item and to its custom properties when it is edited in KiCad:

| In KiCad, somebody | UUID | Custom properties |
|---|---|---|
| Moves or edits an item | Stays | Stay |
| Copies or duplicates an item | The copy gets a new one | Both have them |
| Splits a wire | The first piece keeps it, the other gets a new one | Both pieces have them |
| Causes two wires to be merged | One of the two stays | Those of the same one stay, the others are **lost** |
| Drags or reroutes tracks | Some tracks are replaced by new ones | **Lost** for these |
| Updates a footprint from its library | That of the footprint stays. Pads keep theirs if they can be matched by number and similarity | **Replaced** by those from the library, for the footprint and for what is in both |
| Edits a symbol with properties on its pins | Stays | Those of pins are **replaced** by those of the pins in the library symbol |
| Saves for KiCad 9 or 10 | Stays | **Removed** |

So do not send your data through KiCad. Keep it in your design, and only take *changes* back:

1. Keep a copy of the files that you exported.
2. When they come back, import both the exported and the changed ones, and compare them component by
   component. The difference is what somebody did in KiCad.
3. Find entities by their UUIDs. For footprints and symbols without a match, try the path and the
   reference. Tracks without a match are new.
4. Apply the difference as one transaction with the author "KiCad", and let the user decide where
   you have changed the same component since.
5. If something was deleted that has other data attached, ask.
6. A change to the schematic makes a new revision. A change to the board only changes this board.

> **Quirk:** "Save As" in KiCad's project manager also copies files that it does not know. If the
> name of such a file is that of the project, the copy gets the new name. "Save As" in the schematic
> or board editor does not do this. If you put a file of your own next to an export, expect to find
> copies of it that belong to another project.

## 11. Storage and code

### How to store it

**In memory**, begin with one sorted map for each component type, from the entity to the value. This
is simple, makes it easy to go through all entities with a type, and has a fixed order. Measure with
a large board before you do anything else. What will need more are things that are not about
components at all: a spatial index to find what is at a place, and triangles for drawing. Both are
derived, and can have any form.

**An ECS library** is an option, not a must. Most are made for games. Check these before you decide:

- Can component types be added at run time, by name? Without this, you cannot keep unknown types, or
  need a second storage for them.
- Can you use your own IDs? If not, you need a table between its IDs and yours, and must never save
  its own.
- Is the order in which you get entities fixed? If not, sort before anything that others see.
- How do you find out what changed, including what was removed?
- Can you put a layer around it, so that nobody can change something without a transaction?

**On disk**, a sorted text file is good for exchange and version control. If designs are changed by
several people at once on a server, a table with entity, component type, value, and the number of
the last change does the same job, together with a log of transactions. Keep large contents, such as
images, 3D models, and fills, outside, and refer to them by a hash.

### Storing revisions

There are two simple ways, and both work with all component types:

- **Snapshots with shared contents.** Store each piece, such as all components of a page, under the
  hash of its content. A revision is a list of hashes. What did not change is only there once. This
  is how Git does it, and a hash for the whole revision comes with it.
- **A log of transactions.** A revision is a position in the log. This also says who changed what
  and when. Add a snapshot now and then, so that nobody has to go through the whole log.

Use the first for revisions, as it does not depend on a long log being read correctly in ten years.
The second is good to have in addition, for the time between revisions.

For the hash, the form of the data has to be fixed: the order of entities and components, and how
numbers are written. Values of unknown types go in as they are.

Do not use one Git commit of all files as the only revision number. A project has a schematic and
several boards, and each has revisions of its own.

### A sketch in Rust

In a typed language, the question is how code can have real types for what it knows, and still
handle what it does not know. The answer is to have two kinds of storage behind one interface. In
this sketch, the saved form is text:

```rust
use std::{any::Any, collections::BTreeMap, fmt::Display, str::FromStr};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Id(pub u128);

/// A component type that this program knows. The text is the form that is saved.
pub trait Component: Any + Display + FromStr {
    const NAME: &'static str;
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub enum OnCopy {
    /// Also the safest choice for types that say nothing.
    #[default]
    Copy,
    Drop,
}

/// All components of one type, whatever that is.
trait Column {
    fn save(&self, id: Id) -> Option<String>;
    fn load(&mut self, id: Id, saved: &str) -> bool;
    fn as_any(&self) -> &dyn Any;
}

struct Known<T>(BTreeMap<Id, T>);

impl<T: Component> Column for Known<T> {
    fn save(&self, id: Id) -> Option<String> {
        self.0.get(&id).map(T::to_string)
    }
    fn load(&mut self, id: Id, saved: &str) -> bool {
        saved.parse().map(|value| self.0.insert(id, value)).is_ok()
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

struct Unknown(BTreeMap<Id, String>);

impl Column for Unknown {
    fn save(&self, id: Id) -> Option<String> {
        self.0.get(&id).cloned()
    }
    fn load(&mut self, id: Id, saved: &str) -> bool {
        self.0.insert(id, saved.to_owned());
        true
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[derive(Default)]
pub struct World {
    columns: BTreeMap<String, (OnCopy, Box<dyn Column>)>,
}

impl World {
    /// Makes a type known. Do this before loading.
    pub fn register<T: Component>(&mut self, on_copy: OnCopy) {
        self.columns.insert(T::NAME.to_owned(), (on_copy, Box::new(Known::<T>(BTreeMap::new()))));
    }

    /// Returns whether the value could be read. If not, keep the text and report it.
    pub fn load(&mut self, id: Id, name: &str, saved: &str) -> bool {
        let unknown = || (OnCopy::default(), Box::new(Unknown(BTreeMap::new())) as Box<dyn Column>);
        self.columns.entry(name.to_owned()).or_insert_with(unknown).1.load(id, saved)
    }

    pub fn get<T: Component>(&self, id: Id) -> Option<&T> {
        self.columns.get(T::NAME)?.1.as_any().downcast_ref::<Known<T>>()?.0.get(&id)
    }

    /// Copies everything that is attached to an entity, known or not.
    pub fn copy(&mut self, from: Id, to: Id) {
        for (on_copy, column) in self.columns.values_mut() {
            if let (OnCopy::Copy, Some(saved)) = (*on_copy, column.save(from)) {
                column.load(to, &saved);
            }
        }
    }

    pub fn save(&self, id: Id) -> impl Iterator<Item = (&str, String)> {
        self.columns.iter().filter_map(move |(name, (_, column))| Some((&**name, column.save(id)?)))
    }
}
```

`copy` and `save` work for each type, known or not. `get` gives typed values, and only for types
that are known. A limit from an extension that is not installed is loaded as `Unknown`, is copied
along with its resistor, and is saved again.

What the sketch leaves out: all other policies, IDs in values that have to change when copying,
transactions, a mark for what changed, and keeping values that cannot be read.

## 12. What this design costs

An ECS is not better in every way. These are the prices, and what helps:

| Price | What helps |
|---|---|
| **No guarantee that something is there.** Each pad could be without a number | [Profiles](#what-makes-a-symbol-a-symbol), a check in one place, and systems that skip what is not complete |
| **It is harder to see what an object is.** There is no definition to look at | A tool that shows all components of an entity, from the first week. A generated list of all types with who reads and writes them |
| **More types, and more names.** People invent the same one twice | One person or group decides about `core.`, `sch.`, `pcb.`, `part.`, and `net.` |
| **Extensions become a promise.** Once somebody has saved `acme.limit`, you have to be able to read it forever | Versions, and few types in the core. Take time to name them |
| **Rules between entities** cannot be seen in a type | Write each down, with the place where it is checked |
| **Lookup is more work than reading a field**, and people will forget it | Make it the easy way. Give the raw access an ugly name |
| **Import and export are real work.** Occurrences, parts, and nets have to be found when reading and taken apart when writing | It is in one place, can be done later, and can be tested against KiCad |
| **Old revisions are forever**, and with them old versions of components | Few types, small functions for converting, and [stored results](#keep-what-was-made) |
| **People have to update boards on purpose**, and can forget it | Show at each board how far it is behind its schematic |

Do **not** use components for these:

- **Code.** A component is data. If a value decides which code runs, use an identifier, and have a
  table of the functions.
- **What only one screen knows**: the selection, the zoom, something half done. This can have the
  same form, but must not get into the design or into undo.
- **Inner data of an algorithm.** The router can have the structures that suit it, and give its
  result back as a transaction.

## 13. Where to start

### An order that works

1. **Entities, components, descriptors, transactions, and undo**, with two made-up component types.
   One of them is only known at run time. This is small, and all the rest depends on it.
2. **Placements** with `core.transform`, shapes, and texts. With this, you can show a schematic.
3. **Pages, occurrences, and parts.** Test this with a design that uses a sheet twice before you do
   anything that shows a reference.
4. **Connections and net entities.**
5. **Revisions**, with pinned references. Do this before there are boards, since boards depend on
   it.
6. **One real extension**, written by somebody who did not write the core. If they need a change in
   the core, the core is not finished.
7. **Boards.** Begin with two boards for one schematic, at two revisions. If there is only one for a
   long time, code will depend on it.
8. **Rules**, with one fabrication line from a file outside of the project. Then a second one, and a
   board that is moved from one to the other. A source on a server can come much later, if the copy
   in the project is there from the beginning.
9. **Import and export**, if they are wanted.

Step 6 is early on purpose. It tests what the whole design is for.

An importer for KiCad can still be worth it early, even if no user ever sees it: KiCad's demos and
public projects are the best test data there is. It does not have to be complete for this. With it,
you can compare your nets with those of `kicad-cli sch export netlist`.

### Tests that find the most

These are for the model. For import and export, there are
[others](kicad-file-formats.md#appendix-b-testing-against-kicad).

- **Nothing knows about the extension.** Attach a component of a made-up type to each entity of a
  design. Do random commands, undo all of them, and compare. Everything has to be as before, and no
  part of the program may have had a problem with it.
- **Old revisions stay.** Make a revision, do random commands on the schematic, and look at the
  revision and at a board that implements it. Nothing may be different, and the hash must be the
  same.
- **Boards are independent.** Update one of two boards. The other one must not change.
- **Without a connection.** Take away the source of the rules. Nothing may change, except the date
  when it was last asked.
- **To another fabrication line and back.** Move a board to a line with stricter rules. No copper
  may change, and each item that breaks a rule has to be reported. After an undo, all has to be as
  it was, with the same violations as before.
- **Loosen a limit.** Add a rule that allows more than the fabrication line, without the mark. All
  violations have to stay, and the rule has to be reported. With the mark, only those in its place
  may disappear.
- **A rule that nobody knows.** Add a rule with a made-up quantity. The check has to say that it was
  not checked.
- **From a serial number to a value.** Make a device, change the value, the reference, and the page
  of a part, and delete it. The device still has to show what was built.
- **Nets survive.** Attach something to each net. Rename all parts, draw wires anew, merge two nets
  and take them apart. All has to be where it was.
- **The order does not matter.** Load the same design with its entities in a random order. All
  derived data has to be the same.
- **Two authors.** Take two random transactions, and apply them in both orders. The result has to be
  the same, or one has to be refused.
- **An old program.** Take away one component type from the list of known ones, and run all tests
  again.

### Mistakes to avoid

1. Using KiCad's UUID as the ID of an entity.
2. Attaching something to a symbol that is about a part, or to a wire that is about a net.
3. Giving entities a field for their type "just to make it easier". Code will use it, and extensions
   are locked out again.
4. Filling in defaults when reading. Afterwards, nobody knows what the user has said.
5. Saving derived data as if it was part of the design.
6. Putting coordinates or IDs in a component without saying so in the descriptor.
7. Letting the code for schematics know about KiCad's text format, or the code for KiCad's files
   about your user interface.
8. Leaving undo, copying, and unknown types for later. They are what decides the form of all the
   rest.
9. Calling both a resistor and a piece of data "component".
10. Having `schematic.board` or `project.board` anywhere in the code, as if there was only one.
11. Letting a board look up a value in the current schematic. It seems to work until the first
    warranty case.
12. Matching parts between two revisions by their references. References change. IDs do not.
13. Storing the smallest track width as a number in the settings, without saying who said so.
14. Working with rules directly from their source outside of the project, and keeping the copy only
    for emergencies. It is then never tested, and two people get different results on the same day.
15. Copying the numbers of a fabrication line into the rules of the project. They stay behind when
    the board is moved to another line.
16. Letting a rule loosen a limit without saying so, only because it is more specific or comes
    later.
