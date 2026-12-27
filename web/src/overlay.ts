/** What the user has selected or is about to do, as drawings to show in front of the sheet. */

import type { Rectangle } from "./camera.ts";
import type { Owner } from "./pick.ts";
import type { Place } from "./snap.ts";
import type { Color, Item, Scene, Shape, Stroke } from "./scene.ts";

export const SELECTED: Color = [0, 110, 230, 255];
const BOX: Color = [0, 110, 230, 255];
const WIRE: Color = [0, 140, 60, 255];

/** How much wider lines are than in the sheet, so that they cover those, in millimeters. */
const EXTRA_WIDTH = 0.1;

/** Something to draw in front, and how far to move it. */
export interface Overlay {
  readonly scene: Scene;
  readonly shift: Place;
}

function sceneOf(unitsPerMm: number, color: Color, shapes: readonly Shape[]): Scene {
  const item: Item = { id: "", parent: null, faded: false, shapes };
  return { unitsPerMm, layers: [{ name: "", color }], images: [], items: [item] };
}

/** The same items in one color. */
export function highlight(owners: Iterable<Owner>, unitsPerMm: number): Scene {
  const extra = Math.round(EXTRA_WIDTH * unitsPerMm);
  const pen = (width = 0): Stroke => ({ width: width + extra, paint: null, dashes: [] });
  const shapes: Shape[] = [];
  for (const { parts } of owners) {
    const hasLines = parts.some(({ shapes }) => shapes.some(({ stroke }) => stroke !== null));
    for (const { geometry, stroke } of parts.flatMap(({ shapes }) => shapes)) {
      if (geometry.type === "image") {
        const [x1, y1, x2, y2, x3, y3] = geometry.corners as [
          number,
          number,
          number,
          number,
          number,
          number,
        ];
        const points = [x1, y1, x2, y2, x2 + x3 - x1, y2 + y3 - y1, x3, y3];
        const outline = { type: "polyline", points, closed: true } as const;
        shapes.push({ layer: 0, stroke: pen(), fill: undefined, geometry: outline });
      } else if (stroke) {
        shapes.push({ layer: 0, stroke: pen(stroke.width), fill: undefined, geometry });
      } else if (!hasLines) {
        // Such as junctions. Of others, this would cover what is in them.
        shapes.push({ layer: 0, stroke: pen(), fill: null, geometry });
      }
    }
  }
  return sceneOf(unitsPerMm, SELECTED, shapes);
}

/** The box that the user draws around items. It is dashed if touching them is enough. */
export function boxScene(
  { left, top, right, bottom }: Rectangle,
  isTouching: boolean,
  unitsPerMm: number,
  pixel: number,
): Scene {
  const width = Math.max(1, Math.round(pixel));
  const dashes = isTouching ? [6 * width, 4 * width] : [];
  const points = [left, top, right, top, right, bottom, left, bottom].map(Math.round);
  const geometry = { type: "polyline", points, closed: true } as const;
  const stroke = { width, paint: null, dashes };
  return sceneOf(unitsPerMm, BOX, [{ layer: 0, stroke, fill: undefined, geometry }]);
}

export function wireScene(places: readonly Place[], unitsPerMm: number): Scene {
  const geometry = { type: "polyline", points: places.flat(), closed: false } as const;
  const stroke = { width: Math.round(0.25 * unitsPerMm), paint: null, dashes: [] };
  return sceneOf(unitsPerMm, WIRE, [{ layer: 0, stroke, fill: undefined, geometry }]);
}
