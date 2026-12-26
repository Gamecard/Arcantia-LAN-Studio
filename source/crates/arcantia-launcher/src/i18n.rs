//! Sprachunterstützung (DE / EN / PT) für den Arcantia-Launcher.

use arcantia_protocol::{Gender, House, PvpMode};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    #[default]
    De,
    En,
    Pt,
}

impl Lang {
    pub const ALL: [Lang; 3] = [Lang::De, Lang::En, Lang::Pt];

    pub fn code(self) -> &'static str {
        match self {
            Lang::De => "DE",
            Lang::En => "EN",
            Lang::Pt => "PT",
        }
    }

    pub fn pick<'a>(self, de: &'a str, en: &'a str, pt: &'a str) -> &'a str {
        match self {
            Lang::De => de,
            Lang::En => en,
            Lang::Pt => pt,
        }
    }

    pub fn house(self, h: House) -> &'static str {
        match (self, h) {
            (_, House::Unknown) => "—",
            (Lang::Pt, House::Gryffindor) => "Grifinória",
            (Lang::Pt, House::Hufflepuff) => "Lufa-Lufa",
            (Lang::Pt, House::Ravenclaw) => "Corvinal",
            (Lang::Pt, House::Slytherin) => "Sonserina",
            (_, House::Gryffindor) => "Gryffindor",
            (_, House::Hufflepuff) => "Hufflepuff",
            (_, House::Ravenclaw) => "Ravenclaw",
            (_, House::Slytherin) => "Slytherin",
        }
    }

    pub fn gender(self, g: Gender) -> &'static str {
        match (self, g) {
            (_, Gender::Unknown) => "—",
            (Lang::De, Gender::Male) => "Zauberer",
            (Lang::De, Gender::Female) => "Hexe",
            (Lang::En, Gender::Male) => "Wizard",
            (Lang::En, Gender::Female) => "Witch",
            (Lang::Pt, Gender::Male) => "Bruxo",
            (Lang::Pt, Gender::Female) => "Bruxa",
        }
    }

    pub fn pvp_label(self, mode: PvpMode) -> &'static str {
        match (self, mode) {
            (Lang::De, PvpMode::NoPvp) => "Kein PvP",
            (Lang::En, PvpMode::NoPvp) => "No PvP",
            (Lang::Pt, PvpMode::NoPvp) => "Sem PvP",
            (_, PvpMode::Pvp) => "PvP",
            (_, PvpMode::PvpEnforced) => "PvP Enforced",
        }
    }

    pub fn pvp_desc(self, mode: PvpMode) -> &'static str {
        match (self, mode) {
            (Lang::De, PvpMode::NoPvp) => "Spieler können sich gegenseitig nicht angreifen.",
            (Lang::De, PvpMode::Pvp) => "Freie Duelle ohne Belohnung.",
            (Lang::De, PvpMode::PvpEnforced) => "Freier Kampf mit EP-Belohnung bei Siegen.",
            (Lang::En, PvpMode::NoPvp) => "Players cannot attack each other.",
            (Lang::En, PvpMode::Pvp) => "Free duels with no reward.",
            (Lang::En, PvpMode::PvpEnforced) => "Open combat with XP rewards on defeat.",
            (Lang::Pt, _) => mode.description(),
        }
    }

    pub fn steps(self) -> [&'static str; 5] {
        match self {
            Lang::De => [
                "Spiel gestartet",
                "Mod geladen",
                "Mit Server verbunden",
                "Welt geladen",
                "Im Spiel auf dem Server",
            ],
            Lang::En => [
                "Game launched",
                "Mod loaded",
                "Connected to server",
                "World loaded",
                "Playing on server",
            ],
            Lang::Pt => crate::entry::STEPS,
        }
    }

    pub fn ping_label(self, ms: u128) -> String {
        let q = match (self, ms) {
            (Lang::De, 0..=79) => "sehr gut",
            (Lang::De, 80..=159) => "gut",
            (Lang::De, _) => "hoch",
            (Lang::En, 0..=79) => "great",
            (Lang::En, 80..=159) => "good",
            (Lang::En, _) => "high",
            (Lang::Pt, 0..=79) => "ótimo",
            (Lang::Pt, 80..=159) => "bom",
            (Lang::Pt, _) => "alto",
        };
        format!("{ms} ms · {q}")
    }
}
