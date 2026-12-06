//! A tiny loopback page that wraps a YouTube trailer embed. YouTube refuses
//! embeds from pages without a web address, which is what the app's own pages
//! have, so previews are framed through http://127.0.0.1 instead.
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};

const PAGE: &str = r#"<!doctype html><meta charset="utf-8"><meta name="referrer" content="strict-origin-when-cross-origin">
<style>html,body{margin:0;height:100%;background:#000;overflow:hidden}iframe{position:absolute;left:0;top:-64px;width:100%;height:calc(100% + 128px);border:0;pointer-events:none}</style>
<div id="player"></div>
<script>
// The card only reveals the preview once the video is really playing, and
// drops it if YouTube refuses, so each step is reported to the app's page.
const tell = (state) => { parent.postMessage({ voxreelTrailer: state }, "*"); fetch("/log/" + state).catch(() => {}); };
// The frame is taller than the page, so YouTube's title bar and logo, which
// sit at the top and bottom of its player, fall outside what is shown.
let player = null;
let wantSound = false;
let unmutedAt = 0;
function applySound() {
  if (!player || !player.unMute) return;
  if (wantSound) { player.unMute(); player.setVolume(70); unmutedAt = Date.now(); } else { player.mute(); }
}
addEventListener("message", (event) => {
  const command = event.data && event.data.voxreelCommand;
  if (command === "unmute" || command === "mute") { wantSound = command === "unmute"; applySound(); }
});
function onYouTubeIframeAPIReady() {
  player = new YT.Player("player", {
    host: "https://www.youtube-nocookie.com",
    videoId: "{id}",
    playerVars: { autoplay: 1, mute: 1, controls: 0, playsinline: 1, rel: 0, iv_load_policy: 3, disablekb: 1, fs: 0, start: 5 },
    events: {
      onReady: (event) => { event.target.mute(); event.target.playVideo(); tell("ready"); },
      onStateChange: (event) => {
        if (event.data === 1) tell("playing");
        if (event.data === 0) tell("ended");
        // Paused right after sound was switched on: sound is not allowed here, so carry on silently.
        if (event.data === 2 && wantSound && Date.now() - unmutedAt < 2500) { wantSound = false; player.mute(); player.playVideo(); tell("silenced"); }
      },
      onError: (event) => tell("error" + event.data),
    },
  });
}
tell("loaded");
</script>
<script src="https://www.youtube.com/iframe_api" onerror="tell('blocked')"></script>"#;

/// YouTube ids are short and use a fixed alphabet; anything else is refused.
pub fn valid_id(id: &str) -> bool {
    (6..=20).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn answer(mut stream: TcpStream) {
    let mut line = String::new();
    if BufReader::new(&stream).read_line(&mut line).is_err() {
        return;
    }
    let path = line.split_whitespace().nth(1).unwrap_or("");
    let id = path.strip_prefix("/t/").unwrap_or("");
    if let Some(state) = path.strip_prefix("/log/") {
        if cfg!(debug_assertions) {
            eprintln!("trailer: {}", state.chars().filter(char::is_ascii_alphanumeric).take(16).collect::<String>());
        }
        let _ = stream.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n");
        return;
    }
    let response = if line.starts_with("GET ") && valid_id(id) {
        let body = PAGE.replace("{id}", id);
        format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    } else {
        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
    };
    let _ = stream.write_all(response.as_bytes());
}

/// Starts the page on a free loopback port and returns that port.
pub fn start() -> Option<u16> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).ok()?;
    let port = listener.local_addr().ok()?.port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            answer(stream);
        }
    });
    Some(port)
}

#[cfg(test)]
mod tests {
    use super::valid_id;

    #[test]
    fn only_plain_youtube_ids_pass() {
        assert!(valid_id("dQw4w9WgXcQ"));
        assert!(!valid_id("abc"));
        assert!(!valid_id("abc\"><script>"));
        assert!(!valid_id("../../etc/passwd"));
    }
}
