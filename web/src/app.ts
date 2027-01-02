/** The page: a list of projects, or one of them. */

import {
  GONE_PROJECT,
  ProjectClient,
  ServerError,
  fetchProjects,
  messageOf,
  randomId,
} from "./client.ts";
import { AnnotateDialog, LabelDialog, SymbolChooser } from "./dialogs.ts";
import { button, element } from "./dom.ts";
import { Editor } from "./editor.ts";
import type { Placeable } from "./place.ts";
import { Properties } from "./properties.ts";
import type { Command, DrawingInfo, Edit, ProjectInfo, SheetInfo, Turn } from "./protocol.ts";
import type { Layer, Scene } from "./scene.ts";
import {
  goToSignIn,
  onSignedIn,
  openSignInWindow,
  signInAddress,
  signInWorked,
} from "./sign-in.ts";
import { DARK, LIGHT, Viewer } from "./viewer.ts";

const TITLE = "Cirtoverria";

/**
 * The address of the project with this ID, or of one of its drawings. `at` is where the server
 * said that the project is, if it did. A server without a catalog gives projects new IDs each time
 * that it starts, and the address is still good then.
 */
function address(project: string, at: string | null, drawing?: string): string {
  const parameters = new URLSearchParams({ project });
  if (at !== null) parameters.set("at", at);
  if (drawing !== undefined) parameters.set("drawing", drawing);
  return `?${parameters}`;
}

/**
 * An ID for what the user does to a project in this tab. It stays when the page is loaded again, so
 * that they can still undo what they did before.
 */
function authorOf(project: string): string {
  const key = `author ${project}`;
  try {
    const known = sessionStorage.getItem(key);
    if (known !== null) return known;
    const author = randomId();
    sessionStorage.setItem(key, author);
    return author;
  } catch {
    // The user can forbid pages to store anything.
    return randomId();
  }
}

async function showProjects() {
  document.title = TITLE;
  const main = element("main", { className: "projects" }, element("h1", {}, "Projects"));
  document.body.replaceChildren(main);
  try {
    const { projects } = await fetchProjects();
    const items = projects.map(({ id, name, path }) => {
      const link = element("a", { href: address(id, path) }, name, element("small", {}, path));
      return element("li", {}, link);
    });
    signInWorked();
    main.append(
      items.length > 0
        ? element("ul", {}, ...items)
        : element("p", {}, "There are no KiCad projects in this directory."),
    );
  } catch (error) {
    if (error instanceof ServerError && error.status === 401) {
      // Whoever is not signed in goes there with the whole page, and comes back to it.
      const went = goToSignIn();
      if (went === "gone") return;
      const link = element("a", { href: signInAddress() }, "Sign in");
      main.append(element("p", { role: "alert" }, notSignedIn(went === "tried")), link);
      return;
    }
    const again = element("button", { onclick: () => void showProjects() }, "Try again");
    main.append(element("p", { role: "alert" }, messageOf(error)), again);
  }
}

/** What to say to somebody whom the server does not know, and who is not sent to sign in. */
function notSignedIn(hasTried: boolean): string {
  // Why they are back without a session is not known: they can also have turned back.
  const tried =
    " You were sent to sign in before, and the server still does not know who you are. If " +
    "signing in does not change that, whoever runs this server has to look at it.";
  return `You are not signed in.${hasTried ? tried : ""}`;
}

/** What to say to somebody whose session ended while the page was open. */
const SESSION_ENDED =
  "Your session has ended, and nothing is being saved. Sign in to go on: what you did is kept " +
  "until then.";

/** What to say if a window said that somebody signed in, and the server knows nothing of it. */
const STILL_UNKNOWN =
  "The server still does not know who you are. Sign in once more. If that does not change it, " +
  "whoever runs this server has to look at it.";

const NO_WINDOW =
  "The browser did not open a window to sign in with. Allow this page to open windows, and try " +
  "again.";

class ProjectPage {
  /** The ID of the project. */
  private project: string;
  /** Where the project is, if the address of the page says so. */
  private readonly at: string | null;
  /** Whether it is asking the server what the project is called by now. */
  private isLooking = false;
  private readonly client: ProjectClient;
  private readonly viewer: Viewer;
  private readonly editor: Editor;
  private permissions: readonly string[] = [];
  private isSaving = false;
  /** Whether somebody signs in with another window from here on, and the page stays. */
  private staysToSignIn = false;
  /** Whether a window said that somebody signed in, and the server has not answered since. */
  private heardSignIn = false;

  private info: ProjectInfo | null = null;
  /** The drawing that the user asked for, or `null` for whatever there is. */
  private chosen: string | null;
  /** The drawing to show: the one that was chosen, or the first. */
  private wanted: string | null = null;
  private scene: Scene | null = null;
  /** The drawing that the scene is of. It can arrive before the project lists it. */
  private sceneId: string | null = null;
  /** The drawing that is shown, once the project has said what it is. */
  private shown: DrawingInfo | null = null;
  /** The names of the layers that are not shown, for each kind of drawing. */
  private readonly hidden = { sheet: new Set<string>(), board: new Set<string>() };

  /** What the viewer is in. */
  private readonly drawing = element("div", { className: "drawing" });
  private readonly name = element("h1");
  private readonly connection = element("span", { className: "connection", role: "status" });
  private readonly connectionProblem = element("p", { hidden: true });
  private readonly signInButton = button("Sign in", "Sign in, in another window", () =>
    this.signIn(),
  );
  /** Why signing in did not work. It is said aloud, as it follows what the user did. */
  private readonly signInProblem = element("p", { hidden: true, role: "alert" });
  private readonly signInNotice = element(
    "div",
    { className: "sign-in", hidden: true },
    this.signInButton,
    this.signInProblem,
  );
  private readonly projectError = element("p", { hidden: true });
  /** Why something that the user did was not possible. */
  private readonly editProblem = element("p", { hidden: true, role: "alert" });
  private readonly conflictText = element("p");
  private readonly conflicts = element(
    "div",
    { className: "conflicts", hidden: true },
    this.conflictText,
    button("Overwrite", "Save, and lose what others changed in these files", () => {
      void this.save(this.info?.conflicts ?? []);
    }),
    button("Discard mine", "Lose all changes here that are not saved", () => this.discard()),
  );
  /** A change that the user did not make, so it is said aloud. */
  private readonly setAsideText = element("p", { role: "status" });
  private readonly setAside = element(
    "div",
    { className: "set-aside", hidden: true },
    this.setAsideText,
    button("Restore", "Restore the changes that were set aside", () => void this.restore()),
    button("Discard", "Discard the changes that were set aside", () => this.discard("setAside")),
  );
  private readonly symbolButton = button("Symbol", "Place symbols (A)", () =>
    this.choose("symbol"),
  );
  private readonly labelButton = button("Label", "Place labels (L)", () => this.choose("label"));
  private readonly wireButton = button("Wire", "Draw wires (W)", () => {
    this.editor.mode = this.editor.mode === "wire" ? "select" : "wire";
    this.viewer.focus();
  });
  private readonly saveButton = button("Save", "Save the project (Ctrl+S)", () => void this.save());
  private readonly discardButton = button("Discard", "Lose all changes that are not saved", () =>
    this.discard(),
  );
  private readonly sheetTools = element(
    "span",
    { className: "tools", hidden: true },
    this.symbolButton,
    this.wireButton,
    this.labelButton,
    button("Turn", "Turn left (R), or right (Shift+R)", () => this.turn("left")),
    button("Mirror", "Swap left and right (X), or top and bottom (Y)", () => this.turn("sideways")),
    button("Delete", "Delete what is selected (Delete)", () => this.editor.deleteSelected()),
    button("Annotate", "Give symbols numbers", () => void this.annotate()),
  );
  private readonly projectTools = element(
    "span",
    { className: "tools", hidden: true },
    button("Undo", "Undo (Ctrl+Z)", () => void this.run({ type: "undo" })),
    button("Redo", "Do again (Ctrl+Shift+Z)", () => void this.run({ type: "redo" })),
    this.saveButton,
    this.discardButton,
  );
  private readonly properties = new Properties({
    load: (item) => (this.shown ? this.client.item(this.shown.id, item) : Promise.resolve(null)),
    edit: (edit) => this.runEdit(edit),
    problem: (error) => this.showEditProblem(messageOf(error)),
  });
  private readonly choosers = {
    symbol: new SymbolChooser({
      symbols: (search) => this.client.symbols(search),
      preview: (item) => this.client.preview(item),
    }),
    label: new LabelDialog(),
  };
  private readonly annotateDialog = new AnnotateDialog();
  private readonly problemCount = element("summary");
  private readonly problemList = element("ul");
  private readonly problems = element(
    "details",
    { hidden: true },
    this.problemCount,
    this.problemList,
  );
  private readonly sheets = element("ul", { ariaLabel: "Schematic" });
  private readonly boards = element("ul", { ariaLabel: "Board" });
  private readonly schematicPart = element(
    "section",
    { hidden: true },
    element("h2", {}, "Schematic"),
    this.sheets,
  );
  private readonly boardPart = element(
    "section",
    { hidden: true },
    element("h2", {}, "Board"),
    this.boards,
  );
  private readonly drawings = element(
    "nav",
    { className: "drawings", ariaLabel: "Drawings" },
    this.schematicPart,
    this.boardPart,
  );
  private readonly layerList = element("div");
  /** The layers in the list, as JSON. */
  private listedLayers = "";
  private readonly layers = element(
    "details",
    { className: "layers", hidden: true, open: !matchMedia("(max-width: 40rem)").matches },
    element("summary", {}, element("h2", {}, "Layers")),
    element(
      "div",
      { className: "all" },
      button("Show all", "Show all layers", () => this.showLayers(true)),
      button("Hide all", "Hide all layers", () => this.showLayers(false)),
    ),
    this.layerList,
  );
  private readonly message = element("div", { className: "message", role: "status" });

  constructor(project: string, at: string | null, chosen: string | null) {
    this.project = project;
    this.at = at;
    this.chosen = chosen;
    const page = element(
      "div",
      { className: "project" },
      element(
        "header",
        {},
        element("a", { href: "?" }, "Projects"),
        this.name,
        this.connection,
        this.sheetTools,
        this.projectTools,
        element(
          "span",
          { className: "tools" },
          button("−", "Zoom out", () => this.viewer.zoom(1 / 1.25)),
          button("+", "Zoom in", () => this.viewer.zoom(1.25)),
          button("Fit", "Show all of the drawing", () => this.viewer.fit()),
        ),
      ),
      element(
        "div",
        { className: "notices" },
        this.connectionProblem,
        this.signInNotice,
        this.projectError,
        this.setAside,
        this.conflicts,
        this.editProblem,
        this.problems,
      ),
      element("aside", {}, this.drawings, this.layers, this.properties.element),
      element("main", {}, this.drawing, this.message),
    );
    document.body.replaceChildren(page);
    this.say("Opening the project…");

    this.drawings.addEventListener("click", (event) => this.onLinkClick(event));
    addEventListener("popstate", () => {
      const parameters = new URLSearchParams(location.search);
      if (parameters.get("project") !== this.project) location.reload();
      else this.select(parameters.get("drawing"));
    });

    this.viewer = new Viewer(this.drawing);
    this.editor = new Editor({
      edit: (edit) => this.runEdit(edit),
      overlays: (overlays) => this.viewer.setOverlays(overlays),
      selection: (ids) => this.properties.select(ids),
      mode: () => this.showMode(),
      choose: (type) => void this.choose(type),
      preview: (item) => this.client.preview(item),
    });
    addEventListener("keydown", (event) => this.onKey(event));
    const events = {
      permissions: (permissions: readonly string[]) => {
        // Only somebody whom the server knows is told this.
        signInWorked();
        this.hideSignIn();
        this.permissions = permissions;
      },
      project: (info: ProjectInfo) => this.onProject(info),
      drawing: (id: string, scene: Scene | null) => this.onDrawing(id, scene),
      connection: (isLive: boolean, problem: string | null) => {
        // Whatever is wrong now, it is not that somebody has to sign in.
        if (problem !== null) this.hideSignIn();
        this.onConnection(isLive, problem);
      },
      drawingProblem: (id: string, problem: string) => {
        if (id === this.wanted) this.say(problem, () => this.client.retry());
      },
      unknown: (idsLast: boolean) => void this.findAgain(idsLast),
      signedOut: (hadSession: boolean) => this.onSignedOut(hadSession),
      ended: (problem: string) => {
        this.hideSignIn();
        this.onConnection(false, problem, "Not allowed");
      },
    };
    // Every window hears this, also those that wait for nothing.
    onSignedIn(() => this.onSignedIn());
    // Where the project is stays the same when the server gives it another ID.
    this.client = new ProjectClient(project, events, authorOf(at ?? project));
  }

  /**
   * Looks for the project where it was, and goes on with the ID that it has there now. A server
   * without a catalog has given it another one if it was started again.
   *
   * Where IDs last, a project that the page had by its ID is gone, and what is where it was is
   * another one. So nothing is looked for then. Only an address without an ID asks for whatever
   * is there.
   */
  private async findAgain(idsLast: boolean) {
    const hadId = this.project !== "";
    if (this.at === null || this.isLooking || (idsLast && hadId)) return;
    this.isLooking = true;
    try {
      const list = await fetchProjects();
      // The server that has this list can be another one than the one that did not know the ID.
      if (list.idsLast && hadId) return;
      const found = list.projects.find(({ path }) => path === this.at);
      if (!found || found.id === this.project) return;
      this.project = found.id;
      history.replaceState(null, "", address(found.id, this.at, this.chosen ?? undefined));
      this.client.moveTo(found.id);
    } catch {
      // The client asks again soon, and says what is wrong until then.
    } finally {
      this.isLooking = false;
    }
  }

  /** Has the server do something, and tells the user if it refuses. Gives whether it did it. */
  private async run(command: Command): Promise<boolean> {
    try {
      await this.client.run(command);
      this.showEditProblem(null);
      void this.properties.refresh();
      return true;
    } catch (error) {
      this.showEditProblem(messageOf(error));
      return false;
    }
  }

  /** Changes the sheet that is shown. Fails if the server refuses. */
  private async runEdit(edit: Edit) {
    const drawing = this.shown?.id;
    if (drawing === undefined || !(await this.run({ type: "edit", drawing, edit }))) {
      throw new Error("The sheet was not changed.");
    }
  }

  /** Asks what to place, and then places it wherever the user clicks. */
  private async choose(type: Placeable["type"]) {
    const item = await this.choosers[type].ask();
    // Somebody else can have deleted the sheet since.
    if (item && !this.sheetTools.hidden) this.editor.place(item);
    this.viewer.focus();
  }

  private turn(turn: Turn) {
    this.editor.turn(turn);
    this.viewer.focus();
  }

  private async annotate() {
    const answer = await this.annotateDialog.ask();
    this.viewer.focus();
    if (!answer) return;
    const drawing = answer.isOnlyHere ? (this.shown?.id ?? null) : null;
    await this.run({ type: "annotate", drawing, reset: answer.reset });
  }

  private showMode() {
    const { mode, placed } = this.editor;
    const show = (button: HTMLButtonElement, isOn: boolean) =>
      button.setAttribute("aria-pressed", String(isOn));
    show(this.wireButton, mode === "wire");
    show(this.symbolButton, placed === "symbol");
    show(this.labelButton, placed === "label");
  }

  private showEditProblem(problem: string | null) {
    this.editProblem.hidden = problem === null;
    this.editProblem.textContent = problem && `That did not work: ${problem}.`;
  }

  private async save(overwrite: readonly string[] = []) {
    if (this.isSaving) return;
    this.isSaving = true;
    this.showSaving();
    // What the user is still writing in a field is only sent when they leave it.
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
    await this.run({ type: "save", overwrite });
    this.isSaving = false;
    this.showSaving();
  }

  /** Asks, and then loses the changes that are not saved, or those that are set aside. */
  private discard(which: "unsaved" | "setAside" = "unsaved") {
    const count = this.info?.[which].length ?? 0;
    const files = count === 1 ? "one file" : `${count} files`;
    const what = which === "unsaved" ? "are not saved" : "were set aside";
    const question = `Lose the changes to ${files} that ${what}, whoever made them?`;
    if (count > 0 && confirm(question)) void this.finish({ type: "discard" });
  }

  private restore() {
    return this.finish({ type: "restore" });
  }

  /** Does what a button in a notice is for. The button is gone then, and the focus with it. */
  private async finish(command: Command) {
    const hadFocus = this.setAside.contains(document.activeElement);
    if ((await this.run(command)) && hadFocus) this.viewer.focus();
  }

  private showSaving() {
    const { unsaved = [], conflicts = [], setAside = [] } = this.info ?? {};
    this.projectTools.hidden = !this.permissions.includes("edit");
    this.saveButton.textContent = this.isSaving ? "Saving…" : "Save";
    this.saveButton.disabled = this.isSaving || unsaved.length === 0;
    this.discardButton.disabled = this.isSaving || unsaved.length === 0;
    this.saveButton.classList.toggle("unsaved", unsaved.length > 0);
    this.conflicts.hidden = conflicts.length === 0;
    this.setAside.hidden = setAside.length === 0;
    const text =
      setAside.length === 0
        ? ""
        : `Changes to ${setAside.join(", ")} were not saved when this project was last open. ` +
          "The files are others by now, so the changes are set aside and not shown. " +
          "Nothing can be edited until they are restored or discarded.";
    // Writing the same again would have it said again.
    if (this.setAsideText.textContent !== text) this.setAsideText.textContent = text;
    this.conflictText.textContent =
      `Somebody else has changed ${conflicts.join(", ")}, for example with KiCad. ` +
      "Your changes cannot be saved without losing theirs.";
  }

  /** Shortcuts that work wherever the keyboard's focus is. */
  private onKey(event: KeyboardEvent) {
    if (!(event.ctrlKey || event.metaKey) || event.altKey || this.projectTools.hidden) return;
    const key = event.key.toLowerCase();
    // The browser undoes what is written in a field.
    const isWriting = (event.target as Element).matches("input:not([type=checkbox]), textarea");
    if (key === "s" && !event.shiftKey) {
      if (!this.saveButton.disabled || isWriting) void this.save();
    } else if (key === "z" && !isWriting) {
      void this.run({ type: event.shiftKey ? "redo" : "undo" });
    } else if (key === "y" && !isWriting) {
      void this.run({ type: "redo" });
    } else {
      return;
    }
    event.preventDefault();
  }

  /** Covers the drawing with a message, or shows the drawing. */
  private say(text: string | null, retry?: () => void) {
    this.message.hidden = text === null;
    this.message.replaceChildren(element("p", {}, text ?? ""));
    if (retry) this.message.append(element("button", { onclick: retry }, "Try again"));
  }

  /**
   * The server does not know who is asking. Somebody who opened the page like that goes to sign
   * in with all of it, and comes back to the same address. After that, the page stays, with what
   * the user did, and they sign in with another window.
   */
  private onSignedOut(hadSession: boolean) {
    // A page that stayed once stays, also if signing in with another window did not help.
    const went = hadSession || this.staysToSignIn ? null : goToSignIn();
    if (went === "gone") return;
    this.staysToSignIn = true;
    const problem = hadSession ? SESSION_ENDED : notSignedIn(went === "tried");
    this.onConnection(false, problem, "Not signed in");
    this.saySignInProblem(this.heardSignIn ? STILL_UNKNOWN : null);
    this.heardSignIn = false;
    this.signInNotice.hidden = false;
  }

  private signIn() {
    this.saySignInProblem(openSignInWindow() ? null : NO_WINDOW);
  }

  private saySignInProblem(problem: string | null) {
    this.signInProblem.hidden = problem === null;
    this.signInProblem.textContent = problem;
  }

  /**
   * A window says that somebody signed in. Whether that is so shows when the server is asked, and
   * the button stays until then.
   */
  private onSignedIn() {
    if (this.signInNotice.hidden) return;
    this.heardSignIn = true;
    this.client.signedIn();
  }

  /** The server knows who is asking, or something else is wrong. */
  private hideSignIn() {
    this.heardSignIn = false;
    if (this.signInNotice.hidden) return;
    const hadFocus = this.signInNotice.contains(document.activeElement);
    this.signInNotice.hidden = true;
    // The button is gone, and the focus must not be lost with it.
    if (hadFocus) this.viewer.focus();
  }

  /**
   * `ended` is what to say in place of the state if nothing is tried again: that is said aloud as
   * something else than a lost connection, which comes back by itself.
   */
  private onConnection(isLive: boolean, problem: string | null, ended: string | null = null) {
    // That the project is gone is not a connection that comes back by itself, so it is said
    // aloud as something else. Writing the same again would have it said again.
    const state = ended ?? (problem === GONE_PROJECT ? "No such project" : "Not connected");
    const text = isLive ? "Live" : problem ? state : "Connecting";
    if (this.connection.textContent !== text) this.connection.textContent = text;
    this.connection.classList.toggle("live", isLive);
    this.connectionProblem.hidden = problem === null;
    this.connectionProblem.textContent = problem && (ended ? problem : `${problem} Trying again.`);
    if (problem && !this.info) this.say("The project is not open.");
  }

  private onProject(info: ProjectInfo) {
    this.info = info;
    this.name.textContent = info.name;
    this.projectError.hidden = info.error === null;
    this.projectError.textContent =
      info.error &&
      `The project changed but could not be loaded, so this is from before: ${info.error}`;
    const count = info.problems.length;
    this.problems.hidden = count === 0;
    this.problemCount.textContent = count === 1 ? "1 problem" : `${count} problems`;
    this.problemList.replaceChildren(...info.problems.map((text) => element("li", {}, text)));
    this.showSaving();
    void this.properties.refresh();
    this.listDrawings(info.drawings);
    // Not another one just because it is the first now.
    this.show(this.chosen ?? this.find(this.wanted)?.id ?? null);
  }

  private find(id: string | null | undefined): DrawingInfo | undefined {
    return this.info?.drawings.find((drawing) => drawing.id === id);
  }

  private listDrawings(drawings: readonly DrawingInfo[]) {
    // Keep the keyboard where it is.
    const focused =
      document.activeElement?.closest<HTMLElement>("[data-drawing]")?.dataset["drawing"];
    const link = ({ id, name }: DrawingInfo, page?: string) => {
      const created = element("a", { href: address(this.project, this.at, id) });
      if (page !== undefined) created.append(element("span", { className: "page" }, page));
      created.append(element("span", { className: "name" }, name));
      created.dataset["drawing"] = id;
      return created;
    };

    const sheets = drawings.filter((drawing) => drawing.kind === "sheet");
    const children = Map.groupBy(sheets, (sheet) => sheet.parent);
    const entry = (sheet: SheetInfo): HTMLLIElement => {
      const inside = children.get(sheet.id);
      const list = inside ? [element("ul", {}, ...inside.map(entry))] : [];
      return element("li", {}, link(sheet, sheet.page), ...list);
    };
    this.sheets.replaceChildren(...(children.get(null) ?? []).map(entry));
    this.schematicPart.hidden = sheets.length === 0;

    const boards = drawings.filter((drawing) => drawing.kind === "board");
    this.boards.replaceChildren(...boards.map((board) => element("li", {}, link(board))));
    this.boardPart.hidden = boards.length === 0;
    for (const link of this.links()) {
      if (link.dataset["drawing"] === focused) link.focus({ preventScroll: true });
    }
  }

  private links(): NodeListOf<HTMLAnchorElement> {
    return this.drawings.querySelectorAll("a[data-drawing]");
  }

  private onLinkClick(event: MouseEvent) {
    const link = (event.target as Element).closest<HTMLAnchorElement>("a[data-drawing]");
    // The browser opens other tabs and windows itself.
    if (!link || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    const id = link.dataset["drawing"]!;
    if (id === this.chosen) return;
    // The first drawing may be shown already without being chosen.
    if (id === this.wanted) history.replaceState(null, "", link.href);
    else history.pushState(null, "", link.href);
    this.select(id);
  }

  private select(id: string | null) {
    this.chosen = id;
    this.show(id);
  }

  /** Shows a drawing, or the first one. */
  private show(id: string | null) {
    this.wanted = id ?? this.info?.drawings[0]?.id ?? null;
    const drawing = this.find(this.wanted);
    for (const link of this.links()) {
      if (link.dataset["drawing"] === this.wanted) link.setAttribute("aria-current", "page");
      else link.removeAttribute("aria-current");
    }
    document.title = [drawing?.name, this.info?.name, TITLE].filter(Boolean).join(" – ");
    if (this.wanted === null) {
      this.say("There is nothing to show in this project.");
    } else if (!drawing) {
      this.say("This drawing is not in the project.");
    } else {
      const isLoaded = this.sceneId === drawing.id;
      this.viewer.label = `${drawing.kind === "board" ? "Board" : "Schematic sheet"} ${drawing.name}`;
      this.say(isLoaded ? null : "Loading the drawing…");
      this.client.follow(drawing.id);
      // Its size may be another now, or it may not have been listed before.
      if (isLoaded) this.showScene();
    }
  }

  private onDrawing(id: string, scene: Scene | null) {
    this.scene = scene;
    this.sceneId = scene && id;
    this.showScene();
    // The user can have asked for one that does not exist, which the client does not know of.
    if (id !== this.wanted) return;
    if (!scene) this.say("This drawing is no longer in the project.");
    else if (this.shown) this.say(null);
  }

  /** Shows the scene if the project lists its drawing, as how to show it depends on what it is. */
  private showScene() {
    const before = this.shown;
    this.shown = this.find(this.sceneId) ?? null;
    const isEditable = this.shown?.kind === "sheet" && this.permissions.includes("edit");
    this.sheetTools.hidden = !isEditable;
    this.viewer.tool = isEditable ? this.editor : null;
    this.drawing.classList.toggle("editable", isEditable);
    if (this.shown && this.shown.id === before?.id) {
      this.viewer.update(this.picture());
    } else if (this.shown) {
      this.viewer.hideLayers(this.hiddenLayers());
      this.viewer.show(this.picture());
    }
    this.editor.show(isEditable ? this.scene : null, this.shown?.id !== before?.id);
    void this.properties.refresh();
    this.listLayers();
  }

  private picture() {
    const { scene, shown } = this;
    // The paper that a board says it is on is much larger than most boards, and of no use here.
    const isBoard = shown?.kind === "board";
    return (
      scene && {
        scene,
        size: isBoard ? null : (shown?.size ?? null),
        theme: isBoard ? DARK : LIGHT,
      }
    );
  }

  private hiddenLayers(): Set<string> {
    return this.hidden[this.shown?.kind ?? "sheet"];
  }

  /**
   * The layers that have something on them, the one in front first. Those with the same name are
   * one, as they are hidden together.
   */
  private usedLayers(): Layer[] {
    if (!this.scene || !this.shown) return [];
    const { layers, items } = this.scene;
    const used = new Set<number>();
    for (const { shapes } of items) for (const { layer } of shapes) used.add(layer);
    const names = new Map<string, Layer>();
    for (const index of used) names.set(layers[index]!.name, layers[index]!);
    return layers.filter((layer) => names.get(layer.name) === layer).reverse();
  }

  /** Shows or hides all layers. */
  private showLayers(areShown: boolean) {
    const hidden = this.hiddenLayers();
    hidden.clear();
    if (!areShown) for (const { name } of this.usedLayers()) hidden.add(name);
    this.viewer.hideLayers(hidden);
    for (const box of this.layerList.querySelectorAll("input")) box.checked = areShown;
  }

  private listLayers() {
    const layers = this.usedLayers();
    const hidden = this.hiddenLayers();
    // Changes mostly leave the layers as they are.
    const listed = JSON.stringify([this.shown?.kind, layers]);
    if (listed === this.listedLayers) return;
    this.listedLayers = listed;
    const entries = layers.map(({ name, color: [r, g, b, a] }) => {
      const box = element("input", { type: "checkbox", checked: !hidden.has(name) });
      box.addEventListener("change", () => {
        if (box.checked) hidden.delete(name);
        else hidden.add(name);
        this.viewer.hideLayers(hidden);
      });
      const color = element("span", { className: "color" });
      color.style.background = `rgb(${r} ${g} ${b} / ${a / 255})`;
      return element("label", {}, box, color, name);
    });
    this.layerList.replaceChildren(...entries);
    this.layers.hidden = entries.length === 0;
  }
}

const parameters = new URLSearchParams(location.search);
const [project, at] = [parameters.get("project"), parameters.get("at")];
if (project === null && at === null) {
  void showProjects();
} else {
  try {
    // An address can also only say where the project is. No project has an empty ID, so the page
    // then starts by looking for it there.
    new ProjectPage(project ?? "", at, parameters.get("drawing"));
  } catch (error) {
    // Such as when the browser has no WebGL2.
    const text = element("p", { role: "alert" }, messageOf(error));
    document.body.replaceChildren(element("main", { className: "projects" }, text));
  }
}
