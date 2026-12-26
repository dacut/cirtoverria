import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  type ClientMessage,
  type ErrorInfo,
  PROTOCOL_VERSION,
  type ProjectEntry,
  type ProjectInfo,
  type ServerMessage,
  type SessionInfo,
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
  drawings: [
    {
      id: sheet,
      name: "demo",
      file: sheet,
      size: [297, 210],
      kind: "sheet",
      page: "1",
      parent: null,
    },
    {
      id: `${sheet}/5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e`,
      name: "Power",
      file: "demo/none.kicad_sch",
      size: null,
      kind: "sheet",
      page: "2",
      parent: sheet,
    },
    { id: board, name: "demo", file: board, size: [420, 297], kind: "board" },
  ],
};

test("responses are as the types say", () => {
  const session: SessionInfo = { protocolVersion: PROTOCOL_VERSION, permissions: ["view"] };
  assert.deepEqual(example("session"), session);
  const projects: ProjectEntry[] = [{ path: "demo/demo.kicad_pro", name: "demo" }];
  assert.deepEqual(example("projects"), projects);
  assert.deepEqual(example("project"), project);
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
  ];
  assert.deepEqual(example("server-messages"), server);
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
