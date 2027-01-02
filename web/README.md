# Web viewer

The page that `cva-server` serves: a list of projects, and a viewer that follows their changes.

| File                           | What it does                                                            |
| ------------------------------ | ----------------------------------------------------------------------- |
| `src/app.ts`                   | The page                                                                |
| `src/properties.ts`            | The fields and the text of what is selected                             |
| `src/dialogs.ts`               | Finding symbols in libraries, and what labels and annotating need       |
| `src/editor.ts`                | Selecting, dragging, placing, and drawing wires                         |
| `src/place.ts`                 | What is about to be placed, and how it is turned                        |
| `src/pick.ts`, `src/snap.ts`   | Find what is at a place, and where wires can start and end              |
| `src/overlay.ts`               | What is selected or half done, as drawings in front of the sheet        |
| `src/dom.ts`                   | Makes parts of the page                                                 |
| `src/viewer.ts`                | Shows a drawing in an element of any page, to look around in            |
| `src/client.ts`                | Follows a project on the server, and connects again when that is needed |
| `src/protocol.ts`              | What the server sends, as `crates/cva-protocol` has it                  |
| `src/scene.ts`                 | Drawings and their transfer format, as `crates/cva-scene` has them      |
| `src/drawing.ts`, `src/arc.ts` | Turns drawings into lines and triangles                                 |
| `src/renderer.ts`              | Draws those with WebGL2                                                 |

What a design means is up to the server. This only draws what it gets.

## Editing

If the server lets the user edit, schematics can be changed. The server does the work: this sends it
commands, and shows what it expects of them until the answer is there.

| To                | Do this                                                                        |
| ----------------- | ------------------------------------------------------------------------------ |
| Select            | Click, or drag a box. To the left, the box also selects what it only touches   |
| Add to that       | Hold Shift or Ctrl                                                             |
| Move              | Drag, or press the arrow keys. Wires stay connected                            |
| Turn              | R to the left, and Shift+R to the right. Wires stay where they are             |
| Mirror            | X swaps left and right, and Y top and bottom                                   |
| Delete            | Delete                                                                         |
| Place symbols     | A, choose one, and click where it goes, as often as needed. R, X, and Y turn   |
|                   | it before that. In a wire, one with two pins replaces what is between them     |
| Place labels      | L, then the same                                                               |
| Draw a wire       | W, then click at each corner. It ends at a pin or wire, or with a second click |
| Stop or go back   | Escape                                                                         |
| Undo and do again | Ctrl+Z and Ctrl+Shift+Z                                                        |
| Save              | Ctrl+S                                                                         |
| Look around       | Drag with the middle button or a finger, or turn the wheel                     |

On a Mac, the command key does the same as Ctrl.

Symbols come from the project's own libraries and from the directory that the server was given with
`--symbols`. They are placed without numbers, as `R?`, until somebody uses Annotate.

## Working on it

```sh
npm ci
npm run check            # Types and formatting; `npm run format` formats
npm test                 # Without a browser
npm run build            # Into dist
npm run test:browser     # With a browser and the server; see test/browser/viewer.test.ts
npm run test:desktop     # With the desktop application, on Linux; see test/desktop/desktop.test.ts
npm run test:containers  # With the containers where users sign in; see ../deploy/README.md
```

The browser tests need `cargo build -p cva-server`, `npm run build`, and
`npx playwright install chromium-headless-shell`. The test of the containers needs Docker and the
same browser, and builds the server itself.

Tests of the formats read the same example files as the tests in Rust, so the two cannot drift apart.

## Limits

- Lines that are partly transparent are darker where they bend, since each straight part is drawn on
  its own.
- Small areas whose outline crosses itself may be filled differently than in KiCad.
- Images are left out once those of a drawing have 67 million pixels together.
- Very large drawings have less detail: after four million lines and triangles, dashed lines are
  solid, and arcs have few corners.
- The page does not react while it prepares a drawing, which takes up to a second or two for the
  largest boards.
- While something is dragged, the wires at it are only drawn where they were.
- Fields and pins cannot be selected on their own, so a field moves with its symbol, and cells of
  tables cannot be changed.
- Sheets, text boxes, tables, images, and ellipses cannot be turned, and new sheets cannot be added.
- Libraries that the server cannot read are left out of what it finds, without a word.
- If somebody else changes a field that the drawing does not show, the properties only have that
  after something else changes.
- Boards are always seen from the front, and all layers are shown at first.
