/**
 * What a window for signing in ends on. If the server knows who is asking, it tells the pages of
 * this site that wait for that, and closes, unless they may not use the server. Anybody can open
 * this page, so it asks the server before it says anything.
 */

import { element } from "./dom.ts";
import { signInAddress, tellSignedIn } from "./sign-in.ts";

/** What the server says about who is asking, or why it does not. */
interface Answer {
  readonly user?: unknown;
  readonly error?: string;
}

function say(heading: string, text: string, link?: HTMLAnchorElement) {
  document.title = `${heading} - Cirtoverria`;
  const status = document.querySelector("[role=status]");
  document.querySelector("h1")?.replaceChildren(heading);
  status?.replaceChildren(text);
  if (link) status?.after(element("p", {}, link));
}

async function look() {
  const again = element("a", { href: location.href }, "Ask again");
  let response: Response;
  try {
    response = await fetch("/api/session");
  } catch {
    return say("Not known", "The server did not answer whether you are signed in.", again);
  }
  if (response.status === 401) {
    const link = element("a", { href: signInAddress(location.pathname) }, "Sign in");
    return say("You are not signed in", "The server does not know who you are.", link);
  }
  const session = (await response.json().catch(() => null)) as Answer | null;
  if (response.status === 403) {
    // The pages that wait are to ask the server too, and say the same.
    tellSignedIn();
    return say("Not allowed", session?.error ?? "You may not use this server.");
  }
  if (!response.ok || session === null) {
    return say("Not known", "The server did not say whether you are signed in.", again);
  }
  if (!session.user) {
    return say("Nobody signs in here", "This server does not ask who anybody is.");
  }
  say("You are signed in", "You can close this window, and go on where you were.");
  tellSignedIn();
  // Browsers only let a window close itself that a page opened. Otherwise, what it says stays.
  window.close();
}

void look();
