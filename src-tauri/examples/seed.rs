//! Development tool: seeds one local folder over loopback so the download
//! flow can be tested on a single machine without any tracker or indexer.
//!
//! Usage: cargo run --example seed -- <folder> <torrent-file-to-write> <port> [upload-limit-in-bytes-per-second] [tracker-address]

use librqbit::limits::LimitsConfig;
use librqbit::{CreateTorrentOptions, ListenerOptions, Session, SessionOptions};
use std::num::NonZeroU32;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let usage = "usage: seed <folder> <torrent-file-to-write> <port>";
    let folder = PathBuf::from(args.next().ok_or_else(|| anyhow::anyhow!(usage))?);
    let torrent_file = PathBuf::from(args.next().ok_or_else(|| anyhow::anyhow!(usage))?);
    let port: u16 = args.next().ok_or_else(|| anyhow::anyhow!(usage))?.parse()?;

    // A limit makes a loopback transfer slow enough to watch its progress.
    let upload_bps = args.next().and_then(|limit| limit.parse::<u32>().ok()).and_then(NonZeroU32::new);

    // A tracker written into the torrent lets a restarted downloader find this seeder again.
    let trackers: Vec<String> = args.next().into_iter().collect();

    let options = SessionOptions {
        ratelimits: LimitsConfig { upload_bps, download_bps: None },
        dht: None,
        disable_trackers: true,
        disable_local_service_discovery: true,
        persistence: None,
        listen: Some(ListenerOptions {
            listen_addr: SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
            ..Default::default()
        }),
        ..Default::default()
    };
    let parent = folder.parent().ok_or_else(|| anyhow::anyhow!("folder has no parent"))?.to_path_buf();
    let session = Session::new_with_opts(parent, options).await?;
    let create = CreateTorrentOptions { name: None, trackers, piece_length: None };
    let (created, _handle) = session
        .create_and_serve_torrent(&folder, create)
        .await
        .map_err(|error| anyhow::anyhow!("could not seed: {error:?}"))?;
    std::fs::write(&torrent_file, created.as_bytes()?)?;
    println!("seeding {} on 127.0.0.1:{port}", folder.display());
    std::future::pending::<()>().await;
    Ok(())
}
