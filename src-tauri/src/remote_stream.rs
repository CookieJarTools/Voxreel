//! Converts a library file on the fly into a stream phone browsers can play
//! (HLS: H.264 video and AAC sound in six-second pieces), since most library
//! files are MKV with HEVC or AV1, which phones' browsers refuse.
//!
//! The playlist lists every piece of the whole film up front, so the phone can
//! seek anywhere; pieces are made on demand by ffmpeg, which is restarted at
//! the right spot when the viewer jumps.

use std::collections::HashMap;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Length of each piece, in seconds.
const PIECE: u32 = 6;
/// How far ahead of the newest finished piece a request may be and still wait
/// for the running conversion, instead of restarting it there.
const NEAR: u32 = 4;
const IDLE_LIMIT: Duration = Duration::from_secs(90);
const WAIT_LIMIT: Duration = Duration::from_secs(40);
/// Conversions kept going at once; one phone watching needs one.
const MOST_AT_ONCE: usize = 2;
/// Pieces ahead of the viewer at which converting pauses, and at which it picks up again.
const HOLD_AHEAD: u32 = 30;
const RESUME_AHEAD: u32 = 15;

/// What the viewer chose for a stream; changing either means converting afresh.
#[derive(Clone, Copy, PartialEq, Default)]
pub struct Pick {
    /// The picture-based subtitle track drawn onto the video, if any.
    pub burn: Option<u32>,
    /// Which of the file's audio tracks to play, counting from 0.
    pub audio: u32,
}

impl Pick {
    pub fn read(query: &HashMap<String, String>) -> Self {
        let number = |key: &str| query.get(key).and_then(|value| value.parse::<u32>().ok());
        Self { burn: number("b"), audio: number("a").unwrap_or(0) }
    }

    /// The same choice as the end of an address ("?b=1&a=2"), empty when it is the usual one.
    pub fn mark(&self) -> String {
        let parts: Vec<String> = self.burn.map(|track| format!("b={track}")).into_iter().chain((self.audio > 0).then(|| format!("a={}", self.audio))).collect();
        if parts.is_empty() { String::new() } else { format!("?{}", parts.join("&")) }
    }
}

struct Running {
    child: Child,
    folder: PathBuf,
    /// The piece this run of ffmpeg started from.
    first: u32,
    used: Instant,
    /// The latest piece the phone asked for.
    asked: u32,
    held: bool,
    pick: Pick,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

static RUNNING: Mutex<Option<HashMap<i64, Running>>> = Mutex::new(None);

pub fn available() -> bool {
    static FOUND: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FOUND.get_or_init(|| Command::new("ffmpeg").arg("-version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|status| status.success()))
}

/// Clears what an earlier run left behind.
pub fn clean(data_dir: &Path) {
    let _ = std::fs::remove_dir_all(data_dir.join("phone-stream"));
}

/// The length of a file in seconds, read from the file when the library has not recorded it.
pub fn length(path: &str, known: f64) -> Option<f64> {
    if known > 0.0 {
        return Some(known);
    }
    let output = Command::new("ffprobe").args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", path]).output().ok()?;
    String::from_utf8_lossy(&output.stdout).trim().parse::<f64>().ok().filter(|seconds| *seconds > 0.0)
}

/// The list of every piece, which is all the phone needs to start and to seek.
pub fn playlist(seconds: f64, pick: Pick) -> String {
    let mark = pick.mark();
    let pieces = (seconds / f64::from(PIECE)).ceil().max(1.0) as u32;
    let mut text = format!("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:{PIECE}\n#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:VOD\n");
    for piece in 0..pieces {
        let long = (seconds - f64::from(piece * PIECE)).min(f64::from(PIECE)).max(0.1);
        text.push_str(&format!("#EXTINF:{long:.3},\n{piece}.ts{mark}\n"));
    }
    text.push_str("#EXT-X-ENDLIST\n");
    text
}

fn start(data_dir: &Path, id: i64, path: &str, first: u32, pick: Pick) -> std::io::Result<Running> {
    let folder = data_dir.join("phone-stream").join(format!("{id}-{first}"));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder)?;
    let from = first * PIECE;
    let mut command = Command::new("ffmpeg");
    command
        .args(["-nostdin", "-loglevel", "error", "-ss", &from.to_string(), "-i", path])
        .args(["-sn", "-dn"])
        // 720p H.264 with stereo AAC plays on every phone and converts faster than real time.
        .args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "23", "-profile:v", "high", "-level", "4.1"])
        .args({
            let sound = format!("0:a:{}?", pick.audio);
            match pick.burn {
                // Picture subtitles cannot be sent as text, so they are drawn onto the video.
                Some(track) => vec!["-filter_complex".to_string(), format!("[0:v:0][0:s:{track}]overlay,scale=-2:'min(720,ih)',format=yuv420p[v]"), "-map".into(), "[v]".into(), "-map".into(), sound],
                None => vec!["-map".to_string(), "0:v:0".into(), "-map".into(), sound, "-vf".into(), "scale=-2:'min(720,ih)',format=yuv420p".into()],
            }
        })
        // A picture boundary exactly every piece, so pieces from separate runs line up.
        // (The encoder's clock counts from where this run started, whatever the film's own time.)
        .args(["-force_key_frames", &format!("expr:gte(t,n_forced*{PIECE})")])
        .args(["-c:a", "aac", "-ac", "2", "-b:a", "160k"])
        // Keep the film's own clock, so a piece made after a jump sits where the playlist says.
        .args(["-copyts", "-avoid_negative_ts", "disabled", "-muxdelay", "0", "-max_muxing_queue_size", "2048"])
        .args(["-f", "hls", "-hls_time", &PIECE.to_string(), "-hls_list_size", "0", "-hls_segment_type", "mpegts", "-hls_flags", "temp_file"])
        .args(["-start_number", &first.to_string()])
        .arg("-hls_segment_filename")
        .arg(folder.join("%d.ts"))
        .arg(folder.join("made.m3u8"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // If the app goes away, the conversion must not carry on by itself.
    unsafe {
        command.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            Ok(())
        });
    }
    Ok(Running { child: command.spawn()?, folder, first, used: Instant::now(), asked: first, held: false, pick })
}

fn newest(folder: &Path, first: u32) -> Option<u32> {
    std::fs::read_dir(folder).ok()?.flatten().filter_map(|entry| entry.file_name().to_string_lossy().strip_suffix(".ts")?.parse::<u32>().ok()).filter(|piece| *piece >= first).max()
}

enum Look {
    Ready(PathBuf),
    Wait,
    Gone,
}

fn look(data_dir: &Path, id: i64, path: &str, piece: u32, pick: Pick) -> Look {
    let Ok(mut guard) = RUNNING.lock() else { return Look::Gone };
    let running = guard.get_or_insert_with(HashMap::new);
    running.retain(|other, run| *other == id || run.used.elapsed() < IDLE_LIMIT);
    if let Some(run) = running.get_mut(&id).filter(|run| run.pick == pick) {
        run.used = Instant::now();
        run.asked = piece;
        pace(run);
        let file = run.folder.join(format!("{piece}.ts"));
        if file.exists() {
            return Look::Ready(file);
        }
        let reached = newest(&run.folder, run.first);
        let near = piece >= run.first && piece <= reached.map_or(run.first, |reached| reached + 1) + NEAR;
        let ended = matches!(run.child.try_wait(), Ok(Some(_)));
        if near && !ended {
            return Look::Wait;
        }
        // Finished (or failed) without making this piece: past the end, or unreadable.
        if near && ended {
            return Look::Gone;
        }
    }
    // Nothing running for this file, or the viewer jumped: start at the piece asked for.
    if running.len() >= MOST_AT_ONCE && !running.contains_key(&id) {
        if let Some(oldest) = running.iter().min_by_key(|(_, run)| run.used).map(|(other, _)| *other) {
            running.remove(&oldest);
        }
    }
    running.remove(&id);
    match start(data_dir, id, path, piece, pick) {
        Ok(run) => {
            running.insert(id, run);
            Look::Wait
        }
        Err(_) => Look::Gone,
    }
}

/// The file holding one piece, converting it first if need be.
pub async fn piece(data_dir: &Path, id: i64, path: &str, piece: u32, pick: Pick) -> Option<PathBuf> {
    let began = Instant::now();
    while began.elapsed() < WAIT_LIMIT {
        match look(data_dir, id, path, piece, pick) {
            Look::Ready(file) => return Some(file),
            Look::Gone => return None,
            Look::Wait => tokio::time::sleep(Duration::from_millis(150)).await,
        }
    }
    None
}

/// Keeps a conversion only a little ahead of the viewer: far enough to ride
/// out a slow moment, not so far that it burns every processor core through
/// a whole film nobody may finish.
fn pace(run: &mut Running) {
    let ahead = newest(&run.folder, run.first).map_or(0, |reached| reached.saturating_sub(run.asked));
    let hold = if run.held { ahead > RESUME_AHEAD } else { ahead > HOLD_AHEAD };
    if hold != run.held {
        let signal = if hold { libc::SIGSTOP } else { libc::SIGCONT };
        unsafe { libc::kill(run.child.id() as libc::pid_t, signal) };
        run.held = hold;
    }
}

/// Stops conversions nobody has asked a piece of for a while, and paces the rest.
pub fn tend() {
    if let Ok(mut guard) = RUNNING.lock() {
        if let Some(running) = guard.as_mut() {
            running.retain(|_, run| run.used.elapsed() < IDLE_LIMIT);
            running.values_mut().for_each(pace);
        }
    }
}

/// A subtitle the phone can be offered for a file.
pub struct Subtitle {
    /// "s3" for the file's own fourth subtitle track, "x0" for the first subtitle file beside it.
    pub key: String,
    pub label: String,
    pub language: String,
    /// Made of pictures, not text: it can only be drawn onto the video.
    pub picture: bool,
}

fn language_name(code: &str) -> &str {
    match code {
        "eng" | "en" => "English",
        "jpn" | "ja" => "Japanese",
        "spa" | "es" => "Spanish",
        "fre" | "fra" | "fr" => "French",
        "ger" | "deu" | "de" => "German",
        "ita" | "it" => "Italian",
        "por" | "pt" => "Portuguese",
        "rus" | "ru" => "Russian",
        "ara" | "ar" => "Arabic",
        "chi" | "zho" | "zh" => "Chinese",
        "kor" | "ko" => "Korean",
        "pol" | "pl" => "Polish",
        "dut" | "nld" | "nl" => "Dutch",
        "hin" | "hi" => "Hindi",
        "und" | "" => "Unknown language",
        other => other,
    }
}

/// The file's audio tracks, in order, each with a name to show.
pub fn audio_tracks(path: &str) -> Vec<String> {
    let probe = Command::new("ffprobe").args(["-v", "error", "-select_streams", "a", "-show_entries", "stream=channels:stream_tags=language,title", "-of", "json", path]).output();
    let streams = probe.ok().and_then(|output| serde_json::from_slice::<serde_json::Value>(&output.stdout).ok()).and_then(|found| found["streams"].as_array().cloned()).unwrap_or_default();
    streams
        .iter()
        .map(|stream| {
            let name = language_name(stream["tags"]["language"].as_str().unwrap_or(""));
            let title = stream["tags"]["title"].as_str().unwrap_or("");
            // Commentary and the like are worth naming; a title repeating the language is not.
            let (name, extra) = if title.is_empty() || title.len() > 40 || title.eq_ignore_ascii_case(name) {
                (name, String::new())
            } else if title.to_lowercase().contains(&name.to_lowercase()) {
                // "Spanish (Latin America)" says more than "Spanish" alone.
                (title, String::new())
            } else {
                (name, format!(" · {title}"))
            };
            let sound = match stream["channels"].as_u64() {
                Some(1) => " · mono",
                Some(2) => " · stereo",
                Some(6) => " · 5.1",
                Some(8) => " · 7.1",
                _ => "",
            };
            format!("{name}{extra}{sound}")
        })
        .collect()
}

const TEXT_FILES: [&str; 3] = ["srt", "ass", "vtt"];

/// Subtitle files sitting beside the video, named after it ("Film.en.srt").
fn beside(path: &str) -> Vec<PathBuf> {
    let video = Path::new(path);
    let (Some(folder), Some(stem)) = (video.parent(), video.file_stem().map(|stem| stem.to_string_lossy().to_string())) else { return Vec::new() };
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder)
        .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
        .unwrap_or_default();
    found.retain(|file| {
        let name = file.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
        let kind = file.extension().map(|kind| kind.to_string_lossy().to_lowercase()).unwrap_or_default();
        name.starts_with(&stem) && TEXT_FILES.contains(&kind.as_str())
    });
    found.sort();
    found
}

/// Every subtitle available for a file: its own tracks, then files beside it.
pub fn subtitles(path: &str) -> Vec<Subtitle> {
    let mut list = Vec::new();
    let probe = Command::new("ffprobe").args(["-v", "error", "-select_streams", "s", "-show_entries", "stream=codec_name:stream_tags=language,title", "-of", "json", path]).output();
    let streams = probe.ok().and_then(|output| serde_json::from_slice::<serde_json::Value>(&output.stdout).ok()).and_then(|found| found["streams"].as_array().cloned()).unwrap_or_default();
    for (index, stream) in streams.iter().enumerate() {
        let codec = stream["codec_name"].as_str().unwrap_or("");
        let text = matches!(codec, "subrip" | "ass" | "ssa" | "webvtt" | "mov_text" | "text");
        let picture = matches!(codec, "hdmv_pgs_subtitle" | "dvd_subtitle" | "dvb_subtitle");
        if !text && !picture {
            continue;
        }
        let language = stream["tags"]["language"].as_str().unwrap_or("").to_string();
        let title = stream["tags"]["title"].as_str().unwrap_or("");
        let name = language_name(&language);
        // A title that only repeats the release's name says nothing useful.
        let label = if title.is_empty() || title.len() > 40 || title.eq_ignore_ascii_case(name) { name.to_string() } else if title.to_lowercase().contains(&name.to_lowercase()) { title.to_string() } else { format!("{name} · {title}") };
        list.push(Subtitle { key: format!("s{index}"), label, language, picture });
    }
    let stem_length = Path::new(path).file_stem().map(|stem| stem.to_string_lossy().len()).unwrap_or(0);
    for (index, file) in beside(path).iter().enumerate() {
        // "Film.en.srt" -> "en"
        let name = file.file_stem().map(|stem| stem.to_string_lossy().to_string()).unwrap_or_default();
        let language = name.get(stem_length..).unwrap_or("").trim_matches('.').to_string();
        list.push(Subtitle { key: format!("x{index}"), label: format!("{} · file", language_name(&language)), language, picture: false });
    }
    list
}

/// One subtitle as WebVTT text, which is what browsers show. Pulled out of the
/// video (or converted from the file beside it) once, then kept.
pub fn subtitle_text(data_dir: &Path, id: i64, path: &str, key: &str) -> Option<Vec<u8>> {
    let size = std::fs::metadata(path).map(|data| data.len()).unwrap_or(0);
    let folder = data_dir.join("phone-subtitles");
    let kept = folder.join(format!("{id}-{size}-{key}.vtt"));
    if let Ok(text) = std::fs::read(&kept) {
        return Some(text);
    }
    let number = key.get(1..)?.parse::<usize>().ok()?;
    let mut command = Command::new("ffmpeg");
    command.args(["-nostdin", "-v", "error"]);
    match key.get(..1)? {
        "s" => command.args(["-i", path, "-map", &format!("0:s:{number}")]),
        "x" => command.arg("-i").arg(beside(path).get(number)?),
        _ => return None,
    };
    let output = command.args(["-f", "webvtt", "-"]).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    if !output.status.success() || !output.stdout.starts_with(b"WEBVTT") {
        return None;
    }
    let _ = std::fs::create_dir_all(&folder);
    let _ = std::fs::write(&kept, &output.stdout);
    Some(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlist_covers_the_whole_length() {
        let text = playlist(14.0, Pick::default());
        assert_eq!(text.matches(".ts").count(), 3);
        assert!(text.contains("#EXTINF:2.000,\n2.ts"));
        assert!(text.ends_with("#EXT-X-ENDLIST\n"));
    }
}
