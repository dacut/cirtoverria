# KiCad file formats

This document describes the files that KiCad reads and writes, in enough detail to write your own
readers and writers for them in any language. It covers the syntax, what each element means, the
values that apply when something is left out, how older versions differ, and the places where KiCad
does something that you would not expect.

The parts that cost the most time to find out are marked like this:

> **Quirk:** Something that is easy to get wrong, or that KiCad does differently from what the file
> suggests.

## Contents

1. [About this document](#1-about-this-document)
2. [The files of a project](#2-the-files-of-a-project)
3. [S-expression syntax](#3-s-expression-syntax)
4. [Conventions in all S-expression files](#4-conventions-in-all-s-expression-files)
5. [Shared elements](#5-shared-elements)
6. [Text: escapes, markup, and variables](#6-text-escapes-markup-and-variables)
7. [Symbol libraries](#7-symbol-libraries-kicad_sym)
8. [Schematics](#8-schematics-kicad_sch)
9. [Layers](#9-layers)
10. [Footprints](#10-footprints-kicad_mod)
11. [Boards](#11-boards-kicad_pcb)
12. [Project files](#12-project-files-kicad_pro)
13. [Library tables](#13-library-tables)
14. [Other files](#14-other-files)
15. [Loading a whole project](#15-loading-a-whole-project)
16. [Advice for a new implementation](#16-advice-for-a-new-implementation)
17. [Appendix A: Version history](#appendix-a-version-history)
18. [Appendix B: Testing against KiCad](#appendix-b-testing-against-kicad)

## 1. About this document

### Which versions it describes

It describes KiCad 11 just before its release (as of December 2026), and says where older versions
differ. The newest format versions it covers are:

| Files | Version | `generator_version` |
|---|---|---|
| Schematics (`.kicad_sch`) | `20261130` | `11.0` |
| Symbol libraries (`.kicad_sym`) | `20261130` | `11.0` |
| Boards (`.kicad_pcb`) and footprints (`.kicad_mod`) | `20261217` | `11.0` |

How much of this was tested with an implementation depends on the version:

| Files | What is described | How it was tested |
|---|---|---|
| KiCad 7 up to `20261123` (schematics, symbols) and `20261031` (boards, footprints) | Everything | With a [reader and writer](#where-it-comes-from) |
| Newer than that | Everything | Not with that reader and writer |
| KiCad 6 | What has to be converted | Not with that reader and writer |
| Before KiCad 6 (`.sch`, `.lib`, `.dcm`, `.brd`, `.mod`, `.pro`) | Only [mentioned](#legacy-formats) | |

Formats can change until a version of KiCad is released. Check
[Appendix A](#appendix-a-version-history) against the KiCad version that you care about.

### Where it comes from

- Reading KiCad's behavior: from its source code, and from what `kicad-cli` does with files that we
  made to find out.
- Writing a reader and writer for schematics, symbol libraries, boards, and footprints along with
  it. They were tested by reading and writing back all files in KiCad's demo and test directories
  (about 1,400 S-expression files), and comparing them byte for byte. You do not need that program
  to use this document. [Appendix B](#appendix-b-testing-against-kicad) says how to do the same
  tests with yours.

KiCad's source is under the GPL. Nothing in this document is copied from it, so you can use this
document for an implementation under another license. Some sections say what a part of KiCad is
called (such as `DSNLEXER`), so that you can look it up. If you do not want your work to be derived
from KiCad's, look at its behavior and not at its code.

KiCad's developers publish their own
[format documentation](https://dev-docs.kicad.org/en/file-formats/). It is shorter, and does not
cover all that is here, but it is the closest there is to a specification. Where it and this
document disagree, test with KiCad.

### Notation

Syntax is shown as in the files, with these additions:

- `NAME` in capitals stands for a value. `X Y`, `W H`, and similar are lengths in millimeters.
- `[...]` around something means that it is optional.
- `...` means that what is before it can be repeated.
- `yes|no` means one of the two.

A **list** is what is in parentheses. Its **head** is the first word in it. An **atom** is anything
that is not a list. **Children** are the lists in a list.

"Not written if ..." says when KiCad's writer leaves something out. A reader must then use the
default. "Refused" means that KiCad reports an error and does not load the file.

## 2. The files of a project

A project is a directory with a project file. All files that belong to it share its name:

| File | Syntax | Contents | Section |
|---|---|---|---|
| `NAME.kicad_pro` | JSON | Project settings: net classes, rule severities, text variables, sheet list | [12](#12-project-files-kicad_pro) |
| `NAME.kicad_prl` | JSON | One person's view settings. Not needed to understand a design | [12](#local-settings-kicad_prl) |
| `NAME.kicad_sch` | S-expression | The root schematic. Its sheets refer to other `.kicad_sch` files | [8](#8-schematics-kicad_sch) |
| `NAME.kicad_pcb` | S-expression | The board | [11](#11-boards-kicad_pcb) |
| `NAME.kicad_dru` | S-expressions | Custom design rules | [14](#custom-design-rules-kicad_dru) |
| `sym-lib-table` | S-expression | Symbol libraries of the project | [13](#13-library-tables) |
| `fp-lib-table` | S-expression | Footprint libraries of the project | [13](#13-library-tables) |
| `design-block-lib-table` | S-expression | Design block libraries of the project | [13](#13-library-tables) |
| `*.kicad_wks` | S-expression | Drawing sheet (page frame and title block) | [14](#drawing-sheets-kicad_wks) |
| `*.kicad_jobset` | JSON | A list of export jobs | [14](#job-sets-kicad_jobset) |
| `fp-info-cache` | Text | Cache of footprint names. Can be ignored and deleted | |
| `NAME-backups/` | ZIP files | Backups of the project, `NAME-YYYY-MM-DD_HHMMSS.zip`. Can also be in the user's directory | |
| `.history/` | Directory | Local history that KiCad keeps for itself | |
| `*.lck` | JSON | Lock files of open documents (`~FILENAME.lck`) | [14](#lock-files) |
| `_autosave-FILENAME`, `*-bak` | As the original | Autosaved files and backups | |

Libraries are elsewhere, or in the project directory:

| File or directory | Syntax | Contents |
|---|---|---|
| `LIB.kicad_sym` | S-expression | A symbol library in one file |
| `LIB.kicad_symdir/` or any directory with `.kicad_sym` files | S-expression | A symbol library with one file per symbol |
| `LIB.pretty/` | Directory | A footprint library, with one `.kicad_mod` file per footprint |
| `LIB.kicad_blocks/` | Directory | A design block library, with one `.kicad_block/` directory per block |
| `*.kicad_dbl` | JSON | Settings of a database library |
| `*.kicad_httplib` | JSON | Settings of an HTTP library |

All text files are UTF-8. KiCad writes them without a byte order mark and with `\n` line ends on all
systems, but files that went through version control on Windows can have `\r\n`. Readers must accept
both.

> **Quirk:** KiCad cannot read S-expression files that start with a byte order mark (the bytes
> `EF BB BF`), which some editors on Windows add. It does accept one in JSON files. Skipping it is
> harmless in a reader, but never write one.

## 3. S-expression syntax

KiCad's S-expressions come from the Specctra DSN format. KiCad uses one lexer (`DSNLEXER`) for most
files and a second, separate grammar for [library tables](#library-table-syntax). They are similar
but not the same.

A file has one top-level list, such as `(kicad_sch ...)`. Only custom design rules (`.kicad_dru`)
have several.

### Tokens

At each position, a reader does the following, in this order:

1. **Whitespace** is skipped. That is space, tab, `\n`, `\r`, and NUL. NUL is there because of files
   from P-CAD. No other character is whitespace, so a non-breaking space or a form feed is part of a
   token.
2. **Comment.** If the character is `#` and there was only whitespace before it on its line, the
   rest of the line is skipped.
3. **`(` and `)`** are tokens of their own.
4. **`"`** starts a quoted string.
5. **Anything else** starts a bare token, which ends before the next whitespace, `(`, or `)`.

> **Quirk:** `#` only starts a comment as the first thing on a line. In `(a #b)`, `#b` is a token.
> This also works inside of lists. KiCad drops all comments when it saves, with one exception: those
> at the very start of a footprint file. (It does not rewrite `.kicad_dru` files, so comments are
> safe there.)

> **Quirk:** A `"` in a bare token is part of the token: `a"b c"` is the two tokens `a"b` and `c"`.

A bare token is a **number** if all of it matches this, and there is at least one digit before the
exponent:

```text
[-+]? [0-9]* ( . [0-9]* )? ( [eE] [-+]? [0-9]+ )?
```

So `1`, `-.5`, `5.`, and `1e-3` are numbers, and `0.254mm`, `1.2.3`, `-`, and `0x10` are **symbols**
(bare words). There is a third kind of atom, the **quoted string**. Keep apart in your data which of
the three an atom was:

- Where KiCad expects a keyword, such as `yes` or `solid`, a quoted `"yes"` is refused.
- Where it expects a number, a quoted number is refused.
- Where it expects text, all three are accepted. `(title Amp)` and `(title 5)` are fine. Before
  KiCad 6, text was only quoted if it had to be, so this is common in old files.

> **Quirk:** Numbers are read with a strict parser. A leading `+` is a number to the lexer, but is
> then refused as a value. A value that is too large for a 64-bit float is refused, and so is one
> that is so small that it becomes zero.

> **Quirk:** Where an integer is expected, KiCad stops at the first character that does not fit, so
> `1.5` is read as `1`. KiCad does not write this. Refusing it is reasonable.

### Quoted strings

A quoted string ends at the next `"` that is not escaped. These escapes are read:

| Escape | Meaning |
|---|---|
| `\"` `\\` | The character itself |
| `\n` `\r` `\t` | Line feed, carriage return, tab |
| `\a` `\b` `\f` `\v` | 0x07, 0x08, 0x0C, 0x0B |
| `\x` and one or two hex digits | That byte |
| `\` and one to three octal digits | That byte, cut off to eight bits |
| `\x` without a hex digit | `x` |
| `\` before anything else | The backslash is kept, and the next character is read normally |

- A raw line feed in a string is an error. (Other control characters are fine.)
- Hex and octal escapes give bytes and not characters, so collect bytes, and decode the result as
  UTF-8 at the end.

**Writing** is simpler. Only four characters are escaped: `\n`, `\r`, `\\`, and `\"`. All others,
including tabs and other control characters, are written as they are.

> **Quirk:** Because `\` before an unknown character is kept, `"C:\lib\foo"` reads as a path with a
> form feed in it (`\f`), but `"C:\Users"` reads as it looks. Always write `\\`.

### Library table syntax

`sym-lib-table`, `fp-lib-table`, and `design-block-lib-table` are read with another grammar:

- There are no comments. `#` is a normal character.
- NUL is not whitespace.
- Strings may have raw line breaks in them.
- Only `\n`, `\r`, `\\`, and `\"` are escapes. A backslash before anything else is kept together
  with the character after it, so `"C:\lib\foo"` reads as it looks.

### Numbers as text

KiCad only writes as many digits as are needed. To get the same bytes, format as follows.

**Lengths** are integers inside of KiCad (see [units](#units-and-coordinates)). Divide by the units
per millimeter to get a 64-bit float `v`, then:

- If `v` is not 0 and `|v| <= 0.0001`: fixed notation with 10 decimals. Remove trailing zeros, and
  then a trailing point.
- Otherwise: like C's `%.10g`, which is 10 significant digits without trailing zeros.

**Other numbers** (scales, ratios, opacity) do the same, but with 16 decimals for the small ones.

**Angles** use `%.10g`, without the rule for small numbers. In symbol libraries, the angles of
fields use `%g`, which is 6 significant digits.

> **Quirk:** `%.10g` switches to exponents from `1e10` on, such as `1e+10`. That cannot happen with
> lengths, but it can with other numbers. A negative zero is written as `-0`. A 64-bit float that is
> computed, such as an angle, can be `-0`, and KiCad's own files have a few of those.

Read numbers back as text if you want to write files without changing them: old and hand-made files
have forms such as `1.270` or `0.000000`.

### Layout

KiCad first makes the text without caring for the layout, and then runs a formatter over it that
only looks at the characters. Since KiCad 8, all S-expression files look the same because of this.
If your files should give clean diffs against KiCad's, follow these rules exactly:

1. Whitespace between two tokens becomes one space. There is none after `(` and before `)`. Where
   there was no whitespace, such as between `)` and a bare word in `(a 1)b`, none is added.
2. Each `(` starts a new line, with one tab for each list that it is in. The first `(` of the file
   does not.
3. A `)` goes directly after what is before it, unless the list has another list in it, or was
   wrapped (rule 5). Then it goes on its own line, with the tabs of the list's `(`. So `(at 1 2)`
   stays on one line, and a list that ends in a list does not.
4. If a `(xy ` directly follows another `(xy ...)`, it stays on that line, after a space, as long as
   the current column is below 99.
5. If the column is 72 or more where a space would go between two tokens, a line break and tabs for
   the current depth go there instead. This does not apply after an `(xy` list was opened, up to
   where the next list opens.
6. The file ends with one `\n`.

The column is counted in bytes, and a tab counts as one.

```text
(kicad_sch
	(version 20261130)
	(generator "eeschema")
	(wire
		(pts
			(xy 71.12 58.42) (xy 77.47 58.42)
		)
		(stroke
			(width 0)
			(type default)
		)
		(uuid "0c4f1a3c-3c2f-4d0e-8d7e-3a1b6f1b7a11")
	)
)
```

> **Quirk:** Rule 3 looks at the last character that is not whitespace, and rule 5 sets a flag that
> the next `)` clears. So if a list was wrapped and has a child after the wrap, the child's `)` goes
> on a line of its own, and not the list's. It is easiest to get this right by also working on the
> text, with a state of `column`, `depth`, `last character`, `wrapped`, and `after xy`.

There are two variants:

- **Library tables**: a `(lib ...)` list stays on one line.
- **Compact**: `font`, `stroke`, `fill`, `teardrop`, `offset`, `rotate`, and `scale` lists stay on
  one line. KiCad uses this on the clipboard, and for files if the advanced setting `CompactSave` is
  on.

KiCad 6 and 7 used two spaces per level and put short lists on the line of their parent. A reader
does not have to care.

The formatter is not safe for all text that a parser accepts. For example, it joins two top-level
bare tokens, and a `#` in the wrong place can become a comment when a line is wrapped. KiCad does
not write files where this matters. If yours can have them, check for it.

## 4. Conventions in all S-expression files

### Order

A list has a head, then values whose meaning depends on their position, then child lists:

```text
(property "Reference" "R1" (at 1.27 2.54 0) (effects (font (size 1.27 1.27))))
```

With few exceptions, KiCad accepts child lists in any order. This document lists them in the order
in which KiCad writes them. Write them in that order, for clean diffs and because of the exceptions.

> **Quirk:** Order sometimes matters without an error. Examples are `(pts ...)` in shapes, which are
> added up, `at` in a pad before its children, and `(net ...)` in tracks. They are noted where they
> come up.

### Unknown elements

KiCad refuses files with elements that it does not know. There is no general way to add data of your
own that KiCad would keep. What comes closest:

- `(property ...)` on symbols, sheets, labels, and footprints. People see these as fields.
- `(custom_property "KEY" "VALUE")` on most items, since versions `20260830` (schematics and
  symbols) and `20260831` (boards).
- Text variables and unknown keys in `.kicad_pro`, which is JSON.

For your own reader, being lenient is better: keep what you do not know as it is, report it, and
write it back.

### Versions

The first child of the top-level list is the format version, and the next two say who wrote it:

```text
(kicad_pcb
	(version 20261217)
	(generator "pcbnew")
	(generator_version "11.0")
```

- Versions are dates, as integers: `YYYYMMDD`. They are compared as numbers. Some are not real dates
  (`20211232`).
- Schematics, symbol libraries, and boards have separate version numbers. Footprint files use those
  of boards.
- `generator` is a quoted string since KiCad 8, and was a bare word before. In KiCad 5 and early
  versions of 6, it was `(host pcbnew "5.1.0")`, with two values.
- `generator_version` is there since KiCad 8. It is the KiCad version, without the last part
  (`9.0`). Development versions end in `.99`, so `10.99` became KiCad 11.

Do not use `generator` to decide how to read a file. Only `version` counts.

KiCad reads files of all older versions, and refuses those that are newer than itself ("created by a
more recent version"). It always writes its own newest version. So opening a file and saving it
changes it, and people with an older KiCad cannot open it any more. KiCad 11 can also save files for
KiCad 9 and 10. It then leaves out or replaces what they do not know.

> **Quirk:** Some meanings changed with a version while the syntax stayed the same. A reader that
> ignores `version` gets wrong values without an error. The most important cases:

| Before version | Files | What was different |
|---|---|---|
| `20250318` | Schematics, symbols | The text `~` means empty |
| `20260826` | All | The `thickness` of bold text included the factor for bold |
| `20260623` | Schematics, boards | Images had a scale that depended on their resolution |
| `20260306` | Schematics | `in_bom` in variants meant the opposite |
| `20260616` | Boards | The items of a footprint were stored as they are on the board, not as in the library |
| `20240108` | Boards | Bare flags and `(flag yes)` were mixed |

Each is explained where it belongs, and [Appendix A](#appendix-a-version-history) lists all.

If an S-expression has no version, such as text from the clipboard, KiCad reads it as if it was
current.

### Booleans

The same flag can appear in several forms, depending on the version:

| Form | Meaning | Used |
|---|---|---|
| `(hide yes)`, `(hide no)` | As it says | Since KiCad 8, everywhere |
| `(hide)` | Yes | A few versions between 7 and 8 |
| `hide` | Yes. Not there means no | Before |
| `(hide true)`, `(hide false)` | As it says | A few elements of boards |

Reading all forms everywhere is the safest. Some lists refuse some of the forms in KiCad, but that
does not matter for a reader.

> **Quirk:** "Not there" does not always mean "no". For many flags there are three states: yes, no,
> and not set, where not set means that a setting somewhere else applies. `(tenting ...)`,
> `(remove_unused_layers ...)`, and overrides in pads are like this. This document says so in each
> case.

### Units and coordinates

Files have lengths in millimeters. KiCad converts them to 32-bit integers when it reads them, and
works only with those:

| | Schematics and symbols | Boards and footprints |
|---|---|---|
| Internal unit | 100 nm | 1 nm |
| Units per millimeter | 10,000 | 1,000,000 |
| Units per mil (1/1000 inch) | 254 | 25,400 |
| Limit when read | ± 2,147,483,647 × 0.7071 (about 151.8 m) | ± 2,147,483,637 (about 2.147 m) |

To convert, multiply, clamp to the limit, and round, with halves away from zero. Use the same units
in your own data. Then values from files compare as they do in KiCad, and are written back with the
same digits. Floats in millimeters do not: whether two wires touch in a schematic is decided by
comparing integers for equality.

> **Quirk:** Squares of these integers do not fit into 32 bits, and sums of two may not. Use 64 bits
> for products and 128 bits (or care) for products of products.

> **Quirk:** Stroke widths are rounded but not clamped.

**Axes.** X goes to the right. Y goes **down** in schematics, boards, and footprints, and **up** in
symbol libraries. That includes the copies of library symbols in a schematic. So when a symbol is
placed, its Y coordinates are negated.

**Angles** are in degrees, and are kept as floats. A positive angle turns counterclockwise as seen
on the screen. KiCad does not normalize them when reading, so `-90` and `450` can appear.

> **Quirk:** Before KiCad 6 and in the angles of some schematic texts, angles are in tenths of a
> degree (`900` for 90°). In current files this is only left in the text of symbol libraries, see
> [texts in symbols](#texts-in-symbols).

### UUIDs

Almost everything has `(uuid "...")`. It is written as lowercase hex digits in the usual form
`8-4-4-4-12`, quoted since KiCad 8 and bare before. When reading, KiCad also accepts:

- Capital letters, no hyphens at all, and braces around it.
- One to eight hex digits. That is the time stamp that KiCad 5 used as an ID. It becomes the last
  four bytes of a UUID that is otherwise zero: `5E2F1A3B` becomes
  `00000000-0000-0000-0000-00005e2f1a3b`.

Text that is not a UUID is silently replaced with a new random one.

In boards, the element was `(tstamp ...)` before version `20231231`, and `(id ...)` in groups.

- The nil UUID (all zeros) means "none".
- Symbols and sheets are identified across files by **paths** of UUIDs, such as `/8a1f.../52c3...`.
  These are in instance data, in the project file, and in the board. Never give something a new UUID
  just because you save it: the annotation of symbols and the links from the board to the schematic
  would be lost.
- UUIDs can be duplicated in real files, for example after copying text in an editor. In a
  schematic, KiCad gives the second item with the same UUID a new one when it reads the file, by
  adding one to it until it is free.

### Colors

`(color R G B A)`, with red, green, and blue from 0 to 255, and opacity A from 0 to 1, clamped.

> **Quirk:** `(color 0 0 0 0)` means "not set", so that the default color applies. It is not a
> transparent black.

The project file writes colors as CSS text instead: `rgb(255, 0, 0)` or `rgba(255, 0, 0, 0.500)`.

### Embedded binary data

Images are Base64 text. Since KiCad 8, it is in quoted strings of 76 characters each:
`(data "iVBORw0..." "...")`. Before, it was bare tokens. Join all atoms of the list before you
decode it. [Embedded files](#embedded-files) are similar, but are compressed and are between `|`
characters.

## 5. Shared elements

These appear in more than one kind of file. Where schematics and boards differ, it says so.

### Points

```text
(xy X Y)
(pts (xy X Y) (xy X Y) ...)
(at X Y [ANGLE])
```

In boards, `pts` can also have arcs in it: `(arc (start X Y) (mid X Y) (end X Y))`.

### Stroke

```text
(stroke (width W) (type TYPE) [(color R G B A)])
```

- `width` 0 means the default of the item. In schematics, a negative width (of any value) means that
  the line is not drawn at all, only the fill.
- `type` is `default`, `solid`, `dash`, `dot`, `dash_dot`, or `dash_dot_dot`.
- The color is only used in schematics and symbols. It is not written if it is not set.

Before KiCad 7, boards had `(width W)` directly in the shape. That is still read.

### Line endings

Since `20260710` (symbols), `20260818` (schematics and boards), and on elliptical arcs of schematics
and symbols since `20261130`. On open shapes:

```text
(start_shape STYLE [(length L)] [(width W)] [(stroke (width W) (type TYPE))])
(end_shape ...)
```

`STYLE` is `none`, `arrow`, `arrow_open`, `circle`, or `square`. `none` is not written. A length or
width of 0 means the default, and is not written. The stroke is only written if its width is not 0.

### Fill

In **schematics and symbols**:

```text
(fill (type TYPE) [(color R G B A)])
```

`TYPE` is one of:

| Type | Meaning |
|---|---|
| `none` | Not filled |
| `outline` | With the color of the outline |
| `background` | With the background color of symbols |
| `color` | With `(color ...)` |
| `hatch`, `reverse_hatch`, `cross_hatch` | Hatched with `(color ...)`. Since `20250222` |

The color is only written for the last four, and then always, even if it is `0 0 0 0`.

[Sheets](#sheets) leave out the type: `(fill (color R G B A))`.

In **boards**, a fill is `(fill yes|no|hatch|reverse_hatch|cross_hatch)`. In older files it is
`(fill solid|none)`. See [shapes](#shapes-on-boards).

### Text effects

```text
(effects
	(font
		[(face "NAME")]
		(size HEIGHT WIDTH)
		[(line_spacing FACTOR)]
		[(thickness W)]
		[(bold yes)]
		[(italic yes)]
		[(color R G B A)]
	)
	[(justify [left|right] [top|bottom] [mirror])]
	[(href "URL")]
)
```

> **Quirk:** `size` has the **height first**, then the width.

- `face`: not there means KiCad's built-in stroke font. The names `KiCad Font` and `Default Font`
  mean the same. Any other name is an outline font of the system, or an embedded one.
- `size`: clamped to 0.001–250 mm when read, except for the names and numbers of pins. The default
  is 1.27 mm in schematics (50 mil) and 1.524 mm on boards (60 mil).
- `line_spacing`: a factor, default 1.
- `thickness`: the width of the strokes. Not there or 0 means automatic. That is the width of the
  text divided by 8, or by 5 for bold text, rounded. For drawing, the result is limited to a quarter
  of the height or width of the text, whichever is smaller.
- `color` and `href` are for schematics and symbols only. A board with them is refused.
- `justify`: what is not named is centered. `left`, `right`, `top`, and `bottom` name the side of
  the text that is at its position. If all is centered, `justify` is not written.
- `mirror` is for boards only. In schematics it is read and ignored.
- `bold` and `italic` were bare words in the `font` list before KiCad 8.

> **Quirk:** From version `20260826` on, `thickness` of bold text is the width before it is made
> bold, and is multiplied by 1.6 for drawing. Before, it was the final width. To convert: if the
> text is bold, the font is the stroke font, and the thickness is more than 1 internal unit, divide
> it by 1.6, round it, and use at least 2 units.

> **Quirk:** Older files have a `hide` or `(hide yes)` **inside** of `effects`. It belongs to the
> text's owner (field, footprint text, pin name). Current files have `(hide yes)` in the owner
> itself.

### Properties (fields)

This is the form in schematics and symbols. [Footprints](#properties-and-fields) use another one.

```text
(property [private] "NAME" "VALUE"
	(at X Y ANGLE)
	[(hide yes)]
	(show_name yes|no)
	(do_not_autoplace yes|no)
	(effects ...)
	[(custom_property "KEY" "VALUE")]...
)
```

- `private` is a bare word before the name. It marks a user's field in a library that does not go to
  placed symbols.
- `show_name`: draw `NAME: VALUE` instead of `VALUE`.
- `do_not_autoplace`: automatic placement leaves this field alone.
- In symbol libraries, `(hide yes)` comes after `do_not_autoplace` instead of before `show_name`.
- `show_name` and `do_not_autoplace` are always written since `20251028` (schematics) and `20251024`
  (symbols). Before, they were written only if set, without a value: `(show_name)`.
- `effects` is always written.
- Before `20220929` there was an `(id N)`. Ignore it.

> **Quirk:** Names are unique in one owner. If a name comes up twice, KiCad does not refuse it, but
> renames the second to `NAME_1`, or the first of `NAME_1` to `NAME_9` that is free. If all are
> taken, the field is dropped. An empty name is refused.

> **Quirk:** Before version `20250318`, a value of `~` meant empty. Since then, it is a tilde. Empty
> values are written as `""`. Pin names have the same change.

What the names mean depends on the owner: see [symbols](#fields-of-symbols), [sheets](#sheets), and
[footprints](#properties-and-fields).

### Custom properties

```text
(custom_property "KEY" "VALUE")
```

Since `20260830`. Data for scripts and other programs that people do not see on the drawing. They
can be on nearly all items. They are written sorted by key. If a key comes up twice, the last value
counts.

### Paper

```text
(paper "A4" [portrait])
(paper "User" WIDTH HEIGHT)
```

It was `(page ...)` before version `20200506` (schematics) and `20200512` (boards).

Sizes are in landscape unless `portrait` follows:

| Name | mm | Name | Inches |
|---|---|---|---|
| `A5` | 210 × 148 | `A`, `USLetter` | 11 × 8.5 |
| `A4` | 297 × 210 | `B`, `USLedger` | 17 × 11 |
| `A3` | 420 × 297 | `C` | 22 × 17 |
| `A2` | 594 × 420 | `D` | 34 × 22 |
| `A1` | 841 × 594 | `E` | 44 × 34 |
| `A0` | 1189 × 841 | `USLegal` | 14 × 8.5 |
| | | `GERBER` | 32 × 32 |

- Names are compared without regard to case. An unknown one is refused.
- Not there means A4 in landscape.
- Custom sizes are clamped to 25.4–3048 mm in schematics, and 25.4–1219.2 mm in boards.

> **Quirk:** KiCad keeps custom sizes in mils, as floats. So `(paper "User" 431.8 279.4)` can come
> back with a last digit that differs.

> **Quirk:** `portrait` after a custom size swaps its sides if it is not higher than wide. It is not
> written again.

### Title block

```text
(title_block
	[(title "...")]
	[(date "...")]
	[(rev "...")]
	[(company "...")]
	[(comment 1 "...")] ... [(comment 9 "...")]
)
```

Empty entries are not written, and neither is the list if all are empty. `date` is any text. The
number of a comment is from 1 to 9. All texts can have [variables](#text-variables) in them.

### Embedded files

Since version `20240706` (boards), `20240620` (schematics), and `20240529` (symbols).

```text
(embedded_files
	(file
		(name "font.ttf")
		(type TYPE)
		[(data |BASE64
			BASE64
			BASE64|)]
		(checksum "...")
	)
	...
)
```

- `TYPE` is `font`, `model`, `datasheet`, `worksheet`, or `other`.
- `data` is the content, compressed with [Zstandard](https://datatracker.ietf.org/doc/html/rfc8878)
  and then encoded with Base64 in lines of 76 characters. The first line starts with `|`, and the
  last ends with `|`. To the lexer, these are bare tokens, so join them and take off the bars.
- `checksum` is a hash of the content before compression. See below.
- `name` must come first. A second `name` in the same `file` starts over.
- Files are written sorted by name. If a name comes up twice, the first counts.
- Next to it can be `(embedded_fonts yes|no)`, which says if the fonts that are used should be
  embedded when saving.

Other elements refer to an embedded file with the URL `kicad-embed://NAME`, for example as the
datasheet of a symbol or the path of a 3D model.

**Checksums.** Since `20240819`, it is MurmurHash3 in the form `x64_128`, with `ABBA2345`
(hexadecimal) as the seed. It is written as two numbers of 64 bits, each with 16 hex digits in
capitals. For example:

| Content | Checksum |
|---|---|
| nothing | `0A8AD5D826E19AE9B0771881583631B3` |
| `KiCad` | `E9C14C2813B3AA5EB306F4EEFF8A9733` |
| `0123456789abcdef` | `A2E871E8F5C9610A710D34C0ACB593B9` |
| `0123456789abcdefg` | `78C3DA49CA0AA4074530040AA05EF7A9` |

Before `20240819`, it is SHA-256, with 64 hex digits in lowercase. The number of digits tells which
one it is.

> **Quirk:** KiCad had an error in this hash until March 2026. All files that were written before
> have wrong checksums if the length of the content is not a multiple of 16. If `r` bytes are left
> after the last block of 16, the old code did this:
>
> - It added `4 - (r mod 4)` zero bytes to them, so between one and four, and counted these in the
>   total length.
> - For `r` from 12 to 15, this gives a full 16 bytes. The final step, which only looks at the
>   length modulo 16, then skipped them completely. Only the length shows that they were there.
>
> So the old checksum of `KiCad` is `EA00B45AD3876F23B385C5547F3220BD`, and that of `0123456789abc`
> is `0FC02384A29118F69FFB8F37551022E3` (it should be `D70298387290BAFF37BF2A82FE083A3C`). Accept
> both when you read, and write the right one. In KiCad's own test files, most checksums are of the
> old form.

> **Quirk:** Footprints on a board and symbols in a schematic list their files **without** `data`.
> The data is once in the `embedded_files` of the board or the schematic. Look there by name, or by
> checksum if two footprints have different files with the same name.

> **Quirk:** A Base64 line that has only digits in it is a number to the lexer, and KiCad then
> refuses its own file. This is very unlikely with 76 characters, but the last line can be short.
> Quoted lines are also read, so a writer can avoid this by quoting such a line.

> **Quirk:** KiCad 9.0.0 wrote an empty `(data)` in places. Read it like no data.

## 6. Text: escapes, markup, and variables

Once a string is read from the file, there can be up to three more languages in it. They are
processed in this order:

1. [Escapes in names](#escapes-in-names): `{slash}` becomes `/`.
2. [Variables](#text-variables): `${REFERENCE}` becomes `R1`.
3. [Markup](#markup): `~{RESET}` is drawn with a line above it.

Keep the text as it was in the file, and do this only for showing or comparing it.

### Escapes in names

Some characters have a special meaning in some names. For example, `/` separates the sheets in the
name of a net. In these places, KiCad writes a word in braces instead:

| Written | Is | Written | Is | Written | Is |
|---|---|---|---|---|---|
| `{slash}` | `/` | `{lt}` | `<` | `{space}` | space |
| `{backslash}` | `\` | `{gt}` | `>` | `{tab}` | tab |
| `{dblquote}` | `"` | `{colon}` | `:` | `{return}` | line feed |
| `{quote}` | `'` | `{comma}` | `,` | `{dollar}` | `$` |
| `{bar}` | <code>&#124;</code> | | | `{brace}` | `{` |

To unescape:

- Replace each of these. Keep braces with anything else in them as they are, but unescape what is
  between them.
- A `{` directly after `$`, `~`, `^`, or `_` belongs to a variable or to markup. Keep it and its
  `}`, and unescape what is between them.
- Do nothing with text of less than three characters.

What is escaped when writing depends on the place:

| Place | Escaped characters |
|---|---|
| Labels, sheet pins, net names | `/`. Line breaks are dropped |
| Names of library items | `\ < > : "`. Line breaks are dropped. Older versions escaped `/` too |
| File names made from names of library items | `/ \ " < >`, the vertical bar, `:`, tab, line breaks |

> **Quirk:** Two names can be equal without being the same text, such as a label `A{slash}B` and a
> sheet pin `A/B`. Unescape both before you compare them.

> **Quirk:** Fields and texts are unescaped too, so a text with `{slash}` in it is shown with a `/`.
> There is no way to show the word itself other than writing `{brace}slash}`.

### Markup

In all text that is drawn:

| Markup | Meaning |
|---|---|
| `~{TEXT}` | A line above the text (inverted signals) |
| `^{TEXT}` | Superscript |
| `_{TEXT}` | Subscript |

- They can be nested: `~{A_{0}}`.
- A mark that is not closed is normal text.
- An escape in a mark, such as `~{A{slash}B}`, does not close it.
- Outside of marks, a web address (`http://` or `https://`, up to the next space) has no markup, so
  `_{` in one is normal text.

> **Quirk:** Before versions `20210606` (schematics and boards) and `20210619` (symbols), a line
> above was written as `~TEXT~`, where `~` switches it on and off, and `~~` is a tilde. This must be
> converted with these versions, and not later, as a single `~` is normal text now.

### Text variables

`${NAME}` stands for a value that depends on where the text is. Text in all fields, texts, text
boxes, tables, title blocks, and file paths can have them. Labels can too.

**Expanding** a text goes as follows:

1. Find `${` or `@{`, and the `}` that belongs to it, by counting braces. If there is none, the rest
   of the text is the name.
2. If the name has references in it (`${A${B}}`), expand these first.
3. Replace the reference with its value. If there is no such variable, leave `${NAME}` as it is. An
   empty `${}` is dropped.
4. Repeat all of it while the text still changes and has references in it, up to 6 times.

- `\${` and `\@{` are escaped. Do not expand them, and take away the backslash at the end.
- `@{...}` is an expression, such as `@{1 + 2}`. The variables in it are expanded first.
- Names that start with `ERC_WARNING`, `ERC_ERROR`, `DRC_WARNING`, or `DRC_ERROR` are messages for
  the checkers, as in `${ERC_WARNING check this}`. They are shown as nothing.

> **Quirk:** Set limits. A value that has itself in it several times grows exponentially, even with
> only 6 rounds. References by name (`${R1:VALUE}`, where the value is `${R2:VALUE}`, and so on) can
> also go on for very long. Good limits are 64 KiB for one text and 64 references in a row.

**Everywhere:**

| Variable | Value |
|---|---|
| `PROJECTNAME` | The name of the project |
| `CURRENT_DATE` | Today, as `YYYY-MM-DD` |
| `TITLE`, `ISSUE_DATE`, `REVISION`, `COMPANY`, `COMMENT1` to `COMMENT9` | From the title block |
| `FILENAME`, `FILEPATH` | Of the document. In schematics, always of the root sheet |
| `VARIANT` | The name of the current variant. In schematics also `VARIANTNAME` |
| Any other | From `text_variables` in the [project file](#12-project-files-kicad_pro) |

The entries of a title block can use the project's variables, but not others.

**On a sheet:** `#` is the page number and `##` how many pages there are. `SHEETNAME`, `SHEETFILE`,
and `SHEETPATH` (such as `/Power/Regulator/`, by names) are those of the sheet. The fields of the
sheet are variables too. What is not found in a sheet is looked up in the one above it, and then in
the project. `DNP`, `EXCLUDE_FROM_BOM`, `EXCLUDE_FROM_BOARD`, and `EXCLUDE_FROM_SIM` are a text such
as `DNP` if the attribute is set, and empty if not.

**In a symbol**, first its own, and then those of its sheet:

| Variable | Value |
|---|---|
| The name of any field, in any case | The shown text of that field |
| `REFERENCE`, `SHORT_REFERENCE` | `U1A`, `U1` |
| `UNIT` | `A` |
| `FOOTPRINT_LIBRARY`, `FOOTPRINT_NAME` | The two parts of the footprint |
| `SYMBOL_LIBRARY`, `SYMBOL_NAME`, `SYMBOL_DESCRIPTION`, `SYMBOL_KEYWORDS` | Of its library symbol |
| `SYMBOL_IS_POWER`, `SYMBOL_IS_LOCAL_POWER` | A text if it is, or empty |
| `PIN_NAME(N)`, `PIN_BASE_NAME(N)`, `PIN_ALT_LIST(N)` | Of the pin with number N: the chosen function, its name, and all alternates |
| `NET_NAME(N)`, `SHORT_NET_NAME(N)`, `NET_CLASS(N)` | Of the net on that pin |
| `REFERENCE(N)`, `SHORT_REFERENCE(N)`, `UNIT(N)` | Of the unit that has that pin |
| `OP`, `OP:PIN.FORMAT` | Results of a simulation |

**In a footprint**, first its own, and then those of the board: `REFERENCE`, `VALUE`, `LAYER`,
`FOOTPRINT_LIBRARY`, `FOOTPRINT_NAME`, `EXCLUDE_FROM_BOM`, `EXCLUDE_FROM_POS_FILES`,
`EXCLUDE_FROM_BOARD`, `EXCLUDE_FROM_SIM`, `DNP`, `PIN_NAME(N)`, `NET_NAME(N)`, `SHORT_NET_NAME(N)`,
`NET_CLASS(N)`, and all fields. **On a board**, `LAYER` is the name of the layer of the text, and
the `(property ...)` elements of the board are variables.

**Of another item:** `${ID:NAME}`, where `ID` is a UUID, a path of UUIDs, or a reference such as
`R1` or `U1A`. `NAME` is a variable of that item, such as a field. `${R1:VALUE:VARIANT}` is the
value in a variant. If there is no such item, the text is `<Unresolved: R1>`.

> **Quirk:** In files, KiCad stores the UUID (`${0c4f1a3c-...:VALUE}`), and shows the reference
> while someone edits the text, so that the text still works after annotating again. Files from
> others, and texts that someone typed in, can have either.

> **Quirk:** Environment variables in file paths use the same syntax: `${KICAD10_3DMODEL_DIR}/...`.
> They are looked up last. `$(NAME)` and `$NAME` are read there too. See
> [Library tables](#paths-and-environment-variables).

### Natural sorting

KiCad sorts names with numbers in them by the value of the numbers, so that `R2` comes before `R10`.
Files depend on this in a few places, such as the order of [pages](#uses-of-a-file) and of
components in a [netlist](#netlists-net). To compare two texts, go through both at the same time:

1. If both are at a digit, read all digits that follow in each, and compare the two numbers. If they
   are equal, go on after them.
2. Otherwise, compare one character of each. In most places, case does not matter.
3. If one of the texts ends, it comes first.

> **Quirk:** `R01` and `R1` are equal in this order, although they are different texts. If your
> sorting needs a fixed result, compare the texts themselves next.

## 7. Symbol libraries (`.kicad_sym`)

```text
(kicad_symbol_lib
	(version 20261130)
	(generator "kicad_symbol_editor")
	(generator_version "11.0")
	(symbol "NAME" ...)
	...
)
```

The same `(symbol ...)` lists are in the `lib_symbols` of schematics.

**Y points up** in everything in this section.

### Libraries

- Names are unique in a library. If one comes up twice, the later one counts.
- KiCad writes parents before the symbols that are derived from them: sorted by how many ancestors a
  symbol has, and then by name (by character code, not alphabetically). A reader should not rely on
  it.
- A library can also be a **directory**, usually called `LIB.kicad_symdir`, with any number of
  `.kicad_sym` files. Together they are one library. Each file is a complete library with a header.
  Usually there is one symbol per file, but derived symbols can be in the file of their parent, and
  a parent can be in another file than its children. So link parents only after reading all files.

> **Quirk:** If KiCad cannot read one symbol, it reports it, loads all others, and then refuses to
> save the library, because that would delete the symbol. To be able to save, keep the text of what
> you could not read.

### Identifiers

A symbol is named `NICKNAME:NAME` outside of its library, such as `Device:R`. The nickname comes
from the [library table](#13-library-tables), not from the file name. Split at the **first** colon.

Names cannot have `<`, `>`, `"`, `\`, `:`, tab, or line breaks in them. A `/` is allowed. Older
versions wrote it as `{slash}`. Replace that when reading names, in `extends`, `lib_id`, and
`lib_name` too.

### Symbol

```text
(symbol "NAME"
	[(power global|local)]
	[(body_styles demorgan | "STYLE1" "STYLE2" ...)]
	[(pin_numbers (hide yes))]
	[(pin_names [(offset D)] [(hide yes)])]
	(exclude_from_sim yes|no)
	(in_bom yes|no)
	(on_board yes|no)
	(in_pos_files yes|no)
	(duplicate_pin_numbers_are_jumpers yes|no)
	[(jumper_pin_groups ("1" "2") ("3" "4" "5") ...)]
	(property ...)...
	[(associated_footprints (footprint "LIB:NAME" [(map "MAP")])...)]
	[(pin_maps (pin_map "MAP" (entry "PIN" "PAD")...)...)]
	(symbol "NAME_1_1" ...)...
	(embedded_fonts yes|no)
	[(embedded_files ...)]
)
```

| Element | Meaning | If not there |
|---|---|---|
| `power` | The symbol gives its net a name: its `Value`. `global` is for the whole design, `local` for its sheet. An empty `(power)` is from before `20250227` and means global | Not a power symbol |
| `body_styles` | Alternate drawings of the symbol. `demorgan` stands for two styles with fixed names. Since `20250827` | One style |
| `pin_numbers`, `pin_names` | If they are hidden for all pins. Before `20241004`, a bare `hide` | Shown |
| `offset` | How far inside of the body pin names are. **0 puts them above the pin**, and the numbers below | 0.508 mm (20 mil) |
| `exclude_from_sim`, `in_bom`, `on_board`, `in_pos_files` | Defaults for placed symbols | `no`, `yes`, `yes`, `yes` |
| `duplicate_pin_numbers_are_jumpers` | Pins with the same number are connected in the part | `no` |
| `jumper_pin_groups` | Pins that are connected in the part. Names must be quoted. Since `20250324` | None |
| `associated_footprints` | Footprints that this symbol is made for. Since `20260629` | None |
| `pin_maps` | Maps from pin to pad numbers. Without one, they are the same. Since `20260629` | None |

In a repeated `pin_map`, the later one replaces the first, at its place. In a repeated `entry` for
the same pin, the same is true.

> **Quirk:** Before `20250827`, a second body style was not declared. If a symbol has units with a
> body style above 1 that are not empty, it has De Morgan styles. From that version on, the
> declaration counts, and units with a body style that is not declared are dropped.

### Derived symbols

```text
(symbol "LM358"
	(extends "LM2904")
	(property ...)...
	(embedded_fonts no)
)
```

A derived symbol has the drawings, pins, and settings of its parent, and only overrides fields. The
parent is in the same library, and can be derived itself (since `20230819`). Check for loops.

To get the complete symbol ("flattening"):

1. Start with a copy of the root ancestor, and give it the name of the derived symbol.
2. For each symbol on the way down, put its fields over those that are there. A mandatory field that
   is empty does not replace anything. User fields replace even if they are empty. Fields that are
   new are added.
3. Keywords, footprint filters, and associated footprints replace those of the parent if they are
   not empty.
4. Embedded files are merged. If two have the same name, that of the derived symbol counts.

Schematics always have flattened copies in `lib_symbols`.

### Fields of symbols

These five are mandatory. Each symbol has them, in this order, and they are visible or not by
default:

| Field | Default | In a library, holds |
|---|---|---|
| `Reference` | Visible | The prefix, such as `R` or `U`. If it starts with `#`, the symbol is not a part: it is never in the BOM, the netlist, or on the board |
| `Value` | Visible | Usually the name. For power symbols, the net |
| `Footprint` | Hidden | `NICKNAME:NAME` of the default footprint, or empty |
| `Datasheet` | Hidden | A URL |
| `Description` | Hidden | Text |

- Their names are compared without regard to case, and only for these five.
- If one is not in the file, it is there with an empty value.
- In a library, a second mandatory field of the same name replaces the first.

Four more names are not fields but settings of the symbol that are written like fields:

| Property | Meaning |
|---|---|
| `ki_keywords` | Words for searches, separated by spaces |
| `ki_fp_filters` | Patterns for footprint names, such as `SOIC* DIP?8*`, separated by whitespace |
| `ki_locked` | If it is there, with any value, the units of the symbol cannot be swapped |
| `ki_description` | Before `20230620`. The value of `Description` |

> **Quirk:** A space in a footprint filter is written as `{space}`, and other
> [escapes](#escapes-in-names) are read too. Split at whitespace first, and then unescape.

### Units

The drawings are in nested symbols, whose names have two numbers at the end:

```text
(symbol "LM358_1_1"
	[(unit_name "Amplifier A")]
	ITEM...
)
```

The name is `SYMBOL_UNIT_STYLE`, with the name of the symbol without its library nickname.

- **Unit 0** is drawn with all units. **Style 0** is drawn with all body styles. So what is shown
  for unit 2 in style 1 is the sum of `_0_0`, `_0_1`, `_2_0`, and `_2_1`.
- The number of units is the highest one that is in use, and at least 1.
- A unit is called A, B, ... Z, AA, AB, ... unless it has a `unit_name`.
- Items that are directly in the symbol, and not in a unit, belong to unit 1 and style 1.

> **Quirk:** The name of the symbol can have `_` and digits in it (`74LS00_1`). Take off the known
> name of the symbol from the front, and then one more character. Do not search for `_` from the
> front.

> **Quirk:** Names of units do **not** have the nickname, also in a schematic, where the symbol
> itself has it: `(symbol "Device:R" (symbol "R_0_1" ...))`.

> **Quirk:** If a symbol in a schematic is called `R_1`, because the design has two different
> versions of `Device:R` (see [lib_name](#library-symbols-in-the-schematic)), its units are called
> `R_1_0_1`.

### Pins

```text
(pin TYPE SHAPE
	(at X Y ANGLE)
	(length L)
	[(hide yes)]
	(name "NAME" (effects (font (size S S))))
	(number "NUMBER" (effects (font (size S S))))
	[(number_display first|first_and_icon|first_and_count|icon_only)]
	[(stack_icon_on_name yes)]
	[(alternate "NAME" TYPE SHAPE)]...
	[(custom_property ...)]...
)
```

- `TYPE`: `input`, `output`, `bidirectional`, `tri_state`, `passive`, `free`, `unspecified`,
  `power_in`, `power_out`, `open_collector`, `open_emitter`, or `no_connect`. The last was
  `unconnected` before `20210123`.
- `SHAPE`: `line`, `inverted`, `clock`, `inverted_clock`, `input_low`, `clock_low`, `output_low`,
  `edge_clock_high`, or `non_logic`.
- `at` is the end that wires connect to. The angle is the direction **from there to the body**: 0 is
  to the right, 90 is up, 180 left, 270 down. Others are refused.
- `length` can be 0. The default is 2.54 mm. Text sizes can be 0 too, and are not clamped.
- Of the effects, only the height of the text is used.
- `alternate`: other functions, one of which can be chosen for a placed symbol. Sorted by name.
- `number_display` and `stack_icon_on_name` are for stacked pins, since `20261123`.

> **Quirk:** Before `20250318`, `~` as a name or number means empty. Since then, an empty name is
> `""`, and `~` is shown as a tilde.

> **Quirk:** A `power_in` pin that is **hidden** makes a global net with the name of the pin, even
> if nothing is connected to it. This only holds for symbols that are not power symbols.

> **Quirk:** The number of a pin is not a number, but any text (`A12`, `MP`). Several pins can have
> the same number.

**Stacked pins.** Since `20250901`, one pin can stand for several pads, with its number in brackets:
`[1,3,A5-A8]`.

- Items are separated by commas. Spaces around them do not count.
- A range has the same prefix on both sides, and a number that does not get smaller.
- `\` before `[`, `]`, `,`, `-`, or `\` makes it a normal character (since `20260622`).
- If a range is wrong (`[8-5]`, `[A1-B3]`), the whole number counts as normal text.

Before this, stacked pins were several pins at the same position, of which all but one were hidden.
That is still common.

### Graphics in symbols

All graphics start with an optional bare `private`, which means that the item is only shown in the
symbol editor. They have a stroke, a fill, and custom properties:

```text
(arc [private] (start X Y) (mid X Y) (end X Y) STROKE [ENDINGS] FILL)
(bezier [private] (pts (xy X Y) (xy X Y) (xy X Y) (xy X Y)) STROKE [ENDINGS] FILL)
(circle [private] (center X Y) (radius R) STROKE FILL)
(ellipse [private] (center X Y) (major_radius R) (minor_radius R) (rotation_angle A) STROKE FILL)
(ellipse_arc [private] (center X Y) (major_radius R) (minor_radius R) (rotation_angle A)
	(start_angle A) (end_angle A) STROKE [ENDINGS] FILL)
(polyline [private] (pts (xy X Y)...) STROKE [ENDINGS] FILL)
(rectangle [private] (start X Y) (end X Y) [(radius R)] STROKE FILL)
```

`STROKE`, `FILL`, and `ENDINGS` are as in [shared elements](#stroke). If a shape has a stroke
without a `width`, it is 6 mil. If it has no stroke at all, the width is 0. In both cases, a width
of 0 is drawn with the default width.

- A `polyline` is only closed if its last point is the first one. If it is filled, it is filled as
  if it was closed.
- A `bezier` has a start, two control points, and an end. Curves that go on are several items.
- The angles of ellipses are in degrees. An `ellipse_arc` goes from the start to the end angle.
- `radius` of a rectangle is for round corners, since `20250829`.

> **Quirk:** Arcs in files up to `20230121` can be wrong in two ways that KiCad corrects when it
> reads symbols (but not for arcs on a sheet): An arc of more than 180° stands for the rest of its
> circle, from its end to its start. An arc of exactly 180° is made 179.5°. Before `20211014`, arcs
> were given by `(radius (at X Y) (length R) (angles A1 A2))` and the ends.

> **Quirk:** In a filled polyline, a last point that is the same as the one before it is read as the
> first point instead. Some versions wrote closed shapes like this.

> **Quirk:** The `radius` of a rectangle is cut off to internal units, and not rounded. 0.0003 mm
> becomes 2 units, not 3.

> **Quirk:** When a symbol is loaded, Y is flipped, but the angles of ellipses are not. So a rotated
> ellipse in a library leans the other way than its angle says in a system with Y up.

### Texts in symbols

```text
(text [private] "TEXT" (at X Y ANGLE) (effects ...))
(text_box [private] "TEXT" (at X Y ANGLE) (size W H) (margins L T R B) STROKE FILL (effects ...))
```

> **Quirk:** The angle of `text` in symbols is in **tenths of a degree**: `900` is 90°. That of
> `text_box`, fields, and texts on sheets is in degrees.

> **Quirk:** A `text` with `hide` in its effects is turned into a user field when KiCad loads it.

- `size` can be negative, as Y points up.
- Without `margins`, all four are 0.8 times the height of the text.
- The default justification of a text box is `left top`, not centered.
- `(start X Y)` and `(end X Y)` instead of `at` and `size` are from versions before `20220328`.

## 8. Schematics (`.kicad_sch`)

One file is one sheet. A design is a tree of sheets, starting with the root file. The same file can
be in the tree several times, which makes most of the difficult parts of this format. See
[Hierarchy](#hierarchy-and-instances).

```text
(kicad_sch
	(version 20261130)
	(generator "eeschema")
	(generator_version "11.0")
	(uuid "...")
	(paper "A4")
	[(title_block ...)]
	(lib_symbols (symbol ...)...)
	[(bus_alias "NAME" (members "NET" ...))]...
	ITEM...
	[(net_chain ...)]...
	[(sheet_instances (path "/" (page "1")))]
	[(symbol_instances ...)]
	[(embedded_fonts yes|no)]
	[(embedded_files ...)]
)
```

- `uuid` is the ID of this **file**. That of the root file is the first part of all instance paths.
- `net_chain`, `sheet_instances`, `embedded_fonts`, and `embedded_files` are only in the root file.
  KiCad also reads the last two from other files: it keeps the first embedded file of a name, and
  goes by the `embedded_fonts` of the last file that it reads.
- `symbol_instances` is from before `20221002`. `bus_alias` was moved to the project file with
  `20250925`, but is still read.

KiCad writes items sorted by type and then by UUID: graphic shapes, texts, text boxes, junctions,
no-connect markers, bus entries, lines (with wires and buses), images, tables, labels, global
labels, hierarchical labels, rule areas, directive labels, symbols, groups, sheets. The order has no
other meaning. Overlapping items are drawn by their type.

Most items end with the same elements, which are left out in the following: `(uuid "...")`,
`[(locked yes)]` (since `20260326`), and `[(custom_property ...)]...`.

> **Quirk:** Two items in one file can have the same UUID. KiCad adds one to the second (seen as a
> 128-bit number) until it is one that did not come up yet, in the order of the file. Group members
> still name the old one.

### Wires, buses, and lines

```text
(wire (pts (xy X1 Y1) (xy X2 Y2)) STROKE)
(bus (pts (xy X1 Y1) (xy X2 Y2)) STROKE)
(bus_entry (at X Y) (size DX DY) STROKE)
(junction (at X Y) (diameter D) (color R G B A))
(no_connect (at X Y))
```

- Wires and buses have exactly two points. A corner is two wires.
- A `bus_entry` goes from `at` to `at + size`. Neither end has to be the one at the bus.
- A diameter of 0 means the default, from the project.

What touches what is decided by comparing coordinates exactly, in internal units:

- These have connection points: both ends of a wire and of a bus entry, pins, sheet pins, labels,
  and junctions. All that have one at the same position are connected.
- A wire or bus is also connected to each connection point that is **on** it anywhere, not only at
  its ends. So a wire that ends in the middle of another one is connected to it, with or without a
  junction, and so is a pin or a label there.
- Two wires that only **cross** are not connected, since neither has a connection point there. A
  junction or a label at the crossing connects them.
- Wires do not connect to buses. A bus entry connects a wire to a bus, and only as one of its
  [members](#net-names): the wire needs a label that says which.

> **Quirk:** When KiCad loads a schematic, it first merges wires that are in line with each other,
> have the same stroke, and meet or overlap. It does not merge two that meet at a junction. This can
> change what is connected. If two wires in line meet in the middle of a third one, without a
> junction, they become one wire that just crosses it, and are **not** connected to it. If they meet
> at an angle, they are. Files that KiCad has saved have a junction wherever this matters.

### Shapes in schematics

As in [symbols](#graphics-in-symbols), but without `private`, with `(uuid ...)`, and with Y down.

```text
(polyline (pts (xy X Y) (xy X Y)...) STROKE [ENDINGS] [FILL] (uuid "..."))
```

> **Quirk:** A `polyline` with two points is a line, and not a shape: KiCad sorts and writes it with
> the wires, and without a fill. Fewer than two are refused.

> **Quirk:** A fill of type `outline` is changed to `color` with the color of the stroke when it is
> read on a sheet. In a symbol, it stays.

### Texts in schematics

```text
(text "TEXT" (exclude_from_sim yes|no) (at X Y ANGLE) (effects ...))
(text_box "TEXT" (exclude_from_sim yes|no) (at X Y ANGLE) (size W H) (margins L T R B)
	STROKE FILL (effects ...))
```

- Angles are in degrees here.
- A text can have SPICE directives, which is what `exclude_from_sim` is for.
- Without `margins`, all four are half the width of the border plus 0.75 times the height of the
  text. (It is not the same as in symbols.)

### Tables in schematics

```text
(table
	(column_count N)
	(border (external yes|no) (header yes|no) [STROKE])
	(separators (rows yes|no) (cols yes|no) [STROKE])
	(column_widths W...)
	(row_heights H...)
	(uuid "...")
	(cells
		(table_cell "TEXT" (exclude_from_sim no) (at X Y ANGLE) (size W H) (margins L T R B)
			(span COLS ROWS) FILL (effects ...) (uuid "..."))
		...
	)
)
```

- Since `20240101`. Cells are row by row, and their number must be a multiple of `column_count`.
- A cell that covers others has a `span` of more than 1. The ones that it covers are still there,
  with a span of `0 0`.
- The strokes are only written if something is drawn with them.

### Images in schematics

```text
(image (at X Y) [(rotate A)] [(scale S)] [(opacity O)] (uuid "...") (data "BASE64"...))
```

- `at` is the **center**.
- The data is a complete image file, usually PNG or JPEG.
- The size is the number of pixels divided by the resolution of the image, times `scale`. The
  resolution is that in the file (`pHYs` in PNG, JFIF in JPEG), or 300 pixels per inch if there is
  none or it is 1 or less.
- `scale` and `opacity` are written with 6 significant digits.

> **Quirk:** `scale` depends on the version. Up to `20230121`, KiCad took 300 pixels per inch for
> all images. After that and before `20260623`, it used the resolution from the file, but rounded
> down to whole pixels per centimeter. To convert, multiply `scale` by the real resolution divided
> by the one that was assumed. In between, KiCad rounds pixels per inch to whole numbers.

> **Quirk:** A scale that is 0, not a number, or very small is read as 1.

### Labels

```text
(label "NAME" (at X Y ANGLE) [(fields_autoplaced yes)] (effects ...) (uuid "...") (property ...)...)
(global_label "NAME" (shape SHAPE) (at X Y ANGLE) ...)
(hierarchical_label "NAME" (shape SHAPE) (at X Y ANGLE) ...)
(netclass_flag "TEXT" (length L) (shape SHAPE) (at X Y ANGLE) ...)
```

| Kind | Scope of its name |
|---|---|
| `label` | Its sheet |
| `global_label` | The whole design |
| `hierarchical_label` | Its sheet, and the pin with the same name of the sheet symbol above |
| `netclass_flag` | Does not name a net. Gives the net [settings](#net-classes-and-directives) |

- `SHAPE` is `input`, `output`, `bidirectional`, `tri_state`, or `passive`, and for `netclass_flag`
  `dot`, `round`, `diamond`, or `rectangle`.
- `length` is that of the line from the point that connects to the symbol of the directive.
- The angle is the direction in which the text goes away from the point: 0 right, 90 up, 180 left,
  270 down. `justify` in the effects goes with it (`right` for 180 and 270).

> **Quirk:** Directive labels are called `directive_label` in some versions of KiCad 7's
> development, and KiCad reads both. But it writes `netclass_flag`.

> **Quirk:** In names, `/` is written as `{slash}`, and there are other
> [escapes](#escapes-in-names). A plain `/` can also come up.

Fields of labels:

- `Intersheetrefs` of global labels: the pages on which the label is. Its value is
  `${INTERSHEET_REFS}`. `Intersheet References` is an older name for it. KiCad 6 had `(iref X Y)` in
  early versions, with only the position of this field.
- `Netclass` (on any label, mostly directives): net classes, separated by commas. Older files have
  `Net Class`.
- `Component Class`: classes for the symbols in a rule area.
- Others are the user's.

#### Net classes and directives

A directive label that touches a wire gives its net the net class in its `Netclass` field. If it
touches the outline of a rule area, it does this for all nets with something in the area.

### Rule areas

```text
(rule_area
	[(locked yes)]
	(exclude_from_sim yes|no) (in_bom yes|no) (on_board yes|no) (dnp yes|no)
	[(instances ...)]
	(polyline (pts ...) STROKE FILL (uuid "..."))
)
```

Since `20240417`, and the attributes since `20250610`. The attributes apply to all symbols in it.
`instances` only has variants, since `20261113`.

> **Quirk:** The ID of the rule area is that of the `polyline` in it.

### Groups

```text
(group "NAME" (uuid "...") [(locked yes)] [(lib_id "LIB:BLOCK")] (members "UUID" ...))
```

- The name can be `""`, and must be quoted.
- Members can be other groups. They are written sorted.
- `lib_id` is the [design block](#design-blocks) from which the items come, since `20250513`.
- Empty groups are not written. Members that do not exist are dropped.

### Symbols on a sheet

```text
(symbol
	[(lib_name "NAME")]
	(lib_id "LIB:NAME")
	(at X Y ANGLE)
	[(mirror x|y)]
	(unit N)
	(body_style N)
	(exclude_from_sim yes|no)
	(in_bom yes|no)
	(on_board yes|no)
	(in_pos_files yes|no)
	(dnp yes|no)
	[(pin_map_override (mode library_default|named_map|identity|delegate) [(map "MAP")]
		[(edit "PIN" "PAD")]...)]
	[(passthrough block|force)]
	[(locked yes)]
	[(fields_autoplaced yes)]
	(uuid "...")
	(property ...)...
	[(pin "NUMBER" (uuid "...") [(custom_property ...)]... [(alternate "NAME")])]...
	[(instances ...)]
)
```

- `body_style` was `convert` before `20250827`.
- `(default_instance (reference ...) (unit ...) (value ...) (footprint ...))` is in files between
  `20220404` and `20221002`. Ignore it if there are other instances.
- `dnp`: do not populate. Since `20220914`.
- `pin_map_override`: which of the pin maps of the symbol to use. `delegate` means that of unit 1.
  The default is not written. Since `20260629`.
- `passthrough`: if a [net chain](#net-chains) goes on through this part. Since `20260512`.
- `pin`: one for each pin of the symbol, with its UUID and the chosen alternate function.

**Position.** The angle is 0, 90, 180, or 270. First, the symbol is turned counterclockwise, and
then it is mirrored. `(mirror x)` is about the X axis, so it swaps top and bottom. `(mirror y)`
swaps left and right. For a point `(px, py)` in the library, with Y up, the point on the sheet is

```text
x = X + a * px + b * -py
y = Y + c * px + d * -py
```

| Angle | a b c d | with `mirror x` | with `mirror y` |
|---|---|---|---|
| 0 | 1 0 0 1 | 1 0 0 -1 | -1 0 0 1 |
| 90 | 0 1 -1 0 | 0 1 1 0 | 0 -1 -1 0 |
| 180 | -1 0 0 -1 | -1 0 0 1 | 1 0 0 -1 |
| 270 | 0 -1 1 0 | 0 -1 -1 0 | 0 1 1 0 |

There are only eight different results. For example, 90 with `mirror y` is the same as 270 with
`mirror x`.

> **Quirk:** Positions of fields are on the sheet, and are **not** relative to the symbol. But their
> angles and justification are relative: if the symbol is turned by 90 or 270, a field with an angle
> of 0 is drawn vertically. If the symbol is mirrored, `left` and `right` are swapped. KiCad then
> draws the text so that it can be read from the bottom or from the right.

**Fields.** They are as in [library symbols](#fields-of-symbols), with these differences:

- A placed symbol has its own copies of all fields. Changing the library has no effect on them until
  someone updates the symbol.
- If a mandatory field comes up twice, the second becomes a user field with a
  [new name](#properties-fields).
- The value of `Reference` is only right for one instance. See below.

**Pins.** The UUIDs of pins are only used to refer to them, for example in the settings of the ERC.
When several pins have the same number, the entries are in the order of the pins in the library
symbol. Entries can be missing.

> **Quirk:** Fields named `Sim.Enable` (value `0`) and `Spice_Netlist_Enabled` (value `N`) are how
> older versions said `(exclude_from_sim yes)`. KiCad converts them and drops the fields.

### Library symbols in the schematic

`lib_symbols` has a flattened copy of each library symbol that the file uses, so that a schematic
can be read without its libraries. Always draw and connect with these copies. The libraries are only
needed for placing and updating.

The name of a copy is the `lib_id` of the symbols that use it: `(symbol "Device:R" ...)`.

> **Quirk:** If the same `lib_id` stands for different symbols in one file (because the library
> changed between placing them), the second copy is called `R_1`, without a nickname. Symbols that
> use it have `(lib_name "R_1")` as well as `(lib_id "Device:R")`. So to find the copy: use
> `lib_name` if it is there, and `lib_id` if not.

> **Quirk:** Copies can be missing, for example if the library was not found when the symbol was
> placed. KiCad then draws a box with `??`. A symbol without a copy has no pins, so it connects
> nothing.

### Sheets

```text
(sheet
	(at X Y)
	(size W H)
	(exclude_from_sim yes|no) (in_bom yes|no) (on_board yes|no) (dnp yes|no)
	[(locked yes)]
	[(fields_autoplaced yes)]
	(stroke (width W) (type solid) [(color R G B A)])
	(fill (color R G B A))
	(uuid "...")
	(property "Sheetname" "Power" ...)
	(property "Sheetfile" "power.kicad_sch" ...)
	[(property "Sheet reference suffix" "A" ...)]
	(pin "NAME" SHAPE (at X Y ANGLE) (uuid "...") (effects ...))...
	(instances (project "PROJECT" (path "/..." (page "2") [VARIANT]...)...)...)
)
```

- `Sheetname` and `Sheetfile` must be there. `Sheet name` and `Sheet file` are older names for them.
- `Sheetfile` is relative to the **file that has this sheet**, not to the project. Read `\` as `/`.
  It can have variables in it.
- `Sheet reference suffix` is added to the references of all symbols in the sheet and below. It is
  only written if it is not empty.
- The angle of a `pin` says on which side it is: 0 right, 90 top, 180 left, 270 bottom. Others are
  refused.
- `SHAPE` is one of the first five of [labels](#labels).
- A sheet pin connects to the `hierarchical_label` of the same name in the file. Names are compared
  after [unescaping](#escapes-in-names).

### Hierarchy and instances

A file can be used several times, by different sheets of one design, and also by different projects.
So what differs from use to use is stored for each:

```text
(instances
	(project "amplifier"
		(path "/ROOT/SHEET" (reference "R1") (unit 1) [VARIANT]...)
		(path "/ROOT/SHEET2" (reference "R101") (unit 1))
	)
)
```

- The **path** starts with the UUID of the root *file*. After it come the UUIDs of the sheet *items*
  on the way down. For symbols, it ends with the sheet that has the symbol. The UUID of the symbol
  is not in it. For a sheet, it ends with the sheet that *has* it, so its own UUID is not in it
  either.
- `project` is the name of the project file without its extension.
- For symbols, there are `reference` and `unit`. For sheets, there is `page`.

To load a design:

1. Read the root file. Its path is `/ROOT`.
2. For each sheet in it, find the file, read it if it was not yet, and go on there with the path
   with the UUID of the sheet added.
3. Refuse a file that has itself as an ancestor. KiCad does not load that sheet.
4. For each symbol, in each path that leads to its file, take the entry of `instances` with that
   path. This gives the reference and the unit. If there is none, use the `Reference` field and
   `unit` of the symbol, and treat it as not annotated.

> **Quirk:** `(property "Reference" ...)` and `(unit ...)` in the symbol itself are only right for
> one of its uses. Use `instances`. Programs that only read the fields give wrong references for
> reused sheets, and seem to work for all others.

> **Quirk:** The project name in `instances` is often wrong, because the project was copied or
> renamed. Paths are unique, so look for the path in all projects first, and only use the name to
> choose between several.

> **Quirk:** Files that were used by more than one project keep the entries of all. Keep the ones
> that you do not use when you write the file.

> **Quirk:** Two files can refer to the same file with different names (`a.kicad_sch`,
> `../x/a.kicad_sch`). Compare paths after making them absolute.

> **Quirk:** A page number has no whitespace in it: KiCad takes it out when reading. An empty one
> becomes `#`. The number is any text. The page of the root is in `sheet_instances`, with the path
> `/`.

**In older versions**, the same data was in the root file: `symbol_instances` before `20221002`, and
`sheet_instances` for all pages before `20221110`:

```text
(sheet_instances (path "/" (page "1")) (path "/SHEET" (page "2")))
(symbol_instances
	(path "/SHEET/SYMBOL" (reference "R1") (unit 1) (value "10k") (footprint "LIB:NAME"))
)
```

Before `20221002`, paths in both do **not** start with the UUID of the root file. Those of symbols
end with the UUID of the symbol. Between the two versions, paths in `sheet_instances` do start with
it. References in `symbol_instances` have priority over fields. The `value` and `footprint` replace
the fields too. Until `20221126`, `instances` in the symbols could have these two as well.

### Variants

Since `20250922`. A project can have variants of a design, which are listed in the
[project file](#schematic-settings). What is different in a variant is in the instances:

```text
(variant
	(name "Low cost")
	[(dnp yes|no)]
	[(exclude_from_sim yes|no)]
	[(in_bom yes|no)]
	[(on_board yes|no)]
	[(in_pos_files yes|no)]
	[(field (name "Value") (value "4k7"))]...
	[(symbol_override "LIB:NAME")]
	[(pin_map_override ...)]
)
```

Only what differs from the item itself is written, and a variant without any differences is not
written at all. So a reader starts with the values of the item. Sheets can have all but the last
two, and rule areas only have the first four.

> **Quirk:** Before `20260306`, `in_bom` of variants of symbols and sheets had the opposite meaning.

> **Quirk:** As the attributes of the item can come after `instances` in a file that KiCad did not
> write, read the variants at the end.

### Net chains

Since `20260512`. Only in the root file:

```text
(net_chain "NAME"
	(from "U1" "3")
	(to "J1" "1")
	[(net_class "CLASS")]
	[(color R G B A)]
	[(nets "NET" ...)]
)
```

`from` and `to` are a reference and a pin number. A chain without both ends is not written. Unlike
elsewhere, KiCad skips elements in here that it does not know.

### Net names

The file does not have the nets of a design. They have to be worked out from the wires, labels, and
pins. That is outside of this document, but some things about their names matter here, because names
are stored in boards and projects:

- A net of a local label has the path of its sheet, by names: `/Power/VREF`. On the root sheet, it
  is `/VREF`. A net of a global label, a power symbol, or a hidden `power_in` pin has no path:
  `GND`.
- A net without a label is called `Net-(R1-Pad2)`, with the reference and number of one of its pins,
  or `Net-(U1-OUT)` if the pin has a name.
- If there is only one pin on it, it is `unconnected-(R1-Pad2)`, or `unconnected-(U1-OUT-Pad3)` if
  the pin has a name.
- `/` in names of labels and sheets is escaped as `{slash}`, so that it is not a path.
- If a net has several names, a global one wins over a local one, and any name over those from pins.

**Buses** have names that stand for several nets:

- A **vector** such as `D[0..7]` stands for `D0` to `D7`.
  - The two numbers must be different, so `D[1..1]` is a normal name. Their order does not matter:
    `D[7..0]` is the same.
  - If one of them has leading zeros, all members get as many digits as the longer of the two:
    `D[08..11]` is `D08`, `D09`, `D10`, `D11`.
  - After the bracket, only `+`, `-`, `P`, or `N` can follow, for differential pairs: `D[0..2]+` is
    `D0+`, `D1+`, `D2+`.
- A **group** such as `USB{DP DM}` stands for `USB.DP` and `USB.DM`. Without a prefix, `{A B}` is
  `A` and `B`.
  - Members have spaces between them. A space in a name is written as `\ `, or the name is in
    quotes.
  - Members can be vectors, or [aliases](#schematic-settings) from the project file. In
    `W{Q[0..1] Z}`, they are `W.Q0`, `W.Q1`, and `W.Z`.
  - A group cannot be in another one, except by the name of an alias.

[Markup](#markup) can be around the whole name or around the brackets (`D_{[1..2]}`). Braces that
belong to it, such as in `~{RESET}`, are not groups.

> **Quirk:** `D[0..2000000000]` is a valid name. Set a limit to the number of members before you
> expand it.

## 9. Layers

Boards and footprints name layers in the same way. There are 128 possible layers.

### Layer names and numbers

| Layers | Number since `20240819` | Number before |
|---|---|---|
| `F.Cu` | 0 | 0 |
| `B.Cu` | 2 | 31 |
| `In1.Cu` to `In30.Cu` | 2*n* + 2 | *n* |
| `F.Mask`, `B.Mask` | 1, 3 | 39, 38 |
| `F.SilkS`, `B.SilkS` | 5, 7 | 37, 36 |
| `F.Adhes`, `B.Adhes` | 9, 11 | 33, 32 |
| `F.Paste`, `B.Paste` | 13, 15 | 35, 34 |
| `Dwgs.User`, `Cmts.User` | 17, 19 | 40, 41 |
| `Eco1.User`, `Eco2.User` | 21, 23 | 42, 43 |
| `Edge.Cuts` | 25 | 44 |
| `Margin` | 27 | 45 |
| `B.CrtYd`, `F.CrtYd` | 29, 31 | 46, 47 |
| `B.Fab`, `F.Fab` | 33, 35 | 48, 49 |
| `Rescue` | 37 | 59 |
| `User.1` to `User.9` | 2*n* + 37 | *n* + 49 |
| `User.10` to `User.45` | 2*n* + 37 | |

In the new numbers, even ones are copper, and odd ones are not. Note that `B.Cu` is 2, so the
numbers of copper layers are not in their physical order.

- Files refer to layers by **name**. The number only counts in [layer masks](#layer-masks).
- A layer can have a second name that the user gave it, but it only comes up in the
  [list of layers](#layers-of-a-board). All other elements use the names above.
- Names are quoted since KiCad 8, and were bare words before.
- `Rescue` should not come up in files. KiCad uses it while loading.

> **Quirk:** For `CrtYd` and `Fab`, the back has the smaller number. For all others, it is the
> front.

> **Quirk:** For an unknown layer name, KiCad puts the item on `Rescue` and then asks the user if
> all such items should go to `Cmts.User`. If there is nobody to ask, as in `kicad-cli`, it refuses
> the board.

### Layer sets

```text
(layers "F.Cu" "F.Mask" ...)
```

Pads, zones, and others can be on several layers. These wildcards stand for more than one:

| Name | Stands for |
|---|---|
| `*.Cu` | All 32 copper layers, whether the board has them or not |
| `*In.Cu` | All inner copper layers |
| `F&B.Cu` | `F.Cu` and `B.Cu` |
| `*.Mask`, `*.Paste`, `*.SilkS`, `*.Adhes`, `*.CrtYd`, `*.Fab` | The front and the back one |

`Inner1.Cu` to `Inner14.Cu` are from very old files. They count from the other side: `Inner1.Cu` is
`In14.Cu`, and `Inner14.Cu` is `In1.Cu`.

When KiCad writes a set, it first writes `*.Cu` if all copper layers of the board are in it. It then
looks for pairs, in the order `*.Adhes`, `*.Paste`, `*.SilkS`, `*.Mask`, `*.CrtYd`, `*.Fab`. All
that is left comes by number. Zones are an exception: they list each copper layer.

> **Quirk:** A pad that is on `F.Cu` and `B.Cu` but not on the inner layers is written with `*.Cu`.
> It is on all copper layers when it is read again. For zones, KiCad writes `F&B.Cu` in this case.

> **Quirk:** In a footprint library, there is no board that says how many copper layers there are,
> so `*.Cu` always means all of them. Take the intersection with the layers of the board when you
> use a pad, but keep the set.

### Layer masks

The [plot settings](#plot-settings) have sets of layers as hexadecimal numbers:

```text
(layerselection 0x00000000_00000000_55555555_5755f5ff)
```

These are 128 bits in groups of 8 digits, with the highest first. Bit *n* is the layer with number
*n*. To read one, start at the end, skip `_`, and stop at the first character that is not a digit.
Shorter ones are common in older files.

> **Quirk:** Before `20240819`, the bits are the **old** numbers. This is the only place where you
> need the last column of the table above.

## 10. Footprints (`.kicad_mod`)

A footprint is either in a library, as a file of its own, or on a board. The format of the items in
it is the same as on boards, so shapes, texts, zones, and so on are in
[section 11](#items-of-boards-and-footprints).

A footprint library is a directory with a name that ends in `.pretty`. Each `.kicad_mod` file in it
is one footprint, with the name of the file as its name.

### Footprint files

```text
(footprint "NAME"
	(version 20261217)
	(generator "pcbnew")
	(generator_version "11.0")
	(layer "F.Cu")
	CONTENTS
)
```

- `footprint` was `module` before `20201115`.
- The name has no library in it. If there is one (`LIB:NAME`), it is ignored. KiCad takes the name
  from the file name.
- The footprint is always on the front, at the origin, and not turned.
- There are no nets, UUIDs of the footprint itself, or paths.

> **Quirk:** Lines that start with `#` at the **very start** of a footprint file, before the first
> parenthesis, are kept by KiCad and written again. These are the only comments that survive in any
> of its files.

> **Quirk:** Files before `20201116` have no `version`. Read them as version `20201115`. The same
> holds for footprints inside of a board, which do not have one either, but there it is the version
> of the board that counts. If a footprint inside of a board has a version, take the larger of the
> two.

### Footprints on a board

This is the order in which KiCad writes the elements. Library files leave out those marked with B.

```text
(footprint "LIB:NAME"
	[(locked yes)]                                      B
	[(placed yes)]                                      B
	(layer "F.Cu"|"B.Cu")
	(uuid "...")                                        B
	(transform (translate X Y) (rotate A) (scale SX SY))  B
	[(descr "...")]
	[(tags "...")]
	(property "NAME" "VALUE" ...)...
	[(component_classes (class "NAME")...)]             B
	[(property ki_fp_filters "R_* C_*")]                B
	[(path "/SHEET/.../SYMBOL")]                        B
	[(sheetname "/Power/")]                             B
	[(sheetfile "power.kicad_sch")]                     B
	[(units (unit (name "A") (pins "1" "2" ...))...)]
	[(solder_mask_margin W)]
	[(solder_paste_margin W)]
	[(solder_paste_margin_ratio F)]
	[(clearance W)]
	[(zone_connect 0|1|2|3)]
	[(attr ATTRIBUTE...)]
	[(stackup (layer "F.Cu") (layer "In1.Cu") ...)]
	[(private_layers "LAYER" ...)]
	[(net_tie_pad_groups "1, 2" ...)]
	(duplicate_pad_numbers_are_jumpers yes|no)
	[(jumper_pad_groups ("1" "2") ("3" "4") ...)]
	SHAPE_OR_TEXT...
	POINT...
	(pad ...)...
	(zone ...)...
	(group ...)...
	(constraint ...)...
	[(variant ...)]...                                  B
	(embedded_fonts yes|no)
	[(embedded_files ...)]
	[(model ...)]...
	[(custom_property ...)]...
)
```

- `layer` says on which side the footprint is. Anything but `B.Cu` is read as `F.Cu`.
- `path` leads to the symbol: the UUIDs of the sheets from the root sheet down, and at the end that
  of the symbol. The UUID of the root file is not in it, unlike in the
  [instances](#hierarchy-and-instances) of schematics.
- `sheetname` is the path of the sheet by names, and `sheetfile` its file.
- `placed` is only used by automatic placement.
- `units` are the units of the symbol and their pins, for swapping gates. Since `20250909`.
- `solder_mask_margin`, `solder_paste_margin`, `solder_paste_margin_ratio`, `clearance`, and
  `zone_connect` override the settings of the board for all pads. If one is not there, the board's
  counts.
- `private_layers`: items on these are only shown in the footprint editor.
- `net_tie_pad_groups`: each string is a list of pad numbers that may be connected to each other by
  copper, separated by commas. `\,` is a comma in a number.
- `jumper_pad_groups`: pads that are connected inside of the part. With
  `duplicate_pad_numbers_are_jumpers`, this also holds for pads with the same number.
- `stackup`: the copper layers for which the footprint was made, if it is not all. Since `20250818`.
  It must have an even number of layers without gaps.
- `embedded_files` on a board have no data. See [embedded files](#embedded-files).

> **Quirk:** `ki_fp_filters` is a `property` with a bare word instead of a quoted name, and with no
> position. It is the footprint filter of the symbol, and not a field.

> **Quirk:** Up to and including `20240201`, 0 in the four margins and the clearance means that they
> are not set. Since then, 0 is 0, and what is not set is not written.

> **Quirk:** `solder_paste_margin_ratio` is a fraction (−0.1 is −10%). It was called
> `solder_paste_ratio` in footprints before `20240225`.

> **Quirk:** Up to `20220815`, a footprint is a net tie if its `tags` start with `net tie`. All of
> its pads are then one group.

These are from older versions, and can be ignored: `tedit`, `autoplace_cost90`, `autoplace_cost180`,
`thermal_width`, `thermal_gap`.

### Attributes

```text
(attr [smd|through_hole] [board_only] [exclude_from_pos_files] [exclude_from_bom] [exclude_from_sim]
	[allow_missing_courtyard] [dnp] [allow_soldermask_bridges])
```

- `smd` or `through_hole` is the type. If neither is there, it is not specified, and used for things
  that are not parts.
- `board_only`: the footprint has no symbol, and updating from the schematic does not remove it.
- `exclude_from_sim` is there since `20260828`.

> **Quirk:** `virtual` (before `20200826`) means `exclude_from_pos_files exclude_from_bom`. In the
> same versions, a footprint without `attr` was a through-hole part.

### Properties and fields

```text
(property "NAME" "VALUE"
	[(locked yes)]
	(at X Y ANGLE)
	[(unlocked yes)]
	(layer "LAYER" [knockout])
	[(hide yes)]
	(uuid "...")
	(effects ...)
	[(render_cache ...)]
	[(custom_property ...)]...
)
```

Four are always there: `Reference` (normally on `F.SilkS`), `Value` (on `F.Fab`), `Datasheet`, and
`Description` (hidden, on `F.Fab`). Names of fields are case-sensitive here. `Datasheet` and
`Description` are those of the *symbol*. The description of the footprint itself is `descr`.

- `at` and the other elements work as in [texts of footprints](#texts-on-boards).
- `unlocked`: the text can have any angle. Without it, it is [kept upright](#texts-on-boards).

Older versions are quite different:

- **Before KiCad 8** (`20230620`), the reference and value were `(fp_text reference "R1" ...)` and
  `(fp_text value "10k" ...)`. Properties had only a name and a value: `(property "MPN" "123")`.
  Read those as hidden fields. A property that does have `effects` is shown unless they say
  otherwise.
- `Sheetname` and `Sheetfile` (also `Sheet name` and `Sheet file`) were properties. They are now
  `(sheetname)` and `(sheetfile)`.
- `ki_description` is now `Description`. `ki_keywords` and `ki_locked` can be dropped.
- `(property "Footprint" ...)` was written for some versions. It repeats the name of the footprint
  and is dropped.

> **Quirk:** A hidden `(fp_text user "...")` turns into a field called `Field1`, `Field2`, and so
> on, since only fields can be hidden now.

### Positions in footprints

Positions in a footprint are relative to it. A point `(x, y)` in it is on the board at

```text
x' = X + SX * x * cos(A) + SY * y * sin(A)
y' = Y - SX * x * sin(A) + SY * y * cos(A)
```

with `(transform (translate X Y) (rotate A) (scale SX SY))`. As Y points down, this turns
counterclockwise on the screen. Angles that are multiples of 90° should be computed without `sin`
and `cos`, so that the results are exact.

Before `20260616`, there was `(at X Y [A])` instead of `transform`, which has the same meaning, with
no scale.

> **Quirk:** A footprint on the back is **not** mirrored by the transform. Flipping a footprint in
> the editor changes all items in it: their layers are swapped, their X or Y coordinates negated,
> and the texts mirrored. What is in the file is already as seen from the front of the board. So do
> not mirror when drawing.

> **Quirk:** Angles of pads, texts, and fields in a footprint are **not** relative to it, though
> their positions are. If a footprint at 90° has a pad with `(at 1 0 90)`, the pad is not turned
> within the footprint. If it has a pad with `(at 1 0)`, it is turned by −90°. The angles of all
> other items (arcs, ellipses, barcodes) are relative.

> **Quirk:** Not everything in a footprint is relative to it:
>
> - The outlines of **zones** in footprints were in board coordinates before `20260616`.
> - The **fills** of these zones are still in board coordinates, in all versions.
> - The points of **dimensions** in footprints are in board coordinates, in all versions.
>
> In library files, this makes no difference, as the footprint is at the origin.

> **Quirk:** The angle of a footprint is normalized to more than −180° and up to 180°, but angles of
> texts to 0° up to less than 360°.

A scale that is 0 or negative is read as 1.

### Pads

```text
(pad "NUMBER" TYPE SHAPE
	(at X Y [ANGLE])
	(size W H)
	[(rect_delta DX DY)]
	[(drill [oval] W [H] [(offset X Y)])]
	[(backdrill (size D) (layers "FROM" "TO"))]
	[(tertiary_drill (size D) (layers "FROM" "TO"))]
	[(front_post_machining counterbore|countersink (size D) [(depth W)] [(angle A)])]
	[(back_post_machining ...)]
	[(property PROPERTY)]
	[(sim_electrical_type source|sink)]
	(layers "LAYER" ...)
	[(remove_unused_layers yes|no) [(keep_end_layers yes|no)] [(zone_layer_connections "LAYER" ...)]]
	[(roundrect_rratio F)]
	[(chamfer_ratio F) (chamfer [top_left] [top_right] [bottom_left] [bottom_right])]
	[(net "NET")]
	[(pinfunction "NAME")]
	[(pintype "TYPE")]
	[(die_length W)]
	[(die_delay T)]
	[(solder_mask_margin W)]
	[(solder_paste_margin W)]
	[(solder_paste_margin_ratio F)]
	[(clearance W)]
	[(zone_connect 0|1|2|3)]
	[(thermal_bridge_width W)]
	[(thermal_bridge_angle A)]
	[(thermal_gap W)]
	[(options (clearance outline|convexhull) (anchor circle|rect))]
	[(primitives ...)]
	[(teardrops ...)]
	[(tenting (front yes|no|none) (back yes|no|none))]
	(uuid "...")
	[(padstack ...)]
	[(custom_property ...)]...
)
```

| `TYPE` | Meaning |
|---|---|
| `smd` | On one side, without a hole |
| `thru_hole` | With a plated hole |
| `np_thru_hole` | A hole without plating |
| `connect` | Edge connector: like `smd`, but without solder paste |
| `non_component` | Copper that does not belong to a part's pin. Since `20261031` |

| `SHAPE` | Meaning |
|---|---|
| `circle` | Only the first value of `size` counts |
| `rect` | |
| `oval` | A rectangle with half circles at the short sides |
| `trapezoid` | A rectangle whose sides are changed by `rect_delta` |
| `roundrect` | A rectangle with round or chamfered corners |
| `custom` | See [custom pads](#custom-pads) |

**The number** is any text. It can be empty, and several pads can have the same one. Pads of type
`np_thru_hole`, and those without copper layers, never have a number.

**Position.** The center of the hole. `offset` in `drill` moves the *copper* away from it, and is
turned with the pad.

> **Quirk:** The position is relative to the footprint, but the angle is that on the board. See
> [above](#positions-in-footprints).

> **Quirk:** `offset` is in `drill` even if there is no hole: `(drill (offset 0.5 0))` for a `smd`
> pad.

**Shape:**

- `rect_delta`: `DX` makes the left side longer by this much and the right side shorter by as much.
  `DY` does the same with the bottom and the top side. One of the two is 0.
- `roundrect_rratio`: the radius as a fraction of the shorter side, from 0 to 0.5. The default is
  0.25.
- `chamfer_ratio`: the size of the chamfer as a fraction of the shorter side. The default is 0.2.
  Corners that are not in `chamfer` are round, with `roundrect_rratio`.
- A size that is 0 or negative is read as 0.001 mm.

> **Quirk:** There is no shape for chamfered pads. They are `roundrect` with `chamfer`, and often
> with a `roundrect_rratio` of 0.

**Hole:**

- `(drill 0.8)` is round. `(drill oval 0.8 1.2)` is a slot with this width and height. If the second
  is missing, it is the same as the first.
- A `thru_hole` pad without a size of the drill is broken, but such files exist. KiCad gives it a
  hole of 1 nm. For `np_thru_hole`, it is 0.762 mm.
- A drill size in a `smd` pad is dropped.
- `backdrill` and `tertiary_drill` are bigger holes from one side, to remove copper that is not
  needed. Since `20251101`.

**Layers:**

- For `remove_unused_layers yes`, layers where nothing connects to the pad have no copper. With
  `keep_end_layers yes`, the first and the last keep it. These are only written for `thru_hole`.
- `zone_layer_connections` is the list of layers where a zone connects to it, which KiCad worked out
  when it filled the zones. If the list is empty, it is still there.

> **Quirk:** Before the booleans were cleaned up, `(remove_unused_layers)` without a value meant
> yes.

**Settings:**

- `property` is one of `pad_prop_bga`, `pad_prop_fiducial_glob`, `pad_prop_fiducial_loc`,
  `pad_prop_testpoint`, `pad_prop_heatsink`, `pad_prop_castellated`, `pad_prop_mechanical`, or
  `pad_prop_pressfit`.
- `pinfunction` and `pintype` are the name and type of the pin of the symbol. The type can have
  `+no_connect` at its end.
- `die_length` is in millimeters, and `die_delay` in picoseconds. They are the way inside of the
  part.
- `zone_connect`: 0 is not connected, 1 is with thermal spokes, 2 is solid, and 3 is with spokes for
  holes and solid for others. Not there means that the footprint's or the zone's setting counts.
- `thermal_bridge_width`: the width of the spokes. It was `thermal_width` before.
- `thermal_bridge_angle`: the direction of the spokes. The default is 45 for circles and for custom
  pads with a round anchor, and 90 for others. It is only written if it differs from this.
- What is not there comes from the footprint, then the net class or the board.

> **Quirk:** `die_delay` before `20251027` was written with the wrong scale: the number is a length
> in millimeters that has the delay as its number of internal units. Multiply by 10⁶ and divide by
> the scale of times to get it right.

> **Quirk:** Up to and including `20240201`, a value of 0 for the margins and the clearance means
> that they are not set.

> **Quirk:** In files before KiCad 8, a bare `locked` can be after the shape. KiCad ignores it.

### Custom pads

```text
(pad "1" smd custom (at 0 0) (size 0.5 0.5) (layers "F.Cu")
	(options (clearance outline) (anchor circle))
	(primitives
		(gr_poly (pts (xy 0 0) (xy 1 0) (xy 1 1)) (width 0) (fill yes))
	)
	...
)
```

The shape of the pad is the union of the anchor (a circle or rectangle with the `size` of the pad)
and the primitives. They are relative to the pad and turn with it.

- Primitives are `gr_line`, `gr_rect`, `gr_circle`, `gr_arc`, `gr_poly`, and `gr_curve`. They are
  written as [on boards](#shapes-on-boards), but with `(width W)` instead of a stroke, and without
  layers and UUIDs. Ellipses are refused.
- `(gr_bbox (start X Y) (end X Y))` says where to draw the number of the pad.
- `(gr_vector (start X Y) (end X Y))` gives the direction of a thermal spoke.
- `clearance convexhull` means that zones keep away from the convex hull of the shape, not from its
  outline.

> **Quirk:** The last two are not part of the copper. A reader that does not know them must not draw
> them.

> **Quirk:** A primitive that is not filled and has a width of 0 gets a width of 0.1 mm.

### Padstacks

Since `20240929`, a pad can have different shapes on different copper layers:

```text
(padstack
	(mode front_inner_back|custom)
	(layer "Inner"
		(shape SHAPE)
		(size W H)
		[(rect_delta DX DY)]
		[(offset X Y)]
		[(roundrect_rratio F)]
		[(chamfer_ratio F) (chamfer ...)]
		[(options ...)]
		[(primitives ...)]
		[(thermal_bridge_angle A)]
		[(thermal_gap W)]
		[(thermal_bridge_width W)]
		[(clearance W)]
		[(zone_connect N)]
	)
	(layer "B.Cu" ...)
)
```

- The values in the pad itself are those of `F.Cu`.
- With `front_inner_back`, there are `Inner` for all inner layers, and `B.Cu`.
- With `custom`, there is one for each copper layer of the board.
- What a layer does not have is the same as in the pad itself, except for these: `offset` and
  `rect_delta` are 0, and the angle of the spokes is 45°.

> **Quirk:** `mode` must come before the layers.

> **Quirk:** With `front_inner_back`, the name of any inner layer is read as `Inner`. With `custom`,
> `Inner` is refused.

### 3D models

```text
(model "${KICAD10_3DMODEL_DIR}/Resistor_SMD.3dshapes/R_0603_1608Metric.wrl"
	[(hide yes)]
	[(opacity 0.5000)]
	(offset (xyz X Y Z))
	(scale (xyz X Y Z))
	(rotate (xyz X Y Z))
)
```

- The path can have [variables](#paths-and-environment-variables), can be relative to the project,
  or can be `kicad-embed://NAME`.
- The model is scaled first, then turned around the X axis, then around Y, then around Z, and then
  moved. All of this is with Y up and Z away from the board, unlike in the rest of the file.
- `offset` is in millimeters. `rotate` is in degrees.
- Coordinates in a `.wrl` file are in units of 0.1 inch (2.54 mm), those in a STEP file in
  millimeters.
- If a `.wrl` file is not there, KiCad also looks for a file with the same name and one of the
  extensions `.step`, `.stp`, and similar.

> **Quirk:** The angles in `rotate` are clockwise if you look along the axis towards the origin, so
> negate them for the usual rotation matrices.

> **Quirk:** Before `20171130`, the offset was `(at (xyz X Y Z))`, in **inches**.

Since `20260410`, there can also be one body that KiCad makes from an outline:

```text
(model
	(type extruded)
	(uuid "...")
	[(hide yes)]
	(overall_height H)
	(body_pcb_gap H)
	(layer auto|pad_bbox|"F.CrtYd")
	(material plastic|matte|metal|copper)
	(color unspecified)
	(offset (xyz 0 0 0)) (scale (xyz 1 1 1)) (rotate (xyz 0 0 0))
)
```

- `layer` is where the outline comes from. `auto` lets KiCad choose, and `pad_bbox` is the rectangle
  around the pads.
- `color` is `unspecified` or `R G B A`, all from 0 to 1.
- It is written before the other models, and not at all if its height is not more than 0.

### Variants of footprints

Since `20260101`:

```text
(variant
	(name "Low cost")
	[(dnp yes|no)]
	[(exclude_from_bom yes|no)]
	[(exclude_from_sim yes|no)]
	[(exclude_from_pos_files yes|no)]
	[(field (name "Value") (value "4k7"))]...
)
```

This works as [in schematics](#variants), but the attributes have the opposite names
(`exclude_from_bom` instead of `in_bom`). What is not there is as in the footprint. The names are
compared without regard to case, and `< Default >` stands for the board without a variant, so it is
ignored here.

## 11. Boards (`.kicad_pcb`)

```text
(kicad_pcb
	(version 20261217)
	(generator "pcbnew")
	(generator_version "11.0")
	(general
		(thickness 1.6)
		(legacy_teardrops no)
	)
	(paper "A4")
	[(title_block ...)]
	(layers ...)
	(setup ...)
	[(property "NAME" "VALUE")]...
	[(variants (variant (name "NAME") [(description "TEXT")])...)]
	(footprint ...)...
	DRAWING...
	POINT...
	TRACK...
	(zone ...)...
	(group ...)...
	(generated ...)...
	(constraint ...)...
	[(net_chains ...)]
	(embedded_fonts yes|no)
	[(embedded_files ...)]
)
```

`version` must be the first element, as how the others are read depends on it.

- `thickness` in `general` is that of the whole board, in millimeters. `legacy_teardrops` is yes for
  boards whose teardrops are from the plugin that KiCad 7 had.
- `property` has a text variable of the board. If a name comes up twice, the first counts. KiCad
  writes a copy of the project's variables here, and writes them sorted by name.
- `variants` is the list of design variants, since `20260101`. Names are compared without regard to
  case. What differs in a variant is in the [footprints](#variants-of-footprints).
- `embedded_files` has the data of the board's files and those of all its footprints. If two have
  the same name, the board's own counts.

KiCad sorts what it writes: footprints, zones, groups, generators, and constraints by layer and then
by UUID; drawings by their type, layer, and position; tracks and vias by net, layer, type, and UUID.
The order has no meaning otherwise, but if you keep it, changes to files stay small.

These are from older versions:

| Element | Meaning |
|---|---|
| `(host pcbnew "VERSION")` | The generator, before `20200825` |
| `(page ...)` | `paper`, before `20200512` |
| `(general (links N) (no_connects N) (area ...) (drawings N) (modules N) ...)` | Counts. Ignore |
| `(net N "NAME")` | The list of nets, before `20251028`. See [nets](#nets) |
| `(net_class ...)` | Net classes, before KiCad 6. See [settings in old boards](#settings-in-old-boards) |

### Layers of a board

```text
(layers
	(0 "F.Cu" signal)
	(4 "In1.Cu" power "GND")
	(6 "In2.Cu" power)
	(2 "B.Cu" signal)
	(9 "F.Adhes" user "F.Adhesive")
	...
	(39 "User.1" user)
)
```

Each entry has the number, the name, the type, and the user's name if there is one.

- The types of copper layers are `signal`, `power`, `mixed`, and `jumper`.
- The type of other layers is `user`. Since `20240703`, `User.*` layers can also be `front` or
  `back`, if they belong to one side and are swapped when something is flipped. `auxiliary` is what
  some versions wrote for `User.*` layers that are neither. It means the same as `user`. Read any
  unknown type as `user`.
- Copper layers come first, from front to back. Then come `F.Adhes`, `B.Adhes`, `F.Paste`,
  `B.Paste`, `F.SilkS`, `B.SilkS`, `F.Mask`, `B.Mask`, `Dwgs.User`, `Cmts.User`, `Eco1.User`,
  `Eco2.User`, `Edge.Cuts`, `Margin`, `F.CrtYd`, `B.CrtYd`, `F.Fab`, `B.Fab`, and `User.*`.
- There must be an even number of copper layers, from 2 to 32.
- A layer that is not in the list does not exist on this board. Items on it stay in the file, but
  are not shown.

> **Quirk:** KiCad does not use the numbers in this list. It takes the leading entries with a copper
> type as the copper layers: the first is `F.Cu` and the last is `B.Cu`, **whatever they are
> called**.

> **Quirk:** Some versions write names such as `F.Adhesive` as the user's name, though the user did
> not enter them. Show them, but do not use them to find layers.

> **Quirk:** `hide` after the type is from KiCad 5. Ignore it.

### Setup

```text
(setup
	[(stackup ...)]
	(pad_to_mask_clearance W)
	[(solder_mask_min_width W)]
	[(pad_to_paste_clearance W)]
	[(pad_to_paste_clearance_ratio F)]
	(allow_soldermask_bridges_in_footprints yes|no)
	(tenting (front yes|no) (back yes|no))
	(covering (front yes|no) (back yes|no))
	(plugging (front yes|no) (back yes|no))
	(capping yes|no)
	(filling yes|no)
	[(zone_defaults (property (layer "LAYER") (hatch_position (xy X Y)))...)]
	[(aux_axis_origin X Y)]
	[(grid_origin X Y)]
	[(drill_symbol_profile ...)]
	(pcbplotparams ...)
)
```

- The optional lengths and origins are only written if they are not 0.
- `solder_mask_min_width` is the narrowest strip of solder mask that stays. Smaller ones are
  removed.
- `tenting`, `covering`, `plugging`, `capping`, and `filling` are the defaults for [vias](#vias).
  Except for `tenting`, they are off if they are not there.
- `aux_axis_origin` is the origin for drill and placement files.

> **Quirk:** Up to KiCad 5, all design rules were in `setup`: `trace_min`, `via_size`,
> `user_trace_width`, `uvia_drill`, `zone_clearance`, and others. They are now in the
> [project file](#board-settings). KiCad still reads them from the board if they are there, and
> writes them to the project.

> **Quirk:** Older versions have `(tenting front back)`, or `(tenting none)`. In the current form, a
> side that is missing is off.

> **Quirk:** Before KiCad 9, tenting was in the plot settings, as `(viasonmask yes|no)`. Its meaning
> is the opposite: `yes` means that vias are **not** covered.

#### Stackup

How the board is built, from the front to the back:

```text
(stackup
	(layer "F.SilkS" (type "Top Silk Screen") [(color "White")] [(material "...")])
	(layer "F.Paste" (type "Top Solder Paste"))
	(layer "F.Mask" (type "Top Solder Mask") [(color "Green")] (thickness 0.01)
		[(material "...") (epsilon_r 3.3) (loss_tangent 0)])
	(layer "F.Cu" (type "copper") (thickness 0.035))
	(layer "dielectric 1" (type "core") [(color "FR4 natural")] (thickness 1.51 [locked])
		(material "FR4") (epsilon_r 4.5) (loss_tangent 0.02)
		(spec_frequency 1000000000) (dielectric_model constant|djordjevic_sarkar)
		[addsublayer (thickness ...) (material ...) ...]...)
	(layer "B.Cu" (type "copper") (thickness 0.035))
	...
	[(copper_finish "ENIG")]
	(dielectric_constraints yes|no)
	[(edge_connector yes|bevelled)]
	[(edge_plating yes)]
)
```

- A layer whose name is not that of a board layer is a dielectric. They are numbered from the front.
- `type` is a text for people. For dielectrics, it is usually `core` or `prepreg`.
- `color` is a name or `#RRGGBBAA`.
- `spec_frequency` is in Hz. It is the frequency at which `epsilon_r` and `loss_tangent` were
  measured. It and `dielectric_model` are there since `20260511`.
- `locked` means that the thickness must not be changed when KiCad computes the impedance.
- Unlike most other parts of the board, unknown elements are skipped here. Older files have
  `(castellated_pads yes)`, which has no meaning now.

> **Quirk:** `addsublayer` is a bare word that ends one part of a dielectric and starts the next.
> All elements after it belong to that part. So the list has the same keys several times, and you
> have to read it in order.

> **Quirk:** Material, `epsilon_r`, and `loss_tangent` are only written if the material is given. A
> text of `Not specified`, in any case, means that it is not. When KiCad reads a dielectric without
> a material, it takes `FR4`, 4.5, and 0.02.

> **Quirk:** The sum of the thicknesses need not be the same as `thickness` in `general`.

> **Quirk:** Some versions wrote the whole stackup twice after a board was appended to another.
> KiCad stops at the first board layer that comes up again.

#### Drill symbols

Since `20260901`. How holes are marked in drill maps and charts. It is only written if it is not the
default:

```text
(drill_symbol_profile
	[(name "NAME")]
	(group_by [size] [slot] [plating] [span] [operation] [hole_function] [protection] [post_machining])
	(default_marks shapes|letters|shapes_then_letters|size_text)
	(size 1.5)
	(width 0.15)
	(freeze_assignments yes|no)
	[(assignment (key "KEY") (mark shape N | letter "A" | size_text) [(descr "TEXT")])]...
	[(tolerance
		[(plated PLUS MINUS)]
		[(non_plated PLUS MINUS)]
		[(drill plated|non_plated DIAMETER PLUS MINUS)]...)]
)
```

`tolerance` is there since `20261217`. It has the tolerances to show for plated and other holes, and
those of holes with a certain diameter. `MINUS` is written without a sign, and KiCad ignores one.
The default has all groups but `hole_function` and `protection`, `shapes_then_letters`, and `yes`. A
key describes a group of holes, such as `v1|d300000|s-|p1|L0-31|k0|m0:0:0:0/0:0:0:0`. Treat it as
text.

#### Plot settings

`pcbplotparams` has the last settings of the plot dialog. They have no effect on the board itself.
This is what KiCad writes, with the defaults:

```text
(pcbplotparams
	(layerselection 0x00000000_00000000_55555555_5755f5ff)
	(plot_on_all_layers_selection 0x00000000_00000000_00000000_00000000)
	(disableapertmacros no)
	(usegerberextensions no)
	(usegerberattributes yes)
	(usegerberadvancedattributes yes)
	(creategerberjobfile yes)
	[(gerberprecision 5)]
	(dashed_line_dash_ratio 12)
	(dashed_line_gap_ratio 3)
	(svgprecision 4)
	(pngdpi 300)
	(pngantialias yes)
	(plotframeref no)
	(mode 1)
	(useauxorigin no)
	(pdf_front_fp_property_popups yes)
	(pdf_back_fp_property_popups yes)
	(pdf_metadata yes)
	(pdf_single_document no)
	(dxfpolygonmode yes)
	(dxfimperialunits yes)
	(dxfusepcbnewfont yes)
	(psnegative no)
	(psa4output no)
	(plot_black_and_white yes)
	(sketchpadsonfab no)
	(plotpadnumbers no)
	(hidednponfab no)
	(sketchdnponfab yes)
	(crossoutdnponfab yes)
	(subtractmaskfromsilk no)
	(outputformat 1)
	(mirror no)
	(drillshape 1)
	(scaleselection 1)
	(outputdirectory "")
)
```

- `layerselection` and `plot_on_all_layers_selection` are [masks](#layer-masks).
- `gerberprecision` is 5 or 6, and only written if it is not 6. `svgprecision` is from 3 to 6, and
  `pngdpi` from 72 to 2400. Values outside are clamped.
- `outputformat`: 0 HPGL (no longer there), 1 Gerber, 2 PostScript, 3 DXF, 4 PDF, 5 SVG, 6 PNG.
- `drillshape`: 0 none, 1 small mark, 2 full size.
- `scaleselection`: 0 fit to page, 1 is 1:1, 2 is 1.5:1, 3 is 2:1, 4 is 3:1.

> **Quirk:** This list has a parser of its own in KiCad, with other rules than the rest: booleans
> can be `true` and `false` (which is what versions before KiCad 8 wrote), whole numbers can have a
> fraction that is dropped, and unknown elements are skipped. Skip everything here that you do not
> know. Old files have `hpglpennumber`, `hpglpenspeed`, `hpglpendiameter`, `hpglpenoverlay`,
> `svguseinch`, `padsonsilk`, `pscolor`, `plotreference`, `plotvalue`, `plotfptext`, and
> `plotinvisibletext`. None of them has a meaning now.

> **Quirk:** `(excludeedgelayer no)`, from before KiCad 7, means that `Edge.Cuts` is in
> `plot_on_all_layers_selection`.

#### Settings in old boards

Before KiCad 6, the net classes and design rules were in the board. KiCad still reads them, and
moves them into the [project file](#board-settings). A net class was:

```text
(net_class "NAME" "DESCRIPTION"
	(clearance W) (trace_width W)
	(via_dia W) (via_drill W) (uvia_dia W) (uvia_drill W)
	[(diff_pair_width W)] [(diff_pair_gap W)]
	(add_net "NET")...
)
```

These were in `setup`. All lengths are in millimeters:

| Element | Now |
|---|---|
| `trace_clearance`, `via_size`, `via_drill`, `uvia_size`, `uvia_drill` | The class `Default`. The `net_class` with this name has the same values |
| `user_trace_width W`, `user_via DIAMETER DRILL`, `user_diff_pair WIDTH GAP VIA_GAP` | One entry each of the [sizes to choose from](#board-settings) |
| `clearance_min`, `trace_min`, `via_min_size`, `via_min_annulus` | `rules`: `min_clearance`, `min_track_width`, `min_via_diameter`, `min_via_annular_width` |
| `via_min_drill`, `through_hole_min`, `hole_to_hole_min` | `rules`: `min_through_hole_diameter` for the first two, `min_hole_to_hole` |
| `uvia_min_size`, `uvia_min_drill` | `rules`: `min_microvia_diameter`, `min_microvia_drill` |
| `zone_clearance` | Default for new zones |
| `segment_width`, `edge_width`, `mod_edge_width` | Default line widths on copper, `Edge.Cuts`, and silkscreen |
| `pcb_text_size WIDTH HEIGHT`, `pcb_text_width`, `mod_text_size`, `mod_text_width` | Default text sizes and stroke widths on copper (`pcb_`) and silkscreen (`mod_`) |
| `(defaults ...)` with `copper_line_width`, `copper_text_dims`, and so on for `silk`, `courtyard`, `edge_cuts`, `fab_layers`, `other_layers` | The same defaults, in versions between KiCad 5 and 6 |
| `max_error` | `max_error` |
| `last_trace_width`, `zone_45_only`, `uvias_allowed`, `blind_buried_vias_allowed`, `pad_size`, `pad_drill`, `filled_areas_thickness` | Nothing |
| `visible_elements` | Which items are visible, as a mask in hexadecimal. Now in the local settings |

### Nets

Items on copper have the **name** of their net:

```text
(net "GND")
```

This is so since `20251028`. The name is the full one, such as `/Power/VREF`, with
[escapes](#escapes-in-names). There is no list of nets, so the nets of a board are the ones that its
items have.

Before, a board had a list of nets with numbers, and items referred to them by number:

```text
(net 0 "")
(net 1 "GND")
(net 2 "/Power/VREF")
...
(segment ... (net 1) ...)
(pad "1" ... (net 1 "GND") ...)
(zone (net 1) (net_name "GND") ...)
```

- Number 0 is no net, and so is one that is not in the list.
- For zones, the `net_name` has priority over the number.
- The numbers have no meaning outside of the file, and can change each time that it is saved.

> **Quirk:** Tracks and vias without a net have `(net "")`. Other items leave the element out.

> **Quirk:** The list can come after the items if a file was changed by hand or by another program.
> It is best to replace the numbers with names at the end.

#### Net chains on boards

Since `20260512`. Nets that are one signal, with parts such as series resistors between them:

```text
(net_chains
	(net_chain
		(name "CLK")
		(members (net "/CLK_A") (net "/CLK_B"))
		[(terminal_pad "UUID")]
		[(terminal_pad "UUID")]
	)
	...
)
```

The two pads are the ends of the chain. KiCad drops nets and pads that the board does not have, and
after this the chains without members, and also those with only one member, no name, and no pads.
Unknown elements are skipped here.

### Items of boards and footprints

These can be on a board or in a footprint. What differs is the head of graphics and texts: `gr_` on
a board and `fp_` in a footprint: `gr_line` and `fp_line`, `gr_rect` and `fp_rect`, and so on for
`circle`, `arc`, `poly`, `curve`, `ellipse`, `ellipse_arc`, `text`, and `text_box`. The ones that
only a board can have say so.

Elements that nearly all have, and that the following does not explain again:

- `(layer "LAYER")`
- `(locked yes)`: only written if it is.
- `(uuid "...")`: called `tstamp` before KiCad 8.
- `(net "NAME")`: see [nets](#nets).
- `(custom_property ...)`: at the very end.

> **Quirk:** Up to KiCad 7, `locked` was a bare word at the start of the item, such as
> `(gr_line locked (start ...) ...)`. In 7, it can also be after other elements, and in some items
> it is `(locked)`.

### Shapes on boards

```text
(gr_line (start X Y) (end X Y) [(angle A)] STROKE [ENDINGS] ...)
(gr_rect (start X Y) (end X Y) [(radius R)] STROKE FILL ...)
(gr_circle (center X Y) (end X Y) STROKE FILL ...)
(gr_arc (start X Y) (mid X Y) (end X Y) STROKE [ENDINGS] ...)
(gr_poly (pts (xy X Y) ...) STROKE FILL ...)
(gr_curve (pts (xy X Y) (xy X Y) (xy X Y) (xy X Y)) STROKE [ENDINGS] ...)
(gr_ellipse (center X Y) (major_radius R) (minor_radius R) (rotation_angle A) STROKE FILL ...)
(gr_ellipse_arc (center X Y) (major_radius R) (minor_radius R) (rotation_angle A)
	(start_angle A) (end_angle A) STROKE [ENDINGS] ...)
```

What follows is the same for all:

```text
	[(locked yes)]
	(layer "LAYER") or (layers "F.Cu" "F.Mask")
	[(solder_mask_margin W)]
	[(net "NET")]
	(uuid "...")
```

- The geometry must come first, in the order above. Only the elements of ellipses can be in any
  order.
- `STROKE` and `ENDINGS` are as in [shared elements](#stroke). `FILL` is
  `(fill yes|no|hatch|reverse_hatch|cross_hatch)`.
- `(layers "F.Cu" "F.Mask")` is for shapes on `F.Cu` or `B.Cu` that also open the solder mask. It is
  the only case with two layers. `solder_mask_margin` is how much larger the opening is.
- `net` is for shapes on copper.
- `gr_ellipse` and `gr_ellipse_arc` are there since `20260508`.
- `radius` is cut to half of the shorter side.

> **Quirk:** `end` of a circle is not its size: it is a point on the circle. The radius is the
> distance from `center`. (In schematics, there is `radius` instead.)

> **Quirk:** Arcs were stored differently up to `20210925`: `start` was the **center**, `end` was
> the start of the arc, and `angle` was how far it goes, clockwise.

> **Quirk:** When an outline comes from arcs, as with `Edge.Cuts`, their ends may differ by a few
> nanometers from what they should connect to. KiCad computes the center from the three points and
> may swap start and end. Allow for some tolerance when you connect outlines.

> **Quirk:** An arc whose three points are on one line is a line. The center cannot be computed
> then.

> **Quirk:** If `fill` is missing, which is so in older files, a polygon is filled, unless it is on
> `Edge.Cuts`. Rectangles and circles are filled if the width of their line is 0. The older words
> for `yes` and `no` are `solid` and `none`.

> **Quirk:** A shape that is not filled and has no width gets a width of 0.1 mm.

Points of outlines can also be arcs, mixed with `xy`. Such an arc starts where the point before it
is, or a straight line leads there:

```text
(pts (xy 0 0) (arc (start 10 0) (mid 12 2) (end 10 4)) (xy 0 4))
```

### Texts on boards

```text
(gr_text "TEXT"
	[(locked yes)]
	(at X Y [ANGLE])
	(layer "LAYER" [knockout])
	(uuid "...")
	(effects ...)
	[(render_cache "TEXT" ANGLE (polygon (pts ...)...)...)]
)
(fp_text user "TEXT"
	[(locked yes)]
	(at X Y [ANGLE])
	[(unlocked yes)]
	(layer "LAYER" [knockout])
	[(hide yes)]
	(uuid "...")
	(effects ...)
	[(render_cache ...)]
)
```

- `knockout`: the text is cut out of a filled box. It is a bare word in `layer`.
- Text on the back has `mirror` in its `justify`.
- If the size is missing, it is 1.27 mm. If the effects are there but have no size, it is 1.524 mm.
- `render_cache` has the outlines of the text in an outline font, so that it looks the same on a
  computer without this font. It can be used if the text and the angle in it are those of the item
  (after replacing variables), and must be made again if not. In each `polygon`, the first `pts` is
  the outline, and all others are holes.

> **Quirk:** In footprints, the angle is that on the board, while the position is relative. See
> [above](#positions-in-footprints).

> **Quirk:** Texts in footprints are kept upright if they do not have `(unlocked yes)`. They are
> drawn at an angle of more than −90° and up to 90°, by turning them by 180° if necessary. The angle
> in the file stays as it is. Before KiCad 8, `unlocked` was a bare word in `at`:
> `(at 0 1 90 unlocked)`.

> **Quirk:** `%R` and `%V` in the text are the reference and the value in older footprints. They are
> now `${REFERENCE}` and `${VALUE}`.

> **Quirk:** Text on a board cannot be hidden, though `hide` is accepted in its effects. KiCad shows
> it.

### Text boxes on boards

```text
(gr_text_box "TEXT"
	[(locked yes)]
	(start X Y) (end X Y) or (pts (xy X Y) (xy X Y) (xy X Y) (xy X Y))
	(margins L T R B)
	[(angle A)]
	(layer "LAYER")
	(uuid "...")
	(effects ...)
	(border yes|no)
	(stroke ...)
	(knockout yes|no)
	[(render_cache ...)]
)
```

- In footprints, it is `fp_text_box`.
- `pts` has the four corners. It is used if the box is turned by something other than a multiple of
  90°.
- Without `margins`, all four are half of the width of the border plus 0.75 times the height of the
  text.
- Before `20230825`, there was no `border`. It is there if the width of the stroke is 0 or more.

### Tables on boards

```text
(table
	(uuid "...")
	[(locked yes)]
	(layer "LAYER")
	(column_count N)
	(border (external yes|no) (header yes|no) [STROKE])
	(separators (rows yes|no) (cols yes|no) [STROKE])
	(column_widths W...)
	(row_heights H...)
	(cells
		(table_cell "TEXT" (start X Y) (end X Y) (margins L T R B) (span COLS ROWS) [(angle A)]
			(layer "LAYER") (uuid "...") (effects ...) (knockout yes|no))
		...
	)
)
```

This is as [in schematics](#tables-in-schematics), but the cells are text boxes of boards. Since
`20240202`.

> **Quirk:** Some versions wrote an empty `(angle)`. Ignore it.

### Dimensions

```text
(dimension
	(type aligned|orthogonal|leader|center|radial)
	[(locked yes)]
	(layer "LAYER")
	(uuid "...")
	(pts (xy X Y) (xy X Y))
	[(height H)]
	[(orientation 0|1)]
	[(leader_length L)]
	[(format
		(prefix "")
		(suffix "")
		(units 0|1|2|3)
		(units_format 0|1|2)
		(precision N)
		[(override_value "TEXT")]
		[(suppress_zeroes yes)]
	)]
	(style
		(thickness W)
		(arrow_length L)
		(text_position_mode 0|1|2)
		[(arrow_direction outward|inward)]
		[(extension_height H)]
		[(text_frame 0|1|2|3)]
		(extension_offset L)
		[(keep_text_aligned yes)]
	)
	[(gr_text "TEXT" ...)]
)
```

| Type | Points | Its own elements |
|---|---|---|
| `aligned` | The two ends | `height`: how far the line is away from them |
| `orthogonal` | The two ends | `height`, and `orientation`: 0 horizontal, 1 vertical |
| `leader` | The arrow's tip, and where the line bends | `text_frame`: 0 none, 1 rectangle, 2 circle, 3 round |
| `center` | The center, and the end of one arm | No format, and no text |
| `radial` | The center, and a point on the circle | `leader_length` |

- `type` must come first.
- `units`: 0 inches, 1 mils, 2 millimeters, 3 as in the user interface.
- `units_format`: 0 no unit, 1 `12.3 mm`, 2 `12.3 (mm)`.
- `precision`: 0 to 5 is the number of digits after the point. 6, 7, 8, and 9 are 2, 3, 4, and 5
  digits for inches, one less for millimeters, and three less for mils (but at least 0).
- `text_position_mode`: 0 next to the line, 1 in the line, 2 set by hand.
- `override_value` replaces the measured value. For a leader, it is the text.
- KiCad makes the text again when it loads the file. Only its position (if set by hand), layer, and
  effects count.

> **Quirk:** The text is a `gr_text` in footprints as well.

> **Quirk:** The points of dimensions in footprints are [not relative](#positions-in-footprints) to
> the footprint.

> **Quirk:** If there is a `style` without `keep_text_aligned`, it is off. But if there is no
> `style` at all, it is on.

Before KiCad 6 (`20200909`), a dimension had all of its lines drawn out:

```text
(dimension 25.4 (width 0.15) (layer Dwgs.User)
	(gr_text "25.4 mm" ...)
	(feature1 (pts (xy X Y) (xy X Y)))
	(feature2 (pts (xy X Y) (xy X Y)))
	(crossbar (pts (xy X Y) (xy X Y)))
	(arrow1a (pts ...)) (arrow1b (pts ...)) (arrow2a (pts ...)) (arrow2b (pts ...))
)
```

The start of `feature1` and that of `feature2` are the two points, and the height follows from the
`crossbar`.

### Images on boards

```text
(image (at X Y) (layer "LAYER") [(rotate A)] [(scale S)] [(opacity O)] [(locked yes)]
	(data "BASE64"...) (uuid "..."))
```

These are for reference, and not part of what is manufactured. `at`, `scale`, and the size are as
[in schematics](#images-in-schematics), with the same change at `20260623`. `rotate` and `opacity`
are there since `20261025`.

### Barcodes

```text
(barcode
	[(locked yes)]
	(at X Y ANGLE)
	(layer "LAYER")
	(size W H)
	(text "TEXT")
	(text_height H)
	(type code39|code128|datamatrix|qr|microqr)
	[(ecc_level L|M|Q|H)]
	(hide yes|no)
	(knockout yes|no)
	[(margins X Y)]
	(uuid "...")
)
```

Since `20250914`. `ecc_level` is only for QR codes. `hide` is about the readable text below the
code, not about the code. The angle must be there.

> **Quirk:** Some development versions wrote `data_matrix`, `qrcode`, and `micro_qr`.

### Points and targets

```text
(point (at X Y) (size W) (layer "LAYER") (uuid "..."))
(target plus|x (at X Y) (size W) (width W) (layer "LAYER") (uuid "..."))
```

A `point` (since `20250901`) is something to snap to. A `target` is for aligning films, and only on
boards. If it has no `width`, that is 0.2 mm.

### Groups on boards

```text
(group "NAME" (uuid "...") [(locked yes)] [(lib_id "LIB:BLOCK")] (members "UUID" ...))
```

As [in schematics](#groups). Members can be any items, including footprints, other groups, and
generators. Members that do not exist are dropped when reading, and groups without members are not
written. Do this until nothing changes, as groups can have groups in them. Between `20200811` and
`20231231`, it was `id` instead of `uuid`.

### Constraints

Since `20260624`. Geometric relations between items that KiCad keeps when something is moved:

```text
(constraint
	(type TYPE)
	(uuid "...")
	(members (member "UUID" ANCHOR [INDEX])...)
	[(value V)]
	[(driving no)]
)
```

- `TYPE`: `coincident`, `horizontal`, `vertical`, `parallel`, `perpendicular`, `collinear`,
  `symmetric`, `equal_length`, `equal_radius`, `point_on_line`, `midpoint`, `fixed_position`,
  `fixed_length`, `concentric`, `fixed_radius`, `angular_dimension`, `tangent`, `arc_angle`, or
  `undefined`.
- `ANCHOR`: which part of the item is meant: `whole`, `start`, `end`, `mid`, `center`, `radius`, or
  `vertex`, which is followed by its number.
- `value` is in millimeters for `fixed_length` and `fixed_radius`, and in degrees for the angles.
- `(driving no)` means that it only measures.

Members that do not exist stay in the list, unlike in groups.

### Tracks

Only on boards.

```text
(segment (start X Y) (end X Y) (width W) [(locked yes)] (layer "LAYER") (net "NET") (uuid "..."))
(arc (start X Y) (mid X Y) (end X Y) (width W) [(locked yes)] (layer "LAYER") (net "NET") (uuid "..."))
```

- Instead of `layer`, there can be `(layers "F.Cu" "F.Mask") [(solder_mask_margin W)]`, as with
  shapes.
- Tracks that are not on copper are dropped.
- What is connected is not stored. Tracks belong to a net because the file says so, even if they
  touch another one.

> **Quirk:** An arc whose points are (nearly) on a line is treated as a straight track from `start`
> to `end`. This happens with real files.

> **Quirk:** `(status ...)` and bare `locked` are from older versions. The former can be ignored.

### Vias

Only on boards.

```text
(via [blind|buried|micro]
	(at X Y)
	(size D)
	(drill D)
	[(backdrill ...)] [(tertiary_drill ...)] [(front_post_machining ...)] [(back_post_machining ...)]
	(layers "TOP" "BOTTOM")
	[(remove_unused_layers yes) (keep_end_layers yes|no)] or [(start_end_only yes)]
	[(locked yes)]
	[(free yes)]
	[(zone_layer_connections "LAYER" ...)]
	[(tenting (front yes|no|none) (back yes|no|none))]
	[(capping yes|no)]
	[(covering (front ...) (back ...))]
	[(plugging (front ...) (back ...))]
	[(filling yes|no)]
	[(padstack
		(mode front_inner_back|custom)
		(layer "Inner"|"B.Cu"|"In1.Cu" (size D))...
	)]
	[(teardrops ...)]
	(net "NET")
	(uuid "...")
)
```

- Without a type, it goes through the whole board. `layers` is then `F.Cu` and `B.Cu`, whatever the
  file says.
- `buried` is there since `20250926`. Before, `blind` was for both.
- `free`: KiCad does not change the net when something else is connected to the via.
- `start_end_only`: only the first and last layer have copper.
- `tenting` and the four after it are from IPC-4761. What is missing comes from the [setup](#setup)
  of the board.
- The drill and the other elements are as in [pads](#pads). The padstack only has sizes, as vias are
  always round. `size` is the size on the first layer.

> **Quirk:** The type is a bare word and must come before `layers`.

> **Quirk:** If `drill` is missing, the size comes from the net class. A drill of −0.000001 means
> the same.

> **Quirk:** In files before `20250228`, `covering`, `plugging`, `filling`, and `capping` that are
> missing are off, and do not come from the board.

> **Quirk:** Older files have `(tenting front back)`, with the sides that are covered, or
> `(tenting none)`.

### Teardrops

In pads, vias, and zones:

```text
(teardrops
	(best_length_ratio 0.5)
	(max_length 1)
	(best_width_ratio 1)
	(max_width 2)
	(curved_edges yes|no)
	(filter_ratio 0.9)
	(enabled yes|no)
	(allow_two_segments yes|no)
	(prefer_zone_connections yes|no)
)
```

These are only settings. The teardrops themselves are [zones](#zones) with an `attr`. The list is
not written if all have their default values, which are the ones above, with `no` for `curved_edges`
and `enabled` and `yes` for the last two.

> **Quirk:** If the list is there, a boolean that is missing in it is off, whatever its default is.

> **Quirk:** Before `20241228`, there was `(curve_points N)` instead of `curved_edges`. It means yes
> if it is more than 0.

### Zones

```text
(zone
	[(net "NET")]
	[(locked yes)]
	(layer "LAYER") or (layers "LAYER" ...)
	(uuid "...")
	[(name "NAME")]
	(hatch none|edge|full PITCH)
	[(priority N)]
	[(attr (teardrop (type padvia|track_end)))]
	(connect_pads [yes|no|thru_hole_only] (clearance W))
	(min_thickness W)
	[(keepout ...)]
	[(placement ...)]
	(fill [yes] ...)
	[(property (layer "LAYER") (hatch_position (xy X Y)))]...
	(polygon (pts ...))...
	[(filled_polygon (layer "LAYER") [(island yes)] (pts ...))]...
)
```

A zone has an **outline**, which is what the user drew, and **fills**, which are what KiCad worked
out for each layer.

- `hatch` is only about how the outline looks in the editor.
- Zones with a higher `priority` are filled first. The default is 0.
- `connect_pads`: without a word, pads get thermal spokes. `yes` means solid, `no` means not at all,
  and `thru_hole_only` means spokes only for pads with holes. `clearance` is that to other nets.
- `min_thickness`: no part of the fill is narrower than this.
- `attr` marks a zone that is a teardrop.
- The first `polygon` is the outline, and all others are holes in it. Zones without an outline are
  dropped.
- `filled_polygon` comes once for each separate piece of copper, in the order of the layer numbers.
  Holes in it are connected to the outline by a line that goes there and back, so each has just one
  list of points.
- `(island yes)` is for pieces that are not connected to anything of the net.

To draw a board or to make production data, use the fills. To compute them is a big task, and small
differences to KiCad are hard to avoid.

> **Quirk:** `(fill yes)` means that the zone is filled. Without `yes`, there should be no fills,
> and ones that are there are old. The other elements in `fill` are settings, and are there in both
> cases.

> **Quirk:** Fills can be out of date. KiCad does not say so in the file. It only finds out by
> filling again.

> **Quirk:** Before `20220211`, fills could be made in two ways. If there is
> `(filled_areas_thickness no)`, or the version is `20220211` or later, a fill is the exact area. If
> not, its outline is also drawn with a pen of `min_thickness`, so that the area is larger by half
> of it on all sides. From `20250210` on, the element is no longer there.

> **Quirk:** Fills of zones in footprints are in the coordinates of the board, though the outline is
> relative to the footprint. See [above](#positions-in-footprints).

> **Quirk:** A fill on a layer that the zone or the board does not have can come up. Drop it.

Older elements: `(net_name "NET")`, `(fill_segments ...)`, `(arc_segments N)` and
`(mode segment|polygon)` in `fill`, a `filled_polygon` without a layer (for zones on one layer), and
`tstamp`.

#### Fill settings

```text
(fill [yes]
	[(mode hatch|thieving)]
	(thermal_gap W)
	(thermal_bridge_width W)
	[(smoothing chamfer|fillet) (radius R)]
	[(island_removal_mode 0|1|2)]
	[(island_area_min A)]
	[(hatch_thickness W) (hatch_gap W) (hatch_orientation A)
		[(hatch_smoothing_level 0|1|2|3) (hatch_smoothing_value F)]
		(hatch_border_algorithm hatch_thickness|min_thickness)
		(hatch_min_hole_area F)]
	[(thieving (type dots|squares|hatch) (size W) (gap W) (width W) (stagger yes|no) (orientation A))]
)
```

- Without `mode`, the fill is solid.
- `smoothing` is for the corners of the outline.
- `island_removal_mode`: 0 always removes islands, 1 never, and 2 only the ones smaller than
  `island_area_min`, which is in mm².
- `hatch_border_algorithm` says how thick the border of a hatched fill is.
- `thieving` fills with a pattern that has no net, to make the copper even. Since `20260513`.

#### Rule areas on boards

A zone with `keepout` is not copper, but an area with rules. It was called a keepout before.

```text
(keepout
	(tracks allowed|not_allowed)
	(vias allowed|not_allowed)
	(pads allowed|not_allowed)
	(copperpour allowed|not_allowed)
	(footprints allowed|not_allowed)
)
(placement
	(enabled yes|no)
	(sheetname|component_class|group "NAME")
	[(link "UUID" (placement yes|no) (routing yes|no) (connected_routing yes|no) (other_items yes|no)
		(group_items yes|no) (locked_items yes|no) [(anchor "UUID")])]
)
```

- `pads` and `footprints` can be missing in old files. They are then allowed.
- `placement` (since `20241009`) is for placing all parts of a sheet, a component class, or a group
  in the area. `link` (since `20261018`) makes it follow another area.

> **Quirk:** Up to KiCad 10, rule areas also have the elements that make sense only for copper:
> `connect_pads`, `min_thickness`, `fill`, and others. KiCad 11 does not write them any more. Accept
> and ignore them.

### Generators

Only on boards. Since `20231007`. These make other items, which they own, and can change them again
later:

```text
(generated
	(uuid "...")
	(type tuning_pattern|via_stitch|via_stack)
	(name "Tuning Pattern")
	(layer "LAYER")
	[(locked yes)]
	(PROPERTY VALUE)...
	[(templates (template (name "via") (via ...))...)]
	(members "UUID" ...)
)
```

- The members are normal tracks and vias on the board. A program that does not know a generator can
  treat it as a group.
- `uuid` must come first. It was `id` before `20231231`.
- Properties are sorted by name. Their values are `yes` or `no`, a number, a quoted text,
  `(xy X Y)`, `(pts ...)`, or `(cells (ij COLUMN ROW)...)`.

| Type | Properties |
|---|---|
| `tuning_pattern` | `origin`, `end`, `base_line`, `base_line_coupled`: the way of the track. `tuning_mode` (`"single"`, `"diff_pair"`, `"diff_pair_skew"`), `initial_side` (`"left"`, `"right"`, `"default"`), `single_sided`, `rounded`, `corner_radius_percent`, `min_amplitude`, `max_amplitude`, `min_spacing`, `override_custom_rules`: the form. `is_time_domain`, `target_length`, `target_delay`, `target_skew`, each also with `_min` and `_max` (such as `target_length_min`): the goal. `last_netname`, `last_status` (`"tuned"`, `"too_short"`, `"too_long"`), `last_track_width`, `last_diff_pair_gap`, `last_tuning_length`: the last result |
| `via_stitch` | `outline`, `origin`, `pitch`, `layout` (0 grid, 1 staggered, 2 random), `mode` (0 fills the outline, 1 guards a net), `seed`, `origin_offset_x`, `origin_offset_y`, `net_name`, `guarded_net_name`, `excluded_grid_cells`, `excluded_positions`. Since `20260816` |
| `via_stack` | `origin`, `start_layer`, `end_layer`, `style` (`"stacked"`, `"staggered"`), `pitch`, `hops`, `via_size`, `via_drill`, `filled`, `capped`, `use_netclass`, `preset`. Since `20260830` |

> **Quirk:** A `tuning_pattern` or `via_stack` without members is left over from a bug. KiCad drops
> it.

> **Quirk:** The layer in the file can be wrong. If all members are on one layer, KiCad takes that
> one, except for `via_stack`.

### Grids

Only on boards. Since `20260728`. A grid that holds for a part of the board:

```text
(grid_item xy
	(at X Y)
	(extent W H)
	(spacing X Y)
	[(angle A)]
	(priority N)
	[(tick_interval N)]
	(affects (cursor yes|no) (routing yes|no) (placement yes|no))
	[(locked yes)]
	(uuid "...")
)
(grid_item polar (at X Y) (extent RADIUS ANGLE) (spacing RADIUS ANGLE) ...)
```

`extent` is half of the size of an `xy` grid. If grids overlap, the one with the higher `priority`
counts, which is at least 1. The type comes first, as `extent` and `spacing` depend on it.

### Drill maps, drill charts, and stackup tables

Only on boards. KiCad makes these from the board and updates them. They must be on `Dwgs.User`,
`Cmts.User`, `Eco1.User`, `Eco2.User`, `F.Fab`, `B.Fab`, or a `User.*` layer.

```text
(drill_map
	(uuid "...")
	[(locked yes)]
	(layer "LAYER")
	(offset X Y)
	(size W)
	(span all) or (span "F.Cu" "B.Cu" [backdrill] [npth])
	(outline_slots yes|no)
	(guide_cross yes|no)
)
(drill_chart|stackup_table
	(uuid "...")
	[(locked yes)]
	(layer "LAYER")
	[(units ...)]
	[(precision N)]
	(column (id ID) [(name "HEADING")] [(justify ...)] [(width W)] [(hide yes)])...
	[(row_keys (key ROW "KEY")...)]
	[(filter (plated yes) (npth yes) (vias yes) (slots yes) (backdrill yes) (castellated yes))]
	[(totals no)]
	[(row_shapes (column N) (shape ROW SHAPE)...)]
	(column_count N) (border ...) (separators ...) (column_widths ...) (row_heights ...) (cells ...)
)
```

- A drill map (since `20260901`) draws a mark at each hole. The [profile](#drill-symbols) says
  which.
- The other two are [tables](#tables-on-boards), and the elements before `column_count` say how to
  make them again. To only draw them, use the cells. `filter`, `totals`, and `row_shapes` are only
  in drill charts. Drill charts are there since `20260901` and stackup tables since `20261030`.
- `units` and `precision` are left out if they are millimeters and 3.
- The columns of a drill chart are `symbol`, `drill_diameter`, `slot_size`, `plating`,
  `operation_count`, `site_count`, `layer_span`, `operation`, `protection`, `backdrill_stub`,
  `aspect_ratio`, and `description`. Those of a stackup table are `layer`, `type`, `material`,
  `thickness`, `color`, `epsilon_r`, and `loss_tangent`.

> **Quirk:** The mark of a row in a drill chart is not in the text of its cell. It is only in
> `row_shapes`.

## 12. Project files (`.kicad_pro`)

The project file has everything about a design that is not on a sheet or on the board. You need it
to get the design right: without it, you do not know the net classes, the text variables, the bus
aliases, or which schematics belong to the project.

### JSON files

`.kicad_pro`, `.kicad_prl`, and `.kicad_jobset` are JSON. KiCad uses the library
[nlohmann::json](https://github.com/nlohmann/json) for them, so its behavior is that of the library:

- Reading allows `//` and `/* */` comments and a UTF-8 byte order mark. Comments are lost on saving.
- If a key is there more than once, the last one counts.
- Numbers that are integers in the file stay integers. Numbers with a point or an exponent are
  64-bit floats. Numbers that do not fit in one are an error.

To write the same bytes as KiCad:

- Indent by 2 spaces. Each member and each array element is on its own line. Empty arrays and
  objects are `[]` and `{}`. The file ends with one line feed.
- **Sort the keys** of all objects by their bytes.
- Escape `"` and `\`, use `\b`, `\t`, `\n`, `\f`, and `\r`, and `\u00xx` (lowercase hex) for other
  characters below 0x20. Write all others as they are, in UTF-8.
- Write floats with the fewest digits that read back as the same number. Whole numbers get `.0`. Use
  exponents if the decimal exponent is below -4 or above 15: `1e-05`, `1.5e+20`. The exponent has a
  sign and at least two digits.
- NaN and infinity become `null`.

> **Quirk:** Whether a number is `6` or `6.0` depends on the type that KiCad has for that setting
> and on the version, so both are in files. Treat them as equal when reading, and keep the kind that
> was there when you do not change the number.

> **Quirk:** The library's algorithm for floats (Grisu2) does not always find the shortest form. In
> about 0.1% of all floats it has one digit more. With settings, you will rarely see it. Lengths are
> often not round, because they were divided: `0.09999999999999999` for 0.1 mm is normal. Round to
> nanometers after reading.

### How KiCad treats settings

- **Every setting is optional.** What is missing has the default, and a value of the wrong type
  counts as missing.
- **A number outside of the allowed range becomes the default**, not the nearest allowed value.
- **Unknown keys are kept** when KiCad saves the file. Do the same. The exceptions are objects that
  KiCad owns as a whole, such as `text_variables`, where keys that are not in memory are removed.
- **On saving, KiCad writes all settings it knows**, including the ones with default values. So a
  file can grow a lot from one small change. A file as short as `{}` is fine to read.
- The project file is only written if a setting changed, and not when a project was only opened.

Each part of the file has its own version, in `meta.version` of the part. When a version is older,
KiCad converts the part on loading, step by step:

| Part | Newest version | What changed |
|---|---|---|
| The whole file (`meta`) | 4 | 2: layer numbers in `board.layer_presets` as in KiCad 9. 3: names for `renderLayers`. 4: an empty `schematic.bus_aliases` from an older version means "not converted yet" |
| `board.design_settings` | 4 | 1: `dimension_precision` counts digits. 2: solder mask and paste settings move to the board. 3: `drc_exclusions` are objects. 4: `text_thickness` is called `line_width` |
| `erc` | 1 | 1: `erc_exclusions` are objects |
| `net_settings` | 5 | See [net classes](#net-classes) |
| `schematic` | 1 | 1: `drawing.label_size_ratio` is separate from `drawing.text_offset_ratio` |
| `tuning_profiles` | 2 | 1: `frequency` and `model_solder_mask`. 2: `net_chain_bridge_prop_delay` |
| `component_class_settings` | 0 | |

> **Quirk:** A part *without* a version is not converted at all. If you write a part, write its
> version.

### Structure

```json
{
  "board": { "design_settings": {}, "layer_presets": [], "viewports": [] },
  "boards": [],
  "component_class_settings": {},
  "cvpcb": { "equivalence_files": [] },
  "erc": { "erc_exclusions": [], "pin_map": [], "rule_severities": {} },
  "libraries": { "pinned_footprint_libs": [], "pinned_symbol_libs": [] },
  "meta": { "filename": "demo.kicad_pro", "version": 4 },
  "net_settings": { "classes": [], "netclass_patterns": [] },
  "pcbnew": { "last_paths": {}, "page_layout_descr_file": "" },
  "schematic": { "bus_aliases": {}, "top_level_sheets": [], "variants": [] },
  "sheets": [],
  "text_variables": {},
  "tuning_profiles": {}
}
```

| Key | Contents |
|---|---|
| `meta.filename` | The name of the file. KiCad sets it on saving and does not use it |
| `sheets` | `["UUID", "NAME"]` for each sheet. KiCad refreshes it on saving, and it is not needed for loading. The root is listed with its UUID, and its name is `Root`, empty, or its own name |
| `boards` | The same for boards. Always empty so far |
| `text_variables` | An object of names and texts, for [text variables](#text-variables) |
| `libraries` | `pinned_symbol_libs`, `pinned_footprint_libs`, `pinned_design_block_libs`: names of libraries that are shown first |
| `cvpcb.equivalence_files` | Paths of `.equ` files, for assigning footprints |
| `pcbnew.page_layout_descr_file` | The board's [drawing sheet](#drawing-sheets-kicad_wks) |
| `pcbnew.last_paths` | Last used export paths: `gencad`, `idf`, `netlist`, `plot`, `pos_files`, `specctra_dsn`, `step`, `svg`, `vrml` |
| `workspace` | Link to a server for shared projects. New in the development version |
| `legacy` | Settings from a KiCad 5 project for which there is no new place |

### Schematic settings

In `schematic`:

**Which schematics belong to the project.** `top_level_sheets` is an array of:

```json
{ "filename": "demo.kicad_sch", "name": "demo", "uuid": "00000000-0000-0000-0000-000000000000" }
```

- `filename` is relative to the project's directory.
- `uuid` is the UUID of the file (the `uuid` of `kicad_sch`). If all digits are 0, use the one from
  the file.
- If the array is empty or missing, as in all projects before KiCad 10, there is one top-level
  sheet: `NAME.kicad_sch`.

> **Quirk:** After a project was made from a template or renamed by hand, `filename` can still have
> the old name. If a file does not exist but `NAME.kicad_sch` does, KiCad uses that.

**Bus aliases.** `bus_aliases` is an object that gives the members for each name:

```json
"bus_aliases": { "I2C": ["SDA", "SCL"], "USB": ["DP", "DM"] }
```

Before version 20250925 of the schematic format, aliases were in the
[schematics](#8-schematics-kicad_sch). If `bus_aliases` is missing or `null`, the ones from the
schematics are used. If several files define the same name, the first one in page order wins. An
empty object means that there are no aliases, and the ones in schematics are ignored. Members have
spaces at their ends removed.

**Variants.** `variants` is an array of `{"name": ..., "description": ...}`, where the description
is optional. What is different in a variant is with the [symbols](#variants) and
[footprints](#variants-of-footprints).

**Drawing.** In `drawing`. Lengths are in **mils**, not millimeters:

| Key | Default | Meaning |
|---|---|---|
| `default_line_thickness` | 6 | Width of lines without a width of their own (`(width 0)`), such as symbol outlines |
| `default_text_size` | 50 | Size of new texts |
| `text_offset_ratio` | 0.15 | Distance of labels from their wire, as a part of the text size |
| `label_size_ratio` | 0.375 | Space around the text of global labels, as a part of the text size |
| `overbar_offset_ratio` | 1.23 | Height of overbars, as a part of the text height |
| `pin_symbol_size` | 25 | Size of the symbols at pins, such as the circle for inverted. 0: from the size of the pin's texts |
| `junction_size_choice` | 3 | 0 none, 1 smallest, up to 5 largest |
| `hop_over_size_choice` | 0 | Size of the arcs where wires cross. 0 is none, up to 5 |
| `dashed_lines_dash_length_ratio` | 12 | Length of dashes, as multiples of the line width |
| `dashed_lines_gap_length_ratio` | 3 | Length of gaps, as multiples of the line width |
| `show_dnp_markers` | `true` | Whether parts that are not populated are crossed out |
| `intersheets_ref_show` | `false` | Whether global labels list the pages where they are used |
| `intersheets_ref_own_page`, `intersheets_ref_short` | `true`, `false` | Whether they list their own page, and whether they shorten it to `1..5` |
| `intersheets_ref_prefix`, `intersheets_ref_suffix` | `[`, `]` | What is around the list |
| `field_names` | `[]` | Fields to offer for each symbol: `{"name": ..., "url": false, "visible": true}`. In old files, a string with an S-expression: `(templatefields (field (name "MPN") visible url))` |
| `operating_point_overlay_*` | | Digits and units for simulation results on the sheet |

`default_wire_thickness`, `default_bus_thickness`, and `default_junction_size` are from KiCad 6, and
are no longer used. The widths of wires are in the net classes.

**Other settings:**

| Key | Default | Meaning |
|---|---|---|
| `connection_grid_size` | 50 | In mils. Pins and wire ends off this grid give a warning |
| `page_layout_descr_file` | `""` | The [drawing sheet](#drawing-sheets-kicad_wks). Empty is KiCad's own |
| `subpart_id_separator` | 0 | The character code between reference and unit: 0 none (`U1A`), 46 is `.` (`U1.A`) |
| `subpart_first_id` | 65 | The character code of the first unit: 65 is `A`, 49 is `1` |
| `annotate_start_num`, `annotation.method`, `annotation.sort_order` | 0 | Last used options for annotating |
| `reuse_designators`, `used_designators` | `true`, `""` | Whether references of deleted symbols are used again, and all that were in use: `R1-7,U2` |
| `plot_directory`, `bom_export_filename`, `net_format_name` | | Last used in dialogs |
| `legacy_lib_dir`, `legacy_lib_list` | | Symbol libraries of a KiCad 4 or 5 project |
| `compare_symbols` | | What is compared between symbols and their library |
| `ngspice`, `spice_*` | | Simulation settings |

**Bills of materials.** `bom_settings` has the settings last used, and `bom_presets` an array of
named ones:

```json
{
  "exclude_dnp": false,
  "fields_ordered": [
    { "group_by": false, "label": "Reference", "name": "Reference", "show": true },
    { "group_by": true, "label": "Value", "name": "Value", "show": true },
    { "group_by": false, "label": "Qty", "name": "${QUANTITY}", "show": true }
  ],
  "filter_scope": "reference",
  "filter_string": "",
  "group_symbols": true,
  "include_excluded_from_bom": false,
  "name": "Grouped By Value",
  "sort_asc": true,
  "sort_field": "Reference"
}
```

- `fields_ordered` are the columns. Besides fields, there are generated ones: `${QUANTITY}`,
  `${ITEM_NUMBER}`, `${DNP}`, `${EXCLUDE_FROM_BOM}`, `${EXCLUDE_FROM_BOARD}`, `${EXCLUDE_FROM_SIM}`,
  and `${EXCLUDE_FROM_POS_FILES}`.
- If `group_symbols` is `true`, symbols that agree in all fields with `group_by` share a row. Units
  of one part always do.
- `filter_string` can have `*` and `?`, or be a regular expression as `/.../` or `^...$`. Case does
  not matter. `filter_scope` is `reference`, `visible` (all columns shown), or `all`.
- All keys except `fields_ordered`, `filter_scope`, and `include_excluded_from_bom` must be there.
  KiCad does not load the preset otherwise.

`bom_fmt_settings` and `bom_fmt_presets` do the same for the file format: `name`, `field_delimiter`,
`string_delimiter` (around each cell, doubled in it), `ref_delimiter` (between references),
`ref_range_delimiter` (such as `-` for `R1-R4`, or empty for no ranges), `keep_tabs`,
`keep_line_breaks`, and `include_byte_order_mark` (optional).

KiCad has presets of its own that are not in the file: *Default Editing*, *Grouped By Value*,
*Grouped By Value and Footprint*, and *Attributes*, and the formats *CSV*, *TSV*, and *Semicolons*.
Boards have the same keys in `board.design_settings`.

### Electrical rules

In `erc`:

- `rule_severities`: an object with `error`, `warning`, or `ignore` for each check. Any other text
  counts as `error`.
- `pin_map`: which types of pins may be connected. It is an array of 12 arrays with 12 integers: 0
  is fine, 1 a warning, 2 an error, and 3 is not used. Rows and columns are the types in this order:
  input, output, bidirectional, tri-state, passive, free, unspecified, power input, power output,
  open collector, open emitter, no connect. If it does not have 12 rows, it is ignored.
- `erc_exclusions`: violations that somebody accepted. See [below](#exclusions).

These checks have a severity:

| Default | Checks |
|---|---|
| `error` | `bus_definition_conflict`, `bus_entry_needed`, `bus_to_bus_conflict`, `bus_to_net_conflict`, `different_unit_footprint`, `different_unit_net`, `duplicate_pins`, `duplicate_reference`, `duplicate_sheet_names`, `duplicate_sheet_suffix`, `empty_label_name`, `empty_power_value`, `extra_units`, `hier_label_mismatch`, `label_dangling`, `missing_power_pin`, `pin_map_bad_pad`, `pin_map_duplicate_pad`, `pin_not_connected`, `pin_not_driven`, `power_pin_not_driven`, `unannotated`, `undefined_netclass`, `unit_value_mismatch`, `unresolved_variable`, `variant_symbol_invalid`, `wire_dangling` |
| `warning` | `endpoint_off_grid`, `field_name_whitespace`, `footprint_link_issues`, `ground_pin_not_ground`, `isolated_pin_label`, `label_multiple_wires`, `lib_part_not_released`, `lib_symbol_issues`, `lib_symbol_mismatch`, `missing_bidi_pin`, `missing_input_pin`, `missing_unit`, `multiple_net_names`, `net_not_bus_member`, `no_connect_connected`, `no_connect_dangling`, `pin_map_stale_pin`, `pin_map_unmapped_pin`, `pin_to_pin`, `ref_suffix_mismatch`, `same_local_global_label`, `same_local_global_power`, `similar_label_and_power`, `similar_labels`, `similar_power`, `stacked_pin_name`, `unconnected_wire_endpoint`, `variant_symbol_incompatible`, `wired_implicit_power` |
| `ignore` | `footprint_filter`, `four_way_junction`, `simulation_model_issue`, `single_global_label` |

### Board settings

In `board.design_settings`. Unlike in the schematic settings, lengths are in **millimeters**.

**Limits.** In `rules`. They hold for the whole board, and no net class or custom rule can allow
less than the minimum clearance:

| Key | Default | Allowed |
|---|---|---|
| `min_clearance` | 0 | 0 to 25 |
| `min_connection` | 0 | 0 to 100 |
| `min_track_width` | 0.2 | 0 to 25 |
| `min_via_annular_width` | 0.1 | 0 to 25 |
| `min_via_diameter` | 0.5 | 0 to 25 |
| `min_through_hole_diameter` | 0.3 | 0 to 25 |
| `min_microvia_diameter` | 0.2 | 0 to 10 |
| `min_microvia_drill` | 0.1 | 0 to 10 |
| `min_hole_to_hole` | 0.25 | 0 to 10 |
| `min_hole_clearance` | 0.25 | 0 to 100 |
| `min_copper_edge_clearance` | 0.5 | -0.01 to 25 |
| `min_silk_clearance` | 0 | -10 to 100 |
| `min_groove_width` | 0 | 0 to 25 |
| `min_text_height` | 0.8 | 0 to 100 |
| `min_silk_line_width` | 0.08 | 0 to 25. `min_text_thickness` before version 4 |
| `min_resolved_spokes` | 2 | 0 to 99. A count |
| `solder_mask_to_copper_clearance` | 0 | 0 to 25 |
| `max_error` | 0.005 | 0.0001 to 1. How far lines may be from the arc that they stand for |
| `use_height_for_length_calcs` | `true` | Whether the height of vias counts for lengths |

> **Quirk:** `min_copper_edge_clearance` of -0.01 is not a length. It means that the board is from
> before KiCad 6, where the distance came from the width of the lines on `Edge.Cuts`.

> **Quirk:** For a new board, `min_via_annular_width` is 0.1. If the key is *missing* in a file,
> KiCad takes 0.5, which looks like a mistake in KiCad.

**Defaults for new items.** In `defaults`, for the layer groups `silk`, `copper`, `fab`, and
`other`:

| Key | `silk` | `copper` | `fab` | `other` |
|---|---|---|---|---|
| `*_line_width` | 0.1 | 0.2 | 0.1 | 0.1 |
| `*_text_size_h`, `*_text_size_v` | 1 | 1.5 | 1 | 1 |
| `*_text_thickness` | 0.1 | 0.3 | 0.15 | 0.15 |

There are also `*_text_italic` and `*_text_upright`, `board_outline_line_width` (0.05) and
`courtyard_line_width` (0.05), `pads` (`width`, `height`, `drill`), `apply_defaults_to_fp_*`, and:

- For [dimensions](#dimensions): `dimension_units`, `dimension_precision`, and in `dimensions`
  `arrow_length`, `extension_offset`, `keep_text_aligned`, `suppress_zeroes`, `text_position`, and
  `units_format`. The numbers are the same as in the board file.
- For [zones](#zones), in `zones`: `min_clearance` (0.5), `min_thickness` (0.25),
  `thermal_relief_gap` (0.5), `thermal_relief_spoke_width` (0.5), `pad_connection` (1: thermal),
  `fill_mode`, `corner_smoothing`, `corner_radius`, `remove_islands`, `min_island_area` (10, in
  mm²), `border_display_style`, `border_hatch_pitch`, and `hatch_*`.

> **Quirk:** `arrow_length` and `extension_offset` are in nanometers, as the only lengths in here.

**Sizes to choose from** for tracks and vias. The first entry of each list stands for "from the net
class", and is 0:

```json
"diff_pair_dimensions": [ { "gap": 0.0, "via_gap": 0.0, "width": 0.0 } ],
"track_widths": [ 0.0, 0.25, 0.5 ],
"via_dimensions": [ { "diameter": 0.0, "drill": 0.0 }, { "diameter": 0.8, "drill": 0.4 } ]
```

`via_stack_presets` is an array of named stacks of microvias, with `name`, `start_layer`,
`end_layer`, `staggered`, `via_size`, `via_drill`, `use_netclass`, `filled`, `capped`, and `pitch`.

**Teardrops.** `teardrop_options` is an array with one object, which says where they go (`td_onvia`,
`td_onpthpad`, `td_onsmdpad`, `td_ontrackend`, `td_onroundshapesonly`). `teardrop_parameters` has
one object for each target:

| Key | Meaning |
|---|---|
| `td_target_name` | `td_round_shape`, `td_rect_shape`, or `td_track_end` |
| `td_enabled` | Whether it is on |
| `td_length_ratio`, `td_maxlen` | Length as a part of the pad's size, and its largest value |
| `td_height_ratio`, `td_maxheight` | The same for the width |
| `td_curve_segcount` | 0: straight sides. Above 0: curved. The number does not matter otherwise |
| `td_width_to_size_filter_ratio` | No teardrop if the track is wider than this part of the pad |
| `td_allow_use_two_tracks`, `td_on_pad_in_zone` | Whether it may go on to the next track, and whether pads in zones get one |

In old files, some of these are in `teardrop_options`, and the targets are called `td_onviapad` and
`td_onpadsmd`. What a teardrop on the board looks like is in [its own section](#teardrops).

**Tuning patterns.** `tuning_pattern_settings` has `single_track_defaults`, `diff_pair_defaults`,
and `diff_pair_skew_defaults`, each with `corner_radius_percentage`, `corner_style` (0 chamfered, 1
round), `max_amplitude`, `min_amplitude`, `single_sided`, and `spacing`.

**Checks.** `rule_severities` is as in the electrical rules:

| Default | Checks |
|---|---|
| `error` | `annular_width`, `assertion_failure`, `clearance`, `copper_edge_clearance`, `courtyards_overlap`, `creepage`, `diff_pair_gap_out_of_range`, `diff_pair_uncoupled_length_too_long`, `drill_out_of_range`, `footprint`, `generic_error`, `generic_warning`, `hole_aspect_ratio`, `hole_clearance`, `invalid_outline`, `item_on_disabled_layer`, `items_not_allowed`, `length_out_of_range`, `malformed_courtyard`, `malformed_microvia_stack_span`, `microvia_drill_out_of_range`, `microvia_stack_depth`, `net_chain_return_path`, `net_chain_stub_length`, `net_chain_tuning_profiles`, `npth_inside_courtyard`, `padstack_invalid`, `pth_inside_courtyard`, `shorting_items`, `skew_out_of_range`, `solder_mask_bridge`, `starved_thermal`, `text_on_edge_cuts`, `through_hole_pad_without_hole`, `too_many_vias`, `track_angle`, `track_on_post_machined_layer`, `track_segment_length`, `track_width`, `tracks_crossing`, `unconnected_items`, `unresolved_variable`, `via_diameter`, `via_stitch_overlap` |
| `warning` | `connection_width`, `copper_outside_board`, `copper_sliver`, `duplicate_footprints`, `extra_footprint`, `footprint_scaled_with_pads`, `footprint_symbol_field_mismatch`, `footprint_symbol_mismatch`, `hole_to_hole`, `holes_co_located`, `isolated_copper`, `lib_footprint_issues`, `lib_footprint_mismatch`, `line_width`, `microvia_crosses_core`, `microvia_spans_dielectrics`, `microvia_stack_not_filled`, `mirrored_text_on_front_layer`, `missing_footprint`, `missing_tuning_profile`, `net_conflict`, `nonmirrored_text_on_back_layer`, `padstack`, `silk_edge_clearance`, `silk_over_copper`, `silk_overlap`, `text_height`, `track_dangling`, `via_dangling` |
| `ignore` | `footprint_filters_mismatch`, `footprint_type_mismatch`, `missing_courtyard`, `track_not_centered_on_via`, `tuning_profile_track_geometries` |

> **Quirk:** `hole_to_hole` was called `hole_near_hole` in KiCad 8, and `line_width` was
> `text_thickness` up to version 3. For the first one, the version was not raised, so look for both
> keys. The new one wins.

**View.** `board.layer_presets` and `board.viewports` are named views for the editor, and
`board.3dviewports` for the 3D viewer. They use layer numbers, not names. `board.ipc2581` and
`board.idf_export` have export settings.

> **Quirk:** `zones_allow_external_fillets` is `false` by default, but `true` for boards from KiCad
> 5 and older. It changes how zones with rounded corners are filled.

### Exclusions

A violation that somebody accepted is stored with where it is, so that it is found again:

```json
{
  "comment": "Intentional overlap",
  "marker": {
    "error_type": "DRCET_OVERLAPPING_FOOTPRINTS",
    "items": [ { "value": "11659109-eea0-488c-af3a-a134aa53be7b" } ],
    "layer": "BL_F_Cu",
    "position": { "x_nm": "100221000", "y_nm": "45955000" }
  }
}
```

This is the JSON form of the messages `DrcExclusion` and `ErcExclusion` of KiCad's API, which are
defined in the `.proto` files in the directory `api` of KiCad's source. Values that are 0 or empty
are left out. 64-bit integers are strings, as always in this form of JSON. In `erc_exclusions`,
`marker` can also have `sheet_specific_path`, `main_item_sheet_path`, and `aux_item_sheet_path`.

Up to KiCad 10, an exclusion is a text with `|` between its parts, or an array of this text and a
comment:

```json
["courtyards_overlap|100221000|45955000|11659109-eea0-488c-af3a-a134aa53be7b|86b7aa3e-5fae-4956-9584-486046f4c3e7", "Intentional overlap"]
```

The parts are the name of the check, X, Y, and the UUIDs of the two items (all 0 if there is no
second one). For electrical rules, up to three sheet paths follow:
`...|SHEET|SHEET_OF_ITEM_1|SHEET_OF_ITEM_2`.

> **Quirk:** X and Y are in KiCad's internal units: nanometers for boards, and 100 nm for
> schematics.

### Net classes

`net_settings` has the net classes and says which nets belong to them. It has its own version, now
`5`, in `net_settings.meta.version`.

```json
"net_settings": {
  "classes": [
    {
      "bus_width": 12, "clearance": 0.2, "diff_pair_gap": 0.25, "diff_pair_via_gap": 0.25,
      "diff_pair_width": 0.2, "line_style": 0, "microvia_diameter": 0.3, "microvia_drill": 0.1,
      "name": "Default", "pcb_color": "rgba(0, 0, 0, 0.000)", "priority": 2147483647,
      "schematic_color": "rgba(0, 0, 0, 0.000)", "track_width": 0.2, "tuning_profile": "",
      "via_diameter": 0.6, "via_drill": 0.3, "wire_width": 6
    },
    { "name": "Power", "priority": 0, "track_width": 0.5, "pcb_color": "rgba(0, 0, 0, 0.000)",
      "schematic_color": "rgb(255, 0, 0)", "tuning_profile": "" }
  ],
  "meta": { "version": 5 },
  "net_colors": null,
  "netclass_assignments": null,
  "netclass_patterns": [ { "netclass": "Power", "pattern": "/VCC*" } ]
}
```

| Key of a class | Unit | Built-in value of `Default` | Meaning |
|---|---|---|---|
| `name` | | | The class named `Default` is special, and always exists |
| `priority` | | 2147483647 | Lower comes first. Missing: -1, so before all others |
| `clearance` | mm | 0.2 | Clearance to copper of other nets |
| `track_width` | mm | 0.2 | |
| `via_diameter`, `via_drill` | mm | 0.6, 0.3 | |
| `microvia_diameter`, `microvia_drill` | mm | 0.3, 0.1 | |
| `diff_pair_width`, `diff_pair_gap`, `diff_pair_via_gap` | mm | 0.2, 0.25, 0.25 | Differential pairs |
| `wire_width`, `bus_width` | mil | 6, 12 | Line widths in the schematic |
| `line_style` | | 0 | In the schematic: 0 solid, 1 dash, 2 dot, 3 dash-dot, 4 dash-dot-dot |
| `pcb_color`, `schematic_color` | | unset | A color as in CSS |
| `tuning_profile` | | empty | Name of a [tuning profile](#tuning-profiles) |

> **Quirk:** The widths for the schematic are in mils (1/1000 inch), and everything else is in
> millimeters.

Only values that are set are in the file. A missing key means "not set", not 0. The name, priority,
colors, and tuning profile are always written.

Colors are `rgb(R, G, B)`, `rgba(R, G, B, A)` with A from 0 to 1, or `#RRGGBB` with an optional
`AA`. `rgba(0, 0, 0, 0.000)` means that no color is set.

**Which classes a net has.** All of these add classes to a net:

- `netclass_patterns`: an array of `netclass` and `pattern`.
- `netclass_assignments`: an object from the net name to an array of classes. KiCad fills it from
  the schematic when the board is updated, so it is not a place for settings of the user.
- `Netclass` fields of [directives and labels](#net-classes-and-directives) in the schematic, and of
  rule areas there.
- `net_chain_netclasses`: an object from a [net chain](#net-chains) to a class, for all nets of the
  chain. (`net_chain_classes` is something else: it groups chains by the name of a *chain class*,
  for [design rules](#custom-design-rules-kicad_dru).)

A **pattern** is tried against the whole net name in two ways, and it is enough if one of them
matches:

1. As a wildcard: `*` stands for any text, and `?` for one character.
2. As a regular expression in the syntax of PCRE, with `^` before it and `$` after it if they are
   not there. Because of how these bind, `A|B` is `^A|B$`, which matches everything that starts with
   `A`.

A pattern with no special characters matches only the net of just this name. A pattern that is the
name of a [bus](#net-names), such as `/D[0..7]`, stands for each member of the bus.

> **Quirk:** Since both ways are tried, a pattern like `/A.*` matches more than it would as a
> wildcard alone. A pattern that is not a valid regular expression, such as `*CLK`, is used only as
> a wildcard. This is not an error.

A bus that has no class itself gets the class of its members, if all of them have the same.

**What applies to a net with several classes.** Sort its classes by priority, then by name. For each
value on its own, take the first class that sets it. What none sets comes from `Default`.

- `diff_pair_via_gap`, `line_style`, and the two colors do not come from `Default` in this way.
- A class that is assigned somewhere but not in `classes` counts as a class that sets nothing. It
  comes just before `Default`.
- The combined class is called by the names of its parts with commas between them, in the same
  order, such as `HighSpeed,Power`. `,Default` follows if any value came from `Default`. This name
  appears in design rules and in the netlist.

**`net_colors`** is an object from the net name to a color, or `null`.

> **Quirk:** Empty objects in `net_settings` are written as `null` by some versions, and as `{}` by
> others. Read both.

> **Quirk:** KiCad removes entries of nets that no longer exist from `net_colors` and the
> `net_chain_*` objects when it saves.

**Older versions** of `net_settings`, each to be converted in turn:

| Below | What to do |
|---|---|
| 1 | Net names have the old notation for overbars: change `~CS~` to `~{CS}` |
| 2 | Nothing. (From here on, KiCad does not list buses as members of classes) |
| 3 | Each class lists its nets in `nets`. Make a pattern of each of them |
| 4 | There is no `priority`. The order in the file gives it: 0 for the first class that is not `Default`. In `netclass_assignments`, each net has one name instead of an array. An empty one becomes an empty array |
| 5 | Set `tuning_profile` to empty, even if there is one |

If there is no version at all, KiCad converts nothing.

### Component classes

`component_class_settings` gives footprints a *component class*, which design rules can ask for.

```json
"component_class_settings": {
  "assignments": [
    {
      "component_class": "Connectors",
      "conditions": {
        "REFERENCE": { "primary": "J*,P*" },
        "SIDE": { "primary": "Front" }
      },
      "conditions_operator": "ALL"
    }
  ],
  "meta": { "version": 0 },
  "sheet_component_classes": { "enabled": false }
}
```

`conditions_operator` is `ALL` or `ANY`. If `sheet_component_classes.enabled` is true, each sheet of
the schematic is also a component class. The conditions are:

| Type | `primary` | `secondary` |
|---|---|---|
| `REFERENCE` | List of references with commas between them. Wildcards are allowed | |
| `FOOTPRINT` | Library identifier of the footprint, with wildcards | |
| `SIDE` | `Front`, `Back`, or `Any` | |
| `ROTATION` | Whole degrees, or `Any` | |
| `FOOTPRINT_FIELD` | Name of the field | Its value |
| `SHEET_NAME` | Name of the sheet | |
| `CUSTOM` | An expression, as in [design rules](#expressions) | |

An empty `secondary` is not written.

> **Quirk:** The types are the keys of an object, so a second condition of the same type needs
> another key. It gets a number: `REFERENCE`, `REFERENCE-1`, `REFERENCE-2`. Read the type up to the
> first `-`.

Component classes can also come from the `Component Class` fields of the schematic, which end up as
`component_classes` of the [footprint](#footprints-on-a-board).

### Tuning profiles

A tuning profile describes how fast signals are, and which track widths give the impedance that is
wanted. They are in `tuning_profiles`, which has version 2.

| Key of `tuning_profiles_impedance_geometric[]` | Meaning |
|---|---|
| `profile_name` | The name that net classes use |
| `type` | 0 for single tracks, 1 for differential pairs |
| `target_impedance` | In ohms |
| `frequency` | In Hz. Default: 1e9 |
| `model_solder_mask` | Whether the calculation includes the solder mask |
| `enable_time_domain_tuning` | Whether lengths are tuned by time |
| `via_prop_delay` | Delay of vias |
| `net_chain_bridge_prop_delay` | Delay of the parts between the nets of a chain |
| `layer_entries[]` | `signal_layer`, `top_reference_layer`, `bottom_reference_layer`, `width`, `diff_pair_gap`, `delay` |
| `via_overrides[]` | `signal_layer_from`, `signal_layer_to`, `via_layer_from`, `via_layer_to`, `delay` |

Layers are canonical names, or `UNDEFINED`.

> **Quirk:** `width` and `diff_pair_gap` are in nanometers. Delays are in attoseconds (1 ps =
> 1,000,000), and those of tracks are for each millimeter.

In version 0, which KiCad 10.0 wrote, `frequency`, `model_solder_mask`, and
`net_chain_bridge_prop_delay` are missing. Development versions before that used
`time_domain_parameters` for the same purpose.

### Local settings (`.kicad_prl`)

`PROJECT.kicad_prl` has the state of the editor for this project and user: which layers are visible,
what is selected in panels, and which files are open. It is JSON with the same rules as the project
file. The version is 7. It can be missing, and KiCad then uses its defaults. It should not be in
version control. A program that does not have the same user interface does not need it, and should
leave it as it is.

| Key | Meaning |
|---|---|
| `board.active_layer` | [Number](#layer-names-and-numbers) of the layer. Old files have the old numbers |
| `board.active_layer_preset` | Name of a preset |
| `board.auto_track_width` | Start with the width of the track that is continued |
| `board.hidden_nets`, `board.hidden_netclasses` | Names whose connection lines are not shown |
| `board.high_contrast_mode` | 0 normal, 1 dim other layers, 2 hide them |
| `board.net_color_mode` | 0 off, 1 only connection lines, 2 all |
| `board.opacity` | `images`, `pads`, `shapes`, `tracks`, `vias`, `zones`, `outside_group`, from 0 to 1 |
| `board.selection_filter` | What can be selected: `lockedItems`, `footprints`, `text`, `tracks`, `vias`, ... |
| `board.visible_items` | See below |
| `board.visible_layers` | A [layer mask](#layer-masks) |
| `board.zone_display_mode` | 0 filled, 1 only the outline. Others are for debugging |
| `git` | `repo_type`, `repo_username`, `ssh_key`, `integration_disabled` |
| `net_inspector_panel` | Columns, filters, and sorting of the list of nets |
| `project.files` | Open files: `name`, `open`, and `window` with its position |
| `schematic.selection_filter`, `schematic.hierarchy_collapsed` | As their names say |
| `workspace` | Connection to an issue tracker |

`visible_items` is an array of names: `tracks`, `vias`, `pads`, `zones`, `shapes`, `bitmaps`,
`footprints_front`, `footprints_back`, `footprint_values`, `footprint_references`, `footprint_text`,
`footprint_anchors`, `ly_points`, `via_stitching`, `ratsnest`, `drc_warnings`, `drc_errors`,
`drc_exclusions`, `locked_item_shadows`, `conflict_shadows`, `constraint_shadows`,
`board_outline_area`, `drawing_sheet`, `grid`, and `subgrids`. Up to version 4, it has numbers
instead.

> **Quirk:** If nothing is visible, the array is `["none"]`. KiCad takes an array that is empty, or
> that has only entries it does not know, for damaged, and shows everything.

This file can have personal information in it, such as a user name and the path of an SSH key. Leave
it out when you publish or share a project.

## 13. Library tables

A library table gives libraries their nicknames. There are three kinds, and each can exist once in
the project's directory and once in the user's configuration directory of KiCad (the *global*
table):

| File | First token | Libraries |
|---|---|---|
| `sym-lib-table` | `sym_lib_table` | Symbols |
| `fp-lib-table` | `fp_lib_table` | Footprints |
| `design-block-lib-table` | `design_block_lib_table` | [Design blocks](#design-blocks) |

The files have no extension.

### Table format

```text
(sym_lib_table
	(version 7)
	(lib (name "Device") (type "KiCad") (uri "${KICAD10_SYMBOL_DIR}/Device.kicad_sym") (options "") (descr "Generic symbols"))
	(lib (name "Mine") (type "KiCad") (uri "${KIPRJMOD}/mine.kicad_sym") (options "") (descr "") (disabled) (hidden))
)
```

The syntax of the strings is not that of the other files. See
[Library table syntax](#library-table-syntax).

| Element | Meaning |
|---|---|
| `version` | Optional, and only before the first `lib`. KiCad accepts any number, and always writes 7 |
| `name` | The nickname, which is before the `:` in identifiers such as `Device:R` |
| `type` | Format of the library. See below |
| `uri` | Path or address. It can have [variables](#paths-and-environment-variables) |
| `options` | See below |
| `descr` | Description |
| `disabled` | The library is not loaded |
| `hidden` | The library can be used, but is not in the lists to choose from |

The elements of `lib` can be in any order. A missing one is empty, and if one is there twice, the
last one applies. KiCad refuses the whole table if there is an unknown one.

> **Quirk:** KiCad changes `\` in `uri` to `/` when it writes a table.

**Types.** `KiCad` is the format in this document. For all others, KiCad converts from other
programs' files or from its own old formats.

- Symbols: `KiCad`, `Legacy`, `Database`, `HTTP`, `Altium`, `CADSTAR Schematic Archive`, `DipTrace`,
  `EAGLE`, `EasyEDA (JLCEDA) Std`, `EasyEDA (JLCEDA) Pro`, `EasyEDA (JLCEDA) Pro v3`, `Easy-PC`,
  `gEDA / Lepton EDA`, `LTspice`, `OrCAD`, `P-CAD`, `PADS Logic`, `TARGET 3001!`
- Footprints: `KiCad`, `Legacy`, `Allegro`, `Altium Circuit Maker`, `Altium Circuit Studio`,
  `Altium Designer`, `CADSTAR PCB Archive`, `Eagle`, `EasyEDA / JLCEDA Std`, `EasyEDA / JLCEDA Pro`,
  `EasyEDA / JLCEDA Pro v3`, `Fabmaster`, `gEDA / Lepton EDA`, `IPC-2581`, `ODB++`, `P-Cad`, `PADS`,
  `Solidworks PCB`
- All tables: `Table`. The `uri` is then another library table, whose entries count as if they were
  here.

> **Quirk:** The same program is called differently in the two tables, such as `EAGLE` and `Eagle`.
> There are also files with `Kicad`, so ignore case.

**Options** are for some of the types. They are texts of the form `name=value`, or just `name`, with
`|` between them:

- `\|` stands for a `|` in a value.
- The first `=` ends the name.
- Spaces before a name are skipped, and so are empty options.
- If a name is there twice, the last one applies.
- KiCad writes them sorted by name.

> **Quirk:** A value cannot end with `\` if another option follows, since there is no way to write
> that.

### Looking up a library

To find the library `NICK` of the identifier `NICK:NAME`:

1. Look in the project's table, and then in the global one. An entry in the project's table hides
   one of the same name in the global table.
2. Skip entries that are disabled.
3. Expand the variables in `uri`. If the result is not an absolute path, there is no rule that all
   versions follow. Entries of a project should use `${KIPRJMOD}`.
4. For symbols, the result is a `.kicad_sym` file, or a [directory of them](#libraries). For
   footprints, it is a `.pretty` directory with the file `NAME.kicad_mod`.

A project's own table goes with the project, but the global one does not. So a project that is
opened on another computer can name libraries that are not there. This is why schematics have a
[copy of each symbol](#library-symbols-in-the-schematic), and why boards have complete footprints.
You need the libraries only to place something new or to update from them.

### Paths and environment variables

Paths of libraries, 3D models, drawing sheets, and other files can have variables in them. All of
these forms are used:

| Form | |
|---|---|
| `${NAME}` | The usual one |
| `$(NAME)` | Old, but still read |
| `$NAME` | The name ends at the first character that cannot be in it |
| `%NAME%` | Only on Windows |

Names have letters, digits, `_`, and `:`. KiCad looks for a name in the text variables of the
project first, then in the paths set in KiCad's preferences and the environment. A variable that is
not found stays in the text as it is.

| Variable | Directory |
|---|---|
| `KIPRJMOD` | The directory of the project file. KiCad sets it when it opens a project |
| `KICADn_SYMBOL_DIR` | Symbol libraries that come with KiCad |
| `KICADn_FOOTPRINT_DIR` | Footprint libraries |
| `KICADn_3DMODEL_DIR` | 3D models |
| `KICADn_TEMPLATE_DIR` | Project templates |
| `KICADn_3RD_PARTY` | Packages that the user has installed |
| `KICADn_DESIGN_BLOCK_DIR` | Design blocks |
| `KICAD_USER_TEMPLATE_DIR` | The user's own templates |

`n` is the major version of KiCad that wrote the path, such as `KICAD8_3DMODEL_DIR`.

> **Quirk:** Files keep the variables of the KiCad version that wrote them. A board from KiCad 7 has
> `${KICAD7_3DMODEL_DIR}` in it, which does not exist in an installation of KiCad 10. If a name of
> the form `KICADn_X` is not set, use the value of `KICADm_X` with another number. Older names have
> to be mapped as well: `KISYS3DMOD` to `KICADn_3DMODEL_DIR`, `KISYSMOD` to `KICADn_FOOTPRINT_DIR`,
> `KICAD_SYMBOL_DIR` to `KICADn_SYMBOL_DIR`, and `KICAD_PTEMPLATES` to `KICADn_TEMPLATE_DIR`.

A value can have variables in it too. Stop after some number of steps, since they can refer to each
other in a circle.

If you open files that others made on a server, treat every path in them as hostile. After you have
expanded the variables, resolve `..` and symbolic links, and check that the result is in a directory
that the project may read. Do not expand variables from the environment of the server, which can
have secrets in them.

## 14. Other files

### Custom design rules (`.kicad_dru`)

`PROJECT.kicad_dru` has the design rules that the user writes. They are edited as text in KiCad, and
KiCad never changes how the file is laid out. If your program does not check design rules, leave the
file as it is.

The [tokens](#tokens) are those of the other S-expression files, but the file is not one list. It is
a sequence of lists, of which the first is the version:

```text
(version 1)

# Wider clearance for mains
(rule "Mains clearance"
	(layer outer)
	(severity error)
	(constraint clearance (min 2.5mm))
	(constraint creepage (min 5mm))
	(condition "A.NetClass == 'Mains' && B.NetClass != 'Mains'"))

(rule "No vias under U1"
	(constraint disallow via)
	(condition "A.intersectsCourtyard('U1')"))
```

There are files with version 1 and with version 2, and KiCad treats them in the same way. A missing
version is an error.

> **Quirk:** A single error in the file makes *all* of its rules unusable. `kicad-cli` then stops
> the check with a message. If you check rules, do not go on with the rules that you could read, as
> if all was well.

Before a line is parsed, [text variables](#text-variables) in it are replaced, also those of the
form `${R1:FIELD}`. Forms that belong to the rule language, such as `${Class:NAME}`, stay.

#### Rules

| Element of `rule` | Meaning |
|---|---|
| First value | The name. It is part of messages |
| `(constraint TYPE ...)` | What has to be true. There can be several, but only one of each type |
| `(condition "EXPRESSION")` | When it applies. At most one. Missing: always |
| `(layer LAYER)` | `outer`, `inner`, or the name of a layer, which can have wildcards. At most one |
| `(severity S)` | `error`, `warning`, `ignore`, or `exclusion`. Missing: from the project file |

For layers, both the canonical name and the user's name work.

**Constraints with lengths.** The form is `(constraint TYPE (min V) (opt V) (max V))`, where each of
the three is optional. What makes sense depends on the type:

| Type | Checks | Old name |
|---|---|---|
| `clearance` | Between copper of different nets | |
| `creepage` | Along the surface of the board | |
| `hole_clearance` | Between a hole and copper of another net | |
| `hole_to_hole` | Between drilled holes | |
| `edge_clearance` | Between copper and the edge of the board | |
| `courtyard_clearance` | Between courtyards | |
| `silk_clearance` | Between silkscreen and other things | |
| `physical_clearance` | Between any two things, whatever their nets | `mechanical_clearance` |
| `physical_hole_clearance` | The same for holes | `mechanical_hole_clearance` |
| `hole_size` | Diameter of holes | `hole` |
| `annular_width` | Copper around a hole | |
| `via_diameter` | | |
| `track_width` | | |
| `track_segment_length` | Length of each segment | |
| `connection_width` | Narrowest place of a copper area | |
| `line_width` | Width of lines and of text strokes | `text_thickness` |
| `text_height` | | |
| `thermal_relief_gap`, `thermal_spoke_width` | Thermal reliefs in zones | |
| `solder_mask_expansion`, `solder_mask_sliver` | | |
| `solder_paste_abs_margin` | | |
| `length`, `net_chain_length` | Length of a net, or of a net chain. Can be a time | |
| `stub_length` | Longest stub in a net chain. Can be a time | |
| `skew` | Difference between lengths. Can be a time. `(within_diff_pairs)` limits it to the two nets of a pair | |
| `diff_pair_gap`, `diff_pair_uncoupled` | Gap of a pair, and length where it is not coupled | |

**Constraints with numbers.** `via_count`, `via_dangling`, `microvia_stack_depth`,
`hole_aspect_ratio` (three decimals), `bridged_mask`, and `solder_paste_rel_margin` have `min`,
`opt`, and `max` without a unit. `track_angle` is in degrees.

**Constraints of other forms:**

```text
(constraint disallow track via through_via blind_via buried_via micro_via pad zone text graphic hole footprint)
(constraint zone_connection solid|thermal_reliefs|none)
(constraint min_resolved_spokes 2)
(constraint assertion "A.Width > 0.2mm")
(constraint return_path (layer "In1.Cu") (net "GND"))
```

`disallow` has one or more of these words. `via` stands for all kinds of vias.

A value of `min`, `opt`, or `max` is an expression up to the closing `)`, such as `0.2mm` or
`(0.1mm + 5mil)`. Units are `mm`, `mil`, `in`, `deg`, `fs`, and `ps`. Times are only allowed where
the table says so, and one constraint cannot mix times and lengths.

> **Quirk:** A length needs its unit. `(min 0.2)` is an error. In a longer expression, a number
> without a unit is not an error, but it counts as nanometers when it is added to a length.

#### Which rule applies

KiCad makes rules of its own from the board's minimum values, the net classes, and rule areas. These
come first, and the rules of the file follow in their order. For one pair of items and one type of
constraint, every rule whose condition and layer match is applied in turn.

- A later rule wins over an earlier one, separately for `min`, `opt`, and `max`. So a specific rule
  has to be *after* a general one.
- Values that are set on the item itself, such as the clearance of a pad, win over all rules, but
  they cannot go below the minimum of the board.
- A condition is tried in both directions: with the two items as `A` and `B`, and the other way
  round.

#### Expressions

Conditions, assertions, and custom conditions of [component classes](#component-classes) use a small
expression language.

| Part | |
|---|---|
| `A`, `B` | The two items. `B` is not there for constraints on one item |
| `AB` | Both together, for functions about pairs |
| `L` | The layer that is checked |
| `A.Name` | A property of the item, or `null` if it has none |
| `A.Parent.Name` | A property of the footprint that it belongs to |
| `'text'` | Text in single quotes. `\'` is a quote |
| `0.2mm`, `4k7` | Numbers, with the unit directly after them. The decimal separator can be `.` or `,` |
| `==` `!=` `<` `<=` `>` `>=` | Comparisons |
| `&&` `\|\|` `!` | Logic |
| `+` `-` `*` `/` | Arithmetic |

Properties are named as in KiCad's properties panel in English, with `_` for spaces, such as
`A.Thermal_Relief_Gap`. The full list is not part of the file format. It is in the code of KiCad
where classes register their properties. The most frequent ones are:

| Property | Value |
|---|---|
| `Type` | `'Track'` (also for arcs), `'Via'`, `'Pad'`, `'Zone'`, `'Text'` (also for fields), `'Text Box'`, `'Graphic'`, `'Footprint'`, `'Dimension'`, `'Barcode'`, ... |
| `NetName` | The full name of the net |
| `NetClass` | Equal if it is one of the classes of the net, or their combined name |
| `ComponentClass` | The same for component classes |
| `Layer`, `Width`, `Reference`, `Name`, `Pad_Type`, `Via_Type`, ... | As in the panel |

> **Quirk:** Comparing texts ignores case, and if the text on the right side has `*` or `?` in it,
> it is a wildcard: `A.NetName == '/USB_*'`.

Functions are called on an item: `A.memberOfFootprint('U1')`. Names ignore case.

| Function | True if the item |
|---|---|
| `intersectsCourtyard('FP')`, `intersectsFrontCourtyard('FP')`, `intersectsBackCourtyard('FP')` | Overlaps the courtyard of the footprint |
| `intersectsArea('ZONE')` | Overlaps the outline of the zone or rule area. Just touching does not count |
| `intersectsKeepout('ZONE')` | The same, but if the item is a zone, it is the fill that counts and not the outline |
| `enclosedByArea('ZONE')` | Is completely in the zone or rule area |
| `memberOfFootprint('FP')`, `memberOfGroup('NAME')` | Belongs to the footprint or group |
| `memberOfSheet('PATH')`, `memberOfSheetOrChildren('PATH')` | Comes from the sheet of the schematic |
| `existsOnLayer('LAYER')`, `isPlated()` | As its name says |
| `isMicroVia()`, `isBlindVia()`, `isBuriedVia()`, `isBlindBuriedVia()`, `isStackedVia()` | Is such a via |
| `fromTo('R1-1', 'U2-3')` | Is on the path between two pads |
| `inDiffPair('NAME')`, `AB.isCoupledDiffPair()` | Is in the pair, or both are the two sides of one |
| `inNetChain('NAME')`, `hasNetChain()`, `inNetChainClass('NAME')` | Belongs to a net chain |
| `hasNetclass('NAME')`, `hasExactNetclass('NAME')`, `hasComponentClass('NAME')` | Has the class |
| `getField('NAME')` | Not a condition: gives the value of a field of the footprint |
| `customProperty('NAME')`, `hasCustomProperty('NAME')` | Value, and existence, of a [custom property](#custom-properties) |

`'FP'` is a reference, a library identifier with a `:` in it (both can have wildcards), or
`'${Class:NAME}'` for a component class. `'ZONE'` is a name, which can have wildcards, or a UUID.
For both, `'A'` and `'B'` stand for the items of the rule.

Older files have `insideCourtyard`, `insideFrontCourtyard`, `insideBackCourtyard`, and `memberOf`
for `intersectsCourtyard`, `intersectsFrontCourtyard`, `intersectsBackCourtyard`, and
`memberOfGroup`.

> **Quirk:** The old `insideArea` is the same as `intersectsKeepout`, not as `intersectsArea`.

### Drawing sheets (`.kicad_wks`)

A drawing sheet is the frame and the title block around the drawing. The project file names one for
schematics and one for boards. If it names none, KiCad uses a built-in sheet, which is not in any
file.

```text
(kicad_wks
	(version 20231118)
	(generator "pl_editor")
	(generator_version "10.0")
	(setup
		(textsize 1.5 1.5)
		(linewidth 0.15)
		(textlinewidth 0.15)
		(left_margin 10)
		(right_margin 10)
		(top_margin 10)
		(bottom_margin 10)
	)
	(rect
		(name "")
		(start 0 0 ltcorner)
		(end 0 0)
		(repeat 2)
		(incrx 2)
		(incry 2)
	)
	(tbtext "Title: ${TITLE}"
		(name "")
		(pos 109 10.7)
		(font
			(size 2 2) bold italic)
	)
)
```

Older heads are `(drawing_sheet (version N) ...)`, and before that `(page_layout ...)` with no
version, which counts as version 0. KiCad refuses files with unknown elements.

`setup` has the defaults for all items: `textsize` (width, height), `linewidth`, and
`textlinewidth`.

**Positions.** The four margins make a rectangle in the page. A position is `X Y CORNER`: the
distance from a corner of this rectangle, in millimeters, always *into* the page. So the same sheet
fits any paper size.

| Corner | |
|---|---|
| `ltcorner` | Left top |
| `lbcorner` | Left bottom |
| `rtcorner` | Right top |
| `rbcorner` | Right bottom. This is the default, and is not written |

> **Quirk:** From the default corner, X grows to the left and Y grows upwards.

**Elements of all items:**

| Element | Meaning |
|---|---|
| `(name "...")` | |
| `(option page1only)`, `(option notonpage1)` | Only on the first page, or on all others. Missing: on all |
| `(repeat N)` | How often it is drawn, from 1 to 100 |
| `(incrx DX)`, `(incry DY)` | Offset between repeats, in the direction of the corner |
| `(comment "...")` | Not drawn |

A repeat that would be outside of the margins is not drawn, except for the first one.

**Items:**

- `line` and `rect` have `start`, `end`, and an optional `linewidth`. A width of 0 stands for the
  default.
- `tbtext` is a text. After the text itself, it has `pos`, `(rotate DEGREES)`, `font`,
  `(justify ...)`, `(maxlen MM)`, `(maxheight MM)`, and `(incrlabel N)`.
- `polygon` has `pos`, `rotate`, `linewidth`, and one or more `(pts (xy X Y) ...)`. The points are
  relative to `pos`.
- `bitmap` has `pos`, `(scale F)`, and `(data "BASE64" ...)`. See
  [Embedded binary data](#embedded-binary-data). Before 20230607 it is
  `(pngdata (data "89 50 4E 47 ...") ...)`, where each line has bytes in hexadecimal with spaces
  between them. KiCad drops images that it cannot decode.

**Texts.** `font` can have `(face "...")`, `(linewidth W)`, `(size W H)`, `bold`, `italic`, and
`(color R G B A)`. Only what is not the default is written. In the color, the first three numbers go
from 0 to 255, and A from 0 to 1.

> **Quirk:** `bold` and `italic` are single words here, even in the newest version, and not
> `(bold yes)`.

> **Quirk:** `size` has the width first here. In [text effects](#text-effects), it is the height.

- `justify` can have `left`, `center`, `right`, `top`, and `bottom`. `center` is for both
  directions. The default is left, and centered vertically.
- `maxlen` and `maxheight` make the text smaller if it is larger than this. They never make it
  larger.
- In a repeated text, the last letter or number of the text goes up by `incrlabel` (default 1) each
  time. This is how the letters and numbers along the frame are made:
  `(tbtext "1" ... (repeat 100) (incrx 50))`.
- Bold text ignores `linewidth`.

Texts can have [text variables](#text-variables) in them. Files from KiCad 5 and older have codes
with `%` instead:

| Code | Variable | Code | Variable |
|---|---|---|---|
| `%T` | `${TITLE}` | `%S` | `${#}` |
| `%D` | `${ISSUE_DATE}` | `%N` | `${##}` |
| `%R` | `${REVISION}` | `%P` | `${SHEETPATH}` |
| `%Y` | `${COMPANY}` | `%F` | `${FILENAME}` |
| `%Z` | `${PAPER}` | `%L` | `${LAYER}` |
| `%C0` to `%C8` | `${COMMENT1}` to `${COMMENT9}` | `%K` | `${KICAD_VERSION}` |

> **Quirk:** KiCad converts these codes in files of all versions, even in new ones. A literal `%` is
> always `%%`.

> **Quirk:** `%C0` is `COMMENT1`: the old numbers start at 0.

Before 20210606, overbars have the [old notation](#markup). Some very old files have `end X Y)`
without the opening parenthesis, which KiCad accepts.

**The built-in sheet** has margins of 10 mm, a frame of two rectangles 2 mm apart, with letters and
numbers every 50 mm in between, and a title block of 108 × 32 mm at the bottom right. If your sheet
should look the same, make one with these elements, or export it from KiCad's drawing sheet editor.

### Design blocks

A design block is a piece of a schematic, a board, or both, to be placed again elsewhere. A library
is a directory:

```text
MyBlocks.kicad_blocks/
	Regulator.kicad_block/
		Regulator.json
		Regulator.kicad_sch
		Regulator.kicad_pcb
```

At least one of `.kicad_sch` and `.kicad_pcb` is there. They are normal files. The JSON file is
optional:

```json
{
"description": "Buck converter, 3 A",
"keywords": "buck power",
"fields": {
"Author": "Someone"
}
}
```

> **Quirk:** KiCad writes this file with line breaks but no indentation, and without a line break at
> the end.

Groups that come from a design block have its identifier in [`lib_id`](#groups).

### Job sets (`.kicad_jobset`)

A job set is a list of exports to run together. It is JSON, version 1.

```json
{
  "jobs": [
    {
      "description": "",
      "id": "8d3fb9dd-08e6-4bb0-9cd9-8ae9ef4d6c61",
      "settings": { "output_filename": "", "units": "mm" },
      "type": "pcb_export_gerbers"
    }
  ],
  "meta": { "version": 1 },
  "outputs": [
    {
      "description": "",
      "id": "0ea57a1c-6d0a-4a0b-8c80-a5f5e6b2dc4f",
      "only": [],
      "settings": { "format": "zip", "output_path": "fab.zip" },
      "type": "archive"
    }
  ]
}
```

- `jobs` run in their order. An empty `description` stands for the default name of the type.
- `outputs` are places for the results: `folder` or `archive` (a ZIP file). `only` has the IDs of
  the jobs that belong to it. If it is empty, all do.
- Files from the development of KiCad 9 can be without `id` in `outputs`.

The types are `sch_erc`, `sch_export_bom`, `sch_export_netlist`, `sch_export_plot_*` (`dxf`, `pdf`,
`png`, `ps`, `svg`), `pcb_drc`, `pcb_render`, `pcb_export_*` (`3d`, `bom`, `drill`, `dxf`, `gencad`,
`gerbers`, `hyperlynx`, `idf`, `ipc2581`, `ipcd356`, `odb`, `pdf`, `png`, `pos`, `ps`,
`specctra_dsn`, `stackup`, `stats`, `svg`), `special_execute` (runs a command), `special_copyfiles`,
and `special_archive`.

`settings` are the options of `kicad-cli` for the same export. A missing one has its default. Keep
jobs of a type that you do not know, with their settings.

> **Quirk:** `special_execute` runs any command. Never run a job set from somebody else without
> asking.

### Netlists (`.net`)

A netlist lists the components and connections of a schematic for other programs. KiCad's own is an
S-expression file in the [usual layout](#layout), but with one difference: all values are quoted,
even numbers.

```text
(export
	(version "E")
	(design
		(source "/home/me/demo.kicad_sch")
		(date "2026-11-29T10:15:00")
		(tool "Eeschema 10.0.0")
		(sheet
			(number "1")
			(name "/")
			(tstamps "/")
			(title_block
				(title "Demo")
				(company)
				(rev)
				(date)
				(source "demo.kicad_sch")
				(comment
					(number "1")
					(value "")
				)
			)
		)
	)
	(components
		(comp
			(ref "R1")
			(value "10k")
			(footprint "Resistor_SMD:R_0603_1608Metric")
			(fields
				(field
					(name "Footprint") "Resistor_SMD:R_0603_1608Metric")
				(field
					(name "Tolerance") "1%")
			)
			(libsource
				(lib "Device")
				(part "R")
				(description "Resistor")
			)
			(property
				(name "Sheetname")
				(value "Root")
			)
			(property
				(name "ki_keywords")
				(value "R res resistor")
			)
			(sheetpath
				(names "/")
				(tstamps "/")
			)
			(tstamps "38cd3b66-51ee-4b35-9b5b-4d5b71bbc171")
			(units
				(unit
					(name "A")
					(pins
						(pin
							(num "1")
						)
						(pin
							(num "2")
						)
					)
				)
			)
		)
	)
	(libparts ...)
	(libraries ...)
	(nets
		(net
			(code "1")
			(name "GND")
			(class "Default")
			(node
				(ref "R1")
				(pin "2")
				(pintype "passive")
			)
			(node
				(ref "U1")
				(pin "2")
				(pinfunction "GND_2")
				(pintype "power_in")
			)
		)
	)
)
```

| Part | Contents |
|---|---|
| `design` | The source file, a `(textvar (name "N") "V")` for each text variable of the project, and each sheet with its title block. There are always nine comments |
| `components` | One `comp` for each reference. All units of a symbol are one component, and `tstamps` has the UUIDs of all of them |
| `groups`, `variants` | If there are any |
| `libparts` | A `libpart` for each symbol that is used, with its `description`, `docs`, `footprints` (`fp`: filters), `fields`, and `pins` (`num`, `name`, `type`) |
| `libraries` | Nickname (`logical`) and path (`uri`) of each library that is used |
| `nets` | One `net` for each net, with a `node` for each pin |
| `net_chains` | If there are any: `(net_chain (name "") (net_class "") (net_chain_class "") (color "#RRGGBBAA") (members (member (net ""))...) (terminal_pins (terminal_pin (ref "") (pin ""))...))` |

Other elements of `comp` are `datasheet`, `description`, `duplicate_pin_numbers_are_jumpers`,
`jumper_pin_groups`, `component_classes`, and `variants`. The flags of a symbol are properties with
a name and no value: `exclude_from_bom`, `exclude_from_board`, `exclude_from_sim`,
`exclude_from_pos_files`, and `dnp`.

- Components are sorted by reference, nets by name (both with [natural sorting](#natural-sorting)),
  and nodes by reference and pin.
- Symbols whose reference starts with `#`, such as power symbols, are left out.
- An empty `Value` of a component is `~`. Other elements with no value have only their name, such as
  `(rev)`.
- `pinfunction` is the name of the pin with `_` and its number after it, such as `GND_2`. It is
  missing if the pin has no name.
- `pintype` has `+no_connect` at the end if a no-connect marker is on the pin.
- `code` is only a number in this file. It means nothing elsewhere.

There is also an XML form with the same data, for scripts that make bills of materials. In it,
children with only a value are often attributes: `<comp ref="R1">`,
`<net code="1" name="GND" class="Default">`.

If you read netlists, do not depend on the parts that you do not need. KiCad's board editor needs
`components` and `nets` (and `net_chains`, `groups`, and `variants`, if they are there).

### Lock files

When KiCad opens a file for editing, it makes `~NAME.EXT.lck` next to it:

```json
{"hostname":"desk","token":"5c1f0f8e6f0b4b8c9a3f3d4c1d2e3f40","username":"me"}
```

It also locks this file in the operating system as long as it is open. If the file exists but can be
locked, its owner has crashed. KiCad then takes it over if it has the same user and host, or if it
cannot be read. Otherwise, it asks the user. When KiCad closes the file, it removes the lock only if
`token` is still its own. `token` is new in KiCad 11.

If your program writes files that somebody could have open in KiCad, look for the lock file first,
and make one yourself while you edit. KiCad does not notice in all cases that a file has changed,
and overwrites it when it saves.

### Database and HTTP libraries

Symbols can come from a database. The library is then a JSON file that says how to reach it.

**`.kicad_dbl`** (version 1):

| Key | Meaning |
|---|---|
| `name`, `description` | |
| `source` | `type` (`odbc`, `sqlite`, or `access`), and depending on it `dsn`, `username`, `password`, `connection_string`, `path`. Also `timeout_seconds` (2) |
| `libraries[]` | `name`, `table`, and the names of columns: `key`, `symbols`, `footprints`, `fields`, `properties` |
| `libraries[].fields[]` | `column`, `name`, `visible_on_add`, `visible_in_chooser`, `show_name`, `inherit_properties` |
| `libraries[].properties` | Columns for `description`, `keywords`, `footprint_filters`, `exclude_from_bom`, `exclude_from_board`, `exclude_from_sim` |
| `cache` | `max_size` (256), `max_age` (60 seconds) |
| `globally_unique_keys` | Whether keys are unique over all tables |

`${CWD}` in `connection_string` is the directory of the file. The `symbols` column has identifiers
of symbols in other libraries. KiCad takes that symbol, and sets the fields from the row.

**`.kicad_httplib`** (version `1.0`):

| Key of `source` | Meaning |
|---|---|
| `type` | `REST_API` |
| `api_version` | `v1` |
| `root_url` | Address of the server |
| `token` | Sent with each request |
| `timeout_parts_seconds`, `timeout_categories_seconds` | How long answers are kept: 30 and 600 |

> **Quirk:** The `meta.version` of this file has a decimal point, and is not a whole number as in
> all other files.

Both files can have a password or token in them in plain text. Do not show or publish them.

### Small files

| File | Contents |
|---|---|
| `NAME.wbk` | Tabs and settings of the simulator, as JSON |
| `NAME.cmp` | Footprints for each symbol, from the footprint assignment tool. Blocks from `BeginCmp` to `EndCmp`. The schematic has the same information, so it is not needed |
| `NAME.equ` | Table for assigning footprints: `'VALUE' 'LIBRARY:FOOTPRINT'` on each line |
| `fp-info-cache` | Cache of footprint names. Can be deleted |
| `NAME.csv`, `NAME.xml` | Bills of materials that somebody has exported |

A `.gitignore` for a KiCad project should have `*.kicad_prl`, `*.lck`, `fp-info-cache`,
`*-backups/`, `.history/`, `_autosave-*`, and `*-bak` in it.

### Archives

*Archive Project* in KiCad makes a ZIP file of the project. It has the files with the extensions
`kicad_pro`, `kicad_prl`, `kicad_sch`, `kicad_sym`, `kicad_pcb`, `kicad_mod`, `kicad_dru`,
`kicad_wks`, `kicad_jobset`, `json`, and `wbk`, and the library tables. Paths are relative to the
project. There is no file that describes the archive. Backups have the same form.

If you unpack one, check for paths that leave the directory (`../`), and limit the size of what
comes out.

### Legacy formats

These are from KiCad 5 and older. They are not S-expressions, except for the boards and footprints
that KiCad already wrote as `.kicad_pcb` and `.kicad_mod` since version 4. The first line tells what
a file is:

| Extension | First line | Contents |
|---|---|---|
| `.sch` | `EESchema Schematic File Version 4` | Schematic |
| `.lib` | `EESchema-LIBRARY Version 2.4` | Symbols |
| `.dcm` | `EESchema-DOCLIB  Version 2.0` | Descriptions and keywords for the symbols of a `.lib` |
| `.brd` | `PCBNEW-BOARD Version 1 date ...` | Board |
| `.mod` | `PCBNEW-LibModule-V1 ...` | Footprints |
| `.pro` | `update=...` | Project, as an INI file |

The simplest way to support them is to have KiCad convert them:

- `kicad-cli sym upgrade` and `kicad-cli fp upgrade` convert libraries, and `kicad-cli pcb upgrade`
  boards.
- There is no such command for schematics: `kicad-cli sch upgrade` cannot read `.sch` files. Open
  the project in KiCad and save it.

> **Quirk:** `kicad-cli pcb upgrade` writes the result to the file that it read. So afterwards, a
> `.brd` file has the content of a `.kicad_pcb` file. This is one more reason to look at the first
> line of a file and not at its extension.

If you convert a `.pro` file yourself, note that lists have numbered keys (`TrackWidth1`,
`TrackWidth2`, ...), that keys are grouped in sections such as `[pcbnew]` and
`[eeschema/libraries]`, and that defaults differ from those of new projects: a missing
`PinSymbolSize` is 0. KiCad keeps what it cannot convert in the key `legacy` of the project file.

## 15. Loading a whole project

A schematic is spread over several files, and some values are only right after all of them are
loaded. This section has the order of steps that works, and what has to be repaired on the way.

### Finding the files

1. Read the [project file](#12-project-files-kicad_pro). It can be missing: KiCad then uses the
   defaults.
2. Find the root schematics. If `schematic.top_level_sheets` in the project file has entries, use
   those. Otherwise there is one: `PROJECT.kicad_sch`.
3. Read each root, and then the file of each of its sheets, and so on.
4. The board is `PROJECT.kicad_pcb`, and the rules are `PROJECT.kicad_dru`. Each of them can be
   missing.

For the file of a sheet (`Sheetfile`):

- Expand text variables of the project.
- Change `\` to `/`. Files that were made on Windows have both.
- A relative path is relative to the directory of the file that *contains the sheet*, not of the
  project.
- Remove `.` and `..`, so that two ways to write the same path are one file.

One file can be used by several sheets, even in different files. Load it once, and keep one copy: a
change to it is a change in all places. If a sheet uses a file that it is itself in, directly or
through others, the hierarchy has no end. Report it, and do not go down into that sheet.

If a file is missing, keep the sheet. It still counts as a page, just with nothing on it.

### Uses of a file

What the user sees as a page is a *use* of a file: a path through the hierarchy. As the
[section about instances](#hierarchy-and-instances) says, the path is made of UUIDs: that of the
root file, and then those of the sheets on the way down.

```text
/ROOT                          the root page
/ROOT/SHEET_A                  the file of sheet A
/ROOT/SHEET_A/SHEET_B          the file of sheet B, which is in the file of sheet A
```

References, units, and values from [variants](#variants) belong to a pair of a symbol and a path.
Page numbers belong to a pair of a sheet and a path. For a sheet, it is the path of the file that
contains it, and not of its own file.

**The order of pages** matters, since KiCad annotates and lists in this order. Go through the
hierarchy depth first: root schematics by UUID, and the sheets in a file by X, then Y, then UUID.
Then sort the result by page number: whole numbers first and by value, and then all others in
[natural order](#natural-sorting). Pages with the same number stay as they were.

### Repairs after loading

KiCad does these when it opens a schematic, and files can depend on it. Do them in this order:

1. **Same UUID twice.** Give the later one another UUID. (KiCad adds 1 until it is unique.) This
   happens when people copy parts of files by hand.
2. **Instances in the root file.** Before `20221002`, the references are in `symbol_instances` of
   the root. Its paths do not have the UUID of the root, and end with that of the symbol. Move them
   to the symbols, with `Reference`, `Value`, and `Footprint`. Before `20221110`, page numbers are
   in `sheet_instances` of the root. From `20221002` on, its paths start with the UUID of the root
   file, and before that they do not.
3. **Two instances for the same path.** The last one applies.
4. **No instance for a use.** Look for the path alone first, whatever the project's name. If there
   is none: Copy one that exists, preferably of the same project. If the symbol has no instances,
   make one from its `Reference` field and `unit`. This happens for files that are used in another
   project for the first time.
5. **Instances that belong to no use.** On saving, drop those that have the name of this project.
   Keep those of other projects, since the file can be shared with them.
6. **Page numbers.** If no page has one, number them from 1 in their order. Otherwise, give those
   with no number or with one that is already taken the lowest free number.
7. **Power symbols.** Before `20230221`, the net of a power symbol comes from its hidden pin, and
   the `Value` can be something else. Set `Value` to the name of the pin.

> **Quirk:** Whether step 7 is needed is decided by the version of the *root* file. So if you save
> only some of the files of an old project, the rest is not repaired the next time. After a repair
> like this, save all files.

A project from an old version can need all of these at once. After loading, the state in memory
should be that of the newest version, so that nothing else in your program has to know about the old
ones.

### Rules for saving

Before a file is written, some of its content has to be brought in line with the project:

| What | Rule |
|---|---|
| `Reference` and `unit` of a symbol | Those of the instance for the first use of the file, in page order. If there is no instance: the letters of the reference without its number (or `U`), and unit 1 |
| `instances` | Grouped by project. Write those of this project with its current name, leave out the ones with no use, and keep those of other projects. Sorted by path |
| Members of groups | Only those that are still in the file |
| `sheet_instances` | Only in root files, with only the root page: `(path "/" (page "1"))` |
| `symbol_instances` | Never |
| `bus_alias` | Never. They are in the project file |
| `embedded_fonts`, `embedded_files` | Only in the first root file. If writing can stop before that file, also leave them in the sheets that had them, with the same `embedded_fonts`, since KiCad reads them there too |
| `meta.filename` of the project file | The current name of the file |
| `schematic.top_level_sheets` | The current root files |

> **Quirk:** The name of the project is in every instance of every schematic, but renaming the
> project file does not change it there. So instances can have an old name. Find them by their path,
> which starts with the UUID of the root file and stays the same.

### The board and its schematic

Board and schematic are loaded on their own. These connect them:

| On the board | In the schematic |
|---|---|
| `path` of a footprint | Path of sheets and the UUID of the symbol, without the root's UUID |
| `sheetname`, `sheetfile` | Of the sheet. Only for display and design rules |
| `Reference`, `Value`, and other properties | Fields of the symbol, copied when the board is updated |
| Net names on pads | [Net names](#net-names) from the connections |
| `netclass_assignments` in the project file | Net classes from labels and rule areas |

Differences between the two are normal, since the user decides when to update the board. Do not
repair them on loading.

A symbol with several units has one footprint, whose `path` has the UUID of one of the units. Which
one can change, so if you look up a footprint, compare it with all units.

## 16. Advice for a new implementation

This is what we would tell somebody who starts today. It is only about reading and writing files.

### Build it in layers

1. **Syntax.** Text to a tree of lists and atoms, and back. Keep the text of each atom and its kind
   (symbol, number, or string). This layer knows nothing about KiCad's elements.
2. **Layout.** A function from any correct text to text in [KiCad's layout](#layout). It works on
   characters, and does not need the tree.
3. **Shared elements.** Points, strokes, text effects, UUIDs, and numbers as KiCad writes them.
4. **Each file type.** From the tree to your own types, and back. Convert old versions here, so that
   your types only have the newest meaning.
5. **The project.** Several files together:
   [loading, repairs, and rules for saving](#15-loading-a-whole-project).

The first two are small, and can be tested against all files in KiCad's repository right away.

### Decide what happens to unknown elements

There are three ways, and it is hard to change your mind later:

- **Refuse the file**, as KiCad does. This is safe, but your program stops working with each new
  KiCad version.
- **Drop them.** Do not do this in a program that writes files. People lose data without noticing.
- **Keep them** as trees next to the known elements, and write them back. This is the best choice
  for most programs. It has one risk: an unknown element can refer to something that your program
  changes or deletes.

If a file has a newer version than you know, let people look at it, but do not write it. If you
write it with your own version number, the unknown elements do not fit to it. If you write it with
the newer number, you claim to have followed rules that you do not know.

### Use integers

Convert lengths to KiCad's [internal units](#units-and-coordinates) when you read them. Whether
things connect is decided by equality. Also:

- Coordinates in files can be anything. Make all arithmetic checked, or use 64 or 128 bits.
- Angles are floats, but most are multiples of 90°. Treat these without sine and cosine, so that a
  turned symbol has exact pin positions.

### Do not write more than you changed

Saving a file with KiCad changes only what the user changed, if the file was already in the current
version. Users see this in version control, and will notice if your program does not do the same.

- The strongest test is this: read a file that KiCad has just saved, write it, and compare the
  bytes.
- Keep the order of items that you did not touch, even though KiCad would sort them. KiCad sorts
  them again when it saves.
- Keep UUIDs.
- Write to a temporary file in the same directory, and rename it, so that nobody sees half a file.
  Look for [lock files](#lock-files), and check that the file did not change since you read it.
- Only write files that changed, except after repairs of [old projects](#repairs-after-loading).

### Do not trust the input

KiCad runs on the computer of the person who opens the file. If yours runs on a server, a file is
input from a stranger:

| Problem | What to do |
|---|---|
| Lists that are nested very deeply | Limit the depth (256 is plenty, as files from KiCad have less than 20), or do not use recursion |
| Images and embedded files that are small in the file, but huge when unpacked | Limit the size while you unpack, not after |
| Text variables that grow with each round | Limit the length and the number of steps |
| Sheets that are used many times by sheets that are used many times | Limit the number of pages, not only that of files |
| Buses with a billion members | Limit the number before you expand |
| Footprints, tables, and arrays with extreme sizes | Check before you allocate |
| Paths that lead out of the project, or to a device | See [paths](#paths-and-environment-variables) |
| `special_execute` in [job sets](#job-sets-kicad_jobset) | Never run it |

### Common mistakes

These are easy to make. Most of them were made while this was written, or seen in files of other
programs:

1. Reading `(size ...)` in text effects as width and height. It is height and width.
2. Reading the reference from the field instead of from `instances`.
3. Forgetting that Y goes up in symbols and down everywhere else.
4. Mirroring before turning. It is the other way round. See
   [symbols on a sheet](#symbols-on-a-sheet).
5. Treating a missing flag as "no" when it means "as set elsewhere".
6. Looking for a footprint's items at the wrong place, since the meaning of their coordinates
   [changed](#positions-in-footprints) with `20260616`.
7. Resolving `Sheetfile` from the project's directory instead of from the file with the sheet.
8. Treating pin and pad numbers as numbers.
9. Comparing names before unescaping them.
10. Relying on numeric net codes. They are not in new boards any more. Use names.
11. Writing floats with all their digits, such as `2.5400000000000005`.
12. Writing the old project file schema into a new file. See
    [how KiCad treats settings](#how-kicad-treats-settings).

### Where to start if you need less

- **Show a board**: sections 3–5, 9, 10, and 11. Fills of zones are in the file, so you do not need
  to compute any.
- **Show a schematic**: sections 3–6 and 8. Symbols are in the file, so you do not need libraries.
  The project file adds text variables and default sizes.
- **Make a bill of materials**: section 8 with fields, attributes, `instances`, and variants, and
  section 15.
- **Check connections**: use `kicad-cli sch export netlist`, unless you want to rebuild KiCad's
  connectivity. That is more work than reading all file formats.

## Appendix A: Version history

What changed with each version. If a version is not here, nothing else than the number changed, or
it was never used by KiCad. A reader needs the ones that change the meaning of what was there
before: these are in **bold**. The others add something.

### Which version belongs to which release

| KiCad | Schematics | Symbols | Boards and footprints | Drawing sheets | Project file |
|---|---|---|---|---|---|
| 4 | Legacy | Legacy | `4` | Legacy | Legacy |
| 5 | Legacy | Legacy | `20171130` | Legacy | Legacy |
| 6 | `20211123` | `20211014` | `20211014` | `20210606` | 1 |
| 7 | `20230121` | `20220914` | `20221018` | `20220228` | 1 |
| 8 | `20231120` | `20231120` | `20240108` | `20231118` | 1 |
| 9 | `20250114` | `20241209` | `20241229` | `20231118` | 3 |
| 10 | `20260306` | `20251024` | `20260206` | `20231118` | 3 |
| 11 (before release) | `20261130` | `20261130` | `20261217` | `20231118` | 4 |

### Schematics

| Version | Change |
|---|---|
| `20200310` | First version |
| `20200506` | **`page` is now `paper`** |
| `20200512`, `20200602` | Symbols can be excluded from the BOM and from the board |
| `20200608` | Properties of buses and junctions |
| `20200618` | Field IDs must be unique |
| `20200714` | Alternate pin functions |
| `20200827` | **`host` is now `generator`** |
| `20200828` | `footprint` in `symbol_instances` |
| `20201015` | `sheet_instances` |
| `20210123` | **Pin type `unconnected` is now `no_connect`** |
| `20210125`, `20210126` | UUIDs of pins, labels, and wires |
| `20210406` | UUID of the file |
| `20210606`, `20210615`, `20210621` | **Overbars are `~{...}` and not `~...~`**: in texts, then in net names, then in bus aliases |
| `20211123` | UUIDs of junctions |
| `20220101` | Graphic shapes other than lines |
| `20220102` | Line style `dash_dot_dot` |
| `20220103` | Fields of labels |
| `20220104` | Fonts |
| `20220124` | Directive labels |
| `20220126` | Text boxes |
| `20220328` | **Text boxes have `at` and `size` and not `start` and `end`** |
| `20220331` | Colors of texts |
| `20220404`, `20220820` | Default instance data in symbols. It is not used any more |
| `20220622`, `20221206` | New form of simulation fields. **Old ones have to be converted** |
| `20220822` | Links in texts |
| `20220903`, `20220904` | `show_name` and `do_not_autoplace` for fields |
| `20220914` | `dnp` |
| `20220929` | Fields have no `id` any more |
| `20221002`, `20221004` | **References and units are in the symbols, and not in `symbol_instances`** |
| `20221110` | **Page numbers are in the sheets, and not in `sheet_instances`** |
| `20221126` | Value and footprint are not in instances any more |
| `20230121` | Sheet paths in stored checks |
| `20230221` | **The net of a power symbol is its value, and not the name of its pin** |
| `20230409` | `exclude_from_sim` |
| `20230620` | **`ki_description` is now the field `Description`** |
| `20230808` | **The field `Sim.Enable` is now `exclude_from_sim`** |
| `20230819` | Derived symbols can be derived from derived ones |
| `20231120` | `generator_version`. **Quoted UUIDs, flags with `yes` and `no`** |
| `20240101` | Tables |
| `20240417` | Rule areas |
| `20240602` | Attributes of sheets |
| `20240620` | Embedded files |
| `20240716` | Several net classes for a net |
| `20240812` | Colors of net classes as highlights |
| `20240819` | **Checksums of embedded files are MurmurHash3** |
| `20241004` | **`hide` in symbols has `yes` or `no`** |
| `20241209` | Private fields |
| `20250114` | Full paths in references to other items in texts |
| `20250222` | Hatched fills |
| `20250227` | Local power symbols |
| `20250318` | **`~` does not mean empty any more** |
| `20250425` | UUIDs of tables |
| `20250513` | `lib_id` of groups |
| `20250610` | Attributes of rule areas |
| `20250827` | Named body styles. **Second ones have to be declared** |
| `20250829` | Rectangles with round corners |
| `20250901` | **Stacked pin numbers: `[1,2]` stands for two pins** |
| `20250922` | Variants |
| `20250925` | **Bus aliases are in the project file** |
| `20251012` | Several top-level sheets |
| `20251028` | `show_name` and `do_not_autoplace` are always written |
| `20260101` | Variants of boards |
| `20260306` | **`in_bom` in variants means what it says. Before, it was the opposite** |
| `20260326` | `locked` for more items |
| `20260508` | Ellipses |
| `20260512` | Net chains |
| `20260622` | `\` escapes in stacked pin numbers |
| `20260623` | **Images: the scale does not depend on the resolution in PNG files any more** |
| `20260629` | Maps from pins to pads |
| `20260722` | `symbol_override` in variants |
| `20260803` | Closed polygons always end with their first point |
| `20260818` | Line endings |
| `20260826` | **`thickness` of bold text is that before making it bold** |
| `20260830`, `20261015`, `20261106` | Custom properties, then also for shapes, then for pins |
| `20261025` | Rotation and opacity of images |
| `20261113` | Variants of rule areas |
| `20261123` | How stacked pin numbers are shown |
| `20261130` | Line endings of elliptical arcs |

### Symbol libraries

They have most changes together with schematics. Some have another version:

| Version | Change |
|---|---|
| `20200126` | First version, with alternate pin functions |
| `20200827` | **`host` is now `generator`** |
| `20200908` | `in_bom` and `on_board` |
| `20201005` | **Footprint filters have spaces between them** |
| `20210619` | **Overbars are `~{...}`** |
| `20211014` | **Arcs have a start, middle, and end** |
| `20220101` | `global` and `local` flags of power symbols are prepared |
| `20220102`, `20220126`, `20220331` | Fonts, text boxes, colors of texts |
| `20220328` | **Text boxes have `at` and `size`** |
| `20220914` | Names of units. No field IDs any more |
| `20230620` | **`ki_description` is now the field `Description`** |
| `20231120` | `generator_version`. **Flags with `yes` and `no`** |
| `20240529`, `20240819` | Embedded files, and **their new checksums** |
| `20241209` | Private fields |
| `20250318` | **`~` does not mean empty any more** |
| `20250324` | Groups of jumpered pins |
| `20250829`, `20250901`, `20250925` | As in schematics |
| `20251024` | `show_name` and `do_not_autoplace` are always written |
| `20260508`, `20260622`, `20260629`, `20260826`, `20260830`, `20261015`, `20261106`, `20261123`, `20261130` | As in schematics |
| `20260710` | Line endings |

### Boards and footprints

| Version | Change |
|---|---|
| `3` | First S-expression format |
| `4` | **Copper layers are numbered from the top, and inner ones are called `In1.Cu` and not `Inner1.Cu`** |
| `20160815` | Differential pairs in net classes |
| `20170123` | **`hide` of texts moved** |
| `20170920` | Custom pads, and pad names of any length |
| `20170922` | Rule areas on several layers |
| `20171114` | **Offsets of 3D models are in millimeters, and not in inches** |
| `20171125` | Footprint texts can be `unlocked` |
| `20171130` | **Offset of 3D models is called `offset`, and not `at`** |
| `20190331`, `20190421` | Hatched zones, chamfered pads, curves in custom pads |
| `20190516` | Zones have no segment count any more |
| `20190605`, `20190905` | Defaults for each layer class, stackup |
| `20190907` | Rule areas in footprints |
| `20191123` | `pinfunction` |
| `20200104` | Fabrication properties of pads |
| `20200119` | Arcs in tracks |
| `20200512` | **`page` is now `paper`** |
| `20200518` | `hole_to_hole_min` |
| `20200614` | Rectangles |
| `20200625` | Zones on several layers, names of zones, islands |
| `20200628` | Visible layers are not in the board any more |
| `20200724` | UUIDs of footprints |
| `20200807` | Settings of hatched zones |
| `20200808`, `20200819` | Properties of footprints and boards |
| `20200809` | `remove_unused_layers` |
| `20200811` | Groups |
| `20200818` | No status flags and counts any more |
| `20200825` | **`host` is now `generator`** |
| `20200828` | Footprint attributes |
| `20200829` | Library files have no nickname in the name |
| `20200909` | **New form of dimensions** |
| `20200913`, `20200916`, `20200921` | More kinds of dimensions |
| `20200922` | Names that the user gives to layers |
| `20201002` | Groups in footprints |
| `20201114` | Filled shapes |
| `20201115` | **`module` is now `footprint`. New form of fills** |
| `20201116` | Footprint files have a version |
| `20201220` | Free vias |
| `20210108` | **Each pad has its own lock** |
| `20210126` | `pintype` |
| `20210228` | Global margins are in the board again |
| `20210424` | `locked` is a bare word |
| `20210606` | **Overbars are `~{...}`** |
| `20210623` | Arcs in polygons |
| `20210722`, `20210925` | Locked groups and footprint texts |
| `20210824` | Opacity in colors of the stackup |
| `20211014` | **Arcs have a start, middle, and end** |
| `20211226` to `20211231` | Radial dimensions, spoke angles, `allow_soldermask_bridges`, dimensions in footprints, private layers |
| `20211229` | **`stroke` in place of `width`** |
| `20211232` | Fonts |
| `20220131` | Text boxes |
| `20220211` | **All zone fills are exact areas** |
| `20220225` | No `tedit` any more |
| `20220308` | Knockout texts |
| `20220331`, `20220417` | Layers that are always plotted, automatic precision of dimensions |
| `20220427` | `Edge.Cuts` and `Margin` cannot be private layers |
| `20220609` | Teardrops are marked |
| `20220621` | Images |
| `20220815` | `allow_soldermask_bridges_in_footprints` |
| `20220818` | **Net ties have their own element, and not a keyword** |
| `20220914`, `20221018` | Number boxes in custom pads, zone connections of vias |
| `20230410` | `dnp` |
| `20230517` | Teardrop settings of pads and vias |
| `20230620` | **Footprints have fields, as `property`** |
| `20230730` | Shapes can have a net |
| `20230825`, `20230906`, `20230913` | Border of text boxes, more image types, spoke templates in custom pads |
| `20231007` | Generated items |
| `20231014` | `generator_version`. **Quoted strings, flags with `yes` and `no`** |
| `20231212` | UUIDs and locks of images. **Flags of footprints with `yes` and `no`** |
| `20231231` | **`uuid` in place of `tstamp`, and of `id` in groups and generators** |
| `20240108` | **Teardrop flags with `yes` and `no`** |
| `20240201` | **Overrides that are not set are left out, instead of being 0** |
| `20240202`, `20240617` | Tables, and their angle |
| `20240225` | **`solder_paste_ratio` is now `solder_paste_margin_ratio`** |
| `20240609` | `tenting` |
| `20240703`, `20241229` | Types of user layers, any number of them. **`20241229` has new layer numbers** |
| `20240706`, `20240819` | Embedded files, and **their new checksums**. Bare tokens cannot have a vertical bar any more |
| `20240928` | Component classes |
| `20240929`, `20241006` | Pad stacks and via stacks |
| `20241007`, `20241010` | Tracks and shapes that open the solder mask |
| `20241009` | Placement areas |
| `20241030` | Arrow directions of dimensions. **`suppress_zeroes` with `yes` and `no`** |
| `20241129` | **`keep_text_aligned` and `fill` with `yes` and `no`** |
| `20241228` | **`curve_points` of teardrops is now `curved_edges`** |
| `20250210`, `20250222`, `20250302` | Knockout text boxes, hatched shapes, offsets of hatched zones |
| `20250228` | Protection of vias |
| `20250309`, `20250324`, `20250401` | Dynamic component classes, jumper pads, tuning by time |
| `20250513` | `lib_id` of groups |
| `20250801` | **`island` with `yes` and `no`** |
| `20250811`, `20250818`, `20250829` | Press-fit pads, layer counts of footprints, round corners |
| `20250901`, `20250907`, `20250909`, `20250914` | Points, UUIDs of tables, units of footprints, barcodes |
| `20250926` | **Vias are `blind`, `buried`, or through. Before, `blind` was for both** |
| `20251027` | **`die_delay` has another scale** |
| `20251028` | **Nets are names, and not numbers** |
| `20251101` | Backdrills |
| `20260101`, `20260206` | Variants. **The second one repairs barcodes and variants of the first** |
| `20260410`, `20260930` | Extruded 3D bodies, and their UUIDs |
| `20260508` | Ellipses |
| `20260511` | Dielectric models for frequencies |
| `20260512` | Net chains |
| `20260513` | Copper thieving |
| `20260521` | Simulation types of pads |
| `20260603` | Knockout table cells |
| `20260616` | **Items of footprints are stored as in the library, with `transform`** |
| `20260623` | **Images: the scale does not depend on the resolution any more** |
| `20260624`, `20260728` | Constraints, grids |
| `20260816`, `20260830` | Via stitching, microvia stacks |
| `20260818` | Line endings |
| `20260826` | **`thickness` of bold text is that before making it bold** |
| `20260828` | `exclude_from_sim` of footprints |
| `20260831` | Custom properties |
| `20260901` | Drill maps and charts |
| `20261017`, `20261018` | Height of footprints, linked placement areas |
| `20261025` | Rotation and opacity of images |
| `20261030` | Stackup tables |
| `20261031` | Pads that belong to no component |
| `20261217` | Drill tolerances |

### Drawing sheets

| Version | Change |
|---|---|
| 0 | `page_layout`, without a version |
| `20210606` | **Overbars are `~{...}`** |
| `20220228` | Fonts |
| `20230607` | **Images are Base64 in `data`** |
| `20231118` | `generator_version` |

### Exact limits

These are all places where KiCad's readers look at the version. Everything else is recognized by its
form, which works in files of any version: if you find `module`, it is a footprint. Note that some
limits are off by one release from the tables above (`<=` and not `<`).

Schematics and symbols:

| Version | What the reader does |
|---|---|
| `<= 20200310` | The first two fields of a sheet are its name and its file, whatever they are called |
| `<= 20200506` | Accepts `page` for `paper` |
| `< 20200827` | Reads `(host NAME VERSION)` in place of `generator` |
| `< 20210126` | Ignores the UUIDs of pins of placed symbols: they are those of the symbol |
| `< 20210406` | The file has no UUID. Makes one |
| `< 20210606` | Converts overbars in texts, pin names, and labels |
| `< 20210621` | Converts overbars in bus aliases |
| `<= 20211123` | Graphic lines (`polyline`) with the default style are dashed |
| `<= 20230121` | [Images](#images-in-schematics) have a scale for 300 pixels per inch. [Arcs](#graphics-in-symbols) can be wrong |
| `< 20240529` (symbols), `< 20240620` (schematics) | A bare token may have a vertical bar in it |
| `< 20250318` | `~` is empty: in fields, texts, pin names, and pin numbers |
| `< 20250827` | Finds [second body styles](#symbol) by looking at the units |
| `< 20260306` | Inverts `in_bom` in [variants](#variants) |
| `< 20260623` | Corrects the scale of images |
| `< 20260826` | Converts the `thickness` of bold text |

Boards and footprints:

| Version | What the reader does |
|---|---|
| `<= 20200119` | Accepts `page` for `paper` |
| `< 20200825` | Reads `(host NAME VERSION)` in place of `generator` |
| `< 20200826` | A footprint without attributes is `through_hole` |
| `< 20200922` | A layer has only one name, which is also the one that the user gave it |
| `< 20210606` | Converts overbars |
| `< 20210824` | Colors in the stackup have no opacity. That of the solder mask is 0.83, and that of others 1 |
| `<= 20210925` | Reads [arcs](#shapes-on-boards) as center, end, and angle |
| `<= 20211014` | In a custom pad with a round anchor, thermal spokes are at 90° and not at 45° |
| `< 20220427` | Removes `Edge.Cuts` and `Margin` from private layers |
| `<= 20220815` | If the keywords of a footprint start with `net tie`, all of its pads are a net tie |
| `< 20230517` | If the board has teardrops, they are from the old settings |
| `< 20230620` | Drops the properties `ki_keywords` and `ki_locked` of footprints. Fields without effects are hidden |
| `< 20230825` | Text boxes have a border if the width of the stroke is not negative |
| `<= 20240201` | 0 means "not set" for margins and clearances of pads and footprints |
| `< 20240706` | A bare token may have a vertical bar in it |
| `< 20250210` | Zone fills can be drawn with a [thick outline](#zones) |
| `< 20250228` | Protections of [vias](#vias) other than tenting are off, and not "as in the setup" |
| `<= 20250926` | `die_delay` is a length |
| `< 20260513` | Refuses copper thieving |
| `< 20260616` | [Items of footprints](#positions-in-footprints) are as they are on the board |
| `< 20260623` | Corrects the scale of images |
| `< 20260826` | Converts the `thickness` of bold text |

## Appendix B: Testing against KiCad

KiCad itself is the only full specification, so test against it. All of this can run without a
window.

### Test data

KiCad's [source repository](https://gitlab.com/kicad/code/kicad) has about 1,400 S-expression files
and hundreds of project files:

| Directory | What it has |
|---|---|
| `demos/` | Complete projects, some of them large |
| `qa/data/eeschema/`, `qa/data/pcbnew/` | Files that once caused errors, in all versions, with many edge cases |
| `qa/data/downgrade/golden/` | The same designs as KiCad 11 saves them for itself, and for KiCad 9 and 10 |
| `qa/data/libraries/` | Symbol and footprint libraries |

These files are under KiCad's license. Do not copy them into your repository if this does not suit
you. Have your tests look for a directory that is given in an environment variable, and skip them if
it is not set.

The [libraries](https://gitlab.com/kicad/libraries) that come with KiCad are good test data too, and
there are many public projects of users in old versions.

### Tests that find the most

1. **Read everything.** Each file that KiCad opens has to load without an unknown element. This
   finds what is missing.
2. **Round trip.** For files in the newest version: read, write, and compare the bytes. To get the
   test files into the newest version, let KiCad convert them:

   ```sh
   kicad-cli sch upgrade --force FILE.kicad_sch
   kicad-cli pcb upgrade --force FILE.kicad_pcb
   kicad-cli sym upgrade --force FILE.kicad_sym
   kicad-cli fp upgrade --force DIRECTORY.pretty
   ```

   These write to the file itself, so work on a copy.
3. **Old versions.** Read an old file with your reader, and write it in the newest version. Let
   KiCad convert the same file. The two results should be the same. This tests all migrations.
4. **KiCad reads what you write.** Change something with your program, and run KiCad's
   `upgrade --force` on the result. It fails on the first error.
5. **Meaning, not only syntax.** Compare what `kicad-cli` makes of a design with your own result:
   `sch export netlist` for references and connections, `sch export bom` for fields and variants,
   and `sch export svg` and `pcb export svg` for geometry.
6. **Damaged files.** Cut files off at random places and change random bytes. Your reader may refuse
   them, but must not crash, hang, or use all memory.

### What to know about `kicad-cli`

- It uses the user's settings and global library tables. Set `KICAD_CONFIG_HOME` to an empty
  directory to get the same results everywhere.
- When a schematic or board does not load, it often only says so, without the reason. To find the
  cause, remove half of the file, and repeat.
- It writes `.kicad_prl` files and lock files next to the files that it opens. Give it a copy.
- On macOS, running the one in `/Applications/KiCad.app` shows an icon in the Dock each time. This
  can be avoided with a copy of the application's `Info.plist` that has `LSUIElement` set.
- Nightly builds change formats without notice. Write down which build your tests ran against.

> **Quirk:** Differences of the last digit in a converted file are often from KiCad 9 and older,
> which computed with floats in places. Compare with the newest version before you look for an error
> in your own code.
