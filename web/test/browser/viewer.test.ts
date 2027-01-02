/**
 * Runs the server and looks at its page in a browser. Needs `npm run build`, the server's program,
 * whose path is in `CIRTOVERRIA_SERVER` if it is not where Cargo puts it, and a browser from
 * Playwright, whose name can be in `CIRTOVERRIA_BROWSER`.
 */

import assert from "node:assert/strict";
import { type ChildProcess, spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, afterEach, before, beforeEach, test } from "node:test";
import {
  type Browser,
  type Page,
  type Route,
  type WebSocketRoute,
  chromium,
  webkit,
} from "playwright";
import {
  BACK,
  BLUE,
  BOARD,
  DARK,
  FRONT,
  LIBRARY,
  PAGE,
  RED,
  SYMBOL,
  area,
  board,
  isNear,
  placeInDrawing,
  schematic,
} from "../kicad-files.ts";
import type { ProjectEntry, ProjectInfo } from "../../src/protocol.ts";

const web = join(import.meta.dirname, "../..");
const program = process.env["CIRTOVERRIA_SERVER"] ?? join(web, "../target/debug/cva-server");
const kind = process.env["CIRTOVERRIA_BROWSER"] === "webkit" ? webkit : chromium;

/** A blue pixel, stretched over 20 mm. */
const IMAGE = `(image (at 50 150) (scale 236.2) (uuid "00000000-0000-0000-0000-000000000003")
  (data "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGNgYPgPAAEDAQAIicLsAAAAAElFTkSuQmCC"))`;

const child = `(sheet (at 200 100) (size 30 20) (stroke (width 0) (type solid)) (fill (color 0 0 0 0))
  (uuid "00000000-0000-0000-0000-000000000009")
  (property "Sheetname" "Child <b>" (at 200 99 0) (effects (font (size 1.27 1.27))))
  (property "Sheetfile" "child.kicad_sch" (at 200 121 0) (effects (font (size 1.27 1.27))))
  (instances (project "demo" (path "/00000000-0000-0000-0000-000000000001" (page "2")))))`;

let directory: string;
let server: ChildProcess;
let address: string;
let browser: Browser;
let page: Page;
let errors: string[];
/** Whether the test took the server away from the page, and it is not back yet. */
let isServerAway: boolean;
/** Whether the test started the server again, so that it has other IDs for projects than the page. */
let isServerNew: boolean;
let screenshots: number;

function write(file: string, contents: string) {
  writeFileSync(join(directory, "demo", file), contents);
}

const PROJECT = "demo/demo.kicad_pro";

/** What the server knows the project by, which is something else each time that it is started. */
async function projectId(): Promise<string> {
  const projects = (await (await fetch(`${address}/api/projects`)).json()) as ProjectEntry[];
  const found = projects.find(({ path }) => path === PROJECT);
  assert.ok(found, "the server does not list the project");
  return found.id;
}

/** The address of the page of the project, as the list of projects links to it. */
async function pageOf(drawing?: string): Promise<string> {
  const parameters = new URLSearchParams({ project: await projectId(), at: PROJECT });
  if (drawing !== undefined) parameters.set("drawing", drawing);
  return `${address}/?${parameters}`;
}

/** Waits until the server has these kinds of drawings, as it can have those of another test. */
async function expectDrawings(expected: string) {
  let kinds = "";
  for (let tries = 0; tries < 100; tries++) {
    const response = await fetch(`${address}/api/project?project=${await projectId()}`);
    const { drawings = [] } = (await response.json()) as Partial<ProjectInfo>;
    kinds = drawings.map(({ kind }) => kind).join(" ");
    if (kinds === expected) return;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  assert.fail(`the server has ${kinds || "nothing"} instead of ${expected}`);
}

/** Starts the server, on the same port as before if there was one. */
async function serve(isEditable = false) {
  const listen = address ? new URL(address).host : "127.0.0.1:0";
  const symbols = join(directory, ".symbols");
  const edit = isEditable ? ["--edit", join(directory, ".unsaved"), "--symbols", symbols] : [];
  server = spawn(program, ["--listen", listen, "--web", join(web, "dist"), ...edit, directory], {
    stdio: ["ignore", "pipe", "inherit"],
  });
  address = await new Promise<string>((resolve, reject) => {
    server.stdout!.once("data", (line) => {
      const url = /http:\S+/.exec(String(line))?.[0];
      if (url) resolve(url);
      else reject(new Error(`the server said ${line}`));
    });
    server.once("error", reject);
    server.once("exit", (code) => reject(new Error(`the server ended with ${code}`)));
  });
}

async function stop() {
  const ended = new Promise((resolve) => server.once("exit", resolve));
  server.kill();
  await ended;
}

/** Stops the server that the page is connected to, until {@link returnServer}. */
async function loseServer() {
  isServerAway = true;
  await stop();
  // This can take the page longer than it takes to start another server.
  await page.locator(".connection.live").waitFor({ state: "hidden" });
}

async function returnServer(isEditable = false) {
  isServerNew = true;
  await serve(isEditable);
  // By the time that the page answers, it has told what failed before.
  await page.evaluate(() => null);
  isServerAway = false;
}

/**
 * Whether this is about a request or connection that failed, unless it is because the server
 * refused a request. The rest of it, which says why, is different in each browser.
 */
function isFailedConnection(message: string): boolean {
  return (
    /^(Failed to load resource|WebSocket connection to '[^']*' failed): /.test(message) &&
    !message.includes("the server responded with a status")
  );
}

before(async () => {
  directory = mkdtempSync(join(tmpdir(), "cva-web-"));
  mkdirSync(join(directory, ".symbols"));
  writeFileSync(join(directory, ".symbols/Test.kicad_sym"), LIBRARY);
  await serve();
  browser = await kind.launch();
});

after(async () => {
  await browser?.close();
  // One that was killed has no exit code.
  if (server && server.exitCode === null && server.signalCode === null) await stop();
  rmSync(directory, { force: true, recursive: true });
});

beforeEach(async () => {
  rmSync(join(directory, "demo"), { force: true, recursive: true });
  mkdirSync(join(directory, "demo"));
  write("demo.kicad_pro", "{}");
  write("demo.kicad_sch", schematic(1, 50, child + IMAGE));
  write("child.kicad_sch", schematic(4, 80));
  await expectDrawings("sheet sheet");
  page = await browser.newPage({ viewport: { width: 1000, height: 700 } });
  errors = [];
  isServerAway = false;
  isServerNew = false;
  screenshots = 0;
  collectErrors(page);
  // Also of the windows that it opens.
  page.context().on("page", collectErrors);
});

function collectErrors(from: Page) {
  from.on("pageerror", (error) => errors.push(String(error)));
  // Refusals of the content policy are only told here.
  from.on("console", (message) => {
    if (message.type() !== "error") return;
    // These are only expected while there is no server.
    if (isServerAway && isFailedConnection(message.text())) return;
    // A server that was started again does not know the project by the ID that the page has. The
    // page then finds out what it is called now.
    if (isServerNew && /status of 404/.test(message.text())) return;
    errors.push(message.text());
  });
}

afterEach(async () => {
  await page.close();
});

async function open() {
  await page.goto(await pageOf());
  await page.locator(".message").waitFor({ state: "hidden" });
}

/** Checks that nothing went wrong in the page. */
function expectNoErrors() {
  // In WebKit, Playwright adds an empty style for each screenshot, which the content policy refuses.
  let expected = kind === webkit ? screenshots : 0;
  const isExpected = (error: string) =>
    error.startsWith("Refused to apply a stylesheet") && expected-- > 0;
  assert.deepEqual(
    errors.filter((error) => !isExpected(error)),
    [],
  );
}

/** The color of the drawing at a place in millimeters, when all of the page or board is shown. */
async function colorAt(x: number, y: number, shown?: typeof BOARD): Promise<number[]> {
  const drawing = page.locator(".drawing");
  const place = placeInDrawing((await drawing.boundingBox())!, x, y, shown);
  screenshots++;
  const image = (await drawing.screenshot()).toString("base64");
  // The page itself is not allowed to load this.
  const reader = await browser.newPage();
  const color = await reader.evaluate(
    async ([image, x, y]) => {
      const loaded = new Image();
      loaded.src = `data:image/png;base64,${image}`;
      await loaded.decode();
      const canvas = document.createElement("canvas");
      [canvas.width, canvas.height] = [loaded.width, loaded.height];
      const context = canvas.getContext("2d")!;
      context.drawImage(loaded, 0, 0);
      return [...context.getImageData(x, y, 1, 1).data.slice(0, 3)];
    },
    [image, place.x, place.y] as const,
  );
  await reader.close();
  return color;
}

/** Waits for a color, as drawings change a little later than the page. */
async function expectColor(x: number, y: number, expected: number[], shown?: typeof BOARD) {
  let color: number[] = [];
  for (let tries = 0; tries < 40; tries++) {
    color = await colorAt(x, y, shown);
    if (isNear(color, expected)) return;
    await page.waitForTimeout(100);
  }
  assert.fail(`${color} at ${x}, ${y} is not ${expected}`);
}

test("sheets are drawn, and change when their files do", async () => {
  await page.goto(address);
  await page.getByRole("link", { name: "demo" }).click();
  await page.locator(".message").waitFor({ state: "hidden" });
  await expectColor(100, 50, RED);
  await expectColor(100, 80, PAGE);
  await expectColor(50, 150, BLUE);
  await page.locator(".connection.live").waitFor();

  write("demo.kicad_sch", schematic(1, 80, child));
  await expectColor(100, 80, RED);
  await expectColor(100, 50, PAGE);

  // A broken file leaves the drawing as it was, and says so.
  write("demo.kicad_pro", "{");
  await page.getByText("could not be loaded").waitFor();
  await expectColor(100, 80, RED);
  write("demo.kicad_pro", "{}");
  await page.getByText("could not be loaded").waitFor({ state: "hidden" });
  expectNoErrors();
});

test("sheets are chosen, and layers hidden", async () => {
  await open();
  await page.getByRole("link", { name: "Child <b>" }).click();
  await expectColor(100, 80, RED);
  await expectColor(100, 50, PAGE);
  assert.match(await page.title(), /^Child <b> – demo/);

  await page.goBack();
  await expectColor(100, 50, RED);
  await page.goForward();
  await expectColor(100, 80, RED);
  // The address leads to the same sheet.
  await page.reload();
  await expectColor(100, 80, RED);

  const wires = page.getByRole("checkbox", { name: "Wire" });
  await wires.uncheck();
  await expectColor(100, 80, PAGE);
  await wires.check();
  await expectColor(100, 80, RED);
  expectNoErrors();
});

test("boards are drawn, and change when their files do", async () => {
  write("demo.kicad_pcb", board(20));
  await open();
  // The schematic comes first.
  await expectColor(100, 50, RED);
  const link = page.getByRole("list", { name: "Board" }).getByRole("link", { name: "demo" });
  await link.click();
  await expectColor(60, 20, FRONT, BOARD);
  await expectColor(60, 50, BACK, BOARD);
  await expectColor(30, 50, DARK, BOARD);

  // Layers have the names that the board gives them.
  const front = page.getByRole("checkbox", { name: "Top" });
  await front.uncheck();
  await expectColor(60, 20, BACK, BOARD);
  await expectColor(30, 20, DARK, BOARD);
  await page.getByRole("button", { name: "Hide all layers" }).click();
  await expectColor(60, 50, DARK, BOARD);
  assert.ok(!(await page.getByRole("checkbox", { name: "B.Cu" }).isChecked()));

  // What is hidden stays so, but only on the board.
  await page.goBack();
  await expectColor(100, 50, RED);
  await page.goForward();
  await expectColor(60, 50, DARK, BOARD);
  await page.getByRole("button", { name: "Show all layers" }).click();
  await expectColor(60, 20, FRONT, BOARD);
  assert.ok(await front.isChecked());

  await page.locator(".connection.live").waitFor();
  write("demo.kicad_pcb", board(40));
  await expectColor(30, 40, FRONT, BOARD);
  await expectColor(30, 20, DARK, BOARD);

  // One that cannot be read leaves what was there before.
  write("demo.kicad_pcb", "(kicad_pcb");
  await page.getByText("so this is from before: demo/demo.kicad_pcb").waitFor();
  await expectColor(30, 40, FRONT, BOARD);
  write("demo.kicad_pcb", board(20));
  await expectColor(30, 20, FRONT, BOARD);

  // Without a drawing, there are no layers to show or hide. They are back when it is.
  await front.uncheck();
  rmSync(join(directory, "demo", "demo.kicad_pcb"));
  await page.getByText("This drawing is not in the project.").waitFor();
  await page.getByRole("heading", { name: "Layers" }).waitFor({ state: "hidden" });
  write("demo.kicad_pcb", board(20));
  await expectColor(60, 20, BACK, BOARD);
  assert.ok(!(await front.isChecked()));
  expectNoErrors();
});

test("large areas have holes", async () => {
  write("demo.kicad_pcb", board(20, area(1, "B.Cu", 25, 40) + area(2, "F.Cu", 70, 40)));
  await expectDrawings("sheet sheet board");
  await open();
  await page.getByRole("list", { name: "Board" }).getByRole("link").click();
  await expectColor(50, 40, FRONT, BOARD);
  // What one of them leaves behind does not change the next.
  await expectColor(80, 50, BACK, BOARD);
  await expectColor(35, 50, FRONT, BOARD);
  await expectColor(10, 40, DARK, BOARD);
  await page.getByRole("checkbox", { name: "Top" }).uncheck();
  await expectColor(35, 50, DARK, BOARD);
  await expectColor(80, 50, BACK, BOARD);
  expectNoErrors();
});

test("projects can have only a board", async () => {
  await open();
  await expectColor(100, 50, RED);
  await page.locator(".connection.live").waitFor();
  // What was only shown because it came first makes room for what is left.
  write("demo.kicad_pcb", board(20));
  rmSync(join(directory, "demo", "demo.kicad_sch"));
  await expectColor(30, 20, FRONT, BOARD);
  await page.reload();
  await expectColor(30, 20, FRONT, BOARD);
  assert.ok(await page.getByRole("heading", { name: "Schematic" }).isHidden());
  // It does not need a schematic.
  assert.ok(await page.getByText(/problem/).isHidden());
  expectNoErrors();
});

test("the first drawing can be chosen", async () => {
  write("demo.kicad_pcb", board(20));
  await expectDrawings("sheet sheet board");
  await open();
  await page.locator(".connection.live").waitFor();
  const before = await page.evaluate(() => history.length);
  const link = page.getByRole("list", { name: "Schematic" }).getByRole("link").first();
  await link.click();
  await page.waitForURL(/&drawing=/);
  // Nothing else is shown, so there is nothing to go back to.
  assert.equal(await page.evaluate(() => history.length), before);

  // Now there is no other in its place.
  rmSync(join(directory, "demo", "demo.kicad_sch"));
  await page.getByText("This drawing is not in the project.").waitFor();
  expectNoErrors();
});

test("a drawing can arrive before the project lists it", async () => {
  write("demo.kicad_pcb", board(20));
  await open();
  await page.getByRole("list", { name: "Board" }).getByRole("link").click();
  await expectColor(60, 20, FRONT, BOARD);
  await page.getByRole("checkbox", { name: "Top" }).uncheck();
  await page.locator(".connection.live").waitFor();
  rmSync(join(directory, "demo", "demo.kicad_pcb"));
  await page.getByText("This drawing is not in the project.").waitFor();

  // The first answer after connecting again is from before the board is back, and the next is late.
  await loseServer();
  write("demo.kicad_pcb", board(20));
  let release = () => {};
  const isReleased = new Promise<void>((resolve) => (release = resolve));
  let answers = 0;
  await page.route("**/api/project?*", async (route) => {
    const response = await route.fetch();
    // The server was started again, and does not know the project by the ID from before.
    if (!response.ok()) return route.fulfill({ response });
    const isFirst = answers++ === 0;
    const info = await response.json();
    if (isFirst) {
      info.drawings = info.drawings.filter(({ kind }: { kind: string }) => kind !== "board");
      info.revision--;
    } else {
      await isReleased;
    }
    await route.fulfill({ response, json: info });
  });
  const scene = page.waitForResponse(/\/api\/scene\?.*drawing=/);
  await returnServer();
  await (await scene).finished();
  await page.waitForTimeout(200);
  assert.ok(await page.getByText("This drawing is not in the project.").isVisible());
  release();
  await expectColor(60, 20, BACK, BOARD);
  await expectColor(30, 50, DARK, BOARD);
  assert.ok(await page.locator(".message").isHidden());
  assert.ok(!(await page.getByRole("checkbox", { name: "Top" }).isChecked()));
  expectNoErrors();
});

test("changes do not hide that a drawing does not exist", async () => {
  await open();
  await page.locator(".connection.live").waitFor();
  await page.evaluate(() => {
    history.pushState(null, "", `${location.search}&drawing=none`);
    dispatchEvent(new PopStateEvent("popstate"));
  });
  const message = page.getByText("This drawing is not in the project.");
  await message.waitFor();

  write("demo.kicad_sch", schematic(1, 80, child.replace("Child <b>", "Renamed")));
  await page.getByText("Renamed").waitFor();
  // The drawing changes at about the same time as the list.
  await page.waitForTimeout(500);
  assert.ok(await message.isVisible());
  await page.goBack();
  await message.waitFor({ state: "hidden" });
  await expectColor(100, 80, RED);
  expectNoErrors();
});

/** A scene with a thick red line, as the server would send it. The points are in 0.1 µm. */
function lineScene(from: readonly [number, number], to: readonly [number, number]): Buffer {
  const number = (value: number) => {
    const bytes = [];
    for (; value >= 128; value = Math.floor(value / 128)) bytes.push((value % 128) + 128);
    return [...bytes, value];
  };
  const distance = (value: number) => number(((value << 1) ^ (value >> 31)) >>> 0);
  const layers = [1, 4, ...Buffer.from("Wire"), 255, 0, 0, 255];
  const item = [...Array<number>(16).fill(1), 0];
  const shape = [8, 0, ...number(40_000), 2, ...from.flatMap(distance)];
  shape.push(...to.flatMap((value, axis) => distance((value - from[axis]!) | 0)));
  const head = [...Buffer.from("KSCN"), 3, ...number(10_000)];
  return Buffer.from([...head, ...layers, 0, 1, ...item, 1, ...shape]);
}

test("lines can start at the end of all coordinates", async () => {
  // Files cannot have such coordinates, but the format can.
  await page.route("**/api/scene?*", async (route) => {
    const body = lineScene([-(2 ** 31), 1_200_000], [600_000, 1_200_000]);
    await route.fulfill({ response: await route.fetch(), body });
  });
  await open();
  await expectColor(30, 120, RED);
  await expectColor(100, 120, PAGE);
  expectNoErrors();
});

test("the drawing is moved and zoomed", async () => {
  await open();
  await expectColor(100, 50, RED);
  const box = (await page.locator(".drawing").boundingBox())!;
  const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
  const { scale } = placeInDrawing(box, 0, 0);

  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x, y + 30 * scale, { steps: 3 });
  await page.mouse.up();
  await expectColor(100, 80, RED);

  await page.getByRole("button", { name: "Show all of the drawing" }).click();
  await expectColor(100, 50, RED);

  // The wire is 55 mm above the middle, and so 27.5 mm once it is half as large.
  await page.mouse.move(x, y);
  await page.mouse.wheel(0, Math.log(2) / 0.002);
  await expectColor(140, 105 - 27.5, RED);
  await page.locator("canvas").press("Home");
  await expectColor(100, 50, RED);
  expectNoErrors();
});

test("the page connects again after the server was away", async () => {
  await open();
  await page.locator(".connection.live").waitFor();
  // Until now, it can be the drawing of another test.
  await expectColor(100, 50, RED);
  const before = await projectId();
  await loseServer();
  // The first of these is soon followed by the second.
  await page
    .getByText(/^The (connection to the server was lost|server cannot be reached)\./)
    .waitFor();
  await expectColor(100, 50, RED);

  write("demo.kicad_sch", schematic(1, 80));
  await returnServer();
  await page.locator(".connection.live").waitFor();
  await expectColor(100, 80, RED);
  await page.getByText("Child <b>").waitFor({ state: "hidden" });
  // The server has given the project another ID, and the address of the page says which.
  const id = await projectId();
  assert.notEqual(id, before);
  assert.equal(new URL(page.url()).searchParams.get("project"), id);
  expectNoErrors();
});

/**
 * Has the page told that a project keeps its ID for good, as a server with a catalog says. The
 * servers of these tests have none, and give a project another ID when they are started again.
 */
async function sayThatIdsLast() {
  await page.route("**/api/session", async (route) => {
    try {
      const response = await route.fetch();
      await route.fulfill({ response, json: { ...(await response.json()), projectIdsLast: true } });
    } catch {
      // There is no server just now.
      await route.abort();
    }
  });
}

test("a project that is gone is not taken for another where IDs last", async () => {
  // To the page, the project is gone after the server was started again, and the one at its path
  // is another.
  await sayThatIdsLast();
  const lists: string[] = [];
  page.on("request", (request) => {
    if (new URL(request.url()).pathname === "/api/projects") lists.push(request.url());
  });
  await open();
  await page.locator(".connection.live").waitFor();
  await expectColor(100, 50, RED);
  const before = await projectId();
  await loseServer();
  write("demo.kicad_sch", schematic(1, 80));
  await returnServer();
  assert.notEqual(await projectId(), before);

  const gone = page.getByText("The server has no such project. It may have been deleted.");
  await gone.waitFor();
  // It asks again, as the project can be back. It does not ask what else is there.
  await page.waitForResponse((response) => /\/api\/project\?/.test(response.url()));
  await page.waitForResponse((response) => /\/api\/project\?/.test(response.url()));
  assert.equal(new URL(page.url()).searchParams.get("project"), before);
  assert.deepEqual(lists, []);
  assert.ok(await page.locator(".connection.live").isHidden());
  // It is said aloud as something else than a lost connection, and not only shown.
  assert.match(await page.locator("body").ariaSnapshot(), /status: No such project/);
  // What it shows is still the project from before, whose wire is elsewhere.
  await expectColor(100, 50, RED);
  assert.ok(!isNear(await colorAt(100, 80), RED));
  await page.unrouteAll({ behavior: "ignoreErrors" });
  expectNoErrors();
});

/**
 * Stands in for what signs users in, in front of a server. The servers of these tests have nobody
 * sign in, so this answers for them until somebody went to sign in, which works if `works`. It
 * gives where they were sent back to, each time.
 */
async function requireSignIn(works: boolean): Promise<string[]> {
  let isSignedIn = false;
  const wentBackTo: string[] = [];
  // For all windows, as signing in again is in another one.
  const context = page.context();
  await context.route("**/api/**", async (route) => {
    if (!isSignedIn) {
      return route.fulfill({ status: 401, json: { error: "sign in to use this server" } });
    }
    if (new URL(route.request().url()).pathname !== "/api/session") return route.fallback();
    // A server where users sign in says who is asking.
    const response = await route.fetch();
    const user = { id: "ada", name: null, address: null, sessionEnds: 0, groupsKnown: true };
    await route.fulfill({ response, json: { ...(await response.json()), user } });
  });
  await context.route("**/oauth2/start?*", async (route) => {
    const back = new URL(route.request().url()).searchParams.get("rd") ?? "";
    wentBackTo.push(back);
    isSignedIn = works;
    const link = back.replaceAll("&", "&amp;").replaceAll('"', "&quot;");
    const body = `<!doctype html><meta http-equiv="refresh" content="0;url=${link}">`;
    await route.fulfill({ contentType: "text/html", body });
  });
  return wentBackTo;
}

/** Checks that nothing went wrong in the page but that the server did not know who was asking. */
function expectOnlySignIn() {
  errors = errors.filter((error) => !/status of 401/.test(error));
  expectNoErrors();
}

test("somebody who is not signed in goes to sign in, and comes back to where they were", async () => {
  const wentBackTo = await requireSignIn(true);
  const wanted = new URL(await pageOf("demo/child.kicad_sch"));
  await page.goto(wanted.href);
  await page.locator(".connection.live").waitFor();
  assert.equal(page.url(), wanted.href);
  assert.deepEqual(wentBackTo, [wanted.pathname + wanted.search]);

  // The list of projects does the same.
  await page.context().unrouteAll({ behavior: "ignoreErrors" });
  const again = await requireSignIn(true);
  await page.goto(address);
  await page.getByRole("link", { name: /^demo/ }).waitFor();
  assert.deepEqual(again, ["/"]);
  await page.context().unrouteAll({ behavior: "ignoreErrors" });

  // Anybody can open the page that signing in with another window ends on. These servers have
  // nobody sign in, and it does not say that anybody did.
  await page.goto(`${address}/signed-in.html`);
  await page.getByRole("heading", { name: "Nobody signs in here" }).waitFor();
  expectOnlySignIn();
});

test("signing in that does not help is not tried over and over", async () => {
  const wentBackTo = await requireSignIn(false);
  await page.goto(await pageOf());
  await page.getByText(/^You are not signed in\. You were sent to sign in before/).waitFor();
  assert.match(await page.locator("body").ariaSnapshot(), /status: Not signed in/);
  const signIn = page.getByRole("button", { name: "Sign in" });
  await signIn.waitFor();
  assert.equal(wentBackTo.length, 1);

  // The window to sign in with asks the server, and does not say that it worked.
  const [other] = await Promise.all([page.waitForEvent("popup"), signIn.click()]);
  await other.getByRole("heading", { name: "You are not signed in" }).waitFor();
  await other.close();
  assert.equal(wentBackTo.length, 2);
  // If another window says so, the button stays where it is, and the page says what came of it.
  await signIn.focus();
  await page.evaluate(() => new BroadcastChannel("cirtoverria sign-in").postMessage("signed in"));
  await page
    .getByRole("alert")
    .getByText(/^The server still does not know who you are/)
    .waitFor();
  assert.ok(await signIn.isVisible());
  assert.equal(await page.evaluate(() => document.activeElement?.textContent), "Sign in");

  // If something else is wrong after that, the button goes, as signing in does nothing about it.
  isServerAway = true;
  const fail = (route: Route) => route.abort();
  await page.context().route("**/api/session", fail);
  await page.evaluate(() => new BroadcastChannel("cirtoverria sign-in").postMessage("signed in"));
  await page.getByText(/Trying again\.$/).waitFor();
  assert.ok(await signIn.isHidden());
  assert.equal(await page.evaluate(() => document.activeElement?.tagName), "CANVAS");
  await page.context().unroute("**/api/session", fail);
  await signIn.waitFor();
  isServerAway = false;

  // Somebody who signed in and may not use the server hears that, in both windows.
  const error = "you are blocked";
  const refuse = (route: Route) => route.fulfill({ status: 403, json: { error } });
  await page.context().route("**/api/session", refuse);
  const [refused] = await Promise.all([page.waitForEvent("popup"), signIn.click()]);
  await refused.getByRole("heading", { name: "Not allowed" }).waitFor();
  await refused.getByText(error).waitFor();
  await refused.close();
  await page.getByText(error).waitFor();
  assert.match(await page.locator("body").ariaSnapshot(), /status: Not allowed/);
  assert.ok(await signIn.isHidden());
  await page.context().unroute("**/api/session", refuse);
  errors = errors.filter((text) => !/status of 403/.test(text));

  await page.goto(address);
  const alert = page.getByRole("alert");
  await alert.getByText(/^You are not signed in\. You were sent to sign in before/).waitFor();
  // One more than before.
  assert.equal(wentBackTo.length, 4);
  const link = page.getByRole("link", { name: "Sign in" });
  assert.equal(await link.getAttribute("href"), "/oauth2/start?rd=%2F");
  await page.context().unrouteAll({ behavior: "ignoreErrors" });
  expectOnlySignIn();
});

test("somebody whose session ended signs in with another window, and goes on", async () => {
  // So that a connection can be lost without the server, further down.
  const connections: WebSocketRoute[] = [];
  await page.routeWebSocket(/\/api\/live/, (connection) => {
    connections.push(connection);
    connection.connectToServer();
  });
  await open();
  await page.locator(".connection.live").waitFor();
  const wentBackTo = await requireSignIn(true);
  await loseServer();
  await page.getByText(/^Your session has ended, and nothing is being saved\./).waitFor();
  assert.doesNotMatch((await page.locator(".notices").textContent()) ?? "", /Trying again/);
  // It is said aloud as something else than a lost connection, and not only shown.
  assert.match(await page.locator("body").ariaSnapshot(), /status: Not signed in/);
  await returnServer();
  // The page stays where it is, with what the user did.
  assert.equal(wentBackTo.length, 0);

  // With the keyboard alone. A browser can refuse to open the window, which the page says.
  await page.getByRole("button", { name: "Sign in" }).focus();
  await page.evaluate(() => {
    const { open } = window;
    window.open = () => {
      window.open = open;
      return null;
    };
  });
  await page.keyboard.press("Enter");
  const refused = page.getByRole("alert").getByText(/^The browser did not open a window/);
  await refused.waitFor();
  const [other] = await Promise.all([page.waitForEvent("popup"), page.keyboard.press("Enter")]);
  assert.ok(await refused.isHidden());
  if (!other.isClosed()) await other.waitForEvent("close");
  assert.deepEqual(wentBackTo, ["/signed-in.html"]);
  await page.locator(".connection.live").waitFor();
  assert.ok(await page.getByRole("button", { name: "Sign in" }).isHidden());
  // The button is gone, and the focus is not lost with it.
  assert.equal(await page.evaluate(() => document.activeElement?.tagName), "CANVAS");

  // Once more, with the same server, so that nothing else is wrong in between.
  await page.context().unrouteAll({ behavior: "ignoreErrors" });
  await requireSignIn(true);
  await connections.at(-1)?.close({ code: 1000 });
  const signIn = page.getByRole("button", { name: "Sign in" });
  const [second] = await Promise.all([page.waitForEvent("popup"), signIn.click()]);
  if (!second.isClosed()) await second.waitForEvent("close");
  await page.locator(".connection.live").waitFor();
  assert.ok(await signIn.isHidden());
  await page.context().unrouteAll({ behavior: "ignoreErrors" });
  expectOnlySignIn();
});

test("an address that only says where a project is opens what is there, also where IDs last", async () => {
  await sayThatIdsLast();
  await page.goto(`${address}/?${new URLSearchParams({ at: PROJECT })}`);
  await page.locator(".connection.live").waitFor();
  await expectColor(100, 50, RED);
  assert.equal(new URL(page.url()).searchParams.get("project"), await projectId());
  await page.unrouteAll({ behavior: "ignoreErrors" });
  // The page first asked for a project without an ID, which no server knows.
  errors = errors.filter((error) => !/status of 404/.test(error));
  expectNoErrors();
});

test("problems are shown", async () => {
  // An ID that the server does not know, and nothing that says where the project is.
  await page.goto(`${address}/?project=none`);
  await page.getByText("The server has no such project.").waitFor();
  await page.getByText("Trying again.").waitFor();
  await page.goto(await pageOf("none"));
  await page.getByText("This drawing is not in the project.").waitFor();

  write("demo.kicad_sch", schematic(1, 50, child.replace("child.kicad_sch", "none.kicad_sch")));
  await page.getByText("1 problem").click();
  await page.getByText("none.kicad_sch").first().waitFor();
});

/** Runs a test with a server that lets everybody edit. */
async function withEditing(work: () => Promise<void>) {
  await stop();
  rmSync(join(directory, ".unsaved"), { force: true, recursive: true });
  await serve(true);
  try {
    await work();
  } finally {
    await stop();
    await serve();
  }
}

/** Where a place in millimeters is in the window. */
async function placeOf(x: number, y: number): Promise<[number, number]> {
  const box = (await page.locator(".drawing").boundingBox())!;
  const place = placeInDrawing(box, x, y);
  return [box.x + place.x, box.y + place.y];
}

async function click(x: number, y: number) {
  await page.mouse.click(...(await placeOf(x, y)));
}

async function drag(from: [number, number], to: [number, number]) {
  await page.mouse.move(...(await placeOf(...from)));
  await page.mouse.down();
  await page.mouse.move(...(await placeOf(...to)), { steps: 5 });
  await page.mouse.up();
}

const SELECTED = [0, 110, 230];
const read = () => readFileSync(join(directory, "demo/demo.kicad_sch"), "utf8");
const save = () => page.getByRole("button", { name: "Save the project (Ctrl+S)" });

test("things are moved, deleted, undone, and saved", () =>
  withEditing(async () => {
    await open();
    assert.equal(await save().isDisabled(), true);
    await click(100, 50);
    await expectColor(100, 50, SELECTED);
    // By 20 steps of the grid.
    await drag([100, 50], [100, 75.4]);
    await expectColor(100, 75.4, SELECTED);
    await expectColor(100, 50, PAGE);
    await page.keyboard.press("Escape");
    await expectColor(100, 75.4, RED);
    assert.ok(!read().includes("75.4"));
    await page.keyboard.press("Control+s");
    await page.waitForFunction(() => !document.querySelector(".unsaved"));
    assert.match(read(), /\(xy 20 75\.4\)/);

    // After the page was loaded again, it can still be undone.
    await page.reload();
    await page.locator(".message").waitFor({ state: "hidden" });
    await page.keyboard.press("Control+z");
    await expectColor(100, 50, RED);
    assert.equal(await save().isEnabled(), true);
    await click(100, 50);
    await page.keyboard.press("Delete");
    await expectColor(100, 50, PAGE);
    page.once("dialog", (dialog) => void dialog.accept());
    await page.getByRole("button", { name: "Lose all changes that are not saved" }).click();
    await expectColor(100, 75.4, RED);
    assert.equal(await save().isDisabled(), true);
    expectNoErrors();
  }));

test("wires are drawn", () =>
  withEditing(async () => {
    await open();
    await page.keyboard.press("Tab");
    await page.getByRole("button", { name: "Draw wires (W)" }).click();
    await click(50.8, 101.6);
    await click(76.2, 101.6);
    await click(76.2, 101.6);
    await page.keyboard.press("Escape");
    await page.waitForFunction(() => document.querySelector(".unsaved"));
    await page.keyboard.press("Control+s");
    await page.waitForFunction(() => !document.querySelector(".unsaved"));
    assert.match(read(), /\(xy 50\.8 101\.6\)\s*\(xy 76\.2 101\.6\)/);
    expectNoErrors();
  }));

test("properties are changed", () =>
  withEditing(async () => {
    await open();
    // In the box of the sheet.
    await click(215, 110);
    const properties = page.locator(".properties");
    await properties.getByRole("heading", { name: "Sheet" }).waitFor();
    const name = properties.getByLabel("Sheetname");
    assert.equal(await name.inputValue(), "Child <b>");
    await name.fill("Power");
    await name.press("Enter");
    await page.getByRole("link", { name: "Power" }).waitFor();

    // A field that nobody sees in the drawing.
    await properties.getByLabel("Name of a new field").fill("Note");
    await properties.getByRole("button", { name: "Add a field" }).click();
    await properties.getByLabel("Note", { exact: true }).fill("x");
    await page.keyboard.press("Control+s");
    await page.waitForFunction(() => !document.querySelector(".unsaved"));
    assert.match(read(), /"Note" "x"/);

    // What the server refuses is not shown any longer.
    await name.fill("");
    await name.press("Enter");
    await page.getByText("a sheet needs a name").waitFor();
    await page.waitForFunction(() => {
      const [input] = document.querySelectorAll<HTMLInputElement>(".properties input");
      return input?.value === "Power";
    });
    expectNoErrors();
  }));

/** Moves the pointer to a place, and clicks there once a color is there. */
async function clickOnce(x: number, y: number, color: number[]) {
  await page.mouse.move(...(await placeOf(x, y)));
  await expectColor(x, y, color);
  await click(x, y);
}

/** The `at` and `mirror` of each symbol in the file. */
const symbolsIn = (text: string) =>
  [...text.matchAll(/\(lib_id "Test:Bar"\)\s*(\(at [^)]*\)(?:\s*\(mirror [xy]\))?)/g)].map(
    ([, place]) => place!.replace(/\s+/g, " "),
  );

test("symbols are found, placed in a wire, turned, and annotated", () =>
  withEditing(async () => {
    write("demo.kicad_sch", schematic(1, 50.8));
    await expectDrawings("sheet");
    await open();
    await page.getByRole("button", { name: "Place symbols (A)" }).click();
    const dialog = page.getByRole("dialog", { name: "Place a symbol" });
    const options = dialog.getByRole("option");
    await page.waitForFunction(() => document.querySelectorAll("dialog li").length === 2);
    await page.keyboard.type("gat");
    await options.filter({ hasText: "Bar" }).waitFor({ state: "detached" });
    await dialog.getByLabel("Unit").selectOption({ label: "B" });
    await dialog.getByRole("searchbox").or(dialog.getByRole("combobox").first()).fill("blue bar");
    await options.filter({ hasText: "A blue bar" }).waitFor();
    await dialog.getByRole("img", { name: "Symbol Bar" }).waitFor();
    await page.keyboard.press("Enter");
    await dialog.waitFor({ state: "hidden" });

    // It follows the pointer. In the wire, it takes the place of what is between its pins.
    await clickOnce(101.6, 50.8, BLUE);
    // Turned, it is higher than wide. Its texts are nearer than this.
    await page.keyboard.press("r");
    const beyond = SYMBOL.height / 2 + 4;
    await page.mouse.move(...(await placeOf(101.6, 101.6)));
    await expectColor(101.6 + beyond, 101.6, PAGE);
    await expectColor(101.6, 101.6 + beyond, BLUE);
    await page.keyboard.press("x");
    await click(101.6, 101.6);
    await page.keyboard.press("Escape");
    await page.keyboard.press("Escape");

    // To place it upright and then turn it is the same.
    await page.keyboard.press("a");
    await dialog.waitFor();
    await page.waitForFunction(() => document.querySelector("dialog [aria-selected=true]"));
    await page.keyboard.press("Enter");
    await clickOnce(152.4, 101.6, BLUE);
    await page.keyboard.press("Escape");
    await expectColor(152.4 - beyond, 101.6, BLUE);
    await click(152.4 - beyond, 101.6);
    await page.locator(".properties").getByRole("heading", { name: "Symbol" }).waitFor();
    await page.keyboard.press("r");
    await expectColor(152.4, 101.6 + beyond, BLUE);
    await page.keyboard.press("x");

    await page.getByRole("button", { name: "Give symbols numbers" }).click();
    await page.getByRole("dialog").getByRole("button", { name: "Annotate" }).click();
    await page.locator(".properties").getByText("Reference").waitFor();
    await page.waitForFunction(() => {
      const [input] = document.querySelectorAll<HTMLInputElement>(".properties input");
      return /^R[123]$/.test(input?.value ?? "");
    });
    await page.keyboard.press("Control+s");
    await page.waitForFunction(() => !document.querySelector(".unsaved"));
    const text = read();
    assert.match(text, /\(xy 20 50\.8\)\s*\(xy 88\.9 50\.8\)/);
    assert.match(text, /\(xy 114\.3 50\.8\)\s*\(xy 180 50\.8\)/);
    // The last two are turned the same, which can be written in two ways.
    assert.deepEqual(symbolsIn(text), [
      "(at 101.6 50.8 0)",
      "(at 101.6 101.6 90) (mirror y)",
      "(at 152.4 101.6 270) (mirror x)",
    ]);
    assert.deepEqual([...text.matchAll(/\(reference "(R\d)"\)/g)].map(([, name]) => name).sort(), [
      "R1",
      "R2",
      "R3",
    ]);
    expectNoErrors();
  }));

test("labels are placed", () =>
  withEditing(async () => {
    await open();
    await click(100, 150);
    await page.keyboard.press("l");
    const dialog = page.getByRole("dialog", { name: "Place a label" });
    await dialog.getByLabel("Name").fill("RESET");
    await dialog.getByLabel("Kind").selectOption("global");
    await dialog.getByRole("button", { name: "Place" }).click();
    await click(101.6, 101.6);
    await page.waitForFunction(() => document.querySelector(".unsaved"));
    await page.keyboard.press("Escape");
    // Nothing is placed if the dialog is closed.
    await page.keyboard.press("l");
    await dialog.waitFor();
    await page.keyboard.press("Escape");
    await dialog.waitFor({ state: "hidden" });
    await click(50.8, 101.6);
    await page.keyboard.press("Control+s");
    await page.waitForFunction(() => !document.querySelector(".unsaved"));
    assert.deepEqual(read().match(/\(global_label "RESET"/g)?.length, 1);
    assert.match(read(), /\(at 101\.6 101\.6 0\)/);
    expectNoErrors();
  }));

test("conflicts are for the user to decide", () =>
  withEditing(async () => {
    await open();
    await drag([100, 50], [100, 75.4]);
    await expectColor(100, 75.4, SELECTED);
    write("demo.kicad_sch", schematic(1, 150, child));
    const conflict = page.locator(".conflicts");
    await conflict.waitFor();
    // Files are named from the directory of the project.
    assert.match(await conflict.innerText(), /changed demo\.kicad_sch/);
    await page.getByRole("button", { name: "Save the project" }).click();
    await page.getByText("somebody else has changed these files").waitFor();
    assert.ok(read().includes("(xy 20 150)"));
    await conflict.getByRole("button", { name: "Save, and lose" }).click();
    await conflict.waitFor({ state: "hidden" });
    assert.match(read(), /\(xy 20 75\.4\)/);
    expectNoErrors();
  }));

test("changes are set aside if the files are others when the server is back", () =>
  withEditing(async () => {
    await open();
    const notice = page.locator(".set-aside");
    /** Moves the wire, and has somebody else move it while the server is away. */
    const loseChanges = async (from: number, to: number, others: number) => {
      await drag([100, from], [100, to]);
      await expectColor(100, to, SELECTED);
      await page.keyboard.press("Escape");
      await loseServer();
      write("demo.kicad_sch", schematic(1, others, child));
      await returnServer(true);
      await notice.waitFor();
      // What is shown is what is stored.
      await expectColor(100, others, RED);
      await expectColor(100, to, PAGE);
    };

    await loseChanges(50, 75.4, 150);
    // Files are named from the directory of the project. The text is said aloud, and the buttons
    // are named by what they do.
    assert.match(
      await notice.ariaSnapshot(),
      /status[^]*Changes to demo\.kicad_sch[^]*button "Restore [^]*button "Discard /,
    );
    assert.equal(await save().isDisabled(), true);
    // Nothing can be edited until somebody has answered.
    await drag([100, 150], [100, 175.4]);
    await page.getByText("That did not work: nothing can be changed").waitFor();
    await page.keyboard.press("Escape");
    page.once("dialog", (dialog) => void dialog.accept());
    await notice.getByRole("button", { name: "Discard" }).click();
    await notice.waitFor({ state: "hidden" });
    await expectColor(100, 150, RED);
    assert.equal(await save().isDisabled(), true);

    // By 20 steps of the grid again.
    await loseChanges(150, 175.4, 50);
    // With the keyboard alone. The focus then goes to the drawing, not to nothing.
    await notice.getByRole("button", { name: "Restore" }).focus();
    await page.keyboard.press("Enter");
    await notice.waitFor({ state: "hidden" });
    await page.locator(".conflicts").waitFor();
    await expectColor(100, 175.4, RED);
    assert.equal(await save().isEnabled(), true);
    assert.equal(await page.evaluate(() => document.activeElement?.tagName), "CANVAS");
    expectNoErrors();
  }));
