//! Runs torrent downloads: starts them through the embedded engine, reports
//! progress, holds everything back while no VPN is up, and files finished
//! downloads into the library.

use crate::{db, organise, prowlarr, scanner, tmdb, vpn, AppState};
use librqbit::{AddTorrent, AddTorrentOptions, AddTorrentResponse, ManagedTorrent, Session, SessionOptions, SessionPersistenceConfig};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager as _};

const STAGING_DIR: &str = ".voxreel-downloads";
const TICK: Duration = Duration::from_secs(1);
/// Only these files are fetched from a torrent. Anything else in it, such as
/// programs, scripts or archives, is never written to disk.
/// How many passes of the monitor a download gets to resume before it is marked failed.
const RESUME_TRIES: u32 = 30;
/// How many downloads run at once; the rest wait in the queue.
const DEFAULT_RUNNING: usize = 2;
const MOST_RUNNING: usize = 6;
const WANTED_FILES: &str = r"(?i)\.(mkv|mp4|m4v|avi|mov|webm|ts|m2ts|wmv|mpg|srt|ass|ssa|sub)$";

/// Skipping bonus clips must never cost the download itself: if they would
/// come to more than this share of its video, the names are misleading and
/// everything is fetched.
const MOST_SKIPPED_SHARE: f64 = 0.5;

/// Which of a download's files to fetch, by position: videos and subtitles,
/// without samples, trailers, extras and creditless openings. `None` means
/// there is nothing to leave out beyond what the engine already skips.
fn worth_fetching(files: &[(PathBuf, u64)]) -> Option<HashSet<usize>> {
    let wanted = regex::Regex::new(WANTED_FILES).ok()?;
    let usable: Vec<usize> = (0..files.len()).filter(|index| wanted.is_match(&files[*index].0.to_string_lossy())).collect();
    let videos = |indexes: &[usize]| -> u64 { indexes.iter().filter(|index| scanner::is_video(&files[**index].0)).map(|index| files[*index].1).sum() };
    // The largest video is the film or an episode whatever it is called ("The Interview", "Sample").
    let largest = usable.iter().copied().filter(|index| scanner::is_video(&files[*index].0)).max_by_key(|index| files[*index].1);
    let kept: Vec<usize> = usable.iter().copied().filter(|index| Some(*index) == largest || !organise::bonus_in_download(&files[*index].0)).collect();
    if kept.len() == usable.len() {
        return None;
    }
    let (all, left) = (videos(&usable), videos(&kept));
    if all == 0 || (all - left) as f64 / all as f64 > MOST_SKIPPED_SHARE {
        return None;
    }
    Some(kept.into_iter().collect())
}

/// How long a new download gets to finish setting up before its bonus clips are given up on.
const SETUP_LIMIT: Duration = Duration::from_secs(600);

/// Tells the engine to leave a new download's bonus clips alone. The engine
/// only takes that once the download has finished setting up, so it is done
/// on the side. Failing to only means they are fetched and thrown away when
/// the download is filed.
fn skip_bonus_files(session: &Arc<Session>, handle: &Arc<ManagedTorrent>, name: &str) {
    let listed = handle.with_metadata(|metadata| metadata.info.iter_file_details().map(|file| (file.filename.to_pathbuf(), file.len)).collect::<Vec<_>>());
    let Ok(files) = listed else { return };
    let Some(keep) = worth_fetching(&files) else { return };
    let (session, handle, name) = (session.clone(), handle.clone(), name.to_string());
    tauri::async_runtime::spawn(async move {
        let ready = tokio::time::timeout(SETUP_LIMIT, handle.wait_until_initialized()).await;
        let outcome = match ready {
            Ok(Ok(())) => session.update_only_files(&handle, &keep).await.map_err(text),
            Ok(Err(error)) => Err(text(error)),
            Err(_) => Err("it took too long to set up".to_string()),
        };
        match outcome {
            Ok(()) => eprintln!("downloads: \"{name}\" fetches {} of its {} files, leaving bonus clips out", keep.len(), files.len()),
            Err(error) => eprintln!("downloads: could not skip bonus files of \"{name}\": {error}"),
        }
    });
}

struct Active {
    row: db::Download,
    handle: Arc<ManagedTorrent>,
    held_for_vpn: bool,
    finishing: bool,
    /// Paused by the user, as opposed to held for the VPN.
    paused: bool,
    /// Resumed while every place was taken: stopped for now, waiting its turn.
    queued: bool,
    /// Since when it has been crawling, if it is.
    slow_since: Option<std::time::Instant>,
}

/// Under this speed for this long, a download is called slow and the
/// interface offers a different source for it.
const SLOW_MB_PER_SECOND: f64 = 0.15;
const SLOW_AFTER: std::time::Duration = std::time::Duration::from_secs(120);

#[derive(Default)]
pub struct Manager {
    serial: std::sync::atomic::AtomicU64,
    session: tokio::sync::Mutex<Option<Arc<Session>>>,
    active: Mutex<HashMap<String, Active>>,
    starting: Mutex<HashSet<String>>,
    /// How often resuming each download has failed so far.
    attempts: Mutex<HashMap<String, u32>>,
    last_vpn: Mutex<Option<vpn::Status>>,
    /// Why everything is being held back right now, if it is.
    hold: Mutex<Option<&'static str>>,
}

/// What the interface sends to start a download.
#[derive(Deserialize)]
pub struct Request {
    /// The title's key; the download gets its own.
    pub key: String,
    #[serde(default)]
    pub release: String,
    pub name: String,
    pub kind: String,
    pub year: Option<i32>,
    pub tmdb_id: Option<i64>,
    pub link: String,
    pub label: String,
    pub size: String,
}

#[derive(Serialize, Clone)]
pub struct Progress {
    /// This download's own key, for cancelling or retrying it.
    id: String,
    #[serde(rename = "titleId")]
    title_id: String,
    release: String,
    name: String,
    percent: u32,
    speed: String,
    label: String,
    size: String,
    state: &'static str,
    error: Option<String>,
    /// Running, but barely: few people are sharing this release.
    slow: bool,
    kind: String,
    year: Option<i32>,
    #[serde(rename = "tmdbId")]
    tmdb_id: Option<i64>,
    /// Its place in the list, lowest first.
    place: f64,
}

#[derive(Serialize, Clone)]
struct Finished {
    key: String,
    title_id: Option<i64>,
    name: String,
    error: Option<String>,
}

fn text<E: std::fmt::Display>(error: E) -> String {
    error.to_string()
}

fn manager(app: &AppHandle) -> &Manager {
    &app.state::<AppState>().inner().downloads
}

fn with_db<T>(app: &AppHandle, run: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<T>) -> Result<T, String> {
    let state = app.state::<AppState>();
    let conn = state.db.lock().map_err(text)?;
    run(&conn).map_err(text)
}

pub fn vpn_status(app: &AppHandle) -> vpn::Status {
    let settings = with_db(app, db::settings).unwrap_or_default();
    let required = settings.get("require_vpn").map(String::as_str) != Some("0");
    vpn::status(required, settings.get("vpn_interface").map(String::as_str))
}

/// The engine is created on first use and tied to the VPN interface that is up
/// at that moment, so its traffic cannot leave by any other route.
async fn session(app: &AppHandle) -> Result<Arc<Session>, String> {
    let mut slot = manager(app).session.lock().await;
    if let Some(session) = slot.as_ref() {
        return Ok(session.clone());
    }
    let data_dir = app.state::<AppState>().data_dir.clone();
    let memory = data_dir.join("downloads").join("session");
    let remembers = with_db(app, |conn| db::setting(conn, "fast_resume")).ok().flatten().as_deref() != Some("0");
    if remembers {
        prepare_memory(app, &memory);
    } else {
        // Anything remembered would go stale while this is off.
        let _ = std::fs::remove_dir_all(&memory);
    }
    let options = SessionOptions {
        bind_device_name: vpn_status(app).interface,
        // With somewhere to keep it, the engine remembers which parts of each
        // download it already has, and a restart spot-checks them instead of
        // reading every file again from start to finish.
        fastresume: true,
        persistence: remembers.then(|| SessionPersistenceConfig::Json { folder: Some(memory) }),
        // Download only: nothing is ever uploaded to other peers, the engine
        // opens no listening port, and it does not announce itself on the
        // local network.
        disable_upload: true,
        listen: None,
        disable_local_service_discovery: true,
        ..Default::default()
    };
    let session = Session::new_with_opts(data_dir.join("downloads"), options).await.map_err(text)?;
    *slot = Some(session.clone());
    Ok(session)
}

/// Folders of every download the app still knows about.
fn known_stagings(app: &AppHandle) -> HashSet<String> {
    with_db(app, |conn| {
        let mut stmt = conn.prepare("SELECT staging FROM downloads WHERE staging != ''")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        rows.collect()
    })
    .unwrap_or_default()
}

/// Tidies what the engine remembered from last time, before it loads it: every
/// download comes back paused, so nothing moves until the usual checks (VPN,
/// queue, schedule) let it, and downloads the app no longer has are dropped.
fn prepare_memory(app: &AppHandle, folder: &Path) {
    let file = folder.join("session.json");
    let Ok(raw) = std::fs::read(&file) else { return };
    let Ok(mut saved) = serde_json::from_slice::<serde_json::Value>(&raw) else {
        // Unreadable: start clean; the only cost is one full check.
        let _ = std::fs::remove_dir_all(folder);
        return;
    };
    let known = known_stagings(app);
    if let Some(torrents) = saved.get_mut("torrents").and_then(|torrents| torrents.as_object_mut()) {
        torrents.retain(|_, torrent| {
            let wanted = torrent.get("output_folder").and_then(|folder| folder.as_str()).is_some_and(|folder| known.contains(folder));
            if !wanted {
                if let Some(hash) = torrent.get("info_hash").and_then(|hash| hash.as_str()) {
                    let _ = std::fs::remove_file(folder.join(format!("{hash}.torrent")));
                    let _ = std::fs::remove_file(folder.join(format!("{hash}.bitv")));
                }
            }
            wanted
        });
        for torrent in torrents.values_mut() {
            torrent["is_paused"] = serde_json::Value::Bool(true);
        }
    }
    if let Ok(bytes) = serde_json::to_vec(&saved) {
        let _ = std::fs::write(&file, bytes);
    }
}

/// The folder the engine recorded for a download it is holding, read from its
/// own record (the engine does not expose it any other way).
fn recorded_folder(app: &AppHandle, handle: &ManagedTorrent) -> Option<String> {
    let file = app.state::<AppState>().data_dir.join("downloads").join("session").join("session.json");
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    let hash = handle.info_hash().as_string();
    saved.get("torrents")?.as_object()?.values().find(|torrent| torrent.get("info_hash").and_then(|value| value.as_str()) == Some(hash.as_str()))?.get("output_folder")?.as_str().map(str::to_string)
}

/// A download the engine brought back by itself after a restart, found by its folder.
fn remembered(app: &AppHandle, session: &Session, staging: &str) -> Option<Arc<ManagedTorrent>> {
    if staging.is_empty() {
        return None;
    }
    let held: Vec<Arc<ManagedTorrent>> = session.with_torrents(|torrents| torrents.map(|(_, torrent)| torrent.clone()).collect());
    held.into_iter().find(|handle| recorded_folder(app, handle).as_deref() == Some(staging))
}

/// Drops a remembered download that was never picked up in this run, so the
/// engine does not bring it back next time.
async fn forget(app: &AppHandle, staging: &str) {
    let existing = manager(app).session.lock().await.clone();
    let Some(session) = existing else { return };
    if let Some(handle) = remembered(app, &session, staging) {
        let _ = session.delete(handle.id().into(), false).await;
    }
}

/// Debug builds only: peers to connect to directly, for testing on one machine.
fn test_peers() -> Option<Vec<std::net::SocketAddr>> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let listed = std::env::var("VOXREEL_DEV_PEERS").ok()?;
    Some(listed.split(',').filter_map(|peer| peer.trim().parse().ok()).collect())
}

/// How long a release gets to produce its details before it counts as unreachable.
const ATTACH_LIMIT: std::time::Duration = std::time::Duration::from_secs(if cfg!(debug_assertions) { 15 } else { 150 });
const NOBODY_SHARING: &str = "Nobody is sharing this release right now, so it could not start. Try again later or pick a different release.";
/// A release that timed out is given this many goes before it is marked failed.
const UNREACHABLE_TRIES: u32 = 2;

async fn attach(app: &AppHandle, row: db::Download) -> Result<(), String> {
    let session = session(app).await?;
    // Carrying on after a restart: the engine already has it, with a record of
    // what is downloaded, so there is nothing to fetch or check from scratch.
    if let Some(handle) = remembered(app, &session, &row.staging) {
        return adopt(app, &session, row, handle).await;
    }
    let source = match prowlarr::resolve(&row.link).await.map_err(text)? {
        prowlarr::Resolved::Magnet(magnet) => AddTorrent::from_url(magnet),
        prowlarr::Resolved::TorrentFile(bytes) => AddTorrent::from_bytes(bytes),
    };
    let options = AddTorrentOptions {
        output_folder: Some(row.staging.clone()),
        only_files_regex: Some(WANTED_FILES.to_string()),
        overwrite: true,
        initial_peers: test_peers(),
        ..Default::default()
    };
    // A magnet link only becomes a download once someone sharing it sends its
    // details; with nobody there that never happens, so it must not wait forever.
    let added = tokio::time::timeout(ATTACH_LIMIT, session.add_torrent(source, Some(options))).await.map_err(|_| NOBODY_SHARING.to_string())?;
    let handle = match added.map_err(text)? {
        AddTorrentResponse::Added(_, handle) => handle,
        // The engine is already downloading or seeding this exact release for
        // another title; its files live in that title's folder, not this one.
        AddTorrentResponse::AlreadyManaged(_, handle) => {
            if recorded_folder(app, &handle).as_deref() != Some(row.staging.as_str()) {
                return Err("That exact release is already downloading for another title. Pick a different release.".into());
            }
            return adopt(app, &session, row, handle).await;
        }
        AddTorrentResponse::ListOnly(_) => return Err("The torrent could not be added".into()),
    };
    skip_bonus_files(&session, &handle, &row.name);
    let key = row.key.clone();
    let active = Active { row, handle, held_for_vpn: false, finishing: false, paused: false, queued: false, slow_since: None };
    manager(app).active.lock().map_err(text)?.insert(key, active);
    Ok(())
}

/// Takes over a download the engine is already holding and sets it going.
async fn adopt(app: &AppHandle, session: &Arc<Session>, row: db::Download, handle: Arc<ManagedTorrent>) -> Result<(), String> {
    if handle.is_paused() {
        session.unpause(&handle).await.map_err(text)?;
    }
    let key = row.key.clone();
    let active = Active { row, handle, held_for_vpn: false, finishing: false, paused: false, queued: false, slow_since: None };
    manager(app).active.lock().map_err(text)?.insert(key, active);
    Ok(())
}

/// How many downloads the user wants running at once.
fn max_running(app: &AppHandle) -> usize {
    with_db(app, |conn| db::setting(conn, "max_downloads"))
        .ok()
        .flatten()
        .and_then(|value| value.parse::<usize>().ok())
        .map_or(DEFAULT_RUNNING, |wanted| wanted.clamp(1, MOST_RUNNING))
}

/// Stops a download where it is, keeping what it has, and frees its place for
/// the next one waiting. It stays paused across restarts until resumed.
pub async fn pause(app: &AppHandle, key: &str) -> Result<(), String> {
    if !with_db(app, |conn| db::move_download(conn, key, &["downloading", "queued"], "paused"))? {
        return Ok(());
    }
    let handle = manager(app).active.lock().map_err(text)?.get_mut(key).filter(|item| !item.finishing).map(|item| {
        item.paused = true;
        item.queued = false;
        item.handle.clone()
    });
    if let Some(handle) = handle {
        // Already paused (for the VPN, say) is fine.
        let _ = session(app).await?.pause(&handle).await;
    }
    emit_progress(app);
    Ok(())
}

/// Lets a paused download carry on: straight away if it had started, or back
/// into the queue if it had not.
pub async fn resume(app: &AppHandle, key: &str) -> Result<(), String> {
    let paused = with_db(app, |conn| db::downloads_with_status(conn, "paused"))?;
    let Some(row) = paused.into_iter().find(|row| row.key == key) else {
        return Ok(());
    };
    let running = with_db(app, |conn| db::downloads_with_status(conn, "downloading"))?.len();
    let waits = row.staging.is_empty() || running >= max_running(app);
    with_db(app, |conn| db::move_download(conn, key, &["paused"], if waits { "queued" } else { "downloading" }))?;
    let blocked = held(app);
    let handle = manager(app).active.lock().map_err(text)?.get_mut(key).map(|item| {
        item.queued = waits;
        item.paused = waits;
        // Without the VPN it stays held; the monitor releases it when the VPN returns.
        item.held_for_vpn = !waits && blocked;
        item.handle.clone()
    });
    match handle {
        Some(handle) if !blocked && !waits => {
            let _ = session(app).await?.unpause(&handle).await;
        }
        Some(_) => {}
        // Not loaded in this session yet: the monitor picks it up.
        None => {
            if let Ok(mut starting) = manager(app).starting.lock() {
                starting.remove(key);
            }
        }
    }
    emit_progress(app);
    Ok(())
}

/// Starts a waiting or paused download now. If every place is taken, the
/// download that started most recently steps back into the queue for it and
/// carries on from where it was once a place frees up.
pub async fn prioritise(app: &AppHandle, key: &str) -> Result<(), String> {
    with_db(app, |conn| db::put_download_first(conn, key))?;
    with_db(app, |conn| db::move_download(conn, key, &["paused"], "queued"))?;
    let running = with_db(app, |conn| db::downloads_with_status(conn, "downloading"))?;
    if running.iter().any(|row| row.key == key) {
        emit_progress(app);
        return Ok(());
    }
    if let Ok(mut active) = manager(app).active.lock() {
        if let Some(item) = active.get_mut(key) {
            item.queued = true;
            item.paused = true;
        }
    }
    if running.len() >= max_running(app) {
        let finishing: HashSet<String> =
            manager(app).active.lock().map_err(text)?.iter().filter(|(_, item)| item.finishing).map(|(key, _)| key.clone()).collect();
        // Rows come oldest first, so the last one is the most recent to start.
        if let Some(victim) = running.iter().rev().find(|row| !finishing.contains(&row.key)) {
            with_db(app, |conn| db::move_download(conn, &victim.key, &["downloading"], "queued"))?;
            let handle = manager(app).active.lock().map_err(text)?.get_mut(&victim.key).map(|item| {
                item.queued = true;
                item.paused = true;
                item.handle.clone()
            });
            if let Some(handle) = handle {
                let _ = session(app).await?.pause(&handle).await;
            }
        }
    }
    if !held(app) {
        promote_queued(app).await;
    }
    emit_progress(app);
    Ok(())
}

pub async fn pause_all(app: &AppHandle, paused: bool) -> Result<(), String> {
    let statuses: &[&str] = if paused { &["downloading", "queued"] } else { &["paused"] };
    let mut rows = Vec::new();
    for status in statuses {
        rows.extend(with_db(app, |conn| db::downloads_with_status(conn, status))?);
    }
    for row in rows {
        if paused {
            pause(app, &row.key).await?;
        } else {
            resume(app, &row.key).await?;
        }
    }
    Ok(())
}

fn new_staging(folder: &str, key: &str) -> Result<String, String> {
    let slug: String = key.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let staging = PathBuf::from(folder).join(STAGING_DIR).join(slug);
    std::fs::create_dir_all(&staging).map_err(text)?;
    Ok(staging.to_string_lossy().to_string())
}

/// Starts waiting downloads, oldest first, while there is room for another.
async fn promote_queued(app: &AppHandle) {
    let Ok(running) = with_db(app, |conn| db::downloads_with_status(conn, "downloading")) else {
        return;
    };
    let Ok(queued) = with_db(app, |conn| db::downloads_with_status(conn, "queued")) else {
        return;
    };
    for row in queued.into_iter().take(max_running(app).saturating_sub(running.len())) {
        // One that had already started keeps its folder and carries on from there.
        let staging = if row.staging.is_empty() {
            with_db(app, |conn| db::folder(conn, row.folder_id))
                .and_then(|folder| folder.ok_or_else(|| "The library folder for this download was removed".to_string()))
                .and_then(|folder| new_staging(&folder.path, &row.key))
        } else {
            Ok(row.staging.clone())
        };
        let loaded = manager(app).active.lock().ok().and_then(|mut active| {
            active.get_mut(&row.key).map(|item| {
                item.queued = false;
                item.paused = false;
                item.handle.clone()
            })
        });
        if let (Some(handle), Ok(session)) = (loaded, session(app).await) {
            let _ = session.unpause(&handle).await;
        }
        let moved = match staging {
            Ok(staging) => with_db(app, |conn| db::begin_queued(conn, &row.key, &staging)),
            Err(error) => with_db(app, |conn| db::fail_download(conn, &row.key, &error)),
        };
        if let Err(error) = moved {
            eprintln!("downloads: could not start queued {}: {error}", row.name);
        }
    }
}

pub async fn start(app: &AppHandle, request: Request) -> Result<(), String> {
    if vpn_status(app).blocked {
        return Err("No VPN is active, so the download was not started. Connect your VPN and try again.".into());
    }
    let unfinished = with_db(app, |conn| Ok([db::downloads_with_status(conn, "downloading")?, db::downloads_with_status(conn, "queued")?].concat()))?;
    if unfinished.iter().any(|row| row.title_key == request.key && row.link == request.link) {
        return Err("That release is already downloading or in the queue".into());
    }
    let running = unfinished.len() - with_db(app, |conn| db::downloads_with_status(conn, "queued"))?.len();
    let queued = running >= max_running(app);
    let wanted = if request.kind == "show" { "show" } else { "movie" };
    let folder = with_db(app, |conn| db::folder_for_kind(conn, wanted))?.ok_or_else(|| {
        format!("Add a {} folder in Settings first, so the download has somewhere to go", if wanted == "show" { "shows" } else { "films" })
    })?;

    let serial = manager(app).serial.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let key = format!("{}@{}-{serial}", request.key, db::now());
    // A waiting download gets its folder only when its turn comes.
    let staging = if queued { String::new() } else { new_staging(&folder.path, &key)? };

    let row = db::Download {
        key,
        title_key: request.key,
        release: request.release,
        name: request.name,
        kind: wanted.to_string(),
        year: request.year,
        tmdb_id: request.tmdb_id,
        link: request.link,
        label: request.label,
        size_text: request.size,
        staging,
        folder_id: folder.id,
    };
    // Choosing the same release again replaces its failed attempt.
    let failed = with_db(app, db::failed_downloads)?;
    for (old, _) in failed.iter().filter(|(old, _)| old.title_key == row.title_key && old.link == row.link) {
        discard_failed(app, &old.key);
        with_db(app, |conn| db::delete_download(conn, &old.key))?;
    }
    with_db(app, |conn| db::insert_download(conn, &row, if queued { "queued" } else { "downloading" }))?;
    if queued {
        emit_progress(app);
        return Ok(());
    }
    if let Ok(mut starting) = manager(app).starting.lock() {
        starting.insert(row.key.clone());
    }
    if let Err(error) = attach(app, row.clone()).await {
        with_db(app, |conn| db::delete_download(conn, &row.key))?;
        remove_staging(&row.staging);
        return Err(error);
    }
    emit_progress(app);
    Ok(())
}

pub async fn cancel(app: &AppHandle, key: &str) -> Result<(), String> {
    let removed = manager(app).active.lock().map_err(text)?.remove(key);
    if let Some(active) = removed {
        let session = session(app).await?;
        session.delete(active.handle.id().into(), true).await.map_err(text)?;
        remove_staging(&active.row.staging);
    }
    // One that was never loaded in this run still has its folder, and the
    // engine may still be holding it from last time.
    let staging = with_db(app, |conn| conn.query_row("SELECT staging FROM downloads WHERE key = ?1", [key], |row| row.get::<_, String>(0)).optional())?.unwrap_or_default();
    forget(app, &staging).await;
    discard_failed(app, key);
    let paused = with_db(app, |conn| db::downloads_with_status(conn, "paused")).unwrap_or_default();
    for row in paused.iter().filter(|row| row.key == key) {
        remove_staging(&row.staging);
    }
    with_db(app, |conn| db::delete_download(conn, key))?;
    emit_progress(app);
    Ok(())
}

/// Removes what a failed download left on disk, ahead of dismissing or replacing it.
fn discard_failed(app: &AppHandle, key: &str) {
    let failed = with_db(app, db::failed_downloads).unwrap_or_default();
    for (row, _) in failed.iter().filter(|(row, _)| row.key == key) {
        remove_staging(&row.staging);
    }
    if let Ok(mut starting) = manager(app).starting.lock() {
        starting.remove(key);
    }
}

/// Queues a failed download again; the monitor picks it up on its next pass.
pub fn retry(app: &AppHandle, key: &str) -> Result<(), String> {
    if !with_db(app, |conn| db::retry_download(conn, key))? {
        return Err("That download is no longer waiting to be retried".into());
    }
    if let Ok(mut starting) = manager(app).starting.lock() {
        starting.remove(key);
    }
    emit_progress(app);
    Ok(())
}

/// Saves the order the user dragged the downloads into. Waiting downloads start in that order.
pub fn reorder(app: &AppHandle, keys: &[String]) -> Result<(), String> {
    with_db(app, |conn| db::reorder_downloads(conn, keys))?;
    emit_progress(app);
    Ok(())
}

/// Only ever deletes folders this module created inside its own staging area.
/// Deletes everything in a staging folder that is not a video or subtitle file.
/// Torrent pieces straddle file boundaries, so parts of unwanted files (or all
/// of a small one) can land on disk even though they were never requested.
fn purge_unwanted(staging: &str) {
    let Ok(wanted) = regex::Regex::new(WANTED_FILES) else { return };
    if staging.is_empty() {
        return;
    }
    for entry in walkdir::WalkDir::new(staging).into_iter().flatten() {
        let path = entry.path();
        if entry.file_type().is_file() && !wanted.is_match(&path.to_string_lossy()) {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn remove_staging(staging: &str) {
    let path = Path::new(staging);
    if !staging.is_empty() && path.components().any(|part| part.as_os_str() == STAGING_DIR) {
        let _ = std::fs::remove_dir_all(path);
    }
}

pub fn snapshot(app: &AppHandle) -> Vec<Progress> {
    let hold = manager(app).hold.lock().ok().and_then(|hold| *hold);
    let Ok(mut active) = manager(app).active.lock() else {
        return Vec::new();
    };
    let mut list: Vec<Progress> = active
        .values_mut()
        .map(|item| {
            let stats = item.handle.stats();
            let percent = if stats.total_bytes > 0 { stats.progress_bytes * 100 / stats.total_bytes } else { 0 };
            let speed = stats.live.as_ref().map(|live| format!("{:.1} MB/s", live.download_speed.mbps)).unwrap_or_default();
            let state = if item.finishing {
                "finishing"
            } else if item.queued {
                "queued"
            } else if item.paused {
                "paused"
            } else if item.held_for_vpn {
                hold.unwrap_or("waiting for VPN")
            } else if stats.total_bytes == 0 {
                "starting"
            } else if stats.state.to_string() == "initializing" {
                // After a restart the engine reads back what is already on disk before carrying on.
                "checking files"
            } else {
                "downloading"
            };
            let crawling = state == "downloading" && stats.live.as_ref().is_some_and(|live| live.download_speed.mbps < SLOW_MB_PER_SECOND);
            item.slow_since = if crawling { item.slow_since.or_else(|| Some(std::time::Instant::now())) } else { None };
            Progress {
                slow: item.slow_since.is_some_and(|since| since.elapsed() >= SLOW_AFTER),
                kind: item.row.kind.clone(),
                year: item.row.year,
                tmdb_id: item.row.tmdb_id,
                place: 0.0,
                id: item.row.key.clone(),
                title_id: item.row.title_key.clone(),
                release: item.row.release.clone(),
                name: item.row.name.clone(),
                percent: percent.min(100) as u32,
                speed,
                label: item.row.label.clone(),
                size: item.row.size_text.clone(),
                state,
                error: None,
            }
        })
        .collect();
    drop(active);
    let failed = with_db(app, db::failed_downloads).unwrap_or_default();
    list.extend(failed.into_iter().map(|(row, error)| Progress {
        slow: false,
        kind: row.kind,
        year: row.year,
        tmdb_id: row.tmdb_id,
        place: 0.0,
        id: row.key,
        title_id: row.title_key,
        release: row.release,
        name: row.name,
        percent: 0,
        speed: String::new(),
        label: row.label,
        size: row.size_text,
        state: "failed",
        error: Some(error),
    }));
    list.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    // Paused ones that are not loaded in this session have no progress to report yet.
    let loaded: HashSet<String> = list.iter().map(|item| item.id.clone()).collect();
    let paused = with_db(app, |conn| db::downloads_with_status(conn, "paused")).unwrap_or_default();
    list.extend(paused.into_iter().filter(|row| !loaded.contains(&row.key)).map(|row| Progress {
        slow: false,
        kind: row.kind,
        year: row.year,
        tmdb_id: row.tmdb_id,
        place: 0.0,
        id: row.key,
        title_id: row.title_key,
        release: row.release,
        name: row.name,
        percent: 0,
        speed: String::new(),
        label: row.label,
        size: row.size_text,
        state: "paused",
        error: None,
    }));
    // One whose turn has come but which the engine has not taken up yet (it is
    // still asking the swarm for the release's details) would otherwise vanish.
    let connecting = with_db(app, |conn| db::downloads_with_status(conn, "downloading")).unwrap_or_default();
    list.extend(connecting.into_iter().filter(|row| !loaded.contains(&row.key)).map(|row| Progress {
        slow: false,
        kind: row.kind,
        year: row.year,
        tmdb_id: row.tmdb_id,
        place: 0.0,
        id: row.key,
        title_id: row.title_key,
        release: row.release,
        name: row.name,
        percent: 0,
        speed: String::new(),
        label: row.label,
        size: row.size_text,
        state: "connecting",
        error: None,
    }));
    // Waiting downloads go last, in the order they will start.
    let queued = with_db(app, |conn| db::downloads_with_status(conn, "queued")).unwrap_or_default();
    list.extend(queued.into_iter().filter(|row| !loaded.contains(&row.key)).map(|row| Progress {
        slow: false,
        kind: row.kind,
        year: row.year,
        tmdb_id: row.tmdb_id,
        place: 0.0,
        id: row.key,
        title_id: row.title_key,
        release: row.release,
        name: row.name,
        percent: 0,
        speed: String::new(),
        label: row.label,
        size: row.size_text,
        state: "queued",
        error: None,
    }));
    let places = with_db(app, db::download_places).unwrap_or_default();
    for item in &mut list {
        item.place = places.get(&item.id).copied().unwrap_or(f64::MAX);
    }
    list.sort_by(|a, b| a.place.total_cmp(&b.place));
    list
}

fn emit_progress(app: &AppHandle) {
    let _ = app.emit("downloads", snapshot(app));
}

/// Files the download into the library, rescans that folder and fetches artwork.
async fn file_into_library(app: &AppHandle, row: &db::Download) -> Result<Option<i64>, String> {
    let folder = with_db(app, |conn| db::folder(conn, row.folder_id))?.ok_or("The library folder for this download was removed")?;
    let (staging, root) = (PathBuf::from(&row.staging), PathBuf::from(&folder.path));
    let (kind, name, year) = (row.kind.clone(), row.name.clone(), row.year);
    let organised_root = root.clone();
    // A series pack can carry films too; those belong in the films folder.
    let films_folder = if row.kind == "show" { with_db(app, |conn| db::folder_for_kind(conn, "movie"))? } else { None };
    let films_root = films_folder.as_ref().map(|folder| PathBuf::from(&folder.path));
    let filed = tauri::async_runtime::spawn_blocking(move || organise::organise_into(&staging, &organised_root, films_root.as_deref(), &kind, &name, year))
        .await
        .map_err(text)?
        .map_err(text)?;
    if let (Some(films_folder), false) = (films_folder, filed.films.is_empty()) {
        let scanning = app.clone();
        tauri::async_runtime::spawn_blocking(move || crate::scan_folder(&scanning, &films_folder, &mut crate::ScanSummary::default()))
            .await
            .map_err(text)??;
    }
    let Some(first) = filed.placed.iter().find(|path| scanner::is_video(path)) else {
        if !filed.films.is_empty() {
            // Only films came out of it; they are filed, so the download is done.
            crate::fetch_metadata(app, &mut crate::ScanSummary::default()).await?;
            with_db(app, |conn| db::finish_download(conn, &row.key, None))?;
            return Ok(None);
        }
        if !filed.rejected.is_empty() {
            // Files posing as video are not worth keeping around.
            remove_staging(&row.staging);
            return Err(format!(
                "{} was not added: the download's video file is not real video and may be a disguised program. It has been deleted.",
                row.name
            ));
        }
        return Err("The download finished, but nothing new could be added to the library: either no film or numbered episode was recognised in it, or the library already has those files. The downloaded files were kept in the library folder's .voxreel-downloads folder.".into());
    };
    let parsed = if row.kind == "show" { scanner::parse_episode(&root, first) } else { scanner::parse_movie(&root, first) };
    let lookup = db::title_lookup(&row.kind, &parsed.name, parsed.year);

    let scanning = app.clone();
    tauri::async_runtime::spawn_blocking(move || crate::scan_folder(&scanning, &folder, &mut crate::ScanSummary::default()))
        .await
        .map_err(text)??;

    let title_id = with_db(app, |conn| db::title_id_by_lookup(conn, &lookup))?;
    let tmdb_key = with_db(app, |conn| db::setting(conn, "tmdb_key"))?.unwrap_or_default();
    if let (Some(title_id), Some(tmdb_id), false) = (title_id, row.tmdb_id, tmdb_key.is_empty()) {
        // The title was chosen from TMDB, so use that exact entry instead of guessing by name.
        if let Ok(meta) = tmdb::by_id(&reqwest::Client::new(), &tmdb_key, &row.kind, tmdb_id, &row.name).await {
            with_db(app, |conn| db::apply_meta(conn, title_id, &meta))?;
        }
    }
    crate::fetch_metadata(app, &mut crate::ScanSummary::default()).await?;
    with_db(app, |conn| db::finish_download(conn, &row.key, Some(&lookup)))?;
    Ok(title_id)
}

/// Takes a finished torrent out of the engine so it stops uploading. Its
/// downloaded files are left alone here; the caller decides what to keep.
async fn close_torrent(app: &AppHandle, handle: &ManagedTorrent) {
    let closed = match session(app).await {
        Ok(session) => session.delete(handle.id().into(), false).await.map_err(text),
        Err(error) => Err(error),
    };
    if let Err(error) = closed {
        eprintln!("downloads: could not close a finished torrent: {error}");
    }
}

async fn finish(app: AppHandle, row: db::Download) {
    let outcome = file_into_library(&app, &row).await;
    let removed = manager(&app).active.lock().ok().and_then(|mut active| active.remove(&row.key));
    if let Some(done) = removed {
        let uploaded = done.handle.stats().uploaded_bytes;
        close_torrent(&app, &done.handle).await;
        eprintln!("downloads: closed \"{}\" ({uploaded} bytes uploaded)", row.name);
    }
    match &outcome {
        // The library now has its own copy, so the staged download can go.
        Ok(_) => {
            remove_staging(&row.staging);
            let _ = with_db(&app, |conn| db::clear_staging(conn, &row.key));
        }
        // Nothing was filed, so keep the staged files rather than lose the download.
        Err(error) => {
            purge_unwanted(&row.staging);
            let _ = with_db(&app, |conn| db::fail_download(conn, &row.key, error));
        }
    }
    let finished = Finished {
        key: row.title_key.clone(),
        title_id: outcome.as_ref().ok().copied().flatten(),
        name: row.name.clone(),
        error: outcome.err(),
    };
    let _ = app.emit("download-finished", finished);
    emit_progress(&app);
}

/// Pauses everything while the VPN is down and resumes it when it returns.
async fn apply_vpn_hold(app: &AppHandle, blocked: bool) {
    let changes: Vec<Arc<ManagedTorrent>> = {
        let Ok(mut active) = manager(app).active.lock() else {
            return;
        };
        active
            .values_mut()
            .filter(|item| item.held_for_vpn != blocked && !item.finishing && !item.paused)
            .map(|item| {
                item.held_for_vpn = blocked;
                item.handle.clone()
            })
            .collect()
    };
    if changes.is_empty() {
        return;
    }
    let Ok(session) = session(app).await else {
        return;
    };
    for handle in changes {
        let result = if blocked { session.pause(&handle).await } else { session.unpause(&handle).await };
        if let Err(error) = result {
            eprintln!("downloads: could not {} a torrent: {error}", if blocked { "pause" } else { "resume" });
        }
    }
}

/// A download told to carry on while the engine was still checking its files
/// can be left sitting once the check ends; this sets any such one going.
async fn wake_stalled(app: &AppHandle) {
    let stalled: Vec<Arc<ManagedTorrent>> = {
        let Ok(active) = manager(app).active.lock() else { return };
        active
            .values()
            .filter(|item| !item.paused && !item.queued && !item.held_for_vpn && !item.finishing)
            .filter(|item| matches!(item.handle.stats().state, librqbit::TorrentStatsState::Paused))
            .map(|item| item.handle.clone())
            .collect()
    };
    if stalled.is_empty() {
        return;
    }
    let Ok(session) = session(app).await else { return };
    for handle in stalled {
        let _ = session.unpause(&handle).await;
    }
}

/// Picks up downloads that were still running when the app last closed.
async fn resume_pending(app: &AppHandle) {
    let Ok(pending) = with_db(app, |conn| db::downloads_with_status(conn, "downloading")) else {
        return;
    };
    for row in pending {
        let known = manager(app).active.lock().map(|active| active.contains_key(&row.key)).unwrap_or(true);
        let fresh = manager(app).starting.lock().map(|mut starting| starting.insert(row.key.clone())).unwrap_or(false);
        if known || !fresh {
            continue;
        }
        // Each one starts on its own: a release that is slow to answer, or never
        // does, must not hold up the others or the rest of the monitor's work.
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let Err(error) = attach(&app, row.clone()).await else {
                if let Ok(mut attempts) = manager(&app).attempts.lock() {
                    attempts.remove(&row.key);
                }
                return;
            };
            // Right after launch the indexer manager may still be starting, so a
            // release that cannot be fetched yet gets a few more tries first. One
            // that nobody is sharing gets far fewer: each try already waited long.
            let limit = if error == NOBODY_SHARING { UNREACHABLE_TRIES } else { RESUME_TRIES };
            let tries = manager(&app).attempts.lock().map(|mut attempts| {
                let count = attempts.entry(row.key.clone()).or_insert(0);
                *count += 1;
                *count
            });
            if matches!(tries, Ok(count) if count < limit) {
                if let Ok(mut starting) = manager(&app).starting.lock() {
                    starting.remove(&row.key);
                }
                return;
            }
            if let Ok(mut attempts) = manager(&app).attempts.lock() {
                attempts.remove(&row.key);
            }
            if let Ok(mut starting) = manager(&app).starting.lock() {
                starting.remove(&row.key);
            }
            let _ = with_db(&app, |conn| db::fail_download(conn, &row.key, &error));
            eprintln!("downloads: could not resume {}: {error}", row.name);
            emit_progress(&app);
        });
    }
}

fn start_finishing(app: &AppHandle) {
    let done: Vec<db::Download> = {
        let Ok(mut active) = manager(app).active.lock() else {
            return;
        };
        active
            .values_mut()
            .filter(|item| !item.finishing && item.handle.stats().finished)
            .map(|item| {
                item.finishing = true;
                item.row.clone()
            })
            .collect()
    };
    for row in done {
        tauri::async_runtime::spawn(finish(app.clone(), row));
    }
}

/// Normally a staging folder is removed the moment its download is filed. This
/// catches any left behind, for example if the app was closed at that moment.
fn clean_finished_staging(app: &AppHandle) {
    let Ok(done) = with_db(app, |conn| db::downloads_with_status(conn, "done")) else {
        return;
    };
    for row in done.iter().filter(|row| !row.staging.is_empty()) {
        remove_staging(&row.staging);
        let _ = with_db(app, |conn| db::clear_staging(conn, &row.key));
    }
}

/// Below this much free space on a library drive, downloads wait.
const LOW_SPACE_BYTES: u64 = 5 * 1024 * 1024 * 1024;

/// Free and total bytes of the drive a path is on.
pub fn space_on(path: &str) -> Option<(u64, u64)> {
    let c_path = std::ffi::CString::new(path).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c_path` is a valid C string and `stat` a writable statvfs.
    if unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) } != 0 {
        return None;
    }
    Some((stat.f_bavail as u64 * stat.f_frsize as u64, stat.f_blocks as u64 * stat.f_frsize as u64))
}

/// The hour of the day on this computer's clock.
fn local_hour() -> u32 {
    let now = db::now() as libc::time_t;
    let mut parts: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: both pointers are valid for the call.
    unsafe { libc::localtime_r(&now, &mut parts) };
    parts.tm_hour.clamp(0, 23) as u32
}

/// Whether `hour` falls in the hours downloads are allowed, which may run past midnight.
pub fn in_window(hour: u32, from: u32, until: u32) -> bool {
    if from == until {
        return true;
    }
    if from < until { (from..until).contains(&hour) } else { hour >= from || hour < until }
}

/// Why downloads should all wait right now: no VPN, outside the hours the
/// user allows, or a library drive that is nearly full.
fn hold_reason(app: &AppHandle, vpn_blocked: bool) -> Option<&'static str> {
    if vpn_blocked {
        return Some("waiting for VPN");
    }
    let settings = with_db(app, db::settings).unwrap_or_default();
    let hour = |key: &str| settings.get(key).and_then(|value| value.parse::<u32>().ok()).filter(|hour| *hour < 24);
    if let (Some(from), Some(until)) = (hour("download_from"), hour("download_until")) {
        if !in_window(local_hour(), from, until) {
            return Some("waiting for the scheduled hours");
        }
    }
    let folders = with_db(app, db::folders).unwrap_or_default();
    if folders.iter().filter_map(|folder| space_on(&folder.path)).any(|(free, _)| free < LOW_SPACE_BYTES) {
        return Some("waiting for disk space");
    }
    None
}

fn held(app: &AppHandle) -> bool {
    vpn_status(app).blocked || manager(app).hold.lock().map(|hold| hold.is_some()).unwrap_or(false)
}

/// Keeps the engine's speed cap in step with the setting (kilobytes a second; empty or 0 for none).
async fn apply_speed_limit(app: &AppHandle) {
    let Ok(slot) = manager(app).session.try_lock() else { return };
    let Some(session) = slot.as_ref() else { return };
    let kilobytes = with_db(app, |conn| db::setting(conn, "speed_limit_kb")).ok().flatten().and_then(|value| value.parse::<u32>().ok()).unwrap_or(0);
    let wanted = std::num::NonZeroU32::new(kilobytes.saturating_mul(1024));
    if session.ratelimits.get_download_bps() != wanted {
        session.ratelimits.set_download_bps(wanted);
    }
}

const VPN_START_EVERY: std::time::Duration = std::time::Duration::from_secs(90);

/// With "start the VPN automatically" on, tries to bring a VPN up while
/// something is waiting to download, at most once every minute and a half.
fn start_vpn_if_wanted(app: &AppHandle) {
    if with_db(app, |conn| db::setting(conn, "vpn_autostart")).ok().flatten().as_deref() != Some("1") {
        return;
    }
    let waiting = manager(app).active.lock().map(|active| active.values().any(|item| !item.paused && !item.finishing)).unwrap_or(false);
    if !waiting {
        return;
    }
    static LAST_TRY: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let Ok(mut last) = LAST_TRY.lock() else { return };
    if last.is_some_and(|at| at.elapsed() < VPN_START_EVERY) {
        return;
    }
    *last = Some(std::time::Instant::now());
    let app = app.clone();
    std::thread::spawn(move || {
        let note = crate::vpn_setup::start_any().unwrap_or_else(|error| error);
        let _ = app.emit("vpn-autostart", note);
    });
}

pub fn spawn_monitor(app: AppHandle) {
    clean_finished_staging(&app);
    tauri::async_runtime::spawn(async move {
        loop {
            let status = vpn_status(&app);
            let changed = manager(&app).last_vpn.lock().map(|mut last| last.replace(status.clone()) != Some(status.clone())).unwrap_or(false);
            if changed {
                let _ = app.emit("vpn-status", status.clone());
            }
            let hold = hold_reason(&app, status.blocked);
            if let Ok(mut current) = manager(&app).hold.lock() {
                *current = hold;
            }
            apply_vpn_hold(&app, hold.is_some()).await;
            apply_speed_limit(&app).await;
            if status.blocked {
                start_vpn_if_wanted(&app);
            }
            if hold.is_none() {
                promote_queued(&app).await;
                resume_pending(&app).await;
                wake_stalled(&app).await;
            }
            start_finishing(&app);
            let busy = manager(&app).active.lock().map(|active| !active.is_empty()).unwrap_or(false);
            if busy {
                emit_progress(&app);
            }
            tokio::time::sleep(TICK).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(files: &[(&str, u64)]) -> Vec<(PathBuf, u64)> {
        files.iter().map(|(path, size)| (PathBuf::from(path), *size)).collect()
    }

    #[test]
    fn bonus_clips_are_not_fetched() {
        let files = listed(&[
            ("Tidewater/S01/Tidewater.S01E01.mkv", 900),
            ("Tidewater/S01/Tidewater.S01E02.Interview.With.A.Ghost.mkv", 900),
            ("Tidewater/Extras/Behind the scenes.mkv", 300),
            ("Tidewater/Extras/Behind the scenes.srt", 1),
            ("Tidewater/NCOP 01.mkv", 50),
            ("Tidewater/Sample/sample.mkv", 20),
            ("Tidewater/readme.nfo", 1),
        ]);
        let keep = worth_fetching(&files).unwrap();
        assert_eq!(keep, HashSet::from([0, 1]), "episodes stay, even one with a bonus word in its title");
    }

    #[test]
    fn a_film_named_like_a_bonus_clip_is_still_fetched() {
        let files = listed(&[("The.Interview.2014.1080p/The.Interview.2014.mkv", 9000), ("The.Interview.2014.1080p/Sample/sample.mkv", 40)]);
        assert_eq!(worth_fetching(&files).unwrap(), HashSet::from([0]));
    }

    #[test]
    fn nothing_is_skipped_when_names_would_cost_most_of_the_download() {
        let files = listed(&[("Extras/Extras - 01.mkv", 500), ("Extras/Extras - 02.mkv", 500), ("Extras/Extras - 03.mkv", 500)]);
        assert_eq!(worth_fetching(&files), None);
        let plain = listed(&[("Show/Show.S01E01.mkv", 500), ("Show/Show.S01E01.srt", 1)]);
        assert_eq!(worth_fetching(&plain), None, "nothing to leave out");
    }
}
