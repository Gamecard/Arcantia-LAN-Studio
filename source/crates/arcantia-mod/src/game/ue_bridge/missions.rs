//! Vanilla-Story-Koop: `UMissionManager`- & `UMissionBPLibrary`-Synchronisation (Protokoll v10).
//!
//! Synchronisiert im Modus [`StoryMode::VanillaStory`] den echten Hogwarts-Legacy-Missionsstand
//! zwischen dem aktiven Gruppenleiter und allen Mitspielern:
//!
//! - **Gruppenleiter (`poll_leader_now`):** Liest gedrosselt (alle 1,2 s, `< 0,3 ms`, ohne
//!   `GObjects`-Scans) über `MissionManager.GetMissionLogDataBP`, `GetMissionStatusBP` und
//!   `GetMissionStepBP` die aktiven/abgeschlossenen Missionen, Teilaufgaben, Voraussetzungs-Locks
//!   (`PrereqLockID1`/`PrereqLockID2`) und Fokus-Mission aus und erzeugt nur bei echten Änderungen
//!   ein [`StoryDelta`].
//! - **Mitspieler (`apply_pending_now`):** Öffnet empfangene Story-Locks (`LockManagerInterface.Unlock`)
//!   und setzt Story-Stats (`StatsManager.AddNewStat`/`SetStat`) — wodurch `MissionManager::HandleStatChanged`
//!   neue Missionen ohne das in der Shipping-EXE ausgestrippte `PlayMissionDevOnlyBP` regulär
//!   aktiviert —, zieht Teilaufgaben über `UpdateBlueprintTaskProgressBP`, `CompleteMissionTask`
//!   und `CompleteBlueprintConditionBP` nach und setzt denselben goldenen Wegweiser (`TrackMission`
//!   + `SetMissionLogFocusMissionBP`).

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use anyhow::Result;
use arcantia_protocol::{
    MissionEntry, STORY_LOCKS_DELTA_MAX, STORY_MISSION_ID_MAX, STORY_MISSIONS_MAX,
    STORY_STATS_DELTA_MAX, STORY_STEP_NAME_MAX, STORY_TASKS_PER_MISSION_MAX, STORY_TEXT_MAX,
    StatEntry, StoryDelta, StoryMode,
};
use arcantia_sdk::ue::FName;
use arcantia_sdk::{FunctionRef, phoenix};
use tracing::{debug, info};

use super::calls::{
    cdo, in_fast_travel_window, is_character_loading_now, is_fast_traveling_now,
};
use crate::sync::story::{
    advance_completed_steps, is_blueprint_step_nickname, next_task_progress_increment,
};
use crate::ue::call::{CallFrame, RawArray, UeString, read_fstring};
use crate::ue::memory::read_checked;
use crate::ue::{Engine, ObjectPtr};

const MISSION_MANAGER_CLASS: &str = "Phoenix.MissionManager";
const MISSION_BP_LIBRARY_CLASS: &str = "Phoenix.MissionBPLibrary";
const STATS_MANAGER_CLASS: &str = "Phoenix.StatsManager";

/// Im Shipping-Binary (`1.0.2206568`, Destruktor @ `0x1436fb200`) verifizierte Größe von `FMissionLogData`.
const FMISSION_LOG_DATA_STRIDE: usize = 0xa8;
const OFF_MISSION_ID: usize = 0x00; // FName (8 B)
const OFF_PREREQ_LOCK_1: usize = 0x10; // FString (16 B)
const OFF_PREREQ_LOCK_2: usize = 0x20; // FString (16 B)
const OFF_MISSION_TITLE: usize = 0x30; // FString (16 B)
const OFF_STEP_JOURNAL: usize = 0x50; // FString (16 B)
const OFF_TASK_STATES: usize = 0x60; // TArray<FTaskData> (16 B)
const OFF_IS_COMPLETE: usize = 0x96; // bool (1 B)
const OFF_PROGRESS_LOCK_REWARDS: usize = 0x98; // TArray<FProgressLockRewardEntry> (16 B)

/// Im Shipping-Binary (`0x1436fb29d: addq $0x20, %rbx`) verifizierte Größe von `FTaskData`.
const FTASK_DATA_STRIDE: usize = 0x20;
const OFF_TASK_IS_COMPLETE: usize = 0x10; // bool (1 B)
const OFF_TASK_RUNTIME_VAL1: usize = 0x14; // i32 (4 B)
const OFF_TASK_RUNTIME_VAL2: usize = 0x18; // i32 (4 B)

/// Poll-Intervall auf dem Gruppenleiter.
const LEADER_POLL_INTERVAL: Duration = Duration::from_millis(1200);
/// Mindest-Ruhezeit nach Welteintritt, bevor Deltas gelesen oder angewendet werden.
const WORLD_SETTLE_DELAY: Duration = Duration::from_millis(1500);

const FN_GET_MISSION_LOG_DATA_BP: FunctionRef = FunctionRef {
    full_name: "Function Phoenix.MissionManager.GetMissionLogDataBP",
    owner: MISSION_MANAGER_CLASS,
    name: "GetMissionLogDataBP",
    signature: "TArray<FMissionLogData> GetMissionLogDataBP(int32_t& OutTrackedMissionIndex)",
    flags: "Final|Native|Static|Public|HasOutParms|BlueprintCallable",
};

const FN_GET_MISSION_STATUS_BP: FunctionRef = FunctionRef {
    full_name: "Function Phoenix.MissionManager.GetMissionStatusBP",
    owner: MISSION_MANAGER_CLASS,
    name: "GetMissionStatusBP",
    signature: "enum class MissionStatus GetMissionStatusBP(struct FName MissionID)",
    flags: "Final|Native|Static|Public|BlueprintCallable",
};

const FN_GET_MISSION_STEP_BP: FunctionRef = FunctionRef {
    full_name: "Function Phoenix.MissionManager.GetMissionStepBP",
    owner: MISSION_MANAGER_CLASS,
    name: "GetMissionStepBP",
    signature: "struct FString GetMissionStepBP(struct FName MissionID)",
    flags: "Final|Native|Static|Public|BlueprintCallable",
};

const FN_SET_FOCUS_MISSION_BP: FunctionRef = FunctionRef {
    full_name: "Function Phoenix.MissionManager.SetMissionLogFocusMissionBP",
    owner: MISSION_MANAGER_CLASS,
    name: "SetMissionLogFocusMissionBP",
    signature: "void SetMissionLogFocusMissionBP(struct FName MissionID)",
    flags: "Final|Native|Static|Public|BlueprintCallable",
};

const FN_UPDATE_TASK_PROGRESS_BP: FunctionRef = FunctionRef {
    full_name: "Function Phoenix.MissionManager.UpdateBlueprintTaskProgressBP",
    owner: MISSION_MANAGER_CLASS,
    name: "UpdateBlueprintTaskProgressBP",
    signature: "void UpdateBlueprintTaskProgressBP(struct FName MissionID, struct FString missionStepNickname, int32_t ProgressIncrement, int32_t ProgressGoal)",
    flags: "Final|Native|Static|Public|BlueprintCallable",
};

const FN_COMPLETE_BP_CONDITION: FunctionRef = FunctionRef {
    full_name: "Function Phoenix.MissionManager.CompleteBlueprintConditionBP",
    owner: MISSION_MANAGER_CLASS,
    name: "CompleteBlueprintConditionBP",
    signature: "void CompleteBlueprintConditionBP(struct FName MissionID, struct FString missionStepNickname)",
    flags: "Final|Native|Static|Public|BlueprintCallable",
};

const FN_REQUEST_MISSION_UPDATE_BP: FunctionRef = FunctionRef {
    full_name: "Function Phoenix.MissionManager.RequestMissionUpdateBP",
    owner: MISSION_MANAGER_CLASS,
    name: "RequestMissionUpdateBP",
    signature: "void RequestMissionUpdateBP(struct FName MissionID)",
    flags: "Final|Native|Static|Public|BlueprintCallable",
};

const FN_TRACK_MISSION: FunctionRef = FunctionRef {
    full_name: "Function Phoenix.MissionBPLibrary.TrackMission",
    owner: MISSION_BP_LIBRARY_CLASS,
    name: "TrackMission",
    signature: "void TrackMission(struct FMissionID MissionID)",
    flags: "Final|Native|Static|Public|BlueprintCallable",
};

const FN_COMPLETE_MISSION_TASK: FunctionRef = FunctionRef {
    full_name: "Function Phoenix.MissionBPLibrary.CompleteMissionTask",
    owner: MISSION_BP_LIBRARY_CLASS,
    name: "CompleteMissionTask",
    signature: "void CompleteMissionTask(struct FMissionID MissionID, struct FString StepName)",
    flags: "Final|Native|Static|Public|BlueprintCallable",
};

const FN_LOCK_IS_UNLOCKED: FunctionRef = FunctionRef {
    full_name: "Function Phoenix.LockManagerInterface.IsUnlocked",
    owner: "Phoenix.LockManagerInterface",
    name: "IsUnlocked",
    signature: "bool IsUnlocked(struct FName LockId)",
    flags: "Final|Native|Static|Public|BlueprintCallable",
};

const FN_STATS_ADD_NEW: FunctionRef = FunctionRef {
    full_name: "Function Phoenix.StatsManager.AddNewStat",
    owner: STATS_MANAGER_CLASS,
    name: "AddNewStat",
    signature: "void AddNewStat(struct FName StatID, int32_t Value)",
    flags: "Final|Native|Static|Public|BlueprintCallable",
};

const FN_STATS_SET: FunctionRef = FunctionRef {
    full_name: "Function Phoenix.StatsManager.SetStat",
    owner: STATS_MANAGER_CLASS,
    name: "SetStat",
    signature: "void SetStat(struct FName Key, int32_t Value)",
    flags: "Final|Native|Static|Public|BlueprintCallable",
};

const FN_STATS_READ: FunctionRef = FunctionRef {
    full_name: "Function Phoenix.StatsManager.ReadStat",
    owner: STATS_MANAGER_CLASS,
    name: "ReadStat",
    signature: "int32_t ReadStat(struct FName Key)",
    flags: "Final|Native|Static|Public|BlueprintCallable",
};

/// Wichtige globale Story-Stats, die das Spiel für Kapitel-/Menü-Gates prüft.
const WATCHED_STORY_STATS: &[&str] = &[
    "M_WEK_01_FieldGuideGiven",
    "BroomFlightUnlocked",
    "AlohomoraLevel",
];

fn truncate_clean(raw: &str, max_bytes: usize) -> String {
    let clean: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_owned();
    if clean.len() <= max_bytes {
        return clean;
    }
    let mut end = max_bytes;
    while end > 0 && !clean.is_char_boundary(end) {
        end -= 1;
    }
    clean[..end].trim_end().to_owned()
}

fn is_safe_ue_key(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s != "None"
        && s.len() <= max
        && s.trim() == s
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b' '))
}

pub(super) struct MissionSync {
    mode: StoryMode,
    is_leader: bool,
    last_poll: Option<Instant>,
    /// Persistenter CallFrame für `GetMissionLogDataBP`: wird NICHT genullt, damit UE4s
    /// `TArray<FMissionLogData>::operator=` (`0x1436fb200`) den vorigen Heap-Puffer selbst freigibt.
    log_frame: Option<CallFrame>,
    /// Persistenter CallFrame für `GetMissionStepBP` (gibt vorigen `FString`-Heap via `operator=` frei).
    step_frame: Option<CallFrame>,
    last_tracked: Option<String>,
    known_missions: HashMap<String, MissionEntry>,
    known_locks: HashSet<String>,
    known_stats: HashMap<String, i32>,
    /// Bereits lokal an `UpdateBlueprintTaskProgressBP` gemeldeter Zählerstand pro
    /// `(mission_id, current_step)`, damit nur positive Differenzen (`inc = num - prev`)
    /// aufaddiert werden.
    applied_progress: HashMap<(String, String), i32>,
    pending_apply: VecDeque<StoryDelta>,
}

impl Default for MissionSync {
    fn default() -> Self {
        Self {
            mode: StoryMode::FreeCoop,
            is_leader: false,
            last_poll: None,
            log_frame: None,
            step_frame: None,
            last_tracked: None,
            known_missions: HashMap::new(),
            known_locks: HashSet::new(),
            known_stats: HashMap::new(),
            applied_progress: HashMap::new(),
            pending_apply: VecDeque::new(),
        }
    }
}

impl MissionSync {
    pub fn set_mode(&mut self, mode: StoryMode, is_leader: bool) {
        let became_leader = is_leader && !self.is_leader;
        let enabled_vanilla = mode.is_vanilla() && !self.mode.is_vanilla();
        self.mode = mode;
        self.is_leader = is_leader;
        if !mode.is_vanilla() {
            self.pending_apply.clear();
        } else if became_leader || enabled_vanilla {
            // Sofort beim Übernehmen der Gruppenleitung den aktuellen Stand einmal frisch erfassen.
            self.last_poll = None;
        }
    }

    pub fn is_active_leader(&self) -> bool {
        self.mode.is_vanilla() && self.is_leader
    }

    pub fn enqueue_delta(&mut self, delta: StoryDelta) {
        if !self.mode.is_vanilla() || self.is_leader || delta.is_empty() {
            return;
        }
        // Baseline gleich mitpflegen, damit kein Echo entsteht, falls dieser Client später Leader wird.
        if let Some(t) = &delta.tracked_mission {
            self.last_tracked = (!t.is_empty()).then(|| t.clone());
        }
        for m in &delta.missions {
            self.known_missions.insert(m.mission_id.clone(), m.clone());
        }
        for l in &delta.unlocked_locks {
            self.known_locks.insert(l.clone());
        }
        for st in &delta.updated_stats {
            self.known_stats.insert(st.key.clone(), st.value);
        }
        if self.pending_apply.len() >= 64 {
            self.pending_apply.pop_front();
        }
        self.pending_apply.push_back(delta);
    }

    pub fn has_pending_apply(&self) -> bool {
        self.mode.is_vanilla() && !self.is_leader && !self.pending_apply.is_empty()
    }

    pub fn on_world_unloaded(&mut self) {
        // Blueprint- oder Funktionspointer nach Map-Wechsel neu auflösen.
        self.log_frame = None;
        self.step_frame = None;
        self.last_poll = None;
    }

    /// Setzt nach einem QUIC-Reconnect die Diff-Baseline des Gruppenleiters zurück, damit die
    /// neue Server-Session beim nächsten Poll sofort den vollständigen Missionsstand erhält.
    pub fn reset_leader_export_cache(&mut self) {
        self.last_poll = None;
        self.last_tracked = None;
        self.known_missions.clear();
        self.known_locks.clear();
        self.known_stats.clear();
    }

    pub fn ready_for_poll(&self, entered_world: Option<Instant>, now: Instant) -> bool {
        if !self.is_active_leader() {
            return false;
        }
        let Some(entered) = entered_world else {
            return false;
        };
        if now.saturating_duration_since(entered) < WORLD_SETTLE_DELAY {
            return false;
        }
        self.last_poll
            .is_none_or(|t| now.saturating_duration_since(t) >= LEADER_POLL_INTERVAL)
    }

    pub fn mark_polled(&mut self, now: Instant) {
        self.last_poll = Some(now);
    }

    pub fn drain_pending_for_apply(
        &mut self,
        entered_world: Option<Instant>,
        now: Instant,
    ) -> Vec<StoryDelta> {
        if !self.has_pending_apply() {
            return Vec::new();
        }
        let Some(entered) = entered_world else {
            return Vec::new();
        };
        if now.saturating_duration_since(entered) < WORLD_SETTLE_DELAY {
            return Vec::new();
        }
        // Maximal 4 Pakete pro Tick anwenden, um die Game-Thread unter 1 ms zu halten.
        let count = self.pending_apply.len().min(4);
        self.pending_apply.drain(..count).collect()
    }

    /// Liest auf der Game-Thread den aktuellen `MissionManager`-Zustand des Gruppenleiters
    /// und gibt nur echte Änderungen als [`StoryDelta`] zurück.
    pub fn poll_leader_now(
        &mut self,
        engine: &Engine,
        player: ObjectPtr,
    ) -> Result<Option<StoryDelta>> {
        if !engine.is_live(player)
            || is_fast_traveling_now(engine)
            || in_fast_travel_window()
            || is_character_loading_now(engine, player)
        {
            return Ok(None);
        }

        let mm_cdo = cdo(engine, MISSION_MANAGER_CLASS)?;
        if self
            .log_frame
            .as_ref()
            .is_none_or(|f| !f.is_function_valid(engine))
        {
            self.log_frame = Some(engine.frame(&FN_GET_MISSION_LOG_DATA_BP)?);
        }
        if self
            .step_frame
            .as_ref()
            .is_none_or(|f| !f.is_function_valid(engine))
        {
            self.step_frame = Some(engine.frame(&FN_GET_MISSION_STEP_BP)?);
        }

        let Some(log_f) = self.log_frame.as_mut() else {
            return Ok(None);
        };
        let _ = log_f.set::<i32>("OutTrackedMissionIndex", -1);
        // SAFETY: Game-Thread; statische Methode auf `Phoenix.MissionManager`-CDO.
        // `ReturnValue` bleibt absichtlich erhalten, damit UE4s `operator=` den alten Puffer freigibt.
        unsafe { engine.invoke(mm_cdo, log_f) };

        let tracked_idx: i32 = log_f.get("OutTrackedMissionIndex").unwrap_or(-1);
        let arr: RawArray = log_f.get("ReturnValue")?;
        let count = if arr.data != 0 && arr.num > 0 {
            (arr.num as usize).min(256)
        } else {
            0
        };

        let mut status_frame = engine.frame(&FN_GET_MISSION_STATUS_BP).ok();
        let lock_cdo = cdo(engine, phoenix::lock_manager_interface::FULL_NAME).ok();
        let mut lock_check_frame = engine.frame(&FN_LOCK_IS_UNLOCKED).ok();

        let mut tracked_id: Option<String> = None;
        let mut changed_missions: Vec<MissionEntry> = Vec::new();
        let mut candidate_locks: Vec<String> = Vec::new();

        for idx in 0..count {
            let base = arr.data + idx * FMISSION_LOG_DATA_STRIDE;
            let Some(mission_fname) = read_checked::<FName>(base + OFF_MISSION_ID) else {
                continue;
            };
            let Some(mission_id) = engine.names.resolve_checked(mission_fname) else {
                continue;
            };
            if !is_safe_ue_key(&mission_id, STORY_MISSION_ID_MAX) {
                continue;
            }
            if i32::try_from(idx).ok() == Some(tracked_idx) {
                tracked_id = Some(mission_id.clone());
            }

            // Voraussetzungs-Locks einsammeln, damit Mitspieler dieselben Missionen freischalten.
            for off in [OFF_PREREQ_LOCK_1, OFF_PREREQ_LOCK_2] {
                if let Some(raw_str) = read_checked::<RawArray>(base + off) {
                    let lock_name = read_fstring(raw_str);
                    if is_safe_ue_key(&lock_name, STORY_MISSION_ID_MAX)
                        && !self.known_locks.contains(&lock_name)
                    {
                        candidate_locks.push(lock_name);
                    }
                }
            }
            let _ = OFF_PROGRESS_LOCK_REWARDS;

            let title = read_checked::<RawArray>(base + OFF_MISSION_TITLE)
                .map(|r| truncate_clean(&read_fstring(r), STORY_TEXT_MAX))
                .unwrap_or_default();
            let step_journal = read_checked::<RawArray>(base + OFF_STEP_JOURNAL)
                .map(|r| truncate_clean(&read_fstring(r), STORY_TEXT_MAX))
                .unwrap_or_default();
            let is_complete = read_checked::<u8>(base + OFF_IS_COMPLETE).unwrap_or(0) != 0;

            let mut status: u8 = if is_complete { 4 } else { 2 };
            if let Some(sf) = status_frame.as_mut() {
                sf.reset();
                if sf.set("MissionID", mission_fname).is_ok() {
                    // SAFETY: Game-Thread; statische Methode auf CDO.
                    unsafe { engine.invoke(mm_cdo, sf) };
                    if let Ok(st) = sf.get::<u8>("ReturnValue")
                        && st <= 8
                    {
                        status = st;
                    }
                }
            }

            let mut current_step = String::new();
            if let Some(st_f) = self.step_frame.as_mut()
                && st_f.set("MissionID", mission_fname).is_ok()
            {
                // SAFETY: Game-Thread; statische Methode auf CDO; `ReturnValue` wird von UE4 via `operator=` ersetzt.
                unsafe { engine.invoke(mm_cdo, st_f) };
                if let Ok(raw_step) = st_f.get::<RawArray>("ReturnValue") {
                    current_step = truncate_clean(&read_fstring(raw_step), STORY_STEP_NAME_MAX);
                }
            }

            let mut progress_num = 0i32;
            let mut progress_goal = 0i32;
            if let Some(tasks_arr) = read_checked::<RawArray>(base + OFF_TASK_STATES)
                && tasks_arr.data != 0
                && tasks_arr.num > 0
            {
                let t_count = (tasks_arr.num as usize).min(STORY_TASKS_PER_MISSION_MAX);
                for ti in 0..t_count {
                    let t_base = tasks_arr.data + ti * FTASK_DATA_STRIDE;
                    let t_done =
                        read_checked::<u8>(t_base + OFF_TASK_IS_COMPLETE).unwrap_or(0) != 0;
                    let v1 = read_checked::<i32>(t_base + OFF_TASK_RUNTIME_VAL1).unwrap_or(0);
                    let v2 = read_checked::<i32>(t_base + OFF_TASK_RUNTIME_VAL2).unwrap_or(0);
                    // `FTaskData.DisplayName` enthält lokalisierte UI-Sätze (mit Leer-/Satzzeichen)
                    // und ist kein Blueprint-Step-Nickname; aus `FTaskData` wird daher nur der
                    // laufende Zählerstand übernommen, während abgeschlossene Step-Nicknames aus
                    // dem Übergang `prev_step -> current_step` von `GetMissionStepBP` stammen.
                    if !t_done && v2 > 0 && v1 >= 0 {
                        progress_num = v1;
                        progress_goal = v2;
                    }
                }
            }

            // Nur aktive, gerade anlaufende oder abgeschlossene Missionen übertragen.
            if status == 0 && !self.known_missions.contains_key(&mission_id) {
                continue;
            }

            let completed_tasks = advance_completed_steps(
                self.known_missions.get(&mission_id),
                &current_step,
                status,
            );

            let entry = MissionEntry {
                mission_id: mission_id.clone(),
                title,
                step_journal,
                status,
                current_step,
                completed_tasks,
                progress_num,
                progress_goal,
            };

            if self.known_missions.get(&mission_id) != Some(&entry) {
                self.known_missions.insert(mission_id, entry.clone());
                if changed_missions.len() < STORY_MISSIONS_MAX {
                    changed_missions.push(entry);
                }
            }
        }

        // Geöffnete Voraussetzungs-Locks prüfen.
        let mut unlocked_locks = Vec::new();
        if let (Some(lm), Some(lf)) = (lock_cdo, lock_check_frame.as_mut()) {
            for lock_name in candidate_locks {
                if unlocked_locks.len() >= STORY_LOCKS_DELTA_MAX
                    || self.known_locks.contains(&lock_name)
                {
                    continue;
                }
                // SAFETY: Game-Thread.
                let Ok(fname) = (unsafe { engine.make_name(&lock_name) }) else {
                    continue;
                };
                lf.reset();
                if lf.set("LockId", fname).is_ok() {
                    // SAFETY: Game-Thread; statische Methode auf LockManager-CDO.
                    unsafe { engine.invoke(lm, lf) };
                    if lf.get_bool("ReturnValue").unwrap_or(false) {
                        self.known_locks.insert(lock_name.clone());
                        unlocked_locks.push(lock_name);
                    }
                }
            }
        }

        // Geänderte globale Story-Stats prüfen.
        let mut updated_stats = Vec::new();
        if let Ok(stats_cdo) = cdo(engine, STATS_MANAGER_CLASS)
            && let Ok(mut rf) = engine.frame(&FN_STATS_READ)
        {
            for &key in WATCHED_STORY_STATS {
                // SAFETY: Game-Thread.
                let Ok(fname) = (unsafe { engine.make_name(key) }) else {
                    continue;
                };
                rf.reset();
                if rf.set("Key", fname).is_ok() {
                    // SAFETY: Game-Thread; statische Methode auf StatsManager-CDO.
                    unsafe { engine.invoke(stats_cdo, &mut rf) };
                    if let Ok(val) = rf.get::<i32>("ReturnValue")
                        && self.known_stats.get(key).copied() != Some(val)
                        && updated_stats.len() < STORY_STATS_DELTA_MAX
                    {
                        self.known_stats.insert(key.to_owned(), val);
                        updated_stats.push(StatEntry {
                            key: key.to_owned(),
                            value: val,
                        });
                    }
                }
            }
        }

        let tracked_delta = if self.last_tracked != tracked_id {
            self.last_tracked = tracked_id.clone();
            Some(tracked_id.unwrap_or_default())
        } else {
            None
        };

        let delta = StoryDelta {
            tracked_mission: tracked_delta,
            missions: changed_missions,
            unlocked_locks,
            updated_stats,
        };
        if delta.is_empty() {
            Ok(None)
        } else {
            debug!(
                tracked = ?delta.tracked_mission,
                missions = delta.missions.len(),
                locks = delta.unlocked_locks.len(),
                stats = delta.updated_stats.len(),
                "Vanilla-Story-Delta auf Gruppenleiter erkannt"
            );
            Ok(Some(delta))
        }
    }
    /// Wendet ein Batch empfangener [`StoryDelta`]s auf einem Mitspieler auf der Game-Thread an.
    pub fn apply_story_deltas_now(
        &mut self,
        engine: &Engine,
        player: ObjectPtr,
        deltas: &[StoryDelta],
    ) -> Result<bool> {
        if !engine.is_live(player)
            || is_fast_traveling_now(engine)
            || in_fast_travel_window()
            || is_character_loading_now(engine, player)
        {
            return Ok(false);
        }

        let lock_cdo = cdo(engine, phoenix::lock_manager_interface::FULL_NAME).ok();
        let stats_cdo = cdo(engine, STATS_MANAGER_CLASS).ok();
        let mm_cdo = cdo(engine, MISSION_MANAGER_CLASS).ok();
        let mbp_cdo = cdo(engine, MISSION_BP_LIBRARY_CLASS).ok();

        for delta in deltas {
            // 1. Voraussetzungs-Locks öffnen.
            if let Some(lm) = lock_cdo
                && let Ok(mut uf) =
                    engine.frame(&phoenix::lock_manager_interface::functions::UNLOCK)
            {
                for lock_name in &delta.unlocked_locks {
                    // SAFETY: Game-Thread.
                    if let Ok(id) = unsafe { engine.make_name(lock_name) } {
                        uf.reset();
                        if uf.set("LockId", id).is_ok() {
                            // SAFETY: Game-Thread; statische Methode auf CDO.
                            unsafe { engine.invoke(lm, &mut uf) };
                        }
                    }
                }
            }

            // 2. Story-Stats setzen (löst in Hogwarts Legacy `MissionManager::HandleStatChanged` aus).
            if let Some(sm) = stats_cdo {
                for st in &delta.updated_stats {
                    // SAFETY: Game-Thread.
                    let Ok(fname) = (unsafe { engine.make_name(&st.key) }) else {
                        continue;
                    };
                    if let Ok(mut add) = engine.frame(&FN_STATS_ADD_NEW)
                        && add.set("StatID", fname).is_ok()
                        && add.set::<i32>("Value", st.value).is_ok()
                    {
                        // SAFETY: Game-Thread; statische Methode auf CDO.
                        unsafe { engine.invoke(sm, &mut add) };
                    }
                    if let Ok(mut set) = engine.frame(&FN_STATS_SET)
                        && set.set("Key", fname).is_ok()
                        && set.set::<i32>("Value", st.value).is_ok()
                    {
                        // SAFETY: Game-Thread; statische Methode auf CDO.
                        unsafe { engine.invoke(sm, &mut set) };
                    }
                }
            }

            // 3. Missions-Schritte & inkrementellen Zähler-Fortschritt nachziehen.
            if let (Some(mm), Some(mbp)) = (mm_cdo, mbp_cdo) {
                for m in &delta.missions {
                    // SAFETY: Game-Thread.
                    let Ok(m_fname) = (unsafe { engine.make_name(&m.mission_id) }) else {
                        continue;
                    };
                    if m.status == 5 {
                        self.applied_progress
                            .retain(|(mid, _), _| mid != &m.mission_id);
                    }

                    for task_step in &m.completed_tasks {
                        if !is_blueprint_step_nickname(task_step) {
                            continue;
                        }
                        let step_ue = UeString::new(task_step);
                        if let Ok(mut cf) = engine.frame(&FN_COMPLETE_MISSION_TASK)
                            && cf.set("MissionID", m_fname).is_ok()
                            && cf.set("StepName", step_ue.as_fstring()).is_ok()
                        {
                            // SAFETY: Game-Thread; statische Methode auf CDO; step_ue lebt bis nach invoke.
                            unsafe { engine.invoke(mbp, &mut cf) };
                        }
                        if let Ok(mut bf) = engine.frame(&FN_COMPLETE_BP_CONDITION)
                            && bf.set("MissionID", m_fname).is_ok()
                            && bf.set("missionStepNickname", step_ue.as_fstring()).is_ok()
                        {
                            // SAFETY: Game-Thread; statische Methode auf CDO; step_ue lebt bis nach invoke.
                            unsafe { engine.invoke(mm, &mut bf) };
                        }
                    }

                    if let Some(inc) = next_task_progress_increment(
                        &mut self.applied_progress,
                        &m.mission_id,
                        &m.current_step,
                        m.progress_num,
                        m.progress_goal,
                    ) {
                        let step_ue = UeString::new(&m.current_step);
                        if let Ok(mut pf) = engine.frame(&FN_UPDATE_TASK_PROGRESS_BP)
                            && pf.set("MissionID", m_fname).is_ok()
                            && pf.set("missionStepNickname", step_ue.as_fstring()).is_ok()
                            && pf.set::<i32>("ProgressIncrement", inc).is_ok()
                            && pf.set::<i32>("ProgressGoal", m.progress_goal).is_ok()
                        {
                            // SAFETY: Game-Thread; statische Methode auf CDO; step_ue lebt bis nach invoke.
                            unsafe { engine.invoke(mm, &mut pf) };
                        }
                    }

                    if m.status == 4 && is_blueprint_step_nickname(&m.current_step) {
                        let step_ue = UeString::new(&m.current_step);
                        if let Ok(mut cf) = engine.frame(&FN_COMPLETE_MISSION_TASK)
                            && cf.set("MissionID", m_fname).is_ok()
                            && cf.set("StepName", step_ue.as_fstring()).is_ok()
                        {
                            // SAFETY: Game-Thread; statische Methode auf CDO.
                            unsafe { engine.invoke(mbp, &mut cf) };
                        }
                        if let Ok(mut bf) = engine.frame(&FN_COMPLETE_BP_CONDITION)
                            && bf.set("MissionID", m_fname).is_ok()
                            && bf.set("missionStepNickname", step_ue.as_fstring()).is_ok()
                        {
                            // SAFETY: Game-Thread; statische Methode auf CDO.
                            unsafe { engine.invoke(mm, &mut bf) };
                        }
                    }

                    if let Ok(mut req) = engine.frame(&FN_REQUEST_MISSION_UPDATE_BP)
                        && req.set("MissionID", m_fname).is_ok()
                    {
                        // SAFETY: Game-Thread; statische Methode auf CDO.
                        unsafe { engine.invoke(mm, &mut req) };
                    }
                }

                // 4. Aktive Fokus-Mission & goldenen Wegweiser setzen.
                if let Some(tracked) = &delta.tracked_mission
                    && !tracked.is_empty()
                    // SAFETY: Game-Thread.
                    && let Ok(t_fname) = unsafe { engine.make_name(tracked) }
                {
                    if let Ok(mut ff) = engine.frame(&FN_SET_FOCUS_MISSION_BP)
                        && ff.set("MissionID", t_fname).is_ok()
                    {
                        // SAFETY: Game-Thread; statische Methode auf CDO.
                        unsafe { engine.invoke(mm, &mut ff) };
                    }
                    if let Ok(mut tf) = engine.frame(&FN_TRACK_MISSION)
                        && tf.set("MissionID", t_fname).is_ok()
                    {
                        // SAFETY: Game-Thread; statische Methode auf CDO (`FMissionID` hat Layout `{ FName }` = 8 Bytes).
                        unsafe { engine.invoke(mbp, &mut tf) };
                    }
                }
            }
        }

        info!(
            batches = deltas.len(),
            "Vanilla-Story-Fortschritt vom Gruppenleiter angewendet"
        );
        Ok(true)
    }
}
