//! Rein lokale Admin-HTTP-API (`127.0.0.1:7779`) für den Arcantia Studio-Launcher.
//!
//! Bindet ausschließlich an `127.0.0.1` (niemals aus dem LAN oder Internet erreichbar) und
//! schützt alle Endpunkte zusätzlich gegen Browser-CSRF (`Origin` / `Sec-Fetch-Site` -> `403`)
//! sowie über ein lokales 32-Byte-Hex-Geheimnis (`X-Arcantia-Admin-Token` -> `401`).
//! Ermöglicht das Auslesen aller Spieler & Charaktere sowie das Live-Ändern von
//! Stufe, XP und Gold (sofort im laufenden Spiel UND dauerhaft in MySQL).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use anyhow::Context;
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tracing::{info, warn};

use crate::db::{Store, StoreError};
use crate::security::auth;
use crate::world::{WorldCmd, WorldHandle};

pub const LOCAL_ADMIN_PORT: u16 = 7779;
pub const ADMIN_TOKEN_HEX_LEN: usize = 64;

#[derive(Deserialize)]
struct SetStatsReq {
    account_id: u64,
    level: u32,
    experience: u64,
    gold: u64,
}

#[derive(Deserialize)]
struct DeletePlayerReq {
    account_id: u64,
    #[serde(default)]
    delete_account: bool,
}

/// Lädt oder erzeugt das lokale 32-Byte-Hex-Token (`64` Hex-Zeichen via `getrandom`) unter
/// `data_dir/keys/admin.token` (legt Elternordner an und setzt auf Unix `0600`).
pub fn load_or_create_admin_token(path: &Path) -> anyhow::Result<String> {
    if path.exists() {
        let existing = std::fs::read_to_string(path)
            .with_context(|| format!("Konnte Admin-Token {} nicht lesen", path.display()))?;
        let trimmed = existing.trim();
        if trimmed.len() == ADMIN_TOKEN_HEX_LEN && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
            }
            return Ok(trimmed.to_owned());
        }
        warn!(
            path = %path.display(),
            "Ungültiges Admin-Token auf Festplatte gefunden — erzeuge neues 32-Byte-Token"
        );
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("Konnte Verzeichnis {} nicht anlegen", dir.display()))?;
    }
    let bytes = auth::random_bytes::<32>()?;
    let token = hex::encode(bytes);
    write_admin_token_file(path, token.as_bytes())
        .with_context(|| format!("Konnte Admin-Token {} nicht schreiben", path.display()))?;
    Ok(token)
}

#[cfg(unix)]
fn write_admin_token_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(bytes)?;
    f.flush()?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn write_admin_token_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;

    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    f.write_all(bytes)?;
    f.flush()
}

pub fn spawn(
    store: Store,
    world: WorldHandle,
    starting_gold: u64,
    max_level: u32,
    admin_token: String,
) -> tokio::task::JoinHandle<()> {
    let admin_token = Arc::new(admin_token);
    tokio::spawn(async move {
        let listener = match TcpListener::bind(("127.0.0.1", LOCAL_ADMIN_PORT)).await {
            Ok(l) => l,
            Err(e) => {
                warn!("Lokale Admin-API auf 127.0.0.1:{LOCAL_ADMIN_PORT} nicht gestartet: {e}");
                return;
            }
        };
        info!(port = LOCAL_ADMIN_PORT, "lokale Admin-API bereit (nur 127.0.0.1)");
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let store = store.clone();
            let world = world.clone();
            let token = admin_token.clone();
            tokio::spawn(async move {
                let _ =
                    handle_conn(stream, store, world, starting_gold, max_level, &token).await;
            });
        }
    })
}

async fn handle_conn(
    mut stream: TcpStream,
    store: Store,
    world: WorldHandle,
    starting_gold: u64,
    max_level: u32,
    admin_token: &str,
) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let mut header_end: Option<usize> = None;
    let mut expected_total: Option<usize> = None;

    while buf.len() < 64 * 1024 {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if header_end.is_none()
            && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
        {
            let end = pos + 4;
            header_end = Some(end);
            let head = String::from_utf8_lossy(&buf[..pos]);
            let content_len = head
                .lines()
                .find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    if k.trim().eq_ignore_ascii_case("content-length") {
                        v.trim().parse::<usize>().ok()
                    } else {
                        None
                    }
                })
                .unwrap_or(0);
            expected_total = Some(end.saturating_add(content_len));
        }
        if let Some(total) = expected_total
            && buf.len() >= total
        {
            break;
        }
    }
    if buf.is_empty() {
        return Ok(());
    }

    let (status, json) =
        process_http_request(&buf, &store, &world, starting_gold, max_level, admin_token).await;

    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
        json.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.flush().await
}

async fn process_http_request(
    buf: &[u8],
    store: &Store,
    world: &WorldHandle,
    starting_gold: u64,
    max_level: u32,
    admin_token: &str,
) -> (&'static str, String) {
    let req = String::from_utf8_lossy(buf);
    let (head, body) = match req.split_once("\r\n\r\n") {
        Some((h, b)) => (h, b.trim()),
        None => (req.as_ref(), ""),
    };
    let mut header_lines = head.lines();
    let first = header_lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");

    let mut has_browser_header = false;
    let mut provided_token: Option<&str> = None;
    for line in header_lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        if name.eq_ignore_ascii_case("origin") || name.eq_ignore_ascii_case("sec-fetch-site") {
            has_browser_header = true;
        } else if name.eq_ignore_ascii_case("x-arcantia-admin-token") {
            provided_token = Some(value.trim());
        }
    }

    if has_browser_header {
        return (
            "403 Forbidden",
            r#"{"error":"browser requests forbidden"}"#.to_owned(),
        );
    }

    let token_valid = !admin_token.is_empty()
        && provided_token.is_some_and(|tok| {
            auth::constant_time_eq(tok.as_bytes(), admin_token.as_bytes())
        });
    if !token_valid {
        return (
            "401 Unauthorized",
            r#"{"error":"invalid admin token"}"#.to_owned(),
        );
    }

    match (method, path) {
        ("GET", "/admin/players") => match store.list_admin_players(starting_gold).await {
            Ok(mut rows) => {
                let (tx, rx) = tokio::sync::oneshot::channel();
                let online: HashMap<u64, (u32, u64, u64)> =
                    if world.send(WorldCmd::AdminOnlineStats { reply: tx }).await.is_ok() {
                        rx.await
                            .unwrap_or_default()
                            .into_iter()
                            .map(|(id, lvl, xp, g)| (id, (lvl, xp, g)))
                            .collect()
                    } else {
                        HashMap::new()
                    };
                for r in &mut rows {
                    if let Some(&(lvl, xp, g)) = online.get(&r.account_id) {
                        r.online = true;
                        r.level = lvl;
                        r.experience = xp;
                        r.gold = g;
                    }
                }
                (
                    "200 OK",
                    serde_json::to_string(&rows).unwrap_or_else(|_| "[]".into()),
                )
            }
            Err(e) => (
                "500 Internal Server Error",
                serde_json::json!({ "error": e.to_string() }).to_string(),
            ),
        },
        ("POST", "/admin/player/stats") => match serde_json::from_str::<SetStatsReq>(body) {
            Ok(req_data) => {
                let lvl = req_data.level.clamp(1, max_level.max(1));
                let now = crate::now_unix();
                match store
                    .admin_update_stats(
                        req_data.account_id,
                        lvl,
                        req_data.experience,
                        req_data.gold,
                        now,
                    )
                    .await
                {
                    Ok(()) => {
                        let (tx, rx) = tokio::sync::oneshot::channel();
                        let live = if world
                            .send(WorldCmd::AdminSetStats {
                                account_id: req_data.account_id,
                                level: lvl,
                                experience: req_data.experience,
                                gold: req_data.gold,
                                reply: tx,
                            })
                            .await
                            .is_ok()
                        {
                            rx.await.unwrap_or(false)
                        } else {
                            false
                        };
                        (
                            "200 OK",
                            serde_json::json!({ "ok": true, "live": live }).to_string(),
                        )
                    }
                    Err(StoreError::NoCharacter) => (
                        "404 Not Found",
                        serde_json::json!({ "error": StoreError::NoCharacter.to_string() })
                            .to_string(),
                    ),
                    Err(e) => (
                        "500 Internal Server Error",
                        serde_json::json!({ "error": e.to_string() }).to_string(),
                    ),
                }
            }
            Err(e) => (
                "400 Bad Request",
                serde_json::json!({ "error": e.to_string() }).to_string(),
            ),
        },
        ("POST", "/admin/player/delete") => match serde_json::from_str::<DeletePlayerReq>(body) {
            Ok(req_data) => {
                let reason = if req_data.delete_account {
                    "Account wurde vom Server-Admin gelöscht."
                } else {
                    "Charakter wurde vom Server-Admin zurückgesetzt."
                };
                let (tx, rx) = tokio::sync::oneshot::channel();
                let kicked = if world
                    .send(WorldCmd::AdminKickAccount {
                        account_id: req_data.account_id,
                        reason: reason.to_owned(),
                        reply: tx,
                    })
                    .await
                    .is_ok()
                {
                    rx.await.unwrap_or(false)
                } else {
                    false
                };
                let res = if req_data.delete_account {
                    store.admin_delete_account(req_data.account_id).await
                } else {
                    store.admin_delete_character(req_data.account_id).await
                };
                match res {
                    Ok(()) => (
                        "200 OK",
                        serde_json::json!({ "ok": true, "kicked": kicked }).to_string(),
                    ),
                    Err(e) => (
                        "500 Internal Server Error",
                        serde_json::json!({ "error": e.to_string() }).to_string(),
                    ),
                }
            }
            Err(e) => (
                "400 Bad Request",
                serde_json::json!({ "error": e.to_string() }).to_string(),
            ),
        },
        _ => (
            "404 Not Found",
            serde_json::json!({ "error": "not found" }).to_string(),
        ),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use arcantia_protocol::{Appearance, Gender, House};
    use tokio::sync::{mpsc, watch};

    use super::*;
    use crate::config::ServerConfig;
    use crate::content::ContentPack;
    use crate::world::{self, WorldIo};

    fn test_world() -> (WorldHandle, watch::Sender<bool>) {
        let (persist, _) = mpsc::channel(16);
        let (chat, _) = mpsc::channel(16);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let handle = world::spawn(
            ServerConfig::default(),
            ContentPack::default(),
            7777,
            WorldIo {
                persist,
                chat,
                recent_chat: Vec::new(),
                mods: None,
            },
            shutdown_rx,
        );
        (handle, shutdown_tx)
    }

    #[test]
    fn token_file_is_created_persisted_and_restricted() {
        let dir = std::env::temp_dir().join(format!(
            "arcantia-admin-token-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("keys").join("admin.token");

        let t1 = load_or_create_admin_token(&path).unwrap();
        assert_eq!(t1.len(), 64);
        assert!(t1.bytes().all(|b| b.is_ascii_hexdigit()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let t2 = load_or_create_admin_token(&path).unwrap();
        assert_eq!(t1, t2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn blocks_browser_csrf_and_invalid_tokens_and_returns_404_without_character() {
        let store = Store::memory();
        let (world, _shutdown) = test_world();
        let token = "a1b2c3d4".repeat(8);

        // 1. Browser-Header `Origin` -> 403 Forbidden (selbst mit gültigem Token!)
        let req_origin = format!(
            "GET /admin/players HTTP/1.1\r\nHost: 127.0.0.1:7779\r\nOrigin: http://evil.local\r\nX-Arcantia-Admin-Token: {token}\r\n\r\n"
        );
        let (st, body) =
            process_http_request(req_origin.as_bytes(), &store, &world, 100, 40, &token).await;
        assert_eq!(st, "403 Forbidden");
        assert_eq!(body, r#"{"error":"browser requests forbidden"}"#);

        // 2. Browser-Header `Sec-Fetch-Site` -> 403 Forbidden
        let req_sec = format!(
            "POST /admin/player/delete HTTP/1.1\r\nSec-Fetch-Site: cross-site\r\nX-Arcantia-Admin-Token: {token}\r\n\r\n{{\"account_id\":1}}"
        );
        let (st, body) =
            process_http_request(req_sec.as_bytes(), &store, &world, 100, 40, &token).await;
        assert_eq!(st, "403 Forbidden");
        assert_eq!(body, r#"{"error":"browser requests forbidden"}"#);

        // 3. Fehlendes Token -> 401 Unauthorized
        let req_missing = b"GET /admin/players HTTP/1.1\r\nHost: 127.0.0.1:7779\r\n\r\n";
        let (st, body) =
            process_http_request(req_missing, &store, &world, 100, 40, &token).await;
        assert_eq!(st, "401 Unauthorized");
        assert_eq!(body, r#"{"error":"invalid admin token"}"#);

        // 4. Falsches Token -> 401 Unauthorized
        let wrong = "ffffffff".repeat(8);
        let req_wrong = format!(
            "GET /admin/players HTTP/1.1\r\nX-Arcantia-Admin-Token: {wrong}\r\n\r\n"
        );
        let (st, body) =
            process_http_request(req_wrong.as_bytes(), &store, &world, 100, 40, &token).await;
        assert_eq!(st, "401 Unauthorized");
        assert_eq!(body, r#"{"error":"invalid admin token"}"#);

        // 5. Gültiges Token -> 200 OK
        let req_ok = format!(
            "GET /admin/players HTTP/1.1\r\nX-Arcantia-Admin-Token:  {token}  \r\n\r\n"
        );
        let (st, body) =
            process_http_request(req_ok.as_bytes(), &store, &world, 100, 40, &token).await;
        assert_eq!(st, "200 OK");
        assert_eq!(body, "[]");

        // 6. Account ohne Charakter -> POST /admin/player/stats liefert 404 Not Found
        let acc_id = store.create_account("NoChar", "nochar", "h", 1).await.unwrap();
        let payload = format!(r#"{{"account_id":{acc_id},"level":10,"experience":500,"gold":250}}"#);
        let req_404 = format!(
            "POST /admin/player/stats HTTP/1.1\r\nX-Arcantia-Admin-Token: {token}\r\nContent-Length: {}\r\n\r\n{payload}",
            payload.len()
        );
        let (st, _) =
            process_http_request(req_404.as_bytes(), &store, &world, 100, 40, &token).await;
        assert_eq!(st, "404 Not Found");

        // Mit Charakter -> 200 OK
        store
            .create_character(
                acc_id,
                &Appearance {
                    house: House::Gryffindor,
                    gender: Gender::Male,
                },
                2,
            )
            .await
            .unwrap();
        let (st, _) =
            process_http_request(req_404.as_bytes(), &store, &world, 100, 40, &token).await;
        assert_eq!(st, "200 OK");
    }
}
