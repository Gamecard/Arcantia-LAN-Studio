//! Persistenz des gemeinsamen Vanilla-Story-Koop-Zustands (`party_story_state`, v10).

use std::collections::{BTreeMap, BTreeSet};

use arcantia_protocol::{MissionEntry, StoryMode};
use sqlx::Row;

use super::{AccountId, Store, StoreResult, lock, ts};

/// In der Server-Datenbank persistierter Gruppen-Storystand.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoredPartyStory {
    /// Explizit gespeicherter Modus (`None` = noch nie in DB überschrieben, nutze `server.toml`).
    pub mode: Option<StoryMode>,
    /// Zuletzt aktiver Gruppenleiter-Account (wird beim Re-Login bevorzugt wieder Gruppenleiter).
    pub leader_account_id: Option<AccountId>,
    /// Aktuell im Handbuch fokussierte `MissionID`.
    pub tracked_mission: Option<String>,
    /// Bekannte/aktive/abgeschlossene Missionen der Gruppe (`mission_id` → `MissionEntry`).
    pub missions: BTreeMap<String, MissionEntry>,
    /// Alle bisher vom Gruppenleiter freigeschalteten Story-Locks.
    pub unlocked_locks: BTreeSet<String>,
    /// Alle bisher vom Gruppenleiter gemeldeten Story-Stats.
    pub updated_stats: BTreeMap<String, i32>,
}

fn mode_to_str(mode: StoryMode) -> &'static str {
    match mode {
        StoryMode::FreeCoop => "free_coop",
        StoryMode::VanillaStory => "vanilla_story",
    }
}

fn mode_from_str(raw: &str) -> StoryMode {
    match raw.trim() {
        "vanilla_story" => StoryMode::VanillaStory,
        _ => StoryMode::FreeCoop,
    }
}

impl Store {
    /// Lädt den gespeicherten Gruppen-Storystand aus MySQL bzw. dem In-Memory-Store.
    pub async fn load_party_story(&self) -> StoreResult<Option<StoredPartyStory>> {
        match self {
            Self::MySql(pool) => {
                let Some(row) = sqlx::query(
                    "SELECT story_mode, leader_account_id, tracked_mission, \
                            missions_json, locks_json, stats_json \
                     FROM party_story_state WHERE id = 1",
                )
                .fetch_optional(pool)
                .await?
                else {
                    return Ok(None);
                };
                let mode_raw: String = row.try_get("story_mode")?;
                let leader_account_id: Option<u64> = row.try_get("leader_account_id")?;
                let tracked_mission: Option<String> = row.try_get("tracked_mission")?;
                let missions_json: String = row.try_get("missions_json")?;
                let locks_json: String = row.try_get("locks_json")?;
                let stats_json: String = row.try_get("stats_json")?;

                let missions_vec: Vec<MissionEntry> =
                    serde_json::from_str(&missions_json).unwrap_or_default();
                let missions = missions_vec
                    .into_iter()
                    .map(|m| (m.mission_id.clone(), m))
                    .collect();
                let unlocked_locks: BTreeSet<String> =
                    serde_json::from_str(&locks_json).unwrap_or_default();
                let updated_stats: BTreeMap<String, i32> =
                    serde_json::from_str(&stats_json).unwrap_or_default();

                Ok(Some(StoredPartyStory {
                    mode: Some(mode_from_str(&mode_raw)),
                    leader_account_id,
                    tracked_mission,
                    missions,
                    unlocked_locks,
                    updated_stats,
                }))
            }
            Self::Memory(db) => Ok(lock(db).party_story.clone()),
        }
    }

    /// Speichert den aktuellen Gruppen-Storystand dauerhaft in MySQL bzw. im In-Memory-Store.
    pub async fn save_party_story(
        &self,
        story: &StoredPartyStory,
        default_mode: StoryMode,
        now: u64,
    ) -> StoreResult<()> {
        match self {
            Self::MySql(pool) => {
                let mode_str = mode_to_str(story.mode.unwrap_or(default_mode));
                let missions_vec: Vec<&MissionEntry> = story.missions.values().collect();
                let missions_json =
                    serde_json::to_string(&missions_vec).unwrap_or_else(|_| "[]".to_owned());
                let locks_json =
                    serde_json::to_string(&story.unlocked_locks).unwrap_or_else(|_| "[]".to_owned());
                let stats_json =
                    serde_json::to_string(&story.updated_stats).unwrap_or_else(|_| "{}".to_owned());
                sqlx::query(
                    "INSERT INTO party_story_state \
                     (id, story_mode, leader_account_id, tracked_mission, \
                      missions_json, locks_json, stats_json, updated_at) \
                     VALUES (1, ?, ?, ?, ?, ?, ?, ?) AS new \
                     ON DUPLICATE KEY UPDATE \
                         story_mode = new.story_mode, \
                         leader_account_id = new.leader_account_id, \
                         tracked_mission = new.tracked_mission, \
                         missions_json = new.missions_json, \
                         locks_json = new.locks_json, \
                         stats_json = new.stats_json, \
                         updated_at = new.updated_at",
                )
                .bind(mode_str)
                .bind(story.leader_account_id)
                .bind(story.tracked_mission.as_deref())
                .bind(&missions_json)
                .bind(&locks_json)
                .bind(&stats_json)
                .bind(ts(now))
                .execute(pool)
                .await?;
                Ok(())
            }
            Self::Memory(db) => {
                let mut stored = story.clone();
                if stored.mode.is_none() {
                    stored.mode = Some(default_mode);
                }
                lock(db).party_story = Some(stored);
                Ok(())
            }
        }
    }
}
