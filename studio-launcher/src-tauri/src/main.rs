#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod game;
mod i18n;
mod server;
mod updater;

use std::sync::Mutex;

use arcantia_net::{CertVerification, NetError};
use arcantia_protocol::accounts::{
    AccountAction, AccountResponse, CharacterCreation, Credentials, LoginGrant, Registration,
};
use arcantia_protocol::{Gender, House, PROTOCOL_VERSION, PvpMode};
use serde::{Deserialize, Serialize};
use tauri::{Manager, State};

use config::{LauncherConfig, ServerEntry, detect_lan_ip, is_valid_game_dir, server_bin_in};
use game::ModStatusDto;
use server::{ManagedServer, ServerUiStatus};

struct SessionState {
    server_index: usize,
    grant: LoginGrant,
}

struct AppState {
    config: Mutex<LauncherConfig>,
    session: Mutex<Option<SessionState>>,
    server: Mutex<ManagedServer>,
}

#[derive(Serialize)]
struct CharacterDto {
    name: String,
    house: String,
    gender: String,
    has_look: bool,
}

#[derive(Serialize)]
struct SessionDto {
    server_index: usize,
    username: String,
    character: Option<CharacterDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CustomLocaleDto {
    #[serde(default)]
    label: String,
    #[serde(default)]
    strings: std::collections::BTreeMap<String, serde_json::Value>,
}

#[derive(Serialize)]
struct InitStateDto {
    config: LauncherConfig,
    session: Option<SessionDto>,
    can_host: bool,
    lan_ip: String,
    game_found: bool,
    os: &'static str,
    protocol_version: u16,
    app_version: String,
    custom_locales: std::collections::BTreeMap<String, CustomLocaleDto>,
}

#[derive(Serialize)]
struct ProbeResultDto {
    status: String, // "online" | "offline" | "mismatch"
    ping_ms: u64,
    players_online: u32,
    max_players: u32,
    protocol_version: u16,
    compatible: bool,
    server_name: String,
    motd: String,
    pvp_mode: String,
    registration_open: bool,
    invite_required: bool,
    rates: String,
    fingerprint: String,
    expected_fp: Option<String>,
    actual_fp: Option<String>,
    error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AdminPlayerDto {
    account_id: u64,
    username: String,
    house: String,
    level: u32,
    experience: u64,
    gold: u64,
    online: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AdminUpdateResultDto {
    ok: bool,
    live: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AdminDeleteResultDto {
    ok: bool,
    kicked: bool,
}

fn local_admin_request(method: &str, path: &str, body: Option<&str>) -> Result<String, String> {
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpStream};
    use std::time::Duration;

    let addr: SocketAddr = ([127, 0, 0, 1], 7779).into();
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(1200))
        .map_err(|_| "OFFLINE".to_owned())?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));

    let payload = body.unwrap_or("");
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:7779\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("Admin-API Schreibfehler: {e}"))?;
    stream
        .flush()
        .map_err(|e| format!("Admin-API Flush-Fehler: {e}"))?;

    let mut raw = String::new();
    stream
        .read_to_string(&mut raw)
        .map_err(|e| format!("Admin-API Lesefehler: {e}"))?;
    let (head, resp_body) = raw
        .split_once("\r\n\r\n")
        .ok_or_else(|| "Ungültige Antwort der Admin-API.".to_owned())?;
    let status_line = head.lines().next().unwrap_or("");
    if !status_line.contains(" 200 ") {
        return Err(format!("Admin-API Fehler ({status_line}): {}", resp_body.trim()));
    }
    Ok(resp_body.to_owned())
}
fn session_to_dto(s: &SessionState) -> SessionDto {
    let character = s.grant.character.as_ref().map(|c| CharacterDto {
        name: c.name.clone(),
        house: format!("{:?}", c.appearance.house),
        gender: format!("{:?}", c.appearance.gender),
        has_look: c.look.is_some(),
    });
    SessionDto {
        server_index: s.server_index,
        username: s.grant.username.clone(),
        character,
    }
}

fn load_custom_locales() -> std::collections::BTreeMap<String, CustomLocaleDto> {
    let mut out = std::collections::BTreeMap::new();
    let mut dirs = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        dirs.push(parent.join("locales"));
        if let Some(grand) = parent.parent() {
            dirs.push(grand.join("locales"));
        }
    }
    if let Some(proj) = directories::ProjectDirs::from("org", "arcantia", "launcher") {
        dirs.push(proj.config_dir().join("locales"));
    }
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let code = arcantia_protocol::normalize_lang(stem);
            if let Ok(text) = std::fs::read_to_string(&path)
                && let Ok(dto) = serde_json::from_str::<CustomLocaleDto>(&text)
            {
                out.insert(code, dto);
            }
        }
    }
    out
}

#[tauri::command]
fn get_init_state(state: State<'_, AppState>) -> InitStateDto {
    let cfg = state.config.lock().unwrap().clone();
    let sess = state.session.lock().unwrap().as_ref().map(session_to_dto);
    let can_host = server_bin_in(&cfg.server_dir).is_file();
    let game_found = !cfg.game_dir.trim().is_empty() && is_valid_game_dir(std::path::Path::new(&cfg.game_dir));
    let lan_ip = detect_lan_ip()
        .map(|ip| ip.to_string())
        .unwrap_or_else(|| "127.0.0.1".into());
    InitStateDto {
        config: cfg,
        session: sess,
        can_host,
        lan_ip,
        game_found,
        os: if cfg!(windows) { "Windows" } else { "Linux" },
        protocol_version: PROTOCOL_VERSION,
        app_version: updater::CURRENT_VERSION.to_owned(),
        custom_locales: load_custom_locales(),
    }
}

#[tauri::command]
fn set_language(lang: String, state: State<'_, AppState>) -> Result<(), String> {
    let mut cfg = state.config.lock().unwrap();
    cfg.lang = arcantia_protocol::normalize_lang(&lang);
    cfg.save()
}

#[tauri::command]
fn select_server(index: usize, state: State<'_, AppState>) -> Result<LauncherConfig, String> {
    let mut cfg = state.config.lock().unwrap();
    if index >= cfg.servers.len() {
        return Err(i18n::tr(&cfg.lang, "Ungültiger Server-Index.", "Invalid server index.").into());
    }
    if cfg.selected != index {
        *state.session.lock().unwrap() = None;
    }
    cfg.selected = index;
    cfg.save()?;
    Ok(cfg.clone())
}

#[tauri::command]
fn add_server(name: String, address: String, state: State<'_, AppState>) -> Result<LauncherConfig, String> {
    let addr = address.trim();
    let mut cfg = state.config.lock().unwrap();
    if addr.is_empty() {
        return Err(i18n::tr(
            &cfg.lang,
            "Bitte eine Server-Adresse angeben (z. B. 192.168.1.100:7777).",
            "Please enter a server address (e.g. 192.168.1.100:7777).",
        )
        .into());
    }
    let label = if name.trim().is_empty() {
        addr.to_owned()
    } else {
        name.trim().to_owned()
    };
    cfg.servers.push(ServerEntry {
        name: label,
        address: addr.to_owned(),
        fingerprint: String::new(),
        username: String::new(),
        password: String::new(),
        remember_password: true,
    });
    cfg.selected = cfg.servers.len() - 1;
    *state.session.lock().unwrap() = None;
    cfg.save()?;
    Ok(cfg.clone())
}

#[tauri::command]
fn remove_server(index: usize, state: State<'_, AppState>) -> Result<LauncherConfig, String> {
    let mut cfg = state.config.lock().unwrap();
    if cfg.servers.len() <= 1 || index >= cfg.servers.len() {
        return Err(i18n::tr(
            &cfg.lang,
            "Mindestens ein Server muss in der Liste bleiben.",
            "At least one server must remain in the list.",
        )
        .into());
    }
    cfg.servers.remove(index);
    if cfg.selected >= cfg.servers.len() {
        cfg.selected = cfg.servers.len() - 1;
    }
    *state.session.lock().unwrap() = None;
    cfg.save()?;
    Ok(cfg.clone())
}

#[tauri::command]
fn trust_fingerprint(index: usize, fingerprint: String, state: State<'_, AppState>) -> Result<LauncherConfig, String> {
    let mut cfg = state.config.lock().unwrap();
    let lang = cfg.lang.clone();
    let Some(entry) = cfg.servers.get_mut(index) else {
        return Err(i18n::tr(&lang, "Server nicht gefunden.", "Server not found.").into());
    };
    entry.fingerprint = fingerprint;
    cfg.save()?;
    Ok(cfg.clone())
}

#[tauri::command]
async fn probe_server(index: usize, state: State<'_, AppState>) -> Result<ProbeResultDto, String> {
    let (entry, lang) = {
        let cfg = state.config.lock().unwrap();
        let lang = cfg.lang.clone();
        let entry = cfg
            .servers
            .get(index)
            .cloned()
            .ok_or_else(|| i18n::tr(&lang, "Server nicht gefunden.", "Server not found.").to_owned())?;
        (entry, lang)
    };

    let verification = CertVerification::pinned_or_first_use(entry.pinned().as_deref());
    match arcantia_net::accounts::request(&entry.address, verification, AccountAction::Status).await {
        Ok(reply) => {
            // TOFU: Fingerprint & offiziellen Namen speichern
            {
                let mut cfg = state.config.lock().unwrap();
                if let Some(e) = cfg.servers.get_mut(index) {
                    let mut changed = false;
                    if e.pinned().is_none() {
                        e.fingerprint = reply.fingerprint.clone();
                        changed = true;
                    }
                    if let AccountResponse::Status(ref st) = reply.response {
                        if !st.server_name.trim().is_empty() && (e.name == e.address || e.name == "Hogwarts LAN") {
                            e.name = st.server_name.clone();
                            changed = true;
                        }
                    }
                    if changed {
                        let _ = cfg.save();
                    }
                }
            }

            if let AccountResponse::Status(st) = reply.response {
                let pvp = match st.rules.pvp {
                    PvpMode::NoPvp => "no_pvp",
                    PvpMode::Pvp => "pvp",
                    PvpMode::PvpEnforced => "pvp_enforced",
                };
                Ok(ProbeResultDto {
                    status: "online".into(),
                    ping_ms: reply.elapsed.as_millis().max(1) as u64,
                    players_online: u32::from(st.players_online),
                    max_players: u32::from(st.max_players),
                    protocol_version: st.protocol_version,
                    compatible: st.protocol_version == PROTOCOL_VERSION,
                    server_name: st.server_name,
                    motd: st.motd,
                    pvp_mode: pvp.into(),
                    registration_open: st.registration_open,
                    invite_required: st.invite_required,
                    rates: format!(
                        "EXP {}x · {} {}x · Spawn {}x",
                        st.rules.exp_rate,
                        i18n::tr(&lang, "Beute", "Loot"),
                        st.rules.loot_rate,
                        st.rules.spawn_rate
                    ),
                    fingerprint: reply.fingerprint,
                    expected_fp: None,
                    actual_fp: None,
                    error: None,
                })
            } else {
                Err(i18n::tr(&lang, "Unerwartete Antwort vom Server.", "Unexpected response from server.").into())
            }
        }
        Err(NetError::FingerprintMismatch(m)) => Ok(ProbeResultDto {
            status: "mismatch".into(),
            ping_ms: 0,
            players_online: 0,
            max_players: 0,
            protocol_version: 0,
            compatible: false,
            server_name: entry.name,
            motd: String::new(),
            pvp_mode: "no_pvp".into(),
            registration_open: false,
            invite_required: false,
            rates: String::new(),
            fingerprint: String::new(),
            expected_fp: Some(m.expected),
            actual_fp: Some(m.actual),
            error: Some(i18n::tr(&lang, "Zertifikat geändert", "Certificate changed").into()),
        }),
        Err(e) => Ok(ProbeResultDto {
            status: "offline".into(),
            ping_ms: 0,
            players_online: 0,
            max_players: 0,
            protocol_version: 0,
            compatible: false,
            server_name: entry.name,
            motd: String::new(),
            pvp_mode: "no_pvp".into(),
            registration_open: false,
            invite_required: false,
            rates: String::new(),
            fingerprint: entry.fingerprint,
            expected_fp: None,
            actual_fp: None,
            error: Some(i18n::format_net_error(&e, &lang)),
        }),
    }
}

#[tauri::command]
async fn login(
    index: usize,
    username: String,
    password: String,
    remember: Option<bool>,
    state: State<'_, AppState>,
) -> Result<SessionDto, String> {
    let (entry, lang) = {
        let cfg = state.config.lock().unwrap();
        let lang = cfg.lang.clone();
        let entry = cfg
            .servers
            .get(index)
            .cloned()
            .ok_or_else(|| i18n::tr(&lang, "Server nicht gefunden.", "Server not found.").to_owned())?;
        (entry, lang)
    };
    let verification = CertVerification::pinned_or_first_use(entry.pinned().as_deref());
    let keep_pw = remember.unwrap_or(true);
    let action = AccountAction::Login(Credentials {
        username: username.trim().to_owned(),
        password: password.clone(),
    });
    let reply = arcantia_net::accounts::request(&entry.address, verification, action)
        .await
        .map_err(|e| {
            let prefix = i18n::tr(&lang, "Anmeldung fehlgeschlagen", "Sign-in failed");
            format!("{prefix}: {}", i18n::format_net_error(&e, &lang))
        })?;

    match reply.response {
        AccountResponse::LoggedIn(grant) => {
            {
                let mut cfg = state.config.lock().unwrap();
                if let Some(e) = cfg.servers.get_mut(index) {
                    if e.pinned().is_none() {
                        e.fingerprint = reply.fingerprint;
                    }
                    e.username = grant.username.clone();
                    e.remember_password = keep_pw;
                    if keep_pw {
                        e.password = password;
                    } else {
                        e.password.clear();
                    }
                    let _ = cfg.save();
                }
            }
            let sess = SessionState {
                server_index: index,
                grant,
            };
            let dto = session_to_dto(&sess);
            *state.session.lock().unwrap() = Some(sess);
            Ok(dto)
        }
        AccountResponse::Error(e) => Err(i18n::format_account_error(&e, &lang)),
        _ => Err(i18n::tr(&lang, "Unerwartete Antwort beim Anmelden.", "Unexpected response during sign-in.").into()),
    }
}

#[tauri::command]
async fn register(
    index: usize,
    username: String,
    password: String,
    invite_code: Option<String>,
    remember: Option<bool>,
    state: State<'_, AppState>,
) -> Result<SessionDto, String> {
    let (entry, lang) = {
        let cfg = state.config.lock().unwrap();
        let lang = cfg.lang.clone();
        let entry = cfg
            .servers
            .get(index)
            .cloned()
            .ok_or_else(|| i18n::tr(&lang, "Server nicht gefunden.", "Server not found.").to_owned())?;
        (entry, lang)
    };
    let verification = CertVerification::pinned_or_first_use(entry.pinned().as_deref());
    let action = AccountAction::Register(Registration {
        credentials: Credentials {
            username: username.trim().to_owned(),
            password: password.clone(),
        },
        invite_code: invite_code.filter(|s| !s.trim().is_empty()),
    });
    let reply = arcantia_net::accounts::request(&entry.address, verification, action)
        .await
        .map_err(|e| {
            let prefix = i18n::tr(&lang, "Registrierung fehlgeschlagen", "Registration failed");
            format!("{prefix}: {}", i18n::format_net_error(&e, &lang))
        })?;

    match reply.response {
        AccountResponse::Registered { .. } => {
            login(index, username, password, remember, state).await
        }
        AccountResponse::Error(e) => Err(i18n::format_account_error(&e, &lang)),
        _ => Err(i18n::tr(&lang, "Unerwartete Antwort bei der Registrierung.", "Unexpected response during registration.").into()),
    }
}

#[tauri::command]
async fn create_character(
    house: String,
    gender: String,
    state: State<'_, AppState>,
) -> Result<SessionDto, String> {
    let (_index, token, entry, lang) = {
        let cfg = state.config.lock().unwrap();
        let lang = cfg.lang.clone();
        let sess_guard = state.session.lock().unwrap();
        let sess = sess_guard
            .as_ref()
            .ok_or_else(|| i18n::tr(&lang, "Nicht angemeldet.", "Not signed in.").to_owned())?;
        let entry = cfg
            .servers
            .get(sess.server_index)
            .cloned()
            .ok_or_else(|| i18n::tr(&lang, "Server nicht gefunden.", "Server not found.").to_owned())?;
        (sess.server_index, sess.grant.session_token.clone(), entry, lang)
    };

    let h = match house.as_str() {
        "Gryffindor" => House::Gryffindor,
        "Hufflepuff" => House::Hufflepuff,
        "Ravenclaw" => House::Ravenclaw,
        "Slytherin" => House::Slytherin,
        _ => return Err(i18n::tr(&lang, "Bitte ein Haus wählen.", "Please choose a house.").into()),
    };
    let g = match gender.as_str() {
        "Male" => Gender::Male,
        "Female" => Gender::Female,
        _ => return Err(i18n::tr(&lang, "Bitte Zauberer oder Hexe wählen.", "Please choose Wizard or Witch.").into()),
    };

    let verification = CertVerification::pinned_or_first_use(entry.pinned().as_deref());
    let action = AccountAction::CreateCharacter(CharacterCreation {
        session_token: token,
        house: h,
        gender: g,
    });
    let reply = arcantia_net::accounts::request(&entry.address, verification, action)
        .await
        .map_err(|e| {
            let prefix = i18n::tr(&lang, "Charakter-Erstellung fehlgeschlagen", "Character creation failed");
            format!("{prefix}: {}", i18n::format_net_error(&e, &lang))
        })?;

    match reply.response {
        AccountResponse::CharacterCreated(ch) => {
            let mut guard = state.session.lock().unwrap();
            let sess = guard
                .as_mut()
                .ok_or_else(|| i18n::tr(&lang, "Sitzung abgelaufen.", "Session expired.").to_owned())?;
            sess.grant.character = Some(ch);
            Ok(session_to_dto(sess))
        }
        AccountResponse::Error(e) => Err(i18n::format_account_error(&e, &lang)),
        _ => Err(i18n::tr(&lang, "Unerwartete Antwort bei Charakter-Erstellung.", "Unexpected response during character creation.").into()),
    }
}

#[tauri::command]
fn logout(state: State<'_, AppState>) {
    *state.session.lock().unwrap() = None;
}

#[tauri::command]
fn launch_game(state: State<'_, AppState>) -> Result<String, String> {
    let (entry, game_dir, grant, lang, host_npc_sync) = {
        let cfg = state.config.lock().unwrap();
        let lang = cfg.lang.clone();
        let can_host = server_bin_in(&cfg.server_dir).is_file();
        let sess_guard = state.session.lock().unwrap();
        let sess = sess_guard
            .as_ref()
            .ok_or_else(|| i18n::tr(&lang, "Bitte zuerst anmelden.", "Please sign in first.").to_owned())?;
        if sess.grant.character.is_none() {
            return Err(i18n::tr(&lang, "Bitte zuerst einen Charakter erstellen.", "Please create a character first.").into());
        }
        let entry = cfg
            .servers
            .get(sess.server_index)
            .cloned()
            .ok_or_else(|| i18n::tr(&lang, "Server nicht gefunden.", "Server not found.").to_owned())?;
        (entry, cfg.game_dir.clone(), sess.grant.clone(), lang, can_host)
    };

    game::write_launch_ticket(&entry.address, entry.pinned(), &grant, &lang, host_npc_sync, &game_dir)?;
    game::start_game_with_mod(&game_dir, &lang)
}

#[derive(Serialize)]
struct GameDirResultDto {
    config: LauncherConfig,
    game_found: bool,
}

#[tauri::command]
fn set_game_dir(path: String, state: State<'_, AppState>) -> Result<GameDirResultDto, String> {
    let mut cfg = state.config.lock().unwrap();
    let lang = cfg.lang.clone();
    let trimmed = path.trim();
    if trimmed.is_empty() {
        if let Some(detected) = config::detect_game_dir() {
            cfg.game_dir = detected.to_string_lossy().into_owned();
            cfg.save()?;
            return Ok(GameDirResultDto {
                config: cfg.clone(),
                game_found: true,
            });
        }
        cfg.game_dir.clear();
        cfg.save()?;
        return Ok(GameDirResultDto {
            config: cfg.clone(),
            game_found: false,
        });
    }

    let Some(normalized) = config::normalize_game_dir(trimmed) else {
        return Err(i18n::tr(
            &lang,
            "HogwartsLegacy.exe wurde in diesem Ordner nicht gefunden. Bitte den Installationsordner 'Hogwarts Legacy' auswählen.",
            "HogwartsLegacy.exe was not found in this folder. Please select your 'Hogwarts Legacy' installation folder.",
        )
        .into());
    };

    cfg.game_dir = normalized.to_string_lossy().into_owned();
    cfg.save()?;
    Ok(GameDirResultDto {
        config: cfg.clone(),
        game_found: true,
    })
}

#[tauri::command]
fn auto_detect_game_dir(state: State<'_, AppState>) -> Result<GameDirResultDto, String> {
    let mut cfg = state.config.lock().unwrap();
    let lang = cfg.lang.clone();
    let Some(detected) = config::detect_game_dir() else {
        return Err(i18n::tr(
            &lang,
            "Hogwarts Legacy konnte nicht automatisch in Steam oder Epic gefunden werden. Bitte wähle den Ordner manuell aus.",
            "Could not automatically locate Hogwarts Legacy in Steam or Epic. Please select the folder manually.",
        )
        .into());
    };
    cfg.game_dir = detected.to_string_lossy().into_owned();
    cfg.save()?;
    Ok(GameDirResultDto {
        config: cfg.clone(),
        game_found: true,
    })
}

#[tauri::command]
async fn browse_game_dir(state: State<'_, AppState>) -> Result<Option<String>, String> {
    let (initial, lang) = {
        let cfg = state.config.lock().unwrap();
        (cfg.game_dir.clone(), cfg.lang.clone())
    };
    let title = i18n::tr(
        &lang,
        "Hogwarts Legacy Installationsordner auswählen",
        "Select Hogwarts Legacy installation folder",
    )
    .to_owned();
    let picked = tokio::task::spawn_blocking(move || config::pick_folder_dialog(&initial, &title))
        .await
        .map_err(|e| format!("Dialog-Fehler: {e}"))?;
    Ok(picked.map(|p| {
        config::normalize_game_dir(&p.to_string_lossy())
            .unwrap_or(p)
            .to_string_lossy()
            .into_owned()
    }))
}

#[tauri::command]
fn get_mod_status(state: State<'_, AppState>) -> ModStatusDto {
    let (lang, game_dir) = {
        let cfg = state.config.lock().unwrap();
        (cfg.lang.clone(), cfg.game_dir.clone())
    };
    game::read_mod_status(&lang, &game_dir)
}

#[tauri::command]
fn server_status(state: State<'_, AppState>) -> ServerUiStatus {
    let lang = state.config.lock().unwrap().lang.clone();
    let lan_ip = detect_lan_ip()
        .map(|ip| ip.to_string())
        .unwrap_or_else(|| "127.0.0.1".into());
    state.server.lock().unwrap().snapshot(&lan_ip, &lang)
}

#[tauri::command]
fn server_start(state: State<'_, AppState>) -> Result<(), String> {
    let (dir, lang) = {
        let cfg = state.config.lock().unwrap();
        (cfg.server_dir.clone(), cfg.lang.clone())
    };
    state.server.lock().unwrap().start(&dir, &lang)
}

#[tauri::command]
fn server_stop(state: State<'_, AppState>) -> Result<(), String> {
    state.server.lock().unwrap().stop()
}

#[tauri::command]
async fn admin_list_players(state: State<'_, AppState>) -> Result<Vec<AdminPlayerDto>, String> {
    let lang = state.config.lock().unwrap().lang.clone();
    let body = tokio::task::spawn_blocking(|| local_admin_request("GET", "/admin/players", None))
        .await
        .map_err(|e| format!("Task-Fehler: {e}"))?
        .map_err(|e| {
            if e == "OFFLINE" {
                i18n::tr(
                    &lang,
                    "LAN-Server läuft nicht oder noch nicht bereit.",
                    "LAN server is not running or not ready yet.",
                )
                .to_owned()
            } else {
                e
            }
        })?;
    serde_json::from_str(&body).map_err(|e| format!("JSON-Fehler: {e}"))
}

#[tauri::command]
async fn admin_update_player_stats(
    account_id: u64,
    level: u32,
    experience: u64,
    gold: u64,
    state: State<'_, AppState>,
) -> Result<AdminUpdateResultDto, String> {
    let lang = state.config.lock().unwrap().lang.clone();
    let payload = serde_json::json!({
        "account_id": account_id,
        "level": level.max(1),
        "experience": experience,
        "gold": gold,
    })
    .to_string();
    let body = tokio::task::spawn_blocking(move || {
        local_admin_request("POST", "/admin/player/stats", Some(&payload))
    })
    .await
    .map_err(|e| format!("Task-Fehler: {e}"))?
    .map_err(|e| {
        if e == "OFFLINE" {
            i18n::tr(
                &lang,
                "LAN-Server läuft nicht — Stats konnten nicht gespeichert werden.",
                "LAN server is offline — could not save stats.",
            )
            .to_owned()
        } else {
            e
        }
    })?;
    serde_json::from_str(&body).map_err(|e| format!("JSON-Fehler: {e}"))
}

#[tauri::command]
async fn admin_delete_player(
    account_id: u64,
    delete_account: bool,
    state: State<'_, AppState>,
) -> Result<AdminDeleteResultDto, String> {
    let lang = state.config.lock().unwrap().lang.clone();
    let payload = serde_json::json!({
        "account_id": account_id,
        "delete_account": delete_account,
    })
    .to_string();
    let body = tokio::task::spawn_blocking(move || {
        local_admin_request("POST", "/admin/player/delete", Some(&payload))
    })
    .await
    .map_err(|e| format!("Task-Fehler: {e}"))?
    .map_err(|e| {
        if e == "OFFLINE" {
            i18n::tr(
                &lang,
                "LAN-Server läuft nicht — Löschen fehlgeschlagen.",
                "LAN server is offline — could not delete.",
            )
            .to_owned()
        } else {
            e
        }
    })?;
    serde_json::from_str(&body).map_err(|e| format!("JSON-Fehler: {e}"))
}

#[tauri::command]
async fn check_for_updates(state: State<'_, AppState>) -> Result<updater::UpdateInfoDto, String> {
    let (server_dir, lang) = {
        let cfg = state.config.lock().unwrap();
        (cfg.server_dir.clone(), cfg.lang.clone())
    };
    updater::check_for_updates(&server_dir, &lang).await
}

#[tauri::command]
async fn install_update(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<updater::UpdateInstallResultDto, String> {
    let (server_dir, lang) = {
        let cfg = state.config.lock().unwrap();
        (cfg.server_dir.clone(), cfg.lang.clone())
    };
    // Auf Linux laufenden LAN-Server sauber stoppen (fährt MySQL sicher herunter), bevor das Binary ersetzt wird.
    #[cfg(not(windows))]
    {
        let _ = state.server.lock().unwrap().stop();
    }
    updater::install_update(&app, &server_dir, &lang).await
}

fn main() {
    let cfg = LauncherConfig::load();
    let app_state = AppState {
        config: Mutex::new(cfg),
        session: Mutex::new(None),
        server: Mutex::new(ManagedServer::new()),
    };

    let app = tauri::Builder::default()
        .manage(app_state)
        .invoke_handler(tauri::generate_handler![
            get_init_state,
            set_language,
            select_server,
            add_server,
            remove_server,
            trust_fingerprint,
            probe_server,
            login,
            register,
            create_character,
            logout,
            launch_game,
            set_game_dir,
            auto_detect_game_dir,
            browse_game_dir,
            get_mod_status,
            server_status,
            server_start,
            server_stop,
            admin_list_players,
            admin_update_player_stats,
            admin_delete_player,
            check_for_updates,
            install_update,
        ])
        .build(tauri::generate_context!())
        .expect("Tauri-App konnte nicht gebaut werden");

    app.run(|app_handle, event| {
        if let tauri::RunEvent::Exit = event {
            if let Some(st) = app_handle.try_state::<AppState>() {
                st.server.lock().unwrap().stop_on_exit();
            }
        }
    });
}
