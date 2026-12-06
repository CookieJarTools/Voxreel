//! Smaller features that sit on top of the library: film collections, the
//! "coming up" calendar, free disk space, the wanted list that fetches itself,
//! and backing up watch history to a file.

use crate::{db, downloads, release, tmdb, AppState, DiscoverItem};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

const FRESH: Duration = Duration::from_secs(60 * 60);
const AUTO_FETCH_FIRST: Duration = Duration::from_secs(90);
const AUTO_FETCH_EVERY: Duration = Duration::from_secs(30 * 60);
/// At most this many episodes of one series are fetched per check, oldest first.
const EPISODES_PER_CHECK: usize = 3;

fn text<E: std::fmt::Display>(error: E) -> String {
    error.to_string()
}

fn with_db<T>(app: &AppHandle, run: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<T>) -> Result<T, String> {
    let state = app.state::<AppState>();
    let conn = state.db.lock().map_err(text)?;
    run(&conn).map_err(text)
}

fn tmdb_key(app: &AppHandle) -> String {
    with_db(app, |conn| db::setting(conn, "tmdb_key")).ok().flatten().unwrap_or_default()
}

fn online_key(kind: &str, tmdb_id: i64) -> String {
    format!("tmdb:{kind}:{tmdb_id}")
}

/* ---------- Collections ---------- */

#[derive(Serialize)]
pub struct Collection {
    name: String,
    items: Vec<DiscoverItem>,
}

/// The series of films a film belongs to, library copies included, oldest first.
#[tauri::command]
pub async fn collection(app: AppHandle, tmdb_id: i64) -> Result<Option<Collection>, String> {
    let key = tmdb_key(&app);
    if key.is_empty() || tmdb_id <= 0 {
        return Ok(None);
    }
    let found = tmdb::collection(&reqwest::Client::new(), &key, tmdb_id).await.map_err(text)?;
    Ok(found.filter(|(_, parts)| parts.len() > 1).map(|(name, parts)| Collection {
        name,
        items: parts.into_iter().map(|found| DiscoverItem { key: online_key(found.kind, found.tmdb_id), found }).collect(),
    }))
}

/* ---------- Disk space ---------- */

#[derive(Serialize)]
pub struct Space {
    path: String,
    kind: String,
    free: u64,
    total: u64,
}

/// Free room on the drive of each library folder.
#[tauri::command]
pub fn disk_space(app: AppHandle) -> Result<Vec<Space>, String> {
    let folders = with_db(&app, db::folders)?;
    Ok(folders
        .into_iter()
        .filter_map(|folder| {
            let (free, total) = downloads::space_on(&folder.path)?;
            Some(Space { path: folder.path, kind: folder.kind, free, total })
        })
        .collect())
}

/* ---------- Coming up ---------- */

#[derive(Serialize, Clone)]
pub struct Upcoming {
    key: String,
    #[serde(flatten)]
    found: tmdb::Found,
    /// The day it comes out, as TMDB writes dates.
    date: String,
    /// "S2 · E5" for an episode; empty for a film.
    label: String,
}

static UPCOMING: Mutex<Option<(Instant, String, Vec<Upcoming>)>> = Mutex::new(None);

/// Episodes still to be broadcast of series in the library or on the wanted
/// list, and wanted films that are not out yet, soonest first.
#[tauri::command]
pub async fn upcoming(app: AppHandle) -> Result<Vec<Upcoming>, String> {
    let key = tmdb_key(&app);
    if key.is_empty() {
        return Ok(Vec::new());
    }
    let titles = with_db(&app, db::titles)?;
    let wanted = with_db(&app, db::wanted)?;
    let signature = format!("{}:{}", titles.len(), wanted.iter().map(|w| w.key.as_str()).collect::<Vec<_>>().join(","));
    let cached = UPCOMING.lock().map_err(text)?.as_ref().filter(|(at, sig, _)| at.elapsed() < FRESH && *sig == signature).map(|(_, _, list)| list.clone());
    if let Some(list) = cached {
        return Ok(list);
    }
    let today = crate::day(0);
    // (kind, tmdb id, name, year, poster, anime)
    let mut follow: Vec<(&'static str, i64, String, Option<i32>, Option<String>, bool)> = Vec::new();
    let mut seen = HashSet::new();
    for title in titles.iter().filter(|t| t.kind == "show") {
        if let Some(id) = title.tmdb_id.filter(|id| seen.insert(("show", *id))) {
            follow.push(("show", id, title.name.clone(), title.year, title.poster.clone(), title.anime));
        }
    }
    for want in &wanted {
        let kind = if want.kind == "show" { "show" } else { "movie" };
        if seen.insert((kind, want.tmdb_id)) {
            follow.push((kind, want.tmdb_id, want.name.clone(), want.year, want.poster.clone(), want.anime));
        }
    }
    let tasks: Vec<_> = follow
        .into_iter()
        .map(|(kind, id, name, year, poster, anime)| {
            let key = key.clone();
            tauri::async_runtime::spawn(async move {
                let client = reqwest::Client::new();
                let (date, label) = if kind == "show" {
                    let next = tmdb::next_airing(&client, &key, id).await.ok()??;
                    (next.air_date, format!("S{} · E{}", next.season, next.episode))
                } else {
                    (tmdb::release_date(&client, &key, id).await.ok()??, String::new())
                };
                let found = tmdb::Found { tmdb_id: id, kind, name, year, date: None, genres: Vec::new(), overview: String::new(), poster, backdrop: None, rating: 0.0, anime };
                Some(Upcoming { key: online_key(kind, id), found, date, label })
            })
        })
        .collect();
    let mut list = Vec::new();
    for task in tasks {
        if let Ok(Some(item)) = task.await {
            if !item.date.is_empty() && item.date >= today {
                list.push(item);
            }
        }
    }
    list.sort_by(|a, b| a.date.cmp(&b.date));
    *UPCOMING.lock().map_err(text)? = Some((Instant::now(), signature, list.clone()));
    Ok(list)
}

/* ---------- Wanted ---------- */

#[tauri::command]
pub fn wanted_list(app: AppHandle) -> Result<Vec<db::Wanted>, String> {
    with_db(&app, db::wanted)
}

#[tauri::command]
pub fn wanted_add(app: AppHandle, item: db::Wanted) -> Result<(), String> {
    if item.tmdb_id <= 0 {
        return Err("Only titles matched with TMDB can be fetched automatically".into());
    }
    let item = db::Wanted { key: online_key(if item.kind == "show" { "show" } else { "movie" }, item.tmdb_id), ..item };
    with_db(&app, |conn| db::add_wanted(conn, &item))?;
    let app = app.clone();
    tauri::async_runtime::spawn(async move { check_wanted(&app).await });
    Ok(())
}

#[tauri::command]
pub fn wanted_remove(app: AppHandle, kind: String, tmdb_id: i64) -> Result<(), String> {
    with_db(&app, |conn| db::remove_wanted(conn, &online_key(if kind == "show" { "show" } else { "movie" }, tmdb_id)))
}

/// Starts a download of the first release that meets the user's preferences. True if one was started.
async fn fetch(app: &AppHandle, want: &db::Wanted, title_key: &str, season: Option<u32>, episode: Option<u32>) -> bool {
    let kind = if want.kind == "show" { "show" } else { "movie" };
    let Ok(sources) = crate::find_sources(app.clone(), want.name.clone(), want.year, kind.to_string(), season, episode, Some(want.anime)).await else {
        return false;
    };
    let whole_season = season.is_some() && episode.is_none();
    let Some(pick) = pick(&sources, kind, whole_season) else {
        return false;
    };
    let request = downloads::Request {
        key: title_key.to_string(),
        release: pick.release_name.clone(),
        name: want.name.clone(),
        kind: kind.to_string(),
        year: want.year,
        tmdb_id: Some(want.tmdb_id),
        link: pick.link.clone(),
        label: pick.label.clone(),
        size: pick.size.clone(),
    };
    match downloads::start(app, request).await {
        Ok(()) => {
            let what = match (season, episode) {
                (Some(season), Some(episode)) => format!("{} S{season} · E{episode}", want.name),
                (Some(season), None) => format!("{} season {season}", want.name),
                _ => want.name.clone(),
            };
            let _ = app.emit("auto-fetched", what);
            true
        }
        Err(_) => false,
    }
}

/// The release to take without asking: the best-ranked one that fits, of the right shape.
fn pick<'a>(sources: &'a [release::Source], kind: &str, whole_season: bool) -> Option<&'a release::Source> {
    sources.iter().find(|source| source.fits && (kind != "show" || source.full_season == whole_season))
}

/// Looks for everything on the wanted list once: films that now have a good
/// release, and newly broadcast episodes of followed series.
pub async fn check_wanted(app: &AppHandle) {
    static RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if RUNNING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    check_wanted_once(app).await;
    RUNNING.store(false, std::sync::atomic::Ordering::SeqCst);
}

async fn check_wanted_once(app: &AppHandle) {
    let Ok(wanted) = with_db(app, db::wanted) else { return };
    let key = tmdb_key(app);
    if wanted.is_empty() || key.is_empty() || downloads::vpn_status(app).blocked {
        return;
    }
    let titles = with_db(app, db::titles).unwrap_or_default();
    let today = crate::day(0);
    for want in wanted {
        let kind = if want.kind == "show" { "show" } else { "movie" };
        let owned = titles.iter().find(|t| t.kind == kind && t.tmdb_id == Some(want.tmdb_id));
        let fetched = |season: i64, episode: i64| with_db(app, |conn| db::was_auto_fetched(conn, &want.key, season, episode)).unwrap_or(true);
        let note = |season: i64, episode: i64| {
            let _ = with_db(app, |conn| db::note_auto_fetched(conn, &want.key, season, episode));
        };
        if kind == "movie" {
            if owned.is_some() {
                // It arrived: nothing more to want.
                let _ = with_db(app, |conn| db::remove_wanted(conn, &want.key));
            } else if !fetched(0, 0) && fetch(app, &want, &want.key, None, None).await {
                note(0, 0);
            }
            continue;
        }
        if want.everything {
            let title_key = owned.map(|title| title.id.to_string()).unwrap_or_else(|| want.key.clone());
            let have: HashSet<(i64, i64)> = match owned {
                Some(title) => with_db(app, |conn| db::episodes_of(conn, title.id)).unwrap_or_default().into_iter().collect(),
                None => HashSet::new(),
            };
            let client = reqwest::Client::new();
            let Ok(Some(seasons)) = tmdb::season_count(&client, &key, want.tmdb_id).await else { continue };
            for season in 1..=i64::from(seasons) {
                let Ok(episodes) = tmdb::season_episodes(&client, &key, want.tmdb_id, season).await else { continue };
                let aired: Vec<i64> = episodes.iter().filter(|e| !e.air_date.is_empty() && e.air_date <= today).map(|e| e.episode).collect();
                if aired.is_empty() {
                    continue;
                }
                let have_any = have.iter().any(|(s, _)| *s == season);
                let pack_taken = fetched(season, 0);
                // A season the library has nothing of is best had in one piece,
                // once it has finished being broadcast.
                let complete = aired.len() == episodes.len();
                if !have_any && !pack_taken && complete && fetch(app, &want, &title_key, Some(season as u32), None).await {
                    note(season, 0);
                    continue;
                }
                // A pack on its way will bring these; do not fetch them twice.
                if pack_taken && !have_any {
                    continue;
                }
                let missing: Vec<i64> = aired.into_iter().filter(|number| !have.contains(&(season, *number)) && !fetched(season, *number)).take(EPISODES_PER_CHECK).collect();
                for number in missing {
                    if fetch(app, &want, &title_key, Some(season as u32), Some(number as u32)).await {
                        note(season, number);
                    }
                }
            }
            continue;
        }
        let Some(title) = owned else {
            // A series the library has nothing of starts with its first season.
            if !fetched(1, 0) && fetch(app, &want, &want.key, Some(1), None).await {
                note(1, 0);
            }
            continue;
        };
        let have: HashSet<(i64, i64)> = with_db(app, |conn| db::episodes_of(conn, title.id)).unwrap_or_default().into_iter().collect();
        let newest_have = have.iter().copied().max().unwrap_or((0, 0));
        let Some(latest) = crate::latest_aired_cached(app, &key, want.tmdb_id).await else { continue };
        if (latest.season, latest.episode) <= newest_have {
            continue;
        }
        let Ok(episodes) = tmdb::season_episodes(&reqwest::Client::new(), &key, want.tmdb_id, latest.season).await else { continue };
        let missing: Vec<i64> = episodes
            .iter()
            .filter(|e| !e.air_date.is_empty() && e.air_date <= today)
            .map(|e| e.episode)
            .filter(|number| (latest.season, *number) > newest_have && !have.contains(&(latest.season, *number)) && !fetched(latest.season, *number))
            .take(EPISODES_PER_CHECK)
            .collect();
        for number in missing {
            if fetch(app, &want, &title.id.to_string(), Some(latest.season as u32), Some(number as u32)).await {
                note(latest.season, number);
            }
        }
    }
}

pub fn spawn_auto_fetch(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(AUTO_FETCH_FIRST).await;
        loop {
            check_wanted(&app).await;
            tokio::time::sleep(AUTO_FETCH_EVERY).await;
        }
    });
}

/* ---------- Backup ---------- */

const BACKUP_VERSION: u32 = 1;
/// Settings worth carrying to another install. Keys, addresses and folders stay out of the file.
const PORTABLE_SETTINGS: [&str; 11] =
    ["max_downloads", "require_vpn", "vpn_autostart", "fast_resume", "hover_trailers", "prefer_resolution", "max_film_gb", "max_episode_gb", "download_from", "download_until", "speed_limit_kb"];

#[derive(Serialize, Deserialize)]
struct BackupTitle {
    kind: String,
    tmdb_id: Option<i64>,
    name: String,
    year: Option<i32>,
    favourite: bool,
    my_rating: i64,
    files: Vec<db::WatchState>,
}

#[derive(Serialize, Deserialize)]
struct Backup {
    app: String,
    version: u32,
    exported_at: i64,
    titles: Vec<BackupTitle>,
    #[serde(default)]
    wanted: Vec<db::Wanted>,
    #[serde(default)]
    settings: HashMap<String, String>,
    /// Ratings of titles that are not in the library.
    #[serde(default)]
    online_ratings: Vec<db::OnlineRating>,
    /// Titles outside the library on the want-to-watch list.
    #[serde(default)]
    watchlist: Vec<serde_json::Value>,
}

/// Writes watch history, lists, ratings, the wanted list and plain preferences to one file.
#[tauri::command]
pub fn backup_export(app: AppHandle, path: String) -> Result<usize, String> {
    let backup = with_db(&app, |conn| {
        let mut titles = Vec::new();
        for title in db::titles(conn)? {
            let files = db::watch_states(conn, title.id)?;
            if files.is_empty() && !title.favourite && title.my_rating == 0 {
                continue;
            }
            titles.push(BackupTitle { kind: title.kind, tmdb_id: title.tmdb_id, name: title.name, year: title.year, favourite: title.favourite, my_rating: title.my_rating, files });
        }
        let settings = db::settings(conn)?.into_iter().filter(|(key, _)| PORTABLE_SETTINGS.contains(&key.as_str())).collect();
        Ok(Backup { app: "Voxreel".into(), version: BACKUP_VERSION, exported_at: db::now(), titles, wanted: db::wanted(conn)?, settings, online_ratings: db::online_ratings(conn)?, watchlist: db::watchlist(conn)?.iter().filter_map(|found| serde_json::from_str(found).ok()).collect() })
    })?;
    let body = serde_json::to_string_pretty(&backup).map_err(text)?;
    std::fs::write(&path, body).map_err(|error| format!("The backup could not be written: {error}"))?;
    Ok(backup.titles.len())
}

#[derive(Serialize)]
pub struct Restored {
    titles: usize,
    /// Titles in the backup that this library does not have (yet).
    absent: usize,
}

/// Adds a backup's watch history, lists and ratings onto the library. Nothing is ever un-watched.
#[tauri::command]
pub fn backup_import(app: AppHandle, path: String) -> Result<Restored, String> {
    let body = std::fs::read_to_string(&path).map_err(|error| format!("The backup could not be read: {error}"))?;
    let backup: Backup = serde_json::from_str(&body).map_err(|_| "That file is not a Voxreel backup".to_string())?;
    if backup.app != "Voxreel" || backup.version > BACKUP_VERSION {
        return Err("That backup was made by a newer Voxreel, or by something else".into());
    }
    with_db(&app, |conn| {
        let library = db::titles(conn)?;
        let mut restored = Restored { titles: 0, absent: 0 };
        for saved in &backup.titles {
            let same = |t: &&db::Title| {
                t.kind == saved.kind && if saved.tmdb_id.is_some() && t.tmdb_id.is_some() { t.tmdb_id == saved.tmdb_id } else { t.name.eq_ignore_ascii_case(&saved.name) && t.year == saved.year }
            };
            let Some(title) = library.iter().find(same) else {
                // A rating still means something for a title this library does not hold.
                if let (Some(tmdb_id), true) = (saved.tmdb_id, saved.my_rating != 0) {
                    let rated = db::OnlineRating { kind: saved.kind.clone(), tmdb_id, rating: saved.my_rating, anime: false, genres: Vec::new(), name: saved.name.clone() };
                    db::keep_online_rating(conn, &rated)?;
                }
                restored.absent += 1;
                continue;
            };
            if saved.favourite {
                db::set_favourite(conn, title.id, true)?;
            }
            if saved.my_rating != 0 && title.my_rating == 0 {
                db::set_rating(conn, title.id, saved.my_rating)?;
            }
            for state in &saved.files {
                db::restore_watch_state(conn, title.id, state)?;
            }
            restored.titles += 1;
        }
        for found in &backup.watchlist {
            if let (Some(kind), Some(tmdb_id)) = (found["kind"].as_str(), found["tmdb_id"].as_i64()) {
                db::set_watchlist(conn, kind, tmdb_id, &found.to_string(), true)?;
            }
        }
        for rated in &backup.online_ratings {
            db::keep_online_rating(conn, rated)?;
        }
        for want in &backup.wanted {
            db::add_wanted(conn, want)?;
        }
        for (key, value) in backup.settings.iter().filter(|(key, _)| PORTABLE_SETTINGS.contains(&key.as_str())) {
            db::set_setting(conn, key, value)?;
        }
        Ok(restored)
    })
}
