use serde_json::Value;

const API: &str = "https://api.themoviedb.org/3";

pub struct Meta {
    pub tmdb_id: i64,
    pub name: String,
    pub year: Option<i32>,
    pub overview: String,
    pub poster: Option<String>,
    pub backdrop: Option<String>,
    pub genres: Vec<String>,
    pub rating: f64,
    pub language: String,
}

const ANIMATION_GENRE: i64 = 16;

/// TMDB has no "anime" label; the usual reading is animation made in Japanese.
pub fn is_anime(animation: bool, language: Option<&str>) -> bool {
    animation && language == Some("ja")
}

fn found_is_anime(item: &Value) -> bool {
    let animation = item["genre_ids"].as_array().is_some_and(|ids| ids.iter().any(|id| id.as_i64() == Some(ANIMATION_GENRE)));
    is_anime(animation, item["original_language"].as_str())
}

/// TMDB issues two credential styles: a short v3 key sent as a query
/// parameter, and a long v4 token sent as a bearer header.
fn authorised(request: reqwest::RequestBuilder, key: &str) -> reqwest::RequestBuilder {
    if key.starts_with("eyJ") {
        request.bearer_auth(key)
    } else {
        request.query(&[("api_key", key)])
    }
}

/// Debug builds can point at a stand-in server, so this can be tested without a key.
fn api() -> String {
    if cfg!(debug_assertions) {
        if let Ok(other) = std::env::var("VOXREEL_TMDB_API") {
            return other;
        }
    }
    API.to_string()
}

async fn get(client: &reqwest::Client, key: &str, path: &str, query: &[(&str, String)]) -> anyhow::Result<Value> {
    // Without a limit a stalled connection (a VPN mid-switch, say) would hang the screen forever.
    let request = authorised(client.get(format!("{}{path}", api())).query(query), key).timeout(std::time::Duration::from_secs(12));
    let response = request.send().await?.error_for_status()?;
    Ok(response.json().await?)
}

fn text(value: &Value, field: &str) -> Option<String> {
    value.get(field).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string)
}

fn endpoints(kind: &str) -> (&'static str, &'static str, &'static str, &'static str) {
    match kind {
        "show" => ("tv", "first_air_date_year", "name", "first_air_date"),
        _ => ("movie", "year", "title", "release_date"),
    }
}

fn year_of(value: &Value, field: &str) -> Option<i32> {
    text(value, field).and_then(|date| date.get(..4)?.parse().ok())
}

/// Full details for a title whose TMDB id is already known.
pub async fn by_id(client: &reqwest::Client, key: &str, kind: &str, id: i64, fallback_name: &str) -> anyhow::Result<Meta> {
    let (endpoint, _, name_field, date_field) = endpoints(kind);
    let detail = get(client, key, &format!("/{endpoint}/{id}"), &[]).await?;
    let genres = detail["genres"]
        .as_array()
        .map(|list| list.iter().filter_map(|g| text(g, "name")).collect())
        .unwrap_or_default();
    Ok(Meta {
        tmdb_id: id,
        name: text(&detail, name_field).unwrap_or_else(|| fallback_name.to_string()),
        year: year_of(&detail, date_field),
        overview: text(&detail, "overview").unwrap_or_default(),
        poster: text(&detail, "poster_path"),
        backdrop: text(&detail, "backdrop_path"),
        genres,
        rating: detail["vote_average"].as_f64().unwrap_or(0.0),
        language: text(&detail, "original_language").unwrap_or_default(),
    })
}

/// Finds the best TMDB match for a title parsed from a file name.
pub async fn lookup(
    client: &reqwest::Client,
    key: &str,
    kind: &str,
    name: &str,
    year: Option<i32>,
) -> anyhow::Result<Option<Meta>> {
    let (endpoint, year_param, _, _) = endpoints(kind);
    let mut query = vec![("query", name.to_string())];
    if let Some(y) = year {
        query.push((year_param, y.to_string()));
    }
    let found = get(client, key, &format!("/search/{endpoint}"), &query).await?;
    let Some(id) = found["results"].get(0).and_then(|r| r["id"].as_i64()) else {
        return Ok(None);
    };
    let mut meta = by_id(client, key, kind, id, name).await?;
    meta.year = meta.year.or(year);
    Ok(Some(meta))
}

/// A title found by searching TMDB, which may or may not be in the library.
#[derive(serde::Serialize, Clone)]
pub struct Found {
    pub tmdb_id: i64,
    pub kind: &'static str,
    pub name: String,
    pub year: Option<i32>,
    /// The day it came out or will come out, as year-month-day.
    pub date: Option<String>,
    /// TMDB genre ids, for judging how well the title fits the viewer's taste.
    pub genres: Vec<i64>,
    pub overview: String,
    pub poster: Option<String>,
    pub backdrop: Option<String>,
    pub rating: f64,
    pub anime: bool,
}

pub async fn search(client: &reqwest::Client, key: &str, query: &str) -> anyhow::Result<Vec<Found>> {
    let body = get(client, key, "/search/multi", &[("query", query.to_string())]).await?;
    let found = body["results"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter_map(|item| {
            let (kind, name_field, date_field) = match item["media_type"].as_str()? {
                "movie" => ("movie", "title", "release_date"),
                "tv" => ("show", "name", "first_air_date"),
                _ => return None,
            };
            Some(Found {
                tmdb_id: item["id"].as_i64()?,
                kind,
                name: text(item, name_field)?,
                year: year_of(item, date_field),
                date: text(item, date_field),
                genres: item["genre_ids"].as_array().map(|ids| ids.iter().filter_map(Value::as_i64).collect()).unwrap_or_default(),
                overview: text(item, "overview").unwrap_or_default(),
                poster: text(item, "poster_path"),
                backdrop: text(item, "backdrop_path"),
                rating: item["vote_average"].as_f64().unwrap_or(0.0),
                anime: found_is_anime(item),
            })
        })
        .collect();
    Ok(found)
}

/// Titles TMDB's users tend to like alongside the given one, best first.
pub async fn recommendations(client: &reqwest::Client, key: &str, kind: &str, id: i64) -> anyhow::Result<Vec<Found>> {
    let (endpoint, _, name_field, date_field) = endpoints(kind);
    let kind = if kind == "show" { "show" } else { "movie" };
    let body = get(client, key, &format!("/{endpoint}/{id}/recommendations"), &[]).await?;
    let found = body["results"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter_map(|item| {
            Some(Found {
                tmdb_id: item["id"].as_i64()?,
                kind,
                name: text(item, name_field)?,
                year: year_of(item, date_field),
                date: text(item, date_field),
                genres: item["genre_ids"].as_array().map(|ids| ids.iter().filter_map(Value::as_i64).collect()).unwrap_or_default(),
                overview: text(item, "overview").unwrap_or_default(),
                poster: text(item, "poster_path"),
                backdrop: text(item, "backdrop_path"),
                rating: item["vote_average"].as_f64().unwrap_or(0.0),
                anime: found_is_anime(item),
            })
        })
        .collect();
    Ok(found)
}

/// The most recent episode of a series that has been broadcast.
#[derive(serde::Serialize, Clone)]
pub struct Aired {
    pub season: i64,
    pub episode: i64,
    pub name: String,
    pub air_date: String,
    /// A frame from the episode, as the catalogue's picture path.
    pub still: Option<String>,
    /// Minutes, when the catalogue knows.
    pub runtime: Option<i64>,
}

/// Someone who appears in a title.
#[derive(serde::Serialize, Clone)]
pub struct CastMember {
    pub id: i64,
    pub name: String,
    pub character: String,
    pub photo: Option<String>,
}

/// The main cast of a title, most prominent first.
pub async fn cast(client: &reqwest::Client, key: &str, kind: &str, id: i64) -> anyhow::Result<Vec<CastMember>> {
    // For a series the per-episode credits are added up, so regulars come first.
    let path = if kind == "show" { format!("/tv/{id}/aggregate_credits") } else { format!("/movie/{id}/credits") };
    let body = get(client, key, &path, &[]).await?;
    Ok(body["cast"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter_map(|person| {
            let character = text(person, "character").or_else(|| person["roles"].as_array()?.first().and_then(|role| text(role, "character"))).unwrap_or_default();
            Some(CastMember { id: person["id"].as_i64()?, name: text(person, "name")?, character, photo: text(person, "profile_path") })
        })
        .take(24)
        .collect())
}

const TALK_AND_NEWS: [i64; 2] = [10767, 10763];

/// The films and series someone has acted in, best known first.
pub async fn person_titles(client: &reqwest::Client, key: &str, id: i64) -> anyhow::Result<Vec<Found>> {
    let body = get(client, key, &format!("/person/{id}/combined_credits"), &[]).await?;
    let mut seen = std::collections::HashSet::new();
    let mut found: Vec<(f64, Found)> = body["cast"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter_map(|item| {
            let (kind, name_field, date_field) = match item["media_type"].as_str()? {
                "movie" => ("movie", "title", "release_date"),
                "tv" => ("show", "name", "first_air_date"),
                _ => return None,
            };
            // Guest spots on chat shows are not what anyone is looking for.
            if item["genre_ids"].as_array().is_some_and(|ids| ids.iter().any(|g| TALK_AND_NEWS.contains(&g.as_i64().unwrap_or(0)))) {
                return None;
            }
            let tmdb_id = item["id"].as_i64()?;
            if !seen.insert((kind, tmdb_id)) {
                return None;
            }
            let weight = item["vote_count"].as_f64().unwrap_or(0.0);
            Some((
                weight,
                Found {
                    tmdb_id,
                    kind,
                    name: text(item, name_field)?,
                    year: year_of(item, date_field),
                    date: text(item, date_field),
                    genres: item["genre_ids"].as_array().map(|ids| ids.iter().filter_map(Value::as_i64).collect()).unwrap_or_default(),
                    overview: text(item, "overview").unwrap_or_default(),
                    poster: text(item, "poster_path"),
                    backdrop: text(item, "backdrop_path"),
                    rating: item["vote_average"].as_f64().unwrap_or(0.0),
                    anime: found_is_anime(item),
                },
            ))
        })
        .collect();
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    Ok(found.into_iter().map(|(_, item)| item).take(80).collect())
}

/// The episodes TMDB lists for one season, in order.
pub async fn season_episodes(client: &reqwest::Client, key: &str, id: i64, season: i64) -> anyhow::Result<Vec<Aired>> {
    let body = get(client, key, &format!("/tv/{id}/season/{season}"), &[]).await?;
    Ok(body["episodes"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter_map(|episode| {
            Some(Aired {
                season,
                episode: episode["episode_number"].as_i64()?,
                name: text(episode, "name").unwrap_or_default(),
                air_date: text(episode, "air_date").unwrap_or_default(),
                still: text(episode, "still_path"),
                runtime: episode["runtime"].as_i64().filter(|minutes| *minutes > 0),
            })
        })
        .collect())
}

pub async fn latest_aired(client: &reqwest::Client, key: &str, id: i64) -> anyhow::Result<Option<Aired>> {
    let body = get(client, key, &format!("/tv/{id}"), &[]).await?;
    let last = &body["last_episode_to_air"];
    Ok(last["season_number"].as_i64().zip(last["episode_number"].as_i64()).filter(|(season, _)| *season > 0).map(|(season, episode)| Aired {
        season,
        episode,
        name: text(last, "name").unwrap_or_default(),
        air_date: text(last, "air_date").unwrap_or_default(),
        still: text(last, "still_path"),
        runtime: last["runtime"].as_i64().filter(|minutes| *minutes > 0),
    }))
}

/// One of TMDB's ready-made lists (trending, top rated, a discover query), all of one kind.
/// A listed title with the extra facts needed to judge whether it suits someone.
pub struct Listed {
    pub found: Found,
    pub genres: Vec<i64>,
    pub votes: i64,
    pub language: String,
}

pub async fn listing(client: &reqwest::Client, key: &str, kind: &'static str, path: &str, query: &[(&str, String)]) -> anyhow::Result<Vec<Found>> {
    Ok(listing_detailed(client, key, kind, path, query).await?.into_iter().map(|listed| listed.found).collect())
}

pub async fn listing_detailed(client: &reqwest::Client, key: &str, kind: &'static str, path: &str, query: &[(&str, String)]) -> anyhow::Result<Vec<Listed>> {
    let (_, _, name_field, date_field) = endpoints(kind);
    let body = get(client, key, path, query).await?;
    let found = body["results"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter_map(|item| {
            let found = Found {
                tmdb_id: item["id"].as_i64()?,
                kind,
                name: text(item, name_field)?,
                year: year_of(item, date_field),
                date: text(item, date_field),
                genres: item["genre_ids"].as_array().map(|ids| ids.iter().filter_map(Value::as_i64).collect()).unwrap_or_default(),
                overview: text(item, "overview").unwrap_or_default(),
                poster: text(item, "poster_path"),
                backdrop: text(item, "backdrop_path"),
                rating: item["vote_average"].as_f64().unwrap_or(0.0),
                anime: found_is_anime(item),
            };
            Some(Listed {
                found,
                genres: item["genre_ids"].as_array().map(|ids| ids.iter().filter_map(Value::as_i64).collect()).unwrap_or_default(),
                votes: item["vote_count"].as_i64().unwrap_or(0),
                language: text(item, "original_language").unwrap_or_default(),
            })
        })
        .collect();
    Ok(found)
}

/// The YouTube id of a title's trailer (or failing that a teaser), if it has one.
/// How many numbered seasons a series has (specials are not counted).
pub async fn season_count(client: &reqwest::Client, key: &str, id: i64) -> anyhow::Result<Option<u32>> {
    let body = get(client, key, &format!("/tv/{id}"), &[]).await?;
    Ok(body["number_of_seasons"].as_u64().filter(|n| *n > 0).map(|n| n as u32))
}

pub async fn trailer(client: &reqwest::Client, key: &str, kind: &str, id: i64) -> anyhow::Result<Option<String>> {
    let (endpoint, ..) = endpoints(kind);
    let body = get(client, key, &format!("/{endpoint}/{id}/videos"), &[]).await?;
    let videos: Vec<&Value> = body["results"]
        .as_array()
        .map(|list| list.iter().filter(|v| v["site"].as_str() == Some("YouTube")).collect())
        .unwrap_or_default();
    let pick = |wanted: &str| videos.iter().find(|v| v["type"].as_str() == Some(wanted)).and_then(|v| text(v, "key"));
    Ok(pick("Trailer").or_else(|| pick("Teaser")))
}

/// The films of the series a film belongs to ("The Dune Collection"), oldest first.
pub async fn collection(client: &reqwest::Client, key: &str, movie_id: i64) -> anyhow::Result<Option<(String, Vec<Found>)>> {
    let film = get(client, key, &format!("/movie/{movie_id}"), &[]).await?;
    let Some(id) = film["belongs_to_collection"]["id"].as_i64() else {
        return Ok(None);
    };
    let body = get(client, key, &format!("/collection/{id}"), &[]).await?;
    let mut parts: Vec<(String, Found)> = body["parts"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter_map(|item| {
            Some((
                text(item, "release_date").unwrap_or_else(|| "9999".into()),
                Found {
                    tmdb_id: item["id"].as_i64()?,
                    kind: "movie",
                    name: text(item, "title")?,
                    year: year_of(item, "release_date"),
                    date: text(item, "release_date"),
                    genres: item["genre_ids"].as_array().map(|ids| ids.iter().filter_map(Value::as_i64).collect()).unwrap_or_default(),
                    overview: text(item, "overview").unwrap_or_default(),
                    poster: text(item, "poster_path"),
                    backdrop: text(item, "backdrop_path"),
                    rating: item["vote_average"].as_f64().unwrap_or(0.0),
                    anime: found_is_anime(item),
                },
            ))
        })
        .collect();
    parts.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(Some((text(&body, "name").unwrap_or_default(), parts.into_iter().map(|(_, found)| found).collect())))
}

/// The next episode of a series due to be broadcast, if one is announced.
pub async fn next_airing(client: &reqwest::Client, key: &str, id: i64) -> anyhow::Result<Option<Aired>> {
    let body = get(client, key, &format!("/tv/{id}"), &[]).await?;
    let next = &body["next_episode_to_air"];
    Ok(next["season_number"].as_i64().zip(next["episode_number"].as_i64()).map(|(season, episode)| Aired {
        season,
        episode,
        name: text(next, "name").unwrap_or_default(),
        air_date: text(next, "air_date").unwrap_or_default(),
        still: text(next, "still_path"),
        runtime: next["runtime"].as_i64().filter(|minutes| *minutes > 0),
    }))
}

/// The day a film first comes out, as TMDB writes dates.
pub async fn release_date(client: &reqwest::Client, key: &str, movie_id: i64) -> anyhow::Result<Option<String>> {
    Ok(text(&get(client, key, &format!("/movie/{movie_id}"), &[]).await?, "release_date"))
}

/// The facts a title page lists about a title, straight from the catalogue.
#[derive(serde::Serialize, Clone, Default)]
pub struct Facts {
    /// "Returning Series", "Ended", "Released" and the like, in the catalogue's words.
    pub status: String,
    pub first_date: String,
    pub last_date: String,
    pub seasons: i64,
    pub episodes: i64,
    /// Minutes: a film's length, or a usual episode's.
    pub runtime: Option<i64>,
    pub genres: Vec<String>,
    pub studios: Vec<String>,
    pub networks: Vec<String>,
    pub country: String,
    pub language: String,
    pub votes: i64,
    pub next: Option<Aired>,
}

pub async fn facts(client: &reqwest::Client, key: &str, kind: &str, id: i64) -> anyhow::Result<Facts> {
    let (endpoint, _, _, date_field) = endpoints(kind);
    let body = get(client, key, &format!("/{endpoint}/{id}"), &[]).await?;
    let names = |field: &str| -> Vec<String> { body[field].as_array().map(Vec::as_slice).unwrap_or(&[]).iter().filter_map(|entry| text(entry, "name")).collect() };
    let next = &body["next_episode_to_air"];
    Ok(Facts {
        status: text(&body, "status").unwrap_or_default(),
        first_date: text(&body, date_field).unwrap_or_default(),
        last_date: text(&body, "last_air_date").unwrap_or_default(),
        seasons: body["number_of_seasons"].as_i64().unwrap_or(0),
        episodes: body["number_of_episodes"].as_i64().unwrap_or(0),
        runtime: body["runtime"].as_i64().or_else(|| body["episode_run_time"][0].as_i64()).filter(|minutes| *minutes > 0),
        genres: names("genres"),
        studios: names("production_companies"),
        networks: names("networks"),
        country: body["origin_country"][0].as_str().or_else(|| body["production_countries"][0]["iso_3166_1"].as_str()).unwrap_or_default().to_string(),
        language: text(&body, "original_language").unwrap_or_default(),
        votes: body["vote_count"].as_i64().unwrap_or(0),
        next: next["season_number"].as_i64().zip(next["episode_number"].as_i64()).map(|(season, episode)| Aired {
            season,
            episode,
            name: text(next, "name").unwrap_or_default(),
            air_date: text(next, "air_date").unwrap_or_default(),
            still: text(next, "still_path"),
            runtime: None,
        }),
    })
}
