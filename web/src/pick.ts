/** Finds out what is at a place in a drawing. */

import { Arc } from "./arc.ts";
import type { Rectangle } from "./camera.ts";
import type { Item, Points, Scene, Shape } from "./scene.ts";

/** The ID of what cannot be selected, such as the frame around a page. */
const NONE = "0".repeat(32);

/** Arcs are taken for lines that are this close to them, as part of their radius. */
const ARC_TOLERANCE = 0.01;
const MAX_ARC_LINES = 64;

/** An item that can be selected, with its parts, such as a symbol with its pins and fields. */
export interface Owner {
  readonly id: string;
  /** The item itself comes first, if it has any shapes. */
  readonly parts: readonly Item[];
}

/** What can be selected, in the order in which it is drawn. */
export function ownersOf({ items }: Scene): Map<string, Owner> {
  const owners = new Map<string, Owner & { parts: Item[] }>();
  for (const item of items) {
    const id = item.parent ?? item.id;
    if (id === NONE) continue;
    let owner = owners.get(id);
    if (!owner) owners.set(id, (owner = { id, parts: [] }));
    if (item.id === id) owner.parts.unshift(item);
    else owner.parts.push(item);
  }
  return owners;
}

/** Lines that are as the outline of a shape, and whether the shape has an inside. */
function outlineOf({ geometry, fill }: Shape): { lines: readonly Points[]; isArea: boolean } {
  switch (geometry.type) {
    case "polyline": {
      const { points, closed } = geometry;
      const isArea = closed || fill !== undefined;
      return { lines: [closed ? [...points, points[0]!, points[1]!] : points], isArea };
    }
    case "lines":
      return { lines: geometry.lines, isArea: false };
    case "arc": {
      const [x1, y1, , , x2, y2] = geometry.points as [
        number,
        number,
        number,
        number,
        number,
        number,
      ];
      const tolerance = Math.hypot(x2 - x1, y2 - y1) * ARC_TOLERANCE;
      const lines = Arc.through(geometry.points)?.lines(tolerance, MAX_ARC_LINES);
      return { lines: lines ?? [geometry.points], isArea: fill !== undefined };
    }
    case "circle": {
      const { center, radius } = geometry;
      const circle: number[] = [];
      for (let step = 0; step <= MAX_ARC_LINES; step++) {
        const angle = (2 * Math.PI * step) / MAX_ARC_LINES;
        circle.push(center[0]! + radius * Math.cos(angle), center[1]! + radius * Math.sin(angle));
      }
      return { lines: [circle], isArea: true };
    }
    case "image": {
      const [x1, y1, x2, y2, x3, y3] = geometry.corners as Points & [number];
      return {
        lines: [[x1, y1, x2!, y2!, x2! + x3! - x1, y2! + y3! - y1!, x3!, y3!, x1, y1!]].map(
          (line) => line.map(Number),
        ),
        isArea: true,
      };
    }
  }
}

function distanceToLine(x: number, y: number, line: Points, at: number): number {
  const [x1, y1, x2, y2] = [line[at]!, line[at + 1]!, line[at + 2]!, line[at + 3]!];
  const [dx, dy] = [x2 - x1, y2 - y1];
  const length = dx * dx + dy * dy;
  const part = length > 0 ? ((x - x1) * dx + (y - y1) * dy) / length : 0;
  const near = Math.min(1, Math.max(0, part));
  return Math.hypot(x - x1 - near * dx, y - y1 - near * dy);
}

/** Whether a place is inside a polygon whose last corner is the first again, or is taken for it. */
function isInside(x: number, y: number, line: Points): boolean {
  let inside = false;
  const count = line.length / 2;
  for (let at = 0, before = count - 1; at < count; before = at++) {
    const [x1, y1] = [line[2 * at]!, line[2 * at + 1]!];
    const [x2, y2] = [line[2 * before]!, line[2 * before + 1]!];
    if (y1 > y !== y2 > y && x < ((x2 - x1) * (y - y1)) / (y2 - y1) + x1) inside = !inside;
  }
  return inside;
}

export function boundsOf(items: readonly Item[]): Rectangle | null {
  let [left, top, right, bottom] = [Infinity, Infinity, -Infinity, -Infinity];
  for (const shape of items.flatMap(({ shapes }) => shapes)) {
    for (const line of outlineOf(shape).lines) {
      for (let at = 0; at < line.length; at += 2) {
        left = Math.min(left, line[at]!);
        right = Math.max(right, line[at]!);
        top = Math.min(top, line[at + 1]!);
        bottom = Math.max(bottom, line[at + 1]!);
      }
    }
  }
  return left <= right ? { left, top, right, bottom } : null;
}

function areaOf(bounds: Rectangle | null): number {
  return bounds ? (bounds.right - bounds.left) * (bounds.bottom - bounds.top) : 0;
}

function contains(bounds: Rectangle | null, x: number, y: number, margin: number): boolean {
  return (
    bounds !== null &&
    x >= bounds.left - margin &&
    x <= bounds.right + margin &&
    y >= bounds.top - margin &&
    y <= bounds.bottom + margin
  );
}

/** Whether all of an item is a line that does not go around anything. */
function isLine({ shapes }: Item): boolean {
  return (
    shapes.length === 1 && !outlineOf(shapes[0]!).isArea && shapes[0]!.geometry.type !== "lines"
  );
}

/**
 * How well an item fits a place: the size of what is there, or `null` if it is not. Lines have no
 * size, so they are found on what is behind them, and small things before those around them.
 */
function sizeAt(item: Item, x: number, y: number, reach: number): number | null {
  const bounds = boundsOf([item]);
  if (
    !contains(
      bounds,
      x,
      y,
      reach + Math.max(0, ...item.shapes.map((s) => (s.stroke?.width ?? 0) / 2)),
    )
  ) {
    return null;
  }
  let size: number | null = null;
  for (const shape of item.shapes) {
    // Texts are too thin to be hit.
    if (shape.geometry.type === "lines") continue;
    const { lines, isArea } = outlineOf(shape);
    const width = (shape.stroke?.width ?? 0) / 2;
    for (const line of lines) {
      for (let at = 0; at < Math.max(1, line.length - 2); at += 2) {
        const isPoint = line.length === 2;
        const distance = isPoint
          ? Math.hypot(x - line[0]!, y - line[1]!)
          : distanceToLine(x, y, line, at);
        if (distance <= reach + width) return 0;
      }
      if (isArea && isInside(x, y, line)) size = Math.min(size ?? Infinity, areaOf(bounds));
    }
  }
  // Such as a text, or between the plates of a capacitor.
  return size ?? (isLine(item) ? null : areaOf(bounds));
}

/** The item at a place, or `null`. Anything within `reach` is close enough. */
export function pick(
  owners: ReadonlyMap<string, Owner>,
  x: number,
  y: number,
  reach: number,
): string | null {
  let best: { id: string; size: number } | null = null;
  for (const { id, parts } of owners.values()) {
    for (const part of parts) {
      const size = sizeAt(part, x, y, reach);
      // Of those alike, the last is in front.
      if (size !== null && (!best || size <= best.size)) best = { id, size };
    }
  }
  return best?.id ?? null;
}

function crosses(line: Points, at: number, box: Rectangle): boolean {
  let [start, end] = [0, 1];
  const [x, y] = [line[at]!, line[at + 1]!];
  const [dx, dy] = [line[at + 2]! - x, line[at + 3]! - y];
  for (const [from, by, low, high] of [
    [x, dx, box.left, box.right],
    [y, dy, box.top, box.bottom],
  ] as const) {
    if (by === 0) {
      if (from < low || from > high) return false;
      continue;
    }
    const [first, second] = [(low - from) / by, (high - from) / by];
    start = Math.max(start, Math.min(first, second));
    end = Math.min(end, Math.max(first, second));
  }
  return start <= end;
}

/**
 * The items that are completely in a box, or those that it touches. What counts are the items
 * themselves, and not their fields and pins.
 */
export function pickBox(
  owners: ReadonlyMap<string, Owner>,
  box: Rectangle,
  touching: boolean,
): string[] {
  const isIn = ({ id, parts }: Owner) => {
    const own = parts.filter((part) => part.id === id);
    const bounds = boundsOf(own);
    if (!bounds) return false;
    const isWithin =
      bounds.left >= box.left &&
      bounds.right <= box.right &&
      bounds.top >= box.top &&
      bounds.bottom <= box.bottom;
    if (isWithin || !touching) return isWithin;
    return own.some(({ shapes }) =>
      shapes.some((shape) =>
        outlineOf(shape).lines.some((line) => {
          for (let at = 0; at + 3 < line.length; at += 2) if (crosses(line, at, box)) return true;
          return false;
        }),
      ),
    );
  };
  return [...owners.values()].filter(isIn).map(({ id }) => id);
}
