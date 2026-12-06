//! An optional small website for watching the library on a phone or tablet on
//! the same home network. Off unless switched on in Settings, and every page
//! needs the PIN shown there. Files are sent as they are: nothing is
//! converted, so a device plays only what its browser can decode.

use crate::{db, AppState};
use serde::Serialize;
use std::collections::HashMap;
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

pub const PORT: u16 = 8765;
const CHECK_EVERY: Duration = Duration::from_secs(3);
const HEAD_LIMIT: usize = 16 * 1024;
const CHUNK: usize = 256 * 1024;
const IMAGE_BASE: &str = "https://image.tmdb.org/t/p/w342";

fn setting(app: &AppHandle, key: &str) -> Option<String> {
    let state = app.state::<AppState>();
    let conn = state.db.lock().ok()?;
    db::setting(&conn, key).ok().flatten().filter(|value| !value.is_empty())
}

fn enabled(app: &AppHandle) -> bool {
    setting(app, "remote_enabled").as_deref() == Some("1")
}

/// The PIN every page asks for, made the first time it is needed.
fn pin(app: &AppHandle) -> String {
    if let Some(pin) = setting(app, "remote_pin") {
        return pin;
    }
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_i64(db::now());
    let pin = format!("{:06}", hasher.finish() % 1_000_000);
    let state = app.state::<AppState>();
    if let Ok(conn) = state.db.lock() {
        let _ = db::set_setting(&conn, "remote_pin", &pin);
    }
    pin
}

/// This computer's address on the home network, leaving VPN tunnels aside.
fn home_address() -> Option<String> {
    let output = std::process::Command::new("ip").args(["-4", "-o", "addr", "show", "scope", "global"]).output().ok()?;
    String::from_utf8_lossy(&output.stdout).lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        let interface = fields.nth(1)?;
        let address = fields.skip_while(|field| *field != "inet").nth(1)?.split('/').next()?.to_string();
        let tunnel = ["wg", "tun", "tap", "proton", "pvpn", "mullvad", "tailscale", "docker", "virbr", "br-"].iter().any(|prefix| interface.starts_with(prefix));
        let private = address.starts_with("192.168.") || address.starts_with("10.") || (16..32).any(|n| address.starts_with(&format!("172.{n}.")));
        (!tunnel && private).then_some(address)
    })
}

/// "http://my-pc.local:8765", when this computer announces its name on the
/// network (Avahi running), which phones and tablets can then look up.
fn named_address() -> Option<String> {
    let announced = std::process::Command::new("systemctl").args(["is-active", "--quiet", "avahi-daemon"]).status().is_ok_and(|status| status.success());
    let name = std::fs::read_to_string("/etc/hostname").ok()?.trim().to_lowercase();
    let plain = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    (announced && plain).then(|| format!("http://{name}.local:{PORT}"))
}

/// The command that opens the page's port to the home network, when this
/// computer runs a firewall that would otherwise turn phones away. Changing
/// the firewall needs the administrator password, so the user runs it.
fn firewall_command(address: &str) -> Option<String> {
    let active = |service: &str| std::process::Command::new("systemctl").args(["is-active", "--quiet", service]).status().is_ok_and(|status| status.success());
    if active("ufw") {
        // Readable on some systems only; where it is, an existing rule hides the hint.
        if std::fs::read_to_string("/etc/ufw/user.rules").is_ok_and(|rules| rules.contains(&format!("--dport {PORT} "))) {
            return None;
        }
        let ip = address.trim_start_matches("http://").split(':').next()?;
        let network = format!("{}.0/24", ip.rsplit_once('.')?.0);
        return Some(format!("sudo ufw allow from {network} to any port {PORT} proto tcp"));
    }
    if active("firewalld") {
        return Some(format!("sudo firewall-cmd --permanent --add-port={PORT}/tcp && sudo firewall-cmd --reload"));
    }
    None
}

/// A QR code of an address, as an SVG picture.
fn qr_code(address: &str) -> Option<String> {
    use qrcode::render::svg;
    let code = qrcode::QrCode::new(address.as_bytes()).ok()?;
    Some(code.render::<svg::Color>().min_dimensions(240, 240).dark_color(svg::Color("#000000")).light_color(svg::Color("#ffffff")).build())
}

#[derive(Serialize)]
pub struct Status {
    enabled: bool,
    /// The address by number, which always works on the home network.
    address: Option<String>,
    /// The address by name, easier to type, where the network supports it.
    named: Option<String>,
    pin: String,
    /// A QR code that opens the page with the PIN already filled in.
    qr: Option<String>,
    /// A command to run once if this computer's firewall blocks the page.
    firewall: Option<String>,
}

#[tauri::command]
pub fn remote_status(app: AppHandle) -> Status {
    let on = enabled(&app);
    let address = home_address().map(|ip| format!("http://{ip}:{PORT}"));
    let pin = if on { pin(&app) } else { String::new() };
    let qr = address.as_ref().filter(|_| on).and_then(|address| qr_code(&format!("{address}/?pin={pin}")));
    let firewall = address.as_deref().filter(|_| on).and_then(firewall_command);
    Status { enabled: on, named: named_address().filter(|_| on), address, pin, qr, firewall }
}

pub fn spawn(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            if !enabled(&app) {
                tokio::time::sleep(CHECK_EVERY).await;
                continue;
            }
            let Ok(listener) = TcpListener::bind(("0.0.0.0", PORT)).await else {
                tokio::time::sleep(CHECK_EVERY * 5).await;
                continue;
            };
            // Serve until it is switched off again; the listener closes when dropped.
            while enabled(&app) {
                if let Ok(Ok((stream, _))) = tokio::time::timeout(CHECK_EVERY, listener.accept()).await {
                    let app = app.clone();
                    tauri::async_runtime::spawn(async move {
                        let _ = serve(&app, stream).await;
                    });
                }
            }
        }
    });
}

struct Request {
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => match std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                Some(byte) => {
                    out.push(byte);
                    i += 2;
                }
                None => out.push(b'%'),
            },
            b'+' => out.push(b' '),
            other => out.push(other),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

async fn read_request(stream: &mut TcpStream) -> Option<Request> {
    let mut head = Vec::new();
    let mut buffer = [0u8; 2048];
    while !head.windows(4).any(|window| window == b"\r\n\r\n") {
        let read = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut buffer)).await.ok()?.ok()?;
        if read == 0 || head.len() + read > HEAD_LIMIT {
            return None;
        }
        head.extend_from_slice(&buffer[..read]);
    }
    let head = String::from_utf8_lossy(&head).to_string();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    if first.next()? != "GET" {
        return None;
    }
    let target = first.next()?;
    let (path, query_text) = target.split_once('?').unwrap_or((target, ""));
    let query = query_text.split('&').filter_map(|pair| pair.split_once('=')).map(|(key, value)| (decode(key), decode(value))).collect();
    let headers = lines.filter_map(|line| line.split_once(':')).map(|(name, value)| (name.trim().to_lowercase(), value.trim().to_string())).collect();
    Some(Request { path: decode(path), query, headers })
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

async fn send(stream: &mut TcpStream, status: &str, kind: &str, extra: &str, body: &[u8]) -> std::io::Result<()> {
    let head = format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n{extra}\r\n", body.len());
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body).await
}

const STYLE: &str = "body{margin:0;background:#0b0b0e;color:#f2f0eb;font:16px system-ui,sans-serif}a{color:inherit;text-decoration:none}header{padding:16px 20px;font-weight:700;font-size:20px;border-bottom:1px solid #26262c}header a{color:#e0a030}main{padding:20px}.grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(120px,1fr));gap:14px}.grid img,.grid .none{width:100%;aspect-ratio:2/3;object-fit:cover;border-radius:8px;background:#1b1b21;display:block}.grid span{display:block;margin-top:6px;font-size:14px}ul{list-style:none;padding:0;margin:0}li a{display:block;padding:14px 4px;border-bottom:1px solid #26262c}li small{color:#9a978f;margin-left:8px}video{width:100%;max-height:80vh;background:#000}h1{font-size:22px}p{color:#b9b6ae}input{font:inherit;padding:10px;border-radius:8px;border:1px solid #3a3a42;background:#16161b;color:inherit;width:8em}button{font:inherit;padding:10px 16px;border-radius:8px;border:0;background:#e0a030;color:#101014;font-weight:700}";

fn page(title: &str, body: &str) -> Vec<u8> {
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"mobile-web-app-capable\" content=\"yes\"><meta name=\"apple-mobile-web-app-capable\" content=\"yes\"><meta name=\"apple-mobile-web-app-title\" content=\"Voxreel\"><meta name=\"theme-color\" content=\"#0b0b0e\"><title>{} · Voxreel</title><style>{STYLE}</style></head><body><header><a href=\"/\">Voxreel</a></header><main>{body}</main></body></html>",
        escape(title)
    )
    .into_bytes()
}

fn content_type(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("").to_lowercase().as_str() {
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "mov" => "video/quicktime",
        "avi" => "video/x-msvideo",
        _ => "application/octet-stream",
    }
}

fn with_db<T>(app: &AppHandle, run: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<T>) -> Option<T> {
    let state = app.state::<AppState>();
    let conn = state.db.lock().ok()?;
    run(&conn).ok()
}

/// Reads "bytes=a-b" against a file of `size` bytes.
pub fn byte_range(header: Option<&str>, size: u64) -> Option<(u64, u64)> {
    let (from, to) = header?.strip_prefix("bytes=")?.split_once('-')?;
    let last = size.checked_sub(1)?;
    let range = match (from.trim().parse::<u64>().ok(), to.trim().parse::<u64>().ok()) {
        (Some(from), Some(to)) => (from, to.min(last)),
        (Some(from), None) => (from, last),
        (None, Some(tail)) => (size.saturating_sub(tail), last),
        (None, None) => return None,
    };
    (range.0 <= range.1).then_some(range)
}

async fn send_file(stream: &mut TcpStream, path: &str, range: Option<&str>) -> std::io::Result<()> {
    let mut file = tokio::fs::File::open(path).await?;
    let size = file.metadata().await?.len();
    let (from, to, status) = match byte_range(range, size) {
        Some((from, to)) => (from, to, "206 Partial Content"),
        None => (0, size.saturating_sub(1), "200 OK"),
    };
    let length = if size == 0 { 0 } else { to - from + 1 };
    let ranged = if status.starts_with("206") { format!("Content-Range: bytes {from}-{to}/{size}\r\n") } else { String::new() };
    let head = format!("HTTP/1.1 {status}\r\nContent-Type: {}\r\nContent-Length: {length}\r\nAccept-Ranges: bytes\r\n{ranged}Connection: close\r\n\r\n", content_type(path));
    stream.write_all(head.as_bytes()).await?;
    file.seek(std::io::SeekFrom::Start(from)).await?;
    let mut left = length;
    let mut buffer = vec![0u8; CHUNK];
    while left > 0 {
        let want = (left as usize).min(CHUNK);
        let read = file.read(&mut buffer[..want]).await?;
        if read == 0 {
            break;
        }
        stream.write_all(&buffer[..read]).await?;
        left -= read as u64;
    }
    Ok(())
}

async fn serve(app: &AppHandle, mut stream: TcpStream) -> std::io::Result<()> {
    let Some(request) = read_request(&mut stream).await else {
        return send(&mut stream, "400 Bad Request", "text/plain", "", b"Bad request").await;
    };
    let pin = pin(app);
    let cookie_ok = request.headers.get("cookie").is_some_and(|cookie| cookie.split(';').any(|part| part.trim() == format!("voxreel={pin}")));
    if !cookie_ok {
        if request.query.get("pin").map(String::as_str) == Some(pin.as_str()) {
            let cookie = format!("Set-Cookie: voxreel={pin}; Path=/; Max-Age=2592000; HttpOnly; SameSite=Strict\r\nLocation: /\r\n");
            return send(&mut stream, "303 See Other", "text/plain", &cookie, b"").await;
        }
        // A wrong guess waits a moment, which makes trying every PIN impractical.
        if request.query.contains_key("pin") {
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        let form = "<h1>Enter the PIN</h1><p>It is shown in Voxreel's Settings on the computer.</p><form method=\"get\" action=\"/\"><input name=\"pin\" inputmode=\"numeric\" autocomplete=\"off\" aria-label=\"PIN\" autofocus> <button>Open</button></form>";
        return send(&mut stream, "401 Unauthorized", "text/html; charset=utf-8", "", &page("PIN", form)).await;
    }
    let parts: Vec<&str> = request.path.trim_matches('/').split('/').collect();
    let id = parts.get(1).and_then(|id| id.parse::<i64>().ok());
    match (parts.first().copied().unwrap_or(""), id) {
        ("", _) => {
            let titles = with_db(app, db::titles).unwrap_or_default();
            let cards: String = titles
                .iter()
                .map(|title| {
                    let art = match &title.poster {
                        Some(poster) => format!("<img loading=\"lazy\" alt=\"\" src=\"{IMAGE_BASE}{}\">", escape(poster)),
                        None => "<div class=\"none\"></div>".to_string(),
                    };
                    format!("<a href=\"/t/{}\">{art}<span>{}</span></a>", title.id, escape(&title.name))
                })
                .collect();
            let body = if cards.is_empty() { "<p>The library is empty.</p>".to_string() } else { format!("<div class=\"grid\">{cards}</div>") };
            send(&mut stream, "200 OK", "text/html; charset=utf-8", "", &page("Library", &body)).await
        }
        ("t", Some(id)) => {
            let Some(Some(title)) = with_db(app, |conn| db::title(conn, id)) else {
                return send(&mut stream, "404 Not Found", "text/html; charset=utf-8", "", &page("Not found", "<p>That title is not in the library.</p>")).await;
            };
            let files = with_db(app, |conn| db::files_for(conn, id)).unwrap_or_default();
            let rows: String = files
                .iter()
                .map(|file| {
                    let label = match (file.season, file.episode) {
                        (Some(season), Some(episode)) => format!("Season {season} · Episode {episode}"),
                        _ => "Play".to_string(),
                    };
                    let state = if file.watched { "<small>Watched</small>" } else if file.position > 0.0 { "<small>Started</small>" } else { "" };
                    format!("<li><a href=\"/v/{}\">{label}{state}</a></li>", file.id)
                })
                .collect();
            let body = format!("<h1>{}</h1><p>{}</p><ul>{rows}</ul>", escape(&title.name), escape(&title.overview));
            send(&mut stream, "200 OK", "text/html; charset=utf-8", "", &page(&title.name, &body)).await
        }
        ("v", Some(id)) => {
            let Some(Some(file)) = with_db(app, |conn| db::file(conn, id)) else {
                return send(&mut stream, "404 Not Found", "text/html; charset=utf-8", "", &page("Not found", "<p>That file is not in the library.</p>")).await;
            };
            let name = with_db(app, |conn| db::title(conn, file.title_id)).flatten().map(|title| title.name).unwrap_or_default();
            let body = format!(
                "<h1>{}</h1><video id=\"v\" controls playsinline preload=\"metadata\" src=\"/f/{id}\"></video><p id=\"note\"></p><p><a href=\"/t/{}\">Back to the title</a></p>\
                 <script>const v=document.getElementById('v'),start={:.1};let sent=0;\
                 v.addEventListener('loadedmetadata',()=>{{if(start>5&&start<v.duration-30)v.currentTime=start}});\
                 v.addEventListener('timeupdate',()=>{{if(Math.abs(v.currentTime-sent)>15&&v.duration){{sent=v.currentTime;fetch('/p/{id}?t='+v.currentTime.toFixed(1)+'&d='+v.duration.toFixed(1))}}}});\
                 v.addEventListener('error',()=>{{document.getElementById('note').textContent='This device cannot play this file as it is. Files in MP4 with H.264 video work almost everywhere; MKV and HEVC often do not.'}});</script>",
                escape(&name),
                file.title_id,
                file.position
            );
            send(&mut stream, "200 OK", "text/html; charset=utf-8", "", &page(&name, &body)).await
        }
        ("f", Some(id)) => match with_db(app, |conn| db::file(conn, id)).flatten() {
            Some(file) => send_file(&mut stream, &file.path, request.headers.get("range").map(String::as_str)).await,
            None => send(&mut stream, "404 Not Found", "text/plain", "", b"Not found").await,
        },
        ("p", Some(id)) => {
            let number = |key: &str| request.query.get(key).and_then(|value| value.parse::<f64>().ok()).filter(|n| n.is_finite() && *n >= 0.0);
            if let (Some(position), Some(duration)) = (number("t"), number("d")) {
                with_db(app, |conn| db::save_progress(conn, id, position, duration));
            }
            send(&mut stream, "204 No Content", "text/plain", "", b"").await
        }
        _ => send(&mut stream, "404 Not Found", "text/html; charset=utf-8", "", &page("Not found", "<p>Nothing here.</p>")).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_byte_ranges() {
        assert_eq!(byte_range(Some("bytes=0-99"), 1000), Some((0, 99)));
        assert_eq!(byte_range(Some("bytes=500-"), 1000), Some((500, 999)));
        assert_eq!(byte_range(Some("bytes=-100"), 1000), Some((900, 999)));
        assert_eq!(byte_range(Some("bytes=0-5000"), 1000), Some((0, 999)));
        assert_eq!(byte_range(Some("bytes=2000-"), 1000), None);
        assert_eq!(byte_range(None, 1000), None);
    }

    #[test]
    fn decodes_addresses() {
        assert_eq!(decode("a%20b+c"), "a b c");
        assert_eq!(decode("100%"), "100%");
        assert_eq!(decode("%zz"), "%zz");
    }
}
