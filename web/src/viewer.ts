/** Shows a drawing in an element of a page, to look around in. */

import { Arc } from "./arc.ts";
import { Camera, type Rectangle } from "./camera.ts";
import type { Overlay } from "./overlay.ts";
import { Renderer, type Theme } from "./renderer.ts";
import type { Geometry, Points, Scene, Shape } from "./scene.ts";

/** What a viewer shows. */
export interface Picture {
  readonly scene: Scene;
  /** The width and height of the page in millimeters, if there is one. */
  readonly size: readonly [number, number] | null;
  /** If there is none, it is {@link LIGHT}. */
  readonly theme?: Theme;
}

/** For drawings on paper, such as schematics. */
export const LIGHT: Theme = {
  background: [214, 214, 210, 255],
  page: [250, 250, 247, 255],
  pageEdge: [170, 170, 165, 255],
};

/** For boards, whose layers have colors for a dark background. */
export const DARK: Theme = {
  background: [18, 22, 28, 255],
  page: [18, 22, 28, 255],
  pageEdge: [70, 78, 88, 255],
};

/** What is shown if there is neither a page nor anything else, in millimeters. */
const EMPTY_SIZE = [100, 100] as const;

/** How far a key moves the drawing, as part of the window. */
const KEY_STEP = 0.1;
const KEY_ZOOM = 1.25;

/** How far a finger can move for this to still be a tap, in pixels. */
const TAP = 8;

/** Where the pointer is. */
export interface PointerInfo {
  /** In the units of the drawing, but not only whole numbers. */
  readonly x: number;
  readonly y: number;
  /** Pixels for each unit. */
  readonly scale: number;
  /** Whether the user holds the key to add to what is selected. */
  readonly isAdding: boolean;
}

/** Does something else with the pointer than to move the drawing. */
export interface Tool {
  /** The main button is pressed. Gives whether this is for the tool until it is released. */
  down(pointer: PointerInfo): boolean;
  /** The pointer moves, with the button pressed or not. */
  move(pointer: PointerInfo): void;
  up(pointer: PointerInfo): void;
  /** The user taps with a finger. */
  click(pointer: PointerInfo): void;
  /** Gives whether the key is for the tool. */
  key(event: KeyboardEvent): boolean;
  /** Drops what is only half done. */
  cancel(): void;
}

export class Viewer {
  /** What the pointer is for, if not only for looking around. */
  tool: Tool | null = null;
  /** The pointer that the tool has. */
  private toolPointer: number | null = null;
  private readonly container: HTMLElement;
  private readonly canvas = document.createElement("canvas");
  private readonly camera = new Camera();
  private readonly renderer: Renderer;
  private readonly resizes: ResizeObserver;
  /** Those that move the drawing. */
  private readonly pointers = new Map<number, { x: number; y: number; isTap: boolean }>();
  private picture: Picture | null = null;
  private hidden: ReadonlySet<string> = new Set();
  private frame = 0;

  /** Whether the user has not moved the drawing since it was fitted to the window. */
  private isFitted = true;

  /** It fills `container`. Fails if the browser has no WebGL2. */
  constructor(container: HTMLElement) {
    const { canvas } = this;
    this.container = container;
    this.renderer = new Renderer(canvas, LIGHT, () => this.redraw());
    canvas.className = "cirtoverria-viewer";
    canvas.tabIndex = 0;
    canvas.setAttribute("role", "img");
    canvas.style.cssText = "display: block; width: 100%; height: 100%; touch-action: none";
    this.label = "Drawing";
    container.append(canvas);

    canvas.addEventListener("wheel", (event) => this.onWheel(event), { passive: false });
    canvas.addEventListener("pointerdown", (event) => this.onPointerDown(event));
    canvas.addEventListener("pointermove", (event) => this.onPointerMove(event));
    canvas.addEventListener("pointerup", (event) => this.onPointerUp(event));
    canvas.addEventListener("pointercancel", (event) => {
      this.pointers.delete(event.pointerId);
      if (event.pointerId !== this.toolPointer) return;
      this.toolPointer = null;
      this.tool?.cancel();
    });
    canvas.addEventListener("keydown", (event) => this.onKey(event));
    this.resizes = new ResizeObserver(() => this.onResize());
    this.resizes.observe(container);
  }

  /** What a screen reader says that this is. */
  set label(label: string) {
    this.canvas.setAttribute("aria-label", label);
  }

  /** Shows a drawing, or nothing. All of it is shown first. */
  show(picture: Picture | null) {
    this.update(picture);
    this.fit();
  }

  /** Shows a new revision of the same drawing, in the same place. */
  update(picture: Picture | null) {
    // Preparing a large drawing takes time.
    if (isSame(picture, this.picture)) return;
    this.picture = picture;
    if (picture) this.camera.area = areaOf(picture);
    const { scene = null, size = null, theme = LIGHT } = picture ?? {};
    this.renderer.setScene(scene, size, theme);
    this.redraw();
  }

  /** Hides the layers with these names, and shows all others. */
  hideLayers(names: ReadonlySet<string>) {
    this.hidden = names;
    this.redraw();
  }

  /** Shows something in front of the drawing. */
  setOverlays(overlays: readonly Overlay[]) {
    this.renderer.setOverlays(overlays);
    this.redraw();
  }

  /** Puts the keyboard's focus on the drawing. */
  focus() {
    this.canvas.focus({ preventScroll: true });
  }

  /** Shows all of the drawing. */
  fit() {
    const { camera, picture } = this;
    this.isFitted = true;
    if (picture) camera.fit(picture.scene.unitsPerMm);
    this.redraw();
  }

  zoom(factor: number, x = this.camera.width / 2, y = this.camera.height / 2) {
    if (!this.picture) return;
    this.isFitted = false;
    this.camera.zoom(factor, x, y, this.picture.scene.unitsPerMm);
    this.redraw();
  }

  pan(dx: number, dy: number) {
    this.isFitted = false;
    this.camera.pan(dx, dy);
    this.redraw();
  }

  /** Removes the viewer from the page. It cannot be used afterwards. */
  destroy() {
    cancelAnimationFrame(this.frame);
    this.resizes.disconnect();
    this.canvas.remove();
  }

  private redraw() {
    this.frame ||= requestAnimationFrame(() => {
      this.frame = 0;
      const { camera, canvas } = this;
      // Not only when the window changes its size, as it can also move to another screen. Setting
      // them clears the drawing, even if they are the same.
      const width = Math.round(camera.width * devicePixelRatio);
      const height = Math.round(camera.height * devicePixelRatio);
      if (canvas.width !== width) canvas.width = width;
      if (canvas.height !== height) canvas.height = height;
      this.renderer.draw(camera, this.hidden);
    });
  }

  private onResize() {
    const { camera, container } = this;
    camera.width = Math.max(1, container.clientWidth);
    camera.height = Math.max(1, container.clientHeight);
    if (this.isFitted) this.fit();
    else this.redraw();
  }

  /** Where an event is in the canvas. */
  private place(event: MouseEvent): [number, number] {
    const { left, top } = this.canvas.getBoundingClientRect();
    return [event.clientX - left, event.clientY - top];
  }

  private pointerInfo(event: PointerEvent): PointerInfo {
    const [x, y] = this.camera.toDrawing(...this.place(event));
    const isAdding = event.shiftKey || event.ctrlKey || event.metaKey;
    return { x, y, scale: this.camera.scale, isAdding };
  }

  private onWheel(event: WheelEvent) {
    event.preventDefault();
    // Some browsers count in lines or pages.
    const unit = [1, 16, this.camera.height][event.deltaMode] ?? 1;
    const [dx, dy] = [event.deltaX * unit, event.deltaY * unit];
    if (event.shiftKey) {
      this.pan(-dx, -dy);
      return;
    }
    // Pinching a touchpad comes as small turns of the wheel with the control key.
    const speed = event.ctrlKey ? 0.01 : 0.002;
    this.zoom(Math.exp(-dy * speed), ...this.place(event));
  }

  private onPointerDown(event: PointerEvent) {
    // Other buttons may open a menu.
    if (event.button > 1) return;
    // Otherwise the middle button scrolls the page in some browsers.
    if (event.button === 1) event.preventDefault();
    this.canvas.setPointerCapture(event.pointerId);
    // With fingers, the drawing has to be moved as well.
    const isForTool = event.button === 0 && event.pointerType !== "touch";
    if (isForTool && this.toolPointer === null && this.tool?.down(this.pointerInfo(event))) {
      this.toolPointer = event.pointerId;
      return;
    }
    const [x, y] = this.place(event);
    // A second finger is for zooming.
    for (const pointer of this.pointers.values()) pointer.isTap = false;
    const isTap = event.pointerType === "touch" && this.pointers.size === 0;
    this.pointers.set(event.pointerId, { x, y, isTap });
  }

  private onPointerUp(event: PointerEvent) {
    const pointer = this.pointers.get(event.pointerId);
    this.pointers.delete(event.pointerId);
    if (event.pointerId === this.toolPointer) {
      this.toolPointer = null;
      this.tool?.up(this.pointerInfo(event));
    } else if (pointer?.isTap) {
      this.tool?.click(this.pointerInfo(event));
    }
  }

  private onPointerMove(event: PointerEvent) {
    const pointer = this.pointers.get(event.pointerId);
    if (!pointer) {
      if (event.pointerType !== "touch") this.tool?.move(this.pointerInfo(event));
      return;
    }
    const [x, y] = this.place(event);
    if (pointer.isTap) {
      if (Math.hypot(x - pointer.x, y - pointer.y) < TAP) return;
      pointer.isTap = false;
    }
    const other = [...this.pointers].find(([id]) => id !== event.pointerId)?.[1];
    const [dx, dy] = [x - pointer.x, y - pointer.y];
    if (other) {
      // What is under both fingers stays there, except that nothing is turned.
      const before = Math.hypot(pointer.x - other.x, pointer.y - other.y);
      const after = Math.hypot(x - other.x, y - other.y);
      this.pan(dx / 2, dy / 2);
      if (before > 0 && after > 0) {
        this.zoom(after / before, (x + other.x) / 2, (y + other.y) / 2);
      }
    } else {
      this.pan(dx, dy);
    }
    Object.assign(pointer, { x, y });
  }

  private onKey(event: KeyboardEvent) {
    if (this.tool?.key(event)) return event.preventDefault();
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    const { width, height } = this.camera;
    switch (event.key) {
      case "ArrowLeft":
        this.pan(width * KEY_STEP, 0);
        break;
      case "ArrowRight":
        this.pan(-width * KEY_STEP, 0);
        break;
      case "ArrowUp":
        this.pan(0, height * KEY_STEP);
        break;
      case "ArrowDown":
        this.pan(0, -height * KEY_STEP);
        break;
      case "+":
      case "=":
        this.zoom(KEY_ZOOM);
        break;
      case "-":
        this.zoom(1 / KEY_ZOOM);
        break;
      case "0":
      case "Home":
        this.fit();
        break;
      default:
        return;
    }
    event.preventDefault();
  }
}

/** Whether two pictures look the same because nothing in them was replaced. */
export function isSame(a: Picture | null, b: Picture | null): boolean {
  return (
    a?.scene === b?.scene &&
    a?.size?.[0] === b?.size?.[0] &&
    a?.size?.[1] === b?.size?.[1] &&
    a?.theme === b?.theme
  );
}

/** Points that reach as far as the shape does. */
function outline(geometry: Geometry & { type: "polyline" | "arc" | "image" }): Points {
  switch (geometry.type) {
    case "polyline":
      return geometry.points;
    case "image": {
      const { corners } = geometry;
      const fourth = [0, 1].map((axis) => corners[2 + axis]! + corners[4 + axis]! - corners[axis]!);
      return [...corners, ...fourth];
    }
    case "arc": {
      // Besides its ends, it can only reach farthest at the sides of its circle.
      return [...geometry.points, ...(Arc.through(geometry.points)?.sides() ?? [])];
    }
  }
}

/** Boards can have very many, so this does not make a list of them. */
function* shapesOf({ items }: Scene): Generator<Shape> {
  for (const { shapes } of items) yield* shapes;
}

/** The page, or without one, all that is drawn. */
export function areaOf({ scene, size }: Picture): Rectangle {
  if (size) {
    const [width, height] = size;
    return { left: 0, top: 0, right: width * scene.unitsPerMm, bottom: height * scene.unitsPerMm };
  }
  let [left, top, right, bottom] = [Infinity, Infinity, -Infinity, -Infinity];
  const add = (x: number, y: number, margin: number) => {
    left = Math.min(left, x - margin);
    top = Math.min(top, y - margin);
    right = Math.max(right, x + margin);
    bottom = Math.max(bottom, y + margin);
  };
  for (const { geometry, stroke } of shapesOf(scene)) {
    const margin = (stroke?.width ?? 0) / 2;
    if (geometry.type === "circle") {
      add(geometry.center[0]!, geometry.center[1]!, geometry.radius + margin);
      continue;
    }
    for (const line of geometry.type === "lines" ? geometry.lines : [outline(geometry)]) {
      for (let at = 0; at < line.length; at += 2) add(line[at]!, line[at + 1]!, margin);
    }
  }
  if (left > right) {
    const [width, height] = EMPTY_SIZE;
    return { left: 0, top: 0, right: width * scene.unitsPerMm, bottom: height * scene.unitsPerMm };
  }
  return { left, top, right, bottom };
}
