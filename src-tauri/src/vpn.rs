//! Detects whether a VPN tunnel is up, so downloads can be held back without one.

use serde::Serialize;
use std::path::Path;

const SYS_NET: &str = "/sys/class/net";
const IFF_UP: u32 = 0x1;

#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct Tunnel {
    pub interface: String,
    pub kind: &'static str,
}

#[derive(Serialize, Clone, PartialEq)]
pub struct Status {
    pub active: bool,
    pub interface: Option<String>,
    pub kind: Option<&'static str>,
    /// Whether the user wants downloads held back while no VPN is up.
    pub required: bool,
    pub blocked: bool,
}

fn is_up(device: &Path) -> bool {
    let Ok(flags) = std::fs::read_to_string(device.join("flags")) else {
        return false;
    };
    let hex = flags.trim().trim_start_matches("0x");
    u32::from_str_radix(hex, 16).map(|bits| bits & IFF_UP != 0).unwrap_or(false)
}

/// WireGuard devices announce themselves; OpenVPN and most VPN apps use a
/// tun/tap device, which is the only kind of device that has `tun_flags`.
fn tunnel_kind(device: &Path) -> Option<&'static str> {
    let uevent = std::fs::read_to_string(device.join("uevent")).unwrap_or_default();
    if uevent.lines().any(|line| line.trim() == "DEVTYPE=wireguard") {
        return Some("WireGuard");
    }
    device.join("tun_flags").exists().then_some("tunnel")
}

/// Finds an active tunnel under a sysfs network directory. With `preferred`
/// set, only that interface counts, whatever type it is.
pub fn detect_in(sys_net: &Path, preferred: Option<&str>) -> Option<Tunnel> {
    let mut names: Vec<String> = std::fs::read_dir(sys_net)
        .ok()?
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name != "lo")
        .collect();
    names.sort();
    names.into_iter().find_map(|name| {
        let device = sys_net.join(&name);
        if !is_up(&device) {
            return None;
        }
        let kind = match preferred {
            Some(wanted) if wanted == name => tunnel_kind(&device).unwrap_or("chosen interface"),
            Some(_) => return None,
            None => tunnel_kind(&device)?,
        };
        Some(Tunnel { interface: name, kind })
    })
}

pub fn status(required: bool, preferred: Option<&str>) -> Status {
    let tunnel = detect_in(Path::new(SYS_NET), preferred.filter(|name| !name.is_empty()));
    Status {
        active: tunnel.is_some(),
        blocked: required && tunnel.is_none(),
        interface: tunnel.as_ref().map(|t| t.interface.clone()),
        kind: tunnel.map(|t| t.kind),
        required,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn fake_sysfs(test: &str, devices: &[(&str, &str, &str, bool)]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("voxreel-vpn-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for (name, flags, uevent, tun) in devices {
            let device = root.join(name);
            fs::create_dir_all(&device).unwrap();
            fs::write(device.join("flags"), flags).unwrap();
            fs::write(device.join("uevent"), uevent).unwrap();
            if *tun {
                fs::write(device.join("tun_flags"), "0x1001").unwrap();
            }
        }
        root
    }

    #[test]
    fn plain_network_cards_are_not_a_vpn() {
        let sys = fake_sysfs("plain", &[("lo", "0x9", "", false), ("enp4s0", "0x1003", "INTERFACE=enp4s0", false)]);
        assert_eq!(detect_in(&sys, None), None);
    }

    #[test]
    fn wireguard_device_that_is_up_counts() {
        let sys = fake_sysfs("wg", &[("enp4s0", "0x1003", "", false), ("wg0", "0x90c1", "DEVTYPE=wireguard\nINTERFACE=wg0", false)]);
        assert_eq!(detect_in(&sys, None), Some(Tunnel { interface: "wg0".into(), kind: "WireGuard" }));
    }

    #[test]
    fn tunnel_that_is_down_does_not_count() {
        let sys = fake_sysfs("down", &[("tun0", "0x1090", "", true)]);
        assert_eq!(detect_in(&sys, None), None);
    }

    #[test]
    fn tun_device_counts_as_tunnel() {
        let sys = fake_sysfs("tun", &[("tun0", "0x1091", "", true)]);
        assert_eq!(detect_in(&sys, None).unwrap().kind, "tunnel");
    }

    #[test]
    fn preferred_interface_excludes_other_tunnels() {
        let sys = fake_sysfs("pref", &[("tailscale0", "0x1091", "", true), ("wg0", "0x90c1", "DEVTYPE=wireguard", false)]);
        assert_eq!(detect_in(&sys, Some("wg0")).unwrap().interface, "wg0");
        assert_eq!(detect_in(&sys, Some("proton0")), None);
    }
}
