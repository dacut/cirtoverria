# Cirtoverria
KiCad compatible libraries and frameworks in Rust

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

It has no sign-in yet, so by default only the computer it runs on can reach it. See `--help` for
other options.

`cva-desktop` is a trial of the same in a window of its own:

```sh
cargo run --release -p cva-desktop -- web/dist path/to/projects
```

On Linux it needs the development files of WebKitGTK (`libwebkit2gtk-4.1-dev` on Debian and Ubuntu).
Without them, leave it out of builds of everything with `--workspace --exclude cva-desktop`.

[docs/architecture.md](docs/architecture.md) has the plan, and
[the protocol](crates/cva-protocol/src/lib.rs) is for other viewers. [web/](web/README.md) is the
page.
