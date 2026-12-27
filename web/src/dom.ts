/** Makes parts of the page. */

type Child = Node | string;

/** Text goes in as text, whatever is in it. */
export function element<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  properties: Partial<HTMLElementTagNameMap[K]> = {},
  ...children: Child[]
): HTMLElementTagNameMap[K] {
  const created = Object.assign(document.createElement(tag), properties);
  created.append(...children);
  return created;
}

export function button(label: string, title: string, onclick: () => void): HTMLButtonElement {
  return element("button", { type: "button", title, ariaLabel: title, onclick }, label);
}
