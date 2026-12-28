//! Ponta a ponta sem o jogo, com conteúdo no servidor: criaturas replicadas para o mod,
//! feitiço lançado por um mod relatado ao servidor (#19) e efeito visual no outro mod.

#![allow(clippy::unwrap_used)] // testes podem usar unwrap

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use arcantia_mod::game::{
    CastTarget, GameBridge, GameLock, Loadout, LocalCast, SpellVisual, WorldPhase,
};
use arcantia_mod::handoff::config::ModConfig;
use arcantia_mod::handoff::status::NullReporter;
use arcantia_mod::runtime::net::NetClient;
use arcantia_mod::runtime::sync_loop;
use arcantia_protocol::handoff::LaunchTicket;
use arcantia_protocol::{
    Actor, AvatarPreset, AvatarSlot, CharacterLook, EntityId, EntityInfo, EntityState, PlayerId,
    PlayerInfo, PlayerState, Rot3, Target, Vec3, Vitals,
};
use arcantia_server::ServerConfig;
use arcantia_server::content::ContentPack;
use arcantia_server::testkit::TestServer;

const CONTENT: &str = r#"
[[spell]]
id = "rajada"
name = "Rajada"
kind = "damage"
school = "fogo"
effect = "ConfringoSpellTool"
amount = 5.0
range = 2500.0
cooldown_secs = 0.5

[[creature]]
id = "lobo"
name = "Lobo"
archetype = "BP_Wolf_C"
health = 10000.0
damage = { min = 1.0, max = 2.0 }

[[spawn]]
id = "toca"
entity = "lobo"
position = [300.0, 0.0, 0.0]
count = 1
"#;

fn look() -> CharacterLook {
    CharacterLook {
        presets: vec![AvatarPreset {
            slot: AvatarSlot::HairStyle,
            name: "Hair_Short_01".into(),
        }],
    }
}

#[derive(Default)]
struct Seen {
    entities: Vec<EntityInfo>,
    entity_updates: usize,
    visuals: Vec<SpellVisual>,
    remotes: Vec<PlayerId>,
    loadouts: Vec<Loadout>,
    vitals: Vec<(Actor, Vitals)>,
}

/// Ponte falsa: já no mundo, parada perto da criatura. Se `caster`, "lança" Confringo na
/// primeira entidade vista, de tempos em tempos.
struct FakeBridge {
    seen: Arc<Mutex<Seen>>,
    caster: bool,
    tick: u32,
}

impl GameBridge for FakeBridge {
    fn world_phase(&mut self) -> WorldPhase {
        WorldPhase::InWorld
    }
    fn local_state(&mut self) -> Option<PlayerState> {
        self.tick += 1;
        Some(PlayerState {
            position: Vec3::new(0.0, 0.0, 0.0),
            ..Default::default()
        })
    }
    fn on_player_joined(&mut self, _info: &PlayerInfo) {}
    fn on_player_left(&mut self, _player_id: PlayerId) {}
    fn apply_remote(&mut self, player_id: PlayerId, _state: &PlayerState) {
        self.seen.lock().unwrap().remotes.push(player_id);
    }
    fn show_message(&mut self, _text: &str) {}
    fn on_entity_spawned(&mut self, info: &EntityInfo) {
        self.seen.lock().unwrap().entities.push(info.clone());
    }
    fn apply_entity(&mut self, _entity: EntityId, _state: &EntityState) {
        self.seen.lock().unwrap().entity_updates += 1;
    }
    fn poll_local_casts(&mut self) -> Vec<LocalCast> {
        if !self.caster || !self.tick.is_multiple_of(15) {
            return Vec::new();
        }
        let seen = self.seen.lock().unwrap();
        // Só depois de ver o outro jogador: assim ele já está na área de interesse.
        match (seen.entities.first(), seen.remotes.is_empty()) {
            (Some(_), false) => vec![LocalCast {
                game_spell: "BP_ConfringoSpell_C".into(),
                // O jogo não travou em ninguém: vale quem está na mira (a criatura, em +X).
                target: CastTarget::None,
                aim: Some(Rot3::default()),
            }],
            _ => Vec::new(),
        }
    }
    fn game_locks(&mut self) -> Vec<GameLock> {
        // Parte da lista que o jogo carrega: os padrões do servidor (`Menu_*`) abrem só o que casa.
        ["Menu_SpellSelection", "M_Story_Checkpoint"]
            .map(|name| GameLock {
                name: name.to_owned(),
                locked: true,
            })
            .to_vec()
    }
    fn apply_loadout(&mut self, loadout: &Loadout) -> anyhow::Result<()> {
        self.seen.lock().unwrap().loadouts.push(loadout.clone());
        Ok(())
    }
    fn set_vitals(&mut self, actor: Actor, vitals: Vitals) {
        self.seen.lock().unwrap().vitals.push((actor, vitals));
    }
    fn play_spell_effect(&mut self, visual: &SpellVisual) {
        self.seen.lock().unwrap().visuals.push(visual.clone());
    }
}

fn ticket(server: &TestServer, username: &str, token: &str) -> LaunchTicket {
    LaunchTicket {
        server_address: server.game_address(),
        cert_fingerprint: Some(server.handle.fingerprint.clone()),
        username: username.into(),
        session_token: token.into(),
        created_at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs(),
    }
}

async fn wait_for(mut probe: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if probe() {
            return true;
        }
        if Instant::now() > deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn player_with_look(server: &TestServer, name: &str) -> String {
    let grant = server.create_player(name).await.unwrap();
    let account = server
        .store
        .find_account(&name.to_lowercase())
        .await
        .unwrap()
        .unwrap()
        .id;
    server
        .store
        .save_look(account, arcantia_protocol::Gender::Female, &look(), 0)
        .await
        .unwrap();
    grant.session_token
}

#[tokio::test(flavor = "multi_thread")]
async fn entities_and_spells_reach_the_mods() {
    let content = ContentPack::from_sources([(PathBuf::from("c.toml"), CONTENT)]).unwrap();
    let server = TestServer::start_with_content(ServerConfig::default(), content)
        .await
        .unwrap();
    let dora = player_with_look(&server, "Dora").await;
    let enzo = player_with_look(&server, "Enzo").await;

    let stop = Arc::new(AtomicBool::new(false));
    let config = ModConfig {
        sync_rate: 30,
        interpolation_delay_ms: 50,
        ..Default::default()
    };
    let spawn_mod = |ticket: LaunchTicket, bridge: FakeBridge| {
        let (stop, config) = (stop.clone(), config.clone());
        std::thread::spawn(move || {
            let mut bridge = bridge;
            let net = NetClient::start(ticket);
            sync_loop(&mut bridge, &net, &config, &NullReporter, &stop);
            net.shutdown();
        })
    };

    let dora_seen = Arc::new(Mutex::new(Seen::default()));
    let enzo_seen = Arc::new(Mutex::new(Seen::default()));
    let dora_thread = spawn_mod(
        ticket(&server, "Dora", &dora),
        FakeBridge {
            seen: dora_seen.clone(),
            caster: true,
            tick: 0,
        },
    );
    let enzo_thread = spawn_mod(
        ticket(&server, "Enzo", &enzo),
        FakeBridge {
            seen: enzo_seen.clone(),
            caster: false,
            tick: 0,
        },
    );

    let replicated = wait_for(|| {
        let s = dora_seen.lock().unwrap();
        !s.entities.is_empty() && s.entity_updates > 0
    })
    .await;
    let visual = wait_for(|| !enzo_seen.lock().unwrap().visuals.is_empty()).await;
    // O dano chega a quem lançou quase junto com o efeito no outro mod: espera os dois.
    wait_for(|| {
        let s = dora_seen.lock().unwrap();
        s.entities.first().is_some_and(|entity| {
            s.vitals.iter().any(|(actor, vitals)| {
                *actor == Actor::Entity(entity.entity) && vitals.health < vitals.max_health
            })
        })
    })
    .await;

    stop.store(true, Ordering::Relaxed);
    dora_thread.join().unwrap();
    enzo_thread.join().unwrap();
    server.shutdown().await;

    assert!(replicated, "a criatura não chegou ao mod");
    let dora_seen = dora_seen.lock().unwrap();
    let wolf = &dora_seen.entities[0];
    assert_eq!(wolf.archetype, "BP_Wolf_C");

    assert_eq!(dora_seen.loadouts.len(), 1, "aplicado uma vez por entrada");
    let loadout = &dora_seen.loadouts[0];
    assert!(loadout.unlocks.contains(&"Menu_SpellSelection".to_owned()));
    assert!(
        !loadout
            .unlocks
            .iter()
            .any(|u| u.contains('*') || u == "M_Story_Checkpoint")
    );
    assert!(loadout.unlocks.contains(&"Spell_Confringo".to_owned()));
    assert_eq!(loadout.slots[0].spell, "Confringo");
    assert!(
        dora_seen
            .vitals
            .iter()
            .any(|(a, v)| *a == Actor::Entity(wolf.entity) && v.health < v.max_health),
        "a vida da criatura não chegou à ponte"
    );

    assert!(visual, "o efeito do feitiço não chegou ao outro mod");
    let enzo_seen = enzo_seen.lock().unwrap();
    let v = &enzo_seen.visuals[0];
    assert_eq!(v.effect, "ConfringoSpellTool");
    assert!(matches!(v.caster, Actor::Player(_)), "{v:?}");
    assert_eq!(v.target, Target::Entity(wolf.entity));
}

#[tokio::test(flavor = "multi_thread")]
async fn bidirectional_visual_spells_and_remote_look_sync() {
    let content = ContentPack::from_sources([(PathBuf::from("c.toml"), CONTENT)]).unwrap();
    let server = TestServer::start_with_content(ServerConfig::default(), content)
        .await
        .unwrap();

    // Realistisches 10-Preset-Aussehen (wie bei Luna in MySQL)
    let luna_look = CharacterLook {
        presets: vec![
            AvatarPreset { slot: AvatarSlot::EyebrowColor, name: "EyebrowColorFemale001".into() },
            AvatarPreset { slot: AvatarSlot::EyebrowShape, name: "EyebrowFemale013".into() },
            AvatarPreset { slot: AvatarSlot::EyeColor, name: "EyeColorFemale001".into() },
            AvatarPreset { slot: AvatarSlot::FaceMarking0, name: "MarkingFemale000h".into() },
            AvatarPreset { slot: AvatarSlot::FaceMarking1, name: "MarkingFemale001h".into() },
            AvatarPreset { slot: AvatarSlot::FaceMarking2, name: "MarkingFemale002a".into() },
            AvatarPreset { slot: AvatarSlot::HairColor, name: "HairColorFemale001".into() },
            AvatarPreset { slot: AvatarSlot::HairStyle, name: "HairFemale010".into() },
            AvatarPreset { slot: AvatarSlot::HeadStyle, name: "FaceFemale010".into() },
            AvatarPreset { slot: AvatarSlot::SkinColor, name: "SkinColorFemale008".into() },
        ],
    };

    let host_token = player_with_look(&server, "HostPlayer").await;
    let luna_grant = server.create_player("Luna").await.unwrap();
    let luna_acc = server
        .store
        .find_account("luna")
        .await
        .unwrap()
        .unwrap()
        .id;
    server
        .store
        .save_look(luna_acc, arcantia_protocol::Gender::Female, &luna_look, 0)
        .await
        .unwrap();
    let luna_token = luna_grant.session_token;

    #[derive(Default)]
    struct DualSeen {
        joined: Vec<PlayerInfo>,
        remotes: Vec<PlayerId>,
        visuals: Vec<SpellVisual>,
    }

    struct ScriptedBridge {
        seen: Arc<Mutex<DualSeen>>,
        pos: Vec3,
        script: Vec<String>,
        sent: usize,
        tick: u32,
        target_first_remote: bool,
    }

    impl GameBridge for ScriptedBridge {
        fn world_phase(&mut self) -> WorldPhase {
            WorldPhase::InWorld
        }
        fn local_state(&mut self) -> Option<PlayerState> {
            self.tick += 1;
            Some(PlayerState {
                position: self.pos,
                ..Default::default()
            })
        }
        fn on_player_joined(&mut self, info: &PlayerInfo) {
            self.seen.lock().unwrap().joined.push(info.clone());
        }
        fn on_player_left(&mut self, _player_id: PlayerId) {}
        fn apply_remote(&mut self, player_id: PlayerId, _state: &PlayerState) {
            self.seen.lock().unwrap().remotes.push(player_id);
        }
        fn show_message(&mut self, _text: &str) {}
        fn poll_local_casts(&mut self) -> Vec<LocalCast> {
            // Nach LOADOUT_SETTLE (2 s = ~60 Ticks) im 500-ms-Abstand (15 Ticks) zaubern.
            if self.tick < 75 || !(self.tick - 75).is_multiple_of(15) {
                return Vec::new();
            }
            let seen = self.seen.lock().unwrap();
            if seen.remotes.is_empty() || self.sent >= self.script.len() {
                return Vec::new();
            }
            let spell = self.script[self.sent].clone();
            let target = if self.target_first_remote && spell.contains("Confringo") {
                CastTarget::Player(seen.remotes[0])
            } else {
                CastTarget::None
            };
            self.sent += 1;
            vec![LocalCast {
                game_spell: spell,
                target,
                aim: Some(Rot3::default()),
            }]
        }
        fn apply_loadout(&mut self, _loadout: &Loadout) -> anyhow::Result<()> {
            Ok(())
        }
        fn play_spell_effect(&mut self, visual: &SpellVisual) {
            self.seen.lock().unwrap().visuals.push(visual.clone());
        }
    }

    let stop = Arc::new(AtomicBool::new(false));
    let config = ModConfig {
        sync_rate: 30,
        interpolation_delay_ms: 50,
        ..Default::default()
    };

    let host_seen = Arc::new(Mutex::new(DualSeen::default()));
    let luna_seen = Arc::new(Mutex::new(DualSeen::default()));

    let spawn_one = |tk: LaunchTicket, bridge: ScriptedBridge| {
        let (stop, config) = (stop.clone(), config.clone());
        std::thread::spawn(move || {
            let mut bridge = bridge;
            let net = NetClient::start(tk);
            sync_loop(&mut bridge, &net, &config, &NullReporter, &stop);
            net.shutdown();
        })
    };

    let host_thread = spawn_one(
        ticket(&server, "HostPlayer", &host_token),
        ScriptedBridge {
            seen: host_seen.clone(),
            pos: Vec3::new(0.0, 0.0, 0.0),
            script: vec![
                "StupefyHeavy".into(),
                "Accio".into(),
                "Lumos".into(),
                "BP_ConfringoSpell_C".into(),
            ],
            sent: 0,
            tick: 0,
            target_first_remote: true,
        },
    );
    let luna_thread = spawn_one(
        ticket(&server, "Luna", &luna_token),
        ScriptedBridge {
            seen: luna_seen.clone(),
            pos: Vec3::new(200.0, 0.0, 0.0),
            script: vec!["Levioso".into(), "BP_ProtegoSpell_C".into()],
            sent: 0,
            tick: 0,
            target_first_remote: false,
        },
    );

    let ok = wait_for(|| {
        let h = host_seen.lock().unwrap();
        let f = luna_seen.lock().unwrap();
        let host_effects: Vec<&str> = h.visuals.iter().map(|v| v.effect.as_str()).collect();
        let luna_effects: Vec<&str> = f.visuals.iter().map(|v| v.effect.as_str()).collect();
        host_effects.contains(&"Levioso")
            && host_effects.contains(&"Protego")
            && luna_effects.contains(&"Stupefy")
            && luna_effects.contains(&"Accio")
            && luna_effects.contains(&"Lumos")
            && luna_effects.contains(&"ConfringoSpellTool")
    })
    .await;

    stop.store(true, Ordering::Relaxed);
    host_thread.join().unwrap();
    luna_thread.join().unwrap();
    server.shutdown().await;

    let h = host_seen.lock().unwrap();
    let f = luna_seen.lock().unwrap();
    assert!(
        ok,
        "Nicht alle Zauber gegenseitig angekommen!\nHost sah: {:?}\nLuna sah: {:?}",
        h.visuals, f.visuals
    );

    // Remote-Aussehen (10 Presets + Female) vollständig bei Host angekommen
    let luna_info = h
        .joined
        .iter()
        .find(|p| p.nickname == "Luna")
        .expect("Host hat Luna nicht in on_player_joined erhalten");
    assert_eq!(luna_info.appearance.gender, arcantia_protocol::Gender::Female);
    let got_look = luna_info
        .look
        .as_ref()
        .expect("Luna look fehlte bei Host");
    assert_eq!(got_look.presets.len(), 10);
    assert!(got_look.presets.iter().any(|p| p.name == "FaceFemale010"));
    assert!(got_look.presets.iter().any(|p| p.name == "HairFemale010"));
    assert!(got_look.presets.iter().any(|p| p.name == "SkinColorFemale008"));
}

#[tokio::test(flavor = "multi_thread")]
async fn low_level_spell_missing_aim_and_live_look_update_sync() {
    const HIGH_LVL_CONTENT: &str = r#"
[[spell]]
id = "rajada"
name = "Confringo"
kind = "damage"
school = "fogo"
effect = "ConfringoSpellTool"
amount = 50.0
range = 2500.0
cooldown_secs = 0.5
level_required = 1

[[spell]]
id = "lamina"
name = "Diffindo"
kind = "damage"
school = "fisico"
effect = "DiffindoSpellTool"
amount = 120.0
range = 2000.0
cooldown_secs = 1.0
level_required = 5
"#;

    let content =
        ContentPack::from_sources([(PathBuf::from("c.toml"), HIGH_LVL_CONTENT)]).unwrap();
    let server = TestServer::start_with_content(ServerConfig::default(), content)
        .await
        .unwrap();

    let host_token = player_with_look(&server, "HostLive").await;
    // Luna startet OHNE Aussehen (wie frisch aus dem Charakter-Editor) und speichert erst live!
    let luna_grant = server.create_player("LunaLive").await.unwrap();
    let luna_token = luna_grant.session_token;

    #[derive(Default)]
    struct EdgeSeen {
        joined: Vec<PlayerInfo>,
        remotes: Vec<PlayerId>,
        visuals: Vec<SpellVisual>,
        messages: Vec<String>,
    }

    struct EdgeBridge {
        seen: Arc<Mutex<EdgeSeen>>,
        pos: Vec3,
        caster: bool,
        in_world: bool,
        creating: bool,
        tick: u32,
        step: usize,
    }

    impl GameBridge for EdgeBridge {
        fn world_phase(&mut self) -> WorldPhase {
            if self.in_world {
                WorldPhase::InWorld
            } else if self.creating {
                WorldPhase::Creator
            } else {
                WorldPhase::Title
            }
        }
        fn start_world(&mut self) -> anyhow::Result<()> {
            self.in_world = true;
            Ok(())
        }
        fn open_creator(&mut self) -> anyhow::Result<()> {
            self.creating = true;
            Ok(())
        }
        fn creator_finished(&mut self) -> bool {
            std::mem::take(&mut self.creating)
        }
        fn local_state(&mut self) -> Option<PlayerState> {
            if !self.in_world {
                return None;
            }
            self.tick += 1;
            Some(PlayerState {
                position: self.pos,
                ..Default::default()
            })
        }
        fn on_player_joined(&mut self, info: &PlayerInfo) {
            self.seen.lock().unwrap().joined.push(info.clone());
        }
        fn on_player_left(&mut self, _player_id: PlayerId) {}
        fn apply_remote(&mut self, player_id: PlayerId, _state: &PlayerState) {
            self.seen.lock().unwrap().remotes.push(player_id);
        }
        fn show_message(&mut self, text: &str) {
            self.seen.lock().unwrap().messages.push(text.to_owned());
        }
        fn capture_look(&mut self) -> Option<arcantia_mod::game::CreatedCharacter> {
            Some(arcantia_mod::game::CreatedCharacter {
                gender: arcantia_protocol::Gender::Female,
                look: CharacterLook {
                    presets: vec![
                        AvatarPreset { slot: AvatarSlot::HeadStyle, name: "FaceFemale010".into() },
                        AvatarPreset { slot: AvatarSlot::HairStyle, name: "HairFemale010".into() },
                        AvatarPreset { slot: AvatarSlot::SkinColor, name: "SkinColorFemale008".into() },
                    ],
                },
            })
        }
        fn poll_local_casts(&mut self) -> Vec<LocalCast> {
            if !self.caster || self.tick < 75 || !(self.tick - 75).is_multiple_of(20) {
                return Vec::new();
            }
            if self.seen.lock().unwrap().remotes.is_empty() {
                return Vec::new();
            }
            let casts = [
                // Level-5-Zauber als Level-1-Spieler -> muss als visueller Zauber ankommen!
                LocalCast {
                    game_spell: "BP_DiffindoSpell_C".into(),
                    target: CastTarget::None,
                    aim: Some(Rot3::default()),
                },
                // Bekannter Level-1-Zauber OHNE Kamera-aim -> Fallback-Punkt in Blickrichtung!
                LocalCast {
                    game_spell: "BP_ConfringoSpell_C".into(),
                    target: CastTarget::None,
                    aim: None,
                },
            ];
            if self.step >= casts.len() {
                return Vec::new();
            }
            let c = casts[self.step].clone();
            self.step += 1;
            vec![c]
        }
        fn apply_loadout(&mut self, _loadout: &Loadout) -> anyhow::Result<()> {
            Ok(())
        }
        fn play_spell_effect(&mut self, visual: &SpellVisual) {
            self.seen.lock().unwrap().visuals.push(visual.clone());
        }
    }

    let stop = Arc::new(AtomicBool::new(false));
    let config = ModConfig {
        sync_rate: 30,
        interpolation_delay_ms: 50,
        ..Default::default()
    };
    let host_seen = Arc::new(Mutex::new(EdgeSeen::default()));
    let luna_seen = Arc::new(Mutex::new(EdgeSeen::default()));

    let spawn_one = |tk: LaunchTicket, bridge: EdgeBridge| {
        let (stop, config) = (stop.clone(), config.clone());
        std::thread::spawn(move || {
            let mut bridge = bridge;
            let net = NetClient::start(tk);
            sync_loop(&mut bridge, &net, &config, &NullReporter, &stop);
            net.shutdown();
        })
    };

    let host_thread = spawn_one(
        ticket(&server, "HostLive", &host_token),
        EdgeBridge {
            seen: host_seen.clone(),
            pos: Vec3::new(0.0, 0.0, 0.0),
            caster: true,
            in_world: true,
            creating: false,
            tick: 0,
            step: 0,
        },
    );
    let luna_thread = spawn_one(
        ticket(&server, "LunaLive", &luna_token),
        EdgeBridge {
            seen: luna_seen.clone(),
            pos: Vec3::new(200.0, 0.0, 0.0),
            caster: false,
            in_world: false,
            creating: false,
            tick: 0,
            step: 0,
        },
    );

    let ok = wait_for(|| {
        let h = host_seen.lock().unwrap();
        let f = luna_seen.lock().unwrap();
        let effects: Vec<&str> = f.visuals.iter().map(|v| v.effect.as_str()).collect();
        let got_live_look = h.joined.iter().any(|p| {
            p.nickname == "LunaLive"
                && p.appearance.gender == arcantia_protocol::Gender::Female
                && p.look
                    .as_ref()
                    .is_some_and(|l| l.presets.iter().any(|pr| pr.name == "FaceFemale010"))
        });
        got_live_look
            && effects.contains(&"Diffindo")
            && effects.contains(&"ConfringoSpellTool")
    })
    .await;

    stop.store(true, Ordering::Relaxed);
    host_thread.join().unwrap();
    luna_thread.join().unwrap();
    server.shutdown().await;

    let h = host_seen.lock().unwrap();
    let f = luna_seen.lock().unwrap();
    assert!(
        ok,
        "Edge-Case fehlgeschlagen!\nHost joined: {:?}\nLuna visuals: {:?}",
        h.joined, f.visuals
    );
}

#[tokio::test]
async fn outfit_and_broom_flight_sync_between_two_players() {
    use arcantia_protocol::{CharacterOutfit, MovementMode, OutfitPiece, state_flags};

    let server = TestServer::start(ServerConfig::default()).await.unwrap();
    let host_token = player_with_look(&server, "HostOutfit").await;
    let guest_token = player_with_look(&server, "GuestOutfit").await;

    let initial_outfit = CharacterOutfit {
        pieces: vec![
            OutfitPiece {
                slot: "Back".into(),
                piece: "Gryffindor_Cloak_01".into(),
            },
            OutfitPiece {
                slot: "Hat".into(),
                piece: "WizardHat_Classic_02".into(),
            },
            OutfitPiece {
                slot: "Outfit".into(),
                piece: "Student_Robe_03".into(),
            },
        ],
    };
    let updated_outfit = CharacterOutfit {
        pieces: vec![
            OutfitPiece {
                slot: "Back".into(),
                piece: "DarkArts_Cloak_01".into(),
            },
            OutfitPiece {
                slot: "Hat".into(),
                piece: String::new(), // Hut per Transmog ausgeblendet
            },
            OutfitPiece {
                slot: "Outfit".into(),
                piece: "Student_Robe_03".into(),
            },
        ],
    };

    #[derive(Default)]
    struct Seen {
        outfits: Vec<(PlayerId, CharacterOutfit)>,
        saw_flying_broom: bool,
    }

    struct CoopBridge {
        seen: Arc<Mutex<Seen>>,
        pos: Vec3,
        flying: bool,
        outfit: Option<Arc<Mutex<CharacterOutfit>>>,
    }

    impl GameBridge for CoopBridge {
        fn world_phase(&mut self) -> WorldPhase {
            WorldPhase::InWorld
        }
        fn local_state(&mut self) -> Option<PlayerState> {
            let (movement, flags) = if self.flying {
                (MovementMode::Fly, state_flags::FLYING | state_flags::ON_MOUNT)
            } else {
                (MovementMode::Idle, 0)
            };
            Some(PlayerState {
                position: self.pos,
                movement,
                flags,
                ..Default::default()
            })
        }
        fn on_player_joined(&mut self, _info: &PlayerInfo) {}
        fn on_player_left(&mut self, _player_id: PlayerId) {}
        fn apply_remote(&mut self, _player_id: PlayerId, state: &PlayerState) {
            if state.movement == MovementMode::Fly
                && (state.flags & state_flags::FLYING) != 0
            {
                self.seen.lock().unwrap().saw_flying_broom = true;
            }
        }
        fn show_message(&mut self, _text: &str) {}
        fn read_local_outfit(&mut self) -> Option<CharacterOutfit> {
            self.outfit.as_ref().map(|o| o.lock().unwrap().clone())
        }
        fn on_player_outfit(&mut self, player_id: PlayerId, outfit: &CharacterOutfit) {
            self.seen
                .lock()
                .unwrap()
                .outfits
                .push((player_id, outfit.clone()));
        }
    }

    let host_outfit = Arc::new(Mutex::new(initial_outfit.clone()));
    let guest_seen = Arc::new(Mutex::new(Seen::default()));
    let host_seen = Arc::new(Mutex::new(Seen::default()));
    let stop = Arc::new(AtomicBool::new(false));
    let config = ModConfig {
        sync_rate: 30,
        interpolation_delay_ms: 50,
        ..Default::default()
    };

    let spawn_one = |tk: LaunchTicket, bridge: CoopBridge| {
        let (stop, config) = (stop.clone(), config.clone());
        std::thread::spawn(move || {
            let mut bridge = bridge;
            let net = NetClient::start(tk);
            sync_loop(&mut bridge, &net, &config, &NullReporter, &stop);
            net.shutdown();
        })
    };

    let host_thread = spawn_one(
        ticket(&server, "HostOutfit", &host_token),
        CoopBridge {
            seen: host_seen,
            pos: Vec3::new(0.0, 0.0, 500.0),
            flying: true,
            outfit: Some(host_outfit.clone()),
        },
    );
    let guest_thread = spawn_one(
        ticket(&server, "GuestOutfit", &guest_token),
        CoopBridge {
            seen: guest_seen.clone(),
            pos: Vec3::new(150.0, 0.0, 0.0),
            flying: false,
            outfit: None,
        },
    );

    // 1) Erstes Outfit + Besen-Flug-Zustand muss beim Mitspieler ankommen.
    let phase1 = wait_for(|| {
        let g = guest_seen.lock().unwrap();
        g.saw_flying_broom && g.outfits.iter().any(|(_, o)| o == &initial_outfit)
    })
    .await;
    assert!(phase1, "Erstes Outfit oder Besen-Flug kam nicht beim Mitspieler an");

    // 2) Live-Kleidungswechsel (inkl. ausgeblendetem Hut) muss ohne Reconnect ankommen.
    *host_outfit.lock().unwrap() = updated_outfit.clone();
    let phase2 = wait_for(|| {
        let g = guest_seen.lock().unwrap();
        g.outfits.iter().any(|(_, o)| o == &updated_outfit)
    })
    .await;

    stop.store(true, Ordering::Relaxed);
    host_thread.join().unwrap();
    guest_thread.join().unwrap();
    server.shutdown().await;

    assert!(
        phase2,
        "Live-Outfit-Wechsel kam nicht an: {:?}",
        guest_seen.lock().unwrap().outfits
    );
}

#[tokio::test]
async fn saved_outfit_persists_across_relogin_and_restores_locally() {
    use arcantia_protocol::{CharacterOutfit, OutfitPiece};

    let server = TestServer::start(ServerConfig::default()).await.unwrap();
    let token = player_with_look(&server, "KleiderTester").await;
    let account_id = server
        .store
        .find_account("kleidertester")
        .await
        .unwrap()
        .unwrap()
        .id;

    let default_outfit = CharacterOutfit {
        pieces: vec![
            OutfitPiece {
                slot: "Hat".into(),
                piece: String::new(),
            },
            OutfitPiece {
                slot: "Robe".into(),
                piece: "Robe_Default_Uniform".into(),
            },
        ],
    };
    let custom_outfit = CharacterOutfit {
        pieces: vec![
            OutfitPiece {
                slot: "Hat".into(),
                piece: "Hat_Merlin_01".into(),
            },
            OutfitPiece {
                slot: "Robe".into(),
                piece: "Robe_DarkArts_01".into(),
            },
        ],
    };

    struct PersistentBridge {
        local_outfit: Arc<Mutex<CharacterOutfit>>,
        applied_local: Arc<Mutex<Vec<CharacterOutfit>>>,
    }

    impl GameBridge for PersistentBridge {
        fn world_phase(&mut self) -> WorldPhase {
            WorldPhase::InWorld
        }
        fn local_state(&mut self) -> Option<PlayerState> {
            Some(PlayerState {
                position: Vec3::new(100.0, 200.0, 300.0),
                ..Default::default()
            })
        }
        fn on_player_joined(&mut self, _info: &PlayerInfo) {}
        fn on_player_left(&mut self, _player_id: PlayerId) {}
        fn apply_remote(&mut self, _player_id: PlayerId, _state: &PlayerState) {}
        fn show_message(&mut self, _text: &str) {}
        fn read_local_outfit(&mut self) -> Option<CharacterOutfit> {
            Some(self.local_outfit.lock().unwrap().clone())
        }
        fn apply_local_outfit(&mut self, outfit: &CharacterOutfit) -> anyhow::Result<bool> {
            *self.local_outfit.lock().unwrap() = outfit.clone();
            self.applied_local.lock().unwrap().push(outfit.clone());
            Ok(true)
        }
    }

    let config = ModConfig {
        sync_rate: 30,
        interpolation_delay_ms: 50,
        ..Default::default()
    };

    // Session 1: Spieler trägt benutzerdefiniertes Outfit -> Server muss es in der DB speichern.
    let stop1 = Arc::new(AtomicBool::new(false));
    let local1 = Arc::new(Mutex::new(custom_outfit.clone()));
    let applied1 = Arc::new(Mutex::new(Vec::new()));
    let t1 = {
        let (stop, config, tk) = (
            stop1.clone(),
            config.clone(),
            ticket(&server, "KleiderTester", &token),
        );
        let mut bridge = PersistentBridge {
            local_outfit: local1,
            applied_local: applied1,
        };
        std::thread::spawn(move || {
            let net = NetClient::start(tk);
            sync_loop(&mut bridge, &net, &config, &NullReporter, &stop);
            net.shutdown();
        })
    };

    // Warten bis die DB das Outfit persistiert hat.
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut persisted = false;
    while Instant::now() < deadline {
        if server.store.load_outfit(account_id).await.unwrap().as_ref() == Some(&custom_outfit) {
            persisted = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    stop1.store(true, Ordering::Relaxed);
    t1.join().unwrap();
    assert!(persisted, "Outfit wurde nicht in der Server-DB gespeichert");

    // Session 2: Frischer Start mit Standard-Uniform -> Server muss das gespeicherte Outfit
    // wiederherstellen, ohne dass die Standard-Uniform die DB überschreibt.
    let stop2 = Arc::new(AtomicBool::new(false));
    let local2 = Arc::new(Mutex::new(default_outfit.clone()));
    let applied2 = Arc::new(Mutex::new(Vec::new()));
    let t2 = {
        let (stop, config, tk) = (
            stop2.clone(),
            config.clone(),
            ticket(&server, "KleiderTester", &token),
        );
        let mut bridge = PersistentBridge {
            local_outfit: local2.clone(),
            applied_local: applied2.clone(),
        };
        std::thread::spawn(move || {
            let net = NetClient::start(tk);
            sync_loop(&mut bridge, &net, &config, &NullReporter, &stop);
            net.shutdown();
        })
    };

    let restored = wait_for(|| {
        applied2.lock().unwrap().iter().any(|o| o == &custom_outfit)
            && *local2.lock().unwrap() == custom_outfit
    })
    .await;

    // Kurz weiterlaufen lassen, um sicherzustellen, dass kein Poll das gespeicherte Outfit überschreibt.
    tokio::time::sleep(Duration::from_millis(400)).await;

    stop2.store(true, Ordering::Relaxed);
    t2.join().unwrap();
    let stored_after = server.store.load_outfit(account_id).await.unwrap();
    server.shutdown().await;

    assert!(
        restored,
        "Gespeichertes Outfit wurde beim Re-Login nicht lokal angewendet: {:?}",
        applied2.lock().unwrap()
    );
    assert_eq!(
        stored_after,
        Some(custom_outfit),
        "DB-Outfit wurde beim Re-Login überschrieben"
    );
}

#[tokio::test]
async fn full_game_state_and_spell_slots_persist_in_server_db_across_relogin() {
    use arcantia_mod::game::SpellSlot;
    use arcantia_protocol::SavedSpellSlot;

    let server = TestServer::start(ServerConfig::default()).await.unwrap();
    let token = player_with_look(&server, "VollSaveTester").await;
    let account_id = server
        .store
        .find_account("vollsavetester")
        .await
        .unwrap()
        .unwrap()
        .id;

    // 150 KiB -> erfordert 3 Chunks à 64 KiB, testet Chunking + SHA-256 + Reassembly.
    let big_blob: Vec<u8> = (0..150_000usize).map(|i| ((i * 31) % 251) as u8).collect();
    let expected_slots = vec![
        SavedSpellSlot {
            group: 0,
            slot: 0,
            action: 0,
            spell: "Confringo".into(),
        },
        SavedSpellSlot {
            group: 1,
            slot: 3,
            action: 0,
            spell: "Lumos".into(),
        },
    ];
    let local_slots = vec![
        SpellSlot {
            group: 0,
            slot: 0,
            action: 0,
            spell: "Confringo".into(),
        },
        SpellSlot {
            group: 1,
            slot: 3,
            action: 0,
            spell: "Lumos".into(),
        },
    ];

    struct FullStateBridge {
        phase: WorldPhase,
        captured_blob: Option<Vec<u8>>,
        pending_blob: Option<Vec<u8>>,
        loaded_in_start_world: Arc<Mutex<Option<Vec<u8>>>>,
        applied_loadout_slots: Arc<Mutex<Vec<SpellSlot>>>,
        read_slots: Vec<SpellSlot>,
    }

    impl GameBridge for FullStateBridge {
        fn world_phase(&mut self) -> WorldPhase {
            self.phase
        }
        fn start_world(&mut self) -> anyhow::Result<()> {
            *self.loaded_in_start_world.lock().unwrap() = self.pending_blob.take();
            self.phase = WorldPhase::InWorld;
            Ok(())
        }
        fn local_state(&mut self) -> Option<PlayerState> {
            (self.phase == WorldPhase::InWorld).then_some(PlayerState {
                position: Vec3::new(10.0, 20.0, 30.0),
                ..Default::default()
            })
        }
        fn on_player_joined(&mut self, _info: &PlayerInfo) {}
        fn on_player_left(&mut self, _player_id: PlayerId) {}
        fn apply_remote(&mut self, _player_id: PlayerId, _state: &PlayerState) {}
        fn show_message(&mut self, _text: &str) {}
        fn apply_loadout(&mut self, loadout: &Loadout) -> anyhow::Result<()> {
            *self.applied_loadout_slots.lock().unwrap() = loadout.slots.clone();
            Ok(())
        }
        fn game_locks(&mut self) -> Vec<GameLock> {
            vec![GameLock {
                name: "Menu_Inventory".into(),
                locked: false,
            }]
        }
        fn read_spell_slots(&mut self) -> Option<Vec<SpellSlot>> {
            (!self.read_slots.is_empty()).then(|| self.read_slots.clone())
        }
        fn set_pending_game_state(&mut self, compressed: Option<Vec<u8>>) {
            self.pending_blob = compressed;
        }
        fn capture_game_state(&mut self) -> Option<Vec<u8>> {
            self.captured_blob.clone()
        }
    }

    let config = ModConfig {
        sync_rate: 30,
        interpolation_delay_ms: 50,
        ..Default::default()
    };

    // Session 1: Client sendet Multi-Chunk-Spielstand + Zauber-Slots an die Server-DB.
    let stop1 = Arc::new(AtomicBool::new(false));
    let t1 = {
        let (stop, config, tk) = (
            stop1.clone(),
            config.clone(),
            ticket(&server, "VollSaveTester", &token),
        );
        let mut bridge = FullStateBridge {
            phase: WorldPhase::InWorld,
            captured_blob: Some(big_blob.clone()),
            pending_blob: None,
            loaded_in_start_world: Arc::new(Mutex::new(None)),
            applied_loadout_slots: Arc::new(Mutex::new(Vec::new())),
            read_slots: local_slots.clone(),
        };
        std::thread::spawn(move || {
            let net = NetClient::start(tk);
            sync_loop(&mut bridge, &net, &config, &NullReporter, &stop);
            net.shutdown();
        })
    };

    let deadline = Instant::now() + Duration::from_secs(15);
    let mut both_saved = false;
    while Instant::now() < deadline {
        let gs = server.store.load_game_state(account_id).await.unwrap();
        let ss = server.store.load_spell_slots(account_id).await.unwrap();
        if gs.as_ref().is_some_and(|s| s.data == big_blob) && ss == expected_slots {
            both_saved = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    stop1.store(true, Ordering::Relaxed);
    t1.join().unwrap();
    assert!(
        both_saved,
        "Vollspielstand oder Zauber-Slots wurden nicht in der Server-DB gespeichert"
    );

    // Session 2: Start im FrontEnd -> Bootstrap wartet auf alle Chunks, lädt den 150-KiB-Snapshot
    // in `start_world()` und wendet die Zauber-Slots aus der Server-DB an.
    let stop2 = Arc::new(AtomicBool::new(false));
    let loaded_blob = Arc::new(Mutex::new(None));
    let applied_slots = Arc::new(Mutex::new(Vec::new()));
    let t2 = {
        let (stop, config, tk) = (
            stop2.clone(),
            config.clone(),
            ticket(&server, "VollSaveTester", &token),
        );
        let mut bridge = FullStateBridge {
            phase: WorldPhase::FrontEnd,
            captured_blob: None,
            pending_blob: None,
            loaded_in_start_world: loaded_blob.clone(),
            applied_loadout_slots: applied_slots.clone(),
            read_slots: Vec::new(),
        };
        std::thread::spawn(move || {
            let net = NetClient::start(tk);
            sync_loop(&mut bridge, &net, &config, &NullReporter, &stop);
            net.shutdown();
        })
    };

    let restored = wait_for(|| {
        loaded_blob.lock().unwrap().as_ref() == Some(&big_blob)
            && *applied_slots.lock().unwrap() == local_slots
    })
    .await;

    stop2.store(true, Ordering::Relaxed);
    t2.join().unwrap();
    server.shutdown().await;

    assert!(
        restored,
        "Vollspielstand oder Zauber-Slots wurden beim Re-Login nicht wiederhergestellt (blob_len={:?}, slots={:?})",
        loaded_blob.lock().unwrap().as_ref().map(Vec::len),
        applied_slots.lock().unwrap()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn world_door_dodge_stealth_and_mount_sync_end_to_end() {
    use arcantia_protocol::state_flags;

    let content = ContentPack::from_sources([(PathBuf::from("c.toml"), CONTENT)]).unwrap();
    let server = TestServer::start_with_content(ServerConfig::default(), content)
        .await
        .unwrap();

    let token_a = player_with_look(&server, "DoorHost").await;
    let token_b = player_with_look(&server, "DoorPartner").await;

    let door_pos = Vec3::new(1250.0, -480.0, 92.0);
    let expected_flags = state_flags::STEALTH
        | state_flags::DODGING
        | state_flags::ON_MOUNT
        | state_flags::MOUNT_HIPPOGRIFF;

    #[derive(Default)]
    struct PartnerObs {
        remote_flags: Vec<u16>,
        dodges: usize,
        attacks: usize,
        visuals: Vec<(String, Option<Vec3>)>,
    }

    struct SenderBridge {
        tick: u32,
        saw_partner: bool,
        sent_events: bool,
        flags: u16,
        door_pos: Vec3,
    }

    impl GameBridge for SenderBridge {
        fn world_phase(&mut self) -> WorldPhase {
            WorldPhase::InWorld
        }
        fn local_state(&mut self) -> Option<PlayerState> {
            self.tick += 1;
            Some(PlayerState {
                position: Vec3::new(1200.0, -450.0, 90.0),
                flags: self.flags,
                ..Default::default()
            })
        }
        fn on_player_joined(&mut self, _info: &PlayerInfo) {
            self.saw_partner = true;
        }
        fn on_player_left(&mut self, _player_id: PlayerId) {}
        fn apply_remote(&mut self, _player_id: PlayerId, _state: &PlayerState) {
            self.saw_partner = true;
        }
        fn show_message(&mut self, _text: &str) {}
        fn poll_local_casts(&mut self) -> Vec<LocalCast> {
            if self.tick < 75 || !self.saw_partner || self.sent_events {
                return Vec::new();
            }
            self.sent_events = true;
            vec![
                LocalCast {
                    game_spell: "WorldDoorUnlock".into(),
                    target: CastTarget::Point(self.door_pos),
                    aim: None,
                },
                LocalCast {
                    game_spell: "ShadowBlink".into(),
                    target: CastTarget::None,
                    aim: Some(Rot3::default()),
                },
            ]
        }
    }

    struct ReceiverBridge {
        obs: Arc<Mutex<PartnerObs>>,
    }

    impl GameBridge for ReceiverBridge {
        fn world_phase(&mut self) -> WorldPhase {
            WorldPhase::InWorld
        }
        fn local_state(&mut self) -> Option<PlayerState> {
            Some(PlayerState {
                position: Vec3::new(1220.0, -460.0, 90.0),
                ..Default::default()
            })
        }
        fn on_player_joined(&mut self, _info: &PlayerInfo) {}
        fn on_player_left(&mut self, _player_id: PlayerId) {}
        fn apply_remote(&mut self, _player_id: PlayerId, state: &PlayerState) {
            if state.flags != 0 {
                self.obs.lock().unwrap().remote_flags.push(state.flags);
            }
        }
        fn show_message(&mut self, _text: &str) {}
        fn on_dodge(&mut self, _actor: Actor) {
            self.obs.lock().unwrap().dodges += 1;
        }
        fn on_attack(&mut self, actor: Actor) {
            if matches!(actor, Actor::Player(_)) {
                self.obs.lock().unwrap().attacks += 1;
            }
        }
        fn play_spell_effect(&mut self, visual: &SpellVisual) {
            self.obs
                .lock()
                .unwrap()
                .visuals
                .push((visual.effect.clone(), visual.target_position));
        }
    }

    let stop = Arc::new(AtomicBool::new(false));
    let config = ModConfig {
        sync_rate: 30,
        interpolation_delay_ms: 50,
        ..Default::default()
    };
    let obs = Arc::new(Mutex::new(PartnerObs::default()));

    let t_a = {
        let (stop, config, tk) = (
            stop.clone(),
            config.clone(),
            ticket(&server, "DoorHost", &token_a),
        );
        std::thread::spawn(move || {
            let mut bridge = SenderBridge {
                tick: 0,
                saw_partner: false,
                sent_events: false,
                flags: expected_flags,
                door_pos,
            };
            let net = NetClient::start(tk);
            sync_loop(&mut bridge, &net, &config, &NullReporter, &stop);
            net.shutdown();
        })
    };
    let t_b = {
        let (stop, config, tk, obs) = (
            stop.clone(),
            config.clone(),
            ticket(&server, "DoorPartner", &token_b),
            obs.clone(),
        );
        std::thread::spawn(move || {
            let mut bridge = ReceiverBridge { obs };
            let net = NetClient::start(tk);
            sync_loop(&mut bridge, &net, &config, &NullReporter, &stop);
            net.shutdown();
        })
    };

    let ok = wait_for(|| {
        let g = obs.lock().unwrap();
        let got_flags = g.remote_flags.contains(&expected_flags);
        let got_door = g.visuals.iter().any(|(eff, pos)| {
            eff.eq_ignore_ascii_case("WorldDoorUnlock")
                && pos.is_some_and(|p| {
                    (p.x - door_pos.x).abs() < 1.0
                        && (p.y - door_pos.y).abs() < 1.0
                        && (p.z - door_pos.z).abs() < 1.0
                })
        });
        let got_blink = g
            .visuals
            .iter()
            .any(|(eff, _)| eff.eq_ignore_ascii_case("ShadowBlink"));
        got_flags && got_door && got_blink && g.dodges >= 1 && g.attacks == 0
    })
    .await;

    stop.store(true, Ordering::Relaxed);
    t_a.join().unwrap();
    t_b.join().unwrap();
    server.shutdown().await;

    let g = obs.lock().unwrap();
    assert!(
        ok,
        "Welt-Tuer / Dodge / Stealth / Reittier kamen nicht komplett beim Partner an: flags={:?}, dodges={}, attacks={}, visuals={:?}",
        g.remote_flags,
        g.dodges,
        g.attacks,
        g.visuals
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn vanilla_story_leader_syncs_missions_locks_and_stats_end_to_end() {
    use arcantia_protocol::{MissionEntry, StatEntry, StoryDelta, StoryMode};

    let mut srv_cfg = ServerConfig::default();
    srv_cfg.gameplay.story_mode = StoryMode::VanillaStory;
    let content = ContentPack::from_sources([(PathBuf::from("c.toml"), CONTENT)]).unwrap();
    let server = TestServer::start_with_content(srv_cfg, content)
        .await
        .unwrap();

    let token_leader = player_with_look(&server, "StoryLeader").await;
    let token_member = player_with_look(&server, "StoryPartner").await;

    #[derive(Default)]
    struct MemberSeen {
        modes: Vec<(StoryMode, bool)>,
        deltas: Vec<StoryDelta>,
    }

    struct LeaderBridge {
        is_leader: bool,
        saw_partner: bool,
        sent_once: bool,
    }

    impl GameBridge for LeaderBridge {
        fn world_phase(&mut self) -> WorldPhase {
            WorldPhase::InWorld
        }
        fn local_state(&mut self) -> Option<PlayerState> {
            Some(PlayerState {
                position: Vec3::new(100.0, 200.0, 50.0),
                ..Default::default()
            })
        }
        fn on_player_joined(&mut self, _info: &PlayerInfo) {
            self.saw_partner = true;
        }
        fn on_player_left(&mut self, _player_id: PlayerId) {}
        fn apply_remote(&mut self, _player_id: PlayerId, _state: &PlayerState) {
            self.saw_partner = true;
        }
        fn show_message(&mut self, _text: &str) {}
        fn set_story_mode(&mut self, mode: StoryMode, is_leader: bool) {
            if mode == StoryMode::VanillaStory {
                self.is_leader = is_leader;
            }
        }
        fn poll_story_delta(&mut self) -> Option<StoryDelta> {
            if !self.is_leader || !self.saw_partner || self.sent_once {
                return None;
            }
            self.sent_once = true;
            Some(StoryDelta {
                tracked_mission: Some("COM_01".into()),
                missions: vec![MissionEntry {
                    mission_id: "COM_01".into(),
                    title: "Willkommen in Hogsmeade".into(),
                    step_journal: "Triff deinen Begleiter am Tor".into(),
                    status: 2,
                    current_step: "MeetAtGate".into(),
                    completed_tasks: vec!["AttendClasses".into()],
                    progress_num: 1,
                    progress_goal: 2,
                }],
                unlocked_locks: vec!["M_COM_01_GateOpen".into()],
                updated_stats: vec![StatEntry {
                    key: "M_WEK_01_FieldGuideGiven".into(),
                    value: 1,
                }],
            })
        }
    }

    struct MemberBridge {
        seen: Arc<Mutex<MemberSeen>>,
    }

    impl GameBridge for MemberBridge {
        fn world_phase(&mut self) -> WorldPhase {
            WorldPhase::InWorld
        }
        fn local_state(&mut self) -> Option<PlayerState> {
            Some(PlayerState {
                position: Vec3::new(120.0, 210.0, 50.0),
                ..Default::default()
            })
        }
        fn on_player_joined(&mut self, _info: &PlayerInfo) {}
        fn on_player_left(&mut self, _player_id: PlayerId) {}
        fn apply_remote(&mut self, _player_id: PlayerId, _state: &PlayerState) {}
        fn show_message(&mut self, _text: &str) {}
        fn set_story_mode(&mut self, mode: StoryMode, is_leader: bool) {
            self.seen.lock().unwrap().modes.push((mode, is_leader));
        }
        fn apply_story_delta(&mut self, delta: StoryDelta) {
            self.seen.lock().unwrap().deltas.push(delta);
        }
    }

    let stop = Arc::new(AtomicBool::new(false));
    let config = ModConfig {
        sync_rate: 30,
        interpolation_delay_ms: 50,
        ..Default::default()
    };
    let seen = Arc::new(Mutex::new(MemberSeen::default()));

    let t_leader = {
        let (stop, config, tk) = (
            stop.clone(),
            config.clone(),
            ticket(&server, "StoryLeader", &token_leader),
        );
        std::thread::spawn(move || {
            let mut bridge = LeaderBridge {
                is_leader: false,
                saw_partner: false,
                sent_once: false,
            };
            let net = NetClient::start(tk);
            sync_loop(&mut bridge, &net, &config, &NullReporter, &stop);
            net.shutdown();
        })
    };

    // Kurz warten, damit StoryLeader sicher zuerst beitritt und die Führung erhält.
    tokio::time::sleep(Duration::from_millis(120)).await;

    let t_member = {
        let (stop, config, tk, seen) = (
            stop.clone(),
            config,
            ticket(&server, "StoryPartner", &token_member),
            seen.clone(),
        );
        std::thread::spawn(move || {
            let mut bridge = MemberBridge { seen };
            let net = NetClient::start(tk);
            sync_loop(&mut bridge, &net, &config, &NullReporter, &stop);
            net.shutdown();
        })
    };

    let ok = wait_for(|| {
        let g = seen.lock().unwrap();
        let mode_ok = g.modes.contains(&(StoryMode::VanillaStory, false));
        let delta_ok = g.deltas.iter().any(|d| {
            d.tracked_mission.as_deref() == Some("COM_01")
                && d.missions.iter().any(|m| {
                    m.mission_id == "COM_01"
                        && m.current_step == "MeetAtGate"
                        && m.completed_tasks == vec!["AttendClasses".to_owned()]
                })
                && d.unlocked_locks.contains(&"M_COM_01_GateOpen".to_owned())
                && d.updated_stats
                    .iter()
                    .any(|s| s.key == "M_WEK_01_FieldGuideGiven" && s.value == 1)
        });
        mode_ok && delta_ok
    })
    .await;

    stop.store(true, Ordering::Relaxed);
    t_leader.join().unwrap();
    t_member.join().unwrap();
    server.shutdown().await;

    let g = seen.lock().unwrap();
    assert!(
        ok,
        "Vanilla-Story-Delta kam nicht beim Mitspieler an: modes={:?}, deltas={:?}",
        g.modes,
        g.deltas
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn vanilla_story_partner_damages_leader_enemy_and_syncs_hermes_end_to_end() {
    use arcantia_mod::game::HostNpcDelta;
    use arcantia_mod::sync::spells::{CastTarget, LocalCast};
    use arcantia_protocol::{
        Disposition, EntityKind, HOST_NPC_ID_BASE, HermesEvent, HostNpcVitals, StoryMode,
    };

    let mut cfg = ServerConfig::default();
    cfg.gameplay.story_mode = StoryMode::VanillaStory;
    let content = ContentPack::from_sources([(PathBuf::from("c.toml"), CONTENT)]).unwrap();
    let server = TestServer::start_with_content(cfg, content).await.unwrap();
    let token_leader = player_with_look(&server, "BattleLeader").await;
    let token_member = player_with_look(&server, "BattlePartner").await;

    const ENEMY_ID: EntityId = HOST_NPC_ID_BASE + 7;

    #[derive(Default)]
    struct LeaderState {
        is_leader: bool,
        saw_partner: bool,
        spawned_enemy: bool,
        enemy_hp: f32,
        damage_applied: Vec<(EntityId, f32)>,
        pending_vitals: Vec<HostNpcVitals>,
        received_hermes: Vec<HermesEvent>,
    }

    #[derive(Default)]
    struct PartnerState {
        saw_enemy: bool,
        cast_ticks: u32,
        fired_hermes: bool,
        enemy_died: bool,
        messages: Vec<String>,
    }

    struct LeaderCombatBridge {
        st: Arc<Mutex<LeaderState>>,
    }

    impl GameBridge for LeaderCombatBridge {
        fn world_phase(&mut self) -> WorldPhase {
            WorldPhase::InWorld
        }
        fn local_state(&mut self) -> Option<PlayerState> {
            Some(PlayerState {
                position: Vec3::new(100.0, 200.0, 50.0),
                ..Default::default()
            })
        }
        fn on_player_joined(&mut self, _info: &PlayerInfo) {
            self.st.lock().unwrap().saw_partner = true;
        }
        fn on_player_left(&mut self, _player_id: PlayerId) {}
        fn apply_remote(&mut self, _player_id: PlayerId, _state: &PlayerState) {}
        fn show_message(&mut self, _text: &str) {}
        fn set_story_mode(&mut self, mode: StoryMode, is_leader: bool) {
            if mode == StoryMode::VanillaStory {
                self.st.lock().unwrap().is_leader = is_leader;
            }
        }
        fn poll_host_npcs(&mut self) -> HostNpcDelta {
            let mut st = self.st.lock().unwrap();
            let mut delta = HostNpcDelta::default();
            if st.is_leader && st.saw_partner && !st.spawned_enemy {
                st.spawned_enemy = true;
                st.enemy_hp = 25.0;
                delta.spawned.push(EntityInfo {
                    entity: ENEMY_ID,
                    kind: EntityKind::Creature,
                    name: "Kobold :: en: Goblin".into(),
                    archetype: "BP_Enemy_Goblin_C".into(),
                    level: 1,
                    scale: 1.0,
                    disposition: Disposition::Hostile,
                    vitals: Vitals {
                        health: 25.0,
                        max_health: 25.0,
                    },
                    position: Vec3::new(250.0, 200.0, 50.0),
                    yaw: 0.0,
                    interactive: false,
                    attackable: true,
                });
            }
            if !st.pending_vitals.is_empty() {
                delta.vitals.append(&mut st.pending_vitals);
            }
            delta
        }
        fn apply_host_npc_damage(&mut self, entity: EntityId, amount: f32, _spell_effect: &str) {
            let mut st = self.st.lock().unwrap();
            st.damage_applied.push((entity, amount));
            st.enemy_hp = (st.enemy_hp - amount).max(0.0);
            let hp = st.enemy_hp;
            st.pending_vitals.push(HostNpcVitals {
                entity,
                vitals: Vitals {
                    health: hp,
                    max_health: 25.0,
                },
            });
        }
        fn trigger_hermes_event(&mut self, event: HermesEvent) {
            self.st.lock().unwrap().received_hermes.push(event);
        }
    }

    struct PartnerCombatBridge {
        st: Arc<Mutex<PartnerState>>,
    }

    impl GameBridge for PartnerCombatBridge {
        fn world_phase(&mut self) -> WorldPhase {
            WorldPhase::InWorld
        }
        fn local_state(&mut self) -> Option<PlayerState> {
            Some(PlayerState {
                position: Vec3::new(150.0, 200.0, 50.0),
                ..Default::default()
            })
        }
        fn on_player_joined(&mut self, _info: &PlayerInfo) {}
        fn on_player_left(&mut self, _player_id: PlayerId) {}
        fn apply_remote(&mut self, _player_id: PlayerId, _state: &PlayerState) {}
        fn show_message(&mut self, text: &str) {
            self.st.lock().unwrap().messages.push(text.to_owned());
        }
        fn on_entity_spawned(&mut self, info: &EntityInfo) {
            if info.entity == ENEMY_ID && info.attackable {
                self.st.lock().unwrap().saw_enemy = true;
            }
        }
        fn set_vitals(&mut self, actor: arcantia_protocol::Actor, vitals: Vitals) {
            if actor == arcantia_protocol::Actor::Entity(ENEMY_ID) && vitals.is_dead() {
                self.st.lock().unwrap().enemy_died = true;
            }
        }
        fn poll_local_casts(&mut self) -> Vec<LocalCast> {
            let mut st = self.st.lock().unwrap();
            if st.saw_enemy && !st.enemy_died {
                st.cast_ticks += 1;
                if st.cast_ticks % 10 == 3 {
                    return vec![
                        LocalCast {
                            game_spell: "Confringo".into(),
                            target: CastTarget::Entity(ENEMY_ID),
                            aim: None,
                        },
                        LocalCast {
                            game_spell: "StupefyHeavy".into(),
                            target: CastTarget::Entity(ENEMY_ID),
                            aim: None,
                        },
                    ];
                }
            }
            Vec::new()
        }
        fn poll_hermes_events(&mut self) -> Vec<HermesEvent> {
            let mut st = self.st.lock().unwrap();
            if st.saw_enemy && !st.fired_hermes {
                st.fired_hermes = true;
                return vec![HermesEvent {
                    name: "Puzzle_Depulso_Solved".into(),
                    param: Some("DoorA".into()),
                    owned_class: Some("BP_DepulsoButton_C".into()),
                    position: Some(Vec3::new(300.0, 200.0, 50.0)),
                }];
            }
            Vec::new()
        }
    }

    let stop = Arc::new(AtomicBool::new(false));
    let config = ModConfig {
        sync_rate: 30,
        interpolation_delay_ms: 50,
        ..Default::default()
    };
    let leader_st = Arc::new(Mutex::new(LeaderState {
        enemy_hp: 25.0,
        ..Default::default()
    }));
    let partner_st = Arc::new(Mutex::new(PartnerState::default()));

    let t_leader = {
        let (stop, config, tk, st) = (
            stop.clone(),
            config.clone(),
            ticket(&server, "BattleLeader", &token_leader),
            leader_st.clone(),
        );
        std::thread::spawn(move || {
            let mut bridge = LeaderCombatBridge { st };
            let net = NetClient::start(tk);
            sync_loop(&mut bridge, &net, &config, &NullReporter, &stop);
            net.shutdown();
        })
    };

    tokio::time::sleep(Duration::from_millis(120)).await;

    let t_partner = {
        let (stop, config, tk, st) = (
            stop.clone(),
            config,
            ticket(&server, "BattlePartner", &token_member),
            partner_st.clone(),
        );
        std::thread::spawn(move || {
            let mut bridge = PartnerCombatBridge { st };
            let net = NetClient::start(tk);
            sync_loop(&mut bridge, &net, &config, &NullReporter, &stop);
            net.shutdown();
        })
    };

    let ok = wait_for(|| {
        let l = leader_st.lock().unwrap();
        let p = partner_st.lock().unwrap();
        let damaged = l.damage_applied.iter().any(|(id, amt)| *id == ENEMY_ID && *amt > 0.0);
        let hermes_ok = l
            .received_hermes
            .iter()
            .any(|ev| ev.name == "Puzzle_Depulso_Solved" && ev.param.as_deref() == Some("DoorA"));
        let xp_ok = p.messages.iter().any(|m| m.contains("XP"));
        damaged && l.enemy_hp <= 0.0 && p.enemy_died && hermes_ok && xp_ok
    })
    .await;

    stop.store(true, Ordering::Relaxed);
    t_leader.join().unwrap();
    t_partner.join().unwrap();
    server.shutdown().await;

    let l = leader_st.lock().unwrap();
    let p = partner_st.lock().unwrap();
    assert!(
        ok,
        "Stufe-2-Kampf/Hermes-E2E fehlgeschlagen: damage_applied={:?}, leader_hp={}, enemy_died={}, hermes={:?}, partner_msgs={:?}",
        l.damage_applied,
        l.enemy_hp,
        p.enemy_died,
        l.received_hermes,
        p.messages
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn vanilla_story_cutscene_dungeon_tether_scenerig_and_level_sync_end_to_end() {
    use arcantia_protocol::{SceneRigEvent, StoryMode, state_flags};

    let mut cfg = ServerConfig::default();
    cfg.gameplay.story_mode = StoryMode::VanillaStory;
    let content = ContentPack::from_sources([(PathBuf::from("c.toml"), CONTENT)]).unwrap();
    let server = TestServer::start_with_content(cfg, content).await.unwrap();
    let token_leader = player_with_look(&server, "DungeonLeader").await;
    let token_member = player_with_look(&server, "DungeonPartner").await;

    #[derive(Default)]
    struct LeaderStage3 {
        pos: Vec3,
        in_cutscene: bool,
        saw_partner: bool,
        report_level: Option<(String, Vec3, f32)>,
        received_scenerigs: Vec<SceneRigEvent>,
    }

    #[derive(Default)]
    struct PartnerStage3 {
        pos: Vec3,
        in_cutscene: bool,
        saw_leader: bool,
        teleports: Vec<Vec3>,
        level_changes: Vec<(String, Vec3)>,
        sent_scenerig: bool,
    }

    struct LeaderStage3Bridge {
        st: Arc<Mutex<LeaderStage3>>,
    }

    impl GameBridge for LeaderStage3Bridge {
        fn world_phase(&mut self) -> WorldPhase {
            WorldPhase::InWorld
        }
        fn local_state(&mut self) -> Option<PlayerState> {
            let st = self.st.lock().unwrap();
            Some(PlayerState {
                position: st.pos,
                flags: if st.in_cutscene {
                    state_flags::IN_CINEMATIC
                } else {
                    0
                },
                ..Default::default()
            })
        }
        fn on_player_joined(&mut self, _info: &PlayerInfo) {
            self.st.lock().unwrap().saw_partner = true;
        }
        fn on_player_left(&mut self, _player_id: PlayerId) {}
        fn apply_remote(&mut self, _player_id: PlayerId, _state: &PlayerState) {
            self.st.lock().unwrap().saw_partner = true;
        }
        fn show_message(&mut self, _text: &str) {}
        fn trigger_scenerig_event(&mut self, event: SceneRigEvent) {
            self.st.lock().unwrap().received_scenerigs.push(event);
        }
        fn poll_level_change(&mut self) -> Option<(String, Vec3, f32)> {
            self.st.lock().unwrap().report_level.take()
        }
    }

    struct PartnerStage3Bridge {
        st: Arc<Mutex<PartnerStage3>>,
    }

    impl GameBridge for PartnerStage3Bridge {
        fn world_phase(&mut self) -> WorldPhase {
            WorldPhase::InWorld
        }
        fn local_state(&mut self) -> Option<PlayerState> {
            let st = self.st.lock().unwrap();
            Some(PlayerState {
                position: st.pos,
                flags: if st.in_cutscene {
                    state_flags::IN_CINEMATIC
                } else {
                    0
                },
                ..Default::default()
            })
        }
        fn on_player_joined(&mut self, _info: &PlayerInfo) {
            self.st.lock().unwrap().saw_leader = true;
        }
        fn on_player_left(&mut self, _player_id: PlayerId) {}
        fn apply_remote(&mut self, _player_id: PlayerId, _state: &PlayerState) {
            self.st.lock().unwrap().saw_leader = true;
        }
        fn show_message(&mut self, _text: &str) {}
        fn teleport_local(&mut self, position: Vec3, _yaw: f32) -> anyhow::Result<()> {
            let mut st = self.st.lock().unwrap();
            st.pos = position;
            st.teleports.push(position);
            Ok(())
        }
        fn change_story_level(&mut self, level_name: &str, position: Vec3, _yaw: f32) {
            let mut st = self.st.lock().unwrap();
            st.pos = position;
            st.level_changes.push((level_name.to_owned(), position));
        }
        fn poll_scenerig_events(&mut self) -> Vec<SceneRigEvent> {
            let mut st = self.st.lock().unwrap();
            if st.saw_leader && !st.in_cutscene && !st.sent_scenerig {
                st.sent_scenerig = true;
                return vec![SceneRigEvent {
                    actor_name: "SR_SanctumBridge_01".into(),
                    class_name: "SceneRigActor".into(),
                    position: Some(st.pos),
                }];
            }
            Vec::new()
        }
    }

    let stop = Arc::new(AtomicBool::new(false));
    let config = ModConfig {
        sync_rate: 30,
        interpolation_delay_ms: 50,
        ..Default::default()
    };
    let leader_st = Arc::new(Mutex::new(LeaderStage3 {
        pos: Vec3::new(10_100.0, 10_100.0, 0.0),
        ..Default::default()
    }));
    let partner_st = Arc::new(Mutex::new(PartnerStage3 {
        pos: Vec3::new(10_200.0, 10_100.0, 0.0),
        ..Default::default()
    }));

    let t_leader = {
        let (stop, config, tk, st) = (
            stop.clone(),
            config.clone(),
            ticket(&server, "DungeonLeader", &token_leader),
            leader_st.clone(),
        );
        std::thread::spawn(move || {
            let mut bridge = LeaderStage3Bridge { st };
            let net = NetClient::start(tk);
            sync_loop(&mut bridge, &net, &config, &NullReporter, &stop);
            net.shutdown();
        })
    };

    tokio::time::sleep(Duration::from_millis(120)).await;

    let t_partner = {
        let (stop, config, tk, st) = (
            stop.clone(),
            config,
            ticket(&server, "DungeonPartner", &token_member),
            partner_st.clone(),
        );
        std::thread::spawn(move || {
            let mut bridge = PartnerStage3Bridge { st };
            let net = NetClient::start(tk);
            sync_loop(&mut bridge, &net, &config, &NullReporter, &stop);
            net.shutdown();
        })
    };

    // 1) Warten, bis beide im Spiel verbunden sind und das Welt-SceneRig ankam.
    let connected = wait_for(|| {
        let l = leader_st.lock().unwrap();
        let p = partner_st.lock().unwrap();
        l.saw_partner
            && p.saw_leader
            && l.received_scenerigs
                .iter()
                .any(|s| s.actor_name == "SR_SanctumBridge_01")
    })
    .await;
    assert!(connected, "Beide Clients oder Welt-SceneRig nicht verbunden");

    // 2) Beide betreten eine Cutscene; Gruppenleiter wird temporär auf Mocap-Stage (-50.000) gesetzt.
    {
        let mut p = partner_st.lock().unwrap();
        p.in_cutscene = true;
    }
    {
        let mut l = leader_st.lock().unwrap();
        l.in_cutscene = true;
        l.pos = Vec3::new(0.0, 0.0, -50_000.0);
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        partner_st.lock().unwrap().teleports.is_empty(),
        "Partner darf während laufender Cutscene NICHT auf die Mocap-Stage teleportiert werden!"
    );

    // 3) Gruppenleiter beendet Cutscene im echten Dungeon (25.000, 10.000, -3.000); Partner schaut noch 150 ms weiter.
    let dungeon_pos = Vec3::new(25_000.0, 10_000.0, -3_000.0);
    {
        let mut l = leader_st.lock().unwrap();
        l.pos = dungeon_pos;
        l.in_cutscene = false;
    }
    tokio::time::sleep(Duration::from_millis(160)).await;
    assert!(
        partner_st.lock().unwrap().teleports.is_empty(),
        "Partner darf während seiner eigenen laufenden Cutscene nicht unterbrochen werden!"
    );

    // 4) Partner beendet jetzt ebenfalls seine Cutscene -> aufgeschobener Dungeon-Nachzug feuert!
    partner_st.lock().unwrap().in_cutscene = false;
    let tethered = wait_for(|| {
        partner_st
            .lock()
            .unwrap()
            .teleports
            .iter()
            .any(|tp| tp.distance(dungeon_pos) < 400.0)
    })
    .await;
    assert!(
        tethered,
        "Automatischer Dungeon-Nachzug nach Cutscene-Ende blieb aus: {:?}",
        partner_st.lock().unwrap().teleports
    );

    // 5) Gruppenleiter wechselt Persistent-Level -> Partner erhält ChangeLevel.
    let sanctum_pos = Vec3::new(1_200.0, -800.0, -9_000.0);
    leader_st.lock().unwrap().report_level =
        Some(("Sanctum_Dungeon".into(), sanctum_pos, 45.0));
    let level_synced = wait_for(|| {
        partner_st
            .lock()
            .unwrap()
            .level_changes
            .iter()
            .any(|(lvl, pos)| lvl == "Sanctum_Dungeon" && pos.distance(sanctum_pos) < 400.0)
    })
    .await;

    stop.store(true, Ordering::Relaxed);
    t_leader.join().unwrap();
    t_partner.join().unwrap();
    server.shutdown().await;

    assert!(
        level_synced,
        "Persistent-Level-Wechsel kam nicht beim Partner an: {:?}",
        partner_st.lock().unwrap().level_changes
    );
}
