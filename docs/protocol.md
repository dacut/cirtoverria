# The viewer protocol

This document describes how a Cirtoverria server and its viewers talk to each other, in enough
detail to write either side in any language without looking at our code. It covers the HTTP
requests, the WebSocket, every message and its fields, the order in which things can arrive, and
what to do when something fails.

What is easy to get wrong is marked like this:

> **Pitfall:** Something that works in a simple test and fails later.

## Contents

1. [About this document](#1-about-this-document)
2. [Overview](#2-overview)
3. [Conventions](#3-conventions)
4. [HTTP requests](#4-http-requests)
5. [The WebSocket](#5-the-websocket)
6. [Following a project](#6-following-a-project)
7. [Commands](#7-commands)
8. [Edits](#8-edits)
9. [Losing the connection](#9-losing-the-connection)
10. [Limits and timeouts](#10-limits-and-timeouts)
11. [Security](#11-security)
12. [Writing a viewer](#12-writing-a-viewer)
13. [Writing a server](#13-writing-a-server)
14. [Appendix A: A whole session](#appendix-a-a-whole-session)
15. [Appendix B: Test data](#appendix-b-test-data)

## 1. About this document

### Which version it describes

Protocol version **5**, as of January 2027. The version is one whole number. There is no
negotiation and no compatibility between versions: a viewer only works with a server whose
[`protocolVersion`](#get-apisession) is the same as its own.

Version 4 had no [connections that have to be renewed](#post-apirenew): no `/api/renew`, and no
`connection`, `signInAgain`, or `noLongerAllowed` message. Version 3 did not say whether the
[IDs of projects last](#projects-and-their-files). Version 2 named a project by the path of its
project file, and files by their paths in the server's storage. It had no [`restore`](#restore),
and nothing was set aside. Version 1 was the same as that, but had other names for the two headers
of a scene.

### What it does not cover

- **The bytes of scenes and scene changes.** The protocol carries them without looking inside. They
  are a format of their own, with a version of its own, described in
  [The scene format](scene-protocol.md). A viewer that draws anything needs that format too.
  [Scenes](#scenes) says what the protocol expects of it.
- **The web viewer's files.** A server can serve them from the same address. Everything outside
  `/api/` is not part of the protocol.
- **KiCad's rules.** [Edits](#8-edits) says what each command means. Which junctions an edit adds,
  or which number a symbol gets, is for the server to decide, and viewers only see the result.

### How to read it

- **Must** is what the other side relies on.
- **Should** is advice with a reason.
- **Reference server** and **reference viewer** are the ones that this protocol was made for. What
  they do is one way to do it. Do not rely on it from the other side.

Statements about the reference server were checked against its code, and most of those about
responses and the order of messages also by sending requests to a running one.

## 2. Overview

The server holds the design. A viewer asks for a drawing, shows it, and is then told what changes.
If it is allowed to, it sends commands, and sees their effect in the same way as everybody else.

| Term | Meaning |
|---|---|
| **Project** | A KiCad project, named by an [ID](#projects-and-their-files) that the server gives it |
| **Drawing** | Something in a project that is shown: one use of a schematic sheet, or the board |
| **Scene** | What a drawing looks like, as bytes in a format of its own |
| **Revision** | A number that rises each time anything in an open project changes |
| **Instance** | A random ID for one run of revision numbers |
| **Position** | An instance and a revision together |
| **Item** | Something on a sheet, such as a wire or a symbol, named by its UUID |
| **Author** | A UUID that says whose commands can be undone together |

There are two channels:

- **HTTP** `GET` requests for what a viewer needs as a whole: lists, project descriptions, scenes.
  One `POST` request keeps a connection open, where users sign in.
- One **WebSocket** per open project, for changes, commands, and their answers.

```
Viewer                                        Server
  │  GET /api/session                           │   same version? what is allowed?
  │  GET /api/project?project=P                 │   which drawings are there?
  │  WebSocket /api/live?project=P              │
  │ ◄──────────────────────── project           │   the description is as of revision 1
  │  GET /api/scene?project=P&drawing=D         │   the scene, at revision 1
  │  watch D, from revision 1 ────────────────► │
  │  command: move an item ───────────────────► │
  │ ◄──────────── change to D, from 1 to 2      │   binary
  │ ◄──────────────────────── done, revision 2  │
  │ ◄──────────────────────── project           │   the project now has unsaved changes
  │  GET /api/project?project=P                 │
```

## 3. Conventions

### JSON

All messages are JSON in UTF-8, except scenes and [scene updates](#scene-updates).

- Names of members and values of enumerations are in `camelCase`.
- Where something can be one of several kinds, a member says which: `type` in messages, commands,
  edits, and new items, and `kind` in drawings. It is next to the other members, not around them.
  The order of members does not matter.
- What is absent is `null`, and the member is still there.
- Whole numbers have to be written as such. `7.0` and `"7"` are not `7`.

How to treat what is not as described:

| Case | Receiver |
|---|---|
| A member that it does not know | Should ignore it. The reference server does |
| The same member twice | The reference server refuses it |
| A required member is missing or has the wrong type | A server refuses the message |
| An unknown `type` | A server refuses the message |
| An unknown [permission](#get-apisession) or [item kind](#get-apiitem) | A viewer must accept it |

> **Pitfall:** The reference server treats a missing member that could be `null` as `null`. So a
> `setField` without `value` [removes](#setfield) the field. Always send all members.

### Numbers

| Name here | JSON |
|---|---|
| `u64` | A whole number from 0 to 2⁶⁴ − 1. Real revisions stay far below 2⁵³ |
| `u32` | A whole number from 0 to 2³² − 1 |
| `i32` | A whole number from −2³¹ to 2³¹ − 1 |
| `number` | Any number, such as `297` or `297.0` |
| `[i32, i32]` | An array of exactly two |

### UUIDs

IDs of commands, authors, items, and instances are UUIDs. Send them in lower case with hyphens, as
in `5c0f6ac6-5e0c-4c8c-9a6b-000000000001`. The server always writes them that way.

New ones must be unique. Use version 7 or version 4. The server does not ask for either, but it
refuses [some IDs for new items](#add). Version 7 says when an ID was made, and IDs of items are
saved in the project's files, so use version 4 if that is nobody's business.

> **Pitfall:** The reference server also reads UUIDs in upper case, without hyphens, and in braces,
> and even takes one to eight hex digits, which are timestamps from old KiCad files. But it answers
> with the usual form. If a command's ID was sent in another form, the answer has an ID that the
> viewer does not find among those it sent.

### Projects and their files

A project is named by an ID that the server gives it, in the [list of projects](#get-apiprojects).
Viewers must not look into it. It says nothing about where the project is, so a server can move
and rename projects without anything changing for viewers.

**How long an ID lasts depends on the server,** which says so in
[`projectIdsLast`](#get-apisession). One with a catalog of its projects keeps them for good, and so
does the reference server when it is started with one. Without, it makes up an ID when it first
lists a project, and only keeps it until it stops. After that, a request with the ID gets the
status 404, as for any ID that the server does not know. A viewer that had the project open then
[looks for it again](#9-losing-the-connection).

Where IDs last, 404 for the ID of a project that a viewer had open says that the project is gone.
Another project can be where it was by then. A viewer must not go on with that one. Only 404 for a
request that names the project says this. For [`/api/session`](#get-apisession), it is from
something on the way to the server.

A project that is gone keeps its ID for as long as the server knows it, and has it again when it is
back. To the server, a disk that was unplugged looks the same as a deleted project.

Files of a project are named by their path from the directory of the project, with `/` between the
steps, as in `demo.kicad_sch` or `sheets/power.kicad_sch`. Where a server lets projects share files
with others, a name can start with `../` for each step out of that directory. Otherwise, a name
does not

- start or end with `/`, or have an empty step, or
- have the steps `.` or `..`.

Nothing in the protocol says where a project or a file is in the server's storage, except
[`path`](#get-apiprojects), which is only for people. Texts for people can still have such paths in
them, and so can the IDs of drawings, which viewers do not look into either.

### Coordinates

Positions and distances are `[x, y]` in the units of the sheet's scene, with *y* pointing down. The
scene says how many units there are in a millimeter. For schematics, that is 10,000 today, so
`[12700, 0]` is 1.27 mm to the right. Viewers should use what the scene says.

### Scenes

The protocol needs these things from the scene format:

- A whole scene can be decoded on its own.
- A change can be applied to the scene that it is for, and gives exactly the scene that the server
  has.
- It says how many units there are in a millimeter.
- Items in the scene of a sheet have the 16 bytes of their UUID as ID, in the order in which they
  are written. Commands name the items by it.

Everything else is opaque here.

### Positions

A position is an `instance` and a `revision`. Where it is part of something else, these two are
members of that, not in an object of their own:

```json
{ "type": "project", "instance": "0b2f6a52-52a1-4a0e-a2f4-3c4d1d4f6a10", "revision": 7 }
```

- The numbers start over each time the server opens the project, with another instance. The
  reference server closes a project once nobody has used it for a minute, so this is not only
  after a restart.
- Two revisions can only be compared if they have the same instance.
- Within an instance, the number only rises. One revision can have the effect of several commands.
- Revisions are for the project as a whole. A drawing's scene is the same in many of them.

> **Pitfall:** Compare instances first. Revision 7 of another instance says nothing about revision 7
> of this one, however alike they look.

## 4. HTTP requests

| Request | Parameters | Response |
|---|---|---|
| [`GET /api/session`](#get-apisession) | | Version and permissions |
| [`GET /api/projects`](#get-apiprojects) | | List of projects |
| [`GET /api/project`](#get-apiproject) | `project` | Description of a project |
| [`GET /api/scene`](#get-apiscene) | `project`, `drawing` | A scene, with its position |
| [`GET /api/item`](#get-apiitem) | `project`, `drawing`, `item` | Text and fields of an item |
| [`GET /api/symbols`](#get-apisymbols) | `project`, `search` | Symbols in libraries |
| [`GET /api/preview`](#get-apipreview) | `project`, `item` | A scene of a new item |
| [`GET /api/live`](#5-the-websocket) | `project` | A WebSocket |
| [`POST /api/renew`](#post-apirenew) | `connection` | Nothing. The WebSocket goes on |

### Parameters

Parameters are in the query, encoded as in HTML forms (`application/x-www-form-urlencoded`). All of
them are required. Names that are not known are ignored, and the same name twice is an error.

> **Pitfall:** In this encoding, `+` is a space. Drawing IDs can contain `#`, `&`, `+`, and `%`. Use
> a function that encodes form parameters, and do not put strings together.

### Responses

JSON has the type `application/json`, and scenes `application/octet-stream`. Responses must not be
cached (`cache-control: no-store`), since the next one may be different. The reference server speaks
HTTP/1.1 and does not compress anything. A proxy in front of it can do both differently.

### Errors

Any status other than 200 (101 for the WebSocket, and 204 for `/api/renew`) is an error, and the
body says why:

```json
{ "error": "there is no such project" }
```

`error` is English text for people. Its wording can change at any time, so programs must only look
at the status. A proxy can answer with something else, so viewers must cope with a body that is not
JSON.

| Status | Meaning | Trying again |
|---|---|---|
| 400 | A parameter is missing, twice there, or malformed. Where users sign in, also if a header that says who is there is there twice | Does not help |
| 401 | Nobody is signed in, or their session has ended. Only a server where [users sign in](#11-security) says this, and for nothing else | After signing in |
| 403 | The server may not read a file, the WebSocket or `/api/renew` is asked for by [another site](#11-security), or the user is blocked on this server | Does not help |
| 404 | There is no such project, drawing, item, library, symbol, connection, or address, or nothing can be edited here. The server also says this for the ID of a project that it [no longer knows](#projects-and-their-files) | Once the project changes, or with the ID that the project has now |
| 405 | Not a `GET` (or `HEAD`) request, or for `/api/renew`, not a `POST` request | Does not help |
| 413 | The project or library is larger than the server allows | Once the files change |
| 421 | The server does not go by the name in the `Host` header | Does not help |
| 422 | The project, library, or item was found but makes no sense | Once the files change |
| 500 | A mistake or problem in the server, also in how its sign-in is set up | May help |
| 503 | Too many projects or viewers, or the storage, the catalog, or the login server is gone for now | Later |

A project is opened by the first request that names it, and that request waits until it is loaded.
For large projects, this can take many seconds.

### `GET /api/session`

What the server is, and what the user can do.

```json
{
  "protocolVersion": 5,
  "projectIdsLast": false,
  "permissions": ["view", "edit", "save"],
  "user": null
}
```

| Member | Type | Meaning |
|---|---|---|
| `protocolVersion` | `u32` | The version. If a viewer has another, it must stop here |
| `projectIdsLast` | boolean | Whether a project [keeps its ID](#projects-and-their-files) for good. If not, the server gives it another one when it is started again |
| `permissions` | list of strings | What the user can do |
| `user` | object or `null` | Who the user is, on a server where [users sign in](#11-security). `null` where nobody does. Servers from before January 2027 leave it out |

Where users sign in, only somebody who is signed in gets this response, and `user` says who:

```json
{
  "id": "5f0c6a1e-9b2d-4c3e-8f4a-1b2c3d4e5f60",
  "name": "Ada Lovelace",
  "address": null,
  "sessionEnds": 1800028800,
  "groupsKnown": true
}
```

| Member | Type | Meaning |
|---|---|---|
| `id` | string | What tells the user from all others on this server, for good |
| `name` | string or `null` | What they are called, if the login server says so |
| `address` | string or `null` | Their address, if the login server says that it is theirs |
| `sessionEnds` | `u64` | When they have to sign in again at the latest, in seconds since 1970 |
| `groupsKnown` | boolean | Whether the server knows which groups they are in. If not, what is shared with a group is not for them, and the viewer should say so |

| Permission | Allows |
|---|---|
| `view` | Seeing projects |
| `edit` | Changing projects, for everybody who has them open |
| `save` | Writing the changes to the project's files, or discarding them |

Viewers should not offer what is not allowed. The server checks each command anyway. The reference
server gives everybody either `view` only, or all three.

Request this first, and again each time the connection was lost, since the server can be another by
then.

### `GET /api/projects`

The projects that can be opened.

```json
[{ "id": "8a4b2c1e-3d5f-4a6b-9c7d-0e1f2a3b4c5d", "path": "demo/demo.kicad_pro", "name": "demo" }]
```

| Member | Type | Meaning |
|---|---|---|
| `id` | string | The [ID](#projects-and-their-files) of the project, for the parameter `project` |
| `path` | string | Where the project is, for people, with `/` between the steps: its project file in the server's storage, or, with a catalog, the names of the folders that it is in and its own. Nothing is asked for with it |
| `name` | string | The name to show |

A project in the list can still fail to open.

A project keeps its `id` from one list to the next. A viewer whose server only keeps IDs until it
stops can keep `path` with the ID, to find the project again after that. Two projects never have
the same `path` at the same time. With a catalog, a project gets another `path` when it or a folder
above it is renamed or moved, and its `path` can be that of another project later. So where
[IDs last](#get-apisession), a viewer must not find a project by its `path`.

### `GET /api/project`

What there is to know about a project, besides its scenes.

```json
{
  "instance": "0b2f6a52-52a1-4a0e-a2f4-3c4d1d4f6a10",
  "revision": 7,
  "name": "demo",
  "error": null,
  "problems": ["demo/none.kicad_sch (used by demo/demo.kicad_sch) does not exist"],
  "unsaved": ["demo.kicad_sch"],
  "conflicts": [],
  "setAside": [],
  "drawings": [
    {
      "id": "demo/demo.kicad_sch",
      "name": "demo",
      "file": "demo.kicad_sch",
      "size": [297.0, 210.0],
      "kind": "sheet",
      "page": "1",
      "parent": null
    },
    {
      "id": "demo/demo.kicad_sch/5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e",
      "name": "Power",
      "file": "none.kicad_sch",
      "size": null,
      "kind": "sheet",
      "page": "2",
      "parent": "demo/demo.kicad_sch"
    },
    {
      "id": "demo/demo.kicad_pcb",
      "name": "demo",
      "file": "demo.kicad_pcb",
      "size": [420.0, 297.0],
      "kind": "board"
    }
  ]
}
```

| Member | Type | Meaning |
|---|---|---|
| `instance`, `revision` | position | The latest revision of the project, which this describes |
| `name` | string | The project's name |
| `error` | string or `null` | Why the project could not be loaded again when its files last changed. Everything else, and all scenes, are then from before that |
| `problems` | list of strings | What went wrong while loading, for people. The rest did load |
| `unsaved` | list of [file names](#projects-and-their-files) | Files with changes that are not saved |
| `conflicts` | list of file names | Those of `unsaved` that somebody else has changed in the storage since |
| `setAside` | list of file names | Files with changes that the server has [set aside](#restore). They are not in what is shown |
| `drawings` | list | The sheets, in the order of their pages, and then the board if there is one |

Members of a drawing:

| Member | Type | Meaning |
|---|---|---|
| `id` | string | What tells the drawing from others in the project |
| `name` | string | The name to show |
| `file` | [file name](#projects-and-their-files) | The file that it is from. Several sheets can have the same |
| `size` | `[number, number]` or `null` | Width and height of the page in millimeters. `null` if the file could not be read. The scene is empty then |
| `kind` | `"sheet"` or `"board"` | What it is |
| `page` | string | Sheets only: the page number, which can be any text |
| `parent` | string or `null` | Sheets only: the `id` of the sheet that this one is in, or `null` at the top level |

Drawing IDs are opaque. Viewers must not take them apart, and should use `parent` for the hierarchy.
A server must keep the ID of a drawing the same when drawings are added, removed, renamed, or put in
another order, and should do so after a restart. The reference server uses the file of the top-level
sheet followed by the UUIDs of the sheets on the way, and the file for a board. If two would be the
same, it adds `#2` and so on.

### `GET /api/scene`

The scene of a drawing as it is now. The body is the encoded scene. Its position is in two headers:

```
HTTP/1.1 200 OK
content-type: application/octet-stream
cirtoverria-instance: a6498aff-3f2e-46ca-b23f-1e271db5243b
cirtoverria-revision: 1
```

The revision is the project's latest, even if the drawing last changed long before.

A server must send both. If one is missing, or is not an instance or a revision, a viewer must treat
the scene as one that could not be loaded: it could not tell which changes the scene already has. It
must not ask again without another reason to, such as a `project` message or the user, as the next
answer is likely to be the same.

A scene can also have a valid position that is not the server's, such as from a cache or from another
server behind the same address. See [`reload`](#reload) for how to notice that.

### `GET /api/item`

What a user can see and change about an item on a sheet. Only where projects can be edited.
`drawing` is the use of the sheet that the user sees, and `item` the UUID.

```json
{
  "instance": "0b2f6a52-52a1-4a0e-a2f4-3c4d1d4f6a10",
  "revision": 7,
  "kind": "label",
  "text": "RESET",
  "fields": [{ "name": "Netclass", "value": "Slow" }]
}
```

| Member | Type | Meaning |
|---|---|---|
| `instance`, `revision` | position | The revision that this is from |
| `kind` | string | What it is. There can be new ones |
| `text` | string or `null` | Its text, or the name in a label, as [`setText`](#settext) changes it. `null` if it has none |
| `fields` | list of `name` and `value` | Its fields, as [`setField`](#setfield) changes them. Variables such as `${VALUE}` are as written |

The kinds are `symbol`, `sheet`, `label`, `text`, `textBox`, `table`, `tableCell`, `wire`, `bus`,
`line`, `busEntry`, `junction`, `noConnect`, `shape`, `ruleArea`, `image`, `group`, and `unknown`
for what could not be read. Only labels, texts, text boxes, and table cells have a `text`. Only
symbols, sheets, and labels have fields.

If a sheet is used several times, a symbol has another reference in each use. The field `Reference`
has the one for `drawing`.

The status is 400 if `item` is not a UUID, and 404 if the sheet has no such item, if the drawing is
a board, or if nothing can be edited.

### `GET /api/symbols`

Symbols that can be placed, from the libraries of the project and the server. Only where projects
can be edited.

```json
[{ "library": "Device", "name": "R", "description": "Resistor", "units": 1 }]
```

| Member | Type | Meaning |
|---|---|---|
| `library` | string | The name of the library |
| `name` | string | The name of the symbol in it |
| `description` | string | What it is, in one line. Can be empty |
| `units` | `u32` | How many units it has. Each is placed on its own |

`search` is what the user typed: words with spaces between them. A symbol is found if each word is
in its library, name, keywords, or description, in upper or lower case. Without any words, every
symbol fits. The best 100 come first in the list, and the others are left out. What is best is for
the server to decide. The reference server puts whole names first, then beginnings of names, parts
of names, keywords, and descriptions.

If a library of the project has the same name as one of the server, only the project's is used.

A server can refuse libraries that are outside of the project's directory. The reference server does
so unless it is told otherwise. Then they are not used here, and the `problems` in the
[project](#get-apiproject) name them.

### `GET /api/preview`

A scene of a sheet that only has one new item, to show it at the pointer before it is placed. Only
where projects can be edited. `item` is a [new item](#new-items) as JSON:

```
GET /api/preview?project=8a4b2c1e-...&item=%7B%22type%22%3A%22junction%22%2C...%7D
```

The body is an encoded scene. It has no position, and cannot be watched. `id` must be a UUID, but it
does not matter which. Place the item at `[0, 0]` and move the scene, so that one preview is enough
for any place.

The status is 400 if `item` is not a new item or an ID is not a UUID, 404 if there is no such
library or symbol, and 422 if the item is not possible, such as a label without a name.

### `POST /api/renew`

Keeps a WebSocket open on a server where [users sign in](#11-security). What checks there who
somebody is only sees a WebSocket when it opens, and it can stay open for days. So the server ends
one unless requests like this show, again and again, that its user still has a session.

```
POST /api/renew?connection=5c0f6ac6-5e0c-4c8c-9a6b-000000000003
```

`connection` is the `id` of the [`connection`](#server-messages) message, which is the first on
such a WebSocket. Send this request every `renewEvery` seconds of that message, for as long as the
WebSocket is open. It has no body, and neither has the response.

| Status | Meaning | What to do |
|---|---|---|
| 204 | The WebSocket goes on | |
| 401 | The session has ended | Stop, and have the user sign in. The server will end the WebSocket |
| 403 | The user is blocked, or the request is from [another site](#11-security) | The server ends the WebSocket of somebody who is blocked, with `noLongerAllowed` |
| 404 | This user has no such WebSocket. It is closed or somebody else's, or nobody signs in on this server | Nothing. If the WebSocket is closed, [connect again](#9-losing-the-connection) |

Any other status, and no answer at all, say nothing about the session. Go on with the next request
when it is due.

The server ends a WebSocket that was not renewed for some time, and one whose user has to sign in
again, which is at `sessionEnds` of [`/api/session`](#get-apisession) as it was for the request
that opened or last renewed it. It sends [`signInAgain`](#server-messages) first. The reference
server asks for a request every five minutes, and waits 15 for one.

## 5. The WebSocket

`GET /api/live?project=ID` with the usual headers for a WebSocket (RFC 6455, version 13) follows a
project. It can fail with the same [errors](#errors) as other requests, before the switch to the
WebSocket. No subprotocol or extension is used, and requests for them are ignored.

> **Pitfall:** Browsers do not tell a page why a WebSocket could not be opened. Request
> `/api/project` first, which fails for the same reasons and says why.

| Direction | Frame | Contents |
|---|---|---|
| Viewer to server | Text | One [viewer message](#viewer-messages) as JSON |
| Server to viewer | Text | One [server message](#server-messages) as JSON |
| Server to viewer | Binary | One [scene update](#scene-updates) |
| Both | Ping, pong | Whether the other side is still there |

A message can be split into several frames, as in any WebSocket.

### Viewer messages

**`watch`** follows a drawing whose scene the viewer has:

```json
{
  "type": "watch",
  "drawing": "demo/demo.kicad_sch",
  "instance": "0b2f6a52-52a1-4a0e-a2f4-3c4d1d4f6a10",
  "revision": 7
}
```

`instance` and `revision` are the position of that scene. If the drawing is followed already, this
replaces the position that the server had for it. There is no answer if nothing has changed since.
A viewer can watch several drawings.

**`unwatch`** stops following a drawing. It is no error if it was not followed.

```json
{ "type": "unwatch", "drawing": "demo/demo.kicad_sch" }
```

**`command`** does something to the project:

```json
{
  "type": "command",
  "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000008",
  "author": "0f3f8a5c-8f0e-4b0e-9d55-6c1b2f6f7a01",
  "command": { "type": "undo" }
}
```

| Member | Type | Meaning |
|---|---|---|
| `id` | UUID | A new one for each command, and the same one if it is sent again |
| `author` | UUID | One that the viewer makes up and keeps for as long as its user can undo what they did. The server does not send it to others |
| `command` | object | What to do: see [Commands](#7-commands) |

### Server messages

| `type` | Members | Meaning |
|---|---|---|
| `project` | `instance`, `revision` | The last revision in which something in the project's [description](#get-apiproject) changed, other than the revision itself. A description from before it, or of another instance, is out of date |
| `reload` | `drawing` | The viewer has to request this scene again. The server no longer follows the drawing for this viewer |
| `gone` | `drawing` | The project has no such drawing, or not any longer. The server no longer follows it for this viewer |
| `done` | `id`, `revision` | A command was carried out, now or before |
| `rejected` | `id`, `error` | A command was not carried out. `error` says why, for people |
| `connection` | `id`, `renewEvery` | Only where users sign in, and then the first message. The WebSocket ends unless [`/api/renew`](#post-apirenew) is requested with this `id`, every `renewEvery` seconds |
| `signInAgain` | | The WebSocket was not renewed in time, or its user has to sign in again. The server closes it after this |
| `noLongerAllowed` | `error` | The user may no longer use the server. `error` says why, for people. The server closes the WebSocket after this |

```json
[
  { "type": "project", "instance": "0b2f6a52-52a1-4a0e-a2f4-3c4d1d4f6a10", "revision": 7 },
  { "type": "reload", "drawing": "demo/demo.kicad_sch" },
  { "type": "gone", "drawing": "demo/demo.kicad_sch" },
  { "type": "done", "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000001", "revision": 8 },
  { "type": "rejected", "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000002", "error": "the item is locked" },
  { "type": "connection", "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000003", "renewEvery": 300 },
  { "type": "signInAgain" },
  { "type": "noLongerAllowed", "error": "you are blocked on this server" }
]
```

Each is a message of its own. The list is only to show them together.

### Scene updates

A binary message has a change to the scene of one drawing:

| Bytes | Contents |
|---|---|
| 4 | *N*, the length of the header in bytes, unsigned, lowest byte first |
| *N* | The header, as JSON in UTF-8 |
| the rest | The encoded scene change |

```json
{ "drawing": "é.kicad_sch", "from": 7, "revision": 9 }
```

| Member | Type | Meaning |
|---|---|---|
| `drawing` | string | The drawing's ID |
| `from` | `u64` | The change fits the scene as it was in this revision, and in all after it before `revision` |
| `revision` | `u64` | The revision of the scene after the change |

The instance is that of the scene that the viewer watches.

This is the header above without spaces, followed by the four bytes `KSCC` in place of a change:

```
30 00 00 00 7b 22 64 72 61 77 69 6e 67 22 3a 22 c3 a9 2e 6b 69 63 61 64
5f 73 63 68 22 2c 22 66 72 6f 6d 22 3a 37 2c 22 72 65 76 69 73 69 6f 6e
22 3a 39 7d 4b 53 43 43
```

> **Pitfall:** *N* counts bytes, not characters. Here, `é` has two.

### Closing

Either side can close the connection at any time. A server closes it if a viewer

- sends text that is not a viewer message, or any binary message,
- sends a command whose `id` is not a UUID, as there is no way to answer it,
- sends a message that is [too large](#10-limits-and-timeouts),
- watches too many drawings at the same time, or
- does not answer pings, or does not accept what it is sent.

It also closes it after `signInAgain` and `noLongerAllowed`, which say why.

> **Pitfall:** The reference server mostly just drops the connection. It sends no close frame, no
> code, and no reason, and does not answer a viewer's close frame. Browsers report this as code
> 1006. Do not wait for a clean end, and do not look for a reason. Only after `signInAgain` and
> `noLongerAllowed` does it send a close frame, and wait five seconds for the viewer's. Even these
> two messages can get lost on their way, and then the next request says the same with its status.

## 6. Following a project

### The description

Right after the connection opens, the server sends `project`. This is always the first message. It
sends another each time the description changes. The viewer then requests `/api/project` if what it
has is older, that is, if the instance is another or its revision is lower.

- The response is never older than the message that led to the request, but can be newer. Then the
  next `project` may say nothing new.
- If the description changes several times in a row, a server can leave out all but the last
  message.

> **Pitfall:** Responses can overtake each other. If there are two requests at the same time, keep
> the description with the higher revision, not the one that arrives last. This only works within
> one instance, which stays the same for as long as a connection lasts. After connecting again, drop
> responses to requests from before.

### A drawing

1. Request the scene. Keep it with its position.
2. Send `watch` with that position.
3. Apply each update for the drawing, in the order in which they arrive.

The server starts with the changes after the position in `watch`, so nothing is lost between the
steps.

Say the viewer has a scene at revision *R*, and an update arrives:

| Case | What to do |
|---|---|
| The drawing is not one that it has | Ignore it. It was sent before the server knew of `unwatch` |
| `revision` ≤ *R* | Ignore it. The viewer has this already |
| `from` ≤ *R* < `revision` | Apply it. The scene is at `revision` now |
| `from` > *R* | A change is missing. Request the scene again and send `watch` |

If a change cannot be decoded or does not fit, request the scene again as well.

> **Pitfall:** `from` is often lower than *R*. Revisions count changes to the whole project, and
> `from` is the last one in which this drawing changed. Do not ask for `from` to be equal to *R*.

> **Pitfall:** Updates that the viewer has already are normal. If it sends `watch` while updates are
> on their way, the server goes back to the position in that message and sends them again.

### `reload`

The server sends this instead of updates whenever it wants to. The usual reasons are that the
position is of another instance, that it is too old, or that the changes would be larger than the
scene. The viewer requests the scene and sends `watch` again. It can go on showing the old scene
until then.

For small drawings, this can happen at every change. It is not an error.

> **Pitfall:** Do not go on without end. If something on the way answers `/api/scene` with an old
> copy, or another server does, the server answers each `watch` with `reload`, and the viewer
> requests the scene as fast as it can.

A new scene brings no progress if one of these is true:

- Its instance is not that of the connection, which each `project` has.
- Its revision is not higher than the highest one of that instance for which the viewer got `reload`
  for this drawing on this connection. A change that is missing or does not fit counts like
  `reload`.

A few such scenes can be normal. When a server restarts, HTTP can reach the new one before the old
connection is closed. And a viewer that sent `watch` several times from an old position can get as
many `reload`. So a viewer should wait before it requests a scene again after one that brought no
progress, and longer each time. After a few in a row, it must stop, tell its user, and not ask again
without another reason to. The web viewer waits for half a second and then one second, and stops at
the third.

To connect again after a restart is not such a case. The first scene that the viewer requests then
has the instance of the new connection, so it brings progress, however low its revision is.

### `gone`

The drawing is not in the project any longer. It can come back, such as when somebody undoes what
they did to a file. Then there is a new `project` message, and `drawings` has it again. The server
does not follow it until the viewer sends `watch`.

### If the project cannot be loaded

When somebody breaks a file, the project stays open as it was. `project` is sent, `error` in the
description says why, and scenes stay the same. Once the file is repaired, `project` is sent again,
`error` is `null`, and changes arrive as usual.

### What order to rely on

Within one connection:

1. `project` comes first.
2. Updates for one drawing are in order. Each one's `from` is at most the `revision` of the one
   before it.
3. Before `done` with revision *R*, the viewer has got all changes up to *R* in the drawings that it
   watches, or `reload` or `gone` for them.
4. Commands from one viewer are carried out in the order in which they were sent.

There is **no** order between:

- `project` and `done`. Either can come first, even if both are about the same revision.
- `project` and updates.
- Updates for different drawings.
- Answers to different commands. Something that is rejected at once can overtake what was sent
  before it. Find the command by its `id`.
- The WebSocket and HTTP responses.

## 7. Commands

A command is an object with a `type`:

| `type` | Members | What it does |
|---|---|---|
| [`edit`](#edit) | `drawing`, `edit` | Changes a sheet |
| [`annotate`](#annotate) | `drawing`, `reset` | Gives symbols references |
| [`undo`](#undo-and-redo) | | Takes back the author's last edit |
| [`redo`](#undo-and-redo) | | Does it again |
| [`save`](#save) | `overwrite` | Writes all changes to the project's files |
| [`discard`](#discard) | | Forgets all changes that are not saved |
| [`restore`](#restore) | | Goes on with the changes that were set aside |

### Answers

Each command gets exactly one answer on the connection on which it was sent, `done` or `rejected`,
unless the connection is lost first.

**`done`**: The server has it. `revision` is one that has what the command did. If nothing had to
change, such as when something is moved by `[0, 0]`, there is no new revision, and this is the one
from before. What was done is not lost if the server stops, unless one of the `problems` in the
description says that it cannot be kept. But it is only in the project's files once it was
[saved](#save).

**`rejected`**: Nothing has changed. Commands are carried out as a whole or not at all, so if one of
a hundred items cannot be moved, none is. The only exception is [`save`](#save).

A command says what its user wants, not what the project looked like to them. So there is no need to
wait for one answer before sending the next command. If two people change different things, both
changes stay. If they change the same thing, the later command wins. If something was deleted,
commands for it are rejected.

### Sending a command again

A server must remember the IDs of commands that were done: at least the last 1,000 of each project,
also after the project was closed or the server was restarted. If one of these is sent again, it
does nothing and answers `done`, with a revision that has it.

- Only the ID counts, not the contents. A new command with an old ID is lost, and the answer is
  still `done`.
- Rejected commands need not be remembered. If one is sent again, it can be rejected again or be
  carried out.

### How many at a time

A viewer can wait for the answers to 16 commands. After that, the server does not read further
messages from it, of any kind, until it has answered one. The viewer can still send, but its
messages stay in the network's buffers.

### When commands are rejected

All commands are rejected if the user has no permission, if `author` is not a UUID, or if the server
has too many commands to carry out. Commands that edit are also rejected while the project [cannot
be loaded](#if-the-project-cannot-be-loaded). Then only `discard`, `save`, or a repair of the file
helps. And they are rejected while changes are [set aside](#restore), until somebody sends `restore`
or `discard`.

### `edit`

```json
{
  "type": "edit",
  "drawing": "demo/demo.kicad_sch",
  "edit": { "type": "delete", "items": ["5c0f6ac6-5e0c-4c8c-9a6b-000000000020"] }
}
```

`drawing` is the use of the sheet that the user sees, and `edit` is one of the [edits](#8-edits). If
the project uses the same file for several sheets, all of them change, except for what is different
in each, such as references. Boards cannot be edited yet.

### `annotate`

```json
{ "type": "annotate", "drawing": null, "reset": false }
```

| Member | Type | Meaning |
|---|---|---|
| `drawing` | string or `null` | The sheet whose symbols get references, without the sheets in it. `null` for all sheets |
| `reset` | boolean | Whether symbols that have a number already get a new one |

A reference is letters and a number, such as `R1`. New symbols have a question mark instead, as in
`R?`. Which numbers are given is for the server to decide, by the settings of the project. No two
different symbols get the same.

### `undo` and `redo`

```json
{ "type": "undo" }
```

`undo` takes back the last `edit` or `annotate` of the same `author` that was not taken back yet.
What others did stays. `redo` does again what the author's last `undo` took back.

- If somebody else has changed the same thing since, `undo` is rejected. The next `undo` is then for
  the edit before that. The same goes for `redo`.
- After a new edit, there is nothing left to redo for its author.
- Commands that changed nothing are left out.
- `save` is no edit, and does not keep anybody from undoing what was before it. The file then has
  changes that are not saved again.
- What can be undone is forgotten when the project is loaded again: after `discard` and `restore`,
  after a restart, after the project was closed, and mostly when others change its files.

The reference server keeps the last 200 edits of each author, or fewer if they are very large.

### `save`

```json
{ "type": "save", "overwrite": ["demo.kicad_sch"] }
```

Writes all files in `unsaved`, whoever changed them. `overwrite` has the files with
[`conflicts`](#get-apiproject) that are to be written anyway, named as they are there. What others did there is lost, so ask
the user first. It is an empty list if there are none.

- If there is a conflict in a file that is not in `overwrite`, the command is rejected and nothing
  is written.
- It is also rejected if a file in `overwrite` has changed again since the server last looked. The
  user cannot have known of that. The description then has the conflict, and the user can decide
  again.
- Files in `overwrite` without a conflict do not matter.
- If there is nothing to save, the answer is `done`.

> **Pitfall:** `save` can be rejected after some files were written and others not, such as when the
> disk is full. `unsaved` in the description says which are left. To save again is safe.

Schematics are written in the format of the newest KiCad that the server knows. If a project is from
KiCad 7 or before, the first edit changes all of its files, so all of them are in `unsaved`. If one
of these cannot be written, those after it are not tried. The files are in an order in which no bus
aliases or references of symbols are lost then, even if the rest is discarded (unless two root
schematics are sheets of each other). Embedded fonts and files are written to the root, as KiCad
does, but also stay in the sheets that had them, so they are not lost either. But as long as the
root is not saved, `discard` brings back the references, values, and footprints that it has for the
symbols in all sheets, also in those that were saved.

The files of such a project only count as saved once all of them are, since things have moved
between them. Those that were written stay in `unsaved` until then, and are written again with the
rest. If somebody else changes one of them in the meantime, it is in `conflicts` like any other.
What had moved to that file is then only in the changes that are not saved, so `discard` would lose
it.

### `discard`

```json
{ "type": "discard" }
```

Forgets all changes that are not saved, whoever made them, and loads the project from its files.
Those that are [set aside](#restore) are forgotten too. Nobody can undo this, or anything before it.
Ask the user first.

### `restore`

```json
{ "type": "restore" }
```

A server keeps the changes that are not saved when a project is closed, or when the server stops.
When the project is opened again, the files in the storage can be others than those that the
changes were made to: somebody else has changed them, or there is another project at this place by
now. Only the user can tell. So the server then **sets the changes aside:** it shows the project as
it is stored, without them, and names their files in [`setAside`](#get-apiproject). `unsaved` is
empty then, and nothing can be edited.

`restore` takes them for changes to this project. Their files are in `unsaved` again, and those
that somebody else has changed are in `conflicts`, as if it had happened while the project was
open. It is rejected if nothing is set aside, such as when somebody else has just answered.

If the project cannot be loaded with the changes, they are restored all the same, and the project
is shown without them, with [`error`](#if-the-project-cannot-be-loaded) saying why. Somebody then
has to save or discard them. If it cannot be loaded at all, `restore` is rejected, and they stay set
aside.

[`discard`](#discard) forgets them instead. Ask the user which of the two it should be, and say that
the files have changed.

Changes that were restored and not saved are set aside again the next time that the project is
opened, as their files are still others. A file that is stored exactly as it would be saved is
none: then the server saved it, and stopped before it took note of that.

## 8. Edits

Edits have a `type` as well:

| `type` | Members |
|---|---|
| [`move`](#move) | `items`, `by`, `keepConnected` |
| [`delete`](#delete) | `items` |
| [`add`](#add) | `items` |
| [`turn`](#turn) | `items`, `turn` |
| [`setField`](#setfield) | `item`, `name`, `value` |
| [`setText`](#settext) | `item`, `text` |

These rules are for all of them:

- `items` has UUIDs, except in `add`. If the sheet does not have one of them, the edit is rejected.
- A group stands for what is in it.
- What is locked, or in a locked group, cannot be moved, turned, or deleted. Its fields and texts
  can be changed.
- Coordinates must stay within what a KiCad file can say, about ±1,518,000,000 units (152 m).
- After the edit, the server tidies the wires around it: wires in one line become one, wires are
  split where others end on them, and junctions are added and removed.

> **Pitfall:** Because of the last point, an edit can change or remove wires that it does not name,
> and add items with IDs that no viewer made. A viewer must take what is on the sheet from the
> scene, and not from the commands that it sent.

### `move`

```json
{
  "type": "move",
  "items": ["5c0f6ac6-5e0c-4c8c-9a6b-000000000020", "5c0f6ac6-5e0c-4c8c-9a6b-000000000021"],
  "by": [10000, -25400],
  "keepConnected": true
}
```

`by` is a distance as `[i32, i32]`. With `keepConnected`, what is connected to the items stays so:
wires get longer or shorter, and labels at their ends come along. Without it, only the items move.

### `delete`

```json
{ "type": "delete", "items": ["5c0f6ac6-5e0c-4c8c-9a6b-000000000020"] }
```

A group is deleted together with what is in it.

### `add`

```json
{
  "type": "add",
  "items": [
    {
      "type": "wire",
      "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000031",
      "start": [0, 0],
      "end": [10000, 0]
    }
  ]
}
```

`items` has [new items](#new-items), whose IDs the viewer makes up (see [UUIDs](#uuids)). One is
rejected if anything in the file has it or had it before, as undo could bring that back. It is also
rejected if it is all zeros, or of version 8, as those are for what the server adds.

### New items

Each has a `type` and an `id`:

| `type` | Other members | What it is |
|---|---|---|
| `wire` | `start`, `end` | A wire |
| `bus` | `start`, `end` | A bus |
| `line` | `start`, `end` | A line that connects nothing |
| `junction` | `position` | A dot that joins wires which cross |
| `noConnect` | `position` | A marker for a pin that is left open on purpose |
| `label` | `kind`, `text`, `position`, `rotation` | A name for a wire or bus |
| `symbol` | `library`, `name`, `unit`, `position`, `rotation`, `mirror` | A symbol from a library |

`start`, `end`, and `position` are `[i32, i32]`. A wire, bus, or line whose ends are at the same
place is left out without an error. Junctions where wires end on others are added without asking for
them, and one that joins nothing is removed again.

**Labels:**

```json
{
  "type": "label",
  "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000036",
  "kind": "hierarchical",
  "text": "RESET",
  "position": [10000, -25400],
  "rotation": 180
}
```

| Member | Type | Meaning |
|---|---|---|
| `kind` | string | `local`: for its sheet only. `global`: the same on all sheets. `hierarchical`: a pin of its sheet, where that is used |
| `text` | string | The name. One line, and not empty |
| `position` | `[i32, i32]` | What the label is attached to |
| `rotation` | `i32` | Where its text goes from there: 0 is to the right, 90 up, 180 to the left, and 270 down |

**Symbols:**

```json
{
  "type": "symbol",
  "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000037",
  "library": "Device",
  "name": "R",
  "unit": 1,
  "position": [10000, -25400],
  "rotation": 90,
  "mirror": "x"
}
```

| Member | Type | Meaning |
|---|---|---|
| `library`, `name` | string | As in the [list of symbols](#get-apisymbols) |
| `unit` | `u32` | Which of its units, from 1 |
| `position` | `[i32, i32]` | Where its origin is |
| `rotation` | `i32` | By how many degrees it is turned counterclockwise: 0, 90, 180, or 270 |
| `mirror` | string or `null` | How it is mirrored after that. `x`: top and bottom change places. `y`: left and right change places |

The new symbol has a reference without a number, such as `R?`, until somebody
[annotates](#annotate) it. If a symbol is put on a wire so that two of its pins are on it, the part
between them is cut out.

### `turn`

```json
{ "type": "turn", "items": ["5c0f6ac6-5e0c-4c8c-9a6b-000000000020"], "turn": "upsideDown" }
```

| `turn` | What it does |
|---|---|
| `left` | Turns by 90 degrees counterclockwise |
| `right` | Turns by 90 degrees clockwise |
| `sideways` | Mirrors, so that left and right change places |
| `upsideDown` | Mirrors, so that top and bottom change places |

A single symbol, label, or other item with one position is turned around that. Others are turned
together, around the point of the 1.27 mm grid that is closest to the middle of all of them. Wires
at the items stay where they are. The reference server cannot turn sheets, text boxes, tables,
images, and ellipses yet, and rejects this.

### `setField`

```json
{
  "type": "setField",
  "item": "5c0f6ac6-5e0c-4c8c-9a6b-000000000020",
  "name": "Value",
  "value": "10k"
}
```

Changes a field of a symbol, sheet, or label. A field that the item does not have is added, and is
hidden. With `null` as `value`, the field is removed. To remove one that is not there does nothing.

It is rejected if

- `name` is empty or only spaces, or KiCad would not read it as a field,
- the item has several fields with this name,
- `value` has a line break, a tab, or a character with the code zero,
- it removes a field that KiCad always has, such as `Reference` or `Value` of a symbol, or
  `Sheetname` of a sheet,
- it makes a symbol's `Reference` empty or puts a space in it,
- it makes a `Sheetname` empty or puts a `/` in it, or
- it changes the `Sheetfile` of a sheet.

`Reference` is only changed for the use of the sheet that `drawing` names. Other fields are the same
in all of them.

### `setText`

```json
{
  "type": "setText",
  "item": "5c0f6ac6-5e0c-4c8c-9a6b-000000000020",
  "text": "Two\nlines"
}
```

Changes a text, the text in a box, or the name in a label. For a cell of a table, `item` is the UUID
of the cell and not that of the table. Line breaks are allowed, except in labels. The name of a
label cannot be empty, and no text can have a character with the code zero. `/` in a name is an
ordinary character here, though KiCad writes it in another way in files.

## 9. Losing the connection

Connections are lost, and the viewer then does not know which of its commands arrived. To go on:

1. Wait. Start with half a second, double it each time up to ten seconds, and vary it by some random
   part, so that not all viewers come back at the same moment.
2. Request `/api/session`. If the version is another, stop: the page has to be loaded again.
   Permissions can be others as well. If the status is 401, stop until the user has signed in,
   and keep the commands without an answer. If [`user`](#get-apisession) has another `id` after
   that, drop them: they would be carried out in the name of somebody else. If the status is 403,
   stop and tell the user.
3. Request `/api/project`, and connect. If the status is 404, what to do depends on
   [`projectIdsLast`](#get-apisession) of step 2:
   - `false`: the server may have been started again, and then knows the project by
     [another ID](#projects-and-their-files). Request `/api/projects`, and go on with the `id` of
     the project that has the `path` of this one. If there is none, wait and start over: the
     project can also be gone for a while.
   - `true`: the project is gone. Tell the user, and do not look for it by its `path`, as what is
     there is another project. A viewer can wait and start over, as the project can be back.
4. Send `watch` for each drawing, with the last position that the viewer has. The server sends what
   is missing, or `reload`.
5. Send all commands without an answer again, in the same order, with the same `id` and `author`.

Those that were done before are answered with `done` and not carried out twice.

Do the same after `signInAgain`. Step 2 then shows whether there still is a session: the server
also says this when the requests that renew the connection did not arrive, and the user can have
signed in again since. After `noLongerAllowed`, stop and tell the user.

> **Pitfall:** Send `watch` before the commands. Otherwise, `done` can come before the change that
> it is about, as the server does not know what the viewer is watching.

> **Pitfall:** Keep the `author` as well. With another one, the user can no longer undo what they
> did before.

> **Pitfall:** A connection that the viewer closed can take long to say so, if the other end is
> gone. Do not let what an old connection says or does change anything about the one after it.

After a long time without a connection, with more than 1,000 commands by others, a command could be
carried out twice. Most edits are harmless then: to delete something twice is rejected, and so is
adding something with the same ID. But `move`, `turn`, `undo`, and `redo` do more each time. A
viewer that was away for long should ask its user before it sends these.

## 10. Limits and timeouts

These are part of the protocol, and a viewer has to stay within them:

| Limit | Value |
|---|---|
| Size of a viewer's message, without permission to edit | 16 KiB (16,384 bytes) |
| Size of a viewer's message, with it | 1 MiB (1,048,576 bytes), enough for about 25,000 items |
| Drawings that a viewer watches at the same time | 64 |
| Commands without an answer at the same time | 16, then the server [stops reading](#how-many-at-a-time) |
| Commands whose IDs are remembered for each project | At least 1,000 |
| Time without any answer to pings | About a minute |

A message of exactly the maximum size is allowed. What is larger ends the connection.

**Pings.** The server sends a ping right away and then every 20 seconds. After three without any
message or pong from the viewer, it closes the connection. Browsers and most libraries answer pings
by themselves. While 16 commands wait for an answer, there are no pings.

**The other direction.** Browsers have no function to send a ping. If the network is gone without a
word, a viewer only finds out once something that it sends does not arrive. So it should send
something every 30 seconds or so. A good choice is `watch` with the current position, which changes
nothing. A viewer that is not in a browser can send pings.

These are the reference server's, and others can have different ones:

| Limit | Value |
|---|---|
| Symbols of different kinds in one `add` | 16 |
| Text in `error` | 4,000 bytes, then `...` |
| Description of a project | 16 MiB |
| Viewers at the same time | 1,000, then 503 |
| Projects open at the same time | 64, then 503 |
| Commands of all viewers that wait | 64 MiB, then `rejected` |
| Time to accept one message | 60 seconds |
| Time to send the headers of a request | 30 seconds |
| Time without anything on a connection | 5 minutes |
| Time until a project that nobody uses is closed | 60 seconds |
| How often a WebSocket has to be [renewed](#post-apirenew), where users sign in | Every 5 minutes, which `renewEvery` says |
| Time that a WebSocket lasts without being renewed | 15 minutes |
| Time for a viewer to close a WebSocket after `signInAgain` or `noLongerAllowed` | 5 seconds |
| How often files are looked at for changes by others | Every 0.5 seconds. A change is shown once a file has stayed the same for as long |

## 11. Security

The protocol has no way to sign in. Whoever can reach the server has the permissions that it gives.
If that is not enough, something in front of it has to check who is there, such as a proxy that asks
for a password before it passes on requests. This works for the WebSocket too, as it starts with an
ordinary request.

The reference server can also be told that such a proxy adds the signed token of a login server to
the requests of whoever is signed in. It then checks the token of every request under `/api`,
before anything else about it but the `Host` header, and says in
[`/api/session`](#get-apisession) who that is. Without a token, or with one of a session that has
ended, the status is 401. That is the only meaning of 401, so a viewer can send the user to sign in
when it gets one, and must not for any other status: a token that is wrong in another way gets 500,
as signing in again would not change it. How the proxy signs users in is not part of the protocol.

Such a proxy only sees a WebSocket when it opens. So on that server, a WebSocket belongs to whoever
opened it, and ends unless their viewer [renews it](#post-apirenew) with ordinary requests, which
only arrive for as long as the proxy has a session for them. It also ends when they have to sign in
again, and when the server notices that they are blocked.

A server on somebody's own computer can also be reached by every web page that they visit. So a
server must check two headers:

- **`Host`**, on all requests. If the name in it, without the port and regardless of case, is not
  one that the server is known by, the status is 421. Otherwise, a page can point its own name to
  the server's address and then read everything (DNS rebinding).
- **`Origin`**, on the WebSocket and on `/api/renew`. If it is there, it must be `http://` or `https://`, whichever
  browsers reach the server with, and then exactly what is in `Host`, with the port. Otherwise, the
  status is 403. Browsers let every page open WebSockets to anywhere, but say which page it is.
  Programs that are not browsers do not send this header, and are let in.

There are no headers that would let other sites read responses (CORS), and there should be none.

Names, texts, problems, and errors can come from files that strangers made. Viewers must show them
as text, and never as HTML.

## 12. Writing a viewer

What a viewer has to keep:

| What | For how long |
|---|---|
| `author` | As long as its user can undo |
| The `id` of the project, and its `path` | As long as the project is open. The `path` is only for [finding it again](#9-losing-the-connection), where IDs do not last |
| Commands without an answer, in order | Until `done` or `rejected` |
| The description, with its position | Until there is a newer one |
| Scenes, with their positions | As long as they are useful. Old ones can be brought up to date with `watch` |

What it does with each message:

```
project(position):
    if description.instance != position.instance or description.revision < position.revision:
        request /api/project, and keep the response unless what is there is newer

reload(drawing):
    forget the scene's position
    if the drawing is shown: request the scene, then send watch,
        but wait first if the last scene brought no progress, and stop after a few

gone(drawing):
    forget the scene
    drop responses for it that are still on their way

done(id):
    take the command from the list, and tell the user

rejected(id, error):
    take the command from the list, and show the error

connection(id, renewEvery):
    every renewEvery seconds until the WebSocket closes: POST /api/renew with the id
        if the status is 401: close the WebSocket, and have the user sign in

signInAgain:
    close the WebSocket, and go on as if the connection was lost

noLongerAllowed(error):
    close the WebSocket, show the error, and do not connect again

update(drawing, from, revision, change):
    see the table in "A drawing"
```

Advice:

- **Show at once what a command will do**, such as an item at its new place, and take that away when
  the answer arrives. By then, the real change is there, or the scene has to be loaded again.
- **Do not send a command for each movement of the pointer.** Send one when the user lets go.
- **When switching drawings**, send `unwatch` for the old one, and keep its scene. With `watch` from
  the old position, it is up to date again without loading all of it.
- **If `/api/scene` fails**, try again when the next `project` message arrives. The drawing may be
  back by then.
- **Count scenes that bring no progress**, wait longer after each, and stop after a few. See
  [`reload`](#reload).
- **Check `conflicts` before saving**, and ask the user which files to overwrite.
- **Check `setAside`** in every description, and ask the user whether to [restore](#restore) or
  discard these changes. Let no one edit before that, since the server would refuse it.

## 13. Writing a server

**Projects.** Give each project an ID that says nothing about where it is and that nobody can
guess, such as a random UUID, and keep it for as long as you can. Say in
[`projectIdsLast`](#get-apisession) whether that is for good. Never give the ID of one project to
another, also not to a new one at the same place. Answer 404 for an ID that you do not know, and
for anything that is not an ID, such as a path. Name files from the directory of the project in
`file`, `unsaved`, `conflicts`, `setAside`, and `overwrite`.

**Revisions.** Make a random instance when a project is opened. Raise the revision by one each time
the description or any scene changes, and send nothing if neither did. For each project, keep the
last revision in which the description changed, which `project` messages have. For each drawing,
keep the last in which its scene changed.

**Changes.** Keep the last changes for each drawing, each with `from` (the revision in which the
drawing changed before) and `revision`. If a viewer has a drawing at revision *S*:

```
if there is no such drawing:                 send gone, and stop following it
if the instance is another, or S > latest:   send reload, and stop following it
if S >= the drawing's last change:           nothing to send
if the oldest change kept has from <= S:     send each change with revision > S, in order
otherwise:                                   send reload, and stop following it
```

A server that keeps no changes at all, and always sends `reload`, is correct and a good way to
start. The reference server keeps up to 64 for each drawing, as long as all of them together are
smaller than the scene and none is larger than 128 KiB.

**Slow viewers.** Do not queue messages for them. Remember what each viewer has, and when it can
take another message, work out what it is missing by then. So a slow viewer gets fewer messages
instead of late ones. Take turns between the description and the drawings, or something that changes
all the time holds up the rest.

**Commands.** Carry them out one after another for each project. Before `done` is sent:

1. The change and the command's ID have to be where they are found again after a crash.
2. The viewer has to have got what changed in the drawings that it watches, up to the revision in
   the answer.

Several commands can be carried out together as one revision. Each still needs its own answer, and
one that is rejected must not keep the others from being carried out.

**Changes that are not saved.** Keep them with what tells the version of each file that they were
made to. When a project is opened and one of these files is another by now, [set the changes
aside](#restore) and do not show them. Keep them until somebody restores or discards them, also if
you stop before that.

**Loading again.** If a changed file cannot be read, keep the last good project and say why in
`error`. Wait until files have stayed the same for a moment, as other programs may still be writing
them.

**Things to test:**

- A request with the path of a project in place of its ID, and with an ID from before a restart.
- A project whose files others changed while it was closed with changes that were not saved. And
  one whose files you saved yourself, but could not take note of.
- A command that is sent twice, on one connection and on two.
- Where users sign in: a WebSocket that nothing renews, one that another user tries to renew, and
  one whose user signs in again before the old session ends.
- A `save` that is sent twice, with a change by somebody else in between. The second must not
  overwrite that.
- `watch` with another instance, a revision that is too high, and an ID that does not exist.
- A viewer that sends 100 commands without reading anything.
- A viewer that reads nothing while the project changes all the time.
- Two viewers that edit at the same time. Both must end with the same scenes as `/api/scene` has.

## Appendix A: A whole session

This is what goes back and forth when somebody opens a project, moves a wire, saves, and takes it
back. `→` is from the viewer, and `←` from the server. Long IDs are cut short.

```
→ GET /api/session
← 200 {"protocolVersion":5,"projectIdsLast":false,"permissions":["view","edit","save"],"user":null}

→ GET /api/project?project=8a4b…
← 200 {"instance":"a649…","revision":1,"name":"demo","error":null,"problems":[],"unsaved":[],
       "conflicts":[],"setAside":[],"drawings":[{"id":"demo/demo.kicad_sch", …}]}

→ GET /api/live?project=8a4b…   (WebSocket)
← 101
← {"type":"project","instance":"a649…","revision":1}
                                                 The viewer has this, and does nothing.
→ GET /api/scene?project=8a4b…&drawing=demo%2Fdemo.kicad_sch
← 200, cirtoverria-instance: a649…, cirtoverria-revision: 1, and the scene

→ {"type":"watch","drawing":"demo/demo.kicad_sch","instance":"a649…","revision":1}

→ {"type":"command","id":"0160…","author":"0f3f…","command":{"type":"edit",
   "drawing":"demo/demo.kicad_sch","edit":{"type":"move","items":["0000…0103"],
   "by":[10000,0],"keepConnected":false}}}
← binary: {"drawing":"demo/demo.kicad_sch","from":1,"revision":2} and the change
← {"type":"done","id":"0160…","revision":2}
← {"type":"project","instance":"a649…","revision":2}
→ GET /api/project?project=8a4b…
← 200 {"instance":"a649…","revision":2, …, "unsaved":["demo.kicad_sch"], …}

→ {"type":"command","id":"a465…","author":"0f3f…","command":{"type":"save","overwrite":[]}}
← {"type":"done","id":"a465…","revision":3}
← {"type":"project","instance":"a649…","revision":3}
                                                 No drawing has changed, but "unsaved" is empty.

→ {"type":"command","id":"f912…","author":"0f3f…","command":{"type":"undo"}}
← binary: {"drawing":"demo/demo.kicad_sch","from":2,"revision":4} and the change
                                                 "from" is 2: the drawing is the same in 2 and 3.
← {"type":"done","id":"f912…","revision":4}
← {"type":"project","instance":"a649…","revision":4}
                                                 There is something to save again.
```

## Appendix B: Test data

Here is an example of every message as JSON. Our server and our viewer are both tested with these.
An implementation should be able to read each of them, and write something with the same meaning.
The order of members and the whitespace do not matter, and `297.0` is the same as `297`.

[Scene updates](#scene-updates) has an example in binary. For scenes and changes, see the test data
in [The scene format](scene-protocol.md#appendix-b-test-data).

### Bodies of responses

`/api/session`:

```json
{
  "protocolVersion": 5,
  "projectIdsLast": false,
  "permissions": ["view", "edit", "save"],
  "user": null
}
```

`/api/projects`:

```json
[{ "id": "8a4b2c1e-3d5f-4a6b-9c7d-0e1f2a3b4c5d", "path": "demo/demo.kicad_pro", "name": "demo" }]
```

`/api/project`:

```json
{
  "instance": "0b2f6a52-52a1-4a0e-a2f4-3c4d1d4f6a10",
  "revision": 7,
  "name": "demo",
  "error": null,
  "problems": ["demo/none.kicad_sch (used by demo/demo.kicad_sch) does not exist"],
  "unsaved": ["demo.kicad_sch"],
  "conflicts": [],
  "setAside": [],
  "drawings": [
    {
      "id": "demo/demo.kicad_sch",
      "name": "demo",
      "file": "demo.kicad_sch",
      "size": [297.0, 210.0],
      "kind": "sheet",
      "page": "1",
      "parent": null
    },
    {
      "id": "demo/demo.kicad_sch/5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e",
      "name": "Power",
      "file": "none.kicad_sch",
      "size": null,
      "kind": "sheet",
      "page": "2",
      "parent": "demo/demo.kicad_sch"
    },
    {
      "id": "demo/demo.kicad_pcb",
      "name": "demo",
      "file": "demo.kicad_pcb",
      "size": [420.0, 297.0],
      "kind": "board"
    }
  ]
}
```

`/api/item`:

```json
{
  "instance": "0b2f6a52-52a1-4a0e-a2f4-3c4d1d4f6a10",
  "revision": 7,
  "kind": "label",
  "text": "RESET",
  "fields": [{ "name": "Netclass", "value": "Slow" }]
}
```

`/api/symbols`:

```json
[{ "library": "Device", "name": "R", "description": "Resistor", "units": 1 }]
```

The body of an error:

```json
{ "error": "there is no such project" }
```

### Messages from the viewer

These are lists only to keep them together. On the WebSocket, each message is sent on its own.

`watch` and `unwatch`:

```json
[
  {
    "type": "watch",
    "drawing": "demo/demo.kicad_sch",
    "instance": "0b2f6a52-52a1-4a0e-a2f4-3c4d1d4f6a10",
    "revision": 7
  },
  { "type": "unwatch", "drawing": "demo/demo.kicad_sch" }
]
```

Every command, edit, and new item, each in its `command` message:

```json
[
  {
    "type": "command",
    "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000001",
    "author": "0f3f8a5c-8f0e-4b0e-9d55-6c1b2f6f7a01",
    "command": {
      "type": "edit",
      "drawing": "demo/demo.kicad_sch",
      "edit": {
        "type": "move",
        "items": ["5c0f6ac6-5e0c-4c8c-9a6b-000000000020", "5c0f6ac6-5e0c-4c8c-9a6b-000000000021"],
        "by": [10000, -25400],
        "keepConnected": true
      }
    }
  },
  {
    "type": "command",
    "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000002",
    "author": "0f3f8a5c-8f0e-4b0e-9d55-6c1b2f6f7a01",
    "command": {
      "type": "edit",
      "drawing": "demo/demo.kicad_sch",
      "edit": { "type": "delete", "items": ["5c0f6ac6-5e0c-4c8c-9a6b-000000000020"] }
    }
  },
  {
    "type": "command",
    "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000003",
    "author": "0f3f8a5c-8f0e-4b0e-9d55-6c1b2f6f7a01",
    "command": {
      "type": "edit",
      "drawing": "demo/demo.kicad_sch",
      "edit": {
        "type": "add",
        "items": [
          {
            "type": "wire",
            "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000031",
            "start": [0, 0],
            "end": [10000, -25400]
          },
          {
            "type": "bus",
            "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000032",
            "start": [0, 0],
            "end": [10000, -25400]
          },
          {
            "type": "line",
            "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000033",
            "start": [0, 0],
            "end": [10000, -25400]
          },
          {
            "type": "junction",
            "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000034",
            "position": [10000, -25400]
          },
          {
            "type": "noConnect",
            "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000035",
            "position": [10000, -25400]
          },
          {
            "type": "label",
            "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000036",
            "kind": "hierarchical",
            "text": "RESET",
            "position": [10000, -25400],
            "rotation": 180
          },
          {
            "type": "symbol",
            "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000037",
            "library": "Device",
            "name": "R",
            "unit": 1,
            "position": [10000, -25400],
            "rotation": 90,
            "mirror": "x"
          }
        ]
      }
    }
  },
  {
    "type": "command",
    "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000004",
    "author": "0f3f8a5c-8f0e-4b0e-9d55-6c1b2f6f7a01",
    "command": {
      "type": "edit",
      "drawing": "demo/demo.kicad_sch",
      "edit": {
        "type": "setField",
        "item": "5c0f6ac6-5e0c-4c8c-9a6b-000000000020",
        "name": "Value",
        "value": "10k"
      }
    }
  },
  {
    "type": "command",
    "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000005",
    "author": "0f3f8a5c-8f0e-4b0e-9d55-6c1b2f6f7a01",
    "command": {
      "type": "edit",
      "drawing": "demo/demo.kicad_sch",
      "edit": {
        "type": "setField",
        "item": "5c0f6ac6-5e0c-4c8c-9a6b-000000000020",
        "name": "Value",
        "value": null
      }
    }
  },
  {
    "type": "command",
    "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000006",
    "author": "0f3f8a5c-8f0e-4b0e-9d55-6c1b2f6f7a01",
    "command": {
      "type": "edit",
      "drawing": "demo/demo.kicad_sch",
      "edit": {
        "type": "setText",
        "item": "5c0f6ac6-5e0c-4c8c-9a6b-000000000020",
        "text": "Two\nlines"
      }
    }
  },
  {
    "type": "command",
    "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000007",
    "author": "0f3f8a5c-8f0e-4b0e-9d55-6c1b2f6f7a01",
    "command": {
      "type": "edit",
      "drawing": "demo/demo.kicad_sch",
      "edit": {
        "type": "turn",
        "items": ["5c0f6ac6-5e0c-4c8c-9a6b-000000000020"],
        "turn": "upsideDown"
      }
    }
  },
  {
    "type": "command",
    "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000008",
    "author": "0f3f8a5c-8f0e-4b0e-9d55-6c1b2f6f7a01",
    "command": { "type": "undo" }
  },
  {
    "type": "command",
    "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000009",
    "author": "0f3f8a5c-8f0e-4b0e-9d55-6c1b2f6f7a01",
    "command": { "type": "redo" }
  },
  {
    "type": "command",
    "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000010",
    "author": "0f3f8a5c-8f0e-4b0e-9d55-6c1b2f6f7a01",
    "command": { "type": "save", "overwrite": ["demo.kicad_sch"] }
  },
  {
    "type": "command",
    "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000011",
    "author": "0f3f8a5c-8f0e-4b0e-9d55-6c1b2f6f7a01",
    "command": { "type": "discard" }
  },
  {
    "type": "command",
    "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000012",
    "author": "0f3f8a5c-8f0e-4b0e-9d55-6c1b2f6f7a01",
    "command": { "type": "annotate", "drawing": "demo/demo.kicad_sch", "reset": true }
  },
  {
    "type": "command",
    "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000013",
    "author": "0f3f8a5c-8f0e-4b0e-9d55-6c1b2f6f7a01",
    "command": { "type": "annotate", "drawing": null, "reset": false }
  },
  {
    "type": "command",
    "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000014",
    "author": "0f3f8a5c-8f0e-4b0e-9d55-6c1b2f6f7a01",
    "command": { "type": "restore" }
  }
]
```

### Messages from the server

This is a list for the same reason:

```json
[
  { "type": "project", "instance": "0b2f6a52-52a1-4a0e-a2f4-3c4d1d4f6a10", "revision": 7 },
  { "type": "reload", "drawing": "demo/demo.kicad_sch" },
  { "type": "gone", "drawing": "demo/demo.kicad_sch" },
  { "type": "done", "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000001", "revision": 8 },
  {
    "type": "rejected",
    "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000002",
    "error": "the item is locked"
  },
  {
    "type": "connection",
    "id": "5c0f6ac6-5e0c-4c8c-9a6b-000000000003",
    "renewEvery": 300
  },
  {
    "type": "signInAgain"
  },
  {
    "type": "noLongerAllowed",
    "error": "you are blocked on this server"
  }
]
```
