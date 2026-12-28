//! Settings that aren't secret. The login is kept in the system keychain.

use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub server: String,
    /// Tried when `server` can't be reached, e.g. the address at home.
    pub alternate: String,
    /// Identifies this installation to Jellyfin.
    pub device_id: String,
}

impl Settings {
    pub fn load(file: &Path) -> Result<Self> {
        match std::fs::read(file) {
            Ok(b) => serde_json::from_slice(&b).with_context(|| format!("cannot read {}", file.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("cannot read {}", file.display())),
        }
    }

    pub fn save(&self, file: &Path) -> Result<()> {
        let new = file.with_extension("json.new");
        std::fs::write(&new, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&new, file).with_context(|| format!("cannot write {}", file.display()))
    }

    pub fn addresses(&self) -> impl Iterator<Item = &str> {
        [self.server.as_str(), self.alternate.as_str()].into_iter().filter(|a| !a.is_empty())
    }
}

/// Adds "http://" if it was left out, and removes a trailing slash.
pub fn clean_address(s: &str) -> String {
    let s = s.trim().trim_end_matches('/');
    if s.is_empty() || s.contains("://") { s.to_string() } else { format!("http://{s}") }
}

/// True for an address that can be reached only through Tailscale.
pub fn is_tailscale(address: &str) -> bool {
    let host = address.split_once("://").map_or(address, |(_, rest)| rest).split(['/', ':']).next().unwrap_or_default();
    match host.parse::<std::net::Ipv4Addr>() {
        Ok(ip) => ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1]),
        Err(_) => host.to_ascii_lowercase().ends_with(".ts.net"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_tailscale_addresses() {
        for a in ["http://100.64.0.1:8096", "100.127.255.254", "https://music.tail1234.ts.net/jellyfin"] {
            assert!(is_tailscale(a), "{a}");
        }
        for a in ["http://100.128.0.1:8096", "http://192.168.1.5:8096", "http://music:8096", "https://ts.net.example", ""] {
            assert!(!is_tailscale(a), "{a}");
        }
    }

    #[test]
    fn cleans_addresses() {
        assert_eq!(clean_address(" server:8096/ "), "http://server:8096");
        assert_eq!(clean_address("https://music.example/"), "https://music.example");
        assert_eq!(clean_address(""), "");
        let s = Settings { server: "a".into(), ..Default::default() };
        assert_eq!(s.addresses().collect::<Vec<_>>(), ["a"]);
    }
}
