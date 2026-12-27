/** Finds the exact places that a pointer means. */

import type { Owner } from "./pick.ts";
import { boundsOf } from "./pick.ts";
import type { Item, Points } from "./scene.ts";

/** The usual grid of schematics, in millimeters. Pins of symbols are on it. */
const GRID = 1.27;

export type Place = readonly [number, number];

/** The nearest number of steps of the grid, in the units of the drawing. */
export function toGrid(distance: number, unitsPerMm: number): number {
  const step = GRID * unitsPerMm;
  // Not -0, which is another number in tests.
  return Math.round(Math.round(distance / step) * step) || 0;
}

function ends({ shapes }: Item): Points[] {
  const lines = shapes.flatMap(({ geometry }) =>
    geometry.type === "polyline" && !geometry.closed && geometry.points.length >= 4
      ? [geometry.points]
      : [],
  );
  return lines.flatMap((line) => [line.slice(0, 2), line.slice(-2)]);
}

/** Where wires can connect, as far as the drawing tells: at the ends of lines and pins. */
export function anchorsOf(owners: ReadonlyMap<string, Owner>): Place[] {
  const anchors: Place[] = [];
  const add = (points: Points | undefined) => {
    if (points) anchors.push([points[0]!, points[1]!]);
  };
  for (const { id, parts } of owners.values()) {
    const own = parts.filter((part) => part.id === id);
    if (own.length === 1 && own[0]!.shapes.length === 1) ends(own[0]!).forEach(add);
    const body = boundsOf(own);
    if (!body) continue;
    const { left, top, right, bottom } = body;
    const [middleX, middleY] = [(left + right) / 2, (top + bottom) / 2];
    for (const pin of parts) {
      if (pin.id === id) continue;
      // Wires connect to the end of a pin that is away from the symbol.
      const distance = ([x, y]: Points) => Math.hypot(x! - middleX, y! - middleY);
      add(ends(pin).sort((a, b) => distance(b) - distance(a))[0]);
      // The pins of sheets are flags that touch its edge.
      for (const { geometry } of pin.shapes) {
        if (geometry.type !== "polyline" || !geometry.closed) continue;
        for (let at = 0; at < geometry.points.length; at += 2) {
          const [x, y] = [geometry.points[at]!, geometry.points[at + 1]!];
          const isBeside = (x === left || x === right) && y >= top && y <= bottom;
          const isAbove = (y === top || y === bottom) && x >= left && x <= right;
          if (isBeside || isAbove) add([x, y]);
        }
      }
    }
  }
  return anchors;
}

/** The nearest anchor within `reach`, or else a place on the grid. */
export function snap(
  [x, y]: Place,
  anchors: readonly Place[],
  reach: number,
  unitsPerMm: number,
): { place: Place; isAnchor: boolean } {
  let best: { place: Place; distance: number } | null = null;
  for (const place of anchors) {
    const distance = Math.hypot(place[0] - x, place[1] - y);
    if (distance <= reach && (!best || distance < best.distance)) best = { place, distance };
  }
  if (best) return { place: best.place, isAnchor: true };
  return { place: [toGrid(x, unitsPerMm), toGrid(y, unitsPerMm)], isAnchor: false };
}

export function isSamePlace(a: Place, b: Place): boolean {
  return a[0] === b[0] && a[1] === b[1];
}

/** The corners of a wire from one place to another, without the first: the longer part comes first. */
export function route(from: Place, to: Place): Place[] {
  if (isSamePlace(from, to)) return [];
  const isWide = Math.abs(to[0] - from[0]) >= Math.abs(to[1] - from[1]);
  const corner: Place = isWide ? [to[0], from[1]] : [from[0], to[1]];
  return isSamePlace(corner, from) || isSamePlace(corner, to) ? [to] : [corner, to];
}
