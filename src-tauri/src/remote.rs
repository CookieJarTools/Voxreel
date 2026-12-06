//! An optional small website for watching the library on a phone or tablet on
//! the same home network. Off unless switched on in Settings, and every page
//! needs the PIN shown there. Files are sent as they are: nothing is
//! converted, so a device plays only what its browser can decode.

use crate::remote_online as online;
use crate::remote_stream as stream_out;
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
const FORM_LIMIT: usize = 8 * 1024;
/// A phone that gave the PIN once is remembered for this long, counted from its last visit.
const REMEMBERED: u64 = 365 * 24 * 60 * 60;
const CHUNK: usize = 256 * 1024;
pub(crate) const IMAGE_BASE: &str = "https://image.tmdb.org/t/p/w342";
const HTML: &str = "text/html; charset=utf-8";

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
    stream_out::clean(&app.state::<AppState>().data_dir);
    tauri::async_runtime::spawn(async {
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            stream_out::tend();
        }
    });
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
    method: String,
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
    let raw = head;
    let split = raw.windows(4).position(|window| window == b"\r\n\r\n")? + 4;
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_string();
    if method != "GET" && method != "POST" {
        return None;
    }
    let target = first.next()?;
    let (path, query_text) = target.split_once('?').unwrap_or((target, ""));
    let pairs = |text: &str| -> Vec<(String, String)> { text.split('&').filter_map(|pair| pair.split_once('=')).map(|(key, value)| (decode(key), decode(value))).collect() };
    let mut query: HashMap<String, String> = pairs(query_text).into_iter().collect();
    let headers: HashMap<String, String> = lines.filter_map(|line| line.split_once(':')).map(|(name, value)| (name.trim().to_lowercase(), value.trim().to_string())).collect();
    if method == "POST" {
        // A small form: whatever followed the headers, plus the rest up to its stated length.
        let length = headers.get("content-length").and_then(|length| length.parse::<usize>().ok()).filter(|length| *length <= FORM_LIMIT)?;
        let mut form = raw[split..].to_vec();
        while form.len() < length {
            let read = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut buffer)).await.ok()?.ok()?;
            if read == 0 {
                return None;
            }
            form.extend_from_slice(&buffer[..read]);
        }
        form.truncate(length);
        query.extend(pairs(&String::from_utf8_lossy(&form)));
    }
    Some(Request { method, path: decode(path), query, headers })
}

pub(crate) fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

async fn send(stream: &mut TcpStream, status: &str, kind: &str, extra: &str, body: &[u8]) -> std::io::Result<()> {
    let head = format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n{extra}\r\n", body.len());
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body).await
}

const STYLE: &str = "\
*{box-sizing:border-box}html{-webkit-text-size-adjust:100%}\
body{margin:0;background:#0b0b0e;color:#f2f0eb;font:16px/1.45 system-ui,sans-serif;padding-bottom:calc(64px + env(safe-area-inset-bottom))}\
a{color:inherit;text-decoration:none}h1,h2,p{margin:0}\
.top{position:sticky;top:0;z-index:5;display:flex;align-items:center;gap:12px;padding:calc(10px + env(safe-area-inset-top)) calc(16px + env(safe-area-inset-right)) 10px calc(16px + env(safe-area-inset-left));background:rgba(11,11,14,.94);border-bottom:1px solid #26262c}\
.brand{font-weight:800;font-size:19px;color:#e0a030;flex:none}\
.find{flex:1;display:flex;min-width:0}\
.find input{flex:1;min-width:0;height:44px;padding:0 14px;font:inherit;color:inherit;background:#16161b;border:1px solid #3a3a42;border-radius:22px}\
.find input:focus-visible,.pin input:focus-visible{outline:2px solid #e0a030;outline-offset:1px}\
.tabs{position:fixed;left:0;right:0;bottom:0;z-index:5;display:flex;background:rgba(16,16,20,.97);border-top:1px solid #26262c;padding-bottom:env(safe-area-inset-bottom)}\
.tabs a{flex:1;min-height:56px;display:flex;flex-direction:column;align-items:center;justify-content:center;gap:3px;font-size:12px;font-weight:600;color:#9a978f}\
.tabs a[aria-current]{color:#e0a030}.tabs svg{width:22px;height:22px;fill:currentColor}\
main{padding:16px}\
h1{font-size:24px;line-height:1.2;margin-bottom:12px}\
h2{font-size:18px;display:flex;align-items:baseline;justify-content:space-between;margin:24px 0 10px}h2:first-child{margin-top:4px}\
h2 a{font-size:14px;font-weight:600;color:#e0a030;padding:8px 0 8px 12px}\
.muted{color:#9a978f}.note{color:#b9b6ae;margin:12px 0}\
.row{display:flex;gap:12px;overflow-x:auto;margin:0 -16px;padding:0 16px 4px;scroll-snap-type:x proximity;scrollbar-width:none}.row::-webkit-scrollbar{display:none}\
.row .card{flex:none;width:122px;scroll-snap-align:start}.row .wide{width:230px}\
.grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(104px,1fr));gap:14px 12px}\
.card{display:block;min-width:0}\
.art{position:relative;display:block;aspect-ratio:2/3;border-radius:8px;overflow:hidden;background:#1b1b21}.wide .art{aspect-ratio:16/9}\
.art img{width:100%;height:100%;object-fit:cover;display:block}\
.art b{position:absolute;inset:0;display:grid;place-items:center;padding:8px;text-align:center;font-size:13px;color:#9a978f}\
.bar{position:absolute;left:0;right:0;bottom:0;height:4px;background:rgba(255,255,255,.25)}.bar i{display:block;height:100%;background:#e0a030}\
.name{display:block;margin-top:6px;font-size:14px;font-weight:600;line-height:1.3;overflow:hidden;display:-webkit-box;-webkit-line-clamp:2;-webkit-box-orient:vertical}\
.sub{display:block;font-size:12px;color:#9a978f}\
.chips{display:flex;gap:8px;overflow-x:auto;margin:0 -16px 16px;padding:0 16px;scrollbar-width:none}.chips::-webkit-scrollbar{display:none}\
.chips a{flex:none;display:flex;align-items:center;min-height:44px;padding:0 16px;border-radius:22px;border:1px solid #3a3a42;font-size:14px;font-weight:600;color:#d9d6d0;white-space:nowrap}\
.chips a[aria-current]{background:#e0a030;border-color:#e0a030;color:#101014}\
.hero{position:relative;margin:-16px -16px 16px;min-height:200px;display:flex;align-items:flex-end;padding:16px;background:#16161b center/cover}\
.hero:before{content:'';position:absolute;inset:0;background:linear-gradient(180deg,rgba(11,11,14,.1),#0b0b0e)}.hero>*{position:relative}.hero h1{margin:0;font-size:28px}\
.facts{font-size:14px;color:#b9b6ae;margin-bottom:12px}\
.btn{display:flex;align-items:center;justify-content:center;gap:8px;min-height:48px;padding:0 20px;border-radius:10px;border:0;background:#e0a030;color:#101014;font:inherit;font-weight:700;margin:16px 0}\
.btn svg{width:18px;height:18px;fill:currentColor}\
ul{list-style:none;padding:0;margin:0}\
li a{display:flex;align-items:center;justify-content:space-between;gap:12px;min-height:52px;padding:8px 2px;border-bottom:1px solid #26262c}\
li small{flex:none;font-size:12px;color:#9a978f}li small.on{color:#e0a030}\
video{display:block;width:calc(100% + 32px);margin:0 -16px 12px;max-height:75vh;background:#000}\
.back{display:inline-flex;align-items:center;min-height:44px;color:#e0a030;font-weight:600}\
.pin{display:flex;gap:10px;margin-top:16px}.pin input{width:9em;height:48px;padding:0 14px;font:inherit;color:inherit;background:#16161b;border:1px solid #3a3a42;border-radius:10px}.pin .btn{margin:0}\
.tabs a{font-size:11px}\
.wait{margin:12px 0;padding:12px 14px;border-radius:10px;background:#1b1b21;border:1px solid #3a3a42;color:#f2f0eb}.wait[hidden]{display:none}\
.src,.dl{padding:14px 0;border-bottom:1px solid #26262c}.src{display:flex;align-items:center;gap:12px}.src>div{flex:1;min-width:0}\
.src strong,.dl strong{display:block}.rel{display:block;font-size:12px;color:#77746d;overflow-wrap:anywhere}\
.tag{display:inline-block;margin-left:8px;padding:2px 8px;border-radius:10px;background:#e0a030;color:#101014;font-size:11px;font-weight:700;vertical-align:middle}\
.warn{display:block;margin-top:4px;font-size:13px;color:#f0a090}\
.btn.small{min-height:44px;padding:0 14px;margin:0;font-size:14px;flex:none}.btn.quiet{background:#26262c;color:#f2f0eb}\
.wide-bar{position:static;display:block;height:6px;border-radius:3px;overflow:hidden;margin:8px 0 6px}\
.acts{display:flex;flex-wrap:wrap;gap:8px;margin-top:10px}.acts form{margin:0}\
.subs{display:flex;align-items:center;gap:10px;margin:4px 0 8px;font-size:14px;color:#b9b6ae}.subs select{flex:1;min-width:0;max-width:340px;height:44px;padding:0 10px;font:inherit;color:#f2f0eb;background:#16161b;border:1px solid #3a3a42;border-radius:10px}\
video::cue{font-size:1.1em;background:rgba(0,0,0,.6)}\
.pin label{align-self:center}.pin{flex-wrap:wrap;align-items:center;margin-bottom:8px}\
@media(min-width:700px){body{padding-bottom:0}.tabs{position:static;border:0;background:none;padding:0;order:2;flex:none}.tabs a{flex:none;flex-direction:row;min-height:44px;padding:0 14px;font-size:15px;gap:8px}.tabs svg{display:none}.top{flex-wrap:wrap}.find{order:3;max-width:320px;margin-left:auto}main{padding:24px;max-width:1200px;margin:0 auto}.hero{margin:-24px -24px 20px;min-height:300px;padding:24px}.grid{grid-template-columns:repeat(auto-fill,minmax(140px,1fr))}.row .card{width:150px}.row .wide{width:280px}.row,.chips{margin-left:0;margin-right:0;padding-left:0;padding-right:0}video{width:100%;margin:0 0 12px}}\
.backnav{display:none;flex:none;width:36px;height:36px;margin:0 -6px 0 -8px;border-radius:50%;place-items:center;color:#f2f0eb}.backnav svg{width:22px;height:22px;fill:currentColor}\
html{background:#0b0b0e}body{-webkit-tap-highlight-color:transparent;overscroll-behavior-y:none}\
@media(display-mode:standalone){.backnav{display:grid}.top,.tabs{-webkit-user-select:none;user-select:none}a,button{-webkit-touch-callout:none}}\
@media(prefers-reduced-motion:no-preference){html{scroll-behavior:smooth}}";

/// The picture and description a phone uses when the page is added to its
/// home screen. Neither says anything about the library, so both are served
/// without the PIN: the phone fetches them outside the signed-in page.
const PHONE_ICON: &[u8] = include_bytes!("../icons/phone.png");
const MANIFEST: &str = r##"{"name":"Voxreel","short_name":"Voxreel","start_url":"/","scope":"/","display":"standalone","orientation":"any","background_color":"#0b0b0e","theme_color":"#0b0b0e","icons":[{"src":"/icon.png","sizes":"512x512","type":"image/png","purpose":"any"}]}"##;

const TABS: [(&str, &str, &str, &str); 6] = [
    ("home", "/", "Home", "M12 3 3 11h2v9h5v-6h4v6h5v-9h2z"),
    ("films", "/films", "Films", "M4 4h16v16H4zM6 6v2h2V6zm10 0v2h2V6zM6 11v2h2v-2zm10 0v2h2v-2zM6 16v2h2v-2zm10 0v2h2v-2zM10 6v12h4V6z"),
    ("shows", "/shows", "Shows", "M3 5h18v12H3zm2 2v8h14V7zm3 12h8v2H8z"),
    ("anime", "/anime", "Anime", "M12 2l2.6 6.3 6.8.5-5.2 4.4 1.6 6.6L12 16.3 6.2 19.8l1.6-6.6L2.6 8.8l6.8-.5z"),
    ("discover", "/discover", "Discover", "M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20zm0 2a8 8 0 1 1 0 16 8 8 0 0 1 0-16zm4 4-5.5 2.5L8 16l5.5-2.5z"),
    ("downloads", "/downloads", "Downloads", "M11 4h2v8.2l3.3-3.3 1.4 1.4L12 16l-5.7-5.7 1.4-1.4 3.3 3.3zM5 18h14v2H5z"),
];

/// A whole page. `active` names the tab to mark; pages before the PIN is
/// given pass `None` and get no navigation at all.
pub(crate) fn page(title: &str, active: Option<&str>, search: &str, body: &str) -> Vec<u8> {
    let chrome = match active {
        None => "<header class=\"top\"><span class=\"brand\">Voxreel</span></header>".to_string(),
        Some(active) => {
            let tabs: String = TABS
                .iter()
                .map(|(key, link, label, icon)| {
                    let current = if *key == active { " aria-current=\"page\"" } else { "" };
                    format!("<a href=\"{link}\"{current}><svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><path d=\"{icon}\"/></svg>{label}</a>")
                })
                .collect();
            format!(
                "<header class=\"top\"><a class=\"backnav\" href=\"/\" onclick=\"history.back();return false\" aria-label=\"Back\"><svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><path d=\"M15.4 5.4 14 4l-8 8 8 8 1.4-1.4L8.8 12z\"/></svg></a><a class=\"brand\" href=\"/\">Voxreel</a><form class=\"find\" action=\"/search\" role=\"search\"><input type=\"search\" name=\"q\" value=\"{}\" placeholder=\"Search your library\" aria-label=\"Search your library\" autocomplete=\"off\" enterkeyhint=\"search\"></form><nav class=\"tabs\" aria-label=\"Sections\">{tabs}</nav></header>",
                escape(search)
            )
        }
    };
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1,viewport-fit=cover\"><meta name=\"mobile-web-app-capable\" content=\"yes\"><meta name=\"apple-mobile-web-app-capable\" content=\"yes\"><meta name=\"apple-mobile-web-app-title\" content=\"Voxreel\"><meta name=\"apple-mobile-web-app-status-bar-style\" content=\"black-translucent\"><meta name=\"theme-color\" content=\"#0b0b0e\"><link rel=\"manifest\" href=\"/manifest.webmanifest\"><link rel=\"apple-touch-icon\" href=\"/icon.png\"><link rel=\"icon\" href=\"/icon.png\"><title>{} · Voxreel</title><style>{STYLE}</style></head><body>{chrome}<main>{body}</main></body></html>",
        escape(title)
    )
    .into_bytes()
}

pub(crate) fn art(path: Option<&str>, name: &str, progress: Option<f64>) -> String {
    let picture = match path {
        Some(path) => format!("<img loading=\"lazy\" alt=\"\" src=\"{IMAGE_BASE}{}\">", escape(path)),
        None => format!("<b>{}</b>", escape(name)),
    };
    let bar = progress.map(|done| format!("<span class=\"bar\"><i style=\"width:{:.0}%\"></i></span>", (done * 100.0).clamp(2.0, 100.0))).unwrap_or_default();
    format!("<span class=\"art\">{picture}{bar}</span>")
}

fn card(title: &db::Title) -> String {
    let left = title.file_count - title.watched_count;
    let sub = match (title.kind.as_str(), title.year) {
        ("show", _) if left > 0 && title.watched_count > 0 => format!("{left} left to watch"),
        (_, Some(year)) => year.to_string(),
        _ => String::new(),
    };
    format!("<a class=\"card\" href=\"/t/{}\">{}<span class=\"name\">{}</span><span class=\"sub\">{sub}</span></a>", title.id, art(title.poster.as_deref(), &title.name, None), escape(&title.name))
}

fn episode_label(file: &db::MediaFile) -> String {
    match (file.season, file.episode) {
        (Some(season), Some(episode)) => format!("S{season} · E{episode}"),
        _ => String::new(),
    }
}

fn resume_card(resume: &db::Resume) -> String {
    let done = if resume.file.duration > 0.0 { resume.file.position / resume.file.duration } else { 0.0 };
    let picture = resume.title.backdrop.as_deref().or(resume.title.poster.as_deref());
    format!(
        "<a class=\"card wide\" href=\"/v/{}\">{}<span class=\"name\">{}</span><span class=\"sub\">{}</span></a>",
        resume.file.id,
        art(picture, &resume.title.name, Some(done)),
        escape(&resume.title.name),
        episode_label(&resume.file)
    )
}

pub(crate) fn shelf(heading: &str, more: Option<&str>, cards: String) -> String {
    if cards.is_empty() {
        return String::new();
    }
    let link = more.map(|link| format!("<a href=\"{link}\">See all</a>")).unwrap_or_default();
    format!("<h2>{heading}{link}</h2><div class=\"row\">{cards}</div>")
}

fn grid(titles: &[&db::Title], empty: &str) -> String {
    if titles.is_empty() {
        return format!("<p class=\"note\">{empty}</p>");
    }
    format!("<div class=\"grid\">{}</div>", titles.iter().map(|title| card(title)).collect::<String>())
}

/// For an address: keeps letters, digits and a few safe marks, escapes the rest.
pub(crate) fn encode(text: &str) -> String {
    text.bytes().map(|byte| if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) { (byte as char).to_string() } else { format!("%{byte:02X}") }).collect()
}

/// One section of the library, with its categories along the top.
fn section(titles: &[db::Title], key: &str, heading: &str, chosen: Option<&str>) -> Vec<u8> {
    let inside: Vec<&db::Title> = titles
        .iter()
        .filter(|title| match key {
            "films" => title.kind == "movie",
            "shows" => title.kind == "show",
            _ => title.anime,
        })
        .collect();
    let mut genres: Vec<&str> = inside.iter().flat_map(|title| title.genres.iter().map(String::as_str)).collect();
    genres.sort_unstable();
    genres.dedup();
    let chosen = chosen.filter(|genre| genres.contains(genre));
    let chip = |label: &str, link: String, on: bool| format!("<a href=\"{link}\"{}>{}</a>", if on { " aria-current=\"true\"" } else { "" }, escape(label));
    let chips: String = std::iter::once(chip("All", format!("/{key}"), chosen.is_none()))
        .chain(genres.iter().map(|genre| chip(genre, format!("/{key}?g={}", encode(genre)), chosen == Some(*genre))))
        .collect();
    let shown: Vec<&db::Title> = inside.into_iter().filter(|title| chosen.is_none_or(|genre| title.genres.iter().any(|own| own == genre))).collect();
    let chips = if genres.is_empty() { String::new() } else { format!("<nav class=\"chips\" aria-label=\"Categories\">{chips}</nav>") };
    let body = format!("<h1>{heading}</h1>{chips}{}", grid(&shown, &format!("No {} in your library yet.", heading.to_lowercase())));
    page(heading, Some(key), "", &body)
}

fn home(app: &AppHandle, titles: &[db::Title]) -> Vec<u8> {
    if titles.is_empty() {
        return page("Home", Some("home"), "", "<p class=\"note\">The library is empty. Add films and shows in Voxreel on the computer.</p>");
    }
    let resumes = with_db(app, db::continue_watching).unwrap_or_default();
    let unfinished: String = resumes.iter().filter(|resume| !resume.file.watched).take(12).map(resume_card).collect();
    let mut recent: Vec<&db::Title> = titles.iter().collect();
    recent.sort_by_key(|title| std::cmp::Reverse(title.added_at));
    let cards = |keep: &dyn Fn(&db::Title) -> bool| titles.iter().filter(|title| keep(title)).take(20).map(card).collect::<String>();
    let body = [
        shelf("Continue watching", None, unfinished),
        shelf("Recently added", None, recent.iter().take(12).map(|title| card(title)).collect()),
        shelf("Want to watch", None, cards(&|title| title.favourite) + &crate::remote_online::wanted_cards(app)),
        shelf("Films", Some("/films"), cards(&|title| title.kind == "movie")),
        shelf("Shows", Some("/shows"), cards(&|title| title.kind == "show")),
        shelf("Anime", Some("/anime"), cards(&|title| title.anime)),
    ]
    .concat();
    page("Home", Some("home"), "", &body)
}

fn search(titles: &[db::Title], query: &str, online: &str) -> Vec<u8> {
    let wanted = query.trim().to_lowercase();
    let body = if wanted.is_empty() {
        "<h1>Search</h1><p class=\"note\">Type a title in the box above.</p>".to_string()
    } else {
        let mut found: Vec<&db::Title> = titles.iter().filter(|title| title.name.to_lowercase().contains(&wanted)).collect();
        // Names that start with what was typed come first.
        found.sort_by_key(|title| !title.name.to_lowercase().starts_with(&wanted));
        format!("<h1>Results for “{}”</h1>{}", escape(query.trim()), if found.is_empty() && !online.is_empty() { "<p class=\"note\">Nothing in your library matches that.</p>".to_string() } else { grid(&found, "Nothing matches that, in your library or online. Check the spelling.") } + online)
    };
    page("Search", Some(""), query, &body)
}

const PLAY_ICON: &str = "<svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><path d=\"M7 4v16l13-8z\"/></svg>";

fn title_page(title: &db::Title, files: &[db::MediaFile]) -> Vec<u8> {
    let backdrop = title.backdrop.as_deref().or(title.poster.as_deref()).map(|path| format!(" style=\"background-image:url({IMAGE_BASE}{})\"", escape(path))).unwrap_or_default();
    let mut facts: Vec<String> = title.year.map(|year| year.to_string()).into_iter().collect();
    if title.kind == "show" {
        facts.push(format!("{} of {} watched", title.watched_count, title.file_count));
    }
    facts.extend(title.genres.iter().take(3).map(|genre| escape(genre)));
    // What to play next: the one in progress, else the first not yet watched.
    let next = files.iter().find(|file| !file.watched && file.position > 0.0).or_else(|| files.iter().find(|file| !file.watched)).or(files.first());
    let play = next
        .map(|file| {
            let verb = if file.position > 0.0 && !file.watched { "Resume" } else { "Play" };
            let which = episode_label(file);
            format!("<a class=\"btn\" href=\"/v/{}\">{PLAY_ICON}{verb}{}</a>", file.id, if which.is_empty() { String::new() } else { format!(" {which}") })
        })
        .unwrap_or_else(|| "<p class=\"note\">No files for this title are in the library.</p>".to_string());
    let mut list = String::new();
    if title.kind == "show" {
        let mut season = None;
        for file in files {
            if file.season != season {
                if season.is_some() || !list.is_empty() {
                    list.push_str("</ul>");
                }
                season = file.season;
                list.push_str(&match season {
                    Some(0) => "<h2>Specials</h2><ul>".to_string(),
                    Some(number) => format!("<h2>Season {number}</h2><ul>"),
                    None => "<h2>Other</h2><ul>".to_string(),
                });
            } else if list.is_empty() {
                list.push_str("<h2>Other</h2><ul>");
            }
            let label = file.episode.map(|episode| format!("Episode {episode}")).unwrap_or_else(|| "Play".to_string());
            let state = if file.watched { "<small>Watched</small>" } else if file.position > 0.0 { "<small class=\"on\">Started</small>" } else { "" };
            list.push_str(&format!("<li><a href=\"/v/{}\">{label}{state}</a></li>", file.id));
        }
        if !list.is_empty() {
            list.push_str("</ul>");
        }
    }
    let section = match (title.kind.as_str(), title.anime) {
        (_, true) => "anime",
        ("movie", _) => "films",
        _ => "shows",
    };
    let want = format!(
        "<form method=\"post\" action=\"/want\" style=\"margin-top:12px\"><input type=\"hidden\" name=\"t\" value=\"{}\"><input type=\"hidden\" name=\"on\" value=\"{}\">{}</form>",
        title.id,
        if title.favourite { 0 } else { 1 },
        online::want_button(title.favourite)
    );
    let body = format!("<div class=\"hero\"{backdrop}><h1>{}</h1></div><p class=\"facts\">{}</p>{play}{want}<p class=\"note\">{}</p>{list}{}", escape(&title.name), facts.join(" · "), escape(&title.overview), online::get_more_link(title));
    page(&title.name, Some(section), "", &body)
}

fn content_type(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("").to_lowercase().as_str() {
        "mp4" | "m4v" => "video/mp4",
        "ts" => "video/mp2t",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "mov" => "video/quicktime",
        "avi" => "video/x-msvideo",
        _ => "application/octet-stream",
    }
}

pub(crate) fn with_db<T>(app: &AppHandle, run: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<T>) -> Option<T> {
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

fn remember(pin: &str) -> String {
    format!("Set-Cookie: voxreel={pin}; Path=/; Max-Age={REMEMBERED}; HttpOnly; SameSite=Lax\r\n")
}

async fn serve(app: &AppHandle, mut stream: TcpStream) -> std::io::Result<()> {
    let Some(request) = read_request(&mut stream).await else {
        return send(&mut stream, "400 Bad Request", "text/plain", "", b"Bad request").await;
    };
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/icon.png") | ("GET", "/apple-touch-icon.png") | ("GET", "/apple-touch-icon-precomposed.png") => {
            return send(&mut stream, "200 OK", "image/png", "", PHONE_ICON).await;
        }
        ("GET", "/manifest.webmanifest") => return send(&mut stream, "200 OK", "application/manifest+json", "", MANIFEST.as_bytes()).await,
        _ => {}
    }
    let pin = pin(app);
    let cookie_ok = request.headers.get("cookie").is_some_and(|cookie| cookie.split(';').any(|part| part.trim() == format!("voxreel={pin}")));
    if !cookie_ok {
        if request.query.get("pin").map(String::as_str) == Some(pin.as_str()) {
            // Lax, not Strict: the phone must still be recognised when the page is
            // opened from a QR code, a bookmark or a link in another app.
            let cookie = format!("{}Location: /\r\n", remember(&pin));
            return send(&mut stream, "303 See Other", "text/plain", &cookie, b"").await;
        }
        // A wrong guess waits a moment, which makes trying every PIN impractical.
        if request.query.contains_key("pin") {
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        let form = "<h1>Enter the PIN</h1><p class=\"note\">It is shown in Voxreel on the computer: press Watch on phone in the title bar.</p><form class=\"pin\" method=\"get\" action=\"/\"><input name=\"pin\" inputmode=\"numeric\" autocomplete=\"off\" aria-label=\"PIN\" autofocus><button class=\"btn\">Open library</button></form>";
        return send(&mut stream, "401 Unauthorized", HTML, "", &page("PIN", None, "", form)).await;
    }
    // A form must come from this page itself, never from another site open on the phone.
    if request.method == "POST" {
        let host = request.headers.get("host").map(String::as_str).unwrap_or("");
        let same = request.headers.get("origin").is_none_or(|origin| origin.split("://").nth(1) == Some(host));
        if !same {
            return send(&mut stream, "403 Forbidden", "text/plain", "", b"Forbidden").await;
        }
    }
    // Each visit renews the reminder, so a phone in regular use is never asked again.
    let keep = remember(&pin);
    let parts: Vec<&str> = request.path.trim_matches('/').split('/').collect();
    let online = match (request.method.as_str(), parts.first().copied().unwrap_or("")) {
        ("GET", "discover") => Some(online::discover(app).await),
        ("GET", "d") => Some(online::online_title(app, parts.get(1).copied().unwrap_or(""), parts.get(2).and_then(|id| id.parse().ok()).unwrap_or(0), request.query.get("n").map(String::as_str).unwrap_or("")).await),
        ("GET", "s") => Some(online::sources(app, &request.query).await),
        ("GET", "downloads") => Some(online::downloads_page(app, request.query.contains_key("bare"))),
        ("POST", "get") => Some(online::get(app, &request.query).await),
        ("POST", "dl") => Some(online::download_action(app, &request.query).await),
        ("POST", "hide") => Some(online::hide(app, &request.query)),
        ("POST", "want") => Some(online::want(app, &request.query).await),
        ("POST", _) => return send(&mut stream, "404 Not Found", "text/plain", "", b"Not found").await,
        _ => None,
    };
    if let Some(reply) = online {
        return send(&mut stream, reply.status, HTML, &format!("{keep}{}", reply.extra), &reply.body).await;
    }
    let id = parts.get(1).and_then(|id| id.parse::<i64>().ok());
    match (parts.first().copied().unwrap_or(""), id) {
        ("", _) => send(&mut stream, "200 OK", HTML, &keep, &home(app, &with_db(app, db::titles).unwrap_or_default())).await,
        (key @ ("films" | "shows" | "anime"), _) => {
            let heading = match key {
                "films" => "Films",
                "shows" => "Shows",
                _ => "Anime",
            };
            let titles = with_db(app, db::titles).unwrap_or_default();
            send(&mut stream, "200 OK", HTML, "", &section(&titles, key, heading, request.query.get("g").map(String::as_str))).await
        }
        ("search", _) => {
            let titles = with_db(app, db::titles).unwrap_or_default();
            let query = request.query.get("q").map(String::as_str).unwrap_or("");
            let more = online::online_results(app, query).await;
            send(&mut stream, "200 OK", HTML, "", &search(&titles, query, &more)).await
        }
        ("t", Some(id)) => {
            let Some(Some(title)) = with_db(app, |conn| db::title(conn, id)) else {
                return send(&mut stream, "404 Not Found", HTML, "", &page("Not found", Some(""), "", "<p class=\"note\">That title is not in the library.</p>")).await;
            };
            let files = with_db(app, |conn| db::files_for(conn, id)).unwrap_or_default();
            send(&mut stream, "200 OK", HTML, "", &title_page(&title, &files)).await
        }
        ("v", Some(id)) => {
            let Some(Some(file)) = with_db(app, |conn| db::file(conn, id)) else {
                return send(&mut stream, "404 Not Found", HTML, "", &page("Not found", Some(""), "", "<p class=\"note\">That file is not in the library.</p>")).await;
            };
            let title = with_db(app, |conn| db::title(conn, file.title_id)).flatten();
            let name = title.as_ref().map(|title| title.name.clone()).unwrap_or_default();
            // The episode after this one, offered when it ends.
            let following = with_db(app, |conn| db::files_for(conn, file.title_id)).unwrap_or_default().into_iter().skip_while(|other| other.id != id).nth(1);
            let next = following.as_ref().map(|next| format!("<a class=\"btn\" id=\"next\" href=\"/v/{}\">{PLAY_ICON}Next: {}</a>", next.id, episode_label(next))).unwrap_or_default();
            let which = episode_label(&file);
            // Most library files are in formats phone browsers refuse, so the phone
            // gets a converted stream where its browser can play one, and the file
            // itself otherwise (or when asked for).
            let converted = stream_out::available() && !request.query.contains_key("original");
            let other = if !stream_out::available() {
                String::new()
            } else if converted {
                format!("<a class=\"back\" href=\"/v/{id}?original=1\">Play the original file instead</a>")
            } else {
                format!("<a class=\"back\" href=\"/v/{id}\">Play the converted stream instead</a>")
            };
            let pick = if converted { stream_out::Pick::read(&request.query) } else { stream_out::Pick::default() };
            let burn = pick.burn;
            let probe_path = file.path.clone();
            let (found, voices) = if stream_out::available() {
                tauri::async_runtime::spawn_blocking(move || (stream_out::subtitles(&probe_path), stream_out::audio_tracks(&probe_path))).await.unwrap_or_default()
            } else {
                (Vec::new(), Vec::new())
            };
            // Another audio track means converting again with it, so choosing one reloads the page.
            let voice_choices: String = voices.iter().enumerate().map(|(index, label)| format!("<option value=\"{index}\"{}>{}</option>", if index as u32 == pick.audio { " selected" } else { "" }, escape(label))).collect();
            let voice_picker = if voices.len() > 1 && converted { format!("<label class=\"subs\">Audio <select id=\"audio\">{voice_choices}</select></label>") } else { String::new() };
            // Text subtitles ride along as tracks the browser draws; picture ones
            // need the video converted again with them drawn on, so they reload the page.
            let tracks: String = found.iter().filter(|subtitle| !subtitle.picture).map(|subtitle| format!("<track kind=\"subtitles\" src=\"/u/{id}/{}.vtt\" srclang=\"{}\" label=\"{}\">", subtitle.key, escape(&subtitle.language), escape(&subtitle.label))).collect();
            let choices: String = found
                .iter()
                .filter(|subtitle| converted || !subtitle.picture)
                .map(|subtitle| {
                    let number = subtitle.key.get(1..).unwrap_or("");
                    let (value, label) = if subtitle.picture { (format!("b{number}"), format!("{} · drawn on the picture", subtitle.label)) } else { (subtitle.key.clone(), subtitle.label.clone()) };
                    let chosen = if subtitle.picture && burn.map(|track| track.to_string()).as_deref() == Some(number) { " selected" } else { "" };
                    format!("<option value=\"{value}\"{chosen}>{}</option>", escape(&label))
                })
                .collect();
            let picker = if choices.is_empty() { String::new() } else { format!("<label class=\"subs\">Subtitles <select id=\"subs\"><option value=\"\">Off</option>{choices}</select></label>") };
            let burned = pick.mark();
            let asked_audio = request.query.contains_key("a");
            let burn_text = burn.map(|track| track.to_string()).unwrap_or_default();
            let body = format!(
                "<video id=\"v\" controls playsinline preload=\"metadata\">{tracks}</video><h1>{}</h1><p class=\"facts\">{which}</p>{voice_picker}{picker}<p class=\"note\" id=\"note\" role=\"status\"></p>{next}<a class=\"back\" href=\"/t/{}\">Back to {}</a><br>{other}\
                 <script>const v=document.getElementById('v'),note=document.getElementById('note'),start={:.1};let sent=0;\
                 const stream={converted}&&v.canPlayType('application/vnd.apple.mpegurl')!=='';\
                 if({converted}&&!stream)note.textContent='This browser cannot play the converted stream, so the original file is being tried. Chrome and Safari can play it.';\
                 v.src=stream?'/h/{id}/index.m3u8{burned}':'/f/{id}';\
                 const audio=document.getElementById('audio');\
                 const leave=(b,a,hash)=>{{const q=[b!==''?'b='+b:'','a='+a].filter(Boolean).join('&');const go=()=>{{location.replace('/v/{id}?'+q+(hash?'#'+hash:''))}};if(isFinite(v.duration)&&v.currentTime>0)fetch('/p/{id}?t='+v.currentTime.toFixed(1)+'&d='+v.duration.toFixed(1)).then(go,go);else go()}};\
                 if(audio){{const liked=localStorage.getItem('audio');if(!{asked_audio}&&liked){{const o=[...audio.options].find(o=>o.textContent.split(' · ')[0]===liked);if(o&&o.value!==audio.value)leave('{burn_text}',o.value,'')}}\
                 audio.addEventListener('change',()=>{{localStorage.setItem('audio',audio.selectedOptions[0].textContent.split(' · ')[0]);leave('{burn_text}',audio.value,location.hash.slice(1))}})}}\
                 const subs=document.getElementById('subs'),keys=[...v.querySelectorAll('track')].map(t=>t.getAttribute('src').split('/').pop().replace('.vtt',''));\
                 const show=k=>{{[...v.textTracks].forEach((t,i)=>{{t.mode=keys[i]===k?'showing':'disabled'}})}};\
                 if(subs){{const kept=localStorage.getItem('subtitle');if(!subs.value&&kept){{const o=[...subs.options].find(o=>o.textContent===kept&&o.value[0]!=='b');if(o){{subs.value=o.value;show(o.value)}}}}\
                 subs.addEventListener('change',()=>{{const k=subs.value;localStorage.setItem('subtitle',k?subs.selectedOptions[0].textContent:'');\
                 if(k[0]==='b'||{}){{leave(k[0]==='b'?k.slice(1):'',audio?audio.value:'0',k&&k[0]!=='b'?k:'')}}else show(k)}});\
                 if(location.hash.length>1){{subs.value=location.hash.slice(1);show(subs.value)}}}}\
                 v.addEventListener('loadedmetadata',()=>{{if(start>5&&start<v.duration-30)v.currentTime=start}});\
                 v.addEventListener('timeupdate',()=>{{if(Math.abs(v.currentTime-sent)>15&&isFinite(v.duration)){{sent=v.currentTime;fetch('/p/{id}?t='+v.currentTime.toFixed(1)+'&d='+v.duration.toFixed(1))}}}});\
                 v.addEventListener('ended',()=>{{fetch('/p/{id}?t='+v.duration.toFixed(1)+'&d='+v.duration.toFixed(1));const n=document.getElementById('next');if(n)n.scrollIntoView()}});\
                 v.addEventListener('error',()=>{{note.textContent=stream?'The converted stream stopped. Reload the page to carry on from where you were.':'This device cannot play this file as it is. Files in MP4 with H.264 video work almost everywhere; MKV, HEVC and AV1 often do not.'}});</script>",
                escape(&name),
                file.title_id,
                escape(&name),
                file.position,
                burn.is_some()
            );
            send(&mut stream, "200 OK", HTML, "", &page(&name, Some(""), "", &body)).await
        }
        ("h", Some(id)) => {
            let Some(file) = with_db(app, |conn| db::file(conn, id)).flatten() else {
                return send(&mut stream, "404 Not Found", "text/plain", "", b"Not found").await;
            };
            let data_dir = app.state::<AppState>().data_dir.clone();
            let wanted = parts.get(2).copied().unwrap_or("");
            let pick = stream_out::Pick::read(&request.query);
            if wanted == "index.m3u8" {
                let path = file.path.clone();
                let seconds = tauri::async_runtime::spawn_blocking(move || stream_out::length(&path, file.duration)).await.ok().flatten();
                return match seconds {
                    Some(seconds) => send(&mut stream, "200 OK", "application/vnd.apple.mpegurl", "", stream_out::playlist(seconds, pick).as_bytes()).await,
                    None => send(&mut stream, "404 Not Found", "text/plain", "", b"Not found").await,
                };
            }
            let piece = wanted.strip_suffix(".ts").and_then(|piece| piece.parse::<u32>().ok());
            let made = match piece {
                Some(piece) => stream_out::piece(&data_dir, id, &file.path, piece, pick).await,
                None => None,
            };
            match made {
                Some(made) => send_file(&mut stream, &made.to_string_lossy(), None).await,
                None => send(&mut stream, "404 Not Found", "text/plain", "", b"Not found").await,
            }
        }
        ("u", Some(id)) => {
            let Some(file) = with_db(app, |conn| db::file(conn, id)).flatten() else {
                return send(&mut stream, "404 Not Found", "text/plain", "", b"Not found").await;
            };
            let data_dir = app.state::<AppState>().data_dir.clone();
            let key = parts.get(2).copied().unwrap_or("").trim_end_matches(".vtt").to_string();
            // Pulling a track out of a big file means reading through it, so it runs off to the side.
            let text = tauri::async_runtime::spawn_blocking(move || stream_out::subtitle_text(&data_dir, id, &file.path, &key)).await.ok().flatten();
            match text {
                Some(text) => send(&mut stream, "200 OK", "text/vtt; charset=utf-8", "", &text).await,
                None => send(&mut stream, "404 Not Found", "text/plain", "", b"Not found").await,
            }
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
        _ => send(&mut stream, "404 Not Found", HTML, "", &page("Not found", Some(""), "", "<p class=\"note\">Nothing here.</p>")).await,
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
