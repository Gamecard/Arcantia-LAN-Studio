use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::path::{Path, PathBuf};

use arcantia_net::tls::normalize_fingerprint;
use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerEntry {
    pub name: String,
    pub address: String,
    pub fingerprint: String,
    pub username: String,
    pub password: String,
    #[serde(default = "default_true")]
    pub remember_password: bool,
}

impl Default for ServerEntry {
    fn default() -> Self {
        Self {
            name: String::new(),
            address: String::new(),
            fingerprint: String::new(),
            username: String::new(),
            password: String::new(),
            remember_password: true,
        }
    }
}

impl ServerEntry {
    pub fn pinned(&self) -> Option<String> {
        normalize_fingerprint(&self.fingerprint)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LauncherConfig {
    pub lang: String,
    pub selected: usize,
    pub servers: Vec<ServerEntry>,
    pub game_dir: String,
    pub server_dir: String,
}

impl Default for LauncherConfig {
    fn default() -> Self {
        let lan_ip = detect_lan_ip()
            .map(|ip| ip.to_string())
            .unwrap_or_else(|| "127.0.0.1".to_owned());
        let mut cfg = Self {
            lang: "de".to_owned(),
            selected: 0,
            servers: vec![ServerEntry {
                name: "Hogwarts LAN".to_owned(),
                address: format!("{lan_ip}:{}", arcantia_protocol::DEFAULT_PORT),
                fingerprint: String::new(),
                username: String::new(),
                password: String::new(),
                remember_password: true,
            }],
            game_dir: String::new(),
            server_dir: String::new(),
        };
        cfg.auto_detect_missing();
        cfg
    }
}

impl LauncherConfig {
    pub fn config_path() -> PathBuf {
        #[cfg(not(windows))]
        {
            if let Ok(exe) = std::env::current_exe()
                && let Some(exe_dir) = exe.parent()
            {
                for root in [Some(exe_dir), exe_dir.parent()].into_iter().flatten() {
                    let portable = root.join("launcher-config.toml");
                    if portable.is_file() || root.join("server").is_dir() {
                        return portable;
                    }
                }
            }
        }
        if let Some(dirs) = directories::ProjectDirs::from("", "", "arcantia") {
            return dirs.config_dir().join("studio-launcher.toml");
        }
        PathBuf::from("studio-launcher.toml")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        let mut cfg = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| toml::from_str::<Self>(&s).ok())
            .unwrap_or_default();
        if cfg.servers.is_empty() {
            cfg.servers = Self::default().servers;
            cfg.selected = 0;
        }
        if cfg.selected >= cfg.servers.len() {
            cfg.selected = 0;
        }
        cfg.auto_detect_missing();
        cfg
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("Ordner-Fehler: {e}"))?;
        }
        let text = toml::to_string_pretty(self).map_err(|e| format!("TOML-Fehler: {e}"))?;
        std::fs::write(&path, text).map_err(|e| format!("Speicher-Fehler: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    pub fn auto_detect_missing(&mut self) {
        if self.game_dir.trim().is_empty() || !Path::new(&self.game_dir).is_dir() {
            if let Some(p) = detect_game_dir() {
                self.game_dir = p.to_string_lossy().into_owned();
            }
        }
        if self.server_dir.trim().is_empty() || !server_bin_in(&self.server_dir).is_file() {
            if let Some(p) = detect_server_dir() {
                self.server_dir = p.to_string_lossy().into_owned();
            }
        }
    }
}

pub fn server_bin_in(dir: &str) -> PathBuf {
    let name = if cfg!(windows) {
        "arcantia-server.exe"
    } else {
        "arcantia-server"
    };
    Path::new(dir.trim()).join(name)
}

pub fn detect_lan_ip() -> Option<IpAddr> {
    let sock = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    sock.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    sock.local_addr()
        .ok()
        .map(|a| a.ip())
        .filter(|ip| !ip.is_unspecified() && !ip.is_loopback())
}

pub fn detect_game_dir() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    #[cfg(not(windows))]
    {
        if let Some(base) = directories::BaseDirs::new() {
            let h = base.home_dir();
            candidates.push(h.join(".local/share/Steam/steamapps/common/Hogwarts Legacy"));
            candidates.push(h.join(".steam/steam/steamapps/common/Hogwarts Legacy"));
        }
    }
    #[cfg(windows)]
    {
        for d in ['C', 'D', 'E', 'F', 'G'] {
            candidates.push(PathBuf::from(format!(
                r"{d}:\Program Files (x86)\Steam\steamapps\common\Hogwarts Legacy"
            )));
            candidates.push(PathBuf::from(format!(
                r"{d}:\SteamLibrary\steamapps\common\Hogwarts Legacy"
            )));
            candidates.push(PathBuf::from(format!(
                r"{d}:\Program Files\Epic Games\HogwartsLegacy"
            )));
        }
    }
    candidates
        .into_iter()
        .find(|p| p.join("Phoenix/Binaries/Win64/HogwartsLegacy.exe").is_file() || p.join("HogwartsLegacy.exe").is_file())
}

pub fn detect_server_dir() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("server"));
            if let Some(parent) = dir.parent() {
                candidates.push(parent.join("server"));
            }
            candidates.push(dir.to_path_buf());
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(base) = directories::BaseDirs::new() {
            candidates.push(base.home_dir().join("Arcantia/server"));
        }
    }
    candidates
        .into_iter()
        .find(|d| server_bin_in(&d.to_string_lossy()).is_file())
}

/// Datenordner, in den `session.json` geschrieben und aus dem `mod-status.json` gelesen wird.
pub fn mod_handoff_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        directories::ProjectDirs::from("", "", "arcantia").map(|d| d.data_local_dir().to_path_buf())
    }
    #[cfg(not(windows))]
    {
        let base = directories::BaseDirs::new()?;
        let pfx = base
            .home_dir()
            .join(".local/share/Steam/steamapps/compatdata/990080/pfx/drive_c/users/steamuser/AppData/Local/arcantia/data");
        Some(pfx)
    }
}
