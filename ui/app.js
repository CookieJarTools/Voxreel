import { $, h, icon, setIcon, art, toast, dropdown } from "./dom.js";
import { api, isApp } from "./data.js";
import { initPlayer, play, playerKey } from "./player.js";
import { settingsScreen, welcomeScreen, onScanProgress } from "./settings.js";
import { suggest, similarTo } from "./suggest.js";

const BANNER_MS = 7000;
const PANEL_CLOSE_MS = 300;
const TOPBAR_SOLID_AFTER = 48;
const ROW_LIMIT = 14;
const RECENT_LIMIT = 6;
const RECENT_KEY = "voxreel.recentSearches";
const FILTERS = ["All", "Shows", "Films", "Anime"];
const SECTIONS = ["home", "shows", "films", "list"];

const state = {
  ahead: [],
  newEpisodes: new Map(),
  wanted: new Map(),
  fullSeasonsOnly: Boolean(localStorage.getItem("fullSeasonsOnly")),
  titles: [],
  known: new Map(),
  route: { name: "home" },
  trail: [],
  cleanup: [],
  search: { query: "", filter: "All", online: [], onlineState: "idle", onlineError: "", ticket: 0 },
  panelFor: null,
  vpn: { active: true, blocked: false, required: true },
};

/* ---------- Library and navigation ---------- */

async function loadLibrary() {
  try {
    state.titles = await api.library();
    state.hasFolders = await api.hasFolders();
  } catch (error) {
    toast(String(error));
    state.titles = [];
  }
  for (const item of state.titles) state.known.set(item.id, item);
  // Want-to-watch titles the library does not hold are known too, so their list survives a restart.
  for (const item of await api.watchlist().catch(() => [])) if (!state.known.has(item.id)) state.known.set(item.id, item);
  checkNewEpisodes();
  loadWanted();
}

/** The key the wanted list knows a title by, or null when it has no TMDB match. */
function wantedKey(item) {
  return item.tmdbId ? `tmdb:${item.kind === "Series" ? "show" : "movie"}:${item.tmdbId}` : null;
}

async function loadWanted() {
  try {
    state.wanted = new Map((await api.wanted()).map((entry) => [entry.key, entry]));
  } catch {
    state.wanted = new Map();
  }
}

/** Sets how a series is fetched by itself: "" for not at all, "new" for new episodes, "all" for every episode. */
async function setFollow(item, mode) {
  try {
    await api.setWanted(item, mode !== "", mode === "all");
  } catch (error) {
    toast(String(error));
    render({ keepScroll: true });
    return;
  }
  await loadWanted();
  toast(
    mode === "all"
      ? `Every episode of ${item.title} will be downloaded: whole seasons where they exist, and new episodes as they come out.`
      : mode === "new"
        ? `New episodes of ${item.title} will be downloaded as they come out.`
        : `${item.title} is no longer downloaded automatically.`,
  );
  render({ keepScroll: true });
}

/** "today", "tomorrow", "in 4 days" or "12 Mar" for a date still to come. */
function dueText(date) {
  const at = new Date(`${date}T00:00:00`);
  if (!date || Number.isNaN(at.getTime())) return "";
  const days = Math.round((at.getTime() - new Date().setHours(0, 0, 0, 0)) / 86400000);
  if (days <= 0) return "today";
  if (days === 1) return "tomorrow";
  if (days < 7) return `in ${days} days`;
  return at.toLocaleDateString(undefined, { day: "numeric", month: "short", ...(days > 300 ? { year: "numeric" } : {}) });
}

/** Asks, in the background, which series have a newer episode out than the library holds. */
async function checkNewEpisodes() {
  let found;
  try {
    found = await api.newEpisodes();
  } catch {
    return;
  }
  const before = JSON.stringify([...state.newEpisodes]);
  state.newEpisodes = new Map(found.map((entry) => [entry.titleId, entry]));
  const changed = before !== JSON.stringify([...state.newEpisodes]);
  if (changed && ["home", "title"].includes(state.route.name)) render({ keepScroll: true });
}

function newEpisodeTag(entry) {
  return `S${entry.season} · E${entry.episode}`;
}

/** " · today", " · yesterday" or " · 3 Dec" for a TMDB date, or nothing when it is unknown. */
function airedOn(date) {
  const at = new Date(`${date}T00:00:00`);
  if (!date || Number.isNaN(at.getTime())) return "";
  const days = Math.round((new Date().setHours(0, 0, 0, 0) - at.getTime()) / 86400000);
  if (days === 0) return " · today";
  if (days === 1) return " · yesterday";
  return ` · ${at.toLocaleDateString(undefined, { day: "numeric", month: "short" })}`;
}

const RESTORE_WATCH_MS = 8000;

function stripKey(strip, index) {
  return strip.closest(".row")?.querySelector(".row-title")?.firstChild?.textContent ?? `#${index}`;
}

/** Notes how far the page and each of its rows are scrolled, on the route being left. */
function rememberPlace() {
  state.route.place = currentPlace();
}

function currentPlace() {
  const screen = $("screen");
  const strips = {};
  [...screen.querySelectorAll(".strip")].forEach((strip, index) => {
    if (strip.scrollLeft > 0) strips[stripKey(strip, index)] = strip.scrollLeft;
  });
  return { top: screen.scrollTop, height: screen.firstElementChild?.offsetHeight ?? 0, strips };
}

/**
 * Puts a rebuilt page back where it was left. Rows that arrive later (from
 * the network) are moved as they appear, until the user scrolls one themself.
 */
function restorePlace(view, place) {
  const screen = $("screen");
  // Holds the page's old length so the position is there before its rows are.
  view.style.minHeight = `${place.height}px`;
  screen.scrollTop = place.top;
  const waiting = new Map(Object.entries(place.strips));
  // Rows arriving above would push the page along; hold it until the user scrolls it themself.
  let held = true;
  const release = () => (held = false);
  const HANDS = ["wheel", "keydown", "pointerdown", "touchstart"];
  for (const kind of HANDS) screen.addEventListener(kind, release, { passive: true });
  const settle = () => {
    if (held && screen.scrollTop !== place.top) screen.scrollTop = place.top;
    [...view.querySelectorAll(".strip")].forEach((strip, index) => {
      const key = stripKey(strip, index);
      const left = waiting.get(key);
      if (left == null || strip.scrollWidth - strip.clientWidth < left) return;
      strip.scrollLeft = left;
      waiting.delete(key);
    });
  };
  const watcher = new MutationObserver(settle);
  const finish = () => {
    clearTimeout(timer);
    watcher.disconnect();
    for (const kind of HANDS) screen.removeEventListener(kind, release);
    view.style.minHeight = "";
    view.style.overflowAnchor = "";
  };
  view.style.overflowAnchor = "none";
  const timer = setTimeout(finish, RESTORE_WATCH_MS);
  watcher.observe(view, { childList: true, subtree: true });
  state.cleanup.push(finish);
  requestAnimationFrame(settle);
}

function go(route, { remember = true } = {}) {
  rememberPlace();
  if (remember) state.trail.push(state.route);
  if (SECTIONS.includes(route.name)) state.trail = [];
  state.ahead = [];
  state.route = route;
  render();
}

function back() {
  rememberPlace();
  state.ahead.push(state.route);
  state.route = state.trail.pop() ?? { name: "home" };
  render({ restore: true });
}

function forward() {
  const next = state.ahead.pop();
  if (!next) return;
  rememberPlace();
  state.trail.push(state.route);
  state.route = next;
  render({ restore: true });
}

let lastMouseNav = 0;

/** A mouse's back or forward button: closes whatever is on top, else moves through the pages visited. */
function mouseNav(direction) {
  // The same press can arrive both from the window and from the page.
  if (Date.now() - lastMouseNav < 250) return;
  lastMouseNav = Date.now();
  if (direction === "forward") {
    if ($("player").hidden && $("panel-root").hidden) forward();
    return;
  }
  if (document.querySelector(".confirm-root")) return;
  if (!$("player").hidden) $("p-back").click();
  else if (!$("panel-root").hidden) closePanel();
  else if (state.trail.length) back();
}

function render({ keepScroll = false, restore = false } = {}) {
  for (const stop of state.cleanup.splice(0)) stop();
  for (const link of document.querySelectorAll("[data-route]")) {
    if (link.dataset.route === state.route.name && !link.classList.contains("logo")) link.setAttribute("aria-current", "page");
    else link.removeAttribute("aria-current");
  }
  const screen = $("screen");
  // A redraw in place keeps its rows where they were, the same as coming back does.
  const place = restore ? state.route.place : keepScroll ? currentPlace() : null;
  const view = h("div", { class: place ? "" : "screen-enter" }, buildScreen());
  screen.replaceChildren(view);
  if (place) restorePlace(view, place);
  else screen.scrollTop = 0;
}

function buildScreen() {
  const { name, id } = state.route;
  const library = state.titles;
  if (name === "shows") return gridScreen("Shows", library.filter((t) => t.kind === "Series"), "No shows in your library yet.", ["show"]);
  if (name === "films") return gridScreen("Films", library.filter((t) => t.kind === "Film"), "No films in your library yet.", ["movie"]);
  if (name === "anime") return gridScreen("Anime", library.filter((t) => t.anime), "No anime in your library yet.", ["anime"]);
  if (name === "list")
    return gridScreen("Want to watch", [...state.known.values()].filter((t) => t.favourite), "Press Want to watch on any film or show, in your library or not, and it shows up here.");
  if (name === "discover") return discoverScreen();
  if (name === "more") return moreScreen(state.route);
  if (name === "person") return personScreen(state.route);
  if (name === "downloads") return downloadsScreen();
  if (name === "search") return searchScreen();
  if (name === "title") return titleScreen(id);
  if (name === "settings" && isApp) return settingsScreen(refresh);
  return homeScreen();
}

async function refresh() {
  await loadLibrary();
  if (state.route.name !== "settings") render({ keepScroll: true });
}

/* ---------- Shared pieces ---------- */

function metaText(item) {
  return [item.year, item.genre, item.length].filter(Boolean).join(" · ");
}

/** The short line on a card: genre and length, with "episodes" cut to "eps" so it stays on one line. */
function cardMeta(item) {
  const length = String(item.length ?? "").replace(/\bepisodes?\b/, (word) => (word === "episode" ? "ep" : "eps"));
  return [item.genre, length].filter(Boolean).join(" · ") || [item.year, item.kind].filter(Boolean).join(" · ");
}

function progressBar(share) {
  if (!(share > 0) || share >= 1) return null;
  return h("div", { class: "progress" }, h("i", { style: `width:${(share * 100).toFixed(1)}%` }));
}

function overlay(item, withChip) {
  return h(
    "div",
    { class: "overlay" },
    withChip && h("span", { class: "meta-chip" }, cardMeta(item)),
    // Nothing to play until a source has been found for it.
    item.inLibrary !== false && h("span", { class: "play-circle" }, icon("play")),
  );
}

const PREVIEW_DELAY_MS = 800;
const SCROLL_SETTLE_MS = 140;

// While anything scrolls, cards pass under a still pointer; holding hover off
// until the scrolling settles stops them jumping the moment the pointer moves.
let scrollSettle = null;
document.addEventListener("scroll", () => {
  document.documentElement.classList.add("scrolling");
  for (const card of document.querySelectorAll(".card.hovered")) card.classList.remove("hovered");
  clearTimeout(scrollSettle);
  scrollSettle = setTimeout(() => document.documentElement.classList.remove("scrolling"), SCROLL_SETTLE_MS);
}, { capture: true, passive: true });
const PREVIEW_GIVE_UP_MS = 10000;
const HERO_TRAILER_DELAY_MS = 1500;
const calmMotion = window.matchMedia("(prefers-reduced-motion: reduce)");

/** Trailers play with sound unless switched off; the choice is shared by every trailer. */
const trailerSound = {
  on: localStorage.getItem("trailerSound") !== "0",
  players: new Set(),
  set(on) {
    this.on = on;
    localStorage.setItem("trailerSound", on ? "1" : "0");
    for (const player of this.players) player.sync();
  },
};

/**
 * A trailer in a frame. `onPlaying` fires once the video is really running,
 * `onGone` when it ends or cannot play. `hush(true)` silences it for a while
 * without changing the user's choice (so two trailers never talk at once).
 */
function trailerPlayer(address, { onPlaying, onGone }) {
  const frame = h("iframe", { class: "preview", src: address, tabindex: "-1", "aria-hidden": "true", allow: "autoplay; encrypted-media" });
  let live = false;
  let hushed = false;
  let soundRefused = false;
  const player = {
    frame,
    canSound: () => !soundRefused,
    sync() {
      if (!live) return;
      const sound = trailerSound.on && !hushed && !soundRefused;
      frame.contentWindow?.postMessage({ voxreelCommand: sound ? "unmute" : "mute" }, "*");
      for (const listener of player.listeners) listener();
    },
    listeners: new Set(),
    hush(quiet) {
      hushed = quiet;
      player.sync();
    },
    stop() {
      window.removeEventListener("message", onMessage);
      trailerSound.players.delete(player);
      clearTimeout(patience);
      frame.remove();
    },
  };
  // The trailer page says when the video is really playing, or that it cannot.
  function onMessage(event) {
    const report = event.data?.voxreelTrailer;
    if (event.source !== frame.contentWindow || typeof report !== "string") return;
    if (report === "playing" && !live) {
      live = true;
      clearTimeout(patience);
      frame.classList.add("live");
      onPlaying();
      player.sync();
    } else if (report === "silenced") {
      soundRefused = true;
      player.sync();
    } else if (report === "ended" || report === "blocked" || report.startsWith("error")) {
      onGone();
    }
  }
  window.addEventListener("message", onMessage);
  trailerSound.players.add(player);
  const patience = setTimeout(() => !live && onGone(), PREVIEW_GIVE_UP_MS);
  return player;
}

/** A sound on/off control for a trailer. `tag` is "button", or "span" where a real button cannot nest. */
function muteControl(player, tag, className) {
  const control = h(tag, { class: className, ...(tag === "span" ? { role: "button", tabindex: "-1" } : {}) });
  const draw = () => {
    const sound = trailerSound.on && player.canSound();
    control.replaceChildren(icon(sound ? "volume" : "muted"));
    control.setAttribute("aria-label", sound ? "Mute trailer" : "Unmute trailer");
    control.title = player.canSound() ? (sound ? "Mute trailer" : "Unmute trailer") : "Sound is not available for this trailer";
  };
  control.addEventListener("click", (event) => {
    event.stopPropagation();
    event.preventDefault();
    trailerSound.set(!trailerSound.on);
  });
  player.listeners.add(draw);
  draw();
  return control;
}

let heroTrailer = null;

/** After a pause on a card, plays its trailer inside the enlarged card. */
function attachPreview(node, item) {
  if (!item.tmdbId) return;
  let timer = null;
  let player = null;
  let mute = null;
  const stop = () => {
    clearTimeout(timer);
    timer = null;
    player?.stop();
    mute?.remove();
    if (player) heroTrailer?.hush(false);
    player = null;
    mute = null;
    node.classList.remove("previewing");
  };
  node.addEventListener("pointerenter", (event) => {
    if (event.pointerType === "touch" || calmMotion.matches) return;
    timer = setTimeout(async () => {
      const address = await api.trailer(item).catch(() => null);
      if (!timer || !address || !node.isConnected || player) return;
      player = trailerPlayer(address, {
        onPlaying: () => {
          node.classList.add("previewing");
          heroTrailer?.hush(true);
        },
        onGone: stop,
      });
      mute = muteControl(player, "span", "preview-mute");
      node.append(player.frame, mute);
    }, PREVIEW_DELAY_MS);
  });
  node.addEventListener("pointerleave", stop);
  node.addEventListener("click", stop);
}

/** Plays the title's trailer behind its page, over the backdrop picture. */
function attachHeroTrailer(hero, item) {
  if (!item.tmdbId || calmMotion.matches) return;
  let player = null;
  let mute = null;
  let textToggle = null;
  const holder = h("div", { class: "hero-trailer" });
  const watcher = new MutationObserver(() => document.documentElement.classList.contains("playing") && stop());
  const stop = () => {
    clearTimeout(timer);
    watcher.disconnect();
    player?.stop();
    mute?.remove();
    textToggle?.remove();
    hero.classList.remove("clean");
    holder.remove();
    if (heroTrailer === player) heroTrailer = null;
    player = null;
  };
  const timer = setTimeout(async () => {
    const address = await api.trailer(item).catch(() => null);
    if (!address || !hero.isConnected || document.documentElement.classList.contains("playing")) return;
    player = trailerPlayer(address, {
      onPlaying: () => {
        holder.classList.add("live");
        mute = muteControl(player, "button", "icon-btn hero-mute");
        textToggle = h("button", { class: "btn glass hero-text-toggle", onclick: () => {
          const clean = hero.classList.toggle("clean");
          textToggle.textContent = clean ? "Show text" : "Hide text";
        } }, "Hide text");
        hero.append(textToggle, mute);
      },
      onGone: stop,
    });
    heroTrailer = player;
    holder.append(player.frame);
    hero.querySelector(".art").after(holder);
    watcher.observe(document.documentElement, { attributes: true, attributeFilter: ["class"] });
  }, HERO_TRAILER_DELAY_MS);
  state.cleanup.push(stop);
}

function card(item) {
  const node = h(
    "button",
    { class: "card", "aria-label": item.title, onclick: () => go({ name: "title", id: item.id }) },
    art(item, "wide"),
    overlay(item, true),
    matchChip(item),
    item.flag && h("span", { class: "match flag" }, item.flag),
    !item.inLibrary && onlineBadge(item),
    h("span", { class: "card-title" }, item.title),
    progressBar(item.watchProgress),
    hideControl(item, () => node),
    cardRating(item),
  );
  // The pointer being over the card is tracked here as well as by :hover, which
  // the webview can drop for a moment when the trailer's frame is added under it.
  node.addEventListener("pointerenter", (event) => event.pointerType !== "touch" && node.classList.add("hovered"));
  node.addEventListener("pointerleave", () => node.classList.remove("hovered"));
  attachPreview(node, item);
  return node;
}

const MY_RATING_WORDS = { 2: "You love this", 1: "You like this", [-1]: "Not for you" };

/** A title outside the library says what the viewer made of it, if they rated it, rather than a guess. */
function matchText(item) {
  if (!item.inLibrary && item.myRating) return MY_RATING_WORDS[item.myRating] ?? "";
  return item.match ? `${item.match}% match` : "";
}

function matchChip(item) {
  const words = matchText(item);
  if (!words || item.flag) return null;
  return h("span", { class: `match${!item.inLibrary && item.myRating ? " mine" : ""}` }, words);
}

/**
 * The like controls for a library title, on its card. The card is itself a
 * button, so these are spans acting as buttons, and a press updates them in
 * place rather than redrawing the page under the pointer.
 */
function cardRating(item) {
  if (!item.inLibrary && !item.tmdbId) return null;
  const group = h("span", { class: "card-rate", role: "group", "aria-label": `Rate ${item.title}` });
  const want = async (event) => {
    event.stopPropagation();
    event.preventDefault();
    try {
      await api.setList(item, !item.favourite);
    } catch (error) {
      toast(String(error));
      return;
    }
    item.favourite = !item.favourite;
    const known = state.known.get(item.id);
    if (known) known.favourite = item.favourite;
    else if (item.favourite) state.known.set(item.id, item);
    draw();
  };
  const wantButton = () =>
    h(
      "span",
      {
        class: "card-rate-btn want", role: "button", tabindex: "0", "aria-pressed": String(Boolean(item.favourite)),
        title: item.favourite ? "Remove from Want to watch" : "Want to watch", "aria-label": item.favourite ? "Remove from Want to watch" : "Want to watch",
        onclick: want,
        onkeydown: (event) => (event.key === "Enter" || event.key === " ") && want(event),
      },
      icon(item.favourite ? "check" : "plus"),
    );
  const draw = () =>
    group.replaceChildren(
      wantButton(),
      ...RATINGS.map((choice) => {
        const press = async (event) => {
          event.stopPropagation();
          event.preventDefault();
          const next = item.myRating === choice.value ? 0 : choice.value;
          try {
            await api.rate(item, next);
          } catch (error) {
            toast(String(error));
            return;
          }
          item.myRating = next;
          const known = state.known.get(item.id);
          if (known) known.myRating = next;
          draw();
          const card = group.closest(".card");
          const chip = matchChip(item);
          card?.querySelector(".match:not(.flag)")?.remove();
          if (card && chip) card.prepend(chip);
        };
        return h(
          "span",
          {
            class: `card-rate-btn${choice.flip ? " flip" : ""}`, role: "button", tabindex: "0", title: choice.label, "aria-label": choice.label,
            "aria-pressed": String(item.myRating === choice.value),
            onclick: press,
            onkeydown: (event) => (event.key === "Enter" || event.key === " ") && press(event),
          },
          icon(choice.icon),
        );
      }),
    );
  draw();
  return group;
}

/** The corner mark on a title that is not in the library: when it comes out, if it has not yet. */
function onlineBadge(item) {
  if (item.coming) return h("span", { class: "badge-online coming" }, item.coming);
  const open = (event) => {
    event.stopPropagation();
    event.preventDefault();
    openSources(item);
  };
  return h(
    "span",
    { class: "badge-online", role: "button", tabindex: "0", title: `Find a source for ${item.title}`, onclick: open, onkeydown: (event) => (event.key === "Enter" || event.key === " ") && open(event) },
    "Find source",
  );
}

/**
 * A small "Not interested" control for a title outside the library. It sits
 * inside a card that is itself a button, so it is a span acting as one.
 */
function hideControl(item, holder) {
  if (item.inLibrary || !item.tmdbId) return null;
  const press = async (event) => {
    event.stopPropagation();
    event.preventDefault();
    try {
      await api.hide(item);
    } catch (error) {
      toast(String(error));
      return;
    }
    state.known.delete(item.id);
    const node = holder();
    node.classList.add("leaving");
    setTimeout(() => node.remove(), calmMotion.matches ? 0 : 320);
    toast(`You will not be shown ${item.title} again. Hidden titles can be brought back in Settings.`);
  };
  return h(
    "span",
    {
      class: "card-hide", role: "button", tabindex: "0", title: "Not interested", "aria-label": `Not interested in ${item.title}`,
      onclick: press,
      onkeydown: (event) => (event.key === "Enter" || event.key === " ") && press(event),
    },
    icon("close"),
  );
}

/**
 * A titled strip of cards. "Show more" opens the whole row as a page with
 * related titles under it, or goes to `more` when that names a route instead.
 */
function row(heading, items, note, more = null) {
  if (!items.length) return null;
  const showMore = (more || items.some((item) => item.tmdbId) || items.length > ROW_LIMIT) && h("button", { class: "row-more", "aria-label": `Show more: ${heading}`, onclick: () => go(more ?? { name: "more", heading, items }) }, "Show more", h("i", {}));
  return h(
    "section",
    { class: "row" },
    h("h2", { class: "row-title" }, h("span", { class: "row-name" }, heading, note && h("span", { class: "row-note" }, note)), showMore),
    stripWithArrows(items.slice(0, ROW_LIMIT).map(card)),
  );
}

const STRIP_GAP = 16;

/** A sideways-scrolling strip with previous/next buttons that appear when there is more to see. */
function stripWithArrows(cards) {
  const strip = h("div", { class: "strip" }, cards);
  // Arrows land on a card's edge; free scrolling is left exactly where it stops.
  const move = (direction) => {
    const step = (strip.firstElementChild?.offsetWidth ?? 300) + STRIP_GAP;
    const whole = Math.max(1, Math.floor((strip.clientWidth * 0.85) / step));
    const target = (Math.round(strip.scrollLeft / step) + direction * whole) * step;
    strip.scrollTo({ left: target, behavior: "smooth" });
  };
  const previous = h("button", { class: "strip-arrow previous", "aria-label": "Previous titles", onclick: () => move(-1) }, h("i", {}));
  const next = h("button", { class: "strip-arrow next", "aria-label": "More titles", onclick: () => move(1) }, h("i", {}));
  const sync = () => {
    const spare = strip.scrollWidth - strip.clientWidth;
    previous.classList.toggle("off", strip.scrollLeft < 8);
    next.classList.toggle("off", spare - strip.scrollLeft < 8);
  };
  strip.addEventListener("scroll", sync, { passive: true });
  // Sizes are only known once the strip is on the page, and change with the window.
  new ResizeObserver(sync).observe(strip);
  return h("div", { class: "strip-wrap" }, previous, strip, next);
}

/** Fills the Home row of suggested titles the library does not have yet. */
async function loadOnlineSuggestions(holder) {
  let items;
  try {
    items = await api.suggestions();
  } catch {
    return;
  }
  if (!holder.isConnected || !items.length) return;
  for (const item of items) state.known.set(item.id, item);
  const strongest = items.find((item) => item.because)?.because;
  const section = row("You might like", items, strongest ? `Not in your library · because you liked ${strongest} and more` : "Not in your library");
  if (section) holder.replaceChildren(section);
}

/**
 * Fills a holder with charts of titles the library does not have. `kinds`
 * limits it to the rows that belong on one tab.
 */
async function loadDiscover(holder, kinds = null) {
  let rows;
  try {
    rows = await api.discover();
  } catch {
    return;
  }
  if (!holder.isConnected) return;
  const wanted = rows.filter((entry) => !kinds || kinds.includes(entry.kind));
  for (const entry of wanted) for (const item of entry.items) state.known.set(item.id, item);
  const sections = wanted.map((entry) => row(entry.heading, entry.items, "Not in your library")).filter(Boolean);
  if (!sections.length) return;
  holder.replaceChildren(...(kinds ? [h("h2", { class: "discover-title" }, "Find something new")] : []), ...sections);
}

/** Library series with an episode out that the library lacks, the ones being watched first. */
function yourNewEpisodesRow() {
  const watching = (t) => Number(Boolean(t.resume)) * 2 + Number(t.watchProgress > 0);
  const items = state.titles
    .filter((t) => state.newEpisodes.has(t.id))
    .sort((a, b) => watching(b) - watching(a))
    .map((t) => {
      const entry = state.newEpisodes.get(t.id);
      return { ...t, flag: `${newEpisodeTag(entry)}${airedOn(entry.airDate) || " is out"}`, match: 0 };
    });
  return row("New episodes of your shows", items, "Out now and not in your library yet · shows you are watching first");
}

/** Rows for what `api.newReleases()` returned, with each series tagged with its newest episode. */
function releaseSections(found) {
  return found.map((entry) => {
    const items = entry.items.map((item) => {
      // A title already in the library opens as the library copy.
      const mine = state.titles.find((t) => t.tmdbId === item.tmdbId && t.kind === item.kind);
      const flag = item.aired ? `${newEpisodeTag(item.aired)}${airedOn(item.aired.airDate)}` : "";
      return { ...(mine ?? item), flag, match: 0 };
    });
    for (const item of items) if (!state.known.has(item.id)) state.known.set(item.id, item);
    return row(entry.heading, items, entry.kind === "movie" ? "" : "Newest episode out and the day it came out");
  }).filter(Boolean);
}

/** Fills a holder on the home page with the newly released rows. */
async function loadReleases(holder) {
  const found = await api.newReleases().catch(() => []);
  if (!holder.isConnected) return;
  const sections = releaseSections(found);
  if (sections.length) holder.replaceChildren(...sections);
}

/* ---------- Discover ---------- */

const FOR_YOU = "For you";
const NEWLY_RELEASED = "Newly released";
const COMING_UP = "Coming up";
const platformRowsCache = new Map();

function discoverScreen() {
  const chips = h("div", { class: "chips", role: "group", "aria-label": "Where to look" });
  const rows = h("div", { class: "rows discover" });
  let ticket = 0;

  const skeleton = () => h("section", { class: "row" }, h("div", { class: "strip" }, Array.from({ length: 5 }, () => h("div", { class: "skeleton card-shape" }))));
  const note = (text) => h("p", { class: "note", style: "margin:0 var(--pad)" }, text);

  async function forYou(mine) {
    const [suggested, charts] = await Promise.all([api.suggestions().catch(() => []), api.discover().catch(() => [])]);
    if (mine !== ticket || !rows.isConnected) return;
    for (const item of [...suggested, ...charts.flatMap((entry) => entry.items)]) state.known.set(item.id, item);
    const strongest = suggested.find((item) => item.because)?.because;
    const sections = [
      row("You might like", suggested, strongest ? `Because you liked ${strongest} and more` : ""),
      ...charts.map((entry) => row(entry.heading, entry.items)),
    ].filter(Boolean);
    rows.replaceChildren(...(sections.length ? sections : [note(isApp ? "Nothing to show yet. Discover needs a TMDB key (Settings) and an internet connection." : "Nothing to show.")]));
  }

  async function released(mine) {
    let found;
    try {
      found = await api.newReleases();
    } catch (error) {
      if (mine === ticket) rows.replaceChildren(note(`New releases could not be loaded: ${error}`));
      return;
    }
    if (mine !== ticket || !rows.isConnected) return;
    const sections = [yourNewEpisodesRow(), ...releaseSections(found)].filter(Boolean);
    rows.replaceChildren(...(sections.length ? sections : [note(isApp ? "Nothing to show yet. New releases need a TMDB key (Settings) and an internet connection." : "Nothing to show.")]));
  }

  async function comingUp(mine) {
    let found;
    try {
      [found] = await Promise.all([api.upcoming(), loadWanted()]);
    } catch (error) {
      if (mine === ticket) rows.replaceChildren(note(`What is coming up could not be loaded: ${error}`));
      return;
    }
    if (mine !== ticket || !rows.isConnected) return;
    const local = (item) => state.titles.find((t) => t.tmdbId === item.tmdbId && t.kind === item.kind);
    const due = found.map((item) => ({ ...(local(item) ?? item), flag: [item.label, dueText(item.date)].filter(Boolean).join(" · "), match: 0 }));
    const wanted = [...state.wanted.values()].map((entry) => {
      const kind = entry.kind === "show" ? "Series" : "Film";
      const mine = state.titles.find((t) => t.tmdbId === entry.tmdb_id && t.kind === kind);
      const known = state.known.get(entry.key);
      const item = mine ?? known ?? { id: entry.key, tmdbId: entry.tmdb_id, title: entry.name, kind, year: entry.year, poster: entry.poster, backdrop: entry.poster, description: "", genre: "", genres: [], rating: "", inLibrary: false, colours: ["#2a2a33", "#1b1b21", "#0b0b0e"] };
      return { ...item, flag: kind !== "Series" ? "Waiting for a release" : entry.everything ? "Getting every episode" : "Following", match: 0 };
    });
    for (const item of [...due, ...wanted]) if (!state.known.has(item.id)) state.known.set(item.id, item);
    const sections = [
      row("Coming up", due, "Next episodes of your shows, soonest first"),
      row("Fetched automatically", wanted, "Open one to stop following it"),
    ].filter(Boolean);
    rows.replaceChildren(
      ...(sections.length
        ? sections
        : [note("Nothing announced yet. Follow a show and its next episode appears here with its date.")]),
    );
  }

  async function platform(name, mine) {
    let found = platformRowsCache.get(name);
    if (!found) {
      try {
        found = await api.platformRows(name);
        platformRowsCache.set(name, found);
      } catch (error) {
        if (mine === ticket) rows.replaceChildren(note(`${name} could not be loaded: ${error}`));
        return;
      }
    }
    if (mine !== ticket || !rows.isConnected) return;
    for (const item of found.flatMap((entry) => entry.items)) state.known.set(item.id, item);
    const sections = found.map((entry) => row(entry.heading, entry.items)).filter(Boolean);
    rows.replaceChildren(...(sections.length ? sections : [note(`Nothing new found for ${name}.`)]));
  }

  function pick(name) {
    state.discoverTab = name;
    for (const chip of chips.children) chip.setAttribute("aria-pressed", String(chip.textContent === name));
    rows.replaceChildren(skeleton(), skeleton());
    const mine = ++ticket;
    if (name === FOR_YOU) forYou(mine);
    else if (name === NEWLY_RELEASED) released(mine);
    else if (name === COMING_UP) comingUp(mine);
    else platform(name, mine);
  }

  const chip = (name) => h("button", { class: "chip", "aria-pressed": "false", onclick: () => pick(name) }, name);
  chips.append(chip(FOR_YOU), chip(NEWLY_RELEASED), chip(COMING_UP));
  api.platforms().then((names) => {
    chips.append(...names.map(chip));
    for (const node of chips.children) node.setAttribute("aria-pressed", String(node.textContent === (state.discoverTab ?? FOR_YOU)));
  }).catch(() => {});
  // The rows fill in once the screen is on the page.
  queueMicrotask(() => setTimeout(() => pick(state.discoverTab ?? FOR_YOU), 0));

  return h(
    "div",
    {},
    h("div", { class: "page", style: "padding-bottom:0" }, h("h1", { class: "page-title" }, "Discover"), h("p", { class: "page-sub" }, "Films and shows you do not have yet. Open one to find sources."), h("div", { style: "margin-top:24px" }, chips)),
    rows,
  );
}

/**
 * The download entry for a title. A download is keyed by where it was started
 * from, so a title found online and later filed into the library is matched
 * through its TMDB id as well.
 */
function downloadOf(item) {
  const all = api.downloads();
  const kind = item.kind === "Series" ? "show" : "movie";
  const found = [all.get(item.id) ?? all.get(String(item.id)), item.tmdbId ? all.get(`tmdb:${kind}:${item.tmdbId}`) : undefined].filter(Boolean);
  const [first, second] = [...new Set(found)];
  if (!second) return first;
  // Started once from search and once from the library: show them as one queue.
  return { ...first, queue: [...(first.queue ?? []), { ...second, queue: [] }, ...(second.queue ?? [])] };
}

/** The title a download belongs to, when it is one the app can open. */
function titleOfDownload(download) {
  const direct = state.known.get(download.titleId) ?? state.known.get(Number(download.titleId));
  if (direct) return direct;
  const [, kind, tmdbId] = /^tmdb:(show|movie):(\d+)$/.exec(download.titleId) ?? [];
  if (!tmdbId) return null;
  return state.titles.find((t) => t.tmdbId === Number(tmdbId) && (t.kind === "Series") === (kind === "show")) ?? null;
}

/* ---------- Downloads page ---------- */

/** The title a download is for, made up from the download itself when the library and searches do not know it. */
function itemOfDownload(download) {
  const known = titleOfDownload(download);
  if (known) return known;
  return {
    id: download.titleId, tmdbId: download.tmdbId ?? null, title: download.name, kind: download.kind === "show" ? "Series" : "Film", year: download.year ?? null,
    inLibrary: false, anime: false, description: "", genre: "", genres: [], rating: "", colours: ["#2a2a33", "#1b1b21", "#0b0b0e"],
  };
}

/**
 * Opens the sources for a download that failed or is crawling. Choosing one
 * there starts it and takes the old download away.
 */
function tryOtherSource(download) {
  const item = itemOfDownload(download);
  if (!state.known.has(item.id)) state.known.set(item.id, item);
  state.replacing = { id: download.id, titleId: item.id, release: download.release, failed: download.state === "failed" };
  openSources(item);
}

function otherSourceButton(download, className = "dl-cancel") {
  if (!isApp || !(download.state === "failed" || download.slow)) return null;
  return h("button", { class: className, title: "Look for another release of this and swap to it", onclick: () => tryOtherSource(download) }, "Try a different source");
}

function downloadEntry(download) {
  const title = titleOfDownload(download);
  const stub = { title: download.name };
  const failed = download.state === "failed";
  const queued = download.state === "queued";
  const stateText = failed ? "Failed" : queued ? "Queued" : `${downloadState(download)} · ${download.percent}%`;
  const paused = download.state === "paused";
  return h(
    "li",
    { class: `dl-entry${failed ? " failed" : ""}`, "data-id": download.id, "data-state": download.state },
    dragHandle(download),
    h(
      "div",
      { class: "dl-entry-text" },
      title
        ? h("button", { class: "dl-entry-name link", onclick: () => go({ name: "title", id: title.id }) }, download.name)
        : h("span", { class: "dl-entry-name" }, download.name),
      download.release && h("span", { class: "dl-release", style: "margin:0" }, download.release),
      h("span", { class: "queue-meta" }, [stateText, downloadMeta(download), download.slow && "Slow: few people are sharing this release", failed && (download.error || "The download stopped unexpectedly.")].filter(Boolean).join(" · ")),
      !failed && !queued && h("div", { class: `dl-bar${paused ? " paused" : ""}` }, h("i", { style: `width:${download.percent}%` })),
    ),
    otherSourceButton(download),
    failed && h("button", { class: "dl-cancel", onclick: () => retryDownload(download) }, "Try again"),
    firstButton(download),
    !failed && pauseButton(download),
    h("button", { class: "dl-cancel", onclick: () => cancelDownload(title ?? stub, download) }, failed ? "Dismiss" : queued ? "Remove" : "Cancel"),
  );
}

/** Set while a download is being dragged, or its new order is being saved; the list is not redrawn then. */
let draggingDownload = false;

/**
 * A grip for dragging a download up or down the list. The row follows the
 * pointer by swapping places with its neighbours, and the order is saved on
 * letting go. Arrow keys on the grip move it one place.
 */
function dragHandle(download) {
  const save = async (list, row) => {
    const ids = [...list.querySelectorAll(".dl-entry[data-id]")].map((entry) => entry.dataset.id);
    // A waiting download dropped above a running one is meant to run now.
    const above = [...list.children].slice([...list.children].indexOf(row) + 1).some((entry) => ["downloading", "finishing"].includes(entry.dataset.state));
    try {
      await api.reorderDownloads(ids);
      if (row.dataset.state === "queued" && above) await api.downloadFirst(download.id);
    } catch (error) {
      toast(String(error));
    }
    draggingDownload = false;
    drawDownloads(list);
  };
  const grip = h("button", { class: "dl-grip", "aria-label": `Move ${download.name} up or down`, title: "Drag to reorder" }, h("i", {}), h("i", {}), h("i", {}));
  grip.addEventListener("pointerdown", (event) => {
    if (event.button !== 0) return;
    const row = grip.closest(".dl-entry");
    const list = row.parentNode;
    const rows = [...list.querySelectorAll(".dl-entry[data-id]")];
    if (rows.length < 2) return;
    event.preventDefault();
    grip.setPointerCapture(event.pointerId);
    draggingDownload = true;
    // The rows stay where they are in the page while dragging and are only shifted by eye:
    // the dragged one follows the pointer, the ones it passes slide out of its way.
    const from = rows.indexOf(row);
    const boxes = rows.map((entry) => entry.getBoundingClientRect());
    const step = rows.length > 1 ? Math.abs(boxes[1].top - boxes[0].top) : boxes[0].height;
    const [lowest, highest] = [boxes[0].top - boxes[from].top, boxes[rows.length - 1].top - boxes[from].top];
    const startY = event.clientY;
    // The page can scroll under a held row (wheel, or the pointer near an edge); the row stays with the pointer.
    const screen = $("screen");
    const startScroll = screen.scrollTop;
    let pointerY = startY;
    let edging = 0;
    let to = from;
    row.classList.add("dragging");
    list.classList.add("reordering");
    const move = (moved) => {
      if (moved?.clientY != null) pointerY = moved.clientY;
      const shift = Math.min(highest + step / 2, Math.max(lowest - step / 2, pointerY - startY + screen.scrollTop - startScroll));
      row.style.transform = `translateY(${shift}px)`;
      const centre = boxes[from].top + boxes[from].height / 2 + shift;
      to = rows.filter((entry, index) => index !== from && boxes[index].top + boxes[index].height / 2 < centre).length;
      rows.forEach((entry, index) => {
        if (index === from) return;
        const passed = from < to ? index > from && index <= to : index < from && index >= to;
        entry.style.transform = passed ? `translateY(${from < to ? -step : step}px)` : "";
      });
    };
    const EDGE = 70;
    const creep = () => {
      const view = screen.getBoundingClientRect();
      const pull = pointerY < view.top + EDGE ? pointerY - (view.top + EDGE) : pointerY > view.bottom - EDGE ? pointerY - (view.bottom - EDGE) : 0;
      if (pull) screen.scrollTop += Math.max(-18, Math.min(18, pull / 4));
      edging = requestAnimationFrame(creep);
    };
    edging = requestAnimationFrame(creep);
    const scrolled = () => move();
    screen.addEventListener("scroll", scrolled, { passive: true });
    const drop = () => {
      cancelAnimationFrame(edging);
      screen.removeEventListener("scroll", scrolled);
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", drop);
      window.removeEventListener("pointercancel", drop);
      list.classList.remove("reordering");
      row.classList.remove("dragging");
      for (const entry of rows) entry.style.transform = "";
      if (to !== from) list.insertBefore(row, from < to ? rows[to].nextSibling : rows[to]);
      save(list, row);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", drop);
    window.addEventListener("pointercancel", drop);
  });
  grip.addEventListener("keydown", (event) => {
    if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
    const row = grip.closest(".dl-entry");
    const other = event.key === "ArrowUp" ? row.previousElementSibling : row.nextElementSibling;
    if (!other?.dataset.id) return;
    event.preventDefault();
    draggingDownload = true;
    row.parentNode.insertBefore(row, event.key === "ArrowUp" ? other : other.nextSibling);
    save(row.parentNode, row);
  });
  return grip;
}

function drawDownloads(list) {
  if (draggingDownload) return;
  const every = [...api.downloads().values()].flatMap((d) => [d, ...(d.queue ?? [])]);
  const rank = (d) => ({ paused: 1, queued: 2, failed: 3 })[d.state] ?? 0;
  const bar = $("downloads-bar");
  if (bar) {
    const [pausable, resumable] = [every.some((d) => !["paused", "failed"].includes(d.state)), every.some((d) => d.state === "paused")];
    bar.querySelector("[data-all=pause]").hidden = !pausable;
    bar.querySelector("[data-all=resume]").hidden = !resumable;
  }
  const sorted = every.map((d, i) => ({ d, i })).sort((a, b) => rank(a.d) - rank(b.d) || (a.d.place ?? 0) - (b.d.place ?? 0) || a.i - b.i).map((x) => x.d);
  // Keep keyboard focus where it was across the once-a-second redraw.
  const focused = document.activeElement?.closest?.("#downloads-list") ? [...list.querySelectorAll("button")].indexOf(document.activeElement) : -1;
  list.replaceChildren(
    ...(sorted.length ? sorted.map(downloadEntry) : [h("li", { class: "note" }, "Nothing is downloading. Open a film or show and choose Find sources to start one.")]),
  );
  if (focused >= 0) list.querySelectorAll("button")[focused]?.focus();
}

function downloadsScreen() {
  const list = h("ul", { class: "dl-list", id: "downloads-list" });
  const all = (paused) => api.pauseAll(paused).catch((error) => toast(String(error)));
  const limit = dropdown({
    label: "Downloads at once",
    options: [1, 2, 3, 4, 5, 6].map((n) => ({ value: String(n), label: `${n} at once` })),
    value: "2",
    onChange: (value) => api.setMaxDownloads(Number(value)).catch((error) => toast(String(error))),
  });
  api.maxDownloads().then((count) => limit.setOptions([1, 2, 3, 4, 5, 6].map((n) => ({ value: String(n), label: `${n} at once` })), String(count))).catch(() => {});
  const bar = h(
    "div",
    { class: "downloads-bar", id: "downloads-bar" },
    h("button", { class: "btn small glass", "data-all": "pause", onclick: () => all(true) }, "Pause all"),
    h("button", { class: "btn small glass", "data-all": "resume", onclick: () => all(false) }, "Resume all"),
    h("span", { class: "downloads-limit" }, limit),
  );
  const space = h("p", { class: "downloads-space", role: "status" });
  api.diskSpace().then((drives) => {
    const gb = (bytes) => `${(bytes / 1073741824).toFixed(bytes < 10 * 1073741824 ? 1 : 0)} GB`;
    const seen = new Set();
    const parts = drives
      // Folders on one drive report the same numbers; say it once.
      .filter((drive) => !seen.has(`${drive.free}:${drive.total}`) && seen.add(`${drive.free}:${drive.total}`))
      .map((drive) => `${gb(drive.free)} free of ${gb(drive.total)} (${drives.filter((d) => d.free === drive.free && d.total === drive.total).map((d) => (d.kind === "show" ? "shows" : "films")).join(" and ")})`);
    const low = drives.some((drive) => drive.free < 5 * 1073741824);
    space.textContent = parts.length ? `Disk space: ${parts.join(" · ")}${low ? ". Under 5 GB left, so downloads wait until there is more room." : ""}` : "";
    space.classList.toggle("low", low);
  }).catch(() => {});
  const page = h(
    "div",
    { class: "page" },
    h("h1", { class: "page-title" }, "Downloads"),
    h("p", { class: "page-sub" }, "The rest wait their turn in the order shown. Paused downloads keep what they have and stay paused until you resume them."),
    bar,
    space,
    list,
  );
  // The bar's buttons are looked up by id, so draw once everything exists.
  queueMicrotask(() => drawDownloads(list));
  drawDownloads(list);
  return page;
}

function downloadLabel(item) {
  const download = downloadOf(item);
  if (download?.state === "failed") return "Download failed";
  if (download?.state === "queued") return "Queued";
  if (download?.state === "paused") return `Paused ${download.percent}%`;
  return download ? `Downloading ${download.percent}%` : "Find sources";
}

function sourcesButton(item) {
  const busy = Boolean(downloadOf(item));
  return h(
    "button",
    {
      class: `btn small wide${busy ? " busy" : ""}`,
      "data-dl": item.id,
      onclick: () => (Boolean(downloadOf(item)) ? go({ name: "title", id: item.id }) : openSources(item)),
    },
    downloadLabel(item),
  );
}

function poster(item, index, online = false) {
  let cell = null;
  return h(
    "div",
    { class: "poster-cell stagger", style: `--i:${index}` },
    cell = h(
      "button",
      { class: `poster${online ? " online" : ""}`, "aria-label": item.title, onclick: () => openFromGrid(item) },
      art(item, "poster"),
      online ? onlineBadge(item) : overlay(item, false),
      !online && progressBar(item.watchProgress),
      online && hideControl(item, () => cell.parentNode),
    ),
    h("div", {}, h("div", { class: "poster-name" }, item.title), h("div", { class: "poster-meta" }, [item.year, item.kind].filter(Boolean).join(" · "))),
    online && sourcesButton(item),
  );
}

function openFromGrid(item) {
  if (state.route.name === "search") rememberSearch(state.search.query);
  go({ name: "title", id: item.id });
}

function emptyState(heading, body, action) {
  return h(
    "div",
    { class: "empty" },
    h("h2", {}, heading),
    h("p", {}, body),
    action && h("button", { class: "btn primary", onclick: action.run }, action.label),
  );
}

function gridScreen(heading, items, emptyText, discoverKinds = null) {
  const page = h(
    "div",
    { class: "page" },
    h("h1", { class: "page-title" }, heading),
    h("p", { class: "page-sub" }, items.length ? `${items.length} title${items.length === 1 ? "" : "s"}` : emptyText),
    h("div", { class: "poster-grid", style: "margin-top:32px" }, items.map((item, i) => poster(item, i, item.inLibrary === false))),
  );
  if (!discoverKinds) return page;
  const discover = h("div", { class: "rows discover" });
  loadDiscover(discover, discoverKinds);
  return h("div", {}, page, discover);
}

/** A whole row as a page: everything that was in it, then titles that go with those. */
const RELATED_PLACEHOLDERS = 12;

function moreScreen({ heading, items }) {
  for (const item of items) state.known.set(item.id, item);
  const related = h("div", { class: "poster-grid" }, Array.from({ length: RELATED_PLACEHOLDERS }, () => h("div", { class: "skeleton poster-shape" })));
  const relatedHead = h("h2", { class: "more-head" }, "Related titles", h("span", { class: "row-note" }, "Not in your library"));
  const section = h("section", { class: "more-related" }, relatedHead, related);
  api
    .related(items)
    .then((found) => {
      if (!section.isConnected) return;
      const shown = new Set(items.map((item) => item.id));
      const fresh = found.filter((item) => !shown.has(item.id));
      for (const item of fresh) state.known.set(item.id, item);
      if (!fresh.length) return section.remove();
      related.replaceChildren(...fresh.map((item, i) => poster(item, i, true)));
    })
    .catch((error) => related.replaceChildren(h("p", { class: "note" }, `Related titles could not be loaded: ${error}`)));
  return h(
    "div",
    { class: "page" },
    h("h1", { class: "page-title" }, heading),
    h("p", { class: "page-sub" }, `${items.length} title${items.length === 1 ? "" : "s"}`),
    h("div", { class: "poster-grid", style: "margin-top:32px" }, items.map((item, i) => poster(item, i, item.inLibrary === false))),
    section,
  );
}

/* ---------- Home ---------- */

function featuredTitles(library) {
  const score = (t) => (t.label ? 4 : 0) + (t.backdrop ? 2 : 0) + (t.justDownloaded ? 2 : 0) + (t.resume ? 1 : 0);
  return [...library].sort((a, b) => score(b) - score(a) || (b.addedAt ?? 0) - (a.addedAt ?? 0)).slice(0, 3);
}

function bannerLabel(item) {
  if (item.label) return item.label;
  if (item.justDownloaded) return `Just downloaded · ${item.kind}`;
  if (item.resume) return `Continue watching · ${item.kind}`;
  return `${item.genre || "In your library"} · ${item.kind}`;
}

function banner(featured) {
  const layers = featured.map((item) => h("div", { class: "banner-layer" }, art(item, "wide")));
  const text = h("div", { class: "banner-text", "aria-live": "polite" });
  const dots = featured.map((item, i) =>
    h("button", { class: "dot", "aria-label": `Show ${item.title}`, onclick: () => show(i, true) }, h("i", {})),
  );
  let current = -1;
  let timer;

  function show(index, restart = false) {
    if (index === current) return;
    current = index;
    const item = featured[index];
    layers.forEach((layer, i) => layer.classList.toggle("active", i === index));
    dots.forEach((dot, i) => dot.setAttribute("aria-current", String(i === index)));
    text.replaceChildren(
      h("div", { class: "eyebrow", style: "--i:0" }, bannerLabel(item)),
      h("h1", { class: "banner-title", style: "--i:1" }, item.title),
      h("p", { class: "banner-desc", style: "--i:2" }, item.description || metaText(item)),
      h(
        "div",
        { class: "banner-actions", style: "--i:3" },
        h("button", { class: "btn primary", onclick: () => playTitle(item) }, icon("play"), item.resume ? "Resume" : "Play"),
        h("button", { class: "btn glass", onclick: () => go({ name: "title", id: item.id }) }, icon("info"), "More info"),
      ),
    );
    if (restart) schedule();
  }

  function schedule() {
    clearInterval(timer);
    if (featured.length > 1) timer = setInterval(() => show((current + 1) % featured.length), BANNER_MS);
  }

  show(0);
  schedule();
  state.cleanup.push(() => clearInterval(timer));
  return h("section", { class: "banner", "aria-label": "Featured" }, layers, text, featured.length > 1 && h("div", { class: "dots" }, dots));
}

function homeScreen() {
  const library = state.titles;
  if (!library.length && isApp && !state.hasFolders) return welcomeScreen(refresh);
  if (!library.length) {
    // Folders are set up but hold nothing yet: point at the ways to fill them.
    const discover = h("div", { class: "rows discover" });
    loadDiscover(discover);
    return h(
      "div",
      {},
      h(
      "div",
      { class: "empty" },
      h("h2", {}, "Your library is ready, and empty"),
      h("p", {}, "No video files were found in your folders yet. Search for a film or show to add, or copy files into the folders and they appear the next time Voxreel starts."),
      h(
        "div",
        { class: "welcome-actions", style: "justify-content:center" },
        h("button", { class: "btn primary", onclick: () => go({ name: "search" }) }, icon("search"), "Search for something to add"),
        isApp && h("button", { class: "btn", onclick: () => go({ name: "settings" }) }, "Open Settings"),
      ),
      ),
      discover,
    );
  }
  const discoverHolder = h("div", {});
  loadDiscover(discoverHolder);
  const releasesHolder = h("div", {});
  queueMicrotask(() => setTimeout(() => loadReleases(releasesHolder), 0));
  const suggested = suggest(library, library);
  const onlineHolder = h("div", {});
  loadOnlineSuggestions(onlineHolder);
  const trending = [...library].sort((a, b) => Number(b.resume) - Number(a.resume) || (b.addedAt ?? 0) - (a.addedAt ?? 0));
  return h(
    "div",
    {},
    banner(featuredTitles(library)),
    h(
      "div",
      { class: "rows" },
      row("Continue watching", library.filter((t) => t.resume)),
      yourNewEpisodesRow(),
      releasesHolder,
      row("Suggested for you", suggested, "Based on what you rated, listed and watched"),
      onlineHolder,
      row("Just downloaded", library.filter((t) => t.justDownloaded)),
      row("Trending in your library", trending),
      row("Series", library.filter((t) => t.kind === "Series"), "", { name: "shows" }),
      row("Films", library.filter((t) => t.kind === "Film"), "", { name: "films" }),
      row("Anime", library.filter((t) => t.anime), "", { name: "anime" }),
      discoverHolder,
    ),
  );
}

/* ---------- Search ---------- */

function recentSearches() {
  try {
    const saved = JSON.parse(localStorage.getItem(RECENT_KEY) ?? "null");
    if (Array.isArray(saved)) return saved;
  } catch {
    // Storage unavailable: fall through to the defaults.
  }
  return isApp ? [] : ["lighthouse", "harbour", "sci-fi"];
}

function rememberSearch(query) {
  const term = query.trim();
  if (!term) return;
  const next = [term, ...recentSearches().filter((q) => q.toLowerCase() !== term.toLowerCase())].slice(0, RECENT_LIMIT);
  try {
    localStorage.setItem(RECENT_KEY, JSON.stringify(next));
  } catch {
    // Not being able to remember a search is harmless.
  }
}

function matchesSearch(item) {
  const { query, filter } = state.search;
  if (filter === "Shows" && item.kind !== "Series") return false;
  if (filter === "Films" && item.kind !== "Film") return false;
  if (filter === "Anime" && !item.anime) return false;
  const needle = query.trim().toLowerCase();
  return item.title.toLowerCase().includes(needle) || item.genres.some((g) => g.toLowerCase().includes(needle));
}

function searchScreen() {
  const search = state.search;
  // The box in the top bar is the search box; this page is what it found.
  const input = $("top-search");
  const clear = $("top-search-clear");
  input.value = search.query;
  const chips = h("div", { class: "chips", role: "group", "aria-label": "Filter results" });
  const results = h("div", { id: "search-results" });

  function setQuery(value) {
    search.query = value;
    input.value = value;
    input.focus();
    runSearch();
  }

  function drawChips() {
    chips.replaceChildren(
      ...FILTERS.map((name) =>
        h("button", { class: "chip", "aria-pressed": String(search.filter === name), onclick: () => { search.filter = name; drawChips(); runSearch(); } }, name),
      ),
    );
  }

  function runSearch() {
    clear.hidden = !search.query;
    const ticket = ++search.ticket;
    const query = search.query.trim();
    search.online = [];
    search.onlineState = query && api.onlineSearch ? "loading" : "idle";
    drawResults(results, setQuery);
    if (search.onlineState !== "loading") return;
    api
      .searchOnline(query, search.filter)
      .then((found) => {
        if (ticket !== search.ticket) return;
        for (const item of found) state.known.set(item.id, item);
        search.online = found;
        search.onlineState = "done";
        drawOnline();
      })
      .catch((error) => {
        if (ticket !== search.ticket) return;
        search.onlineError = String(error);
        search.onlineState = "error";
        drawOnline();
      });
  }

  search.onType = runSearch;
  search.setQuery = setQuery;
  state.cleanup.push(() => { search.onType = null; search.setQuery = null; });
  drawChips();
  runSearch();

  return h(
    "div",
    { class: "page" },
    h("h1", { class: "page-title" }, "Search"),
    h("p", { class: "page-sub", style: "margin-bottom:24px" }, "Type in the box at the top to find something in your library, or look for it online."),
    chips,
    results,
  );
}

function drawResults(results, setQuery) {
  const { query } = state.search;
  if (!query.trim()) {
    const recent = recentSearches();
    const genres = [...new Set(state.titles.flatMap((t) => t.genres))].sort();
    results.replaceChildren(
      recent.length ? h("h2", { class: "section-title" }, "Recent searches") : "",
      h("div", { class: "chips" }, recent.map((term) => h("button", { class: "chip", onclick: () => setQuery(term) }, term))),
      genres.length ? h("h2", { class: "section-title" }, "Browse by genre") : "",
      h("div", { class: "genre-grid" }, genres.map((genre, i) => genreTile(genre, i, setQuery))),
    );
    return;
  }
  const hits = state.titles.filter(matchesSearch);
  results.replaceChildren(
    h("h2", { class: "section-title" }, "In your library", h("span", { class: "count" }, `(${hits.length})`)),
    hits.length
      ? h("div", { class: "poster-grid" }, hits.map((item, i) => poster(item, i)))
      : h("p", { class: "note" }, `Nothing in your library matches “${query.trim()}”.`),
    h("h2", { class: "section-title" }, "Not in your library"),
    h("div", { id: "online-results" }),
  );
  drawOnline();
}

function drawOnline() {
  const box = $("online-results");
  if (!box) return;
  const { onlineState, online, query } = state.search;
  if (onlineState === "error") {
    box.replaceChildren(h("p", { class: "note" }, `Online search failed: ${state.search.onlineError}`));
  } else if (onlineState === "loading") {
    box.replaceChildren(h("div", { class: "poster-grid", "aria-label": "Searching your indexers" }, Array.from({ length: 6 }, () => h("div", { class: "skeleton poster-shape" }))));
  } else if (!online.length) {
    box.replaceChildren(h("p", { class: "note" }, `No matches online either for “${query.trim()}”. Try a shorter search.`));
  } else {
    // Without a TMDB key the results are just the typed text, not real titles.
    const plainText = isApp && online.some((item) => !item.tmdbId);
    box.replaceChildren(
      ...[plainText &&
        h(
          "div",
          { class: "key-hint" },
          h("p", {}, "These search your indexers for exactly what you typed. Add a free TMDB key to see real shows and films here, with posters and descriptions."),
          h("button", { class: "btn small", onclick: () => go({ name: "settings" }) }, "Add TMDB key"),
        ),
      h("div", { class: "poster-grid" }, online.map((item, i) => poster(item, i, true)))].filter(Boolean),
    );
  }
}

function genreTile(genre, index, setQuery) {
  const sample = state.titles.find((t) => t.genres.includes(genre));
  const [c1, , c3] = sample.colours;
  return h("button", { class: "genre-tile stagger", style: `--i:${index};--c1:${c1};--c3:${c3}`, onclick: () => setQuery(genre) }, genre);
}

/* ---------- Title detail ---------- */

function nextUp(episodes) {
  // Specials (season 0) are only offered once the numbered episodes are done.
  const regular = episodes.filter((e) => e.season !== 0);
  return episodes.find((e) => e.progress > 0 && e.progress < 1) ?? regular.find((e) => !e.watched) ?? episodes.find((e) => !e.watched) ?? regular[0] ?? episodes[0];
}

function episodeTag(episode) {
  if (episode.number == null) return "";
  return episode.season === 0 ? `Special ${episode.number}` : `S${episode.season} · E${episode.number}`;
}

async function playTitle(item, detail, episode) {
  if (!item.inLibrary) return openSources(item);
  if (!api.canPlay) {
    toast("Playback runs in the desktop app. This browser preview has no video files.");
    return;
  }
  const loaded = detail ?? (await api.detail(item.id));
  const target = episode ?? nextUp(loaded.episodes);
  if (target) play(loaded.title, target, loaded.episodes);
}

const RATINGS = [
  { value: -1, label: "Not for me", icon: "thumb", flip: true },
  { value: 1, label: "I like this", icon: "thumb" },
  { value: 2, label: "Love this", icon: "heart" },
];

async function rate(item, value) {
  const next = item.myRating === value ? 0 : value;
  await api.rate(item, next);
  item.myRating = next;
  if (isApp) await loadLibrary();
  render({ keepScroll: true });
}

function ratingButtons(item) {
  return h(
    "div",
    { class: "rate", role: "group", "aria-label": "Rate this title" },
    RATINGS.map((choice) =>
      h(
        "button",
        {
          class: `icon-btn rate-btn${choice.flip ? " flip" : ""}`,
          "aria-label": choice.label,
          title: choice.label,
          "aria-pressed": String(item.myRating === choice.value),
          onclick: () => rate(item, choice.value),
        },
        icon(choice.icon),
      ),
    ),
  );
}

async function toggleList(item) {
  await api.setList(item, !item.favourite);
  item.favourite = !item.favourite;
  if (isApp) await loadLibrary();
  render({ keepScroll: true });
}

async function markWatched(episode) {
  await api.setWatched(episode.id, !episode.watched);
  await loadLibrary();
  render({ keepScroll: true });
}

function statusBadge(item) {
  const download = downloadOf(item);
  if (download) return h("span", { class: "status out" }, { failed: "Download failed", queued: "Queued", paused: "Download paused" }[download.state] ?? "Downloading");
  if (item.inLibrary) return h("span", { class: "status in" }, item.watched ? "In your library · Watched" : "In your library");
  return h("span", { class: "status out" }, item.coming ? `Not released yet · ${item.coming}` : "Not in your library");
}

const DOWNLOAD_STATES = { paused: "Paused", "waiting for VPN": "Waiting for VPN", "waiting for the scheduled hours": "Waiting for the scheduled hours", "waiting for disk space": "Waiting for disk space", finishing: "Adding to library", starting: "Starting", connecting: "Looking for people sharing it", "checking files": "Checking what is already downloaded" };

function downloadState(download) {
  return DOWNLOAD_STATES[download.state] ?? "Downloading";
}

function downloadMeta(download) {
  const source = download.source ?? {};
  return [source.label, source.size, download.state === "downloading" ? download.speed : null].filter(Boolean).join(" · ");
}

async function cancelDownload(item, download) {
  await api.cancel(download.id);
  toast(download.state === "queued" ? "Removed from the queue." : `Download of ${item.title} cancelled.`);
  render({ keepScroll: true });
}

async function pauseDownload(download) {
  try {
    await (download.state === "paused" ? api.resume(download.id) : api.pause(download.id));
  } catch (error) {
    toast(String(error));
  }
}

/** For a download that is waiting or paused: start it now, ahead of the others. */
function firstButton(download) {
  if (download.state !== "queued" && download.state !== "paused") return false;
  return h("button", { class: "dl-cancel", title: "Starts now. If every place is taken, the most recent download waits instead.", onclick: () => api.downloadFirst(download.id).catch((error) => toast(String(error))) }, "Download first");
}

function pauseButton(download) {
  return h("button", { class: "dl-cancel", onclick: () => pauseDownload(download) }, download.state === "paused" ? "Resume" : "Pause");
}

async function retryDownload(download) {
  try {
    await api.retry(download.id);
  } catch (error) {
    toast(String(error));
  }
}

async function dismissDownload(download) {
  await api.cancel(download.id);
  render({ keepScroll: true });
}

function failedCard(download) {
  return h(
    "div",
    { class: "dl-card failed", id: "dl-card", "data-failed": "", role: "alert" },
    h("div", { class: "dl-head" }, h("span", { class: "dl-state" }, "Download failed")),
    download.release && h("p", { class: "dl-release" }, download.release),
    h("p", { class: "dl-error" }, download.error || "The download stopped unexpectedly."),
    h(
      "div",
      { class: "dl-foot" },
      otherSourceButton(download, "btn small primary"),
      h("button", { class: "btn small", onclick: () => retryDownload(download) }, "Try again"),
      h("button", { class: "dl-cancel", onclick: () => dismissDownload(download) }, "Dismiss"),
    ),
  );
}

function progressCard(item, download) {
  if (download.state === "failed") return failedCard(download);
  if (download.state === "queued") {
    return h(
      "div",
      { class: "dl-card", id: "dl-card", "data-waiting": "", role: "status" },
      h("div", { class: "dl-head" }, h("span", { class: "dl-state" }, "Queued")),
      h("p", { class: "dl-error" }, "Starts when a download ahead of it finishes."),
      h(
        "div",
        { class: "dl-foot" },
        h("span", { class: "dl-meta" }, downloadMeta(download)),
        h("button", { class: "dl-cancel", onclick: () => cancelDownload(item, download) }, "Remove"),
      ),
    );
  }
  return h(
    "div",
    { class: "dl-card", id: "dl-card", role: "status", "aria-label": "Download progress" },
    h("div", { class: "dl-head" }, h("span", { class: "dl-state" }, downloadState(download)), h("span", { class: "dl-percent" }, `${download.percent}%`)),
    h("div", { class: "dl-bar" }, h("i", { style: `width:${download.percent}%` })),
    download.release && h("p", { class: "dl-release" }, download.release),
    h(
      "div",
      { class: "dl-foot" },
      h("span", { class: "dl-meta" }, downloadMeta(download)),
      h("span", { class: "dl-buttons" }, pauseButton(download), h("button", { class: "dl-cancel", onclick: () => cancelDownload(item, download) }, "Cancel download")),
    ),
  );
}

const QUEUE_STATES = { queued: "Queued", failed: "Failed" };

function queueRow(item, download) {
  const failed = download.state === "failed";
  return h(
    "li",
    { class: `queue-row${failed ? " failed" : ""}` },
    h(
      "div",
      { class: "queue-text" },
      h("span", { class: "queue-name" }, download.release || item.title),
      h("span", { class: "queue-meta" }, [QUEUE_STATES[download.state] ?? `${downloadState(download)} ${download.percent}%`, downloadMeta(download), failed && download.error].filter(Boolean).join(" · ")),
    ),
    otherSourceButton(download),
    failed && h("button", { class: "dl-cancel", onclick: () => retryDownload(download) }, "Try again"),
    !failed && pauseButton(download),
    h("button", { class: "dl-cancel", onclick: () => cancelDownload(item, download) }, failed ? "Dismiss" : download.state === "queued" ? "Remove" : "Cancel"),
  );
}

/** What says the queue changed shape, as opposed to a percentage moving on. */
function queueShape(download) {
  return [download, ...download.queue].map((d) => `${d.id}:${["failed", "queued", "paused"].includes(d.state) ? d.state : "active"}`).join("|");
}

function downloadCard(item, download) {
  const queue = download.queue ?? [];
  return h(
    "div",
    { class: "dl-stack", id: "dl-stack", "data-shape": queueShape({ ...download, queue }) },
    progressCard(item, download),
    queue.length > 0 &&
      h("div", { class: "queue" }, h("h3", { class: "queue-title" }, `Up next · ${queue.length}`), h("ul", { class: "queue-list" }, queue.map((waiting) => queueRow(item, waiting)))),
    item.kind === "Series" && h("button", { class: "btn glass small", onclick: () => openSources(item) }, icon("plus"), "Add another to the queue"),
  );
}

function detailActions(item, detail) {
  const download = downloadOf(item);
  const target = detail && nextUp(detail.episodes);
  const resuming = target ? target.progress > 0 && target.progress < 1 : item.resume;
  const tag = item.kind === "Series" && target ? ` ${episodeTag(target)}` : "";
  const single = isApp && item.kind === "Film" && detail?.episodes.length === 1 ? detail.episodes[0] : null;
  const play = item.inLibrary && h("button", { class: "btn primary", onclick: () => playTitle(item, detail) }, icon("play"), `${resuming ? "Resume" : "Play"}${tag}`);
  const find = !item.inLibrary && !download && h("button", { class: "btn primary", onclick: () => openSources(item) }, icon("download"), "Find sources");
  const more = isApp && item.inLibrary && item.kind === "Series" && !download &&
    h("button", { class: "btn glass", onclick: () => openSources(item) }, icon("download"), "Get more episodes");
  const fresh = !download && state.newEpisodes.get(item.id);
  const getNew = fresh &&
    h("button", { class: "btn glass new-episode", onclick: () => openSources(item, fresh) }, icon("download"), `New episode out · Get ${newEpisodeTag(fresh)}`);
  // Only series are followed: a film is a one-off the user fetches when they want it.
  const key = item.kind === "Series" && (isApp || item.tmdbId) ? wantedKey(item) : null;
  const wantedAs = key && state.wanted.has(key) ? (state.wanted.get(key).everything ? "all" : "new") : "";
  const auto = key &&
    dropdown({
      label: "Automatic downloads for this series",
      value: wantedAs,
      options: [
        { value: "", label: "Auto-download: off" },
        { value: "new", label: "Auto-download: new episodes" },
        { value: "all", label: "Auto-download: every episode" },
      ],
      onChange: (mode) => setFollow(item, mode),
    });
  const list = (item.inLibrary || item.tmdbId || !isApp) &&
    h("button", { class: "btn glass", "aria-pressed": String(Boolean(item.favourite)), onclick: () => toggleList(item) }, icon(item.favourite ? "check" : "plus"), "Want to watch");
  const watched = single && h("button", { class: "btn glass", onclick: () => markWatched(single) }, single.watched ? "Mark unwatched" : "Mark watched");
  // Every button on one line (wrapping to a second when the window is narrow),
  // and any download in progress as its own block underneath.
  const notForMe = isApp && !item.inLibrary && item.tmdbId &&
    h("button", { class: "btn glass", onclick: () => notInterested(item) }, "Not interested");
  const buttons = [play, find, getNew, more, auto, list, watched, notForMe, (item.inLibrary || item.tmdbId) && ratingButtons(item)].filter(Boolean);
  return h(
    "div",
    { class: "detail-actions", id: "detail-actions" },
    buttons.length > 0 && h("div", { class: "action-row" }, buttons),
    download && downloadCard(item, download),
  );
}

/** Waves a title away for good: it leaves Discover and the new-release rows. */
async function notInterested(item) {
  try {
    await api.hide(item);
  } catch (error) {
    toast(String(error));
    return;
  }
  state.known.delete(item.id);
  toast(`You will not be shown ${item.title} again. Hidden titles can be brought back in Settings.`);
  back();
}

const EP_VIEW_KEY = "voxreel.episodeView";
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/** "2026-12-12" as "Dec 12, 2026"; empty when there is no date. */
function shortDate(date) {
  const [year, month, day] = (date ?? "").split("-").map(Number);
  return year && month && day ? `${MONTHS[month - 1]} ${day}, ${year}` : "";
}

function today() {
  const now = new Date();
  return `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, "0")}-${String(now.getDate()).padStart(2, "0")}`;
}

/** How long until a day, in words: "today", "tomorrow", "in 4 days". */
function untilDay(date) {
  const days = Math.round((new Date(`${date}T00:00:00`) - new Date(`${today()}T00:00:00`)) / 86_400_000);
  if (!(days >= 0)) return "";
  return days === 0 ? "today" : days === 1 ? "tomorrow" : `in ${days} days`;
}

/** A library episode whose name is only its number takes the catalogue's name. */
function episodeName(mine, listed) {
  const plain = !mine?.name || /^Episode \d+$/.test(mine.name);
  return (plain ? listed?.name : mine.name) || mine?.name || `Episode ${listed?.number ?? ""}`.trim();
}

/**
 * One season as the page shows it: what the library has, laid over what the
 * catalogue lists, so episodes that are missing or still to come show too.
 */
function seasonRows(mine, listed, inLibrary) {
  const now = today();
  const taken = new Set();
  const rows = listed.map((guide) => {
    const have = mine.find((e) => e.number === guide.number);
    if (have) {
      taken.add(have);
      return { ...have, name: episodeName(have, guide), airDate: guide.airDate, still: guide.still, state: "have" };
    }
    const out = guide.airDate && guide.airDate <= now;
    return { ...guide, name: guide.name || `Episode ${guide.number}`, state: out ? "missing" : "coming" };
  });
  rows.push(...mine.filter((e) => !taken.has(e)).map((e) => ({ ...e, state: "have" })));
  // Without the catalogue, a title outside the library has nothing to list.
  return rows.filter((row) => inLibrary || row.state !== "have").sort((a, b) => (a.number ?? 1e9) - (b.number ?? 1e9));
}

function episodeThumb(item, row) {
  return h(
    "span",
    { class: "ep-thumb" },
    row.still ? h("img", { src: row.still, alt: "", loading: "lazy" }) : art(item, "wide"),
    row.state === "have" && h("span", { class: "ep-play", "aria-hidden": "true" }, icon("play")),
    row.state === "have" && progressBar(row.progress),
    row.watched && h("i", { class: "progress" }, h("i", { style: "width:100%" })),
  );
}

function episodeEntry(item, detail, row, upNext) {
  const facts = [shortDate(row.airDate), row.runtime || (row.minutes ? `${row.minutes} min` : ""), row.watched ? "Watched" : ""].filter(Boolean).join(" · ");
  const label = h("span", { class: "ep-label" }, row.number != null ? `EP ${row.number}` : "Extra");
  const info = h("span", { class: "ep-info" }, label, h("span", { class: "ep-name" }, row.name), h("span", { class: "ep-facts" }, row.state === "coming" ? (row.airDate ? `Airs ${shortDate(row.airDate)}` : "Not out yet") : row.state === "missing" ? [shortDate(row.airDate), "Not in your library"].filter(Boolean).join(" · ") : facts));
  if (row.state === "have")
    return h(
      "li",
      { class: `ep-entry${upNext ? " next" : ""}${row.watched ? " seen" : ""}` },
      h("button", { class: "ep-open", onclick: () => playTitle(item, detail, row) }, episodeThumb(item, row), info),
      isApp && h("button", { class: "ep-tick", "aria-label": row.watched ? `Mark episode ${row.number ?? ""} unwatched` : `Mark episode ${row.number ?? ""} watched`, title: row.watched ? "Mark unwatched" : "Mark watched", "aria-pressed": String(Boolean(row.watched)), onclick: () => markWatched(row) }, icon("check")),
    );
  const findable = row.state === "missing" && isApp;
  return h(
    "li",
    { class: `ep-entry ${row.state}` },
    h(findable ? "button" : "div", { class: "ep-open", ...(findable ? { onclick: () => openSources(item, { season: row.season, episode: row.number }), title: "Find sources for this episode" } : {}) }, episodeThumb(item, row), info),
    findable && h("span", { class: "ep-get", "aria-hidden": "true" }, icon("download")),
  );
}

/** The same season as numbered squares, for long seasons. */
function episodeSquare(item, detail, row, upNext) {
  const act = row.state === "have" ? () => playTitle(item, detail, row) : row.state === "missing" && isApp ? () => openSources(item, { season: row.season, episode: row.number }) : null;
  const what = row.state === "have" ? (row.watched ? "watched" : "in your library") : row.state === "missing" ? "not in your library" : "not out yet";
  return h("button", { class: `ep-square ${row.state}${row.watched ? " seen" : ""}${upNext ? " next" : ""}`, disabled: !act, title: `${row.name} · ${what}`, "aria-label": `Episode ${row.number ?? ""}: ${row.name}, ${what}`, onclick: act }, row.number != null ? String(row.number) : "·");
}

function episodesPanel(item, detail, factsReady) {
  const mine = detail?.episodes ?? [];
  const waiting = item.inLibrary && !detail;
  const guides = new Map();
  let seasons = [...new Set(mine.map((e) => e.season))].sort((a, b) => (a === 0) - (b === 0) || a - b);
  let active = state.route.season ?? nextUp(mine)?.season ?? seasons[0] ?? 1;
  let wanted = "";
  let view = localStorage.getItem(EP_VIEW_KEY) === "grid" ? "grid" : "list";
  const upNext = nextUp(mine);

  const count = h("span", { class: "ep-count-tag" });
  const seasonLabel = (season) => (season === 0 ? "Specials" : `Season ${season}`);
  const picker = dropdown({ label: "Season", options: [{ value: String(active), label: seasonLabel(active) }], value: String(active), onChange: (value) => { active = Number(value); state.route.season = active; load(); } });
  const filter = h("input", { class: "ep-filter", type: "search", placeholder: "Episode number or name", "aria-label": "Find an episode", autocomplete: "off", spellcheck: "false", oninput: () => { wanted = filter.value.trim().toLowerCase(); draw(); } });
  const viewButton = (name, label, glyph) => h("button", { class: "ep-view", "aria-label": label, title: label, "aria-pressed": String(view === name), onclick: () => { view = name; localStorage.setItem(EP_VIEW_KEY, name); draw(); } }, icon(glyph));
  const views = h("div", { class: "ep-views", role: "group", "aria-label": "How to list episodes" });
  const body = h("div", { class: "ep-body" });
  const foot = h("div", { class: "ep-next", hidden: true });

  function setSeasons() {
    picker.setOptions(seasons.map((season) => ({ value: String(season), label: seasonLabel(season) })));
    picker.hidden = seasons.length < 2 && (seasons[0] ?? 1) === 1 && item.kind !== "Series";
  }

  function draw() {
    views.replaceChildren(viewButton("list", "Show as a list", "rows"), viewButton("grid", "Show as numbers", "grid"));
    if (waiting || !guides.has(active)) {
      body.replaceChildren(h("div", { class: "ep-list" }, Array.from({ length: 4 }, () => h("div", { class: "skeleton ep-shape" }))));
      return;
    }
    const all = seasonRows(mine.filter((e) => e.season === active), guides.get(active), item.inLibrary);
    const rows = wanted ? all.filter((row) => String(row.number ?? "") === wanted || row.name.toLowerCase().includes(wanted)) : all;
    count.textContent = String(all.length);
    if (!rows.length) {
      body.replaceChildren(h("p", { class: "ep-none" }, all.length ? "No episode matches that." : "No episodes are listed for this season yet."));
      return;
    }
    body.replaceChildren(
      view === "grid"
        ? h("div", { class: "ep-squares" }, rows.map((row) => episodeSquare(item, detail, row, row.id != null && row.id === upNext?.id)))
        : h("ul", { class: "ep-list" }, rows.map((row) => episodeEntry(item, detail, row, row.id != null && row.id === upNext?.id))),
    );
    body.querySelector(".next")?.scrollIntoView({ block: "nearest" });
  }

  function load() {
    draw();
    if (guides.has(active)) return;
    const season = active;
    api
      .seasonGuide(item, season)
      .catch(() => [])
      .then((listed) => {
        guides.set(season, listed);
        if (season === active && body.isConnected) draw();
      });
  }

  setSeasons();
  // Seasons the library does not have, and what airs next, come from the catalogue.
  factsReady.then((facts) => {
    if (!facts) return;
    if (item.kind === "Series" && facts.seasons > 0) {
      seasons = [...new Set([...seasons, ...Array.from({ length: facts.seasons }, (_, i) => i + 1)])].sort((a, b) => (a === 0) - (b === 0) || a - b);
      setSeasons();
    }
    const soon = facts.next?.airDate && untilDay(facts.next.airDate);
    if (soon) {
      foot.hidden = false;
      foot.replaceChildren(h("span", { class: "ep-next-dot", "aria-hidden": "true" }), h("span", {}, h("strong", {}, `${facts.next.season > 1 ? `Season ${facts.next.season} episode` : "Episode"} ${facts.next.number} ${soon}`), h("span", { class: "ep-next-date" }, shortDate(facts.next.airDate))));
    }
  });
  queueMicrotask(load);

  return h(
    "aside",
    { class: "ep-panel", "aria-label": "Episodes" },
    h("div", { class: "ep-head" }, h("h2", { class: "label-head" }, "Episodes", count), picker),
    h("div", { class: "ep-tools" }, h("label", { class: "ep-find" }, icon("search"), filter), views),
    body,
    foot,
  );
}

const STATUS_WORDS = { "Returning Series": "Still running", Ended: "Ended", Canceled: "Cancelled", "In Production": "In production", Planned: "Planned", Released: "Released", "Post Production": "Finishing production", Rumored: "Rumoured", Pilot: "Pilot only" };
const FACT_NAMES_SHOWN = 2;

function fact(label, value) {
  return value ? h("div", { class: "fact" }, h("dt", {}, label), h("dd", {}, String(value))) : null;
}

/** The poster and the labelled facts about a title; the catalogue's facts fill in when they arrive. */
function detailsBlock(item, factsReady) {
  const facts = h("dl", { class: "facts" });
  const votes = h("span", { class: "details-votes" });
  const draw = (known) => {
    const aired = known && (item.kind === "Series" ? [shortDate(known.firstDate), known.status === "Ended" || known.status === "Canceled" ? shortDate(known.lastDate) : ""].filter(Boolean).join(" to ") : shortDate(known.firstDate));
    const genres = (known?.genres?.length ? known.genres : item.genres?.length ? item.genres : [item.genre]).filter(Boolean).join(", ");
    facts.replaceChildren(
      ...[
        fact("Type", item.anime ? (item.kind === "Series" ? "Anime series" : "Anime film") : item.kind),
        fact("Status", known ? STATUS_WORDS[known.status] ?? known.status : item.coming ? "Not released yet" : ""),
        item.kind === "Series" && fact("Seasons", known?.seasons || ""),
        item.kind === "Series" && fact("Episodes", known?.episodes || ""),
        fact(item.kind === "Series" ? "Aired" : "Released", aired || item.year),
        fact(item.kind === "Series" ? "Episode length" : "Length", known?.minutes ? `${known.minutes} min` : item.kind === "Film" ? item.length : ""),
        fact("Genres", genres),
        fact(item.kind === "Series" ? "Network" : "", item.kind === "Series" ? known?.networks.slice(0, FACT_NAMES_SHOWN).join(", ") : ""),
        fact("Studio", known?.studios.slice(0, FACT_NAMES_SHOWN).join(", ")),
        fact("Country", known?.country),
        fact("In your library", item.inLibrary ? (item.kind === "Series" ? item.length : "Yes") : ""),
      ].filter(Boolean),
    );
    votes.textContent = known?.votes ? `from ${known.votes.toLocaleString()} ratings` : "";
  };
  draw(null);
  factsReady.then((known) => known && facts.isConnected && draw(known));
  return h(
    "section",
    { class: "details", "aria-label": "Details" },
    h("h2", { class: "label-head" }, "Details"),
    h(
      "div",
      { class: "details-main" },
      h("div", { class: "details-poster art-holder" }, art(item, "poster")),
      h(
        "div",
        { class: "details-info" },
        h("h3", { class: "details-title" }, item.title),
        h("div", { class: "details-sub" }, h("span", { class: "type-tag" }, item.kind === "Series" ? "TV" : "Film"), item.rating && h("span", { class: "details-score" }, icon("star"), item.rating), votes, statusBadge(item)),
        facts,
      ),
    ),
  );
}

function detailView(item, detail) {
  const similar = similarTo(item, state.titles);
  const showEpisodes = item.kind === "Series" || (detail?.episodes.length ?? 0) > 1;
  const factsReady = api.titleFacts(item).catch(() => null);
  return h(
    "div",
    {},
    h(
      "section",
      { class: "hero" },
      art(item, "wide"),
      h("button", { class: "btn glass small hero-back", onclick: back }, icon("back"), "Back"),
      h(
        "div",
        { class: "hero-body" },
        h("h1", { class: "detail-title" }, item.title),
        h(
          "div",
          { class: "meta-row" },
          item.rating && h("span", { class: "rating-badge" }, item.rating),
          [item.year, item.kind, item.length, item.genre].filter(Boolean).map((part) => h("span", {}, String(part))),
          !item.inLibrary && matchText(item) && h("span", { class: "match-note" }, matchText(item)),
          statusBadge(item),
        ),
        item.description && h("p", { class: "detail-desc" }, item.description),
        detailActions(item, detail),
      ),
    ),
    h(
      "div",
      { class: "detail-body" },
      h("div", { class: `title-grid${showEpisodes ? "" : " solo"}` }, detailsBlock(item, factsReady), showEpisodes && episodesPanel(item, detail, factsReady)),
      similar.length > 0 && h("div", { class: "more-like" }, row("More like this", similar, "In your library")),
      collectionSection(item),
      castSection(item),
      similarOnline(item),
    ),
  );
}

/** The other films of the series a film belongs to, in order, marking the ones the library has. */
function collectionSection(item) {
  const holder = h("div", { class: "more-like" });
  if (item.kind !== "Film") return holder;
  api.collection(item).then((found) => {
    if (!found) return;
    const items = found.items.map((film) => {
      const mine = state.titles.find((t) => t.tmdbId === film.tmdbId && t.kind === film.kind);
      return { ...(mine ?? film), flag: mine ? "In your library" : "Missing", match: 0 };
    });
    for (const film of items) if (!state.known.has(film.id)) state.known.set(film.id, film);
    const missing = items.filter((film) => !film.inLibrary).length;
    holder.replaceChildren(row(found.name || "Collection", items, missing ? `In release order · ${missing} not in your library` : "In release order · you have them all"));
  }).catch(() => {});
  return holder;
}

function initials(name) {
  return name.split(/\s+/).filter(Boolean).slice(0, 2).map((part) => part[0].toUpperCase()).join("");
}

function personFace(person) {
  return person.photo
    ? h("img", { class: "face", src: person.photo, alt: "", loading: "lazy" })
    : h("span", { class: "face", "aria-hidden": "true" }, initials(person.name));
}

/** The cast of a title; each person opens a page of what else they have been in. */
function castSection(item) {
  const holder = h("section", { class: "cast", hidden: true });
  api.cast(item).then((people) => {
    if (!people.length) return;
    holder.hidden = false;
    holder.replaceChildren(
      h("h2", { class: "section-title" }, "Cast"),
      stripWithArrows(
        people.map((person) =>
          h(
            "button",
            { class: "person", onclick: () => go({ name: "person", id: person.id, person }) },
            personFace(person),
            h("span", { class: "person-name" }, person.name),
            person.character && h("span", { class: "person-role" }, person.character),
          ),
        ),
      ),
    );
  }).catch(() => {});
  return holder;
}

const personCache = new Map();

function personScreen(route) {
  const person = route.person;
  const grid = h("div", { class: "poster-grid", style: "margin-top:32px" }, Array.from({ length: 12 }, () => h("div", { class: "skeleton poster-shape" })));
  const sub = h("p", { class: "page-sub" }, "Looking up what they have been in…");
  const draw = (items) => {
    // A title already in the library opens as the library copy, not as something to add.
    const mine = (found) => state.titles.find((t) => t.tmdbId === found.tmdbId && t.kind === found.kind) ?? found;
    const resolved = items.map(mine);
    for (const found of resolved) state.known.set(found.id, found);
    const owned = resolved.filter((t) => t.inLibrary).length;
    sub.textContent = resolved.length ? `${resolved.length} films and series${owned ? ` · ${owned} in your library` : ""}` : "Nothing found.";
    grid.replaceChildren(...resolved.map((found, i) => poster(found, i, !found.inLibrary)));
  };
  const cached = personCache.get(person.id);
  if (cached) draw(cached);
  else
    api.personTitles(person.id).then((items) => {
      personCache.set(person.id, items);
      if (grid.isConnected || !document.body.contains(grid)) draw(items);
    }).catch((error) => {
      sub.textContent = `Could not be loaded: ${error}`;
      grid.replaceChildren();
    });
  return h(
    "div",
    { class: "page" },
    h("button", { class: "btn glass small", style: "margin-bottom:24px", onclick: back }, icon("back"), "Back"),
    h("div", { class: "person-head" }, personFace(person), h("div", {}, h("h1", { class: "page-title" }, person.name), sub)),
    grid,
  );
}

/** A row of titles like this one that the library does not have, filled in once TMDB answers. */
function similarOnline(item) {
  const holder = h("div", { class: "more-like" });
  api.similar(item).then((items) => {
    if (!items.length) return;
    for (const found of items) state.known.set(found.id, found);
    holder.replaceChildren(row("More like this to add", items, "Not in your library"));
  }).catch(() => {});
  return holder;
}

function titleScreen(id) {
  const holder = h("div", {});
  const cached = state.known.get(id);
  if (cached) holder.append(detailView(cached, null));
  api
    .detail(id)
    .then((detail) => {
      state.known.set(id, detail.title);
      if (state.route.name === "title" && state.route.id === id && holder.isConnected) {
        holder.replaceChildren(detailView(detail.title, detail));
        attachHeroTrailer(holder.querySelector(".hero"), detail.title);
      }
    })
    .catch((error) => {
      toast(String(error));
      if (!cached) back();
    });
  return holder;
}

/* ---------- Download sources panel ---------- */

let panelReturnFocus = null;

function sourceCard(item, source, index) {
  return h(
    "div",
    { class: `source stagger${source.best ? " best" : ""}`, style: `--i:${index}` },
    h(
      "div",
      { class: "source-top" },
      h("span", { class: "quality" }, source.quality),
      h("span", { class: "source-label" }, source.label),
      source.fullSeason && item.kind === "Series" && h("span", { class: "pack-pill" }, "Full season"),
      source.best && h("span", { class: "best-pill" }, "Best match"),
      state.replacing?.titleId === item.id && source.releaseName === state.replacing.release &&
        h("span", { class: "pack-pill" }, state.replacing.failed ? "The one that failed" : "Current source"),
    ),
    h("div", { class: "release" }, source.releaseName),
    source.warning && h("div", { class: "source-warning" }, h("strong", {}, "Looks suspicious. "), source.warning),
    h(
      "div",
      { class: "source-stats" },
      h("span", {}, source.size),
      h("span", {}, source.codec),
      h("span", { class: "seeders", title: "Seeders" }, icon("up"), String(source.seeders), h("span", { class: "visually-hidden" }, " seeders")),
      h("div", { class: `health${source.health < 0.4 ? " weak" : ""}`, role: "img", "aria-label": source.health < 0.4 ? "Weak availability" : "Healthy availability" }, h("i", { style: `width:${Math.round(source.health * 100)}%` })),
    ),
    h(
      "button",
      { class: `btn small wide${source.best ? " primary" : ""}`, disabled: state.vpn.blocked, onclick: (event) => startDownload(item, index, source, event.currentTarget) },
      icon("download"),
      source.warning ? "Download anyway" : "Download",
    ),
  );
}

const SEASON_CHOICES = 30; // shown only when the real count is unknown
const SOURCES_SHOWN = 12;

/** The page's own title bar: drag to move, double-click to maximise. */
function windowBar() {
  const act = (action) => window.__TAURI__.core.invoke("window_action", { action });
  const bar = $("titlebar");
  document.documentElement.classList.add("framed");
  bar.hidden = false;
  bar.addEventListener("mousedown", (event) => {
    if (event.button !== 0 || event.target.closest("button")) return;
    act(event.detail === 2 ? "maximise" : "drag");
  });
  bar.querySelectorAll("[data-window]").forEach((button) => (button.onclick = () => act(button.dataset.window)));
  phoneShortcut();
}

/** Title-bar shortcut: switch the phone page on and show its code, without a trip to Settings. */
function phoneShortcut() {
  const invoke = window.__TAURI__.core.invoke;
  const button = $("phone-btn");
  const panel = h("div", { class: "phone-pop", role: "dialog", "aria-label": "Watch on a phone or tablet", hidden: true });
  document.body.append(panel);

  const close = () => {
    panel.hidden = true;
    button.setAttribute("aria-expanded", "false");
    document.removeEventListener("pointerdown", outside, true);
    document.removeEventListener("keydown", escape, true);
  };
  const outside = (event) => {
    if (!panel.contains(event.target) && !button.contains(event.target)) close();
  };
  const escape = (event) => {
    if (event.key !== "Escape") return;
    event.stopPropagation();
    close();
    button.focus();
  };
  const turn = async (on) => {
    await invoke("set_setting", { key: "remote_enabled", value: on ? "1" : "0" });
    await draw();
  };
  const draw = async () => {
    let status;
    try {
      status = await invoke("remote_status");
    } catch (error) {
      panel.replaceChildren(h("p", { class: "hint" }, `The phone page could not be checked: ${error}`));
      return;
    }
    button.classList.toggle("on", status.enabled);
    if (!status.enabled) {
      panel.replaceChildren(
        h("h2", {}, "Watch on a phone or tablet"),
        h("p", { class: "hint" }, "Puts your library on a small web page for devices on your home Wi-Fi, protected by a PIN."),
        h("button", { class: "btn primary small wide", onclick: () => turn(true) }, "Turn on"),
      );
      return;
    }
    const typed = (status.named ?? status.address ?? "").replace("http://", "");
    const parts = [
      h("h2", {}, "Watch on a phone or tablet"),
      status.qr && h("img", { class: "remote-qr", alt: "QR code that opens your library on a phone", src: `data:image/svg+xml;utf8,${encodeURIComponent(status.qr)}` }),
      h("p", { class: "remote-lead" }, status.qr ? "Point your phone's camera at the code" : "Open this on the same Wi-Fi"),
      typed
        ? h("p", { class: "hint" }, "Or type ", h("strong", { class: "phone-address" }, typed), status.named && ` (or ${status.address.replace("http://", "")})`)
        : h("p", { class: "hint" }, "This computer's home network address could not be worked out. The page is on port 8765."),
      h("p", { class: "remote-pin" }, "PIN ", h("strong", {}, status.pin)),
      status.firewall && h("p", { class: "hint" }, "Blank page on the phone? This computer's firewall is probably blocking it. Run this once in a terminal:"),
      status.firewall && h("code", { class: "phone-command" }, status.firewall),
      h("button", { class: "btn glass small wide", onclick: () => turn(false) }, "Turn off"),
    ];
    // Parts that do not apply are left out; put on the page as they are they would read "null".
    panel.replaceChildren(...parts.filter(Boolean));
  };
  button.onclick = async () => {
    if (!panel.hidden) return close();
    await draw();
    panel.hidden = false;
    button.setAttribute("aria-expanded", "true");
    document.addEventListener("pointerdown", outside, true);
    document.addEventListener("keydown", escape, true);
  };
  // Shows on the button whether the page is on, from the start.
  invoke("remote_status").then((status) => button.classList.toggle("on", status.enabled)).catch(() => {});
}

function fullSeasonToggle(onChange) {
  const button = h(
    "button",
    {
      class: "chip",
      "aria-pressed": String(state.fullSeasonsOnly),
      onclick: () => {
        state.fullSeasonsOnly = !state.fullSeasonsOnly;
        localStorage.setItem("fullSeasonsOnly", state.fullSeasonsOnly ? "1" : "");
        button.setAttribute("aria-pressed", String(state.fullSeasonsOnly));
        onChange();
      },
    },
    "Full seasons only",
  );
  return button;
}

function seasonOptions(count) {
  return [{ value: "", label: "Any (whole series or latest)" }, ...Array.from({ length: count }, (_, i) => ({ value: String(i + 1), label: `Season ${i + 1}` }))];
}

/** Longer seasons than this get a number box instead of a list. */
const EPISODE_LIST_LIMIT = 40;
const EPISODE_GUESS = 30;

/**
 * Lets one episode of the chosen season be picked: a list for ordinary seasons,
 * a number box for the long-running ones (some anime run to hundreds).
 */
function episodePicker(item, onPick) {
  const holder = h("div", { class: "episode-pick", hidden: true });
  let ticket = 0;

  const asList = (season, episodes, chosen) => {
    const options = [{ value: "", label: "Whole season" }, ...episodes.map((e) => ({ value: String(e.number), label: e.name && !/^Episode \d+$/.test(e.name) ? `${e.number} · ${e.name}` : `Episode ${e.number}` }))];
    const select = dropdown({ label: "Episode", options, value: chosen ? String(chosen) : "", onChange: (value) => onPick(season, value ? Number(value) : null) });
    holder.replaceChildren(h("span", { class: "season-label", "aria-hidden": "true" }, "Episode"), select);
  };

  const asNumber = (season, count, chosen) => {
    const input = h("input", { class: "ep-input", id: "episode-number", type: "text", inputmode: "numeric", autocomplete: "off", placeholder: `1 to ${count}`, value: chosen ? String(chosen) : "" });
    const go = () => {
      const wanted = Number(input.value.trim());
      const valid = Number.isInteger(wanted) && wanted >= 1 && wanted <= Math.max(count, 9999);
      input.classList.toggle("invalid", input.value.trim() !== "" && !valid);
      if (input.value.trim() === "") onPick(season, null);
      else if (valid) onPick(season, wanted);
    };
    input.onkeydown = (event) => {
      if (event.key === "Enter") go();
      // Typing here must not trigger the page's shortcuts.
      if (event.key !== "Escape" && event.key !== "Tab") event.stopPropagation();
    };
    const clear = h("button", { class: "dl-cancel", onclick: () => { input.value = ""; go(); } }, "Whole season");
    holder.replaceChildren(
      h("label", { class: "season-label", for: "episode-number" }, "Episode"),
      input,
      h("button", { class: "btn small glass", onclick: go }, "Find"),
      clear,
      h("span", { class: "ep-count" }, `${count} episodes in this season`),
    );
  };

  holder.show = async (season, chosen = null) => {
    const mine = ++ticket;
    holder.hidden = !season;
    if (!season) return;
    asList(season, Array.from({ length: EPISODE_GUESS }, (_, i) => ({ number: i + 1 })), chosen);
    const episodes = await api.seasonEpisodes(item, season);
    if (mine !== ticket || !episodes.length) return;
    if (episodes.length > EPISODE_LIST_LIMIT) asNumber(season, episodes.length, chosen);
    else asList(season, episodes, chosen);
  };
  return holder;
}

function seasonPicker(item, onPick, onFilter, wanted = null) {
  const episodes = episodePicker(item, (season, episode) => onPick(season, episode));
  const select = dropdown({
    label: "Season",
    options: seasonOptions(SEASON_CHOICES),
    value: wanted?.season ? String(wanted.season) : "",
    onChange: (value) => {
      const season = value ? Number(value) : null;
      episodes.show(season);
      onPick(season, null);
    },
  });
  // The real number of seasons replaces the generic list once TMDB answers.
  api.seasonCount(item).then((count) => count && select.setOptions(seasonOptions(count)));
  episodes.show(wanted?.season ?? null, wanted?.episode ?? null);
  return h(
    "div",
    { class: "season-picks" },
    h("div", { class: "season-pick" }, h("span", { class: "season-label", "aria-hidden": "true" }, "Season"), select, fullSeasonToggle(onFilter)),
    episodes,
  );
}

async function openSources(item, wanted = null) {
  panelReturnFocus = document.activeElement;
  state.panelFor = item.id;
  const found = h("p", {}, "Searching your indexers…");
  const list = h("div", { class: "panel-list" });
  // Asking for one episode searches for exactly it until another season is picked.
  panelEpisode = wanted?.episode ?? null;
  const load = (season, episode = null) => {
    panelEpisode = episode;
    return loadSources(item, season, found, list, episode);
  };
  const redraw = () => panelSources && drawSources(item, panelSources, found, list);
  panelSources = null;
  $("panel").replaceChildren(
    h(
      "div",
      { class: "panel-head" },
      h("div", {}, h("h2", { id: "panel-title" }, `Get ${item.title}`), found),
      h("button", { class: "icon-btn", "aria-label": "Close", onclick: closePanel }, icon("close")),
    ),
    ...(item.kind === "Series" ? [seasonPicker(item, load, redraw, wanted)] : []),
    list,
    h("div", { class: "panel-foot" }, item.kind === "Series" ? "Pick as many releases as you like: two download at a time and the rest wait in the queue." : "Downloads save to your library folder and show up in search and on Home once they finish."),
  );
  $("panel-root").classList.remove("closing");
  $("panel-root").hidden = false;
  $("panel").focus();
  await load(wanted?.season ?? null, wanted?.episode ?? null);
}

let sourcesRequest = 0;
let panelSources = null;
let panelEpisode = null;
let panelShown = 12;

async function loadSources(item, season, found, list, episode = null) {
  const request = ++sourcesRequest;
  const stale = () => state.panelFor !== item.id || request !== sourcesRequest;
  found.textContent = "Searching your indexers…";
  list.replaceChildren(...Array.from({ length: 4 }, () => h("div", { class: "skeleton source-shape" })));
  panelSources = null;
  panelShown = SOURCES_SHOWN;
  let sources;
  try {
    [sources, state.vpn] = await Promise.all([api.sources(item, season, episode), api.vpn()]);
  } catch (error) {
    if (stale()) return;
    found.textContent = "The search could not be completed";
    list.replaceChildren(h("p", { class: "note" }, String(error)));
    return;
  }
  if (stale()) return;
  panelSources = sources;
  drawSources(item, sources, found, list);
}

function drawSources(item, all, found, list) {
  // A search for one episode is never narrowed to full seasons.
  const filtering = item.kind === "Series" && state.fullSeasonsOnly && !panelEpisode;
  const matching = filtering ? all.filter((source) => source.fullSeason) : all;
  const sources = matching.slice(0, panelShown);
  const left = matching.length - sources.length;
  const count = (n) => `${n} release${n === 1 ? "" : "s"}`;
  const top = matching.length > sources.length ? `, best ${sources.length} shown` : "";
  found.textContent = filtering ? `${matching.length} full-season of ${count(all.length)} found${top}` : `${count(all.length)} found across your indexers${top}`;
  const empty = filtering && all.length
    ? "None of these releases is a full season. Turn off Full seasons only to see single episodes, or pick a season above."
    : panelEpisode
      ? "No releases found for that episode. Try the whole season, or check back later."
      : "No releases found. Check your indexers, or try again later.";
  list.replaceChildren(
    ...(state.vpn.blocked
      ? [h("div", { class: "vpn-warning", role: "alert" }, h("strong", {}, "No VPN detected."), " Downloads are blocked until your VPN is connected. You can change this in Settings.")]
      : []),
    ...(sources.length
      ? sources.map((source, i) => sourceCard(item, source, i))
      : [h("p", { class: "note" }, empty)]),
    ...(left > 0
      ? [
          h(
            "button",
            {
              class: "btn glass wide show-more",
              onclick: () => {
                const scroll = list.scrollTop;
                panelShown += SOURCES_SHOWN;
                drawSources(item, all, found, list);
                list.scrollTop = scroll;
                list.querySelectorAll(".source")[sources.length]?.querySelector("button")?.focus({ preventScroll: true });
              },
            },
            `Show ${Math.min(left, SOURCES_SHOWN)} more · ${left} left`,
          ),
        ]
      : []),
  );
}

function closePanel() {
  state.replacing = null;
  if ($("panel-root").hidden) return;
  state.panelFor = null;
  $("panel-root").classList.add("closing");
  setTimeout(() => {
    $("panel-root").hidden = true;
    $("panel-root").classList.remove("closing");
  }, PANEL_CLOSE_MS);
  panelReturnFocus?.focus?.();
  panelReturnFocus = null;
}

async function startDownload(item, index, source, button) {
  // A series usually needs several releases, so its panel stays open for more.
  const replacing = state.replacing?.titleId === item.id ? state.replacing : null;
  if (replacing && source.releaseName && source.releaseName === replacing.release) {
    toast(replacing.failed ? "That is the release that failed. Pick another one." : "That is the release you are swapping away from. Pick another one.");
    return;
  }
  const stay = item.kind === "Series" && !replacing;
  if (!stay) closePanel();
  const queuedBehind = Boolean(downloadOf(item)) && !replacing;
  try {
    await api.download(item, index, source);
    if (replacing) {
      // The new one is in, so the old one and what it had fetched can go.
      await api.cancel(replacing.id).catch(() => {});
      toast(`Swapped to a different source for ${item.title}.`);
    } else if (queuedBehind) toast("Added to the queue.");
  } catch (error) {
    toast(String(error));
    return;
  }
  if (stay) {
    if (button) {
      button.disabled = true;
      button.replaceChildren(icon("check"), queuedBehind ? "Added to the queue" : "Downloading");
    }
    if (state.route.name === "title" && state.route.id === item.id) render({ keepScroll: true });
    return;
  }
  if (state.route.name === "title" && state.route.id === item.id) render({ keepScroll: true });
  else if (state.route.name !== "search") go({ name: "title", id: item.id });
}

function trapPanelFocus(event) {
  if (event.key !== "Tab" || $("panel-root").hidden) return;
  const stops = [...$("panel").querySelectorAll("button, select, input")].filter((node) => node.offsetParent !== null);
  if (!stops.length) return;
  const first = stops[0];
  const last = stops[stops.length - 1];
  if (event.shiftKey && (document.activeElement === first || document.activeElement === $("panel"))) {
    event.preventDefault();
    last.focus();
  } else if (!event.shiftKey && document.activeElement === last) {
    event.preventDefault();
    first.focus();
  }
}

/* ---------- Download progress ---------- */

function onDownloads(downloads) {
  const all = [...downloads.values()];
  const every = all.flatMap((d) => [d, ...(d.queue ?? [])]);
  const count = (state) => every.filter((d) => d.state === state).length;
  const [queued, failed, paused] = [count("queued"), count("failed"), count("paused")];
  const running = every.length - queued - failed - paused;
  const active = all.filter((d) => d.state !== "failed");
  $("dl-pill").hidden = all.length === 0;
  $("dl-count").textContent = [running && `${running} downloading`, paused && `${paused} paused`, queued && `${queued} queued`, failed && `${failed} failed`].filter(Boolean).join(" · ");
  $("dl-pill").onclick = () => go({ name: "downloads" });

  for (const button of document.querySelectorAll("[data-dl]")) {
    const item = state.known.get(button.dataset.dl) ?? state.known.get(Number(button.dataset.dl));
    if (!item) continue;
    button.textContent = downloadLabel(item);
    button.classList.toggle("busy", Boolean(downloadOf(item)));
  }

  const viewedItem = state.route.name === "title" ? state.known.get(state.route.id) : null;
  const viewing = viewedItem ? downloadOf(viewedItem) : null;
  if (state.route.name === "downloads" && $("downloads-list")) drawDownloads($("downloads-list"));
  const cardNode = $("dl-card");
  const stack = $("dl-stack");
  if (viewing && stack && stack.dataset.shape !== queueShape({ ...viewing, queue: viewing.queue ?? [] })) {
    // A download started, finished, failed or left the queue.
    render({ keepScroll: true });
  } else if (viewing && cardNode && viewing.state === "queued") {
    // Nothing to update while it waits.
  } else if (viewing && cardNode && viewing.state !== "failed" && !("failed" in cardNode.dataset)) {
    cardNode.querySelector(".dl-percent").textContent = `${viewing.percent}%`;
    cardNode.querySelector(".dl-bar i").style.width = `${viewing.percent}%`;
    cardNode.querySelector(".dl-state").textContent = downloadState(viewing);
    cardNode.querySelector(".dl-meta").textContent = downloadMeta(viewing);
  } else if (viewing?.state === "failed" && cardNode && "failed" in cardNode.dataset) {
    // Already showing the failure; nothing changes until it is retried or dismissed.
  } else if (viewing || cardNode) {
    render({ keepScroll: true });
  }
}

function onVpn(status) {
  state.vpn = status;
  const pill = $("vpn-pill");
  pill.hidden = !isApp || status.active;
  pill.textContent = status.blocked ? "No VPN · downloads paused" : "No VPN";
  pill.classList.toggle("blocked", status.blocked);
}

async function onDownloadFinished({ key, title_id: libraryId, name, error }) {
  await loadLibrary();
  toast(error ?? `${name} is in your library and ready to watch.`);
  state.search.online = state.search.online.filter((item) => item.id !== key);
  // The title now has a library entry; move on from its "not in library" page.
  if (state.route.name === "title" && state.route.id === key && libraryId != null) state.route.id = libraryId;
  if (state.route.name === "search") drawResults($("search-results"), () => {});
  else if (state.route.name !== "settings") render({ keepScroll: true });
}

/* ---------- Start ---------- */

function onKey(event) {
  if (playerKey(event)) return;
  trapPanelFocus(event);
  const typing = ["INPUT", "SELECT", "TEXTAREA"].includes(event.target.tagName);
  if (event.key === "Escape" && !$("panel-root").hidden) closePanel();
  else if (event.altKey && event.key === "ArrowLeft" && !typing) mouseNav("back");
  else if (event.altKey && event.key === "ArrowRight" && !typing) mouseNav("forward");
  else if (event.key === "/" && !typing) {
    event.preventDefault();
    $("top-search").focus();
    $("top-search").select();
  }
}

function wireChrome() {
  document.querySelector(".logo-mark").append(icon("play"));
  setIcon($("top-search-clear"), "close");
  setIcon($("open-settings"), "gear");
  $("open-settings").hidden = !isApp;
  for (const slot of document.querySelectorAll("[data-icon]")) slot.append(icon(slot.dataset.icon));
  for (const link of document.querySelectorAll("[data-route]")) link.addEventListener("click", () => go({ name: link.dataset.route }));
  const box = $("top-search");
  const typed = () => {
    state.search.query = box.value;
    $("top-search-clear").hidden = !box.value;
    if (state.route.name !== "search") go({ name: "search" });
    else state.search.onType?.();
  };
  box.addEventListener("input", typed);
  box.addEventListener("keydown", (event) => {
    if (event.key === "Enter") {
      rememberSearch(box.value);
      if (state.route.name !== "search") go({ name: "search" });
    } else if (event.key === "Escape") box.blur();
  });
  $("top-search-clear").addEventListener("click", () => {
    box.value = "";
    box.focus();
    typed();
  });
  $("open-settings").addEventListener("click", () => go({ name: "settings" }));
  document.querySelector("[data-close-panel]").addEventListener("click", closePanel);
  document.addEventListener("keydown", onKey);
  document.addEventListener("mouseup", (event) => {
    if (event.button !== 3 && event.button !== 4) return;
    event.preventDefault();
    mouseNav(event.button === 3 ? "back" : "forward");
  });
  window.__TAURI__?.event.listen("mouse-nav", (event) => mouseNav(event.payload));
  if (isApp) windowBar();
  $("screen").addEventListener("scroll", () => {
    document.querySelector(".topbar").classList.toggle("solid", $("screen").scrollTop > TOPBAR_SOLID_AFTER);
  }, { passive: true });
}

async function start() {
  wireChrome();
  api.onDownloads(onDownloads);
  api.onFinished(onDownloadFinished);
  api.onVpn(onVpn);
  api.onAutoFetched((what) => toast(`Started downloading ${what} automatically.`));
  api.vpn().then(onVpn);
  $("vpn-pill").addEventListener("click", () => isApp && go({ name: "settings" }));
  if (isApp) {
    initPlayer(refresh);
    const { listen } = window.__TAURI__.event;
    listen("scan-progress", (event) => onScanProgress(event.payload));
    listen("library-changed", refresh);
  }
  await loadLibrary();
  render();
}

start();
