//! Synchronisation interaktiver Welt- & Rätsel-`ASceneRigActor`s im Vanilla-Story-Koop (Stufe 3).
//!
//! Während echte Dialog-/Story-Cutscenes (`ABiped_Player::InCinematic == true`) lokal ungestört
//! mit ausgeblendeten Remote-Puppets ablaufen, steuert *Hogwarts Legacy* viele physische
//! Welt-Animationen (z. B. sich aufbauende Prüfungs-Brücken, rotierende Treppen, Statuen,
//! Torbögen) über `ASceneRigActor::Play` / `PlayImmediate` **ohne** `InCinematic`.
//! Dieses Modul spiegelt solche Nicht-Ambient-Welt-Sequenzen mit RAII-Loop-Schutz im 55-m-Umkreis.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use arcantia_protocol::{SCENERIG_NAME_MAX, SceneRigEvent, Vec3};
use arcantia_sdk::types::FVector;
use arcantia_sdk::ue::{FName, UObjectBase};
use arcantia_sdk::{FunctionRef, engine, phoenix};
use tracing::debug;

use super::calls;
use crate::ue::memory::read_checked;
use crate::ue::{Engine, ObjectPtr, RF_ARCHETYPE_OBJECT, hooks};

const SCENERIG_ACTOR_CLASS: &str = "SceneRig.SceneRigActor";
const QUEUE_MAX: usize = 32;
const MAX_PER_SEC: u32 = 6;
const DEDUP_WINDOW: Duration = Duration::from_millis(1500);
const SEARCH_RADIUS_CM: f32 = 5_500.0;

pub(super) const SCENERIG_ACTOR_PLAY: FunctionRef = FunctionRef {
    full_name: "Function SceneRig.SceneRigActor.Play",
    owner: SCENERIG_ACTOR_CLASS,
    name: "Play",
    signature: "struct USceneRigPlayer* Play(enum class ETimeRigInitializingBehavior InitializingBehaviorType)",
    flags: "Final|Native|Public|BlueprintCallable",
};

pub(super) const SCENERIG_ACTOR_PLAY_IMMEDIATE: FunctionRef = FunctionRef {
    full_name: "Function SceneRig.SceneRigActor.PlayImmediate",
    owner: SCENERIG_ACTOR_CLASS,
    name: "PlayImmediate",
    signature: "struct USceneRigPlayer* PlayImmediate()",
    flags: "Final|Native|Public|BlueprintCallable",
};

const SCENERIG_ACTOR_IS_PLAYING: FunctionRef = FunctionRef {
    full_name: "Function SceneRig.SceneRigActor.IsPlaying",
    owner: SCENERIG_ACTOR_CLASS,
    name: "IsPlaying",
    signature: "bool IsPlaying()",
    flags: "Final|Native|Public|BlueprintCallable|BlueprintPure|Const",
};

const SCENERIG_ACTOR_PLAYING_ON_REPEAT: FunctionRef = FunctionRef {
    full_name: "Function SceneRig.SceneRigActor.PlayingOnRepeat",
    owner: SCENERIG_ACTOR_CLASS,
    name: "PlayingOnRepeat",
    signature: "bool PlayingOnRepeat()",
    flags: "Final|Native|Public|BlueprintCallable|BlueprintPure|Const",
};

#[derive(Debug, Clone, Copy)]
struct RawSceneRig {
    actor_ptr: ObjectPtr,
    actor_fname: FName,
    class_fname: FName,
    position: Option<Vec3>,
    immediate: bool,
}

/// Außerhalb der Game-Thread voraufgelöstes Ziel für [`trigger_prepared_events_now`].
#[derive(Debug, Clone)]
pub(super) struct PreparedSceneRig {
    pub event: SceneRigEvent,
    pub target: (ObjectPtr, (u32, u32)),
    pub sr_class: ObjectPtr,
}

#[derive(Debug, Default)]
struct OutboundGate {
    window_start: Option<Instant>,
    count_in_window: u32,
    recent: HashMap<String, Instant>,
}

static ENABLED: AtomicBool = AtomicBool::new(false);
static APPLYING_REMOTE: AtomicBool = AtomicBool::new(false);
static PLAY_CALLS: AtomicU64 = AtomicU64::new(0);
static PLAY_IMMEDIATE_CALLS: AtomicU64 = AtomicU64::new(0);
static QUEUE: Mutex<Vec<RawSceneRig>> = Mutex::new(Vec::new());
static GATE: OnceLock<Mutex<OutboundGate>> = OnceLock::new();

fn gate() -> &'static Mutex<OutboundGate> {
    GATE.get_or_init(|| Mutex::new(OutboundGate::default()))
}

struct RemoteSceneRigGuard;

impl RemoteSceneRigGuard {
    fn enter() -> Self {
        APPLYING_REMOTE.store(true, Ordering::Release);
        Self
    }
}

impl Drop for RemoteSceneRigGuard {
    fn drop(&mut self) {
        APPLYING_REMOTE.store(false, Ordering::Release);
    }
}

pub(super) fn set_enabled(enabled: bool) {
    let prev = ENABLED.swap(enabled, Ordering::AcqRel);
    if prev && !enabled {
        clear();
    }
}

pub(super) fn clear() {
    if let Ok(mut q) = QUEUE.lock() {
        q.clear();
    }
    if let Ok(mut g) = gate().lock() {
        g.recent.clear();
        g.count_in_window = 0;
        g.window_start = None;
    }
}

pub(super) fn install(engine: &Engine) -> Result<()> {
    let f_play = engine
        .frame(&SCENERIG_ACTOR_PLAY)
        .context("SceneRigActor.Play")?;
    engine.ensure_actor_hook();
    hooks::watch(f_play.function, on_scenerig_play, hooks::Phase::Pre)
        .context("watch SceneRigActor.Play")?;

    if let Ok(f_imm) = engine.frame(&SCENERIG_ACTOR_PLAY_IMMEDIATE) {
        let _ = hooks::watch(
            f_imm.function,
            on_scenerig_play_immediate,
            hooks::Phase::Pre,
        );
    }
    Ok(())
}

#[inline(never)]
fn on_scenerig_play(this: usize, _params: usize) {
    PLAY_CALLS.fetch_add(1, Ordering::Relaxed);
    record_scenerig_play(this, false);
}

#[inline(never)]
fn on_scenerig_play_immediate(this: usize, _params: usize) {
    PLAY_IMMEDIATE_CALLS.fetch_add(1, Ordering::Relaxed);
    record_scenerig_play(this, true);
}

#[inline(never)]
fn record_scenerig_play(this: usize, immediate: bool) {
    if this == 0
        || !ENABLED.load(Ordering::Relaxed)
        || APPLYING_REMOTE.load(Ordering::Acquire)
        || calls::in_fast_travel_window()
    {
        return;
    }
    let Some(hdr) = read_checked::<UObjectBase>(this) else {
        return;
    };
    let Some(cls_hdr) = read_checked::<UObjectBase>(hdr.class_private as usize) else {
        return;
    };
    let position = actor_world_pos(this);
    if let Ok(mut q) = QUEUE.try_lock()
        && q.len() < QUEUE_MAX
    {
        q.push(RawSceneRig {
            actor_ptr: this,
            actor_fname: hdr.name_private,
            class_fname: cls_hdr.name_private,
            position,
            immediate,
        });
    }
}

fn actor_world_pos(actor: ObjectPtr) -> Option<Vec3> {
    if actor == 0 {
        return None;
    }
    let root: usize = read_checked(actor + engine::actor::offsets::ROOT_COMPONENT)?;
    if root == 0 {
        return None;
    }
    let loc: FVector = read_checked(root + engine::scene_component::offsets::RELATIVE_LOCATION)?;
    let pos = Vec3::new(loc.x, loc.y, loc.z);
    (pos.is_finite() && (pos.x != 0.0 || pos.y != 0.0 || pos.z != 0.0)).then_some(pos)
}

fn is_ambient_or_dialogue_scenerig(name: &str) -> bool {
    if name.is_empty() || name.len() > SCENERIG_NAME_MAX {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    const IGNORE: &[&str] = &[
        "ambient",
        "vignette",
        "crowd",
        "student",
        "villager",
        "seatfiller",
        "hobo",
        "owl",
        "cat",
        "peeves",
        "ghost",
        "portrait",
        "fasttravel",
        "floo",
        "conversation",
        "vendor",
        "companionidle",
        "wildlife",
    ];
    IGNORE.iter().any(|p| lower.contains(p))
}

pub(super) fn drain_events(engine: &Engine, local_player: Option<ObjectPtr>) -> Vec<SceneRigEvent> {
    let raw = QUEUE
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default();
    if raw.is_empty() {
        return Vec::new();
    }
    // Wenn der lokale Spieler gerade selbst in einer Vollbild-Cutscene ist, keine Rigs als
    // Welt-Objekte spiegeln (vermeidet Konflikte mit versteckten Story-NPCs beim Mitspieler).
    if let Some(lp) = local_player
        && read_checked::<u8>(lp + phoenix::biped_player::offsets::IN_CINEMATIC).unwrap_or(0) != 0
    {
        return Vec::new();
    }

    let now = Instant::now();
    let Ok(mut gate) = gate().lock() else {
        return Vec::new();
    };
    if gate
        .window_start
        .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(1))
    {
        gate.window_start = Some(now);
        gate.count_in_window = 0;
    }
    if gate.recent.len() >= 128 {
        gate.recent
            .retain(|_, ts| now.saturating_duration_since(*ts) < DEDUP_WINDOW * 2);
    }

    let mut out = Vec::new();
    for item in raw {
        if gate.count_in_window >= MAX_PER_SEC {
            break;
        }
        let _ = item.actor_ptr;
        let Some(actor_name) = engine.names.resolve_checked(item.actor_fname) else {
            continue;
        };
        let Some(class_name) = engine.names.resolve_checked(item.class_fname) else {
            continue;
        };
        if is_ambient_or_dialogue_scenerig(&actor_name)
            || is_ambient_or_dialogue_scenerig(&class_name)
        {
            continue;
        }
        let key = format!("{class_name}|{actor_name}");
        if let Some(&prev) = gate.recent.get(&key)
            && now.saturating_duration_since(prev) < DEDUP_WINDOW
        {
            continue;
        }
        gate.recent.insert(key, now);
        gate.count_in_window += 1;
        debug!(
            actor = %actor_name,
            class = %class_name,
            immediate = item.immediate,
            "lokales Welt-SceneRig für Koop-Sync erfasst"
        );
        let ev = SceneRigEvent {
            actor_name,
            class_name,
            position: item.position,
        };
        if arcantia_protocol::validate::scenerig_event(&ev).is_ok() {
            out.push(ev);
        }
    }
    out
}

/// Löst die Ziel-`ASceneRigActor`s für eingehende [`SceneRigEvent`]s **außerhalb** der Game-Thread
/// zu verifizierten `(ObjectPtr, (u32, u32))`-Paaren auf (0 `GObjects`-Scans auf der Game-Thread!).
pub(super) fn prepare_remote_events(
    engine: &Engine,
    local_player: ObjectPtr,
    events: &[SceneRigEvent],
) -> Vec<PreparedSceneRig> {
    if events.is_empty() || calls::in_fast_travel_window() || !engine.is_live(local_player) {
        return Vec::new();
    }
    if read_checked::<u8>(local_player + phoenix::biped_player::offsets::IN_CINEMATIC).unwrap_or(0)
        != 0
    {
        return Vec::new();
    }
    let Some(sr_class) = engine.find_class(SCENERIG_ACTOR_CLASS) else {
        return Vec::new();
    };
    let candidates = engine.instances_of(sr_class);
    if candidates.is_empty() {
        return Vec::new();
    }
    let local_pos = actor_world_pos(local_player);
    let mut out = Vec::with_capacity(events.len());

    for ev in events {
        let origin = ev.position.or(local_pos);
        let mut best: Option<(f32, ObjectPtr, (u32, u32))> = None;

        for &actor in &candidates {
            if !engine.is_live(actor) {
                continue;
            }
            // SAFETY: geprüfte Header-Lesung via `read_checked`.
            let Some(hdr) = (unsafe { engine.header(actor) }) else {
                continue;
            };
            if hdr.object_flags & RF_ARCHETYPE_OBJECT != 0 {
                continue;
            }
            let Some(a_name) = engine.names.resolve_checked(hdr.name_private) else {
                continue;
            };
            let exact_name = a_name == ev.actor_name;
            let same_class = read_checked::<UObjectBase>(hdr.class_private as usize)
                .and_then(|c| engine.names.resolve_checked(c.name_private))
                .is_some_and(|cn| cn == ev.class_name);
            if !exact_name && !same_class {
                continue;
            }
            let dist = match (origin, actor_world_pos(actor)) {
                (Some(o), Some(p)) => {
                    let d = o.distance(p);
                    if !d.is_finite() || d > SEARCH_RADIUS_CM {
                        continue;
                    }
                    d
                }
                _ if exact_name => 0.0,
                _ => continue,
            };
            let score = if exact_name { dist } else { dist + 500.0 };
            if best.is_none_or(|(b_score, _, _)| score < b_score) {
                best = Some((
                    score,
                    actor,
                    (hdr.name_private.comparison_index, hdr.name_private.number),
                ));
            }
        }

        if let Some((_, target_ptr, target_fname)) = best {
            out.push(PreparedSceneRig {
                event: ev.clone(),
                target: (target_ptr, target_fname),
                sr_class,
            });
        }
    }
    out
}

/// Startet vorab aufgelöste Welt-`ASceneRigActor`s auf der Game-Thread mit reiner O(1)-Validierung
/// (`is_live` + `object_name` + `is_a`), ohne `GObjects`-Suche.
pub(super) fn trigger_prepared_events_now(
    engine: &Engine,
    local_player: ObjectPtr,
    prepared: &[PreparedSceneRig],
) {
    if prepared.is_empty() || calls::in_fast_travel_window() || !engine.is_live(local_player) {
        return;
    }
    // Während der lokale Spieler selbst eine Cutscene schaut, keine fremden SceneRigs einmischen.
    if read_checked::<u8>(local_player + phoenix::biped_player::offsets::IN_CINEMATIC).unwrap_or(0)
        != 0
    {
        return;
    }
    let (Ok(mut f_playing), Ok(mut f_repeat), Ok(mut f_play_imm)) = (
        engine.frame(&SCENERIG_ACTOR_IS_PLAYING),
        engine.frame(&SCENERIG_ACTOR_PLAYING_ON_REPEAT),
        engine.frame(&SCENERIG_ACTOR_PLAY_IMMEDIATE),
    ) else {
        return;
    };

    let _guard = RemoteSceneRigGuard::enter();

    for item in prepared {
        let (target, expected_name) = item.target;
        if !engine.is_live(target)
            || calls::object_name(target) != Some(expected_name)
            || !engine.is_live(item.sr_class)
            // SAFETY: `target` und `item.sr_class` sind geprüft lebendig.
            || !unsafe { engine.is_a(target, item.sr_class) }
        {
            continue;
        }
        f_playing.reset();
        f_repeat.reset();
        // SAFETY: Game-Thread, `target` ist verifizierter lebender `ASceneRigActor`.
        unsafe {
            engine.invoke(target, &mut f_playing);
            engine.invoke(target, &mut f_repeat);
        }
        let already_playing = f_playing.get_bool("ReturnValue").unwrap_or(false);
        let on_repeat = f_repeat.get_bool("ReturnValue").unwrap_or(false);
        if !already_playing && !on_repeat {
            f_play_imm.reset();
            // SAFETY: Game-Thread, `target` geprüft live, RemoteSceneRigGuard aktiv.
            unsafe { engine.invoke(target, &mut f_play_imm) };
            debug!(
                actor = %item.event.actor_name,
                class = %item.event.class_name,
                "Remote-Welt-SceneRig lokal gestartet"
            );
        }
    }
}
