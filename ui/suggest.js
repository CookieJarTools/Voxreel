// Works out what to suggest from what the viewer has rated, listed and watched.
// The same scoring serves the real library and the browser demo.

const LOVED = 3;
const LIKED = 2;
const DISLIKED = -3;
const LISTED = 1;
const FINISHED = 1;
const STARTED = 0.5;
const STARTED_AT = 0.15;
const GENRE_SHARE = 0.8;
const KIND_SHARE = 0.2;
const ACCLAIM_MIDPOINT = 6.5;
const ACCLAIM_SHARE = 0.04;
const MIN_SCORE = 0.05;
const MATCH_FLOOR = 55;
const MATCH_SPAN = 43;

/** How much one title says about the viewer's taste; negative means "less of this". */
export function signal(title) {
  let value = 0;
  if (title.myRating === 2) value += LOVED;
  else if (title.myRating === 1) value += LIKED;
  else if (title.myRating === -1) value += DISLIKED;
  if (title.favourite) value += LISTED;
  if (title.watched) value += FINISHED;
  else if (title.watchProgress > STARTED_AT) value += STARTED;
  return value;
}

function scaled(map) {
  const peak = Math.max(0, ...[...map.values()].map(Math.abs));
  if (peak > 0) for (const [key, value] of map) map.set(key, value / peak);
  return map;
}

/** Genre and kind leanings, each between -1 and 1. */
export function tasteProfile(titles) {
  const genres = new Map();
  const kinds = new Map();
  let strength = 0;
  for (const title of titles) {
    const value = signal(title);
    if (!value) continue;
    strength += Math.abs(value);
    for (const genre of title.genres) genres.set(genre, (genres.get(genre) ?? 0) + value / title.genres.length);
    kinds.set(title.kind, (kinds.get(title.kind) ?? 0) + value);
  }
  return { genres: scaled(genres), kinds: scaled(kinds), strength };
}

function genreFit(profile, title) {
  return title.genres.length ? title.genres.reduce((sum, g) => sum + (profile.genres.get(g) ?? 0), 0) / title.genres.length : 0;
}

export function matchScore(profile, title) {
  const genres = genreFit(profile, title);
  const kind = profile.kinds.get(title.kind) ?? 0;
  const acclaim = title.score > 0 ? (title.score - ACCLAIM_MIDPOINT) * ACCLAIM_SHARE : 0;
  return genres * GENRE_SHARE + kind * KIND_SHARE + acclaim;
}

/**
 * Picks the candidates that best fit the taste shown in `rated`, best first.
 * Each result is a copy of the title with a `match` percentage.
 */
export function suggest(rated, candidates, limit = 18) {
  const profile = tasteProfile(rated);
  if (!profile.strength) return [];
  return candidates
    .filter((t) => !t.myRating && !t.watched && !t.resume)
    // Being the right kind of title is only a tie-breaker; the genres have to fit.
    .filter((t) => genreFit(profile, t) > 0)
    .map((t) => ({ title: t, score: matchScore(profile, t) }))
    .filter((entry) => entry.score > MIN_SCORE)
    .sort((a, b) => b.score - a.score)
    .slice(0, limit)
    .map(({ title, score }) => ({ ...title, match: Math.round(MATCH_FLOOR + MATCH_SPAN * Math.min(1, score)) }));
}

/** Library titles closest to one title, by shared genres then kind. */
export function similarTo(title, titles) {
  const mine = new Set(title.genres);
  return titles
    .filter((t) => t.id !== title.id && t.myRating !== -1)
    .map((t) => ({ t, shared: t.genres.filter((g) => mine.has(g)).length + (t.kind === title.kind ? 0.5 : 0) }))
    // Without genres to go on, the same kind of title is the best there is.
    .filter((entry) => entry.shared >= (mine.size ? 1 : 0.5))
    .sort((a, b) => b.shared - a.shared)
    .map((entry) => entry.t);
}
