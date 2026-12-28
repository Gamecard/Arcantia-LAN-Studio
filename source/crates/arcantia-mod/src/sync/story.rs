//! Reine Synchronisations-Logik für den Vanilla-Story-Koop (`MissionManager`-Deltas).
//!
//! Frei von `unsafe` und ohne Windows-Abhängigkeit, damit Teilaufgaben-Zähler (`ProgressIncrement`)
//! und die Unterscheidung zwischen internen Blueprint-Step-Nicknames (`GetMissionStepBP`) und
//! lokalisierten UI-Sätzen (`FTaskData.DisplayName`) plattformübergreifend getestet werden können.

use std::collections::HashMap;

use arcantia_protocol::{MissionEntry, STORY_STEP_NAME_MAX, STORY_TASKS_PER_MISSION_MAX};

/// Prüft, ob `step` wie ein interner UE4-Blueprint-Step-Nickname (z. B. `"M_WEK_01_WakeUp"`,
/// `"MeetAtGate"`, `"Step_02"`) aussieht — im Gegensatz zu lokalisierten UI-Sätzen aus
/// `FTaskData.DisplayName` (die Satz-Leerzeichen, Satzzeichen oder Nicht-ASCII enthalten).
pub fn is_blueprint_step_nickname(step: &str) -> bool {
    !step.is_empty()
        && step != "None"
        && step.len() <= STORY_STEP_NAME_MAX
        && step.trim() == step
        && !step.contains(' ')
        && step
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':' | b'/'))
}

/// Aktualisiert auf dem Gruppenleiter die Liste abgeschlossener Blueprint-Step-Nicknames einer
/// Mission beim Übergang `prev_step -> current_step` (oder Missionsabschluss `status == 4`).
///
/// Lokalisierte UI-Sätze aus `FTaskData.DisplayName` werden ignoriert; es werden ausschließlich
/// echte Step-Identifier übernommen.
pub fn advance_completed_steps(
    prev: Option<&MissionEntry>,
    current_step: &str,
    status: u8,
) -> Vec<String> {
    let mut completed: Vec<String> = prev
        .map(|p| {
            p.completed_tasks
                .iter()
                .filter(|t| is_blueprint_step_nickname(t))
                .cloned()
                .collect()
        })
        .unwrap_or_default();

    if let Some(prev_entry) = prev {
        let prev_step = prev_entry.current_step.trim();
        let step_finished = !prev_step.is_empty()
            && prev_step != "None"
            && (prev_step != current_step || status == 4);
        if step_finished
            && is_blueprint_step_nickname(prev_step)
            && !completed.iter().any(|s| s == prev_step)
        {
            if completed.len() >= STORY_TASKS_PER_MISSION_MAX {
                completed.remove(0);
            }
            completed.push(prev_step.to_owned());
        }
    }

    completed
}

/// Berechnet für `MissionManager::UpdateBlueprintTaskProgressBP` auf einem Mitspieler
/// ausschließlich die **positive Differenz** `inc = progress_num - prev` pro
/// `(mission_id, current_step)`, damit der absolute Zählerstand nicht mehrfach aufaddiert wird.
pub fn next_task_progress_increment(
    applied_progress: &mut HashMap<(String, String), i32>,
    mission_id: &str,
    current_step: &str,
    progress_num: i32,
    progress_goal: i32,
) -> Option<i32> {
    if mission_id.is_empty()
        || !is_blueprint_step_nickname(current_step)
        || progress_goal <= 0
        || progress_num <= 0
    {
        return None;
    }
    let key = (mission_id.to_owned(), current_step.to_owned());
    let prev = applied_progress.get(&key).copied().unwrap_or(0).max(0);
    let inc = progress_num - prev;
    if inc > 0 {
        applied_progress.insert(key, progress_num);
        Some(inc)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_blueprint_step_nicknames_from_localized_ui_sentences() {
        for valid in [
            "MeetAtGate",
            "AttendClasses",
            "M_WEK_01_WakeUp",
            "FIG_01_Step-02.A",
            "Vault:Enter",
        ] {
            assert!(is_blueprint_step_nickname(valid), "{valid}");
        }
        for localized in [
            "",
            "None",
            "Sprich mit Professor Fig.",
            "Defeat the goblins (2/3)",
            "Folge Sebastian!",
            "Parlez à Natsai",
            " LeadingSpace",
        ] {
            assert!(!is_blueprint_step_nickname(localized), "{localized}");
        }
    }

    #[test]
    fn leader_records_previous_step_on_transition_and_strips_ui_display_texts() {
        let prev = MissionEntry {
            mission_id: "COM_01".into(),
            current_step: "AttendClasses".into(),
            completed_tasks: vec![
                "Sprich mit Professor Weasley.".into(),
                "WakeUpInDorm".into(),
            ],
            status: 2,
            ..Default::default()
        };

        // Gleicher Step aktiv -> nur gültige bisherige Steps behalten, UI-Satz verworfen.
        let same = advance_completed_steps(Some(&prev), "AttendClasses", 2);
        assert_eq!(same, vec!["WakeUpInDorm".to_owned()]);

        // Übergang AttendClasses -> MeetAtGate -> AttendClasses rückt in completed_tasks!
        let moved = advance_completed_steps(Some(&prev), "MeetAtGate", 2);
        assert_eq!(
            moved,
            vec!["WakeUpInDorm".to_owned(), "AttendClasses".to_owned()]
        );

        // Abschluss der Mission (status == 4) übernimmt auch den letzten aktiven Step.
        let final_prev = MissionEntry {
            current_step: "MeetAtGate".into(),
            completed_tasks: moved,
            ..prev
        };
        let done = advance_completed_steps(Some(&final_prev), "MeetAtGate", 4);
        assert_eq!(
            done,
            vec![
                "WakeUpInDorm".to_owned(),
                "AttendClasses".to_owned(),
                "MeetAtGate".to_owned(),
            ]
        );
    }

    #[test]
    fn task_progress_emits_only_positive_deltas_per_mission_and_step() {
        let mut applied = HashMap::new();

        // 1/3 -> +1
        assert_eq!(
            next_task_progress_increment(&mut applied, "COM_01", "DuelTargets", 1, 3),
            Some(1)
        );
        // Wiederholtes Delta mit 1/3 -> kein erneutes Inkrement!
        assert_eq!(
            next_task_progress_increment(&mut applied, "COM_01", "DuelTargets", 1, 3),
            None
        );
        // 3/3 -> nur Differenz +2 (nicht +3!)
        assert_eq!(
            next_task_progress_increment(&mut applied, "COM_01", "DuelTargets", 3, 3),
            Some(2)
        );
        // Nächster Step derselben Mission startet unabhängig bei 0 -> 2/5 liefert +2.
        assert_eq!(
            next_task_progress_increment(&mut applied, "COM_01", "NextWave", 2, 5),
            Some(2)
        );
        // Lokalisierter Satz wird abgelehnt.
        assert_eq!(
            next_task_progress_increment(&mut applied, "COM_01", "Besiege 3 Gegner", 2, 3),
            None
        );
    }
}
