use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;

const SCHEMA: &str = "
PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;
CREATE TABLE IF NOT EXISTS settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS folders (
    id   INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS titles (
    id        INTEGER PRIMARY KEY,
    folder_id INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    kind      TEXT NOT NULL,
    lookup    TEXT NOT NULL UNIQUE,
    name      TEXT NOT NULL,
    year      INTEGER,
    tmdb_id   INTEGER,
    overview  TEXT NOT NULL DEFAULT '',
    poster    TEXT,
    backdrop  TEXT,
    genres    TEXT NOT NULL DEFAULT '[]',
    rating    REAL NOT NULL DEFAULT 0,
    favourite INTEGER NOT NULL DEFAULT 0,
    matched   INTEGER NOT NULL DEFAULT 0,
    added_at  INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS files (
    id        INTEGER PRIMARY KEY,
    title_id  INTEGER NOT NULL REFERENCES titles(id) ON DELETE CASCADE,
    path      TEXT NOT NULL UNIQUE,
    season    INTEGER,
    episode   INTEGER,
    size      INTEGER NOT NULL DEFAULT 0,
    duration  REAL NOT NULL DEFAULT 0,
    position  REAL NOT NULL DEFAULT 0,
    watched   INTEGER NOT NULL DEFAULT 0,
    played_at INTEGER
);
CREATE INDEX IF NOT EXISTS files_title ON files(title_id);
CREATE TABLE IF NOT EXISTS downloads (
    key         TEXT PRIMARY KEY,
    lookup      TEXT,
    name        TEXT NOT NULL,
    kind        TEXT NOT NULL,
    year        INTEGER,
    tmdb_id     INTEGER,
    link        TEXT NOT NULL,
    label       TEXT NOT NULL DEFAULT '',
    size_text   TEXT NOT NULL DEFAULT '',
    status      TEXT NOT NULL,
    error       TEXT,
    staging     TEXT NOT NULL,
    folder_id   INTEGER NOT NULL,
    started_at  INTEGER NOT NULL,
    finished_at INTEGER
);
CREATE TABLE IF NOT EXISTS wanted (
    key      TEXT PRIMARY KEY,
    kind     TEXT NOT NULL,
    tmdb_id  INTEGER NOT NULL,
    name     TEXT NOT NULL,
    year     INTEGER,
    anime    INTEGER NOT NULL DEFAULT 0,
    poster   TEXT,
    added_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS hidden (
    kind    TEXT NOT NULL,
    tmdb_id INTEGER NOT NULL,
    name    TEXT NOT NULL DEFAULT '',
    at      INTEGER NOT NULL,
    PRIMARY KEY (kind, tmdb_id)
);
CREATE TABLE IF NOT EXISTS watchlist (
    kind    TEXT NOT NULL,
    tmdb_id INTEGER NOT NULL,
    found   TEXT NOT NULL,
    at      INTEGER NOT NULL,
    PRIMARY KEY (kind, tmdb_id)
);
CREATE TABLE IF NOT EXISTS similar_cache (
    kind    TEXT NOT NULL,
    tmdb_id INTEGER NOT NULL,
    items   TEXT NOT NULL,
    at      INTEGER NOT NULL,
    PRIMARY KEY (kind, tmdb_id)
);
CREATE TABLE IF NOT EXISTS online_ratings (
    kind    TEXT NOT NULL,
    tmdb_id INTEGER NOT NULL,
    rating  INTEGER NOT NULL,
    anime   INTEGER NOT NULL DEFAULT 0,
    genres  TEXT NOT NULL DEFAULT '',
    name    TEXT NOT NULL DEFAULT '',
    at      INTEGER NOT NULL,
    PRIMARY KEY (kind, tmdb_id)
);
CREATE TABLE IF NOT EXISTS auto_fetched (
    key     TEXT NOT NULL,
    season  INTEGER NOT NULL,
    episode INTEGER NOT NULL,
    at      INTEGER NOT NULL,
    PRIMARY KEY (key, season, episode)
);
";

#[derive(Serialize, Clone)]
pub struct Folder {
    pub id: i64,
    pub path: String,
    pub kind: String,
}

#[derive(Serialize, Clone)]
pub struct Title {
    pub id: i64,
    pub kind: String,
    pub name: String,
    pub year: Option<i32>,
    pub overview: String,
    pub poster: Option<String>,
    pub backdrop: Option<String>,
    pub genres: Vec<String>,
    pub rating: f64,
    pub favourite: bool,
    pub added_at: i64,
    pub file_count: i64,
    pub watched_count: i64,
    pub just_downloaded: bool,
    pub tmdb_id: Option<i64>,
    /// The user's own verdict: -1 not for me, 0 unrated, 1 liked, 2 loved.
    pub my_rating: i64,
    /// Japanese animation, going by TMDB's genre and original language.
    pub anime: bool,
}

#[derive(Serialize, Clone)]
pub struct MediaFile {
    pub id: i64,
    pub title_id: i64,
    pub path: String,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub duration: f64,
    pub position: f64,
    pub watched: bool,
}

#[derive(Serialize, Clone)]
pub struct Resume {
    pub title: Title,
    pub file: MediaFile,
}

pub struct Unmatched {
    pub id: i64,
    pub kind: String,
    pub name: String,
    pub year: Option<i32>,
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn open(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open(path)?;
    conn.execute_batch(SCHEMA)?;
    // Anything left in the credits under an earlier, stricter rule counts as finished.
    conn.execute("UPDATE files SET watched = 1, position = 0 WHERE duration > 0 AND position / duration >= ?1", [COMPLETE_AT])?;
    let has_plex_key: bool = conn.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('files') WHERE name = 'plex_key'",
        [],
        |r| Ok(r.get::<_, i64>(0)? > 0),
    )?;
    if !has_plex_key {
        conn.execute_batch("ALTER TABLE files ADD COLUMN plex_key TEXT")?;
    }
    let has_language: bool = conn.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('titles') WHERE name = 'language'",
        [],
        |r| Ok(r.get::<_, i64>(0)? > 0),
    )?;
    if !has_language {
        // Titles matched before this was recorded are looked up once more.
        conn.execute_batch("ALTER TABLE titles ADD COLUMN language TEXT; UPDATE titles SET matched = 0 WHERE tmdb_id IS NOT NULL;")?;
    }
    let has_my_rating: bool = conn.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('titles') WHERE name = 'my_rating'",
        [],
        |r| Ok(r.get::<_, i64>(0)? > 0),
    )?;
    if !has_my_rating {
        conn.execute_batch("ALTER TABLE titles ADD COLUMN my_rating INTEGER NOT NULL DEFAULT 0")?;
    }
    let has_everything: bool = conn.query_row("SELECT COUNT(*) FROM pragma_table_info('wanted') WHERE name = 'everything'", [], |r| Ok(r.get::<_, i64>(0)? > 0))?;
    if !has_everything {
        conn.execute_batch("ALTER TABLE wanted ADD COLUMN everything INTEGER NOT NULL DEFAULT 0")?;
    }
    let has_title_key: bool = conn.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('downloads') WHERE name = 'title_key'",
        [],
        |r| Ok(r.get::<_, i64>(0)? > 0),
    )?;
    if !has_title_key {
        // Several downloads can now wait for one title, so a download's own key
        // is no longer the title's key.
        conn.execute_batch(
            "ALTER TABLE downloads ADD COLUMN title_key TEXT;
             ALTER TABLE downloads ADD COLUMN release TEXT NOT NULL DEFAULT '';
             UPDATE downloads SET title_key = key;",
        )?;
    }
    let has_sort = conn.query_row("SELECT COUNT(*) FROM pragma_table_info('downloads') WHERE name = 'sort'", [], |r| Ok(r.get::<_, i64>(0)? > 0))?;
    if !has_sort {
        // The place the user dragged a download to; ones never moved keep the order they were added in.
        conn.execute_batch("ALTER TABLE downloads ADD COLUMN sort REAL")?;
    }
    Ok(conn)
}

pub fn settings(conn: &Connection) -> rusqlite::Result<HashMap<String, String>> {
    let mut stmt = conn.prepare("SELECT key, value FROM settings")?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    rows.collect()
}

pub fn setting(conn: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0))
        .optional()
}

pub fn set_setting(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

pub fn folders(conn: &Connection) -> rusqlite::Result<Vec<Folder>> {
    let mut stmt = conn.prepare("SELECT id, path, kind FROM folders ORDER BY path")?;
    let rows = stmt.query_map([], |r| {
        Ok(Folder { id: r.get(0)?, path: r.get(1)?, kind: r.get(2)? })
    })?;
    rows.collect()
}

pub fn add_folder(conn: &Connection, path: &str, kind: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO folders (path, kind) VALUES (?1, ?2)
         ON CONFLICT(path) DO UPDATE SET kind = excluded.kind",
        params![path, kind],
    )?;
    Ok(())
}

pub fn remove_folder(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM folders WHERE id = ?1", [id])?;
    Ok(())
}

pub fn title_lookup(kind: &str, name: &str, year: Option<i32>) -> String {
    format!("{kind}|{}|{}", name.to_lowercase(), year.unwrap_or(0))
}

/// Finds or creates the title a scanned file belongs to and returns its id.
pub fn upsert_title(
    conn: &Connection,
    folder_id: i64,
    kind: &str,
    name: &str,
    year: Option<i32>,
) -> rusqlite::Result<i64> {
    let lookup = title_lookup(kind, name, year);
    if let Some(id) = conn
        .query_row("SELECT id FROM titles WHERE lookup = ?1", [&lookup], |r| r.get(0))
        .optional()?
    {
        return Ok(id);
    }
    conn.execute(
        "INSERT INTO titles (folder_id, kind, lookup, name, year, added_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![folder_id, kind, lookup, name, year, now()],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Returns true when the file was not in the library before.
pub fn upsert_file(
    conn: &Connection,
    title_id: i64,
    path: &str,
    season: Option<i32>,
    episode: Option<i32>,
    size: i64,
) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        "INSERT INTO files (title_id, path, season, episode, size) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(path) DO NOTHING",
        params![title_id, path, season, episode, size],
    )?;
    if changed == 0 {
        conn.execute(
            "UPDATE files SET title_id = ?1, season = ?2, episode = ?3, size = ?4 WHERE path = ?5",
            params![title_id, season, episode, size, path],
        )?;
    }
    Ok(changed > 0)
}

/// Drops files under a folder that the scan no longer found, then empty titles.
pub fn prune(conn: &Connection, folder_id: i64, seen: &[String]) -> rusqlite::Result<usize> {
    let mut stmt = conn.prepare(
        "SELECT f.id, f.path FROM files f JOIN titles t ON t.id = f.title_id WHERE t.folder_id = ?1",
    )?;
    let existing: Vec<(i64, String)> = stmt
        .query_map([folder_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let seen: std::collections::HashSet<&str> = seen.iter().map(String::as_str).collect();
    let mut removed = 0;
    for (id, path) in existing {
        if !seen.contains(path.as_str()) {
            conn.execute("DELETE FROM files WHERE id = ?1", [id])?;
            removed += 1;
        }
    }
    conn.execute(
        "DELETE FROM titles WHERE id NOT IN (SELECT DISTINCT title_id FROM files)",
        [],
    )?;
    Ok(removed)
}

pub fn unmatched(conn: &Connection) -> rusqlite::Result<Vec<Unmatched>> {
    let mut stmt = conn.prepare("SELECT id, kind, name, year FROM titles WHERE matched = 0")?;
    let rows = stmt.query_map([], |r| {
        Ok(Unmatched { id: r.get(0)?, kind: r.get(1)?, name: r.get(2)?, year: r.get(3)? })
    })?;
    rows.collect()
}

pub fn apply_meta(conn: &Connection, id: i64, meta: &crate::tmdb::Meta) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE titles SET tmdb_id = ?1, name = ?2, year = COALESCE(?3, year), overview = ?4,
             poster = ?5, backdrop = ?6, genres = ?7, rating = ?8, matched = 1, language = ?10
         WHERE id = ?9",
        params![
            meta.tmdb_id,
            meta.name,
            meta.year,
            meta.overview,
            meta.poster,
            meta.backdrop,
            serde_json::to_string(&meta.genres).unwrap_or_else(|_| "[]".into()),
            meta.rating,
            id,
            meta.language
        ],
    )?;
    Ok(())
}

const TITLE_COLUMNS: &str = "t.id, t.kind, t.name, t.year, t.overview, t.poster, t.backdrop,
    t.genres, t.rating, t.favourite, t.added_at,
    (SELECT COUNT(*) FROM files f WHERE f.title_id = t.id),
    (SELECT COUNT(*) FROM files f WHERE f.title_id = t.id AND f.watched = 1),
    EXISTS(SELECT 1 FROM downloads d WHERE d.lookup = t.lookup AND d.status = 'done'
           AND d.finished_at > CAST(strftime('%s', 'now') AS INTEGER) - 604800),
    t.tmdb_id, t.my_rating, t.language";

fn title_from_row(r: &rusqlite::Row) -> rusqlite::Result<Title> {
    let genres: String = r.get(7)?;
    let genres: Vec<String> = serde_json::from_str(&genres).unwrap_or_default();
    let language: Option<String> = r.get(16)?;
    Ok(Title {
        anime: crate::tmdb::is_anime(genres.iter().any(|g| g == "Animation"), language.as_deref()),
        id: r.get(0)?,
        kind: r.get(1)?,
        name: r.get(2)?,
        year: r.get(3)?,
        overview: r.get(4)?,
        poster: r.get(5)?,
        backdrop: r.get(6)?,
        genres,
        rating: r.get(8)?,
        favourite: r.get::<_, i64>(9)? != 0,
        added_at: r.get(10)?,
        file_count: r.get(11)?,
        watched_count: r.get(12)?,
        just_downloaded: r.get::<_, i64>(13)? != 0,
        tmdb_id: r.get(14)?,
        my_rating: r.get(15)?,
    })
}

fn file_from_row(r: &rusqlite::Row) -> rusqlite::Result<MediaFile> {
    Ok(MediaFile {
        id: r.get(0)?,
        title_id: r.get(1)?,
        path: r.get(2)?,
        season: r.get(3)?,
        episode: r.get(4)?,
        duration: r.get(5)?,
        position: r.get(6)?,
        watched: r.get::<_, i64>(7)? != 0,
    })
}

const FILE_COLUMNS: &str = "id, title_id, path, season, episode, duration, position, watched";

/// Every numbered episode (season, episode) the library holds for one title.
pub fn episodes_of(conn: &Connection, title_id: i64) -> rusqlite::Result<Vec<(i64, i64)>> {
    let mut stmt = conn.prepare("SELECT season, episode FROM files WHERE title_id = ?1 AND season > 0 AND episode IS NOT NULL")?;
    let rows = stmt.query_map([title_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    rows.collect()
}

/// The latest numbered episode (season, episode) the library holds for each title.
pub fn latest_episodes(conn: &Connection) -> rusqlite::Result<HashMap<i64, (i64, i64)>> {
    let mut stmt = conn.prepare("SELECT title_id, season, episode FROM files WHERE season > 0 AND episode IS NOT NULL")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, (r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))))?;
    let mut latest: HashMap<i64, (i64, i64)> = HashMap::new();
    for row in rows {
        let (title, place) = row?;
        let best = latest.entry(title).or_insert(place);
        if place > *best {
            *best = place;
        }
    }
    Ok(latest)
}

pub fn titles(conn: &Connection) -> rusqlite::Result<Vec<Title>> {
    let sql = format!("SELECT {TITLE_COLUMNS} FROM titles t ORDER BY t.name COLLATE NOCASE");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], title_from_row)?;
    rows.collect()
}

pub fn title(conn: &Connection, id: i64) -> rusqlite::Result<Option<Title>> {
    let sql = format!("SELECT {TITLE_COLUMNS} FROM titles t WHERE t.id = ?1");
    conn.query_row(&sql, [id], title_from_row).optional()
}

pub fn files_for(conn: &Connection, title_id: i64) -> rusqlite::Result<Vec<MediaFile>> {
    let sql = format!(
        "SELECT {FILE_COLUMNS} FROM files WHERE title_id = ?1
         ORDER BY COALESCE(season, 0), COALESCE(episode, 0), path"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([title_id], file_from_row)?;
    rows.collect()
}

pub fn file(conn: &Connection, id: i64) -> rusqlite::Result<Option<MediaFile>> {
    let sql = format!("SELECT {FILE_COLUMNS} FROM files WHERE id = ?1");
    conn.query_row(&sql, [id], file_from_row).optional()
}

/// The most recently played unfinished file of each title, newest first.
pub fn continue_watching(conn: &Connection) -> rusqlite::Result<Vec<Resume>> {
    let sql = format!(
        "SELECT {FILE_COLUMNS} FROM files
         WHERE position > 0 AND played_at IS NOT NULL
         ORDER BY played_at DESC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let files: Vec<MediaFile> = stmt.query_map([], file_from_row)?.collect::<rusqlite::Result<_>>()?;
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for f in files {
        if !seen.insert(f.title_id) {
            continue;
        }
        if let Some(t) = title(conn, f.title_id)? {
            out.push(Resume { title: t, file: f });
        }
    }
    Ok(out)
}

pub fn set_rating(conn: &Connection, id: i64, rating: i64) -> rusqlite::Result<()> {
    conn.execute("UPDATE titles SET my_rating = ?1 WHERE id = ?2", params![rating.clamp(-1, 2), id])?;
    Ok(())
}

pub fn set_favourite(conn: &Connection, id: i64, favourite: bool) -> rusqlite::Result<()> {
    conn.execute("UPDATE titles SET favourite = ?1 WHERE id = ?2", params![favourite as i64, id])?;
    Ok(())
}

pub fn set_watched(conn: &Connection, file_id: i64, watched: bool) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE files SET watched = ?1, position = 0, played_at = ?2 WHERE id = ?3",
        params![watched as i64, now(), file_id],
    )?;
    Ok(())
}

/// What the Plex sync needs to know about a local file.
pub struct SyncFile {
    pub id: i64,
    pub path: String,
    pub size: i64,
    pub position: f64,
    pub watched: bool,
    pub played_at: i64,
    pub plex_key: Option<String>,
}

fn sync_file_from_row(r: &rusqlite::Row) -> rusqlite::Result<SyncFile> {
    Ok(SyncFile {
        id: r.get(0)?,
        path: r.get(1)?,
        size: r.get(2)?,
        position: r.get(3)?,
        watched: r.get::<_, i64>(4)? != 0,
        played_at: r.get::<_, Option<i64>>(5)?.unwrap_or(0),
        plex_key: r.get(6)?,
    })
}

const SYNC_COLUMNS: &str = "id, path, size, position, watched, played_at, plex_key";

pub fn sync_files(conn: &Connection) -> rusqlite::Result<Vec<SyncFile>> {
    let mut stmt = conn.prepare(&format!("SELECT {SYNC_COLUMNS} FROM files"))?;
    let rows = stmt.query_map([], sync_file_from_row)?;
    rows.collect()
}

pub fn sync_file(conn: &Connection, id: i64) -> rusqlite::Result<Option<SyncFile>> {
    conn.query_row(&format!("SELECT {SYNC_COLUMNS} FROM files WHERE id = ?1"), [id], sync_file_from_row)
        .optional()
}

pub fn link_plex(conn: &Connection, file_id: i64, plex_key: &str) -> rusqlite::Result<()> {
    conn.execute("UPDATE files SET plex_key = ?1 WHERE id = ?2", params![plex_key, file_id])?;
    Ok(())
}

/// Overwrites local watch state with what Plex reported.
pub fn apply_plex_state(
    conn: &Connection,
    file_id: i64,
    watched: bool,
    position: f64,
    duration: f64,
    viewed_at: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE files SET watched = ?1, position = ?2, played_at = ?3,
             duration = CASE WHEN duration > 0 THEN duration ELSE ?4 END
         WHERE id = ?5",
        params![watched as i64, position, viewed_at, duration, file_id],
    )?;
    Ok(())
}

/// Played this far, a file counts as complete; short of it, it stays in progress.
/// The last tenth of a film is mostly credits (ten minutes or more on a long one).
const COMPLETE_AT: f64 = 0.90;

/// Stores playback progress and marks the file watched once it is complete.
pub fn save_progress(conn: &Connection, file_id: i64, position: f64, duration: f64) -> rusqlite::Result<()> {
    if duration <= 0.0 {
        return Ok(());
    }
    let finished = position / duration >= COMPLETE_AT;
    conn.execute(
        "UPDATE files SET duration = ?1, position = ?2, watched = MAX(watched, ?3), played_at = ?4
         WHERE id = ?5",
        params![duration, if finished { 0.0 } else { position }, finished as i64, now(), file_id],
    )?;
    Ok(())
}

pub fn title_id_by_lookup(conn: &Connection, lookup: &str) -> rusqlite::Result<Option<i64>> {
    conn.query_row("SELECT id FROM titles WHERE lookup = ?1", [lookup], |r| r.get(0)).optional()
}

pub fn folder_for_kind(conn: &Connection, kind: &str) -> rusqlite::Result<Option<Folder>> {
    conn.query_row("SELECT id, path, kind FROM folders WHERE kind = ?1 ORDER BY id LIMIT 1", [kind], |r| {
        Ok(Folder { id: r.get(0)?, path: r.get(1)?, kind: r.get(2)? })
    })
    .optional()
}

pub fn folder(conn: &Connection, id: i64) -> rusqlite::Result<Option<Folder>> {
    conn.query_row("SELECT id, path, kind FROM folders WHERE id = ?1", [id], |r| {
        Ok(Folder { id: r.get(0)?, path: r.get(1)?, kind: r.get(2)? })
    })
    .optional()
}

#[derive(Clone)]
pub struct Download {
    pub key: String,
    pub name: String,
    pub kind: String,
    pub year: Option<i32>,
    pub tmdb_id: Option<i64>,
    pub link: String,
    pub label: String,
    pub size_text: String,
    pub staging: String,
    pub folder_id: i64,
    /// The title this download is for; several downloads can share one.
    pub title_key: String,
    /// The release's own name, to tell queued downloads of one title apart.
    pub release: String,
}

const DOWNLOAD_COLUMNS: &str = "key, name, kind, year, tmdb_id, link, label, size_text, staging, folder_id, COALESCE(title_key, key), release";

fn download_from_row(r: &rusqlite::Row) -> rusqlite::Result<Download> {
    Ok(Download {
        key: r.get(0)?,
        name: r.get(1)?,
        kind: r.get(2)?,
        year: r.get(3)?,
        tmdb_id: r.get(4)?,
        link: r.get(5)?,
        label: r.get(6)?,
        size_text: r.get(7)?,
        staging: r.get(8)?,
        folder_id: r.get(9)?,
        title_key: r.get(10)?,
        release: r.get(11)?,
    })
}

/// `status` is 'downloading' for one that starts now, 'queued' for one that waits its turn.
pub fn insert_download(conn: &Connection, d: &Download, status: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO downloads
            (key, name, kind, year, tmdb_id, link, label, size_text, status, staging, folder_id, started_at, title_key, release)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![d.key, d.name, d.kind, d.year, d.tmdb_id, d.link, d.label, d.size_text, status, d.staging, d.folder_id, now(), d.title_key, d.release],
    )?;
    Ok(())
}

/// Changes the status of an unfinished download; false if it had none of the `from` statuses.
pub fn move_download(conn: &Connection, key: &str, from: &[&str], to: &str) -> rusqlite::Result<bool> {
    let allowed = from.iter().map(|status| format!("'{status}'")).collect::<Vec<_>>().join(", ");
    let changed = conn.execute(&format!("UPDATE downloads SET status = ?1 WHERE key = ?2 AND status IN ({allowed})"), params![to, key])?;
    Ok(changed > 0)
}

/// Puts an unfinished download ahead of every other one in the order they start.
pub fn put_download_first(conn: &Connection, key: &str) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE downloads SET started_at = (SELECT MIN(started_at) FROM downloads WHERE status != 'done') - 1 WHERE key = ?1 AND status != 'done'",
        [key],
    )?;
    Ok(())
}

/// Moves a waiting download into the running set, with the folder it will download into.
pub fn begin_queued(conn: &Connection, key: &str, staging: &str) -> rusqlite::Result<()> {
    conn.execute("UPDATE downloads SET status = 'downloading', staging = ?1 WHERE key = ?2 AND status = 'queued'", params![staging, key])?;
    Ok(())
}

/// Where a download that was never dragged sorts: after every one that was.
const UNSORTED: f64 = 1e12;

/// Every download's place in the list, lowest first, by key.
pub fn download_places(conn: &Connection) -> rusqlite::Result<std::collections::HashMap<String, f64>> {
    let mut statement = conn.prepare("SELECT key, ROW_NUMBER() OVER (ORDER BY COALESCE(sort, ?1), started_at, rowid) FROM downloads")?;
    let rows = statement.query_map([UNSORTED], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as f64)))?;
    rows.collect()
}

/// Puts the downloads in the order given; any not named keep their order after those.
pub fn reorder_downloads(conn: &Connection, keys: &[String]) -> rusqlite::Result<()> {
    conn.execute("UPDATE downloads SET sort = ?1 + rowid WHERE sort IS NOT NULL", [keys.len() as f64])?;
    for (place, key) in keys.iter().enumerate() {
        conn.execute("UPDATE downloads SET sort = ?1 WHERE key = ?2", params![place as f64, key])?;
    }
    Ok(())
}

pub fn downloads_with_status(conn: &Connection, status: &str) -> rusqlite::Result<Vec<Download>> {
    let sql = format!("SELECT {DOWNLOAD_COLUMNS} FROM downloads WHERE status = ?1 ORDER BY COALESCE(sort, {UNSORTED}), started_at, rowid");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([status], download_from_row)?;
    rows.collect()
}

/// Downloads that stopped with an error, each with what went wrong.
pub fn failed_downloads(conn: &Connection) -> rusqlite::Result<Vec<(Download, String)>> {
    let sql = format!("SELECT {DOWNLOAD_COLUMNS}, COALESCE(error, '') FROM downloads WHERE status = 'failed' ORDER BY started_at, rowid");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |r| Ok((download_from_row(r)?, r.get(12)?)))?;
    rows.collect()
}

/// Puts a failed download back in the queue; false if there was none to retry.
pub fn retry_download(conn: &Connection, key: &str) -> rusqlite::Result<bool> {
    let changed = conn.execute("UPDATE downloads SET status = 'downloading', error = NULL WHERE key = ?1 AND status = 'failed'", [key])?;
    Ok(changed > 0)
}

pub fn finish_download(conn: &Connection, key: &str, lookup: Option<&str>) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE downloads SET status = 'done', lookup = ?1, finished_at = ?2, error = NULL WHERE key = ?3",
        params![lookup, now(), key],
    )?;
    Ok(())
}

pub fn fail_download(conn: &Connection, key: &str, error: &str) -> rusqlite::Result<()> {
    conn.execute("UPDATE downloads SET status = 'failed', error = ?1 WHERE key = ?2", params![error, key])?;
    Ok(())
}

/// Forgets an unfinished download. Finished ones are kept: their record is
/// what marks the title as just downloaded and gets its staging folder cleaned.
pub fn delete_download(conn: &Connection, key: &str) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM downloads WHERE key = ?1 AND status != 'done'", [key])?;
    Ok(())
}

/// Forgets where a finished download was staged once its folder is cleaned up.
pub fn clear_staging(conn: &Connection, key: &str) -> rusqlite::Result<()> {
    conn.execute("UPDATE downloads SET staging = '' WHERE key = ?1", [key])?;
    Ok(())
}

/// A title to fetch by itself once a good release exists; for a series, its new episodes.
#[derive(Serialize, serde::Deserialize, Clone)]
pub struct Wanted {
    pub key: String,
    pub kind: String,
    pub tmdb_id: i64,
    pub name: String,
    pub year: Option<i32>,
    pub anime: bool,
    pub poster: Option<String>,
    /// For a series: fetch every episode there is, not only new ones.
    #[serde(default)]
    pub everything: bool,
}

/// Titles the user said they are not interested in, as (kind, TMDB id).
pub fn hidden(conn: &Connection) -> rusqlite::Result<std::collections::HashSet<(String, i64)>> {
    let mut statement = conn.prepare("SELECT kind, tmdb_id FROM hidden")?;
    let rows = statement.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    rows.collect()
}

pub fn set_hidden(conn: &Connection, kind: &str, tmdb_id: i64, name: &str, hide: bool) -> rusqlite::Result<()> {
    if hide {
        conn.execute("INSERT OR REPLACE INTO hidden (kind, tmdb_id, name, at) VALUES (?1, ?2, ?3, ?4)", params![kind, tmdb_id, name, now()])?;
    } else {
        conn.execute("DELETE FROM hidden WHERE kind = ?1 AND tmdb_id = ?2", params![kind, tmdb_id])?;
    }
    Ok(())
}

/// A rating given to a title that is not in the library, with the genres it
/// had then so it can still shape the taste profile.
#[derive(serde::Serialize, serde::Deserialize, Clone)]
pub struct OnlineRating {
    pub kind: String,
    pub tmdb_id: i64,
    pub rating: i64,
    pub anime: bool,
    /// TMDB genre ids, in the numbering of the title's own kind.
    pub genres: Vec<i64>,
    #[serde(default)]
    pub name: String,
}

/// Ratings of titles outside the library. Any whose title has since been
/// added is first handed over to that library title, unless it has its own.
pub fn online_ratings(conn: &Connection) -> rusqlite::Result<Vec<OnlineRating>> {
    conn.execute(
        "UPDATE titles SET my_rating = (SELECT rating FROM online_ratings o WHERE o.kind = titles.kind AND o.tmdb_id = titles.tmdb_id)
         WHERE my_rating = 0 AND EXISTS (SELECT 1 FROM online_ratings o WHERE o.kind = titles.kind AND o.tmdb_id = titles.tmdb_id)",
        [],
    )?;
    conn.execute("DELETE FROM online_ratings WHERE EXISTS (SELECT 1 FROM titles t WHERE t.kind = online_ratings.kind AND t.tmdb_id = online_ratings.tmdb_id)", [])?;
    let mut statement = conn.prepare("SELECT kind, tmdb_id, rating, anime, genres, name FROM online_ratings")?;
    let rows = statement.query_map([], |r| {
        let genres: String = r.get(4)?;
        Ok(OnlineRating { kind: r.get(0)?, tmdb_id: r.get(1)?, rating: r.get(2)?, anime: r.get::<_, i64>(3)? != 0, genres: genres.split(',').filter_map(|id| id.parse().ok()).collect(), name: r.get(5)? })
    })?;
    rows.collect()
}

/// The titles the catalogue says go with this one ("kind:id" each, closest
/// first), if they were looked up since `newest`.
pub fn similar_cached(conn: &Connection, kind: &str, tmdb_id: i64, newest: i64) -> rusqlite::Result<Option<Vec<String>>> {
    conn.query_row("SELECT items FROM similar_cache WHERE kind = ?1 AND tmdb_id = ?2 AND at >= ?3", params![kind, tmdb_id, newest], |r| r.get::<_, String>(0))
        .optional()
        .map(|found| found.map(|items| items.split(',').filter(|item| !item.is_empty()).map(str::to_string).collect()))
}

pub fn set_similar(conn: &Connection, kind: &str, tmdb_id: i64, items: &[String]) -> rusqlite::Result<()> {
    conn.execute("INSERT OR REPLACE INTO similar_cache (kind, tmdb_id, items, at) VALUES (?1, ?2, ?3, ?4)", params![kind, tmdb_id, items.join(","), now()])?;
    Ok(())
}

/// Titles outside the library that the viewer wants to watch, oldest first,
/// each as the catalogue entry it was added from. One whose title has since
/// been added to the library is first moved onto that library title's list.
pub fn watchlist(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    conn.execute("UPDATE titles SET favourite = 1 WHERE EXISTS (SELECT 1 FROM watchlist w WHERE w.kind = titles.kind AND w.tmdb_id = titles.tmdb_id)", [])?;
    conn.execute("DELETE FROM watchlist WHERE EXISTS (SELECT 1 FROM titles t WHERE t.kind = watchlist.kind AND t.tmdb_id = watchlist.tmdb_id)", [])?;
    let mut statement = conn.prepare("SELECT found FROM watchlist ORDER BY at, rowid")?;
    let rows = statement.query_map([], |r| r.get(0))?;
    rows.collect()
}

pub fn on_watchlist(conn: &Connection, kind: &str, tmdb_id: i64) -> rusqlite::Result<bool> {
    conn.query_row("SELECT COUNT(*) FROM watchlist WHERE kind = ?1 AND tmdb_id = ?2", params![kind, tmdb_id], |r| Ok(r.get::<_, i64>(0)? > 0))
}

pub fn set_watchlist(conn: &Connection, kind: &str, tmdb_id: i64, found: &str, on: bool) -> rusqlite::Result<()> {
    if on {
        conn.execute("INSERT OR IGNORE INTO watchlist (kind, tmdb_id, found, at) VALUES (?1, ?2, ?3, ?4)", params![kind, tmdb_id, found, now()])?;
    } else {
        conn.execute("DELETE FROM watchlist WHERE kind = ?1 AND tmdb_id = ?2", params![kind, tmdb_id])?;
    }
    Ok(())
}

/// Adds a rating from a backup, leaving alone a title that is already rated here.
pub fn keep_online_rating(conn: &Connection, rated: &OnlineRating) -> rusqlite::Result<()> {
    let genres = rated.genres.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    conn.execute(
        "INSERT OR IGNORE INTO online_ratings (kind, tmdb_id, rating, anime, genres, name, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![rated.kind, rated.tmdb_id, rated.rating.clamp(-1, 2), rated.anime as i64, genres, rated.name, now()],
    )?;
    Ok(())
}

/// Sets, or with 0 clears, the rating of a title outside the library.
pub fn set_online_rating(conn: &Connection, rated: &OnlineRating, name: &str) -> rusqlite::Result<()> {
    if rated.rating == 0 {
        conn.execute("DELETE FROM online_ratings WHERE kind = ?1 AND tmdb_id = ?2", params![rated.kind, rated.tmdb_id])?;
        return Ok(());
    }
    let genres = rated.genres.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    conn.execute(
        "INSERT OR REPLACE INTO online_ratings (kind, tmdb_id, rating, anime, genres, name, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![rated.kind, rated.tmdb_id, rated.rating.clamp(-1, 2), rated.anime as i64, genres, name, now()],
    )?;
    Ok(())
}

pub fn clear_hidden(conn: &Connection) -> rusqlite::Result<usize> {
    conn.execute("DELETE FROM hidden", [])
}

pub fn wanted(conn: &Connection) -> rusqlite::Result<Vec<Wanted>> {
    let mut statement = conn.prepare("SELECT key, kind, tmdb_id, name, year, anime, poster, everything FROM wanted ORDER BY added_at")?;
    let rows = statement.query_map([], |r| {
        Ok(Wanted { key: r.get(0)?, kind: r.get(1)?, tmdb_id: r.get(2)?, name: r.get(3)?, year: r.get(4)?, anime: r.get::<_, i64>(5)? != 0, poster: r.get(6)?, everything: r.get::<_, i64>(7)? != 0 })
    })?;
    rows.collect()
}

pub fn add_wanted(conn: &Connection, w: &Wanted) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO wanted (key, kind, tmdb_id, name, year, anime, poster, added_at, everything) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![w.key, w.kind, w.tmdb_id, w.name, w.year, w.anime as i64, w.poster, now(), w.everything as i64],
    )?;
    Ok(())
}

pub fn remove_wanted(conn: &Connection, key: &str) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM wanted WHERE key = ?1", [key])?;
    conn.execute("DELETE FROM auto_fetched WHERE key = ?1", [key])?;
    Ok(())
}

/// Records that something was fetched automatically; false when it already had been.
pub fn note_auto_fetched(conn: &Connection, key: &str, season: i64, episode: i64) -> rusqlite::Result<bool> {
    Ok(conn.execute("INSERT OR IGNORE INTO auto_fetched (key, season, episode, at) VALUES (?1, ?2, ?3, ?4)", params![key, season, episode, now()])? > 0)
}

pub fn was_auto_fetched(conn: &Connection, key: &str, season: i64, episode: i64) -> rusqlite::Result<bool> {
    conn.query_row("SELECT COUNT(*) FROM auto_fetched WHERE key = ?1 AND season = ?2 AND episode = ?3", params![key, season, episode], |r| Ok(r.get::<_, i64>(0)? > 0))
}

/// One file's watch state, for a backup.
#[derive(Serialize, serde::Deserialize)]
pub struct WatchState {
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub watched: bool,
    pub position: f64,
    pub duration: f64,
}

pub fn watch_states(conn: &Connection, title_id: i64) -> rusqlite::Result<Vec<WatchState>> {
    let mut statement = conn.prepare("SELECT season, episode, watched, position, duration FROM files WHERE title_id = ?1 AND (watched = 1 OR position > 0)")?;
    let rows = statement.query_map([title_id], |r| Ok(WatchState { season: r.get(0)?, episode: r.get(1)?, watched: r.get::<_, i64>(2)? != 0, position: r.get(3)?, duration: r.get(4)? }))?;
    rows.collect()
}

/// Puts a backed-up watch state onto the matching file of a title; false when the library has no such file.
pub fn restore_watch_state(conn: &Connection, title_id: i64, state: &WatchState) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        "UPDATE files SET watched = MAX(watched, ?1), position = CASE WHEN ?1 = 1 THEN 0 ELSE MAX(position, ?2) END,
                duration = CASE WHEN duration > 0 THEN duration ELSE ?3 END, played_at = COALESCE(played_at, ?4)
         WHERE title_id = ?5 AND season IS ?6 AND episode IS ?7",
        params![state.watched as i64, state.position, state.duration, now(), title_id, state.season, state.episode],
    )?;
    Ok(changed > 0)
}
