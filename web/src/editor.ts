/** Selecting, moving, and adding things on a sheet with the pointer and the keyboard. */

import { randomId } from "./client.ts";
import { type Overlay, boxScene, highlight, wireScene } from "./overlay.ts";
import { type Owner, ownersOf, pick, pickBox } from "./pick.ts";
import { type Orientation, type Placeable, UPRIGHT, itemAt, turned } from "./place.ts";
import type { Edit, NewItem, Turn } from "./protocol.ts";
import type { Scene } from "./scene.ts";
import { type Place, anchorsOf, isSamePlace, route, snap, toGrid } from "./snap.ts";
import type { PointerInfo, Tool } from "./viewer.ts";

/** How far something can be from the pointer to be meant, in pixels. */
const REACH = 6;
const ANCHOR_REACH = 10;

/** How far the pointer has to move before that is more than a click, in pixels. */
const DRAG_START = 4;

export type Mode = "select" | "wire" | "place";

/** What an {@link Editor} needs. */
export interface EditorEvents {
  /** Has the server change the sheet. Fails if it refuses. */
  edit(edit: Edit): Promise<void>;
  /** What to show in front of the sheet. */
  overlays(overlays: readonly Overlay[]): void;
  selection(ids: readonly string[]): void;
  mode(mode: Mode): void;
  /** The user wants to choose what to {@link Editor.place}. */
  choose(type: Placeable["type"]): void;
  /** What an item would look like. */
  preview(item: NewItem): Promise<Scene>;
}

/** What is at the pointer until the user clicks. */
interface Placing {
  readonly item: Placeable;
  orientation: Orientation;
  /** It is only there once the server has drawn it. */
  preview: Scene | null;
}

type Gesture =
  | { readonly type: "move"; readonly from: PointerInfo; by: Place; isMoving: boolean }
  | {
      readonly type: "box";
      readonly from: PointerInfo;
      to: PointerInfo;
      isMoving: boolean;
      /** What was selected before, if it stays so. */
      readonly before: readonly string[];
    };

const NOWHERE: Place = [0, 0];

export class Editor implements Tool {
  private readonly events: EditorEvents;
  private scene: Scene | null = null;
  private owners: ReadonlyMap<string, Owner> = new Map();
  /** Found when they are first needed. */
  private anchors: readonly Place[] | null = null;
  private selected: readonly string[] = [];
  private selectedScene: Scene | null = null;
  private currentMode: Mode = "select";
  private gesture: Gesture | null = null;

  /** The corners of the wire that is being drawn. */
  private wire: Place[] = [];
  private placing: Placing | null = null;
  /** Where the next corner, or what is being placed, would be. */
  private next: Place | null = null;
  /** Where the pointer was last. */
  private pointer: PointerInfo | null = null;

  /** What the server has not shown yet: moved and new items. */
  private readonly expected = new Set<Overlay>();

  constructor(events: EditorEvents) {
    this.events = events;
  }

  get selection(): readonly string[] {
    return this.selected;
  }

  get mode(): Mode {
    return this.currentMode;
  }

  set mode(mode: Exclude<Mode, "place">) {
    if (mode !== this.currentMode) this.start(mode, null);
  }

  /** The kind of thing that is being placed. */
  get placed(): Placeable["type"] | null {
    return this.placing?.item.type ?? null;
  }

  /** Adds one of these with each click, until the user stops that. */
  place(item: Placeable) {
    this.start("place", { item, orientation: UPRIGHT, preview: null });
    if (this.pointer && this.scene) this.next = this.target(this.pointer);
    void this.loadPreview();
  }

  private start(mode: Mode, placing: Placing | null) {
    this.cancel();
    this.currentMode = mode;
    this.placing = placing;
    if (mode !== "select") this.select([]);
    this.events.mode(mode);
  }

  /** Shows another revision of the sheet, or with `isOther`, another sheet, or none. */
  show(scene: Scene | null, isOther: boolean) {
    this.scene = scene;
    this.owners = scene ? ownersOf(scene) : new Map();
    this.anchors = null;
    if (isOther) {
      this.expected.clear();
      this.cancel();
    }
    // Somebody else may have deleted some.
    const left = isOther ? [] : this.selected.filter((id) => this.owners.has(id));
    this.selectedScene = null;
    if (left.length !== this.selected.length) this.select(left);
    else this.draw();
  }

  select(ids: readonly string[]) {
    this.selected = ids;
    this.selectedScene = null;
    this.draw();
    this.events.selection(ids);
  }

  deleteSelected() {
    if (this.selected.length === 0) return;
    const items = this.selected;
    this.select([]);
    void this.edit({ type: "delete", items });
  }

  /** Turns what is being placed, or else what is selected. */
  turn(turn: Turn) {
    const { placing, selected } = this;
    if (placing) {
      placing.orientation = turned(placing.orientation, turn);
      void this.loadPreview();
    } else if (selected.length > 0 && !this.gesture) {
      void this.edit({ type: "turn", items: selected, turn });
    }
  }

  /** Drops what is only half done. */
  cancel() {
    this.gesture = null;
    this.wire = [];
    this.next = null;
    this.draw();
  }

  down(pointer: PointerInfo): boolean {
    if (!this.scene) return false;
    if (this.currentMode !== "select") return true;
    const id = this.find(pointer);
    if (id === null) {
      const before = pointer.isAdding ? this.selected : [];
      this.gesture = { type: "box", from: pointer, to: pointer, isMoving: false, before };
    } else {
      if (!this.selected.includes(id))
        this.select(pointer.isAdding ? [...this.selected, id] : [id]);
      else if (pointer.isAdding) {
        this.select(this.selected.filter((other) => other !== id));
        return true;
      }
      this.gesture = { type: "move", from: pointer, by: NOWHERE, isMoving: false };
    }
    return true;
  }

  move(pointer: PointerInfo) {
    this.pointer = pointer;
    const { gesture, scene } = this;
    if (!scene) return;
    if (this.currentMode !== "select") {
      this.next = this.target(pointer);
      return this.draw();
    }
    if (!gesture) return;
    const [dx, dy] = [pointer.x - gesture.from.x, pointer.y - gesture.from.y];
    gesture.isMoving ||= Math.hypot(dx, dy) * pointer.scale >= DRAG_START;
    if (!gesture.isMoving) return;
    if (gesture.type === "box") gesture.to = pointer;
    else gesture.by = [toGrid(dx, scene.unitsPerMm), toGrid(dy, scene.unitsPerMm)];
    this.draw();
  }

  up(pointer: PointerInfo) {
    if (this.currentMode !== "select") return this.click(pointer);
    this.move(pointer);
    const { gesture } = this;
    this.gesture = null;
    if (gesture?.type === "move" && !isSamePlace(gesture.by, NOWHERE)) {
      this.moveSelected(gesture.by);
    } else if (gesture?.type === "box") {
      const { before, from, to, isMoving } = gesture;
      const found = isMoving ? pickBox(this.owners, boxOf(from, to), to.x < from.x) : [];
      this.select([...new Set([...before, ...found])]);
    } else {
      this.draw();
    }
  }

  /** A click, or a tap with a finger, which moves the drawing otherwise. */
  click(pointer: PointerInfo) {
    if (!this.scene) return;
    if (this.placing) return this.add(this.placing, this.target(pointer));
    if (this.currentMode === "wire") {
      const { place, isAnchor } = this.snapped(pointer);
      const last = this.wire.at(-1);
      if (!last) this.wire = [place];
      else if (isSamePlace(place, last)) return this.finishWire();
      else this.wire.push(...route(last, place));
      this.next = place;
      // It ends where it meets something.
      if (last && (isAnchor || this.isOnLine(place))) this.finishWire();
      else this.draw();
      return;
    }
    const id = this.find(pointer);
    this.select(id === null ? [] : [id]);
  }

  key(event: KeyboardEvent): boolean {
    if (event.ctrlKey || event.metaKey || event.altKey) return false;
    const step = toGrid(this.scene?.unitsPerMm ?? 0, this.scene?.unitsPerMm ?? 1);
    const directions: Readonly<Record<string, Place>> = {
      ArrowLeft: [-step, 0],
      ArrowRight: [step, 0],
      ArrowUp: [0, -step],
      ArrowDown: [0, step],
    };
    const direction = directions[event.key];
    if (direction && this.selected.length > 0 && !this.gesture) {
      this.moveSelected(direction);
      return true;
    }
    // The same with caps lock.
    switch (event.key.length === 1 ? event.key.toLowerCase() : event.key) {
      case "Escape":
        if (this.gesture || this.wire.length > 0) this.cancel();
        else if (this.currentMode !== "select") this.mode = "select";
        else this.select([]);
        return true;
      case "Enter":
        if (this.wire.length === 0) return false;
        this.finishWire();
        return true;
      case "Delete":
      case "Backspace":
        // Otherwise the pointer would go on moving what is not there any longer.
        this.cancel();
        this.deleteSelected();
        return true;
      case "w":
        this.mode = "wire";
        return true;
      case "a":
        this.events.choose("symbol");
        return true;
      case "l":
        this.events.choose("label");
        return true;
      case "r":
        this.turn(event.shiftKey ? "right" : "left");
        return true;
      case "x":
        this.turn("sideways");
        return true;
      case "y":
        this.turn("upsideDown");
        return true;
      default:
        return false;
    }
  }

  private find({ x, y, scale }: PointerInfo): string | null {
    return pick(this.owners, x, y, REACH / scale);
  }

  private snapped({ x, y, scale }: PointerInfo): { place: Place; isAnchor: boolean } {
    this.anchors ??= anchorsOf(this.owners);
    return snap([x, y], this.anchors, ANCHOR_REACH / scale, this.scene!.unitsPerMm);
  }

  /** Where a click would put something. */
  private target(pointer: PointerInfo): Place {
    // The grid is what brings all pins of a symbol to those of others, and not just its middle.
    if (this.placing?.item.type !== "symbol") return this.snapped(pointer).place;
    const { unitsPerMm } = this.scene!;
    return [toGrid(pointer.x, unitsPerMm), toGrid(pointer.y, unitsPerMm)];
  }

  /** Whether there is a wire, or another line, at a place. */
  private isOnLine([x, y]: Place): boolean {
    const id = pick(this.owners, x, y, 1);
    const parts = id === null ? [] : this.owners.get(id)!.parts;
    const geometry = parts.length === 1 ? parts[0]!.shapes[0]?.geometry : undefined;
    return geometry?.type === "polyline" && !geometry.closed;
  }

  private moveSelected(by: Place) {
    const items = this.selected;
    const overlay = { scene: this.highlighted(), shift: by };
    void this.edit({ type: "move", items, by, keepConnected: true }, overlay);
  }

  private add({ item, orientation, preview }: Placing, place: Place) {
    this.next = place;
    const items = [itemAt(item, randomId(), place, orientation)];
    const overlay = preview ? { scene: preview, shift: place } : undefined;
    void this.edit({ type: "add", items }, overlay);
  }

  private async loadPreview() {
    const { placing } = this;
    if (!placing) return;
    const { item, orientation } = placing;
    try {
      const preview = await this.events.preview(itemAt(item, randomId(), NOWHERE, orientation));
      // It can have been turned again since, or be another item.
      if (placing !== this.placing || orientation !== placing.orientation) return;
      placing.preview = preview;
      this.draw();
    } catch {
      // Placing it still works, or else says why not.
    }
  }

  private finishWire() {
    const { wire, scene } = this;
    this.wire = [];
    if (wire.length < 2 || !scene) return this.draw();
    const items = wire.slice(1).map((end, index) => {
      return { type: "wire", id: randomId(), start: wire[index]!, end } as const;
    });
    const overlay = { scene: wireScene(wire, scene.unitsPerMm), shift: NOWHERE };
    void this.edit({ type: "add", items }, overlay);
  }

  /** Shows what is expected of an edit until the server has done it, or not. */
  private async edit(edit: Edit, overlay?: Overlay) {
    if (overlay) this.expected.add(overlay);
    this.draw();
    try {
      await this.events.edit(edit);
    } catch {
      // Whoever gave the function tells the user.
    }
    if (overlay && this.expected.delete(overlay)) this.draw();
  }

  private highlighted(): Scene {
    const owners = this.selected.flatMap((id) => this.owners.get(id) ?? []);
    return (this.selectedScene ??= highlight(owners, this.scene?.unitsPerMm ?? 1));
  }

  private draw() {
    const { scene, gesture, wire, next } = this;
    if (!scene) return this.events.overlays([]);
    const overlays = [...this.expected];
    if (this.selected.length > 0) {
      const shift = gesture?.type === "move" ? gesture.by : NOWHERE;
      overlays.push({ scene: this.highlighted(), shift });
    }
    if (gesture?.type === "box" && gesture.isMoving) {
      const { from, to } = gesture;
      const box = boxScene(boxOf(from, to), to.x < from.x, scene.unitsPerMm, 1 / to.scale);
      overlays.push({ scene: box, shift: NOWHERE });
    }
    if (this.currentMode === "wire" && next) {
      const last = wire.at(-1);
      // Before it starts, there is a dot where it would.
      const places = last ? [...wire, ...route(last, next)] : [next];
      overlays.push({ scene: wireScene(places, scene.unitsPerMm), shift: NOWHERE });
    }
    if (this.placing?.preview && next) {
      overlays.push({ scene: this.placing.preview, shift: next });
    }
    this.events.overlays(overlays);
  }
}

function boxOf(from: PointerInfo, to: PointerInfo) {
  return {
    left: Math.min(from.x, to.x),
    top: Math.min(from.y, to.y),
    right: Math.max(from.x, to.x),
    bottom: Math.max(from.y, to.y),
  };
}
