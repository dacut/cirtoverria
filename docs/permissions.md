# Permissions

This is the plan for step 6 of [the architecture](architecture.md#order-of-work): who can see and
change what on a shared server. The first four parts of the [order of work](#9-order-of-work) are
built, but for what [signing in](#3-signing-in) says is not built yet: users sign in, and the
server can tell who sent a request, but looks at no grant yet.

1. [What is decided](#1-what-is-decided)
2. [What the server does today](#2-what-the-server-does-today)
3. [Signing in](#3-signing-in)
4. [Who somebody is](#4-who-somebody-is)
5. [What somebody can do](#5-what-somebody-can-do)
6. [The catalog](#6-the-catalog)
7. [Where this is checked](#7-where-this-is-checked)
8. [Where the server runs](#8-where-the-server-runs)
9. [Order of work](#9-order-of-work)
10. [Open questions](#10-open-questions)
11. [Holes that were found](#11-holes-that-were-found)
12. [Sources](#12-sources)

## 1. What is decided

- **Grants on a folder apply to everything below it,** unless the grant is for this folder only, or
  an item below does not inherit. Both are switches, as in Windows. See [Inheritance](#inheritance).
- **There are only grants.** Nothing denies an action to somebody, and whoever has no grant for
  something cannot do it. [How close to IAM](#how-close-to-iam) says when that may change.
- **What somebody can do is an action with a name,** such as `project:Edit`, as in AWS IAM. A
  grant allows single actions, or a bundle of them: Viewer, Commenter, Editor, or Admin. See
  [what somebody can do](#5-what-somebody-can-do).
- **Sharing with an email address** makes an invitation. It is tied to the identity of whoever first
  signs in with that address.
- **Everybody who can sign in is let in.** They see nothing until somebody shares something with
  them.
- **There are two built-in groups,** Everyone and AuthenticatedUsers. Everyone includes people who
  have not signed in. A PCB house can show its designs that way.
- **Everyone can list folders and view projects at most,** or has nothing.
- **Whoever can view a project can view all of it:** changes that are not saved, earlier versions,
  and the files, which they can download. There are no options for less. See
  [what View includes](#what-view-includes).
- **Editors can delete a project,** and restore it.
- **There is a role SystemAdministrators.** A claim in the token says who can assume it. That
  gives nothing by itself: they have to sign in again to assume it, for a short time, and what
  they do can be seen. What it allows is a policy that whoever runs the server can change.
- **A proxy signs users in** with OpenID Connect. SAML is left out for now. Nginx is in front of it
  on every shared server.
- **When a session ends, the page stays open,** and signing in again happens in another window.
- **Versions are kept in S3 or something compatible.** Git on another server is an option for later.
- **A server that is hardly used should cost next to nothing,** on AWS too.
- **Permissions are kept in PostgreSQL,** which on AWS is Aurora DSQL. See
  [the catalog](#6-the-catalog).
- **A project is known by a random ID,** never by its path. What belongs to a project, such as its
  permissions and unsaved changes, is kept by that ID. A new project at the path of an old one gets
  nothing of it. On the desktop, which has no catalog, the ID is only kept in memory, and the user is
  [asked](#project-ids-without-a-catalog) about changes that no longer fit.
- **Shared mode only runs on Linux,** with a directory that tells upper from lower case. See
  [shared mode](#shared-mode).
- **Symbolic links are treated as if they were not there,** in every mode. See
  [symbolic links](#symbolic-links).

## 2. What the server does today

All but the last were tried on a running server with two projects, `team` and `secret`. They do no
harm as long as everybody can do everything. With permissions, each is a way around them. The first
two and symbolic links are fixed since, by [part 1](#9-order-of-work).

| What happens | Why it matters |
| --- | --- |
| _Fixed:_ A sheet in `team` can have the file `../secret/secret.kicad_sch`. Whoever opens `team` then sees that schematic. Editing and saving it in `team` **overwrites the file in `secret`** | Whoever can upload a project can read and change any schematic whose path they can guess |
| _Fixed:_ The library table of `team` can name `${KIPRJMOD}/../secret/parts.kicad_sym`. Searching for symbols in `team` then finds those of `secret` | The same, for libraries |
| On macOS, `secret/…` and `SECRET/…` open the same files as two separate live documents | A permission on one path does not cover the other |
| _Fixed:_ A symbolic link in `team` that leads to `secret` opens `secret` under a path in `team`, as another separate live document | The same, on every system. Looking at paths alone does not show that the files are outside of `team` |
| After a project was deleted, and another was put at the same path, the new one had the unsaved edits of the old one | A path is not an identity. Permissions kept by path would be passed on in the same way |
| Undo belongs to an `author` that the viewer makes up. Another connection that sent the same ID could undo the edit | The ID is only a label. It has to be tied to who is signed in |
| Files are named by their path from the root of the storage, such as in the IDs of drawings | Somebody with access to one project learns the names of the folders that it is in |
| `GET /api/projects` makes one list for everybody, and shares its bytes | The list has to differ for each user |

### A project's own directory

The server only lets a project use files in its own directory, which is the one that its project
file is in, with all that is below. This is so for sheets and for the libraries in its
`sym-lib-table`. Others are refused in the same way whether they are there or not, and the project
says which and why. The server's own libraries (`--symbols`) are for all projects.

`--share-files` turns this off, for projects that share sheets with others on purpose. The desktop
application always does, as everything there belongs to the user.

**Two projects in the same directory, or one below the other, are not kept apart** by this. A
project at the root of the storage can use everything in it. So each project should have a directory
of its own. Permissions will need that to be so, which is for the [catalog](#6-the-catalog).

## 3. Signing in

### A proxy in front

```
Browser
   │ HTTPS
Nginx            certificates, limits, compression
   │
oauth2-proxy     signs users in ────── OpenID Connect ────── the login server
   │ with a signed token for those who are signed in
cva-server ───── the catalog, S3
```

The **login server** is where a company keeps its accounts, such as Microsoft Entra, Okta, or
Google. It is not part of this project.

Our server needs no code for signing in, no client secret, and no sessions. Mistakes there are the
worst kind, and others have already made and fixed them.

**The proxy finds out who somebody is. Our server decides what they can do.** The proxy cannot do
the second part: it does not know folders or grants, and it sees a WebSocket open but not the
commands in it.

[oauth2-proxy](https://oauth2-proxy.github.io/oauth2-proxy/) comes first, since it is small, is made
for this, and needs no database. But our server should not depend on it. Any proxy will do that:

1. adds a signed token (JWT) in a header to the requests of signed-in users,
2. either refuses other requests, or passes them on without a token, as
   [configured](#without-signing-in),
3. passes on WebSockets, and `Host` with its port,
4. ends a session after a [fixed time](#how-long-a-session-lasts),
5. brings users back to the whole address that they wanted, and
6. can send a user to sign in again who already is signed in. Only
   [SystemAdministrators](#systemadministrators) need this.

The configuration of our server then has the name of the header, the issuer, the audience, and where
the keys are.

| Proxy | Token for our server | When to use it |
| --- | --- | --- |
| oauth2-proxy | The login server's ID token | The default |
| Apache with [mod_auth_openidc](https://github.com/OpenIDC/mod_auth_openidc) | The same, in `OIDC_id_token` | Where Apache is already in use. See [below](#nginx-or-apache) |
| [Pomerium](https://www.pomerium.com/docs/capabilities/getting-users-identity) | Its own | Where a company has it for other services |
| [Cloudflare Access](https://developers.cloudflare.com/cloudflare-one/access-controls/applications/http-apps/authorization-cookie/application-token/) | Its own | Free for up to 50 users, with nothing to run. But it leaves out groups without an error if there are too many |
| [AWS load balancer](https://docs.aws.amazon.com/elasticloadbalancing/latest/application/listener-authenticate-users.html) | Its own, in its own format | If there is one anyway. It costs more than the rest of a small server |

Only oauth2-proxy was tried. The others are from their documentation. With those that make their own
token, it has to be checked whether it says when the user last signed in, or nobody can assume the
role SystemAdministrators.

Open-source Nginx cannot do this alone. Its module for OpenID Connect (OIDC) only comes with the
commercial version. It can _ask_ oauth2-proxy about each request (`auth_request`) instead of sending
requests through it. That works too, but has traps that go away with the proxy in the path: in
tests, the usual redirect lost half of the address, and headers that Nginx was not told to clear
came through.

### Nginx or Apache

They do the same job for plain files, but differ in two ways that matter here.

**Apache can sign users in by itself.** The module mod_auth_openidc does what oauth2-proxy does, so
there is one program less to run. Another, mod_auth_mellon, does SAML. It gives the application the
user's name but no signed token, so our server would have to believe a header.

**Apache needs a thread for each open WebSocket,** and every open page has one. In a test, Apache
2.4 with 10 threads answered nobody any more once 10 pages were connected. Nginx, with a single
process, had 40 connected and went on. An option in Apache for this is only in its development
version, and is called experimental there. More threads help, but take memory, which is what a small
server is short of.

So Nginx with oauth2-proxy stays the default. Apache is fine for a few dozen users, and where people
know it already. Whether its module also renews the ID token, and not only the access token, has to
be tried first.

### No SAML for now

SAML is not dead, but it is hard to do safely. It signs parts of an XML document, and the program
that checks the signature and the one that reads the name can disagree on which part that is. Many
of the holes in SAML software came from this. Good implementations exist, but they are large or tied
to one web server: Shibboleth, mod_auth_mellon for Apache, and Keycloak.

The login servers that companies use most also have OIDC, so ask for that first. If a customer only
has SAML, something can translate it to OIDC, and nothing changes in our server:

- **Amazon Cognito** on AWS. There is nothing to run. 50 users a month are free, and each one after
  that costs $0.015.
- **[Keycloak](https://www.keycloak.org)** elsewhere. It also reads groups from LDAP. It needs about
  1.25 GB of memory, which is more than the rest of a small server.
- **Not Dex,** although it is small. Its own documentation says that its SAML part is unmaintained
  and likely lets attackers in.

**OAuth2 alone does not say who signed in.** OIDC, which is built on it, does. A provider with only
OAuth2, such as GitHub for users, gives us no signed token, and would need Keycloak in between.

### What is left for our server

**It checks the token itself:** the signature, the issuer, the audience, and the time. It believes
no other header, except for [groups from the proxy](#groups-from-the-proxy). In a test, oauth2-proxy
was told not to send the user's name in headers, and then **passed on an `X-Forwarded-User` that the
client had made up**. It did replace a made-up `Authorization` header with the real token.

A token also has groups as a list. In headers, they are one text with commas in between, and names
from LDAP have commas of their own.

**It ends connections.** The proxy only checks when a connection opens. In a test, the login server
stopped renewing a session. Ordinary requests were refused a few seconds later, but **a WebSocket
that was open could still edit**. It can stay open for days. So:

1. Every five minutes, the page sends an ordinary request that names its connection. It goes through
   the proxy, so it only arrives if there still is a session.
2. If its token is good and for the same user, the connection goes on with the groups that it has.
3. If there was no such request for 15 minutes, or the session has reached its
   [longest time](#how-long-a-session-lasts), the server says "sign in again" and closes the
   connection.

Without the [secret of the proxy](#groups-from-the-proxy), a token is only good until it expires.
The connection then ends at that time too, unless a request with a newer token renewed it. So a
proxy that renews tokens has to do so more than five minutes before they expire, or connections
end and are made again each time. The page asks the server whether there still is a session before
it tells anybody to sign in again: the requests may just not have arrived, and somebody can have
signed in again in another tab.

**It treats a bad token as an error, and not as nobody.** A request without a token is from
Everyone. One with a token that is not valid means that the configuration is wrong. The server says
so, and does not send the user to sign in again, which would not help and could go on forever.

**The check is a crate of its own, `cva-identity`,** which only computes, as `cva-access` does. It
gets a token, the keys of the login server, the configuration, and the time. It answers with who
that is, or why not, and whether signing in again would help. The server fetches the keys and
reads the headers.

- **Only signatures with a public key count:** RSA with 2048 bits or more, ECDSA with P-256 or
  P-384, and Ed25519. A token that says that it is signed with a shared secret, or not at all, is
  refused whatever the keys are. Otherwise, somebody could sign one with the public key as the
  secret, which everybody has.
- **A key is only for what it says.** One for encryption checks no signature, and one that names a
  way to sign is for no other. Keys that cannot check a signature here are left out when the set is
  read, also RSA keys with fewer than 2048 bits. The crate says how many, for the log.
- **Several keys can have the same name, or a token can name none.** Then it can be signed with
  any of them that fit. If none has the name, the login server may have new keys, and the answer
  says so, and the server fetches them. If there is still none, and the token says that it has
  expired, the answer is to sign in again: the login server may have dropped the key since, and a
  new token is signed with one that it has. Without fetching first, a server with old keys
  would sign everybody out.
- **Only a token that says who signed in counts.** A login server signs other things with the same
  keys, such as access tokens, and the word that somebody has signed out. One that says it is
  something else (`typ`), or has what only the second has (`events`), is refused. Not every login
  server says what its access tokens are. Those are told apart by who they are for.
- **The token has to be for the proxy,** by its client ID (`aud`). If it is for several, it has to
  say that the proxy asked for it (`azp`), or another application could use one that it got for
  itself and for us.
- **The session began when the token was issued** (`iat`). A token without that, or without when
  it expires, is refused.
- **A wrong secret of the proxy is an error, and not the same as none.** Otherwise, nobody would
  notice that the proxy and the server were told different ones. The secret has at least 32 bytes.
- **Groups are a list in the token, a single name, or none.** Anything else in that claim is an
  error. A single name is one group, also with a comma in it. If the token says that they have to
  be asked for elsewhere (`_claim_names`, or `hasgroups` for Entra), they are [unknown](#groups).
- **Groups from the proxy need its secret in the configuration.** The crate says so when asked,
  and the server asks before it starts.
- **An address counts** if the token says that it is verified, or if its domain is one that the
  configuration believes this login server for.

**The server does this for every request under `/api`,** when it is started with `--issuer`, and
built with the feature `sign-in`. `cva-server --help` has the options, which are the name of the header,
the issuer, the audience, where the keys are, and what the points above can be set to.

- **Only who is signed in gets data.** Everybody gets the page itself, which has to be there to say
  that somebody has to sign in. The group [Everyone](#built-in-groups) comes with the permissions.
- **The keys are fetched** when the server starts, every hour, and when a token names a key that
  is not among them, but for that not more than once a minute. They have to be at an address with
  HTTPS, or on the same computer, as whoever can change them on the way can be anybody. Nothing is
  followed to another address.
- **Keys that cannot be fetched again are believed for a day.** The login server can be away for a
  moment, and everybody who is signed in should go on. But a key that it took back must not stay
  good for as long as somebody keeps our server from it. After a day, nobody is let in until the
  keys arrive.
- **Without keys, nobody is let in, and nobody is sent away.** The answer is 503, as for a storage
  that is gone for now, and not 401 or 500: signing in again would not help, and nothing is set up
  wrongly.
- **A token that is wrong gets 500,** and a line in the log that says why, at most once a minute
  for the same reason. No token and no secret is ever in the log, and users are named by their IDs.
- **The catalog is told once for each session,** which is the subject of a token and when it was
  issued. It is asked every few seconds whether the user is blocked. Somebody who is gets 403 for
  new requests, with the name that they are signed in with, until
  [Everyone](#built-in-groups) is there to be treated as.
- **`/api/session` says who is signed in,** whether their groups are known, and when they have to
  sign in again, so that the page can say so. Without the secret of the proxy, that is when the
  token expires, and not when the session ends.
- **A connection that follows a project has to be renewed,** as
  [above](#what-is-left-for-our-server). The server tells the page first what to renew it by, and
  that only counts from the user who opened it, and from a page of the server. It ends a connection
  that nothing renewed for 15 minutes, and one whose user has to sign in again, and says so before
  it closes it.
- **Connections of somebody who is blocked end when the server notices.** It looks when they ask
  for something, and the page renews a connection every five minutes. It tells the page that they
  may no longer use the server, and the page stops asking.

Not built yet: the server does not look by itself whether somebody with an open connection was
blocked. Somebody who keeps a connection open without asking for anything has it until nothing
renewed it for 15 minutes. That is not "at once, for open connections too", as
[below](#how-long-access-lasts), and comes with [checking permissions](#9-order-of-work). Also not
built is [who can use the server](#who-can-use-the-server).

### How it goes

If the server does not use the group Everyone, the proxy sends whoever has no session to the login
server, and then back to their link. If it does, the page loads for everybody. When our server
answers 401, the page itself goes to `/oauth2/start?rd=…` with its own address, encoded. Both were
tried with an address with a project and a drawing in it, and both came back.

If the session ends while the page is open:

1. The page keeps its commands, and says that nothing is being saved. It shows a button to sign in.
   Browsers block windows that open without a click.
2. The button opens a small window, which ends on a page of ours that tells the first one and
   closes. They have to use a `BroadcastChannel`, since some login pages cut the tie between
   windows.
3. If it is the same user, the page connects again and sends its commands. For another user, it
   drops them, or they would be carried out in the wrong name.

The page does all of this. It goes to sign in once: if the server still does not know who is
asking when it is back, it says so and stays, with a button or a link to sign in, as going again
could go on forever. It does not say why, which it cannot know: the user can also have turned
back. The page that the small window ends on asks the server before it says that anybody is signed
in, as anybody can open it. If the server still does not know the user after that, the first page
says so, and keeps its button.

Not built yet: the warning shortly before a session ends. A page that waits for somebody to sign
in only hears of it from that small window, not if they sign in elsewhere. The address that starts
signing in is the one of oauth2-proxy, and the other proxies in the table above have other ones.

What to watch out for in the configuration, which [the containers](#the-containers) have, and
their test checks:

- **`Host` has to be `$http_host` in Nginx.** With `$host`, which has no port, our server refused
  WebSockets unless the port is the usual one.
- **oauth2-proxy keeps sessions for 168 hours** unless told otherwise. Set `cookie-expire` to the
  [longest time for a session](#how-long-a-session-lasts), and leave `cookie-refresh` off.
- **The session cookie reaches our server too.** It must not be in any log.
- **Tokens with many groups are large.** The cookie of oauth2-proxy is more than twice as large,
  as it has the token in it and the groups once more. Nginx needs larger buffers for headers
  then, and beyond those, oauth2-proxy should keep its sessions in Redis, not in cookies.
- **Only the proxy may reach the server.** Checking tokens protects who somebody is, but not against
  somebody who reads the traffic or skips the limits.

### The containers

`deploy` has a Compose file with Nginx, oauth2-proxy, the server, and PostgreSQL, and says how to
start them. The image of the server has nothing in it but the two programs, the page, and
certificates to check those of a login server with.

- **Requests that the page makes in the background get 401 from the proxy,** and no login page
  (`api_routes`). Otherwise the page could not tell a session that ended from a server that is
  away. Everything else is sent to the login server.
- **Nginx adds the secret of the proxy,** in place of whatever a client sent under that name.
  oauth2-proxy can only add such a header with a kind of configuration that it calls alpha.
- **oauth2-proxy always sends its headers about the user** (`pass_user_headers`). Then they are
  from the proxy, also for somebody in no group, and never from a client. When it was told not to
  send them, it passed on what the client sent, as [above](#what-is-left-for-our-server).
  `pass_basic_auth` is off, as it sends the same headers whatever the other option says.
- **Logs have paths, and no more of an address.** What follows the `?` can be the code that the
  login server sends somebody back with. Nginx writes the whole address down when a request goes
  wrong, so its log of errors is only for what stops Nginx itself. That a request went wrong is
  in its other log, as the status. oauth2-proxy does not write requests down at all.
- **oauth2-proxy lets nobody in without an address, or with one that was not checked.** So it
  is told to take what the login server names somebody by for their address (`oidc_email_claim`),
  of which it asks nothing more: [everybody who can sign in is let in](#1-what-is-decided), and
  our server looks at addresses itself. Its log then names users as the login server does, and
  has no addresses.
- **oauth2-proxy is not told that a proxy is in front of it** (`reverse_proxy`). It would then
  believe headers about where a request is from, which a client can send too.
- **The certificates of certbot are links** to files elsewhere in its directory, so Nginx gets
  that directory as a whole.

The test (`npm run test:containers` in `web`) starts all of it, with a stand-in for the login
server in another container, and signs in with a browser. It checks that:

- somebody who is not signed in comes back to the drawing that they asked for, with a connection
  for changes, on a port that is not the usual one,
- the catalog then has them, so the server is in [shared mode](#shared-mode) for real,
- a made-up token, made-up groups, and a made-up secret do not get past the proxies, also from
  somebody who is in no group,
- somebody whose session ended signs in with another window and goes on,
- somebody without an address, or with one that nobody checked, is let in, and the server takes
  the second for no address,
- a token as large as Nginx does not take as it comes gets through, with its cookie, which is
  larger still,
- a token that has expired, which the server does not take from anybody else, is still good
  from the proxy while the session lasts, and
- no log has a cookie, a token, a secret, or the address of a user in it, nor a token that a
  client sent, nor the code in the address of a request, also of one that went wrong.

The certificate of the test is laid out as certbot has it.

The server only takes keys from an address with HTTPS, or from its own computer. In the test, it
shares the network of the stand-in, so that it is the second. Keys over HTTPS from another
computer are not tested. Nor is the end of a session after its longest time, which would take the
test that long.

### Without signing in

oauth2-proxy can pass on requests without a session (`skip-auth-route`). In a test, it still added
the token for those who have one, and removed a made-up token from those who have none. So our
server can always tell them apart. This is only turned on together with the group
[Everyone](#built-in-groups).

**A session that ends then looks like somebody who never signed in.** In the test, the login server
refused to renew a session, and the proxy went on answering, just without a token. A user would
quietly see less, or lose what they were doing. So a connection belongs to one user until it closes.
If its renewal comes without a token, the server says "sign in again". The page remembers that
somebody was signed in, and says the same.

A copy can also be published as static files, as the [architecture](architecture.md#permissions)
says. That needs no server, and always shows the version that was published.

### How long a session lasts

**Whoever runs the server sets the longest time for a session.** 8 hours is the default. It counts
from signing in, whether or not the page is in use. The page warns shortly before, and keeps what
was not sent yet, as [above](#how-it-goes).

**This only works if the proxy does not renew sessions.** oauth2-proxy has a limit of its own
(`cookie-expire`), but each renewal starts it again. In a test with a limit of 8 seconds and
renewing every 3, a page in use was still signed in after 20. Without renewing, the session ended on
time.

| | Renewing off (the default) | Renewing on |
| --- | --- | --- |
| Longest time | Set here, and always kept | Only if the login server has one, as Keycloak does |
| Somebody is deleted, or leaves a group | Noticed at the next sign-in, so after 8 hours at most | Noticed when the token is renewed, often within an hour |

- **A SystemAdministrator can block somebody at once,** so waiting 8 hours is not the only way.
- **Our server checks the limit too,** as only it can close open WebSockets. Without renewing, the
  token is always the one from signing in, so the time in it (`iat`) is when the session began.
- **The token expires before the session,** for Google after about an hour. In a test, oauth2-proxy
  went on sending it. So our server accepts an expired token until the limit, but only from the
  proxy, which proves itself with the [secret](#groups-from-the-proxy). Otherwise, a token that
  leaked would be good for 8 hours.
- **Signing in again may not ask for anything.** If the login server still knows the user, it sends
  them straight back. How often it asks for a password or a passkey is set there. For Google
  Workspace, that is the session length in its admin console.

### How long access lasts

| What changes | When it takes effect |
| --- | --- |
| A grant, or somebody is blocked | At once, for open connections too |
| The groups of a user, or whether they exist | When they next sign in, so after 8 hours at most |
| Nothing at all | After 8 hours, everybody signs in again |

Nobody tells us when a user is deleted. These limits are the only guarantee, so the longest time is
worth looking at in each deployment.

## 4. Who somebody is

### States

| State | What they get |
| --- | --- |
| Not signed in | What is shared with Everyone. If the server does not use that group, nothing, and the proxy sends them to the login server |
| Signed in | Whatever they have grants for. At first, that is an empty page that says so, and with which account |
| Session has ended | Nothing new, but an open page keeps its state |

**"Everybody who can sign in" depends on the login server.** If it is one for the public, or shared
between companies, this is everybody in the world. That is safe as long as they have no grants. But
AuthenticatedUsers then means the whole world too. So:

- Register the server for a single tenant.
- If that is not possible, limit [who can use the server](#who-can-use-the-server).
- AuthenticatedUsers can be turned off in the configuration.

### Principals

| Principal | Identified by |
| --- | --- |
| User | An ID of our own, which belongs to an issuer and a subject |
| Group | The issuer and the ID in the token |
| AuthenticatedUsers | Built in. Whoever has a valid token |
| Everyone | Built in. All of the above, and whoever has none |

The type is part of the principal, so that a group cannot be named after a user.
[SystemAdministrators](#systemadministrators) is not in this list. It is a role and not a
principal, so nothing can be shared with it.

A user is the pair of `iss` and `sub` in the token. The OIDC standard says that no other claims
identify a user reliably. For Microsoft Entra, it is `tid` and `oid`: there, `sub` differs between
applications, so registering this server again would lose all users. The issuer of a single tenant
has `tid` in it, so the configuration only has to name `oid` as the claim for the subject.

Grants refer to our own ID. When a company moves to another login server, all subjects change. The
[command on the server](#the-command-on-the-server) can then link the new ones to the existing
users. Without that, every grant would be void.

> **Pitfall:** Some proxies, and everything that translates SAML, make tokens of their own. Then the
> issuer and the subjects are theirs. Changing from one to another, or adding one later, makes
> everybody somebody new until they are linked. With Keycloak, that also happens if its
> database is lost.

### Users and invitations

We cannot list users, but we can remember those who have signed in.

1. If exactly one known user has the address, the grant is to that user. The page shows their name
   and whether they are [inactive](#inactive-users), so that whoever shares can notice a stale
   account.
2. Otherwise, it is an **invitation** for the address. It allows nothing yet.
3. When somebody first signs in with that address, their invitations become grants to _that user_.
   From then on, the address does not matter.
4. An invitation that nobody has claimed after 30 days expires. This limits how long an address that
   is given to somebody else can be a problem.

An address only counts if the token says that it is verified (`email_verified`), or if the
configuration says that this login server can be trusted for its domain. In Entra, the claim `email`
can have addresses that nobody has checked, and applications that relied on it could be taken over.

A known user is only suggested to somebody who types the full address. Otherwise, the field lists
everybody who uses the server.

### Groups

Groups are whatever the token says. Our server does not ask LDAP or any other directory.

- **"No groups" and "could not find out" are different.** With more than 200 groups, Entra sends
  _none_, and a hint to ask elsewhere. Then the server has to tell the user, and write it to its
  log. Otherwise, somebody just loses access, and nobody knows why. The better fix is in Entra: only
  send groups that are assigned to the application. Cloudflare Access leaves out groups that do not
  fit _without_ any hint, so grants to groups are unreliable with it.
- **Use IDs, not names,** where the login server has them. A name can be given to another group.
- **We cannot check that a group exists.** The page offers the groups that the user is in, which
  avoids most typing errors. For others, it says if nobody with that group has signed in yet.
- **We cannot say who is in a group.** So the server can show which grants a project has, but not
  who can see it. If a customer has to prove that, their directory has to answer it.

### Groups from the proxy

Some login servers, such as Google, do not put groups in the token. Then the proxy can look them up,
and send them in a header. A header is not signed, so there is a second one with a secret that only
the proxy and our server know. **Without the secret, our server does not know the groups** of that
request, which is not the same as no groups. With a wrong one, it refuses the request.

The secret shows that a request came through the proxy. It does not show that the proxy wrote the
header with the groups. So the proxy has to replace or remove that header on every request, also
for somebody who is signed in and in no group. The test of the containers has a case for that.

This was tried with oauth2-proxy and a stand-in for the login server:

- It replaced headers with these names that the client had made up, also when they were spelled
  differently, and removed them for somebody who was not signed in.
- **It joins groups with commas.** The groups `a,b` and `c` arrived as `a,b,c`. So this must not be
  used where the name of a group can have a comma, as in LDAP. Groups in Google are addresses, and
  those in Entra are IDs, which have none.

Everything else treats these groups like those in a token, also to tell who can assume the role
SystemAdministrators. So we do not need groups of our own.

### Who can use the server

This is a setting in the configuration, for login servers that let in more people than they should:

| Setting | Who counts as signed in |
| --- | --- |
| Everybody | Whoever the login server lets in. Right for Entra with a single tenant, and Google with _Internal_ |
| Domains | Whoever has one of these domains in the token (`hd` for Google) |
| Invited | Whoever has an invitation, or used one before |

The last two can be combined. All others are treated like somebody who is not signed in, with a
message that says why.

- **Domains are in the configuration,** since they hardly ever change, and a mistake lets in
  everybody.
- **People are in the database.** There is no separate list of who is allowed, as the invitations
  are that list already. A second one would have to be kept in step with it.
- **A SystemAdministrator can block a user,** which is kept in the database as well. Somebody from
  outside keeps their Google account when a project ends, so nobody else turns it off. This is not a
  denial in a grant: it is for the whole server, and for one user by their ID, which is in every
  token. It takes effect at once.
- **Blocking does not help with the setting "Everybody"** if anybody can make an account. They just
  make another. That one has no grants, but it is in AuthenticatedUsers.

### Built-in groups

| | Everyone | AuthenticatedUsers |
| --- | --- | --- |
| Who | Anybody who can reach the server | Anybody who can sign in |
| In the configuration | Off by default | On by default |
| Most that it can have | `folder:List` and `project:View` | `folder:List`, `folder:CreateProject`, `folder:CreateFolder`, `folder:Delete`, and the bundle Editor |

- **When a group is off, its grants do nothing.** So one switch closes a server to the public.
- **Everyone cannot comment or edit.** There would be no name for the history, nobody to undo for,
  and nobody to stop. If a PCB house wants comments from its customers, they sign in.
- **Neither can change grants, move or rename a folder, or be Admin.** Otherwise, a stranger
  could take a project from its owner.
- **A grant that gives them more is refused.** If one is there all the same, it only gives what
  they can have.
- **They do not appear in "shared with me".** That list would have everything that anybody made
  public. Such projects are found by their folder or by a link. When somebody shares with Everyone,
  the page says whether the folder can be listed by them too.
- **Everyone sees no names** of users, neither in the history nor of who else is here.
- **Strangers must not use up the server.** They have their own, smaller limits on connections and
  open projects, for each address and together. Users who are signed in are served first.

## 5. What somebody can do

What somebody can do is an **action**. Its name starts with what it is done with: `folder:List`,
`project:Edit`. A **grant** on a folder or a project allows actions to a
[principal](#principals). It names them one by one, or names a **bundle**, which is a set of
actions with a name of its own, or both.

Somebody can do something if a grant that counts for them allows it. Otherwise, they cannot.
Which grants count is what [inheritance](#inheritance) is about.

The words are those of AWS IAM, which many people who run servers know.
[How close to IAM](#how-close-to-iam) has what is the same and what is not.

### Projects

**For permissions, a project is what a file is in Windows,** and never a folder. It has files and
directories inside, but that is like the inside of a ZIP file. No grant and no switch can be on a
schematic, a board, or a directory in a project. So:

- Folders of the catalog and directories in a project have nothing to do with each other. The page
  should not show them in the same way.
- Whoever can see a project can see all of it, and whoever can edit it can edit all of it.
- Nothing in a project can point to a file in another one. It works the same wherever it is moved.
- Moving a schematic to another project is copying what is in it. It needs `project:View` here,
  and `project:Edit` there.

| Action | Allows | Viewer | Commenter | Editor | Admin |
| --- | --- | --- | --- | --- | --- |
| `project:View` | Seeing the project, with changes that are not saved and earlier versions, and downloading or exporting it | yes | yes | yes | yes |
| `project:Comment` | Adding highlights and comments, and deleting one's own | | yes | yes | yes |
| `project:Edit` | Changing, saving, renaming, deleting, and restoring the project | | | yes | yes |
| `project:DeleteComments` | Deleting anybody's comments | | | | yes |
| `project:DiscardChanges` | Discarding changes that others made and that are not saved | | | | yes |
| `project:Move` | Moving the project to another folder. If it inherits, that [takes more](#inheritance) | | | | yes |
| `project:ChangeGrants` | Changing the grants on the project. Which grants [depends](#rules-for-changing-grants), and switching whether it inherits [takes more](#inheritance) | | | | yes |

The last four columns are the **bundles**.

- **Each bundle has all that the one before it has,** and Admin has every action.
- **A grant has the name of a bundle, not a copy of what is in it.** When a later version adds an
  action, it only has to be added to a bundle, and not to all grants.
- **Every action for projects includes `project:View`.** Nobody changes what they cannot see.
- **There is no action for saving alone.** Everybody sees a change once it is made, saving writes
  everybody's changes, and those who may only edit could never finish anything.
- **Highlights** here are those that are saved with comments. Live ones, which others see but nobody
  saves, need `project:Comment` as well.
- **Losing `project:Edit` undoes nothing.** The user's unsaved changes stay in the live document,
  since others may have built on them.
- **`project:Edit` includes deleting,** as a deleted project [can be restored](#deleting).
- **`project:DiscardChanges` is only in Admin until there are versions.** Discarding then stores
  the changes first, and Editor gets the action.

#### What View includes

- **Changes that are not saved.** There is one live document, and everybody sees the same. So
  viewers, and Everyone if they can view, also see what somebody is in the middle of changing.
- **Earlier versions,** and who made them, but [Everyone](#built-in-groups) sees no names. Whoever
  shares a project also shares what was removed from it. To share a design without its past, copy it
  to a new project, and share that. If something must not be seen by anybody, it has to be
  [erased](#deleting).
- **Downloading and exporting.** Whoever can see a design can copy it, if only with screenshots. To
  forbid downloads would only look like protection, and trying to make it real leads to DRM.

The page says this when somebody shares a project, above all with Everyone.

### Folders

| Action | Allows |
| --- | --- |
| `folder:List` | Seeing the names of what is in the folder |
| `folder:CreateProject` | Creating projects in it |
| `folder:CreateFolder` | Creating folders in it |
| `folder:Delete` | Removing the folder if it is empty |
| `folder:Rename` | Giving it another name |
| `folder:Move` | Moving it to another folder. If it inherits, that [takes more](#inheritance) |
| `folder:ChangeGrants` | Changing the grants on the folder. Which grants [depends](#rules-for-changing-grants), and switching whether it inherits [takes more](#inheritance) |

A grant on a folder can have actions for folders, actions for projects, and a bundle: "the group
Hardware can create projects in this folder and below, and is Editor of everything in it" is
`folder:CreateProject` and Editor. The actions for folders are for the folder, and for those below
it unless the grant is for this folder only. Those for projects are for the projects in it and
below.

- **Every action for folders but `folder:Delete` includes `folder:List`,** since a name that is
  taken would otherwise tell that something is there.
- **Viewer, Commenter, and Editor have no actions for folders.** So an Editor of a folder cannot
  list it unless the grant also has `folder:List`. Admin has every action for folders too.
- **Whoever creates something gets a grant with the bundle Admin,** for it and everything below.

**An Admin** of an item is somebody who can do everything with it, and with whatever inherits
from it. The word means nothing else here. Somebody who can change the grants of a folder, or do
everything with this folder only, is not its Admin.

### Inheritance

Windows has two switches for this, and both are useful here:

| Switch | Where | Default |
| --- | --- | --- |
| **Inherits from its folder** | On each folder and project | On |
| **Applies to everything below,** or to this folder only | On each grant on a folder | Everything below |

With them, **the root is a folder like any other**. A usual first grant on it is "AuthenticatedUsers
have `folder:List`, this folder only". Then everybody sees what is at the top, and nothing of what
is inside. The root only differs in that it has no parent, so it has nothing to inherit, and cannot
be moved or deleted.

- **Actions add up.** Somebody has whatever any grant gives them, as a user or through any
  group.
- **To check a request,** take the grants on the item. As long as it inherits, go to its folder, and
  add the grants there that apply to everything below. If anything is missing or broken, such as a
  folder that is not there, the answer is no.
- **Inherited access is worked out when it is needed.** Windows copies it to every item instead, so
  a change at the top has to be written to everything below.
- **What is for projects always applies below,** since a folder itself has nothing to edit. If a
  group should have `folder:List` here only, but be Editor further down, those are two grants.
- **A grant for this folder only names actions for folders one by one.** It is refused if it has
  an action for projects, or a bundle. A bundle is for what is in the folder too, and whoever has
  the bundle Admin is an Admin. If one of them is there all the same, it gives nothing.
- **A project has nothing below it.** So a grant on one cannot be for "this folder only", and what
  it says about that means nothing. It cannot name actions for folders either.

**Switching inheritance off is not a denial.** It stops grants, and never takes away one that is on
the item itself. This matters because group membership is unreliable here. A denial for a group
fails open when the group is missing from a token, while a missing grant fails closed. So private
projects in shared folders are possible, and there are still no denials.

What follows from it:

- **It takes an Admin of the item.** Switching it, on or off, changes who can do what with the
  item and everything below it, as a grant for everything below does. Whoever has less than
  everything there would give or take what they do not have. What counts is what somebody has
  before the switch, and not what the grants from above would give them after it. The page lists
  the inherited grants and asks which to keep. Those become grants on the item. Whoever does it
  always stays Admin, or they would shut themselves out.
- **It can shut out the Admins of the folder above.** If the only Admin of the item leaves, a
  [SystemAdministrator](#systemadministrators) has to help. To make that rare, the page suggests a
  second one.
- **The name can still be seen** by whoever can list the folder. The names of what is in it have to
  be unique, so they could find out anyway. A project whose name is secret has to be in a folder
  that is private.
- **A folder with something private in it cannot be deleted** by an Admin who cannot see into it, as
  it is not empty. The page has to say why.
- **Later grants higher up do not arrive.** When a new colleague gets access to the folder, they do
  not get it to the private project. The page marks such items, and says how many there are when
  somebody shares a folder.
- **Moving** an item takes `folder:Move` or `project:Move`, and the action to create it in the
  folder that it goes to. If it inherits, moving it also changes who has access. So it then takes
  an Admin, as switching inheritance does, and the page shows who gains and who loses access
  first. An item that does not inherit keeps its grants.

**Shared with me** is a list of what somebody has access to but cannot reach by going down from the
root, because they cannot list a folder on the way.

### Rules for changing grants

**1. Nobody can give more than they have.** Whoever makes a grant has to be able to change grants
where it is. They also have to be able to do whatever it gives, wherever it gives it, and to
change grants there:

| The grant is | Whoever makes it needs |
| --- | --- |
| On a project | `project:ChangeGrants` on it, and each action that it gives |
| On a folder, for this folder only | `folder:ChangeGrants` on it, and each action that it gives |
| On a folder, for everything below | `folder:ChangeGrants` on it. And for everything below it: each action that it gives, with `folder:ChangeGrants` if some are for folders, and `project:ChangeGrants` if some are for projects |

- **Somebody who can do everything with this folder only can only make grants for this folder
  only.** Otherwise, whoever looks after the root could give themselves everything below it. So
  they decide who can see and create folders at the top, but not what is in them. Whoever creates
  a folder at the top is its first Admin.
- **Somebody with the actions for folders, but none for projects, can share the folders and not
  the projects.** The names of what they have say so.
- **Taking a grant away needs the same as making it.**
- **A new grant takes the place of the old one** that the same people have there, with the same
  reach. That takes the old one away, so it needs what both need. Otherwise, whoever can only make
  Viewers could make an Admin a Viewer.
- **What a role allows counts as theirs, while they have it.** A grant that they make with it
  stays when the role ends. So a [policy](#systemadministrators) should leave out what those who
  have the role should not hand out, and the usual one has nothing that a grant could give but
  `folder:List`, without `folder:ChangeGrants`.
- **Two actions give what somebody does not have,** and both are for
  [SystemAdministrators](#systemadministrators): `system:GrantAdmin` makes an Admin, and
  `system:BlockUsers` enables a user again, with the grants that were removed from them if that
  is asked for.

**2. Everything has an Admin.** Apart from the root, each folder and project has at least one:
somebody who can do everything with it and with whatever inherits from it, by grants on it or
inherited ones that apply to everything below. A change that would leave none is refused, whether it
removes a grant, puts a smaller one in its place, moves something, or switches inheritance off. It
is enough to check the item that is changed, as whatever inherits from it then has one too. Somebody
who has everything for this folder only does not count. Neither does somebody who is short of a
single action.

The root needs no Admin, but what is in it and inherits can have its only one from there. So when a
grant on the root is taken away and the root is left without an Admin, each item in it that
inherits is checked instead. That is only for a grant for everything below. One for this folder
only gives nothing to what is in a folder, so taking it away needs no check, here or elsewhere.

The Admin that counts has to be somebody:

- **Whoever makes the change counts,** with the groups of the login server that they are in.
  What they have as one of Everyone or AuthenticatedUsers does not count: a switch in the
  configuration turns those groups off, and the item would then have nobody.
- **Another user counts** if they have signed in before, by the grants that are for them as a
  user. Nobody knows which groups they are in now.
- **A group alone does not count,** and neither does an invitation. A group with a typing error in
  its name may be nobody at all.
- **What somebody has through the role SystemAdministrators does not count.** It ends after 15
  minutes.

**3. An Admin of a folder can be shut out** of something in it that does not inherit, as in Windows.
They still see its name. When the last Admin of something has left the company, which we cannot
notice, a SystemAdministrator helps.

### SystemAdministrators

**SystemAdministrators is a role,** as AWS IAM has them. Nobody has it all the time. Somebody who
can assume it has what it allows while they do, and no longer.

**Who can assume it** is decided at the login server. The configuration of our server names a
_claim_, which is a statement in the token, and the value that it has to have. For example: the
claim `groups` contains this ID, or the claim `roles` contains `cirtoverria-system-administrators`.
Nobody can join from the page. If nothing is configured, nobody can assume the role.

**Being able to assume it gives nothing by itself.** They are ordinary users until they do, as with
`sudo`:

1. They choose "Act as SystemAdministrator" on the page and give a reason.
2. Our server notes the time, for this connection.
3. A small window opens, and the login server asks them to sign in again, with whatever it demands:
   a passkey, a code, or both.
4. The page sends the new token. The server checks that it is for the same user, that it has the
   claim, and that **they signed in after step 2**.
5. They have the role in this one tab, for 15 minutes. The page shows that all the time.
   Renewing the connection does not make it longer, and other tabs do not have it.

**What the role allows is its policy:** a list of actions in the configuration of the server.
Whoever has the role can do these with every folder and project, whether it inherits or not.
Unless the configuration says otherwise, the policy is:

| Action | Allows |
| --- | --- |
| `folder:List` | Seeing the names of all folders and projects |
| `system:SeeGrants` | Seeing who has which grants on them |
| `system:SeeUsers` | Seeing the users, when they last signed in, and what they have grants for, as in the report about [inactive users](#inactive-users) |
| `system:BlockUsers` | Blocking a user and letting them in again, and enabling one who was disabled, with or without the grants that were removed then |
| `system:GrantAdmin` | Making somebody an Admin of an item, or of the root. That can be themselves, but it does not have to be. If somebody has left, their team gets the project, and the SystemAdministrator never sees it |

The actions that start with `system:` are for the server as a whole. No grant can have them.

- **With this policy, they cannot open a project,** or change or erase one. If they make
  themselves an Admin, that is a grant like any other, which stays until somebody removes it. The
  record of changes has the reason, and the item's other Admins are told.
- **Whoever runs the server can allow more, or less.** A company that wants its
  SystemAdministrators to read every design adds `project:View`. That is then so for every
  project, and nobody can shut them out by switching inheritance off.
- **It is the only policy that is for somebody, and not on an item.**
  [How close to IAM](#how-close-to-iam) says why there are no others.

**With most login servers, we do not have to build passkeys or codes.** OpenID Connect has this
already. The page asks the login server to check the user again (`prompt=login`, `max_age=0`), and
the token says when that was (`auth_time`). What we have to write is steps 2, 4, and 5. Google is
the exception, and [an open question](#google).

In a test with oauth2-proxy and a stand-in for the login server, this worked for a user who was
signed in all along: the request was passed on, and the token with the new time reached our side.
What to watch out for:

- **The request to sign in again proves nothing.** It is in the address of the login page, where the
  user, or whoever took over their session, can remove it. Only `auth_time` counts. If it is not in
  the token, the answer is no.
- **How they signed in is up to the login server.** If it accepts a password again, so do we. Its
  rules can demand a second factor from this group. If it reports a level (`acr`), our configuration
  can name the one that is needed, and the page asks for it (`acr_values`).
- **Not all login servers can do this:**

  | | Asks again | Says when |
  | --- | --- | --- |
  | Microsoft Entra | Yes | `auth_time` has to be turned on as an optional claim |
  | Keycloak | Yes | Yes |
  | Amazon Cognito | Yes | Yes |
  | Okta | Has levels (`acr_values`) | Yes |
  | Google | Its documentation has no way to ask. See [Google](#google) | Only if turned on and asked for |

- **oauth2-proxy only passes this on in its new configuration format,** which is still called alpha.
  It has a list of what the page may ask for. In the test, anything else was dropped. The format can
  change with a new version, so the version has to be fixed.

This protects against a stolen session, a computer that was left open, and mistakes. It does not
protect against somebody who can sign in as one of them, second factor and all, nor against
whoever manages the login server.

### Inactive users

Grants to somebody who has left do no harm by themselves, as nobody can sign in to use them. But
auditors ask for them to be removed, and they are right: the list of who has access should be true.
NIST SP 800-53, which many organizations have to follow, asks for inactive accounts to be disabled
(AC-2(3)), and for permissions to be reviewed, and removed if nobody needs them any more (AC-6(7)).

**Inactive means that somebody has not signed in for X days.** Whoever runs the server sets X.
Nobody tells us when a user is deleted at the login server, so this is the only sign that we get. It
is a reliable one, as a session has a [longest time](#how-long-a-session-lasts): whoever uses the
server has to sign in again and again. If X is not set, nothing is removed, and the report still
works.

**The report** is for SystemAdministrators, and can be saved as a file for an audit. It has:

- each user, when they last signed in, and what they have grants for,
- who becomes inactive soon, and where they are the only Admin,
- who was inactive, what was removed, and when,
- who could assume the role SystemAdministrators when they last signed in, and
- grants to groups that no active user was in when they last signed in. These may be out of date
  too, but we cannot be sure, so a SystemAdministrator or an Admin has to decide.

**When somebody becomes inactive,** the server does this without being asked:

1. The user is disabled. From then on, nothing that they have counts, not even through a group.
2. Their grants are removed, and so are the groups that we remember for them.
3. The record of changes gets each grant that was removed, with the reason. The Admins of the items
   are told.

If they come back, they can sign in, but only see what Everyone sees, and a message that says why.
A SystemAdministrator can enable them again, with or without the grants that were removed. That
has to be a decision, and not happen by signing in, or disabling them would mean nothing.

What to watch out for:

- **They may be the last Admin of something.** That must not stop the removal, though a person could
  not do the same ([rule 2](#rules-for-changing-grants)). The item is then without an Admin, is at
  the top of the report, and stays there until a SystemAdministrator names one. The report warns
  14 days before, so that it does not come to that.
- **It must not depend on a task that runs every night.** If that fails, nobody notices. So the
  server also looks at the last time when somebody signs in, before it writes the new one. Whoever
  comes back too late is disabled at that moment.
- **After a long outage, everybody looks inactive,** or with a wrong clock. If more than a quarter
  of all users would be removed at once, the server disables them, but waits for a
  SystemAdministrator before it removes grants.
- **The user stays in the database,** without grants. Otherwise, the history of projects would have
  changes by nobody, and the audit would have no proof.
- **When somebody last signed in is personal.** Only SystemAdministrators can see it for
  everybody, and it is not in any log. Whoever shares with somebody only sees if they are inactive.

Some login servers can tell others when a user is deleted, with a protocol called SCIM. That would
be faster than waiting X days, and may come later. X would still be needed for the others.

### The command on the server

Some things are too rare, or too dangerous, for the page:

- erasing something for good,
- linking users after a change of the login server, and
- naming an Admin for an item, enabling a user, and the report about inactive users, for servers
  without SystemAdministrators, or where they are all inactive themselves.

It cannot be reached over the network, and needs access to the database. The record of changes has
what it did, and Admins of the item can see that.

**It is `cva-admin`,** and so far it does what a server needs before anybody can sign in:

| Command | What it does |
| --- | --- |
| `tables` | Makes the tables of the catalog, or brings those of an older version up to date. The server never does, and refuses to start with tables that it does not know |
| `list` | Shows the folders and projects, each with its ID and the grants on it |
| `folder` | Creates a folder |
| `import` | Adds the KiCad project in a directory as a new project, and copies its files to the [storage](#the-layout-of-the-storage) |
| `grant` | Makes a grant on a folder or project, for everyone, for whoever has signed in, or for a group of a login server. `--allow` names a bundle, single actions, or both |
| `users` | Shows who has signed in: each with their ID, who the login server says they are, when their latest session began, and their groups then |
| `block`, `unblock` | Blocks the user with an ID, or no longer |

Folders and projects are named by their IDs, or by names from the top, as in `/Boards/Amplifier`.

- **It refuses grants that nobody of that kind can have.** Everyone can list folders and view
  projects, and no more. Whoever has signed in can also create in folders, delete empty ones, and
  be Editor. A bundle, and what is for projects, cannot be for this folder only, and a project
  has no actions for folders. The other [rules](#rules-for-changing-grants) are not for it: it is
  how to get back in when they were broken.
- **Grants from before there were actions are kept.** The first version of the tables had a
  permission `admin` for folders, and a role Admin for projects. They are read as every action
  for folders, and every action for projects, which is what they meant.
- **The record of changes has its grants, and nothing else so far.** The catalog does not record
  who created, renamed, or moved something yet, or who blocked a user. It only has since when
  they are blocked.
- **No grants for single users yet.** There are no users before somebody can sign in, so a grant
  for one would be for nobody.
- **It says that grants do nothing yet,** each time it makes one.
- **The password of the database does not have to be on the command line,** where others on the
  computer could see it. It can come from `PGPASSWORD` or `~/.pgpass`, and Aurora DSQL has none.
  Neither program refuses a URL with a password in it, though.

Whoever runs the server, the database, or the AWS account can read all designs, whatever we build.
The server has to read them to draw them.

### No owner

In Windows, every item also has an owner, at first whoever created it. The owner can always change
the permissions, even if they are denied everything else. Administrators can make themselves the
owner. We leave this out, as each of its uses is covered:

| What an owner is for in Windows | Here |
| --- | --- |
| Nobody can lock everybody out by mistake | [Rule 2](#rules-for-changing-grants) |
| Whoever creates something can control it | They get a grant as its Admin, which can be seen and removed like any other |
| Administrators can get back in | SystemAdministrators can here too, without being an owner |

An owner would not help when people leave, as that is when the owner is gone too. It would also be a
second way to have access, which is not in the list of grants. The page can still show who created
something, but that allows nothing.

### How close to Windows

Many people who manage servers know the permissions of Windows, and those of SharePoint work in a
similar way. What they know should be right here too. The danger is not in what is missing, as they
notice that. It is in what looks the same and does something else.

| Windows | Here | |
| --- | --- | --- |
| Grants to users and groups, which add up | The same | |
| Everyone, and Authenticated Users | The same | |
| Inheritance can be switched off for an item, and inherited grants are kept or dropped | The same | The Admins of the folder can be shut out in both |
| A grant can be for this folder only | The same | |
| Administrators can take control of anything | SystemAdministrators can make anybody an Admin of anything | They have to sign in again first, and can also give it to somebody else |
| A list of who has access, and why | The same | Only for users who have signed in, with the groups that they had then |
| Full control, Modify, Read | Admin, Editor, Viewer | Commenter has no counterpart |
| Denials | None | Left out on purpose. Group membership can be missing from a token, and then a denial does nothing |
| Basic permissions, with many special ones behind them | Four bundles, with fourteen actions behind them | Most people only need the bundles |
| An owner | None | Whoever creates something is its Admin |
| Whoever can change permissions can give any | Nobody can give more than they have | Stricter. The page has to say why it refuses |

The words on the page can be the usual ones, such as "inheritance" and "this folder only". But the
texts have to be our own, as `LIC-01` in [AGENTS.md](../AGENTS.md) demands.

### How close to IAM

The words for what somebody can do are those of AWS Identity and Access Management (IAM). The
folders and their inheritance are not from there: IAM has no folders, and finds resources by
patterns in their names.

| IAM | Here | |
| --- | --- | --- |
| Actions with names, such as `s3:GetObject` | The same, such as `project:Edit` | |
| What no policy allows is denied | The same | |
| What several policies allow adds up | The same | |
| Managed policies: sets of actions with a name, which can get more actions later | Bundles | Only the four that are built in |
| A policy on a resource says who can do what with it | A grant on a folder or project | With inheritance |
| A policy on a user, a group, or a role says what they can do with which resources | Only for the role SystemAdministrators | See below |
| A role is assumed for a limited time, and what is done in it is recorded | SystemAdministrators | The only role |
| A statement that denies wins over all that allow | None | See below |
| Conditions, wildcards in names, and permissions boundaries | None | |

**Why there are no policies on users and groups.** Such a policy is not in a folder, so switching
inheritance off for an item does not stop it. Then only a denial on the item could keep it
private. And nobody could tell who can see a project from the grants on it and on its folders. The
one policy of this kind is that of [SystemAdministrators](#systemadministrators). It is short, it
is in the configuration, and it only counts while somebody has assumed the role.

**Why there are no denials.** AWS knows who is in a group, so a denial for a group always holds.
Here, the groups are what the token says, and [a token can lack them](#groups). A denial for a
group would then not hold for somebody who is in it, and nobody would notice. A grant that is
missing fails the other way: somebody sees too little, and says so. What a denial is mostly wanted
for is something private in a shared folder, and switching inheritance off does that.

If something comes up that this cannot do, denials can be added. They would then be for users, and
for groups that the server knows itself, and for no other groups. As in IAM, a denial would win
over every grant.

### Deleting

1. **Deleting a project** moves it to the trash. Everybody who has it open is told, and its unsaved
   changes are kept. Those with `project:Edit` can restore it. It does not count as being in the
   folder.
2. **Deleting a folder** leaves a tombstone with its parent and grants. So projects in the trash
   still have the same people who can restore them. If the folder is gone, restoring asks for
   another.
3. **Erasing** needs the [command on the server](#the-command-on-the-server), removes all versions,
   and cannot be undone. Somebody will upload a confidential file by mistake.
4. **Discarding** unsaved changes first stores them as a version. Until there are versions,
   discarding changes that are not all one's own takes `project:DiscardChanges`, which is only in
   the bundle Admin.

## 6. The catalog

The catalog has folders, projects, grants, users, invitations, and a record of changes. The storage
only has contents. This also solves the lack of folders in S3: they are not there at all.

### Which database

The aim is a database that costs nothing while nobody uses it, and that is not only on AWS. No
single service is both. But PostgreSQL runs everywhere, and **Aurora DSQL** on AWS understands the
same language, and charges for use only.

| | On AWS, hardly used | Elsewhere | Implementations |
| --- | --- | --- | --- |
| **PostgreSQL, with Aurora DSQL on AWS** | Nothing, up to 100,000 units of work and 1 GB a month. Then $8 for a million units, and $0.33 per GB | A container | **One** |
| DynamoDB, and PostgreSQL elsewhere | Cents | A container | Two, that work in very different ways |
| PostgreSQL on Amazon RDS | About $12 a month and storage, for the smallest | A container | One |
| Aurora Serverless | Pauses when it is not used, but only without open connections, and then takes a while to wake up | A container | One |
| SQLite on the server's disk | Nothing | Nothing | One, but only ever for one server process, and we have to take care of backups |

Prices are for `us-east-1` in December 2026.

**The first is what we use.** It costs as little as DynamoDB for a small server. One implementation
also means that the tests that everybody can run are for the code that runs on AWS. DynamoDB Local
would not help elsewhere: Amazon says that it is only for development and testing, and its license
does not allow passing it on.

**DSQL is not quite PostgreSQL,** so our SQL has to keep to what both can do:

- **Transactions can fail when they are committed,** if another one changed the same rows. The
  server has to run them again from the start. DSQL always works like this. In PostgreSQL, we use
  the isolation level `REPEATABLE READ`, so that the tests find mistakes there too.
- **A transaction changes at most 3,000 rows.** That is more than anything here needs, as long as
  the catalog keeps at most 500 groups for a user.
- **Changes to the tables** are made one at a time, each in a transaction of its own, and indexes
  are built in the background. The program that updates the tables has to know that.
- **It signs in with AWS credentials** instead of a password. Amazon has a crate for that,
  `aurora-dsql-sqlx-connector`, for `sqlx`. Both have licenses that we can use.
- **There is no local version.** So besides the tests with PostgreSQL, some have to run on a real
  cluster before a release.

**DSQL was tried** in December 2026, with a cluster in `us-west-2` and the tests of
`cva-catalog-postgres`, which are the same as for PostgreSQL. What the catalog needs is there:
foreign keys, also from a table to itself, `WITH RECURSIVE`, lists as parameters, the names of
unique keys in errors, and schemas. The changes that [must not both be made](#the-tables) are
refused there too, by the same writes. One thing was new:

- **A change to any table of the cluster refuses whatever else runs at that moment,** also in
  another schema, and also what only reads. At first, the catalog tried again at once, and gave up
  when ten of its tests made their tables at the same time. Now it waits between attempts, longer
  each time, and tries more often when tables are what changed. So a cluster can be shared with
  others who change their tables, but should not be with somebody who does so all the time.

What was not tried: a role other than `admin`, which a server should use, and a cluster in more
than one region. If DSQL turns out not to work for us after all, a server on AWS can run PostgreSQL
in a container, next to the others.

### What a small server costs

The database is not the largest part. With one small machine that runs Nginx, oauth2-proxy, and our
server, it is about this on AWS, for a month:

| | |
| --- | --- |
| Machine with 2 GB of memory and a public address (Lightsail) | $12 |
| Catalog in Aurora DSQL | Nothing, if it stays in the free tier |
| Contents in S3 | Cents |
| **Not needed:** load balancer | $16, and more with use |
| **Not needed:** Amazon RDS | $12 and storage |
| **Not needed:** Keycloak | A machine with more memory |

Whether 2 GB is enough depends on the size of the projects, and has to be measured. The server
cannot be switched off while nobody uses it, since it has the open projects and unsaved changes.
Starting it only when somebody comes would save the most, but needs those to be elsewhere first.

### The tables

| Table | Has |
| --- | --- |
| Items | Folders and projects: ID, parent, name, whether it inherits, whether it is in the trash |
| Grants | Item, principal, whether it applies below, bundle, single actions |
| Users and identities | Our own ID, name and address, when they last signed in, their groups at that time, whether they are blocked or disabled, and the issuers and subjects that belong to them |
| Invitations | Address, item, the same as in a grant, when it expires |
| Changes | Who changed which grant or switch, and when |

One query finds the grants that count for an item, and another finds what is shared with a user and
their groups.

**Users are in the catalog from the third version of the tables on.** The server tells the catalog
when a session begins, with what the token said then:

- **Whoever has the issuer and subject is that user.** If nobody has, they become a new one. Two
  requests of somebody new can arrive at the same time, as a page asks for several things when it
  opens. They still become one user: the database refuses the second, which is tried again and
  finds the first.
- **The name, the address, and the groups are those of the latest session.** A request of a
  session from before changes nothing. "The login server did not say which groups" is kept as
  that, and not as no groups.
- **Only what can be kept is kept.** An issuer or a subject with more than 400 bytes is refused.
  So is a time before 1970 or after the year 9999. A name or an address that is too long, and a
  group that [no grant can be for](#groups), is left out, as that is not a reason to keep
  somebody out. More than 500 groups are kept as not known. That is only what the catalog
  remembers: what somebody can do is decided with the groups in their token.
- **Addresses are compared without regard to case,** and there is an index for them, for
  [invitations](#users-and-invitations). An index that is added later is built in the background in
  Aurora DSQL, which PostgreSQL has no word for.
- **A blocked user has the time since when.** To block again does not change it, and signing in
  does not undo it. Whether somebody is disabled comes with [inactive users](#inactive-users).

**Checking first and then writing is not enough.** Two transactions can each check something that
the other is about to change, and both succeed. These were tried with PostgreSQL 17, and then with
Aurora DSQL, where the outcome was the same:

| At the same time | With checks only | What prevents it |
| --- | --- | --- |
| A folder is moved below another, and that one below the first | Both succeed. **The two folders are in a loop, cut off from the root, with everything in them** | Every move also writes to the row of the root |
| Something is created in a folder that is put in the trash | Both succeed, and it is in a folder that is gone | Creating also writes to the row of the folder |
| Two Admins remove each other | Both succeed, and nobody is left | Changing a grant also writes to the row of the item |
| Two items get the same name | One is refused | A unique key |

In the first three cases, one of the two was refused once both wrote to the same row.

- **An item in the trash gives up its name,** so that a new one can have it.
- **Folders are at most 32 deep,** so that a mistake in the data cannot make a check run forever.
- **The server keeps grants in memory.** That is safe with one process, as all changes go through
  it. It also keeps the database idle, which is what makes it cheap. With several, they have to tell
  each other.
- **Expired** invitations are ignored by the server, whether or not they have been removed.
- **Backups:** turn on point-in-time recovery, which is not in the free tier of DSQL but costs
  cents. If the catalog is lost, nobody has access until a SystemAdministrator gives it, and not
  everybody.

### What follows for the rest

- **A project has a random ID,** which is used in links, in S3, for recovery, and in the protocol.
  Its name and folder can change without breaking links. Its path is only where it is. The ID is
  given when the project is made, and never used again after it is deleted.
- **Names** are unique in a folder, for projects and folders together. They are compared without
  regard to case and to different encodings of the same letter.
- **Permissions have no versions.** Going back to an old revision of a project does not bring back
  who had access then. The record of changes has that.
- **A project is a directory** and everything in it. No other project can be in it, or next to it in
  the same directory. KiCad allows both, and then two projects share files.
- **Contents come first.** A new project is written to S3, and then to the catalog. If the server
  stops in between, there is something in S3 that nobody sees, and not a project without contents.
- **S3-compatible is not enough.** The storage has to support conditional writes. The server tries
  one when it starts, and refuses to run if it does not work.
- **Unsaved changes still need a disk that lasts,** as they are not in S3. A container needs a
  volume for them, and a second container must not start with the same one.
- **Shared libraries** must not be a way around all this. When somebody places a symbol, its
  definition is copied into the schematic. So it is enough to check, at that moment, that _this
  user_ can read the library. That can come later. Until then, there are the project's own and the
  server's.

The record of changes has who changed which grant, who assumed the role SystemAdministrators and
why, and what the command on the server did. It uses our own IDs for users. Names and addresses
stay in the catalog, and out of logs, as `SEC-02` in [AGENTS.md](../AGENTS.md) demands.

**Git on another server** could take the place of S3 for contents later. It has versions, but three
things are harder: all changes would come from one account of our server, unless users link theirs;
everybody with access to the repository can go around our permissions; and erasing means rewriting
history that others may have copied.

### The layout of the storage

Everything of a project is under its ID, and nothing else is in a key. This is so in S3, and already
on the local disk of a server with a catalog, where a key is a path:

| Key | What it is |
| --- | --- |
| `v1/projects/<id>/current` | Which revision is the current one. Replaced with a conditional write |
| `v1/projects/<id>/revisions/<number>.json` | The manifest of a revision: the files of the project, each with its path, size, and hash. Written once, and only if there is none |
| `v1/projects/<id>/files/<hash>` | What is in a file, under its SHA-256 in hexadecimal. Written once |

`<id>` is the ID as a UUID in lower case, and `<number>` has twelve digits, so that a list is in
order. A server can be told a prefix to put before all of this. On the local disk, until step 7 of
the architecture, there are no revisions yet: `v1/projects/<id>/` is the directory of the project
itself, as KiCad would have it.

Why it is like this:

- **Names and folders are only in the catalog.** Renaming and moving write nothing here, and no key
  has text that a user chose. So keys are short, and no two of them differ only in case or in the
  encoding of a letter.
- **Paths of files are only in manifests,** from the directory of the project, as in the protocol.
  None leads out of it. The project file is the one `.kicad_pro` at the top.
- **Erasing is deleting one prefix.** IDs are never used again, so nothing new can appear under it
  later.
- **Files are not shared between projects,** even if they are the same. Otherwise, erasing would
  have to count who else uses a file. And whether an upload was already there would tell that
  somebody else has the same file.
- **The trash is in the catalog.** Contents of deleted projects stay where they are.
- **Two servers cannot both make a revision.** The manifest is only written if there is none with
  its number, and `current` only if it is still the one that was read.
- **A new project** gets its files, then its first manifest, then `current`, and then its row in the
  catalog. What a server leaves behind when it stops in between is under an ID that the catalog
  does not have, and can be removed after some time.

Unsaved changes are not here. They are on the server's disk, in a directory for each project ID.
`v1` is there so that another layout can be told from this one.

### The server with a catalog

`cva-server --catalog` serves the projects of a catalog. It needs the feature `catalog` when it is
built, or `dsql` for Aurora DSQL, so that the desktop application does not carry a database client.
The directory that it is started with then only has the files, in the layout above, and whatever
else is in it is not a project.

- **The list is the projects of the catalog** that are not in the trash, with the IDs that they have
  there. Each comes with the names of the folders that it is in, as its `path` in the
  [protocol](protocol.md#get-apiprojects). It is still one list of everything. It becomes that of one
  folder when permissions are checked.
- **A project is called what the catalog says,** not what its project file is called. Renaming and
  moving it change nothing in the storage.
- **The project file is the one in the directory itself.** A project in the catalog without one, or
  with several, is listed and cannot be opened.
- **No project uses the files of another.** `--share-files` is refused together with `--catalog`.
- **The catalog is asked for the list, and when a project is opened that is not open.** So an open
  project stays open while the database cannot be reached, and the database stays idle while
  people work. But a project that the command renames, or that is put in the trash, is as before
  until nobody has had it open for a while.
- **What the database says went wrong is not passed on** to viewers. It can have names of items, or
  say where the database is.
- **The server says that its IDs last,** in `projectIdsLast` of the
  [protocol](protocol.md#get-apisession). A server without a catalog forgets its IDs when it
  stops, so the page then looks for its project by its `path`. With a catalog, an ID is only gone
  when the project is, and what is at its path then is another project. So the page does not look
  there. It says that the project is gone, and asks again in case it comes back. An address that
  only says where a project is, and has no ID, still opens what is there.

`cva-admin import` copies the files first, and adds the project to the catalog then. If it stops in
between, or if the catalog refuses the project, such as for its name, the files are removed again or
are under an ID that the catalog does not have. If the database goes away just then, the catalog
can have the project although it did not say so. The command asks, and keeps the files unless the
answer is that there is no such project.

- **It copies through no links.** Those in the directory are left out. One that somebody puts in
  the place of a file or a directory while the command runs makes it fail, and does not get the
  files of another project copied.
- **The projects of the storage cannot be in the directory that is added.** The new project would
  have the files of every other one. So a project at the top of the directory that a server had so far has to be
  moved to a directory of its own first.
- **A directory for the ID that is there already is left alone,** and the command fails.

What is not done yet, besides what the later parts are for:

- **The command changes the catalog without telling the server.** That is fine as long as the
  server asks the catalog each time. Once it keeps grants in memory, it has to hear of such changes,
  or ask again after some time.
- **Nothing removes files that no project has.**
- **The list of projects is not from one moment.** The server asks for one folder after the other.
  A project that is moved meanwhile is listed once, with either path, or is missing until the list
  is asked for again.
- **The server keeps no log.** It does not pass on what the catalog said went wrong, so nobody can
  see it, not even whoever runs the server.
- **Aurora DSQL was not tried again** with the command and the server. Both only use what the
  [trial](#which-database) covered, and were tried with PostgreSQL 17.
- **The update of the tables to version 2 was tried with Aurora DSQL,** in January 2027, with a
  cluster in `us-west-2` and the tests of `cva-catalog-postgres`. It adds a column to two tables
  with `ADD COLUMN IF NOT EXISTS`, and does no harm there either when a statement is carried out
  a second time.
- **Users were tried with Aurora DSQL too,** at that time and in the same way: version 3 of the
  tables, two first requests of somebody new at the same time, and 500 groups of a user with 500
  others in their place, which is the most that one sign-in changes.

## 7. Where this is checked

The rules are in a crate of their own, `cva-access`, which only computes: from grants, principals,
and folders to actions. It has no network, no database, and no clock, and can be tested
thoroughly.

| Rule | Asks |
| --- | --- |
| `access` | What somebody can do with an item, from the grants on it and on the folders that it is in, and from the policy of a role that they have assumed. The answer also says which grants they can change ([rule 1](#rules-for-changing-grants)), and whether they are an Admin |
| `Grant::check` | Whether a grant can be made at all: not one for a [built-in group](#built-in-groups) with too much, and no bundle and nothing for projects that is for this folder only |
| `Access::can_replace` | Whether somebody can put a grant in the place of the one that the same people have ([rule 1](#rules-for-changing-grants)) |
| `has_admin` | Whether an item still has an Admin after a change ([rule 2](#rules-for-changing-grants)) |

The rules get an item with the folders that it is in, up to the root. If that does not end at the
root, or has something in a project, they allow nothing, whatever the grants are.

Somebody who asks is the principals that they are: the user, the groups in the token, and the
built-in groups that the server uses. If they have assumed the role
[SystemAdministrators](#systemadministrators), its policy comes with them. The tests have the
examples of this document. They also compare the rules with a much simpler and slower version,
which copies the grants down to each item as Windows does, for some thousand random trees of
folders, grants, and people. Nothing calls the rules yet but the
[command on the server](#the-command-on-the-server), for the grants that it makes.

In the server, `Projects::open` only accepts a value that the check returns. Then forgetting the
check is an error at compile time, not a hole.

| Request | Needs |
| --- | --- |
| The page, `/api/session` | Nothing, if the server uses the group Everyone. Otherwise, being signed in |
| `/api/projects` | Shows what the user can see. Becomes a listing of one folder, and what is shared with the user |
| `/api/project`, `/api/scene`, `/api/live` | `project:View` |
| `/api/item` | `project:View`. Today, it only works where projects can be edited |
| `/api/symbols`, `/api/preview` | `project:Edit` |
| Commands `edit`, `annotate`, `undo`, `redo`, `save` | `project:Edit` |
| Command `discard` | `project:Edit`, and `project:DiscardChanges` if others have unsaved changes |

- **Check before opening.** Loading a project takes time and memory. Otherwise, somebody without
  access can use up the 64 places for open projects, and can tell from the time whether a project
  exists.
- **Check each command when it is carried out,** not only when it arrives or when the connection
  opens.
- **Tell open connections.** When a grant changes, the server checks them again. It closes those
  that have lost `project:View`, and tells the others what they can do now.
- **401 means "sign in", and nothing else.** It is the answer to somebody who is not signed in, both
  for "no" and for "not there". Whoever is signed in gets 404 for both, with "There is no such
  project, or you do not have access. You are signed in as …". Somebody with the wrong account would
  otherwise be sent to the login server and back forever.
- **Tie authors to users.** An `author` belongs to whoever used it first. Others cannot undo with
  it.
- **Know who made unsaved changes.** One person's save has everybody's changes. The history has to
  name all of them, not just whoever saved. So the recovery store has to keep that as well.
- **Requests that change something** outside of the WebSocket, such as sharing, need a check of
  `Origin`, as the WebSocket has one. So far, all others only read.
- **The role SystemAdministrators belongs to a connection,** and is only kept in memory. It ends
  when the connection closes or the server starts again.
- **Limits for each user** on connections and open projects, so that one cannot shut out the others.
  Nginx can only count addresses, and a whole company can have the same.

The [protocol](protocol.md) changes in ways that old viewers cannot handle, so its version goes up:

- `project` is an opaque ID instead of a path, and file names are relative to the project.
- Permissions are those of a project, not of the session, and can change while it is open.
- There is a request to renew a connection, one to assume the role SystemAdministrators, and
  messages for "sign in again" and "no longer allowed". _Done in version 5,_ except for the role:
  before, the server could only drop the connection, and the viewer would have tried again
  forever.

**Embedding.** A viewer inside another site's page gets no session, as such pages could trick users
into clicking something. So `cookie-samesite` in oauth2-proxy is `lax`. What is embedded is seen as
Everyone sees it, or is a published copy.

## 8. Where the server runs

### Shared mode

This is a server with sign-in, for several users. It only runs on Linux, and refuses to start on
anything else. There are two reasons:

- **Two spellings of a path must not be the same file.** They are on macOS and Windows, as they are
  usually set up.
- **The storage protects less on Windows.** There, it does not notice if another directory takes the
  place of its own, does not make sure that new names stay if the computer stops, and does not keep
  other users of the computer from reading unsaved changes.

**Linux alone is not enough.** Network drives, disks from Windows, ext4 with case folding, and
directories that Docker Desktop shares from macOS or Windows can ignore case there as well. So when
the server starts, it makes a file in its directory, looks for it in another case, and refuses to
run if it finds it. This only says something about that one directory, since each can be different.
That is enough until contents are in S3, which tells upper from lower case.

_Done:_ a server that is started with `--issuer` is in shared mode. It needs `--catalog`, which
keeps who has signed in, and a directory that it can make that file in.

On Windows or macOS, shared mode can run in a container or a virtual machine with Linux, with its
directory inside. That is also how to develop it there.

**Some projects need a correction.** One from Windows or macOS can ask for `Child.kicad_sch` when
the file is `child.kicad_sch`. That works there, but not on Linux, which is also so for KiCad. The
error should name the file that only differs in case.

### Symbolic links

They have been a way out of a directory in too many programs. So the storage treats them as if they
were not there, in every mode and on every system:

- Lists leave them out, and opening one gives the same error as if there was nothing. This includes
  links that stay in the same project, and junctions on Windows.
- It is so for each step of a path, not only for the last.
- Nothing is read or written through one. It is not enough to look first and open the file then, as
  somebody could put a link there in between. Opening has to refuse links itself.

Only the directory that the server is started with can be reached through links, and that of
`--symbols`. Whoever runs the server has chosen them. Links to single libraries in the latter are
left out as well, but the server only looks for them before it opens the file. So nobody else should
be able to change that directory.

This is built, but was not tried on Windows. There, directories on network drives are refused for
now, as the library that opens files (`cap-std`) cannot handle them.

Projects that relied on links to something in the server's directory now miss files, as if those had
been deleted.

### Desktop and local use

There is no proxy, no sign-in, and no catalog. The desktop application uses the permissions of the
file system. Two things to be careful about:

- **"Off" has to be said, and not be what happens without configuration.** A shared server whose
  configuration is missing must not let everybody in. So there is an explicit choice between sign-in
  and none, and without sign-in the server refuses addresses that others can reach, unless it is
  told otherwise. _Done:_ with `--listen` for an address of more than its own computer, or with
  `--host`, the server only starts if it is also told `--no-sign-in` or how users sign in
  (`--issuer`).
- **File system permissions only protect the files.** The desktop application's server reads them as
  the user who runs it, and hands them to whatever program connects. On a computer with several
  users, the others can do that too. So the secret that the page needs, now in step 8, has to be
  there when the desktop application is first given to people.

#### Project IDs without a catalog

The server gives a project a random ID when it first lists it, and only keeps it in memory, until
the server stops. So the protocol is the same as in shared mode. Only what the storage lists gets
an ID, with the path as the storage spells it. Then two spellings are one project on macOS and
Windows too. _Done._

A page that has a project open when the server is started again asks for the list, and goes on with
the ID of the project at the same path. So the address of a page also says where the project is,
as long as the server tells.

**Unsaved changes have to outlast the server,** and the ID does not. After a restart, only the path
says which project they may belong to. But they are kept with the versions of the files that they
were made to, which shows whether these are still the same:

| The files on the disk | What happens |
| --- | --- |
| Are as they were when the changes were made | The changes are back, as today |
| Are others by now, or another project's | The changes are set aside, and the user is asked whether to restore or discard them. Today, they are applied at once, as a conflict |

So a new project at the path of an old one does not open with changes that were made to the old one,
and nothing is lost if it is the same project after all. _Done,_ with these details:

- It is so each time that a project is opened, not only after a restart. The ID lasts as long as the
  server runs, but another project can be at the same path by then all the same.
- A file that is stored exactly as it would be saved is not another one. The server saved it, and
  stopped before it took note of that.
- While changes are set aside, the project is shown as it is stored, and nobody can edit it.
  Whoever can edit can answer, for everybody.
- Restored changes are conflicts for the files that are others, so that saving them still asks
  before it overwrites anything. Until they are saved, they are set aside again the next time that
  the project is opened.

**The same goes for a project that disappears and comes back** while the server runs. That it is
gone does not end its ID, and discards nothing: a checkout with Git or a disk that was unplugged
looks the same as a deleted project.

If somebody puts an exact copy of the old project at its path, it still gets the changes. That does
no harm, as they fit it.

An ID in a file in the project was the other possibility. It would be copied along with the project,
and end up in Git.

## 9. Order of work

Each part is useful on its own and can be a pull request of its own, or several.

1. **Keep projects apart.** _Done:_ files and libraries outside of
   [a project's own directory](#a-projects-own-directory) are refused, and
   [symbolic links](#symbolic-links), which could lead there, are left out. Projects that share
   sheets with others on purpose need `--share-files`, and say so without it.
2. **Project IDs and the catalog,** with folders, and the new protocol version. It starts with a
   trial of the tables and queries on Aurora DSQL, before anything depends on them. Contents stay on
   the local disk for now, but the layout for S3 is decided here, by project ID. The command on the
   server starts here, with the first grant. So do
   [project IDs without a catalog](#project-ids-without-a-catalog). _Done:_ the tables and
   queries are in `cva-catalog-postgres`, behind the interface in `cva-catalog`, and their tests
   pass with PostgreSQL 17 and with [Aurora DSQL](#which-database). The protocol was at version 3
   then: projects are known by IDs, which a server without a catalog keeps in memory, and files by
   their paths from the project. Unsaved changes are set aside when the files are others by now.
   [The layout of the storage](#the-layout-of-the-storage) is decided, and is how
   [a server with a catalog](#the-server-with-a-catalog) keeps projects on its disk.
   [The command](#the-command-on-the-server) makes the tables, adds folders and projects, and
   makes grants. Nobody signs in yet, so no grant is looked at.
3. **`cva-access`,** the rules on their own, with tests that compare them with a much simpler and
   slower version for many random folders and grants. _Done:_ see
   [where this is checked](#7-where-this-is-checked). The server does not ask them yet. The words
   changed once more after this: permissions and roles became
   [actions and bundles](#5-what-somebody-can-do), and Administrators became the role
   [SystemAdministrators](#systemadministrators), with a policy.
4. **Signing in:** the containers, their configuration, checking tokens, users, and renewing
   connections. The configuration is tested with a real Nginx and oauth2-proxy, and a stand-in for
   the login server. From here on, there is a [shared mode](#shared-mode), which refuses to run where
   it should not. _Started:_ [checking tokens](#what-is-left-for-our-server) is in `cva-identity`,
   with tests that sign tokens of their own. [Users are in the catalog](#the-tables), and
   [the command](#the-command-on-the-server) shows and blocks them.
   [The server](#what-is-left-for-our-server) has its configuration, fetches the keys, tells who
   sent each request, keeps them in the catalog, and only runs shared where it should.
   [Connections have to be renewed](#what-is-left-for-our-server), and end with their sessions. The
   page renews them, and stops when somebody may no longer use the server.
   [The page sends whoever is not signed in to the proxy](#how-it-goes), and somebody whose
   session ended signs in with another window and goes on.
   [The containers](#the-containers) are in `deploy`, and their test uses the server in a browser
   through a real Nginx and a real oauth2-proxy. _Done,_ but for what
   [signing in](#3-signing-in) says is not built yet.
5. **Checking permissions** everywhere, including open connections, authors, and limits. A server
   should not be shared before this is done.
6. **Sharing** in the page: grants, invitations, both switches, moving, and "shared with me". And
   assuming the role SystemAdministrators. Until then, the command on the server does it.
7. **Inactive users:** the report, disabling, and removing. When somebody last signed in is kept
   from part 4 on, or everybody would look new when this comes.

With **step 7** of the architecture (S3): earlier versions, deleting and restoring, erasing, and safe
discarding. With **step 9**: `project:Comment`. Until then, the page must not offer them. Editors
can delete because it can be undone, which needs the trash.

How to know that it works: for every request and command, a test with each bundle and without any,
which fails if a new request is not in the table. And tests that take access away while somebody is
connected.

## 10. Open questions

Only one is left: how can somebody assume the role SystemAdministrators with Google, which is to be
one of the main login servers? This has to be answered before part 6.

### Google

Signing in with Google works like any other, but some things that the plan relies on are missing,
going by its documentation. Only the first is open.

**It cannot be asked to check a user again.** So nobody could assume the role. We may need a
second factor of our own for this. The possibilities so far:

| | For | Against |
| --- | --- | --- |
| Passkeys in our server | Works with every login server. There is a crate, `webauthn-rs`, with a license that we can use | We have to store them, and handle lost ones |
| Codes from an app in our server | The same, and simpler | Can be phished, and we have to store secrets |
| Keycloak or similar between Google and us | Nothing to build | One more program to run, with more memory than the rest |
| No SystemAdministrators with Google | Nothing to build | Only the command on the server can help |

Whatever we build must not be set up from an ordinary session. Otherwise, whoever has stolen one
adds a passkey of their own, and can assume the role. The first one could need a code from the
command on the server.

**Its token does not say which groups a user is in.** oauth2-proxy can ask Google Workspace, and
send them in a [header of their own](#groups-from-the-proxy). That it gets the groups from Google is
from its documentation, and still has to be tried. In Google, a group is known by its address, which
can be given to another group later.

**Everybody in the world can have a Google account.** There are two cases:

- **A server for one company.** The application is set to _Internal_ in Google Cloud. Then Google
  only lets in members of that organization, and we need no list. But nobody else can sign in
  either, such as a customer or a contractor. They only see what is shared with Everyone.
- **A server for people from anywhere.** The application is _External_, and
  [who can use the server](#who-can-use-the-server) decides.

**A verified address is not always proof.** Google says that it only vouches for addresses at
`gmail.com`, and for those of accounts with the claim `hd`. Others were checked once, and may belong
to somebody else by now. So an invitation to such an address needs another way, such as a link that
is sent to it.

**What was tried:** Nginx, oauth2-proxy 7.15.6, and our server together, on one computer, with a
stand-in for the login server and without HTTPS. Also the tables, the queries for inheritance, and
the changes at the same time, with PostgreSQL 17 and with Aurora DSQL. And Apache 2.4.67 with
WebSockets, without its module for signing in. **What was not:** a real login server, the other
proxies, Cognito, and Keycloak.

**Not covered here:** accounts for programs, such as a build server that exports files. They can
send a token of their own, but the proxy has to let it through. They would need a last use instead
of a last sign-in, or they would all become inactive. Also not covered are taking projects offline,
which puts a copy beyond our reach for good, and quotas on storage.

## 11. Holes that were found

The first sketch had View, Comment, Editor, and Admin for projects, and List, CreateProject,
CreateSubfolder, Delete, and Admin for folders. This is what was missing, and what became of it.

| Hole | Answer |
| --- | --- |
| What do grants on a folder mean for what is in it? | They apply to everything below, unless the grant or the item says otherwise |
| With inheritance everywhere, the top needs rules of its own, and nothing in a shared folder can be private | Two switches, as in Windows. The root is an ordinary folder |
| Whoever switches inheritance off can shut out everybody, also themselves | They stay Admin. Nothing can lose its last Admin. SystemAdministrators can help |
| Two folders can be moved into each other at the same time | Every move writes to the same row |
| Deleting and history need versions, which local disks do not have | They come with S3 |
| Something can be created in a folder while it is being deleted | Both write to the row of the folder |
| Users are typed as addresses, but addresses are given to others | Invitations, tied at the first sign-in |
| A path can have two spellings, or lead through a link | Shared mode needs Linux and a directory that tells upper from lower case. Links are treated as if they were not there |
| A new project at the path of an old one would get its permissions and unsaved changes | Both are kept by the ID of the project. Without a catalog, the user is [asked](#project-ids-without-a-catalog) |
| The same group has different names in different places | The issuer is part of a group |
| Everybody in the world may be able to sign in | They are let in, but see nothing without a grant. AuthenticatedUsers can be turned off |
| View included the whole history, and nothing was said about downloading | View includes both, [on purpose](#what-view-includes), and the page says so |
| Discarding destroys the changes of others, which are in no history | Stored first. Until then, needs `project:DiscardChanges` |
| Access that is taken away, while a connection is open | At once for grants. Connections have to be renewed for the rest |
| Creating without List still tells which names are taken | Creating includes `folder:List` |
| Nobody may be left to administer something | The last Admin cannot be removed. If they are gone, a SystemAdministrator |
| Those who administer the server would have all their power all the time | SystemAdministrators is a role that they assume, after signing in again, for one tab and 15 minutes |
| The request to sign in again can be removed from the address | The token has to say that they did |
| The last Admin may be an invitation or a group that nobody is in | They do not count as the last Admin |
| Whoever looks after the root could give themselves everything | Nobody can give more than they have |
| A session that ends looks like somebody who never signed in | A connection belongs to one user until it closes |
| Strangers can use up the server | Limits of their own |
| Users cannot be listed, so grants to those who have left stay forever | Whoever has not signed in for X days is disabled, and their grants are removed |
| Removing them can leave something without an Admin | It is at the top of a report for SystemAdministrators |
| A session that is renewed never ends | The proxy does not renew, and our server checks the time as well |
| Google does not send groups | The proxy does, with a secret |
| People from outside keep their account when a project ends | A SystemAdministrator can block them |
| Going to a login page loses unsent work | Another window |
| The wrong account is sent to the login server forever | 404 for "no access" once somebody is signed in, with the name of the account |
| Projects that can be opened but not found | Shared with me |
| Nobody can delete the comments of somebody who is gone | Whoever has `project:DeleteComments` can |
| Moving changes who has access | If the item inherits, it takes an Admin, and the action to create in the destination |
| Deleted projects in deleted folders | Tombstones |
| "Preserved" cannot mean forever | A command on the server can erase |
| The permission `admin` for folders and the role Admin for projects had the same name, and somebody could have one without the other | Actions with names that say what they are for, and one bundle Admin that has them all |
| Whoever could change grants could give anything of that kind | Each action that a grant gives has to be one that whoever makes it has |
| What those who administer the server can do was fixed | SystemAdministrators has a policy, which whoever runs the server can change |

Grants to users who were deleted cannot be used, as nobody can sign in as them. They still have to
be [removed](#inactive-users), or an audit will find them.

## 12. Sources

- Nginx: [`auth_request`](https://nginx.org/en/docs/http/ngx_http_auth_request_module.html), and [the
  OIDC module](https://nginx.org/en/docs/http/ngx_http_oidc_module.html), which is part of the commercial
  subscription.
- oauth2-proxy: [options](https://oauth2-proxy.github.io/oauth2-proxy/configuration/overview), and
  [sessions](https://oauth2-proxy.github.io/oauth2-proxy/configuration/session_storage).
- Apache: [WebSockets](https://httpd.apache.org/docs/2.4/mod/mod_proxy_wstunnel.html), and [the
  experimental option](https://httpd.apache.org/docs/trunk/mod/mod_proxy_wstunnel.html) in its
  development version.
- NIST: [SP 800-53, revision 5](https://csrc.nist.gov/pubs/sp/800/53/r5/upd1/final), AC-2(3) and AC-6(7), about
  inactive accounts and unneeded permissions.
- Dex: [the warning about SAML](https://dexidp.io/docs/connectors/saml/).
- [OpenID Connect Core 1.0](https://openid.net/specs/openid-connect-core-1_0.html), section 5.7: which
  claims identify a user. Sections 2 and 3.1.2.1: asking users to sign in again, and `auth_time`.
- Signing in again: [RFC 9470](https://www.rfc-editor.org/rfc/rfc9470.html), which describes the same for APIs,
  [oauth2-proxy](https://oauth2-proxy.github.io/oauth2-proxy/configuration/alpha-config),
  Entra ([`prompt`](https://learn.microsoft.com/en-us/entra/identity-platform/v2-protocols-oidc),
  [`auth_time`](https://learn.microsoft.com/en-us/entra/identity-platform/optional-claims-reference)),
  [Keycloak](https://www.keycloak.org/docs/latest/server_admin/index.html),
  [Cognito](https://docs.aws.amazon.com/cognito/latest/developerguide/authorization-endpoint.html),
  [Okta](https://developer.okta.com/docs/guides/step-up-authentication/main/), and
  [Google](https://developers.google.com/identity/openid-connect/openid-connect).
- Google: [Internal and External](https://support.google.com/cloud/answer/15549945),
  [which addresses it vouches for](https://developers.google.com/identity/gsi/web/guides/verify-google-id-token), and
  [groups in oauth2-proxy](https://oauth2-proxy.github.io/oauth2-proxy/configuration/providers/google).
- Microsoft: [claims in ID tokens](https://learn.microsoft.com/en-us/entra/identity-platform/id-token-claims-reference),
  [groups in tokens and their limits](https://learn.microsoft.com/en-us/security/zero-trust/develop/configure-tokens-group-claims-app-roles),
  and [why not to rely on `email`](https://www.microsoft.com/en-us/msrc/blog/2023/06/potential-risk-of-privilege-escalation-in-azure-ad-applications/).
- Aurora DSQL: [prices](https://aws.amazon.com/rds/aurora/dsql/pricing/),
  [differences from PostgreSQL](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/working-with-postgresql-compatibility-unsupported-features.html),
  [limits](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/CHAP_quotas.html),
  [transactions](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/working-with-concurrency-control.html),
  [foreign keys](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/working-with-foreign-key-constraints.html),
  [changes to tables](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/alter-table-syntax-support.html),
  and [the crate for `sqlx`](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/SECTION_program-with-dsql-connector-for-rust-sqlx.html).
- Other prices: [Amazon's price lists](https://docs.aws.amazon.com/awsaccountbilling/latest/aboutv2/price-changes.html),
  and [Cognito](https://aws.amazon.com/cognito/pricing/).
- [Aurora Serverless, and when it pauses](https://docs.aws.amazon.com/AmazonRDS/latest/AuroraUserGuide/aurora-serverless-v2-auto-pause.html).
- DynamoDB Local: [what it is for](https://docs.aws.amazon.com/amazondynamodb/latest/developerguide/DynamoDBLocal.UsageNotes.html),
  and [its license](https://aws.amazon.com/dynamodb/dynamodblocallicense/).
- [Memory that Keycloak needs](https://www.keycloak.org/high-availability/multi-cluster/concepts-memory-and-cpu-sizing).
- Windows: [inheritance of access control entries](https://learn.microsoft.com/en-us/windows/win32/secauthz/ace-inheritance-rules),
  and [`SE_DACL_PROTECTED`](https://learn.microsoft.com/en-us/windows/win32/secauthz/security-descriptor-control),
  which switches it off for an item. Also [owners](https://learn.microsoft.com/en-us/windows/win32/secauthz/owner-of-a-new-object),
  and [taking ownership](https://learn.microsoft.com/en-us/windows/security/threat-protection/security-policy-settings/take-ownership-of-files-or-other-objects).
- SharePoint: [inheritance of permissions](https://learn.microsoft.com/en-us/sharepoint/what-is-permissions-inheritance).
- AWS IAM: [how policies are evaluated](https://docs.aws.amazon.com/IAM/latest/UserGuide/reference_policies_evaluation-logic.html),
  [managed policies](https://docs.aws.amazon.com/IAM/latest/UserGuide/access_policies_managed-vs-inline.html),
  and [roles](https://docs.aws.amazon.com/IAM/latest/UserGuide/id_roles.html).
- S3: [conditional writes](https://docs.aws.amazon.com/AmazonS3/latest/userguide/conditional-writes.html).
