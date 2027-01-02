/** What a window for signing in ends on: it tells the page that opened it, and closes. */

import { tellSignedIn } from "./sign-in.ts";

tellSignedIn();
// Browsers only let a window close itself that a page opened. Otherwise, what it says stays.
window.close();
