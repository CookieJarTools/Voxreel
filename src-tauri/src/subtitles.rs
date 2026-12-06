//! Finds subtitles for a library file on OpenSubtitles and saves them beside
//! the video. The user supplies their own (free) API key in Settings.

use crate::{db, AppState};
use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::{AppHandle, Manager};

const API: &str = "https://api.opensubtitles.com/api/v1";
const AGENT: &str = concat!("Voxreel v", env!("CARGO_PKG_VERSION"));
const LIMIT: Duration = Duration::from_secs(20);
const SHOWN: usize = 25;

fn text<E: std::fmt::Display>(error: E) -> String {
    error.to_string()
}

#[derive(Serialize)]
pub struct Found {
    /// The service's id for the subtitle file, used to fetch it.
    id: i64,
    language: String,
    release: String,
    downloads: i64,
    #[serde(rename = "hearingImpaired")]
    hearing_impaired: bool,
}

struct Target {
    path: String,
    kind: String,
    tmdb_id: i64,
    season: Option<i32>,
    episode: Option<i32>,
    key: String,
}

fn target(app: &AppHandle, file_id: i64) -> Result<Target, String> {
    let state = app.state::<AppState>();
    let conn = state.db.lock().map_err(text)?;
    let key = db::setting(&conn, "opensubtitles_key").map_err(text)?.unwrap_or_default();
    if key.is_empty() {
        return Err("Add your OpenSubtitles API key in Settings to look for subtitles".into());
    }
    let file = db::file(&conn, file_id).map_err(text)?.ok_or("That file is no longer in the library")?;
    let title = db::title(&conn, file.title_id).map_err(text)?.ok_or("That title is no longer in the library")?;
    let tmdb_id = title.tmdb_id.ok_or("This title is not matched with TMDB, so subtitles cannot be looked up for it")?;
    Ok(Target { path: file.path, kind: title.kind, tmdb_id, season: file.season, episode: file.episode, key })
}

/// Turns the service's error body into something worth showing.
async fn failure(response: reqwest::Response) -> String {
    let status = response.status();
    let body: Value = response.json().await.unwrap_or(Value::Null);
    let said = body["message"].as_str().or_else(|| body["errors"][0].as_str()).unwrap_or("");
    match (status.as_u16(), said.is_empty()) {
        (401 | 403, _) => format!("OpenSubtitles refused the API key{}", if said.is_empty() { String::new() } else { format!(": {said}") }),
        (406 | 429, _) => format!("OpenSubtitles says the download allowance is used up for now{}", if said.is_empty() { String::new() } else { format!(": {said}") }),
        (_, false) => format!("OpenSubtitles: {said}"),
        _ => format!("OpenSubtitles answered with an error ({status})"),
    }
}

/// Subtitles on offer for a file, most downloaded first.
#[tauri::command]
pub async fn subtitles_search(app: AppHandle, file_id: i64, language: String) -> Result<Vec<Found>, String> {
    let target = target(&app, file_id)?;
    let language = if language.trim().is_empty() { "en".to_string() } else { language.trim().to_lowercase() };
    // The service wants its parameters in alphabetical order, or it redirects.
    let mut query: Vec<(&str, String)> = match (target.kind.as_str(), target.season, target.episode) {
        ("show", Some(season), Some(episode)) => vec![
            ("episode_number", episode.to_string()),
            ("languages", language),
            ("parent_tmdb_id", target.tmdb_id.to_string()),
            ("season_number", season.to_string()),
        ],
        _ => vec![("languages", language), ("tmdb_id", target.tmdb_id.to_string())],
    };
    query.sort_by(|a, b| a.0.cmp(b.0));
    let response = reqwest::Client::new()
        .get(format!("{API}/subtitles"))
        .query(&query)
        .header("Api-Key", &target.key)
        .header("User-Agent", AGENT)
        .timeout(LIMIT)
        .send()
        .await
        .map_err(|error| format!("OpenSubtitles could not be reached: {}", error.without_url()))?;
    if !response.status().is_success() {
        return Err(failure(response).await);
    }
    let body: Value = response.json().await.map_err(text)?;
    let mut found: Vec<Found> = body["data"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter_map(|item| {
            let attributes = &item["attributes"];
            Some(Found {
                id: attributes["files"][0]["file_id"].as_i64()?,
                language: attributes["language"].as_str().unwrap_or("").to_string(),
                release: attributes["release"].as_str().or_else(|| attributes["files"][0]["file_name"].as_str()).unwrap_or("Subtitle").to_string(),
                downloads: attributes["download_count"].as_i64().unwrap_or(0),
                hearing_impaired: attributes["hearing_impaired"].as_bool().unwrap_or(false),
            })
        })
        .collect();
    found.sort_by(|a, b| b.downloads.cmp(&a.downloads));
    found.truncate(SHOWN);
    Ok(found)
}

/// Where a subtitle for a video goes so that players pick it up: "Film.en.srt" beside "Film.mkv".
pub fn beside(video: &str, language: &str) -> PathBuf {
    let video = Path::new(video);
    let stem = video.file_stem().and_then(|stem| stem.to_str()).unwrap_or("subtitle");
    let language: String = language.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(8).collect();
    video.with_file_name(format!("{stem}.{}.srt", if language.is_empty() { "en" } else { &language }))
}

/// Fetches one subtitle, saves it beside the video and, if that video is playing, switches it on.
#[tauri::command]
pub async fn subtitles_fetch(app: AppHandle, file_id: i64, subtitle_id: i64, language: String) -> Result<String, String> {
    let target = target(&app, file_id)?;
    let client = reqwest::Client::new();
    let response = client
        .post(format!("{API}/download"))
        .header("Api-Key", &target.key)
        .header("User-Agent", AGENT)
        .header("Accept", "application/json")
        .json(&serde_json::json!({ "file_id": subtitle_id, "sub_format": "srt" }))
        .timeout(LIMIT)
        .send()
        .await
        .map_err(|error| format!("OpenSubtitles could not be reached: {}", error.without_url()))?;
    if !response.status().is_success() {
        return Err(failure(response).await);
    }
    let body: Value = response.json().await.map_err(text)?;
    let link = body["link"].as_str().ok_or_else(|| body["message"].as_str().unwrap_or("OpenSubtitles gave no download link").to_string())?;
    let subtitle = client.get(link).header("User-Agent", AGENT).timeout(LIMIT).send().await.map_err(|error| text(error.without_url()))?.error_for_status().map_err(|error| text(error.without_url()))?.bytes().await.map_err(text)?;
    let path = beside(&target.path, &language);
    std::fs::write(&path, &subtitle).map_err(|error| format!("The subtitle could not be saved beside the video: {error}"))?;
    let saved = path.to_string_lossy().to_string();
    crate::player::add_subtitle(file_id, &saved);
    Ok(saved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_subtitle_after_the_video() {
        assert_eq!(beside("/films/Dune (2021)/Dune (2021).mkv", "en"), PathBuf::from("/films/Dune (2021)/Dune (2021).en.srt"));
        assert_eq!(beside("/shows/Silo/Season 01/Silo - S01E02.mp4", "pt-BR"), PathBuf::from("/shows/Silo/Season 01/Silo - S01E02.pt-BR.srt"));
        assert_eq!(beside("/a/b.mkv", "../x"), PathBuf::from("/a/b.x.srt"));
    }
}
