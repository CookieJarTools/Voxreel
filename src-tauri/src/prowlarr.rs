//! Searches the user's own Prowlarr instance for releases. Voxreel has no
//! indexers of its own: every result comes from what the user set up there.

use serde_json::Value;
use std::time::Duration;

const MOVIE_CATEGORY: &str = "2000";
const TV_CATEGORY: &str = "5000";
const ANIME_CATEGORY: &str = "5070";
const MAX_REDIRECTS: usize = 5;

pub struct Release {
    pub title: String,
    pub size: i64,
    pub seeders: i64,
    pub indexer: String,
    pub link: String,
}

pub enum Resolved {
    Magnet(String),
    TorrentFile(Vec<u8>),
}

const SECOND_TRY_LIMIT: Duration = Duration::from_secs(20);
const PER_INDEXER_LIMIT: Duration = Duration::from_secs(10);

fn releases_in(body: &Value) -> Vec<Release> {
    body.as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter(|item| item["protocol"].as_str().unwrap_or("torrent") == "torrent")
        .filter_map(|item| {
            let link = item["magnetUrl"].as_str().or_else(|| item["downloadUrl"].as_str())?;
            Some(Release {
                title: item["title"].as_str()?.to_string(),
                size: item["size"].as_i64().unwrap_or(0),
                seeders: item["seeders"].as_i64().unwrap_or(0),
                indexer: item["indexer"].as_str().unwrap_or("").to_string(),
                link: link.to_string(),
            })
        })
        .collect()
}

async fn search_one(url: String, key: String, wanted: Vec<(String, String)>, indexer: Option<i64>, limit: Duration) -> anyhow::Result<Vec<Release>> {
    let mut wanted = wanted;
    if let Some(id) = indexer {
        wanted.push(("indexerIds".into(), id.to_string()));
    }
    let body: Value = reqwest::Client::new()
        .get(url)
        .query(&wanted)
        .header("X-Api-Key", key)
        .timeout(limit)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(releases_in(&body))
}

/// The ids of the torrent indexers the user has switched on.
async fn enabled_indexers(base: &str, key: &str) -> anyhow::Result<Vec<(i64, String)>> {
    let body: Value = reqwest::Client::new()
        .get(format!("{base}/api/v1/indexer"))
        .header("X-Api-Key", key)
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(|error| match error.is_connect() || error.is_timeout() {
            true => anyhow::anyhow!("Prowlarr is not answering at {base}. If Voxreel runs it for you it is starting up again; try once more in a few seconds."),
            false => anyhow::anyhow!(error.without_url()),
        })?
        .error_for_status()?
        .json()
        .await?;
    Ok(body
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter(|i| i["enable"].as_bool().unwrap_or(false) && i["protocol"].as_str().unwrap_or("torrent") == "torrent")
        .filter_map(|i| Some((i["id"].as_i64()?, i["name"].as_str().unwrap_or("an indexer").to_string())))
        .collect())
}

/// Asks every indexer at once and keeps whatever answers in time, so one slow
/// or broken indexer cannot hold up (or sink) the whole search.
pub async fn search(base: &str, key: &str, query: &str, kind: &str, anime: bool) -> anyhow::Result<Vec<Release>> {
    let base = base.trim().trim_end_matches('/').to_string();
    let key = key.trim().to_string();
    let mut wanted: Vec<(String, String)> = vec![("query".into(), query.into()), ("type".into(), "search".into()), ("limit".into(), "100".into())];
    wanted.push(("categories".into(), if kind == "show" { TV_CATEGORY } else { MOVIE_CATEGORY }.into()));
    // Indexers file anime series under their own category, so ask for both.
    if anime && kind == "show" {
        wanted.push(("categories".into(), ANIME_CATEGORY.into()));
    }
    let url = format!("{base}/api/v1/search");
    let indexers = enabled_indexers(&base, &key).await?;
    if indexers.is_empty() {
        return Ok(Vec::new());
    }
    let ask = |indexers: Vec<(i64, String)>, limit: Duration| {
        let (url, key, wanted) = (url.clone(), key.clone(), wanted.clone());
        async move {
            let tasks: Vec<_> = indexers
                .into_iter()
                .map(|(id, name)| (id, name, tauri::async_runtime::spawn(search_one(url.clone(), key.clone(), wanted.clone(), Some(id), limit))))
                .collect();
            let (mut releases, mut silent) = (Vec::new(), Vec::new());
            for (id, name, task) in tasks {
                match task.await {
                    Ok(Ok(found)) => releases.extend(found),
                    _ => silent.push((id, name)),
                }
            }
            (releases, silent)
        }
    };
    let (mut releases, mut silent) = ask(indexers, PER_INDEXER_LIMIT).await;
    // Nothing at all while some indexers stayed silent: give those one longer go
    // before saying there is nothing, since the silent one may hold everything.
    if releases.is_empty() && !silent.is_empty() {
        (releases, silent) = ask(silent, SECOND_TRY_LIMIT).await;
    }
    if releases.is_empty() && !silent.is_empty() {
        let names: Vec<String> = silent.into_iter().map(|(_, name)| name).collect();
        anyhow::bail!("Nothing found, but {} did not answer, so this may not be the whole picture. Try again in a moment.", names.join(" and "));
    }
    Ok(releases)
}

/// Turns a release link into something the torrent engine can add. Indexer
/// download links may redirect to a magnet link, which an HTTP client cannot
/// follow, so redirects are walked by hand.
pub async fn resolve(link: &str) -> anyhow::Result<Resolved> {
    let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build()?;
    let mut current = link.to_string();
    for _ in 0..MAX_REDIRECTS {
        if current.starts_with("magnet:") {
            return Ok(Resolved::Magnet(current));
        }
        // The address can carry the indexer manager's key, so it stays out of error text.
        let response = client.get(&current).timeout(Duration::from_secs(60)).send().await.map_err(reqwest::Error::without_url)?;
        if response.status().is_redirection() {
            let next = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .ok_or_else(|| anyhow::anyhow!("redirect without a destination"))?;
            current = next.to_string();
            continue;
        }
        let bytes = response.error_for_status()?.bytes().await?;
        return Ok(Resolved::TorrentFile(bytes.to_vec()));
    }
    anyhow::bail!("too many redirects while fetching the release")
}
