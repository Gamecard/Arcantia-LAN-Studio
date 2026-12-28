//! Typen für den Vanilla-Story-Koop-Modus (Protokoll v10).
//!
//! Im Modus [`StoryMode::VanillaStory`] synchronisiert der Server den Missions-, Lock- und
//! Stat-Fortschritt des aktuellen Gruppenleiters (`PartyStoryState::leader_id`) in Echtzeit an
//! alle verbundenen Mitspieler und persistiert ihn in der Server-Datenbank.

use serde::{Deserialize, Serialize};

use crate::PlayerId;

/// Maximale Länge einer UE4-`MissionID` (`FName`, z. B. `"COM_01"`, `"FIG_01"`).
pub const STORY_MISSION_ID_MAX: usize = 64;
/// Maximale Länge eines UE4-`StepNickname` / Task-Namens.
pub const STORY_STEP_NAME_MAX: usize = 96;
/// Maximale Länge von Anzeigetiteln/Zieltexten einer Mission für das Partner-/Quest-HUD.
pub const STORY_TEXT_MAX: usize = 160;
/// Maximale Anzahl abgeschlossener Teilaufgaben pro Mission im Wire-Format.
pub const STORY_TASKS_PER_MISSION_MAX: usize = 24;
/// Maximale Anzahl gleichzeitig übertragener Missionseinträge pro Nachricht.
pub const STORY_MISSIONS_MAX: usize = 64;
/// Maximale Anzahl neu geöffneter Story-Locks pro Delta.
pub const STORY_LOCKS_DELTA_MAX: usize = 128;
/// Maximale Anzahl aktualisierter Story-Stats pro Delta.
pub const STORY_STATS_DELTA_MAX: usize = 64;

/// Koop-Modus des Servers (`[gameplay] story_mode` in `server.toml` bzw. `/story` im Chat).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoryMode {
    /// Freier Sandbox-Koop (Story-Population ausgeblendet, eigene Server-Koop-Quests aktiv).
    #[default]
    FreeCoop,
    /// Gemeinsame Vanilla-Haupt- & Nebenstory (Gruppenleiter-Autorität via `MissionManager`).
    VanillaStory,
}

impl StoryMode {
    pub fn is_vanilla(self) -> bool {
        matches!(self, Self::VanillaStory)
    }
}

/// Zustand einer einzelnen Hogwarts-Legacy-Mission (`UMissionManager` / `FMissionLogData`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissionEntry {
    /// Interner `FName`-Schlüssel der Mission (z. B. `"WEK_01"`, `"COM_01"`, `"FIG_02"`).
    pub mission_id: String,
    /// Lokalisierter Titel aus `FMissionLogData::MissionTitle` (optional, für HUD-Tracker).
    pub title: String,
    /// Lokalisierter Schritt-Text aus `FMissionLogData::StepJournal` (optional, für HUD-Tracker).
    pub step_journal: String,
    /// `EMissionStatus` / `MissionStatus` (`0 = PreActive`, `1 = Activating`, `2 = Active`,
    /// `3 = PostActive`, `4 = Complete`, `5 = Failed`).
    pub status: u8,
    /// Aktueller `StepNickname` aus `MissionManager::GetMissionStepBP`.
    pub current_step: String,
    /// Bereits abgeschlossene Teilaufgaben/Steps innerhalb dieser Mission.
    pub completed_tasks: Vec<String>,
    /// Aktueller Zählerstand einer laufenden Teilaufgabe (`0`, wenn kein Zähler aktiv).
    pub progress_num: i32,
    /// Zielwert der laufenden Teilaufgabe (`0`, wenn kein Zähler aktiv).
    pub progress_goal: i32,
}

/// Ein geänderter `Phoenix.StatsManager`-Eintrag (z. B. `"M_WEK_01_FieldGuideGiven" = 1`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatEntry {
    pub key: String,
    pub value: i32,
}

/// Inkrementelles Story-Fortschritts-Update vom Gruppenleiter an Server & Mitspieler.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoryDelta {
    /// Neu fokussierte/getrackte `MissionID` (`Some("")` = kein Fokus, `None` = unverändert).
    pub tracked_mission: Option<String>,
    /// Geänderte oder neu aktivierte/abgeschlossene Missionen.
    pub missions: Vec<MissionEntry>,
    /// Neu freigeschaltete Story-Locks (`Phoenix.LockManagerInterface::Unlock`).
    pub unlocked_locks: Vec<String>,
    /// Neu gesetzte oder erhöhte Story-Stats (`Phoenix.StatsManager::SetStat`).
    pub updated_stats: Vec<StatEntry>,
}

impl StoryDelta {
    pub fn is_empty(&self) -> bool {
        self.tracked_mission.is_none()
            && self.missions.is_empty()
            && self.unlocked_locks.is_empty()
            && self.updated_stats.is_empty()
    }
}

/// Aktueller Gruppen-Storyzustand (beim Login in `Welcome` sowie bei Modus-/Leader-Wechsel).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartyStoryState {
    pub mode: StoryMode,
    pub leader_id: Option<PlayerId>,
    pub leader_name: Option<String>,
    pub tracked_mission: Option<String>,
    pub active_missions: Vec<MissionEntry>,
}
