/** The page: a list of projects, or one of them. */

import { ProjectClient, fetchProjects, messageOf } from "./client.ts";
import type { DrawingInfo, ProjectInfo, SheetInfo } from "./protocol.ts";
import type { Layer, Scene } from "./scene.ts";
import { DARK, LIGHT, Viewer } from "./viewer.ts";

const TITLE = "kanga-ecad";

type Child = Node | string;

/** Text goes in as text, whatever is in it. */
function element<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  properties: Partial<HTMLElementTagNameMap[K]> = {},
  ...children: Child[]
): HTMLElementTagNameMap[K] {
  const created = Object.assign(document.createElement(tag), properties);
  created.append(...children);
  return created;
}

function button(label: string, title: string, onclick: () => void): HTMLButtonElement {
  return element("button", { type: "button", title, ariaLabel: title, onclick }, label);
}

/** The address of a project, or of one of its drawings. */
function address(project: string, drawing?: string): string {
  const parameters = new URLSearchParams({ project });
  if (drawing !== undefined) parameters.set("drawing", drawing);
  return `?${parameters}`;
}

async function showProjects() {
  document.title = TITLE;
  const main = element("main", { className: "projects" }, element("h1", {}, "Projects"));
  document.body.replaceChildren(main);
  try {
    const projects = await fetchProjects();
    const items = projects.map(({ name, path }) => {
      const link = element("a", { href: address(path) }, name, element("small", {}, path));
      return element("li", {}, link);
    });
    main.append(
      items.length > 0
        ? element("ul", {}, ...items)
        : element("p", {}, "There are no KiCad projects in this directory."),
    );
  } catch (error) {
    const again = element("button", { onclick: () => void showProjects() }, "Try again");
    main.append(element("p", { role: "alert" }, messageOf(error)), again);
  }
}

class ProjectPage {
  private readonly project: string;
  private readonly client: ProjectClient;
  private readonly viewer: Viewer;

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

  private readonly name = element("h1");
  private readonly connection = element("span", { className: "connection", role: "status" });
  private readonly connectionProblem = element("p", { hidden: true });
  private readonly projectError = element("p", { hidden: true });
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

  constructor(project: string, chosen: string | null) {
    this.project = project;
    this.chosen = chosen;
    const drawing = element("div", { className: "drawing" });
    const page = element(
      "div",
      { className: "project" },
      element(
        "header",
        {},
        element("a", { href: "?" }, "Projects"),
        this.name,
        this.connection,
        button("−", "Zoom out", () => this.viewer.zoom(1 / 1.25)),
        button("+", "Zoom in", () => this.viewer.zoom(1.25)),
        button("Fit", "Show all of the drawing", () => this.viewer.fit()),
      ),
      element(
        "div",
        { className: "notices" },
        this.connectionProblem,
        this.projectError,
        this.problems,
      ),
      element("aside", {}, this.drawings, this.layers),
      element("main", {}, drawing, this.message),
    );
    document.body.replaceChildren(page);
    this.say("Opening the project…");

    this.drawings.addEventListener("click", (event) => this.onLinkClick(event));
    addEventListener("popstate", () => {
      const parameters = new URLSearchParams(location.search);
      if (parameters.get("project") !== project) location.reload();
      else this.select(parameters.get("drawing"));
    });

    this.viewer = new Viewer(drawing);
    this.client = new ProjectClient(project, {
      project: (info) => this.onProject(info),
      drawing: (id, scene) => this.onDrawing(id, scene),
      connection: (isLive, problem) => this.onConnection(isLive, problem),
      drawingProblem: (id, problem) => {
        if (id === this.wanted) this.say(problem, () => this.client.retry());
      },
    });
  }

  /** Covers the drawing with a message, or shows the drawing. */
  private say(text: string | null, retry?: () => void) {
    this.message.hidden = text === null;
    this.message.replaceChildren(element("p", {}, text ?? ""));
    if (retry) this.message.append(element("button", { onclick: retry }, "Try again"));
  }

  private onConnection(isLive: boolean, problem: string | null) {
    this.connection.textContent = isLive ? "Live" : problem ? "Not connected" : "Connecting";
    this.connection.classList.toggle("live", isLive);
    this.connectionProblem.hidden = problem === null;
    this.connectionProblem.textContent = problem && `${problem} Trying again.`;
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
      const created = element("a", { href: address(this.project, id) });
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
    if (this.shown && this.shown.id === before?.id) {
      this.viewer.update(this.picture());
    } else if (this.shown) {
      this.viewer.hideLayers(this.hiddenLayers());
      this.viewer.show(this.picture());
    }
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
const project = parameters.get("project");
if (project === null) {
  void showProjects();
} else {
  try {
    new ProjectPage(project, parameters.get("drawing"));
  } catch (error) {
    // Such as when the browser has no WebGL2.
    const text = element("p", { role: "alert" }, messageOf(error));
    document.body.replaceChildren(element("main", { className: "projects" }, text));
  }
}
