// One interface for the screens, two sources behind it: the desktop app's
// real library, or the invented demo catalogue when opened in a plain browser.

import { coloursFor, runtime } from "./dom.js";
import { demo } from "./demo.js";

export const isApp = Boolean(window.__TAURI__);

const IMAGE_BASE = "https://image.tmdb.org/t/p/";

function image(path, size) {
  if (!path) return null;
  return path.startsWith("http") ? path : `${IMAGE_BASE}${size}${path}`;
}
const invoke = isApp ? window.__TAURI__.core.invoke : null;

function fraction(file) {
  return file && file.duration > 0 ? Math.min(1, file.position / file.duration) : 0;
}

/** Converts a library row from the Rust side into the shape the screens use. */
function fromLibrary(row, resumeFile) {
  const series = row.kind === "show";
  const watchedShare = row.file_count > 0 ? row.watched_count / row.file_count : 0;
  return {
    id: row.id,
    title: row.name,
    kind: series ? "Series" : "Film",
    year: row.year,
    genre: row.genres[0] ?? "",
    genres: row.genres,
    rating: row.rating > 0 ? row.rating.toFixed(1) : "",
    length: series ? `${row.file_count} episode${row.file_count === 1 ? "" : "s"}` : "",
    seasons: series ? 1 : 0,
    inLibrary: true,
    watchProgress: resumeFile ? fraction(resumeFile) : watchedShare,
    watched: row.file_count > 0 && row.watched_count >= row.file_count,
    resume: Boolean(resumeFile),
    colours: coloursFor(row.name),
    description: row.overview,
    poster: image(row.poster, "w342"),
    backdrop: image(row.backdrop, "w1280"),
    favourite: row.favourite,
    myRating: row.my_rating,
    anime: row.anime,
    score: row.rating,
    tmdbId: row.tmdb_id,
    addedAt: row.added_at,
    justDownloaded: row.just_downloaded,
  };
}

function episodeFrom(file) {
  return {
    id: file.id,
    season: file.season ?? 1,
    number: file.episode,
    name: file.episode != null ? `Episode ${file.episode}` : file.path.split("/").pop(),
    runtime: runtime(file.duration),
    progress: file.watched && file.position <= 0 ? 1 : fraction(file),
    watched: file.watched,
    file,
  };
}

const listen = isApp ? window.__TAURI__.event.listen : null;
const online = new Map();
const downloads = new Map();
const downloadListeners = new Set();
const finishListeners = new Set();
const vpnListeners = new Set();

function backendKind(item) {
  return item.kind === "Series" ? "show" : "movie";
}

/** Film genre ids that mean the same as a series genre, which is what the taste profile is kept in. */
const AS_SERIES_GENRE = { 28: 10759, 12: 10759, 878: 10765, 14: 10765, 10752: 10768, 53: 9648 };
const ANIMATION_GENRE = 16;
const MATCH_LOWEST = 40;
const MATCH_SPAN = 58;
const MATCH_TASTE_SHARE = 0.85;
const MATCH_ACCLAIM_FROM = 6;
const MATCH_ACCLAIM_TO = 9;

/** The viewer's liking per genre, fetched once and again after anything is rated. */
let taste = null;
/** Ratings given to titles outside the library, by "kind:tmdb id". */
const onlineRatings = new Map();
/** Titles outside the library on the want-to-watch list, as the catalogue gave them, by "kind:tmdb id". */
const wantList = new Map();
/** How strongly a title is tied to what has been rated, -1 to 1, by "kind:tmdb id". */
const affinities = new Map();
/** How far a tie to loved titles lifts a match towards the top, and a tie to disliked ones cuts it. */
const TIE_LIFT = 0.8;
const TIE_CUT = 0.6;
function loadTaste() {
  if (!invoke) return;
  invoke("taste").then((found) => (taste = found)).catch(() => {});
  invoke("online_ratings")
    .then((found) => {
      onlineRatings.clear();
      for (const rated of found) onlineRatings.set(`${rated.kind}:${rated.tmdb_id}`, rated.rating);
    })
    .catch(() => {});
  invoke("affinity")
    .then((found) => {
      affinities.clear();
      for (const tie of found) affinities.set(`${tie.kind}:${tie.tmdb_id}`, tie.score);
    })
    .catch(() => {});
}
loadTaste();

/**
 * How well a title outside the library is likely to suit, as a percentage:
 * how much its genres are liked and a little how well it is rated, then
 * moved by how closely it goes with titles the viewer has rated.
 * Nothing when there is nothing to go on.
 */
function matchFor(found) {
  const weights = found.anime ? taste?.anime : taste?.usual;
  const tie = affinities.get(`${found.kind}:${found.tmdb_id}`) ?? 0;
  const genres = [...new Set((found.genres ?? []).map((id) => AS_SERIES_GENRE[id] ?? id))].filter((id) => !(found.anime && id === ANIMATION_GENRE));
  const known = weights && Object.keys(weights).length > 0 && genres.length > 0;
  if (!known && !tie) return 0;
  const fit = known ? genres.reduce((sum, id) => sum + (weights[id] ?? 0), 0) / genres.length : 0;
  const acclaim = Math.min(1, Math.max(0, (found.rating - MATCH_ACCLAIM_FROM) / (MATCH_ACCLAIM_TO - MATCH_ACCLAIM_FROM)));
  const byGenre = fit * MATCH_TASTE_SHARE + acclaim * (1 - MATCH_TASTE_SHARE);
  // Going with titles the viewer loves counts for more than sharing a genre; going with disliked ones counts against.
  const score = tie > 0 ? byGenre + (1 - byGenre) * tie * TIE_LIFT : byGenre * (1 + tie * TIE_CUT);
  return Math.round(MATCH_LOWEST + MATCH_SPAN * score);
}

/** "Coming 12 Mar 2027" for a release day still ahead, otherwise nothing. */
function comingText(date) {
  if (!date) return "";
  const day = new Date(`${date}T00:00:00`);
  if (Number.isNaN(day.getTime()) || day <= new Date()) return "";
  return `Coming ${day.toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" })}`;
}

/** Converts a title found online (not in the library) into the screen shape. */
function fromOnline(found) {
  return {
    id: found.key,
    tmdbId: found.tmdb_id || null,
    title: found.name,
    kind: found.kind === "show" ? "Series" : "Film",
    year: found.year,
    coming: comingText(found.date),
    myRating: onlineRatings.get(`${found.kind}:${found.tmdb_id}`) ?? 0,
    favourite: wantList.has(`${found.kind}:${found.tmdb_id}`),
    raw: found,
    genreIds: found.genres ?? [],
    match: matchFor(found) || undefined,
    genre: "",
    genres: [],
    rating: found.rating > 0 ? found.rating.toFixed(1) : "",
    length: "",
    seasons: 0,
    inLibrary: false,
    watchProgress: 0,
    resume: false,
    colours: coloursFor(found.name),
    description: found.overview,
    poster: image(found.poster, "w342"),
    backdrop: image(found.backdrop ?? found.poster, "w1280"),
    score: found.rating,
    anime: Boolean(found.anime),
    because: found.because ?? "",
    justDownloaded: false,
  };
}

function setDownloads(list) {
  // One entry per title: the download that is running (or, failing that, the
  // first in line), with the title's other downloads listed in `queue`.
  const rank = (d) => ({ queued: 3, failed: 2, paused: 1 })[d.state] ?? 0;
  const byTitle = new Map();
  for (const item of list) {
    const entry = { ...item, source: { label: item.label, size: item.size } };
    byTitle.set(item.titleId, [...(byTitle.get(item.titleId) ?? []), entry]);
  }
  downloads.clear();
  for (const [titleId, entries] of byTitle) {
    const [first, ...rest] = entries.map((entry, i) => ({ entry, i })).sort((a, b) => rank(a.entry) - rank(b.entry) || a.i - b.i).map((x) => x.entry);
    downloads.set(titleId, { ...first, queue: rest });
  }
  for (const listener of downloadListeners) listener(downloads);
}

if (isApp) {
  listen("downloads", (event) => setDownloads(event.payload));
  listen("download-finished", (event) => {
    online.delete(event.payload.key);
    for (const listener of finishListeners) listener(event.payload);
  });
  listen("vpn-status", (event) => {
    for (const listener of vpnListeners) listener(event.payload);
  });
  invoke("downloads_list").then(setDownloads);
}

const app = {
  onlineSearch: true,
  canPlay: true,

  async library() {
    const library = await invoke("get_library");
    const resume = new Map(library.continue_watching.map((r) => [r.title.id, r.file]));
    return library.titles.map((row) => fromLibrary(row, resume.get(row.id)));
  },

  async detail(id) {
    if (typeof id === "string") {
      const item = online.get(id);
      if (!item) throw new Error("That title is no longer available. Search for it again.");
      return { title: item, episodes: [] };
    }
    const [{ title, files }, library] = await Promise.all([invoke("get_title", { id }), invoke("get_library")]);
    const resume = library.continue_watching.find((r) => r.title.id === id)?.file;
    const item = fromLibrary(title, resume);
    item.seasons = new Set(files.map((f) => f.season ?? 1)).size;
    if (item.kind === "Film") item.length = runtime(files[0]?.duration);
    return { title: item, episodes: files.map(episodeFrom), files };
  },

  /** Puts a title on the want-to-watch list or takes it off, whether or not the library has it. */
  setList: async (item, on) => {
    if (item.inLibrary) return invoke("set_favourite", { id: item.id, favourite: on });
    const [kind, key] = [backendKind(item), `${backendKind(item)}:${item.tmdbId}`];
    await invoke("set_watchlist", { kind, tmdbId: item.tmdbId, found: item.raw ?? { key: item.id, kind, tmdb_id: item.tmdbId, name: item.title, year: item.year ?? null }, on });
    if (on) wantList.set(key, item.raw);
    else wantList.delete(key);
  },
  /** The want-to-watch titles that are not in the library. */
  watchlist: async () => {
    const found = await invoke("watchlist");
    wantList.clear();
    for (const entry of found) wantList.set(`${entry.kind}:${entry.tmdb_id}`, entry);
    const items = found.map(fromOnline);
    for (const item of items) if (!online.has(item.id)) online.set(item.id, item);
    return items;
  },
  /** Rates a title, whether or not the library has it. */
  rate: async (item, rating) => {
    if (item.inLibrary) await invoke("set_rating", { id: item.id, rating });
    else {
      const rated = { kind: backendKind(item), tmdb_id: item.tmdbId, rating, anime: Boolean(item.anime), genres: item.genreIds ?? [] };
      await invoke("rate_online", { rated, name: item.title });
    }
    loadTaste();
  },

  /** Titles not in the library that fit what the viewer has liked. */
  /** The main cast of a title: [{ id, name, character, photo }]. */
  async cast(item) {
    if (!item.tmdbId) return [];
    const found = await invoke("cast", { kind: backendKind(item), tmdbId: item.tmdbId });
    return found.map((person) => ({ ...person, photo: image(person.photo, "w185") }));
  },

  /** Everything someone has acted in, best known first. */
  async personTitles(personId) {
    const items = (await invoke("person_titles", { personId })).map(fromOnline);
    for (const found of items) if (!online.has(found.id)) online.set(found.id, found);
    return items;
  },

  /** Titles like this one that the library does not have. */
  async similar(item) {
    if (!item.tmdbId) return [];
    const items = (await invoke("similar", { kind: backendKind(item), tmdbId: item.tmdbId })).map(fromOnline);
    for (const found of items) online.set(found.id, found);
    return items;
  },

  /** Titles that go with a whole set of titles (a row) and are not in the library, closest first. */
  async related(items) {
    const seeds = items.filter((item) => item.tmdbId).map((item) => ({ kind: backendKind(item), tmdbId: item.tmdbId }));
    if (!seeds.length) return [];
    const found = (await invoke("related", { seeds })).map(fromOnline);
    for (const item of found) online.set(item.id, item);
    return found;
  },

  /** What the catalogue lists about a title (status, dates, counts, who made it), or null. */
  async titleFacts(item) {
    if (!item.tmdbId) return null;
    const facts = await invoke("title_facts", { kind: backendKind(item), tmdbId: item.tmdbId });
    if (!facts) return null;
    return {
      status: facts.status,
      firstDate: facts.first_date,
      lastDate: facts.last_date,
      seasons: facts.seasons,
      episodes: facts.episodes,
      minutes: facts.runtime,
      genres: facts.genres,
      studios: facts.studios,
      networks: facts.networks,
      country: facts.country,
      votes: facts.votes,
      next: facts.next && { season: facts.next.season, number: facts.next.episode, name: facts.next.name, airDate: facts.next.air_date },
    };
  },

  /** Every episode the catalogue lists for one season: [{ season, number, name, airDate, still, minutes }]. */
  async seasonGuide(item, season) {
    if (!item.tmdbId || item.kind !== "Series") return [];
    const listed = await invoke("season_guide", { tmdbId: item.tmdbId, season });
    return listed.map((e) => ({ season: e.season, number: e.episode, name: e.name, airDate: e.air_date, still: image(e.still, "w300"), minutes: e.runtime }));
  },

  platforms: () => invoke("platforms"),

  /** Rows of what one streaming platform is known for: [{ heading, kind, items }]. */
  async platformRows(platform) {
    const rows = await invoke("platform_rows", { platform });
    return rows.map((row) => {
      const items = row.items.map(fromOnline);
      for (const item of items) online.set(item.id, item);
      return { ...row, items };
    });
  },

  /** Charts of titles the library does not have: [{ heading, kind, items }]. */
  async discover() {
    const rows = await invoke("discover");
    return rows.map((row) => {
      const items = row.items.map(fromOnline);
      for (const item of items) online.set(item.id, item);
      return { ...row, items };
    });
  },

  /** What came out lately, library titles included: [{ heading, kind, items }]; a series carries `aired`. */
  /** "Not interested": keeps a title out of Discover and the new-release rows from now on. */
  hide: (item, hide = true) => invoke("hide_title", { kind: backendKind(item), tmdbId: item.tmdbId, name: item.title, hide }),
  hiddenCount: () => invoke("hidden_count"),
  unhideAll: () => invoke("unhide_all"),

  async newReleases() {
    const rows = await invoke("new_releases");
    return rows.map((row) => {
      const items = row.items.map((found) => ({
        ...fromOnline(found),
        aired: found.aired ? { season: found.aired.season, episode: found.aired.episode, name: found.aired.name, airDate: found.aired.air_date } : null,
      }));
      for (const item of items) if (!online.has(item.id)) online.set(item.id, item);
      return { ...row, items };
    });
  },

  async suggestions() {
    const items = (await invoke("suggestions")).map(fromOnline);
    for (const item of items) online.set(item.id, item);
    return items;
  },

  /** Address of a muted trailer for the title, or null when there is none. */
  /** Seasons the series has according to TMDB, or null when unknown. */
  seasonCount: (item) => (item.tmdbId ? invoke("season_count", { tmdbId: item.tmdbId }).catch(() => null) : Promise.resolve(null)),
  trailer: (item) => (item.tmdbId ? invoke("trailer", { kind: backendKind(item), tmdbId: item.tmdbId }) : Promise.resolve(null)),
  setWatched: (fileId, watched) => invoke("set_watched", { fileId, watched }),

  async searchOnline(query, filter) {
    const kind = { Shows: "show", Films: "movie", Anime: "anime" }[filter] ?? "";
    const found = await invoke("online_search", { query, kind });
    const items = found.map(fromOnline);
    for (const item of items) online.set(item.id, item);
    return items;
  },

  sources: (item, season = null, episode = null) =>
    invoke("find_sources", { name: item.title, year: item.year ?? null, kind: backendKind(item), season, episode, anime: Boolean(item.anime) }),

  /** The episodes of one season, as TMDB lists them: [{ number, name }]. Empty when unknown. */
  async seasonEpisodes(item, season) {
    if (!item.tmdbId) return [];
    const found = await invoke("season_episodes", { tmdbId: item.tmdbId, season }).catch(() => []);
    return found.map((e) => ({ number: e.episode, name: e.name }));
  },

  /** Broadcast episodes missing from the seasons the library has some of: [{ season, number, name }]. */
  async missingEpisodes(item) {
    if (typeof item.id !== "number" || item.kind !== "Series") return [];
    const found = await invoke("missing_episodes", { titleId: item.id });
    return found.map((e) => ({ season: e.season, number: e.episode, name: e.name || `Episode ${e.episode}`, missing: true }));
  },

  /** Series whose latest broadcast episode the library does not have: [{ titleId, season, episode, name }]. */
  async newEpisodes() {
    const found = await invoke("new_episodes");
    return found.map((e) => ({ titleId: e.title_id, season: e.season, episode: e.episode, name: e.name, airDate: e.air_date }));
  },

  download: (item, _index, source) =>
    invoke("download_start", {
      request: {
        key: String(item.id), name: item.title, kind: backendKind(item), year: item.year ?? null,
        tmdb_id: item.tmdbId ?? null, link: source.link, label: source.label, size: source.size, release: source.releaseName ?? "",
      },
    }),

  cancel: (id) => invoke("download_cancel", { key: String(id) }),
  retry: (id) => invoke("download_retry", { key: String(id) }),
  pause: (id) => invoke("download_pause", { key: String(id) }),
  resume: (id) => invoke("download_resume", { key: String(id) }),
  downloadFirst: (id) => invoke("download_first", { key: String(id) }),
  /** Saves the order the downloads were dragged into. */
  reorderDownloads: (ids) => invoke("download_reorder", { keys: ids.map(String) }),
  pauseAll: (paused) => invoke("downloads_pause_all", { paused }),
  /** How many downloads run at once (1 to 6). */
  maxDownloads: async () => Number((await invoke("get_settings")).max_downloads) || 2,
  setMaxDownloads: (count) => invoke("set_setting", { key: "max_downloads", value: String(count) }),
  downloads: () => downloads,
  onDownloads: (listener) => downloadListeners.add(listener),
  onFinished: (listener) => finishListeners.add(listener),
  /** The series of films a film belongs to: { name, items } or null. */
  async collection(item) {
    if (!item.tmdbId || item.kind !== "Film") return null;
    const found = await invoke("collection", { tmdbId: item.tmdbId });
    if (!found) return null;
    const items = found.items.map(fromOnline);
    for (const film of items) if (!online.has(film.id)) online.set(film.id, film);
    return { name: found.name, items };
  },
  /** Free room on each library folder's drive: [{ path, kind, free, total }] in bytes. */
  diskSpace: () => invoke("disk_space"),
  /** What is still to come out for followed and library series and wanted films, soonest first. */
  async upcoming() {
    const items = (await invoke("upcoming")).map((found) => ({ ...fromOnline(found), date: found.date, label: found.label }));
    for (const item of items) if (!online.has(item.id)) online.set(item.id, item);
    return items;
  },
  /** Titles being fetched automatically: [{ key, kind, tmdb_id, name, year, poster }]. */
  wanted: () => invoke("wanted_list"),
  /** `everything` (series only): fetch every episode there is, not just new ones. */
  setWanted: (item, on, everything = false) =>
    on
      ? invoke("wanted_add", { item: { key: "", kind: backendKind(item), tmdb_id: item.tmdbId ?? 0, name: item.title, year: item.year ?? null, anime: Boolean(item.anime), poster: item.poster ?? null, everything } })
      : invoke("wanted_remove", { kind: backendKind(item), tmdbId: item.tmdbId ?? 0 }),
  onAutoFetched: (listener) => listen("auto-fetched", (event) => listener(event.payload)),
  vpn: () => invoke("vpn_status"),
  hasFolders: async () => (await invoke("list_folders")).length > 0,
  onVpn: (listener) => vpnListeners.add(listener),
};

export const api = isApp ? app : demo;
