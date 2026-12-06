// The in-app video player controls. Only used inside the desktop app, where
// mpv draws the video underneath this page.

import { $, setIcon, toast, clock, dropdown } from "./dom.js";

const IDLE_MS = 3000;
const invoke = window.__TAURI__?.core.invoke;
const listen = window.__TAURI__?.event.listen;

const session = { fileId: null, title: null, queue: [], seeking: false, tracks: "", ended: 0, fullscreen: false, zoom: Number(localStorage.getItem("playerZoom")) || 0 };
let onClose = () => {};
let idleTimer;

function control(action, value) {
  return invoke("player_control", { action, value }).catch((error) => toast(String(error)));
}

function label(title, episode) {
  if (title.kind !== "Series" || !episode || episode.number == null) return title.title;
  return `${title.title} — S${episode.season} · E${episode.number}`;
}

function nextInQueue() {
  const index = session.queue.findIndex((e) => e.id === session.fileId);
  return index >= 0 ? session.queue[index + 1] ?? null : null;
}

/** Plays one file; `queue` is the title's episode list, used for "next episode". */
export async function play(title, episode, queue, restart = false) {
  try {
    await invoke("player_open", { fileId: episode.id, restart });
  } catch (error) {
    toast(String(error));
    return;
  }
  clearPrompt();
  Object.assign(session, { fileId: episode.id, title, queue, tracks: "" });
  $("p-title").textContent = label(title, episode);
  $("p-next").hidden = !nextInQueue();
  $("player").hidden = false;
  setZoom(session.zoom);
  document.documentElement.classList.add("playing");
  wake();
  $("p-surface").focus();
}

function playNext() {
  const next = nextInQueue();
  if (next) play(session.title, next, session.queue, true);
}

async function close() {
  if (session.fileId == null) return;
  const title = session.title;
  session.fileId = null;
  clearPrompt();
  closeSubtitleFinder();
  await invoke("player_stop");
  await invoke("set_fullscreen", { fullscreen: false });
  session.fullscreen = false;
  document.documentElement.classList.remove("fullscreen");
  document.documentElement.classList.remove("playing");
  $("player").hidden = true;
  onClose(title);
}

function wake() {
  $("player").classList.remove("idle");
  clearTimeout(idleTimer);
  idleTimer = setTimeout(() => {
    if (!$("player").querySelector('.dd-button[aria-expanded="true"]')) $("player").classList.add("idle");
    else wake();
  }, IDLE_MS);
}

function fillRange(input) {
  const span = input.max - input.min || 1;
  input.style.setProperty("--fill", `${((input.value - input.min) / span) * 100}%`);
}

const trackPickers = {};

const FIND_ONLINE = "find";

function syncTracks(holder, tracks, withOff) {
  const options = tracks.map((t) => ({ value: String(t.id), label: t.label }));
  if (withOff) options.unshift({ value: "0", label: "Off" });
  // The subtitle list always offers looking one up, so it shows even with no tracks.
  if (withOff) options.push({ value: FIND_ONLINE, label: "Find online…" });
  trackPickers[holder.id].setOptions(options, String(tracks.find((t) => t.selected)?.id ?? 0));
  holder.parentElement.hidden = withOff ? false : tracks.length < 2;
}

/* ---------- Finding subtitles online ---------- */

function closeSubtitleFinder() {
  document.getElementById("sub-finder")?.remove();
}

async function openSubtitleFinder() {
  closeSubtitleFinder();
  // Put the list back on what is really selected rather than on "Find online".
  session.tracks = "";
  const fileId = session.fileId;
  const el = (tag, props = {}, ...children) => {
    const node = Object.assign(document.createElement(tag), props);
    node.append(...children);
    return node;
  };
  const status = el("p", {}, "Looking for subtitles…");
  const list = el("ul");
  const close = el("button", { className: "btn small glass close", textContent: "Close", onclick: closeSubtitleFinder });
  const panel = el("div", { id: "sub-finder", className: "sub-finder" }, close, el("h3", { textContent: "Subtitles online" }), status, list);
  panel.setAttribute("role", "dialog");
  panel.setAttribute("aria-label", "Subtitles online");
  panel.addEventListener("click", (event) => event.stopPropagation());
  $("player").append(panel);
  let language = "en";
  try {
    language = (await invoke("get_settings")).subtitle_language || "en";
    const found = await invoke("subtitles_search", { fileId, language });
    if (!panel.isConnected) return;
    status.textContent = found.length ? `${found.length} found in "${language}", most used first. Choose one to add it.` : `None found in "${language}". The language can be changed in Settings.`;
    list.append(...found.map((entry) => {
      const button = el("button", {}, entry.release, el("small", { textContent: `${entry.downloads.toLocaleString()} downloads${entry.hearingImpaired ? " · with sound descriptions" : ""}` }));
      button.onclick = async () => {
        status.textContent = "Fetching…";
        try {
          await invoke("subtitles_fetch", { fileId, subtitleId: entry.id, language });
          toast("Subtitle added and saved beside the video.");
          closeSubtitleFinder();
        } catch (error) {
          status.textContent = String(error);
        }
      };
      return el("li", {}, button);
    }));
  } catch (error) {
    if (panel.isConnected) status.textContent = String(error);
  }
}

function onState(s) {
  if (s.file_id !== session.fileId) return;
  if (!session.seeking && s.duration > 0) {
    $("p-seek").value = Math.round((s.position / s.duration) * 1000);
    fillRange($("p-seek"));
  }
  $("p-time").textContent = clock(s.position);
  $("p-left").textContent = `-${clock(s.duration - s.position)}`;
  const paused = s.paused || s.ended;
  setIcon($("p-play"), paused ? "play" : "pause");
  $("p-play").setAttribute("aria-label", paused ? "Play" : "Pause");
  setIcon($("p-mute"), s.muted ? "muted" : "volume");
  $("p-mute").setAttribute("aria-label", s.muted ? "Unmute" : "Mute");
  $("p-mute").dataset.muted = s.muted ? "1" : "";
  if (document.activeElement !== $("p-volume")) {
    $("p-volume").value = Math.min(100, s.volume);
    fillRange($("p-volume"));
  }
  const signature = JSON.stringify([s.audio, s.subtitles]);
  if (signature !== session.tracks) {
    session.tracks = signature;
    syncTracks($("p-audio"), s.audio, false);
    syncTracks($("p-subs"), s.subtitles, true);
  }
  if (paused) wake();
  syncPrompt(s);
  if (s.ended && session.ended !== s.file_id) {
    session.ended = s.file_id;
    if (nextInQueue()) playNext();
    else close();
  } else if (!s.ended && session.ended === s.file_id) {
    session.ended = 0;
  }
}

/* ---------- Skip intro, and what to do at the credits ---------- */

const INTRO = /\b(intro|opening|op|recap|previously)\b/i;
const CREDITS = /\b(credits?|ending|ed|outro|end)\b/i;
const NEXT_COUNTDOWN = 10;
/** Without chapter marks, the last stretch of an episode is taken to be its credits. */
const TAIL_SECONDS = 30;
const prompt = { kind: "", dismissed: "", timer: null, left: 0 };

function clearPrompt() {
  clearInterval(prompt.timer);
  prompt.timer = null;
  prompt.kind = "";
  $("p-prompt").hidden = true;
  $("p-prompt").replaceChildren();
}

function promptButton(text, action, primary = false) {
  const button = document.createElement("button");
  button.className = `btn small${primary ? " primary" : " glass"}`;
  button.textContent = text;
  button.onclick = (event) => {
    event.stopPropagation();
    action();
  };
  return button;
}

function showPrompt(kind, build) {
  if (prompt.kind === kind) return;
  clearPrompt();
  prompt.kind = kind;
  build($("p-prompt"));
  $("p-prompt").hidden = false;
}

/** Moves on to the next episode, counting the one being left as watched. */
function finishAndNext() {
  const done = session.fileId;
  clearPrompt();
  playNext();
  if (done != null) invoke("set_watched", { fileId: done, watched: true }).catch(() => {});
}

function syncPrompt(s) {
  const chapters = s.chapters ?? [];
  const at = chapters.findLastIndex((c) => s.position >= c.start);
  const current = chapters[at];
  const id = (kind) => `${s.file_id}:${kind}:${at}`;
  if (current && INTRO.test(current.title) && chapters[at + 1] && prompt.dismissed !== id("intro")) {
    const label = /recap|previously/i.test(current.title) ? "Skip recap" : "Skip intro";
    return showPrompt(id("intro"), (box) => box.append(promptButton(label, () => {
      control("seek", chapters[at + 1].start);
      clearPrompt();
    }, true)));
  }
  const next = nextInQueue();
  const lastChapter = at === chapters.length - 1 && at > 0;
  const inCredits = current && CREDITS.test(current.title) && lastChapter && s.position > s.duration * 0.6;
  const inTail = !chapters.some((c) => CREDITS.test(c.title)) && s.duration > 300 && s.duration - s.position <= TAIL_SECONDS;
  if (next && (inCredits || inTail) && !s.ended && prompt.dismissed !== id("next")) {
    return showPrompt(id("next"), (box) => {
      prompt.left = NEXT_COUNTDOWN;
      const go = promptButton(`Next episode in ${prompt.left}`, finishAndNext, true);
      const stay = promptButton("Watch credits", () => {
        prompt.dismissed = id("next");
        clearPrompt();
      });
      box.append(go, stay);
      prompt.timer = setInterval(() => {
        prompt.left -= 1;
        go.textContent = `Next episode in ${Math.max(prompt.left, 0)}`;
        if (prompt.left <= 0) finishAndNext();
      }, 1000);
    });
  }
  if (prompt.kind) clearPrompt();
}

const ZOOMS = ["Fit", "Zoom", "Fill"];
const ZOOM_HINTS = ["Whole picture", "Enlarged to hide black bars", "Fills the window, cropping the edges"];

function setZoom(mode) {
  session.zoom = mode;
  localStorage.setItem("playerZoom", String(mode));
  $("p-zoom").textContent = ZOOMS[mode];
  $("p-zoom").setAttribute("aria-label", `Picture size: ${ZOOMS[mode]}. ${ZOOM_HINTS[mode]}`);
  control("zoom", mode);
}

function toggleFullscreen() {
  session.fullscreen = !session.fullscreen;
  document.documentElement.classList.toggle("fullscreen", session.fullscreen);
  invoke("set_fullscreen", { fullscreen: session.fullscreen });
}

/** Handles a key press while a video is playing. Returns true when playing. */
export function playerKey(event) {
  if (session.fileId == null) return false;
  const field = ["INPUT", "SELECT"].includes(event.target.tagName);
  if (field && event.target.type !== "range") return true;
  wake();
  const actions = {
    " ": () => control("toggle_pause"),
    k: () => control("toggle_pause"),
    ArrowLeft: () => control("skip", -10),
    ArrowRight: () => control("skip", 30),
    f: toggleFullscreen,
    z: () => {
      setZoom((session.zoom + 1) % ZOOMS.length);
      toast(`${ZOOMS[session.zoom]}: ${ZOOM_HINTS[session.zoom].toLowerCase()}`);
    },
    m: () => $("p-mute").click(),
    n: playNext,
    Escape: close,
  };
  const action = actions[event.key];
  if (!action) return true;
  if (event.key === " " && event.target.tagName === "BUTTON" && event.target.id !== "p-surface") return true;
  if (event.key.startsWith("Arrow") && event.target.type === "range") return true;
  event.preventDefault();
  action();
  return true;
}

export function initPlayer(closed) {
  onClose = closed;
  for (const [id, name] of [["p-back", "back"], ["p-play", "pause"], ["p-rewind", "rewind"], ["p-forward", "forward"], ["p-mute", "volume"], ["p-full", "full"]]) {
    setIcon($(id), name);
  }
  $("p-back").onclick = close;
  $("p-play").onclick = () => control("toggle_pause");
  $("p-surface").onclick = () => control("toggle_pause");
  $("p-surface").ondblclick = toggleFullscreen;
  $("p-rewind").onclick = () => control("skip", -10);
  $("p-forward").onclick = () => control("skip", 30);
  $("p-mute").onclick = () => control("mute", $("p-mute").dataset.muted ? 0 : 1);
  $("p-full").onclick = toggleFullscreen;
  $("p-zoom").onclick = () => setZoom((session.zoom + 1) % ZOOMS.length);
  $("p-next").onclick = playNext;
  trackPickers["p-audio"] = dropdown({ label: "Audio", options: [], up: true, onChange: (value) => control("audio", Number(value)) });
  trackPickers["p-subs"] = dropdown({ label: "Subtitles", options: [], up: true, onChange: (value) => (value === FIND_ONLINE ? openSubtitleFinder() : control("subtitle", Number(value))) });
  $("p-audio").append(trackPickers["p-audio"]);
  $("p-subs").append(trackPickers["p-subs"]);
  $("p-volume").oninput = (e) => {
    fillRange(e.target);
    control("volume", Number(e.target.value));
  };

  const seek = $("p-seek");
  let duration = 0;
  listen("player-state", (event) => {
    duration = event.payload.duration;
    onState(event.payload);
  });
  seek.addEventListener("pointerdown", () => (session.seeking = true));
  seek.addEventListener("input", () => fillRange(seek));
  seek.addEventListener("change", async () => {
    await control("seek", (seek.value / 1000) * duration);
    session.seeking = false;
  });
  $("player").addEventListener("pointermove", wake);
  $("player").addEventListener("pointerdown", wake);
}
