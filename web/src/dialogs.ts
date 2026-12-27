/** Dialogs that ask what to place, and how to annotate. */

import { messageOf, randomId } from "./client.ts";
import { button, element } from "./dom.ts";
import { type Placeable, UPRIGHT, itemAt } from "./place.ts";
import type { LabelKind, NewItem, SymbolInfo } from "./protocol.ts";
import type { Scene } from "./scene.ts";
import { Viewer } from "./viewer.ts";

/** How long to wait for more letters before searching, in milliseconds. */
const PAUSE = 150;

/** As many symbols as the server sends for a search. */
const MOST_FOUND = 100;

/** A dialog in front of the page. It is the same one each time, and keeps what is in it. */
class Dialog {
  private readonly dialog: HTMLDialogElement;
  private readonly confirmButton: HTMLButtonElement;
  /** Tells whoever asked. */
  private answer: (isConfirmed: boolean) => void = () => {};

  constructor(title: string, action: string, className: string, ...content: HTMLElement[]) {
    this.confirmButton = element("button", { type: "submit" }, action);
    const cancel = button("Cancel", "Close this (Escape)", () => this.close(false));
    const buttons = element("div", { className: "buttons" }, cancel, this.confirmButton);
    const form = element("form", {}, element("h2", {}, title), ...content, buttons);
    form.addEventListener("submit", (event) => {
      event.preventDefault();
      this.confirm();
    });
    this.dialog = element("dialog", { className, ariaLabel: title }, form);
    // The browser only says later that it is closed, and the user may have gone on by then.
    this.dialog.addEventListener("cancel", () => this.answer(false));
  }

  set isReady(isReady: boolean) {
    this.confirmButton.disabled = !isReady;
  }

  confirm() {
    if (this.confirmButton.disabled) return;
    this.close(true);
  }

  private close(isConfirmed: boolean) {
    this.answer(isConfirmed);
    this.dialog.close();
  }

  /** Gives whether the user wants to go on once it is closed. */
  async ask(): Promise<boolean> {
    document.body.append(this.dialog);
    const answer = new Promise<boolean>((resolve) => (this.answer = resolve));
    this.dialog.showModal();
    const isConfirmed = await answer;
    this.dialog.remove();
    return isConfirmed;
  }
}

/** What KiCad calls a unit in references, such as the B in U1B: A to Z, and then AA, AB, and so on. */
function unitName(unit: number): string {
  const before = Math.floor((unit - 1) / 26);
  return (before > 0 ? unitName(before) : "") + String.fromCharCode(65 + ((unit - 1) % 26));
}

export interface SymbolSource {
  symbols(search: string): Promise<readonly SymbolInfo[]>;
  preview(item: NewItem): Promise<Scene>;
}

/** Finds a symbol in the libraries. */
export class SymbolChooser {
  private readonly source: SymbolSource;
  private readonly search = element("input", {
    type: "search",
    placeholder: "Name, keywords, or description",
    ariaLabel: "Search",
    autocomplete: "off",
    spellcheck: false,
  });
  private readonly list = element("ul", { id: "symbols", role: "listbox", ariaLabel: "Symbols" });
  private readonly status = element("p", { className: "status", role: "status" });
  private readonly unit = element("select");
  private readonly unitRow = element("label", { hidden: true }, "Unit", this.unit);
  private readonly drawing = element("div", { className: "preview" });
  private readonly dialog = new Dialog(
    "Place a symbol",
    "Place",
    "symbols",
    this.search,
    element("div", { className: "columns" }, this.list, this.drawing),
    this.status,
    this.unitRow,
  );
  /** There is only one once it is needed, as browsers have a limit for them. */
  private viewer: Viewer | null = null;
  private found: readonly SymbolInfo[] = [];
  private chosen: SymbolInfo | null = null;
  private timer: ReturnType<typeof setTimeout> | undefined;
  /** These count requests, as only the answer to the last one is of interest. */
  private searches = 0;
  private previews = 0;

  constructor(source: SymbolSource) {
    this.source = source;
    // The keyboard stays in the search field, from where it also moves in the list.
    this.search.setAttribute("role", "combobox");
    this.search.setAttribute("aria-controls", this.list.id);
    this.search.setAttribute("aria-expanded", "true");
    this.search.addEventListener("input", () => {
      clearTimeout(this.timer);
      // Otherwise Enter would place what fits to what was there before.
      this.choose(null);
      this.timer = setTimeout(() => void this.load(), PAUSE);
    });
    this.search.addEventListener("keydown", (event) => {
      const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
      if (step === undefined) return;
      event.preventDefault();
      const at = this.chosen ? this.found.indexOf(this.chosen) + step : 0;
      this.choose(this.found[at] ?? this.chosen);
    });
    this.list.addEventListener("click", ({ target }) => {
      const at = [...this.list.children].indexOf((target as Element).closest("li")!);
      if (at >= 0) this.choose(this.found[at]!);
      this.search.focus();
    });
    this.list.addEventListener("dblclick", () => this.dialog.confirm());
    this.unit.addEventListener("change", () => void this.showPreview());
  }

  /** Gives what to place, or `null` if the user does not want to. */
  async ask(): Promise<Placeable | null> {
    const answer = this.dialog.ask();
    this.search.select();
    // Libraries can have changed since the last time.
    void this.load();
    const isConfirmed = await answer;
    clearTimeout(this.timer);
    this.searches++;
    return isConfirmed ? this.item() : null;
  }

  private item(): (Placeable & { type: "symbol" }) | null {
    if (!this.chosen) return null;
    const { library, name } = this.chosen;
    return { type: "symbol", library, name, unit: Number(this.unit.value) };
  }

  private async load() {
    const number = ++this.searches;
    const before = this.chosen;
    // The first time, the server reads all libraries.
    this.status.textContent = "Searching…";
    try {
      const found = await this.source.symbols(this.search.value);
      if (number !== this.searches) return;
      this.found = found;
      this.list.replaceChildren(...found.map((symbol, at) => this.entry(symbol, at)));
      const isSame = ({ library, name }: SymbolInfo) =>
        library === before?.library && name === before.name;
      this.choose(found.find(isSame) ?? found[0] ?? null);
      this.status.textContent =
        found.length === 0
          ? "No symbol has all of these words."
          : found.length >= MOST_FOUND
            ? `These are the best ${MOST_FOUND}. There may be more.`
            : "";
    } catch (error) {
      if (number !== this.searches) return;
      this.found = [];
      this.list.replaceChildren();
      this.choose(null);
      this.status.textContent = messageOf(error);
    }
  }

  private entry({ library, name, description }: SymbolInfo, at: number): HTMLLIElement {
    const parts = [
      element("strong", {}, name),
      element("small", {}, library),
      element("span", {}, description),
    ];
    return element("li", { id: `symbol-${at}`, role: "option", title: description }, ...parts);
  }

  private choose(symbol: SymbolInfo | null) {
    const isOther = symbol !== this.chosen;
    this.chosen = symbol;
    this.dialog.isReady = symbol !== null;
    const at = symbol ? this.found.indexOf(symbol) : -1;
    for (const [index, entry] of [...this.list.children].entries()) {
      entry.setAttribute("aria-selected", String(index === at));
      if (index === at) entry.scrollIntoView({ block: "nearest" });
    }
    if (at >= 0) this.search.setAttribute("aria-activedescendant", `symbol-${at}`);
    else this.search.removeAttribute("aria-activedescendant");
    if (!isOther) return;
    const units = symbol?.units ?? 1;
    const options = Array.from({ length: units }, (_, at) =>
      element("option", { value: String(at + 1) }, unitName(at + 1)),
    );
    this.unit.replaceChildren(...options);
    this.unitRow.hidden = units <= 1;
    void this.showPreview();
  }

  private async showPreview() {
    const number = ++this.previews;
    const item = this.item();
    if (!item) return this.viewer?.show(null);
    try {
      const scene = await this.source.preview(itemAt(item, randomId(), [0, 0], UPRIGHT));
      if (number !== this.previews) return;
      this.viewer ??= new Viewer(this.drawing);
      this.viewer.label = `Symbol ${item.name}`;
      this.viewer.show({ scene, size: null });
    } catch (error) {
      if (number !== this.previews) return;
      this.viewer?.show(null);
      this.status.textContent = messageOf(error);
    }
  }
}

const LABELS: readonly (readonly [LabelKind, string])[] = [
  ["local", "Local: for this sheet"],
  ["global", "Global: the same on all sheets"],
  ["hierarchical", "Hierarchical: a pin of this sheet"],
];

/** Asks for the name of a label. */
export class LabelDialog {
  private readonly name = element("input", { required: true, autocomplete: "off" });
  private readonly kind = element(
    "select",
    {},
    ...LABELS.map(([value, label]) => element("option", { value }, label)),
  );
  private readonly dialog = new Dialog(
    "Place a label",
    "Place",
    "label",
    element("label", {}, "Name", this.name),
    element("label", {}, "Kind", this.kind),
  );

  async ask(): Promise<Placeable | null> {
    const answer = this.dialog.ask();
    this.name.select();
    if (!(await answer)) return null;
    return { type: "label", kind: this.kind.value as LabelKind, text: this.name.value };
  }
}

/** Asks which symbols to give references. */
export class AnnotateDialog {
  private readonly here = element("input", { type: "checkbox" });
  private readonly reset = element("input", { type: "checkbox" });
  private readonly dialog = new Dialog(
    "Annotate symbols",
    "Annotate",
    "annotate",
    element("p", {}, "This gives symbols without a number one, such as R1 instead of R?."),
    element("label", {}, this.here, "Only on this sheet"),
    element("label", {}, this.reset, "Also give new numbers to those that have one"),
  );

  async ask(): Promise<{ isOnlyHere: boolean; reset: boolean } | null> {
    // This is not what people mostly want, so it does not stay.
    this.reset.checked = false;
    if (!(await this.dialog.ask())) return null;
    return { isOnlyHere: this.here.checked, reset: this.reset.checked };
  }
}
