// Small DOM helpers shared by every screen.

export const ICONS = {
  play: "M7 4v16l13-8z",
  pause: "M6 4h4v16H6zM14 4h4v16h-4z",
  back: "M15.4 5.4 14 4l-8 8 8 8 1.4-1.4L8.8 12z",
  close: "M5.3 4 4 5.3 10.7 12 4 18.7 5.3 20 12 13.3 18.7 20 20 18.7 13.3 12 20 5.3 18.7 4 12 10.7z",
  rewind: "M11 6V2L5 7.5 11 13V9a5 5 0 1 1-5 5H4a7 7 0 1 0 7-8z",
  forward: "M13 6V2l6 5.5L13 13V9a5 5 0 1 0 5 5h2a7 7 0 1 1-7-8z",
  volume: "M4 9v6h4l5 4V5L8 9zM16 8.5v7a4 4 0 0 0 0-7z",
  muted: "M4 9v6h4l5 4V5L8 9zM21 9.4 19.6 8 17.5 10.1 15.4 8 14 9.4l2.1 2.1L14 13.6l1.4 1.4 2.1-2.1 2.1 2.1 1.4-1.4-2.1-2.1z",
  full: "M4 4h6v2H6v4H4zM14 4h6v6h-2V6h-4zM4 14h2v4h4v2H4zM18 14h2v6h-6v-2h4z",
  rows: "M4 5h16v4H4zm0 5.5h16v4H4zM4 16h16v4H4z",
  grid: "M4 4h7v7H4zm9 0h7v7h-7zM4 13h7v7H4zm9 0h7v7h-7z",
  star: "M12 3l2.7 5.8 6.3.7-4.7 4.3 1.3 6.2L12 16.9 6.4 20l1.3-6.2L3 9.5l6.3-.7z",
  check: "M9.5 16.2 5.3 12l-1.4 1.4 5.6 5.6 11-11L19.1 6.6z",
  plus: "M11 5h2v6h6v2h-6v6h-2v-6H5v-2h6z",
  search: "M10.5 4a6.5 6.5 0 0 1 5.2 10.4l4.4 4.4-1.4 1.4-4.4-4.4A6.5 6.5 0 1 1 10.5 4zm0 2a4.5 4.5 0 1 0 0 9 4.5 4.5 0 0 0 0-9z",
  download: "M11 4h2v8.2l3.3-3.3 1.4 1.4L12 16l-5.7-5.7 1.4-1.4 3.3 3.3zM5 18h14v2H5z",
  up: "M12 5l6 6-1.4 1.4L13 8.8V19h-2V8.8l-3.6 3.6L6 11z",
  info: "M12 3a9 9 0 1 1 0 18 9 9 0 0 1 0-18zm-1 7v7h2v-7zm0-3v2h2V7z",
  gear: "M12 8.5a3.5 3.5 0 1 0 0 7 3.5 3.5 0 0 0 0-7zm9 5v-3l-2.3-.5a7 7 0 0 0-.7-1.7l1.3-2-2.1-2.1-2 1.3a7 7 0 0 0-1.7-.7L13 2.5h-3L9.5 4.8a7 7 0 0 0-1.7.7l-2-1.3L3.7 6.3l1.3 2a7 7 0 0 0-.7 1.7L2 10.5v3l2.3.5c.2.6.4 1.2.7 1.7l-1.3 2 2.1 2.1 2-1.3c.5.3 1.1.5 1.7.7l.5 2.3h3l.5-2.3a7 7 0 0 0 1.7-.7l2 1.3 2.1-2.1-1.3-2c.3-.5.5-1.1.7-1.7z",
  home: "M12 4 3 11.5h2.5V20h5v-5.5h3V20h5v-8.5H21z",
  tv: "M4 6h16a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1h-5l1 2H8l1-2H4a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1zm1 2v8h14V8z",
  film: "M5 4h14a1 1 0 0 1 1 1v14a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1zm1 2v2h2V6zm0 5v2h2v-2zm0 5v2h2v-2zm10-10v2h2V6zm0 5v2h2v-2zm0 5v2h2v-2zm-6-10v12h4V6z",
  spark: "M12 2l2.4 6.6L21 11l-6.6 2.4L12 20l-2.4-6.6L3 11l6.6-2.4z",
  thumb: "M2 21h4V9H2zm20-11a2 2 0 0 0-2-2h-6.3l1-4.6v-.3a1.5 1.5 0 0 0-.4-1L13.2 1 6.6 7.6A2 2 0 0 0 6 9v10a2 2 0 0 0 2 2h9a2 2 0 0 0 1.8-1.2l3-7.1a2 2 0 0 0 .2-.7z",
  heart: "M12 21.3l-1.4-1.3C5.4 15.4 2 12.3 2 8.5A5.5 5.5 0 0 1 7.5 3c1.7 0 3.4.8 4.5 2.1A6 6 0 0 1 16.5 3 5.5 5.5 0 0 1 22 8.5c0 3.8-3.4 6.9-8.6 11.5z",
  list: "M4 6h10v2H4zm0 5h10v2H4zm0 5h7v2H4zm13-5h2v3h3v2h-3v3h-2v-3h-3v-2h3z",
};

export const $ = (id) => document.getElementById(id);

export function h(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(props ?? {})) {
    if (value === false || value == null) continue;
    if (key === "class") node.className = value;
    else if (key === "style") node.style.cssText = value;
    else if (key.startsWith("on")) node.addEventListener(key.slice(2), value);
    else node.setAttribute(key, value === true ? "" : value);
  }
  node.append(...children.flat(Infinity).filter((c) => c != null && c !== false));
  return node;
}

export function icon(name) {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("aria-hidden", "true");
  svg.classList.add("icon");
  const path = document.createElementNS("http://www.w3.org/2000/svg", "path");
  path.setAttribute("d", ICONS[name]);
  svg.append(path);
  return svg;
}

export function setIcon(button, name) {
  button.replaceChildren(icon(name));
}

let toastTimer;
export function toast(message) {
  const el = $("toast");
  el.textContent = message;
  el.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (el.hidden = true), 5000);
}

export function clock(seconds) {
  const total = Math.max(0, Math.floor(seconds || 0));
  const hrs = Math.floor(total / 3600);
  const mins = Math.floor((total % 3600) / 60);
  const secs = String(total % 60).padStart(2, "0");
  return hrs ? `${hrs}:${String(mins).padStart(2, "0")}:${secs}` : `${mins}:${secs}`;
}

export function runtime(seconds) {
  const mins = Math.round((seconds || 0) / 60);
  if (mins <= 0) return "";
  return mins >= 60 ? `${Math.floor(mins / 60)}h ${mins % 60}m` : `${mins}m`;
}

function hash(text) {
  let sum = 7;
  for (const ch of text) sum = (sum * 31 + ch.codePointAt(0)) % 100003;
  return sum;
}

/** Three placeholder colours for a title that has none of its own. */
export function coloursFor(text) {
  const base = hash(text) % 360;
  return [`hsl(${base} 55% 42%)`, `hsl(${(base + 48) % 360} 50% 30%)`, `hsl(${(base + 300) % 360} 40% 16%)`];
}

function bigWord(title) {
  const words = title.split(/\s+/).filter((w) => w.length > 2 && !/^(the|and|of)$/i.test(w));
  return (words.sort((a, b) => b.length - a.length)[0] ?? title).replace(/[^\p{L}\p{N}]/gu, "");
}

/**
 * Artwork for a title. Draws layered gradients from its three colours with a
 * faint word behind; when the title has a real image for this shape it is
 * laid over the top, so swapping in posters and backdrops needs no other change.
 * shape: "wide" (16:9 backdrop) or "poster" (2:3).
 */
export function art(title, shape = "wide") {
  const [c1, c2, c3] = title.colours;
  const node = h(
    "div",
    { class: `art art-${shape}`, style: `--c1:${c1};--c2:${c2};--c3:${c3}` },
    h("span", { class: "art-word", "aria-hidden": "true" }, bigWord(title.title)),
  );
  const source = shape === "poster" ? title.poster : title.backdrop;
  if (source) {
    const image = h("img", { src: source, alt: "", loading: "lazy" });
    image.addEventListener("error", () => image.remove());
    node.append(image);
  }
  return node;
}

let dropdownCount = 0;

/**
 * A select box drawn by the page, so its list matches the rest of the design.
 * `options` is [{ value, label }]; `setOptions` swaps them later.
 */
export function dropdown({ label, options, value = "", onChange, up = false }) {
  const id = `dd-${++dropdownCount}`;
  let current = value;
  let active = 0;
  let items = options;
  const text = h("span", { class: "dd-text" });
  const list = h("ul", { class: "dd-list", role: "listbox", id: `${id}-list`, "aria-label": label, hidden: true });
  const button = h(
    "button",
    { class: "dd-button", type: "button", id, "aria-haspopup": "listbox", "aria-expanded": "false", "aria-controls": `${id}-list`, "aria-label": label },
    text,
    h("span", { class: "dd-caret", "aria-hidden": "true" }),
  );
  const root = h("div", { class: `dd${up ? " dd-up" : ""}` }, button, list);
  const isOpen = () => !list.hidden;

  const mark = () => {
    [...list.children].forEach((li, i) => li.classList.toggle("active", i === active));
    const li = list.children[active];
    if (li) {
      button.setAttribute("aria-activedescendant", li.id);
      li.scrollIntoView({ block: "nearest" });
    }
  };
  const close = () => {
    list.hidden = true;
    button.setAttribute("aria-expanded", "false");
    button.removeAttribute("aria-activedescendant");
    document.removeEventListener("pointerdown", outside, true);
  };
  const outside = (event) => {
    if (!root.contains(event.target)) close();
  };
  const open = () => {
    list.hidden = false;
    button.setAttribute("aria-expanded", "true");
    active = Math.max(0, items.findIndex((o) => o.value === current));
    mark();
    document.addEventListener("pointerdown", outside, true);
  };
  const choose = (index) => {
    const picked = items[index];
    close();
    if (!picked || picked.value === current) return;
    current = picked.value;
    draw();
    onChange(current);
  };
  const draw = () => {
    text.textContent = (items.find((o) => o.value === current) ?? items[0])?.label ?? "";
    list.replaceChildren(
      ...items.map((o, i) =>
        h("li", { role: "option", id: `${id}-o${i}`, "aria-selected": String(o.value === current), onclick: () => choose(i), onpointermove: () => { active = i; mark(); } }, o.label),
      ),
    );
  };

  button.onclick = () => (isOpen() ? close() : open());
  button.onkeydown = (event) => {
    const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
    if (!isOpen()) {
      if (step) {
        event.preventDefault();
        event.stopPropagation();
        open();
      }
      return;
    }
    // While the list is open its keys belong to it alone.
    event.stopPropagation();
    if (step) active = Math.min(items.length - 1, Math.max(0, active + step));
    else if (event.key === "Home") active = 0;
    else if (event.key === "End") active = items.length - 1;
    else if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      choose(active);
      return;
    } else if (event.key === "Escape" || event.key === "Tab") {
      close();
      return;
    } else return;
    event.preventDefault();
    mark();
  };

  root.setOptions = (next, selected = current) => {
    items = next;
    current = items.some((o) => o.value === selected) ? selected : (items[0]?.value ?? "");
    if (isOpen()) close();
    draw();
  };
  draw();
  return root;
}

/**
 * Asks a yes/no question in the app's own style. Resolves true when confirmed.
 */
export function confirmDialog({ title, message, okLabel = "Confirm", cancelLabel = "Cancel" }) {
  return new Promise((resolve) => {
    const before = document.activeElement;
    const finish = (answer) => {
      document.removeEventListener("keydown", onKey, true);
      root.remove();
      before?.focus?.();
      resolve(answer);
    };
    const cancel = h("button", { class: "btn glass small", onclick: () => finish(false) }, cancelLabel);
    const ok = h("button", { class: "btn primary small", onclick: () => finish(true) }, okLabel);
    const box = h(
      "div",
      { class: "confirm", role: "alertdialog", "aria-modal": "true", "aria-labelledby": "confirm-title", "aria-describedby": "confirm-text" },
      h("h2", { id: "confirm-title" }, title),
      h("p", { id: "confirm-text" }, message),
      h("div", { class: "confirm-actions" }, cancel, ok),
    );
    const root = h("div", { class: "confirm-root" }, h("div", { class: "confirm-backdrop", onclick: () => finish(false) }), box);
    const onKey = (event) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        finish(false);
      } else if (event.key === "Tab") {
        // Two buttons: Tab just swaps between them.
        event.preventDefault();
        (document.activeElement === ok ? cancel : ok).focus();
      } else if (event.key !== "Enter" && event.key !== " ") {
        event.stopPropagation();
      }
    };
    document.addEventListener("keydown", onKey, true);
    document.body.append(root);
    cancel.focus();
  });
}
