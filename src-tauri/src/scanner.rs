use regex::Regex;
use std::path::Path;
use std::sync::OnceLock;

const VIDEO_EXTENSIONS: [&str; 10] = ["mkv", "mp4", "m4v", "avi", "mov", "webm", "ts", "m2ts", "wmv", "mpg"];

#[derive(Debug, PartialEq)]
pub struct Parsed {
    pub name: String,
    pub year: Option<i32>,
    pub season: Option<i32>,
    pub episode: Option<i32>,
}

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("valid pattern"))
}

fn paren_year() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"^(?P<name>.+?)[\s._]*[\(\[](?P<year>(?:19|20)\d{2})[\)\]]")
}

fn loose_year() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"^(?P<name>.+?)[\s._\-]+(?P<year>(?:19|20)\d{2})(?:[\s._\-]|$)")
}

fn release_junk() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(
        &R,
        r"(?i)[\s._\-\[\(]+(2160p|1080p|720p|480p|blu-?ray|web-?rip|web-?dl|hdtv|dvdrip|x26[45]|h\.?26[45]|hevc|remux|uhd|hdr)\b.*$",
    )
}

fn season_episode() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"(?i)(?:^|[^a-z0-9])s(?P<s>\d{1,2})[\s._\-]*e(?P<e>\d{1,3})")
}

fn cross_episode() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"(?i)(?:^|[^a-z0-9])(?P<s>\d{1,2})x(?P<e>\d{2,3})(?:[^a-z0-9]|$)")
}

fn season_dir() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"(?i)^(?:season|series)[\s._\-]*(?P<s>\d{1,2})$")
}

fn bare_episode() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"(?i)(?:^|[\s._\-])(?:e|ep|episode)?[\s._\-]*(?P<e>\d{1,3})(?:[\s._\-]|$)")
}

pub fn is_video(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| VIDEO_EXTENSIONS.contains(&e.to_lowercase().as_str()))
        .unwrap_or(false)
}

fn clean(raw: &str) -> String {
    let spaced = raw.replace(['.', '_'], " ");
    let joined = spaced.split_whitespace().collect::<Vec<_>>().join(" ");
    joined.trim_matches(|c: char| c == '-' || c == ' ').to_string()
}

/// Splits "Some Title (2019)" or "Some.Title.2019.1080p" into a name and year.
fn name_and_year(raw: &str) -> (String, Option<i32>) {
    for pattern in [paren_year(), loose_year()] {
        if let Some(c) = pattern.captures(raw) {
            return (clean(&c["name"]), c["year"].parse().ok());
        }
    }
    (clean(&release_junk().replace(raw, "")), None)
}

fn stem(path: &Path) -> &str {
    path.file_stem().and_then(|s| s.to_str()).unwrap_or("")
}

pub fn parse_movie(root: &Path, file: &Path) -> Parsed {
    let parent = file.parent().unwrap_or(root);
    let source = if parent == root {
        stem(file)
    } else {
        parent.file_name().and_then(|s| s.to_str()).unwrap_or_else(|| stem(file))
    };
    let (name, year) = name_and_year(source);
    Parsed { name, year, season: None, episode: None }
}

pub fn parse_episode(root: &Path, file: &Path) -> Parsed {
    let relative = file.strip_prefix(root).unwrap_or(file);
    let parts: Vec<&str> = relative.iter().filter_map(|p| p.to_str()).collect();
    let file_stem = stem(file);

    let numbered = season_episode()
        .captures(file_stem)
        .or_else(|| cross_episode().captures(file_stem));
    let mut season = numbered.as_ref().and_then(|c| c["s"].parse().ok());
    let mut episode = numbered.as_ref().and_then(|c| c["e"].parse().ok());

    if season.is_none() {
        season = parts
            .iter()
            .rev()
            .skip(1)
            .find_map(|dir| season_dir().captures(dir).and_then(|c| c["s"].parse().ok()));
    }
    if episode.is_none() {
        episode = bare_episode().captures(file_stem).and_then(|c| c["e"].parse().ok());
    }

    let show_source = if parts.len() > 1 {
        parts[0].to_string()
    } else {
        let cut = numbered.as_ref().and_then(|c| c.get(0)).map(|m| m.start()).unwrap_or(file_stem.len());
        file_stem[..cut].to_string()
    };
    let (name, year) = name_and_year(&show_source);
    Parsed { name, year, season: Some(season.unwrap_or(1)), episode }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn movie(rel: &str) -> Parsed {
        let root = PathBuf::from("/lib");
        parse_movie(&root, &root.join(rel))
    }

    fn episode(rel: &str) -> Parsed {
        let root = PathBuf::from("/lib");
        parse_episode(&root, &root.join(rel))
    }

    #[test]
    fn movie_in_named_folder() {
        let p = movie("Night Harbour (2019)/Night Harbour (2019).mkv");
        assert_eq!((p.name.as_str(), p.year), ("Night Harbour", Some(2019)));
    }

    #[test]
    fn movie_with_number_in_title() {
        let p = movie("Station 2049 (2017)/file.mkv");
        assert_eq!((p.name.as_str(), p.year), ("Station 2049", Some(2017)));
    }

    #[test]
    fn movie_release_style_name() {
        let p = movie("Paper.Lanterns.2021.1080p.WEB-DL.x264.mkv");
        assert_eq!((p.name.as_str(), p.year), ("Paper Lanterns", Some(2021)));
    }

    #[test]
    fn movie_without_year() {
        let p = movie("Quiet_Orbit.720p.BluRay.mp4");
        assert_eq!((p.name.as_str(), p.year), ("Quiet Orbit", None));
    }

    #[test]
    fn episode_standard_layout() {
        let p = episode("Tidewater (2020)/Season 02/Tidewater - S02E05.mkv");
        assert_eq!(p, Parsed { name: "Tidewater".into(), year: Some(2020), season: Some(2), episode: Some(5) });
    }

    #[test]
    fn episode_cross_notation_and_loose_file() {
        let p = episode("Glass.Garden.3x07.mkv");
        assert_eq!((p.name.as_str(), p.season, p.episode), ("Glass Garden", Some(3), Some(7)));
    }

    #[test]
    fn episode_from_season_folder_only() {
        let p = episode("Low Tide/Season 4/Episode 12.mkv");
        assert_eq!((p.name.as_str(), p.season, p.episode), ("Low Tide", Some(4), Some(12)));
    }

    #[test]
    fn video_extension_check() {
        assert!(is_video(Path::new("a/b.MKV")));
        assert!(!is_video(Path::new("a/b.srt")));
    }
}
