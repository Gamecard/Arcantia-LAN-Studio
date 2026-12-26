//! Feitiços: detecção do lançamento local (#19) e efeito visual dos remotos.
//!
//! - Local: `ue::events` observa `Phoenix.WandTool.OnActiveSpellToolChanged`; a ponte filtra os
//!   do personagem local e aqui traduzimos o alvo (boneco de jogador ou de entidade).
//! - Remoto: só **visual**. Pegamos os efeitos `MuzzleFX2`/`ProjectileFiredFX2` do objeto
//!   padrão da classe do feitiço (`BP_<Nome>Spell_C`, herda de `Phoenix.SpellTool`) e os
//!   disparamos com `MultiFX2Manager.SpawnFX` no boneco de quem lançou. Não chamamos nada que
//!   aplique dano no jogo: dano é do servidor.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use arcantia_protocol::Rot3;
use arcantia_sdk::phoenix::spell_tool;
use tracing::{debug, info};

use super::calls;
use super::puppets::PuppetKey;
use crate::sync::spells::{
    CastTarget, LocalCast, blueprint_cdo_name, cast_spell_name, effect_class_candidates,
};
use crate::ue::call::RawArray;
use crate::ue::events::RawCast;
use crate::ue::memory::read_checked;
use crate::ue::{Engine, ObjectPtr};

/// Quanto esperar antes de procurar de novo um feitiço cuja classe não estava carregada.
const FX_RETRY: Duration = Duration::from_secs(10);
/// Máximo de efeitos por lista (`MuzzleFX2`, `ProjectileFiredFX2`, `PrepMuzzleFX2`, `StateEffectFX2`).
const MAX_FX_PER_LIST: usize = 3;
/// Maximale Anzahl Effekte pro Zauber-Cast (damit MultiFX2 nicht überflutet wird).
const MAX_FX_TOTAL: usize = 4;
const MULTI_FX2_BASE_CLASS: &str = "MultiFX2.MultiFX2_Base";

#[derive(Debug, Clone)]
struct CachedFx {
    assets: Vec<(ObjectPtr, (u32, u32))>,
    fallback: bool,
    at: Instant,
}

fn is_valid_fx(engine: &Engine, ptr: ObjectPtr, name: (u32, u32)) -> bool {
    if !engine.is_live(ptr) || calls::object_name(ptr) != Some(name) {
        return false;
    }
    engine
        .find_class(MULTI_FX2_BASE_CLASS)
        // SAFETY: `ptr` ist geprüft lebendig mit identischem FName; Klasse aus GObjects.
        .is_none_or(|cls| unsafe { engine.is_a(ptr, cls) })
}

/// Efeitos visuais por `SpellInfo.effect`.
#[derive(Debug, Default)]
pub(super) struct SpellFx {
    cache: HashMap<String, CachedFx>,
}

impl SpellFx {
    /// Efeitos (`UMultiFX2_Base*`) do feitiço `effect`. Varre o GObjects na primeira vez
    /// (fora da game thread); falhas e fallbacks são reavaliados após [`FX_RETRY`].
    /// Gibt `(assets, is_fallback)` zurück.
    pub fn assets(
        &mut self,
        engine: &Engine,
        effect: &str,
        now: Instant,
    ) -> (Vec<ObjectPtr>, bool) {
        if let Some(cached) = self.cache.get(effect) {
            let fresh = (!cached.assets.is_empty() && !cached.fallback)
                || now.saturating_duration_since(cached.at) < FX_RETRY;
            if fresh
                && cached
                    .assets
                    .iter()
                    .all(|&(a, name)| is_valid_fx(engine, a, name))
            {
                let ptrs = cached.assets.iter().map(|&(a, _)| a).collect();
                return (ptrs, cached.fallback);
            }
        }
        let exact = resolve(engine, effect);
        let (assets, fallback) = if !exact.is_empty() {
            (exact, false)
        } else {
            let fb = resolve_fallback(engine);
            (fb, true)
        };
        if assets.is_empty() {
            info!(
                effect,
                "efeitos do feitiço não encontrados (nenhum SpellTool carregado?)"
            );
        } else if fallback {
            info!(
                effect,
                count = assets.len(),
                "efeito específico não carregado; usando fallback de SpellTool carregado"
            );
        } else {
            info!(
                effect,
                count = assets.len(),
                "efeitos do feitiço localizados"
            );
        }
        let tagged: Vec<(ObjectPtr, (u32, u32))> = assets
            .iter()
            .filter_map(|&ptr| Some((ptr, calls::object_name(ptr)?)))
            .collect();
        let ptrs: Vec<ObjectPtr> = tagged.iter().map(|&(a, _)| a).collect();
        self.cache.insert(
            effect.to_owned(),
            CachedFx {
                assets: tagged,
                fallback,
                at: now,
            },
        );
        (ptrs, fallback)
    }

    /// Troca de mapa: assets podem ter sido descarregados.
    pub fn clear(&mut self) {
        self.cache.clear();
    }
}

fn read_cdo_fx(engine: &Engine, cdo: ObjectPtr) -> Vec<ObjectPtr> {
    let mut assets = Vec::new();
    for offset in [
        spell_tool::offsets::MUZZLE_FX2,
        spell_tool::offsets::PROJECTILE_FIRED_FX2,
        spell_tool::offsets::PREP_MUZZLE_FX2,
        spell_tool::offsets::STATE_EFFECT_FX2,
    ] {
        if assets.len() >= MAX_FX_TOTAL {
            break;
        }
        let Some(array) = read_checked::<RawArray>(cdo + offset) else {
            continue;
        };
        if array.data == 0 || array.num <= 0 || array.num > 64 {
            continue;
        }
        let count = (array.num as usize).min(MAX_FX_PER_LIST);
        for i in 0..count {
            if assets.len() >= MAX_FX_TOTAL {
                break;
            }
            if let Some(fx) = read_checked::<usize>(array.data + i * 8)
                && fx != 0
                && engine.is_live(fx)
                && !assets.contains(&fx)
            {
                assets.push(fx);
            }
        }
    }
    assets
}

fn resolve(engine: &Engine, effect: &str) -> Vec<ObjectPtr> {
    let Some(spell_tool_class) = engine.find_class(spell_tool::FULL_NAME) else {
        return Vec::new();
    };
    for candidate in effect_class_candidates(effect) {
        let Some(cdo_name) = blueprint_cdo_name(&candidate) else {
            continue;
        };
        let Some(cdo) = engine.find_object(&cdo_name) else {
            continue;
        };
        // SAFETY: `cdo` e a classe vieram do GObjects; `is_a` só lê a cadeia de classes.
        if !unsafe { engine.is_a(cdo, spell_tool_class) } {
            debug!(candidate = %candidate, "não é um SpellTool");
            continue;
        }
        let assets = read_cdo_fx(engine, cdo);
        if !assets.is_empty() {
            return assets;
        }
    }
    Vec::new()
}

/// Fallback: falls der Empfänger diesen spezifischen Zauber-Blueprint noch nicht geladen hat,
/// nutzt er die Effekte eines bereits im Spiel geladenen Standard-Zaubers, damit der Mitspieler
/// den Zauber-Lichtblitz trotzdem sieht.
fn resolve_fallback(engine: &Engine) -> Vec<ObjectPtr> {
    for preferred in ["Stupefy", "Confringo", "Incendio", "Diffindo", "Reparo", "Accio"] {
        let assets = resolve(engine, preferred);
        if !assets.is_empty() {
            return assets;
        }
    }
    let Some(spell_tool_class) = engine.find_class(spell_tool::FULL_NAME) else {
        return Vec::new();
    };
    for obj in engine.instances_of(spell_tool_class) {
        let assets = read_cdo_fx(engine, obj);
        if !assets.is_empty() {
            return assets;
        }
    }
    Vec::new()
}

/// Traduz um lançamento do jogo. `target` é o ator em que o jogo travou a mira (0 = nenhum).
pub(super) fn local_cast(
    engine: &Engine,
    raw: &RawCast,
    target: ObjectPtr,
    aim: Option<Rot3>,
    key_of: impl Fn(ObjectPtr) -> Option<PuppetKey>,
) -> Option<LocalCast> {
    // SAFETY: FName copiado do SpellTool na game thread; o pool foi validado em Engine::init.
    let database = unsafe { engine.names.resolve(raw.database_name) };
    // SAFETY: a classe do SpellTool é um UClass do GObjects (lido no observador).
    let class = unsafe { engine.name_of(raw.tool_class) };
    let game_spell = cast_spell_name(database.as_deref(), class.as_deref())?;
    // Alvo que não é nosso (objeto do cenário) não existe para o servidor.
    let target = match key_of(target).filter(|_| target != 0) {
        Some(PuppetKey::Player(id)) => CastTarget::Player(id),
        Some(PuppetKey::Entity(id)) => CastTarget::Entity(id),
        None => CastTarget::None,
    };
    Some(LocalCast {
        game_spell,
        target,
        aim,
    })
}
