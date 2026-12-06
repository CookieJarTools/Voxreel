//! The phone page's online half: Discover, picking a source, and the
//! download queue. Everything goes through the same code the desktop uses, so
//! the VPN guard, the queue and the filing rules apply unchanged.

use crate::remote::{art, encode, escape, page, shelf, with_db, IMAGE_BASE};
use crate::{db, downloads, release, tmdb};
use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::AppHandle;

/// What a page handler hands back: a status line, extra headers, and the body.
pub struct Reply {
    pub status: &'static str,
    pub extra: String,
    pub body: Vec<u8>,
}

fn ok(body: Vec<u8>) -> Reply {
    Reply { status: "200 OK", extra: String::new(), body }
}

fn go(to: &str) -> Reply {
    Reply { status: "303 See Other", extra: format!("Location: {to}\r\n"), body: Vec::new() }
}

fn problem(heading: &str, message: &str, back: &str) -> Reply {
    let body = format!("<h1>{}</h1><p class=\"note\">{}</p><a class=\"back\" href=\"{back}\">Go back</a>", escape(heading), escape(message));
    Reply { status: "200 OK", extra: String::new(), body: page(heading, Some(""), "", &body) }
}

/// A title that is not in the library, as a poster card.
fn online_card(found: &tmdb::Found, sub: &str) -> String {
    let sub = if sub.is_empty() { found.year.map(|year| year.to_string()).unwrap_or_default() } else { sub.to_string() };
    format!(
        "<a class=\"card\" href=\"/d/{}/{}?n={}\">{}<span class=\"name\">{}</span><span class=\"sub\">{}</span></a>",
        found.kind,
        found.tmdb_id,
        encode(&found.name),
        art(found.poster.as_deref(), &found.name, None),
        escape(&found.name),
        escape(&sub)
    )
}

/// Poster cards for the want-to-watch titles the library does not hold, each
/// opening its page of sources.
pub(crate) fn wanted_cards(app: &AppHandle) -> String {
    let listed = with_db(app, db::watchlist).unwrap_or_default();
    listed
        .iter()
        .filter_map(|found| serde_json::from_str::<serde_json::Value>(found).ok())
        .filter_map(|found| {
            let (kind, id, name) = (found["kind"].as_str()?, found["tmdb_id"].as_i64()?, found["name"].as_str()?);
            let year = found["year"].as_i64().map(|year| year.to_string()).unwrap_or_default();
            Some(format!(
                "<a class=\"card\" href=\"/d/{}/{id}?n={}\">{}<span class=\"name\">{}</span><span class=\"sub\">{}</span></a>",
                if kind == "show" { "show" } else { "movie" },
                encode(name),
                art(found["poster"].as_str(), name, None),
                escape(name),
                escape(&[year.as_str(), "not downloaded"].iter().filter(|part| !part.is_empty()).copied().collect::<Vec<_>>().join(" · "))
            ))
        })
        .collect()
}

pub async fn discover(app: &AppHandle) -> Reply {
    let fresh = crate::new_releases(app.clone()).await.unwrap_or_default();
    let charts = crate::discover(app.clone()).await.unwrap_or_default();
    let mut body = String::from("<h1>Discover</h1>");
    for row in &fresh {
        let cards: String = row
            .items
            .iter()
            .map(|item| {
                let sub = item.aired.as_ref().map(|aired| format!("S{} · E{}", aired.season, aired.episode)).unwrap_or_default();
                online_card(&item.found, &sub)
            })
            .collect();
        body.push_str(&shelf(&escape(&row.heading), None, cards));
    }
    for row in &charts {
        body.push_str(&shelf(&escape(&row.heading), None, row.items.iter().map(|item| online_card(&item.found, "")).collect()));
    }
    if fresh.is_empty() && charts.is_empty() {
        body.push_str("<p class=\"note\">Nothing to show. Discover needs a TMDB key, which is set in Voxreel's Settings on the computer.</p>");
    }
    ok(page("Discover", Some("discover"), "", &body))
}

/// Titles matching a search that the library does not have, as a grid.
pub async fn online_results(app: &AppHandle, query: &str) -> String {
    let found = crate::online_search(app.clone(), query.to_string(), String::new()).await.unwrap_or_default();
    // Without a TMDB key the search offers the typed text itself, which has no page to open here.
    let cards: String = found.iter().filter(|title| title.found.tmdb_id > 0).take(18).map(|title| online_card(&title.found, "")).collect();
    if cards.is_empty() {
        return String::new();
    }
    format!("<h2>Not in your library</h2><div class=\"grid\">{cards}</div>")
}

fn sources_link(kind: &str, id: i64, name: &str, year: Option<i32>, anime: bool, season: Option<u32>) -> String {
    let mut link = format!("/s?kind={kind}&id={id}&n={}", encode(name));
    if let Some(year) = year {
        link.push_str(&format!("&y={year}"));
    }
    if anime {
        link.push_str("&a=1");
    }
    if let Some(season) = season {
        link.push_str(&format!("&season={season}"));
    }
    link
}

/// The page of a title that is not (or not fully) in the library.
pub async fn online_title(app: &AppHandle, kind: &str, id: i64, fallback: &str) -> Reply {
    let kind = if kind == "show" { "show" } else { "movie" };
    let key = with_db(app, |conn| db::setting(conn, "tmdb_key")).flatten().unwrap_or_default();
    if key.is_empty() {
        return problem("Not available", "Looking up titles needs a TMDB key, which is set in Voxreel's Settings on the computer.", "/discover");
    }
    let client = reqwest::Client::new();
    let meta = match tmdb::by_id(&client, &key, kind, id, fallback).await {
        Ok(meta) => meta,
        Err(_) => return problem("Could not load that title", "The film and show catalogue did not answer. Check the computer's connection and try again.", "/discover"),
    };
    let anime = tmdb::is_anime(meta.genres.iter().any(|genre| genre == "Animation"), Some(meta.language.as_str()));
    let owned = with_db(app, db::titles).unwrap_or_default().into_iter().find(|title| title.kind == kind && title.tmdb_id == Some(id));
    let backdrop = meta.backdrop.as_deref().or(meta.poster.as_deref()).map(|path| format!(" style=\"background-image:url({IMAGE_BASE}{})\"", escape(path))).unwrap_or_default();
    let mut facts: Vec<String> = meta.year.map(|year| year.to_string()).into_iter().collect();
    facts.extend(meta.genres.iter().take(3).map(|genre| escape(genre)));
    let in_library = owned.as_ref().map(|title| format!("<a class=\"back\" href=\"/t/{}\">In your library: open it</a>", title.id)).unwrap_or_default();
    let actions = if kind == "movie" {
        format!("<a class=\"btn\" data-wait href=\"{}\">Find sources</a>", sources_link(kind, id, &meta.name, meta.year, anime, None))
    } else {
        let seasons = tmdb::season_count(&client, &key, id).await.ok().flatten().unwrap_or(1).max(1);
        let rows: String = (1..=seasons)
            .map(|season| format!("<li><a data-wait href=\"{}\">Season {season}<small>Find sources</small></a></li>", sources_link(kind, id, &meta.name, meta.year, anime, Some(season))))
            .collect();
        format!("<h2>Get a season</h2><ul>{rows}</ul>")
    };
    let wave = if owned.is_some() {
        String::new()
    } else {
        format!(
            "<form method=\"post\" action=\"/hide\"><input type=\"hidden\" name=\"kind\" value=\"{kind}\"><input type=\"hidden\" name=\"id\" value=\"{id}\"><input type=\"hidden\" name=\"n\" value=\"{}\"><button class=\"btn small quiet\" style=\"margin-top:20px\">Not interested</button></form>",
            escape(&meta.name)
        )
    };
    // A title already in the library is listed from its own page there.
    let want = if owned.is_some() {
        String::new()
    } else {
        let listed = with_db(app, |conn| db::on_watchlist(conn, kind, id)).unwrap_or(false);
        format!(
            "<form method=\"post\" action=\"/want\"><input type=\"hidden\" name=\"kind\" value=\"{kind}\"><input type=\"hidden\" name=\"id\" value=\"{id}\"><input type=\"hidden\" name=\"n\" value=\"{}\"><input type=\"hidden\" name=\"on\" value=\"{}\">{}</form>",
            escape(&meta.name),
            if listed { 0 } else { 1 },
            want_button(listed)
        )
    };
    let body = format!(
        "<div class=\"hero\"{backdrop}><h1>{}</h1></div><p class=\"facts\">{}</p>{in_library}<p class=\"note\">{}</p>{want}{actions}{wave}{WAIT_SCRIPT}",
        escape(&meta.name),
        facts.join(" · "),
        escape(&meta.overview)
    );
    ok(page(&meta.name, Some("discover"), "", &body))
}

/// Looking for sources can take half a minute; this says so while the next page loads.
const WAIT_SCRIPT: &str = "<p class=\"wait\" id=\"wait\" role=\"status\" hidden>Searching your indexers. This can take up to half a minute.</p>\
<script>document.querySelectorAll('[data-wait]').forEach(e=>e.addEventListener(e.tagName==='FORM'?'submit':'click',()=>{document.getElementById('wait').hidden=false}));\
addEventListener('pageshow',()=>{document.getElementById('wait').hidden=true})</script>";

/// One search's results, kept here so the links (which can carry the indexer
/// manager's key) never leave this computer: the phone only names a row.
struct Offer {
    made: Instant,
    key: String,
    name: String,
    kind: String,
    year: Option<i32>,
    tmdb_id: Option<i64>,
    sources: Vec<release::Source>,
}

static OFFERS: Mutex<Option<HashMap<String, Offer>>> = Mutex::new(None);
const OFFER_KEPT: Duration = Duration::from_secs(30 * 60);
const SOURCES_LISTED: usize = 25;

fn keep_offer(offer: Offer) -> String {
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_i64(db::now());
    let token = format!("{:016x}", hasher.finish());
    if let Ok(mut offers) = OFFERS.lock() {
        let offers = offers.get_or_insert_with(HashMap::new);
        offers.retain(|_, old| old.made.elapsed() < OFFER_KEPT);
        offers.insert(token.clone(), offer);
    }
    token
}

pub async fn sources(app: &AppHandle, query: &HashMap<String, String>) -> Reply {
    let kind = if query.get("kind").map(String::as_str) == Some("show") { "show" } else { "movie" };
    let name = query.get("n").cloned().unwrap_or_default();
    let tmdb_id = query.get("id").and_then(|id| id.parse::<i64>().ok()).filter(|id| *id > 0);
    let back = tmdb_id.map(|id| format!("/d/{kind}/{id}?n={}", encode(&name))).unwrap_or_else(|| "/discover".to_string());
    if name.trim().is_empty() {
        return problem("Nothing to look for", "That link is missing the title's name.", &back);
    }
    let year = query.get("y").and_then(|year| year.parse::<i32>().ok());
    let anime = query.contains_key("a");
    let season = query.get("season").and_then(|season| season.parse::<u32>().ok()).filter(|_| kind == "show");
    let episode = query.get("episode").and_then(|episode| episode.parse::<u32>().ok()).filter(|_| season.is_some());
    let what = match (season, episode) {
        (Some(season), Some(episode)) => format!("{name} · S{season} E{episode}"),
        (Some(season), None) => format!("{name} · Season {season}"),
        _ => name.clone(),
    };
    let found = match crate::find_sources(app.clone(), name.clone(), year, kind.to_string(), season, episode, Some(anime)).await {
        Ok(found) => found,
        Err(error) => return problem("Could not look for sources", &error, &back),
    };
    // A whole-season search should offer season packs first, but single episodes are still useful.
    let blocked = downloads::vpn_status(app).blocked;
    // The download belongs to the library's own title when there is one.
    let owned = with_db(app, db::titles).unwrap_or_default().into_iter().find(|title| title.kind == kind && tmdb_id.is_some() && title.tmdb_id == tmdb_id);
    let key = match (&owned, tmdb_id) {
        (Some(title), _) => title.id.to_string(),
        (None, Some(id)) => format!("tmdb:{kind}:{id}"),
        (None, None) => format!("search:{kind}:{}", name.to_lowercase()),
    };
    let shown: Vec<release::Source> = found.into_iter().take(SOURCES_LISTED).collect();
    let rows: String = shown
        .iter()
        .enumerate()
        .map(|(index, source)| {
            let best = if source.best { "<span class=\"tag\">Best match</span>" } else { "" };
            let warning = source.warning.as_ref().map(|warning| format!("<span class=\"warn\">{}</span>", escape(warning))).unwrap_or_default();
            let button = if blocked { String::new() } else { format!("<button class=\"btn small\" name=\"i\" value=\"{index}\">{}</button>", if source.warning.is_some() { "Download anyway" } else { "Download" }) };
            format!(
                "<li class=\"src\"><div><strong>{}</strong>{best}<span class=\"sub\">{} · {} seeders · {}</span><span class=\"rel\">{}</span>{warning}</div>{button}</li>",
                escape(&source.label),
                escape(&source.size),
                source.seeders,
                escape(&source.indexer),
                escape(&source.release_name)
            )
        })
        .collect();
    let narrow = season
        .map(|season| {
            let hidden: String = [("kind", kind.to_string()), ("id", tmdb_id.unwrap_or(0).to_string()), ("n", name.clone()), ("season", season.to_string())]
                .into_iter()
                .chain(year.map(|year| ("y", year.to_string())))
                .chain(anime.then(|| ("a", "1".to_string())))
                .map(|(field, value)| format!("<input type=\"hidden\" name=\"{field}\" value=\"{}\">", escape(&value)))
                .collect();
            format!(
                "<form class=\"pin\" action=\"/s\" data-wait>{hidden}<label class=\"sub\" for=\"ep\">Only one episode?</label><input id=\"ep\" name=\"episode\" inputmode=\"numeric\" placeholder=\"Episode number\" value=\"{}\"><button class=\"btn\">Find episode</button></form>",
                episode.map(|episode| episode.to_string()).unwrap_or_default()
            )
        })
        .unwrap_or_default();
    let notice = if blocked { "<p class=\"wait\">No VPN is connected on the computer, so nothing can be downloaded right now. Connect it there and reload this page.</p>" } else { "" };
    let list = if shown.is_empty() {
        "<p class=\"note\">No sources found. Your indexers may not carry it yet, so try again later, or try a single episode instead of a whole season.</p>".to_string()
    } else {
        let token = keep_offer(Offer { made: Instant::now(), key, name: name.clone(), kind: kind.to_string(), year, tmdb_id, sources: shown });
        format!("<form method=\"post\" action=\"/get\"><input type=\"hidden\" name=\"token\" value=\"{token}\"><ul>{rows}</ul></form>")
    };
    let body = format!("<a class=\"back\" href=\"{back}\">Back</a><h1>{}</h1>{notice}{narrow}{list}{WAIT_SCRIPT}", escape(&what));
    ok(page("Sources", Some("discover"), "", &body))
}

/// Starts the chosen release downloading, exactly as the desktop would.
pub async fn get(app: &AppHandle, form: &HashMap<String, String>) -> Reply {
    let index = form.get("i").and_then(|index| index.parse::<usize>().ok());
    let request = OFFERS.lock().ok().and_then(|offers| {
        let offer = offers.as_ref()?.get(form.get("token")?)?;
        let source = offer.sources.get(index?)?;
        Some(downloads::Request {
            key: offer.key.clone(),
            release: source.release_name.clone(),
            name: offer.name.clone(),
            kind: offer.kind.clone(),
            year: offer.year,
            tmdb_id: offer.tmdb_id,
            link: source.link.clone(),
            label: source.label.clone(),
            size: source.size.clone(),
        })
    });
    let Some(request) = request else {
        return problem("That list has expired", "Look for sources again and pick one from the fresh list.", "/discover");
    };
    match downloads::start(app, request).await {
        Ok(()) => go("/downloads"),
        Err(error) => problem("The download did not start", &error, "/downloads"),
    }
}

fn state_text(state: &str) -> &str {
    match state {
        "downloading" => "Downloading",
        "queued" => "Waiting in the queue",
        "paused" => "Paused",
        "failed" => "Failed",
        "checking files" => "Checking what is already downloaded",
        "connecting" => "Connecting",
        "finishing" => "Adding to your library",
        "waiting for vpn" => "Waiting for the VPN",
        other => other,
    }
}

fn downloads_list(app: &AppHandle) -> String {
    let list = serde_json::to_value(downloads::snapshot(app)).unwrap_or_default();
    let items = list.as_array().cloned().unwrap_or_default();
    if items.is_empty() {
        return "<p class=\"note\">Nothing is downloading. Find something in Discover, or search for a title.</p>".to_string();
    }
    items
        .iter()
        .map(|item| {
            let field = |name: &str| item.get(name).and_then(|value| value.as_str()).unwrap_or("");
            let (id, state) = (field("id"), field("state"));
            let percent = item.get("percent").and_then(|value| value.as_u64()).unwrap_or(0).min(100);
            let action = |verb: &str, label: &str, class: &str, confirm: &str| {
                let ask = if confirm.is_empty() { String::new() } else { format!(" onsubmit=\"return confirm('{confirm}')\"") };
                format!("<form method=\"post\" action=\"/dl\"{ask}><input type=\"hidden\" name=\"key\" value=\"{}\"><button class=\"btn small {class}\" name=\"action\" value=\"{verb}\">{label}</button></form>", escape(id))
            };
            let cancel = action("cancel", "Cancel download", "quiet", "Cancel this download and delete what it has fetched?");
            let buttons = match state {
                "failed" => [action("retry", "Try again", "", ""), action("cancel", "Dismiss", "quiet", "")].concat(),
                "paused" => [action("resume", "Resume", "", ""), cancel].concat(),
                "queued" => [action("first", "Start now", "", ""), action("pause", "Pause", "quiet", ""), cancel].concat(),
                "finishing" => String::new(),
                _ => [action("pause", "Pause", "quiet", ""), cancel].concat(),
            };
            let mut detail: Vec<String> = vec![state_text(state).to_string()];
            if state == "downloading" {
                detail.push(format!("{percent}%"));
                detail.push(escape(field("speed")));
            }
            if item.get("slow").and_then(|value| value.as_bool()) == Some(true) {
                detail.push("slow: few people are sharing it".to_string());
            }
            let error = if field("error").is_empty() { String::new() } else { format!("<span class=\"warn\">{}</span>", escape(field("error"))) };
            format!(
                "<li class=\"dl\"><strong>{}</strong><span class=\"sub\">{} · {}</span><span class=\"rel\">{}</span><span class=\"bar wide-bar\"><i style=\"width:{percent}%\"></i></span><span class=\"sub\">{}</span>{error}<div class=\"acts\">{buttons}</div></li>",
                escape(field("name")),
                escape(field("label")),
                escape(field("size")),
                escape(field("release")),
                detail.join(" · ")
            )
        })
        .collect()
}

pub fn downloads_page(app: &AppHandle, bare: bool) -> Reply {
    let list = downloads_list(app);
    if bare {
        return ok(list.into_bytes());
    }
    let notice = if downloads::vpn_status(app).blocked { "<p class=\"wait\">No VPN is connected on the computer, so downloads are on hold.</p>" } else { "" };
    // The list refreshes itself so progress moves without reloading the page.
    let body = format!(
        "<h1>Downloads</h1>{notice}<ul id=\"list\">{list}</ul>\
         <script>setInterval(()=>{{if(document.hidden)return;fetch('/downloads?bare=1').then(r=>r.ok?r.text():null).then(t=>{{if(t!==null)document.getElementById('list').innerHTML=t}}).catch(()=>{{}})}},4000)</script>"
    );
    ok(page("Downloads", Some("downloads"), "", &body))
}

pub async fn download_action(app: &AppHandle, form: &HashMap<String, String>) -> Reply {
    let key = form.get("key").map(String::as_str).unwrap_or("");
    let done = match form.get("action").map(String::as_str).unwrap_or("") {
        "pause" => downloads::pause(app, key).await,
        "resume" => downloads::resume(app, key).await,
        "first" => downloads::prioritise(app, key).await,
        "cancel" => downloads::cancel(app, key).await,
        "retry" => downloads::retry(app, key),
        _ => Err("That action is not known.".to_string()),
    };
    match done {
        Ok(()) => go("/downloads"),
        Err(error) => problem("That did not work", &error, "/downloads"),
    }
}

/// "Not interested" from the phone: the title leaves Discover for good.
pub fn hide(app: &AppHandle, form: &HashMap<String, String>) -> Reply {
    let kind = if form.get("kind").map(String::as_str) == Some("show") { "show" } else { "movie" };
    let Some(id) = form.get("id").and_then(|id| id.parse::<i64>().ok()).filter(|id| *id > 0) else {
        return problem("That did not work", "The title to hide was not named.", "/discover");
    };
    let name = form.get("n").cloned().unwrap_or_default();
    match crate::hide_title(tauri::Manager::state(app), kind.to_string(), id, name, true) {
        Ok(()) => go("/discover"),
        Err(error) => problem("That did not work", &error, "/discover"),
    }
}

/// The button that puts a title on the want-to-watch list or takes it off.
pub(crate) fn want_button(listed: bool) -> String {
    format!(
        "<button class=\"btn small quiet\" style=\"margin:0 0 16px\" aria-pressed=\"{listed}\">{}</button>",
        if listed { "✓ On Want to watch" } else { "+ Want to watch" }
    )
}

/// Adds a title to the want-to-watch list or takes it off: a library title by
/// its own id, any other by its catalogue id (its details are looked up again
/// so the list on the computer can show it properly).
pub async fn want(app: &AppHandle, form: &HashMap<String, String>) -> Reply {
    let on = form.get("on").map(String::as_str) == Some("1");
    if let Some(title_id) = form.get("t").and_then(|id| id.parse::<i64>().ok()) {
        let back = format!("/t/{title_id}");
        return match with_db(app, |conn| db::set_favourite(conn, title_id, on)) {
            Some(()) => go(&back),
            None => problem("That did not work", "The list could not be changed.", &back),
        };
    }
    let kind = if form.get("kind").map(String::as_str) == Some("show") { "show" } else { "movie" };
    let Some(id) = form.get("id").and_then(|id| id.parse::<i64>().ok()).filter(|id| *id > 0) else {
        return problem("That did not work", "The title was not named.", "/discover");
    };
    let name = form.get("n").cloned().unwrap_or_default();
    let back = format!("/d/{kind}/{id}?n={}", encode(&name));
    let found = if on {
        let key = with_db(app, |conn| db::setting(conn, "tmdb_key")).flatten().unwrap_or_default();
        let Ok(meta) = tmdb::by_id(&reqwest::Client::new(), &key, kind, id, &name).await else {
            return problem("That did not work", "The film and show catalogue did not answer. Check the computer's connection and try again.", &back);
        };
        let anime = tmdb::is_anime(meta.genres.iter().any(|genre| genre == "Animation"), Some(meta.language.as_str()));
        serde_json::json!({
            "key": format!("tmdb:{kind}:{id}"), "tmdb_id": id, "kind": kind, "name": meta.name, "year": meta.year, "date": null, "genres": [],
            "overview": meta.overview, "poster": meta.poster, "backdrop": meta.backdrop, "rating": meta.rating, "anime": anime,
        })
        .to_string()
    } else {
        String::new()
    };
    match with_db(app, |conn| db::set_watchlist(conn, kind, id, &found, on)) {
        Some(()) => go(&back),
        None => problem("That did not work", "The list could not be changed.", &back),
    }
}

/// A link from a library title to the page where more of it can be fetched.
pub fn get_more_link(title: &db::Title) -> String {
    let Some(id) = title.tmdb_id.filter(|id| *id > 0) else { return String::new() };
    let label = if title.kind == "show" { "Get more episodes" } else { "Find another copy" };
    format!("<a class=\"back\" href=\"/d/{}/{id}?n={}\">{label}</a>", title.kind, encode(&title.name))
}
