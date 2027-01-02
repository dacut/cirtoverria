import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { type TestContext, test } from "node:test";
import {
  GONE_PROJECT,
  type Network,
  OTHER_USER,
  ProjectClient,
  UNKNOWN_PROJECT,
  fetchProjects,
  randomId,
} from "../src/client.ts";
import {
  type ClientMessage,
  PROTOCOL_VERSION,
  type Position,
  type ProjectInfo,
  type ServerMessage,
} from "../src/protocol.ts";
import type { Scene } from "../src/scene.ts";

function example(name: string): Uint8Array<ArrayBuffer> {
  const file = new URL(`../../crates/cva-scene/tests/examples/${name}.hex`, import.meta.url);
  return new Uint8Array(Buffer.from(readFileSync(file, "utf8").replaceAll(/\s/g, ""), "hex"));
}

/** The ID of the project. */
const PROJECT = "8a4b2c1e-3d5f-4a6b-9c7d-0e1f2a3b4c5d";
const LISTED = { id: PROJECT, path: "demo/demo.kicad_pro", name: "demo" };
const INSTANCE = "a6498aff-3f2e-46ca-b23f-1e271db5243b";
const OTHER_INSTANCE = "0b2f6a52-52a1-4a0e-a2f4-3c4d1d4f6a10";

function info(revision: number, ...ids: string[]): ProjectInfo {
  const drawings = ids.map((id) => ({
    id,
    name: id,
    file: id,
    size: null,
    kind: "sheet" as const,
    page: "1",
    parent: null,
  }));
  const rest = { error: null, problems: [], unsaved: [], conflicts: [], setAside: [] };
  return { instance: INSTANCE, revision, name: "demo", ...rest, drawings };
}

class FakeSocket {
  readonly url: string;
  readyState = 0;
  binaryType = "";
  readonly sent: ClientMessage[] = [];
  onopen = () => {};
  onclose = () => {};
  onmessage = (_: { data: string | ArrayBuffer }) => {};

  constructor(url = "") {
    this.url = url;
  }

  open() {
    this.readyState = 1;
    this.onopen();
  }
  send(text: string) {
    this.sent.push(JSON.parse(text) as ClientMessage);
  }
  /** Says that the project has changed. */
  announce(revision: number) {
    this.tell({ type: "project", instance: INSTANCE, revision });
  }
  tell(message: ServerMessage) {
    this.onmessage({ data: JSON.stringify(message) });
  }
  update(drawing: string, from: number, revision: number, change = example("change")) {
    const header = new TextEncoder().encode(JSON.stringify({ drawing, from, revision }));
    const message = new Uint8Array([header.length, 0, 0, 0, ...header, ...change]);
    this.onmessage({ data: message.buffer });
  }
  /** Whether it only says that it is closed when {@link closed} is called, as a browser does. */
  closesLate = false;

  close() {
    if (this.closesLate) this.readyState = 2;
    else this.closed();
  }
  closed() {
    this.readyState = 3;
    this.onclose();
  }
}

function headersOf(instance: string, revision: number): Record<string, string> {
  return { "cirtoverria-instance": instance, "cirtoverria-revision": String(revision) };
}

/** A server whose answers tests can change, and what it was asked. */
class FakeServer implements Network {
  version = PROTOCOL_VERSION;
  isDown = false;
  /** The ID that it knows the project by. It is another one after it was started again. */
  id = PROJECT;
  /** Whether it says that a project keeps its ID for good. */
  idsLast = false;
  /** The status of what it says about itself. Something on the way to it can answer instead. */
  sessionStatus = 200;
  project = info(1, "a", "b");
  revision = 1;
  sceneError: string | null = null;
  /** What it says about which revision a scene is of. */
  position = () => headersOf(INSTANCE, this.revision);
  /** The ID of who is signed in, where somebody is. */
  user: string | null = null;
  /** Whether it may not read the files of the project just now. */
  isUnreadable = false;
  /** What it answers to somebody who renews a connection. */
  renewStatus = 204;
  readonly requests: string[] = [];
  /** What was asked for with something else than `GET`. */
  readonly changes: string[] = [];
  readonly sockets: FakeSocket[] = [];

  async fetch(path: string, method = "GET"): Promise<Response> {
    this.requests.push(path);
    if (method !== "GET") this.changes.push(`${method} ${path}`);
    if (this.isDown) throw new TypeError("fetch failed");
    // A server that does not know who is asking says so to whatever they ask for.
    if (this.sessionStatus === 401) return Response.json({ error: "sign in" }, { status: 401 });
    if (path.startsWith("/api/renew")) {
      if (this.renewStatus === 204) return new Response(null, { status: 204 });
      return Response.json({ error: "no" }, { status: this.renewStatus });
    }
    if (path === "/api/session") {
      if (this.sessionStatus !== 200) {
        return Response.json({ error: "there is nothing here" }, { status: this.sessionStatus });
      }
      return Response.json({
        protocolVersion: this.version,
        projectIdsLast: this.idsLast,
        permissions: ["view"],
        user: this.user && {
          id: this.user,
          name: null,
          address: null,
          sessionEnds: 0,
          groupsKnown: true,
        },
      });
    }
    if (path.startsWith("/api/item")) {
      if (!path.endsWith("item=x")) return Response.json({ error: "none" }, { status: 404 });
      return Response.json({
        instance: INSTANCE,
        revision: 1,
        kind: "wire",
        text: null,
        fields: [],
      });
    }
    if (path.startsWith("/api/symbols")) {
      return Response.json([{ library: "L", name: "R", description: "", units: 1 }]);
    }
    if (path.startsWith("/api/projects")) return Response.json([LISTED]);
    if (path.startsWith("/api/project?")) {
      if (path !== `/api/project?project=${this.id}`) {
        return Response.json({ error: "there is no such project" }, { status: 404 });
      }
      if (this.isUnreadable) return Response.json({ error: "unreadable" }, { status: 403 });
      return Response.json(this.project);
    }
    if (this.sceneError) return Response.json({ error: this.sceneError }, { status: 503 });
    return new Response(example("before"), { headers: this.position() });
  }
  connect(path: string): WebSocket {
    const socket = new FakeSocket(path);
    this.sockets.push(socket);
    return socket as unknown as WebSocket;
  }
  get socket(): FakeSocket {
    return this.sockets.at(-1)!;
  }
  scenes(): number {
    return this.requests.filter((path) => path.startsWith("/api/scene")).length;
  }
  projects(): number {
    return this.requests.filter((path) => path.startsWith("/api/project?")).length;
  }
}

/**
 * Opens the connection to a server that is at this position, and keeps no changes: it has viewers
 * load again whatever is not of its latest revision.
 */
function openStrict(socket: FakeSocket, latest: () => Position) {
  const { send } = socket;
  socket.send = (text) => {
    send.call(socket, text);
    const message = JSON.parse(text) as ClientMessage;
    if (message.type !== "watch") return;
    const { drawing, instance, revision } = message;
    const isLatest = instance === latest().instance && revision === latest().revision;
    if (!isLatest) setImmediate(() => socket.tell({ type: "reload", drawing }));
  };
  // This is always the first message.
  setImmediate(() => socket.tell({ type: "project", ...latest() }));
  socket.open();
}

/** Lets everything happen that does not wait for the clock. */
async function settle() {
  for (let turn = 0; turn < 5; turn++) await new Promise((resolve) => setImmediate(resolve));
}

interface Seen {
  /** How often the server did not know the project. */
  unknown: number;
  /** Whether it said the last time that its IDs last. */
  idsLast: boolean | null;
  projects: number;
  drawings: [string, Scene | null][];
  connections: [boolean, string | null][];
  problems: string[];
  /** Whether the server knew who it was before, each time that it did not. */
  signedOut: boolean[];
  /** Why the server is no longer asked, each time that this was said. */
  ended: string[];
}

function start(context: TestContext, server: FakeServer) {
  context.mock.timers.enable({ apis: ["setTimeout", "setInterval"] });
  const seen: Seen = {
    unknown: 0,
    idsLast: null,
    projects: 0,
    drawings: [],
    connections: [],
    problems: [],
    signedOut: [],
    ended: [],
  };
  const events = {
    permissions: (permissions: readonly string[]) => assert.deepEqual(permissions, ["view"]),
    project: () => void seen.projects++,
    drawing: (id: string, scene: Scene | null) => void seen.drawings.push([id, scene]),
    connection: (isLive: boolean, problem: string | null) =>
      void seen.connections.push([isLive, problem]),
    drawingProblem: (_: string, problem: string) => void seen.problems.push(problem),
    unknown: (idsLast: boolean) => {
      seen.unknown++;
      seen.idsLast = idsLast;
    },
    signedOut: (hadSession: boolean) => void seen.signedOut.push(hadSession),
    ended: (problem: string) => void seen.ended.push(problem),
  };
  const client = new ProjectClient(PROJECT, events, "me", server);
  // A test that fails may leave it busy.
  context.after(() => client.close());
  return { client, seen };
}

const watch = (drawing: string, revision: number) => ({
  type: "watch",
  drawing,
  instance: INSTANCE,
  revision,
});

test("a drawing is loaded, watched, and changed", async (context) => {
  const server = new FakeServer();
  const { client, seen } = start(context, server);
  client.follow("a");
  await settle();
  server.socket.open();
  assert.deepEqual(server.socket.sent, [watch("a", 1)]);
  assert.deepEqual(seen.connections, [
    [false, null],
    [true, null],
  ]);

  server.socket.update("a", 1, 3);
  assert.deepEqual(
    seen.drawings.map(([id, scene]) => [id, scene?.images.length]),
    [
      ["a", 2],
      ["a", 3],
    ],
  );
  // One that it already has.
  server.socket.update("a", 1, 3);
  assert.equal(seen.drawings.length, 2);
  assert.equal(server.scenes(), 1);
});

test("a drawing that was left is watched from where it was", async (context) => {
  const server = new FakeServer();
  const { client, seen } = start(context, server);
  client.follow("a");
  await settle();
  server.socket.open();
  client.follow("b");
  await settle();
  client.follow("a");
  assert.deepEqual(server.socket.sent, [
    watch("a", 1),
    { type: "unwatch", drawing: "a" },
    watch("b", 1),
    { type: "unwatch", drawing: "b" },
    watch("a", 1),
  ]);
  assert.deepEqual(
    seen.drawings.map(([id]) => id),
    ["a", "b", "a"],
  );
  assert.equal(server.scenes(), 2);
});

test("only the last drawing asked for is shown", async (context) => {
  const server = new FakeServer();
  const { client, seen } = start(context, server);
  client.follow("a");
  client.follow("b");
  await settle();
  assert.deepEqual(
    seen.drawings.map(([id]) => id),
    ["b"],
  );
});

test("a drawing is loaded again if changes are missing", async (context) => {
  const server = new FakeServer();
  const { client, seen } = start(context, server);
  client.follow("a");
  await settle();
  server.socket.open();

  server.revision = 5;
  server.socket.tell({ type: "reload", drawing: "a" });
  await settle();
  assert.deepEqual(server.socket.sent.at(-1), watch("a", 5));

  server.revision = 9;
  server.socket.update("a", 7, 8);
  await settle();
  assert.deepEqual(server.socket.sent.at(-1), watch("a", 9));

  server.revision = 11;
  server.socket.update("a", 9, 10, new Uint8Array([1]));
  await settle();
  assert.deepEqual(server.socket.sent.at(-1), watch("a", 11));
  assert.equal(seen.drawings.length, 4);
});

test("a drawing can go and come back", async (context) => {
  const server = new FakeServer();
  const { client, seen } = start(context, server);
  client.follow("a");
  await settle();
  server.socket.open();
  server.project = info(2, "b");
  server.socket.announce(2);
  server.socket.tell({ type: "gone", drawing: "a" });
  await settle();
  assert.deepEqual(seen.drawings.at(-1), ["a", null]);
  assert.equal(server.scenes(), 1);

  server.project = info(3, "a", "b");
  server.socket.announce(3);
  await settle();
  assert.equal(seen.drawings.at(-1)?.[1]?.images.length, 2);
  assert.equal(seen.projects, 3);

  // It goes, and is back before the project was requested.
  server.project = info(5, "a", "b");
  server.socket.announce(4);
  await settle();
  server.socket.tell({ type: "gone", drawing: "a" });
  server.socket.announce(5);
  await settle();
  assert.equal(seen.drawings.at(-1)?.[1]?.images.length, 2);
  assert.equal(seen.projects, 4);
});

test("a drawing that is gone does not come back from an older answer", async (context) => {
  const server = new FakeServer();
  const { client, seen } = start(context, server);
  client.follow("a");
  await settle();
  server.socket.open();
  const watched = server.socket.sent.length;
  server.socket.tell({ type: "reload", drawing: "a" });
  server.socket.tell({ type: "gone", drawing: "a" });
  await settle();
  assert.equal(server.scenes(), 2);
  assert.deepEqual(seen.drawings.at(-1), ["a", null]);
  assert.equal(server.socket.sent.length, watched);

  // It is not still waiting for that answer.
  client.retry();
  await settle();
  assert.equal(seen.drawings.at(-1)?.[1]?.images.length, 2);
});

test("a drawing is loaded once more if there was a reason to while it was loaded", async (context) => {
  const server = new FakeServer();
  const { client, seen } = start(context, server);
  await settle();
  server.socket.open();
  // The first request fails, and the drawing is back by the second.
  const { fetch } = server;
  let failures = 1;
  server.fetch = async (path) => {
    const response = await fetch.call(server, path);
    if (!path.startsWith("/api/scene") || failures-- <= 0) return response;
    return Response.json({ error: "gone" }, { status: 404 });
  };
  client.follow("b");
  server.socket.announce(1);
  await settle();
  assert.deepEqual(seen.problems, []);
  assert.deepEqual(server.socket.sent.at(-1), watch("b", 1));

  // Without a reason, or if it fails again, that is what the user is told.
  server.sceneError = "busy";
  server.socket.tell({ type: "reload", drawing: "b" });
  await settle();
  assert.deepEqual(seen.problems, ["busy"]);
  const before = server.scenes();
  server.socket.tell({ type: "reload", drawing: "b" });
  client.retry();
  client.retry();
  await settle();
  assert.equal(server.scenes(), before + 2);
  assert.deepEqual(seen.problems, ["busy", "busy"]);

  // To ask for the same drawing again is a reason as well.
  server.sceneError = null;
  client.follow("b");
  await settle();
  assert.equal(server.scenes(), before + 3);
  assert.equal(seen.drawings.at(-1)?.[0], "b");
});

test("a project is only requested if it changed", async (context) => {
  const server = new FakeServer();
  const { seen } = start(context, server);
  await settle();
  const { socket } = server;
  socket.open();
  socket.announce(1);
  await settle();
  assert.equal(server.projects(), 1);

  // The second change comes before the answer about the first.
  server.project = info(2, "a");
  socket.announce(2);
  server.project = info(3, "a");
  socket.announce(3);
  await settle();
  assert.deepEqual([server.projects(), seen.projects], [3, 3]);

  // One answer can do for both.
  server.project = info(5, "a");
  socket.announce(4);
  socket.announce(5);
  await settle();
  assert.deepEqual([server.projects(), seen.projects], [4, 4]);

  // The next connection starts over.
  server.isDown = true;
  socket.announce(6);
  await settle();
  assert.deepEqual(seen.connections.at(-1), [false, "The connection to the server was lost."]);
  server.isDown = false;
  server.project = info(6, "a");
  context.mock.timers.tick(625);
  await settle();
  assert.equal(server.sockets.length, 2);
  assert.equal(seen.projects, 5);
});

test("a lost connection is made again", async (context) => {
  const server = new FakeServer();
  const { client, seen } = start(context, server);
  client.follow("a");
  await settle();
  server.socket.open();
  server.socket.update("a", 1, 3);

  server.isDown = true;
  server.socket.close();
  assert.equal(seen.connections.at(-1)?.[0], false);
  // Each time it waits longer.
  for (const delay of [625, 1_250]) {
    context.mock.timers.tick(delay);
    await settle();
  }
  assert.deepEqual(seen.connections.at(-1), [false, "The server cannot be reached."]);
  assert.equal(server.sockets.length, 1);

  server.isDown = false;
  context.mock.timers.tick(2_500);
  await settle();
  server.socket.open();
  assert.equal(server.sockets.length, 2);
  assert.deepEqual(server.socket.sent, [watch("a", 3)]);
  assert.equal(server.scenes(), 1);

  client.close();
  context.mock.timers.tick(60_000);
  await settle();
  assert.equal(server.sockets.length, 2);
});

test("a project goes on with the ID that the server gives it after it was started again", async (context) => {
  const server = new FakeServer();
  const { client, seen } = start(context, server);
  client.follow("a");
  await settle();
  server.socket.open();
  let done = 0;
  void client.run({ type: "undo" }).then(() => done++);
  const [sent] = server.socket.sent.filter(({ type }) => type === "command");

  const other = "0b2f6a52-52a1-4a0e-a2f4-3c4d1d4f6a10";
  server.id = other;
  server.socket.close();
  context.mock.timers.tick(625);
  await settle();
  assert.deepEqual(seen.connections.at(-1), [false, UNKNOWN_PROJECT]);
  assert.deepEqual([seen.unknown, seen.idsLast], [1, false]);
  // No connection is tried for a project that is not there, but the server is asked again: the
  // project can also have been gone, and then the ID is good again once it is back.
  context.mock.timers.tick(1_250);
  await settle();
  assert.deepEqual([server.sockets.length, seen.unknown], [1, 2]);

  // Without waiting any longer.
  client.moveTo(other);
  await settle();
  assert.equal(server.sockets.length, 2);
  assert.ok(server.socket.url.includes(other), server.socket.url);
  server.socket.open();
  assert.deepEqual(seen.connections.at(-1), [true, null]);
  // What was not answered is asked again.
  assert.deepEqual(
    server.socket.sent.filter(({ type }) => type === "command"),
    [sent],
  );
  server.socket.tell({ type: "done", id: (sent as { id: string }).id, revision: 2 });
  await settle();
  assert.equal(done, 1);

  // Nothing that was on its way for the old ID comes in between.
  context.mock.timers.tick(60_000);
  await settle();
  assert.deepEqual([server.sockets.length, seen.unknown], [2, 2]);
  assert.ok(server.requests.at(-1)!.includes(other));
});

test("a server whose IDs last says so when it does not know the project", async (context) => {
  const server = new FakeServer();
  server.idsLast = true;
  const { client, seen } = start(context, server);
  client.follow("a");
  await settle();
  server.socket.open();

  // The project is gone, and another one is where it was.
  server.id = "0b2f6a52-52a1-4a0e-a2f4-3c4d1d4f6a10";
  server.socket.close();
  context.mock.timers.tick(625);
  await settle();
  assert.deepEqual(seen.connections.at(-1), [false, GONE_PROJECT]);
  assert.deepEqual([seen.unknown, seen.idsLast], [1, true]);

  // It can be back, such as from the trash, so the server is asked again.
  server.id = PROJECT;
  context.mock.timers.tick(1_250);
  await settle();
  assert.deepEqual([server.sockets.length, seen.unknown], [2, 1]);
  server.socket.open();
  assert.deepEqual(seen.connections.at(-1), [true, null]);
  client.close();
});

test("no answer about the server is not taken for a project that it does not know", async (context) => {
  const server = new FakeServer();
  const { client, seen } = start(context, server);
  client.follow("a");
  await settle();
  server.socket.open();

  // Something on the way to the server answers for it, as while it is started again.
  server.sessionStatus = 404;
  server.socket.close();
  context.mock.timers.tick(625);
  await settle();
  assert.deepEqual(seen.connections.at(-1), [false, "there is nothing here"]);
  assert.equal(seen.unknown, 0);

  server.sessionStatus = 200;
  context.mock.timers.tick(1_250);
  await settle();
  assert.deepEqual([server.sockets.length, seen.unknown], [2, 0]);
  client.close();
});

test("problems are told", async (context) => {
  const server = new FakeServer();
  server.sceneError = "the server is busy";
  const { client, seen } = start(context, server);
  client.follow("a");
  await settle();
  assert.deepEqual(seen.problems, ["the server is busy"]);
  server.sceneError = null;
  client.retry();
  client.retry();
  await settle();
  assert.equal(seen.drawings.length, 1);
  assert.equal(server.scenes(), 2);

  assert.deepEqual(await fetchProjects(server), { projects: [LISTED], idsLast: false });
  server.idsLast = true;
  assert.equal((await fetchProjects(server)).idsLast, true);
  server.version = PROTOCOL_VERSION + 1;
  await assert.rejects(fetchProjects(server), /another version/);
});

test("a drawing of an unknown revision is a problem, and not asked for over and over", async (context) => {
  const server = new FakeServer();
  const { client, seen } = start(context, server);
  const complete = server.position;
  const [instance, revision] = ["cirtoverria-instance", "cirtoverria-revision"] as const;
  const incomplete: Record<string, string>[] = [
    {},
    { [instance]: INSTANCE },
    { [revision]: "1" },
    { [instance]: "", [revision]: "1" },
    { [instance]: "none", [revision]: "1" },
    // The header twice.
    { [instance]: `${INSTANCE}, ${INSTANCE}`, [revision]: "1" },
    { [instance]: INSTANCE, [revision]: "" },
    { [instance]: INSTANCE, [revision]: "new" },
    { [instance]: INSTANCE, [revision]: "-1" },
    { [instance]: INSTANCE, [revision]: "9".repeat(20) },
  ];
  const { fetch } = server;
  const answers: Response[] = [];
  server.fetch = async (path) => {
    const answer = await fetch.call(server, path);
    if (path.startsWith("/api/scene")) answers.push(answer);
    return answer;
  };
  server.position = () => incomplete[0]!;
  client.follow("a");
  await settle();
  server.socket.open();
  await settle();
  for (const headers of incomplete) {
    server.position = () => headers;
    const [scenes, problems] = [server.scenes(), seen.problems.length];
    client.retry();
    await settle();
    assert.equal(server.scenes(), scenes + 1, JSON.stringify(headers));
    assert.equal(seen.problems.length, problems + 1, JSON.stringify(headers));
    assert.match(seen.problems.at(-1)!, /which revision/);
  }
  assert.deepEqual([seen.drawings, server.socket.sent], [[], []]);
  // What is left unread keeps a connection, until the browser has none left for other requests.
  assert.ok(answers.every(({ bodyUsed }) => bodyUsed));

  server.position = complete;
  client.retry();
  await settle();
  assert.deepEqual(server.socket.sent, [watch("a", 1)]);
});

/** What can be on the way to the server, by what it makes of the position of each answer. */
const WRONG_POSITIONS: Record<string, (count: number) => Record<string, string>> = {
  "from another server": () => headersOf(OTHER_INSTANCE, 5),
  "from another server each time": () => headersOf(randomId(), 5),
  "that is an old copy": () => headersOf(INSTANCE, 3),
  "that is one of two old copies": (count) => headersOf(INSTANCE, 3 + (count % 2)),
  "that is an old copy or from another server": (count) =>
    count % 2 ? headersOf(INSTANCE, 3) : headersOf(OTHER_INSTANCE, 5),
};

for (const [name, position] of Object.entries(WRONG_POSITIONS)) {
  test(`a drawing ${name} is a problem, and not asked for over and over`, async (context) => {
    const server = new FakeServer();
    server.revision = 5;
    server.project = info(5, "a", "b");
    const complete = server.position;
    let count = 0;
    server.position = () => position(count++);
    const { client, seen } = start(context, server);
    client.follow("a");
    await settle();
    openStrict(server.socket, () => ({ instance: INSTANCE, revision: server.revision }));
    const wait = async () => {
      for (let turn = 0; turn < 20; turn++) {
        await settle();
        context.mock.timers.tick(1000);
      }
    };
    await wait();
    assert.ok(server.scenes() < 10, `${server.scenes()} requests`);
    assert.equal(seen.problems.length, 1);
    assert.match(seen.problems[0]!, /could not be loaded/);

    // To try again helps once that is over, and is otherwise the same again.
    const before = server.scenes();
    client.retry();
    await wait();
    assert.ok(server.scenes() < before + 10, `${server.scenes()} requests`);
    assert.equal(seen.problems.length, 2);
    server.position = complete;
    client.retry();
    await settle();
    assert.equal(seen.problems.length, 2);
    assert.deepEqual(server.socket.sent.at(-1), watch("a", 5));
  });
}

test("a drawing is loaded once after each restart, and whenever it changes", async (context) => {
  const server = new FakeServer();
  const { client, seen } = start(context, server);
  let latest: Position = { instance: INSTANCE, revision: 50 };
  server.position = () => headersOf(latest.instance, latest.revision);
  client.follow("a");
  await settle();
  openStrict(server.socket, () => latest);
  await settle();
  let scenes = 1;
  const expectLatest = () => {
    assert.equal(server.scenes(), scenes);
    assert.deepEqual(server.socket.sent.at(-1), { type: "watch", drawing: "a", ...latest });
  };
  const change = async () => {
    latest = { ...latest, revision: latest.revision + 1 };
    server.socket.tell({ type: "reload", drawing: "a" });
    await settle();
    scenes++;
    expectLatest();
  };
  expectLatest();
  await change();

  for (let restart = 1; restart <= 3; restart++) {
    server.socket.close();
    // The numbers start over.
    latest = { instance: randomId(), revision: 1 };
    server.project = { ...info(1, "a", "b"), instance: latest.instance };
    context.mock.timers.tick(1000);
    await settle();
    assert.equal(server.sockets.length, restart + 1);
    openStrict(server.socket, () => latest);
    await settle();
    scenes++;
    expectLatest();
    for (let count = 0; count < 5; count++) await change();
  }
  assert.deepEqual(seen.problems, []);
});

test("to be told several times to load a drawing is no problem", async (context) => {
  const server = new FakeServer();
  const { client, seen } = start(context, server);
  client.follow("a");
  await settle();
  server.socket.open();
  server.socket.announce(1);
  server.revision = 2;
  // As after switching back and forth, when the answers to each `watch` come late.
  for (let count = 0; count < 5; count++) {
    server.socket.tell({ type: "reload", drawing: "a" });
    await settle();
  }
  context.mock.timers.tick(1000);
  await settle();
  assert.deepEqual(server.socket.sent.at(-1), watch("a", 2));

  // Another drawing has nothing to do with that.
  client.follow("b");
  await settle();
  assert.deepEqual(server.socket.sent.at(-1), watch("b", 2));
  assert.deepEqual(seen.problems, []);
});

test("an answer after the connection was lost is not held against the next", async (context) => {
  const server = new FakeServer();
  const { client, seen } = start(context, server);
  client.follow("a");
  await settle();
  server.socket.open();
  server.socket.announce(1);
  // The server was started again, and answers before the old connection is closed.
  server.position = () => headersOf(OTHER_INSTANCE, 1);
  for (let count = 0; count < 2; count++) {
    server.socket.tell({ type: "reload", drawing: "a" });
    context.mock.timers.tick(1000);
    await settle();
  }
  server.socket.tell({ type: "reload", drawing: "a" });
  context.mock.timers.tick(1000);
  server.socket.close();
  await settle();
  assert.deepEqual(seen.problems, []);
});

test("a quiet connection is used now and then, so that its loss is noticed", async (context) => {
  const server = new FakeServer();
  const { client } = start(context, server);
  client.follow("a");
  await settle();
  const { socket } = server;
  socket.open();
  socket.update("a", 1, 3);
  context.mock.timers.tick(30_000);
  assert.deepEqual(socket.sent, [watch("a", 1), watch("a", 3)]);

  socket.close();
  context.mock.timers.tick(60_000);
  assert.equal(socket.sent.length, 2);
  await settle();
  server.socket.open();
  client.close();
  context.mock.timers.tick(60_000);
  assert.deepEqual(server.socket.sent, [watch("a", 3)]);
});

test("commands are answered, and sent again with another connection", async (context) => {
  const server = new FakeServer();
  const { client } = start(context, server);
  client.follow("a");
  const results: string[] = [];
  const run = (name: string) =>
    client.run({ type: "undo" }).then(
      () => results.push(`${name} done`),
      (error: Error) => results.push(`${name}: ${error.message}`),
    );
  // This waits for the connection.
  void run("first");
  await settle();
  server.socket.open();
  void run("second");
  void run("third");
  const commands = () => server.socket.sent.filter((message) => message.type === "command");
  const [first, second, third] = commands();
  assert.ok(first && second && third);
  assert.deepEqual(first, {
    type: "command",
    id: first.id,
    author: "me",
    command: { type: "undo" },
  });
  server.socket.tell({ type: "rejected", id: second.id, error: "no" });
  server.socket.tell({ type: "done", id: first.id, revision: 2 });
  await settle();
  assert.deepEqual(results, ["second: no", "first done"]);

  server.socket.close();
  context.mock.timers.tick(1000);
  await settle();
  server.socket.open();
  // It is the same command, and comes after the drawing is followed.
  assert.deepEqual(server.socket.sent, [watch("a", 1), third]);
  server.socket.tell({ type: "done", id: third.id, revision: 3 });
  void run("fourth");
  client.close();
  void run("fifth");
  await settle();
  const closed = "The project was closed.";
  assert.deepEqual(results.slice(2), ["third done", `fourth: ${closed}`, `fifth: ${closed}`]);
});

test("a connection is renewed where it has to be, for as long as it is open", async (context) => {
  const server = new FakeServer();
  start(context, server);
  await settle();
  server.socket.open();
  // Nothing has to be renewed where nobody signs in.
  context.mock.timers.tick(600_000);
  await settle();
  assert.deepEqual(server.changes, []);

  server.socket.tell({ type: "connection", id: "one", renewEvery: 300 });
  context.mock.timers.tick(299_000);
  await settle();
  assert.deepEqual(server.changes, []);
  const renewal = "POST /api/renew?connection=one";
  for (const times of [1, 2]) {
    context.mock.timers.tick(300_000);
    await settle();
    assert.deepEqual(server.changes, Array(times).fill(renewal));
  }

  // That one failed says nothing about the next.
  for (const status of [404, 503]) {
    server.renewStatus = status;
    context.mock.timers.tick(300_000);
    await settle();
  }
  server.isDown = true;
  context.mock.timers.tick(300_000);
  await settle();
  assert.equal(server.changes.length, 5);
  assert.equal(server.sockets.length, 1);
  assert.equal(server.socket.readyState, 1);

  server.isDown = false;
  server.socket.close();
  context.mock.timers.tick(1_000);
  await settle();
  server.socket.open();
  context.mock.timers.tick(600_000);
  await settle();
  // The connection that it was for is gone.
  assert.equal(server.changes.length, 5);
});

test("the server is not asked until somebody has signed in, and what they did is kept", async (context) => {
  const server = new FakeServer();
  server.user = "ada";
  const { client, seen } = start(context, server);
  client.follow("a");
  await settle();
  server.socket.open();
  server.socket.tell({ type: "connection", id: "one", renewEvery: 300 });
  const results: string[] = [];
  const run = (name: string) =>
    client.run({ type: "undo" }).then(
      () => results.push(`${name} done`),
      (error: Error) => results.push(`${name}: ${error.message}`),
    );
  void run("first");
  // Every window hears that somebody signed in, also one that waits for nothing.
  client.signedIn();
  await settle();
  assert.equal(server.sockets.length, 1);
  assert.equal(server.socket.readyState, 1);

  // The connection ended, but not the session: what renews it may not have arrived.
  server.socket.tell({ type: "signInAgain" });
  assert.equal(server.sockets[0]?.readyState, 3);
  context.mock.timers.tick(1_000);
  await settle();
  assert.equal(server.sockets.length, 2);
  server.socket.open();
  assert.deepEqual(seen.signedOut, []);
  assert.deepEqual(seen.connections.at(-1), [true, null]);

  // This time the session is over too.
  server.socket.tell({ type: "connection", id: "two", renewEvery: 300 });
  server.sessionStatus = 401;
  server.socket.tell({ type: "signInAgain" });
  context.mock.timers.tick(1_000);
  await settle();
  assert.deepEqual(seen.signedOut, [true]);
  void run("second");
  const asked = server.requests.length;
  context.mock.timers.tick(3_600_000);
  await settle();
  assert.equal(server.requests.length, asked);
  assert.equal(server.sockets.length, 2);
  // Signing in can fail, and then the server is not asked either.
  client.signedIn();
  await settle();
  assert.deepEqual(seen.signedOut, [true, true]);
  assert.deepEqual(results, []);

  server.sessionStatus = 200;
  client.signedIn();
  await settle();
  server.socket.open();
  const commands = server.socket.sent.filter((message) => message.type === "command");
  assert.equal(commands.length, 2);
  for (const { id } of commands) server.socket.tell({ type: "done", id, revision: 2 });
  await settle();
  assert.deepEqual(results, ["first done", "second done"]);
  assert.deepEqual(seen.ended, []);

  // What somebody did must not be carried out in the name of whoever signs in after them.
  void run("third");
  server.sessionStatus = 401;
  server.socket.close();
  context.mock.timers.tick(1_000);
  await settle();
  assert.deepEqual(seen.signedOut, [true, true, true]);
  server.sessionStatus = 200;
  server.user = "grace";
  client.signedIn();
  await settle();
  server.socket.open();
  assert.deepEqual(results.slice(2), [`third: ${OTHER_USER}`]);
  assert.deepEqual(server.socket.sent, [watch("a", 1)]);
});

test("a renewal that is refused for want of a session waits for somebody to sign in", async (context) => {
  const server = new FakeServer();
  const { seen } = start(context, server);
  await settle();
  server.socket.open();
  server.socket.tell({ type: "connection", id: "one", renewEvery: 300 });
  server.renewStatus = 401;
  context.mock.timers.tick(300_000);
  await settle();
  assert.deepEqual(seen.signedOut, [true]);
  assert.equal(server.socket.readyState, 3);
  const asked = server.requests.length;
  context.mock.timers.tick(3_600_000);
  await settle();
  assert.equal(server.requests.length, asked);
});

test("a connection from before somebody signed in says nothing about the one after it", async (context) => {
  const server = new FakeServer();
  const { client, seen } = start(context, server);
  client.follow("a");
  await settle();
  const [old] = server.sockets;
  assert.ok(old);
  old.open();
  old.tell({ type: "connection", id: "one", renewEvery: 300 });
  // A browser takes its time to say that a connection is closed if the other end is gone.
  old.closesLate = true;
  server.renewStatus = 401;
  context.mock.timers.tick(300_000);
  await settle();
  assert.deepEqual(seen.signedOut, [true]);
  // Nor is the server asked to renew it from here on.
  const renewals = server.changes.length;
  context.mock.timers.tick(3_600_000);
  await settle();
  assert.equal(server.changes.length, renewals);

  server.renewStatus = 204;
  client.signedIn();
  await settle();
  assert.equal(server.sockets.length, 2);
  server.socket.open();
  old.tell({ type: "signInAgain" });
  old.closed();
  context.mock.timers.tick(3_600_000);
  await settle();
  assert.deepEqual(seen.connections.at(-1), [true, null]);
  assert.equal(server.sockets.length, 2);
  assert.equal(server.socket.readyState, 1);
  // What the user does goes to the connection that there is.
  const done = client.run({ type: "undo" });
  const commands = server.socket.sent.filter((message) => message.type === "command");
  assert.equal(commands.length, 1);
  for (const { id } of commands) server.socket.tell({ type: "done", id, revision: 2 });
  await done;

  // What was about to ask the server does not, once something else was refused for want of a
  // session.
  server.socket.close();
  server.sessionStatus = 401;
  client.follow("b");
  await settle();
  assert.deepEqual(seen.signedOut, [true, true]);
  const asked = server.requests.length;
  context.mock.timers.tick(3_600_000);
  await settle();
  assert.equal(server.requests.length, asked);
});

test("somebody who opens a project without a session is not taken for one who had one", async (context) => {
  const server = new FakeServer();
  server.sessionStatus = 401;
  const { client, seen } = start(context, server);
  client.follow("a");
  await settle();
  assert.deepEqual(seen.signedOut, [false]);
  // Another ID for the project is no reason to ask either.
  server.id = "moved";
  client.moveTo("moved");
  context.mock.timers.tick(3_600_000);
  await settle();
  assert.deepEqual(server.requests.filter((path) => path === "/api/session").length, 1);
  // The drawing waits for that too, and is no problem of its own.
  assert.deepEqual(seen.problems, []);

  server.sessionStatus = 200;
  client.signedIn();
  await settle();
  server.socket.open();
  await settle();
  assert.deepEqual(seen.connections.at(-1), [true, null]);
  assert.equal(seen.drawings.length, 1);
});

test("somebody who may no longer use the server does not go on asking", async (context) => {
  const server = new FakeServer();
  const { seen } = start(context, server);
  await settle();
  server.socket.open();
  server.socket.tell({ type: "noLongerAllowed", error: "you are blocked" });
  assert.deepEqual(seen.ended, ["you are blocked"]);
  assert.equal(server.socket.readyState, 3);
  const asked = server.requests.length;
  context.mock.timers.tick(3_600_000);
  await settle();
  assert.equal(server.requests.length, asked);
  assert.equal(server.sockets.length, 1);
});

test("nor does somebody who is refused from the start", async (context) => {
  const server = new FakeServer();
  server.sessionStatus = 403;
  const { seen } = start(context, server);
  await settle();
  assert.deepEqual(seen.ended, ["there is nothing here"]);
  context.mock.timers.tick(3_600_000);
  await settle();
  assert.deepEqual(server.requests, ["/api/session"]);
  assert.equal(server.sockets.length, 0);
});

test("a project that the server may not read for now is asked for again", async (context) => {
  const server = new FakeServer();
  server.isUnreadable = true;
  const { seen } = start(context, server);
  await settle();
  assert.deepEqual(seen.connections.at(-1), [false, "unreadable"]);
  server.isUnreadable = false;
  context.mock.timers.tick(1_000);
  await settle();
  server.socket.open();
  assert.deepEqual(seen.connections.at(-1), [true, null]);
  assert.deepEqual(seen.ended, []);
});

test("details of items are there, or not", async (context) => {
  const { client } = start(context, new FakeServer());
  assert.equal((await client.item("a", "x"))?.kind, "wire");
  assert.equal(await client.item("a", "y"), null);
  client.close();
});

test("symbols are found, and drawn before they are placed", async (context) => {
  const server = new FakeServer();
  const { client } = start(context, server);
  await settle();
  const [found] = await client.symbols("a b&c");
  assert.equal(found?.name, "R");
  assert.match(server.requests.at(-1)!, /search=a\+b%26c$/);
  const item = { type: "junction", id: "x", position: [0, 0] } as const;
  assert.ok((await client.preview(item)).items.length > 0);
  const query = new URLSearchParams(server.requests.at(-1)!.split("?")[1]);
  assert.deepEqual(JSON.parse(query.get("item")!), item);
  server.sceneError = "there is no such symbol";
  await assert.rejects(client.preview(item), /there is no such symbol/);
  client.close();
});

test("random IDs are UUIDs", () => {
  const ids = Array.from({ length: 100 }, randomId);
  for (const id of ids) {
    assert.match(id, /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
  }
  assert.equal(new Set(ids).size, 100);
});
