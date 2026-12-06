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

struct Running {
    child: Child,
    folder: PathBuf,
    /// The piece this run of ffmpeg started from.
    first: u32,
    used: Instant,
    /// The latest piece the phone asked for.
    asked: u32,
    held: bool,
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
pub fn playlist(seconds: f64) -> String {
    let pieces = (seconds / f64::from(PIECE)).ceil().max(1.0) as u32;
    let mut text = format!("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:{PIECE}\n#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:VOD\n");
    for piece in 0..pieces {
        let long = (seconds - f64::from(piece * PIECE)).min(f64::from(PIECE)).max(0.1);
        text.push_str(&format!("#EXTINF:{long:.3},\n{piece}.ts\n"));
    }
    text.push_str("#EXT-X-ENDLIST\n");
    text
}

fn start(data_dir: &Path, id: i64, path: &str, first: u32) -> std::io::Result<Running> {
    let folder = data_dir.join("phone-stream").join(format!("{id}-{first}"));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder)?;
    let from = first * PIECE;
    let mut command = Command::new("ffmpeg");
    command
        .args(["-nostdin", "-loglevel", "error", "-ss", &from.to_string(), "-i", path])
        .args(["-map", "0:v:0", "-map", "0:a:0?", "-sn", "-dn"])
        // 720p H.264 with stereo AAC plays on every phone and converts faster than real time.
        .args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "23", "-profile:v", "high", "-level", "4.1"])
        .args(["-vf", "scale=-2:'min(720,ih)',format=yuv420p"])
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
    Ok(Running { child: command.spawn()?, folder, first, used: Instant::now(), asked: first, held: false })
}

fn newest(folder: &Path, first: u32) -> Option<u32> {
    std::fs::read_dir(folder).ok()?.flatten().filter_map(|entry| entry.file_name().to_string_lossy().strip_suffix(".ts")?.parse::<u32>().ok()).filter(|piece| *piece >= first).max()
}

enum Look {
    Ready(PathBuf),
    Wait,
    Gone,
}

fn look(data_dir: &Path, id: i64, path: &str, piece: u32) -> Look {
    let Ok(mut guard) = RUNNING.lock() else { return Look::Gone };
    let running = guard.get_or_insert_with(HashMap::new);
    running.retain(|other, run| *other == id || run.used.elapsed() < IDLE_LIMIT);
    if let Some(run) = running.get_mut(&id) {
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
    match start(data_dir, id, path, piece) {
        Ok(run) => {
            running.insert(id, run);
            Look::Wait
        }
        Err(_) => Look::Gone,
    }
}

/// The file holding one piece, converting it first if need be.
pub async fn piece(data_dir: &Path, id: i64, path: &str, piece: u32) -> Option<PathBuf> {
    let began = Instant::now();
    while began.elapsed() < WAIT_LIMIT {
        match look(data_dir, id, path, piece) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlist_covers_the_whole_length() {
        let text = playlist(14.0);
        assert_eq!(text.matches(".ts").count(), 3);
        assert!(text.contains("#EXTINF:2.000,\n2.ts"));
        assert!(text.ends_with("#EXT-X-ENDLIST\n"));
    }
}
