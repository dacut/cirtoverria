import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  type ClientMessage,
  type Command,
  type Edit,
  type ErrorInfo,
  type ItemInfo,
  PROTOCOL_VERSION,
  type ProjectEntry,
  type ProjectInfo,
  type ServerMessage,
  type SessionInfo,
  type SymbolInfo,
  decodeUpdate,
} from "../src/protocol.ts";

/** The same files that the Rust tests check. */
function example(name: string): unknown {
  const directory = "../../crates/cva-protocol/tests/examples";
  return JSON.parse(readFileSync(new URL(`${directory}/${name}.json`, import.meta.url), "utf8"));
}

// The types say what these can be, so writing them down here checks the types too.
const position = { instance: "0b2f6a52-52a1-4a0e-a2f4-3c4d1d4f6a10", revision: 7 };
const sheet = "demo/demo.kicad_sch";
const board = "demo/demo.kicad_pcb";
const project: ProjectInfo = {
  ...position,
  name: "demo",
  error: null,
  problems: ["demo/none.kicad_sch (used by demo/demo.kicad_sch) does not exist"],
  unsaved: ["demo.kicad_sch"],
  conflicts: [],
  setAside: [],
  drawings: [
    {
      id: sheet,
      name: "demo",
      file: "demo.kicad_sch",
      size: [297, 210],
      kind: "sheet",
      page: "1",
      parent: null,
    },
    {
      id: `${sheet}/5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e`,
      name: "Power",
      file: "none.kicad_sch",
      size: null,
      kind: "sheet",
      page: "2",
      parent: sheet,
    },
    { id: board, name: "demo", file: "demo.kicad_pcb", size: [420, 297], kind: "board" },
  ],
};

test("responses are as the types say", () => {
  const permissions = ["view", "edit", "save"];
  const session: SessionInfo = {
    protocolVersion: PROTOCOL_VERSION,
    projectIdsLast: false,
    permissions,
    user: null,
  };
  assert.deepEqual(example("session"), session);
  const signedIn: SessionInfo = {
    protocolVersion: PROTOCOL_VERSION,
    projectIdsLast: true,
    permissions,
    user: {
      id: "5f0c6a1e-9b2d-4c3e-8f4a-1b2c3d4e5f60",
      name: "Ada Lovelace",
      address: null,
      sessionEnds: 1800028800,
      groupsKnown: true,
    },
  };
  assert.deepEqual(example("session-signed-in"), signedIn);
  const projects: ProjectEntry[] = [
    { id: "8a4b2c1e-3d5f-4a6b-9c7d-0e1f2a3b4c5d", path: "demo/demo.kicad_pro", name: "demo" },
  ];
  assert.deepEqual(example("projects"), projects);
  assert.deepEqual(example("project"), project);
  const fields = [{ name: "Netclass", value: "Slow" }];
  const item: ItemInfo = { ...position, kind: "label", text: "RESET", fields };
  assert.deepEqual(example("item"), item);
  const symbols: SymbolInfo[] = [
    { library: "Device", name: "R", description: "Resistor", units: 1 },
  ];
  assert.deepEqual(example("symbols"), symbols);
  const error: ErrorInfo = { error: "there is no such project" };
  assert.deepEqual(example("error"), error);
});

test("messages are as the types say", () => {
  const client: ClientMessage[] = [
    { type: "watch", drawing: sheet, ...position },
    { type: "unwatch", drawing: sheet },
  ];
  assert.deepEqual(example("client-messages"), client);
  const server: ServerMessage[] = [
    { type: "project", ...position },
    { type: "reload", drawing: sheet },
    { type: "gone", drawing: sheet },
    { type: "done", id: uuid(1), revision: 8 },
    { type: "rejected", id: uuid(2), error: "the item is locked" },
    { type: "connection", id: uuid(3), renewEvery: 300 },
    { type: "signInAgain" },
    { type: "noLongerAllowed", error: "you are blocked on this server" },
  ];
  assert.deepEqual(example("server-messages"), server);
});

const uuid = (number: number) =>
  `5c0f6ac6-5e0c-4c8c-9a6b-0000000000${String(number).padStart(2, "0")}`;

test("commands are as the types say", () => {
  const [item, start, end] = [uuid(20), [0, 0], [10_000, -25_400]] as const;
  const edits: Edit[] = [
    { type: "move", items: [item, uuid(21)], by: end, keepConnected: true },
    { type: "delete", items: [item] },
    {
      type: "add",
      items: [
        { type: "wire", id: uuid(31), start, end },
        { type: "bus", id: uuid(32), start, end },
        { type: "line", id: uuid(33), start, end },
        { type: "junction", id: uuid(34), position: end },
        { type: "noConnect", id: uuid(35), position: end },
        {
          type: "label",
          id: uuid(36),
          kind: "hierarchical",
          text: "RESET",
          position: end,
          rotation: 180,
        },
        {
          type: "symbol",
          id: uuid(37),
          library: "Device",
          name: "R",
          unit: 1,
          position: end,
          rotation: 90,
          mirror: "x",
        },
      ],
    },
    { type: "setField", item, name: "Value", value: "10k" },
    { type: "setField", item, name: "Value", value: null },
    { type: "setText", item, text: "Two\nlines" },
    { type: "turn", items: [item], turn: "upsideDown" },
  ];
  const commands: Command[] = [
    ...edits.map((edit): Command => ({ type: "edit", drawing: sheet, edit })),
    { type: "undo" },
    { type: "redo" },
    { type: "save", overwrite: ["demo.kicad_sch"] },
    { type: "discard" },
    { type: "annotate", drawing: sheet, reset: true },
    { type: "annotate", drawing: null, reset: false },
    { type: "restore" },
  ];
  const author = "0f3f8a5c-8f0e-4b0e-9d55-6c1b2f6f7a01";
  const messages = commands.map((command, index): ClientMessage => ({
    type: "command",
    id: uuid(index + 1),
    author,
    command,
  }));
  assert.deepEqual(example("commands"), messages);
});

test("updates are decoded", () => {
  const header = new TextEncoder().encode('{"drawing":"é.kicad_sch","from":7,"revision":9}');
  const change = new Uint8Array([1, 2, 3]);
  const message = new Uint8Array([header.length, 0, 0, 0, ...header, ...change]);
  const expected = { drawing: "é.kicad_sch", from: 7, revision: 9, change };
  assert.deepEqual(decodeUpdate(message.buffer), expected);
  assert.throws(() => decodeUpdate(message.buffer.slice(0, 30)));
  assert.throws(() => decodeUpdate(message.buffer.slice(0, 3)));
});
