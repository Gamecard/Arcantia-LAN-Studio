use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::path::{Path, PathBuf};

use arcantia_net::tls::normalize_fingerprint;
use serde::{Deserialize, Serialize};

use crate::i18n;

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
        if let Some(norm) = normalize_game_dir(&self.game_dir) {
            self.game_dir = norm.to_string_lossy().into_owned();
        } else if let Some(p) = detect_game_dir() {
            self.game_dir = p.to_string_lossy().into_owned();
        }
        if (self.server_dir.trim().is_empty() || !server_bin_in(&self.server_dir).is_file())
            && let Some(p) = detect_server_dir()
        {
            self.server_dir = p.to_string_lossy().into_owned();
        }
    }
}

/// Liefert alle Suchpfade für optionale Custom-Locales (`<lang>.json` für Launcher, `<lang>.toml` für In-Game-HUD)
/// in aufsteigender Überschreibungs-Priorität.
pub fn custom_locale_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut push_unique = |p: PathBuf| {
        if !dirs.contains(&p) {
            dirs.push(p);
        }
    };

    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        if let Some(grand) = parent.parent() {
            push_unique(grand.join("locales"));
        }
        push_unique(parent.join("locales"));
    }
    // Bisheriger Pfad (Abwärtskompatibilität)
    if let Some(legacy) = directories::ProjectDirs::from("org", "arcantia", "launcher") {
        push_unique(legacy.config_dir().join("locales"));
    }
    // Einheitlicher Arcantia-Konfigurationspfad (wie LauncherConfig::config_path)
    if let Some(proj) = directories::ProjectDirs::from("", "", "arcantia") {
        push_unique(proj.config_dir().join("locales"));
    }
    dirs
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

/// Prüft, ob ein Ordner eine gültige Hogwarts-Legacy-Installation enthält.
pub fn is_valid_game_dir(p: &Path) -> bool {
    p.join("Phoenix/Binaries/Win64/HogwartsLegacy.exe").is_file()
        || p.join("HogwartsLegacy.exe").is_file()
}

/// Akzeptiert flexibel den Spiel-Hauptordner (`Hogwarts Legacy`), `Phoenix/Binaries/Win64`,
/// die direkte `HogwartsLegacy.exe` oder einen übergeordneten `SteamLibrary`/`steamapps/common`-Ordner.
pub fn normalize_game_dir(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim().trim_matches('"').trim_matches('\'').trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut p = if let Some(rest) = trimmed.strip_prefix("~/")
        && let Some(base) = directories::BaseDirs::new()
    {
        base.home_dir().join(rest)
    } else {
        PathBuf::from(trimmed)
    };

    if p.is_file() {
        let is_hl_exe = p
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("HogwartsLegacy.exe"));
        if !is_hl_exe {
            return None;
        }
        p = p.parent()?.to_path_buf();
    }

    // Falls jemand `.../Hogwarts Legacy/Phoenix/Binaries/Win64` ausgewählt hat, zum Hauptordner aufsteigen
    if p.join("HogwartsLegacy.exe").is_file()
        && let Some(root) = p.ancestors().nth(3)
        && root
            .join("Phoenix/Binaries/Win64/HogwartsLegacy.exe")
            .is_file()
    {
        return Some(root.to_path_buf());
    }

    if is_valid_game_dir(&p) {
        return Some(p);
    }

    // Übergeordnete Ordner (z. B. `common`, `steamapps` oder `SteamLibrary`) bequem auflösen
    for sub in [
        "Hogwarts Legacy",
        "HogwartsLegacy",
        "common/Hogwarts Legacy",
        "steamapps/common/Hogwarts Legacy",
    ] {
        let cand = p.join(sub);
        if is_valid_game_dir(&cand) {
            return Some(cand);
        }
    }

    for acf_dir in [p.clone(), p.join("steamapps")] {
        let acf = acf_dir.join("appmanifest_990080.acf");
        if let Ok(text) = std::fs::read_to_string(&acf)
            && let Some(install_dir) = parse_acf_installdir(&text)
        {
            let cand = acf_dir.join("common").join(install_dir);
            if is_valid_game_dir(&cand) {
                return Some(cand);
            }
        }
    }

    None
}

fn extract_vdf_kv(line: &str) -> Option<(String, String)> {
    let mut parts = Vec::with_capacity(2);
    let mut chars = line.trim().chars();
    while let Some(ch) = chars.next() {
        if ch == '"' {
            let mut val = String::new();
            while let Some(c) = chars.next() {
                if c == '\\' {
                    match chars.next() {
                        Some('\\') => val.push('\\'),
                        Some('"') => val.push('"'),
                        Some('n') => val.push('\n'),
                        Some('t') => val.push('\t'),
                        Some(other) => {
                            val.push('\\');
                            val.push(other);
                        }
                        None => val.push('\\'),
                    }
                } else if c == '"' {
                    break;
                } else {
                    val.push(c);
                }
            }
            parts.push(val);
            if parts.len() == 2 {
                return Some((parts.remove(0), parts.remove(0)));
            }
        }
    }
    None
}

/// Liest alle Bibliotheks-Wurzelpfade aus Steams `libraryfolders.vdf` (neues & altes VDF-Format).
pub fn parse_vdf_library_paths(vdf_text: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for line in vdf_text.lines() {
        let Some((key, val)) = extract_vdf_kv(line) else {
            continue;
        };
        let trimmed = val.trim();
        if trimmed.is_empty() {
            continue;
        }
        let is_new_fmt = key.eq_ignore_ascii_case("path");
        let is_legacy_fmt = !key.is_empty()
            && key.chars().all(|c| c.is_ascii_digit())
            && (trimmed.contains('/') || trimmed.contains('\\'));
        if is_new_fmt || is_legacy_fmt {
            out.push(PathBuf::from(trimmed));
        }
    }
    out
}

/// Liest `"installdir"` aus `appmanifest_990080.acf`.
pub fn parse_acf_installdir(acf_text: &str) -> Option<String> {
    for line in acf_text.lines() {
        if let Some((key, val)) = extract_vdf_kv(line)
            && key.eq_ignore_ascii_case("installdir")
            && !val.trim().is_empty()
        {
            return Some(val.trim().to_owned());
        }
    }
    None
}

#[cfg(windows)]
fn is_fixed_drive(letter: char) -> bool {
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    const DRIVE_FIXED: u32 = 3;
    let root: [u16; 4] = [letter as u16, u16::from(b':'), u16::from(b'\\'), 0];
    unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_FIXED }
}

#[cfg(windows)]
fn win_query_steam_roots() -> Vec<PathBuf> {
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, REG_EXPAND_SZ, REG_SZ, RegCloseKey,
        RegOpenKeyExW, RegQueryValueExW,
    };

    fn read_reg_str(root: HKEY, subkey: &str, value_name: &str) -> Option<String> {
        let sub_w: Vec<u16> = subkey.encode_utf16().chain(Some(0)).collect();
        let val_w: Vec<u16> = value_name.encode_utf16().chain(Some(0)).collect();
        unsafe {
            let mut hkey: HKEY = std::ptr::null_mut();
            if RegOpenKeyExW(root, sub_w.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
                return None;
            }
            let mut kind: u32 = 0;
            let mut buf = vec![0u16; 520];
            let mut byte_len: u32 = (buf.len() * 2) as u32;
            let status = RegQueryValueExW(
                hkey,
                val_w.as_ptr(),
                std::ptr::null(),
                &mut kind,
                buf.as_mut_ptr().cast::<u8>(),
                &mut byte_len,
            );
            RegCloseKey(hkey);
            if status != 0 || (kind != REG_SZ && kind != REG_EXPAND_SZ) {
                return None;
            }
            let u16_len = (byte_len as usize / 2).min(buf.len());
            let slice = &buf[..u16_len];
            let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
            let s = String::from_utf16_lossy(&slice[..end]).trim().to_owned();
            if s.is_empty() { None } else { Some(s) }
        }
    }

    let mut out = Vec::new();
    for (hive, key, val) in [
        (HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath"),
        (HKEY_CURRENT_USER, r"Software\Valve\Steam", "InstallPath"),
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\WOW6432Node\Valve\Steam",
            "InstallPath",
        ),
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\Valve\Steam", "InstallPath"),
    ] {
        if let Some(p) = read_reg_str(hive, key, val) {
            out.push(PathBuf::from(p.replace('/', "\\")));
        }
    }
    out
}

fn discover_steam_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for var in ["STEAM_DIR", "STEAM_COMPAT_CLIENT_INSTALL_PATH"] {
        if let Ok(v) = std::env::var(var)
            && !v.trim().is_empty()
        {
            roots.push(PathBuf::from(v.trim()));
        }
    }

    #[cfg(not(windows))]
    {
        if let Some(base) = directories::BaseDirs::new() {
            let h = base.home_dir();
            roots.push(h.join(".local/share/Steam"));
            roots.push(h.join(".steam/steam"));
            roots.push(h.join(".steam/root"));
            roots.push(h.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"));
            roots.push(h.join("snap/steam/common/.local/share/Steam"));
        }
    }

    #[cfg(windows)]
    {
        roots.extend(win_query_steam_roots());
        for d in ('C'..='Z').filter(|&d| is_fixed_drive(d)) {
            for rel in [
                r"Program Files (x86)\Steam",
                r"Program Files\Steam",
                r"Steam",
                r"SteamLibrary",
                r"Games\Steam",
                r"Spiele\Steam",
            ] {
                let cand = PathBuf::from(format!(r"{d}:\{rel}"));
                if cand.is_dir() {
                    roots.push(cand);
                }
            }
        }
    }

    roots
}

/// Ermittelt alle `steamapps`-Verzeichnisse (inkl. zusätzlicher Laufwerke aus `libraryfolders.vdf`).
pub fn discover_steam_libraries() -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut libraries = Vec::new();

    let mut push_steamapps = |steam_root: PathBuf| {
        let sa = if steam_root
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("steamapps"))
        {
            steam_root
        } else {
            steam_root.join("steamapps")
        };
        if sa.is_dir() {
            let key = std::fs::canonicalize(&sa).unwrap_or_else(|_| sa.clone());
            if seen.insert(key) {
                libraries.push(sa);
            }
        }
    };

    let roots = discover_steam_roots();
    for root in &roots {
        push_steamapps(root.clone());
        for vdf_rel in ["steamapps/libraryfolders.vdf", "config/libraryfolders.vdf"] {
            let vdf_path = root.join(vdf_rel);
            if let Ok(vdf_text) = std::fs::read_to_string(&vdf_path) {
                for lib_root in parse_vdf_library_paths(&vdf_text) {
                    push_steamapps(lib_root);
                }
            }
        }
    }

    libraries
}

fn normalize_win_path_key(raw: &str) -> String {
    raw.trim()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

fn url_encode_epic_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub(crate) fn parse_epic_manifest_launch_uri(
    manifest_json: &str,
    target_game_dir: &Path,
) -> Option<String> {
    let val = serde_json::from_str::<serde_json::Value>(manifest_json).ok()?;
    let loc = val.get("InstallLocation")?.as_str()?.trim();
    if loc.is_empty() {
        return None;
    }
    let target_str = target_game_dir.to_string_lossy();
    let same_dir = normalize_win_path_key(loc) == normalize_win_path_key(&target_str)
        || (std::fs::canonicalize(loc).ok().is_some()
            && std::fs::canonicalize(loc).ok() == std::fs::canonicalize(target_game_dir).ok());
    if !same_dir {
        return None;
    }

    let ns = val.get("CatalogNamespace")?.as_str()?.trim();
    let item = val.get("CatalogItemId")?.as_str()?.trim();
    let app = val.get("AppName")?.as_str()?.trim();
    if ns.is_empty() || item.is_empty() || app.is_empty() {
        return None;
    }
    Some(format!(
        "com.epicgames.launcher://apps/{}%3A{}%3A{}?action=launch&silent=true",
        url_encode_epic_segment(ns),
        url_encode_epic_segment(item),
        url_encode_epic_segment(app),
    ))
}

/// Sucht auf Windows in den Epic-`.item`-Manifesten nach einer zum `game_dir` passenden Installation
/// und gibt deren `com.epicgames.launcher://apps/<ns>%3A<item>%3A<app>?action=launch&silent=true`-URI zurück.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn detect_epic_launch_uri_for_dir(game_dir: &Path) -> Option<String> {
    if game_dir.as_os_str().is_empty() {
        return None;
    }
    #[cfg(windows)]
    {
        let prog_data =
            std::env::var("PROGRAMDATA").unwrap_or_else(|_| r"C:\ProgramData".into());
        let manifests = PathBuf::from(prog_data).join(r"Epic\EpicGamesLauncher\Data\Manifests");
        let entries = std::fs::read_dir(&manifests).ok()?;
        let normalized_target = normalize_game_dir(&game_dir.to_string_lossy())
            .unwrap_or_else(|| game_dir.to_path_buf());
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("item") {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(&path)
                && let Some(uri) = parse_epic_manifest_launch_uri(&text, &normalized_target)
            {
                return Some(uri);
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        let _ = parse_epic_manifest_launch_uri("", game_dir);
        None
    }
}

#[cfg(windows)]
fn detect_epic_game_dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let prog_data = std::env::var("PROGRAMDATA").unwrap_or_else(|_| r"C:\ProgramData".into());
    let manifests = PathBuf::from(prog_data).join(r"Epic\EpicGamesLauncher\Data\Manifests");
    if let Ok(entries) = std::fs::read_dir(&manifests) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("item") {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(&path)
                && let Ok(val) = serde_json::from_str::<serde_json::Value>(&text)
                && let Some(loc) = val.get("InstallLocation").and_then(|v| v.as_str())
            {
                let p = PathBuf::from(loc);
                if is_valid_game_dir(&p) {
                    out.push(p);
                }
            }
        }
    }
    for d in ('C'..='Z').filter(|&d| is_fixed_drive(d)) {
        for rel in [
            r"Program Files\Epic Games\HogwartsLegacy",
            r"Epic Games\HogwartsLegacy",
            r"Games\Hogwarts Legacy",
            r"Games\HogwartsLegacy",
        ] {
            let p = PathBuf::from(format!(r"{d}:\{rel}"));
            if is_valid_game_dir(&p) {
                out.push(p);
            }
        }
    }
    out
}

pub fn detect_game_dir() -> Option<PathBuf> {
    for steamapps in discover_steam_libraries() {
        let acf = steamapps.join("appmanifest_990080.acf");
        if let Ok(acf_text) = std::fs::read_to_string(&acf)
            && let Some(install_dir) = parse_acf_installdir(&acf_text)
        {
            let cand = steamapps.join("common").join(install_dir);
            if is_valid_game_dir(&cand) {
                return Some(cand);
            }
        }
        let default_common = steamapps.join("common/Hogwarts Legacy");
        if is_valid_game_dir(&default_common) {
            return Some(default_common);
        }
    }

    #[cfg(windows)]
    {
        if let Some(p) = detect_epic_game_dirs().into_iter().next() {
            return Some(p);
        }
    }

    None
}

pub fn detect_server_dir() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("server"));
        if let Some(parent) = dir.parent() {
            candidates.push(parent.join("server"));
        }
        candidates.push(dir.to_path_buf());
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

pub fn steamapps_ancestor(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .find(|a| {
            a.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("steamapps"))
        })
        .map(Path::to_path_buf)
}

#[cfg(not(windows))]
fn resolve_linux_handoff_with_env(
    compat_data_env: Option<&str>,
    game_dir: &str,
    steam_libraries: &[PathBuf],
    fallback_home: Option<&Path>,
) -> Option<PathBuf> {
    const REL: &str = "pfx/drive_c/users/steamuser/AppData/Local/arcantia/data";

    if let Some(compat) = compat_data_env
        && !compat.trim().is_empty()
    {
        let cd = PathBuf::from(compat.trim());
        if cd.join("pfx/system.reg").is_file() {
            return Some(cd.join(REL));
        }
    }

    let mut candidate_steamapps: Vec<PathBuf> = Vec::new();
    if !game_dir.trim().is_empty()
        && let Some(sa) = steamapps_ancestor(Path::new(game_dir.trim()))
    {
        candidate_steamapps.push(sa);
    }
    candidate_steamapps.extend(steam_libraries.iter().cloned());
    if let Some(home) = fallback_home {
        candidate_steamapps.push(home.join(".local/share/Steam/steamapps"));
    }

    // Ausschließlich echt von Proton initialisierte Prefixe (`pfx/system.reg` ist eine Datei!) akzeptieren,
    // niemals leere Fake-`pfx/drive_c`-Ordner. Bei mehreren echten Prefixen gewinnt die neueste `system.reg`-mtime.
    let mut seen = HashSet::new();
    let mut active_prefixes: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    for sa in candidate_steamapps {
        let cd = sa.join("compatdata/990080");
        let sys_reg = cd.join("pfx/system.reg");
        if !sys_reg.is_file() {
            continue;
        }
        let dedup_key = std::fs::canonicalize(&sys_reg).unwrap_or_else(|_| sys_reg.clone());
        if !seen.insert(dedup_key) {
            continue;
        }
        let mtime = std::fs::metadata(&sys_reg)
            .and_then(|m| m.modified())
            .unwrap_or(std::time::UNIX_EPOCH);
        active_prefixes.push((mtime, cd.join(REL)));
    }

    active_prefixes.sort_by_key(|a| std::cmp::Reverse(a.0));
    active_prefixes.into_iter().next().map(|(_, best)| best)
}

#[cfg(not(windows))]
fn resolve_linux_handoff_from_libraries(
    game_dir: &str,
    steam_libraries: &[PathBuf],
    fallback_home: Option<&Path>,
) -> Option<PathBuf> {
    let compat_env = std::env::var("STEAM_COMPAT_DATA_PATH").ok();
    resolve_linux_handoff_with_env(compat_env.as_deref(), game_dir, steam_libraries, fallback_home)
}

/// Datenordner, in den `session.json` geschrieben und aus dem `mod-status.json` gelesen wird.
/// Gibt auf Linux `None` zurück, solange Proton noch kein initialisiertes `compatdata/990080/pfx/system.reg` erstellt hat.
pub fn mod_handoff_dir(game_dir: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let _ = game_dir;
        directories::ProjectDirs::from("", "", "arcantia").map(|d| d.data_local_dir().to_path_buf())
    }
    #[cfg(not(windows))]
    {
        let libs = discover_steam_libraries();
        let base = directories::BaseDirs::new();
        resolve_linux_handoff_from_libraries(
            game_dir,
            &libs,
            base.as_ref().map(directories::BaseDirs::home_dir),
        )
    }
}

/// Öffnet einen nativen Betriebssystem-Ordnerdialog zur Auswahl des Spielverzeichnisses.
pub fn pick_folder_dialog(
    initial: &str,
    title: &str,
    lang: &str,
) -> Result<Option<PathBuf>, String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Com::{
            COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
        };
        use windows_sys::Win32::UI::Shell::{
            BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW, SHBrowseForFolderW,
            SHGetPathFromIDListW,
        };

        let _ = initial;
        let title_owned = title.to_owned();
        let err_com = i18n::tr(
            lang,
            "COM STA-Initialisierung für Ordnerdialog fehlgeschlagen",
            "COM STA initialization for folder dialog failed",
        )
        .to_owned();
        let err_thread = i18n::tr(
            lang,
            "Ordnerdialog-Thread unerwartet beendet.",
            "Folder dialog thread terminated unexpectedly.",
        )
        .to_owned();
        // In einem garantiert frischen Thread starten (nicht auf einem evtl. MTA-initialisierten
        // Tokio-Thread), damit `CoInitializeEx(..., COINIT_APARTMENTTHREADED)` sicher im STA-Modus läuft.
        std::thread::spawn(move || -> Result<Option<PathBuf>, String> {
            let title_w: Vec<u16> = title_owned.encode_utf16().chain(Some(0)).collect();
            let mut display_buf = [0u16; 260];
            unsafe {
                let hr = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
                if hr < 0 {
                    return Err(format!("{err_com} (HRESULT 0x{:08X}).", hr as u32));
                }
                let bi = BROWSEINFOW {
                    hwndOwner: std::ptr::null_mut(),
                    pidlRoot: std::ptr::null_mut(),
                    pszDisplayName: display_buf.as_mut_ptr(),
                    lpszTitle: title_w.as_ptr(),
                    ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
                    lpfn: None,
                    lParam: 0,
                    iImage: 0,
                };
                let pidl = SHBrowseForFolderW(&bi);
                if pidl.is_null() {
                    CoUninitialize();
                    return Ok(None);
                }
                let mut path_buf = [0u16; 520];
                let ok = SHGetPathFromIDListW(pidl, path_buf.as_mut_ptr());
                CoTaskMemFree(pidl.cast());
                CoUninitialize();
                if ok == 0 {
                    return Ok(None);
                }
                let end = path_buf
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(path_buf.len());
                let s = String::from_utf16_lossy(&path_buf[..end]).trim().to_owned();
                if s.is_empty() {
                    Ok(None)
                } else {
                    Ok(Some(PathBuf::from(s)))
                }
            }
        })
        .join()
        .map_err(|_| err_thread)?
    }

    #[cfg(not(windows))]
    {
        use std::io::ErrorKind;
        use std::process::Command;

        let start_dir = if !initial.trim().is_empty() && Path::new(initial.trim()).is_dir() {
            Some(initial.trim().to_owned())
        } else {
            directories::BaseDirs::new().map(|b| b.home_dir().to_string_lossy().into_owned())
        };

        let mut any_tool_found = false;
        let mut last_tool_err: Option<String> = None;

        // 1. zenity (nur Exit-Code 1 = Benutzer-Abbruch)
        {
            let mut cmd = Command::new("zenity");
            cmd.args(["--file-selection", "--directory", "--title", title]);
            if let Some(ref d) = start_dir {
                cmd.arg(format!("--filename={d}/"));
            }
            match cmd.output() {
                Ok(out) => {
                    any_tool_found = true;
                    if out.status.success() {
                        let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                        return Ok(if s.is_empty() {
                            None
                        } else {
                            Some(PathBuf::from(s))
                        });
                    }
                    if out.status.code() == Some(1) {
                        return Ok(None);
                    }
                    last_tool_err = Some(format!("zenity Exit {:?}", out.status.code()));
                }
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => {
                    any_tool_found = true;
                    last_tool_err = Some(format!("zenity: {e}"));
                }
            }
        }

        // 2. kdialog (nur Exit-Code 1 = Benutzer-Abbruch)
        {
            let mut cmd = Command::new("kdialog");
            cmd.args([
                "--getexistingdirectory",
                start_dir.as_deref().unwrap_or("."),
                "--title",
                title,
            ]);
            match cmd.output() {
                Ok(out) => {
                    any_tool_found = true;
                    if out.status.success() {
                        let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                        return Ok(if s.is_empty() {
                            None
                        } else {
                            Some(PathBuf::from(s))
                        });
                    }
                    if out.status.code() == Some(1) {
                        return Ok(None);
                    }
                    last_tool_err = Some(format!("kdialog Exit {:?}", out.status.code()));
                }
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => {
                    any_tool_found = true;
                    last_tool_err = Some(format!("kdialog: {e}"));
                }
            }
        }

        // 3. yad (nur Exit-Code 1 oder 252 = Benutzer-Abbruch / Escape)
        {
            let mut cmd = Command::new("yad");
            cmd.args(["--file", "--directory", "--title", title]);
            if let Some(ref d) = start_dir {
                cmd.arg(format!("--filename={d}/"));
            }
            match cmd.output() {
                Ok(out) => {
                    any_tool_found = true;
                    if out.status.success() {
                        let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                        return Ok(if s.is_empty() {
                            None
                        } else {
                            Some(PathBuf::from(s))
                        });
                    }
                    if matches!(out.status.code(), Some(1 | 252)) {
                        return Ok(None);
                    }
                    last_tool_err = Some(format!("yad Exit {:?}", out.status.code()));
                }
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => {
                    any_tool_found = true;
                    last_tool_err = Some(format!("yad: {e}"));
                }
            }
        }

        if !any_tool_found {
            Err(i18n::tr(
                lang,
                "Kein grafischer Ordnerdialog (zenity, kdialog oder yad) gefunden. Bitte installiere 'zenity' oder füge den Pfad direkt ins Textfeld ein.",
                "No graphical folder dialog (zenity, kdialog, or yad) found. Please install 'zenity' or paste the path directly into the text field.",
            )
            .to_owned())
        } else {
            let detail = last_tool_err.unwrap_or_else(|| "unbekannter Fehler".to_owned());
            Err(format!(
                "{} ({detail})",
                i18n::tr(
                    lang,
                    "Ordnerdialog konnte nicht geöffnet werden — bitte 'zenity' installieren oder den Pfad direkt ins Textfeld einfügen",
                    "Could not open folder dialog — please install 'zenity' or paste the path directly into the text field"
                )
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_modern_and_legacy_vdf_libraries() {
        let vdf = r#"
"libraryfolders"
{
    "0"
    {
        "path"      "/mnt/nvme0/Steam"
        "label"     ""
    }
    "1"
    {
        "path"      "D:\\Spiele\\SteamLibrary"
    }
    "2"     "/mnt/ssd2/LegacySteamLib"
}
"#;
        let paths = parse_vdf_library_paths(vdf);
        assert_eq!(
            paths,
            vec![
                PathBuf::from("/mnt/nvme0/Steam"),
                PathBuf::from(r"D:\Spiele\SteamLibrary"),
                PathBuf::from("/mnt/ssd2/LegacySteamLib"),
            ]
        );
    }

    #[test]
    fn parses_acf_installdir() {
        let acf = r#"
"AppState"
{
    "appid"         "990080"
    "name"          "Hogwarts Legacy"
    "installdir"    "Hogwarts Legacy Custom"
}
"#;
        assert_eq!(
            parse_acf_installdir(acf).as_deref(),
            Some("Hogwarts Legacy Custom")
        );
    }

    #[test]
    fn parses_epic_item_manifest_launch_uri() {
        let manifest = r#"{
            "FormatVersion": 0,
            "InstallLocation": "D:\\Epic Games\\HogwartsLegacy",
            "CatalogNamespace": "fa4240e57a3c46b39f169041b7811293",
            "CatalogItemId": "412d255e30004f8786e3315b6d88be72",
            "AppName": "fdc47e2349364005a306b28f96272c00"
        }"#;
        let uri = parse_epic_manifest_launch_uri(manifest, Path::new(r"d:/Epic Games/HogwartsLegacy/"))
            .expect("Epic URI muss erkannt werden");
        assert_eq!(
            uri,
            "com.epicgames.launcher://apps/fa4240e57a3c46b39f169041b7811293%3A412d255e30004f8786e3315b6d88be72%3Afdc47e2349364005a306b28f96272c00?action=launch&silent=true"
        );
        assert!(
            parse_epic_manifest_launch_uri(manifest, Path::new(r"C:\OtherGame")).is_none()
        );
    }

    #[test]
    fn normalizes_game_dir_variants() {
        let tmp = std::env::temp_dir().join(format!(
            "arcantia-gamedir-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let win64 = tmp
            .join("SteamLibrary/steamapps/common/Hogwarts Legacy/Phoenix/Binaries/Win64");
        std::fs::create_dir_all(&win64).unwrap();
        let exe = win64.join("HogwartsLegacy.exe");
        std::fs::write(&exe, b"MZ").unwrap();

        let expected = tmp.join("SteamLibrary/steamapps/common/Hogwarts Legacy");
        assert_eq!(
            normalize_game_dir(&expected.to_string_lossy()),
            Some(expected.clone())
        );
        assert_eq!(
            normalize_game_dir(&win64.to_string_lossy()),
            Some(expected.clone())
        );
        assert_eq!(
            normalize_game_dir(&exe.to_string_lossy()),
            Some(expected.clone())
        );
        assert_eq!(
            normalize_game_dir(&tmp.join("SteamLibrary").to_string_lossy()),
            Some(expected)
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(not(windows))]
    #[test]
    fn resolves_linux_handoff_dir_from_custom_steam_library() {
        let tmp = std::env::temp_dir().join(format!(
            "arcantia-handoff-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let sa = tmp.join("mnt/games/SteamLibrary/steamapps");
        let game = sa.join("common/Hogwarts Legacy");
        let pfx = sa.join("compatdata/990080/pfx");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::create_dir_all(pfx.join("drive_c")).unwrap();
        std::fs::write(pfx.join("system.reg"), "WINE REGISTRY Version 2\n").unwrap();

        let resolved = resolve_linux_handoff_with_env(
            None,
            &game.to_string_lossy(),
            std::slice::from_ref(&sa),
            None,
        )
        .unwrap();
        assert_eq!(
            resolved,
            sa.join("compatdata/990080/pfx/drive_c/users/steamuser/AppData/Local/arcantia/data")
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(not(windows))]
    #[test]
    fn ignores_fake_empty_drive_c_on_ssd2_vs_real_system_reg_in_home() {
        let tmp = std::env::temp_dir().join(format!(
            "arcantia-dead-prefix-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);

        // SSD 2: Spiel liegt hier, aber compatdata hat nur ein leeres Fake-`pfx/drive_c` ohne `system.reg`
        let ssd2_sa = tmp.join("mnt/ssd2/SteamLibrary/steamapps");
        let game_on_ssd2 = ssd2_sa.join("common/Hogwarts Legacy");
        let fake_pfx_drive_c = ssd2_sa.join("compatdata/990080/pfx/drive_c");
        std::fs::create_dir_all(&game_on_ssd2).unwrap();
        std::fs::create_dir_all(&fake_pfx_drive_c).unwrap();

        // Solange noch gar kein echtes `system.reg` existiert, muss `None` geliefert werden!
        assert_eq!(
            resolve_linux_handoff_with_env(
                None,
                &game_on_ssd2.to_string_lossy(),
                std::slice::from_ref(&ssd2_sa),
                None,
            ),
            None
        );

        // Home `~/.local/share/Steam`: echtes initialisiertes Proton-Prefix mit `pfx/system.reg`
        let home_dir = tmp.join("home/player");
        let home_sa = home_dir.join(".local/share/Steam/steamapps");
        let real_pfx = home_sa.join("compatdata/990080/pfx");
        std::fs::create_dir_all(real_pfx.join("drive_c")).unwrap();
        std::fs::write(real_pfx.join("system.reg"), "WINE REGISTRY Version 2\n").unwrap();

        let resolved = resolve_linux_handoff_with_env(
            None,
            &game_on_ssd2.to_string_lossy(),
            &[ssd2_sa, home_sa.clone()],
            Some(&home_dir),
        )
        .expect("Echtes Proton-Prefix in ~/.local/share/Steam muss gewählt werden");

        assert_eq!(
            resolved,
            home_sa
                .join("compatdata/990080/pfx/drive_c/users/steamuser/AppData/Local/arcantia/data")
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(not(windows))]
    #[test]
    fn prefers_newest_system_reg_mtime_between_two_real_prefixes() {
        use std::time::{Duration, SystemTime};

        let tmp = std::env::temp_dir().join(format!(
            "arcantia-mtime-prefix-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);

        let sa_older = tmp.join("ssd1/steamapps");
        let sa_newer = tmp.join("ssd2/steamapps");
        let game_in_older = sa_older.join("common/Hogwarts Legacy");
        std::fs::create_dir_all(&game_in_older).unwrap();

        let reg_older = sa_older.join("compatdata/990080/pfx/system.reg");
        let reg_newer = sa_newer.join("compatdata/990080/pfx/system.reg");
        std::fs::create_dir_all(reg_older.parent().unwrap()).unwrap();
        std::fs::create_dir_all(reg_newer.parent().unwrap()).unwrap();
        std::fs::write(&reg_older, "WINE REGISTRY Version 2 (old)\n").unwrap();
        std::fs::write(&reg_newer, "WINE REGISTRY Version 2 (new)\n").unwrap();

        let now = SystemTime::now();
        let older_ts = now - Duration::from_secs(3600);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&reg_older)
            .unwrap()
            .set_modified(older_ts)
            .unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&reg_newer)
            .unwrap()
            .set_modified(now)
            .unwrap();

        // Selbst wenn `game_dir` auf `sa_older` liegt, muss das neuere `system.reg` auf `sa_newer` gewinnen!
        let resolved = resolve_linux_handoff_with_env(
            None,
            &game_in_older.to_string_lossy(),
            &[sa_older, sa_newer.clone()],
            None,
        )
        .expect("Neueres Prefix muss gefunden werden");

        assert_eq!(
            resolved,
            sa_newer
                .join("compatdata/990080/pfx/drive_c/users/steamuser/AppData/Local/arcantia/data")
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
