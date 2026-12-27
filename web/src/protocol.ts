/** What the server and its viewers send each other. See `crates/cva-protocol/src/lib.rs`. */

/** The only version of the protocol that this speaks. */
export const PROTOCOL_VERSION = 1;

export const INSTANCE_HEADER = "kanga-instance";
export const REVISION_HEADER = "kanga-revision";

export interface SessionInfo {
  readonly protocolVersion: number;
  /** There can be some that this does not know. */
  readonly permissions: readonly string[];
}

export interface ErrorInfo {
  readonly error: string;
}

export interface ProjectEntry {
  readonly path: string;
  readonly name: string;
}

/** A revision of a project. The number only means something together with the instance. */
export interface Position {
  readonly instance: string;
  readonly revision: number;
}

export interface ProjectInfo extends Position {
  readonly name: string;
  /** Why the project could not be loaded when it last changed. All else is from before that. */
  readonly error: string | null;
  readonly problems: readonly string[];
  /** The files with changes that are not saved. */
  readonly unsaved: readonly string[];
  /** Those of them that somebody else has changed on the server's disk. */
  readonly conflicts: readonly string[];
  /** The sheets of the schematic, in the order of their pages, and then the board. */
  readonly drawings: readonly DrawingInfo[];
}

interface AnyDrawingInfo {
  readonly id: string;
  readonly name: string;
  readonly file: string;
  /** The width and height of the page in millimeters. */
  readonly size: readonly [number, number] | null;
}

/** A use of a sheet. */
export interface SheetInfo extends AnyDrawingInfo {
  readonly kind: "sheet";
  readonly page: string;
  readonly parent: string | null;
}

export interface BoardInfo extends AnyDrawingInfo {
  readonly kind: "board";
}

export type DrawingInfo = SheetInfo | BoardInfo;

/** What a user can see and change about an item on a sheet, besides where it is. */
export interface ItemInfo extends Position {
  /** There can be some that this does not know. */
  readonly kind: string;
  /** `null` if it has none. */
  readonly text: string | null;
  readonly fields: readonly { readonly name: string; readonly value: string }[];
}

export type ClientMessage =
  | ({ readonly type: "watch"; readonly drawing: string } & Position)
  | { readonly type: "unwatch"; readonly drawing: string }
  | {
      readonly type: "command";
      /** A random UUID, and the same one if the command is sent again. */
      readonly id: string;
      /** A random UUID for all commands that undo and redo are for. */
      readonly author: string;
      readonly command: Command;
    };

export type Command =
  | { readonly type: "edit"; readonly drawing: string; readonly edit: Edit }
  | { readonly type: "undo" }
  | { readonly type: "redo" }
  /** Overwrites what others changed in these files, but not in others. */
  | { readonly type: "save"; readonly overwrite: readonly string[] }
  | { readonly type: "discard" };

/** In the units of the sheet's scene, which are whole numbers. */
export type XY = readonly [number, number];

/** A change to a sheet. Items are named by their UUIDs. */
export type Edit =
  | {
      readonly type: "move";
      readonly items: readonly string[];
      readonly by: XY;
      readonly keepConnected: boolean;
    }
  | { readonly type: "delete"; readonly items: readonly string[] }
  | { readonly type: "add"; readonly items: readonly NewItem[] }
  | {
      readonly type: "setField";
      readonly item: string;
      readonly name: string;
      /** The field is removed with null. */
      readonly value: string | null;
    }
  | { readonly type: "setText"; readonly item: string; readonly text: string };

export type NewItem =
  | {
      readonly type: "wire" | "bus" | "line";
      readonly id: string;
      readonly start: XY;
      readonly end: XY;
    }
  | { readonly type: "junction" | "noConnect"; readonly id: string; readonly position: XY };

export type ServerMessage =
  /** Something about the project, other than its scenes, last changed in this revision. */
  | ({ readonly type: "project" } & Position)
  | { readonly type: "reload"; readonly drawing: string }
  | { readonly type: "gone"; readonly drawing: string }
  /** A command was carried out. What it changed in watched drawings came before this. */
  | { readonly type: "done"; readonly id: string; readonly revision: number }
  | { readonly type: "rejected"; readonly id: string; readonly error: string };

/** A change to the scene of a drawing, which fits it from one revision on, until another. */
export interface SceneUpdate {
  readonly drawing: string;
  readonly from: number;
  readonly revision: number;
  readonly change: Uint8Array;
}

export function decodeUpdate(message: ArrayBuffer): SceneUpdate {
  const length = new DataView(message).getUint32(0, true);
  const header = new TextDecoder().decode(new Uint8Array(message, 4, length));
  const change = new Uint8Array(message, 4 + length);
  return { ...(JSON.parse(header) as Omit<SceneUpdate, "change">), change };
}
