// A made-up catalogue so the whole interface can be explored in a plain
// browser, without the desktop app, a media library or any indexer.
// Every title, description and release name here is invented.

import { suggest } from "./suggest.js";

const SERIES = "Series";
const FILM = "Film";

function title(id, name, kind, year, genre, rating, length, seasons, colours, description, extra = {}) {
  return {
    id, title: name, kind, year, genre, genres: [genre], rating, length, seasons,
    inLibrary: true, watchProgress: 0, colours, description,
    poster: null, backdrop: null, favourite: false, myRating: 0, justDownloaded: false, resume: false, ...extra,
  };
}

const LIBRARY = [
  title("d1", "The Ninth Lighthouse", SERIES, 2024, "Mystery", "15", "2 seasons", 2, ["#1F6F8B", "#12355B", "#0A1A2B"],
    "A keeper arrives at a remote light that has had eight keepers before her, none of whom left a record of leaving.",
    { label: "New season · Series", watchProgress: 0.35, resume: true }),
  title("d2", "Saltwater Almanac", FILM, 2023, "Drama", "12", "1h 52m", 0, ["#B5523B", "#5E2A35", "#1E1018"],
    "Over one long summer, a boatbuilder teaches his estranged daughter the tides, and she teaches him how to leave.",
    { label: "Award winner · Film" }),
  title("d3", "Copper Sky", SERIES, 2025, "Sci-Fi", "15", "1 season", 1, ["#C97B2E", "#6B3A1E", "#1A1009"],
    "A survey crew maps a desert that rearranges itself each night, and starts to suspect the map is being read back.",
    { label: "Trending · Series", watchProgress: 0.6, resume: true }),
  title("d4", "Paper Lanterns", FILM, 2021, "Romance", "PG", "1h 41m", 0, ["#D0704B", "#7A3E5C", "#1D1220"],
    "Two rival lantern makers are forced to share a workshop the week before the festival that decides their trade."),
  title("d5", "Night Harbour", FILM, 2019, "Thriller", "15", "2h 04m", 0, ["#2A4D7A", "#1B2A49", "#0A0F1C"],
    "A harbour pilot guides one ship too many into port and spends the night trying to find out what was aboard.",
    { watchProgress: 0.82, resume: true }),
  title("d6", "Tidewater", SERIES, 2020, "Drama", "12", "3 seasons", 3, ["#2F7F78", "#1D4E57", "#0B1C20"],
    "Three generations of one family run a failing ferry line across an estuary that is slowly moving."),
  title("d7", "Glass Garden", SERIES, 2022, "Fantasy", "12", "2 seasons", 2, ["#4E8F5B", "#27543F", "#0C1B14"],
    "A botanist inherits a greenhouse where every plant remembers the person who last watered it."),
  title("d8", "Quiet Orbit", FILM, 2022, "Sci-Fi", "12", "1h 58m", 0, ["#5B5FC7", "#2B2E6E", "#0D0E24"],
    "Alone on a relay station, an engineer notices that the silence between transmissions has started to repeat."),
  title("d9", "Low Tide Radio", SERIES, 2023, "Comedy", "12", "1 season", 1, ["#D49B3A", "#8A4B2B", "#1F130C"],
    "A pirate radio station run from a beached trawler becomes the only thing a seaside town agrees on."),
  title("d10", "Hollow Pines", FILM, 2020, "Horror", "18", "1h 37m", 0, ["#3F6B4A", "#22382B", "#0A120D"],
    "A trail crew clearing storm damage finds a path on the mountain that is not on any of their maps."),
  title("d11", "The Cartographer's Daughter", FILM, 2024, "Adventure", "PG", "2h 11m", 0, ["#A9743A", "#5A4630", "#17120C"],
    "Following the unfinished margin of her mother's last chart, a young surveyor sails past the edge of the survey."),
  title("d13", "Paper Kite Academy", SERIES, 2023, "Animation", "12", "2 seasons", 2, ["#E0709A", "#6A3A8C", "#1A1026"],
    "At a school on a floating island, first-years learn to fly kites big enough to carry them home.", { anime: true }),
  title("d14", "The Clockmaker of Hoshi Lane", FILM, 2021, "Animation", "PG", "1h 48m", 0, ["#3FA7A0", "#2A4C7A", "#0C1626"],
    "A girl apprenticed to a clockmaker finds one clock in the shop that runs a single day behind.", { anime: true }),
  title("d12", "Ember & Ash", SERIES, 2021, "Crime", "15", "2 seasons", 2, ["#C2452D", "#5F1F1F", "#1A0B0B"],
    "A fire investigator and an insurance adjuster keep arriving at the same scenes with opposite conclusions."),
];

const ONLINE = [
  title("o1", "Northern Signal", SERIES, 2025, "Thriller", "15", "1 season", 1, ["#3C6E9E", "#1E3350", "#0A121E"],
    "A weather station above the Arctic Circle starts receiving forecasts for days that have already happened."),
  title("o2", "The Long Meridian", FILM, 2023, "Adventure", "12", "2h 19m", 0, ["#B8862F", "#6A4A22", "#1B140A"],
    "Two brothers walk a line of longitude across a continent to settle a bet their father made."),
  title("o3", "Velvet Static", SERIES, 2022, "Drama", "15", "2 seasons", 2, ["#8A3F7A", "#44224E", "#150B1A"],
    "The night staff of a failing television station decide to broadcast whatever they like until someone notices."),
  title("o4", "Harbour of Glass", FILM, 2024, "Mystery", "12", "1h 49m", 0, ["#4C8C99", "#27495A", "#0B181D"],
    "A glassblower is asked to restore a window and finds a confession leaded into its pattern."),
  title("o5", "Lighthouse Road", FILM, 2018, "Drama", "PG", "1h 33m", 0, ["#7C8FA8", "#3A475C", "#10141B"],
    "A postwoman on a coastal route delivers the last letters a village will ever receive by hand."),
  title("o6", "Night Ferry", SERIES, 2021, "Crime", "15", "1 season", 1, ["#33507A", "#1A2742", "#090D17"],
    "Every crossing has one passenger too many, and the purser is the only one who counts."),
  title("o7", "Salt and Ember", FILM, 2020, "Romance", "12", "1h 45m", 0, ["#C96A4A", "#6B2F38", "#1C0F13"],
    "A salt farmer and a glass furnace keeper share one stretch of beach and one unreliable supply boat."),
  title("o9", "Lantern Fox Express", SERIES, 2024, "Animation", "PG", "1 season", 1, ["#E08A3C", "#7A2F4A", "#1C0F18"],
    "A night train staffed by foxes carries lost things back to whoever is missing them.", { anime: true }),
  title("o8", "Orbit of Small Things", SERIES, 2024, "Sci-Fi", "PG", "1 season", 1, ["#6A63C9", "#2F2C73", "#0E0D25"],
    "The junior crew of an orbital greenhouse look after everything the senior crew has forgotten exists."),
].map((t) => ({ ...t, inLibrary: false }));

const EPISODE_NAMES = ["Arrival", "The Second Light", "Low Water", "What the Log Says", "Fog Signal", "Relief Boat", "Spring Tide", "The Keeper Before"];
const EPISODES_PER_SEASON = 6;
const SOURCE_DELAY_MS = 900;
const SEARCH_DELAY_MS = 750;
const TICK_MS = 450;

const SOURCE_TEMPLATES = [
  { quality: "HD", label: "1080p WEB-DL", tag: "1080p.WEB-DL.DDP5.1.H.264", size: "9.4 GB", codec: "H.264", seeders: 412, health: 0.92, best: true },
  { quality: "4K", label: "2160p WEB-DL HDR", tag: "2160p.WEB-DL.DDP5.1.HDR.H.265", size: "24.1 GB", codec: "H.265", seeders: 187, health: 0.74 },
  { quality: "HD", label: "720p WEB-DL", tag: "720p.WEB-DL.AAC2.0.H.264", size: "4.2 GB", codec: "H.264", seeders: 96, health: 0.51 },
  { quality: "SD", label: "480p WEBRip", tag: "480p.WEBRip.AAC2.0.x264", size: "1.6 GB", codec: "x264", seeders: 14, health: 0.16 },
];

const listeners = new Set();
const downloads = new Map();
let downloadSerial = 0;
const catalogue = new Map([...LIBRARY, ...ONLINE].map((t) => [t.id, t]));

function wait(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function notify() {
  for (const listener of listeners) listener(downloads);
}

function releaseName(item, tag, full = true) {
  const dotted = item.title.replace(/[^\p{L}\p{N}\s]/gu, "").trim().split(/\s+/).join(".");
  return item.kind === SERIES ? `${dotted}.${full ? "S01" : "S01E01"}.${tag}` : `${dotted}.${item.year}.${tag}`;
}

function matches(item, query, filter) {
  if (filter === "Shows" && item.kind !== SERIES) return false;
  if (filter === "Films" && item.kind !== FILM) return false;
  if (filter === "Anime" && !item.anime) return false;
  const needle = query.toLowerCase();
  return item.title.toLowerCase().includes(needle) || item.genre.toLowerCase().includes(needle);
}

function tick(titleId) {
  const download = downloads.get(titleId);
  if (!download || download.done || download.state === "paused") return;
  download.percent = Math.min(100, download.percent + 2 + Math.floor(Math.random() * 5));
  if (download.percent >= 100) {
    download.done = true;
    const item = catalogue.get(titleId);
    item.inLibrary = true;
    item.justDownloaded = true;
    item.addedAt = Date.now();
    const [next, ...rest] = download.queue;
    if (next) {
      downloads.set(titleId, { ...next, state: "downloading", speed: "11.2 MB/s", queue: rest });
      setTimeout(() => tick(titleId), TICK_MS);
    } else downloads.delete(titleId);
    notify();
    for (const listener of finished) listener({ key: titleId, title_id: titleId, name: item.title, error: null });
    return;
  }
  notify();
  setTimeout(() => tick(titleId), TICK_MS);
}

const finished = new Set();

const wantedDemo = new Map();

export const demo = {
  onlineSearch: true,
  canPlay: false,

  async library() {
    return [...catalogue.values()].filter((t) => t.inLibrary);
  },

  async detail(id) {
    const item = catalogue.get(id);
    const episodes = [];
    for (let season = 1; season <= item.seasons; season++) {
      for (let number = 1; number <= EPISODES_PER_SEASON; number++) {
        const seen = item.inLibrary && item.resume && season === 1;
        const progress = !seen ? 0 : number < 3 ? 1 : number === 3 ? item.watchProgress : 0;
        episodes.push({
          id: `${id}-${season}-${number}`, season, number,
          name: EPISODE_NAMES[(number - 1 + season * 3) % EPISODE_NAMES.length],
          runtime: `${44 + ((number * 7 + season * 3) % 14)}m`,
          progress, watched: progress >= 1,
        });
      }
    }
    return { title: item, episodes };
  },

  async setList(item, on) {
    catalogue.get(item.id).favourite = on;
  },
  async watchlist() {
    return [];
  },

  async rate(item, rating) {
    return this.setRating(item.id, rating);
  },
  async setRating(id, rating) {
    catalogue.get(id).myRating = rating;
  },

  async cast() {
    return [
      { id: 1, name: "Mara Ellison", character: "The Lighthouse Keeper", photo: null },
      { id: 2, name: "Tobias Wren", character: "Inspector Hale", photo: null },
    ];
  },

  async personTitles() {
    return ONLINE.filter((t) => !t.inLibrary).slice(0, 6);
  },

  async similar(item) {
    return ONLINE.filter((t) => !t.inLibrary && t.id !== item.id && t.genre === item.genre);
  },

  async related(items) {
    const shown = new Set(items.map((item) => item.id));
    return ONLINE.filter((t) => !t.inLibrary && !shown.has(t.id));
  },

  async titleFacts() {
    return null;
  },

  async seasonGuide() {
    return [];
  },

  async platforms() {
    return ["Netflix", "Prime Video", "Disney+"];
  },

  async platformRows(platform) {
    const missing = ONLINE.filter((t) => !t.inLibrary);
    return [{ heading: `Popular ${platform} series`, kind: "show", items: missing.filter((t) => t.kind === SERIES) }].filter((row) => row.items.length);
  },

  async seasonEpisodes(item, season) {
    const count = item.anime ? 170 : 8;
    return Array.from({ length: count }, (_, i) => ({ number: i + 1, name: `Episode ${i + 1}` }));
  },

  async missingEpisodes(item) {
    return item.kind === SERIES && item.inLibrary ? [{ season: 1, number: 2.5, name: "The One That Got Away", missing: true }] : [];
  },

  async newEpisodes() {
    const show = LIBRARY.find((t) => t.kind === SERIES);
    return show ? [{ titleId: show.id, season: 2, episode: 4, name: "The Long Way Round", airDate: "" }] : [];
  },

  hide: async () => {},
  hiddenCount: async () => 0,
  unhideAll: async () => 0,

  async newReleases() {
    const today = new Date().toISOString().slice(0, 10);
    const shows = ONLINE.filter((t) => t.kind === SERIES).map((t, i) => ({ ...t, aired: { season: 2, episode: i + 3, name: "The Long Way Round", airDate: today } }));
    return [
      { heading: "New episodes this week", kind: "show", items: shows },
      { heading: "Films newly out to watch at home", kind: "movie", items: ONLINE.filter((t) => t.kind !== SERIES).map((t) => ({ ...t, aired: null })) },
    ].filter((row) => row.items.length);
  },

  async discover() {
    const missing = ONLINE.filter((t) => !t.inLibrary);
    return [
      { heading: "Trending shows this week", kind: "show", items: missing.filter((t) => t.kind === SERIES) },
      { heading: "Trending films this week", kind: "movie", items: missing.filter((t) => t.kind !== SERIES) },
      { heading: "Popular anime", kind: "anime", items: missing.filter((t) => t.anime) },
    ].filter((row) => row.items.length);
  },

  async suggestions() {
    return suggest(LIBRARY, ONLINE.filter((t) => !t.inLibrary));
  },

  async seasonCount() {
    return 3;
  },

  async trailer() {
    return null;
  },

  async searchOnline(query, filter) {
    await wait(SEARCH_DELAY_MS);
    return ONLINE.filter((t) => !t.inLibrary && matches(t, query, filter));
  },

  async sources(item) {
    await wait(SOURCE_DELAY_MS);
    return SOURCE_TEMPLATES.map((s, i) => ({ ...s, fullSeason: item.kind === SERIES && i % 2 === 0, releaseName: releaseName(item, s.tag, i % 2 === 0) }));
  },

  async download(item, sourceIndex, source) {
    const entry = { id: `${item.id}@${++downloadSerial}`, titleId: item.id, percent: 0, sourceIndex, done: false, source, release: source.releaseName, speed: "11.2 MB/s", state: "downloading", queue: [] };
    const running = downloads.get(item.id);
    if (running) {
      running.queue.push({ ...entry, state: "queued", speed: "" });
      notify();
      return;
    }
    downloads.set(item.id, entry);
    notify();
    setTimeout(() => tick(item.id), TICK_MS);
  },

  async cancel(id) {
    for (const [titleId, download] of downloads) {
      if (download.id === id) {
        const [next, ...rest] = download.queue;
        if (next) downloads.set(titleId, { ...next, state: "downloading", speed: "11.2 MB/s", queue: rest });
        else downloads.delete(titleId);
      } else download.queue = download.queue.filter((waiting) => waiting.id !== id);
    }
    notify();
  },

  async retry() {},
  async pause(id) {
    for (const download of downloads.values()) if (download.id === id) download.state = "paused";
    notify();
  },
  async resume(id) {
    for (const [titleId, download] of downloads) {
      if (download.id !== id) continue;
      download.state = "downloading";
      setTimeout(() => tick(titleId), TICK_MS);
    }
    notify();
  },
  async downloadFirst() {},
  async reorderDownloads() {},
  async pauseAll(paused) {
    for (const download of [...downloads.values()]) await (paused ? this.pause(download.id) : this.resume(download.id));
  },
  async maxDownloads() {
    return 2;
  },
  async setMaxDownloads() {},

  downloads: () => downloads,
  onDownloads: (listener) => listeners.add(listener),
  onFinished: (listener) => finished.add(listener),
  async collection(item) {
    const films = ONLINE.filter((t) => t.kind !== SERIES).slice(0, 4);
    return item.kind !== SERIES && films.length > 1 ? { name: "The Demo Collection", items: films } : null;
  },
  async diskSpace() {
    return [{ path: "/media/Films", kind: "movie", free: 182e9, total: 2e12 }];
  },
  async upcoming() {
    const soon = new Date(Date.now() + 3 * 86400000).toISOString().slice(0, 10);
    return ONLINE.filter((t) => t.kind === SERIES).slice(0, 3).map((t) => ({ ...t, date: soon, label: "S2 · E5" }));
  },
  async wanted() {
    return [...wantedDemo.values()];
  },
  async setWanted(item, on, everything = false) {
    const key = `tmdb:${item.kind === SERIES ? "show" : "movie"}:${item.tmdbId ?? item.id}`;
    if (on) wantedDemo.set(key, { key, kind: item.kind === SERIES ? "show" : "movie", tmdb_id: item.tmdbId ?? 0, name: item.title, year: item.year, poster: item.poster ?? null, everything });
    else wantedDemo.delete(key);
  },
  onAutoFetched: () => {},
  hasFolders: async () => true,
  vpn: async () => ({ active: true, interface: "demo", kind: "demo", required: true, blocked: false }),
  onVpn: () => {},
};
