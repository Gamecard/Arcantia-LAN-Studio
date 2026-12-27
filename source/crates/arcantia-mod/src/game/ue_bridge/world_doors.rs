//! Live-Synchronisation der nativen Welt-Türen (`Phoenix.Door`) und `Alohomora`-Schlösser
//! (`Phoenix.Lockable`) zwischen allen Spielern in Sichtweite.
//!
//! Funktionsweise:
//! 1. Ein Hintergrund-Worker-Thread sucht gedrosselt (alle 1,8 s) lebende `Phoenix.Door`-Instanzen
//!    im Umkreis von 15 m um den lokalen Spieler (eigene Server-Map-Türen werden ignoriert).
//! 2. Alle 120 ms liest der Sync-Thread rein lesend (`read_checked`, 0 ms Game-Thread-Last!)
//!    `ALockable::IsLocked` (`+0x250`) und `ADoor::Open` (`+0x324`).
//! 3. Ändert eine Tür direkt neben dem lokalen Spieler (`<= 4,6 m`) ihren Zustand, wird ein
//!    leichtgewichtiges `fx_worlddoorunlock` / `fx_worlddooropen` / `fx_worlddoorclose` mit der
//!    exakten 3D-Türposition als `Target::Point` an den Server gesendet.
//! 4. Empfänger finden dieselbe Welt-Tür im `< 1,8 m`-Radius, aktivieren einen 3-s-Echo-Schutz
//!    und führen auf der Game-Thread `Lockable.Unlock` / `Door.OpenDoor` / `Door.CloseDoor` aus.

use std::collections::HashMap;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use arcantia_protocol::Vec3;
use arcantia_sdk::types::{EDoorState, FVector};
use arcantia_sdk::{FunctionRef, engine, phoenix};
use tracing::{debug, info};

use super::{calls, map};
use crate::sync::spells::{CastTarget, LocalCast};
use crate::ue::memory::read_checked;
use crate::ue::{Engine, ObjectPtr, hooks};

const SCAN_INTERVAL: Duration = Duration::from_millis(1800);
const POLL_INTERVAL: Duration = Duration::from_millis(120);
const WATCH_RADIUS: f32 = 1_500.0;
const ACT_RADIUS: f32 = 460.0;
const REMOTE_MATCH_RADIUS: f32 = 185.0;
const ECHO_SUPPRESS: Duration = Duration::from_secs(3);

/// `ALockable::IsLocked` (`0x250`, 1-Byte-`bool`, verifiziert über `Phoenix_classes.h` & `ADoor` in `generated.rs`).
const OFF_LOCKABLE_IS_LOCKED: usize = 0x250;
/// `ADoor::Open` (`0x324`, 1-Byte-`bool` aus `generated.rs`).
const OFF_DOOR_OPEN: usize = phoenix::door::offsets::OPEN;

const LOCKABLE_UNLOCK_FN: FunctionRef = FunctionRef {
    full_name: "Function Phoenix.Lockable.Unlock",
    owner: "Phoenix.Lockable",
    name: "Unlock",
    signature: "void Unlock(bool OpenLockable, bool ThrowLock, bool PlaySoundsAndEffects)",
    flags: "Final|Native|Public|BlueprintCallable",
};

#[derive(Debug, Clone, Copy)]
struct DoorCandidate {
    actor: ObjectPtr,
    name: (u32, u32),
    position: Vec3,
    locked: bool,
    open: bool,
}

#[derive(Debug, Clone, Copy)]
struct TrackedDoor {
    name: (u32, u32),
    position: Vec3,
    locked: bool,
    open: bool,
    suppress_until: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DoorRemoteAction {
    Unlock,
    Open,
    Close,
}

impl DoorRemoteAction {
    pub fn from_effect(effect: &str) -> Option<Self> {
        let lower = effect.trim().to_ascii_lowercase();
        match lower.as_str() {
            "worlddoorunlock" | "fx_worlddoorunlock" => Some(Self::Unlock),
            "worlddooropen" | "fx_worlddooropen" => Some(Self::Open),
            "worlddoorclose" | "fx_worlddoorclose" => Some(Self::Close),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub(super) struct WorldDoorSync {
    engine: Arc<Engine>,
    last_scan: Option<Instant>,
    last_poll: Option<Instant>,
    worker_tx: Option<mpsc::SyncSender<Vec3>>,
    worker_rx: Option<mpsc::Receiver<Vec<DoorCandidate>>>,
    scan_in_flight: bool,
    tracked: HashMap<ObjectPtr, TrackedDoor>,
}

impl WorldDoorSync {
    pub fn new(engine: Arc<Engine>) -> Self {
        Self {
            engine,
            last_scan: None,
            last_poll: None,
            worker_tx: None,
            worker_rx: None,
            scan_in_flight: false,
            tracked: HashMap::new(),
        }
    }

    pub fn clear(&mut self) {
        self.tracked.clear();
        self.last_scan = None;
        self.last_poll = None;
    }

    fn ensure_worker(&mut self) {
        if self.worker_tx.is_some() {
            return;
        }
        let (req_tx, req_rx) = mpsc::sync_channel::<Vec3>(1);
        let (res_tx, res_rx) = mpsc::sync_channel::<Vec<DoorCandidate>>(1);
        let engine = Arc::clone(&self.engine);
        if std::thread::Builder::new()
            .name("arcantia-world-doors".into())
            .spawn(move || {
                while let Ok(origin) = req_rx.recv() {
                    let found = scan_nearby_doors(&engine, origin, WATCH_RADIUS);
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

    /// Prüft nahe Welt-Türen & `Alohomora`-Schlösser auf lokale Zustandsänderungen und liefert
    /// entsprechende `LocalCast`-Ereignisse (`WorldDoorUnlock` / `WorldDoorOpen` / `WorldDoorClose`).
    pub fn poll_local_changes(&mut self, local_pos: Vec3, now: Instant) -> Vec<LocalCast> {
        let mut out = Vec::new();
        if self.scan_in_flight
            && let Some(rx) = &self.worker_rx
        {
            match rx.try_recv() {
                Ok(found) => {
                    self.scan_in_flight = false;
                    self.reconcile(found, local_pos);
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.scan_in_flight = false;
                    self.worker_tx = None;
                    self.worker_rx = None;
                }
            }
        }

        if !self.scan_in_flight
            && self
                .last_scan
                .is_none_or(|t| now.saturating_duration_since(t) >= SCAN_INTERVAL)
        {
            self.last_scan = Some(now);
            self.ensure_worker();
            if let Some(tx) = &self.worker_tx
                && tx.try_send(local_pos).is_ok()
            {
                self.scan_in_flight = true;
            }
        }

        if self
            .last_poll
            .is_some_and(|t| now.saturating_duration_since(t) < POLL_INTERVAL)
        {
            return out;
        }
        self.last_poll = Some(now);

        let mut stale = Vec::new();
        for (&actor, entry) in &mut self.tracked {
            if !self.engine.is_live(actor)
                || calls::object_name(actor) != Some(entry.name)
                || map::is_ours(actor)
            {
                stale.push(actor);
                continue;
            }
            let Some(pos) = door_position(actor) else {
                stale.push(actor);
                continue;
            };
            entry.position = pos;
            if pos.distance(local_pos) > WATCH_RADIUS * 1.25 {
                stale.push(actor);
                continue;
            }
            let now_locked = read_door_locked(actor);
            let now_open = read_door_open(actor);

            let suppressed = entry.suppress_until.is_some_and(|until| now < until);
            let near_player = pos.distance(local_pos) <= ACT_RADIUS;

            if !suppressed && near_player {
                if entry.locked && !now_locked {
                    info!(?pos, "Alohomora-/Türschloss lokal geöffnet — synchronisiere");
                    out.push(LocalCast {
                        game_spell: "WorldDoorUnlock".into(),
                        target: CastTarget::Point(pos),
                        aim: None,
                    });
                } else if !entry.open && now_open {
                    debug!(?pos, "Welt-Tür lokal geöffnet — synchronisiere");
                    out.push(LocalCast {
                        game_spell: "WorldDoorOpen".into(),
                        target: CastTarget::Point(pos),
                        aim: None,
                    });
                } else if entry.open && !now_open {
                    debug!(?pos, "Welt-Tür lokal geschlossen — synchronisiere");
                    out.push(LocalCast {
                        game_spell: "WorldDoorClose".into(),
                        target: CastTarget::Point(pos),
                        aim: None,
                    });
                }
            }
            entry.locked = now_locked;
            entry.open = now_open;
        }
        for actor in stale {
            self.tracked.remove(&actor);
        }
        out
    }

    fn reconcile(&mut self, found: Vec<DoorCandidate>, origin: Vec3) {
        self.tracked.retain(|&actor, entry| {
            self.engine.is_live(actor)
                && calls::object_name(actor) == Some(entry.name)
                && entry.position.distance(origin) <= WATCH_RADIUS * 1.25
        });
        for c in found {
            self.tracked.entry(c.actor).or_insert(TrackedDoor {
                name: c.name,
                position: c.position,
                locked: c.locked,
                open: c.open,
                suppress_until: None,
            });
        }
    }

    /// Wendet ein vom Mitspieler empfangenes Welt-Tür-/Schloss-Event an.
    /// Gibt `true` zurück, wenn `effect` ein Welt-Tür-Event war (auch falls die Tür zu weit weg ist).
    pub fn try_apply_remote(&mut self, effect: &str, target_pos: Option<Vec3>, now: Instant) -> bool {
        let Some(action) = DoorRemoteAction::from_effect(effect) else {
            return false;
        };
        let Some(pos) = target_pos else {
            return true;
        };
        if calls::in_fast_travel_window() || !hooks::is_installed() {
            return true;
        }

        // 1) Zuerst im lokalen 15-m-Cache suchen, sonst einmalig nahe `Door`-Objekte scannen.
        let mut best: Option<(f32, ObjectPtr, (u32, u32))> = self
            .tracked
            .iter()
            .filter(|&(&actor, entry)| {
                self.engine.is_live(actor) && calls::object_name(actor) == Some(entry.name)
            })
            .filter_map(|(&actor, entry)| {
                let d = entry.position.distance(pos);
                (d <= REMOTE_MATCH_RADIUS).then_some((d, actor, entry.name))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0));

        if best.is_none() {
            for c in scan_nearby_doors(&self.engine, pos, REMOTE_MATCH_RADIUS) {
                let d = c.position.distance(pos);
                if d <= REMOTE_MATCH_RADIUS && best.is_none_or(|b| d < b.0) {
                    best = Some((d, c.actor, c.name));
                }
                self.tracked.entry(c.actor).or_insert(TrackedDoor {
                    name: c.name,
                    position: c.position,
                    locked: c.locked,
                    open: c.open,
                    suppress_until: Some(now + ECHO_SUPPRESS),
                });
            }
        }

        let Some((_, door_actor, door_name)) = best else {
            debug!(?action, ?pos, "Remote-Welt-Tür nicht im geladenen Bereich");
            return true;
        };

        if let Some(entry) = self.tracked.get_mut(&door_actor) {
            entry.suppress_until = Some(now + ECHO_SUPPRESS);
            match action {
                DoorRemoteAction::Unlock => {
                    entry.locked = false;
                    entry.open = true;
                }
                DoorRemoteAction::Open => entry.open = true,
                DoorRemoteAction::Close => entry.open = false,
            }
        }

        let engine = Arc::clone(&self.engine);
        hooks::run_on_game_thread(move || {
            if !engine.is_live(door_actor)
                || calls::object_name(door_actor) != Some(door_name)
                || calls::is_fast_traveling_now(&engine)
            {
                return;
            }
            apply_door_action_now(&engine, door_actor, action);
        });
        true
    }
}

fn door_position(actor: ObjectPtr) -> Option<Vec3> {
    let root = read_checked::<usize>(actor + engine::actor::offsets::ROOT_COMPONENT)
        .filter(|&r| r != 0)?;
    let loc: FVector = read_checked(root + engine::scene_component::offsets::RELATIVE_LOCATION)?;
    (loc.x.is_finite() && loc.y.is_finite() && loc.z.is_finite())
        .then_some(Vec3::new(loc.x, loc.y, loc.z))
}

fn read_door_locked(actor: ObjectPtr) -> bool {
    read_checked::<u8>(actor + OFF_LOCKABLE_IS_LOCKED).unwrap_or(0) != 0
}

fn read_door_open(actor: ObjectPtr) -> bool {
    read_checked::<u8>(actor + OFF_DOOR_OPEN).unwrap_or(0) != 0
}

fn scan_nearby_doors(engine: &Engine, origin: Vec3, radius: f32) -> Vec<DoorCandidate> {
    engine
        .find_objects_by_class_short(phoenix::door::NAME)
        .into_iter()
        .filter(|&actor| engine.is_live(actor) && !map::is_ours(actor))
        .filter_map(|actor| {
            let name = calls::object_name(actor)?;
            let position = door_position(actor)?;
            if position.distance(origin) > radius {
                return None;
            }
            Some(DoorCandidate {
                actor,
                name,
                position,
                locked: read_door_locked(actor),
                open: read_door_open(actor),
            })
        })
        .collect()
}

fn apply_door_action_now(engine: &Engine, door: ObjectPtr, action: DoorRemoteAction) {
    let Some(door_cls) = engine.find_class(phoenix::door::FULL_NAME) else {
        return;
    };
    // SAFETY: `door` ist geprüft lebendig, `door_cls` kommt aus GObjects.
    if !unsafe { engine.is_a(door, door_cls) } {
        return;
    }
    match action {
        DoorRemoteAction::Unlock => {
            if let Ok(mut unlock) = engine.frame(&LOCKABLE_UNLOCK_FN)
                && unlock.set_bool("OpenLockable", true).is_ok()
                && unlock.set_bool("ThrowLock", true).is_ok()
                && unlock.set_bool("PlaySoundsAndEffects", true).is_ok()
            {
                // SAFETY: game thread; `door` erbt von `Phoenix.Lockable`.
                unsafe { engine.invoke(door, &mut unlock) };
            }
            if let Ok(mut set) = engine.frame(&phoenix::door::functions::SET_STATE)
                && set.set::<u8>("DoorState", EDoorState::Open.0).is_ok()
                && set.set_bool("LockVisible", false).is_ok()
                && set.set_bool("PlaySoundsAndEffects", true).is_ok()
            {
                // SAFETY: game thread; `door` ist ein lebendes `ADoor`.
                unsafe { engine.invoke(door, &mut set) };
            }
            info!("Alohomora-/Türschloss von Mitspieler geöffnet");
        }
        DoorRemoteAction::Open => {
            if read_door_locked(door)
                && let Ok(mut unlock) = engine.frame(&LOCKABLE_UNLOCK_FN)
                && unlock.set_bool("OpenLockable", false).is_ok()
                && unlock.set_bool("ThrowLock", false).is_ok()
                && unlock.set_bool("PlaySoundsAndEffects", false).is_ok()
            {
                // SAFETY: game thread; `door` lebt.
                unsafe { engine.invoke(door, &mut unlock) };
            }
            if let Ok(mut open) = engine.frame(&phoenix::door::functions::OPEN_DOOR)
                && open.set_bool("KeepOpen", false).is_ok()
                && open.set::<f32>("InSecondsToDelayClosing", 5.0).is_ok()
                && open.set_bool("bPushedOpen", true).is_ok()
                && open.set::<u8>("Direction", 0).is_ok()
                && open.set_bool("AllowStreamingDoorsToKeepOpen", false).is_ok()
            {
                // SAFETY: game thread; `door` ist ein lebendes `ADoor`.
                unsafe { engine.invoke(door, &mut open) };
            } else if let Ok(mut set) = engine.frame(&phoenix::door::functions::SET_STATE)
                && set.set::<u8>("DoorState", EDoorState::Open.0).is_ok()
                && set.set_bool("LockVisible", false).is_ok()
                && set.set_bool("PlaySoundsAndEffects", true).is_ok()
            {
                // SAFETY: game thread; `door` lebt.
                unsafe { engine.invoke(door, &mut set) };
            }
        }
        DoorRemoteAction::Close => {
            if let Ok(mut close) = engine.frame(&phoenix::door::functions::CLOSE_DOOR)
                && close.set_bool("ForceClose", false).is_ok()
            {
                // SAFETY: game thread; `door` ist ein lebendes `ADoor`.
                unsafe { engine.invoke(door, &mut close) };
            }
        }
    }
}
