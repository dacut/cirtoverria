/**
 * Starts the containers of `deploy` with a real Nginx, a real oauth2-proxy, and a stand-in for the
 * login server, and uses the server through them in a browser. Needs Docker with Compose, and
 * Chromium from Playwright. The first time, it builds the image of the server, which takes long.
 */

import assert from "node:assert/strict";
import { type SpawnSyncReturns, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { chmodSync, mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { lookup } from "node:dns/promises";
import { createServer } from "node:net";
import { tmpdir, userInfo } from "node:os";
import { join } from "node:path";
import { after, before, test } from "node:test";
import { type Browser, type BrowserContext, type Page, chromium } from "playwright";
import { schematic } from "../kicad-files.ts";
import type { SessionInfo } from "../../src/protocol.ts";

const top = join(import.meta.dirname, "../../..");
const NGINX = "nginx:1.30";

/**
 * The name that the test reaches the containers by. Not `localhost`, which the server takes as a
 * name of its own without being told, so that a wrong `--host` would not show.
 */
const HOST = "cirtoverria.localhost";

/** Whether this computer takes the name to be its own, as most do with names under `localhost`. */
async function isThisComputer(name: string): Promise<boolean> {
  try {
    return (await lookup(name, { all: true })).some(({ address }) => address === "127.0.0.1");
  } catch {
    return false;
  }
}

/** What is missing to run this, if anything. `docker info` asks Docker itself, which can be off. */
const missing =
  spawnSync("docker", ["compose", "version"]).status !== 0 ||
  spawnSync("docker", ["info"]).status !== 0
    ? "Docker with Compose is not there, or does not run"
    : (await isThisComputer(HOST))
      ? false
      : `this computer does not know ${HOST} as a name of its own`;
// Where this has to run, as in CI, something missing is a failure, and no reason to skip.
if (missing && process.env["CVA_CONTAINERS_MUST_RUN"]) throw new Error(missing);

let directory: string;
let environment: NodeJS.ProcessEnv;
let address: string;
let issuer: string;
let browser: Browser;
/** The address of the page of the project, as the list of projects links to it. */
let project: string;

const secret = (bytes: number) => randomBytes(bytes).toString("hex");

/** A port that nothing listens on. */
async function freePort(): Promise<number> {
  const server = createServer();
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address() as { port: number };
  await new Promise((resolve) => server.close(resolve));
  return port;
}

function run(program: string, parameters: string[]): SpawnSyncReturns<string> {
  return spawnSync(program, parameters, { env: environment, encoding: "utf8" });
}

/** Runs `docker compose` for these containers. Fails with what it said if it fails. */
function compose(...parameters: string[]): string {
  const files = ["deploy/compose.yaml", "web/test/containers/compose.yaml"];
  const all = ["compose", ...files.flatMap((file) => ["-f", join(top, file)]), ...parameters];
  const { status, stdout, stderr } = run("docker", all);
  assert.equal(status, 0, `docker compose ${parameters.join(" ")} failed:\n${stdout}\n${stderr}`);
  return stdout + stderr;
}

/**
 * Waits until something works, as containers take a moment to start. Gives up after two minutes,
 * however long a try takes, so that containers that are set up wrongly fail the test soon.
 */
async function eventually<T>(what: string, attempt: () => Promise<T> | T): Promise<T> {
  const end = Date.now() + 120_000;
  for (;;) {
    try {
      return await attempt();
    } catch (error) {
      if (Date.now() > end) throw new Error(`${what} did not happen: ${String(error)}`);
      await new Promise((resolve) => setTimeout(resolve, 500));
    }
  }
}

before(
  async () => {
    if (missing) return;
    directory = mkdtempSync(join(tmpdir(), "cva-containers-"));
    const port = await freePort();
    const loginPort = await freePort();
    address = `https://${HOST}:${port}`;
    // The containers know the stand-in by this name, and the browser of the test is told where
    // that is.
    issuer = `http://login:${loginPort}`;
    environment = {
      ...process.env,
      COMPOSE_PROJECT_NAME: `cirtoverria-test-${process.pid}`,
      // Not the name of an image that somebody uses.
      CVA_IMAGE: "cirtoverria-test",
      CVA_HOST: HOST,
      CVA_PORT: `127.0.0.1:${port}`,
      CVA_PUBLIC_PORT: `:${port}`,
      CVA_CERTIFICATES: join(directory, "certificates"),
      CVA_CERTIFICATES_IN: `live/${HOST}`,
      CVA_ISSUER: issuer,
      // The server shares the network of the stand-in, so that this is on its own computer.
      CVA_KEYS: `http://127.0.0.1:${loginPort}/keys`,
      CVA_CLIENT_ID: "cirtoverria",
      CVA_CLIENT_SECRET: secret(16),
      CVA_COOKIE_SECRET: secret(16),
      CVA_PROXY_SECRET: secret(32),
      CVA_DATABASE_PASSWORD: secret(16),
      CVA_TEST_LOGIN_PORT: String(loginPort),
      CVA_TEST_LOGIN_SERVER: join(import.meta.dirname, "login-server.ts"),
    };

    // A certificate for Nginx, which nobody has signed. Nginx's image has what makes one. The
    // files are laid out as certbot has them: those that Nginx is told of are links to others.
    const kept = join(directory, "certificates", "archive", HOST);
    const live = join(directory, "certificates", "live", HOST);
    mkdirSync(kept, { recursive: true });
    mkdirSync(live, { recursive: true });
    const { uid, gid } = userInfo();
    const made = run("docker", [
      ...["run", "--rm", "--user", `${uid}:${gid}`, "--volume", `${kept}:/out`, NGINX],
      ...["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2"],
      ...["-subj", `/CN=${HOST}`, "-addext", `subjectAltName=DNS:${HOST}`],
      ...["-keyout", "/out/privkey1.pem", "-out", "/out/fullchain1.pem"],
    ]);
    assert.equal(made.status, 0, made.stderr);
    for (const name of ["privkey", "fullchain"]) {
      symlinkSync(`../../archive/${HOST}/${name}1.pem`, join(live, `${name}.pem`));
    }

    compose("up", "--build", "--detach");
    // The server has no program but its own, so the stand-in, which is with it, asks it.
    const ask = "fetch('http://127.0.0.1:8017/api/session').then(() => process.exit(0))";
    await eventually("the server starting", () => compose("exec", "login", "node", "-e", ask));

    // A project with two sheets, which the user of the containers can read, whatever this
    // computer gives to files that are new.
    const files = join(directory, "demo");
    mkdirSync(files);
    const sheets = {
      "demo.kicad_sch": schematic(1, 50, CHILD),
      "child.kicad_sch": schematic(4, 80),
    };
    for (const [name, text] of Object.entries({ "demo.kicad_pro": "{}", ...sheets })) {
      writeFileSync(join(files, name), text);
      chmodSync(join(files, name), 0o644);
    }
    chmodSync(files, 0o755);
    chmodSync(directory, 0o755);
    const storage = ["--storage", "/data/projects"];
    compose(
      "run",
      "--rm",
      "--volume",
      `${files}:/import:ro`,
      "admin",
      "import",
      "/import",
      ...storage,
    );

    const here = `MAP login 127.0.0.1, MAP ${HOST} 127.0.0.1`;
    browser = await chromium.launch({ args: [`--host-resolver-rules=${here}`] });
    // Nginx and oauth2-proxy can still be starting.
    const listed = await eventually("signing in", async () => {
      const context = await newContext();
      // A try that does not get anywhere ends soon, so that there is time for another.
      context.setDefaultTimeout(10_000);
      try {
        const page = await context.newPage();
        await signIn(page, address, "Ada");
        const link = page.getByRole("link", { name: /^demo/ });
        await link.waitFor();
        return await link.getAttribute("href");
      } finally {
        await context.close();
      }
    });
    assert.ok(listed);
    project = new URL(listed, address).href;
  },
  { timeout: 3_600_000 },
);

after(async () => {
  if (missing) return;
  try {
    await browser?.close();
  } finally {
    // Whatever went wrong before, no container stays behind.
    if (environment) compose("down", "--volumes", "--remove-orphans");
    if (directory) rmSync(directory, { force: true, recursive: true });
  }
});

const CHILD = `(sheet (at 200 100) (size 30 20) (stroke (width 0) (type solid)) (fill (color 0 0 0 0))
  (uuid "00000000-0000-0000-0000-000000000009")
  (property "Sheetname" "Child" (at 200 99 0) (effects (font (size 1.27 1.27))))
  (property "Sheetfile" "child.kicad_sch" (at 200 121 0) (effects (font (size 1.27 1.27))))
  (instances (project "demo" (path "/00000000-0000-0000-0000-000000000001" (page "2")))))`;

/** A browser that nobody is signed in with. The certificate of the test is one that nobody signed. */
function newContext(): Promise<BrowserContext> {
  return browser.newContext({ ignoreHTTPSErrors: true });
}

/** Opens an address, which leads to the login server, and signs in there as `name`. */
async function signIn(page: Page, wanted: string, name: string) {
  await page.goto(wanted);
  await chooseUser(page, name);
  await page.waitForURL((url) => url.href.startsWith(address));
}

async function chooseUser(page: Page, name: string) {
  await page.waitForURL((url) => url.href.startsWith(`${issuer}/authorize`));
  await page.getByRole("button", { name: `Sign in as ${name}` }).click();
}

/** What arrives of a request after the proxies: its headers, with their names in lower case. */
async function echo(context: BrowserContext, headers: Record<string, string>) {
  const response = await context.request.get(`${address}/echo/`, { headers });
  assert.equal(response.status(), 200);
  return (await response.json()) as Record<string, string | undefined>;
}

/** What a token says, without checking it. */
function claimsOf(token: string): Record<string, unknown> {
  const [, claims] = token.split(".");
  return JSON.parse(Buffer.from(claims ?? "", "base64url").toString()) as Record<string, unknown>;
}

test(
  "somebody who is not signed in signs in, and comes back to the drawing that they asked for",
  { skip: missing },
  async () => {
    const context = await newContext();
    const page = await context.newPage();
    const wanted = new URL(project);
    wanted.searchParams.set("drawing", "child.kicad_sch");
    await signIn(page, wanted.href, "Ada");
    assert.equal(page.url(), wanted.href);
    // The connection for changes goes through both proxies, on a port that is not the usual one.
    await page.locator(".connection.live").waitFor();

    const session = (await (
      await context.request.get(`${address}/api/session`)
    ).json()) as SessionInfo;
    assert.equal(session.user?.name, "Ada");
    // The server is in shared mode for real: it keeps who signed in, in the catalog.
    assert.match(compose("run", "--rm", "admin", "users"), /ada-1/);
    await context.close();
  },
);

test(
  "what a page asks for in the background is refused without a session, and not sent away",
  { skip: missing },
  async () => {
    const context = await newContext();
    const response = await context.request.get(`${address}/api/session`, { maxRedirects: 0 });
    // The page can then say so, and go to sign in by itself.
    assert.equal(response.status(), 401);
    // Nothing else gets to what is behind the proxy either.
    const other = await context.request.get(`${address}/echo/`, { maxRedirects: 0 });
    assert.equal(other.status(), 302);
    assert.ok(other.headers()["location"]?.startsWith(`${issuer}/authorize`));
    await context.close();
  },
);

test(
  "what a client makes up about who it is does not get past the proxies",
  { skip: missing },
  async () => {
    const context = await newContext();
    // She is in no group, so the proxy has no groups to put in the place of made-up ones.
    await signIn(await context.newPage(), address, "Grace");
    const arrived = await echo(context, {
      Authorization: "Bearer made-up",
      "X-Forwarded-Groups": "SystemAdministrators",
      "x-forwarded-groups": "admins",
      "X-Forwarded-User": "root",
      "X-Forwarded-Email": "root@example.com",
      "Cirtoverria-Proxy-Secret": "made-up",
    });
    const token = arrived["authorization"]?.replace(/^Bearer /, "") ?? "";
    assert.equal(claimsOf(token)["sub"], "grace-2");
    assert.equal(arrived["x-forwarded-groups"] ?? "", "");
    assert.doesNotMatch(arrived["x-forwarded-user"] ?? "", /root/);
    assert.doesNotMatch(arrived["x-forwarded-email"] ?? "", /root/);
    assert.equal(arrived["cirtoverria-proxy-secret"], environment["CVA_PROXY_SECRET"]);
    // With the port, which the server compares with where the page is from.
    assert.equal(arrived["host"], new URL(address).host);

    // Somebody in groups gets theirs, whatever they send.
    const other = await newContext();
    await signIn(await other.newPage(), address, "Ada");
    const hers = await echo(other, { "X-Forwarded-Groups": "SystemAdministrators" });
    assert.equal(hers["x-forwarded-groups"], "designers,reviewers");
    await other.close();
    await context.close();
  },
);

test(
  "somebody whose session ended signs in with another window, and goes on",
  { skip: missing },
  async () => {
    const context = await newContext();
    const page = await context.newPage();
    await signIn(page, project, "Ada");
    await page.locator(".connection.live").waitFor();

    // The proxy only looks at who somebody is when a connection opens, so the page only notices
    // with its next request.
    await context.clearCookies();
    await page.getByRole("link", { name: /Child/ }).click();
    await page.getByText(/^Your session has ended/).waitFor();
    const [other] = await Promise.all([
      page.waitForEvent("popup"),
      page.getByRole("button", { name: "Sign in" }).click(),
    ]);
    await chooseUser(other, "Ada");
    if (!other.isClosed()) await other.waitForEvent("close");
    await page.locator(".connection.live").waitFor();
    assert.ok(await page.getByRole("button", { name: "Sign in" }).isHidden());
    await context.close();
  },
);

test(
  "somebody without an address, or with one that nobody checked, is let in",
  { skip: missing },
  async () => {
    for (const name of ["Joan", "Katherine"]) {
      const context = await newContext();
      await signIn(await context.newPage(), address, name);
      const session = (await (
        await context.request.get(`${address}/api/session`)
      ).json()) as SessionInfo;
      assert.equal(session.user?.name, name);
      // The server does not take an address that nobody checked to be theirs.
      assert.equal(session.user?.address, null);
      await context.close();
    }
  },
);

test("somebody in many groups, whose token is large, gets through", { skip: missing }, async () => {
  const context = await newContext();
  const page = await context.newPage();
  await signIn(page, project, "Hedy");
  await page.locator(".connection.live").waitFor();
  // This one does not come from a browser, so it has the whole cookie in one header.
  const token = (await echo(context, {}))["authorization"] ?? "";
  // Larger than what Nginx takes in one header as it comes, and the cookie is larger still.
  assert.ok(token.length > 8192);
  const cookie = (await context.cookies()).reduce((sum, { value }) => sum + value.length, 0);
  assert.ok(cookie > token.length);
  await context.close();
});

test(
  "a token that has expired is good for as long as the session lasts",
  { skip: missing },
  async () => {
    const context = await newContext();
    await signIn(await context.newPage(), address, "Ida");
    const token = (await echo(context, {}))["authorization"]?.replace(/^Bearer /, "") ?? "";
    // The server allows for clocks that differ by a minute, and then does not take the token
    // from somebody who asks it without the proxies. The stand-in, which is with it, asks it so.
    const alone =
      "fetch('http://127.0.0.1:8017/api/session', { headers: { authorization: process.argv[1] } })" +
      ".then(({ status }) => process.exit(status === 401 ? 0 : 1))";
    await eventually("the token expiring", () =>
      compose("exec", "login", "node", "-e", alone, `Bearer ${token}`),
    );
    // The proxy goes on sending the token that it got when she signed in. The server takes it,
    // as the secret shows that it is from the proxy.
    const response = await context.request.get(`${address}/api/session`);
    assert.equal(response.status(), 200);
    await context.close();
  },
);

test("no log has a session, a token, or a secret in it", { skip: missing }, async () => {
  const context = await newContext();
  const page = await context.newPage();
  // The code that the login server sends her back with, which is worth a session for a moment.
  let code = "";
  page.on("request", (request) => {
    code = new URL(request.url()).searchParams.get("code") ?? code;
  });
  await signIn(page, address, "Ada");
  // Other programs send a token themselves. That one is not for a log either.
  const sent = secret(16);
  const arrived = await echo(context, { Authorization: `Bearer ${sent}` });
  const cookies = (await context.cookies()).map(({ value }) => value);
  const token = arrived["authorization"]?.replace(/^Bearer /, "");
  assert.ok(token && cookies.length > 0);
  // What goes wrong is not written down with its address either. Here, Nginx gets more from
  // behind it than it takes.
  const wrong = secret(16);
  const refused = await context.request.get(`${address}/echo/too-large?code=${wrong}`);
  assert.equal(refused.status(), 502);
  const secrets = ["CVA_CLIENT_SECRET", "CVA_COOKIE_SECRET", "CVA_PROXY_SECRET"];
  const made = [...secrets.map((name) => environment[name] ?? ""), sent, wrong];
  const hidden = [...cookies, token, code, ...made];

  const logs = compose("logs", "--no-color", "--no-log-prefix");
  // They do have something in them: that somebody asked for the page, and who signed in.
  assert.match(logs, /GET \/api\/session/);
  assert.match(logs, /ada-1/);
  for (const value of hidden) {
    assert.ok(value.length >= 16);
    assert.ok(!logs.includes(value), "a log has something in it that it must not have");
  }
  // Nor her address: the logs name her as the login server does.
  assert.doesNotMatch(logs, /ada@example\.com/);
  await context.close();
});
