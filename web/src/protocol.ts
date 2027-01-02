/** What the server and its viewers send each other. See `crates/cva-protocol/src/lib.rs`. */

/** The only version of the protocol that this speaks. */
export const PROTOCOL_VERSION = 5;

export const INSTANCE_HEADER = "cirtoverria-instance";
export const REVISION_HEADER = "cirtoverria-revision";

export interface SessionInfo {
  readonly protocolVersion: number;
  /**
   * Whether a project keeps its ID for good. If not, the server gives it another one when it is
   * started again.
   */
  readonly projectIdsLast: boolean;
  /** There can be some that this does not know. */
  readonly permissions: readonly string[];
  /**
   * Who the user is, on a server where users sign in. Not there, or `null`, where nobody does.
   */
  readonly user?: UserInfo | null;
}

/** Somebody who is signed in. */
export interface UserInfo {
  /** What tells them from the other users of the server, for good. */
  readonly id: string;
  readonly name: string | null;
  readonly address: string | null;
  /** When they have to sign in again at the latest, in seconds since 1970. */
  readonly sessionEnds: number;
  /** If not, what is shared with a group is not for them, though they may be in it. */
  readonly groupsKnown: boolean;
}

export interface ErrorInfo {
  readonly error: string;
}

export interface ProjectEntry {
  /** What the server knows the project by. It says nothing about where the project is. */
  readonly id: string;
  /** Where the project file is, for people. Nothing is asked for with it. */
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
  /** The files with changes that are not saved, as paths from the directory of the project. */
  readonly unsaved: readonly string[];
  /** Those of them that somebody else has changed on the server's disk. */
  readonly conflicts: readonly string[];
  /**
   * The files with changes that the server has set aside, since they were made to other files
   * than those that are stored now. Nothing can be edited until they are restored or discarded.
   */
  readonly setAside: readonly string[];
  /** The sheets of the schematic, in the order of their pages, and then the board. */
  readonly drawings: readonly DrawingInfo[];
}

interface AnyDrawingInfo {
  readonly id: string;
  readonly name: string;
  /** The path of the file from the directory of the project. */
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

/** A symbol in a library. */
export interface SymbolInfo {
  readonly library: string;
  readonly name: string;
  readonly description: string;
  /** How many units it has. Each is placed on its own. */
  readonly units: number;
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
  /** Gives symbols references, on all sheets if `drawing` is null. */
  | { readonly type: "annotate"; readonly drawing: string | null; readonly reset: boolean }
  | { readonly type: "undo" }
  | { readonly type: "redo" }
  /** Overwrites what others changed in these files, but not in others. */
  | { readonly type: "save"; readonly overwrite: readonly string[] }
  | { readonly type: "discard" }
  | { readonly type: "restore" };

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
  | { readonly type: "turn"; readonly items: readonly string[]; readonly turn: Turn }
  | {
      readonly type: "setField";
      readonly item: string;
      readonly name: string;
      /** The field is removed with null. */
      readonly value: string | null;
    }
  | { readonly type: "setText"; readonly item: string; readonly text: string };

/**
 * By 90 degrees, or mirrored: `sideways` swaps left and right, and `upsideDown` top and bottom.
 */
export type Turn = "left" | "right" | "sideways" | "upsideDown";

/** For its sheet only, for all sheets, or a pin of its sheet. */
export type LabelKind = "local" | "global" | "hierarchical";

/** `x` swaps top and bottom, and `y` left and right. */
export type Mirror = "x" | "y";

export type NewItem =
  | {
      readonly type: "wire" | "bus" | "line";
      readonly id: string;
      readonly start: XY;
      readonly end: XY;
    }
  | { readonly type: "junction" | "noConnect"; readonly id: string; readonly position: XY }
  | {
      readonly type: "label";
      readonly id: string;
      readonly kind: LabelKind;
      readonly text: string;
      readonly position: XY;
      /** Where its text goes from there: 0 is to the right, 90 up, 180 to the left, 270 down. */
      readonly rotation: number;
    }
  | {
      readonly type: "symbol";
      readonly id: string;
      readonly library: string;
      readonly name: string;
      /** From 1. */
      readonly unit: number;
      readonly position: XY;
      /** By how many degrees it is turned counterclockwise. */
      readonly rotation: number;
      /** How it is mirrored after that. */
      readonly mirror: Mirror | null;
    };

export type ServerMessage =
  /** Something about the project, other than its scenes, last changed in this revision. */
  | ({ readonly type: "project" } & Position)
  | { readonly type: "reload"; readonly drawing: string }
  | { readonly type: "gone"; readonly drawing: string }
  /** A command was carried out. What it changed in watched drawings came before this. */
  | { readonly type: "done"; readonly id: string; readonly revision: number }
  | { readonly type: "rejected"; readonly id: string; readonly error: string }
  /**
   * Comes first where users sign in. The connection ends unless it is renewed, with
   * `POST /api/renew?connection=ID`, about every `renewEvery` seconds.
   */
  | { readonly type: "connection"; readonly id: string; readonly renewEvery: number }
  /**
   * The session of the user ended, or the connection was not renewed in time. The server closes it
   * after this. Whether the user has to sign in shows in the status of the next request.
   */
  | { readonly type: "signInAgain" }
  /** The user may not use the server any more. The server closes the connection after this. */
  | { readonly type: "noLongerAllowed"; readonly error: string };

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
