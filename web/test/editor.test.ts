import assert from "node:assert/strict";
import { test } from "node:test";
import { Editor, type Mode } from "../src/editor.ts";
import type { Overlay } from "../src/overlay.ts";
import { ownersOf, pick, pickBox } from "../src/pick.ts";
import type { Edit } from "../src/protocol.ts";
import type { Geometry, Item, Scene, Shape } from "../src/scene.ts";
import { anchorsOf, route, snap, toGrid } from "../src/snap.ts";
import type { PointerInfo } from "../src/viewer.ts";

const MM = 10_000;
const G = 12_700;

function shape(geometry: Geometry, fill?: null): Shape {
  return { layer: 0, stroke: { width: 1000, paint: null, dashes: [] }, fill, geometry };
}
const line = (...points: number[]) => shape({ type: "polyline", points, closed: false });
const box = (left: number, top: number, right: number, bottom: number) =>
  shape({
    type: "polyline",
    points: [left, top, right, top, right, bottom, left, bottom],
    closed: true,
  });
const id = (number: number) => String(number).padStart(32, "0");
const item = (number: number, shapes: Shape[], parent?: number): Item => ({
  id: id(number),
  parent: parent === undefined ? null : id(parent),
  faded: false,
  shapes,
});

/** A frame, a large box with a wire over it, and a symbol with a pin, a field, and two plates. */
const FRAME = item(0, [box(0, 0, 100 * G, 100 * G)]);
const LARGE = item(1, [box(10 * G, 10 * G, 40 * G, 40 * G)]);
const WIRE = item(2, [line(5 * G, 20 * G, 30 * G, 20 * G)]);
const BODY = item(3, [line(60 * G, 9 * G, 60 * G, 11 * G), line(62 * G, 9 * G, 62 * G, 11 * G)]);
const PIN = item(4, [line(60 * G, 10 * G, 58 * G, 10 * G)], 3);
const TEXT: Geometry = { type: "lines", lines: [[60 * G, 5 * G, 64 * G, 6 * G]] };
const FIELD = item(5, [shape(TEXT)], 3);

const scene = (...items: Item[]): Scene => ({
  unitsPerMm: MM,
  layers: [{ name: "a", color: [0, 0, 0, 255] }],
  images: [],
  items,
});
const SHEET = scene(FRAME, LARGE, WIRE, PIN, FIELD, BODY);

test("small things are picked before those around them", () => {
  const owners = ownersOf(SHEET);
  const at = (x: number, y: number) => pick(owners, x * G, y * G, 1000);
  assert.equal(at(20, 30), id(1));
  assert.equal(at(20, 20), id(2));
  assert.equal(at(20, 20.05), id(2));
  assert.equal(at(20, 20.5), id(1));
  // Between its lines, on its pin, and on its text.
  for (const [x, y] of [
    [61, 9.5],
    [59, 10],
    [61, 5.9],
  ] as const)
    assert.equal(at(x, y), id(3));
  assert.equal(at(70, 70), null);
  assert.equal(at(0, 50), null);
});

test("boxes pick what is in them, or what they touch", () => {
  const owners = ownersOf(SHEET);
  const [left, top] = [4 * G, 15 * G];
  const area = { left, top, right: 31 * G, bottom: 25 * G };
  assert.deepEqual(pickBox(owners, area, false), [id(2)]);
  assert.deepEqual(pickBox(owners, area, true), [id(1), id(2)]);
  // In the middle of the large one, there is nothing of it.
  const inside = { left: 20 * G, top: 25 * G, right: 25 * G, bottom: 30 * G };
  assert.deepEqual(pickBox(owners, inside, true), []);
  // Fields can be outside.
  const symbol = { left: 59 * G, top: 8 * G, right: 63 * G, bottom: 12 * G };
  assert.deepEqual(pickBox(owners, symbol, false), [id(3)]);
});

test("wires start and end at pins and wires, or on the grid", () => {
  const anchors = anchorsOf(ownersOf(SHEET));
  const at = (x: number, y: number) => snap([x * G, y * G], anchors, 5000, MM);
  assert.deepEqual(at(58.2, 10.2), { place: [58 * G, 10 * G], isAnchor: true });
  assert.deepEqual(at(30.1, 19.9), { place: [30 * G, 20 * G], isAnchor: true });
  // Not where the pin meets the symbol.
  assert.deepEqual(at(60.1, 10.1), { place: [60 * G, 10 * G], isAnchor: false });
  assert.equal(toGrid(-1, MM), 0);
  assert.deepEqual(route([0, 0], [5, 3]), [
    [5, 0],
    [5, 3],
  ]);
  assert.deepEqual(route([0, 0], [3, 5]), [
    [0, 5],
    [3, 5],
  ]);
  assert.deepEqual(route([0, 0], [0, 5]), [[0, 5]]);
  assert.deepEqual(route([1, 1], [1, 1]), []);
});

/** An editor whose edits tests answer. */
function start(sheet = SHEET) {
  const seen = {
    edits: [] as Edit[],
    overlays: [] as readonly Overlay[],
    selection: [] as readonly string[],
    mode: "select" as Mode,
  };
  const answers: { done: () => void; refuse: () => void }[] = [];
  const editor = new Editor({
    edit(edit) {
      seen.edits.push(edit);
      return new Promise((resolve, reject) => {
        answers.push({ done: resolve, refuse: () => reject(new Error("no")) });
      });
    },
    overlays: (overlays) => (seen.overlays = overlays),
    selection: (ids) => (seen.selection = ids),
    mode: (mode) => (seen.mode = mode),
  });
  editor.show(sheet, true);
  return { editor, seen, answers };
}

/** A pointer at a place on the grid. */
const at = (x: number, y: number, isAdding = false): PointerInfo => ({
  x: x * G,
  y: y * G,
  scale: 0.002,
  isAdding,
});
const press = (key: string) => ({ key }) as KeyboardEvent;
const settle = () => new Promise((resolve) => setImmediate(resolve));

test("items are selected and dragged", async () => {
  const { editor, seen, answers } = start();
  editor.down(at(20, 20));
  editor.up(at(20.01, 20));
  assert.deepEqual([seen.selection, seen.edits], [[id(2)], []]);
  editor.down(at(61, 10, true));
  editor.up(at(61, 10, true));
  assert.deepEqual(seen.selection, [id(2), id(3)]);

  // Both are moved, by whole steps of the grid.
  editor.down(at(20, 20));
  editor.move(at(22.2, 19.1));
  assert.deepEqual(
    seen.overlays.map(({ shift }) => shift),
    [[2 * G, -G]],
  );
  editor.up(at(22.2, 19.1));
  const items = [id(2), id(3)];
  const move = { type: "move", items, by: [2 * G, -G], keepConnected: true };
  assert.deepEqual(seen.edits, [move]);
  // They are shown there until the server has done it.
  assert.deepEqual(
    seen.overlays.map(({ shift }) => shift),
    [
      [2 * G, -G],
      [0, 0],
    ],
  );
  answers[0]!.done();
  await settle();
  assert.equal(seen.overlays.length, 1);

  // The same if it refuses.
  editor.key(press("ArrowLeft"));
  assert.deepEqual(seen.edits[1], { ...move, by: [-G, 0] });
  answers[1]!.refuse();
  await settle();
  assert.equal(seen.overlays.length, 1);

  editor.down(at(20, 20, true));
  editor.up(at(20, 20, true));
  assert.deepEqual(seen.selection, [id(3)]);
  editor.key(press("Delete"));
  assert.deepEqual([seen.edits[2], seen.selection], [{ type: "delete", items: [id(3)] }, []]);
  editor.key(press("Delete"));
  assert.equal(seen.edits.length, 3);
});

test("a drag can be canceled, and others can delete what is selected", () => {
  const { editor, seen } = start();
  editor.down(at(20, 20));
  editor.move(at(25, 25));
  editor.key(press("Escape"));
  editor.up(at(25, 25));
  assert.deepEqual([seen.edits, seen.selection], [[], [id(2)]]);
  editor.show(scene(FRAME, LARGE), false);
  assert.deepEqual([seen.selection, seen.overlays], [[], []]);
  // Another sheet can have the same items.
  editor.down(at(10, 30));
  editor.up(at(10, 30));
  assert.deepEqual(seen.selection, [id(1)]);
  editor.show(SHEET, true);
  assert.deepEqual(seen.selection, []);
});

test("a box selects, to the left also what it touches", () => {
  const { editor, seen } = start();
  const drag = (from: PointerInfo, to: PointerInfo) => {
    editor.down(from);
    editor.move(to);
    assert.equal(seen.overlays.length > 0, true);
    editor.up(to);
  };
  drag(at(4, 15), at(31, 25));
  assert.deepEqual(seen.selection, [id(2)]);
  drag(at(65, 12, true), at(57, 8, true));
  assert.deepEqual(seen.selection, [id(2), id(3)]);
  drag(at(4.5, 25), at(3, 5));
  assert.deepEqual(seen.selection, []);
  assert.deepEqual(seen.edits, []);
});

test("wires are drawn from one pin to a wire", () => {
  const { editor, seen } = start();
  const click = (x: number, y: number) => {
    editor.move(at(x, y));
    editor.down(at(x, y));
    editor.up(at(x, y));
  };
  editor.key(press("w"));
  assert.equal(seen.mode, "wire");
  click(58.1, 10.1);
  click(50, 12);
  assert.equal(seen.edits.length, 0);
  // On the other wire, and not at its end.
  click(28, 20);
  const [edit] = seen.edits;
  assert.ok(edit?.type === "add");
  const lines = edit.items.map((item) => (item.type === "wire" ? [item.start, item.end] : null));
  assert.deepEqual(lines, [
    [
      [58 * G, 10 * G],
      [50 * G, 10 * G],
    ],
    [
      [50 * G, 10 * G],
      [50 * G, 12 * G],
    ],
    [
      [50 * G, 12 * G],
      [28 * G, 12 * G],
    ],
    [
      [28 * G, 12 * G],
      [28 * G, 20 * G],
    ],
  ]);

  // A second click at the same place also ends it, and Escape drops it.
  click(70, 70);
  click(75, 70);
  click(75, 70);
  assert.equal(seen.edits.length, 2);
  click(70, 70);
  click(75, 70);
  editor.key(press("Escape"));
  assert.equal(seen.mode, "wire");
  editor.key(press("Escape"));
  assert.deepEqual([seen.mode, seen.edits.length], ["select", 2]);
});
