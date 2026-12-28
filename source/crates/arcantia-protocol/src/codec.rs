//! Serialização (postcard) e enquadramento das mensagens.
//!
//! - **Stream de controle:** cada mensagem é `u32 little-endian (tamanho) + payload`.
//! - **Datagramas:** o datagrama inteiro é o payload (sem prefixo).
//!
//! O IO assíncrono fica em `arcantia-net`; aqui só há funções puras.

use serde::Serialize;
use serde::de::DeserializeOwned;

/// Tamanho máximo de uma mensagem de controle (proteção contra alocação abusiva).
pub const MAX_FRAME_SIZE: usize = 256 * 1024;

/// Tamanho do prefixo de tamanho de um frame.
pub const FRAME_HEADER_SIZE: usize = 4;

#[derive(Debug, thiserror::Error)]
pub enum CodecError {
    #[error("falha ao serializar/desserializar: {0}")]
    Postcard(#[from] postcard::Error),
    #[error("frame de {size} bytes excede o máximo de {max}")]
    FrameTooLarge { size: usize, max: usize },
}

/// Serializa `msg` sem prefixo (para datagramas).
pub fn encode<T: Serialize>(msg: &T) -> Result<Vec<u8>, CodecError> {
    Ok(postcard::to_stdvec(msg)?)
}

/// Desserializa um payload sem prefixo (para datagramas).
pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, CodecError> {
    Ok(postcard::from_bytes(bytes)?)
}

/// Serializa `msg` como frame: `u32 LE` + payload.
pub fn encode_frame<T: Serialize>(msg: &T) -> Result<Vec<u8>, CodecError> {
    let payload = encode(msg)?;
    check_frame_size(payload.len())?;
    let mut out = Vec::with_capacity(FRAME_HEADER_SIZE + payload.len());
    // check_frame_size garante que cabe em u32.
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

/// Lê o tamanho do payload a partir do cabeçalho do frame e o valida.
pub fn frame_len(header: [u8; FRAME_HEADER_SIZE]) -> Result<usize, CodecError> {
    let size = u32::from_le_bytes(header) as usize;
    check_frame_size(size)?;
    Ok(size)
}

/// Lê apenas a versão de protocolo de um `ClientMessage::Hello` codificado, mesmo que o
/// resto da mensagem seja de outra versão (o layout mudou entre versões).
pub fn peek_hello_version(payload: &[u8]) -> Option<u16> {
    let (variant, rest) = postcard::take_from_bytes::<u32>(payload).ok()?;
    if variant != 0 {
        return None;
    }
    postcard::take_from_bytes::<u16>(rest).ok().map(|(v, _)| v)
}

fn check_frame_size(size: usize) -> Result<(), CodecError> {
    if size > MAX_FRAME_SIZE {
        return Err(CodecError::FrameTooLarge {
            size,
            max: MAX_FRAME_SIZE,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::*;

    fn sample_state() -> PlayerState {
        PlayerState {
            seq: 42,
            position: Vec3::new(1.0, 2.0, 3.0),
            rotation: Rot3::new(0.0, 90.0, 0.0),
            velocity: Vec3::new(0.0, 300.0, 0.0),
            movement: MovementMode::Jog,
            flags: state_flags::WAND_OUT,
        }
    }

    #[test]
    fn control_frame_roundtrip() {
        let msg = ClientMessage::Hello(Hello {
            protocol_version: PROTOCOL_VERSION,
            client_version: "0.1.0".into(),
            session_token: "ab".repeat(32),
        });
        let frame = encode_frame(&msg).unwrap();
        let header: [u8; 4] = frame[..4].try_into().unwrap();
        let len = frame_len(header).unwrap();
        assert_eq!(len, frame.len() - 4);
        let back: ClientMessage = decode(&frame[4..]).unwrap();
        assert_eq!(back, msg);
    }

    #[test]
    fn datagram_roundtrip_and_size() {
        let dg = ClientDatagram::State(sample_state());
        let bytes = encode(&dg).unwrap();
        // Datagramas precisam caber folgadamente no MTU (~1200 bytes úteis em QUIC).
        assert!(bytes.len() < 64, "estado ocupa {} bytes", bytes.len());
        assert_eq!(decode::<ClientDatagram>(&bytes).unwrap(), dg);
    }

    #[test]
    fn snapshot_with_many_players_fits_in_datagram() {
        let snap = ServerDatagram::Snapshot(Snapshot {
            tick: 1,
            players: (0..16)
                .map(|id| PlayerSnapshot {
                    player_id: id,
                    state: sample_state(),
                })
                .collect(),
        });
        let bytes = encode(&snap).unwrap();
        assert!(
            bytes.len() < 1200,
            "snapshot de 16 jogadores ocupa {} bytes",
            bytes.len()
        );
    }

    /// Quantas entidades o servidor põe num [`ServerDatagram::Entities`].
    const ENTITIES_PER_DATAGRAM: usize = 32;

    #[test]
    fn entity_snapshot_fits_in_datagram() {
        let dg = ServerDatagram::Entities(EntitySnapshot {
            tick: u64::MAX,
            entities: (0..ENTITIES_PER_DATAGRAM as u32)
                .map(|i| EntityState {
                    entity: u32::MAX - i,
                    position: Vec3::new(-123_456.7, 98_765.4, -3_210.5),
                    yaw: 179.9,
                    action: EntityAction::Return,
                })
                .collect(),
        });
        let bytes = encode(&dg).unwrap();
        assert!(bytes.len() < 1200, "{} bytes", bytes.len());
        assert_eq!(decode::<ServerDatagram>(&bytes).unwrap(), dg);
    }

    #[test]
    fn entity_batch_fits_in_frame() {
        let info = EntityInfo {
            entity: u32::MAX,
            kind: EntityKind::Creature,
            name: "N".repeat(64),
            archetype: "A".repeat(256),
            level: 100,
            scale: 1.0,
            disposition: Disposition::Hostile,
            vitals: Vitals::full(1e6),
            position: Vec3::ZERO,
            yaw: 0.0,
            interactive: true,
            attackable: true,
        };
        let msg = ServerMessage::EntitiesSpawned(vec![info; ENTITY_BATCH_MAX]);
        let frame = encode_frame(&msg).unwrap();
        assert!(frame.len() < MAX_FRAME_SIZE / 16, "{} bytes", frame.len());
    }

    #[test]
    fn v4_messages_roundtrip_and_chat_history_fits() {
        let worst = ChatEntry {
            nickname: "👩".repeat(validate::NICKNAME_MAX),
            text: "👩".repeat(validate::CHAT_MAX),
            sent_at: u64::MAX,
        };
        let history = ServerMessage::ChatHistory(vec![worst; CHAT_HISTORY_MAX]);
        let frame = encode_frame(&history).unwrap();
        assert!(frame.len() < MAX_FRAME_SIZE / 2, "{} bytes", frame.len());
        assert_eq!(decode::<ServerMessage>(&frame[4..]).unwrap(), history);

        let xp = ServerMessage::ExperienceGained {
            amount: u64::from(u32::MAX) + 1,
            total: u64::MAX,
            level: 40,
            reason: "abate em PvP".into(),
        };
        assert_eq!(decode::<ServerMessage>(&encode(&xp).unwrap()).unwrap(), xp);

        let rules = ServerRules {
            pvp: PvpMode::PvpEnforced,
            pvp_max_level_diff: 0,
            exp_rate: 2.5,
            loot_rate: 0.0,
            spawn_rate: 0.1,
        };
        assert_eq!(
            decode::<ServerRules>(&encode(&rules).unwrap()).unwrap(),
            rules
        );
    }

    #[test]
    fn v3_messages_roundtrip() {
        let client = [
            ClientMessage::CastSpell {
                spell: "raio".into(),
                target: Target::Point(Vec3::new(1.0, 2.0, 3.0)),
            },
            ClientMessage::Respawn,
            ClientMessage::Interact { entity: 7 },
            ClientMessage::BuyItem {
                npc: 7,
                item: "pocao".into(),
                quantity: 3,
            },
        ];
        for msg in client {
            let bytes = encode(&msg).unwrap();
            assert_eq!(decode::<ClientMessage>(&bytes).unwrap(), msg);
        }
        let server = [
            ServerMessage::SpellCast {
                caster: Actor::Player(1),
                spell: "raio".into(),
                target: Target::Entity(2),
            },
            ServerMessage::Damaged(DamageEvent {
                source: Some(Actor::Entity(2)),
                target: Actor::Player(1),
                spell: None,
                amount: 12.5,
                vitals: Vitals {
                    health: 87.5,
                    max_health: 100.0,
                },
            }),
            ServerMessage::Died {
                actor: Actor::Entity(2),
                killer: Some(Actor::Player(1)),
            },
            ServerMessage::Inventory(Inventory {
                gold: 10,
                items: vec![ItemStack {
                    item: "pocao".into(),
                    quantity: 2,
                }],
            }),
            ServerMessage::Dialogue(Dialogue {
                entity: 3,
                name: "Vendedora".into(),
                lines: vec!["Olá!".into()],
                shop: vec![ShopOffer {
                    item: "pocao".into(),
                    name: "Poção".into(),
                    price: 5,
                    stock: None,
                }],
            }),
            ServerMessage::WorldTime(WorldTime {
                hour: 13.5,
                day_length_secs: 2880,
                weather: Weather::Rain,
            }),
        ];
        for msg in server {
            let bytes = encode(&msg).unwrap();
            assert_eq!(decode::<ServerMessage>(&bytes).unwrap(), msg);
        }
    }

    /// O servidor lê só o primeiro campo do `Hello` para responder `VersionMismatch` a
    /// clientes de outra versão. Se este teste quebrar, essa garantia foi perdida.
    #[test]
    fn hello_starts_with_protocol_version() {
        let msg = ClientMessage::Hello(Hello {
            protocol_version: 0x1234,
            client_version: String::new(),
            session_token: String::new(),
        });
        let bytes = encode(&msg).unwrap();
        // [índice da variante = 0][varint u16 0x1234 = 0xB4 0x24]...
        assert_eq!(&bytes[..3], &[0, 0xB4, 0x24]);
        assert_eq!(peek_hello_version(&bytes), Some(0x1234));
        assert_eq!(peek_hello_version(&[1, 0]), None);
    }

    #[test]
    fn rejects_oversized_frame() {
        let header = ((MAX_FRAME_SIZE + 1) as u32).to_le_bytes();
        assert!(matches!(
            frame_len(header),
            Err(CodecError::FrameTooLarge { .. })
        ));
    }

    #[test]
    fn garbage_does_not_panic() {
        assert!(decode::<ServerMessage>(&[0xff, 0xff, 0xff]).is_err());
    }

    #[test]
    fn map_messages_roundtrip_and_fit() {
        use crate::world_map::*;
        let objects: Vec<MapObjectInfo> = (0..MAP_OBJECT_BATCH_MAX as u32)
            .map(|id| MapObjectInfo {
                id,
                name: "x".repeat(MAP_TEXT_MAX),
                kind: MapObjectKind::Door {
                    archetype: "B".repeat(CLASS_NAME_MAX),
                    state: DoorState::Locked,
                },
                transform: Transform::at(Vec3::new(1.0, 2.0, 3.0), 45.0),
                interactive: true,
            })
            .collect();
        let rules = (0..NATIVE_RULES_MAX)
            .map(|_| NativeRule {
                class: "C".repeat(CLASS_NAME_MAX),
                center: Vec3::ZERO,
                radius: 500.0,
                action: NativeRuleAction::Passable,
            })
            .collect();
        for msg in [
            ServerMessage::MapObjectsSpawned(objects),
            ServerMessage::NativeRules(rules),
            ServerMessage::MapObjectChanged {
                object: 7,
                state: MapObjectState::Chest { opened: true },
            },
            ServerMessage::Teleported {
                position: Vec3::new(1.0, 2.0, 3.0),
                yaw: 90.0,
                reason: "Viagem rápida".into(),
            },
            ServerMessage::ZoneChanged(Some(ZoneInfo {
                id: "vila".into(),
                name: "Vila".into(),
                pvp: Some(crate::PvpMode::Pvp),
                safe: false,
            })),
            ServerMessage::MapExportRequest {
                request: 3,
                radius: 5000.0,
            },
        ] {
            let frame = encode_frame(&msg).unwrap();
            assert!(frame.len() <= MAX_FRAME_SIZE, "{} bytes", frame.len());
            assert_eq!(decode::<ServerMessage>(&frame[4..]).unwrap(), msg);
        }
        let export = ClientMessage::MapExport {
            request: 3,
            objects: (0..MAP_EXPORT_CHUNK_MAX)
                .map(|_| NativeObject {
                    class: "C".repeat(CLASS_NAME_MAX),
                    name: "n".repeat(2 * CLASS_NAME_MAX),
                    transform: Transform::default(),
                })
                .collect(),
            done: true,
        };
        let frame = encode_frame(&export).unwrap();
        assert!(frame.len() <= MAX_FRAME_SIZE, "{} bytes", frame.len());
        assert_eq!(decode::<ClientMessage>(&frame[4..]).unwrap(), export);
    }

    #[test]
    fn outfit_messages_roundtrip_and_fit() {
        use crate::character::{CharacterOutfit, MAX_OUTFIT_SLOTS, OutfitPiece};
        let outfit = CharacterOutfit {
            pieces: (0..MAX_OUTFIT_SLOTS)
                .map(|i| OutfitPiece {
                    slot: format!("Slot_{i}"),
                    piece: format!("GearPiece_Variant_{i}"),
                })
                .collect(),
        };
        let c = ClientMessage::UpdateOutfit(outfit.clone());
        let cf = encode_frame(&c).unwrap();
        assert!(cf.len() <= MAX_FRAME_SIZE, "{} bytes", cf.len());
        assert_eq!(decode::<ClientMessage>(&cf[4..]).unwrap(), c);

        let s = ServerMessage::PlayerOutfit {
            player_id: 42,
            outfit,
        };
        let sf = encode_frame(&s).unwrap();
        assert!(sf.len() <= MAX_FRAME_SIZE, "{} bytes", sf.len());
        assert_eq!(decode::<ServerMessage>(&sf[4..]).unwrap(), s);
    }

    #[test]
    fn v9_spell_slots_and_game_state_chunk_fit_and_roundtrip() {
        use crate::character::{GAME_STATE_CHUNK_MAX, SavedSpellSlot};

        let slots = (0u8..16)
            .map(|i| SavedSpellSlot {
                group: i / 4,
                slot: i % 4,
                action: 0,
                spell: format!("Spell_{i}"),
            })
            .collect::<Vec<_>>();
        let c_slots = ClientMessage::UpdateSpellSlots(slots);
        let cf = encode_frame(&c_slots).unwrap();
        assert!(cf.len() <= MAX_FRAME_SIZE, "{} bytes", cf.len());
        assert_eq!(decode::<ClientMessage>(&cf[4..]).unwrap(), c_slots);

        let chunk = ClientMessage::GameStateChunk {
            transfer_id: 7,
            chunk_index: 0,
            total_chunks: 4,
            total_len: (GAME_STATE_CHUNK_MAX * 4) as u32,
            sha256: [0xAB; 32],
            data: vec![0x55; GAME_STATE_CHUNK_MAX],
        };
        let cf2 = encode_frame(&chunk).unwrap();
        assert!(cf2.len() <= MAX_FRAME_SIZE, "{} bytes", cf2.len());
        assert_eq!(decode::<ClientMessage>(&cf2[4..]).unwrap(), chunk);

        let s_chunk = ServerMessage::GameStateChunk {
            transfer_id: 7,
            chunk_index: 0,
            total_chunks: 4,
            total_len: (GAME_STATE_CHUNK_MAX * 4) as u32,
            sha256: [0xAB; 32],
            data: vec![0x55; GAME_STATE_CHUNK_MAX],
        };
        let sf2 = encode_frame(&s_chunk).unwrap();
        assert!(sf2.len() <= MAX_FRAME_SIZE, "{} bytes", sf2.len());
        assert_eq!(decode::<ServerMessage>(&sf2[4..]).unwrap(), s_chunk);
    }

    #[test]
    fn v10_story_messages_roundtrip_and_fit() {
        use crate::story::{MissionEntry, PartyStoryState, StatEntry, StoryDelta, StoryMode};

        let entry = MissionEntry {
            mission_id: "COM_01".into(),
            title: "Willkommen in Hogsmeade".into(),
            step_journal: "Folge Sebastian/Natsai nach Hogsmeade".into(),
            status: 2,
            current_step: "WalkToHogsmeade".into(),
            completed_tasks: vec!["MeetCompanion".into(), "LeaveCastle".into()],
            progress_num: 1,
            progress_goal: 2,
        };
        let delta = StoryDelta {
            tracked_mission: Some("COM_01".into()),
            missions: vec![entry.clone()],
            unlocked_locks: vec!["M_OLI_01_HogwartsExteriors".into()],
            updated_stats: vec![StatEntry {
                key: "M_WEK_01_FieldGuideGiven".into(),
                value: 1,
            }],
        };
        let c = ClientMessage::ReportStoryDelta(delta.clone());
        let cf = encode_frame(&c).unwrap();
        assert!(cf.len() <= MAX_FRAME_SIZE, "{} bytes", cf.len());
        assert_eq!(decode::<ClientMessage>(&cf[4..]).unwrap(), c);

        let party = PartyStoryState {
            mode: StoryMode::VanillaStory,
            leader_id: Some(1),
            leader_name: Some("Gamecard".into()),
            tracked_mission: Some("COM_01".into()),
            active_missions: vec![entry],
        };
        for s in [
            ServerMessage::PartyStoryUpdated(party),
            ServerMessage::ApplyStoryDelta(delta),
        ] {
            let sf = encode_frame(&s).unwrap();
            assert!(sf.len() <= MAX_FRAME_SIZE, "{} bytes", sf.len());
            assert_eq!(decode::<ServerMessage>(&sf[4..]).unwrap(), s);
        }
    }

    #[test]
    fn v11_combat_and_hermes_messages_roundtrip_and_fit() {
        use crate::gameplay::HOST_NPC_ID_BASE;
        use crate::story::{HOST_NPC_VITALS_BATCH_MAX, HermesEvent, HostNpcVitals, SceneRigEvent};

        let vitals_batch: Vec<HostNpcVitals> = (0..HOST_NPC_VITALS_BATCH_MAX as u32)
            .map(|i| HostNpcVitals {
                entity: HOST_NPC_ID_BASE + 1 + i,
                vitals: Vitals {
                    health: 240.0,
                    max_health: 300.0,
                },
            })
            .collect();
        let hermes = HermesEvent {
            name: "Puzzle_DepulsoSwitch_Activated".into(),
            param: Some("Room01".into()),
            owned_class: Some("BP_DepulsoButton_C".into()),
            position: Some(Vec3::new(1250.0, -3400.0, 90.0)),
        };
        let rig = SceneRigEvent {
            actor_name: "SR_SanctumBridge_01".into(),
            class_name: "SceneRigActor".into(),
            position: Some(Vec3::new(800.0, -1200.0, -4500.0)),
        };

        for c in [
            ClientMessage::UpdateHostNpcVitals(vitals_batch),
            ClientMessage::ReportHermesEvent(hermes.clone()),
            ClientMessage::ReportSceneRig(rig.clone()),
            ClientMessage::ReportLevelChange {
                level_name: "Sanctum_Dungeon".into(),
                position: Vec3::new(100.0, 200.0, -5000.0),
                yaw: 90.0,
            },
        ] {
            let cf = encode_frame(&c).unwrap();
            assert!(cf.len() <= MAX_FRAME_SIZE, "{} bytes", cf.len());
            assert_eq!(decode::<ClientMessage>(&cf[4..]).unwrap(), c);
        }

        for s in [
            ServerMessage::ApplyHostNpcDamage {
                entity: HOST_NPC_ID_BASE + 1,
                amount: 85.0,
                spell_effect: "ConfringoSpellTool".into(),
                attacker: 2,
            },
            ServerMessage::TriggerHermesEvent(hermes),
            ServerMessage::TriggerSceneRig(rig),
            ServerMessage::ChangeLevel {
                level_name: "Sanctum_Dungeon".into(),
                position: Vec3::new(100.0, 200.0, -5000.0),
                yaw: 90.0,
                reason: "Story-Dungeon".into(),
            },
        ] {
            let sf = encode_frame(&s).unwrap();
            assert!(sf.len() <= MAX_FRAME_SIZE, "{} bytes", sf.len());
            assert_eq!(decode::<ServerMessage>(&sf[4..]).unwrap(), s);
        }
    }
}
