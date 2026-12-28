//! Protocolo de rede do ARCANTIA (Hogwarts Legacy Multiplayer).
//!
//! Este crate é **puro**: não faz IO, não depende de tokio nem do jogo. Ele define:
//!
//! - [`messages`]: o que trafega na conexão de jogo (QUIC/UDP);
//! - [`portal de contas`]: cadastro, login, criação de personagem e status (TCP+TLS);
//! - [`address`]: endereço do servidor (`host:porta`), como é divulgado e digitado;
//! - [`character`]: personagem (o servidor é a fonte de verdade);
//! - [`gameplay`]: combate, feitiços, criaturas/NPCs, inventário, lojas, hora e clima (v3);
//! - [`codec`]: serialização (postcard) e enquadramento por tamanho;
//! - [`validate`]: regras compartilhadas (usuário, senha, chat), usadas pelo servidor e pelo launcher;
//! - [`handoff`]: os arquivos trocados entre o launcher e o mod dentro do jogo;
//! - [`world_map`]: mapa do servidor (objetos, regras sobre o nativo, viagem rápida, zonas) (v6).
//!
//! Regra: qualquer mudança incompatível no formato das mensagens **exige** incrementar
//! [`PROTOCOL_VERSION`] e atualizar `docs/protocol.md`.

pub mod accounts;
pub mod address;
pub mod character;
pub mod codec;
pub mod gameplay;
pub mod handoff;
pub mod math;
pub mod messages;
pub mod rules;
pub mod story;
pub mod validate;
pub mod world_map;

pub use address::{HostPort, ServerAddress};
pub use character::{
    AvatarPreset, AvatarSlot, Character, CharacterLook, CharacterOutfit, GAME_STATE_CHUNK_MAX,
    GAME_STATE_MAX_BYTES, GAME_STATE_MAX_CHUNKS, MAX_OUTFIT_SLOTS, MAX_SPELL_SLOTS,
    OUTFIT_PIECE_MAX, OUTFIT_SLOT_MAX, OutfitPiece, SPELL_SLOT_NAME_MAX, SavedSpellSlot,
    SavedTransform,
};
pub use codec::{CodecError, MAX_FRAME_SIZE};
pub use gameplay::{
    Actor, DamageEvent, Dialogue, Disposition, EntityAction, EntityId, EntityInfo, EntityKind,
    EntitySnapshot, EntityState, HOST_NPC_ID_BASE, HOST_NPC_MAX, Inventory, ItemInfo, ItemStack,
    MAP_ENTITY_BASE, MOD_ENTITY_BASE, ShopOffer, SpellInfo, SpellKind, Target, Vitals, Weather,
    WorldTime, is_host_npc_id,
};
pub use math::{Rot3, Vec3};
pub use messages::*;
pub use rules::{PvpMode, ServerRules};
pub use story::{
    HERMES_EVENT_NAME_MAX, HERMES_EVENT_PARAM_MAX, HERMES_OWNED_CLASS_MAX,
    HOST_NPC_VITALS_BATCH_MAX, HermesEvent, HostNpcVitals, MissionEntry, PartyStoryState,
    SCENERIG_NAME_MAX, STORY_LEVEL_NAME_MAX, STORY_LOCKS_DELTA_MAX, STORY_MISSION_ID_MAX,
    STORY_MISSIONS_MAX, STORY_STATS_DELTA_MAX, STORY_STEP_NAME_MAX, STORY_TASKS_PER_MISSION_MAX,
    STORY_TEXT_MAX, SceneRigEvent, StatEntry, StoryDelta, StoryMode,
};
pub use world_map::{
    DoorState, MapObjectId, MapObjectInfo, MapObjectKind, MapObjectState, NativeObject, NativeRule,
    NativeRuleAction, Transform, WaypointInfo, ZoneInfo,
};

/// Versão do protocolo. Cliente e servidor precisam ter exatamente o mesmo valor.
///
/// Histórico: 1 = apelido livre no `Hello`; 2 = contas (portal de contas TCP + token de sessão);
/// 3 = combate, feitiços, criaturas/NPCs, inventário, lojas, hora e clima; 4 = histórico do chat,
/// rates e limite de nível do PvP nas regras, experiência por evento em 64 bits;
/// 5 = o corpo escolhido no criador do jogo vai junto com o visual; travas do jogo liberadas pelo
/// servidor no `Welcome`; 6 = mapa do servidor (objetos, portas, baús, teleportes, viagem rápida,
/// zonas, regras sobre o que é nativo do jogo e importação do mapa do jogo); 7 = Host-NPC-Sync
/// (LAN-Spiegelung von Welt-NPCs); 8 = Live-Sync getragener Kleidung/Outfits/Transmogs
/// (`CharacterOutfit`, `ClientMessage::UpdateOutfit`, `ServerMessage::PlayerOutfit`);
/// 9 = zentrale Server-DB-Persistenz für Zauber-Slots (`SavedSpellSlot`) und kompletten
/// Hogwarts-Legacy-In-Memory-Spielstand (`GameStateChunk`);
/// 10 = Vanilla-Story-Koop (`StoryMode`, `PartyStoryState`, `StoryDelta`, `ReportStoryDelta`,
/// `PartyStoryUpdated`, `ApplyStoryDelta`);
/// 11 = Vanilla-Story-Koop Stufe 2 (gemeinsame Story-Gegner-Kämpfe `HostNpcVitals` /
/// `ApplyHostNpcDamage` sowie `Hermes`-Rätsel-Sync `HermesEvent` / `ReportHermesEvent` /
/// `TriggerHermesEvent`).
pub const PROTOCOL_VERSION: u16 = 11;

/// Identificador ALPN negociado no handshake QUIC/TLS.
pub const ALPN: &[u8] = b"arcantia/1";

/// Identificador ALPN do portal de contas (TCP+TLS).
pub const ACCOUNTS_ALPN: &[u8] = b"arcantia-accounts/1";

/// Nome de servidor (SNI) usado no TLS. O certificado é autoassinado e validado por
/// impressão digital (fingerprint), então o nome é fixo.
pub const TLS_SERVER_NAME: &str = "arcantia.server";

/// Porta UDP padrão do servidor de jogo (QUIC). O portal de contas usa [`portal de contas::DEFAULT_ACCOUNTS_PORT`] (TCP).
pub const DEFAULT_PORT: u16 = 7777;

/// Identificador de jogador atribuído pelo servidor durante a sessão.
pub type PlayerId = u32;

/// Einheitlicher Mehrsprachen-Trenner (`"Deutsch :: en: English :: fr: Français ..."`) für
/// Server-Inhalte, Karten-Texte und Quest-Meldungen. Auch das Kurzformat `"Deutsch :: English"`
/// wird zu 100 % abwärtskompatibel unterstützt.
pub const BILINGUAL_SEP: &str = " :: ";

/// Anerkannte ISO-639-1-Sprachcodes für optionale `*_<code>`-Felder in Server-TOMLs
/// (`name_en`, `name_fr`, `name_es`, `name_pt`, `name_it`, `name_nl`, ...) und `<code>:`-Segmente.
pub const SUPPORTED_LANGS: &[&str] = &[
    "de", "en", "fr", "es", "pt", "it", "nl", "sv", "da", "no", "fi", "pl", "cs", "hu", "ro", "tr",
    "ru", "uk", "ja", "ko", "zh",
];

/// Normalisiert einen Sprachcode (`"EN"`, `"fr-FR"`, `"pt_BR"`) auf den kleingeschriebenen
/// Primärcode (`"en"`, `"fr"`, `"pt"`). Ungültige/leere Eingaben fallen auf `"de"` zurück.
pub fn normalize_lang(raw: &str) -> String {
    let trimmed = raw.trim();
    let primary = trimmed
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if (2..=5).contains(&primary.len()) && primary.bytes().all(|b| b.is_ascii_lowercase()) {
        primary
    } else {
        "de".to_owned()
    }
}

/// Trennt ein getaggtes Sprachsegment `"fr: Troll des montagnes"` in `("fr", "Troll des montagnes")`.
/// Normale Wörter mit Doppelpunkt (`"BOSS: ..."`, `"Ziel: ..."`) werden nicht als Tag gewertet.
pub fn split_lang_tag(seg: &str) -> Option<(&str, &str)> {
    let trimmed = seg.trim();
    let (tag, rest) = trimmed.split_once(':')?;
    if SUPPORTED_LANGS.contains(&tag) {
        Some((tag, rest.trim()))
    } else {
        None
    }
}

/// Wählt aus einem optional mehrsprachigen Text die gewünschte Sprache `lang` mit automatischer
/// Fallback-Kette: **`Zielsprache → Englisch (en) → Deutsch (Basis)`**.
///
/// Unterstützt sowohl `"Deutsch :: English"` als auch beliebig viele Sprachen wie
/// `"Bergtroll :: en: Mountain Troll :: fr: Troll des montagnes :: es: Trol de montaña"`.
pub fn localize_multilingual<'a>(raw: &'a str, lang: &str) -> &'a str {
    if !raw.contains(BILINGUAL_SEP) {
        return raw;
    }
    let wanted = normalize_lang(lang);
    let mut base_de: Option<&'a str> = None;
    let mut en_fallback: Option<&'a str> = None;
    let mut exact: Option<&'a str> = None;

    for (idx, part) in raw.split(BILINGUAL_SEP).enumerate() {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((code, text)) = split_lang_tag(part) {
            if text.is_empty() {
                continue;
            }
            if code == wanted && exact.is_none() {
                exact = Some(text);
            }
            if code == "en" && en_fallback.is_none() {
                en_fallback = Some(text);
            }
            if code == "de" && base_de.is_none() {
                base_de = Some(text);
            }
        } else if idx == 0 {
            base_de = Some(part);
            if wanted == "de" && exact.is_none() {
                exact = Some(part);
            }
        } else if idx == 1 && en_fallback.is_none() {
            // Abwärtskompatibles Kurzformat `"Deutsch :: English"`
            en_fallback = Some(part);
            if wanted == "en" && exact.is_none() {
                exact = Some(part);
            }
        }
    }

    if let Some(hit) = exact {
        return hit;
    }
    if wanted != "de"
        && let Some(en) = en_fallback
    {
        return en;
    }
    base_de.or(en_fallback).unwrap_or(raw)
}

/// Wählt aus einem optional mehrsprachigen Text Deutsch (`false`) oder Englisch (`true`).
pub fn localize_bilingual(raw: &str, is_en: bool) -> &str {
    localize_multilingual(raw, if is_en { "en" } else { "de" })
}

/// Baut aus einem deutschen Basistext und beliebig vielen `(lang, text)`-Übersetzungen einen
/// kompakten Mehrsprachen-String. Leere Übersetzungen werden übersprungen; sind alle angegebenen
/// Übersetzungen identisch mit `base_de` (z. B. `"Confringo"`), bleibt `base_de` unverändert.
pub fn make_multilingual(base_de: &str, translations: &[(&str, &str)]) -> String {
    let de_trim = base_de.trim();
    if de_trim.is_empty() || base_de.contains(BILINGUAL_SEP) {
        return base_de.to_owned();
    }
    let non_empty: Vec<(&str, &str)> = translations
        .iter()
        .map(|(code, txt)| (*code, txt.trim()))
        .filter(|(code, txt)| *code != "de" && !txt.is_empty())
        .collect();
    if non_empty.is_empty() || non_empty.iter().all(|(_, txt)| *txt == de_trim) {
        return de_trim.to_owned();
    }
    // Wenn ausschließlich `en` gesetzt ist, bleibt das kompakte Kurzformat `"DE :: EN"` erhalten.
    if non_empty.len() == 1 && non_empty[0].0 == "en" {
        return format!("{de_trim}{BILINGUAL_SEP}{}", non_empty[0].1);
    }
    let mut out = de_trim.to_owned();
    for (code, txt) in non_empty {
        out.push_str(BILINGUAL_SEP);
        out.push_str(code);
        out.push_str(": ");
        out.push_str(txt);
    }
    out
}

/// Kombiniert einen deutschen Basistext mit einer optionalen englischen Übersetzung zu `"DE :: EN"`.
pub fn make_bilingual(de: &str, en: Option<&str>) -> String {
    match en {
        Some(e) => make_multilingual(de, &[("en", e)]),
        None => de.to_owned(),
    }
}
