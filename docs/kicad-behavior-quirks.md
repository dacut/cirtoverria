# How KiCad's editors behave

This document describes what KiCad's schematic and board editors do on the screen: how the view
moves, what a click selects, what happens to wires when a symbol is dragged, what is drawn in front
of what, and so on. It is for people who write a viewer or an editor of their own and want it to
feel like KiCad, or at least want to know where theirs differs. It assumes no particular language or
toolkit.

What is in the files is described in [KiCad file formats](kicad-file-formats.md). This document is
about everything that the files do not say.

The parts that are easy to get wrong, or that you would not expect, are marked like this:

> **Quirk:** Something that KiCad does differently from what most people would guess.

## Contents

1. [About this document](#1-about-this-document)
2. [The view](#2-the-view)
3. [Mouse, keyboard, and tools](#3-mouse-keyboard-and-tools)
4. [Grids and snapping](#4-grids-and-snapping)
5. [Selecting](#5-selecting)
6. [How schematics are drawn](#6-how-schematics-are-drawn)
7. [Editing schematics](#7-editing-schematics)
8. [How boards are drawn](#8-how-boards-are-drawn)
9. [Editing boards](#9-editing-boards)
10. [Undo, saving, and working between editors](#10-undo-saving-and-working-between-editors)
11. [Advice for a new implementation](#11-advice-for-a-new-implementation)
12. [Appendix A: Default keys](#appendix-a-default-keys)
13. [Appendix B: Numbers in one place](#appendix-b-numbers-in-one-place)

## 1. About this document

### Where it comes from

- **Reading KiCad's source code**, as it was at the end of November 2026, shortly before the release
  of KiCad 11. This describes the behavior in our own words. No code is copied, and names from the
  source are only given where they help to find something, such as names of settings.
- **Writing a web viewer and a schematic editor** that are compatible with KiCad. What was learned
  from that is in [section 11](#11-advice-for-a-new-implementation). You do not need these programs
  to use this document.

**It does not come from trying things out in KiCad's windows.** What the code says should be what
happens, but a toolkit or an operating system can get in between, and we may have misread something.
If a detail matters to you, try it in the version that you care about.

Numbers, default settings, and default keys change between versions more often than behavior does.
Many of them can be changed by the user. Where this document gives a number, it is the default.

### What it leaves out

- The symbol editor, the footprint editor, the drawing sheet editor, the Gerber viewer, and the 3D
  viewer, except where they differ from the main editors in something that is described here.
- How the interactive router finds its way. Only what the user does with it is described.
- Dialogs, panels, and menus, except where they change what the canvas does.
- Design rule checks and electrical rule checks, simulation, and plotting.

### Words

| Word | Meaning here |
|---|---|
| canvas | The part of the window with the drawing in it |
| pointer | Where the operating system has the mouse |
| cursor | KiCad's crosshair, which can be somewhere else, usually on the grid |
| pixel | A pixel on the screen, whatever the zoom |
| warp | To move the user's mouse pointer from the program |
| connectable | Taking part in connections: wires, buses, junctions, labels, pins, and so on |
| connection point | A place where an item can connect, such as the end of a pin |
| mil | A thousandth of an inch, 0.0254 mm |

"Ctrl" is the command key on macOS.

## 2. The view

### Scale

The view has a center and a zoom factor. At factor 1, an inch of the design takes 91 pixels, so a
millimeter takes about 3.6. The 91 is a fixed number and not the resolution of the actual screen, so
factor 1 is not life size.

| Editor | Smallest factor | Largest factor |
|---|---|---|
| Schematic and symbol editors | 0.01 | 100 |
| Board and footprint editors | 0.1 | 50000 |
| Drawing sheet editor | 0.05 | 20 |
| Gerber viewer | 0.02 | 5000 |

The factor matters beyond zooming: the board editor uses it to decide which details to draw (see
[level of detail](#level-of-detail)).

### The mouse wheel

These are the defaults. Each modifier key can be given another job:

| Input | Effect |
|---|---|
| Wheel | Zoom |
| Ctrl + wheel | Pan left and right |
| Shift + wheel | Pan up and down |
| Horizontal wheel, or sideways on a touchpad | Pan left and right |
| Shift + Alt + wheel | Change the number in what is selected, such as `D1` to `D2` |
| Ctrl + Alt + wheel | Change the other number in it, if there is one |

> **Quirk:** Only one modifier key at a time is for the view. With two, the event goes to the
> editing tools instead, and that is how incrementing with the wheel works. An implementation that
> only tests "is Shift held" for panning breaks this.

If a modifier key is not assigned to anything, the wheel pans up and down with it. One step pans by
a part of the visible area, not by a fixed distance: the size of the view times the wheel's rotation
times 0.001. A usual notch has a rotation of 120, so it moves by 12% of the view.

> **Quirk:** Touchpad pinches arrive in many toolkits, and in browsers, as wheel events with Ctrl
> held. With KiCad's defaults, that is horizontal panning. Whoever writes a web viewer has to decide
> between the two.

### How far a zoom step goes

There are two ways to turn wheel events into a zoom factor. Which one is used depends on the setting
"zoom acceleration", which is off by default.

- **Constant:** the view is scaled by `1 + r × s`, and by the inverse in the other direction. `r` is
  the wheel's rotation, but at most one notch. `s` depends on the platform when zoom speed is
  automatic: 0.01 on macOS, 0.002 with GTK 3, and 0.005 on Windows. When it is set by hand, `s` is
  0.001 times the setting.
- **Accelerating:** events in the same direction less than 500 ms apart make the steps bigger. The
  smallest step is a factor of 1.05. Turning the wheel the other way starts again.

> **Quirk:** Some systems merge several notches into one event when the program is busy. If those
> are cut to one notch, zooming gets slower just when the drawing is slow. KiCad applies the step
> once for each notch in an event, up to ten. It does not on macOS, where the number is a distance
> rather than a count of notches.

Zooming with keys or from the menu is different: the factor changes by at least 1.3, and then goes
on to the next entry in a list of presets. At the end of the list, it stays there.

### What stays in place while zooming

"Center and warp cursor on zoom" is **on** by default. Then KiCad centers the view on the place
under the pointer, moves the pointer to the middle of the canvas, and zooms around that. When it is
off, what is under the pointer stays under it, as in most other programs.

> **Quirk:** Moving the user's pointer is not possible in a browser, and on some systems it is not
> allowed (such as some Wayland desktops). There, only zooming around the pointer works. Centering
> the view without moving the pointer as well feels broken, since the next notch centers on
> something else.

### Zoom to fit

- "Zoom to fit" shows the whole page in schematics. In boards, it already shows what is on the board
  rather than the page around it.
- "Zoom to objects" shows only what has been drawn, without the frame of the page. This is the one
  that is useful for a small circuit on a large page.
- There is a margin around it. It is larger in the symbol and footprint editors, so that there is
  room to work around a small item.
- Double-clicking the middle button is zoom to fit, and with Ctrl held, zoom to objects.

After the drawing was fitted to the window, changing the size of the window fits it again. This
stops once the user has zoomed or panned.

### Panning

Dragging with the middle or the right button pans. Both can be set to zoom instead, or to do
nothing.

- While panning with a button held, the pointer goes around: when it reaches one edge of the canvas,
  it is moved to the opposite edge, so that one drag can go on without end. This needs warping, too.
- Dragging to zoom scales by `exp(dy × speed × 0.001)` around the place where the drag began.
- A right click that did not turn into a drag opens the context menu. So the menu can only open when
  the button is released, and not when it is pressed.

Holding Shift with the arrow keys pans by ten steps of the grid.

### Auto-pan

When something is being moved, drawn, or enclosed in a selection box, the view can pan by itself
while the pointer is near the edge of the canvas. **This is off by default** ("automatically pan
while moving object").

- The border in which this happens is a part of the shorter side of the canvas, and at least 2
  pixels.
- The farther the pointer is into the border, the faster it goes.
- It only happens while the canvas has the keyboard focus.
- It is off right after the cursor was moved with the keyboard, or the pointer was warped, until the
  user moves the mouse. Otherwise, the view would run away when a tool puts the pointer near the
  edge.

### Limits

- Positions of the cursor are kept to what the coordinates can hold: 32 bits, with 1 nm steps in
  boards and 100 nm steps in schematics. Tools keep some distance from that, such as 20 mm when
  corners of shapes are edited, so that what they calculate does not overflow.
- Panning stops at the limits of the drawing area.

### Looking at a board from the back

The board editor can flip its view, which mirrors everything left to right. Nothing in the board
changes. A number of things have to take this into account:

- The left arrow key still moves the cursor left on the screen, so to larger *x*.
- The direction of a selection box is what the user sees, not what the coordinates say.
- "Rotate counterclockwise" turns the other way in the board's coordinates, so that it looks right.
- Scroll bars run backwards.
- Most text on the front is now mirrored, as on the real board. Text that is not specific to one
  side, such as on the drawing layers, would be mirrored as well. KiCad draws it so that it can
  still be read, and has to shift it by its own width, since its justification is now on the other
  side.

## 3. Mouse, keyboard, and tools

### Clicks and drags

| Rule | Value |
|---|---|
| Distance before a press becomes a drag | The system's setting, or 8 pixels; measured separately for *x* and *y* |
| On macOS, also a drag | Any movement after the button was held for 300 ms |
| Holding still over several items | Opens the [menu to choose one](#when-it-is-not-clear-what-was-meant) after 500 ms |

- **A click counts where the button was pressed**, not where it was released. The hand often moves a
  few pixels in between.
- If the second press of a double click turns into a drag, it is treated as a new press, and not as
  a double click followed by a drag.
- A drag remembers where it started. Tools use that place, and not where the pointer was when the
  threshold was passed. If you use the latter, things jump by a few pixels, and small items are
  missed altogether.

> **Quirk:** The release of a button can get lost, for example if it happens over another window or
> while a dialog opens. KiCad also checks the actual state of the buttons, and makes up the missing
> event. In a browser, `setPointerCapture` together with handling `pointercancel` does this.

### Tools and the selection

One tool is always running at the bottom: the selection tool. Others, such as the one for drawing
wires, run on top of it. "Go back to the selection tool" means nothing more than to end everything
else.

This has consequences:

- When a tool does not handle an event, it goes on to those below. So most keys still work while
  another tool is active.
- A tool that is active stays active. After one wire, the wire tool waits for the next one.
- Starting the move tool from within another tool comes back to that tool afterwards.
- A tool that is in the middle of something decides for itself what it lets through. Many commands
  that would change the design just beep then.

Some tools need the user to choose something in the design first, such as a reference point for a
copy. While choosing, the usual snapping only works if the grid is shown.

### Escape

Escape is not treated as a key but as "cancel", which each tool handles by itself. It always undoes
only the innermost thing:

1. If a menu or a text field is open, it closes that.
2. If a wire, a shape, or a placement is half done, it drops that, and the tool stays active.
3. If nothing is half done, it ends the tool.
4. If no tool is active, it clears the selection.
5. In a group, it leaves the group.
6. It clears the highlighted net, if the setting for that is on, which is the default.

Each takes one press of its own.

> **Quirk:** Before Escape is handled, a click that is still waiting to see if it becomes a double
> click is delivered. Otherwise the click would arrive after the cancel, and start something new.

### Hotkeys

- The active tool is asked first. If it has a command for the key, and this command is possible now,
  that one runs. Otherwise, the key goes to the commands of the whole editor. So the same key can
  mean different things: `/` changes how wires bend while drawing one.
- Hotkeys start a command where the pointer is. Pressing the hotkey for moving with nothing selected
  moves what is under the pointer.
- **Pressing the hotkey of the active drawing tool again counts as a click.** This way a wire can be
  drawn with one hand on `W` and the other on the mouse.
- While a text field has the focus, keys belong to it, including Ctrl+C, Ctrl+V, and Ctrl+Z.

> **Quirk:** If a command takes long, a key that repeats while it is held piles up events, and the
> command goes on after the key has been released. KiCad drops a repeated key if it comes less than
> 250 ms after the one before and the key is no longer held.

> **Quirk:** Keys that need Shift on some keyboards are a problem, such as `/`, `+`, or `~`. KiCad
> waits for the event with the translated character if Shift is the only modifier. If you only look
> at key codes, these do not work on many layouts. With Alt on macOS, it is the other way around:
> Alt+3 types `£` or `#`, and KiCad has to go back to the key code to see the digit.

### Immediate mode

"First hotkey selects tool" is **off** by default, which means that hotkeys act at once. `W` does
not only choose the wire tool but starts a wire at the cursor. `A` opens the dialog to choose a
symbol right away. A button in the toolbar cannot do this, since the pointer is on the toolbar then.
It waits for the first click.

### The cursor and the keyboard

The arrow keys move the cursor by one step of the grid, and with Ctrl by ten. This also moves the
mouse pointer. Enter is a click and End is a double click, so everything can be drawn without a
mouse.

- If something is selected and the mouse was used last, the first arrow key starts from the
  reference point of the selection, not from the pointer.
- If the cursor leaves the canvas, the view is centered on it.
- In the board editor, moving something with the arrow keys is relative: what is off the grid stays
  off the grid by the same distance.

### Focus

The canvas takes the keyboard focus when the pointer enters it, so that hotkeys work without a
click. It does not if a text field has it, or typing would be interrupted by moving the mouse.

## 4. Grids and snapping

### The grid

The nearest grid point is found by rounding *x* and *y* separately, after subtracting the grid's
origin. The origin is part of the board and can be moved. In schematics, the grid starts at the
page's corner.

The usual grids of the schematic editor are 100, 50, 25, and 10 mil, with 50 mil as the default.

> **Quirk:** Grid sizes have to be rounded to the internal unit, not cut off. Sizes such as 0.254 mm
> are not exact as floating point numbers, so a calculation can end slightly below the whole number,
> and cutting it off loses one unit. Then nothing meets any longer after some steps, although it all
> looks right.

> **Quirk:** Libraries are expected to have pins on the grid relative to the symbol's origin. If
> they are not, putting the origin on the grid does not put the pins there, and wires do not meet
> them. KiCad tests this when a single symbol is moved: if any pin is not a multiple of 25 mil from
> the origin, it does not put the origin on the grid (see [below](#what-a-move-holds-on-to)).

When the grid is changed, the cursor moves to the nearest point of the new one.

### Different grids for different things

In the schematic and symbol editors, the grid depends on **what is being moved**. This is on by
default ("grid overrides"):

| Kind of item | Default grid | On by default |
|---|---|---|
| Symbols, pins, sheets and their pins, labels, no-connects, rule areas | 50 mil | Yes |
| Wires, buses, junctions, bus entries | 50 mil | Yes |
| Text and fields | 10 mil | Yes |
| Shapes, graphic lines, text boxes, images | 25 mil | No |

So with a grid of 10 mil shown on the screen, a symbol still moves in steps of 50 mil. That is on
purpose, as it keeps things connectable. Turning off overrides (Ctrl+Shift+G) uses the visible grid
for everything.

- For a selection of several kinds, the coarsest grid of them applies.
- A group has the coarsest grid of what is in it.

The board editor has the same mechanism with other kinds (footprints and pads, tracks, vias, text,
graphics), but none of them has a grid of its own by default.

### Modifiers

While something is moved or drawn:

- **Shift** turns off snapping to objects.
- **Ctrl** turns off the grid.
- In some tools, Ctrl also turns off the restriction to 45° or 90°.

> **Quirk:** After pasting with Ctrl+V, the user usually still holds Ctrl, and the pasted items
> would not be on the grid. So Ctrl is ignored after a paste until it has been released once.

### What a move holds on to

When a move begins, KiCad looks for a point of the items near the pointer, moves the pointer there,
and puts exactly that point on the grid from then on. That can be the origin of a symbol, the end of
a pin, or a corner of a shape:

- Of origins and corners, it is the nearest.
- A point on an outline only counts if there is nothing else within 50 pixels.
- In a selection with connectable items, only their connection points and origins count. Otherwise,
  a text that happens to be near the pointer would decide where pins end up.
- For symbols, the pins of all units and body styles count, and not only of those that are shown.
- A single sheet, image, or bus entry is held where the pointer is instead. Its corner can be far
  away, even outside of the window. The same goes for a single symbol with pins off the 25 mil grid.

"Warp mouse to anchor of moved object", which is on by default, controls this. When it is off, the
items are held where the pointer is.

The place where the move began is also kept as a point to snap to, separately for *x* and *y*, if it
is closer than the grid. So something off the grid can be moved straight up without shifting
sideways.

### Snapping to objects

- Whether an object is near enough is measured in pixels, so it depends on the zoom. The radius can
  be limited to the visible grid.
- Once snapped, it takes 5 pixels more to get away. Without this, the cursor flickers between two
  places when the hand is not completely still.
- What is being moved is left out, together with its containers. Without that, everything snaps to
  itself.
- Lines from earlier snap points help to line things up: horizontally, vertically, and at angles
  that fit the tool. When the cursor is on such a line, it also snaps to where the line crosses the
  grid.

In boards, more is possible:

- Whether pads and tracks attract the cursor is a setting for each: always, only while routing, or
  never. Graphics can be on or off.
- Snapping looks at the layers of the item or at all layers, which is a setting (Shift+S).
- Only items that can be seen count: on a layer that is shown, on an active layer in [high-contrast
  mode](#high-contrast-mode), and large enough to be drawn at this zoom. An invisible thing that
  attracts the cursor is very confusing.
- Pads offer their center to hold on to, and also corners and middles of edges as places to snap to.
- KiCad 11 adds places that it infers: tangents, perpendiculars, alignment with other items, and
  equal distances.

## 5. Selecting

### Clicking

| Keys held | Effect of a click |
|---|---|
| None | Selects only what is there. On an empty place, it clears the selection |
| Shift | Adds |
| Ctrl | Adds, or removes if it is already selected |
| Ctrl + Shift | Removes |
| Alt | Always shows the menu to choose from (not on Windows, where Alt is used by the system) |

In the board editor, there is a setting for Ctrl+click to highlight a net instead of selecting. It
is off by default.

A right click with nothing selected selects what is under the pointer and opens the context menu for
it. This is a **hover selection**: once the command from the menu is done, or the menu is closed, it
is gone. The same goes for hotkeys with nothing selected. With something selected, both apply to the
selection, wherever the pointer is. There is one exception: in schematics, a right click on another
item that is more than a step of the grid away from the selection's box selects that one instead.

> **Quirk:** This is a real difference, not a detail. After pressing R over a symbol, nothing is
> selected, and pressing R over another one turns the other one. If the first stayed selected, the
> second key press would turn the wrong symbol.

A double click opens the properties of an item, except for sheets (it goes into them) and groups (it
[enters](#groups) them).

### Dragging

What dragging with the left button does is a setting with three values: always draw a selection box,
drag what is selected, or drag anything. The middle one is the default:

- With **nothing selected**, dragging always draws a box, even if it starts on a symbol.
- With **something selected**, dragging moves the selection if the drag begins inside its bounding
  box or within 20 pixels of it. Otherwise, it draws a box.
- With Shift or Ctrl held, dragging always draws a box.

> **Quirk:** So by default, moving a symbol that is not selected takes a click and then a drag.
> People who come from other programs expect to drag it right away. Many users change this setting,
> so support both.

> **Quirk:** It is the bounding box that counts and not the item. A drag that begins on an empty
> place between two selected symbols moves both of them.

### Boxes

| Direction on the screen | What it selects | How it looks |
|---|---|---|
| Left to right | Only what is completely inside | Yellow outline |
| Right to left | Also what it only touches | Blue outline |

- With Shift or Ctrl held, the box adds to the selection. With both, it removes from it.
- When a board is viewed from the back, the directions are those on the screen.
- There is also a free shape (a lasso) instead of the box, inside or touching.
- Items are put in order after a box selection: by *y*, and then by *x*. Commands that go through
  the selection one by one depend on this order.
- The inside is tinted: blue usually, green while adding, and red while removing.
- Holding the pointer near the edge pans the view if auto-pan is on.

Not everything in the box is selected:

- **Schematic:** pins are only selected if there is nothing else in the box, since otherwise each
  symbol would come with its pins. Fields are only selected if their symbol is not.
- **Schematic:** a wire has [ends that can be selected separately](#wires-have-ends).
- **Board:** pads are only selected if there is nothing else in the box.
- **Board:** a group is only selected by a left-to-right box if everything in it is inside.
- Items in a group are never selected by themselves; the group is. Inside a group that was entered,
  only its items can be selected.

### When it is not clear what was meant

Many clicks hit several things: a symbol and its pin, a field, and the wire at the pin. KiCad first
tries to find out which one was meant. If that leaves more than one, it shows a menu with them. The
following is what the user notices of it:

- The menu lists the items with a short description. Pointing at an entry brightens the item in the
  drawing.
- The first nine have the digits 1 to 9 as keys. `A` selects all of them.
- "Show More Choices" (`M`) brings back what was ruled out.
- There are at most 100 entries.
- Holding the button still for 500 ms shows the menu, whether it is clear or not. This does not
  happen if several items are selected already, or when another tool is active.

> **Quirk:** When the button is released after the menu was opened this way, that must not count as
> a click. It would close the menu, or choose something in it.

The rules for finding out what was meant are different for schematics and boards. They are worth
imitating: without them, the menu comes up all the time.

#### In schematics

1. Collect everything within reach of the pointer. The reach is a few pixels, or half the diagonal
   of the grid if that is more.
2. Leave out what cannot be selected: what the selection filter excludes, hidden pins and fields
   unless they are shown, and items that belong to a group that was not entered.
3. If some items were hit exactly, forget those that are only near. Lines are thin, so 6 pixels next
   to one still count as exact.
4. If a pin or a junction was hit exactly, that is it.
5. Of the rest, take the one closest to the pointer. A filled shape is never the closest, since one
   is always inside it. If a part and its parent are equally close, take the part, such as a field
   before its symbol.
6. Keep others only if they reach into the middle of the closest one: the box around it with half
   its size. The rest goes to "more choices".
7. If one is left, select it. Otherwise, show the menu.

#### In boards

There can be dozens of things under the pointer, so there are more rules:

1. Collect everything within reach, which is at most 5 pixels, on layers that are shown.
2. Leave out what [cannot be selected](#what-cannot-be-selected).
3. If a silkscreen layer is active, prefer things on the silkscreen layers. If a courtyard layer is
   active in high-contrast mode, prefer footprints.
4. Forget everything that is more than a pixel farther away than the closest one. Text gets a bonus
   of half the reach, since it is hard to hit. The edge of a zone counts as hit within half the
   reach.
5. Footprints that are larger than the visible part of the board only count if there is nothing
   else.
6. Put the rest in order of area. When one is more than 1.5 times as large as the one before, it and
   all larger ones are dropped. Vias count by their hole, and the border of a zone counts as tiny,
   so that it can be selected.
7. If this still leaves several, those on the active layer win.
8. Otherwise, show the menu.

> **Quirk:** The rule about area is what makes boards usable. A click on a resistor on top of a
> large connector on top of a zone finds the resistor, since each is much larger than the one
> before. But a small item *below* a larger one is found as well, and its size is the only reason.

> **Quirk:** A footprint is dropped as well when most of it (70%) is covered by other candidates,
> even if it is the smallest. Otherwise the pads of a two-pin part could not be selected. If
> something else is selected already, a footprint has to be hit directly: on something that is
> drawn, not just in its bounding box.

### What cannot be selected

In both editors: what is turned off in the selection filter, and what is in a group that has not
been entered. Locked items are excluded by a filter of their own ("locked items").

When a click hits nothing except for what the filter excludes, the entry in the filter panel
flashes. Without a hint like this, a filter that somebody forgot about looks like a broken program.

> **Quirk:** For text in boards, the filter excludes without flashing.

Only in schematics:

- Hidden pins and hidden fields, unless "show hidden" is on
- Directive labels when they are not shown, and rule areas that are only there for these
- Cells of a table that are covered by a merged cell

Only in boards:

- Items on layers that are not shown, or whose opacity is zero
- In high-contrast mode, items that are not on an active layer
- Text that is too small to be drawn at this zoom
- The fill of a zone, if zones are shown as outlines only. Its edge can still be selected
- Shapes in footprints. Fields, texts, and pads of footprints can be selected
- Footprints of which nothing is visible, except for those that are empty
- Teardrops, except for old ones
- What makes up a generated object, such as a length-tuning pattern, except for some kinds

A via can be selected if any of the layers that it goes through is shown.

### Locked items

Locked items can be selected if the filter allows it. When a command would move or change them, they
are left out of it. The board editor says so. This happens at the start of the command, not when the
items are selected.

> **Quirk:** Moving a footprint by one of its pads: dragging a pad moves the whole footprint unless
> "allow free pads" is on. This also means that whether something is locked is decided after the pad
> has been replaced by its footprint.

### Groups

- A click selects the outermost group.
- A double click enters it. Then its items can be selected, and nothing outside of it.
- Clicking outside of its bounding box, or Escape with nothing selected, leaves it.
- In boards, what is outside can be faded while a group is entered.
- Turning, moving, and deleting a group apply to everything in it. An empty group is removed.

### Pins

There is a setting for clicking on a pin of a symbol to select the symbol, which is off by default.
So a click on a pin selects the pin, but a drag that starts on it moves the symbol, as pins cannot
be moved by themselves in schematics.

The context menu of selected pins can add things to all of them at once: no-connects, wires that are
one step of the grid long, or labels. A label has the name of the pin, points away from the symbol,
and has the shape that fits the electrical type.

### Wires have ends

A wire segment knows for each of its ends whether it is selected. This is what makes stretching
wires possible.

| How it was selected | Start | End |
|---|---|---|
| Click in the middle | Yes | Yes |
| Click near an end | Only the end that was clicked | |
| Box that touches it | Yes | Yes |
| Box that contains it completely | Yes | Yes |
| Left-to-right box that contains only one end | Only if this end is not connected to anything | |

Moving a wire of which one end is selected moves only that end. Turning it turns it around the other
end.

### Automatic wires

With "automatically start wires on unconnected pins", which is on by default, clicking on a
connection point starts a wire without choosing the tool first. The click has to be on the point
after it was snapped to the grid, without a modifier. The cursor shows this before the click.

- On a wire or a pin, it starts a wire. On a bus, it starts a bus.
- On the end of a graphic line, it starts a graphic line.
- This wire is a single one: when it ends, the selection tool is active again.

> **Quirk:** This makes it hard to select a pin or the end of a wire by clicking on its very end. If
> you implement automatic wires, also implement a way around them. In KiCad, that is clicking a bit
> farther from the end, using a box, or holding a modifier.

### Tables

A drag that begins on a cell selects cells, unless the table itself is selected already. Then it
moves the table. Shift+click selects all cells up to there. Delete empties cells, and does not
remove them.

### Hyperlinks

Text can have a link. It is underlined while the pointer is over it, and a click without modifiers
follows it. Links can lead to a web page, a file, or another sheet of the schematic.

## 6. How schematics are drawn

### What is in front in schematics

From front to back:

1. What the active tool shows, and what is selected
2. Markers of the electrical rules check: errors, warnings, and then excluded ones
3. Marks for loose ends
4. Voltages and currents of the simulation
5. Fields: references, values, and then others
6. Pin numbers and pin names
7. References to other sheets, net class flags, and rule areas
8. Bus junctions, junctions, and no-connects
9. Hierarchical, global, and local labels
10. File names, names, pins, and fields of sheets
11. Notes: graphic lines, text, and shapes
12. Wires, and then buses
13. Symbol bodies
14. Sheets
15. The glow around what is selected
16. Images
17. Backgrounds: of shapes, symbols, sheets, and notes, in this order
18. The drawing sheet

> **Quirk:** Fills and outlines of the same item are on different levels. The background of a symbol
> is far behind everything, so that a wire that runs across a symbol can be seen, and two symbols
> that overlap show both outlines. Drawing item by item gives the wrong picture.

> **Quirk:** The order of items on the same level is not defined by the file. Where two overlap,
> such as filled shapes in one symbol, other programs can show another picture. Inside of one
> symbol, the order in the library is the best choice.

### What is selected

A selected item keeps its color. It gets a glow behind it: the same shape in a translucent color,
wider by 3 mil plus 3 pixels on each side. So it can be seen when the drawing is small as well as
when it is large. A highlighted net is drawn the same way, with 2 mil and 2 pixels, and its lines
become brighter.

- Backgrounds of selected symbols become half transparent, so that wires behind them can be seen
  while a symbol is moved.
- Whether children (fields and pins) of a selected symbol glow as well is a setting. It is on.
- When one end of a wire is selected, the other end has a small hollow square.

### Loose ends

| Item | Mark | Size |
|---|---|---|
| Wire or bus | Square at the end | 12 mil |
| Pin | Circle at the connection point | Radius 15 mil |
| Label | Square at its anchor | |
| Bus entry | Circle | |

- They are a bit brighter than the item.
- They are not shown while a wire is still being drawn, and never in print.
- A hidden pin usually has no mark. A hidden power input pin has one, as it connects to a net by its
  name and people have to be able to find it.
- Pins of the type "not connected" have a cross instead, and nothing is expected to connect there.

### Symbols

- **Not populated** (DNP): the colors are mixed half with the background and lose saturation, and
  there is a cross over the body. Sheets can have this as well.
- **Excluded from simulation:** a frame around the body with a small sign at the lower right.
- **Hidden** pins and fields are left out, or drawn in a color of their own if "show hidden" is on.
- Colors that are set in the file apply, unless the theme overrides them. Even then, explicit fill
  colors stay.
- A pin whose number stands for several pads, such as `[1-4]`, is shown with these on several lines
  or in braces.

### Text in schematics

- Fields are always horizontal or vertical, and always readable from the bottom or the right,
  whatever the symbol's rotation and mirroring say. KiCad does this by finding the box that the text
  takes up and drawing the text centered in it. Then the justification does not matter any longer.
- Text that is too small to read is drawn with a simpler font, which is faster. You will hardly see
  the difference, except that its width is slightly different.
- A label takes the color of its net or net class, but the outline of a global label keeps the color
  of its layer.
- The inside of a hierarchical label is filled with the background color, so that a wire does not
  run through its outline.

> **Quirk:** The position and justification of a field in the file are relative to the symbol
> *before* it is turned and mirrored. Moving, turning, and mirroring the symbol changes on which
> side of the anchor the text is. This is the most common mistake when drawing schematics. See the
> [file formats](kicad-file-formats.md) for the details.

### Wires

- The line width comes from the wire, or else from its net class, or else from the settings.
- Dashes start at the beginning of each wire segment.
- **Hop-overs** can be turned on: where two wires cross without being connected, one of them has a
  small arc. It is the one that is more horizontal. Vertical wires never have one. There is none
  where a wire ends. The arc is always on the same side.
- Colors of net classes can be shown as a wide translucent band behind the wire instead of as the
  color of the wire.
- A junction has a size of its own, or else that of the settings. It is at least 1.7 times as large
  as the width that the net class has for wires. If the size is 1 internal unit, junctions are not
  drawn. That is how they are turned off.

## 7. Editing schematics

### Move and drag are different

| | Move (`M`) | Drag (`G`, and dragging with the mouse) |
|---|---|---|
| Wires at what is moved | Stay where they are | Stay connected and are stretched |
| Labels on it | Stay | Follow |
| Use | To take something out of the circuit | To tidy up |

Which one the mouse uses is a setting. In the symbol editor, everything is a move.

There are two more modes for wires. "Break" splits a wire at the cursor and moves the new corner.
"Slice" splits it and moves only one of the parts away. Break goes on with each click until a double
click or Escape, and Escape keeps the breaks that were already made.

### While moving

- The mouse button does not have to be held. After `M`, the item follows the pointer until a click.
- R, X, and Y turn and mirror what is being moved. The body style, the unit, and the type of a label
  can be changed as well. All of this is one step to undo.
- `M` and `G` switch between moving and dragging. KiCad puts everything back and starts again with
  the whole distance, so that the result is the same as if the other key had been pressed at the
  start.
- Moving with the arrow keys keeps to one axis. To leave the axis, press the opposite direction.
- Undo cancels the move, as Escape does. It does not undo the command before that.
- Delete ends the move and deletes the items.
- Other tools cannot be started. There is a message to press Escape first. Redo, duplicate, and
  repeat only beep.
- With nothing selected, `M` takes what is under the pointer, and nothing is selected afterwards.
- A pin that is moved brings its symbol. Locked items stay.

When a move starts, the pointer usually jumps to the point that the move [holds on
to](#what-a-move-holds-on-to).

### Which things follow a drag

At each connection point of what is dragged, this decides what happens to other things there:

| What is there | What happens |
|---|---|
| The end of a wire | It moves along, and the wire is stretched |
| Something that stays, such as a pin of another symbol | A new wire is made between them. It has no length at first |
| A junction that stays, with other wires | A new wire between the junction and the item |
| A no-connect | It moves along |
| A label on a wire that moves | It moves along. On a wire of which one end stays, it slides along the wire |
| A bus entry | It moves along with its wire and label |

If one of the two is a bus, the new line is a bus as well.

> **Quirk:** The second row is easy to forget. Two symbols can be connected directly, pin on pin,
> with no wire. If one is dragged away, KiCad draws a wire between them. If this is left out,
> dragging a symbol silently breaks a connection.

> **Quirk:** A label that is itself dragged off the middle of a wire does not take the wire along.
> The wire is split there, gets a junction, and a new wire goes to the label at a right angle.

### Keeping wires at right angles

When lines are drawn with 90° or 45° (90° is the default), dragging keeps horizontal wires
horizontal and vertical ones vertical. If the item moves along the wire, the wire only gets longer
or shorter. Otherwise:

1. If there is already another wire at the far end that runs in the direction of the move, this one
   is stretched, and the corner between them moves.
2. Otherwise, two new segments are added that make a bend.
3. If several parallel wires need a bend, such as on the side of an IC, each one bends one step of
   the grid farther along, so that they do not lie on top of each other.

If the item is moved back, the bends disappear again. This is done by looking for new segments that
have no length any longer. Wires that were slanted from the start stay so, and only their end moves.

> **Quirk:** KiCad does not check if a wire that was made longer now touches the pins of something
> else. If it does, they are connected. It only shows where nets would run into each other during
> the drag. Of all things about editing schematics, this has the worst consequences, because one
> does not see it. There is [a way to do better](#moving-symbols-with-their-wires).

### After a move

These steps are done in this order when the item is put down:

1. Where something was taken away and three or more wires still meet, a junction is added.
2. Where a symbol was put on a wire with [exactly two points](#symbols-placed-on-wires) on it, the
   part between them is removed.
3. Junctions are added where things meet now.
4. New wires that ended up connected to nothing on both ends are removed.
5. Global and hierarchical labels turn to point away from the wire, if that is on for them.
6. The [clean-up](#cleaning-up) runs.

### Moving into a sheet

If items are dropped on a sheet symbol, they are moved to the schematic of this sheet. This is not
done if one of their connection points is on a pin of the sheet, since then they are meant to
connect to it. It is not done for a drag either, or if a sheet would end up inside itself. Graphics
are only moved into a sheet if Ctrl is held.

They are put at the top left of the sheet, and moved diagonally in steps of 50 mil until they
overlap nothing.

### Drawing wires

| Input | Effect |
|---|---|
| Click | Fixes the corner and goes on |
| Click on something that can be connected | Ends the wire there |
| Double click, or End | Ends it anywhere |
| Backspace, Delete, or Ctrl+Z | Takes back the last segment, and moves the pointer to its start |
| `/` | Changes which way the wire bends |
| Shift+Space | Goes on to the next mode: free, 90°, 45° |
| Escape | Drops the wire |

"Something that can be connected" means pins, wires, junctions, bus entries, labels, and pins of
sheets. For a bus, it is buses, labels, and pins of sheets. For graphic lines, it is only other
graphic lines.

In the modes with a fixed angle, two segments follow the pointer: the one that is being placed, and
one from there to the pointer.

- The first one goes in the direction of the longer distance, unless there is a reason for another.
  If the wire already has segments, it goes on in the same direction if that is possible.
- A wire from the left or right side of a sheet starts horizontally, and goes at least one step of
  the grid away from the sheet.
- Whether the bend was changed with `/` is remembered for the next wire.
- In 45° mode, one click places both segments. In 90° mode, it places one.

A wire that starts on another one takes over its properties, such as a line width.

When the wire ends, segments that run back over themselves are merged, those without a length are
removed, and junctions are added where they are needed.

### Symbols placed on wires

If a symbol is placed on a wire so that two of its pins are on it, the part of the wire between them
is removed. So a resistor can be put into a wire. The same happens when a wire is drawn over a
symbol that is already there.

- When a wire is drawn, this only applies to symbols with at most two pins. When a symbol is moved
  or placed, exactly two of its connection points have to be on the wire.
- It is only done for wires, and not for buses.

> **Quirk:** A wire that goes *exactly* from one pin to the other is not removed. Whoever draws this
> wants to connect them, so KiCad leaves it. If you cut in this case as well, nobody can short out a
> resistor.

### Junctions

A junction is needed at a point where at least three lines leave in different directions:

- Wires count by their direction. Two that lie on top of each other count once.
- A wire that goes through counts twice, but **only if something else connects there**: the end of
  another wire, a pin, a bus entry, or a label. So a plain crossing has no junction and is no
  connection.
- Each pin, each pin of a sheet, and each bus entry counts as one direction of its own.
- Labels are not a direction themselves. But if one is put on a crossing, both wires count, and the
  crossing becomes a connection.
- Wires and buses are counted separately.

A dot can only be placed by hand where it is possible: "Junction location contains no joinable wires
and/or pins". Placing one on a crossing connects the wires, and they are split there.

> **Quirk:** The editor and the netlist do not have the same rule. A no-connect on a crossing gets
> no dot from the editor, but the netlist joins both wires there. See [connections without a
> dot](#connections-without-a-dot).

### Cleaning up

This is done for the whole sheet after each command that changes connections, until nothing changes
any more:

- Junctions that are not needed are removed, and so are second junctions or no-connects at the same
  place.
- Wires without a length and exact copies are removed.
- Wires in one line that overlap are made one. If they only touch, they are made one unless there is
  a junction between them.
- Only wires with the same width, color, and style are made one.

> **Quirk:** Items disappear in this step, and with them their IDs. A wire that was selected may not
> exist any more after a move. If one of two merged wires was selected, the result is selected.

> **Quirk:** When a wire is split, the part at its start keeps the ID, and the rest is a new wire.

### Placing symbols

- After the symbol is chosen, it follows the pointer until a click.
- With "place repeated copies", another one follows after each click. With "place all units", the
  units of a part come one after another. If both are on, unit 1 of a new part comes after the last
  unit.
- Pressing `A` again while placing counts as a click.
- Escape drops the symbol. When repeating, the dialog opens again.
- When it is placed, fields are arranged if this is on, wires under it are cut, and junctions are
  added.

**Numbers.** By default, a new symbol gets the next free number right away. When "automatically
annotate" is off, it stays `R?`. Power symbols always get a number, such as `#PWR01`, since nobody
sees it. The number is given for each use of the sheet that the symbol is on.

> **Quirk:** For parts with several units, KiCad looks for units that are missing among those with
> the same reference. With `U?`, this does not tell parts apart, so only units that were placed from
> the same library symbol count. Two parts whose units were placed in a mixed order without numbers
> cannot be told apart afterwards.

### Placing labels

- Clicking on a wire that already has a name from a local or global label takes this name for the
  new label, without a dialog.
- Otherwise, a dialog asks for the text. Several lines make several labels, which are placed one
  after another.
- Size, style, direction, and shape are the same as for the last one.
- A label turns so that it points away from the wire. At the end of a wire, it goes on in the same
  direction.
- Placing pins of a sheet goes through the hierarchical labels in the sheet that have no pin yet. If
  there are none left, it says so.

Clicking on a no-connect with the tool for no-connects removes it.

### Turning and mirroring

| Selection | Turns around |
|---|---|
| One symbol, label, junction, or another item that connects | Its position |
| One item that does not connect | The middle of its box, on the nearest half step of the grid |
| A wire with one end selected | The other end |
| A whole wire | Its second end |
| A sheet, group, or table | Its middle, on the nearest half step of the grid |
| A pin of a sheet | The middle of the sheet, so it goes to the next side |
| Several items | The middle of all of them, on the nearest half step of the grid |
| Anything while it is being moved | The place that is held by the pointer |

- One label or text only changes its direction. A field goes from horizontal to vertical and back.
- Wires **do not follow** when a symbol is turned. Its pins go to other places, and the wires stay.
  Only during a drag, the ends of wires that are being dragged turn with it.
- Turning by 90° and mirroring do not commute. KiCad always stores a rotation and at most one
  mirroring. Mirrored along both axes is the same as turned by 180°, and that is what is stored.

> **Quirk:** A quarter turn around a point that is half a step off the grid along *one* axis moves
> everything half a step off the grid. It only works out if it is off along both axes or neither.
> KiCad rounds each axis by itself, and we found nothing that prevents this. If you turn several
> items at once, choose the center so that they stay on the grid.

### Arranging fields

KiCad can look for good places for the fields of a symbol. It does so when a symbol is placed, and
for what is selected with `O`. After that, the symbol has the mark `fields_autoplaced` in the file,
and its fields are arranged again each time it is turned. Changing a field by hand removes the mark.

> **Quirk:** Mirroring a symbol also removes the mark, and leaves the fields where mirroring puts
> them. So after mirroring, turning does not arrange them any more, until `O` is pressed.

How the place is found:

1. Look for a side without pins. The order is right, top, left, bottom. If the symbol is mirrored,
   left comes before right. If it is more than three times as wide as it is high, top and bottom
   come first.
2. If all sides have pins, take the one with the fewest.
3. Put the fields one below the other, with 25 mil to the side of the body or 15 mil above or below
   it.
4. If the side has pins, shift the fields so that they are next to the pins.
5. Round the position away from the symbol to 50 mil, if "align to grid" is on.
6. Set the justification so that the text is next to the body, if this is allowed.

Power symbols have an order of their own that depends on how they are turned, so that the name is
where the symbol points to.

With `O`, KiCad also avoids other items and the frame of the page, and arranges text so that it fits
between horizontal wires. When a symbol is only being placed, it does not.

### Deleting from schematics

- Deleting a field only hides it, since a symbol has to have its main fields.
- Deleting a pin of a sheet leaves the label in the sheet.
- Junctions are removed if they are not needed any more. Wires at a deleted symbol stay.
- Deleting a sheet symbol does not delete the file.

### Repeating

Insert (F1 on macOS) repeats the last item that was added, shifted by an offset. The offset is 100
mil down by default. The number at the end of labels goes up by one. So a row of labels on a bus
only takes one label and some presses of a key. Symbols follow the pointer instead of being placed.

### Copying and pasting

- Copying puts several formats on the clipboard: KiCad's own, which is the [same text as in
  files](kicad-file-formats.md), plain text, and pictures for other programs. Pasting accepts text
  that looks like KiCad's format, so parts can be copied from a forum post. Any other text becomes a
  text item.
- What was pasted follows the pointer. If this is canceled, nothing is left of it.
- Everything gets new IDs, so that the same thing can be pasted twice.
- The pasted items bring the definitions of their symbols. If the schematic has another definition
  with the same name, the pasted one wins for these.
- Locks are not pasted.
- Duplicating (Ctrl+D) does the same without changing the clipboard.

What happens to numbers is a choice in "paste special": make them unique, keep them, or remove them.
By default, they are made unique, or removed if automatic numbering is off. Only those that are
already in use change.

> **Quirk:** Cutting and pasting keeps the references. When a symbol whose reference is no longer in
> the schematic is pasted, it even keeps its ID, so that the footprint on the board still belongs to
> it.

Pasting sheets is the hardest part:

- The name gets another number if there is already one with this name. The page number is the next
  one that is free.
- A sheet that would contain itself is left out, with a message.
- The files stay the same, so the copy shows the same schematic, and changes to one change the
  other. The references of all symbols in it have to be made for the new use of the sheet.
- If a file is missing, KiCad uses what it still has in memory, or makes an empty one.

### Annotating

- Symbols are put in order by prefix, by sheet, and then by *x* or *y*, depending on the setting. If
  all of this is the same, the ID decides, so that the result does not change from one time to the
  next.
- The number can start from 1, or from 100 or 1000 times the number of the sheet.
- Units that already share a reference stay together, unless "regroup units" is chosen.
- Numbers that are in use somewhere else in the project are not used, even if only a part of it is
  annotated.
- Power symbols are left out.

If a schematic file is used more than once, each use has its own numbers.

## 8. How boards are drawn

### What is in front on boards

From front to back:

1. What the active tool shows, and what is selected
2. Markers of the design rules check
3. Net names on pads and vias that go through the board
4. Drawing layers: `Dwgs.User`, `Cmts.User`, `Eco1.User`, `Eco2.User`, `Edge.Cuts`, `Margin`, and
   then `User.1` to `User.45`
5. Texts of footprints
6. Ratsnest lines
7. Holes: of vias, of plated pads, and then others
8. Vias
9. The front: net names, pads, `F.Cu` with tracks before zones, and then `F.Mask`, `F.Silkscreen`,
   `F.Paste`, `F.Adhesive`, `F.Courtyard`, and `F.Fab`
10. The inner copper layers, in order
11. The back, in the opposite order
12. Images
13. The drawing sheet

> **Quirk:** Silkscreen and mask are *behind* the copper of the same side. This is not how a real
> board looks, but how one can work on copper. The 3D viewer shows the other view.

> **Quirk:** Zones of a layer are behind its tracks and pads, and layers are not simply drawn one
> after another: each has several levels for net names, pads, vias, tracks, and zones. If an
> implementation draws one layer at a time in the order of the file, zones cover tracks.

**The active layer comes to the front**, with all other layers of its side. Holes, net names of pads
that go through, ratsnest lines, and markers stay in front of it. So changing the active layer
changes the picture, even though nothing is hidden. That is the main reason why KiCad's view of a
board with two layers is easy to work with: what you edit is never covered.

### Colors

- Each layer has a color with an opacity. An opacity below 0.2 counts as 0.2, so that a layer is
  never invisible by mistake.
- On top of that, tracks, vias, pads, zones, images, and filled shapes each have an opacity that
  applies to all layers. Graphics on copper layers count as tracks, and teardrops as well.
- What is selected has a brighter color. What belongs to a highlighted net is brighter, and
  **everything else is darker**. Without the second half, highlighting is hard to see on a full
  board.
- Nets and net classes can have colors of their own. A setting decides if they apply to the ratsnest
  only, to everything, or not at all.
- Net names are light or dark, depending on how bright the layer's color is.

### High-contrast mode

`H` goes from normal to dimmed to hidden and back.

| Mode | Inactive layers |
|---|---|
| Normal | As usual |
| Dimmed | Mixed with the background: 20% of the color and 80% of the background |
| Hidden | Not drawn |

There are more exceptions than one would think:

- `Edge.Cuts` is never hidden, and keeps at least 30% of its color. Without the outline, it is hard
  to find one's way.
- Net names on inactive layers are always hidden.
- What is selected or highlighted keeps its color, on whatever layer.
- Markers of the design rules check are always shown.
- Vias are only active if they go through the active layer.
- A pad is active if it has copper on the active layer. On a layer where unused copper was removed,
  it is not. Its hole is active if any physical layer is.

### Level of detail

A board has far too many details to show all of them at once. Each item says from which zoom on it
is drawn. This goes by its size on the screen:

| What | Is drawn when it is at least this large, at 3.6 pixels for each mm |
|---|---|
| Pads | 0.2 mm |
| Holes of vias | 0.25 mm |
| Other parts of vias | 0.6 mm |
| Net names on pads | 0.5 mm |
| Net names on tracks | 4 mm, for the width of the track |
| Net names on vias | 10 mm |

To read the table: a track of 0.25 mm shows its net name from a zoom factor of 4 mm / 0.25 mm = 16
on.

In print, everything is drawn.

> **Quirk:** This also affects editing. What is not drawn cannot be selected, and nothing snaps to
> it. If only the drawing has this rule and not the search for items, clicks select things that
> nobody can see.

### Net names and pad numbers

- A setting shows them on nothing, on pads, on tracks, or on both. Vias show theirs unless it is
  nothing.
- **Tracks:** the name is written along the track, 0.55 times as high as the track is wide, only if
  the track is long enough for it. It is repeated so that at least one can be seen in the window. So
  the names move along the tracks while the view is panned. They are always readable from the bottom
  or the right.
- **Pads:** the number is on top and the net name below it. If the pad is narrower than high, both
  are turned by 90°. Pads with a custom shape can have a box for the number in the file.
- Pads that are marked as not connected have an `x` instead of a name.
- **Vias:** blind and buried vias also show the layers that they connect, such as `1-4`.
- Only the last part of a net name with slashes is shown, such as `SCL` for `/CPU/SCL`.

### Pads, vias, and tracks

- The hole of a blind or buried via is drawn in two halves with the colors of the two outer layers.
- The wall of a plated hole is drawn as a ring with the thickness of the plating.
- If the copper of a pad or via was removed on a layer that does not use it, it is not drawn there.
  When it is selected, it is shown as an outline.
- Clearances can be shown as outlines around tracks and pads. For tracks, this is a setting with
  several values, such as only while routing. It never appears in print.
- Tracks, vias, pads, texts, and shapes can each be shown as outlines only.

### Zones

There are several ways to show them: filled, as outlines only, and two that help with finding
mistakes in KiCad itself. `Ctrl+B` does something else: it **removes** the fills from the board,
which is a change to the design.

> **Quirk:** New users mix up these two. KiCad shows a warning if somebody turns on fills while some
> zones have none.

- **A fill is not computed when a board is opened.** What is shown is the fill from the file, even
  if it does not fit the board any longer.
- The edge of a zone is drawn with short lines on its inside, depending on its settings.
- Rule areas only have an outline.
- With outlines only, they are drawn in front of the copper, so that they can be seen.

See [Zones while editing](#zones-while-editing) for when fills are updated.

### Text on boards

- Text on the back of the board is mirrored, and looks right when the view is flipped.
- References and values have switches of their own, apart from their layer. Texts in footprints that
  contain `${REFERENCE}` or `${VALUE}` follow the same switches.
- Text that is too small to be read is left out.

### Ratsnest

The lines show which connections are missing. During a move, only those of what is moved are shown,
and they are updated all the time. They go to the nearest thing that the net has, which can change
during the move. Whether they are shown for layers that are hidden is a setting, and so is if they
are curved.

## 9. Editing boards

### Moving

- `M`, or dragging with the mouse. There is no "drag" as in schematics: tracks do not follow a
  footprint with `M`. For this, there is `D`, which uses the [router](#dragging-tracks).
- With nothing selected, `M` moves what is under the pointer.
- **A pad moves its footprint**, unless "allow free pads" is on.
- As in schematics, the pointer jumps to a point of the item. It is the point that is closest to the
  actual pointer, not to the cursor on the grid.
- Shift turns off snapping to objects, and Ctrl turns off the grid.
- Arrow keys move by steps of the grid without putting anything on it, and keep to one axis.
- Movement can be restricted to multiples of 45° or 90°.
- R and F turn and flip what is being moved, as part of the same step to undo.
- Escape and Undo cancel. Delete ends the move and deletes the items. Redo, duplicating, cutting,
  filling zones, and finding only beep.
- Where a footprint's courtyard overlaps another, both are highlighted. This does not stop the move.
- After a move, everything is selected as before.

> **Quirk:** If a move starts with a key while the mouse button is still down, the release of that
> button must not end the move. KiCad ignores it until the mouse has moved.

Two special kinds of moves:

- **Move individually** (`Ctrl+M`): the selected items follow the pointer one after another. Each
  click puts one down, and Tab skips one. The order is that in which they were selected.
- **Move with reference:** asks for a point first, and then for where this point goes.

### Turning

`R` turns counterclockwise and `Shift+R` clockwise. The angle is a setting, with 90° as the usual
value.

| Selection | Turns around |
|---|---|
| One item | Its position. For rectangles, polygons, texts, text boxes, and tables, their center |
| Several items | The center of their box, on the nearest point of the grid |
| Anything while it is being moved | The place that is held by the pointer |

- If the result would be outside of the area that coordinates can describe, nothing happens.
- When the view is flipped, the direction is reversed, so that it looks right.

> **Quirk:** Two turns around the center of several items do not always cancel each other out: the
> center is put on the grid, and the box can be another one after the first turn. Undo is the way
> back.

### Flipping

`F` moves items to the other side of the board. For footprints, this changes layers, mirrors all
that is in them, and changes the rotation.

- Whether it goes left to right or top to bottom is a setting. The default is left to right.
- One item is flipped around its anchor, and several around the center of their box.
- Inner layers are swapped as well, by their position in the stackup.
- Mirroring is something else, and leaves the item on its layer. Footprints cannot be mirrored,
  since the real part cannot be either. A message says to use flip.

### Deleting from boards

- Deleting a reference or value of a footprint only hides it.
- Pads and other parts of a footprint can only be deleted in the footprint editor, unless "allow
  free pads" is on.
- **A zone with a cutout:** if only the zone is selected and the pointer is inside the cutout,
  Delete removes the cutout and not the zone.
- `Shift+Delete` deletes a whole track and not only one segment.
- Backspace deletes the last segment of a track, and selects the next one. So it can be pressed
  again to take back a track one by one.

### Duplicating

- The copies follow the pointer right away. Canceling removes them again.
- Parts of a footprint cannot be duplicated on the board.
- In the footprint editor, there is a variant that gives new pads the next free number.

### Placing footprints

A new footprint is on the front with no rotation, and has no nets and no link to a symbol. It is
normal for footprints to come from the schematic instead. After "Update PCB from Schematic" (`F8`),
the new ones are selected and follow the pointer as a group.

### Active layer

- `Page Up` is `F.Cu` and `Page Down` is `B.Cu`. `+` and `-` go to the next and previous copper
  layer.
- They skip layers that are not shown and go around at the end. If none is shown, KiCad beeps.
- From a layer that is not copper, `+` goes to `B.Cu` and `-` to `F.Cu`.
- `V` changes between the two layers of the current pair. While routing, it places a via and changes
  the layer.
- New items go on the active layer. If it is hidden, it is shown when something is drawn on it.

### Drawing tracks

| Input | Effect |
|---|---|
| `X`, then click | Starts a track. The net is that of what is there |
| Click | Fixes the track up to there, and goes on |
| Click on something of the same net | Ends it, if that completes the connection |
| Double click, or End | Ends it anywhere |
| `V` | Adds a via at the next click, and goes on in the other layer |
| `/` | Changes which way the track bends |
| `W`, `Shift+W` | Next and previous of the track widths of the board |
| `F` | Tries to finish the track by itself |
| `Ctrl+E` | Goes on from the other end |
| Backspace, or Undo | Takes back the last segment, and moves the pointer there |
| Escape | Drops what has not been fixed |

- When the active layer changes, a new track takes this layer, and the other way around: starting on
  a track of another layer changes the active layer.
- During routing, the [usual hotkeys](#hotkeys) are replaced by those of the router. Backspace is
  not "delete the selected track" any more, but "take back the last segment".
- What was fixed before Escape stays, and is a step to undo.
- "Fix all segments on click" is on by default. When it is off, the last segment before the pointer
  stays loose.

The router has three modes: highlight collisions, shove, and walk around. The last one is the
default.

> **Quirk:** Loops are removed by default. When a new track connects two points that already have a
> track between them, the old one is deleted. This is on purpose, as it is the way to change a
> track: draw it again. In an editor without this, one has to delete the old track first.

### Dragging tracks

Dragging a track with the mouse uses the router by default. The segment moves, and the ones next to
it are adapted so that all angles stay multiples of 45° (`D`). `G` moves a corner freely.

- This only works for tracks and arcs, or for a single via. If anything else is selected as well, it
  is a plain move, and connections break.
- At a corner, where two tracks meet, the corner is dragged. There is no menu to choose one of them.
- Vias that belong to a stitching pattern are moved plainly.
- With footprints selected, `D` moves these, and tracks follow.

### Vias

A via that is placed by hand takes its net from what is there: a track, a pad, a graphic shape with
a net, or a zone. If there are zones with different nets on different layers, a menu asks for the
net. In high-contrast mode, the zone on the active layer decides.

- On a track, it splits the track.
- If it breaks a design rule there, it is not placed, and a message says why, unless violations are
  allowed.

> **Quirk:** A via that got its net from a zone is "free", which is a mark in the file: it keeps
> this net. Others take over the net of the tracks and pads that they touch, whenever connections
> are updated. Without this mark, stitching vias would lose their net, since nothing but a fill
> touches them.

### Zones while drawing

- Each click adds a corner. A click on the first corner, a double click, or End closes the outline.
- Backspace or Undo removes the last corner. If there is none left, it drops the zone.
- With Ctrl held, the restriction to 45° does not apply.
- If zones are hidden, they are shown when the tool starts. If the layer is hidden, it is shown as
  well.
- "Add a similar zone" and "add a zone cutout" take an existing zone, which has to be selected
  first.

### Zones while editing

By default, fills are **not** updated after each change, since this can take long. So after moving a
track, the zone still has its old shape, and copper can touch where it should not. `B` fills all
zones.

There is a setting to do it automatically. Then only zones near the change are filled again, and
this is part of the same step to undo. If it takes more than 3 seconds, KiCad points to the setting.

- Zones are filled in the order of their priority, since those with a lower one have to keep away
  from the others.
- The dialogs for the design rules check and for some exports have an option to fill all zones
  first.
- If there are mistakes in the rules, a message says that fills may be wrong. They are filled
  anyway.

> **Quirk:** A viewer should not fill zones. It should show what is in the file, since this is what
> was checked and what is manufactured.

### Changing shapes with handles

When a single shape, zone, dimension, or text box is selected, it has handles at corners and in the
middle of edges.

- Handles have the same size on the screen at any zoom.
- Dragging a corner moves it. Dragging an edge of a polygon moves it in parallel, and the edges next
  to it become longer or shorter in their own directions. With Ctrl held, they keep their length.
- Corners of polygons snap when the angle there is within 2° of a multiple of 45°, and stay there
  until the pointer is 5 pixels away. Shift turns this off.
- An edge that is neither horizontal nor vertical moves in steps of the grid *across* its direction.
  If its *x* and *y* were each rounded instead, it would flicker between two positions.
- Corners can be added (Insert, or F1 on macOS) and removed. An outline has to keep three. A cutout
  can lose all of them, and is gone then.
- Handles come first: a click on a handle does not select what is below it.
- Pads and tracks have no handles. Footprints do not have any on the board either.

## 10. Undo, saving, and working between editors

### Undo

- There is no limit to the number of steps, by default.
- One command is one step, however many items it changes, and with all that happened as a
  consequence: junctions, merged wires, or filled zones.
- **A step has whole items.** KiCad keeps a copy of each item as it was before, and swaps it back.
- What was deleted comes back with the same ID.
- Steps are taken back from the last change to the first. Within one command, an item can have been
  changed and then deleted, so the order matters.
- Undo during a command that is half done cancels only this command.
- Undo in a schematic works across sheets. A step can change a sheet that is not shown.
- What is selected and which part of the design is shown are not part of undo.
- The file counts as changed even if undo leads back to what was saved.
- A few changes are not part of undo, among them many settings in the setup dialogs of schematics
  and boards. After some commands, such as loading another file, the list is empty.

### Saving

- **One save writes several files:** all sheets that have been changed, and the project file. The
  project file has settings that belong to the board and the schematic, so both editors write to it.
- **Autosave** happens 5 seconds after a change by default. It never touches the files of the
  project themselves. Depending on the settings, the state goes into a hidden `.history` directory
  (a Git repository) or into separate files, whose names begin with `_autosave-`.
- If the user is in the middle of something, autosave waits, but not for longer than a minute.
- When a project is opened and there is an autosave file newer than the design, KiCad asks what to
  do: restore it, keep the current one, or keep both. In the last case, the recovered one gets a
  name with `.recovered.` and the time.

### Locks

While a file is open, there is a file next to it whose name begins with `~` and ends with `.lck`. It
has the name of the user and the computer. If somebody else opens the design, KiCad says who has it
and offers to open it anyway. After a crash, KiCad notices that nobody holds the lock any longer.

> **Quirk:** The lock is only a message to other KiCad programs. Nothing stops another program from
> writing to the files. A program that shares files with KiCad should respect the lock and create
> one.

### Highlighting nets

- The backquote key highlights the net under the pointer. On an empty place, it clears the
  highlight. `~` clears it as well, and so does Escape, by default.
- In schematics, a power symbol stands for the net at its pin.
- Highlighting the same bus again switches the highlighting of its members on or off.
- Schematics have to be free of basic mistakes for this. For example, two sheets with the same name
  make net names ambiguous, and KiCad refuses.

### Between the schematic and the board

Selecting something in one editor selects it in the other, if both are open. All of the following
are settings, and are on by default:

- Selecting a symbol selects its footprint, a pin its pads, and a sheet all footprints in it.
- The view of the other editor is centered on this.
- It is also zoomed, but not so far that a resistor fills the window. The smaller the part, the more
  of its surroundings are shown: on a board, the window is 8 times as high as a part that has the
  height of a line of text, and only as high as the part itself if that has 32 times the height or
  more.
- Highlighting a net highlights it in both.

A setting that is off by default lets the selection flash for a moment.

> **Quirk:** Each editor must not answer a selection that came from the other one. Otherwise, they
> go back and forth forever, or one takes away the selection that the user has just made. KiCad also
> ignores these messages while something is being moved.

> **Quirk:** Symbols and footprints belong together by the IDs in the footprint's path, but what the
> schematic sends for a symbol is its *reference*. With duplicate references, or after annotating
> again without updating the board, the wrong part is selected.

## 11. Advice for a new implementation

This comes from writing a viewer for schematics and boards, and an editor for schematics. It is
advice, and not a description of what KiCad does, except where it says so. Nothing here has been
tried for editing boards.

### What to do first

If you only want people to feel at home, these matter most, in about this order:

1. Zooming around the pointer, panning with the middle button, and zoom to fit
2. A selection box that depends on the direction
3. Commands by hotkey on what is under the pointer, without selecting it first
4. Dragging that keeps wires connected, and moving that does not
5. The 50 mil grid for everything that connects, whatever grid is shown
6. Escape that goes back one step at a time
7. A choice of what was meant when several things are at one place

### Finding what is under the pointer

You can start without KiCad's long list of rules. This is much simpler, and never needs a menu:

1. Take all items that are within 6 pixels of the pointer, or that have the pointer inside.
2. Give each a size. If the pointer is at a line, which can also be the outline of a shape, the size
   is zero. This way, a wire is found on top of a symbol or a sheet. Otherwise, it is the area of
   the box around the part that was hit, such as the body of a symbol or one of its fields.
3. Take the smallest. If several have the same size, take the one that was drawn last.

It is wrong when the larger item was meant. For schematics, it is good enough to start with. For
boards, plan for the menu.

For the places where a wire can start and end, a larger distance is better, such as 10 pixels.

- Treat a text as its box, and not as its strokes. Nobody can hit the lines of a letter.
- Treat the inside of a symbol as part of it, even if it has no fill. A capacitor is mostly empty.
- Measure distances in pixels on the screen, and convert them at the current zoom. A distance in
  millimeters is too small when zoomed out and too large when zoomed in.

### Moving symbols with their wires

This took more work than everything else about editing. A simple version stretches each wire whose
end is at a pin. It works in the first minute, and then silently changes the netlist. These are the
cases that it gets wrong:

- **Two pins that touch without a wire.** One has to be added.
- **A wire that passes through a pin** instead of ending there. It has to be split first.
- **A label, a junction, or a no-connect at the pin** can hold together what stays. If it is taken
  along, a junction has to stay behind.
- **A wire that gets longer** can touch the pins of other symbols, or the ends of other wires. Then
  it is connected to them. KiCad leaves this to the user. See below for something better.
- **A wire that has both ends at things that move** has to be moved, and not stretched.
- **Several wires on top of each other.** This is legal in files, and there can be very many.

**Choosing the bend.** A wire that has to stay horizontal and vertical can bend at two places: it
goes across first and then along, or the other way around. For each of the two, count what the new
parts would connect to that the wire is not connected to yet: pins, labels, and junctions on them,
ends of other wires on them, and other wires that a new end or corner would be on. Use the way with
the smaller count, and the usual one if they are equal. This avoids most accidents, but not all: if
both ways touch something, the wire still connects to it. To rule that out, look for a way around
with more corners, or refuse the move.

The rule to follow is: *apart from what an item is put on, a drag must not change the netlist.* That
can be tested. Take any schematic, drag something to an empty place, and compare the netlists
before and after. Random edits of small schematics, where much is in the same place, are a good way
to find cases that nobody thinks of.

### Connections without a dot

Do not derive connections from dots. In KiCad's netlist, two wires that cross without a dot are not
connected, unless there is *anything* with a connection point at the crossing: a label, a bus entry,
the pin of a symbol, or even a no-connect. These join the wires, and KiCad's editor does not always
add a dot. If your editor takes such an item away, the wires come apart, unless you put a dot there.

A dot also belongs to the file and not to one use of the sheet. If a symbol has different units in
different uses of a sheet, a dot that is needed in one of them is shown in all.

### Tidying up after edits

- Do it as part of the same step to undo. If it is a step of its own, the first Undo seems to do
  nothing.
- Think about whether to clean up only around what was changed. KiCad does the whole sheet. Files
  from other programs can have many places that need it, and then moving one resistor also changes
  things on the other side of the sheet. Doing it only around the change avoids this.
- Whatever keeps IDs of items has to cope with items that disappear in this step, such as the
  selection.

### Several people at once

KiCad has one user for each file. If you want more, some of its behavior does not carry over:

- **Undo** has to be for each person. A common list would take back what somebody else did. If
  somebody else has changed the same thing since, refuse the undo. Decide this by comparing what is
  there now with what the person left, and not by what happened in between. If it was changed and
  changed back, there is nothing to protect.
- **Send what somebody wants**, such as "move these by 5 mm", and not what the sheet looks like
  afterwards. Then two people can move different things at the same time.
- **Numbers:** two people who place a resistor at the same time would both get the next free number.
  The simplest way out is to place new symbols as `R?` until somebody annotates them.
- **What is only on the screen** should stay there: the pointer, the selection, and things that are
  half done. Show the result of a command at once, and correct it if it turns out differently, such
  as when somebody else was faster.

### In a browser

- The pointer cannot be moved by the page. This rules out "center and warp on zoom", moving the
  pointer to the anchor of what is moved, and moving it with the arrow keys. Draw a cursor of your
  own for the last two. To start a move, keep the distance to the pointer, and put the item's anchor
  on the grid instead.
- Pinching on a touchpad comes as wheel events with `ctrlKey` set. Zoom in this case.
- `deltaMode` says if wheel events count pixels, lines, or pages. Convert these before you use them.
- Capture the pointer when a drag begins (`setPointerCapture`). Otherwise, the drag never ends if
  the button is released outside of the window.
- Stop the default action of the middle button, or some browsers start to scroll.
- Some keys belong to the browser and cannot all be had: Ctrl+W, Ctrl+N, and Ctrl+T, for example.
  KiCad uses all of these somewhere.
- Compare letters without regard to case, since caps lock turns `r` into `R`. Then look at Shift
  separately, as `R` and `Shift+R` are different commands.
- With touch, one finger has to pan, since there is no other button. A tap is a click if the finger
  moved less than a few pixels.

### Drawing

- **Coordinates do not fit into 32-bit floating point numbers.** A board of 300 mm has 300 million
  steps, and a float has 24 bits, which is about 17 million. When zoomed in, everything shakes.
  Subtract the center of the view with integers first, and convert the difference.
- **Translucent lines get darker where they overlap**, such as at each corner of a wire that is made
  of segments. To avoid this, draw everything of one kind opaque into a buffer, and blend this
  buffer.
- **Zones** can have hundreds of thousands of corners. Finding triangles that do not overlap can
  take seconds. Instead, draw triangles that overlap, and count with the stencil buffer how often
  each pixel is covered.
- **Lines thinner than a pixel** should be drawn one pixel wide but lighter. Otherwise they flicker,
  or disappear when zoomed out.
- **Limit details in files that you do not trust.** A small file can have a line with billions of
  dashes.
- Keep what is selected or being dragged in a layer of its own, so that the rest does not have to be
  prepared again for each movement.

### Common mistakes

A list to check your implementation against:

- [ ] A click uses the place where the button was released, not where it was pressed
- [ ] Shift+Alt+wheel pans, instead of changing a number
- [ ] A selection box on a flipped board has its directions reversed
- [ ] After a hotkey on something that was not selected, it stays selected
- [ ] Hidden pins, or items on hidden layers, can be selected or attract the cursor
- [ ] Turning a symbol with one mirroring turns it the wrong way
- [ ] Turning several items puts all of them half a step off the grid
- [ ] A field's justification is not reversed when the symbol is mirrored
- [ ] Dragging apart two pins that touch loses the connection
- [ ] A dot is drawn, or a connection is made, at a plain crossing
- [ ] A dot stays when the third wire is deleted
- [ ] A symbol that is placed on a wire is shorted out by it
- [ ] Deleting the reference of a symbol removes the field
- [ ] Pasting twice gives two items with the same ID
- [ ] Copying a sheet does not give new references to what is in it
- [ ] Undo brings back an item with another ID, and the board no longer finds its symbol
- [ ] Undo takes back the symbol, but not the cut in the wire below it
- [ ] Zones are drawn in front of tracks
- [ ] A viewer fills zones by itself, and shows something else than what will be manufactured

## Appendix A: Default keys

These are the defaults of KiCad 11 for the main commands. Users can change all of them. The same key
can mean different things in the two editors, and even while a tool is active.

### In all editors

| Command | Key | On macOS, if different |
|---|---|---|
| Undo | Ctrl+Z | |
| Redo | Ctrl+Y | Cmd+Shift+Z |
| Cut, copy, paste | Ctrl+X, Ctrl+C, Ctrl+V | |
| Paste special | Ctrl+Shift+V | |
| Duplicate | Ctrl+D | |
| Delete | Delete | |
| Select all, select nothing | Ctrl+A, Ctrl+Shift+A | |
| Find, find and replace | Ctrl+F, Ctrl+Alt+F | |
| Zoom in, zoom out | F1, F2 | Cmd++, Cmd+- |
| Zoom to fit | Home | Cmd+0 |
| Zoom to objects | Ctrl+Home | |
| Center on the cursor | F4 | |
| Redraw | F5 | Cmd+R |
| Move the cursor, ten steps at once | Arrow keys, Ctrl + arrow keys | |
| Pan | Shift + arrow keys | |
| Click, double click | Enter, End | |
| Next grid, previous grid | N, Shift+N | |
| Quick grids | Alt+1, Alt+2, and Alt+4 to change between them | |
| Turn off grids for kinds of items | Ctrl+Shift+G | |
| Change units | Ctrl+U | |
| Measure | Ctrl+Shift+M | |
| Turn left, turn right | R, Shift+R | |
| Move | M | |
| Properties | E | |
| Highlight net, clear | `` ` ``, `~` | |
| List of hotkeys | Ctrl+F1 | |

### Schematic editor

| Command | Key | On macOS, if different |
|---|---|---|
| Drag | G | |
| Mirror left to right, top to bottom | X, Y | |
| Arrange fields | O | |
| Edit reference, value, footprint | U, V, F | |
| Place a symbol, a power symbol | A, P | |
| Wire, bus, graphic line | W, B, I | |
| Take a wire out of a bus | C | |
| Bus entry | Z | |
| Junction, no-connect | J, Q | |
| Label, global, hierarchical | L, Ctrl+L, H | |
| Sheet, text | S, T | |
| Repeat the last item | Insert | F1 |
| Next line mode | Shift+Space | |
| Other bend, while drawing | / | |
| Take back the last segment | Backspace | |
| Leave a sheet | Alt+Backspace | |
| Previous sheet, next sheet | Page Up, Page Down | |
| Hierarchy panel | Ctrl+H | Option+H |
| Select the connection | Ctrl+4 | |
| Datasheet | D | |

### Board editor

| Command | Key | On macOS, if different |
|---|---|---|
| Flip | F | |
| Drag with 45° angles, drag freely | D, G | |
| Move one after another | Ctrl+M | |
| Move by exact numbers | Shift+M | |
| Find a footprint and move it | T | |
| Place a footprint | A | |
| Lock or unlock | L | |
| Route a track, a differential pair | X, 6 | |
| Tune the length of a track, a pair, and its skew | 7, 8, 9 | |
| Via, or other layer | V | |
| Next width, previous width | W, Shift+W | |
| Finish the track, while routing | F | |
| Select the connection, more with each press | U | |
| Fill all zones, remove fills | B, Ctrl+B | |
| Draw a zone, a rule area | Alt+Z, Ctrl+Shift+K | |
| Front, back copper | Page Up, Page Down | |
| Next layer, previous layer | +, - | |
| High contrast | H | |
| How tracks are shown | K | |
| Delete the whole track | Shift+Delete | |
| Add a corner | Insert | F1 |
| Snap to all layers or the active one | Shift+S | |
| Restriction of angles | Shift+Space | |
| Update from the schematic | F8 | |

## Appendix B: Numbers in one place

| What | Value |
|---|---|
| Pixels for each inch at zoom factor 1 | 91 |
| Distance before a press becomes a drag | 8 pixels, or the system's setting |
| Time before the button held still opens the menu | 500 ms |
| Movement after this time is a drag on macOS | 300 ms |
| A repeated key is dropped if no longer held, within | 250 ms |
| Margin around the selection in which a drag moves it | 20 pixels |
| Distance to an outline that a move holds on to, if nothing else is near | 50 pixels |
| Extra distance to leave a snap point | 5 pixels |
| How near a line counts as hit in schematics | 6 pixels |
| Reach of the pointer on boards | 5 pixels |
| Jump in area that separates candidates on boards | 1.5 times |
| Coverage from which a footprint is dropped | 70% |
| Entries in the menu to choose from | 100 |
| Smallest accelerated zoom step | 1.05 |
| Smallest step of zoom keys | 1.3 |
| Steps that a fast cursor key moves | 10 |
| Grids of the schematic editor | 100, 50, 25, 10 mil; default 50 |
| Offset for repeated items | 0 to the right, 100 mil down |
| Marks of loose ends: wires, pins | 12 mil square, 15 mil radius |
| Glow around the selection, around highlighted nets | 3 mil + 3 pixels, 2 mil + 2 pixels |
| Distance of arranged fields from the body: beside, above, or below | 25 mil, 15 mil |
| Inactive layers in dimmed mode | 20% of their color |
| Lowest opacity of a layer | 0.2 |
| Autosave after a change | 5 s |
| Longest delay of an autosave during a command | 60 s, or 12 times the interval if that is longer |
| Steps to undo | No limit |
