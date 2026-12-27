//! Offenes Mehrsprachen-System (`DE`, `EN`, `FR`, `ES`, `PT`, `IT` + beliebige externe
//! `locales/<sprache>.toml`-Dateien ohne Neukompilierung) für das In-Game-HUD, native Popups
//! und alle Server-Meldungen von `arcantia-mod`.
//!
//! Der Studio-Launcher schreibt beim Spielstart `lang.txt` (z. B. `de`, `en`, `fr`, `es`, `pt`, `it`)
//! neben `session.json`. Zusätzlich kann im Ordner `<arcantia_data_dir>/locales/<lang>.toml` eine
//! einfache `Schlüssel = "Übersetzung"`-Datei abgelegt werden, die eingebaute Texte überschreibt
//! oder komplett neue Sprachen (z. B. `nl.toml`, `sv.toml`) ergänzt.
//! Fallback-Kette überall: `Zielsprache → Englisch (en) → Deutsch (de)`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{OnceLock, RwLock};

use arcantia_protocol::{PvpMode, Weather};

#[derive(Default)]
struct LocaleState {
    lang: String,
    overrides: HashMap<String, &'static str>,
}

fn state() -> &'static RwLock<LocaleState> {
    static STATE: OnceLock<RwLock<LocaleState>> = OnceLock::new();
    STATE.get_or_init(|| {
        RwLock::new(LocaleState {
            lang: "de".to_owned(),
            overrides: HashMap::new(),
        })
    })
}

/// Liest `lang.txt` sowie optional `locales/<lang>.toml` aus dem Arcantia-Datenordner.
pub fn init_from_dir(dir: &Path) {
    let raw = std::fs::read_to_string(dir.join("lang.txt")).unwrap_or_else(|_| "de".to_owned());
    let lang = arcantia_protocol::normalize_lang(&raw);
    let mut overrides = HashMap::new();
    let locale_file = dir.join("locales").join(format!("{lang}.toml"));
    if let Ok(content) = std::fs::read_to_string(&locale_file)
        && let Ok(table) = toml::from_str::<toml::map::Map<String, toml::Value>>(&content)
    {
        for (k, v) in table {
            if let Some(s) = v.as_str() {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    let leaked: &'static str = Box::leak(trimmed.to_owned().into_boxed_str());
                    overrides.insert(k, leaked);
                }
            }
        }
    }
    if let Ok(mut guard) = state().write() {
        guard.lang = lang;
        guard.overrides = overrides;
    }
}

/// Aktiver normalisierter Sprachcode (`"de"`, `"en"`, `"fr"`, `"es"`, `"pt"`, `"it"`, ...).
pub fn current_lang() -> String {
    state()
        .read()
        .map(|g| {
            if g.lang.is_empty() {
                "de".to_owned()
            } else {
                g.lang.clone()
            }
        })
        .unwrap_or_else(|_| "de".to_owned())
}

#[inline]
pub fn is_en() -> bool {
    current_lang() != "de"
}

/// Übersetzt eine feste UI-Phrase anhand der aktiven Sprache (`locales/<lang>.toml` → eingebaute
/// Sprache `de`/`en`/`fr`/`es`/`pt`/`it` → Fallback `en` → `de`).
pub fn t<'a>(de: &'a str, en: &'a str) -> &'a str {
    if let Ok(guard) = state().read() {
        let lang = if guard.lang.is_empty() {
            "de"
        } else {
            guard.lang.as_str()
        };
        if let Some(&custom) = guard.overrides.get(en).or_else(|| guard.overrides.get(de)) {
            return custom;
        }
        return translate_phrase_for(lang, de, en);
    }
    de
}

pub fn translate_phrase_for<'a>(lang: &str, de: &'a str, en: &'a str) -> &'a str {
    match lang {
        "de" => de,
        "en" => en,
        "fr" => builtin_fr(en).unwrap_or(en),
        "es" => builtin_es(en).unwrap_or(en),
        "pt" => builtin_pt(en).unwrap_or(en),
        "it" => builtin_it(en).unwrap_or(en),
        _ => en,
    }
}

/// Wählt aus einem optional mehrsprachigen Server-Text (`"DE :: en: EN :: fr: FR ..."`) die
/// aktive Client-Sprache mit Fallback `Zielsprache → Englisch → Deutsch`.
#[inline]
pub fn localize(raw: &str) -> String {
    let lang = current_lang();
    arcantia_protocol::localize_multilingual(raw, &lang).to_owned()
}

pub fn weather_label(w: Weather) -> &'static str {
    weather_label_for(&current_lang(), w)
}

pub fn weather_label_for(lang: &str, w: Weather) -> &'static str {
    match (lang, w) {
        ("de", Weather::Clear) => "Klarer Himmel",
        ("de", Weather::Cloudy) => "Bewölkt",
        ("de", Weather::Rain) => "Regen",
        ("de", Weather::Storm) => "Sturm",
        ("de", Weather::Fog) => "Nebel",
        ("de", Weather::Snow) => "Schnee",
        ("fr", Weather::Clear) => "Ciel dégagé",
        ("fr", Weather::Cloudy) => "Nuageux",
        ("fr", Weather::Rain) => "Pluie",
        ("fr", Weather::Storm) => "Tempête",
        ("fr", Weather::Fog) => "Brouillard",
        ("fr", Weather::Snow) => "Neige",
        ("es", Weather::Clear) => "Cielo despejado",
        ("es", Weather::Cloudy) => "Nublado",
        ("es", Weather::Rain) => "Lluvia",
        ("es", Weather::Storm) => "Tormenta",
        ("es", Weather::Fog) => "Niebla",
        ("es", Weather::Snow) => "Nieve",
        ("pt", Weather::Clear) => "Céu limpo",
        ("pt", Weather::Cloudy) => "Nublado",
        ("pt", Weather::Rain) => "Chuva",
        ("pt", Weather::Storm) => "Tempestade",
        ("pt", Weather::Fog) => "Neblina",
        ("pt", Weather::Snow) => "Neve",
        ("it", Weather::Clear) => "Cielo sereno",
        ("it", Weather::Cloudy) => "Nuvoloso",
        ("it", Weather::Rain) => "Pioggia",
        ("it", Weather::Storm) => "Tempesta",
        ("it", Weather::Fog) => "Nebbia",
        ("it", Weather::Snow) => "Neve",
        (_, Weather::Clear) => "Clear sky",
        (_, Weather::Cloudy) => "Cloudy",
        (_, Weather::Rain) => "Rain",
        (_, Weather::Storm) => "Storm",
        (_, Weather::Fog) => "Fog",
        (_, Weather::Snow) => "Snow",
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

// --- Dynamische Format-Helfer für HUD & Native Popups ---

pub fn fmt_reconnecting(attempt: u32, secs: u64) -> String {
    match current_lang().as_str() {
        "de" => format!("Neuverbindung #{attempt} ({secs}s)"),
        "fr" => format!("Reconnexion #{attempt} ({secs}s)"),
        "es" => format!("Reconectando #{attempt} ({secs}s)"),
        "pt" => format!("Reconectando #{attempt} ({secs}s)"),
        "it" => format!("Riconnessione #{attempt} ({secs}s)"),
        _ => format!("Reconnecting #{attempt} ({secs}s)"),
    }
}

pub fn fmt_level_badge(level: u32) -> String {
    match current_lang().as_str() {
        "de" => format!("St. {level}"),
        "fr" | "es" => format!("Niv. {level}"),
        "pt" => format!("Nv. {level}"),
        "it" => format!("Liv. {level}"),
        _ => format!("Lv. {level}"),
    }
}

pub fn fmt_shop_footer(gold: u64) -> String {
    match current_lang().as_str() {
        "de" => format!("1–9 kaufen  ·  Esc schließt  ·  du hast {gold} Gold"),
        "fr" => format!("1–9 acheter  ·  Esc fermer  ·  vous avez {gold} Or"),
        "es" => format!("1–9 comprar  ·  Esc cerrar  ·  tienes {gold} Oro"),
        "pt" => format!("1–9 comprar  ·  Esc fechar  ·  você tem {gold} Ouro"),
        "it" => format!("1–9 compra  ·  Esc chiudi  ·  hai {gold} Oro"),
        _ => format!("1–9 buy  ·  Esc close  ·  you have {gold} Gold"),
    }
}

pub fn fmt_level_up(level: u32) -> String {
    match current_lang().as_str() {
        "de" => format!("Du hast Stufe {level} erreicht!"),
        "fr" => format!("Vous avez atteint le niveau {level} !"),
        "es" => format!("¡Has alcanzado el nivel {level}!"),
        "pt" => format!("Você alcançou o nível {level}!"),
        "it" => format!("Hai raggiunto il livello {level}!"),
        _ => format!("You reached level {level}!"),
    }
}

pub fn fmt_hp_loss(amount: f32, by: &str) -> String {
    match current_lang().as_str() {
        "de" => format!("-{amount} Leben{by}"),
        "fr" => format!("-{amount} PV{by}"),
        "es" | "pt" | "it" => format!("-{amount} PV{by}"),
        _ => format!("-{amount} HP{by}"),
    }
}

pub fn fmt_damage_dealt(amount: f32, name: &str) -> String {
    match current_lang().as_str() {
        "de" => format!("{amount} Schaden an {name}"),
        "fr" => format!("{amount} dégâts à {name}"),
        "es" => format!("{amount} de daño a {name}"),
        "pt" => format!("{amount} de dano em {name}"),
        "it" => format!("{amount} danni a {name}"),
        _ => format!("{amount} damage to {name}"),
    }
}

pub fn fmt_you_defeated(by: &str) -> String {
    match current_lang().as_str() {
        "de" => format!("Du wurdest besiegt{by}"),
        "fr" => format!("Vous avez été vaincu{by}"),
        "es" => format!("Has sido derrotado{by}"),
        "pt" => format!("Você foi derrotado{by}"),
        "it" => format!("Sei stato sconfitto{by}"),
        _ => format!("You were defeated{by}"),
    }
}

pub fn fmt_actor_defeated(name: &str, by: &str) -> String {
    match current_lang().as_str() {
        "de" => format!("{name} wurde besiegt{by}"),
        "fr" => format!("{name} a été vaincu{by}"),
        "es" => format!("{name} fue derrotado{by}"),
        "pt" => format!("{name} foi derrotado{by}"),
        "it" => format!("{name} è stato sconfitto{by}"),
        _ => format!("{name} was defeated{by}"),
    }
}

pub fn fmt_purchased(quantity: u32, name: &str, total_price: u64) -> String {
    match current_lang().as_str() {
        "de" => format!("Gekauft: {quantity}× {name} für {total_price} Gold"),
        "fr" => format!("Acheté : {quantity}× {name} pour {total_price} Or"),
        "es" => format!("Comprado: {quantity}× {name} por {total_price} Oro"),
        "pt" => format!("Comprado: {quantity}× {name} por {total_price} Ouro"),
        "it" => format!("Acquistato: {quantity}× {name} per {total_price} Oro"),
        _ => format!("Purchased: {quantity}× {name} for {total_price} Gold"),
    }
}

pub fn fmt_popup_offers_header(gold: u64) -> String {
    match current_lang().as_str() {
        "de" => format!("— Angebote  (Dein Gold: {gold}) —"),
        "fr" => format!("— Offres  (Votre Or : {gold}) —"),
        "es" => format!("— Ofertas  (Tu Oro: {gold}) —"),
        "pt" => format!("— Ofertas  (Seu Ouro: {gold}) —"),
        "it" => format!("— Offerte  (Il tuo Oro: {gold}) —"),
        _ => format!("— Offers  (Your Gold: {gold}) —"),
    }
}

pub fn fmt_popup_stock(stock: u32) -> String {
    match current_lang().as_str() {
        "de" => format!("  (Vorrat: {stock})"),
        "fr" => format!("  (Stock : {stock})"),
        "es" => format!("  (Reserva: {stock})"),
        "pt" => format!("  (Estoque: {stock})"),
        "it" => format!("  (Scorta: {stock})"),
        _ => format!("  (Stock: {stock})"),
    }
}

pub fn fmt_popup_buy_hint(count: usize) -> String {
    match (current_lang().as_str(), count) {
        ("de", 1) => "Taste 1 zum Kaufen  ·  OK / Esc zum Schließen".to_owned(),
        ("de", n) => format!("Taste 1–{n} zum Kaufen  ·  OK / Esc zum Schließen"),
        ("fr", 1) => "Touche 1 pour acheter  ·  OK / Esc pour fermer".to_owned(),
        ("fr", n) => format!("Touches 1–{n} pour acheter  ·  OK / Esc pour fermer"),
        ("es", 1) => "Pulsa 1 para comprar  ·  OK / Esc para cerrar".to_owned(),
        ("es", n) => format!("Pulsa 1–{n} para comprar  ·  OK / Esc para cerrar"),
        ("pt", 1) => "Tecla 1 para comprar  ·  OK / Esc para fechar".to_owned(),
        ("pt", n) => format!("Teclas 1–{n} para comprar  ·  OK / Esc para fechar"),
        ("it", 1) => "Premi 1 per comprare  ·  OK / Esc per chiudere".to_owned(),
        ("it", n) => format!("Premi 1–{n} per comprare  ·  OK / Esc per chiudere"),
        (_, 1) => "Press 1 to buy  ·  OK / Esc to close".to_owned(),
        (_, n) => format!("Press 1–{n} to buy  ·  OK / Esc to close"),
    }
}

/// Übersetzt Server-Meldungen (`Notice`, `SpellRejected`, `PurchaseRejected`, `ExperienceGained`,
/// `ItemsReceived`, `Teleported`, `Kicked`) in die aktive Client-Sprache.
pub fn translate_server_text(raw: &str) -> String {
    translate_server_text_for(&current_lang(), raw)
}

pub fn translate_server_text_for(lang: &str, raw: &str) -> String {
    let s = raw.trim();
    if s.is_empty() {
        return String::new();
    }
    let tr = |de, en| translate_phrase_for(lang, de, en);

    if let Some(rest) = s.strip_prefix("Você entrou em ") {
        let (zone_part, rule_part) = match rest.find(". ") {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest.trim_end_matches('.'), "."),
        };
        let zone_local = arcantia_protocol::localize_multilingual(zone_part, lang);
        let rule_translated = rule_part
            .replace(" Área segura.", &format!(" {}.", tr("Sichere Zone", "Safe zone")))
            .replace(" PvP: desligado.", &format!(" {}.", tr("PvP: deaktiviert", "PvP: disabled")))
            .replace(" PvP: ligado.", &format!(" {}.", tr("PvP: aktiv", "PvP: enabled")))
            .replace(
                " PvP: ligado, abates valem XP.",
                &format!(" {}.", tr("PvP: aktiv (Siege geben XP)", "PvP: enabled (kills grant XP)")),
            );
        return match lang {
            "de" => format!("Betreten: {zone_local}{rule_translated}"),
            "fr" => format!("Entrée dans {zone_local}{rule_translated}"),
            "es" => format!("Entraste en {zone_local}{rule_translated}"),
            "pt" => format!("Você entrou em {zone_local}{rule_translated}"),
            "it" => format!("Ingresso in {zone_local}{rule_translated}"),
            _ => format!("Entered {zone_local}{rule_translated}"),
        };
    }
    if let Some(rest) = s.strip_prefix("Você saiu de ") {
        let has_dot = rest.ends_with('.');
        let zone_local = arcantia_protocol::localize_multilingual(rest.trim_end_matches('.'), lang);
        let dot = if has_dot { "." } else { "" };
        return match lang {
            "de" => format!("Verlassen: {zone_local}{dot}"),
            "fr" => format!("Sortie de {zone_local}{dot}"),
            "es" => format!("Saliste de {zone_local}{dot}"),
            "pt" => format!("Você saiu de {zone_local}{dot}"),
            "it" => format!("Uscita da {zone_local}{dot}"),
            _ => format!("Left {zone_local}{dot}"),
        };
    }
    if let Some(rest) = s.strip_prefix("Ponto de viagem descoberto: ") {
        let wp_local = arcantia_protocol::localize_multilingual(rest, lang);
        return match lang {
            "de" => format!("Schnellreisepunkt entdeckt: {wp_local}"),
            "fr" => format!("Point de voyage rapide découvert : {wp_local}"),
            "es" => format!("Punto de viaje rápido descubierto: {wp_local}"),
            "pt" => format!("Ponto de viagem rápida descoberto: {wp_local}"),
            "it" => format!("Punto di viaggio rapido scoperto: {wp_local}"),
            _ => format!("Fast-travel point discovered: {wp_local}"),
        };
    }
    if let Some(rest) = s.strip_prefix("Este teleporte exige o nível ") {
        let lvl = rest.trim_end_matches('.');
        return match lang {
            "de" => format!("Dieser Teleporter erfordert Stufe {lvl}."),
            "fr" => format!("Ce téléporteur requiert le niveau {lvl}."),
            "es" => format!("Este teletransporte requiere nivel {lvl}."),
            "pt" => format!("Este teleporte exige o nível {lvl}."),
            "it" => format!("Questo teletrasporto richiede il livello {lvl}."),
            _ => format!("This teleport requires level {lvl}."),
        };
    }
    if let Some(rest) = s.strip_prefix("derrotou ") {
        let who = arcantia_protocol::localize_multilingual(rest, lang);
        return match lang {
            "de" => format!("{who} besiegt"),
            "fr" => format!("{who} vaincu"),
            "es" => format!("derrotaste a {who}"),
            "pt" => format!("derrotou {who}"),
            "it" => format!("sconfitto {who}"),
            _ => format!("defeated {who}"),
        };
    }
    if let Some(rest) = s.strip_prefix("saque de ") {
        let who = arcantia_protocol::localize_multilingual(rest, lang);
        return match lang {
            "de" => format!("Beute von {who}"),
            "fr" => format!("butin de {who}"),
            "es" => format!("botín de {who}"),
            "pt" => format!("saque de {who}"),
            "it" => format!("bottino di {who}"),
            _ => format!("loot from {who}"),
        };
    }

    let localized = arcantia_protocol::localize_multilingual(s, lang).to_owned();
    let s = localized.as_str();

    if s == "abate em PvP" {
        return tr("PvP-Sieg", "PvP kill").to_owned();
    }
    if s == "Chegue mais perto para conversar." {
        return tr("Geh näher heran, um zu sprechen.", "Move closer to talk.").to_owned();
    }
    if s.contains("Os comandos estão indisponíveis agora") {
        return tr(
            "Befehle sind momentan nicht verfügbar. Bitte erneut versuchen.",
            "Commands are currently unavailable. Please try again.",
        )
        .to_owned();
    }

    s.replace("ouro insuficiente", tr("nicht genug Gold", "not enough gold"))
        .replace("sem estoque", tr("nicht auf Lager", "out of stock"))
        .replace("estoque insuficiente", tr("nicht genug auf Lager", "insufficient stock"))
        .replace("muito longe", tr("zu weit entfernt", "too far away"))
        .replace("fora de alcance", tr("außer Reichweite", "out of range"))
        .replace("em recarga", tr("noch auf Abklingzeit", "on cooldown"))
        .replace("nível insuficiente", tr("Stufe zu niedrig", "level too low"))
        .replace("PvP desligado", tr("PvP deaktiviert", "PvP disabled"))
        .replace("área segura", tr("sichere Zone", "safe zone"))
        .replace("Área segura", tr("Sichere Zone", "Safe zone"))
        .replace("você está derrotado", tr("du bist besiegt", "you are defeated"))
        .replace("alvo inválido", tr("ungültiges Ziel", "invalid target"))
        .replace("feitiço desconhecido", tr("unbekannter Zauber", "unknown spell"))
        .replace("item desconhecido", tr("unbekanntes Item", "unknown item"))
        .replace("inventário cheio", tr("Inventar voll", "inventory full"))
        .replace("porta trancada", tr("Tür verschlossen", "door locked"))
        .replace("baú já saqueado", tr("Truhe bereits geplündert", "chest already looted"))
        .replace("mensagem vazia", tr("leere Nachricht", "empty message"))
        .replace("mensagem excede", tr("Nachricht überschreitet", "message exceeds"))
        .replace("caracteres", tr("Zeichen", "characters"))
        .replace("falha ao conectar", tr("Verbindung fehlgeschlagen", "connection failed"))
        .replace("conexão perdida", tr("Verbindung verloren", "connection lost"))
        .replace("tempo esgotado", tr("Zeitüberschreitung", "timed out"))
        .replace("servidor cheio", tr("Server voll", "server full"))
        .replace(
            "sessão inválida ou expirada",
            tr(
                "Sitzung abgelaufen — bitte im Launcher neu anmelden",
                "session expired — please sign in again in the launcher",
            ),
        )
        .replace(
            "você está banido deste servidor",
            tr(
                "Du bist auf diesem Server gesperrt",
                "You are banned from this server",
            ),
        )
        .replace(
            "crie seu personagem no launcher antes de jogar",
            tr(
                "Bitte erstelle zuerst deinen Charakter im Launcher",
                "Please create your character in the launcher first",
            ),
        )
}

fn builtin_fr(en: &str) -> Option<&'static str> {
    Some(match en {
        "Session ticket not found — please launch via the Arcantia Launcher" => {
            "Ticket de session introuvable — veuillez lancer via le lanceur Arcantia"
        }
        "Session ticket expired — please click PLAY again in the launcher" => {
            "Ticket de session expiré — veuillez recliquer sur JOUER dans le lanceur"
        }
        "Talk to" => "Parler à",
        "Leaving" => "Sortie de",
        "Server rules active" => "Règles du serveur actives",
        "Not connected to server" => "Non connecté au serveur",
        "Message not sent" => "Message non envoyé",
        "Lv" => "Niv",
        "Connecting..." => "Connexion...",
        "Disconnected" => "Déconnecté",
        "Wizard" => "Sorcier",
        "WIZARD DUEL ACTIVE" => "DUEL DE SORCIERS ACTIF",
        "Down" => "Vaincu",
        "You" => "Vous",
        "Enter send · Esc cancel" => "Entrée envoyer · Esc annuler",
        "and" => "et",
        "Only you are here" => "Vous êtes seul ici",
        "Players" => "Joueurs",
        "Gold" => "Or",
        "Inventory empty" => "Inventaire vide",
        "Inventory" => "Inventaire",
        "YOU WERE DEFEATED" => "VOUS AVEZ ÉTÉ VAINCU",
        "to respawn" => "pour réapparaître",
        "Fast Travel" | "Fast travel" => "Voyage rapide",
        "of" => "sur",
        "Stock" => "Stock",
        "Esc to close" => "Esc pour fermer",
        "Safe zone" => "Zone sûre",
        "safe zone" => "zone sûre",
        "PvP: disabled" => "JcJ : désactivé",
        "PvP: enabled" => "JcJ : activé",
        "PvP: enabled (kills grant XP)" => "JcJ : activé (victoires donnent XP)",
        "No PvP" => "Sans JcJ",
        "Players cannot attack each other." => "Les joueurs ne peuvent pas s'attaquer.",
        "Players can duel freely without kill XP." => "Duels libres entre joueurs (sans XP).",
        "Open PvP: defeating another player grants experience." => {
            "JcJ ouvert : vaincre un autre joueur rapporte de l'expérience."
        }
        "Online on server" => "En ligne sur le serveur",
        "Loading Hogwarts world..." => "Chargement du monde de Poudlard...",
        "Saving character..." => "Sauvegarde du personnage...",
        "Captured character appearance is invalid" => "Apparence du personnage invalide",
        "Character saved on server" => "Personnage enregistré sur le serveur",
        "Server rejected character look" => "Apparence refusée par le serveur",
        "Mod loaded in Hogwarts Legacy" => "Mod chargé dans Hogwarts Legacy",
        "Session ended" => "Session terminée",
        "Connecting to" => "Connexion à",
        "Waiting for game engine..." => "Attente du moteur de jeu...",
        "Reconnected to server" => "Reconnecté au serveur",
        "Reconnected" => "Reconnecté",
        "Combat mode" => "Mode de combat",
        "joined" => "a rejoint la partie",
        "left" => "a quitté la partie",
        "Removed from server" => "Retiré du serveur",
        "level" => "niveau",
        "total" => "total",
        "by" => "par",
        "You respawned" => "Vous êtes réapparu",
        "Received" => "Reçu",
        "Purchase declined" => "Achat refusé",
        "Weather" => "Météo",
        "Connection lost" | "connection lost" => "Connexion perdue",
        "reconnecting..." => "reconnexion...",
        "Object" => "Objet",
        "Open door" => "Ouvrir la porte",
        "Close door" => "Fermer la porte",
        "Unlock door" => "Déverrouiller la porte",
        "Open chest" => "Ouvrir le coffre",
        "Use" => "Utiliser",
        "PvP kill" => "Victoire JcJ",
        "Move closer to talk." => "Approchez-vous pour parler.",
        "Commands are currently unavailable. Please try again." => {
            "Les commandes sont indisponibles pour le moment."
        }
        "not enough gold" => "pas assez d'or",
        "out of stock" => "rupture de stock",
        "insufficient stock" => "stock insuffisant",
        "too far away" => "trop loin",
        "out of range" => "hors de portée",
        "on cooldown" => "en recharge",
        "level too low" => "niveau insuffisant",
        "PvP disabled" => "JcJ désactivé",
        "you are defeated" => "vous êtes vaincu",
        "invalid target" => "cible invalide",
        "unknown spell" => "sort inconnu",
        "unknown item" => "objet inconnu",
        "inventory full" => "inventaire plein",
        "door locked" => "porte verrouillée",
        "chest already looted" => "coffre déjà fouillé",
        "empty message" => "message vide",
        "message exceeds" => "le message dépasse",
        "characters" => "caractères",
        "connection failed" => "échec de connexion",
        "timed out" => "délai dépassé",
        "server full" => "serveur complet",
        "session expired — please sign in again in the launcher" => {
            "session expirée — reconnectez-vous dans le lanceur"
        }
        "You are banned from this server" => "Vous êtes banni de ce serveur",
        "Please create your character in the launcher first" => {
            "Veuillez d'abord créer votre personnage dans le lanceur"
        }
        _ => return None,
    })
}

fn builtin_es(en: &str) -> Option<&'static str> {
    Some(match en {
        "Session ticket not found — please launch via the Arcantia Launcher" => {
            "Ticket de sesión no encontrado — inicia desde el lanzador Arcantia"
        }
        "Session ticket expired — please click PLAY again in the launcher" => {
            "Ticket de sesión caducado — pulsa JUGAR de nuevo en el lanzador"
        }
        "Talk to" => "Hablar con",
        "Leaving" => "Saliendo de",
        "Server rules active" => "Reglas del servidor activas",
        "Not connected to server" => "Sin conexión al servidor",
        "Message not sent" => "Mensaje no enviado",
        "Lv" => "Niv",
        "Connecting..." => "Conectando...",
        "Disconnected" => "Desconectado",
        "Wizard" => "Mago",
        "WIZARD DUEL ACTIVE" => "DUELO MÁGICO ACTIVO",
        "Down" => "Caído",
        "You" => "Tú",
        "Enter send · Esc cancel" => "Enter enviar · Esc cancelar",
        "and" => "y",
        "Only you are here" => "Solo estás tú aquí",
        "Players" => "Jugadores",
        "Gold" => "Oro",
        "Inventory empty" => "Inventario vacío",
        "Inventory" => "Inventario",
        "YOU WERE DEFEATED" => "HAS SIDO DERROTADO",
        "to respawn" => "para reaparecer",
        "Fast Travel" | "Fast travel" => "Viaje rápido",
        "of" => "de",
        "Stock" => "Reserva",
        "Esc to close" => "Esc para cerrar",
        "Safe zone" => "Zona segura",
        "safe zone" => "zona segura",
        "PvP: disabled" => "JcJ: desactivado",
        "PvP: enabled" => "JcJ: activado",
        "PvP: enabled (kills grant XP)" => "JcJ: activado (victorias dan XP)",
        "No PvP" => "Sin JcJ",
        "Players cannot attack each other." => "Los jugadores no pueden atacarse entre sí.",
        "Players can duel freely without kill XP." => "Duelos libres entre jugadores (sin XP).",
        "Open PvP: defeating another player grants experience." => {
            "JcJ abierto: derrotar a otro jugador otorga experiencia."
        }
        "Online on server" => "En línea en el servidor",
        "Loading Hogwarts world..." => "Cargando mundo de Hogwarts...",
        "Saving character..." => "Guardando personaje...",
        "Captured character appearance is invalid" => "Apariencia capturada no válida",
        "Character saved on server" => "Personaje guardado en el servidor",
        "Server rejected character look" => "El servidor rechazó la apariencia",
        "Mod loaded in Hogwarts Legacy" => "Mod cargado en Hogwarts Legacy",
        "Session ended" => "Sesión finalizada",
        "Connecting to" => "Conectando a",
        "Waiting for game engine..." => "Esperando al motor del juego...",
        "Reconnected to server" => "Reconectado al servidor",
        "Reconnected" => "Reconectado",
        "Combat mode" => "Modo de combate",
        "joined" => "se ha unido",
        "left" => "ha salido del juego",
        "Removed from server" => "Desconectado del servidor",
        "level" => "nivel",
        "total" => "total",
        "by" => "por",
        "You respawned" => "Has reaparecido",
        "Received" => "Recibido",
        "Purchase declined" => "Compra rechazada",
        "Weather" => "Clima",
        "Connection lost" | "connection lost" => "Conexión perdida",
        "reconnecting..." => "reconectando...",
        "Object" => "Objeto",
        "Open door" => "Abrir puerta",
        "Close door" => "Cerrar puerta",
        "Unlock door" => "Desbloquear puerta",
        "Open chest" => "Abrir cofre",
        "Use" => "Usar",
        "PvP kill" => "Victoria JcJ",
        "Move closer to talk." => "Acércate más para hablar.",
        "Commands are currently unavailable. Please try again." => {
            "Los comandos no están disponibles ahora."
        }
        "not enough gold" => "oro insuficiente",
        "out of stock" => "agotado",
        "insufficient stock" => "reserva insuficiente",
        "too far away" => "demasiado lejos",
        "out of range" => "fuera de alcance",
        "on cooldown" => "en enfriamiento",
        "level too low" => "nivel insuficiente",
        "PvP disabled" => "JcJ desactivado",
        "you are defeated" => "estás derrotado",
        "invalid target" => "objetivo inválido",
        "unknown spell" => "hechizo desconocido",
        "unknown item" => "objeto desconocido",
        "inventory full" => "inventario lleno",
        "door locked" => "puerta cerrada",
        "chest already looted" => "cofre ya saqueado",
        "empty message" => "mensaje vacío",
        "message exceeds" => "el mensaje supera",
        "characters" => "caracteres",
        "connection failed" => "error de conexión",
        "timed out" => "tiempo agotado",
        "server full" => "servidor lleno",
        "session expired — please sign in again in the launcher" => {
            "sesión caducada — inicia sesión de nuevo en el lanzador"
        }
        "You are banned from this server" => "Estás bloqueado en este servidor",
        "Please create your character in the launcher first" => {
            "Crea primero tu personaje en el lanzador"
        }
        _ => return None,
    })
}

fn builtin_pt(en: &str) -> Option<&'static str> {
    Some(match en {
        "Session ticket not found — please launch via the Arcantia Launcher" => {
            "Ticket de sessão não encontrado — inicie pelo Launcher Arcantia"
        }
        "Session ticket expired — please click PLAY again in the launcher" => {
            "Ticket de sessão expirado — clique em JOGAR novamente no launcher"
        }
        "Talk to" => "Falar com",
        "Leaving" => "Saindo de",
        "Server rules active" => "Regras do servidor ativas",
        "Not connected to server" => "Sem conexão com o servidor",
        "Message not sent" => "Mensagem não enviada",
        "Lv" => "Nv",
        "Connecting..." => "Conectando...",
        "Disconnected" => "Desconectado",
        "Wizard" => "Bruxo",
        "WIZARD DUEL ACTIVE" => "DUELO BRUXO ATIVO",
        "Down" => "Derrotado",
        "You" => "Você",
        "Enter send · Esc cancel" => "Enter enviar · Esc cancelar",
        "and" => "e",
        "Only you are here" => "Só você está aqui",
        "Players" => "Jogadores",
        "Gold" => "Ouro",
        "Inventory empty" => "Inventário vazio",
        "Inventory" => "Inventário",
        "YOU WERE DEFEATED" => "VOCÊ FOI DERROTADO",
        "to respawn" => "para reaparecer",
        "Fast Travel" | "Fast travel" => "Viagem rápida",
        "of" => "de",
        "Stock" => "Estoque",
        "Esc to close" => "Esc para fechar",
        "Safe zone" => "Área segura",
        "safe zone" => "área segura",
        "PvP: disabled" => "PvP: desligado",
        "PvP: enabled" => "PvP: ligado",
        "PvP: enabled (kills grant XP)" => "PvP: ligado (vitórias valem XP)",
        "No PvP" => "Sem PvP",
        "Players cannot attack each other." => "Jogadores não podem atacar uns aos outros.",
        "Players can duel freely without kill XP." => "Duelos livres entre jogadores (sem XP).",
        "Open PvP: defeating another player grants experience." => {
            "PvP aberto: derrotar outro jogador concede experiência."
        }
        "Online on server" => "Online no servidor",
        "Loading Hogwarts world..." => "Carregando mundo de Hogwarts...",
        "Saving character..." => "Salvando personagem...",
        "Captured character appearance is invalid" => "Aparência capturada inválida",
        "Character saved on server" => "Personagem salvo no servidor",
        "Server rejected character look" => "O servidor recusou a aparência",
        "Mod loaded in Hogwarts Legacy" => "Mod carregado no Hogwarts Legacy",
        "Session ended" => "Sessão encerrada",
        "Connecting to" => "Conectando a",
        "Waiting for game engine..." => "Aguardando motor do jogo...",
        "Reconnected to server" => "Reconectado ao servidor",
        "Reconnected" => "Reconectado",
        "Combat mode" => "Modo de combate",
        "joined" => "entrou no jogo",
        "left" => "saiu do jogo",
        "Removed from server" => "Removido do servidor",
        "level" => "nível",
        "total" => "total",
        "by" => "por",
        "You respawned" => "Você reapareceu",
        "Received" => "Recebido",
        "Purchase declined" => "Compra recusada",
        "Weather" => "Clima",
        "Connection lost" | "connection lost" => "Conexão perdida",
        "reconnecting..." => "reconectando...",
        "Object" => "Objeto",
        "Open door" => "Abrir porta",
        "Close door" => "Fechar porta",
        "Unlock door" => "Destrancar porta",
        "Open chest" => "Abrir baú",
        "Use" => "Usar",
        "PvP kill" => "Abate em PvP",
        "Move closer to talk." => "Chegue mais perto para conversar.",
        "Commands are currently unavailable. Please try again." => {
            "Os comandos estão indisponíveis agora."
        }
        "not enough gold" => "ouro insuficiente",
        "out of stock" => "sem estoque",
        "insufficient stock" => "estoque insuficiente",
        "too far away" => "muito longe",
        "out of range" => "fora de alcance",
        "on cooldown" => "em recarga",
        "level too low" => "nível insuficiente",
        "PvP disabled" => "PvP desligado",
        "you are defeated" => "você está derrotado",
        "invalid target" => "alvo inválido",
        "unknown spell" => "feitiço desconhecido",
        "unknown item" => "item desconhecido",
        "inventory full" => "inventário cheio",
        "door locked" => "porta trancada",
        "chest already looted" => "baú já saqueado",
        "empty message" => "mensagem vazia",
        "message exceeds" => "a mensagem excede",
        "characters" => "caracteres",
        "connection failed" => "falha ao conectar",
        "timed out" => "tempo esgotado",
        "server full" => "servidor cheio",
        "session expired — please sign in again in the launcher" => {
            "sessão expirada — entre novamente no launcher"
        }
        "You are banned from this server" => "Você está banido deste servidor",
        "Please create your character in the launcher first" => {
            "Crie seu personagem no launcher antes de jogar"
        }
        _ => return None,
    })
}

fn builtin_it(en: &str) -> Option<&'static str> {
    Some(match en {
        "Session ticket not found — please launch via the Arcantia Launcher" => {
            "Ticket di sessione non trovato — avvia tramite il Launcher Arcantia"
        }
        "Session ticket expired — please click PLAY again in the launcher" => {
            "Ticket di sessione scaduto — clicca di nuovo GIOCA nel launcher"
        }
        "Talk to" => "Parla con",
        "Leaving" => "Uscita da",
        "Server rules active" => "Regole del server attive",
        "Not connected to server" => "Non connesso al server",
        "Message not sent" => "Messaggio non inviato",
        "Lv" => "Liv",
        "Connecting..." => "Connessione...",
        "Disconnected" => "Disconnesso",
        "Wizard" => "Mago",
        "WIZARD DUEL ACTIVE" => "DUELLO MAGICO ATTIVO",
        "Down" => "Sconfitto",
        "You" => "Tu",
        "Enter send · Esc cancel" => "Invio invia · Esc annulla",
        "and" => "e",
        "Only you are here" => "Ci sei solo tu qui",
        "Players" => "Giocatori",
        "Gold" => "Oro",
        "Inventory empty" => "Inventario vuoto",
        "Inventory" => "Inventario",
        "YOU WERE DEFEATED" => "SEI STATO SCONFITTO",
        "to respawn" => "per rigenerarti",
        "Fast Travel" | "Fast travel" => "Viaggio rapido",
        "of" => "di",
        "Stock" => "Scorta",
        "Esc to close" => "Esc per chiudere",
        "Safe zone" => "Zona sicura",
        "safe zone" => "zona sicura",
        "PvP: disabled" => "PvP: disattivato",
        "PvP: enabled" => "PvP: attivo",
        "PvP: enabled (kills grant XP)" => "PvP: attivo (vittorie danno XP)",
        "No PvP" => "No PvP",
        "Players cannot attack each other." => "I giocatori non possono attaccarsi tra loro.",
        "Players can duel freely without kill XP." => "Duelli liberi tra giocatori (senza XP).",
        "Open PvP: defeating another player grants experience." => {
            "PvP aperto: sconfiggere un altro giocatore fornisce esperienza."
        }
        "Online on server" => "Online sul server",
        "Loading Hogwarts world..." => "Caricamento mondo di Hogwarts...",
        "Saving character..." => "Salvataggio personaggio...",
        "Captured character appearance is invalid" => "Aspetto del personaggio non valido",
        "Character saved on server" => "Personaggio salvato sul server",
        "Server rejected character look" => "Il server ha rifiutato l'aspetto",
        "Mod loaded in Hogwarts Legacy" => "Mod caricato in Hogwarts Legacy",
        "Session ended" => "Sessione terminata",
        "Connecting to" => "Connessione a",
        "Waiting for game engine..." => "In attesa del motore di gioco...",
        "Reconnected to server" => "Riconnesso al server",
        "Reconnected" => "Riconnesso",
        "Combat mode" => "Modalità combattimento",
        "joined" => "si è unito",
        "left" => "ha lasciato il gioco",
        "Removed from server" => "Rimosso dal server",
        "level" => "livello",
        "total" => "totale",
        "by" => "da",
        "You respawned" => "Sei rigenerato",
        "Received" => "Ricevuto",
        "Purchase declined" => "Acquisto rifiutato",
        "Weather" => "Meteo",
        "Connection lost" | "connection lost" => "Connessione persa",
        "reconnecting..." => "riconnessione...",
        "Object" => "Oggetto",
        "Open door" => "Apri porta",
        "Close door" => "Chiudi porta",
        "Unlock door" => "Sblocca porta",
        "Open chest" => "Apri forziere",
        "Use" => "Usa",
        "PvP kill" => "Vittoria PvP",
        "Move closer to talk." => "Avvicinati per parlare.",
        "Commands are currently unavailable. Please try again." => {
            "I comandi non sono disponibili al momento."
        }
        "not enough gold" => "oro insufficiente",
        "out of stock" => "esaurito",
        "insufficient stock" => "scorta insufficiente",
        "too far away" => "troppo lontano",
        "out of range" => "fuori portata",
        "on cooldown" => "in ricarica",
        "level too low" => "livello insufficiente",
        "PvP disabled" => "PvP disattivato",
        "you are defeated" => "sei sconfitto",
        "invalid target" => "bersaglio non valido",
        "unknown spell" => "incantesimo sconosciuto",
        "unknown item" => "oggetto sconosciuto",
        "inventory full" => "inventario pieno",
        "door locked" => "porta chiusa a chiave",
        "chest already looted" => "forziere già saccheggiato",
        "empty message" => "messaggio vuoto",
        "message exceeds" => "il messaggio supera",
        "characters" => "caratteri",
        "connection failed" => "connessione fallita",
        "timed out" => "tempo scaduto",
        "server full" => "server pieno",
        "session expired — please sign in again in the launcher" => {
            "sessione scaduta — accedi di nuovo nel launcher"
        }
        "You are banned from this server" => "Sei bandito da questo server",
        "Please create your character in the launcher first" => {
            "Crea prima il tuo personaggio nel launcher"
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multilingual_localization_and_server_translation() {
        let multi = "Bergtroll :: en: Mountain Troll :: fr: Troll des montagnes :: es: Trol de montaña :: pt: Troll da Montanha :: it: Troll di Montagna";
        assert_eq!(arcantia_protocol::localize_multilingual(multi, "de"), "Bergtroll");
        assert_eq!(arcantia_protocol::localize_multilingual(multi, "en"), "Mountain Troll");
        assert_eq!(arcantia_protocol::localize_multilingual(multi, "fr"), "Troll des montagnes");
        assert_eq!(arcantia_protocol::localize_multilingual(multi, "es"), "Trol de montaña");
        assert_eq!(arcantia_protocol::localize_multilingual(multi, "pt"), "Troll da Montanha");
        assert_eq!(arcantia_protocol::localize_multilingual(multi, "it"), "Troll di Montagna");
        // Unbekannte Sprache (z. B. nl ohne eigenes Tag) fällt auf Englisch zurück!
        assert_eq!(arcantia_protocol::localize_multilingual(multi, "nl"), "Mountain Troll");

        assert_eq!(
            translate_server_text_for("de", &format!("derrotou {multi}")),
            "Bergtroll besiegt"
        );
        assert_eq!(
            translate_server_text_for("fr", &format!("derrotou {multi}")),
            "Troll des montagnes vaincu"
        );
        assert_eq!(
            translate_server_text_for("es", &format!("saque de {multi}")),
            "botín de Trol de montaña"
        );
        assert_eq!(
            translate_server_text_for("pt", "ouro insuficiente"),
            "ouro insuficiente"
        );
        assert_eq!(
            translate_server_text_for("it", "ouro insuficiente"),
            "oro insufficiente"
        );
        assert_eq!(translate_phrase_for("fr", "Schnellreise", "Fast Travel"), "Voyage rapide");
        assert_eq!(translate_phrase_for("es", "Schnellreise", "Fast Travel"), "Viaje rápido");
        assert_eq!(translate_phrase_for("pt", "Schnellreise", "Fast Travel"), "Viagem rápida");
        assert_eq!(translate_phrase_for("it", "Schnellreise", "Fast Travel"), "Viaggio rapido");
    }
}
