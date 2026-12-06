//! Finds a Prowlarr on this computer, or installs one for the user: the
//! official release is downloaded into the app's own folder, checked against
//! the checksum GitHub publishes for it, and run in the background while the
//! app is open. Nothing here needs administrator rights.
use crate::{db, AppState};
use serde::Serialize;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

const RELEASES: &str = "https://api.github.com/repos/Prowlarr/Prowlarr/releases/latest";
const AGENT: &str = "voxreel";
const DEFAULT_PORT: u16 = 9696;
const START_WAIT: Duration = Duration::from_secs(90);

#[derive(Serialize, Clone)]
pub struct Status {
    /// Voxreel already has an address and key saved.
    configured: bool,
    /// Voxreel installed its own copy.
    installed: bool,
    /// Something is answering on the saved (or default) address.
    running: bool,
    /// A Prowlarr set up outside Voxreel was found on this computer.
    found: bool,
    address: String,
}

#[derive(Serialize, Clone)]
struct Progress {
    stage: &'static str,
    percent: u32,
}

fn text<E: std::fmt::Display>(error: E) -> String {
    error.to_string()
}

fn home_of(app: &AppHandle) -> PathBuf {
    app.state::<AppState>().data_dir.join("prowlarr")
}

fn program(app: &AppHandle) -> PathBuf {
    home_of(app).join("Prowlarr").join("Prowlarr")
}

fn own_data(app: &AppHandle) -> PathBuf {
    app.state::<AppState>().data_dir.join("prowlarr-data")
}

/// Where a Prowlarr keeps its settings: ours first, then the usual places.
fn config_files(app: &AppHandle) -> Vec<PathBuf> {
    let mut places = vec![own_data(app).join("config.xml")];
    if let Some(home) = std::env::var_os("HOME") {
        places.push(PathBuf::from(home).join(".config/Prowlarr/config.xml"));
    }
    places.push(PathBuf::from("/var/lib/prowlarr/config.xml"));
    places
}

fn tag(xml: &str, name: &str) -> Option<String> {
    let pattern = regex::Regex::new(&format!(r"<{name}>([^<]*)</{name}>")).ok()?;
    Some(pattern.captures(xml)?.get(1)?.as_str().trim().to_string()).filter(|value| !value.is_empty())
}

/// Reads the address and API key out of a Prowlarr settings file.
fn read_config(path: &Path) -> Option<(String, String)> {
    let xml = std::fs::read_to_string(path).ok()?;
    let key = tag(&xml, "ApiKey")?;
    let port = tag(&xml, "Port").and_then(|port| port.parse::<u16>().ok()).unwrap_or(DEFAULT_PORT);
    let base = tag(&xml, "UrlBase").map(|base| format!("/{}", base.trim_matches('/'))).unwrap_or_default();
    Some((format!("http://localhost:{port}{base}"), key))
}

fn saved(app: &AppHandle) -> (String, String) {
    let settings = app.state::<AppState>().db.lock().ok().and_then(|conn| db::settings(&conn).ok()).unwrap_or_default();
    (settings.get("prowlarr_url").cloned().unwrap_or_default(), settings.get("prowlarr_key").cloned().unwrap_or_default())
}

async fn answering(address: &str) -> bool {
    let request = reqwest::Client::new().get(format!("{}/ping", address.trim_end_matches('/'))).timeout(Duration::from_secs(2));
    request.send().await.is_ok()
}

pub async fn status(app: &AppHandle) -> Status {
    let (url, key) = saved(app);
    let found = config_files(app).iter().skip(1).any(|path| read_config(path).is_some());
    let address = if url.is_empty() { format!("http://localhost:{DEFAULT_PORT}") } else { url.clone() };
    Status { configured: !url.is_empty() && !key.is_empty(), installed: program(app).is_file(), running: answering(&address).await, found, address }
}

/// Saves the address and key of whichever Prowlarr is on this computer.
pub fn adopt(app: &AppHandle) -> Result<bool, String> {
    let Some((url, key)) = config_files(app).iter().find_map(|path| read_config(path)) else {
        return Ok(false);
    };
    let state = app.state::<AppState>();
    let conn = state.db.lock().map_err(text)?;
    db::set_setting(&conn, "prowlarr_url", &url).map_err(text)?;
    db::set_setting(&conn, "prowlarr_key", &key).map_err(text)?;
    Ok(true)
}

/// How often Prowlarr is started again in one session before giving up.
const MAX_STARTS: usize = 8;

/// Starts Voxreel's own Prowlarr if it is installed and not already up.
/// It is told to stop when Voxreel does, so nothing is left running.
pub async fn start(app: &AppHandle) -> Result<(), String> {
    let program = program(app);
    if !program.is_file() {
        return Ok(());
    }
    let address = read_config(&own_data(app).join("config.xml")).map(|(url, _)| url).unwrap_or_else(|| format!("http://localhost:{DEFAULT_PORT}"));
    if answering(&address).await {
        return Ok(());
    }
    let data = own_data(app);
    std::fs::create_dir_all(&data).map_err(text)?;
    static SUPERVISED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if SUPERVISED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return Ok(());
    }
    let port = address.rsplit(':').next().and_then(|rest| rest.split('/').next()).and_then(|port| port.parse::<u16>().ok()).unwrap_or(DEFAULT_PORT);
    // "Stop when the parent dies" follows the thread that started the program,
    // so it is started from a thread that lives exactly as long as it does and
    // starts it again if it stops while Voxreel is still open.
    std::thread::Builder::new()
        .name("prowlarr".into())
        .spawn(move || {
            for _ in 0..MAX_STARTS {
                if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                    break; // another copy is already serving
                }
                let mut command = Command::new(&program);
                command.arg("-nobrowser").arg(format!("-data={}", data.display())).current_dir(&data).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
                // SAFETY: prctl is async-signal-safe and touches only the new process.
                unsafe {
                    command.pre_exec(|| {
                        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                        Ok(())
                    });
                }
                match command.spawn() {
                    Ok(mut child) => {
                        let status = child.wait();
                        eprintln!("indexer: Prowlarr stopped ({status:?}); starting it again");
                    }
                    Err(error) => eprintln!("indexer: Prowlarr could not be started: {error}"),
                }
                std::thread::sleep(std::time::Duration::from_secs(3));
            }
            SUPERVISED.store(false, std::sync::atomic::Ordering::SeqCst);
        })
        .map_err(text)?;
    Ok(())
}

fn releases_address() -> String {
    if cfg!(debug_assertions) {
        if let Ok(other) = std::env::var("VOXREEL_PROWLARR_RELEASES") {
            return other;
        }
    }
    RELEASES.to_string()
}

fn wanted_asset() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "linux-core-arm64.tar.gz"
    } else {
        "linux-core-x64.tar.gz"
    }
}

fn sha256_of(path: &Path) -> Result<String, String> {
    let output = Command::new("sha256sum").arg(path).output().map_err(text)?;
    Ok(String::from_utf8_lossy(&output.stdout).split_whitespace().next().unwrap_or("").to_lowercase())
}

fn report(app: &AppHandle, stage: &'static str, percent: u32) {
    let _ = app.emit("indexer-setup", Progress { stage, percent });
}

async fn download(app: &AppHandle, address: &str, to: &Path) -> Result<(), String> {
    let mut response = reqwest::Client::new().get(address).header("User-Agent", AGENT).send().await.map_err(text)?.error_for_status().map_err(text)?;
    let total = response.content_length().unwrap_or(0);
    let mut file = std::fs::File::create(to).map_err(text)?;
    let mut done: u64 = 0;
    let mut last = 0;
    while let Some(chunk) = response.chunk().await.map_err(text)? {
        std::io::Write::write_all(&mut file, &chunk).map_err(text)?;
        done += chunk.len() as u64;
        let percent = if total > 0 { (done * 100 / total) as u32 } else { 0 };
        if percent != last {
            last = percent;
            report(app, "downloading", percent);
        }
    }
    Ok(())
}

/// Downloads, checks, unpacks and starts Prowlarr, then saves its address and key.
pub async fn install(app: &AppHandle) -> Result<Status, String> {
    report(app, "looking", 0);
    let release: serde_json::Value = reqwest::Client::new()
        .get(releases_address())
        .header("User-Agent", AGENT)
        .send()
        .await
        .map_err(text)?
        .error_for_status()
        .map_err(text)?
        .json()
        .await
        .map_err(text)?;
    let asset = release["assets"]
        .as_array()
        .and_then(|assets| assets.iter().find(|a| a["name"].as_str().is_some_and(|name| name.ends_with(wanted_asset()))))
        .ok_or("No Prowlarr download for this kind of computer was found in its latest release")?;
    let address = asset["browser_download_url"].as_str().ok_or("The release did not say where to download from")?;

    let home = home_of(app);
    std::fs::create_dir_all(&home).map_err(text)?;
    let archive = home.join("download.tar.gz");
    download(app, address, &archive).await?;

    report(app, "checking", 100);
    if let Some(expected) = asset["digest"].as_str().and_then(|digest| digest.strip_prefix("sha256:")) {
        let actual = sha256_of(&archive)?;
        if actual != expected.to_lowercase() {
            let _ = std::fs::remove_file(&archive);
            return Err("The download did not match its published checksum, so it was deleted and nothing was installed".into());
        }
    }

    report(app, "unpacking", 100);
    let _ = std::fs::remove_dir_all(home.join("Prowlarr"));
    let unpacked = Command::new("tar").arg("-xzf").arg(&archive).arg("-C").arg(&home).status().map_err(text)?;
    let _ = std::fs::remove_file(&archive);
    if !unpacked.success() || !program(app).is_file() {
        return Err("The download could not be unpacked".into());
    }

    report(app, "starting", 100);
    start(app).await?;
    let config = own_data(app).join("config.xml");
    let deadline = std::time::Instant::now() + START_WAIT;
    loop {
        if let Some((url, _)) = read_config(&config) {
            if answering(&url).await {
                break;
            }
        }
        if std::time::Instant::now() > deadline {
            return Err("Prowlarr was installed but did not start in time. Reopen Voxreel to try again.".into());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    adopt(app)?;
    Ok(status(app).await)
}

#[derive(Serialize)]
pub struct Choice {
    name: String,
    description: String,
    language: String,
    added: bool,
}

#[derive(Serialize)]
pub struct Catalogue {
    choices: Vec<Choice>,
    /// Indexers that need an account, which are set up in Prowlarr itself.
    #[serde(rename = "needAccount")]
    need_account: usize,
}

#[derive(Serialize)]
pub struct Added {
    name: String,
    ok: bool,
    error: String,
}

const FILM_CATEGORY: i64 = 2000;
const SHOW_CATEGORY: i64 = 5000;

async fn api(app: &AppHandle, method: reqwest::Method, path: &str, body: Option<&serde_json::Value>) -> Result<reqwest::Response, String> {
    let (url, key) = saved(app);
    if url.is_empty() || key.is_empty() {
        return Err("Connect Voxreel to Prowlarr first".into());
    }
    let mut request = reqwest::Client::new()
        .request(method, format!("{}/api/v1/{path}", url.trim_end_matches('/')))
        .header("X-Api-Key", key)
        // Prowlarr tries an indexer before saving it, which can take minutes on a slow site.
        .timeout(Duration::from_secs(240));
    if let Some(body) = body {
        request = request.json(body);
    }
    request.send().await.map_err(|error| format!("Prowlarr did not answer: {error}"))
}

async fn list(app: &AppHandle, path: &str) -> Result<Vec<serde_json::Value>, String> {
    let response = api(app, reqwest::Method::GET, path, None).await?.error_for_status().map_err(text)?;
    response.json().await.map_err(text)
}

/// Whether an indexer needs no account and carries films or shows.
fn open_video_indexer(entry: &serde_json::Value) -> bool {
    let carries_video = entry["capabilities"]["categories"]
        .as_array()
        .is_some_and(|categories| categories.iter().any(|c| matches!(c["id"].as_i64(), Some(FILM_CATEGORY) | Some(SHOW_CATEGORY))));
    entry["protocol"].as_str() == Some("torrent") && entry["privacy"].as_str() == Some("public") && carries_video
}

/// Everything Prowlarr can search for films and shows without an account.
/// The list is Prowlarr's own; Voxreel neither ranks nor preselects any of it.
pub async fn catalogue(app: &AppHandle) -> Result<Catalogue, String> {
    let schema = list(app, "indexer/schema").await?;
    let existing: Vec<String> = list(app, "indexer").await?.iter().filter_map(|i| i["name"].as_str().map(str::to_string)).collect();
    let mut choices: Vec<Choice> = schema
        .iter()
        .filter(|entry| open_video_indexer(entry))
        .filter_map(|entry| {
            let name = entry["name"].as_str()?.to_string();
            Some(Choice {
                added: existing.contains(&name),
                description: entry["description"].as_str().unwrap_or("").to_string(),
                language: entry["language"].as_str().unwrap_or("").to_string(),
                name,
            })
        })
        .collect();
    choices.sort_by_key(|choice| choice.name.to_lowercase());
    let need_account = schema.iter().filter(|e| e["protocol"].as_str() == Some("torrent") && e["privacy"].as_str() != Some("public")).count();
    Ok(Catalogue { choices, need_account })
}

/// Boils Prowlarr's long connection errors down to what the user can act on.
fn plain_reason(detail: &str) -> String {
    let lower = detail.to_lowercase();
    if lower.contains("forbidden") || lower.contains("cloudflare") || lower.contains("captcha") {
        "the site refused the connection (it blocks automated visitors or your network)".into()
    } else if lower.contains("dns") || lower.contains("ssl") || lower.contains("connection refused") || lower.contains("unable to connect") {
        "the site could not be reached from your internet connection".into()
    } else if detail.is_empty() {
        "Prowlarr could not reach this indexer".into()
    } else {
        detail.chars().take(160).collect()
    }
}

/// Adds the indexers the user ticked, with Prowlarr's default settings for each.
pub async fn add(app: &AppHandle, names: Vec<String>) -> Result<Vec<Added>, String> {
    let schema = list(app, "indexer/schema").await?;
    let profile = list(app, "appprofile").await.ok().and_then(|profiles| profiles.first().and_then(|p| p["id"].as_i64())).unwrap_or(1);
    let mut results = Vec::new();
    for name in names {
        let Some(mut entry) = schema.iter().find(|e| e["name"].as_str() == Some(name.as_str()) && open_video_indexer(e)).cloned() else {
            results.push(Added { name, ok: false, error: "Prowlarr no longer lists this indexer".into() });
            continue;
        };
        entry["enable"] = serde_json::Value::Bool(true);
        entry["appProfileId"] = profile.into();
        let outcome = match api(app, reqwest::Method::POST, "indexer", Some(&entry)).await {
            Ok(response) if response.status().is_success() => Added { name, ok: true, error: String::new() },
            Ok(response) => {
                // Prowlarr tries each indexer before saving it and says why if that fails.
                let detail: serde_json::Value = response.json().await.unwrap_or_default();
                let reason = detail.get(0).and_then(|first| first["errorMessage"].as_str()).or_else(|| detail["message"].as_str());
                Added { name, ok: false, error: plain_reason(reason.unwrap_or("")) }
            }
            Err(_) => Added { name, ok: false, error: "Prowlarr took too long trying to reach it".into() },
        };
        results.push(outcome);
    }
    Ok(results)
}

/// Opens Prowlarr's own page in the user's browser, where indexers are added.
pub fn open_page(app: &AppHandle) -> Result<(), String> {
    let (url, _) = saved(app);
    let address = if url.is_empty() { format!("http://localhost:{DEFAULT_PORT}") } else { url };
    Command::new("xdg-open").arg(address).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(text)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{plain_reason, read_config};

    #[test]
    fn long_connection_errors_become_short_reasons() {
        assert!(plain_reason("Unable to connect to indexer. Unexpected response status Forbidden code").contains("refused"));
        assert!(plain_reason("This is typically caused by DNS/SSL issues. Check DNS settings").contains("could not be reached"));
        assert_eq!(plain_reason("Invalid setting"), "Invalid setting");
    }

    #[test]
    fn reads_address_and_key_from_settings_file() {
        let dir = std::env::temp_dir().join(format!("voxreel-config-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("config.xml");
        std::fs::write(&file, "<Config>\n  <Port>9797</Port>\n  <UrlBase>/pro/</UrlBase>\n  <ApiKey>abc123</ApiKey>\n</Config>").unwrap();
        assert_eq!(read_config(&file), Some(("http://localhost:9797/pro".to_string(), "abc123".to_string())));
        std::fs::write(&file, "<Config><Port>9696</Port></Config>").unwrap();
        assert_eq!(read_config(&file), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
