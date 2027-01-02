# A server for several users, in containers

This starts `cva-server` where users sign in, with what it needs around it:

```
Browser
   │ HTTPS
Nginx            the certificate, and the only one that can be reached from outside
   │
oauth2-proxy     signs users in at your login server (OpenID Connect)
   │ with the token of whoever is signed in
cva-server ───── PostgreSQL, with the catalog
```

[docs/permissions.md](../docs/permissions.md) says why it is built like this, and what the server
does with the token.

> **Not for sharing yet.** The server does not look at grants so far: whoever can sign in at your
> login server sees and can edit every project. That changes with the next step of the plan.

## What you need

- Docker with Compose, on Linux. On a Mac or on Windows, Docker runs Linux for you, which is fine
  for trying this out.
- A name for the server, and a certificate for it: `fullchain.pem` and `privkey.pem` in one
  directory, as Let's Encrypt makes them.
- A login server that speaks OpenID Connect, such as Microsoft Entra, Okta, Google or Keycloak.
  Register an application there, of the kind for web servers, with the redirect address
  `https://NAME/oauth2/callback`. It gives you a client ID and a client secret.

## Starting it

1. Copy `example.env` to `.env`, and fill it in. Git ignores `.env`, which has secrets in it.
2. Build the image and start everything, from this directory:

   ```sh
   docker compose up --build --detach
   ```

3. Add a project. Its files are copied into the server's storage:

   ```sh
   docker compose run --rm --volume /path/to/project:/import:ro \
       admin import /import --storage /data/projects
   ```

   `admin` is `cva-admin`, which also lists projects, shows who has signed in, and blocks users:
   `docker compose run --rm admin --help`.

4. Open `https://NAME/`. You are sent to the login server, and back.

## What to know

- **Sessions last 8 hours,** whether or not they are in use. Then users sign in again, which their
  login server may do without asking them anything. `CVA_SESSION_HOURS` changes that for the
  proxy and the server together. Do not turn on `cookie_refresh` in `oauth2-proxy.cfg`: renewing
  starts the time again, and the server ends the connections of a session anyway.
- **Only Nginx may be reachable.** The server believes the proxy about who somebody is. Do not
  publish the ports of the other containers.
- **The proxy secret** (`CVA_PROXY_SECRET`) shows the server that a request came through the
  proxies. With it, the server takes a token that has expired until the session ends. Tokens
  often expire after an hour, and oauth2-proxy goes on sending the one from signing in.
- **Groups** are read from the token (`groups`). If your login server does not put them there, as
  Google does not, have oauth2-proxy look them up, and add `--groups-header X-Forwarded-Groups`
  to the command of `server` in `compose.yaml`. Names of groups must not have commas in them then.
- **For Microsoft Entra,** add `--subject-claim oid` there.
- **Many groups make large tokens.** oauth2-proxy keeps the token in its cookie, and the groups
  once more, so the cookie is more than twice as large as the token. Nginx is set up for headers
  of up to 64 KB, which is enough for a token of about 20 KB. Beyond that, have oauth2-proxy keep
  its sessions in Redis and not in cookies, or raise the buffers of Nginx.
- **Nothing is backed up.** The volumes `projects`, `unsaved` and `catalog` have everything.
- **Logs** have no cookies, tokens or addresses with codes in them. Nginx writes down who asked
  for what path, and oauth2-proxy who signed in.

## The test

`npm run test:containers` in [web](../web) starts all of this with a stand-in for the login
server, and uses it in a browser. It needs Docker, and Chromium from Playwright. It reaches the
containers as `cirtoverria.localhost`, which most computers know as a name of their own. Where
that is not so, the tests say that they were skipped, until the name is in the file of hosts
with `127.0.0.1`.
