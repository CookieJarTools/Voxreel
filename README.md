# Voxreel

A local media library and player for Linux: browse your movies and shows as poster rows, keep a list of favourites, and play anything mpv can play with built-in controls.

Voxreel ships with no media, no sources and no indexers. It only reads the folders you point it at.

## Requirements

- Rust (stable) and Node.js
- `mpv` (with its development library), `webkit2gtk-4.1`, `gtk3`

On Arch: `pacman -S mpv webkit2gtk-4.1 gtk3`

Hover trailers play inside the web view, which needs GStreamer's extra decoders (`gst-plugins-bad` and `gst-libav` on Arch). If they are missing, Settings shows an Install video support button that installs them through the system's own administrator prompt.

## Run

```bash
npm install
npm run dev
```

On first start Voxreel asks for your films and shows folders (and, optionally, a TMDB key) and reads them straight away. After that it rescans by itself each time it starts and whenever a folder is added.

To install it as a normal app instead of running from source: `cargo build --release` in `src-tauri`, copy `target/release/voxreel` to `~/.local/bin/`, and add a `.desktop` entry pointing at it.

Artwork, genres and descriptions are optional and need a free TMDB API key, entered in Settings. Scans send each title's name and year to TMDB. This product uses the TMDB API but is not endorsed or certified by TMDB.

## Ratings and suggestions

Each title's page has three ratings: Not for me, I like this, Love this. Home then shows:

- **Suggested for you**: unwatched titles in your library, ranked by how well their genres fit what you rated, listed and watched, with a match percentage. Your own rating counts most, then Want to watch, then having watched it. Titles marked Not for me pull their genres down and never seed suggestions.
- **You might like**: titles you do not have, built from TMDB's "people who liked this also liked" lists for your best-rated titles. Titles recommended by several of your favourites rank higher. Needs a TMDB key.

- **New episodes out**: series in your library whose latest broadcast episode (according to TMDB) is newer than the latest one you have. The title's page then has a button that searches your indexers for exactly that episode. Checked each time the library loads; nothing is downloaded by itself.
- **Missing episodes**: in a series' episode list, broadcast episodes you do not have (gaps, or later ones in a season you have part of) are listed in place with a Find sources button that searches for exactly that episode.
- **Cast**: a title's page lists its cast (from TMDB); choosing someone shows the films and series they have been in, marking the ones you have.
- **Find something new**: TMDB's own charts (trending shows and films this week, popular anime, top rated), minus what you already have, on Home and on the Shows, Films and Anime tabs. Needs a TMDB key.

- **Discover**: its own page with those suggestions and charts, plus chips for streaming platforms (Netflix, Prime Video, Disney+, Apple TV, HBO and others) listing each one's popular and top rated series and the popular films on it in your country. Every title there is one you do not have; open it to find sources.

Resting the pointer on a card plays its trailer in the enlarged card, and a title's page plays it behind the heading (found through TMDB, played from YouTube; can be turned off in Settings). Trailers play with sound; each has a mute button and the choice is remembered. Needs a TMDB key.

## Anime

Titles TMDB lists as animation with Japanese as the original language are treated as anime. They get their own tab, a Home row and a search filter, and source searches for anime series also ask indexers for their anime category. This needs a TMDB key; anime stays in your normal films and shows folders.

## Folder layout

Voxreel understands the usual naming:

```
Movies/Title (Year)/Title (Year).mkv
Shows/Show Name (Year)/Season 01/Show Name - S01E02.mkv
```

Release-style names such as `Some.Title.2021.1080p.mkv` and `Show.3x07.mkv` are also recognised.

## Keyboard (while playing)

Space or K play/pause · ←/→ skip back 10 s / forward 30 s · F fullscreen · Z picture size (Fit, Zoom to hide black bars, Fill) · M mute · N next episode · Esc back to library

A mouse's back and forward buttons (and Alt+←/→) move through the pages visited, and close the player or the sources panel when one is open.

## Finding and downloading titles

Voxreel ships with no sources and no indexers. To search for titles you do not have, point it at your own [Prowlarr](https://prowlarr.com) in Settings (address and API key); results come only from the indexers you configured there. What you download is your responsibility.

- If you have no Prowlarr, Settings offers to install it: the official release is downloaded from Prowlarr's GitHub releases into Voxreel's own folder, checked against its published checksum, and run only while Voxreel is open. A Prowlarr already on the computer is detected and its address and key are read for you. Settings then has a Choose indexers list: Prowlarr's own catalogue of indexers for films and shows that need no account, with nothing preselected. Voxreel adds the ones you tick; indexers that need an account are added in Prowlarr's page.
- Downloads are staged in a hidden `.voxreel-downloads` folder inside the library folder, then hard-linked into place under Plex-style names.
- When a download finishes, its torrent is closed straight away: it stops uploading and its staging folder is deleted, leaving only the library copy. If nothing in a download could be filed, its files are kept in the staging folder.
- Voxreel only downloads. It never uploads to other peers, opens no listening port, and does not announce itself on the local network. It asks only for the video and subtitle files in a torrent. Because torrent pieces overlap file boundaries, fragments of other files (or the whole of a very small one) can land in the hidden staging folder while a download runs; they are never opened, never filed into the library, and are deleted with the staging folder when the download finishes.
- A series download that also contains films (a folder or file name saying movie or film, or a year in the name) files those into the films folder. Specials and OVAs are filed under the series as a Specials season, and so is any other full-length video that is not a numbered episode, so nothing worth watching is dropped. Samples, trailers, extras and creditless openings and endings are not kept.
- A waiting or paused download has a Download first button: it starts at once, and if every place is taken the most recently started download waits instead.
- A downloaded file is only filed into the library if its contents really are video (its first bytes are checked against the common video container formats). A program renamed to look like a film is refused and deleted. Releases whose name or size make them look fake are flagged before you download.
- The sources panel lists the best twelve releases with a Show more button for the rest. For a series it has a season picker listing the seasons TMDB knows of, an episode picker for searching one episode (a list, or a number box for seasons longer than 40 episodes; for anime the search also tries straight-through numbering such as "Title - 28"), and a Full seasons only switch that hides single-episode releases (judged from the release name), and a series already in the library has a Get more episodes button. Any number of releases can be chosen, for one title or several: a set number download at a time (two unless changed on the Downloads page, up to six) and the rest wait in a queue. The Downloads page lists them all; each can be paused, resumed or removed, and there are Pause all and Resume all buttons. A paused download keeps what it has, gives its place to the next one waiting, and stays paused across restarts.
- A download that fails stays listed with what went wrong, and can be retried or dismissed (dismissing deletes whatever it left in staging).
- Settings has a VPN section: import a provider's WireGuard (`.conf`) or OpenVPN (`.ovpn`) file into NetworkManager and switch it on and off there, or install a provider's own app where the system's package manager offers it (Mullvad, Proton VPN). Voxreel includes no VPN service; signing in happens in the provider's app or website.
- By default downloads are blocked unless a VPN tunnel (WireGuard, or an OpenVPN-style tun device) is up, and the torrent engine is bound to that interface. Running downloads pause if the VPN drops and resume when it returns. If you also run another tunnel such as Tailscale, name your VPN interface in Settings.

## Browser preview

Serving `ui/` from any static web server (for example `python3 -m http.server --directory ui`) opens the interface with an invented demo catalogue. Online search, the sources panel and downloads are simulated there; nothing is searched or downloaded.

## Development

- `cargo test` in `src-tauri` runs the unit tests (filename parsing, VPN detection, release ranking, filing).
- `VOXREEL_DATA_DIR=/some/path` keeps the library database in another folder.
- `cargo run --example seed -- <folder> <torrent-file> <port> [upload-limit]` seeds a local folder over loopback, and debug builds connect to the peers listed in `VOXREEL_DEV_PEERS`, so the download flow can be tested on one machine.
- Debug builds use `VOXREEL_TMDB_API` as the TMDB address, so a stand-in server can be used for testing.
- Debug builds run the JavaScript in `VOXREEL_DEV_EVAL` once the page has loaded, for driving the UI from a terminal.

## Layout

- `ui/` — the interface (plain HTML, CSS and JavaScript, no build step)
- `src-tauri/src/scanner.rs` — filename parsing
- `src-tauri/src/db.rs` — SQLite library, favourites and watch progress
- `src-tauri/src/tmdb.rs` — artwork, descriptions, recommendations and trailers
- `src-tauri/src/trailer.rs` — loopback page that frames a YouTube trailer
- `ui/suggest.js` — taste profile and match scoring
- `src-tauri/src/player.rs` — mpv video surface underneath the web view
- `src-tauri/src/plex.rs` — watch-state sync with Plex
- `src-tauri/src/prowlarr.rs`, `release.rs` — release search and ranking
- `src-tauri/src/indexer_setup.rs` — finding or installing Prowlarr
- `src-tauri/src/vpn_setup.rs` — importing VPN config files and installing provider apps
- `src-tauri/src/downloads.rs`, `vpn.rs`, `organise.rs` — downloads, the VPN guard and filing into the library

## Licence

[PolyForm Shield 1.0.0](LICENSE). Use it for anything you like, except to provide a product that competes with Voxreel itself.
