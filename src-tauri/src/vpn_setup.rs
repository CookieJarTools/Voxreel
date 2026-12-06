//! Helps the user get a VPN going without leaving the app: installs a
//! provider's own app where the system's package manager offers it, and
//! imports a provider's WireGuard or OpenVPN config file into NetworkManager
//! so the tunnel can be switched on and off from Settings. Signing in to a
//! provider is always done in that provider's own app or website.
use serde::Serialize;
use std::path::Path;
use std::process::{Command, Stdio};

struct Provider {
    id: &'static str,
    name: &'static str,
    package: &'static str,
    launcher: &'static str,
    note: &'static str,
}

const PROVIDERS: [Provider; 2] = [
    Provider { id: "mullvad", name: "Mullvad VPN", package: "mullvad-vpn", launcher: "mullvad-vpn", note: "Paid. Sign in with your account number in its app." },
    Provider { id: "proton", name: "Proton VPN", package: "proton-vpn-gtk-app", launcher: "protonvpn-app", note: "Has a free plan, but that plan blocks torrent traffic." },
];

#[derive(Serialize)]
pub struct App {
    id: &'static str,
    name: &'static str,
    note: &'static str,
    installed: bool,
    #[serde(rename = "canInstall")]
    can_install: bool,
}

#[derive(Serialize)]
pub struct Tunnel {
    name: String,
    kind: String,
    active: bool,
}

#[derive(Serialize)]
pub struct Status {
    apps: Vec<App>,
    tunnels: Vec<Tunnel>,
    /// NetworkManager is present, so config files can be imported.
    #[serde(rename = "canImport")]
    can_import: bool,
}

fn text<E: std::fmt::Display>(error: E) -> String {
    error.to_string()
}

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
}

fn quiet(program: &str, args: &[&str]) -> bool {
    Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|status| status.success())
}

/// Whether the system's package manager can supply the package as it stands.
fn offered(package: &str) -> bool {
    on_path("pacman") && on_path("pkexec") && quiet("pacman", &["-Si", package])
}

fn nmcli(args: &[&str]) -> Result<String, String> {
    let output = Command::new("nmcli").args(args).output().map_err(|_| "NetworkManager is not available on this system".to_string())?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().trim_start_matches("Error: ").to_string())
    }
}

/// Splits one line of nmcli's terse output, where a literal colon is written "\:".
fn terse_fields(line: &str) -> Vec<String> {
    let mut fields = vec![String::new()];
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => fields.last_mut().unwrap().extend(chars.next()),
            ':' => fields.push(String::new()),
            other => fields.last_mut().unwrap().push(other),
        }
    }
    fields
}

fn tunnels() -> Vec<Tunnel> {
    let Ok(listing) = nmcli(&["-t", "-f", "NAME,TYPE,ACTIVE", "connection", "show"]) else {
        return Vec::new();
    };
    listing
        .lines()
        .map(terse_fields)
        .filter(|fields| fields.len() == 3 && matches!(fields[1].as_str(), "wireguard" | "vpn"))
        .map(|fields| Tunnel { name: fields[0].clone(), kind: if fields[1] == "wireguard" { "WireGuard".into() } else { "OpenVPN".into() }, active: fields[2] == "yes" })
        .collect()
}

pub fn status() -> Status {
    let apps = PROVIDERS
        .iter()
        .map(|p| {
            let installed = on_path(p.launcher);
            App { id: p.id, name: p.name, note: p.note, installed, can_install: !installed && offered(p.package) }
        })
        .collect();
    Status { apps, tunnels: tunnels(), can_import: on_path("nmcli") }
}

fn provider(id: &str) -> Result<&'static Provider, String> {
    PROVIDERS.iter().find(|p| p.id == id).ok_or_else(|| "Unknown VPN app".to_string())
}

/// Installs a provider's app after the system asks the user to approve it.
pub fn install_app(id: &str) -> Result<(), String> {
    let provider = provider(id)?;
    if !offered(provider.package) {
        return Err(format!("{} is not offered by this system's package manager", provider.name));
    }
    let result = Command::new("pkexec").args(["pacman", "-S", "--needed", "--noconfirm", provider.package]).output().map_err(text)?;
    match result.status.code() {
        Some(0) => Ok(()),
        Some(126) | Some(127) => Err("The install was not approved, so nothing was changed".into()),
        _ => Err(format!("The install did not finish: {}", String::from_utf8_lossy(&result.stderr).trim())),
    }
}

pub fn open_app(id: &str) -> Result<(), String> {
    let provider = provider(id)?;
    Command::new(provider.launcher).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|_| format!("{} could not be opened", provider.name))?;
    Ok(())
}

/// Adds a provider's config file to NetworkManager without switching it on.
pub fn import(path: &str) -> Result<String, String> {
    let file = Path::new(path);
    let kind = match file.extension().and_then(|e| e.to_str()).map(str::to_lowercase).as_deref() {
        Some("conf") => "wireguard",
        Some("ovpn") => "openvpn",
        _ => return Err("Choose a WireGuard .conf file or an OpenVPN .ovpn file from your VPN provider".into()),
    };
    let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    // WireGuard names its network interface after the file, and Linux caps that at 15 characters.
    if kind == "wireguard" && (stem.is_empty() || stem.len() > 15 || !stem.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')) {
        return Err("Rename the file to something short with only letters, numbers and dashes (15 characters at most, like myvpn.conf), then import it again".into());
    }
    let said = nmcli(&["connection", "import", "type", kind, "file", path])?;
    let name = said.split('\'').nth(1).unwrap_or(stem).to_string();
    // Imported tunnels are switched on by the user, never by themselves at login.
    let _ = nmcli(&["connection", "modify", "id", &name, "connection.autoconnect", "no"]);
    if kind == "wireguard" {
        let _ = nmcli(&["connection", "down", "id", &name]);
    }
    Ok(name)
}

fn known(name: &str) -> Result<(), String> {
    if tunnels().iter().any(|tunnel| tunnel.name == name) {
        Ok(())
    } else {
        Err("That VPN connection no longer exists".into())
    }
}

pub fn switch(name: &str, on: bool) -> Result<(), String> {
    known(name)?;
    nmcli(&["connection", if on { "up" } else { "down" }, "id", name]).map(|_| ())
}

/// Gets a VPN going without being asked: switches on the first connection
/// NetworkManager knows, or failing that opens an installed provider's app
/// (which connects by itself if it is set to). Says what it did.
pub fn start_any() -> Result<String, String> {
    let known = tunnels();
    if let Some(tunnel) = known.iter().find(|tunnel| tunnel.active) {
        return Ok(format!("{} is already on", tunnel.name));
    }
    for tunnel in &known {
        if nmcli(&["connection", "up", "id", &tunnel.name]).is_ok() {
            return Ok(format!("Switched on {}", tunnel.name));
        }
    }
    let app = PROVIDERS.iter().find(|p| on_path(p.launcher)).ok_or("No VPN connection or VPN app is set up")?;
    // Its app may already be open and merely disconnected; a second window would not help.
    if !quiet("pgrep", &["-f", app.launcher]) {
        open_app(app.id)?;
    }
    Ok(format!("Opened {}", app.name))
}

pub fn remove(name: &str) -> Result<(), String> {
    known(name)?;
    nmcli(&["connection", "delete", "id", name]).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::terse_fields;

    #[test]
    fn terse_lines_split_on_unescaped_colons() {
        assert_eq!(terse_fields("home:wireguard:yes"), ["home", "wireguard", "yes"]);
        assert_eq!(terse_fields(r"my\:vpn:vpn:no"), ["my:vpn", "vpn", "no"]);
    }
}
