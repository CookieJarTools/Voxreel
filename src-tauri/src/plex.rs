//! Talks to a Plex Media Server so watch state stays the same in both apps.

use serde_json::Value;

const LIBRARY_IDENTIFIER: &str = "com.plexapp.plugins.library";
const EPISODE_TYPE: &str = "4";
const MOVIE_TYPE: &str = "1";

pub struct Section {
    pub key: String,
    pub kind: String,
    pub locations: Vec<String>,
}

pub struct Part {
    pub path: String,
    pub size: i64,
}

pub struct Item {
    pub key: String,
    pub parts: Vec<Part>,
    pub view_count: i64,
    pub offset: f64,
    pub duration: f64,
    pub viewed_at: i64,
}

pub struct Plex {
    client: reqwest::Client,
    base: String,
    token: String,
}

fn list<'a>(value: &'a Value, field: &str) -> &'a [Value] {
    value.get(field).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

/// Plex reports ids and counters as either numbers or strings depending on version.
fn number(value: &Value, field: &str) -> i64 {
    match value.get(field) {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(Value::String(s)) => s.parse().unwrap_or(0),
        _ => 0,
    }
}

fn string(value: &Value, field: &str) -> String {
    match value.get(field) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

impl Plex {
    pub fn new(base: &str, token: &str) -> Self {
        Self {
            client: reqwest::Client::new(),
            base: base.trim().trim_end_matches('/').to_string(),
            token: token.trim().to_string(),
        }
    }

    /// The token travels in a header, never in the URL, so it stays out of logs.
    fn request(&self, path: &str, query: &[(&str, &str)]) -> reqwest::RequestBuilder {
        self.client
            .get(format!("{}{path}", self.base))
            .query(query)
            .header("X-Plex-Token", &self.token)
            .header("Accept", "application/json")
            .timeout(std::time::Duration::from_secs(20))
    }

    async fn json(&self, path: &str, query: &[(&str, &str)]) -> anyhow::Result<Value> {
        let response = self.request(path, query).send().await?.error_for_status()?;
        Ok(response.json().await?)
    }

    async fn send(&self, path: &str, query: &[(&str, &str)]) -> anyhow::Result<()> {
        self.request(path, query).send().await?.error_for_status()?;
        Ok(())
    }

    pub async fn sections(&self) -> anyhow::Result<Vec<Section>> {
        let body = self.json("/library/sections", &[]).await?;
        let sections = list(&body["MediaContainer"], "Directory")
            .iter()
            .filter_map(|dir| {
                let kind = match dir["type"].as_str()? {
                    "movie" => "movie",
                    "show" => "show",
                    _ => return None,
                };
                Some(Section {
                    key: string(dir, "key"),
                    kind: kind.to_string(),
                    locations: list(dir, "Location").iter().map(|l| string(l, "path")).collect(),
                })
            })
            .collect();
        Ok(sections)
    }

    pub async fn items(&self, section: &Section) -> anyhow::Result<Vec<Item>> {
        let item_type = if section.kind == "show" { EPISODE_TYPE } else { MOVIE_TYPE };
        let path = format!("/library/sections/{}/all", section.key);
        let body = self.json(&path, &[("type", item_type)]).await?;
        let items = list(&body["MediaContainer"], "Metadata")
            .iter()
            .map(|meta| Item {
                key: string(meta, "ratingKey"),
                parts: list(meta, "Media")
                    .iter()
                    .flat_map(|media| list(media, "Part"))
                    .map(|part| Part { path: string(part, "file"), size: number(part, "size") })
                    .collect(),
                view_count: number(meta, "viewCount"),
                offset: number(meta, "viewOffset") as f64 / 1000.0,
                duration: number(meta, "duration") as f64 / 1000.0,
                viewed_at: number(meta, "lastViewedAt"),
            })
            .collect();
        Ok(items)
    }

    pub async fn mark(&self, key: &str, watched: bool) -> anyhow::Result<()> {
        let path = if watched { "/:/scrobble" } else { "/:/unscrobble" };
        self.send(path, &[("key", key), ("identifier", LIBRARY_IDENTIFIER)]).await
    }

    pub async fn progress(&self, key: &str, seconds: f64) -> anyhow::Result<()> {
        let time = ((seconds * 1000.0) as i64).to_string();
        let query = [("key", key), ("identifier", LIBRARY_IDENTIFIER), ("time", time.as_str()), ("state", "stopped")];
        self.send("/:/progress", &query).await
    }
}
