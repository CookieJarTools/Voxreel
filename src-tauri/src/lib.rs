mod db;
mod downloads;
mod indexer_setup;
mod organise;
mod player;
mod plex;
mod prowlarr;
mod release;
mod scanner;
mod support;
mod tmdb;
mod trailer;
mod extras;
mod remote;
mod remote_online;
mod remote_stream;
mod subtitles;
mod vpn;
mod vpn_setup;

use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State};

pub struct AppState {
    pub db: Mutex<rusqlite::Connection>,
    pub data_dir: PathBuf,
    pub downloads: downloads::Manager,
    scanning: AtomicBool,
    trailer_port: Option<u16>,
    suggestions: Mutex<Option<(String, Vec<Suggested>)>>,
    discover: Mutex<Option<(std::time::Instant, Vec<DiscoverRow>)>>,
    releases: Mutex<Option<(std::time::Instant, Vec<ReleaseRow>)>>,
    trailers: Mutex<std::collections::HashMap<(String, i64), Option<String>>>,
    aired: Mutex<std::collections::HashMap<i64, (std::time::Instant, Option<tmdb::Aired>)>>,
    seasons: Mutex<std::collections::HashMap<(i64, i64), (std::time::Instant, Vec<tmdb::Aired>)>>,
}

#[derive(Serialize)]
struct Library {
    titles: Vec<db::Title>,
    continue_watching: Vec<db::Resume>,
}

#[derive(Serialize)]
struct TitleDetail {
    title: db::Title,
    files: Vec<db::MediaFile>,
}

#[derive(Serialize, Clone, Default)]
pub(crate) struct ScanSummary {
    files: usize,
    added: usize,
    removed: usize,
    matched: usize,
    missing_folders: Vec<String>,
    metadata_error: Option<String>,
}

#[derive(Serialize, Clone, Default)]
struct PlexSync {
    linked: usize,
    pulled: usize,
    pushed: usize,
}

#[derive(Serialize, Default)]
struct PlexImport {
    added: Vec<String>,
    unreachable: Vec<String>,
}

enum Push {
    Watched(bool),
    Progress(f64),
}

#[derive(Serialize, Clone)]
struct ScanProgress {
    stage: &'static str,
    detail: String,
}

fn text<E: std::fmt::Display>(error: E) -> String {
    error.to_string()
}

fn with_db<T>(
    state: &AppState,
    run: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<T>,
) -> Result<T, String> {
    let conn = state.db.lock().map_err(text)?;
    run(&conn).map_err(text)
}

#[tauri::command]
fn get_settings(state: State<AppState>) -> Result<HashMap<String, String>, String> {
    with_db(&state, db::settings)
}

#[tauri::command]
fn set_setting(state: State<AppState>, key: String, value: String) -> Result<(), String> {
    with_db(&state, |conn| db::set_setting(conn, &key, value.trim()))
}

#[tauri::command]
fn list_folders(state: State<AppState>) -> Result<Vec<db::Folder>, String> {
    with_db(&state, db::folders)
}

#[tauri::command]
fn add_folder(state: State<AppState>, path: String, kind: String) -> Result<(), String> {
    if kind != "movie" && kind != "show" {
        return Err("Folder type must be movie or show".into());
    }
    if !PathBuf::from(&path).is_dir() {
        return Err(format!("Not a folder: {path}"));
    }
    with_db(&state, |conn| db::add_folder(conn, &path, &kind))
}

#[tauri::command]
fn remove_folder(state: State<AppState>, id: i64) -> Result<(), String> {
    with_db(&state, |conn| db::remove_folder(conn, id))
}

#[tauri::command]
fn get_library(state: State<AppState>) -> Result<Library, String> {
    with_db(&state, |conn| {
        Ok(Library { titles: db::titles(conn)?, continue_watching: db::continue_watching(conn)? })
    })
}

#[tauri::command]
fn get_title(state: State<AppState>, id: i64) -> Result<TitleDetail, String> {
    let found = with_db(&state, |conn| {
        let Some(title) = db::title(conn, id)? else {
            return Ok(None);
        };
        Ok(Some(TitleDetail { title, files: db::files_for(conn, id)? }))
    })?;
    found.ok_or_else(|| "That title is no longer in the library".to_string())
}

#[tauri::command]
fn set_rating(state: State<AppState>, id: i64, rating: i64) -> Result<(), String> {
    with_db(&state, |conn| db::set_rating(conn, id, rating))
}

#[tauri::command]
fn set_favourite(state: State<AppState>, id: i64, favourite: bool) -> Result<(), String> {
    with_db(&state, |conn| db::set_favourite(conn, id, favourite))
}

#[tauri::command]
fn set_watched(app: AppHandle, file_id: i64, watched: bool) -> Result<(), String> {
    with_db(&app.state::<AppState>(), |conn| db::set_watched(conn, file_id, watched))?;
    push_to_plex(&app, file_id, Push::Watched(watched));
    Ok(())
}

/// Builds a Plex client from the saved address and token, if both are set.
fn plex_client(app: &AppHandle) -> Result<Option<plex::Plex>, String> {
    let settings = with_db(&app.state::<AppState>(), db::settings)?;
    let url = settings.get("plex_url").map(String::as_str).unwrap_or("");
    let token = settings.get("plex_token").map(String::as_str).unwrap_or("");
    if url.is_empty() || token.is_empty() {
        return Ok(None);
    }
    Ok(Some(plex::Plex::new(url, token)))
}

fn require_plex(app: &AppHandle) -> Result<plex::Plex, String> {
    plex_client(app)?.ok_or_else(|| "Enter your Plex address and token first".to_string())
}

/// Sends one file's new state to Plex in the background. Does nothing when
/// Plex is not set up or the file has not been linked by a sync yet.
fn push_to_plex(app: &AppHandle, file_id: i64, push: Push) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Ok(Some(client)) = plex_client(&app) else {
            return;
        };
        let file = with_db(&app.state::<AppState>(), |conn| db::sync_file(conn, file_id));
        let Ok(Some(db::SyncFile { plex_key: Some(key), .. })) = file else {
            return;
        };
        let result = match push {
            Push::Watched(watched) => client.mark(&key, watched).await,
            Push::Progress(seconds) => client.progress(&key, seconds).await,
        };
        if let Err(error) = result {
            eprintln!("plex: could not send watch state: {error}");
        }
    });
}

/// Called by the player after it stores progress for a file.
pub(crate) fn playback_saved(app: &AppHandle, file_id: i64) {
    let file = with_db(&app.state::<AppState>(), |conn| db::sync_file(conn, file_id));
    let Ok(Some(file)) = file else {
        return;
    };
    if file.position > 0.0 {
        push_to_plex(app, file_id, Push::Progress(file.position));
    } else if file.watched {
        push_to_plex(app, file_id, Push::Watched(true));
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Matches Plex items to local files, then lets whichever side was used most
/// recently win: newer Plex state is copied in, newer local state is sent out.
async fn run_plex_sync(app: &AppHandle, client: &plex::Plex) -> Result<PlexSync, String> {
    let mut items = Vec::new();
    for section in client.sections().await.map_err(text)? {
        items.extend(client.items(&section).await.map_err(text)?);
    }

    let mut summary = PlexSync::default();
    let mut outgoing = Vec::new();
    {
        let state = app.state::<AppState>();
        let conn = state.db.lock().map_err(text)?;
        let files = db::sync_files(&conn).map_err(text)?;
        let by_path: HashMap<&str, &db::SyncFile> = files.iter().map(|f| (f.path.as_str(), f)).collect();
        // Plex in a container sees different paths, so fall back to name and size.
        let by_name: HashMap<(&str, i64), &db::SyncFile> =
            files.iter().map(|f| ((file_name(&f.path), f.size), f)).collect();

        for item in &items {
            let found = item.parts.iter().find_map(|part| {
                by_path
                    .get(part.path.as_str())
                    .or_else(|| by_name.get(&(file_name(&part.path), part.size)))
            });
            let Some(file) = found else {
                continue;
            };
            if file.plex_key.as_deref() != Some(item.key.as_str()) {
                db::link_plex(&conn, file.id, &item.key).map_err(text)?;
                summary.linked += 1;
            }
            let plex_watched = item.view_count > 0 && item.offset <= 0.0;
            let same = plex_watched == file.watched && (item.offset - file.position).abs() < 5.0;
            if same {
                continue;
            }
            if item.viewed_at > file.played_at {
                db::apply_plex_state(&conn, file.id, plex_watched, item.offset, item.duration, item.viewed_at)
                    .map_err(text)?;
                summary.pulled += 1;
            } else if file.played_at > item.viewed_at {
                let push = if file.position > 0.0 { Push::Progress(file.position) } else { Push::Watched(file.watched) };
                outgoing.push((item.key.clone(), push));
            }
        }
    }

    for (key, push) in outgoing {
        let sent = match push {
            Push::Watched(watched) => client.mark(&key, watched).await,
            Push::Progress(seconds) => client.progress(&key, seconds).await,
        };
        sent.map_err(text)?;
        summary.pushed += 1;
    }
    Ok(summary)
}

#[tauri::command]
async fn plex_sync(app: AppHandle) -> Result<PlexSync, String> {
    let client = require_plex(&app)?;
    run_plex_sync(&app, &client).await
}

/// Adds every Plex movie and show library folder that exists on this machine.
#[tauri::command]
async fn plex_import_folders(app: AppHandle) -> Result<PlexImport, String> {
    let client = require_plex(&app)?;
    let sections = client.sections().await.map_err(text)?;
    let known: Vec<String> = with_db(&app.state::<AppState>(), db::folders)?.into_iter().map(|f| f.path).collect();
    let mut import = PlexImport::default();
    for section in &sections {
        for location in &section.locations {
            if known.contains(location) {
                continue;
            }
            if !PathBuf::from(location).is_dir() {
                import.unreachable.push(location.clone());
                continue;
            }
            with_db(&app.state::<AppState>(), |conn| db::add_folder(conn, location, &section.kind))?;
            import.added.push(location.clone());
        }
    }
    Ok(import)
}

pub(crate) fn scan_folder(app: &AppHandle, folder: &db::Folder, summary: &mut ScanSummary) -> Result<(), String> {
    let root = PathBuf::from(&folder.path);
    if !root.is_dir() {
        // A missing folder is usually an unplugged drive: keep its entries.
        summary.missing_folders.push(folder.path.clone());
        return Ok(());
    }
    let _ = app.emit("scan-progress", ScanProgress { stage: "scan", detail: folder.path.clone() });

    let videos: Vec<PathBuf> = walkdir::WalkDir::new(&root)
        .follow_links(true)
        .into_iter()
        .filter_entry(|entry| entry.depth() == 0 || !entry.file_name().to_string_lossy().starts_with('.'))
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file() && scanner::is_video(entry.path()))
        .map(|entry| entry.into_path())
        .collect();

    let state = app.state::<AppState>();
    let conn = state.db.lock().map_err(text)?;
    let mut seen = Vec::with_capacity(videos.len());
    for video in &videos {
        let parsed = match folder.kind.as_str() {
            "show" => scanner::parse_episode(&root, video),
            _ => scanner::parse_movie(&root, video),
        };
        if parsed.name.is_empty() {
            continue;
        }
        let path = video.to_string_lossy().to_string();
        let size = video.metadata().map(|m| m.len() as i64).unwrap_or(0);
        let title_id = db::upsert_title(&conn, folder.id, &folder.kind, &parsed.name, parsed.year).map_err(text)?;
        if db::upsert_file(&conn, title_id, &path, parsed.season, parsed.episode, size).map_err(text)? {
            summary.added += 1;
        }
        seen.push(path);
    }
    summary.files += seen.len();
    summary.removed += db::prune(&conn, folder.id, &seen).map_err(text)?;
    Ok(())
}

pub(crate) async fn fetch_metadata(app: &AppHandle, summary: &mut ScanSummary) -> Result<(), String> {
    let state = app.state::<AppState>();
    let key = with_db(&state, |conn| db::setting(conn, "tmdb_key"))?.unwrap_or_default();
    if key.is_empty() {
        return Ok(());
    }
    let pending = with_db(&state, db::unmatched)?;
    let client = reqwest::Client::new();
    for title in pending {
        let _ = app.emit("scan-progress", ScanProgress { stage: "metadata", detail: title.name.clone() });
        match tmdb::lookup(&client, &key, &title.kind, &title.name, title.year).await {
            Ok(Some(meta)) => {
                with_db(&state, |conn| db::apply_meta(conn, title.id, &meta))?;
                summary.matched += 1;
            }
            Ok(None) => {}
            Err(error) => {
                // Stop on the first failure: a bad key or no network would fail every title.
                summary.metadata_error = Some(error.to_string());
                break;
            }
        }
    }
    Ok(())
}

async fn run_scan(app: &AppHandle) -> Result<ScanSummary, String> {
    let folders = with_db(&app.state::<AppState>(), db::folders)?;
    let walker = app.clone();
    let mut summary = tauri::async_runtime::spawn_blocking(move || {
        let mut summary = ScanSummary::default();
        for folder in &folders {
            scan_folder(&walker, folder, &mut summary)?;
        }
        Ok::<_, String>(summary)
    })
    .await
    .map_err(text)??;
    fetch_metadata(app, &mut summary).await?;
    Ok(summary)
}

#[tauri::command]
async fn scan_library(app: AppHandle) -> Result<ScanSummary, String> {
    if app.state::<AppState>().scanning.swap(true, Ordering::SeqCst) {
        return Err("A scan is already running".into());
    }
    let result = run_scan(&app).await;
    // Newly found files need linking to their Plex items before state can sync.
    if let Ok(Some(client)) = plex_client(&app) {
        if let Err(error) = run_plex_sync(&app, &client).await {
            eprintln!("plex: sync after scan failed: {error}");
        }
    }
    app.state::<AppState>().scanning.store(false, Ordering::SeqCst);
    result
}

#[derive(Serialize)]
struct OnlineTitle {
    key: String,
    #[serde(flatten)]
    found: tmdb::Found,
}

/// Titles matching the search that are not already in the library. Without a
/// TMDB key there is no catalogue to search, so the text itself is offered as
/// a title to look for on the indexers.
#[tauri::command]
async fn online_search(app: AppHandle, query: String, kind: String) -> Result<Vec<OnlineTitle>, String> {
    let query = query.trim().to_string();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let state = app.state::<AppState>();
    let key = with_db(&state, |conn| db::setting(conn, "tmdb_key"))?.unwrap_or_default();
    // With no catalogue to consult, the text could be either kind; offer both.
    let as_typed = || -> Vec<OnlineTitle> {
        let kinds: &[&'static str] = match kind.as_str() {
            "show" | "anime" => &["show"],
            "movie" => &["movie"],
            _ => &["show", "movie"],
        };
        kinds
            .iter()
            .map(|kind| OnlineTitle {
                key: format!("search:{kind}:{}", query.to_lowercase()),
                found: tmdb::Found { tmdb_id: 0, kind, name: query.clone(), year: None, overview: String::new(), poster: None, backdrop: None, rating: 0.0, anime: false },
            })
            .collect()
    };
    if key.is_empty() {
        return Ok(as_typed());
    }
    let owned: Vec<i64> = with_db(&state, db::titles)?.into_iter().filter_map(|t| t.tmdb_id).collect();
    // If TMDB cannot be reached, searching the indexers for the typed text still works.
    let Ok(found) = tmdb::search(&reqwest::Client::new(), &key, &query).await else {
        return Ok(as_typed());
    };
    Ok(found
        .into_iter()
        .filter(|item| !owned.contains(&item.tmdb_id))
        .filter(|item| if kind == "anime" { item.anime } else { kind.is_empty() || kind == item.kind })
        .map(|found| OnlineTitle { key: format!("tmdb:{}:{}", found.kind, found.tmdb_id), found })
        .collect())
}

#[derive(Serialize, Clone)]
struct Suggested {
    key: String,
    #[serde(flatten)]
    found: tmdb::Found,
    /// The library title that most strongly led to this suggestion.
    because: String,
    score: f64,
}

const SUGGESTION_SEEDS: usize = 8;
const SUGGESTIONS_SHOWN: usize = 20;

/// How strongly a library title says "more like this": the user's own rating
/// counts most, then having it on their list, then having watched it.
fn taste_weight(title: &db::Title) -> f64 {
    let rated = match title.my_rating {
        2 => 3.0,
        1 => 2.0,
        r if r < 0 => return 0.0,
        _ => 0.0,
    };
    let listed = if title.favourite { 1.0 } else { 0.0 };
    let watched = if title.file_count > 0 && title.watched_count >= title.file_count {
        1.0
    } else if title.watched_count > 0 {
        0.5
    } else {
        0.0
    };
    rated + listed + watched
}

/// Titles not in the library that people with similar taste liked, built from
/// TMDB's recommendations for the titles the user rated, listed or watched.
#[tauri::command]
async fn suggestions(app: AppHandle) -> Result<Vec<Suggested>, String> {
    let state = app.state::<AppState>();
    let key = with_db(&state, |conn| db::setting(conn, "tmdb_key"))?.unwrap_or_default();
    if key.is_empty() {
        return Ok(Vec::new());
    }
    let titles = with_db(&state, db::titles)?;
    let mut seeds: Vec<(&db::Title, i64, f64)> =
        titles.iter().filter_map(|t| Some((t, t.tmdb_id?, taste_weight(t)))).filter(|(_, _, weight)| *weight > 0.0).collect();
    seeds.sort_by(|a, b| b.2.total_cmp(&a.2).then(b.0.added_at.cmp(&a.0.added_at)));
    seeds.truncate(SUGGESTION_SEEDS);

    let signature = seeds.iter().map(|(t, id, weight)| format!("{}:{id}:{weight}", t.kind)).collect::<Vec<_>>().join("|");
    if let Some((cached, list)) = state.suggestions.lock().map_err(text)?.as_ref() {
        if *cached == signature {
            return Ok(list.clone());
        }
    }

    let owned: std::collections::HashSet<(String, i64)> = titles.iter().filter_map(|t| Some((t.kind.clone(), t.tmdb_id?))).collect();
    let client = reqwest::Client::new();
    let mut scored: std::collections::HashMap<(String, i64), (Suggested, f64)> = std::collections::HashMap::new();
    for (seed, id, weight) in &seeds {
        let Ok(found) = tmdb::recommendations(&client, &key, &seed.kind, *id).await else {
            continue;
        };
        let count = found.len().max(1) as f64;
        for (rank, item) in found.into_iter().enumerate() {
            let place = (item.kind.to_string(), item.tmdb_id);
            if owned.contains(&place) {
                continue;
            }
            // Earlier results are closer matches; several liked titles agreeing adds up.
            let gain = weight * (1.0 - rank as f64 / count * 0.6);
            let entry = scored.entry(place).or_insert_with(|| {
                (Suggested { key: format!("tmdb:{}:{}", item.kind, item.tmdb_id), found: item, because: seed.name.clone(), score: 0.0 }, 0.0)
            });
            entry.0.score += gain;
            if gain > entry.1 {
                entry.1 = gain;
                entry.0.because = seed.name.clone();
            }
        }
    }
    let mut list: Vec<Suggested> = scored.into_values().map(|(item, _)| item).collect();
    for item in &mut list {
        // A small nudge towards well-regarded titles breaks ties sensibly.
        item.score += (item.found.rating - 6.5).max(-2.0) * 0.15;
    }
    list.sort_by(|a, b| b.score.total_cmp(&a.score));
    list.truncate(SUGGESTIONS_SHOWN);
    *state.suggestions.lock().map_err(text)? = Some((signature, list.clone()));
    Ok(list)
}

#[derive(Serialize, Clone)]
struct DiscoverItem {
    key: String,
    #[serde(flatten)]
    found: tmdb::Found,
}

/// Titles TMDB's users liked alongside this one that the library does not have.
#[tauri::command]
async fn similar(app: AppHandle, kind: String, tmdb_id: i64) -> Result<Vec<DiscoverItem>, String> {
    let state = app.state::<AppState>();
    let key = with_db(&state, |conn| db::setting(conn, "tmdb_key"))?.unwrap_or_default();
    if key.is_empty() || tmdb_id <= 0 {
        return Ok(Vec::new());
    }
    let found = tmdb::recommendations(&reqwest::Client::new(), &key, &kind, tmdb_id).await.map_err(text)?;
    let owned: std::collections::HashSet<(String, i64)> = with_db(&state, db::titles)?.iter().filter_map(|t| Some((t.kind.clone(), t.tmdb_id?))).collect();
    Ok(found
        .into_iter()
        .filter(|found| !owned.contains(&(found.kind.to_string(), found.tmdb_id)))
        .map(|found| DiscoverItem { key: format!("tmdb:{}:{}", found.kind, found.tmdb_id), found })
        .collect())
}

#[derive(Serialize, Clone)]
struct DiscoverRow {
    heading: String,
    /// Which tab the row also belongs on: "show", "movie" or "anime".
    kind: &'static str,
    items: Vec<DiscoverItem>,
}

const DISCOVER_FRESH: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// TMDB's own charts (trending, top rated, popular anime), minus what the
/// library already has, for finding something new to add.
#[tauri::command]
async fn discover(app: AppHandle) -> Result<Vec<DiscoverRow>, String> {
    let state = app.state::<AppState>();
    let key = with_db(&state, |conn| db::setting(conn, "tmdb_key"))?.unwrap_or_default();
    if key.is_empty() {
        return Ok(Vec::new());
    }
    let cached = state.discover.lock().map_err(text)?.as_ref().filter(|(at, _)| at.elapsed() < DISCOVER_FRESH).map(|(_, rows)| rows.clone());
    let rows = match cached {
        Some(rows) => rows,
        None => {
            let anime = vec![("with_genres", "16".to_string()), ("with_original_language", "ja".to_string()), ("sort_by", "popularity.desc".to_string())];
            let charts: Vec<(&'static str, &'static str, &'static str, &'static str, Vec<(&'static str, String)>)> = vec![
                ("Trending shows this week", "show", "show", "/trending/tv/week", vec![]),
                ("Trending films this week", "movie", "movie", "/trending/movie/week", vec![]),
                ("Popular anime", "anime", "show", "/discover/tv", anime),
                ("Top rated shows", "show", "show", "/tv/top_rated", vec![]),
                ("Top rated films", "movie", "movie", "/movie/top_rated", vec![]),
            ];
            let tasks: Vec<_> = charts
                .into_iter()
                .map(|(heading, kind, fetch_kind, path, query)| {
                    let key = key.clone();
                    tauri::async_runtime::spawn(async move {
                        let found = tmdb::listing(&reqwest::Client::new(), &key, fetch_kind, path, &query).await.unwrap_or_default();
                        let items = found.into_iter().map(|found| DiscoverItem { key: format!("tmdb:{}:{}", found.kind, found.tmdb_id), found }).collect();
                        DiscoverRow { heading: heading.to_string(), kind, items }
                    })
                })
                .collect();
            let mut rows = Vec::new();
            for task in tasks {
                rows.push(task.await.map_err(text)?);
            }
            // An empty answer usually means TMDB could not be reached; try again next time.
            if rows.iter().any(|row| !row.items.is_empty()) {
                *state.discover.lock().map_err(text)? = Some((std::time::Instant::now(), rows.clone()));
            }
            rows
        }
    };
    let owned: std::collections::HashSet<(String, i64)> = with_db(&state, db::titles)?.iter().filter_map(|t| Some((t.kind.clone(), t.tmdb_id?))).collect();
    Ok(rows
        .into_iter()
        .map(|mut row| {
            row.items.retain(|item| !owned.contains(&(item.found.kind.to_string(), item.found.tmdb_id)));
            row
        })
        .filter(|row| !row.items.is_empty())
        .collect())
}

#[derive(Serialize, Clone)]
struct ReleaseItem {
    key: String,
    #[serde(flatten)]
    found: tmdb::Found,
    /// The newest episode out, for a series.
    aired: Option<tmdb::Aired>,
}

#[derive(Serialize, Clone)]
struct ReleaseRow {
    heading: String,
    kind: &'static str,
    items: Vec<ReleaseItem>,
}

/// A calendar date `days_ago` days before today (UTC), as TMDB writes them.
fn day(days_ago: i64) -> String {
    // Days since 1970 to year-month-day, after Howard Hinnant's civil_from_days.
    let z = db::now().div_euclid(86_400) - days_ago + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// The newest broadcast episode of a series, remembered for an hour.
async fn latest_aired_cached(app: &AppHandle, key: &str, tmdb_id: i64) -> Option<tmdb::Aired> {
    let state = app.state::<AppState>();
    let cached = state.aired.lock().ok().and_then(|aired| aired.get(&tmdb_id).filter(|(at, _)| at.elapsed() < DISCOVER_FRESH).map(|(_, found)| found.clone()));
    if let Some(found) = cached {
        return found;
    }
    let found = tmdb::latest_aired(&reqwest::Client::new(), key, tmdb_id).await.ok()?;
    if let Ok(mut aired) = state.aired.lock() {
        aired.insert(tmdb_id, (std::time::Instant::now(), found.clone()));
    }
    found
}

const EPISODES_WITHIN_DAYS: i64 = 7;
const FILMS_WITHIN_DAYS: i64 = 45;
const CINEMA_WITHIN_DAYS: i64 = 30;

/// What came out lately: series with an episode in the last week (with the
/// episode), films newly out to watch at home, and films new in cinemas.
/// Titles the library has are kept, so a new episode of one shows up too.
#[tauri::command]
async fn new_releases(app: AppHandle) -> Result<Vec<ReleaseRow>, String> {
    let state = app.state::<AppState>();
    let key = with_db(&state, |conn| db::setting(conn, "tmdb_key"))?.unwrap_or_default();
    if key.is_empty() {
        return Ok(Vec::new());
    }
    let cached = state.releases.lock().map_err(text)?.as_ref().filter(|(at, _)| at.elapsed() < DISCOVER_FRESH).map(|(_, rows)| rows.clone());
    if let Some(rows) = cached {
        return Ok(rows);
    }
    let today = day(0);
    let aired = |extra: Vec<(&'static str, String)>| {
        let mut query = vec![
            ("air_date.gte", day(EPISODES_WITHIN_DAYS)),
            ("air_date.lte", today.clone()),
            ("sort_by", "popularity.desc".to_string()),
            // Daily news, talk, reality and soaps would otherwise fill the row.
            ("without_genres", "10763,10767,10764,10766".to_string()),
        ];
        query.extend(extra);
        query
    };
    let films = |types: &str, days: i64| {
        vec![
            ("region", region()),
            ("with_release_type", types.to_string()),
            ("release_date.gte", day(days)),
            ("release_date.lte", today.clone()),
            ("sort_by", "popularity.desc".to_string()),
        ]
    };
    let charts: Vec<(&'static str, &'static str, &'static str, &'static str, Vec<(&'static str, String)>)> = vec![
        ("New episodes this week", "show", "show", "/discover/tv", aired(vec![])),
        ("New anime episodes this week", "anime", "show", "/discover/tv", aired(vec![("with_genres", "16".to_string()), ("with_original_language", "ja".to_string())])),
        ("Films newly out to watch at home", "movie", "movie", "/discover/movie", films("4|5", FILMS_WITHIN_DAYS)),
        ("Films new in cinemas", "movie", "movie", "/discover/movie", films("3", CINEMA_WITHIN_DAYS)),
    ];
    let tasks: Vec<_> = charts
        .into_iter()
        .map(|(heading, kind, fetch_kind, path, query)| {
            let (key, app) = (key.clone(), app.clone());
            tauri::async_runtime::spawn(async move {
                let mut found = tmdb::listing(&reqwest::Client::new(), &key, fetch_kind, path, &query).await.unwrap_or_default();
                // Anime has a row of its own.
                found.retain(|found| kind != "show" || !found.anime);
                let lookups: Vec<_> = found
                    .into_iter()
                    .map(|found| {
                        let (key, app) = (key.clone(), app.clone());
                        tauri::async_runtime::spawn(async move {
                            let aired = if found.kind == "show" { latest_aired_cached(&app, &key, found.tmdb_id).await } else { None };
                            ReleaseItem { key: format!("tmdb:{}:{}", found.kind, found.tmdb_id), found, aired }
                        })
                    })
                    .collect();
                let mut items = Vec::new();
                for lookup in lookups {
                    if let Ok(item) = lookup.await {
                        items.push(item);
                    }
                }
                ReleaseRow { heading: heading.to_string(), kind, items }
            })
        })
        .collect();
    let mut rows = Vec::new();
    for task in tasks {
        rows.push(task.await.map_err(text)?);
    }
    rows.retain(|row| !row.items.is_empty());
    if !rows.is_empty() {
        *state.releases.lock().map_err(text)? = Some((std::time::Instant::now(), rows.clone()));
    }
    Ok(rows)
}

#[derive(Serialize)]
struct NewEpisode {
    title_id: i64,
    #[serde(flatten)]
    aired: tmdb::Aired,
    have_season: i64,
    have_episode: i64,
}

/// Series in the library whose latest broadcast episode is newer than the
/// latest one the library holds.
#[tauri::command]
async fn new_episodes(app: AppHandle) -> Result<Vec<NewEpisode>, String> {
    let state = app.state::<AppState>();
    let key = with_db(&state, |conn| db::setting(conn, "tmdb_key"))?.unwrap_or_default();
    if key.is_empty() {
        return Ok(Vec::new());
    }
    let have = with_db(&state, db::latest_episodes)?;
    let shows: Vec<(i64, i64)> = with_db(&state, db::titles)?.iter().filter(|t| t.kind == "show").filter_map(|t| Some((t.id, t.tmdb_id?))).filter(|(id, _)| have.contains_key(id)).collect();
    let tasks: Vec<_> = shows
        .into_iter()
        .map(|(title_id, tmdb_id)| {
            let (key, app) = (key.clone(), app.clone());
            tauri::async_runtime::spawn(async move {
                let state = app.state::<AppState>();
                let cached = state.aired.lock().ok().and_then(|aired| aired.get(&tmdb_id).filter(|(at, _)| at.elapsed() < DISCOVER_FRESH).map(|(_, found)| found.clone()));
                let aired = match cached {
                    Some(found) => found,
                    None => {
                        let found = tmdb::latest_aired(&reqwest::Client::new(), &key, tmdb_id).await.ok()?;
                        if let Ok(mut aired) = state.aired.lock() {
                            aired.insert(tmdb_id, (std::time::Instant::now(), found.clone()));
                        }
                        found
                    }
                };
                Some((title_id, aired?))
            })
        })
        .collect();
    let mut list = Vec::new();
    for task in tasks {
        let Some((title_id, aired)) = task.await.map_err(text)? else { continue };
        let (have_season, have_episode) = have[&title_id];
        if (aired.season, aired.episode) > (have_season, have_episode) {
            list.push(NewEpisode { title_id, aired, have_season, have_episode });
        }
    }
    Ok(list)
}

/// The episodes TMDB lists for one season of a series, for choosing one to look for.
#[tauri::command]
async fn season_episodes(app: AppHandle, tmdb_id: i64, season: i64) -> Result<Vec<tmdb::Aired>, String> {
    let state = app.state::<AppState>();
    let key = with_db(&state, |conn| db::setting(conn, "tmdb_key"))?.unwrap_or_default();
    if key.is_empty() || tmdb_id <= 0 {
        return Ok(Vec::new());
    }
    let cached = state.seasons.lock().map_err(text)?.get(&(tmdb_id, season)).filter(|(at, _)| at.elapsed() < DISCOVER_FRESH).map(|(_, list)| list.clone());
    if let Some(list) = cached {
        return Ok(list);
    }
    let list = tmdb::season_episodes(&reqwest::Client::new(), &key, tmdb_id, season).await.map_err(text)?;
    state.seasons.lock().map_err(text)?.insert((tmdb_id, season), (std::time::Instant::now(), list.clone()));
    Ok(list)
}

#[tauri::command]
async fn cast(app: AppHandle, kind: String, tmdb_id: i64) -> Result<Vec<tmdb::CastMember>, String> {
    let key = with_db(&app.state::<AppState>(), |conn| db::setting(conn, "tmdb_key"))?.unwrap_or_default();
    if key.is_empty() || tmdb_id <= 0 {
        return Ok(Vec::new());
    }
    tmdb::cast(&reqwest::Client::new(), &key, &kind, tmdb_id).await.map_err(text)
}

/// Everything a cast member has been in, whether or not the library has it.
#[tauri::command]
async fn person_titles(app: AppHandle, person_id: i64) -> Result<Vec<DiscoverItem>, String> {
    let key = with_db(&app.state::<AppState>(), |conn| db::setting(conn, "tmdb_key"))?.unwrap_or_default();
    if key.is_empty() {
        return Ok(Vec::new());
    }
    let found = tmdb::person_titles(&reqwest::Client::new(), &key, person_id).await.map_err(text)?;
    Ok(found.into_iter().map(|found| DiscoverItem { key: format!("tmdb:{}:{}", found.kind, found.tmdb_id), found }).collect())
}

/// Broadcast episodes missing from the seasons of a series the library has
/// some of: the gaps, and anything newer in those seasons.
#[tauri::command]
async fn missing_episodes(app: AppHandle, title_id: i64) -> Result<Vec<tmdb::Aired>, String> {
    let state = app.state::<AppState>();
    let key = with_db(&state, |conn| db::setting(conn, "tmdb_key"))?.unwrap_or_default();
    let tmdb_id = with_db(&state, db::titles)?.iter().find(|t| t.id == title_id && t.kind == "show").and_then(|t| t.tmdb_id);
    let (Some(tmdb_id), false) = (tmdb_id, key.is_empty()) else {
        return Ok(Vec::new());
    };
    let have: std::collections::HashSet<(i64, i64)> = with_db(&state, |conn| db::episodes_of(conn, title_id))?.into_iter().collect();
    let mut seasons: Vec<i64> = have.iter().map(|(season, _)| *season).collect();
    seasons.sort_unstable();
    seasons.dedup();
    let client = reqwest::Client::new();
    // Only what has been broadcast counts as missing.
    let Some(last) = tmdb::latest_aired(&client, &key, tmdb_id).await.map_err(text)? else {
        return Ok(Vec::new());
    };
    let mut missing = Vec::new();
    for season in seasons {
        let cached = state.seasons.lock().map_err(text)?.get(&(tmdb_id, season)).filter(|(at, _)| at.elapsed() < DISCOVER_FRESH).map(|(_, list)| list.clone());
        let listed = match cached {
            Some(list) => list,
            None => {
                let Ok(list) = tmdb::season_episodes(&client, &key, tmdb_id, season).await else { continue };
                state.seasons.lock().map_err(text)?.insert((tmdb_id, season), (std::time::Instant::now(), list.clone()));
                list
            }
        };
        missing.extend(listed.into_iter().filter(|e| (e.season, e.episode) <= (last.season, last.episode) && !have.contains(&(e.season, e.episode))));
    }
    Ok(missing)
}

/// Streaming platforms the Discover page can browse: name, TMDB network ids
/// (for series made for it) and TMDB watch-provider id (for films on it).
const PLATFORMS: &[(&str, &str, Option<u32>)] = &[
    ("Netflix", "213", Some(8)),
    ("Prime Video", "1024", Some(9)),
    ("Disney+", "2739", Some(337)),
    ("Apple TV", "2552", Some(350)),
    ("HBO", "49|3186", Some(1899)),
    ("Hulu", "453", None),
    ("Paramount+", "4330", Some(531)),
    ("Crunchyroll", "1112", Some(283)),
    ("BBC", "4|332", Some(38)),
];

/// The country films are checked against, from the system language setting.
fn region() -> String {
    std::env::var("LANG")
        .ok()
        .and_then(|lang| lang.split('.').next()?.split('_').nth(1).map(str::to_uppercase))
        .filter(|code| code.len() == 2 && code.chars().all(|c| c.is_ascii_uppercase()))
        .unwrap_or_else(|| "US".into())
}

#[tauri::command]
fn platforms() -> Vec<&'static str> {
    PLATFORMS.iter().map(|(name, ..)| *name).collect()
}

/// What one streaming platform is known for, minus what the library has.
#[tauri::command]
async fn platform_rows(app: AppHandle, platform: String) -> Result<Vec<DiscoverRow>, String> {
    let state = app.state::<AppState>();
    let key = with_db(&state, |conn| db::setting(conn, "tmdb_key"))?.unwrap_or_default();
    let Some((name, networks, provider)) = PLATFORMS.iter().find(|(name, ..)| *name == platform).copied() else {
        return Err("Unknown platform".into());
    };
    if key.is_empty() {
        return Ok(Vec::new());
    }
    let by_network = |sort: &str| vec![("with_networks", networks.to_string()), ("sort_by", sort.to_string()), ("vote_count.gte", "150".to_string())];
    let mut charts: Vec<(String, &'static str, &'static str, &'static str, Vec<(&'static str, String)>)> = vec![
        (format!("Popular {name} series"), "show", "show", "/discover/tv", by_network("popularity.desc")),
        (format!("Top rated {name} series"), "show", "show", "/discover/tv", by_network("vote_average.desc")),
    ];
    if let Some(provider) = provider {
        let on_provider = vec![
            ("with_watch_providers", provider.to_string()),
            ("watch_region", region()),
            ("sort_by", "popularity.desc".to_string()),
        ];
        charts.push((format!("Popular films on {name}"), "movie", "movie", "/discover/movie", on_provider));
    }
    let tasks: Vec<_> = charts
        .into_iter()
        .map(|(heading, kind, fetch_kind, path, query)| {
            let key = key.clone();
            tauri::async_runtime::spawn(async move {
                let found = tmdb::listing(&reqwest::Client::new(), &key, fetch_kind, path, &query).await?;
                let items = found.into_iter().map(|found| DiscoverItem { key: format!("tmdb:{}:{}", found.kind, found.tmdb_id), found }).collect();
                anyhow::Ok(DiscoverRow { heading, kind, items })
            })
        })
        .collect();
    let owned: std::collections::HashSet<(String, i64)> = with_db(&state, db::titles)?.iter().filter_map(|t| Some((t.kind.clone(), t.tmdb_id?))).collect();
    let mut rows = Vec::new();
    for task in tasks {
        let mut row = task.await.map_err(text)?.map_err(text)?;
        row.items.retain(|item| !owned.contains(&(item.found.kind.to_string(), item.found.tmdb_id)));
        if !row.items.is_empty() {
            rows.push(row);
        }
    }
    Ok(rows)
}

/// Where a muted trailer for the title can be framed from, if it has one.
#[tauri::command]
async fn trailer(app: AppHandle, kind: String, tmdb_id: i64) -> Result<Option<String>, String> {
    let state = app.state::<AppState>();
    let settings = with_db(&state, db::settings)?;
    let key = settings.get("tmdb_key").cloned().unwrap_or_default();
    let Some(port) = state.trailer_port else {
        return Ok(None);
    };
    if key.is_empty() || tmdb_id <= 0 || settings.get("hover_trailers").map(String::as_str) == Some("0") {
        return Ok(None);
    }
    let place = (kind.clone(), tmdb_id);
    let cached = state.trailers.lock().map_err(text)?.get(&place).cloned();
    let video = match cached {
        Some(video) => video,
        None => {
            let video = tmdb::trailer(&reqwest::Client::new(), &key, &kind, tmdb_id).await.map_err(text)?.filter(|id| trailer::valid_id(id));
            state.trailers.lock().map_err(text)?.insert(place, video.clone());
            video
        }
    };
    Ok(video.map(|id| format!("http://127.0.0.1:{port}/t/{id}")))
}

#[tauri::command]
async fn indexer_status(app: AppHandle) -> indexer_setup::Status {
    indexer_setup::status(&app).await
}

/// Saves the address and key of a Prowlarr already on this computer.
#[tauri::command]
async fn indexer_adopt(app: AppHandle) -> Result<indexer_setup::Status, String> {
    if !indexer_setup::adopt(&app)? {
        return Err("No Prowlarr was found on this computer".into());
    }
    Ok(indexer_setup::status(&app).await)
}

#[tauri::command]
async fn indexer_install(app: AppHandle) -> Result<indexer_setup::Status, String> {
    indexer_setup::install(&app).await
}

#[tauri::command]
async fn indexer_catalogue(app: AppHandle) -> Result<indexer_setup::Catalogue, String> {
    indexer_setup::catalogue(&app).await
}

#[tauri::command]
async fn indexer_add(app: AppHandle, names: Vec<String>) -> Result<Vec<indexer_setup::Added>, String> {
    indexer_setup::add(&app, names).await
}

#[tauri::command]
fn indexer_open(app: AppHandle) -> Result<(), String> {
    indexer_setup::open_page(&app)
}

async fn off_thread<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work).await.map_err(text)
}

#[tauri::command]
async fn vpn_setup_status() -> Result<vpn_setup::Status, String> {
    off_thread(vpn_setup::status).await
}

#[tauri::command]
async fn vpn_app_install(id: String) -> Result<vpn_setup::Status, String> {
    off_thread(move || vpn_setup::install_app(&id)).await??;
    off_thread(vpn_setup::status).await
}

#[tauri::command]
fn vpn_app_open(id: String) -> Result<(), String> {
    vpn_setup::open_app(&id)
}

#[tauri::command]
async fn vpn_import(path: String) -> Result<String, String> {
    off_thread(move || vpn_setup::import(&path)).await?
}

#[tauri::command]
async fn vpn_switch(name: String, on: bool) -> Result<vpn_setup::Status, String> {
    off_thread(move || vpn_setup::switch(&name, on)).await??;
    off_thread(vpn_setup::status).await
}

#[tauri::command]
async fn vpn_remove(name: String) -> Result<vpn_setup::Status, String> {
    off_thread(move || vpn_setup::remove(&name)).await??;
    off_thread(vpn_setup::status).await
}

#[tauri::command]
fn video_support() -> support::Status {
    support::status()
}

#[tauri::command]
async fn install_video_support() -> Result<support::Status, String> {
    tauri::async_runtime::spawn_blocking(support::install).await.map_err(text)??;
    Ok(support::status())
}

const SOURCES_SHOWN: usize = 150;

#[tauri::command]
async fn find_sources(app: AppHandle, name: String, year: Option<i32>, kind: String, season: Option<u32>, episode: Option<u32>, anime: Option<bool>) -> Result<Vec<release::Source>, String> {
    let settings = with_db(&app.state::<AppState>(), db::settings)?;
    let url = settings.get("prowlarr_url").map(String::as_str).unwrap_or("");
    let key = settings.get("prowlarr_key").map(String::as_str).unwrap_or("");
    if url.is_empty() || key.is_empty() {
        return Err("Add your Prowlarr address and API key in Settings to search for sources".into());
    }
    let query = match (kind.as_str(), year) {
        ("movie", Some(year)) => format!("{name} {year}"),
        ("show", _) if season.is_some() && episode.is_some() => format!("{name} S{:02}E{:02}", season.unwrap_or(1), episode.unwrap_or(1)),
        ("show", _) if season.is_some() => format!("{name} S{:02}", season.unwrap_or(1)),
        _ => name.clone(),
    };
    let anime = anime.unwrap_or(false);
    // Anime is often numbered straight through ("Title - 28"), so ask that way too.
    let plain = match (anime, episode) {
        (true, Some(episode)) if kind == "show" => {
            let (url, key, query, kind) = (url.to_string(), key.to_string(), format!("{name} {episode:02}"), kind.clone());
            Some(tauri::async_runtime::spawn(async move { prowlarr::search(&url, &key, &query, &kind, true).await }))
        }
        _ => None,
    };
    let mut releases = prowlarr::search(url, key, &query, &kind, anime).await.map_err(text)?;
    if let Some(task) = plain {
        if let Ok(Ok(more)) = task.await {
            let seen: std::collections::HashSet<String> = releases.iter().map(|r| r.link.clone()).collect();
            releases.extend(more.into_iter().filter(|r| !seen.contains(&r.link)));
        }
    }
    // Indexers match loosely; keep only releases that actually name the title.
    releases.retain(|r| release::mentions(&r.title, &name));
    if let (Some(season), Some(episode), "show") = (season, episode, kind.as_str()) {
        releases.retain(|r| release::has_episode(&r.title, season, episode, anime));
    }
    let sources = releases.iter().map(|r| release::describe(&r.title, r.size, r.seeders, &r.indexer, &r.link)).collect();
    let prefs = release::Prefs::read(&settings, &kind, season.is_some() && episode.is_none());
    Ok(release::rank(sources, SOURCES_SHOWN, prefs))
}

#[tauri::command]
async fn download_start(app: AppHandle, request: downloads::Request) -> Result<(), String> {
    downloads::start(&app, request).await
}

#[tauri::command]
async fn download_pause(app: AppHandle, key: String) -> Result<(), String> {
    downloads::pause(&app, &key).await
}

#[tauri::command]
async fn download_resume(app: AppHandle, key: String) -> Result<(), String> {
    downloads::resume(&app, &key).await
}

#[tauri::command]
async fn downloads_pause_all(app: AppHandle, paused: bool) -> Result<(), String> {
    downloads::pause_all(&app, paused).await
}

#[tauri::command]
async fn download_first(app: AppHandle, key: String) -> Result<(), String> {
    downloads::prioritise(&app, &key).await
}

#[tauri::command]
async fn download_cancel(app: AppHandle, key: String) -> Result<(), String> {
    downloads::cancel(&app, &key).await
}

#[tauri::command]
fn download_retry(app: AppHandle, key: String) -> Result<(), String> {
    downloads::retry(&app, &key)
}

#[tauri::command]
fn downloads_list(app: AppHandle) -> Vec<downloads::Progress> {
    downloads::snapshot(&app)
}

#[tauri::command]
fn vpn_status(app: AppHandle) -> vpn::Status {
    downloads::vpn_status(&app)
}

#[tauri::command]
fn player_open(app: AppHandle, file_id: i64, restart: bool) -> Result<(), String> {
    player::open(&app, file_id, restart)
}

#[tauri::command]
fn player_control(action: String, value: Option<f64>) -> Result<(), String> {
    player::control(&action, value)
}

#[tauri::command]
fn player_stop(app: AppHandle) {
    player::stop(&app);
}

/// How many seasons TMDB lists for a series, when a key is set.
#[tauri::command]
async fn season_count(app: AppHandle, tmdb_id: i64) -> Result<Option<u32>, String> {
    let key = with_db(&app.state::<AppState>(), db::settings)?.get("tmdb_key").cloned().unwrap_or_default();
    if key.is_empty() || tmdb_id <= 0 {
        return Ok(None);
    }
    tmdb::season_count(&reqwest::Client::new(), &key, tmdb_id).await.map_err(text)
}

/// The window has no system title bar, so the page's own bar drives it.
#[tauri::command]
fn window_action(window: tauri::WebviewWindow, action: String) -> Result<(), String> {
    match action.as_str() {
        "drag" => window.start_dragging(),
        "minimise" => window.minimize(),
        "maximise" => match window.is_maximized().map_err(text)? {
            true => window.unmaximize(),
            false => window.maximize(),
        },
        "close" => window.close(),
        _ => Ok(()),
    }
    .map_err(text)
}

#[tauri::command]
fn set_fullscreen(window: tauri::WebviewWindow, fullscreen: bool) -> Result<(), String> {
    window.set_fullscreen(fullscreen).map_err(text)
}

/// The app was first called Marquee. A library made under that name is
/// copied across once, so folders, keys and watch progress carry over.
fn adopt_earlier_library(data_dir: &std::path::Path) {
    const EARLIER: &str = "dev.marquee.app";
    let Some(earlier) = data_dir.parent().map(|parent| parent.join(EARLIER).join("library.db")) else {
        return;
    };
    let current = data_dir.join("library.db");
    if !current.exists() && earlier.is_file() {
        if let Err(error) = std::fs::copy(&earlier, &current) {
            eprintln!("library: could not bring over the earlier library: {error}");
            return;
        }
        // Recent changes may still sit in the write-ahead log beside it.
        let log = earlier.with_file_name("library.db-wal");
        if log.is_file() {
            let _ = std::fs::copy(&log, data_dir.join("library.db-wal"));
        }
    }
}

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    // VOXREEL_DATA_DIR keeps the library database somewhere else, e.g. for a portable install.
    let data_dir = match std::env::var_os("VOXREEL_DATA_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => app.path().app_data_dir()?,
    };
    std::fs::create_dir_all(&data_dir)?;
    adopt_earlier_library(&data_dir);
    let conn = db::open(&data_dir.join("library.db"))?;
    app.manage(AppState {
        db: Mutex::new(conn),
        data_dir: data_dir.clone(),
        downloads: downloads::Manager::default(),
        scanning: AtomicBool::new(false),
        trailer_port: trailer::start(),
        suggestions: Mutex::new(None),
        discover: Mutex::new(None),
        releases: Mutex::new(None),
        trailers: Mutex::new(std::collections::HashMap::new()),
        aired: Mutex::new(std::collections::HashMap::new()),
        seasons: Mutex::new(std::collections::HashMap::new()),
    });
    downloads::spawn_monitor(app.handle().clone());
    extras::spawn_auto_fetch(app.handle().clone());
    remote::spawn(app.handle().clone());

    // Voxreel's own Prowlarr, if it installed one, runs only while the app is open.
    let indexer = app.handle().clone();
    tauri::async_runtime::spawn(async move {
        if let Err(error) = indexer_setup::start(&indexer).await {
            eprintln!("indexer: {error}");
        }
    });

    // Pick up anything added or removed on disk since the app was last open.
    let scanner = app.handle().clone();
    tauri::async_runtime::spawn(async move {
        let has_folders = with_db(&scanner.state::<AppState>(), db::folders).map(|folders| !folders.is_empty()).unwrap_or(false);
        if has_folders && scan_library(scanner.clone()).await.is_ok() {
            let _ = scanner.emit("library-changed", ());
        }
    });

    let handle = app.handle().clone();
    tauri::async_runtime::spawn(async move {
        let Ok(Some(client)) = plex_client(&handle) else {
            return;
        };
        match run_plex_sync(&handle, &client).await {
            Ok(_) => {
                let _ = handle.emit("library-changed", ());
            }
            Err(error) => eprintln!("plex: startup sync failed: {error}"),
        }
    });

    let window = app.get_webview_window("main").ok_or("main window missing")?;
    if let Err(error) = player::install(&window) {
        eprintln!("player: could not attach video surface: {error}");
    }
    Ok(())
}

/// Debug builds only: runs the script in VOXREEL_DEV_EVAL once the page has
/// loaded, so the UI can be driven from a terminal while developing.
fn dev_script(webview: &tauri::Webview, payload: &tauri::webview::PageLoadPayload<'_>) {
    if !cfg!(debug_assertions) || payload.event() != tauri::webview::PageLoadEvent::Finished {
        return;
    }
    if let Ok(script) = std::env::var("VOXREEL_DEV_EVAL") {
        let _ = webview.eval(script);
    }
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(setup)
        .on_page_load(dev_script)
        .invoke_handler(tauri::generate_handler![
            get_settings,
            set_setting,
            list_folders,
            add_folder,
            remove_folder,
            get_library,
            get_title,
            set_favourite,
            set_rating,
            video_support,
            vpn_setup_status,
            vpn_app_install,
            vpn_app_open,
            vpn_import,
            vpn_switch,
            vpn_remove,
            indexer_status,
            indexer_adopt,
            indexer_install,
            indexer_open,
            indexer_catalogue,
            indexer_add,
            install_video_support,
            suggestions,
            trailer,
            set_watched,
            scan_library,
            plex_sync,
            plex_import_folders,
            online_search,
            find_sources,
            download_start,
            download_cancel,
            download_retry,
            download_pause,
            download_first,
            download_resume,
            downloads_pause_all,
            downloads_list,
            vpn_status,
            player_open,
            player_control,
            player_stop,
            set_fullscreen,
            season_count,
            discover,
            new_releases,
            extras::collection,
            extras::disk_space,
            extras::upcoming,
            extras::wanted_list,
            extras::wanted_add,
            extras::wanted_remove,
            extras::backup_export,
            extras::backup_import,
            subtitles::subtitles_search,
            subtitles::subtitles_fetch,
            remote::remote_status,
            new_episodes,
            missing_episodes,
            cast,
            person_titles,
            season_episodes,
            platforms,
            platform_rows,
            similar,
            window_action,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Voxreel");
}
