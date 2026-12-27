//! Lokale Speicherung der Zauber-Slots pro Server & Charakter (`spell_slots.json`).
//!
//! Da Arcantia das lokale Hogwarts-Legacy-Savegame im Multiplayer absichtlich blockiert
//! (`SaveManager.AddBlockRequest`), merkt sich das Spiel geänderte Zauber-Slots sonst nicht.
//! Diese Datei speichert die komplette Belegung (Gruppen 0..3, Slots 0..3) getrennt pro
//! Server & Charakter in `%LOCALAPPDATA%\arcantia\data\spell_slots.json`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use tracing::warn;

use crate::sync::loadout::SpellSlot;

const FILE_NAME: &str = "spell_slots.json";

fn file_path(dir: &Path) -> PathBuf {
    dir.join(FILE_NAME)
}

pub fn profile_key(server_name: &str, nickname: &str) -> String {
    format!(
        "{}|{}",
        server_name.trim().to_lowercase(),
        nickname.trim().to_lowercase()
    )
}

fn read_all(dir: &Path) -> BTreeMap<String, Vec<SpellSlot>> {
    let path = file_path(dir);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return BTreeMap::new();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

pub fn load(dir: &Path, server_name: &str, nickname: &str) -> Vec<SpellSlot> {
    if nickname.trim().is_empty() {
        return Vec::new();
    }
    let key = profile_key(server_name, nickname);
    let mut slots = read_all(dir).remove(&key).unwrap_or_default();
    slots.retain(|s| s.group < 8 && s.slot < 4 && s.action < 4 && !s.spell.trim().is_empty());
    slots.sort();
    slots.dedup_by(|a, b| a.group == b.group && a.slot == b.slot && a.action == b.action);
    slots
}

pub fn save(dir: &Path, server_name: &str, nickname: &str, slots: &[SpellSlot]) {
    if nickname.trim().is_empty() || slots.is_empty() {
        return;
    }
    let mut all = read_all(dir);
    let key = profile_key(server_name, nickname);
    let mut clean: Vec<SpellSlot> = slots
        .iter()
        .filter(|s| s.group < 8 && s.slot < 4 && s.action < 4 && !s.spell.trim().is_empty())
        .cloned()
        .collect();
    if clean.is_empty() {
        return;
    }
    clean.sort();
    clean.dedup_by(|a, b| a.group == b.group && a.slot == b.slot && a.action == b.action);
    all.insert(key, clean);

    let path = file_path(dir);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match serde_json::to_string_pretty(&all) {
        Ok(json) => {
            let tmp = path.with_extension("json.tmp");
            if let Err(e) = std::fs::write(&tmp, &json) {
                warn!("spell_slots.json konnte nicht geschrieben werden: {e}");
                return;
            }
            if std::fs::rename(&tmp, &path).is_err() {
                // Auf Windows schlägt rename über existierende Datei ggf. fehl -> fallback.
                let _ = std::fs::write(&path, &json);
                let _ = std::fs::remove_file(&tmp);
            }
        }
        Err(e) => warn!("spell_slots.json Serialisierungsfehler: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_per_character_and_server() {
        let dir = std::env::temp_dir().join(format!("arcantia-slots-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let alice = vec![
            SpellSlot {
                group: 0,
                slot: 0,
                action: 0,
                spell: "Confringo".into(),
            },
            SpellSlot {
                group: 0,
                slot: 2,
                action: 0,
                spell: "Lumos".into(),
            },
            SpellSlot {
                group: 1,
                slot: 1,
                action: 2,
                spell: "Accio".into(),
            },
        ];
        let bob = vec![SpellSlot {
            group: 0,
            slot: 0,
            action: 0,
            spell: "Incendio".into(),
        }];

        save(&dir, "Hogwarts LAN", "Alice", &alice);
        save(&dir, "Hogwarts LAN", "Bob", &bob);

        assert_eq!(load(&dir, "Hogwarts LAN", "Alice"), alice);
        assert_eq!(load(&dir, "Hogwarts LAN", "Bob"), bob);
        assert!(load(&dir, "Anderer Server", "Alice").is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
