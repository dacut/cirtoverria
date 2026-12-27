/** Things that the user is about to place, and how they are turned. */

import type { LabelKind, Mirror, NewItem, Turn } from "./protocol.ts";
import type { Place } from "./snap.ts";

/** What to place, as often as the user wants. */
export type Placeable =
  | { readonly type: "label"; readonly kind: LabelKind; readonly text: string }
  | {
      readonly type: "symbol";
      readonly library: string;
      readonly name: string;
      readonly unit: number;
    };

/** Turned counterclockwise by so many degrees, and mirrored after that. */
export interface Orientation {
  readonly rotation: number;
  readonly mirror: Mirror | null;
}

export const UPRIGHT: Orientation = { rotation: 0, mirror: null };

/** How something is after it was also turned like this. */
export function turned({ rotation, mirror }: Orientation, turn: Turn): Orientation {
  if (turn === "left" || turn === "right") {
    // Turning before mirroring goes the other way.
    const step = (turn === "left") === (mirror === null) ? 90 : 270;
    return { rotation: (rotation + step) % 360, mirror };
  }
  const other: Mirror = turn === "sideways" ? "y" : "x";
  if (mirror === null) return { rotation, mirror: other };
  if (mirror === other) return { rotation, mirror: null };
  // Mirrored both ways is the same as turned by half.
  return { rotation: (rotation + 180) % 360, mirror: null };
}

/** The direction of a label's text, which is never written backwards. */
function direction({ rotation, mirror }: Orientation): number {
  const isSwapped = mirror === (rotation % 180 === 0 ? "y" : "x");
  return isSwapped ? (rotation + 180) % 360 : rotation;
}

export function itemAt(
  item: Placeable,
  id: string,
  position: Place,
  orientation: Orientation,
): NewItem {
  return item.type === "label"
    ? { ...item, id, position, rotation: direction(orientation) }
    : { ...item, id, position, ...orientation };
}
