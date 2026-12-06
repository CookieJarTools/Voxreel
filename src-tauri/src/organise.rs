//! Places a finished download into a library folder under Plex-style names.

use crate::scanner;
use std::path::{Path, PathBuf};

const SUBTITLE_EXTENSIONS: [&str; 4] = ["srt", "ass", "ssa", "sub"];
const HEADER_BYTES: usize = 200;
const TS_PACKET: usize = 188;
const TS_SYNC: u8 = 0x47;

/// What a download turned into: files added to the library, and files that
/// were named like video but do not contain video.
#[derive(Default)]
pub struct Filed {
    pub placed: Vec<PathBuf>,
    pub rejected: Vec<PathBuf>,
    /// Films that came inside a series download, filed in the films folder.
    pub films: Vec<PathBuf>,
}

/// Smaller than this, an unnumbered video in a series pack is an extra, not a film.
const FILM_MIN_BYTES: u64 = if cfg!(test) { 64 } else { 300 * 1024 * 1024 };

/// Whether an unnumbered video inside a series download is one of the films
/// such packs sometimes include, rather than an extra, special or sample.
fn film_in_pack(staging: &Path, video: &Path) -> bool {
    let inside = video.strip_prefix(staging).unwrap_or(video).to_string_lossy().to_lowercase();
    let stem = video.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
    let big = video.metadata().map(|m| m.len() >= FILM_MIN_BYTES).unwrap_or(false);
    let extra = ["sample", "trailer", "featurette", "extras", "behind the scenes", "interview", "ncop", "nced", "creditless", "preview", "special"]
        .iter()
        .any(|word| inside.contains(word))
        || regex::Regex::new(r"\b(ova|oad|ona)\b").map(|word| word.is_match(&inside)).unwrap_or(false);
    let named = ["movie", "film", "gekijouban", "劇場版"].iter().any(|word| inside.contains(word));
    let dated = regex::Regex::new(r"\b(19|20)\d{2}\b").map(|year| year.is_match(&stem)).unwrap_or(false);
    big && !extra && (named || dated)
}

/// Checks the first bytes of a file against the signatures of real video
/// containers, so a program renamed to look like a film is not filed.
pub fn looks_like_video(path: &Path) -> bool {
    use std::io::Read;
    let mut header = [0u8; HEADER_BYTES];
    let Ok(read) = std::fs::File::open(path).and_then(|mut file| file.read(&mut header)) else {
        return false;
    };
    let h = &header[..read];
    let at = |offset: usize, magic: &[u8]| h.get(offset..offset + magic.len()) == Some(magic);
    let matroska = at(0, &[0x1A, 0x45, 0xDF, 0xA3]);
    let mp4 = [b"ftyp", b"moov", b"mdat", b"wide", b"free", b"skip"].iter().any(|tag| at(4, *tag));
    let avi = at(0, b"RIFF") && at(8, b"AVI ");
    let asf = at(0, &[0x30, 0x26, 0xB2, 0x75]);
    let mpeg = at(0, &[0x00, 0x00, 0x01, 0xBA]) || at(0, &[0x00, 0x00, 0x01, 0xB3]);
    let transport = at(0, &[TS_SYNC]) && at(TS_PACKET, &[TS_SYNC]);
    let bluray_transport = at(4, &[TS_SYNC]) && at(4 + TS_PACKET + 4, &[TS_SYNC]);
    matroska || mp4 || avi || asf || mpeg || transport || bluray_transport
}

/// Splits the video-named files of a download into genuine video and fakes.
fn real_videos(files: &[PathBuf], filed: &mut Filed) -> Vec<PathBuf> {
    let mut genuine = Vec::new();
    for file in files.iter().filter(|f| scanner::is_video(f) && !is_sample(f)) {
        if looks_like_video(file) {
            genuine.push(file.clone());
        } else {
            filed.rejected.push(file.clone());
        }
    }
    genuine
}

fn extension(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase()
}

/// Makes a title safe to use as a file or folder name.
pub fn safe_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() { ' ' } else { c })
        .collect();
    let joined = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    joined.trim_matches('.').trim().to_string()
}

fn titled(name: &str, year: Option<i32>) -> String {
    match year {
        Some(year) => format!("{} ({year})", safe_name(name)),
        None => safe_name(name),
    }
}

fn files_under(dir: &Path) -> Vec<PathBuf> {
    walkdir::WalkDir::new(dir)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| entry.into_path())
        .collect()
}

fn is_sample(path: &Path) -> bool {
    path.file_stem().and_then(|s| s.to_str()).map(|s| s.to_lowercase().contains("sample")).unwrap_or(false)
}

/// Hard-links so filing is instant and needs no extra disk space, falling
/// back to copying across filesystems. Never overwrites a file.
fn place(source: &Path, target: &Path) -> std::io::Result<bool> {
    if target.exists() {
        return Ok(false);
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if std::fs::hard_link(source, target).is_err() {
        std::fs::copy(source, target)?;
    }
    Ok(true)
}

/// Subtitles that sit next to a video and share its name keep their suffix,
/// e.g. `film.en.srt` becomes `Title (Year).en.srt`.
fn place_subtitles(video: &Path, target: &Path, all: &[PathBuf], placed: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let (Some(stem), Some(target_stem)) = (video.file_stem().and_then(|s| s.to_str()), target.file_stem().and_then(|s| s.to_str())) else {
        return Ok(());
    };
    for file in all {
        let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if file.parent() != video.parent() || !SUBTITLE_EXTENSIONS.contains(&extension(file).as_str()) {
            continue;
        }
        let Some(suffix) = name.strip_prefix(stem) else {
            continue;
        };
        let subtitle = target.with_file_name(format!("{target_stem}{suffix}"));
        if place(file, &subtitle)? {
            placed.push(subtitle);
        }
    }
    Ok(())
}

fn organise_movie(files: &[PathBuf], root: &Path, name: &str, year: Option<i32>) -> std::io::Result<Filed> {
    let mut filed = Filed::default();
    let videos = real_videos(files, &mut filed);
    let Some(main) = videos.iter().max_by_key(|f| f.metadata().map(|m| m.len()).unwrap_or(0)) else {
        return Ok(filed);
    };
    let title = titled(name, year);
    let target = root.join(&title).join(format!("{title}.{}", extension(main)));
    if place(main, &target)? {
        filed.placed.push(target.clone());
    }
    place_subtitles(main, &target, files, &mut filed.placed)?;
    Ok(filed)
}

fn organise_show(files: &[PathBuf], staging: &Path, root: &Path, films_root: Option<&Path>, name: &str, year: Option<i32>) -> std::io::Result<Filed> {
    let show = titled(name, year);
    let mut filed = Filed::default();
    let videos = real_videos(files, &mut filed);
    for video in &videos {
        let parsed = scanner::parse_episode(staging, video);
        let (Some(season), Some(episode)) = (parsed.season, parsed.episode) else {
            // Not an episode: a film bundled with the series goes with the films.
            if let (Some(films_root), true) = (films_root, film_in_pack(staging, video)) {
                let film = scanner::parse_movie(video.parent().unwrap_or(staging), video);
                let title = titled(&film.name, film.year);
                if !title.is_empty() {
                    let target = films_root.join(&title).join(format!("{title}.{}", extension(video)));
                    if place(video, &target)? {
                        filed.films.push(target.clone());
                    }
                    place_subtitles(video, &target, files, &mut filed.films)?;
                }
            }
            continue;
        };
        let file_name = format!("{} - S{season:02}E{episode:02}.{}", safe_name(name), extension(video));
        let target = root.join(&show).join(format!("Season {season:02}")).join(file_name);
        if place(video, &target)? {
            filed.placed.push(target.clone());
        }
        place_subtitles(video, &target, files, &mut filed.placed)?;
    }
    Ok(filed)
}

/// Files a finished download into the library. Nothing placed means nothing
/// in it could be recognised as the film or as numbered episodes.
#[cfg(test)]
pub fn organise(staging: &Path, root: &Path, kind: &str, name: &str, year: Option<i32>) -> std::io::Result<Filed> {
    organise_into(staging, root, None, kind, name, year)
}

/// As `organise`, and with a films folder given, films bundled inside a series
/// download are filed there instead of being left out.
pub fn organise_into(staging: &Path, root: &Path, films_root: Option<&Path>, kind: &str, name: &str, year: Option<i32>) -> std::io::Result<Filed> {
    let files = files_under(staging);
    match kind {
        "show" => organise_show(&files, staging, root, films_root, name, year),
        _ => organise_movie(&files, root, name, year),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn workspace(test: &str) -> (PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!("voxreel-organise-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (staging, root) = (base.join("staging"), base.join("library"));
        fs::create_dir_all(&staging).unwrap();
        fs::create_dir_all(&root).unwrap();
        (staging, root)
    }

    const MATROSKA: [u8; 4] = [0x1A, 0x45, 0xDF, 0xA3];

    /// Writes a file of the given size; video-named files get a real video header.
    fn write(path: &Path, bytes: usize) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut content = vec![0u8; bytes];
        if scanner::is_video(path) {
            content[..4].copy_from_slice(&MATROSKA);
        }
        fs::write(path, content).unwrap();
    }

    #[test]
    fn program_disguised_as_video_is_rejected() {
        let (staging, root) = workspace("fake");
        fs::write(staging.join("Night.Harbour.2019.1080p.mkv"), b"MZ\x90\x00 this is a Windows program, not a film").unwrap();
        let filed = organise(&staging, &root, "movie", "Night Harbour", Some(2019)).unwrap();
        assert!(filed.placed.is_empty());
        assert_eq!(filed.rejected.len(), 1);
        assert!(!root.join("Night Harbour (2019)").exists());
    }

    #[test]
    fn recognises_common_video_containers() {
        let (staging, _) = workspace("magic");
        let cases: [(&str, Vec<u8>, bool); 5] = [
            ("a.mkv", MATROSKA.to_vec(), true),
            ("b.mp4", b"\x00\x00\x00\x20ftypisom".to_vec(), true),
            ("c.avi", b"RIFF\x00\x00\x00\x00AVI LIST".to_vec(), true),
            ("d.mp4", b"\x7fELF\x02\x01\x01\x00".to_vec(), false),
            ("e.mkv", b"#!/bin/sh\nrm -rf".to_vec(), false),
        ];
        for (name, bytes, expected) in cases {
            let path = staging.join(name);
            fs::write(&path, bytes).unwrap();
            assert_eq!(looks_like_video(&path), expected, "{name}");
        }
    }

    #[test]
    fn film_takes_main_video_and_its_subtitles_but_not_the_sample() {
        let (staging, root) = workspace("film");
        let release = staging.join("Paper.Lanterns.2021.1080p.WEB-DL");
        write(&release.join("paper.lanterns.1080p.mkv"), 5000);
        write(&release.join("paper.lanterns.1080p.en.srt"), 10);
        write(&release.join("sample.mkv"), 9000);
        write(&release.join("readme.txt"), 10);

        let placed = organise(&staging, &root, "movie", "Paper Lanterns", Some(2021)).unwrap().placed;
        let folder = root.join("Paper Lanterns (2021)");
        assert_eq!(placed.len(), 2);
        assert_eq!(fs::metadata(folder.join("Paper Lanterns (2021).mkv")).unwrap().len(), 5000);
        assert!(folder.join("Paper Lanterns (2021).en.srt").exists());
        assert!(release.join("paper.lanterns.1080p.mkv").exists(), "filing never moves or deletes the downloaded files");
    }

    #[test]
    fn films_inside_a_series_pack_go_to_the_films_folder() {
        let (staging, root) = workspace("mixed");
        let films = root.parent().unwrap().join("films-mixed");
        let _ = fs::remove_dir_all(&films);
        write(&staging.join("Tidewater Complete/Season 1/Tidewater.S01E01.mkv"), 100);
        write(&staging.join("Tidewater Complete/Movies/Tidewater The Long Night (2021).mkv"), 100);
        write(&staging.join("Tidewater Complete/Movies/Tidewater The Long Night (2021).srt"), 10);
        write(&staging.join("Tidewater Complete/Extras/Movie trailer.mkv"), 100);
        write(&staging.join("Tidewater Complete/Specials/Tidewater OVA 2020.mkv"), 100);

        let filed = organise_into(&staging, &root, Some(&films), "show", "Tidewater", Some(2020)).unwrap();
        assert_eq!(filed.placed.len(), 1);
        assert!(films.join("Tidewater The Long Night (2021)/Tidewater The Long Night (2021).mkv").exists());
        assert!(films.join("Tidewater The Long Night (2021)/Tidewater The Long Night (2021).srt").exists());
        assert_eq!(filed.films.len(), 2, "extras and specials are not films");
        assert!(!root.join("Tidewater (2020)").join("Tidewater The Long Night (2021).mkv").exists());
    }

    #[test]
    fn season_pack_is_split_into_numbered_episodes() {
        let (staging, root) = workspace("show");
        write(&staging.join("Tidewater.S02.720p/Tidewater.S02E01.720p.mkv"), 100);
        write(&staging.join("Tidewater.S02.720p/Tidewater.S02E02.720p.mkv"), 100);
        write(&staging.join("Tidewater.S02.720p/extras/behind the scenes.mkv"), 100);

        let placed = organise(&staging, &root, "show", "Tidewater", Some(2020)).unwrap().placed;
        let season = root.join("Tidewater (2020)").join("Season 02");
        assert!(season.join("Tidewater - S02E01.mkv").exists());
        assert!(season.join("Tidewater - S02E02.mkv").exists());
        assert_eq!(placed.len(), 2, "unnumbered extras are left out");
    }

    #[test]
    fn existing_library_files_are_never_overwritten() {
        let (staging, root) = workspace("keep");
        write(&staging.join("night.harbour.mkv"), 300);
        write(&root.join("Night Harbour (2019)/Night Harbour (2019).mkv"), 7);
        let placed = organise(&staging, &root, "movie", "Night Harbour", Some(2019)).unwrap().placed;
        assert!(placed.is_empty());
        assert_eq!(fs::metadata(root.join("Night Harbour (2019)/Night Harbour (2019).mkv")).unwrap().len(), 7);
    }

    #[test]
    fn names_are_made_safe_for_the_filesystem() {
        assert_eq!(safe_name("Ember: Ash / Part 2?"), "Ember Ash Part 2");
    }
}
