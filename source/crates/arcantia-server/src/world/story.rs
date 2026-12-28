//! Gruppenleiter-Koordination & `/story`-Steuerung für den Vanilla-Story-Koop-Modus (v10).

use std::collections::{BTreeMap, BTreeSet};

use arcantia_protocol::{
    MissionEntry, PartyStoryState, PlayerId, STORY_LOCKS_DELTA_MAX, STORY_MISSIONS_MAX,
    STORY_STATS_DELTA_MAX, StatEntry, StoryDelta, StoryMode,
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
}

impl StoryTracker {
    pub fn new(default_mode: StoryMode) -> Self {
        Self {
            mode: default_mode,
            leader_id: None,
            leader_account_id: None,
            tracked_mission: None,
            missions: BTreeMap::new(),
            unlocked_locks: BTreeSet::new(),
            updated_stats: BTreeMap::new(),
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
            .cloned()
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
            self.leader_id = Some(player_id);
            if self.leader_account_id.is_none() {
                self.leader_account_id = Some(account_id);
            }
            return true;
        }
        // Kehrt der persistierte Gruppenleiter-Account zurück, übernimmt er wieder nahtlos.
        if self.leader_account_id == Some(account_id) && self.leader_id != Some(player_id) {
            self.leader_id = Some(player_id);
            return true;
        }
        false
    }

    /// Behandelt das Verlassen eines Spielers; wählt bei Bedarf aus `remaining` einen neuen Leader.
    /// Gibt `true` zurück, wenn sich der aktive Gruppenleiter geändert hat.
    pub fn on_player_left(
        &mut self,
        player_id: PlayerId,
        mut remaining: impl Iterator<Item = (PlayerId, AccountId)>,
    ) -> bool {
        if self.leader_id != Some(player_id) {
            return false;
        }
        if let Some((next_pid, next_acc)) = remaining.next() {
            self.leader_id = Some(next_pid);
            self.leader_account_id = Some(next_acc);
        } else {
            self.leader_id = None;
        }
        true
    }

    /// Setzt den Gruppenleiter explizit auf `player_id` (`account_id`).
    pub fn set_leader(&mut self, player_id: PlayerId, account_id: AccountId) -> bool {
        let changed =
            self.leader_id != Some(player_id) || self.leader_account_id != Some(account_id);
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
        assert_eq!(parse_story_command("/quest"), None);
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
    }
}
