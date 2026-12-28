//! Host-gespiegelter LAN-NPC-Sync (v7):
//!
//! Auf dem Host-PC laufen die normalen Hogwarts-/Hogsmeade-NPCs lebendig weiter.
//! Dieses Modul scannt im Hintergrund (außerhalb der Game-Thread) die bis zu 32 nächsten
//! lebenden `ACharacter`-NPCs im Umkreis von 50 m um den Host, liest beim ersten Entdecken
//! einmalig ihre `CharacterID` (Aussehen!) auf der Game-Thread aus und liefert alle 100 ms
//! rein lesend (`read_checked`) Position, Blickrichtung und Bewegungszustand an den Server.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use arcantia_protocol::{
    Disposition, EntityAction, EntityId, EntityInfo, EntityKind, EntityState, HOST_NPC_ID_BASE,
    HOST_NPC_MAX, Vec3, Vitals,
};
use arcantia_sdk::types::{FRotator, FVector};
use arcantia_sdk::ue::FName;
use arcantia_sdk::{customizablecharacter, engine};
use tracing::debug;

use super::calls;
use crate::game::HostNpcDelta;
use crate::ue::memory::read_checked;
use crate::ue::{Engine, ObjectPtr, RF_ARCHETYPE_OBJECT};

/// Suchradius um den Host in cm (50 m im freien Koop, 85 m im Vanilla-Story-Koop).
const MIRROR_RADIUS: f32 = 5_000.0;
const MIRROR_RADIUS_STORY: f32 = 8_500.0;
/// Hysterese-Radius (58 m bzw. 95 m): bereits getrackte NPCs werden erst jenseits davon abgemeldet
/// (verhindert ständiges Spawn/Despawn-Flackern am Rand).
const MIRROR_KEEP_RADIUS: f32 = 5_800.0;
const MIRROR_KEEP_RADIUS_STORY: f32 = 9_500.0;
/// Intervall für die Hintergrund-Suche im GObjects (2,5 s verhindert CPU-/Cache-Mikroruckler).
const SCAN_INTERVAL: Duration = Duration::from_millis(2500);
/// Intervall für Positions-/Bewegungs-Updates (~10 Hz).
const STATE_INTERVAL: Duration = Duration::from_millis(100);
/// Maximal so viele neue NPCs pro Tick auf der Game-Thread nach ihrer CharacterID fragen.
const RESOLVE_PER_TICK: usize = 2;

#[derive(Debug, Clone)]
struct Candidate {
    actor: ObjectPtr,
    name: (u32, u32),
    class_short: String,
    position: Vec3,
    yaw: f32,
}

#[derive(Debug, Clone)]
struct TrackedNpc {
    id: EntityId,
    name: (u32, u32),
    last_pos: Vec3,
    last_yaw: f32,
    last_action: EntityAction,
    last_sent: Instant,
}

#[derive(Debug)]
pub(super) struct HostNpcMirror {
    engine: Arc<Engine>,
    base_enabled: bool,
    story_leader_override: bool,
    story_wide_radius: bool,
    next_seq: u32,
    last_scan: Option<Instant>,
    last_state: Option<Instant>,
    /// Ein einziger persistenter Worker-Thread (vermeidet wiederholte OS-Thread-Spawns).
    worker_tx: Option<mpsc::SyncSender<(Vec3, f32)>>,
    worker_rx: Option<mpsc::Receiver<Vec<Candidate>>>,
    scan_in_flight: bool,
    /// Bekannte, bereits an den Server gemeldete Host-NPCs (Actor-Pointer → TrackedNpc).
    tracked: HashMap<ObjectPtr, TrackedNpc>,
    /// Warteschlange für neu entdeckte NPCs, deren CharacterID noch auf der Game-Thread gelesen wird.
    pending: Vec<Candidate>,
}

impl HostNpcMirror {
    pub fn new(engine: Arc<Engine>, enabled: bool) -> Self {
        Self {
            engine,
            base_enabled: enabled,
            story_leader_override: false,
            story_wide_radius: false,
            next_seq: 1,
            last_scan: None,
            last_state: None,
            worker_tx: None,
            worker_rx: None,
            scan_in_flight: false,
            tracked: HashMap::new(),
            pending: Vec::new(),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.base_enabled || self.story_leader_override
    }

    /// Passt Aktivierung und Suchradius für den Vanilla-Story-Koop-Gruppenleiter an.
    /// Gibt ggf. abzumeldende NPC-IDs zurück, falls die Spiegelung deaktiviert wurde.
    pub fn set_story_leader(&mut self, vanilla_story: bool, is_leader: bool) -> Vec<EntityId> {
        let was_enabled = self.is_enabled();
        self.story_wide_radius = vanilla_story;
        self.story_leader_override = vanilla_story && is_leader;
        if was_enabled && !self.is_enabled() {
            return self.reset();
        }
        Vec::new()
    }

    /// Alle gespiegelten NPCs zurücksetzen (z. B. Map-Wechsel oder Session-Ende).
    /// Gibt die IDs zurück, die beim Server abgemeldet werden müssen.
    pub fn reset(&mut self) -> Vec<EntityId> {
        self.pending.clear();
        self.last_scan = None;
        self.tracked.drain().map(|(_, t)| t.id).collect()
    }

    fn ensure_worker(&mut self) {
        if self.worker_tx.is_some() {
            return;
        }
        let (req_tx, req_rx) = mpsc::sync_channel::<(Vec3, f32)>(1);
        let (res_tx, res_rx) = mpsc::sync_channel::<Vec<Candidate>>(1);
        let engine = Arc::clone(&self.engine);
        if std::thread::Builder::new()
            .name("arcantia-host-npcs".into())
            .spawn(move || {
                while let Ok((origin, radius)) = req_rx.recv() {
                    let found = scan_nearby_characters(&engine, origin, radius);
                    if res_tx.send(found).is_err() {
                        break;
                    }
                }
            })
            .is_ok()
        {
            self.worker_tx = Some(req_tx);
            self.worker_rx = Some(res_rx);
        }
    }

    /// Ein Tick der Host-NPC-Spiegelung.
    /// `resolve_fn` führt eine kleine Batch-Aufgabe auf der Game-Thread aus, um CharacterIDs zu lesen.
    pub fn poll<F>(
        &mut self,
        origin: Vec3,
        protect: impl Fn(ObjectPtr) -> bool,
        resolve_fn: F,
    ) -> HostNpcDelta
    where
        F: FnOnce(Vec<ObjectPtr>) -> Vec<(ObjectPtr, Option<String>)>,
    {
        let mut delta = HostNpcDelta::default();
        if !self.is_enabled() {
            return delta;
        }
        let scan_radius = if self.story_wide_radius {
            MIRROR_RADIUS_STORY
        } else {
            MIRROR_RADIUS
        };
        let now = Instant::now();

        // 1. Ergebnis einer abgeschlossenen Hintergrund-Suche verarbeiten
        if self.scan_in_flight
            && let Some(rx) = &self.worker_rx
        {
            match rx.try_recv() {
                Ok(found) => {
                    self.scan_in_flight = false;
                    self.reconcile(origin, found, &protect, &mut delta);
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.scan_in_flight = false;
                    self.worker_tx = None;
                    self.worker_rx = None;
                }
            }
        }

        // 2. Neue Hintergrund-Suche an den persistenten Worker schicken, falls fällig
        if !self.scan_in_flight
            && self
                .last_scan
                .is_none_or(|t| now.saturating_duration_since(t) >= SCAN_INTERVAL)
        {
            self.last_scan = Some(now);
            self.ensure_worker();
            if let Some(tx) = &self.worker_tx
                && tx.try_send((origin, scan_radius)).is_ok()
            {
                self.scan_in_flight = true;
            }
        }

        // 3. Bis zu RESOLVE_PER_TICK neu entdeckte NPCs auflösen (CharacterID auf Game-Thread)
        if !self.pending.is_empty() && self.tracked.len() < HOST_NPC_MAX {
            let room = HOST_NPC_MAX.saturating_sub(self.tracked.len());
            let batch_len = self.pending.len().min(RESOLVE_PER_TICK).min(room);
            let batch: Vec<Candidate> = self.pending.drain(..batch_len).collect();
            let actors: Vec<ObjectPtr> = batch.iter().map(|c| c.actor).collect();
            let resolved: HashMap<ObjectPtr, Option<String>> =
                resolve_fn(actors).into_iter().collect();

            for c in batch {
                if self.tracked.contains_key(&c.actor) || !self.engine.is_live(c.actor) {
                    continue;
                }
                let id = self.alloc_id();
                let char_id = resolved.get(&c.actor).and_then(|o| o.as_deref());
                let archetype = build_archetype(&c.class_short, char_id);
                let info = EntityInfo {
                    entity: id,
                    kind: EntityKind::Npc,
                    name: String::new(),
                    archetype,
                    level: 1,
                    scale: 1.0,
                    disposition: Disposition::Friendly,
                    vitals: Vitals::full(100.0),
                    position: c.position,
                    yaw: c.yaw,
                    interactive: false,
                    attackable: false,
                };
                self.tracked.insert(
                    c.actor,
                    TrackedNpc {
                        id,
                        name: c.name,
                        last_pos: c.position,
                        last_yaw: c.yaw,
                        last_action: EntityAction::Idle,
                        last_sent: now,
                    },
                );
                delta.spawned.push(info);
            }
        }

        // 4. Alle ~100 ms Positionen & Bewegung rein lesend (ohne Game-Thread!) aktualisieren
        if self
            .last_state
            .is_none_or(|t| now.saturating_duration_since(t) >= STATE_INTERVAL)
        {
            self.last_state = Some(now);
            let mut dead_actors = Vec::new();
            for (&actor, t) in &mut self.tracked {
                if !self.engine.is_live(actor) || calls::object_name(actor) != Some(t.name) {
                    dead_actors.push(actor);
                    continue;
                }
                let Some((pos, yaw)) = actor_pose(actor) else {
                    dead_actors.push(actor);
                    continue;
                };
                if pos.distance(origin) > MIRROR_RADIUS * 1.2 {
                    dead_actors.push(actor);
                    continue;
                }
                let action = actor_action(actor);
                let moved = pos.distance(t.last_pos) > 3.0
                    || (yaw - t.last_yaw).abs() > 2.0
                    || action != t.last_action
                    || now.saturating_duration_since(t.last_sent) >= Duration::from_secs(1);
                if moved {
                    t.last_pos = pos;
                    t.last_yaw = yaw;
                    t.last_action = action;
                    t.last_sent = now;
                    delta.states.push(EntityState {
                        entity: t.id,
                        position: pos,
                        yaw,
                        action,
                    });
                }
            }
            for actor in dead_actors {
                if let Some(t) = self.tracked.remove(&actor) {
                    delta.despawned.push(t.id);
                }
            }
        }

        if !delta.spawned.is_empty() || !delta.despawned.is_empty() {
            debug!(
                spawned = delta.spawned.len(),
                despawned = delta.despawned.len(),
                total = self.tracked.len(),
                "Host-NPC-Sync aktualisiert"
            );
        }
        delta
    }

    fn alloc_id(&mut self) -> EntityId {
        let id = HOST_NPC_ID_BASE + self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        if self.next_seq == 0 || self.next_seq >= 500_000_000 {
            self.next_seq = 1;
        }
        id
    }

    fn reconcile(
        &mut self,
        origin: Vec3,
        found: Vec<Candidate>,
        protect: &impl Fn(ObjectPtr) -> bool,
        delta: &mut HostNpcDelta,
    ) {
        let filtered: Vec<Candidate> = found
            .into_iter()
            .filter(|c| !protect(c.actor))
            .take(HOST_NPC_MAX)
            .collect();
        let wanted: HashSet<ObjectPtr> = filtered.iter().map(|c| c.actor).collect();

        // Verschwundene oder jenseits des Hysterese-Radius liegende NPCs abmelden
        let keep_radius = if self.story_wide_radius {
            MIRROR_KEEP_RADIUS_STORY
        } else {
            MIRROR_KEEP_RADIUS
        };
        let mut remove = Vec::new();
        for (&actor, t) in &self.tracked {
            if wanted.contains(&actor) {
                continue;
            }
            let still_near = self.engine.is_live(actor)
                && calls::object_name(actor) == Some(t.name)
                && actor_pose(actor).is_some_and(|(p, _)| p.distance(origin) <= keep_radius);
            if !still_near {
                remove.push(actor);
            }
        }
        for actor in remove {
            if let Some(t) = self.tracked.remove(&actor) {
                delta.despawned.push(t.id);
            }
        }

        // Neue Kandidaten in die Auflösungs-Queue aufnehmen
        self.pending.clear();
        for c in filtered {
            if !self.tracked.contains_key(&c.actor) {
                self.pending.push(c);
            }
        }
    }
}

/// Liest auf der Game-Thread für einen kleinen Batch von Actors deren `CharacterID` aus.
pub(super) fn resolve_character_ids_now(
    engine: &Engine,
    actors: &[ObjectPtr],
) -> Vec<(ObjectPtr, Option<String>)> {
    use customizablecharacter::customizable_character_component as ccc;

    let Some(ccc_class) = engine.find_class(ccc::FULL_NAME) else {
        return actors.iter().map(|&a| (a, None)).collect();
    };
    let (Ok(mut get_comp), Ok(mut get_id)) = (
        engine.frame(&engine::actor::functions::GET_COMPONENT_BY_CLASS),
        engine.frame(&ccc::functions::GET_CHARACTER_ID),
    ) else {
        return actors.iter().map(|&a| (a, None)).collect();
    };
    let mut out = Vec::with_capacity(actors.len());
    for &actor in actors {
        if !engine.is_live(actor) {
            out.push((actor, None));
            continue;
        }
        get_comp.reset();
        if get_comp.set("ComponentClass", ccc_class).is_err() {
            out.push((actor, None));
            continue;
        }
        // SAFETY: Game-Thread, actor geprüft live.
        unsafe { engine.invoke(actor, &mut get_comp) };
        let comp: ObjectPtr = get_comp.get("ReturnValue").unwrap_or(0);
        if comp == 0 || !engine.is_live(comp) {
            out.push((actor, None));
            continue;
        }
        get_id.reset();
        // SAFETY: Game-Thread, CustomizableCharacterComponent geprüft live.
        unsafe { engine.invoke(comp, &mut get_id) };
        let resolved = get_id
            .get::<FName>("OutCharacterID")
            .ok()
            .and_then(|fname| engine.names.resolve_checked(fname))
            .filter(|s| !s.is_empty() && s != "None");
        out.push((actor, resolved));
    }
    out
}

fn build_archetype(class_short: &str, char_id: Option<&str>) -> String {
    match char_id {
        Some(id) if !id.is_empty() => format!("BP_Student_C:{id}"),
        _ if !class_short.is_empty() && class_short.starts_with("BP_") => {
            if class_short.contains("Student") || class_short.contains("Tier3") || class_short.contains("Town") {
                "BP_Student_C:BodyMale001".to_owned()
            } else {
                class_short.to_owned()
            }
        }
        _ => "BP_Student_C:BodyMale001".to_owned(),
    }
}

fn scan_nearby_characters(engine: &Engine, origin: Vec3, radius: f32) -> Vec<Candidate> {
    let Some(character_class) = engine.find_class(engine::character::FULL_NAME) else {
        return Vec::new();
    };
    let mut found: Vec<(f32, Candidate)> = Vec::new();
    for actor in engine.instances_of(character_class) {
        if !engine.is_live(actor) {
            continue;
        }
        // SAFETY: geprüfte Header-Lesung.
        let Some(header) = (unsafe { engine.header(actor) }) else {
            continue;
        };
        if header.object_flags & RF_ARCHETYPE_OBJECT != 0 {
            continue;
        }
        // Unsichtbare/gepoolte NPCs überspringen
        let hidden = engine::actor::offsets::B_HIDDEN;
        if read_checked::<u8>(actor + hidden.offset).is_some_and(|b| b & hidden.mask() != 0) {
            continue;
        }
        let Some((pos, yaw)) = actor_pose(actor) else {
            continue;
        };
        let dist = pos.distance(origin);
        if !dist.is_finite() || dist > radius || dist < 1.0 {
            continue;
        }
        let Some(name) = calls::object_name(actor) else {
            continue;
        };
        let class_short = engine
            .class_chain_names(header.class_private as ObjectPtr)
            .into_iter()
            .next()
            .unwrap_or_default();
        found.push((
            dist,
            Candidate {
                actor,
                name,
                class_short,
                position: pos,
                yaw,
            },
        ));
    }
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    found.into_iter().take(HOST_NPC_MAX + 8).map(|(_, c)| c).collect()
}

fn actor_pose(actor: ObjectPtr) -> Option<(Vec3, f32)> {
    let root: usize = read_checked(actor + engine::actor::offsets::ROOT_COMPONENT)?;
    if root == 0 {
        return None;
    }
    let loc: FVector = read_checked(root + engine::scene_component::offsets::RELATIVE_LOCATION)?;
    let rot: FRotator = read_checked(root + engine::scene_component::offsets::RELATIVE_ROTATION)?;
    let pos = Vec3::new(loc.x, loc.y, loc.z);
    if !pos.is_finite() || !rot.yaw.is_finite() {
        return None;
    }
    Some((pos, rot.yaw))
}

fn actor_action(actor: ObjectPtr) -> EntityAction {
    let Some(cmc) = read_checked::<usize>(actor + engine::character::offsets::CHARACTER_MOVEMENT)
        .filter(|c| *c != 0)
    else {
        return EntityAction::Idle;
    };
    let vel: FVector =
        read_checked(cmc + engine::movement_component::offsets::VELOCITY).unwrap_or_default();
    let horiz_speed = (vel.x * vel.x + vel.y * vel.y).sqrt();
    if horiz_speed > 25.0 {
        EntityAction::Move
    } else {
        EntityAction::Idle
    }
}
