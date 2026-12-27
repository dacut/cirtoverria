import assert from "node:assert/strict";
import { test } from "node:test";
import {
  type Drawing,
  PRIMITIVE_BYTES,
  type PageStyle,
  buildDrawing,
  dashedLines,
} from "../src/drawing.ts";
import type { Color, Geometry, Scene, Shape } from "../src/scene.ts";

const WHITE: Color = [255, 255, 255, 255];
const GREEN: Color = [0, 150, 0, 255];
const RED: Color = [201, 0, 0, 128];
const NO_PAGE: PageStyle = { size: null, color: WHITE, edge: RED };

function read({ primitives }: Drawing) {
  const data = new DataView(primitives.buffer, 0, primitives.byteLength);
  return Array.from({ length: data.byteLength / PRIMITIVE_BYTES }, (_, index) => {
    const at = index * PRIMITIVE_BYTES;
    const high = data.getInt32(at + 24, true);
    return {
      points: Array.from({ length: 6 }, (_, point) => {
        const top = (high << (28 - 4 * point)) >> 28;
        return top * 2 ** 32 + data.getUint32(at + point * 4, true);
      }),
      radius: data.getFloat32(at + 28, true),
      color: Array.from({ length: 4 }, (_, part) => data.getUint8(at + 32 + part)),
    };
  });
}

function shape(geometry: Geometry, properties: Partial<Shape> = {}): Shape {
  return { layer: 0, stroke: null, fill: undefined, geometry, ...properties };
}

function scene(shapes: Shape[], faded = false): Scene {
  return {
    unitsPerMm: 10_000,
    layers: [
      { name: "Wires", color: GREEN },
      { name: "Text", color: RED },
    ],
    images: [],
    items: [{ id: "", parent: null, faded, shapes }],
  };
}

const solid = { width: 10, paint: null, dashes: [] };
const square = [0, 0, 100, 0, 100, 100, 0, 100];

test("lines and points", () => {
  const drawing = buildDrawing(
    scene([
      shape({ type: "polyline", points: [1, 2, 3, 4, 5, 6], closed: false }, { stroke: solid }),
      shape({ type: "lines", lines: [[], [7, 8]] }, { stroke: { ...solid, paint: RED } }),
    ]),
    NO_PAGE,
  );
  assert.deepEqual(read(drawing), [
    { points: [1, 2, 3, 4, 3, 4], radius: 5, color: GREEN },
    { points: [3, 4, 5, 6, 5, 6], radius: 5, color: GREEN },
    { points: [7, 8, 7, 8, 7, 8], radius: 5, color: RED },
  ]);
  assert.deepEqual(drawing.layers, [[{ type: "primitives", start: 0, count: 3 }], []]);
});

test("points are drawn once", () => {
  const dot = { points: [5, 6, 5, 6, 5, 6], radius: 5, color: GREEN };
  const draw = (geometry: Geometry, properties: Partial<Shape>) =>
    read(buildDrawing(scene([shape(geometry, properties)]), NO_PAGE));
  const circle = { type: "circle", center: [5, 6], radius: 0 } as const;
  assert.deepEqual(draw(circle, { stroke: solid }), [dot]);
  assert.deepEqual(draw(circle, { fill: null }), []);
  const same = { type: "polyline", points: [5, 6, 5, 6, 5, 6], closed: true } as const;
  assert.deepEqual(draw(same, { stroke: solid }), [dot]);
  assert.deepEqual(draw({ ...same, points: [] }, { stroke: solid }), []);
  // A dash without a length is one as well, but a point in a line is not.
  const dotted = { ...solid, dashes: [0, 10] };
  const line = { type: "polyline", points: [5, 6, 5, 6, 10, 6], closed: false } as const;
  assert.deepEqual(draw(line, { stroke: dotted }), [dot]);
  assert.equal(draw(line, { stroke: solid }).length, 1);
});

test("fills are below their outlines", () => {
  const geometry = { type: "polyline", points: square, closed: true } as const;
  const primitives = read(
    buildDrawing(scene([shape(geometry, { fill: RED, stroke: solid })]), NO_PAGE),
  );
  assert.deepEqual(
    primitives.map(({ radius }) => radius),
    [-1, -1, 5, 5, 5, 5],
  );
  // The last line leads back to the first point.
  assert.deepEqual(primitives.at(-1)?.points, [0, 100, 0, 0, 0, 0]);

  const circle = shape({ type: "circle", center: [5, 6], radius: 9 }, { fill: null });
  assert.deepEqual(read(buildDrawing(scene([circle]), NO_PAGE)), [
    { points: [5, 6, 5, 6, 5, 6], radius: 9, color: GREEN },
  ]);
});

/** How often a polygon goes around a point, which is on none of its sides. */
function turns(points: readonly number[], x: number, y: number): number {
  let count = 0;
  for (let at = 0; at < points.length; at += 2) {
    const next = (at + 2) % points.length;
    const [x1, y1, x2, y2] = [points[at]!, points[at + 1]!, points[next]!, points[next + 1]!];
    if (y1 > y !== y2 > y && x < x1 + ((y - y1) * (x2 - x1)) / (y2 - y1)) count += y2 > y1 ? 1 : -1;
  }
  return count;
}

test("triangles of large polygons go around each point as often as the polygon", () => {
  // It goes around the middle two times, and has a hole that a slit leads to.
  const star = Array.from({ length: 600 }, (_, index) => {
    const [angle, radius] = [(4 * Math.PI * index) / 600, index % 2 === 0 ? 900 : 500 + index / 3];
    return [Math.round(radius * Math.cos(angle)), Math.round(radius * Math.sin(angle))];
  }).flat();
  const [x, y] = star as [number, number];
  const large = [...star, x, y, 1000, -40, 1040, -40, 1040, 40, 1000, 40, 1000, -40, x, y];
  const hole = [-2000, -2000, 2000, -2000, 2000, 2000, -2000, 2000, -2000, -2000, ...large];
  for (const points of [
    large,
    large.toReversed().flatMap((_, at, all) => (at % 2 ? [all[at]!, all[at - 1]!] : [])),
    hole,
  ]) {
    const polygon = shape({ type: "polyline", points, closed: true }, { fill: RED });
    const small = shape({ type: "polyline", points: square, closed: true }, { fill: null });
    const drawing = buildDrawing(scene([small, polygon, small]), NO_PAGE);
    const count = points.length / 2 - 2;
    assert.deepEqual(drawing.layers[0], [
      { type: "primitives", start: 0, count: 2 },
      { type: "polygon", start: 2, count },
      { type: "primitives", start: 2 + count, count: 2 },
    ]);
    const triangles = read(drawing).slice(2, -2);
    assert.ok(triangles.every(({ radius, color }) => radius === -1 && color.join() === RED.join()));
    const found = new Set<number>();
    for (let index = 0; index < 400; index++) {
      const at = [((index * 173) % 2203) - 1101.3, ((index * 311) % 2203) - 1101.7] as const;
      const expected = turns(points, ...at);
      found.add(Math.abs(expected));
      const sum = triangles.reduce((total, { points }) => total + turns(points, ...at), 0);
      assert.equal(sum, expected);
    }
    assert.ok(found.size > 1);
  }
});

test("layers, images, and the page are drawn in order", () => {
  const line = { type: "polyline", points: [0, 0, 1, 1], closed: false } as const;
  const corners = [0, 0, 1, 0, 0, 1];
  const image = { type: "image", image: 0, corners, opacity: 51 } as const;
  const shapes = [
    shape(line, { stroke: solid, layer: 1 }),
    shape(line, { stroke: solid }),
    shape(image),
    shape(line, { stroke: solid }),
  ];
  const drawing = buildDrawing(scene(shapes), { ...NO_PAGE, size: [1, 2] });
  assert.deepEqual(read(drawing)[2]?.points, [0, 0, 10_000, 0, 10_000, 0]);
  assert.deepEqual(drawing.page, [{ type: "primitives", start: 0, count: 6 }]);
  assert.deepEqual(drawing.layers, [
    [
      { type: "primitives", start: 6, count: 1 },
      { type: "image", image: 0, corners, opacity: 0.2 },
      { type: "primitives", start: 7, count: 1 },
    ],
    [{ type: "primitives", start: 8, count: 1 }],
  ]);
});

test("what is faded is halfway to the page", () => {
  const line = { type: "polyline", points: [0, 0, 1, 1], closed: false } as const;
  const shapes = [shape(line, { stroke: { ...solid, paint: RED } })];
  const [primitive] = read(buildDrawing(scene(shapes, true), NO_PAGE));
  assert.deepEqual(primitive?.color, [228, 127, 127, 128]);
});

test("many primitives", () => {
  const points = Array.from({ length: 10_000 }, (_, index) => index);
  const shapes = [shape({ type: "polyline", points, closed: false }, { stroke: solid })];
  const primitives = read(buildDrawing(scene(shapes), NO_PAGE));
  assert.equal(primitives.length, 4_999);
  assert.deepEqual(primitives.at(-1)?.points, [9996, 9997, 9998, 9999, 9998, 9999]);
});

test("large drawings have less detail", () => {
  const dashed = { stroke: { ...solid, dashes: [10, 10] } };
  const shapes = [
    shape({ type: "circle", center: [0, 0], radius: 100_000 }, { stroke: solid }),
    shape({ type: "polyline", points: [0, 0, 100, 0], closed: false }, dashed),
    shape({ type: "arc", points: [100_000, 0, 0, 100_000, -100_000, 0] }, { stroke: solid }),
  ];
  const count = (maxDetailed?: number) =>
    read(buildDrawing(scene(shapes), NO_PAGE, maxDetailed)).length;
  const all = count();
  assert.ok(all > 200, `${all}`);
  assert.equal(count(all), all);
  // The circle has 16 lines, the line is solid, and the arc has as many as it needs up to 16.
  assert.equal(count(0), 16 + 1 + 16);
  // Only what comes after the limit is reached.
  const circle = read(buildDrawing(scene(shapes.slice(0, 1)), NO_PAGE)).length;
  assert.equal(count(1), circle + 1 + 16);
});

test("circles can reach beyond the coordinates of a scene", () => {
  const [min, max] = [-(2 ** 31), 2 ** 31 - 1];
  for (const [x, y, radius] of [
    [max - 50, 0, 100],
    [min, max, 2 ** 32 - 1],
    [max, min, 2 ** 32 - 1],
  ] as const) {
    const circle = shape({ type: "circle", center: [x, y], radius }, { stroke: solid });
    const primitives = read(buildDrawing(scene([circle]), NO_PAGE));
    assert.equal(primitives[0]?.points[0], x + radius);
    for (const { points } of primitives) {
      for (let at = 0; at < 6; at += 2) {
        const distance = Math.hypot(points[at]! - x, points[at + 1]! - y);
        assert.ok(Math.abs(distance - radius) < 2, `${points}`);
      }
    }
  }
});

test("very large arcs are only drawn near their ends", () => {
  const arc = shape({ type: "arc", points: [0, 0, 2_000_000, 1, 1_000_000, 0] }, { stroke: solid });
  const primitives = read(buildDrawing(scene([arc]), NO_PAGE));
  assert.deepEqual(primitives[0]?.points.slice(0, 2), [0, 0]);
  assert.deepEqual(primitives.at(-1)?.points.slice(-2), [1_000_000, 0]);
  // The circle is almost straight here, so only what is far away can leave the line.
  for (const { points } of primitives) {
    assert.ok(Math.abs(points[1]!) <= Math.abs(points[0]!) / 50, `${points}`);
  }
});

test("dashes go on around corners", () => {
  assert.deepEqual(dashedLines([0, 0, 10, 0, 10, 10], [6, 2]), [
    [0, 0, 6, 0],
    [8, 0, 10, 0, 10, 4],
    [10, 6, 10, 10],
  ]);
  // The third length is a dash the first time and a gap the second.
  assert.deepEqual(dashedLines([0, 0, 12, 0], [1, 2, 3]), [
    [0, 0, 1, 0],
    [3, 0, 6, 0],
    [7, 0, 9, 0],
  ]);
  assert.deepEqual(dashedLines([0, 0, 5, 0], [0, 2]), [
    [0, 0, 0, 0],
    [2, 0, 2, 0],
    [4, 0, 4, 0],
  ]);
  for (const dashes of [[], [0, 0], [1, 1]]) {
    assert.equal(dashedLines([0, 0, 1e6, 0], dashes), null);
  }
  // However long the period is, all that comes before its end can be on the first unit.
  const none = (count: number) => [...Array<number>(count).fill(0), 2 ** 32 - 1];
  assert.equal(dashedLines([0, 0, 1, 0], none(40_000)), null);
  assert.equal(dashedLines([0, 0, 1, 0], none(1_000))?.length, 501);
});
