//! Checks for, and offers to install, the system video decoders the web view
//! needs to play trailers. The install runs through the desktop's own
//! administrator prompt (pkexec), so the app never sees a password.
use serde::Serialize;
use std::path::Path;
use std::process::Command;

const PLUGIN_DIRS: [&str; 4] =
    ["/usr/lib/gstreamer-1.0", "/usr/lib64/gstreamer-1.0", "/usr/lib/x86_64-linux-gnu/gstreamer-1.0", "/usr/lib/aarch64-linux-gnu/gstreamer-1.0"];
/// One plugin from each package: the decoders, and the stream parsers.
const NEEDED_PLUGINS: [&str; 2] = ["libgstlibav.so", "libgstvideoparsersbad.so"];

struct Installer {
    program: &'static str,
    args: &'static [&'static str],
    packages: &'static [&'static str],
}

const INSTALLERS: [Installer; 3] = [
    Installer { program: "pacman", args: &["-S", "--needed", "--noconfirm"], packages: &["gst-plugins-bad", "gst-libav"] },
    Installer { program: "apt-get", args: &["install", "-y"], packages: &["gstreamer1.0-plugins-bad", "gstreamer1.0-libav"] },
    Installer { program: "dnf", args: &["install", "-y"], packages: &["gstreamer1-plugins-bad-free", "gstreamer1-libav"] },
];

#[derive(Serialize)]
pub struct Status {
    ready: bool,
    #[serde(rename = "canInstall")]
    can_install: bool,
    packages: Vec<&'static str>,
}

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
}

fn installer() -> Option<&'static Installer> {
    INSTALLERS.iter().find(|candidate| on_path(candidate.program))
}

fn ready() -> bool {
    NEEDED_PLUGINS.iter().all(|plugin| PLUGIN_DIRS.iter().any(|dir| Path::new(dir).join(plugin).is_file()))
}

pub fn status() -> Status {
    let found = installer();
    Status { ready: ready(), can_install: found.is_some() && on_path("pkexec"), packages: found.map(|i| i.packages.to_vec()).unwrap_or_default() }
}

/// Installs the decoder packages after the system asks the user to approve it.
pub fn install() -> Result<(), String> {
    let found = installer().ok_or("This system's package manager is not one Voxreel knows how to use")?;
    if !on_path("pkexec") {
        return Err("No administrator prompt (pkexec) is available on this system".into());
    }
    let result = Command::new("pkexec").arg(found.program).args(found.args).args(found.packages).output().map_err(|e| e.to_string())?;
    match result.status.code() {
        Some(0) => Ok(()),
        Some(126) | Some(127) => Err("The install was not approved, so nothing was changed".into()),
        _ => Err(format!("The install did not finish: {}", String::from_utf8_lossy(&result.stderr).trim())),
    }
}
