/**
 * Stands in for a login server (OpenID Connect) in the test of the containers: whoever asks can
 * sign in as any of a few users, with a click. It also says what arrives of a request that went
 * through the proxies, under `/echo/`.
 *
 * It runs in a container, with nothing but Node. The names of its addresses and fields are those of
 * OpenID Connect Core 1.0 and Discovery 1.0.
 */

import { createHash, generateKeyPairSync, randomUUID, sign } from "node:crypto";
import { type IncomingMessage, type ServerResponse, createServer } from "node:http";

const issuer = process.env["ISSUER"] ?? "";
const port = Number(process.env["PORT"]);

interface User {
  readonly sub: string;
  readonly name: string;
  readonly email?: string;
  /** Whether the login server checked that the address is theirs. */
  readonly email_verified?: boolean;
  readonly groups?: readonly string[];
  /** How long their token is good for, in seconds, if not for an hour. */
  readonly lasts?: number;
}

const USERS: Record<string, User> = {
  ada: {
    sub: "ada-1",
    name: "Ada",
    email: "ada@example.com",
    email_verified: true,
    groups: ["designers", "reviewers"],
  },
  // In no group.
  grace: { sub: "grace-2", name: "Grace", email: "grace@example.com", email_verified: true },
  // In so many that her token does not fit where small ones do: 200 groups with identifiers for
  // names, which is the most that Microsoft Entra puts in a token. The names have nothing in
  // common, as oauth2-proxy packs what it keeps in its cookie, and names that are alike would
  // pack to very little.
  hedy: {
    sub: "hedy-3",
    name: "Hedy",
    email: "hedy@example.com",
    email_verified: true,
    groups: Array.from({ length: 200 }, (_, index) =>
      createHash("sha256")
        .update(`group ${index}`)
        .digest("hex")
        .replace(/^(.{8})(.{4})(.{4})(.{4})(.{12}).*$/, "$1-$2-$3-$4-$5"),
    ),
  },
  // With a token that expires soon, as those of real login servers do after an hour.
  ida: { sub: "ida-4", name: "Ida", email: "ida@example.com", email_verified: true, lasts: 5 },
  // Without an address, as an account without a mailbox is.
  joan: { sub: "joan-5", name: "Joan" },
  // With an address that the login server did not check.
  katherine: {
    sub: "katherine-6",
    name: "Katherine",
    email: "katherine@example.com",
    email_verified: false,
  },
};

const { privateKey, publicKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
const KEY = "stand-in";

function tokenOf(claims: object): string {
  const part = (value: object) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const signed = `${part({ alg: "ES256", kid: KEY, typ: "JWT" })}.${part(claims)}`;
  const signature = sign("sha256", Buffer.from(signed), {
    key: privateKey,
    dsaEncoding: "ieee-p1363",
  });
  return `${signed}.${signature.toString("base64url")}`;
}

/** Who each code is for, until the proxy asks for their token. */
const codes = new Map<string, { user: User; client: string; nonce: string | null }>();

const escape = (text: string) => text.replace(/[&<>"]/g, (letter) => `&#${letter.charCodeAt(0)};`);

/** The page to sign in on: a button for each user. What the proxy asked with comes back with it. */
function page(asked: URLSearchParams): string {
  const kept = [...asked]
    .map(([name, value]) => `<input type="hidden" name="${escape(name)}" value="${escape(value)}">`)
    .join("");
  const buttons = Object.entries(USERS)
    .map(([id, { name }]) => `<button name="user" value="${id}">Sign in as ${name}</button>`)
    .join(" ");
  return `<!doctype html><title>Sign in</title><h1>Sign in</h1>
<form method="post" action="/authorize">${kept}${buttons}</form>`;
}

async function bodyOf(request: IncomingMessage): Promise<URLSearchParams> {
  const parts: Buffer[] = [];
  for await (const part of request) parts.push(part as Buffer);
  return new URLSearchParams(Buffer.concat(parts).toString());
}

function json(response: ServerResponse, value: unknown, status = 200) {
  response.writeHead(status, { "content-type": "application/json", "cache-control": "no-store" });
  response.end(JSON.stringify(value));
}

async function answer(request: IncomingMessage, response: ServerResponse) {
  const url = new URL(request.url ?? "/", issuer);
  const route = `${request.method} ${url.pathname}`;
  if (url.pathname === "/echo/too-large") {
    // More than Nginx takes, so that Nginx has something that went wrong.
    response.writeHead(200, { "x-large": "x".repeat(100_000) });
    return response.end();
  }
  if (url.pathname.startsWith("/echo/")) return json(response, request.headers);
  switch (route) {
    case "GET /.well-known/openid-configuration":
      return json(response, {
        issuer,
        authorization_endpoint: `${issuer}/authorize`,
        token_endpoint: `${issuer}/token`,
        jwks_uri: `${issuer}/keys`,
        response_types_supported: ["code"],
        subject_types_supported: ["public"],
        id_token_signing_alg_values_supported: ["ES256"],
        code_challenge_methods_supported: ["S256"],
      });
    case "GET /keys": {
      const key = { ...publicKey.export({ format: "jwk" }), kid: KEY, use: "sig", alg: "ES256" };
      return json(response, { keys: [key] });
    }
    case "GET /authorize":
      response.writeHead(200, { "content-type": "text/html; charset=utf-8" });
      return response.end(page(url.searchParams));
    case "POST /authorize": {
      const asked = await bodyOf(request);
      const user = USERS[asked.get("user") ?? ""];
      const back = asked.get("redirect_uri");
      if (!user || !back) return json(response, { error: "invalid_request" }, 400);
      const code = randomUUID();
      codes.set(code, { user, client: asked.get("client_id") ?? "", nonce: asked.get("nonce") });
      const to = new URL(back);
      to.searchParams.set("code", code);
      to.searchParams.set("state", asked.get("state") ?? "");
      response.writeHead(302, { location: to.href });
      return response.end();
    }
    case "POST /token": {
      const code = (await bodyOf(request)).get("code") ?? "";
      const known = codes.get(code);
      codes.delete(code);
      if (!known) return json(response, { error: "invalid_grant" }, 400);
      const now = Math.floor(Date.now() / 1000);
      const { client, nonce } = known;
      const { lasts = 3600, ...user } = known.user;
      const claims = {
        iss: issuer,
        aud: client,
        iat: now,
        exp: now + lasts,
        ...(nonce === null ? {} : { nonce }),
        ...user,
      };
      return json(response, {
        access_token: randomUUID(),
        token_type: "Bearer",
        expires_in: lasts,
        id_token: tokenOf(claims),
      });
    }
  }
  json(response, { error: "not_found" }, 404);
}

// Node takes 16 KB of headers as it comes, and what the proxies pass on for somebody in many
// groups is more.
createServer({ maxHeaderSize: 65536 }, (request, response) => {
  answer(request, response).catch((error: unknown) =>
    json(response, { error: String(error) }, 500),
  );
}).listen(port, "0.0.0.0", () => console.log(`The stand-in for the login server is at ${issuer}.`));
