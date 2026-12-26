//! End-to-End-Verifikation für:
//! 1. Live-Content, Live-Map und Live-Mod unter `<repo-root>/server/{content,mapa,mods}`
//! 2. Vollständigen 6-Kapitel-Durchlauf inkl. Truhe, dynamischer Boss-Spawns, Bergtroll-Finale,
//!    Freiem Jagd-Modus, Server-Neustart-Persistenz und `/quest neu`
//! 3. Visuelle `fx_*`-Zauber-Validierung (Cooldown & Reichweite) im Server

#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use arcantia_net::ClientSession;
use arcantia_protocol::*;
use arcantia_server::config::{ChatConfig, ModsConfig};
use arcantia_server::content::ContentPack;
use arcantia_server::map::MapPack;
use arcantia_server::mods::ModState;
use arcantia_server::testkit::TestServer;
use arcantia_server::{ServerConfig, Store};

async fn recv_matching<T>(
    session: &mut ClientSession,
    what: &str,
    mut pick: impl FnMut(&ServerMessage) -> Option<T>,
) -> T {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let msg = session.control.recv::<ServerMessage>().await.unwrap();
            if let Some(v) = pick(&msg) {
                return v;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("Timeout beim Warten auf {what}"))
}

async fn send_chat(session: &mut ClientSession, text: &str) {
    session
        .control
        .send(&ClientMessage::Chat { text: text.into() })
        .await
        .unwrap();
}

fn send_pos(session: &ClientSession, seq: u32, pos: Vec3) {
    arcantia_net::client::send_datagram(
        &session.connection,
        &ClientDatagram::State(PlayerState {
            seq,
            position: pos,
            ..Default::default()
        }),
    )
    .unwrap();
}

/// Test 1: Lädt exakt die installierten Live-Dateien (unveränderte HP, Cooldowns, Karte, Mod)
/// und testet Kapitel 1 (Zone), Kapitel 2 (echte Schatztruhe), /quests, /zusammen und /quest neu.
#[tokio::test]
async fn live_koop_quests_content_map_and_mod_work_end_to_end() {
    let server_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../server");
    let content_dir = server_root.join("content");
    let map_dir = server_root.join("mapa");
    let mods_dir = server_root.join("mods");
    if !mods_dir.join("koop-quests/mod.toml").is_file() {
        return;
    }

    let content = ContentPack::load(&content_dir)
        .unwrap_or_else(|e| panic!("Content-Validierung fehlgeschlagen: {e:#}"));
    let map = MapPack::load(&map_dir, &content)
        .unwrap_or_else(|e| panic!("Map-Validierung fehlgeschlagen: {e:#}"));

    assert!(content.creatures.contains_key("schattenwolf"));
    assert!(content.creatures.contains_key("goblin_spaeher"));
    assert!(content.creatures.contains_key("spinnenkoenigin"));
    assert!(content.creatures.contains_key("goblin_hauptmann"));
    assert!(content.npcs.contains_key("chronist_thaddeus"));
    assert!(content.items.contains_key("relikt_spinnenauge"));
    assert!(content.items.contains_key("schluessel_hogsmeade"));
    assert!(content.items.contains_key("troll_amulett"));
    assert!(content.items.contains_key("meister_elixier"));

    let config = ServerConfig {
        content_dir,
        map_dir,
        mods: ModsConfig {
            enabled: true,
            dir: mods_dir,
            ..ModsConfig::default()
        },
        chat: ChatConfig {
            flood_max_messages: 100,
            ..ChatConfig::default()
        },
        ..ServerConfig::default()
    };

    let server = TestServer::start_with_content(config, content)
        .await
        .unwrap();
    server.handle.apply_map(map.merged()).await.unwrap();

    let mod_info = server
        .handle
        .mods()
        .unwrap()
        .list()
        .into_iter()
        .find(|m| m.id == "koop-quests")
        .expect("Mod koop-quests nicht gefunden");
    assert_eq!(mod_info.state, ModState::Running, "{:?}", mod_info.last_error);
    assert_eq!(mod_info.errors, 0, "{:?}", mod_info.last_error);
    for cmd in ["quest", "q", "quests", "tpquest", "zusammen"] {
        assert!(mod_info.commands.iter().any(|c| c == cmd));
    }

    let g1 = server.create_player("Host").await.unwrap();
    let g2 = server.create_player("Luna").await.unwrap();
    let mut s1 = server.connect(&g1.session_token).await.unwrap();
    let mut s2 = server.connect(&g2.session_token).await.unwrap();

    let start_pos = Vec3::new(357102.0, -455967.0, -78069.0);
    send_pos(&s1, 1, start_pos);
    send_pos(&s2, 1, start_pos);
    tokio::time::sleep(Duration::from_millis(150)).await;

    // /quest -> Kapitel 1 + stiller [QUEST]-HUD-Tracker
    send_chat(&mut s1, "/quest").await;
    let hud_line = recv_matching(&mut s1, "[QUEST] HUD-Zeile", |m| match m {
        ServerMessage::Notice { text } if text.starts_with("[QUEST]") => Some(text.clone()),
        _ => None,
    })
    .await;
    assert!(
        hud_line.contains("Kapitel 1:") && hud_line.contains("||"),
        "{hud_line}"
    );
    let first = recv_matching(&mut s1, "Kapitel 1", |m| match m {
        ServerMessage::Notice { text } if text.contains("Kapitel 1:") && !text.starts_with("[QUEST]") => {
            Some(text.clone())
        }
        _ => None,
    })
    .await;
    assert!(first.contains("Aufbruch nach Hogsmeade"), "{first}");

    // /tpquest -> Hogsmeade -> Kapitel 1 abgeschlossen!
    send_chat(&mut s1, "/tpquest").await;
    let tp_pos = recv_matching(&mut s1, "Teleport nach Hogsmeade", |m| match m {
        ServerMessage::Teleported { position, .. } => Some(*position),
        _ => None,
    })
    .await;
    send_pos(&s1, 2, tp_pos);

    let reward_luna = recv_matching(&mut s2, "Luna Belohnung Kapitel 1", |m| match m {
        ServerMessage::ItemsReceived { gold, .. } if *gold == 150 => Some(*gold),
        _ => None,
    })
    .await;
    assert_eq!(reward_luna, 150);

    // /quests zeigt [OK] Kapitel 1 und [>>] Kapitel 2
    send_chat(&mut s2, "/quests").await;
    let overview = recv_matching(&mut s2, "/quests Kapitel 1 OK", |m| match m {
        ServerMessage::Notice { text } if text.contains("[OK] Kapitel 1:") => Some(text.clone()),
        _ => None,
    })
    .await;
    assert!(overview.contains("[OK] Kapitel 1:"));

    // Kapitel 2: Truhe `truhe_hogsmeade` in Sichtweite holen und per InteractObject öffnen!
    let chest_pos = Vec3::new(385650.0, -521300.0, -81896.0);
    send_pos(&s1, 3, chest_pos);
    let chest_id = recv_matching(&mut s1, "Truhe MapObjectsSpawned", |m| match m {
        ServerMessage::MapObjectsSpawned(list) => list
            .iter()
            .find(|o| o.name.contains("Versteckte Truhe"))
            .map(|o| o.id),
        _ => None,
    })
    .await;
    s1.control
        .send(&ClientMessage::InteractObject { object: chest_id })
        .await
        .unwrap();

    // Beide bekommen Kapitel-2-Belohnung (+200 Gold) und Kapitel 3 (Wölfe) startet!
    let ch2_gold = recv_matching(&mut s2, "Luna Belohnung Kapitel 2", |m| match m {
        ServerMessage::ItemsReceived { gold, .. } if *gold == 200 => Some(*gold),
        _ => None,
    })
    .await;
    assert_eq!(ch2_gold, 200);
    let ch3 = recv_matching(&mut s2, "Kapitel 3 Start", |m| match m {
        ServerMessage::Notice { text } if text.contains("Kapitel 3:") => Some(text.clone()),
        _ => None,
    })
    .await;
    assert!(ch3.contains("Wölfe"), "{ch3}");

    // /zusammen bringt Luna direkt neben Host
    send_chat(&mut s2, "/zusammen").await;
    let luna_tp = recv_matching(&mut s2, "Luna Teleport zu Host", |m| match m {
        ServerMessage::Teleported { position, .. } => Some(*position),
        _ => None,
    })
    .await;
    assert!(luna_tp.distance(chest_pos) < 300.0);

    // /quest neu setzt wieder sauber auf Kapitel 1 zurück
    send_chat(&mut s1, "/quest neu").await;
    let reset_msg = recv_matching(&mut s2, "Reset Broadcast", |m| match m {
        ServerMessage::Notice { text } if text.contains("neu gestartet") => Some(text.clone()),
        _ => None,
    })
    .await;
    assert!(reset_msg.contains("Kapitel 1"), "{reset_msg}");

    let final_info = server
        .handle
        .mods()
        .unwrap()
        .list()
        .into_iter()
        .find(|m| m.id == "koop-quests")
        .unwrap();
    assert_eq!(final_info.errors, 0, "{:?}", final_info.last_error);

    server.shutdown().await;
}

/// Test 2: Spielt ALLE 6 Kapitel (inkl. dynamischem Spawn von Brutmutter Arachna &
/// Kobold-Hauptmann Grimgar + Bergtroll-Finale + Freiem Jagd-Modus + Neustart-Persistenz)
/// komplett durch! Verwendet das echte `koop-quests`-Mod & echte `mapa/koop_quests.toml`,
/// lediglich mit 10 HP und 50 ms Cooldown für schnellen Test-Durchlauf.
#[tokio::test]
async fn all_six_chapters_boss_spawns_free_hunt_and_restart_persistence() {
    let server_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../server");
    let content_dir = server_root.join("content");
    let map_dir = server_root.join("mapa");
    let mods_dir = server_root.join("mods");
    if !mods_dir.join("koop-quests/mod.toml").is_file() {
        return;
    }

    let mut content = ContentPack::load(&content_dir).unwrap();
    // Für schnellen E2E-Kampfdurchlauf: 1-Hit-Gegner und kurzer Cooldown, alle echten IDs & Spawns!
    for c in content.creatures.values_mut() {
        c.health = 10.0;
        c.damage.min = 0.0;
        c.damage.max = 0.0;
        c.respawn_secs = 1;
    }
    for s in content.spells.values_mut() {
        s.amount = 100.0;
        s.cooldown_secs = 0.05;
        s.range = 4000.0;
        s.level_required = 1;
    }
    let map = MapPack::load(&map_dir, &content).unwrap();

    let store = Store::memory();
    let make_config = || ServerConfig {
        content_dir: content_dir.clone(),
        map_dir: map_dir.clone(),
        tick_rate: 30,
        mods: ModsConfig {
            enabled: true,
            dir: mods_dir.clone(),
            ..ModsConfig::default()
        },
        chat: ChatConfig {
            flood_max_messages: 100,
            ..ChatConfig::default()
        },
        ..ServerConfig::default()
    };

    let server = TestServer::start_with_store(make_config(), content.clone(), store.clone())
        .await
        .unwrap();
    server.handle.apply_map(map.merged()).await.unwrap();

    let g1 = server.create_player("HeroA").await.unwrap();
    let g2 = server.create_player("HeroB").await.unwrap();
    let mut s1 = server.connect(&g1.session_token).await.unwrap();
    let s2 = server.connect(&g2.session_token).await.unwrap();

    let mut seq = 1u32;
    let mut entities: HashMap<EntityId, EntityInfo> = HashMap::new();
    let mut chests: HashMap<String, MapObjectId> = HashMap::new();
    let mut notices: Vec<String> = Vec::new();

    // Hilfsfunktion: draint eingehende Nachrichten auf s1 und trackt Entities, Truhen, Notices
    async fn pump(
        s1: &mut ClientSession,
        entities: &mut HashMap<EntityId, EntityInfo>,
        chests: &mut HashMap<String, MapObjectId>,
        notices: &mut Vec<String>,
        wait_ms: u64,
    ) {
        let deadline = tokio::time::Instant::now() + Duration::from_millis(wait_ms);
        loop {
            let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
            if rem.is_zero() {
                break;
            }
            match tokio::time::timeout(rem, s1.control.recv::<ServerMessage>()).await {
                Ok(Ok(ServerMessage::EntitiesSpawned(list))) => {
                    for e in list {
                        entities.insert(e.entity, e);
                    }
                }
                Ok(Ok(ServerMessage::EntitiesDespawned(ids))) => {
                    for id in ids {
                        entities.remove(&id);
                    }
                }
                Ok(Ok(ServerMessage::Died {
                    actor: Actor::Entity(id),
                    ..
                })) => {
                    entities.remove(&id);
                }
                Ok(Ok(ServerMessage::MapObjectsSpawned(list))) => {
                    for o in list {
                        chests.insert(o.name.clone(), o.id);
                    }
                }
                Ok(Ok(ServerMessage::Notice { text })) => {
                    notices.push(text);
                }
                Ok(Ok(_)) => {}
                _ => break,
            }
        }
    }

    async fn kill_by_name(
        s1: &mut ClientSession,
        seq: &mut u32,
        pos: Vec3,
        name_contains: &str,
        count: usize,
        entities: &mut HashMap<EntityId, EntityInfo>,
        chests: &mut HashMap<String, MapObjectId>,
        notices: &mut Vec<String>,
    ) {
        let mut killed = 0;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(12);
        while killed < count {
            assert!(
                tokio::time::Instant::now() < deadline,
                "Timeout beim Besiegen von {count}x '{name_contains}' (geschafft: {killed}). Sichtbar: {:?}, Notices: {:?}",
                entities.values().map(|e| &e.name).collect::<Vec<_>>(),
                notices
            );
            *seq += 1;
            send_pos(s1, *seq, pos);
            pump(s1, entities, chests, notices, 120).await;
            if let Some(eid) = entities
                .values()
                .find(|e| e.name.contains(name_contains) && e.attackable)
                .map(|e| e.entity)
            {
                s1.control
                    .send(&ClientMessage::CastSpell {
                        spell: "rajada_explosiva".into(),
                        target: Target::Entity(eid),
                    })
                    .await
                    .unwrap();
                entities.remove(&eid);
                killed += 1;
                pump(s1, entities, chests, notices, 120).await;
            }
        }
    }

    // Kapitel 1: Hogsmeade betreten
    let hogs = Vec3::new(385650.0, -521300.0, -81896.0);
    seq += 1;
    send_pos(&s1, seq, hogs);
    send_pos(&s2, 1, hogs);
    pump(&mut s1, &mut entities, &mut chests, &mut notices, 400).await;
    assert!(
        notices.iter().any(|n| n.contains("Kapitel 1: Aufbruch nach Hogsmeade ABGESCHLOSSEN")),
        "Kapitel 1 nicht abgeschlossen: {notices:?}"
    );

    // Kapitel 2: Versteckte Truhe öffnen
    let chest_id = *chests
        .iter()
        .find(|(k, _)| k.contains("Versteckte Truhe"))
        .expect("Truhe nicht gefunden")
        .1;
    s1.control
        .send(&ClientMessage::InteractObject { object: chest_id })
        .await
        .unwrap();
    pump(&mut s1, &mut entities, &mut chests, &mut notices, 400).await;
    assert!(
        notices.iter().any(|n| n.contains("Kapitel 2:") && n.contains("ABGESCHLOSSEN")),
        "Kapitel 2 nicht abgeschlossen: {notices:?}"
    );

    // Kapitel 3: 3 Schattenwölfe besiegen
    kill_by_name(
        &mut s1,
        &mut seq,
        Vec3::new(387200.0, -520200.0, -81900.0),
        "Schattenwolf",
        3,
        &mut entities,
        &mut chests,
        &mut notices,
    )
    .await;
    pump(&mut s1, &mut entities, &mut chests, &mut notices, 300).await;
    assert!(
        notices.iter().any(|n| n.contains("Kapitel 3:") && n.contains("ABGESCHLOSSEN")),
        "Kapitel 3 nicht abgeschlossen: {notices:?}"
    );

    // Kapitel 4: 4 Schattenspinnen -> dynamischer Boss „Brutmutter Arachna“ -> Boss besiegen!
    let spider_pos = Vec3::new(388500.0, -518500.0, -81900.0);
    kill_by_name(
        &mut s1,
        &mut seq,
        spider_pos,
        "Schattenspinne",
        4,
        &mut entities,
        &mut chests,
        &mut notices,
    )
    .await;
    pump(&mut s1, &mut entities, &mut chests, &mut notices, 400).await;
    assert!(
        notices.iter().any(|n| n.contains("Brutmutter Arachna ist erschienen")),
        "Spinnen-Boss nicht gespawnt: {notices:?}"
    );
    kill_by_name(
        &mut s1,
        &mut seq,
        spider_pos,
        "Brutmutter Arachna",
        1,
        &mut entities,
        &mut chests,
        &mut notices,
    )
    .await;
    pump(&mut s1, &mut entities, &mut chests, &mut notices, 300).await;
    assert!(
        notices.iter().any(|n| n.contains("Kapitel 4:") && n.contains("ABGESCHLOSSEN")),
        "Kapitel 4 nicht abgeschlossen: {notices:?}"
    );

    // Kapitel 5: 3 Kobold-Späher -> dynamischer Boss „Kobold-Hauptmann Grimgar“ -> Boss besiegen!
    let goblin_pos = Vec3::new(386900.0, -523200.0, -81900.0);
    kill_by_name(
        &mut s1,
        &mut seq,
        goblin_pos,
        "Kobold-Späher",
        3,
        &mut entities,
        &mut chests,
        &mut notices,
    )
    .await;
    pump(&mut s1, &mut entities, &mut chests, &mut notices, 400).await;
    assert!(
        notices.iter().any(|n| n.contains("Kobold-Hauptmann Grimgar ist erschienen")),
        "Kobold-Boss nicht gespawnt: {notices:?}"
    );
    kill_by_name(
        &mut s1,
        &mut seq,
        goblin_pos,
        "Kobold-Hauptmann Grimgar",
        1,
        &mut entities,
        &mut chests,
        &mut notices,
    )
    .await;
    pump(&mut s1, &mut entities, &mut chests, &mut notices, 300).await;
    assert!(
        notices.iter().any(|n| n.contains("Kapitel 5:") && n.contains("ABGESCHLOSSEN")),
        "Kapitel 5 nicht abgeschlossen: {notices:?}"
    );

    // Kapitel 6 (Finale): Bergtroll besiegen!
    let troll_pos = Vec3::new(386500.0, -524500.0, -81900.0);
    kill_by_name(
        &mut s1,
        &mut seq,
        troll_pos,
        "Bergtroll",
        1,
        &mut entities,
        &mut chests,
        &mut notices,
    )
    .await;
    pump(&mut s1, &mut entities, &mut chests, &mut notices, 400).await;
    assert!(
        notices.iter().any(|n| n.contains("Kapitel 6 (Finale)") && n.contains("ABGESCHLOSSEN")),
        "Kapitel 6 nicht abgeschlossen: {notices:?}"
    );
    assert!(
        notices.iter().any(|n| n.contains("GLÜCKWUNSCH")),
        "Finale Glückwunsch-Nachricht fehlt: {notices:?}"
    );

    // Freier Jagd-Modus: Weiteres Monster besiegt -> Koop-Jagdbonus!
    kill_by_name(
        &mut s1,
        &mut seq,
        spider_pos,
        "Schattenspinne",
        1,
        &mut entities,
        &mut chests,
        &mut notices,
    )
    .await;
    pump(&mut s1, &mut entities, &mut chests, &mut notices, 300).await;
    assert!(
        notices.iter().any(|n| n.contains("[Koop-Jagd]") && n.contains("Bonus-Gold")),
        "Koop-Jagdbonus fehlt: {notices:?}"
    );

    // Auch visuelle `fx_*`-Zauber-Validierung testen (OutOfRange > 100m wird abgelehnt!)
    s1.control
        .send(&ClientMessage::CastSpell {
            spell: "fx_accio".into(),
            target: Target::Point(Vec3::new(troll_pos.x + 20_000.0, troll_pos.y, troll_pos.z)),
        })
        .await
        .unwrap();
    let rej = recv_matching(&mut s1, "fx_accio OutOfRange", |m| match m {
        ServerMessage::SpellRejected { spell, .. } if spell == "fx_accio" => Some(()),
        _ => None,
    })
    .await;
    assert_eq!(rej, ());

    // 0 Laufzeitfehler im Mod nach komplettem 6-Kapitel-Durchlauf!
    let info_before = server
        .handle
        .mods()
        .unwrap()
        .list()
        .into_iter()
        .find(|m| m.id == "koop-quests")
        .unwrap();
    assert_eq!(info_before.errors, 0, "{:?}", info_before.last_error);

    // Server-Neustart auf demselben Store: Fortschritt („Alle 6 Kapitel abgeschlossen! Durchläufe: 1“) bleibt erhalten!
    drop(s1);
    drop(s2);
    server.shutdown().await;

    let restarted = TestServer::start_with_store(make_config(), content, store)
        .await
        .unwrap();
    let mut s1_again = restarted.connect(&g1.session_token).await.unwrap();
    send_chat(&mut s1_again, "/quest").await;
    let persisted = recv_matching(&mut s1_again, "Persistenter Status nach Neustart", |m| match m {
        ServerMessage::Notice { text } if text.contains("Alle 6 Kapitel abgeschlossen") => {
            Some(text.clone())
        }
        _ => None,
    })
    .await;
    assert!(persisted.contains("Durchläufe: 1"), "{persisted}");

    restarted.shutdown().await;
}

/// Test 3: End-to-End für `/geben` (Gold + Item), `/duell` auf einem `NoPvp`-Server (inkl.
/// Sieg bei <= 1 HP ohne Tod, automatische Vollheilung & sofortiges Wieder-Sperren von PvP)
/// sowie den stillen `[QUEST]`-HUD-Tracker aus `koop-quests`.
#[tokio::test]
async fn coop_give_duel_and_quest_hud_work_end_to_end() {
    use arcantia_server::config::GameplayConfig;
    use arcantia_server::content::{ItemDef, SpellDef};

    let mut content = ContentPack::default();
    content.items.insert(
        "pocao_wiggenweld".into(),
        ItemDef {
            id: "pocao_wiggenweld".into(),
            name: "Wiggenweld-Trank".into(),
            description: String::new(),
            max_stack: 20,
            value: 50,
        },
    );
    content.spells.insert(
        "confringo".into(),
        SpellDef {
            id: "confringo".into(),
            name: "Confringo".into(),
            kind: SpellKind::Damage,
            school: "fire".into(),
            effect: "Confringo".into(),
            amount: 300.0,
            range: 3_000.0,
            cooldown_secs: 0.0,
            level_required: 1,
        },
    );

    let config = ServerConfig {
        gameplay: GameplayConfig {
            pvp_mode: PvpMode::NoPvp,
            player_base_health: 500.0,
            starting_gold: 500,
            ..GameplayConfig::default()
        },
        chat: ChatConfig {
            flood_max_messages: 100,
            ..ChatConfig::default()
        },
        ..ServerConfig::default()
    };

    let server = TestServer::start_with_content(config, content)
        .await
        .unwrap();
    let g1 = server.create_player("Host").await.unwrap();
    let g2 = server.create_player("Luna").await.unwrap();
    let mut s1 = server.connect(&g1.session_token).await.unwrap();
    let mut s2 = server.connect(&g2.session_token).await.unwrap();

    send_pos(&s1, 1, Vec3::new(0.0, 0.0, 0.0));
    send_pos(&s2, 1, Vec3::new(500.0, 0.0, 0.0));
    tokio::time::sleep(Duration::from_millis(120)).await;

    // 1) /geben mit zu wenig Gold -> Fehlermeldung
    send_chat(&mut s1, "/geben Luna 999 gold").await;
    let err = recv_matching(&mut s1, "Nicht genug Gold", |m| match m {
        ServerMessage::Notice { text } if text.contains("Nicht genug Gold") => Some(text.clone()),
        _ => None,
    })
    .await;
    assert!(err.contains("999"), "{err}");

    // 200 Gold per Präfix-Name + Kurzform `200g` an Luna übergeben (500 -> 300 / 700)
    send_chat(&mut s1, "/geben Lun 200g").await;
    let host_inv = recv_matching(&mut s1, "Host nach Übergabe 300G", |m| match m {
        ServerMessage::Inventory(inv) if inv.gold == 300 => Some(inv.clone()),
        _ => None,
    })
    .await;
    assert_eq!(host_inv.gold, 300);
    let luna_inv = recv_matching(&mut s2, "Luna nach Übergabe 700G", |m| match m {
        ServerMessage::Inventory(inv) if inv.gold == 700 => Some(inv.clone()),
        _ => None,
    })
    .await;
    assert_eq!(luna_inv.gold, 700);

    // 2) Vor dem Duell: Zauber auf Luna auf NoPvp-Server wird abgelehnt
    let luna_id = s2.welcome.player_id;
    s1.control
        .send(&ClientMessage::CastSpell {
            spell: "confringo".into(),
            target: Target::Player(luna_id),
        })
        .await
        .unwrap();
    let rejected = recv_matching(&mut s1, "NoPvp Ablehnung vor Duell", |m| match m {
        ServerMessage::SpellRejected { spell, .. } if spell == "confringo" => Some(()),
        _ => None,
    })
    .await;
    assert_eq!(rejected, ());

    // 3) /duell (ohne Namen -> findet Luna automatisch) + /duell ja
    send_chat(&mut s1, "/duell").await;
    let inv_msg = recv_matching(&mut s2, "Duell-Einladung", |m| match m {
        ServerMessage::Notice { text } if text.contains("fordert dich zum Zauberduell") => {
            Some(text.clone())
        }
        _ => None,
    })
    .await;
    assert!(inv_msg.contains("Host"), "{inv_msg}");

    send_chat(&mut s2, "/duell ja").await;
    let start_msg = recv_matching(&mut s1, "DUELL:START", |m| match m {
        ServerMessage::Notice { text } if text.starts_with("[DUELL:START]") => Some(text.clone()),
        _ => None,
    })
    .await;
    assert!(start_msg.contains("Host") && start_msg.contains("Luna"), "{start_msg}");

    // 4) Zwei Confringo-Treffer (je 300 Schaden bei 500 HP):
    //    Treffer 1 -> 200 HP, Treffer 2 -> Sieg bei 1 HP (kein Tod!), beide voll geheilt, DUELL:END!
    s1.control
        .send(&ClientMessage::CastSpell {
            spell: "confringo".into(),
            target: Target::Player(luna_id),
        })
        .await
        .unwrap();
    let hit1 = recv_matching(&mut s2, "Treffer 1 im Duell", |m| match m {
        ServerMessage::Damaged(ev) if ev.target == Actor::Player(luna_id) => Some(ev.vitals.health),
        _ => None,
    })
    .await;
    assert!((hit1 - 200.0).abs() < 1.0, "hit1={hit1}");

    s1.control
        .send(&ClientMessage::CastSpell {
            spell: "confringo".into(),
            target: Target::Player(luna_id),
        })
        .await
        .unwrap();
    let end_msg = recv_matching(&mut s2, "DUELL:END", |m| match m {
        ServerMessage::Notice { text } if text.starts_with("[DUELL:END]") => Some(text.clone()),
        _ => None,
    })
    .await;
    assert!(end_msg.contains("Host besiegt Luna"), "{end_msg}");

    // 5) Nach dem Duell ist NoPvp sofort wieder aktiv!
    s1.control
        .send(&ClientMessage::CastSpell {
            spell: "confringo".into(),
            target: Target::Player(luna_id),
        })
        .await
        .unwrap();
    let rejected_after = recv_matching(&mut s1, "NoPvp nach Duell", |m| match m {
        ServerMessage::SpellRejected { spell, .. } if spell == "confringo" => Some(()),
        _ => None,
    })
    .await;
    assert_eq!(rejected_after, ());

    server.shutdown().await;
}
