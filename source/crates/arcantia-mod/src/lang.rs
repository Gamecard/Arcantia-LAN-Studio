//! Sprachunterstützung (Deutsch & Englisch) für das In-Game-HUD und alle Meldungen von `arcantia-mod`.
//!
//! Der Studio-Launcher schreibt beim Spielstart `lang.txt` (`de` oder `en`) neben `session.json`.
//! Standard ist Deutsch (`de`).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use arcantia_protocol::{PvpMode, Weather};

static IS_EN: AtomicBool = AtomicBool::new(false);

/// Liest `lang.txt` aus dem Arcantia-Datenordner (`de` oder `en`).
pub fn init_from_dir(dir: &Path) {
    let is_en = std::fs::read_to_string(dir.join("lang.txt"))
        .map(|s| s.trim().eq_ignore_ascii_case("en"))
        .unwrap_or(false);
    IS_EN.store(is_en, Ordering::Relaxed);
}

#[inline]
pub fn is_en() -> bool {
    IS_EN.load(Ordering::Relaxed)
}

#[inline]
pub fn t<'a>(de: &'a str, en: &'a str) -> &'a str {
    if is_en() { en } else { de }
}

pub fn weather_label(w: Weather) -> &'static str {
    match w {
        Weather::Clear => t("Klarer Himmel", "Clear sky"),
        Weather::Cloudy => t("Bewölkt", "Cloudy"),
        Weather::Rain => t("Regen", "Rain"),
        Weather::Storm => t("Sturm", "Storm"),
        Weather::Fog => t("Nebel", "Fog"),
        Weather::Snow => t("Schnee", "Snow"),
    }
}

pub fn pvp_label(pvp: PvpMode) -> &'static str {
    match pvp {
        PvpMode::NoPvp => t("Kein PvP", "No PvP"),
        PvpMode::Pvp => "PvP",
        PvpMode::PvpEnforced => "PvP Enforced",
    }
}

pub fn pvp_description(pvp: PvpMode) -> &'static str {
    match pvp {
        PvpMode::NoPvp => t(
            "Spieler können sich nicht gegenseitig angreifen.",
            "Players cannot attack each other.",
        ),
        PvpMode::Pvp => t(
            "Spieler können frei duellieren (ohne PvP-XP).",
            "Players can duel freely without kill XP.",
        ),
        PvpMode::PvpEnforced => t(
            "Offenes PvP: Andere Spieler zu besiegen gibt Erfahrung.",
            "Open PvP: defeating another player grants experience.",
        ),
    }
}

/// Übersetzt portugiesische Meldungen, die der Server über `Notice`, `SpellRejected`,
/// `PurchaseRejected`, `ExperienceGained`, `ItemsReceived`, `Teleported` oder `Kicked` schickt.
pub fn translate_server_text(raw: &str) -> String {
    let s = raw.trim();
    if s.is_empty() {
        return String::new();
    }
    let en = is_en();

    // Exakte oder Präfix-basierte Server-Meldungen
    if let Some(rest) = s.strip_prefix("Você entrou em ") {
        let translated = rest
            .replace(" Área segura.", if en { " Safe zone." } else { " Sichere Zone." })
            .replace(" PvP: desligado.", if en { " PvP: off." } else { " PvP: aus." })
            .replace(" PvP: ligado.", if en { " PvP: on." } else { " PvP: an." })
            .replace(" PvP: ligado, abates valem XP.", if en { " PvP: on (kills grant XP)." } else { " PvP: an (Siege geben XP)." });
        return if en {
            format!("Entered {translated}")
        } else {
            format!("Betreten: {translated}")
        };
    }
    if let Some(rest) = s.strip_prefix("Você saiu de ") {
        return if en {
            format!("Left {rest}")
        } else {
            format!("Verlassen: {rest}")
        };
    }
    if let Some(rest) = s.strip_prefix("Ponto de viagem descoberto: ") {
        return if en {
            format!("Fast-travel point discovered: {rest}")
        } else {
            format!("Schnellreisepunkt entdeckt: {rest}")
        };
    }
    if let Some(rest) = s.strip_prefix("Este teleporte exige o nível ") {
        let lvl = rest.trim_end_matches('.');
        return if en {
            format!("This teleport requires level {lvl}.")
        } else {
            format!("Dieser Teleporter erfordert Stufe {lvl}.")
        };
    }
    if let Some(rest) = s.strip_prefix("derrotou ") {
        return if en {
            format!("defeated {rest}")
        } else {
            format!("{rest} besiegt")
        };
    }
    if let Some(rest) = s.strip_prefix("saque de ") {
        return if en {
            format!("loot from {rest}")
        } else {
            format!("Beute von {rest}")
        };
    }
    if s == "abate em PvP" {
        return t("PvP-Sieg", "PvP kill").to_owned();
    }
    if s == "Chegue mais perto para conversar." {
        return t("Geh näher heran, um zu sprechen.", "Move closer to talk.").to_owned();
    }
    if s.contains("Os comandos estão indisponíveis agora") {
        return t(
            "Befehle sind momentan nicht verfügbar. Bitte erneut versuchen.",
            "Commands are currently unavailable. Please try again.",
        )
        .to_owned();
    }

    // Häufige Ablehnungsgründe (Zauber, Kauf, Türen, Truhen, Chat, Verbindung)
    let out = s
        .replace("ouro insuficiente", t("nicht genug Gold", "not enough gold"))
        .replace("sem estoque", t("nicht auf Lager", "out of stock"))
        .replace("estoque insuficiente", t("nicht genug auf Lager", "insufficient stock"))
        .replace("muito longe", t("zu weit entfernt", "too far away"))
        .replace("fora de alcance", t("außer Reichweite", "out of range"))
        .replace("em recarga", t("noch auf Abklingzeit", "on cooldown"))
        .replace("nível insuficiente", t("Stufe zu niedrig", "level too low"))
        .replace("PvP desligado", t("PvP deaktiviert", "PvP disabled"))
        .replace("área segura", t("sichere Zone", "safe zone"))
        .replace("Área segura", t("Sichere Zone", "Safe zone"))
        .replace("você está derrotado", t("du bist besiegt", "you are defeated"))
        .replace("alvo inválido", t("ungültiges Ziel", "invalid target"))
        .replace("feitiço desconhecido", t("unbekannter Zauber", "unknown spell"))
        .replace("item desconhecido", t("unbekanntes Item", "unknown item"))
        .replace("inventário cheio", t("Inventar voll", "inventory full"))
        .replace("porta trancada", t("Tür verschlossen", "door locked"))
        .replace("baú já saqueado", t("Truhe bereits geplündert", "chest already looted"))
        .replace("mensagem vazia", t("leere Nachricht", "empty message"))
        .replace("mensagem excede", t("Nachricht überschreitet", "message exceeds"))
        .replace("caracteres", t("Zeichen", "characters"))
        .replace("falha ao conectar", t("Verbindung fehlgeschlagen", "connection failed"))
        .replace("conexão perdida", t("Verbindung verloren", "connection lost"))
        .replace("tempo esgotado", t("Zeitüberschreitung", "timed out"))
        .replace("servidor cheio", t("Server voll", "server full"))
        .replace("sessão inválida ou expirada", t("Sitzung abgelaufen — bitte im Launcher neu anmelden", "session expired — please sign in again in the launcher"))
        .replace("você está banido deste servidor", t("Du bist auf diesem Server gesperrt", "You are banned from this server"))
        .replace("crie seu personagem no launcher antes de jogar", t("Bitte erstelle zuerst deinen Charakter im Launcher", "Please create your character in the launcher first"));

    out
}
