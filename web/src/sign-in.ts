/**
 * Sends somebody to sign in, and hears when they have.
 *
 * The server does not sign anybody in: a proxy in front of it does, and this goes by the addresses
 * of oauth2-proxy, as `docs/permissions.md` has it.
 */

/** Where the proxy starts to sign somebody in. It sends them to the address in `rd` after that. */
const START = "/oauth2/start";

/** What windows of the same site tell each other by. */
const CHANNEL = "cirtoverria sign-in";

/** What the page keeps while it is away to sign in. */
const TRIED = "sign-in tried";

/** Where to go to sign in, and come back to `back`, which is an address on this site. */
export function signInAddress(back = location.pathname + location.search): string {
  return `${START}?${new URLSearchParams({ rd: back })}`;
}

/**
 * Sends the page to sign in, and back to where it is. What happened instead, if it did not:
 * `"tried"` if it went before, and the server still does not know who is asking, so that going
 * again could go on forever. That says nothing about why: they can also have turned back.
 * `"cannot"` if the page cannot keep that it went, so that it could not tell.
 */
export function goToSignIn(): "gone" | "tried" | "cannot" {
  try {
    if (sessionStorage.getItem(TRIED) !== null) {
      // The next time is when the user asks for it.
      sessionStorage.removeItem(TRIED);
      return "tried";
    }
    sessionStorage.setItem(TRIED, "1");
  } catch {
    // The user can forbid pages to store anything.
    return "cannot";
  }
  // In place of this page, as it would only send whoever goes back to it there again.
  location.replace(signInAddress());
  return "gone";
}

/** The server knows who is asking, so the next time that it does not is a new one. */
export function signInWorked() {
  try {
    sessionStorage.removeItem(TRIED);
  } catch {
    // Then nothing was kept either.
  }
}

/**
 * Opens a small window to sign in with, which {@link tellSignedIn | says so} at the end. `false` if
 * the browser did not allow that. Browsers only do after a click.
 */
export function openSignInWindow(): boolean {
  const done = new URL("signed-in.html", location.href).pathname;
  const features = "popup,width=520,height=680";
  const opened = window.open(signInAddress(done), "cirtoverria-sign-in", features);
  // One that was open already does not come to the front by itself.
  opened?.focus();
  return opened !== null;
}

/**
 * Calls `heard` each time that a window of this site says that somebody signed in. Login pages
 * can cut the tie between a window and the one that opened it, so they do not tell each other
 * directly.
 */
export function onSignedIn(heard: () => void) {
  new BroadcastChannel(CHANNEL).onmessage = heard;
}

/** Tells the other windows of this site that somebody signed in. */
export function tellSignedIn() {
  const channel = new BroadcastChannel(CHANNEL);
  channel.postMessage("signed in");
  channel.close();
}
