# Architecture

This is the plan for serving Cirtoverria through a web UI: what runs where, how editing and storage
work, and the order things get built in. The `cva-kicad-*` crates exist today. Everything else
named here is planned unless [Order of work](#order-of-work) says it is done.

## Goals

- Display schematics, symbols, footprints, and boards.
- Edit them, with several people in the same project at once.
- Load and save them in different places: a server's local disk, S3 or similar object storage, or
  the user's own machine.
- Export them to other formats and other storage locations.
- Work offline for extended periods in a desktop application.

A deployment can offer only some of these. A PCB house, for example, might only display designs.

## Overview

The **server** holds the design. It loads, parses, edits, saves, and exports. The **browser** draws
what the server sends and handles the pointer and keyboard. The desktop application is the same
server and the same UI in one [Tauri](https://tauri.app) process.

```
Browser or Tauri webview: TypeScript UI, WebGL2 drawing
        │
        │  open project, get scene, send command, receive changes, save, export
        │
Server, or the same code inside Tauri
        ├─ Live documents: one per open project, shared by everyone in it
        ├─ cva-kicad-* crates: parse, resolve, annotate, connect, write
        └─ Storage: local disk or S3
```

A **shared server** is never reached directly. Nginx is in front of it, for HTTPS, and then a proxy
that signs users in. Folders, and who can do what, are in a database, the catalog. On a local
computer, there is none of this. See [Permissions](#permissions).

| Server                              | Browser                               |
| ----------------------------------- | ------------------------------------- |
| Load, parse, save, export           | Draw, pan, zoom, show and hide layers |
| Apply commands, undo, work out nets | Hover, select, snap to the grid       |
| Produce scenes and changes to them  | Preview drags and wires being drawn   |

Nothing that follows the pointer waits for the network. While something is dragged, the browser
moves its drawing; on release it sends one command, such as "move these items by this much".

### Why the server holds the design

- Large boards are heavy. In a test on one Mac, KiCad's `jetson-agx-thor-baseboard` demo (an 85 MB
  board) parsed in 1.2 s natively. In WebAssembly it took 6.2 s and about 1 GB of memory.
- One authoritative copy makes collaboration, validation, and saving much simpler.
- View-only sites do not have to send the KiCad files. The geometry is still visible, so this is
  not copy protection.

The cost is a server with state. Open projects live in memory, so they need eviction when idle,
recovery after a crash, and, with more than one server process, routing to the process that has
them. A server that opens files from strangers also needs limits on size, memory, and time. There is
none on time yet, and a project can be made to take much longer to load than others of its size.
Before a server is open to strangers, it should load projects in a process that it can stop.

All crates but the server, its storage on disk, its catalog in PostgreSQL and the command for that
still build for WebAssembly, and CI checks it.
That keeps open the option of running commands in the browser too, if waiting for the server ever
feels slow.

## Crates

Core crates do no waiting: no async runtime, no network, and no UI. They also take times and new
UUIDs from their caller, so that the same input always gives the same result.

| Crate                       | Purpose                                                                                                                                                      |
| --------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `cva-scene`               | A drawing as shapes on layers, with the ID of the item each belongs to, what differs between two drawings, and a compact, versioned transfer format for both |
| `cva-stroke-font`         | KiCad's text shapes and measurements                                                                                                                         |
| `cva-kicad-scene-*`         | Scenes from symbols, schematics, footprints, and boards                                                                                                      |
| `cva-image-header`        | The size and resolution of images, without decoding them                                                                                                     |
| `cva-point-tree`          | Finding the points on a line among many others                                                                                                               |
| `cva-scene-svg`           | SVG from scenes, for export and for tests without a browser                                                                                                  |
| `cva-kicad-edit`            | Commands, how they apply, and undo                                                                                                                           |
| `cva-kicad-symbol-search`   | Finding symbols in libraries                                                                                                                                 |
| `cva-live`                | Projects as viewers see them, drawn, with numbered revisions and the changes between them                                                                    |
| `cva-storage`             | The async storage interface, with local disk (`cva-storage-disk`) and S3 in crates of their own                                                            |
| `cva-access`              | What somebody can do, worked out from grants and folders                                                                                                   |
| `cva-identity`            | Who somebody is, worked out from the signed token that the proxy of a shared server sends                                                                  |
| `cva-catalog`             | The async interface for folders, grants, and users, with PostgreSQL in a crate of its own                                                                  |
| `cva-admin`               | The command of whoever runs a shared server: the tables of the catalog, its folders and projects, and the first grants                                    |
| `cva-protocol`            | What the server and its viewers send each other, with examples that both sides are tested with                                                               |
| `cva-server`              | HTTP and live updates, checking who sent a request, and permissions                                                                                          |
| `web/`                      | The TypeScript UI, including an embeddable viewer                                                                                                            |

This repository is under the GPL, version 3 or later, except for the glyphs in `cva-stroke-font`. They
are under CC0, as the font's author intended. KiCad's `newstroke_font.cpp` is under the GPL, so the
glyphs must not be taken from it. The sources it is made from are under other licenses:

- The Newstroke font, with kana and full-width forms, is under CC0. `cva-stroke-font` has its own
  program that generates our glyphs from these sources.
- Chinese ideographs come from a font under the SIL Open Font License, which does not allow
  changing them to CC0. For now they are drawn as boxes of the right width. A separate
  crate under that license can add them later.

## Collaboration

Editing is built for several people from the first command, because undo, saving, and reconnecting
are hard to change later. Features people see, such as a list of who is here, can come later.

**One live document.** Everyone in a project shares one document on the server. The server applies
commands one at a time and numbers each resulting revision. Clients never change the document
themselves; they send commands and receive changes.

**Commands state intent.** A command names items by UUID and says what to do: "move these by this
much", not "replace this sheet". It also carries an ID, so that sending it again after a dropped
connection does not apply it twice. The revision its sender had seen is not needed: a command says
what it needs to find, and is rejected if that is gone.

| What two people do                     | Result                    |
| -------------------------------------- | ------------------------- |
| Change different properties of an item | Both changes stay         |
| Change the same property               | The later command wins    |
| Change an item someone just deleted    | Rejected, with the reason |

**Undo is per person.** Undo is a new command that reverses that person's last one. It never goes
back to a snapshot, which would undo other people's work. If someone has since changed the same
thing, undo says so and leaves it alone.

**Annotation is a command.** Symbols are placed unannotated (`R?`), as in KiCad, so placing them at
the same time cannot conflict. Annotating is a single command that the server applies to the current
revision.

**Unsaved work is on the disk.** After each command, and before it is answered, the server writes
the schematics with unsaved changes to a directory of its own on the local disk, all at once. After
a crash, they take the place of the stored files. If those are others by then, the changes are set
aside instead, and the user is asked whether to restore or discard them (see
[project IDs without a catalog](permissions.md#project-ids-without-a-catalog)). The directory also
has the IDs of the last commands, so that one that is sent again is not carried out twice. A log of the commands to carry
out again was the first plan. The files are simpler: there is nothing to repeat, they do not grow
with time, and they still work after the server was updated. What they do not have is what each
person can undo, so that is lost in a crash. A client that reconnects catches up from the last
revision that it saw, or loads the drawing again.

**Derived data comes from the server.** Nets, junctions, and wire cleanup are worked out after a
command is applied, so everyone gets the same answer.

The server orders commands, so this does not use CRDTs (data structures that merge without a
server). They would allow merging long offline edits, but a merge can satisfy a CRDT and still be a
wrong circuit.

Valid commands can also combine badly: two edits can short two nets together. The server can report
that nets changed, but people have to decide what is right.

### Pointers, highlights, and comments

- **Your own pointer** stays in the browser.
- **Live highlights and selections** are optional. They are sent to others but are not commands, and
  they are not logged or saved.
- **Comments and markup** are saved in a file of our own beside the project, never in KiCad's files.
  Each is attached to an item's UUID and a position. If the item is deleted, the comment is kept and
  shown as detached.

## Storage

Saving writes the schematics that have changed, for one revision of the document, in the format of
the newest KiCad. For each, the server knows the stored version that the changes started from. If
one is another by now, saving reports a conflict and writes nothing, unless the user says to
overwrite that file. In projects from KiCad 7 and before, the first edit changes all files, since
what is in the root matters for the others there. Bus aliases move from the schematics to the
project file, and references and page numbers from the root to the sheets. So the project file is
saved first and the root last, and saving stops at the first file that cannot be written. Whatever
was saved until then, the files in the storage still have all of this, unless two roots are sheets
of each other. Embedded fonts and files go the other way, from the sheets to the first root, so they
also stay in the sheets that had them. KiCad reads them from there as well.

The files of such a project only count as saved once all of them are. Those that were written
before saving stopped stay among the changes that are not saved, with what was written as the
version that they started from. So if another program changes one of them before the rest is saved,
that is a conflict too, and what had moved to that file is not lost with the next save.

**Local disk.** A project stays an ordinary KiCad directory that KiCad can open. Each file is
replaced atomically, but a crash can leave a save of several files half done; the server then still
has the rest as unsaved changes. If KiCad or another program changes the files, the project is
reloaded. Schematics with unsaved changes stay as they are here. If such a file is one that was
changed, the user is asked which to keep. After a reload, nobody can undo what was before it, unless
only the board has changed.

**S3.** Files are stored by content hash. A manifest lists the files of each revision, and a pointer
to the current manifest is replaced with a conditional write. This makes saving several files atomic
and keeps history. The objects are not a browsable KiCad directory; `.cva` packages are for import
and export. Other storage with the interface of S3 works too, if it has conditional writes.

**Git** on another server may be added later, as another place that keeps history. It has a low
priority.

**Export.** Formats such as `.cva`, BOM, netlist, and SVG are produced on the server. So are copies
to other storage locations, which keeps their credentials out of the browser.

## Permissions

[permissions.md](permissions.md) has the plan. In short:

- **Projects are in folders.** Users and groups get grants on either. A grant allows actions with
  names such as `project:Edit`, one by one or as a bundle: Viewer, Commenter, Editor, or Admin. A
  grant on a folder applies to everything below it, or to this folder only. An item can stop
  inheriting. There are no denials.
- **Everyone and AuthenticatedUsers are built-in groups.** Everyone includes people who have not
  signed in, if the server allows that. A claim in the token says who can assume the role
  SystemAdministrators, for which they have to sign in again.
- **A proxy signs users in** with OpenID Connect, and adds a signed token to their requests. It is
  oauth2-proxy at first, but others will do. The server has no passwords and no sessions. It checks
  the token.
- **The catalog is in PostgreSQL.** On AWS, that is Aurora DSQL, which costs nothing while nobody
  uses it. The storage only has contents.
- **The server checks every request and command,** and the UI hides what is not allowed. If access
  is taken away, open connections notice.

A view-only site can also publish scenes as static files and run no server.

## Desktop and offline use

The Tauri application must be fully usable offline for hours at a time. It runs the server code in
its own process with projects on the local disk. So:

- The UI, fonts, and everything else it needs are part of the application, not fetched.
- Opening, editing, saving, and exporting local projects never needs a network or a sign-in.
- Libraries are read from the local disk.
- Unsaved changes are on the local disk, so a crash offline loses no work.

This covers projects stored locally. Taking a project from a shared server offline works through a
local copy, which can be saved back if nobody has changed the project in the meantime. If someone
has, saving reports a conflict, and merging is manual.

The page reaches the server through a port that only this computer can reach, since Tauri's
protocols for pages of its own have no WebSockets. Other programs and users of the computer can
reach it too, so the application needs a secret that only its page has.

Electron is not supported. A trial, `crates/cva-desktop`, shows that WebKitGTK, the webview Tauri
uses on Linux, can draw schematics with WebGL2, follow changes, and be used with the mouse. CI
checks that on Ubuntu by the colors on the screen. A sheet with 20,000 wires took about 40 ms per
frame there, without a graphics processor. The trial says nothing about real graphics hardware:
Tauri [reports](https://tauri.app/develop/debug/linux-graphics/) blank or flickering windows, mostly
with NVIDIA, which has to be tried on such computers before a release. If that cannot be solved,
Electron can run the server as a separate process instead.

## Choices made

- **TypeScript for the UI.** Panels, text entry, accessibility, and embedding are easier there. What
  a design means stays in Rust.
- **WebGL2, not WebGPU.** WebGPU is reported to be missing from WebKitGTK, which Tauri uses on
  Linux. WebGL2 works there.
- **Schematics are edited before boards.** Interactive routing and design rule checks are projects of
  their own.
- **Sign-in is not our code.** Mistakes in such code are the worst kind, and that of oauth2-proxy
  has been tried by many. SAML is left out for now. If a customer needs it, something in front can
  translate it to OpenID Connect.
- **PostgreSQL for the catalog,** and not DynamoDB, which is only on AWS. With Aurora DSQL, a server
  that is hardly used costs as little, and there is one implementation instead of two.
- **One server process at first.** It has every open project. Routing between processes waits until
  it is needed.

## Order of work

1. **Core preparation.** _Done:_ `ProjectLoader`, which loads a project without doing the reading;
   file access by bytes, with kinds of errors and removal; lenient board reading, which keeps items
   it cannot read; and a WebAssembly build in CI.
2. **Scenes.** _Done:_ the transfer format, the font, symbols, and schematics, with the colors,
   widths, and dashes of net classes, and SVG output compared with `kicad-cli`'s. The frame around
   the page is still missing.
3. **Viewer.** A read-only server on local disk and the web viewer. The protocol has revision numbers
   and live changes from the start. _Done:_ the server, which has no sign-in yet and so only listens
   on its own computer unless told otherwise, the web viewer, and a trial of Tauri on Linux.
4. **Footprints and boards** in the viewer. _Done:_ scenes of both, compared with `kicad-cli`'s
   output, and boards in the server and the viewer, with a limit on the memory for reading them.
   Footprints are only shown on boards until there are libraries to open.
5. **Editing** of schematics, in four parts, with one pull request each. Tests run several simulated
   clients with interleaved commands, undo, and dropped connections, and check that all end with the
   same document.
   1. **Commands.** _Done:_ moving, deleting, wires, properties, how commands apply, and undo per
      person, in `cva-kicad-edit`, without a server.
   2. **Server.** _Done:_ edits over the live connection, unsaved changes on the local disk, saving,
      and conflicts. Anyone who can reach a server with editing can edit, as there is no sign-in
      yet, so this is off unless the server is started with `--edit`. KiCad's lock files are not
      looked at.
   3. **Web viewer.** _Done:_ selecting, dragging, properties, wires, undo, and saving. The page
      asks the server for the fields of an item when it is selected, as scenes only have what is
      drawn.
   4. **Placing symbols.** _Done:_ symbols from the libraries of the project and of the server
      (`--symbols`), annotating them, rotating and mirroring, labels, and cutting out the wire under
      a symbol with two pins. The server draws what something will look like before it is placed.
6. **Permissions management**. KiCad does not model permissions at all; however, a cloud-based
   server will have connections from various users, who may not have full access to all documents.
   Further, a user may come in unauthenticated and unrecognized; unless what they want is open to
   everyone, a proxy in front of the server sends them to a login server that provides OpenID
   Connect (OAuth2) authentication, and then back to the page that they wanted. We will NOT support
   username/password logins that are stored locally or sent to LDAP.

   Local desktop builds will have this disabled; we will use regular filesystem permissions.

   A server with sign-in [only runs on Linux](permissions.md#shared-mode).
   [permissions.md](permissions.md#9-order-of-work) has the parts. The first is done: projects can
   no longer read and overwrite each other's files.
7. **S3,** or storage that is compatible with it, with earlier versions of projects, and a trash for
   those that were deleted.
8. **Tauri application,** with the page built in, a secret for its server, and tests with no network
   and on real graphics hardware.
9. **Later:** who is here, shared highlights, comments, board editing, and more than one server
   process.
