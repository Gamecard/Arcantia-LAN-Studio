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
    ShopOffer, SpellInfo, SpellKind, Target, Vitals, Weather, WorldTime,
};
pub use math::{Rot3, Vec3};
pub use messages::*;
pub use rules::{PvpMode, ServerRules};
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
/// Hogwarts-Legacy-In-Memory-Spielstand (`GameStateChunk`).
pub const PROTOCOL_VERSION: u16 = 9;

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

/// Einheitlicher Zweisprach-Trenner (`"Deutsch :: English"`) für Server-Inhalte, Karten-Texte und
/// Quest-Meldungen. Fehlt der Trenner oder eine Seite, wird automatisch der vorhandene Text genutzt.
pub const BILINGUAL_SEP: &str = " :: ";

/// Wählt aus einem optional zweisprachigen Text (`"Deutsch :: English"`) die gewünschte Sprache
/// (`is_en = false` → Deutsch, `is_en = true` → Englisch) mit automatischem Fallback.
pub fn localize_bilingual(raw: &str, is_en: bool) -> &str {
    if let Some((de, en)) = raw.split_once(BILINGUAL_SEP) {
        let de = de.trim();
        let en = en.trim();
        if is_en {
            if !en.is_empty() { en } else { de }
        } else if !de.is_empty() {
            de
        } else {
            en
        }
    } else {
        raw
    }
}

/// Kombiniert einen deutschen Basistext mit einer optionalen englischen Übersetzung zu `"DE :: EN"`.
/// Ist `en` leer, gleich `de` oder enthält `de` bereits `BILINGUAL_SEP`, bleibt `de` unverändert.
pub fn make_bilingual(de: &str, en: Option<&str>) -> String {
    let de_trim = de.trim();
    let Some(en_raw) = en else {
        return de.to_owned();
    };
    let en_trim = en_raw.trim();
    if en_trim.is_empty() || de_trim.is_empty() || de_trim == en_trim || de.contains(BILINGUAL_SEP)
    {
        return de.to_owned();
    }
    format!("{de_trim}{BILINGUAL_SEP}{en_trim}")
}
