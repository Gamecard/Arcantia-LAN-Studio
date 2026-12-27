//! Rein lokale Admin-HTTP-API (`127.0.0.1:7779`) für den Arcantia Studio-Launcher.
//!
//! Bindet ausschließlich an `127.0.0.1` (niemals aus dem LAN oder Internet erreichbar).
//! Ermöglicht das Auslesen aller Spieler & Charaktere sowie das Live-Ändern von
//! Stufe, XP und Gold (sofort im laufenden Spiel UND dauerhaft in MySQL).

use std::collections::HashMap;

use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tracing::{info, warn};

use crate::db::Store;
use crate::world::{WorldCmd, WorldHandle};

pub const LOCAL_ADMIN_PORT: u16 = 7779;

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

pub fn spawn(
    store: Store,
    world: WorldHandle,
    starting_gold: u64,
    max_level: u32,
) -> tokio::task::JoinHandle<()> {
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
            tokio::spawn(async move {
                let _ = handle_conn(stream, store, world, starting_gold, max_level).await;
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
        if header_end.is_none() {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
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
                expected_total = Some(end + content_len);
            }
        }
        if let Some(total) = expected_total {
            if buf.len() >= total {
                break;
            }
        }
    }
    if buf.is_empty() {
        return Ok(());
    }
    let req = String::from_utf8_lossy(&buf);
    let mut lines = req.lines();
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");
    let body = req.split_once("\r\n\r\n").map_or("", |(_, b)| b.trim());

    let (status, json) = match (method, path) {
        ("GET", "/admin/players") => {
            match store.list_admin_players(starting_gold).await {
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
            }
        }
        ("POST", "/admin/player/stats") => match serde_json::from_str::<SetStatsReq>(body) {
            Ok(req_data) => {
                let lvl = req_data.level.clamp(1, max_level.max(1));
                let now = crate::now_unix();
                match store
                    .admin_update_stats(req_data.account_id, lvl, req_data.experience, req_data.gold, now)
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
    };

    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
        json.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.flush().await
}
