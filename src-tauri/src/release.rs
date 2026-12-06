//! Reads quality details out of a release name and ranks releases.

use regex::Regex;
use serde::Serialize;
use std::sync::OnceLock;

const HEALTHY_SEEDERS: f64 = 150.0;
const MIN_SEEDERS_FOR_BEST: i64 = 5;
const SUSPICIOUS_PENALTY: f64 = 0.05;

#[derive(Serialize, Clone)]
pub struct Source {
    pub quality: &'static str,
    pub label: String,
    #[serde(rename = "releaseName")]
    pub release_name: String,
    pub size: String,
    pub codec: &'static str,
    pub seeders: i64,
    pub health: f64,
    pub best: bool,
    /// The release holds a whole season (or several), not single episodes.
    #[serde(rename = "fullSeason")]
    pub full_season: bool,
    /// Why this release looks untrustworthy, if it does.
    pub warning: Option<String>,
    pub indexer: String,
    pub link: String,
    /// Meets the user's quality preferences and looks trustworthy and alive:
    /// good enough to be picked without anyone looking.
    pub fits: bool,
    #[serde(skip)]
    pub score: f64,
    #[serde(skip)]
    pub pixels: u32,
    #[serde(skip)]
    pub bytes: i64,
}

/// What the user would rather have, from Settings.
#[derive(Default, Clone, Copy)]
pub struct Prefs {
    /// 2160, 1080 or 720; 0 for no preference.
    pub resolution: u32,
    /// The largest size wanted for one film or one episode; 0 for no limit.
    pub max_bytes: i64,
}

impl Prefs {
    pub fn read(settings: &std::collections::HashMap<String, String>, kind: &str, whole_season: bool) -> Self {
        let number = |key: &str| settings.get(key).and_then(|value| value.trim().parse::<f64>().ok()).filter(|n| *n > 0.0);
        let per_item = number(if kind == "show" { "max_episode_gb" } else { "max_film_gb" }).map(|gb| (gb * 1_073_741_824.0) as i64).unwrap_or(0);
        Self {
            resolution: number("prefer_resolution").map(|n| n as u32).unwrap_or(0),
            // A season pack holds many episodes, so the per-episode limit cannot be held against it.
            max_bytes: if whole_season { 0 } else { per_item },
        }
    }
}

const CAM_WARNING: &str = "Filmed in a cinema: expect poor picture and sound.";
const MIN_SEEDERS_TO_FIT: i64 = 3;

fn cinema_recording(name: &str) -> bool {
    static CAM: OnceLock<Regex> = OnceLock::new();
    pattern(&CAM, r"(?i)\b(cam|camrip|hdcam|hd-cam|ts|hdts|hd-ts|telesync|hdtc|telecine)\b").is_match(name)
}

fn pattern(cell: &'static OnceLock<Regex>, source: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(source).expect("valid pattern"))
}

fn resolution(name: &str) -> u32 {
    static R: OnceLock<Regex> = OnceLock::new();
    let lower = name.to_lowercase();
    if lower.contains("2160p") || lower.contains("4k") || lower.contains("uhd") {
        return 2160;
    }
    pattern(&R, r"(?i)\b(1080|720|576|480)[pi]\b")
        .captures(name)
        .and_then(|c| c[1].parse().ok())
        .unwrap_or(0)
}

fn origin(name: &str) -> &'static str {
    let lower = name.to_lowercase();
    let tags: [(&[&str], &str); 6] = [
        (&["remux"], "Remux"),
        (&["web-dl", "webdl", "web.dl"], "WEB-DL"),
        (&["webrip", "web-rip"], "WEBRip"),
        (&["bluray", "blu-ray", "bdrip", "brrip"], "BluRay"),
        (&["hdtv"], "HDTV"),
        (&["dvdrip", "dvd"], "DVD"),
    ];
    tags.iter().find(|(needles, _)| needles.iter().any(|n| lower.contains(n))).map(|(_, tag)| *tag).unwrap_or("")
}

fn codec(name: &str) -> &'static str {
    let lower = name.to_lowercase();
    if lower.contains("av1") {
        "AV1"
    } else if ["x265", "h265", "h.265", "hevc"].iter().any(|c| lower.contains(c)) {
        "H.265"
    } else if ["x264", "h264", "h.264", "avc"].iter().any(|c| lower.contains(c)) {
        "H.264"
    } else {
        ""
    }
}

const NOT_VIDEO_HINTS: [&str; 9] = [".exe", ".scr", ".lnk", ".bat", ".msi", ".zip", ".rar", "password", "keygen"];
const MB: i64 = 1_048_576;

/// Flags releases that are unlikely to be the video they claim to be: names
/// that mention programs or archives, and sizes far too small for the quality.
fn suspicion(name: &str, pixels: u32, size: i64) -> Option<String> {
    let lower = name.to_lowercase();
    if NOT_VIDEO_HINTS.iter().any(|hint| lower.contains(hint)) {
        return Some("The name suggests a program or archive, not a plain video.".into());
    }
    let smallest_plausible = match pixels {
        2160 => 1500 * MB,
        1080 => 250 * MB,
        720 => 100 * MB,
        _ => 0,
    };
    if size > 0 && size < smallest_plausible {
        return Some(format!("Only {}: far too small to really be {pixels}p video.", human_size(size)));
    }
    None
}

pub fn human_size(bytes: i64) -> String {
    const GB: f64 = 1_073_741_824.0;
    const MB: f64 = 1_048_576.0;
    let bytes = bytes.max(0) as f64;
    if bytes >= GB {
        format!("{:.1} GB", bytes / GB)
    } else {
        format!("{:.0} MB", bytes / MB)
    }
}

/// Prefers 1080p, then 4K and 720p, weighted by how well seeded a release is.
fn score(resolution: u32, seeders: i64) -> f64 {
    let quality = match resolution {
        1080 => 3.0,
        2160 => 2.2,
        720 => 2.0,
        0 => 0.8,
        _ => 1.0,
    };
    quality * ((seeders.max(0) as f64) + 1.0).ln()
}

/// Whether a release name describes a whole season or series rather than one
/// episode: a season with no episode number, an episode range, or a word such
/// as "complete" or "batch".
pub fn full_season(name: &str) -> bool {
    static PACK: OnceLock<Regex> = OnceLock::new();
    static RANGE: OnceLock<Regex> = OnceLock::new();
    static EPISODE: OnceLock<Regex> = OnceLock::new();
    static SEASON: OnceLock<Regex> = OnceLock::new();
    if pattern(&PACK, r"(?i)\b(complete|batch|season[ ._-]?pack|full[ ._-]season|all[ ._-]episodes)\b").is_match(name) {
        return true;
    }
    if pattern(&RANGE, r"(?i)(\bS\d{1,2}\s*[-~]\s*S?\d{1,2}\b|E\d{1,3}\s*[-~]\s*E?\d{1,3}\b|\b\d{1,3}\s*[-~]\s*\d{1,3}\b)").is_match(name) {
        return true;
    }
    let episode = pattern(&EPISODE, r"(?i)(S\d{1,2}[ ._-]?E\d{1,3}|\b\d{1,2}x\d{2,3}\b|\bep?(isode)?[ ._-]?\d{1,4}\b|\s-\s\d{1,4}(v\d)?\b)").is_match(name);
    !episode && pattern(&SEASON, r"(?i)(\bS\d{1,2}\b|\bseason[ ._-]?\d{1,2}\b|\bseries[ ._-]?\d{1,2}\b)").is_match(name)
}

pub fn describe(release_name: &str, size: i64, seeders: i64, indexer: &str, link: &str) -> Source {
    let pixels = resolution(release_name);
    let quality = match pixels {
        2160 => "4K",
        720 | 1080 => "HD",
        _ => "SD",
    };
    let size_class = if pixels > 0 { format!("{pixels}p") } else { String::new() };
    let label = [size_class.as_str(), origin(release_name)].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" ");
    let warning = suspicion(release_name, pixels, size).or_else(|| cinema_recording(release_name).then(|| CAM_WARNING.to_string()));
    let trust = if warning.is_some() { SUSPICIOUS_PENALTY } else { 1.0 };
    Source {
        quality,
        label: if label.is_empty() { "Unknown quality".into() } else { label },
        release_name: release_name.to_string(),
        size: human_size(size),
        codec: codec(release_name),
        seeders,
        health: ((seeders.max(0) as f64) / HEALTHY_SEEDERS).sqrt().min(1.0),
        best: false,
        full_season: full_season(release_name),
        warning,
        indexer: indexer.to_string(),
        link: link.to_string(),
        fits: false,
        score: score(pixels, seeders) * trust,
        pixels,
        bytes: size,
    }
}

/// Orders releases best first, keeps the top few and flags the best match.
/// The preferred resolution goes ahead of the rest and oversized releases behind.
pub fn rank(mut sources: Vec<Source>, keep: usize, prefs: Prefs) -> Vec<Source> {
    for source in &mut sources {
        let too_big = prefs.max_bytes > 0 && source.bytes > prefs.max_bytes && !source.full_season;
        if prefs.resolution > 0 && source.pixels == prefs.resolution {
            source.score *= 2.0;
        }
        if too_big {
            source.score *= 0.3;
        }
        let right_size = prefs.resolution == 0 || source.pixels == prefs.resolution;
        source.fits = right_size && !too_big && source.warning.is_none() && source.seeders >= MIN_SEEDERS_TO_FIT;
    }
    sources.sort_by(|a, b| b.score.total_cmp(&a.score));
    sources.truncate(keep);
    if let Some(first) = sources.first_mut() {
        first.best = first.seeders >= MIN_SEEDERS_FOR_BEST && first.warning.is_none();
    }
    sources
}

/// Whether a release name is for one particular episode. Anime releases often
/// count episodes straight through ("Title - 28"), so for anime a bare episode
/// number counts as well as the SxxEyy form.
pub fn has_episode(release: &str, season: u32, episode: u32, anime: bool) -> bool {
    let numbered = Regex::new(&format!(r"(?i)(\bs0*{season}[ ._-]?e0*{episode}\b|\b0*{season}x0*{episode}\b)")).expect("valid pattern");
    if numbered.is_match(release) {
        return true;
    }
    if !anime {
        return false;
    }
    // A season marker for another season rules the bare number out.
    static OTHER: OnceLock<Regex> = OnceLock::new();
    let seasons: Vec<u32> = pattern(&OTHER, r"(?i)\bs(\d{1,2})(?:e\d|\b)").captures_iter(release).filter_map(|c| c[1].parse().ok()).collect();
    if seasons.iter().any(|found| *found != season) {
        return false;
    }
    let bare = Regex::new(&format!(r"(?i)(\s-\s|\bep?(?:isode)?[ ._-]?|#|\be)0*{episode}(v\d)?\b")).expect("valid pattern");
    bare.is_match(release)
}

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

/// Whether a release name contains the title's words, in order and together.
pub fn mentions(release: &str, title: &str) -> bool {
    let wanted = words(title);
    let have = words(release);
    wanted.is_empty() || have.windows(wanted.len()).any(|window| window == wanted.as_slice())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_reorder_and_mark_what_fits() {
        let gb = 1_073_741_824;
        let sources = vec![
            describe("Film.2021.1080p.BluRay", 9 * gb, 200, "i", "a"),
            describe("Film.2021.720p.WEB-DL", 2 * gb, 40, "i", "b"),
            describe("Film.2021.720p.HDTS", 2 * gb, 500, "i", "c"),
        ];
        let ranked = rank(sources, 10, Prefs { resolution: 720, max_bytes: 4 * gb });
        assert_eq!(ranked[0].link, "b");
        assert!(ranked[0].fits);
        assert!(ranked.iter().filter(|s| s.link != "b").all(|s| !s.fits));
        assert!(ranked.iter().find(|s| s.link == "c").unwrap().warning.is_some());
    }

    #[test]
    fn matches_one_episode() {
        assert!(has_episode("Silo.S03E10.1080p.WEB", 3, 10, false));
        assert!(has_episode("Silo 3x10 720p", 3, 10, false));
        assert!(!has_episode("Silo.S03E01.1080p.WEB", 3, 10, false));
        assert!(!has_episode("Silo.S03.1080p.WEB", 3, 10, false));
        assert!(!has_episode("[Group] Paper Kites - 28 [1080p]", 1, 28, false));
        assert!(has_episode("[Group] Paper Kites - 28 [1080p]", 1, 28, true));
        assert!(has_episode("[Group] Paper Kites - 028v2 [1080p]", 1, 28, true));
        assert!(has_episode("Paper Kites Episode 28 720p", 1, 28, true));
        assert!(!has_episode("[Group] Paper Kites - 128 [1080p]", 1, 28, true));
        assert!(!has_episode("[Group] Paper Kites S02 - 28 [1080p]", 1, 28, true));
        assert!(!has_episode("[Group] Paper Kites - 01 [1080p][28ABCDEF]", 1, 28, true));
    }

    #[test]
    fn tells_full_seasons_from_single_episodes() {
        for name in [
            "Silo.S01.1080p.WEB.h264",
            "Silo Season 1 Complete 720p",
            "Low Tide Radio S01-S03 BluRay",
            "[Group] Paper Kites (01-12) [1080p] [Batch]",
            "Silo.S01E01-E10.2160p.WEB-DL",
            "Paper Kites - 01 ~ 24 [BD 1080p]",
        ] {
            assert!(full_season(name), "{name}");
        }
        for name in [
            "Silo.S01E02.1080p.WEB.h264",
            "Silo 1x07 720p",
            "[Group] Paper Kites - 07 [1080p]",
            "Silo.2023.1080p.WEB-DL.DDP5.1.H.264",
            "Silo Episode 3 HDTV",
        ] {
            assert!(!full_season(name), "{name}");
        }
    }

    #[test]
    fn releases_must_name_the_title() {
        assert!(mentions("Silo.S01E02.1080p.WEB.h264", "Silo"));
        assert!(mentions("[Group] The Long Meridian (2023) 2160p", "The Long Meridian"));
        assert!(!mentions("Silos.of.Kansas.2019.720p", "Silo"));
        assert!(!mentions("Completely.Unrelated.Thing.1080p", "Silo"));
    }

    #[test]
    fn reads_quality_from_release_name() {
        let s = describe("Paper.Lanterns.2021.1080p.WEB-DL.DDP5.1.H.264", 9_400_000_000, 400, "idx", "magnet:?x");
        assert_eq!((s.quality, s.label.as_str(), s.codec), ("HD", "1080p WEB-DL", "H.264"));
        let s = describe("Quiet.Orbit.2022.2160p.UHD.BluRay.x265", 0, 1, "idx", "");
        assert_eq!((s.quality, s.label.as_str(), s.codec), ("4K", "2160p BluRay", "H.265"));
        let s = describe("Low Tide Radio S01 DVDRip", 0, 1, "idx", "");
        assert_eq!((s.quality, s.label.as_str()), ("SD", "DVD"));
    }

    #[test]
    fn well_seeded_1080p_is_best_and_dead_releases_are_not() {
        let ranked = rank(
            vec![
                describe("A.2160p.WEB-DL", 0, 40, "i", ""),
                describe("A.1080p.WEB-DL", 0, 300, "i", ""),
                describe("A.480p.WEBRip", 0, 900, "i", ""),
            ],
            10,
            Prefs::default(),
        );
        assert!(ranked[0].release_name.contains("1080p") && ranked[0].best);
        let dead = rank(vec![describe("A.1080p.WEB-DL", 0, 1, "i", "")], 10, Prefs::default());
        assert!(!dead[0].best);
    }

    #[test]
    fn suspicious_releases_are_flagged_and_never_best() {
        let tiny = describe("A.2021.1080p.WEB-DL.x264", 30 * MB, 5000, "i", "");
        assert!(tiny.warning.as_deref().unwrap().contains("too small"));
        let program = describe("A.2021.1080p.WEB-DL.x264.exe", 4000 * MB, 5000, "i", "");
        assert!(program.warning.is_some());
        let honest = describe("A.2021.1080p.WEB-DL.x264", 4000 * MB, 40, "i", "");
        assert!(honest.warning.is_none());
        let ranked = rank(vec![tiny, program, honest], 10, Prefs::default());
        assert!(ranked[0].best && ranked[0].warning.is_none(), "the honest release wins despite fewer seeders");
        assert!(ranked[1..].iter().all(|s| !s.best));
    }

    #[test]
    fn sizes_are_readable() {
        assert_eq!(human_size(9_400_000_000), "8.8 GB");
        assert_eq!(human_size(700 * 1_048_576), "700 MB");
    }
}
