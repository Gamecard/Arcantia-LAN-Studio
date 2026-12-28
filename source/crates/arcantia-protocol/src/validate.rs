//! Regras de validação compartilhadas entre servidor (autoridade) e launcher (feedback na UI).
//!
//! O servidor **sempre** revalida: nunca confie no cliente.

use crate::character::{
    AvatarSlot, CharacterLook, CharacterOutfit, GAME_STATE_CHUNK_MAX, GAME_STATE_MAX_BYTES,
    GAME_STATE_MAX_CHUNKS, MAX_OUTFIT_SLOTS, MAX_SPELL_SLOTS, OUTFIT_PIECE_MAX, OUTFIT_SLOT_MAX,
    SPELL_SLOT_NAME_MAX, SavedSpellSlot, SavedTransform,
};
use crate::math::Vec3;
use crate::messages::{Gender, House, PlayerState};
use crate::story::{
    MissionEntry, STORY_LOCKS_DELTA_MAX, STORY_MISSION_ID_MAX, STORY_MISSIONS_MAX,
    STORY_STATS_DELTA_MAX, STORY_STEP_NAME_MAX, STORY_TASKS_PER_MISSION_MAX, STORY_TEXT_MAX,
    StoryDelta,
};

pub const NICKNAME_MIN: usize = 3;
pub const NICKNAME_MAX: usize = 24;
pub const CHAT_MAX: usize = 256;
pub const PASSWORD_MIN: usize = 8;
pub const PASSWORD_MAX: usize = 128;
/// Tamanho máximo do nome de um preset de visual (`FName` do jogo).
pub const PRESET_NAME_MAX: usize = 64;
/// Tamanho do token de sessão em hexadecimal (32 bytes aleatórios).
pub const SESSION_TOKEN_LEN: usize = 64;

/// Velocidade máxima plausível (cm/s). Acima disso o estado é tratado como suspeito.
/// Valor provisório: o voo em vassoura/montaria é o mais rápido do jogo; calibrar em testes.
pub const MAX_PLAUSIBLE_SPEED: f32 = 6_000.0;

/// Limite absoluto de coordenadas aceitas (cm). O mapa do jogo cabe bem dentro disso.
pub const WORLD_BOUND: f32 = 2_000_000.0;

/// Valida um apelido. Permitidos: letras (inclusive acentuadas), dígitos, espaço, `_` e `-`.
pub fn nickname(name: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.len() != name.len() {
        return Err("não pode começar nem terminar com espaço".into());
    }
    let len = name.chars().count();
    if !(NICKNAME_MIN..=NICKNAME_MAX).contains(&len) {
        return Err(format!(
            "deve ter entre {NICKNAME_MIN} e {NICKNAME_MAX} caracteres"
        ));
    }
    // Alguns caracteres invisíveis contam como letra no Unicode: sem esta checagem, "Luna" e
    // "Luna" + invisível seriam duas contas com o mesmo nome na tela.
    if let Some(c) = name
        .chars()
        .find(|&c| !(c.is_alphanumeric() || matches!(c, ' ' | '_' | '-')) || is_deceptive(c))
    {
        return Err(format!("caractere não permitido: {c:?}"));
    }
    Ok(())
}

/// Valida um nome de usuário. É o mesmo nome exibido no jogo, então segue as regras de
/// [`nickname`].
pub fn username(name: &str) -> Result<(), String> {
    nickname(name)
}

/// Chave de unicidade de um nome de usuário ("Alice" e "alice" são a mesma conta).
pub fn username_key(name: &str) -> String {
    name.to_lowercase()
}

/// Valida uma senha de conta (apenas tamanho; nada de regras de composição).
pub fn password(pw: &str) -> Result<(), String> {
    let len = pw.chars().count();
    if len < PASSWORD_MIN {
        return Err(format!("deve ter pelo menos {PASSWORD_MIN} caracteres"));
    }
    if len > PASSWORD_MAX {
        return Err(format!("deve ter no máximo {PASSWORD_MAX} caracteres"));
    }
    Ok(())
}

/// Verifica o formato de um token de sessão (64 dígitos hexadecimais).
pub fn session_token(token: &str) -> bool {
    token.len() == SESSION_TOKEN_LEN && token.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Escolhas da criação de personagem: casa e corpo são obrigatórios.
pub fn character_choice(house: House, gender: Gender) -> Result<(), String> {
    if house == House::Unknown {
        return Err("escolha uma casa".into());
    }
    if gender == Gender::Unknown {
        return Err("escolha o tipo de corpo".into());
    }
    Ok(())
}

/// Corpo e visual enviados pelo mod depois do criador de personagem.
pub fn created_character(gender: Gender, look: &CharacterLook) -> Result<(), String> {
    if gender == Gender::Unknown {
        return Err("tipo de corpo não informado".into());
    }
    character_look(look)
}

/// Visual enviado pelo mod: slots sem repetição, obrigatórios presentes e nomes de preset
/// com formato de `FName` seguro (letras ASCII, dígitos, `_` e `-`).
pub fn character_look(look: &CharacterLook) -> Result<(), String> {
    if look.presets.len() > AvatarSlot::ALL.len() {
        return Err("presets demais".into());
    }
    let mut seen = std::collections::BTreeSet::new();
    for p in &look.presets {
        if !seen.insert(p.slot) {
            return Err(format!("slot repetido: {:?}", p.slot));
        }
        if p.name.is_empty() || p.name.len() > PRESET_NAME_MAX {
            return Err(format!("nome de preset inválido em {:?}", p.slot));
        }
        if !p
            .name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err(format!("caractere inválido no preset de {:?}", p.slot));
        }
    }
    if let Some(missing) = AvatarSlot::REQUIRED.iter().find(|s| !seen.contains(s)) {
        return Err(format!("falta o slot obrigatório {missing:?}"));
    }
    Ok(())
}

/// Validiert getragene Kleidung / Outfits (`UCustomizableCharacterComponent::SetAddOnMesh`).
///
/// Erlaubt nur sichere ASCII-`FName`-Zeichen, begrenzte Slot-Anzahl und keine doppelten Slots.
/// Ein leerer `piece`-Name ist erlaubt und entfernt das Stück im jeweiligen Slot.
pub fn character_outfit(outfit: &CharacterOutfit) -> Result<(), String> {
    if outfit.pieces.len() > MAX_OUTFIT_SLOTS {
        return Err("zu viele Outfit-Slots".into());
    }
    let mut seen = std::collections::BTreeSet::new();
    let is_fname = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    };
    for item in &outfit.pieces {
        if item.slot.is_empty() || item.slot.len() > OUTFIT_SLOT_MAX || !is_fname(&item.slot) {
            return Err(format!("ungültiger Outfit-Slot: {:?}", item.slot));
        }
        if !seen.insert(item.slot.as_str()) {
            return Err(format!("doppelter Outfit-Slot: {}", item.slot));
        }
        if item.piece.len() > OUTFIT_PIECE_MAX || !is_fname(&item.piece) {
            return Err(format!("ungültiges Outfit-Teil in {}", item.slot));
        }
    }
    Ok(())
}

/// Validiert gespeicherte Zauber-Slots (`QuickActionManager`, v9).
pub fn spell_slots(slots: &[SavedSpellSlot]) -> Result<(), String> {
    if slots.len() > MAX_SPELL_SLOTS {
        return Err("zu viele Zauber-Slots".into());
    }
    let mut seen = std::collections::BTreeSet::new();
    let is_fname = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    };
    for s in slots {
        if s.group >= 8 || s.slot >= 4 || s.action >= 4 {
            return Err(format!(
                "ungültige Slot-Position ({}, {}, {})",
                s.group, s.slot, s.action
            ));
        }
        if !seen.insert((s.group, s.slot, s.action)) {
            return Err("doppelter Zauber-Slot".into());
        }
        if s.spell.is_empty() || s.spell.len() > SPELL_SLOT_NAME_MAX || !is_fname(&s.spell) {
            return Err(format!("ungültiger Zaubername im Slot: {:?}", s.spell));
        }
    }
    Ok(())
}

/// Validiert einen einzelnen Chunk eines komprimierten Spielstand-Snapshots (v9).
pub fn game_state_chunk(
    chunk_index: u16,
    total_chunks: u16,
    total_len: u32,
    data: &[u8],
) -> Result<(), String> {
    if total_chunks == 0 || total_chunks > GAME_STATE_MAX_CHUNKS {
        return Err("ungültige Chunk-Anzahl".into());
    }
    if chunk_index >= total_chunks {
        return Err("Chunk-Index außerhalb des Bereichs".into());
    }
    if total_len == 0 || (total_len as usize) > GAME_STATE_MAX_BYTES {
        return Err("ungültige Gesamtgröße des Spielstands".into());
    }
    let total = total_len as usize;
    let chunks = usize::from(total_chunks);
    if total < chunks || total > chunks.saturating_mul(GAME_STATE_CHUNK_MAX) {
        return Err("Gesamtgröße passt nicht zur Chunk-Anzahl".into());
    }
    if data.is_empty() || data.len() > GAME_STATE_CHUNK_MAX || data.len() > total {
        return Err("ungültige Chunk-Größe".into());
    }
    Ok(())
}

/// Validiert ein Story-Koop-Delta vom Gruppenleiter (v10).
pub fn story_delta(delta: &StoryDelta) -> Result<(), String> {
    let is_safe_key = |s: &str, max: usize| {
        !s.is_empty()
            && s.len() <= max
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b' '))
            && s.trim() == s
    };
    let is_safe_text = |s: &str, max: usize| s.len() <= max && !s.chars().any(char::is_control);

    if let Some(tracked) = &delta.tracked_mission
        && !tracked.is_empty()
        && !is_safe_key(tracked, STORY_MISSION_ID_MAX)
    {
        return Err(format!("ungültige tracked_mission: {tracked:?}"));
    }
    if delta.missions.len() > STORY_MISSIONS_MAX {
        return Err("zu viele Missionen im StoryDelta".into());
    }
    for m in &delta.missions {
        mission_entry(m, &is_safe_key, &is_safe_text)?;
    }
    if delta.unlocked_locks.len() > STORY_LOCKS_DELTA_MAX {
        return Err("zu viele Locks im StoryDelta".into());
    }
    for lock in &delta.unlocked_locks {
        if !is_safe_key(lock, STORY_MISSION_ID_MAX) {
            return Err(format!("ungültiger Story-Lock: {lock:?}"));
        }
    }
    if delta.updated_stats.len() > STORY_STATS_DELTA_MAX {
        return Err("zu viele Stats im StoryDelta".into());
    }
    for st in &delta.updated_stats {
        if !is_safe_key(&st.key, STORY_MISSION_ID_MAX) {
            return Err(format!("ungültiger Story-Stat: {:?}", st.key));
        }
    }
    Ok(())
}

fn mission_entry(
    m: &MissionEntry,
    is_safe_key: &impl Fn(&str, usize) -> bool,
    is_safe_text: &impl Fn(&str, usize) -> bool,
) -> Result<(), String> {
    if !is_safe_key(&m.mission_id, STORY_MISSION_ID_MAX) {
        return Err(format!("ungültige MissionID: {:?}", m.mission_id));
    }
    if m.status > 8 {
        return Err(format!("ungültiger Missionsstatus: {}", m.status));
    }
    if !m.current_step.is_empty() && !is_safe_text(&m.current_step, STORY_STEP_NAME_MAX) {
        return Err(format!("ungültiger current_step in {}", m.mission_id));
    }
    if !is_safe_text(&m.title, STORY_TEXT_MAX) || !is_safe_text(&m.step_journal, STORY_TEXT_MAX) {
        return Err(format!("ungültiger Missionstext in {}", m.mission_id));
    }
    if m.completed_tasks.len() > STORY_TASKS_PER_MISSION_MAX {
        return Err(format!("zu viele completed_tasks in {}", m.mission_id));
    }
    for t in &m.completed_tasks {
        if t.is_empty() || !is_safe_text(t, STORY_STEP_NAME_MAX) {
            return Err(format!("ungültiger Task-Name in {}", m.mission_id));
        }
    }
    if m.progress_num < 0
        || m.progress_goal < 0
        || m.progress_goal > 1_000_000
        || m.progress_num > m.progress_goal.max(1_000_000)
    {
        return Err(format!("ungültiger Missionsfortschritt in {}", m.mission_id));
    }
    Ok(())
}

/// Validiert Metadaten eines vom Gruppenleiter/Host gespiegelten Welt-NPCs (v7/v11).
pub fn host_npc_info(info: &crate::gameplay::EntityInfo) -> Result<(), String> {
    if !crate::gameplay::is_host_npc_id(info.entity) {
        return Err(format!("ungültige Host-NPC-EntityId: {}", info.entity));
    }
    let p = info.position;
    if !p.is_finite()
        || !info.yaw.is_finite()
        || !info.scale.is_finite()
        || !(0.05..=20.0).contains(&info.scale)
        || p.x.abs() > WORLD_BOUND
        || p.y.abs() > WORLD_BOUND
        || p.z.abs() > WORLD_BOUND
    {
        return Err("ungültige Position/Skalierung in HostNpcInfo".into());
    }
    if info.archetype.is_empty()
        || info.archetype.len() > 128
        || !info
            .archetype
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
    {
        return Err(format!("ungültiger Host-NPC-Archetype: {:?}", info.archetype));
    }
    if info.name.len() > 128 || info.name.chars().any(char::is_control) {
        return Err("ungültiger Host-NPC-Name".into());
    }
    if !info.vitals.health.is_finite()
        || !info.vitals.max_health.is_finite()
        || info.vitals.health < 0.0
        || info.vitals.max_health <= 0.0
        || info.vitals.max_health > 10_000_000.0
        || info.vitals.health > info.vitals.max_health * 1.5
    {
        return Err("ungültige Vitals in HostNpcInfo".into());
    }
    Ok(())
}

/// Prüft ein einzelnes Bewegungs-Update eines gespiegelten Host-NPCs.
pub fn host_npc_state(st: &crate::gameplay::EntityState) -> bool {
    let p = st.position;
    crate::gameplay::is_host_npc_id(st.entity)
        && p.is_finite()
        && st.yaw.is_finite()
        && p.x.abs() <= WORLD_BOUND
        && p.y.abs() <= WORLD_BOUND
        && p.z.abs() <= WORLD_BOUND
}

/// Validiert einen Batch von Lebenspunkte-Updates für gespiegelte Host-NPCs/Story-Gegner (v11).
pub fn host_npc_vitals(batch: &[crate::story::HostNpcVitals]) -> Result<(), String> {
    if batch.is_empty() || batch.len() > crate::story::HOST_NPC_VITALS_BATCH_MAX {
        return Err("ungültige Anzahl HostNpcVitals".into());
    }
    for item in batch {
        if !crate::gameplay::is_host_npc_id(item.entity) {
            return Err(format!("ungültige Host-NPC-EntityId: {}", item.entity));
        }
        if !item.vitals.health.is_finite()
            || !item.vitals.max_health.is_finite()
            || item.vitals.health < 0.0
            || item.vitals.max_health <= 0.0
            || item.vitals.max_health > 10_000_000.0
            || item.vitals.health > item.vitals.max_health * 1.5
        {
            return Err("ungültige Vitals in HostNpcVitals".into());
        }
    }
    Ok(())
}

/// Validiert ein `Hermes`-Rätsel-/Trigger-Event (v11).
pub fn hermes_event(ev: &crate::story::HermesEvent) -> Result<(), String> {
    use crate::story::{HERMES_EVENT_NAME_MAX, HERMES_EVENT_PARAM_MAX, HERMES_OWNED_CLASS_MAX};

    let valid_ident = |s: &str, max: usize| {
        !s.is_empty()
            && s.len() <= max
            && s.trim() == s
            && !s.chars().any(char::is_control)
            && s.bytes().all(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':' | b'/' | b' ')
            })
    };
    if !valid_ident(&ev.name, HERMES_EVENT_NAME_MAX) {
        return Err(format!("ungültiger Hermes-Event-Name: {:?}", ev.name));
    }
    if let Some(p) = &ev.param
        && (p.len() > HERMES_EVENT_PARAM_MAX || p.chars().any(char::is_control))
    {
        return Err("ungültiger Hermes-Event-Parameter".into());
    }
    if let Some(cls) = &ev.owned_class
        && !valid_ident(cls, HERMES_OWNED_CLASS_MAX)
    {
        return Err(format!("ungültige Hermes-Zielklasse: {cls:?}"));
    }
    if let Some(pos) = ev.position
        && (!pos.is_finite()
            || pos.x.abs() > WORLD_BOUND
            || pos.y.abs() > WORLD_BOUND
            || pos.z.abs() > WORLD_BOUND)
    {
        return Err("ungültige Hermes-Event-Position".into());
    }
    Ok(())
}

/// Validiert ein Welt-`SceneRigEvent` (v11 Stufe 3).
pub fn scenerig_event(ev: &crate::story::SceneRigEvent) -> Result<(), String> {
    use crate::story::SCENERIG_NAME_MAX;

    let valid_ident = |s: &str| {
        !s.is_empty()
            && s.len() <= SCENERIG_NAME_MAX
            && s.trim() == s
            && !s.chars().any(char::is_control)
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
    };
    if !valid_ident(&ev.actor_name) {
        return Err(format!("ungültiger SceneRig-Actor: {:?}", ev.actor_name));
    }
    if !valid_ident(&ev.class_name) {
        return Err(format!("ungültige SceneRig-Klasse: {:?}", ev.class_name));
    }
    if let Some(pos) = ev.position
        && (!pos.is_finite()
            || pos.x.abs() > WORLD_BOUND
            || pos.y.abs() > WORLD_BOUND
            || pos.z.abs() > WORLD_BOUND)
    {
        return Err("ungültige SceneRig-Position".into());
    }
    Ok(())
}

/// Validiert einen Persistent-Level-/Dungeon-Wechsel vom Gruppenleiter (v11 Stufe 3).
pub fn level_change(level_name: &str, position: crate::math::Vec3, yaw: f32) -> Result<(), String> {
    if level_name.is_empty()
        || level_name.len() > crate::story::STORY_LEVEL_NAME_MAX
        || level_name.trim() != level_name
        || !level_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'/' | b'.'))
    {
        return Err(format!("ungültiger Level-Name: {level_name:?}"));
    }
    if !position.is_finite()
        || !yaw.is_finite()
        || position.x.abs() > WORLD_BOUND
        || position.y.abs() > WORLD_BOUND
        || position.z.abs() > WORLD_BOUND
    {
        return Err("ungültige Zielposition beim Level-Wechsel".into());
    }
    Ok(())
}

/// Posição a salvar: precisa ser finita e dentro do mundo.
pub fn saved_transform(t: &SavedTransform) -> bool {
    let p = t.position;
    p.is_finite()
        && t.yaw.is_finite()
        && p.x.abs() <= WORLD_BOUND
        && p.y.abs() <= WORLD_BOUND
        && p.z.abs() <= WORLD_BOUND
}

/// Caracteres invisíveis que só servem para enganar quem lê: largura zero, marcas e inversões de
/// direção do texto, separadores de linha/parágrafo, BOM. O ZWJ (U+200D) fica, pois compõe emojis.
fn is_deceptive(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{115F}'
            | '\u{1160}'
            | '\u{17B4}'
            | '\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'
            | '\u{200C}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{2800}'
            | '\u{3164}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{E0000}'..='\u{E0FFF}'
    )
}

/// Normaliza e valida uma mensagem de chat. Retorna o texto limpo: uma linha só, sem caracteres de
/// controle nem invisíveis enganosos, sem espaço nas pontas.
pub fn chat(text: &str) -> Result<String, String> {
    let clean: String = text
        .chars()
        .map(|c| match c {
            '\n' | '\r' | '\t' | '\u{2028}' | '\u{2029}' => ' ',
            c => c,
        })
        .filter(|&c| !c.is_control() && !is_deceptive(c))
        .collect();
    let clean = clean
        // ZWJ e seletores de variação só fazem sentido depois de um caractere visível.
        .trim_start_matches(|c: char| {
            c.is_whitespace() || matches!(c, '\u{200D}' | '\u{FE00}'..='\u{FE0F}')
        })
        .trim_end()
        .to_owned();
    if clean.is_empty() {
        return Err("mensagem vazia".into());
    }
    if clean.chars().count() > CHAT_MAX {
        return Err(format!("mensagem excede {CHAT_MAX} caracteres"));
    }
    Ok(clean)
}

/// Verifica se um estado é numericamente válido e está dentro do mundo.
pub fn player_state(state: &PlayerState) -> Result<(), &'static str> {
    if !state.position.is_finite() || !state.rotation.is_finite() || !state.velocity.is_finite() {
        return Err("valores não finitos");
    }
    let p = state.position;
    if p.x.abs() > WORLD_BOUND || p.y.abs() > WORLD_BOUND || p.z.abs() > WORLD_BOUND {
        return Err("posição fora dos limites do mundo");
    }
    if state.velocity.distance(Vec3::ZERO) > MAX_PLAUSIBLE_SPEED {
        return Err("velocidade implausível");
    }
    Ok(())
}

/// Tamanho máximo de um id de conteúdo (feitiço, item, criatura...).
pub const CONTENT_ID_MAX: usize = 64;
/// Máximo de unidades numa compra.
pub const PURCHASE_MAX: u32 = 99;

/// Id de conteúdo: `a-z`, `0-9`, `_`, de 1 a [`CONTENT_ID_MAX`] caracteres.
pub fn content_id(id: &str) -> bool {
    (1..=CONTENT_ID_MAX).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Tamanho máximo do nome de uma trava do jogo.
pub const GAME_UNLOCK_MAX: usize = 48;
/// Máximo de travas liberadas pelo servidor.
pub const GAME_UNLOCKS_MAX: usize = 200;

/// Trava do jogo a liberar: um nome (`Spell_Lumos`, `FT_OL_Pitt-UponFord_HN_AK`) ou um padrão
/// sobre a lista de travas do jogo, em que `*` vale qualquer trecho (`FT_OL_*`) e um `!` no
/// início exclui o que casar (`!*Test*`). `*` sozinho habilita o modo sandbox
/// (o cliente preserva as travas Spell_*). Letras ASCII, números, `_`, `-`, espaço e `*`, de 1 a
/// [`GAME_UNLOCK_MAX`] caracteres.
pub fn game_unlock(entry: &str) -> bool {
    let name = entry.strip_prefix('!').unwrap_or(entry);
    (1..=GAME_UNLOCK_MAX).contains(&name.len())
        && name.trim() == name
        && (entry == "*" || name.bytes().any(|b| b != b'*'))
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b' ' | b'*'))
}

/// `name` casa com o padrão de [`game_unlock`] (sem o `!`): `*` vale qualquer trecho.
pub fn unlock_matches(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = name.strip_prefix(first) else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else {
        // Sem `*`: nome exato.
        return rest.is_empty();
    };
    for part in middle {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.len() >= last.len() && rest.ends_with(last)
}

/// Alvo de feitiço numericamente válido (ponto finito e dentro do mundo).
pub fn target(t: &crate::gameplay::Target) -> bool {
    match t {
        crate::gameplay::Target::Point(p) => {
            p.is_finite()
                && p.x.abs() <= WORLD_BOUND
                && p.y.abs() <= WORLD_BOUND
                && p.z.abs() <= WORLD_BOUND
        }
        _ => true,
    }
}

/// Pedido de feitiço bem formado (o servidor ainda valida as regras de jogo).
pub fn cast(spell: &str, t: &crate::gameplay::Target) -> Result<(), &'static str> {
    if !content_id(spell) {
        return Err("id de feitiço inválido");
    }
    if !target(t) {
        return Err("alvo inválido");
    }
    Ok(())
}

/// Pedido de compra bem formado.
pub fn purchase(item: &str, quantity: u32) -> Result<(), &'static str> {
    if !content_id(item) {
        return Err("id de item inválido");
    }
    if !(1..=PURCHASE_MAX).contains(&quantity) {
        return Err("quantidade fora do limite");
    }
    Ok(())
}

/// Nome de classe do jogo (`BP_FastTravel_C`, `Tier4_Actor`): letras ASCII, números e `_`, de 1 a
/// [`crate::world_map::CLASS_NAME_MAX`] caracteres. Usado nos arquétipos do mapa.
pub fn class_name(name: &str) -> bool {
    (1..=crate::world_map::CLASS_NAME_MAX).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Padrão de classe numa [`crate::NativeRule`]: como [`class_name`], aceitando `*` (qualquer
/// trecho), com pelo menos um caractere que não seja `*`. Casa com [`unlock_matches`].
pub fn class_pattern(pattern: &str) -> bool {
    (1..=crate::world_map::CLASS_NAME_MAX).contains(&pattern.len())
        && pattern.bytes().any(|b| b != b'*')
        && pattern
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'*')
}

/// Nome ou texto exibido de um objeto do mapa: até [`crate::world_map::MAP_TEXT_MAX`] bytes, sem
/// caracteres de controle (o vazio é aceito).
pub fn map_text(text: &str) -> bool {
    text.len() <= crate::world_map::MAP_TEXT_MAX && !text.chars().any(char::is_control)
}

/// Objeto nativo vindo de uma exportação do cliente: classe válida, nome de objeto do nível
/// (letras ASCII, números, `_`, `-`, `.`) e transformação finita.
pub fn native_object(object: &crate::NativeObject) -> Result<(), &'static str> {
    if !class_name(&object.class) {
        return Err("classe inválida");
    }
    let name_ok = object.name.len() <= 2 * crate::world_map::CLASS_NAME_MAX
        && object
            .name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
    if !name_ok {
        return Err("nome de objeto inválido");
    }
    if !object.transform.is_finite() {
        return Err("posição inválida");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gameplay_requests() {
        use crate::gameplay::Target;
        assert!(content_id("rajada_de_fogo_2"));
        assert!(!content_id("Fogo"));
        assert!(!content_id(""));
        assert!(!content_id(&"a".repeat(CONTENT_ID_MAX + 1)));
        assert!(cast("raio", &Target::Caster).is_ok());
        assert!(cast("raio", &Target::Point(Vec3::new(f32::NAN, 0.0, 0.0))).is_err());
        assert!(
            cast(
                "raio",
                &Target::Point(Vec3::new(WORLD_BOUND * 2.0, 0.0, 0.0))
            )
            .is_err()
        );
        assert!(purchase("pocao", 1).is_ok());
        assert!(purchase("pocao", 0).is_err());
        assert!(purchase("pocao", PURCHASE_MAX + 1).is_err());
        assert!(purchase("Poção", 1).is_err());
    }

    #[test]
    fn game_unlocks() {
        assert!(game_unlock("Spell_Lumos"));
        assert!(game_unlock("FT_OL_Pitt-UponFord_HN_AK"));
        assert!(game_unlock("FT_OL_*"));
        assert!(game_unlock("!*Test*"));
        assert!(game_unlock("*"));
        for bad in [
            "",
            " Spell_Lumos",
            "Spell.Lumos",
            "Feitiço",
            "a\nb",
            "**",
            "!*",
            "!**",
            "!!x",
        ] {
            assert!(!game_unlock(bad), "{bad:?}");
        }
        assert!(!game_unlock(&"a".repeat(GAME_UNLOCK_MAX + 1)));
    }

    #[test]
    fn unlock_patterns() {
        assert!(unlock_matches("Spell_Lumos", "Spell_Lumos"));
        assert!(!unlock_matches("Spell_Lumos", "Spell_Lumos2"));
        assert!(unlock_matches("FT_OL_*", "FT_OL_HamletHearth_HN_BD"));
        assert!(!unlock_matches("FT_OL_*", "M_FT_OL_X"));
        assert!(unlock_matches("*Test*", "FT_Floo_TestA"));
        assert!(unlock_matches("Vendor_Broom*", "Vendor_BroomUpgrade1"));
        assert!(unlock_matches("FT_*Room", "FT_HW_GryffindorCommonRoom"));
        assert!(!unlock_matches("FT_*Room", "FT_HW_RoomOfRequirement"));
        assert!(unlock_matches("A*BA", "ABA"));
        assert!(!unlock_matches("AB*BA", "ABA"), "pedaços não se sobrepõem");
    }

    #[test]
    fn nicknames() {
        assert!(nickname("Sebastian").is_ok());
        for invisible in ['\u{3164}', '\u{115F}', '\u{1160}', '\u{FFA0}'] {
            assert!(nickname(&format!("Luna{invisible}")).is_err());
        }
        assert!(nickname("Poção-de_Wiggen 2").is_ok());
        assert!(nickname("ab").is_err());
        assert!(nickname(" Ominis").is_err());
        assert!(nickname("<script>").is_err());
        assert!(nickname(&"x".repeat(NICKNAME_MAX + 1)).is_err());
    }

    #[test]
    fn passwords_and_tokens() {
        assert!(password("1234567").is_err());
        assert!(password("12345678").is_ok());
        assert!(password(&"x".repeat(PASSWORD_MAX + 1)).is_err());
        assert!(session_token(&"aF".repeat(32)));
        assert!(!session_token("abc"));
        assert!(!session_token(&"zz".repeat(32)));
        assert_eq!(username_key("Ávila"), "ávila");
    }

    #[test]
    fn character_rules() {
        use crate::character::AvatarPreset;
        assert!(character_choice(House::Unknown, Gender::Male).is_err());
        assert!(character_choice(House::Ravenclaw, Gender::Unknown).is_err());
        assert!(character_choice(House::Ravenclaw, Gender::Female).is_ok());

        let preset = |slot, name: &str| AvatarPreset {
            slot,
            name: name.into(),
        };
        let mut look = CharacterLook {
            presets: vec![
                preset(AvatarSlot::HeadStyle, "HeadStyle_Female_03"),
                preset(AvatarSlot::SkinColor, "Skin-07"),
            ],
        };
        assert!(character_look(&look).is_ok());
        look.presets.push(preset(AvatarSlot::SkinColor, "Skin_01"));
        assert!(character_look(&look).is_err(), "slot repetido");
        look.presets.pop();
        look.presets.push(preset(AvatarSlot::HairStyle, "a b"));
        assert!(character_look(&look).is_err(), "espaço no nome");
        assert!(
            character_look(&CharacterLook::default()).is_err(),
            "faltam obrigatórios"
        );
    }

    #[test]
    fn validates_character_outfit() {
        use crate::character::{CharacterOutfit, OutfitPiece};
        let mut outfit = CharacterOutfit {
            pieces: vec![
                OutfitPiece {
                    slot: "Outfit".into(),
                    piece: "Gryffindor_Robe_01".into(),
                },
                OutfitPiece {
                    slot: "Hat".into(),
                    piece: String::new(),
                },
            ],
        };
        assert!(character_outfit(&outfit).is_ok());
        outfit.pieces.push(OutfitPiece {
            slot: "Hat".into(),
            piece: "WizardHat_01".into(),
        });
        assert!(character_outfit(&outfit).is_err(), "doppelter Slot");
        outfit.pieces.pop();
        outfit.pieces.push(OutfitPiece {
            slot: "Back".into(),
            piece: "bad name with spaces".into(),
        });
        assert!(character_outfit(&outfit).is_err(), "Leerzeichen im Piece");
    }

    #[test]
    fn chat_strips_control_chars() {
        assert_eq!(chat("  olá\u{7}  ").unwrap(), "olá");
        assert!(chat("   ").is_err());
        assert_eq!(
            chat("\u{7} oi \u{7}").unwrap(),
            "oi",
            "apara depois de limpar"
        );
        assert_eq!(chat("olá\nmundo\u{2028}fim").unwrap(), "olá mundo fim");
        assert!(
            chat("\u{200B}\u{200D}\u{FEFF}\u{3164}").is_err(),
            "só invisíveis = vazia"
        );
        assert!(chat("\u{FE0F} \u{E0020}\u{34F}").is_err());
        assert_eq!(chat("❤\u{FE0F}").unwrap(), "❤\u{FE0F}");
        assert_eq!(chat("a\u{202E}b").unwrap(), "ab", "sem inverter o texto");
        assert_eq!(
            chat("👩\u{200D}🚀").unwrap(),
            "👩\u{200D}🚀",
            "emoji inteiro"
        );
        assert!(chat(&"x".repeat(CHAT_MAX)).is_ok());
        assert!(chat(&"x".repeat(CHAT_MAX + 1)).is_err());
    }

    #[test]
    fn rejects_nan_state() {
        let mut s = PlayerState::default();
        assert!(player_state(&s).is_ok());
        s.position.x = f32::NAN;
        assert!(player_state(&s).is_err());
    }

    #[test]
    fn map_names_and_patterns() {
        assert!(class_name("BP_FastTravel_C"));
        assert!(!class_name("BP_Door*"));
        assert!(!class_name(""));
        assert!(!class_name("Classe com espaço"));
        assert!(class_pattern("BP_Door*"));
        assert!(class_pattern("*Guard*"));
        assert!(!class_pattern("**"));
        assert!(!class_pattern("BP-Door"));
        assert!(unlock_matches("BP_Door*", "BP_Door_Template_C"));
        assert!(map_text(""));
        assert!(map_text("Porta da torre"));
        assert!(!map_text("linha\nquebrada"));
        let mut object = crate::NativeObject {
            class: "BP_FastTravel_C".into(),
            name: "BP_FastTravel_Hogsmeade_2".into(),
            transform: crate::Transform::default(),
        };
        assert!(native_object(&object).is_ok());
        object.transform.position.x = f32::INFINITY;
        assert!(native_object(&object).is_err());
    }

    #[test]
    fn validates_story_delta() {
        use crate::story::{MissionEntry, StatEntry, StoryDelta};
        let mut delta = StoryDelta {
            tracked_mission: Some("COM_01".into()),
            missions: vec![MissionEntry {
                mission_id: "COM_01".into(),
                title: "Willkommen in Hogwarts".into(),
                step_journal: "Besuche Zauberkunst".into(),
                status: 2,
                current_step: "AttendCharmsClass".into(),
                completed_tasks: vec!["TalkToFig".into()],
                progress_num: 1,
                progress_goal: 3,
            }],
            unlocked_locks: vec!["M_COM_01_Started".into()],
            updated_stats: vec![StatEntry {
                key: "M_WEK_01_FieldGuideGiven".into(),
                value: 1,
            }],
        };
        assert!(story_delta(&delta).is_ok());
        delta.missions[0].title = "Bad\nTitle".into();
        assert!(story_delta(&delta).is_err());
    }
}
