# Cirtoverria

Cirtoverria is a respin of the popular [KiCad](https://kicad.org/) electronic computer aided
engineering (ECAD) suite for distributed systems.

Although Cirtoverria is written in Rust, we consider it a derivative work of KiCad and, therefore,
carries the same license as KiCad. The exception is the Newstroke
glyphs in [`cva-stroke-font`](crates/cva-stroke-font/data/README.md), which are under CC0.

## Trying the viewer

`cva-server` serves the KiCad projects in a directory, and a web page that shows their schematics
and boards and follows changes to their files. Unless told otherwise, it only reads them. Building
the page needs [Node.js](https://nodejs.org) 24 or newer.

```sh
(cd web && npm ci && npm run build)
cargo run --release -p cva-server -- --web web/dist path/to/projects
```

Then open <http://127.0.0.1:8017>. Drag to move the drawing, and turn the wheel to zoom.

To edit schematics, name a directory for changes that are not saved yet, and one with symbol
libraries, such as the one that KiCad has in its `SharedSupport/symbols` (macOS) or
`/usr/share/kicad/symbols` (Linux):

```sh
cargo run --release -p cva-server -- --web web/dist --edit path/to/unsaved \
    --symbols path/to/symbols path/to/projects
```

[web/README.md](web/README.md) says how to edit.

Projects can only use files in their own directories, unless the server is started with
`--share-files`. Symbolic links are treated as if they were not there.

Nobody signs in there, so by default only the computer it runs on can reach it. See `--help` for
other options.

A server for several people will keep its projects in folders, with permissions, in a PostgreSQL
database. The start of that is there: `cva-admin` makes the tables, adds folders and projects, and
makes grants, and `cva-server --catalog` (built with `--features catalog`) serves those projects.
Users can sign in, through a proxy in front of the server: [deploy](deploy/README.md) has
containers for that. The server does not look at the grants yet, so whoever signs in sees every
project. [docs/permissions.md](docs/permissions.md) has the plan.

`cva-desktop` is a trial of the same in a window of its own:

```sh
cargo run --release -p cva-desktop -- web/dist path/to/projects
```

On Linux it needs the development files of WebKitGTK (`libwebkit2gtk-4.1-dev` on Debian and Ubuntu).
Without them, leave it out of builds of everything with `--workspace --exclude cva-desktop`.

[docs/architecture.md](docs/architecture.md) has the plan, and [web/](web/README.md) is the page.

[docs/protocol.md](docs/protocol.md) describes how the server and its viewers talk to each other,
for writing other viewers or servers in any language.
[docs/scene-protocol.md](docs/scene-protocol.md) describes the drawings that they send, and the
changes to them.

[docs/kicad-file-formats.md](docs/kicad-file-formats.md) describes KiCad's file formats and their
quirks, for writing your own readers and writers in any language.
[docs/kicad-behavior-quirks.md](docs/kicad-behavior-quirks.md) does the same for how KiCad's editors
behave: selecting, moving, wiring, and drawing.
[docs/kicad-entity-component-design.md](docs/kicad-entity-component-design.md) proposes a data model
of entities and components, unlike KiCad's, that still allows for import and export.
