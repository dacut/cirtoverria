/** The fields and the text of what is selected. */

import { button, element } from "./dom.ts";
import type { Edit, ItemInfo } from "./protocol.ts";

/** What people call the kinds of items. Others are shown as they are. */
const NAMES: Readonly<Record<string, string>> = {
  busEntry: "Bus entry",
  noConnect: "No-connect marker",
  ruleArea: "Rule area",
  textBox: "Text box",
};

/** Fields that the server does not change. */
const FIXED = new Set(["Sheetfile"]);

/** Those that KiCad always has. */
const LASTING = new Set([
  ...["Reference", "Value", "Footprint", "Datasheet", "Description"],
  ...["Sheetname", "Sheetfile", "Intersheetrefs"],
]);

export interface PropertiesEvents {
  load(item: string): Promise<ItemInfo | null>;
  /** Fails if the server refuses. */
  edit(edit: Edit): Promise<void>;
  problem(error: unknown): void;
}

export class Properties {
  readonly element = element("section", { className: "properties", hidden: true });
  private readonly events: PropertiesEvents;
  private readonly title = element("h2");
  private readonly form = element("div");
  private item: string | null = null;
  /** What is in the form, as JSON. */
  private shown = "";
  /** Counts requests, as only the answer to the last one is of interest. */
  private request = 0;

  constructor(events: PropertiesEvents) {
    this.events = events;
    this.element.append(this.title, this.form);
  }

  /** Shows the item if there is only one. */
  select(items: readonly string[]) {
    this.element.hidden = items.length === 0;
    this.item = items.length === 1 ? items[0]! : null;
    this.shown = "";
    this.form.replaceChildren();
    this.title.textContent = items.length === 1 ? "Selected" : `${items.length} items selected`;
    void this.refresh();
  }

  /** Looks whether the item is still as it is shown. */
  async refresh() {
    const { item } = this;
    const number = ++this.request;
    if (item === null) return;
    try {
      const info = await this.events.load(item);
      if (number === this.request && info) this.show(item, info);
    } catch (error) {
      if (number === this.request) this.events.problem(error);
    }
  }

  private show(item: string, { kind, text, fields }: ItemInfo) {
    const shown = JSON.stringify([kind, text, fields]);
    if (shown === this.shown) return;
    // What the user is writing stays, and so does the place of the keyboard.
    const focused = this.form.contains(document.activeElement)
      ? (document.activeElement as HTMLInputElement)
      : null;
    const kept = focused?.dataset["name"];
    const draft = focused && focused.value !== focused.defaultValue ? focused.value : null;
    this.shown = shown;
    this.title.textContent = NAMES[kind] ?? kind.charAt(0).toUpperCase() + kind.slice(1);
    const rows: HTMLElement[] = [];
    if (text !== null) {
      const isLabel = kind === "label";
      const box = isLabel ? element("input") : element("textarea", { rows: 3 });
      const label = isLabel ? "Name" : "Text";
      rows.push(this.row(label, "text", box, text, (text) => ({ type: "setText", item, text })));
    }
    for (const { name, value } of fields) {
      const set = (value: string | null): Edit => ({ type: "setField", item, name, value });
      const input = element("input", { readOnly: FIXED.has(name) });
      const row = this.row(name, `field ${name}`, input, value, set);
      if (!LASTING.has(name)) {
        row.append(button("×", `Remove ${name}`, () => void this.edit(set(null))));
      }
      rows.push(row);
    }
    if (["symbol", "sheet", "label"].includes(kind)) rows.push(this.adder(item));
    this.form.replaceChildren(...rows);
    if (kept === undefined) return;
    for (const input of this.form.querySelectorAll<HTMLInputElement>("[data-name]")) {
      if (input.dataset["name"] !== kept) continue;
      input.focus({ preventScroll: true });
      if (draft !== null) input.value = draft;
    }
  }

  private row(
    label: string,
    name: string,
    input: HTMLInputElement | HTMLTextAreaElement,
    value: string,
    edit: (value: string) => Edit,
  ): HTMLElement {
    input.value = input.defaultValue = value;
    input.dataset["name"] = name;
    // Not at each key, so that all of it can be undone at once.
    input.addEventListener("change", () => {
      if (input.value !== input.defaultValue) void this.edit(edit(input.value));
    });
    input.addEventListener("keydown", (event) => {
      const { key } = event as KeyboardEvent;
      if (key === "Enter" && input instanceof HTMLInputElement) input.blur();
      if (key !== "Escape") return;
      input.value = input.defaultValue;
      input.blur();
    });
    return element(
      "div",
      { className: "row" },
      element("label", {}, element("span", {}, label), input),
    );
  }

  private adder(item: string): HTMLElement {
    const name = element("input", { placeholder: "New field", ariaLabel: "Name of a new field" });
    name.dataset["name"] = "new";
    const add = () => {
      const { value } = name;
      if (value.trim() === "") return;
      name.value = "";
      void this.edit({ type: "setField", item, name: value, value: "" });
    };
    name.addEventListener("keydown", ({ key }) => {
      if (key === "Enter") add();
    });
    return element("div", { className: "row" }, name, button("Add", "Add a field", add));
  }

  private async edit(edit: Edit) {
    try {
      await this.events.edit(edit);
    } catch {
      // Whoever gave the function tells the user. This shows what there really is.
      this.shown = "";
    }
    await this.refresh();
  }
}
