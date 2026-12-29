# The scene format

This document describes how Cirtoverria sends drawings to viewers: the bytes of a **scene**, which
is a whole drawing, and of a **scene change**, which turns one scene into the next. It has enough
detail to write an encoder, a decoder, or a viewer in any language without looking at our code.

What is easy to get wrong is marked like this:

> **Pitfall:** Something that works in a simple test and fails later.

## Contents

1. [About this document](#1-about-this-document)
2. [Overview](#2-overview)
3. [What is in a scene](#3-what-is-in-a-scene)
4. [How a scene is drawn](#4-how-a-scene-is-drawn)
5. [Building blocks](#5-building-blocks)
6. [The bytes of a scene](#6-the-bytes-of-a-scene)
7. [Scene changes](#7-scene-changes)
8. [Bad input and limits](#8-bad-input-and-limits)
9. [What scenes of KiCad projects have](#9-what-scenes-of-kicad-projects-have)
10. [Advice for implementations](#10-advice-for-implementations)
11. [Appendix A: Two small examples](#appendix-a-two-small-examples)
12. [Appendix B: Test data](#appendix-b-test-data)

## 1. About this document

### Which version it describes

Version **3** of the format, as of December 2026. Scenes and changes share this number. It is one
byte near the start of both, and goes up with every change to the bytes, however small. There is no
compatibility between versions: a decoder for version 3 must refuse all others.

### What it does not cover

- **How scenes get to a viewer.** How to ask for a scene, and which change belongs to which scene,
  is up to what carries them. For our server, that is described in
  [The viewer protocol](protocol.md).
- **How KiCad files become scenes.** [Section 9](#9-what-scenes-of-kicad-projects-have) only says
  what a viewer can expect to find.

### How to read it

- **Must** is what the other side relies on.
- **Should** is advice with a reason.
- **Our server** and **our viewer** are the ones that this format was made for. What they do is one
  way to do it.

Bytes are in hexadecimal, as in `90 4e`. Bit 0 is the lowest bit of a byte.

## 2. Overview

A scene is a picture made of simple shapes: lines, polygons, circles, arcs, and images. It has no
symbols, footprints, or nets. Text is there as the lines that its letters are made of. So a viewer
needs to know nothing about KiCad, and every viewer shows the same thing.

Two things make it more than a picture:

- Shapes are on **layers**, which can be hidden or given another color.
- Shapes belong to **items**, each with an ID. That is how a viewer can tell what the user clicked,
  and how a change can say what is different.

```
scene
├── units per millimeter
├── layers       name, color                        from back to front
├── images       files such as PNG                  shown by shapes
└── items        ID, parent, faded
    └── shapes   layer, stroke, fill, geometry
```

A change is made for one scene and gives one other. It has all that is new, and only counts what
stays the same.

Both are binary, with small numbers in few bytes. They are still worth compressing with something
ordinary such as gzip: a board of 1.8 MB becomes 0.5 MB, and a sheet of 163 kB becomes 33 kB. That
is not part of the format.

## 3. What is in a scene

### Scene

| Part | Type | Meaning |
|---|---|---|
| units per millimeter | `u32` | How many units of length make a millimeter. All coordinates, widths, radii, and dashes are in these units |
| layers | list of [layers](#layer) | From the one at the back to the one in front |
| images | list of [images](#image) | Pictures. Each can be shown by any number of shapes, or by none |
| items | list of [items](#item) | What the drawing consists of. The order matters: see [section 4](#4-how-a-scene-is-drawn) |

`u32` is a whole number from 0 to 2³² − 1, `i32` one from −2³¹ to 2³¹ − 1, and `u8` one from 0 to
255.

> **Pitfall:** The units per millimeter can be 0 in a scene that nobody filled in. Do not divide by
> it without looking.

### Layer

| Part | Type | Meaning |
|---|---|---|
| name | text | For the user. It can be anything, including empty |
| color | [color](#color) | The color of all shapes on it that have none of their own |

Shapes refer to a layer by its index in the list, from 0.

Names do not have to be unique. An index is only valid in its own scene, as a change can bring other
layers. To remember which layers are hidden, use their names, and treat layers with the same name as
one.

### Image

| Part | Type | Meaning |
|---|---|---|
| media type | text | The kind of file, such as `image/png` |
| width | `u32` | How many pixels it is wide |
| height | `u32` | How many pixels it is high |
| data | bytes | The file, unchanged |

The width and height are those that the file gives. They are here so that a viewer can decide not to
decode an image that would take too much memory. They have nothing to do with how large it is shown.

### Item

| Part | Type | Meaning |
|---|---|---|
| ID | 16 bytes | Names the item |
| parent | 16 bytes, or none | The ID of the item that this is part of, such as the symbol of a pin |
| faded | yes or no | Whether it is drawn [halfway to the background](#faded-items) |
| shapes | list of [shapes](#shape) | What it looks like. This can be empty |

An ID is usually a UUID, with its 16 bytes in the order in which they are written. The UUID
`01a2b9a9-e83c-7ebe-b398-823c108db7b2` is `01 a2 b9 a9 e8 3c 7e be b3 98 82 3c 10 8d b7 b2`. It can
be of any version.

The ID of 16 zeros is for what cannot be selected, such as a frame around the page. Any number of
items can have it.

An item with a parent moves with it, and is selected as part of it.

> **Pitfall:** The parent does not have to be in the scene. If it has no shapes of its own, it is
> left out, and only its parts are there. In our server's scenes of boards, that is so for every
> footprint. Group items by parent ID, and do not rely on finding the parent.

> **Pitfall:** The format does not promise that IDs are unique, or that the parts of an item come
> right after it. Do not refuse such scenes, and do not lose items when putting them in a map.

### Shape

| Part | Type | Meaning |
|---|---|---|
| layer | `u32` | Index of its layer |
| stroke | [stroke](#stroke), or none | How its outline is drawn |
| fill | paint, or none | How its inside is filled |
| geometry | one of six kinds | The shape itself |

A **paint** is either "that of the layer" or a color of its own.

A shape can have both a stroke and a fill, only one of them, or neither. With neither, it is
invisible, unless it is an image.

### Geometry

| Kind | Parts | Meaning |
|---|---|---|
| polyline | list of points | Connected lines, from each point to the next |
| closed polyline | list of points | The same, with another line from the last point to the first |
| lines | list of lists of points | Several separate polylines that look the same, such as the strokes of a text |
| circle | center: point; radius: `u32` | A circle |
| arc | start, middle, end: points | The part of a circle that goes from the start through the middle point to the end. See [Arcs](#arcs) |
| image | index: `u32`; opacity: `u8`; three corners: points | A picture. See [Images](#images) |

A **point** is x and y, both `i32`. **x goes to the right, and y goes down.**

The first point of a closed polyline is not repeated at the end. Lists of points can be empty, or
have a single point.

### Stroke

| Part | Type | Meaning |
|---|---|---|
| width | `u32` | How wide the line is. 0 is the thinnest line that can be seen, at any zoom |
| paint | paint | Its color |
| dashes | list of `u32` | Lengths of dashes and gaps in turn, starting with a dash. Empty for a solid line |

### Color

Red, green, blue, and opacity, each a `u8`. An opacity of 0 is invisible, and 255 is opaque. Red,
green, and blue are sRGB, as in `#rrggbb` on the web, and are not multiplied with the opacity.

## 4. How a scene is drawn

### Order

Layers come first, then the order of items, then that of the shapes in each:

```
for each layer, from the first to the last:
    for each item, from the first to the last:
        for each shape of the item, from the first to the last:
            if the shape is on this layer:
                draw its fill, then its stroke
```

What is drawn later covers what is there already, mixed with it by its opacity.

> **Pitfall:** Drawing one item after the other gives a picture that is almost right. One item often
> has shapes on several layers, and another item can belong between them.

### Colors and background

A shape uses the color of its layer, unless it has its own. A viewer may use other colors for the
layers, to suit its background or its user. Colors that shapes have of their own were chosen by
somebody, and should stay.

The scene does not say which background it is for, or how large the page is. In our server's scenes,
the colors of schematics are for a light background, and those of boards for a dark one.

### Strokes

- The line is as wide on one side of the shape's outline as on the other.
- All ends and corners are round.
- A polyline whose points are all in the same place is a dot, as wide as the stroke. So is a circle
  with radius 0. A polyline without points is nothing.
- Lines of width 0 should be one pixel wide. Other lines that would be thinner than a pixel should
  still be seen.

If the color is partly transparent, a line should not be darker where its parts meet.

### Dashes

- The list repeats along the line. With an odd number of lengths, what is a dash the first time is a
  gap the next. `[4]` means the same as `[4, 4]`.
- Lengths are measured along the middle of the line, between the centers of the round ends. So a
  dash looks longer than its length by the width of the line, and a gap looks shorter by as much. A
  dash of length 0 is a dot.
- The dashes go on around corners. In `lines`, they start again with each polyline.
- They start at the first point of a polyline, at the start of an arc, and at the rightmost point of
  a circle, from where they go clockwise.
- If all lengths are 0, or the line has width 0, it is solid.

> **Pitfall:** A line can have millions of dashes, since a length of 1 is allowed. Draw it solid if
> there are too many to see.

### Fills

- Polylines are filled up to the line from the last point to the first, closed or not.
- Arcs are filled up to the line between their ends.
- `lines` have no inside. Ignore their fill.
- Where an outline crosses itself, the nonzero winding rule says what is inside: a place that the
  outline goes around, no matter how often or in which direction. Encoders should avoid such
  outlines, as few viewers get all of them right.
- There are no holes as such. An area with a hole is one outline that goes in to the hole along a
  line, around it in the opposite direction, and back out along the same line. A stroke on the same
  shape would show that line.

### Arcs

An arc is given by three points on it, with whole coordinates, so its circle has to be worked out.
Let *b* be the middle point minus the start, and *c* the end minus the start:

```
turn = b.x * c.y - b.y * c.x

if turn = 0: the points are on one line. Draw the lines from start to middle to end.

B = b.x² + b.y²
C = c.x² + c.y²
center.x = start.x + (c.y * B - b.y * C) / (2 * turn)
center.y = start.y + (b.x * C - c.x * B) / (2 * turn)
radius   = distance from the center to the start

dot   = b.x * (b.x - c.x) + b.y * (b.y - c.y)
sweep = 2 * atan2(|turn|, -dot)
```

`sweep` is the angle from the start to the end, between 0 and 360 degrees. The arc goes
**clockwise**, as seen on the screen, if `turn` is positive, and counterclockwise if it is negative.

| Start | Middle | End | Center | Radius | Sweep |
|---|---|---|---|---|---|
| 50, 0 | 30, 40 | 0, 50 | 0, 0 | 50 | 90° clockwise |
| 50, 0 | 0, −50 | 0, 50 | 0, 0 | 50 | 270° counterclockwise |
| 0, 0 | 1, 1 | 2, 2 | | | On one line |

A whole circle cannot be an arc, as its start and end would be the same. It is a `circle`.

> **Pitfall:** These products need more than 64 bits. `turn` can have 66, and what is divided by it
> about 100. With 64-bit floating point numbers, an arc that is almost straight can get the wrong
> sign and go the long way around. Work out `turn` and `dot` exactly, and only then use floating
> point.

> **Pitfall:** The center can be billions of units away, and the arc itself can reach farther than
> an `i32`. Do not store either as one.

### Images

The three corners are where the **top left**, **top right**, and **bottom left** corners of the
picture go. The fourth is top right + bottom left − top left. The picture is stretched to that
parallelogram, whatever its own proportions. So corners can turn it, mirror it, and skew it.

The opacity of the shape applies to the whole picture, on top of any transparency in the file. An
image has no use for a stroke or a fill. Ignore them.

If the file cannot be decoded, leave the image out and draw the rest.

### Faded items

What is faded is drawn halfway to the background, such as a part that is not to be fitted. For
strokes and fills, take the mean of the color and the background's color for each of red, green, and
blue. The opacity stays the same, so that a faded shape still hides what is behind it. Images are
drawn with half their opacity.

## 5. Building blocks

Everything is made of whole bytes, one after the other, without padding or alignment.

### Numbers

Every number that is called `u32` here is stored with **variable length**: seven bits in each byte,
the lowest first. Bit 7 is set in all bytes but the last.

| Number | Bytes |
|---|---|
| 0 | `00` |
| 1 | `01` |
| 127 | `7f` |
| 128 | `80 01` |
| 300 | `ac 02` |
| 10,000 | `90 4e` |
| 1,000,000 | `c0 84 3d` |
| 4,294,967,295 | `ff ff ff ff 0f` |

```
read number:
    value = 0
    for shift in 0, 7, 14, 21, 28:
        byte = next byte
        value = value + (byte AND 0x7f) * 2^shift
        if byte < 0x80:
            if value ≥ 2^32: error
            return value
    error
```

Encoders must use as few bytes as possible. Then equal scenes have equal bytes. Decoders do not have
to check this, and ours do not: they read `80 00` as 0.

> **Pitfall:** With five bytes, there are 35 bits. In languages whose bitwise operators work with 32
> bits, such as JavaScript, the highest are lost without an error, or make the number negative.

### Bytes

Three things are single bytes instead, with all eight bits: flags, the parts of a color, and the
opacity of an image.

### Text and lists

- **Bytes with a length:** a number, and then as many bytes.
- **Text:** the same, with the text in UTF-8. The length is in bytes, not characters. Invalid UTF-8
  is an error. There is no terminator, and a byte order mark is part of the text.
- **List:** a number, and then as many elements.

### Colors

Four bytes: red, green, blue, opacity.

### Points

A point is stored as its distance from the point before it: first across, then down.

1. **The point before it** is the last one that was stored in the **same item**, whichever shape it
   was in. At the start of each item, it is 0, 0.
2. The distance is the new coordinate minus the old one, as a 32-bit number that wraps around. So it
   always fits an `i32`.
3. The distance *d* is made a `u32` that keeps small distances small, whatever their sign, and is
   stored as a number.

| Distance | 0 | −1 | 1 | −2 | 2 | 2³¹ − 1 | −2³¹ |
|---|---|---|---|---|---|---|---|
| Stored | 0 | 1 | 2 | 3 | 4 | 2³² − 2 | 2³² − 1 |

```
encode:  stored = 2 * d          if d ≥ 0
         stored = -2 * d - 1     if d < 0

decode:  d = stored / 2          if stored is even
         d = -(stored + 1) / 2   if stored is odd
         x = x + d, wrapping around to an i32
```

> **Pitfall:** Only points count for this. A circle's radius does not move anything: the next point
> is measured from the center. After an arc, it is measured from its end, and after an image, from
> its bottom left corner.

> **Pitfall:** The last point is kept from shape to shape, but not from item to item. A decoder that
> starts again for each shape, or never, works for the first shape of the first item.

> **Pitfall:** From −2³¹ to 2³¹ − 1 is a distance of 2³² − 1, which wraps around to −1. Adding with
> 64 bits gives a coordinate that is off by 2³².

## 6. The bytes of a scene

The tables below list everything in the order in which it is stored.

### The whole scene

| Part | Stored as |
|---|---|
| magic | `4b 53 43 4e`, which is `KSCN` in ASCII |
| version | One byte: `03` |
| units per millimeter | Number |
| layers | List of layers |
| images | List of images |
| items | List of items |

Nothing may follow.

### A layer in bytes

| Part | Stored as |
|---|---|
| name | Text |
| color | Color |

### An image in bytes

| Part | Stored as |
|---|---|
| media type | Text |
| width | Number |
| height | Number |
| data | Bytes with a length |

### An item in bytes

| Part | Stored as | Only if |
|---|---|---|
| ID | 16 bytes | |
| flags | One byte: bit 0 if it has a parent, bit 1 if it is faded. The others must be 0 | |
| parent | 16 bytes | Bit 0 is set |
| shapes | List of shapes | |

### A shape in bytes

| Part | Stored as | Only if |
|---|---|---|
| flags | One byte, see below | |
| layer | Number | |
| stroke width | Number | Bit 3 is set |
| stroke color | Color | Bit 4 is set |
| dashes | List of numbers | Bit 5 is set |
| fill color | Color | Bit 7 is set |
| geometry | See below | |

| Bits of the flags | Meaning |
|---|---|
| 0 to 2 | The kind of geometry, from 0 to 5 |
| 3 | It has a stroke |
| 4 | The stroke has its own color. If not, it has that of the layer |
| 5 | The stroke has dashes. If not, it is solid |
| 6 | It has a fill |
| 7 | The fill has its own color. If not, it has that of the layer |

Bits 4 and 5 must not be set without bit 3, and bit 7 must not be set without bit 6. Encoders must
not set bit 5 for an empty list of dashes.

> **Pitfall:** A fill in the layer's color has no bytes of its own. Only bit 6 says that it is
> there.

### Geometry in bytes

| Kind | Name | Stored as |
|---|---|---|
| 0 | polyline | List of points |
| 1 | closed polyline | List of points |
| 2 | lines | List of lists of points |
| 3 | circle | Center: point. Radius: number |
| 4 | arc | Start, middle, end: three points, without a count |
| 5 | image | Index of the image: number. Opacity: one byte. Top left, top right, bottom left: three points, without a count |
| 6, 7 | | Not used, and an error |

## 7. Scene changes

### What is in a change

| Part | Meaning |
|---|---|
| units per millimeter | Those of the new scene |
| layers | All layers of the new scene, even if they are the same |
| images | One entry for each image of the new scene: either the index of the image in the **old** scene that it is the same as, or a new image |
| item changes | What to do to the list of items, from front to back |

An item change has three parts:

| Part | Type | Meaning |
|---|---|---|
| kept | `u32` | How many items to keep, counted from where the item change before this one ended |
| removed | `u32` | How many of the items after those to leave out |
| added | list of items | The items to put in their place |

All items after the last item change stay. If there are none, all items stay.

An item that is different in any way is removed and added again, as a whole and with the same ID. So
is one that is now at another place in the order.

### The bytes of a change

| Part | Stored as |
|---|---|
| magic | `4b 53 43 43`, which is `KSCC` in ASCII |
| version | One byte: `03` |
| units per millimeter | Number |
| layers | List of layers |
| images | List of image sources |
| item changes | List of item changes |

An image source is one of these:

| First byte | What follows | Meaning |
|---|---|---|
| `00` | Number | The image of the old scene with this index |
| `01` | Image | A new image |

An item change:

| Part | Stored as |
|---|---|
| kept | Number |
| removed | Number |
| added | List of items |

Layers, images, and items are stored as in a scene. For the points of each added item, the point
before the first is 0, 0, as always. Nothing may follow the last item change.

### Applying a change

```
new images = []
for each image source:
    if it is an index:
        if the old scene has no such image: mismatch
        append that image of the old scene to new images
    else:
        append the new image

new items = []
at = 0
for each item change:
    if at + kept + removed > number of old items: mismatch
    append the old items from at up to at + kept to new items
    at = at + kept + removed
    append added to new items
append the old items from at to the end to new items

for each shape in new items:
    if it is on a layer that the change does not have:       mismatch
    if it shows an image that is not in new images:          mismatch

the new scene has the units and layers of the change, new images, and new items
```

On a mismatch, or if the change cannot be decoded, the old scene must stay as it is. Get the whole
scene again.

> **Pitfall:** Items that stay are not rewritten. The layer and image indices in their shapes now
> refer to the **new** lists. So look up colors and images again for all items, not only for the
> added ones.

> **Pitfall:** An item that only moved is both removed and added. If a viewer forgets the selection
> when an item is removed, it loses it with every edit. Compare the IDs once the whole change is
> applied.

> **Pitfall:** `kept` and `removed` can each be up to 2³² − 1. Add them with 64 bits.

> **Pitfall:** A change does not say which scene it is for. If it is applied to the wrong one, this
> can be a mismatch, but it can also seem to work and give a wrong drawing. Whatever carries changes
> has to number the scenes.

### Making a change

Any change that turns the old scene into the new one is correct. In order of effort:

1. **Replace everything:** one item change with `kept` 0, `removed` all old items, and all new items
   added. This is always correct, but no smaller than sending the whole scene.
2. **Set aside what is the same at both ends.** Count the items that are equal at the start, and
   then those at the end. Everything between is one item change. As most edits are to one place,
   this is often as good as it gets.
3. **Find the longest list of items that are in both scenes in the same order**, and keep those.
   This is what our server does, for what is left after step 2.

An item is the same only if everything in it is: ID, parent, faded, and all shapes with their layer
and image indices. Comparing its bytes is enough.

> **Pitfall:** If a layer or image gets another index, all items that use it are different, and have
> to be sent. Keep the order of layers and images as stable as possible.

If nothing is different, send no change at all. A change without item changes is valid, though: it
is what a new color for a layer looks like.

If a change is not much smaller than the new scene, it is better to send that.

## 8. Bad input and limits

### Errors

A decoder must refuse bytes that break one of these rules, as nothing after that place can be
trusted:

| Rule | Where |
|---|---|
| The first four bytes are the magic | Scene, change |
| The version is 3 | Scene, change |
| The bytes do not end early | Everywhere |
| Nothing follows the end | Scene, change |
| A number has at most five bytes and is less than 2³² | Everywhere |
| Text is valid UTF-8 | Layer, image |
| Bits 2 to 7 of the flags are 0 | Item |
| No stroke color or dashes without a stroke | Shape |
| No fill color without a fill | Shape |
| The kind of geometry is 0 to 5 | Shape |
| The layer exists | Shape. In a change, among the change's layers |
| The image exists | Image shape. In a change, among the change's images |
| The first byte is 0 or 1 | Image source |

These are **not** errors. Decoders must accept them:

- Lists of any kind that are empty, including lists of points and items without shapes.
- Layers and images that nothing uses, and layers with the same name.
- Images of size 0, and data that is not an image.
- A stroke or fill on an image, and a fill on `lines`.
- Items with the same ID, a parent that is not in the scene, and an item that is its own parent.
- An item change that keeps, removes, and adds nothing.

### Memory

There is no largest scene. A decoder that reads bytes from somebody it does not trust has to limit
their size itself.

> **Pitfall:** A count can be a lie. Eleven bytes can claim to have four billion layers. Do not set
> memory aside for a list before its elements were read, or only for as many as could still fit in
> the bytes that are left. An element takes at least this many bytes:

| Element | Fewest bytes |
|---|---|
| Layer | 5 |
| Image | 4 |
| Item | 18 |
| Shape | 3 |
| Polyline in `lines` | 1 |
| Point | 2 |
| Dash | 1 |
| Image source | 2 |
| Item change | 3 |

A decoded scene can take much more memory than its bytes. In our decoder, that can be a hundred
times as much for bytes that were made for it.

Images need a limit too, as a small file can have billions of pixels. Look at the width and height
before decoding one, and do not rely on the file having the same. Our viewer stops at 2²⁶ pixels for
all images of a scene together, and draws the rest of the scene without the others.

### Security

Names of layers and media types come from whoever made the drawing. Escape them before putting them
in HTML. Image files can be malicious: only decode the media types that you need, with a decoder
that is meant for untrusted files.

## 9. What scenes of KiCad projects have

This is what our server puts in scenes today. It is not part of the format, and can change without a
new version. A viewer should draw any scene, and use this only for extras.

| | Schematic sheets | Boards |
|---|---|---|
| Units per millimeter | 10,000 | 1,000,000 |
| Largest coordinate | About 214 m | About 2.1 m |
| Colors are for | A light background | A dark background |
| Layers | Always the same 31 | Those of the board, and some more |
| Images | PNG, JPEG, GIF, BMP | None yet |
| Faded items | Symbols and sheets that are not to be fitted | None yet |

Neither has the frame of the page or its title block yet. A drawing whose file cannot be read has no
items, and may have no layers either.

### Items

- The ID is the UUID that the item has in the KiCad file. What has none there gets one that is made
  up. That can be another one after the file has changed.
- Items without anything to see are left out.
- There is one level of parents. These have a parent:

| Item | Parent |
|---|---|
| Pin or field of a symbol | The symbol |
| Pin or field of a sheet box | The sheet box |
| Field of a label | The label |
| Cell of a table on a schematic | The table |
| Cross over what is not to be fitted | The symbol or sheet box |
| Everything in a footprint: pads, graphics, fields, zones | The footprint, which is not in the scene itself |

### Layers of schematics

From back to front:

| Index | Name | Index | Name | Index | Name |
|---|---|---|---|---|---|
| 0 | Sheet fill | 11 | Wire | 22 | Rule area |
| 1 | Shape fill | 12 | Graphic | 23 | Directive label |
| 2 | Symbol fill | 13 | Sheet field | 24 | Sheet reference |
| 3 | Image | 14 | Sheet pin | 25 | Pin name |
| 4 | Shape fill in outline color | 15 | Sheet name | 26 | Pin number |
| 5 | Rule area fill | 16 | Sheet file | 27 | Field |
| 6 | Sheet | 17 | Local label | 28 | Value |
| 7 | Symbol fill in outline color | 18 | Global label | 29 | Reference |
| 8 | Symbol outline | 19 | Hierarchical label | 30 | Not fitted |
| 9 | Pin | 20 | No connection | | |
| 10 | Bus | 21 | Junction | | |

### Layers of boards

From back to front, and only those that the board has:

1. The back: fabrication, courtyard, silkscreen, paste, adhesive, and mask.
2. Copper, from the back to the front. Each copper layer is two layers here: first the fills of its
   zones, partly transparent and with ` zones` after the name, and then everything else on it.
3. The front: mask, adhesive, paste, silkscreen, courtyard, and fabrication.
4. `Via holes`, `Plated holes`, and `Holes`, which are always there.
5. Layers that users added, and then those that belong to neither side, with the edge of the board
   in front of everything.

Layers have the names that the user gave them, such as `Top` in place of `F.Cu`. Do not look for
KiCad's names. As users can choose any name, two layers can have the same.

## 10. Advice for implementations

**For a decoder:**

- Keep the last point in the decoder's state, and set it to 0, 0 at the start of each item.
- Check layer and image indices while decoding. Then drawing code does not have to.
- Test it with [the data below](#appendix-b-test-data), and with each of these scenes cut off after
  every byte. All of those must be errors.
- Then change each byte to each of the 256 values. The result can be a scene or an error, but not a
  crash.

**For an encoder:**

- After encoding, decode and compare. After making a change, apply it and compare with the new
  scene, byte for byte. This works because each scene has only one encoding.
- Put things in an order that does not change by chance, such as that of the file. An order from a
  hash table makes changes as large as scenes.

**For a viewer:**

- Prepare what the graphics hardware needs once for each layer, in the order of
  [section 4](#4-how-a-scene-is-drawn). Then hiding a layer is only leaving it out.
- A 32-bit floating point number has 24 bits, and a coordinate has 32. The largest coordinates would
  be rounded to multiples of 128 units, and shapes tremble when zoomed in far. Subtract the middle
  of the window with whole numbers first, and use floating point for what is left.
- Keep decoded images from one scene to the next. An image source with an index says that it is
  still the same one.
- To find what is at the pointer, measure the distance to the shapes. Text consists of thin lines
  with much space between them, so take its bounding box instead. If an item has a parent, select
  the parent.
- For the bounding box of a stroke, add half its width on each side. For an arc, add those of the
  rightmost, lowest, leftmost, and topmost points of its circle that are on it.

## Appendix A: Two small examples

### A scene

One green wire on a sheet, 0.1524 mm wide, from (1 mm, 2 mm) to (3.54 mm, 2 mm). This is all of it,
53 bytes:

```
4b 53 43 4e                                      KSCN
03                                               version 3
90 4e                                            10,000 units per millimeter
01                                               1 layer
   05 57 69 72 65 73                             "Wires", 5 bytes
   00 96 00 ff                                   red 0, green 150, blue 0, opaque
00                                               no images
01                                               1 item
   01 a2 b9 a9 e8 3c 7e be b3 98 82 3c 10 8d b7 b2    ID
   00                                            no parent, not faded
   01                                            1 shape
      08                                         polyline, with a stroke in the layer's color
      00                                         layer 0
      f4 0b                                      width 1,524
      02                                         2 points
         a0 9c 01                                x: +10,000, stored as 20,000
         c0 b8 02                                y: +20,000, stored as 40,000
         f0 8c 03                                x: +25,400, stored as 50,800
         00                                      y: +0
```

### A change

The right end of the wire moves to 6.08 mm. The wire is removed and added again, in 56 bytes:

```
4b 53 43 43                                      KSCC
03                                               version 3
90 4e                                            10,000 units per millimeter
01                                               1 layer, the same as before
   05 57 69 72 65 73
   00 96 00 ff
00                                               no images
01                                               1 item change
   00                                            keep none
   01                                            remove 1
   01                                            add 1
      01 a2 b9 a9 e8 3c 7e be b3 98 82 3c 10 8d b7 b2    the same ID
      00
      01
         08
         00
         f4 0b
         02
            a0 9c 01
            c0 b8 02
            e0 99 06                             x: +50,800, stored as 101,600
            00
```

## Appendix B: Test data

These two scenes and the change between them have every kind of shape, every flag, and the largest
and smallest numbers. They are not meant to look like anything. Our encoder gives exactly these
bytes, and our decoders are tested with them. Whitespace is only for reading.

### The old scene

```
4b 53 43 4e 03 90 4e 02 07 47 72 c3 b6 c3 9f 65 01 02 03 ff 05 57 69 72 65 73 00 96 00 c8 02 09
69 6d 61 67 65 2f 70 6e 67 01 c8 01 03 01 02 03 09 69 6d 61 67 65 2f 70 6e 67 ff ff ff ff 0f 00
02 00 ff 04 01 01 01 01 01 01 01 01 01 01 01 01 01 01 01 01 00 03 08 01 f4 0b 02 ff ff ff ff 0f
fe ff ff ff 0f 01 02 f9 01 ac 02 ff 00 01 80 02 0a ff ff ff ff 0f ff 00 01 80 03 fd ff ff ff 0f
ff ff ff ff 0f 14 00 00 14 39 01 ac 02 ff 00 01 80 02 0a ff ff ff ff 0f 00 02 02 02 02 02 02 02
02 02 02 02 02 02 02 02 02 03 01 01 01 01 01 01 01 01 01 01 01 01 01 01 01 01 04 43 00 80 01 7f
ff ff ff ff 0f 0a 01 f4 0b 03 02 7d 84 01 04 04 00 01 04 04 0c 01 f4 0b 07 0b 01 02 01 01 05 01
01 4d fd ff ff ff 0f ff ff ff ff 0f 01 01 f7 ff ff ff 0f f5 ff ff ff 0f 03 03 03 03 03 03 03 03
03 03 03 03 03 03 03 03 00 00 04 04 04 04 04 04 04 04 04 04 04 04 04 04 04 04 00 00
```

What it has:

- 10,000 units per millimeter.
- Layers: 0 is `Größe`, color 1, 2, 3, 255. 1 is `Wires`, color 0, 150, 0, 200.
- Images, both `image/png`: 0 is 1 × 200 pixels with the data `01 02 03`. 1 is 4,294,967,295 × 0
  pixels with the data `00 ff`.
- Four items. Their IDs are 16 times the byte `01`, `02`, `03`, and `04`.

*Red* is the color 255, 0, 1, 128. *Solid* is a stroke of width 1,524 in the layer's color. *Dashed*
is a stroke of width 300 in red with the dashes 10 and 4,294,967,295.

| Item | Parent | Faded | Layer | Stroke | Fill | Geometry |
|---|---|---|---|---|---|---|
| 01 | none | no | 1 | solid | none | Polyline (−2³¹, 2³¹ − 1), (2³¹ − 1, −2³¹) |
| | | | 1 | dashed | red | Closed polyline (0, 0), (10, 0), (10, 10) |
| | | | 1 | dashed | none | Closed polyline without points |
| 02 | 01 | yes | 0 | none | layer's | Circle, center (64, −64), radius 4,294,967,295 |
| | | | 1 | solid | none | Lines: (1, 2), (3, 4); a list without points; (5, 6) |
| | | | 1 | solid | none | Arc (1, 0), (0, 1), (−1, 0) |
| | | | 1 | none | none | Image 1, opacity 77, corners (−2³¹, −2³¹), (2³¹ − 1, 2³¹ − 1), (3, 4) |
| 03 | none | no | | | | No shapes |
| 04 | none | no | | | | No shapes |

### The change

```
4b 53 43 43 03 90 4e 02 07 47 72 c3 b6 c3 9f 65 04 05 06 ff 05 57 69 72 65 73 00 96 00 c8 03 00
01 00 00 01 0a 69 6d 61 67 65 2f 6a 70 65 67 07 08 01 09 02 02 01 01 05 05 05 05 05 05 05 05 05
05 05 05 05 05 05 05 00 01 43 00 01 02 07 01 00 01 06 06 06 06 06 06 06 06 06 06 06 06 06 06 06
06 00 00
```

What it has:

- 10,000 units per millimeter.
- Layers: 0 is `Größe`, but its color is now 4, 5, 6, 255. 1 is as before.
- Images: the old image 1, the old image 0, and a new one, `image/jpeg`, 7 × 8 pixels, with the data
  `09`.
- Item changes:
  1. Keep 2, remove 1, and add item 05 without a parent, not faded, with one shape: on layer 0, no
     stroke, a fill in the layer's color, and a circle with center (−1, 1) and radius 7.
  2. Keep 1, remove 0, and add item 06 without shapes.

So the items are now 01, 02, 05, 04, and 06. Item 02 stays, and still shows image 1. But that is now
the one of 1 × 200 pixels.

### The new scene

This is what the change has to give. An encoder that gets the result must write the same bytes:

```
4b 53 43 4e 03 90 4e 02 07 47 72 c3 b6 c3 9f 65 04 05 06 ff 05 57 69 72 65 73 00 96 00 c8 03 09
69 6d 61 67 65 2f 70 6e 67 ff ff ff ff 0f 00 02 00 ff 09 69 6d 61 67 65 2f 70 6e 67 01 c8 01 03
01 02 03 0a 69 6d 61 67 65 2f 6a 70 65 67 07 08 01 09 05 01 01 01 01 01 01 01 01 01 01 01 01 01
01 01 01 00 03 08 01 f4 0b 02 ff ff ff ff 0f fe ff ff ff 0f 01 02 f9 01 ac 02 ff 00 01 80 02 0a
ff ff ff ff 0f ff 00 01 80 03 fd ff ff ff 0f ff ff ff ff 0f 14 00 00 14 39 01 ac 02 ff 00 01 80
02 0a ff ff ff ff 0f 00 02 02 02 02 02 02 02 02 02 02 02 02 02 02 02 02 03 01 01 01 01 01 01 01
01 01 01 01 01 01 01 01 01 04 43 00 80 01 7f ff ff ff ff 0f 0a 01 f4 0b 03 02 7d 84 01 04 04 00
01 04 04 0c 01 f4 0b 07 0b 01 02 01 01 05 01 01 4d fd ff ff ff 0f ff ff ff ff 0f 01 01 f7 ff ff
ff 0f f5 ff ff ff 0f 05 05 05 05 05 05 05 05 05 05 05 05 05 05 05 05 00 01 43 00 01 02 07 04 04
04 04 04 04 04 04 04 04 04 04 04 04 04 04 00 00 06 06 06 06 06 06 06 06 06 06 06 06 06 06 06 06
00 00
```
