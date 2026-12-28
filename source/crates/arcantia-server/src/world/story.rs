//! Gruppenleiter-Koordination & `/story`-Steuerung für den Vanilla-Story-Koop-Modus (v10).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use arcantia_protocol::{
    HermesEvent, MissionEntry, PartyStoryState, PlayerId, STORY_LOCKS_DELTA_MAX,
    STORY_MISSIONS_MAX, STORY_STATS_DELTA_MAX, SceneRigEvent, StatEntry, StoryDelta, StoryMode,
    Vec3,
};

use crate::db::{AccountId, StoredPartyStory};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoryCommand {
    Status,
    Help,
    EnableVanilla,
    DisableVanilla,
    SetLeader(String),
    SyncNow,
    GatherParty,
}

/// Parst `/story ...` im Chat. Gibt `None` zurück, wenn es kein Story-Koop-Befehl ist.
pub fn parse_story_command(text: &str) -> Option<StoryCommand> {
    let trimmed = text.trim();
    let mut parts = trimmed.split_whitespace();
    let cmd = parts.next()?;
    if !cmd.eq_ignore_ascii_case("/story") && !cmd.eq_ignore_ascii_case("/hauptstory") {
        return None;
    }
    let Some(sub) = parts.next() else {
        return Some(StoryCommand::Status);
    };
    match sub.to_ascii_lowercase().as_str() {
        "status" | "info" => Some(StoryCommand::Status),
        "hilfe" | "help" | "?" => Some(StoryCommand::Help),
        "an" | "ein" | "on" | "vanilla" | "start" | "true" | "1" => {
            Some(StoryCommand::EnableVanilla)
        }
        "aus" | "off" | "free" | "sandbox" | "false" | "0" => Some(StoryCommand::DisableVanilla),
        "sync" | "resync" => Some(StoryCommand::SyncNow),
        "sammeln" | "hierher" | "gather" | "tether" | "tp" => Some(StoryCommand::GatherParty),
        "leader" | "leiter" | "host" => {
            let target = parts.collect::<Vec<_>>().join(" ");
            if target.trim().is_empty() {
                Some(StoryCommand::Help)
            } else {
                Some(StoryCommand::SetLeader(target))
            }
        }
        _ => Some(StoryCommand::Help),
    }
}

/// Laufzeit-Zustand des Vanilla-Story-Koop-Modus in [`super::World`].
#[derive(Debug, Clone)]
pub struct StoryTracker {
    pub mode: StoryMode,
    pub leader_id: Option<PlayerId>,
    pub leader_account_id: Option<AccountId>,
    pub tracked_mission: Option<String>,
    pub missions: BTreeMap<String, MissionEntry>,
    pub unlocked_locks: BTreeSet<String>,
    pub updated_stats: BTreeMap<String, i32>,
    /// Anti-Ping-Pong-Deduplizierung für jüngst weitergeleitete `Hermes`-Events (`key -> now_secs`).
    recent_hermes: HashMap<String, f64>,
    /// Pro-Spieler-Rate-Limit für `Hermes`-Events (`player_id -> (window_start_secs, count)`).
    hermes_rate: HashMap<PlayerId, (f64, u32)>,
    /// Deduplizierung für Welt-`SceneRigEvent`s (`key -> now_secs`, Stufe 3).
    recent_scenerigs: HashMap<String, f64>,
    /// Pro-Spieler-Rate-Limit für Welt-`SceneRigEvent`s (`player_id -> (window_start_secs, count)`).
    scenerig_rate: HashMap<PlayerId, (f64, u32)>,
    /// Aktives Persistent-Level des Gruppenleiters (Standard `"Overland"`, Stufe 3).
    pub current_level: String,
    /// Letzte bekannte Nicht-Cutscene-Position des Gruppenleiters für Sprung-/Dungeon-Erkennung.
    leader_last_free_pos: Option<Vec3>,
    /// Position des Gruppenleiters unmittelbar vor Eintritt in eine Cutscene (`IN_CINEMATIC`).
    leader_pre_cinematic_pos: Option<Vec3>,
    /// War der Gruppenleiter beim letzten State-Paket in einer Cutscene?
    leader_in_cinematic: bool,
    /// Zeitpunkt (`now_secs`) des letzten automatischen Gruppen-Nachzugs.
    last_auto_tether_at: f64,
    /// Vorgemerkter Dungeon-Nachzug für Mitspieler, die beim Sprung des Gruppenleiters selbst noch
    /// in einer Cutscene waren (`player_id -> (target_pos, target_yaw)`).
    pending_tethers: HashMap<PlayerId, (Vec3, f32)>,
}

impl StoryTracker {
    /// Mindestabstand (45 m), ab dem ein Mitspieler als „draußen zurückgeblieben" gilt.
    pub const TETHER_REQUIRED_DIST_CM: f32 = 4_500.0;

    pub fn new(default_mode: StoryMode) -> Self {
        Self {
            mode: default_mode,
            leader_id: None,
            leader_account_id: None,
            tracked_mission: None,
            missions: BTreeMap::new(),
            unlocked_locks: BTreeSet::new(),
            updated_stats: BTreeMap::new(),
            recent_hermes: HashMap::new(),
            hermes_rate: HashMap::new(),
            recent_scenerigs: HashMap::new(),
            scenerig_rate: HashMap::new(),
            current_level: "Overland".into(),
            leader_last_free_pos: None,
            leader_pre_cinematic_pos: None,
            leader_in_cinematic: false,
            last_auto_tether_at: -100.0,
            pending_tethers: HashMap::new(),
        }
    }

    pub fn load_stored(&mut self, stored: StoredPartyStory) {
        if let Some(mode) = stored.mode {
            self.mode = mode;
        }
        self.leader_account_id = stored.leader_account_id;
        self.tracked_mission = stored.tracked_mission;
        self.missions = stored.missions;
        self.unlocked_locks = stored.unlocked_locks;
        self.updated_stats = stored.updated_stats;
    }

    pub fn to_stored(&self) -> StoredPartyStory {
        StoredPartyStory {
            mode: Some(self.mode),
            leader_account_id: self.leader_account_id,
            tracked_mission: self.tracked_mission.clone(),
            missions: self.missions.clone(),
            unlocked_locks: self.unlocked_locks.clone(),
            updated_stats: self.updated_stats.clone(),
        }
    }

    /// Erzeugt den öffentlich sichtbaren [`PartyStoryState`] für `Welcome` und `PartyStoryUpdated`.
    pub fn party_state<'a>(
        &self,
        lookup_name: impl Fn(PlayerId) -> Option<&'a str>,
    ) -> PartyStoryState {
        let leader_name = self
            .leader_id
            .and_then(|id| lookup_name(id).map(str::to_owned));
        let active_missions: Vec<MissionEntry> = self
            .missions
            .values()
            .filter(|m| m.status == 1 || m.status == 2 || m.status == 3)
            .take(STORY_MISSIONS_MAX)
            .map(|m| {
                let mut slim = m.clone();
                slim.completed_tasks.clear();
                slim
            })
            .collect();
        PartyStoryState {
            mode: self.mode,
            leader_id: self.leader_id,
            leader_name,
            tracked_mission: self.tracked_mission.clone(),
            active_missions,
        }
    }

    /// Weist beim Beitritt eines Spielers ggf. die Gruppenleiter-Rolle zu.
    /// Gibt `true` zurück, wenn sich der aktive Gruppenleiter dadurch geändert hat.
    pub fn on_player_joined(&mut self, player_id: PlayerId, account_id: AccountId) -> bool {
        if self.leader_id.is_none() {
            self.reset_leader_motion();
            self.current_level.clear();
            self.leader_id = Some(player_id);
            if self.leader_account_id.is_none() {
                self.leader_account_id = Some(account_id);
            }
            return true;
        }
        // Kehrt der persistierte Gruppenleiter-Account zurück, übernimmt er wieder nahtlos.
        if self.leader_account_id == Some(account_id) && self.leader_id != Some(player_id) {
            self.reset_leader_motion();
            self.current_level.clear();
            self.leader_id = Some(player_id);
            return true;
        }
        false
    }

    /// Behandelt das Verlassen eines Spielers; wählt bei Bedarf aus `remaining` einen temporären
    /// aktiven Online-Leader (`leader_id`), ohne den persistierten `leader_account_id` zu überschreiben.
    /// Gibt `true` zurück, wenn sich der aktive Gruppenleiter geändert hat.
    pub fn on_player_left(
        &mut self,
        player_id: PlayerId,
        mut remaining: impl Iterator<Item = (PlayerId, AccountId)>,
    ) -> bool {
        self.hermes_rate.remove(&player_id);
        self.scenerig_rate.remove(&player_id);
        self.pending_tethers.remove(&player_id);
        if self.leader_id != Some(player_id) {
            return false;
        }
        self.reset_leader_motion();
        self.current_level.clear();
        self.leader_id = remaining.next().map(|(pid, _)| pid);
        true
    }

    pub fn reset_leader_motion(&mut self) {
        self.leader_last_free_pos = None;
        self.leader_pre_cinematic_pos = None;
        self.leader_in_cinematic = false;
        self.pending_tethers.clear();
    }

    /// Registriert einen vom Server ausgelösten Respawn/Teleport des Gruppenleiters, damit die
    /// Positionsänderung keinen `LeaderDungeonJump`-Fehlalarm auslöst.
    pub fn note_server_teleport(&mut self, player_id: PlayerId, pos: Vec3) {
        if self.leader_id == Some(player_id) && pos.is_finite() {
            self.leader_last_free_pos = Some(pos);
            self.leader_pre_cinematic_pos = None;
        }
    }

    /// Prüft Rate-Limit (max. 6/s) und Deduplizierung (1,5 s) für ein Welt-[`SceneRigEvent`] (Stufe 3).
    pub fn accept_scenerig(&mut self, sender: PlayerId, ev: &SceneRigEvent, now: f64) -> bool {
        const MAX_PER_SEC: u32 = 6;
        const DEDUP_SECS: f64 = 1.5;

        if !self.mode.is_vanilla() {
            return false;
        }
        let entry = self.scenerig_rate.entry(sender).or_insert((now, 0));
        if now - entry.0 >= 1.0 {
            *entry = (now, 0);
        }
        if entry.1 >= MAX_PER_SEC {
            return false;
        }
        entry.1 += 1;

        if self.recent_scenerigs.len() >= 128 {
            self.recent_scenerigs
                .retain(|_, &mut ts| now - ts < DEDUP_SECS * 2.0);
        }
        let key = format!("{}|{}", ev.class_name, ev.actor_name);
        if let Some(&prev) = self.recent_scenerigs.get(&key)
            && now - prev < DEDUP_SECS
        {
            return false;
        }
        self.recent_scenerigs.insert(key, now);
        true
    }

    /// Beobachtet die laufende Position & den Cutscene-Status eines Spielers im `VanillaStory`-Modus.
    ///
    /// - Macht der Gruppenleiter außerhalb von Cutscenes (oder unmittelbar nach Ende einer Cutscene!)
    ///   einen Dungeon-/Missions-Teleport (`>= 60 m` Sprung), gibt die Methode `LeaderDungeonJump`
    ///   zurück, damit zurückgebliebene Mitspieler automatisch an den Dungeon-Eingang nachziehen.
    /// - Beendet ein Mitspieler gerade seine eigene Cutscene, während für ihn ein `pending_tether`
    ///   wartet (und ihn seine lokale Szene noch nicht selbst ans Ziel gebracht hat), wird sein
    ///   aufgeschobener Nachzug ausgelöst.
    pub fn observe_player_motion(
        &mut self,
        player_id: PlayerId,
        pos: Vec3,
        yaw: f32,
        in_cinematic: bool,
        now: f64,
    ) -> MotionTrigger {
        /// Ab 60 m (6.000 cm) Einzelsprung gilt eine Bewegung als Dungeon-/Missions-/Floo-Teleport.
        const DUNGEON_JUMP_THRESHOLD_CM: f32 = 6_000.0;
        const AUTO_TETHER_COOLDOWN_SECS: f64 = 3.0;

        if !self.mode.is_vanilla() || !pos.is_finite() || !yaw.is_finite() {
            return MotionTrigger::None;
        }

        if self.leader_id == Some(player_id) {
            if pos.distance(Vec3::ZERO) < 500.0 {
                return MotionTrigger::None;
            }
            if in_cinematic {
                if !self.leader_in_cinematic {
                    self.leader_pre_cinematic_pos = self.leader_last_free_pos.or(Some(pos));
                    self.leader_in_cinematic = true;
                }
                // Während die Cutscene läuft: KEIN Nachzug (verhindert Teleport in temporäre Mocap-Boxen!).
                return MotionTrigger::None;
            }

            let reference = if self.leader_in_cinematic {
                self.leader_in_cinematic = false;
                self.leader_pre_cinematic_pos
                    .take()
                    .or(self.leader_last_free_pos)
            } else {
                self.leader_last_free_pos
            };
            self.leader_last_free_pos = Some(pos);

            if let Some(prev) = reference
                && prev.distance(pos) >= DUNGEON_JUMP_THRESHOLD_CM
                && now - self.last_auto_tether_at >= AUTO_TETHER_COOLDOWN_SECS
            {
                self.last_auto_tether_at = now;
                return MotionTrigger::LeaderDungeonJump { pos, yaw };
            }
            return MotionTrigger::None;
        }

        if !in_cinematic
            && let Some((target_pos, target_yaw)) = self.pending_tethers.remove(&player_id)
            && pos.distance(target_pos) > Self::TETHER_REQUIRED_DIST_CM
        {
            return MotionTrigger::DeferredMemberTether {
                player_id,
                pos: target_pos,
                yaw: target_yaw,
            };
        }
        MotionTrigger::None
    }

    /// Merkt einen Dungeon-Nachzug für einen Mitspieler vor, der aktuell noch selbst eine Cutscene schaut.
    pub fn defer_member_tether(&mut self, player_id: PlayerId, pos: Vec3, yaw: f32) {
        if self.pending_tethers.len() < 64 {
            self.pending_tethers.insert(player_id, (pos, yaw));
        }
    }

    /// Prüft Rate-Limit (max. 12 Events/s pro Spieler) und Echo-/Ping-Pong-Deduplizierung (650 ms)
    /// für ein eingehendes [`HermesEvent`] im [`StoryMode::VanillaStory`].
    pub fn accept_hermes(&mut self, sender: PlayerId, ev: &HermesEvent, now: f64) -> bool {
        const MAX_PER_SEC: u32 = 12;
        const DEDUP_WINDOW_SECS: f64 = 0.65;

        if !self.mode.is_vanilla() {
            return false;
        }
        let entry = self.hermes_rate.entry(sender).or_insert((now, 0));
        if now - entry.0 >= 1.0 {
            *entry = (now, 0);
        }
        if entry.1 >= MAX_PER_SEC {
            return false;
        }
        entry.1 += 1;

        if self.recent_hermes.len() >= 256 {
            self.recent_hermes
                .retain(|_, &mut ts| now - ts < DEDUP_WINDOW_SECS * 2.0);
        }
        let key = format!(
            "{}|{}|{}",
            ev.name,
            ev.param.as_deref().unwrap_or(""),
            ev.owned_class.as_deref().unwrap_or("")
        );
        if let Some(&last_ts) = self.recent_hermes.get(&key)
            && now - last_ts < DEDUP_WINDOW_SECS
        {
            return false;
        }
        self.recent_hermes.insert(key, now);
        true
    }

    /// Setzt den Gruppenleiter explizit auf `player_id` (`account_id`).
    pub fn set_leader(&mut self, player_id: PlayerId, account_id: AccountId) -> bool {
        let changed =
            self.leader_id != Some(player_id) || self.leader_account_id != Some(account_id);
        if changed {
            self.reset_leader_motion();
            self.current_level.clear();
        }
        self.leader_id = Some(player_id);
        self.leader_account_id = Some(account_id);
        changed
    }

    /// Wendet ein eingehendes [`StoryDelta`] vom Gruppenleiter dedupliziert an und gibt nur die
    /// tatsächlich neuen/geänderten Felder zum Weiterleiten an Mitspieler zurück.
    pub fn apply_leader_delta(&mut self, incoming: StoryDelta) -> Option<StoryDelta> {
        let mut out = StoryDelta::default();

        if let Some(tracked) = incoming.tracked_mission {
            let normalized = (!tracked.is_empty()).then_some(tracked);
            if self.tracked_mission != normalized {
                self.tracked_mission = normalized.clone();
                out.tracked_mission = Some(normalized.unwrap_or_default());
            }
        }

        for m in incoming.missions {
            let changed = self.missions.get(&m.mission_id) != Some(&m);
            if changed {
                if self.missions.len() < 512 || self.missions.contains_key(&m.mission_id) {
                    self.missions.insert(m.mission_id.clone(), m.clone());
                }
                if out.missions.len() < STORY_MISSIONS_MAX {
                    out.missions.push(m);
                }
            }
        }

        for lock in incoming.unlocked_locks {
            if (self.unlocked_locks.len() < 4096 || self.unlocked_locks.contains(&lock))
                && self.unlocked_locks.insert(lock.clone())
                && out.unlocked_locks.len() < STORY_LOCKS_DELTA_MAX
            {
                out.unlocked_locks.push(lock);
            }
        }

        for st in incoming.updated_stats {
            let changed = self.updated_stats.get(&st.key).copied() != Some(st.value);
            if changed {
                if self.updated_stats.len() < 2048 || self.updated_stats.contains_key(&st.key) {
                    self.updated_stats.insert(st.key.clone(), st.value);
                }
                if out.updated_stats.len() < STORY_STATS_DELTA_MAX {
                    out.updated_stats.push(st);
                }
            }
        }

        (!out.is_empty()).then_some(out)
    }

    /// Baut Catch-Up-Pakete (`StoryDelta`-Chunks innerhalb der Protokoll-Limits) für einen
    /// neu beigetretenen Mitspieler oder `/story sync`.
    pub fn catch_up_deltas(&self) -> Vec<StoryDelta> {
        let missions: Vec<MissionEntry> = self.missions.values().cloned().collect();
        let locks: Vec<String> = self.unlocked_locks.iter().cloned().collect();
        let stats: Vec<StatEntry> = self
            .updated_stats
            .iter()
            .map(|(k, &v)| StatEntry {
                key: k.clone(),
                value: v,
            })
            .collect();

        if self.tracked_mission.is_none()
            && missions.is_empty()
            && locks.is_empty()
            && stats.is_empty()
        {
            return Vec::new();
        }

        let m_chunks = missions.len().div_ceil(STORY_MISSIONS_MAX);
        let l_chunks = locks.len().div_ceil(STORY_LOCKS_DELTA_MAX);
        let s_chunks = stats.len().div_ceil(STORY_STATS_DELTA_MAX);
        let total = m_chunks.max(l_chunks).max(s_chunks).max(1);

        let mut batches = Vec::with_capacity(total);
        for i in 0..total {
            let m_slice = missions
                .chunks(STORY_MISSIONS_MAX)
                .nth(i)
                .unwrap_or(&[])
                .to_vec();
            let l_slice = locks
                .chunks(STORY_LOCKS_DELTA_MAX)
                .nth(i)
                .unwrap_or(&[])
                .to_vec();
            let s_slice = stats
                .chunks(STORY_STATS_DELTA_MAX)
                .nth(i)
                .unwrap_or(&[])
                .to_vec();
            let tracked = if i == 0 {
                self.tracked_mission.clone()
            } else {
                None
            };
            let d = StoryDelta {
                tracked_mission: tracked,
                missions: m_slice,
                unlocked_locks: l_slice,
                updated_stats: s_slice,
            };
            if !d.is_empty() {
                batches.push(d);
            }
        }
        batches
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MotionTrigger {
    None,
    LeaderDungeonJump {
        pos: Vec3,
        yaw: f32,
    },
    DeferredMemberTether {
        player_id: PlayerId,
        pos: Vec3,
        yaw: f32,
    },
}

/// Berechnet eine leicht versetzte Zielposition (1,5 m Kreis um `center`), damit beim gemeinsamen
/// Dungeon-Nachzug nicht alle Gruppenmitglieder exakt im selben Punkt stehen.
pub fn offset_around_leader(center: Vec3, leader_yaw_deg: f32, slot_index: usize) -> Vec3 {
    let base_rad = leader_yaw_deg.to_radians() + std::f32::consts::PI;
    let spread = match slot_index % 4 {
        0 => 0.65_f32,
        1 => -0.65_f32,
        2 => 1.30_f32,
        _ => -1.30_f32,
    };
    let angle = base_rad + spread;
    Vec3::new(
        center.x + angle.cos() * 150.0,
        center.y + angle.sin() * 150.0,
        center.z,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_story_commands() {
        assert_eq!(parse_story_command("/story"), Some(StoryCommand::Status));
        assert_eq!(
            parse_story_command("/story an"),
            Some(StoryCommand::EnableVanilla)
        );
        assert_eq!(
            parse_story_command("/story off"),
            Some(StoryCommand::DisableVanilla)
        );
        assert_eq!(
            parse_story_command("/story leader Anna"),
            Some(StoryCommand::SetLeader("Anna".into()))
        );
        assert_eq!(
            parse_story_command("/story sync"),
            Some(StoryCommand::SyncNow)
        );
        assert_eq!(
            parse_story_command("/story sammeln"),
            Some(StoryCommand::GatherParty)
        );
        assert_eq!(parse_story_command("/quest"), None);
    }

    #[test]
    fn dungeon_jump_waits_out_cutscene_mocap_and_defers_cinematic_members() {
        let mut tracker = StoryTracker::new(StoryMode::VanillaStory);
        tracker.on_player_joined(1, 100);
        tracker.on_player_joined(2, 200);

        assert_eq!(
            tracker.observe_player_motion(1, Vec3::new(0.0, 0.0, 0.0), 0.0, false, 1.0),
            MotionTrigger::None
        );
        assert_eq!(
            tracker.observe_player_motion(1, Vec3::new(500.0, 0.0, 0.0), 0.0, false, 2.0),
            MotionTrigger::None
        );
        assert_eq!(
            tracker.observe_player_motion(1, Vec3::new(0.0, 0.0, -50_000.0), 0.0, true, 3.0),
            MotionTrigger::None,
            "Mocap-Position während laufender Cutscene darf keinen Nachzug auslösen"
        );
        let dungeon_pos = Vec3::new(20_000.0, 5_000.0, -2_000.0);
        assert_eq!(
            tracker.observe_player_motion(1, dungeon_pos, 90.0, false, 8.0),
            MotionTrigger::LeaderDungeonJump {
                pos: dungeon_pos,
                yaw: 90.0,
            }
        );

        tracker.defer_member_tether(2, dungeon_pos, 90.0);
        assert_eq!(
            tracker.observe_player_motion(2, Vec3::new(520.0, 0.0, 0.0), 0.0, true, 9.0),
            MotionTrigger::None
        );
        assert_eq!(
            tracker.observe_player_motion(2, Vec3::new(520.0, 0.0, 0.0), 0.0, false, 11.0),
            MotionTrigger::DeferredMemberTether {
                player_id: 2,
                pos: dungeon_pos,
                yaw: 90.0,
            }
        );
    }

    #[test]
    fn hermes_dedup_and_rate_limit() {
        let mut tracker = StoryTracker::new(StoryMode::VanillaStory);
        let ev = HermesEvent {
            name: "Puzzle_Door_Open".into(),
            param: Some("A".into()),
            owned_class: Some("BP_PuzzleDoor_C".into()),
            position: None,
        };
        assert!(tracker.accept_hermes(1, &ev, 10.0));
        // Echo innerhalb von 650 ms von einem Mitspieler wird geschluckt:
        assert!(!tracker.accept_hermes(2, &ev, 10.2));
        // Nach Ablauf des Fensters wieder erlaubt:
        assert!(tracker.accept_hermes(2, &ev, 10.8));

        // Rate-Limit pro Spieler (max. 12 verschiedene Events pro Sekunde):
        for i in 0..12 {
            let distinct = HermesEvent {
                name: format!("Ev_{i}"),
                ..Default::default()
            };
            assert!(tracker.accept_hermes(1, &distinct, 20.0));
        }
        let overflow = HermesEvent {
            name: "Ev_overflow".into(),
            ..Default::default()
        };
        assert!(!tracker.accept_hermes(1, &overflow, 20.1));
        assert!(tracker.accept_hermes(1, &overflow, 21.1));
    }

    #[test]
    fn deduplicates_deltas_and_reassigns_leader() {
        let mut tracker = StoryTracker::new(StoryMode::VanillaStory);
        assert!(tracker.on_player_joined(1, 100));
        assert_eq!(tracker.leader_id, Some(1));
        assert!(!tracker.on_player_joined(2, 200));

        let delta = StoryDelta {
            tracked_mission: Some("COM_01".into()),
            missions: vec![MissionEntry {
                mission_id: "COM_01".into(),
                title: "Willkommen".into(),
                step_journal: "Gehe nach Hogsmeade".into(),
                status: 2,
                current_step: "Step1".into(),
                completed_tasks: vec![],
                progress_num: 0,
                progress_goal: 0,
            }],
            unlocked_locks: vec!["M_COM_01".into()],
            updated_stats: vec![StatEntry {
                key: "StatA".into(),
                value: 1,
            }],
        };
        assert!(tracker.apply_leader_delta(delta.clone()).is_some());
        assert!(
            tracker.apply_leader_delta(delta).is_none(),
            "identisches Delta darf nicht erneut gebroadcastet werden"
        );

        assert!(tracker.on_player_left(1, [(2, 200)].into_iter()));
        assert_eq!(tracker.leader_id, Some(2));
        assert_eq!(
            tracker.leader_account_id,
            Some(100),
            "Disconnect darf den persistierten Gruppenleiter-Account nicht überschreiben"
        );
        assert!(tracker.current_level.is_empty());

        // Kehrt der ursprüngliche Gruppenleiter (Account 100) mit neuer PlayerId 3 zurück,
        // übernimmt er die Führung wieder nahtlos und setzt Bewegung/Level zurück.
        tracker.current_level = "Sanctum_Dungeon".into();
        assert!(tracker.on_player_joined(3, 100));
        assert_eq!(tracker.leader_id, Some(3));
        assert_eq!(tracker.leader_account_id, Some(100));
        assert!(tracker.current_level.is_empty());
    }

    #[test]
    fn server_teleport_and_near_origin_mocap_do_not_trigger_false_dungeon_jump() {
        let mut tracker = StoryTracker::new(StoryMode::VanillaStory);
        tracker.on_player_joined(1, 100);

        let start = Vec3::new(10_000.0, 10_000.0, 0.0);
        assert_eq!(
            tracker.observe_player_motion(1, start, 0.0, false, 1.0),
            MotionTrigger::None
        );

        // Koordinaten nahe Weltursprung (< 500 cm, Mocap-Box) werden komplett ignoriert:
        assert_eq!(
            tracker.observe_player_motion(1, Vec3::new(120.0, -80.0, 10.0), 0.0, false, 5.0),
            MotionTrigger::None
        );

        // Server-seitiger Respawn / Portal-Teleport aktualisiert die Referenzposition ohne DungeonJump:
        let portal_dest = Vec3::new(80_000.0, -40_000.0, -5_000.0);
        tracker.note_server_teleport(1, portal_dest);
        assert_eq!(
            tracker.observe_player_motion(
                1,
                Vec3::new(80_100.0, -40_000.0, -5_000.0),
                45.0,
                false,
                10.0
            ),
            MotionTrigger::None,
            "Server-Teleport/Respawn darf keinen LeaderDungeonJump auslösen"
        );
    }
}
