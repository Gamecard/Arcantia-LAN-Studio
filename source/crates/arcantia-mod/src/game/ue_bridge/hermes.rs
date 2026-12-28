//! Synchronisation von `Hermes.HermesBPLibrary`-Rätsel- und Missions-Trigger-Events (v11).
//!
//! Viele Rätsel, Schalter, Depulso-Platten, Feuerschalen und Missions-Trigger in *Hogwarts Legacy*
//! kommunizieren über den internen Blueprint-Eventbus `Hermes.HermesBPLibrary`
//! (`HermesExecuteAllEvent`, `HermesExecuteOwnedEvent`, `HermesExecuteAllFString`,
//! `HermesExecuteOwnedFString`).
//!
//! Sicherheits- & Stabilitätsgarantien:
//! - Aktiv nur im [`arcantia_protocol::StoryMode::VanillaStory`] (`HERMES_CAPTURE_ENABLED`).
//! - Reiner Lese-Kopierer im `ProcessEvent`-Pre-Hook (keine Engine-Aufrufe im Hook!).
//! - Strikter RAII-Echo-Schutz (`APPLYING_REMOTE_HERMES` via [`RemoteHermesGuard`]), damit lokal
//!   nachgespielte Remote-Events niemals zurück ins Netzwerk gespiegelt werden.
//! - Hochfrequente UI-, HUD-, Audio-, Musik-, Kamera-, Animations- und Telemetrie-Events werden
//!   gefiltert; zusätzlich greifen Rate-Limit (max. 12 Events/s) und 750-ms-Deduplizierung.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use arcantia_protocol::{
    HERMES_EVENT_NAME_MAX, HERMES_EVENT_PARAM_MAX, HERMES_OWNED_CLASS_MAX, HermesEvent, Vec3,
};
use arcantia_sdk::types::FVector;
use arcantia_sdk::ue::{FName, UObjectBase};
use arcantia_sdk::{FunctionRef, engine};
use tracing::debug;

use super::calls;
use crate::ue::call::{RawArray, UeString, read_fstring};
use crate::ue::memory::read_checked;
use crate::ue::{Engine, ObjectPtr, RF_ARCHETYPE_OBJECT, hooks};

const HERMES_CLASS: &str = "Hermes.HermesBPLibrary";
const QUEUE_MAX: usize = 64;
const MAX_EVENTS_PER_SEC: u32 = 12;
const DEDUP_WINDOW: Duration = Duration::from_millis(750);
const OWNED_SEARCH_RADIUS_CM: f32 = 4_500.0;
const OWNED_MAX_TARGETS: usize = 6;

pub(super) const HERMES_EXEC_ALL_EVENT: FunctionRef = FunctionRef {
    full_name: "Function Hermes.HermesBPLibrary.HermesExecuteAllEvent",
    owner: HERMES_CLASS,
    name: "HermesExecuteAllEvent",
    signature: "void HermesExecuteAllEvent(struct FString Name, struct UObject* Caller)",
    flags: "Final|Native|Static|Public|BlueprintCallable",
};

pub(super) const HERMES_EXEC_OWNED_EVENT: FunctionRef = FunctionRef {
    full_name: "Function Hermes.HermesBPLibrary.HermesExecuteOwnedEvent",
    owner: HERMES_CLASS,
    name: "HermesExecuteOwnedEvent",
    signature: "void HermesExecuteOwnedEvent(struct FString Name, struct UObject* Owner, struct UObject* Caller)",
    flags: "Final|Native|Static|Public|BlueprintCallable",
};

pub(super) const HERMES_EXEC_ALL_FSTRING: FunctionRef = FunctionRef {
    full_name: "Function Hermes.HermesBPLibrary.HermesExecuteAllFString",
    owner: HERMES_CLASS,
    name: "HermesExecuteAllFString",
    signature: "void HermesExecuteAllFString(struct FString Name, struct UObject* Caller, struct FString String)",
    flags: "Final|Native|Static|Public|BlueprintCallable",
};

pub(super) const HERMES_EXEC_OWNED_FSTRING: FunctionRef = FunctionRef {
    full_name: "Function Hermes.HermesBPLibrary.HermesExecuteOwnedFString",
    owner: HERMES_CLASS,
    name: "HermesExecuteOwnedFString",
    signature: "void HermesExecuteOwnedFString(struct FString Name, struct UObject* Owner, struct UObject* Caller, struct FString String)",
    flags: "Final|Native|Static|Public|BlueprintCallable",
};

#[derive(Debug, Clone, Copy)]
struct Offsets {
    name: usize,
    owner: Option<usize>,
    caller: Option<usize>,
    param: Option<usize>,
}

#[derive(Debug, Clone)]
struct RawHermes {
    name: String,
    param: Option<String>,
    owner_class_fname: Option<FName>,
    position: Option<Vec3>,
}

#[derive(Debug, Default)]
struct OutboundGate {
    window_start: Option<Instant>,
    count_in_window: u32,
    recent: HashMap<String, Instant>,
}

static HERMES_CAPTURE_ENABLED: AtomicBool = AtomicBool::new(false);
static APPLYING_REMOTE_HERMES: AtomicBool = AtomicBool::new(false);

static OFF_ALL_EVENT: OnceLock<Offsets> = OnceLock::new();
static OFF_OWNED_EVENT: OnceLock<Offsets> = OnceLock::new();
static OFF_ALL_STR: OnceLock<Offsets> = OnceLock::new();
static OFF_OWNED_STR: OnceLock<Offsets> = OnceLock::new();

static QUEUE: Mutex<Vec<RawHermes>> = Mutex::new(Vec::new());
static GATE: OnceLock<Mutex<OutboundGate>> = OnceLock::new();

fn gate() -> &'static Mutex<OutboundGate> {
    GATE.get_or_init(|| Mutex::new(OutboundGate::default()))
}

struct RemoteHermesGuard;

impl RemoteHermesGuard {
    fn enter() -> Self {
        APPLYING_REMOTE_HERMES.store(true, Ordering::Release);
        Self
    }
}

impl Drop for RemoteHermesGuard {
    fn drop(&mut self) {
        APPLYING_REMOTE_HERMES.store(false, Ordering::Release);
    }
}

/// Schaltet die Aufzeichnung lokaler `Hermes`-Events um (nur im `VanillaStory`-Modus aktiv).
pub(super) fn set_enabled(enabled: bool) {
    let prev = HERMES_CAPTURE_ENABLED.swap(enabled, Ordering::AcqRel);
    if prev && !enabled {
        clear();
    }
}

/// Leert Warteschlange und Deduplizierungs-Fenster (z. B. beim Map-Wechsel).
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

/// Installiert die `ProcessEvent`-Observer für `Hermes.HermesBPLibrary`.
pub(super) fn install(engine: &Engine) -> Result<()> {
    let f_all = engine
        .frame(&HERMES_EXEC_ALL_EVENT)
        .context("HermesExecuteAllEvent")?;
    let _ = OFF_ALL_EVENT.set(Offsets {
        name: f_all.offset_of("Name")?,
        owner: None,
        caller: f_all.offset_of("Caller").ok(),
        param: None,
    });
    hooks::watch(f_all.function, on_all_event, hooks::Phase::Pre)
        .context("watch HermesExecuteAllEvent")?;

    let f_owned = engine
        .frame(&HERMES_EXEC_OWNED_EVENT)
        .context("HermesExecuteOwnedEvent")?;
    let _ = OFF_OWNED_EVENT.set(Offsets {
        name: f_owned.offset_of("Name")?,
        owner: Some(f_owned.offset_of("Owner")?),
        caller: f_owned.offset_of("Caller").ok(),
        param: None,
    });
    hooks::watch(f_owned.function, on_owned_event, hooks::Phase::Pre)
        .context("watch HermesExecuteOwnedEvent")?;

    if let Ok(f_all_s) = engine.frame(&HERMES_EXEC_ALL_FSTRING)
        && let (Ok(name), Ok(param)) = (f_all_s.offset_of("Name"), f_all_s.offset_of("String"))
    {
        let _ = OFF_ALL_STR.set(Offsets {
            name,
            owner: None,
            caller: f_all_s.offset_of("Caller").ok(),
            param: Some(param),
        });
        let _ = hooks::watch(f_all_s.function, on_all_fstring, hooks::Phase::Pre);
    }

    if let Ok(f_own_s) = engine.frame(&HERMES_EXEC_OWNED_FSTRING)
        && let (Ok(name), Ok(owner), Ok(param)) = (
            f_own_s.offset_of("Name"),
            f_own_s.offset_of("Owner"),
            f_own_s.offset_of("String"),
        )
    {
        let _ = OFF_OWNED_STR.set(Offsets {
            name,
            owner: Some(owner),
            caller: f_own_s.offset_of("Caller").ok(),
            param: Some(param),
        });
        let _ = hooks::watch(f_own_s.function, on_owned_fstring, hooks::Phase::Pre);
    }

    Ok(())
}

fn on_all_event(_this: usize, params: usize) {
    if let Some(off) = OFF_ALL_EVENT.get() {
        capture_raw(params, off);
    }
}

fn on_owned_event(_this: usize, params: usize) {
    if let Some(off) = OFF_OWNED_EVENT.get() {
        capture_raw(params, off);
    }
}

fn on_all_fstring(_this: usize, params: usize) {
    if let Some(off) = OFF_ALL_STR.get() {
        capture_raw(params, off);
    }
}

fn on_owned_fstring(_this: usize, params: usize) {
    if let Some(off) = OFF_OWNED_STR.get() {
        capture_raw(params, off);
    }
}

fn capture_raw(params: usize, off: &Offsets) {
    if params == 0
        || !HERMES_CAPTURE_ENABLED.load(Ordering::Relaxed)
        || APPLYING_REMOTE_HERMES.load(Ordering::Acquire)
        || calls::in_fast_travel_window()
    {
        return;
    }
    let Some(name_arr) = read_checked::<RawArray>(params + off.name) else {
        return;
    };
    let name = read_fstring(name_arr);
    let trimmed = name.trim();
    if should_ignore_hermes_name(trimmed) {
        return;
    }

    let param = off
        .param
        .and_then(|p_off| read_checked::<RawArray>(params + p_off))
        .map(read_fstring)
        .filter(|s| s.len() <= HERMES_EVENT_PARAM_MAX && !s.chars().any(char::is_control));

    let owner_ptr = off
        .owner
        .and_then(|o_off| read_checked::<usize>(params + o_off))
        .unwrap_or(0);
    let caller_ptr = off
        .caller
        .and_then(|c_off| read_checked::<usize>(params + c_off))
        .unwrap_or(0);

    let owner_class_fname = if owner_ptr != 0 {
        read_checked::<UObjectBase>(owner_ptr)
            .and_then(|hdr| read_checked::<UObjectBase>(hdr.class_private as usize))
            .map(|cls_hdr| cls_hdr.name_private)
    } else {
        None
    };

    let position = actor_world_pos(owner_ptr).or_else(|| actor_world_pos(caller_ptr));

    if let Ok(mut q) = QUEUE.try_lock()
        && q.len() < QUEUE_MAX
    {
        q.push(RawHermes {
            name: trimmed.to_owned(),
            param,
            owner_class_fname,
            position,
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

/// Filtert hochfrequente oder rein lokale UI-/HUD-/Audio-/Animations-/Kamera-Events heraus,
/// damit ausschließlich echte Welt-, Rätsel-, Tür-, Schalter- und Missions-Events über das
/// Netzwerk laufen.
pub(crate) fn should_ignore_hermes_name(name: &str) -> bool {
    if name.is_empty()
        || name.len() > HERMES_EVENT_NAME_MAX
        || name.trim() != name
        || name.chars().any(char::is_control)
        || !name.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':' | b'/' | b' ')
        })
    {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    const NOISE_PATTERNS: &[&str] = &[
        "hud",
        "ui_",
        "_ui",
        "widget",
        "menu",
        "reticle",
        "crosshair",
        "minimap",
        "compass",
        "tooltip",
        "tutorial",
        "notification",
        "ticker",
        "subtitle",
        "audio",
        "music",
        "wwise",
        "ak_",
        "sfx",
        "vo_",
        "_vo",
        "dialogueline",
        "camera",
        "cam_",
        "fov",
        "footstep",
        "foliage",
        "cloth",
        "blink",
        "facial",
        "lipsync",
        "animnotify",
        "tick",
        "frame",
        "telemetry",
        "analytics",
        "autosave",
        "savegame",
        "loadingscreen",
        " broomhud",
        "broomboost",
        "healthbar",
        "cooldown",
        "targetlock",
    ];
    NOISE_PATTERNS.iter().any(|pat| lower.contains(pat))
}

/// Entnimmt die seit dem letzten Tick aufgezeichneten `Hermes`-Events inkl. Deduplizierung.
pub(super) fn drain_events(engine: &Engine) -> Vec<HermesEvent> {
    let raw = QUEUE
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default();
    if raw.is_empty() {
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
    if gate.recent.len() >= 256 {
        gate.recent
            .retain(|_, ts| now.saturating_duration_since(*ts) < DEDUP_WINDOW * 2);
    }

    let mut out = Vec::new();
    for item in raw {
        if gate.count_in_window >= MAX_EVENTS_PER_SEC {
            break;
        }
        let owned_class = item
            .owner_class_fname
            .and_then(|f| engine.names.resolve_checked(f))
            .filter(|s| {
                !s.is_empty()
                    && s != "None"
                    && s.len() <= HERMES_OWNED_CLASS_MAX
                    && s.bytes().all(|b| {
                        b.is_ascii_alphanumeric()
                            || matches!(b, b'_' | b'-' | b'.' | b':' | b'/' | b' ')
                    })
            });
        let key = format!(
            "{}|{}|{}",
            item.name,
            item.param.as_deref().unwrap_or(""),
            owned_class.as_deref().unwrap_or("")
        );
        if let Some(&prev) = gate.recent.get(&key)
            && now.saturating_duration_since(prev) < DEDUP_WINDOW
        {
            continue;
        }
        gate.recent.insert(key, now);
        gate.count_in_window += 1;

        let ev = HermesEvent {
            name: item.name,
            param: item.param,
            owned_class,
            position: item.position,
        };
        if arcantia_protocol::validate::hermes_event(&ev).is_ok() {
            out.push(ev);
        }
    }
    out
}

/// Spielt vom Server empfangene [`HermesEvent`]s auf der Game-Thread mit aktivem Echo-Schutz ab.
pub(super) fn trigger_events_now(
    engine: &Engine,
    local_player: ObjectPtr,
    events: &[HermesEvent],
) {
    if events.is_empty() || calls::in_fast_travel_window() || !engine.is_live(local_player) {
        return;
    }
    let Ok(hermes_cdo) = calls::cdo(engine, HERMES_CLASS) else {
        return;
    };
    let _guard = RemoteHermesGuard::enter();

    for ev in events {
        let name_ue = UeString::new(&ev.name);
        let param_ue = ev.param.as_deref().map(UeString::new);

        // 1. Falls das Event auf einem konkreten Welt-Objekt (`owned_class`) ausgelöst wurde,
        //    alle passenden nahen Instanzen im 45-m-Radius ebenfalls gezielt ansteuern.
        if let Some(ref cls_name) = ev.owned_class {
            let origin = ev.position.or_else(|| actor_world_pos(local_player));
            let targets = find_nearby_owned_targets(engine, cls_name, origin);
            for target in targets {
                if let Some(ref p_ue) = param_ue {
                    if let Ok(mut f) = engine.frame(&HERMES_EXEC_OWNED_FSTRING)
                        && f.set("Name", name_ue.as_fstring()).is_ok()
                        && f.set("Owner", target).is_ok()
                        && f.set("Caller", local_player).is_ok()
                        && f.set("String", p_ue.as_fstring()).is_ok()
                    {
                        // SAFETY: Game-Thread, CDO & Ziel-Actor geprüft live, RemoteHermesGuard aktiv.
                        unsafe { engine.invoke(hermes_cdo, &mut f) };
                    }
                } else if let Ok(mut f) = engine.frame(&HERMES_EXEC_OWNED_EVENT)
                    && f.set("Name", name_ue.as_fstring()).is_ok()
                    && f.set("Owner", target).is_ok()
                    && f.set("Caller", local_player).is_ok()
                {
                    // SAFETY: Game-Thread, CDO & Ziel-Actor geprüft live, RemoteHermesGuard aktiv.
                    unsafe { engine.invoke(hermes_cdo, &mut f) };
                }
            }
        }

        // 2. Globale Listener (`HermesExecuteAll*`) benachrichtigen.
        if let Some(ref p_ue) = param_ue {
            if let Ok(mut f) = engine.frame(&HERMES_EXEC_ALL_FSTRING)
                && f.set("Name", name_ue.as_fstring()).is_ok()
                && f.set("Caller", local_player).is_ok()
                && f.set("String", p_ue.as_fstring()).is_ok()
            {
                // SAFETY: Game-Thread, statische Methode auf CDO, RemoteHermesGuard aktiv.
                unsafe { engine.invoke(hermes_cdo, &mut f) };
            }
        } else if let Ok(mut f) = engine.frame(&HERMES_EXEC_ALL_EVENT)
            && f.set("Name", name_ue.as_fstring()).is_ok()
            && f.set("Caller", local_player).is_ok()
        {
            // SAFETY: Game-Thread, statische Methode auf CDO, RemoteHermesGuard aktiv.
            unsafe { engine.invoke(hermes_cdo, &mut f) };
        }

        debug!(
            name = %ev.name,
            param = ?ev.param,
            owned_class = ?ev.owned_class,
            "Remote-Hermes-Event lokal ausgelöst"
        );
    }
}

fn find_nearby_owned_targets(
    engine: &Engine,
    class_short: &str,
    origin: Option<Vec3>,
) -> Vec<ObjectPtr> {
    let Some(actor_class) = engine.find_class(engine::actor::FULL_NAME) else {
        return Vec::new();
    };
    let mut matches: Vec<(f32, ObjectPtr)> = Vec::new();
    for actor in engine.instances_of(actor_class) {
        if !engine.is_live(actor) {
            continue;
        }
        // SAFETY: geprüfte Header-Lesung.
        let Some(hdr) = (unsafe { engine.header(actor) }) else {
            continue;
        };
        if hdr.object_flags & RF_ARCHETYPE_OBJECT != 0 {
            continue;
        }
        let Some(cls_hdr) = read_checked::<UObjectBase>(hdr.class_private as usize) else {
            continue;
        };
        let Some(name) = engine.names.resolve_checked(cls_hdr.name_private) else {
            continue;
        };
        if name != class_short {
            continue;
        }
        let dist = match (origin, actor_world_pos(actor)) {
            (Some(o), Some(p)) => {
                let d = o.distance(p);
                if !d.is_finite() || d > OWNED_SEARCH_RADIUS_CM {
                    continue;
                }
                d
            }
            _ => 0.0,
        };
        matches.push((dist, actor));
    }
    matches.sort_by(|a, b| a.0.total_cmp(&b.0));
    matches
        .into_iter()
        .take(OWNED_MAX_TARGETS)
        .map(|(_, a)| a)
        .collect()
}
