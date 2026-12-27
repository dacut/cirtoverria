/** KiCad's files for tests that look at the colors of drawings. */

/** The page is A4, in millimeters. */
const [WIDTH, HEIGHT] = [297, 210];

export const PAGE = [250, 250, 247];
export const RED = [255, 0, 0];
export const BLUE = [0, 0, 255];

/** A schematic with a thick red wire across the page at a height in millimeters. */
export function schematic(id: number, y: number, more = ""): string {
  return `(kicad_sch (version 20250114) (generator "test")
    (uuid "00000000-0000-0000-0000-00000000000${id}") (paper "A4") (lib_symbols)
    (wire (pts (xy 20 ${y}) (xy 180 ${y})) (stroke (width 4) (type solid) (color 255 0 0 1))
      (uuid "00000000-0000-0000-0000-000000000002")) ${more})`;
}

/** What a board's drawing has: the size of its outline, and the colors of the tracks and around. */
export const BOARD = { width: 120, height: 80 };
export const FRONT = [208, 69, 62];
export const BACK = [71, 124, 204];
export const DARK = [18, 22, 28];

/**
 * A board with two thick tracks: one across the front at a height in millimeters, and one down the
 * back at x = 60.
 */
export function board(y: number, more = ""): string {
  const { width, height } = BOARD;
  return `(kicad_pcb (version 20261031) (generator "test") (paper "A4")
    (layers (0 "F.Cu" signal "Top") (2 "B.Cu" signal) (25 "Edge.Cuts" user))
    (gr_rect (start 0 0) (end ${width} ${height}) (stroke (width 0) (type solid)) (fill no)
      (layer "Edge.Cuts") (uuid "00000000-0000-0000-0000-000000000001"))
    (segment (start 20 ${y}) (end 100 ${y}) (width 6) (layer "F.Cu")
      (uuid "00000000-0000-0000-0000-000000000002"))
    (segment (start 60 10) (end 60 70) (width 6) (layer "B.Cu")
      (uuid "00000000-0000-0000-0000-000000000003")) ${more})`;
}

/**
 * An area of a board with a hole of 20 mm by 20 mm at a place, which a slit leads to, as the fills
 * of zones have them. It has very many corners.
 */
export function area(id: number, layer: string, holeX: number, holeY: number): string {
  const corners = [[20, 10]];
  for (let x = 20; x <= 100; x += 0.125) corners.push([x, 10 + (x % 0.25)]);
  corners.push([100, 70], [20, 70], [20, 10]);
  const [right, bottom] = [holeX + 20, holeY + 20];
  corners.push([holeX, holeY], [holeX, bottom], [right, bottom], [right, holeY], [holeX, holeY]);
  const points = corners.map(([x, y]) => `(xy ${x} ${y})`).join(" ");
  return `(gr_poly (pts ${points}) (stroke (width 0) (type solid)) (fill yes) (layer "${layer}")
    (uuid "00000000-0000-0000-0000-00000000001${id}"))`;
}

/**
 * Where a place in millimeters is in a drawing of some size, when all of the page, or of something
 * else that starts at the origin, is shown, and how large a millimeter is.
 */
export function placeInDrawing(
  size: { readonly width: number; readonly height: number },
  x: number,
  y: number,
  shown = { width: WIDTH, height: HEIGHT },
): { x: number; y: number; scale: number } {
  const scale = Math.min(size.width / shown.width, size.height / shown.height) * 0.95;
  return {
    x: size.width / 2 + (x - shown.width / 2) * scale,
    y: size.height / 2 + (y - shown.height / 2) * scale,
    scale,
  };
}

/** Whether colors are about the same, as they may be converted for the screen. */
export function isNear(color: readonly number[], expected: readonly number[]): boolean {
  return (
    color.length === expected.length &&
    color.every((part, index) => Math.abs(part - expected[index]!) <= 12)
  );
}
