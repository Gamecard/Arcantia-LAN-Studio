//! Feitiços: detecção do lançamento local (#19) e efeito visual dos remotos.
//!
//! - Local: `ue::events` observa `Phoenix.WandTool.OnActiveSpellToolChanged`; a ponte filtra os
//!   do personagem local e aqui traduzimos o alvo (boneco de jogador ou de entidade).
//! - Remoto: só **visual** — extrahiert direkt die echten `UNiagaraSystem*` und
//!   `UParticleSystem*` (aus `MultiFX2_NiagraVfx`/`MultiFX2_Vfx`, aus `AMunitionType_Subsonic`
//!   und aus geladenen Zauber-Niagara-Systemen im GObjects), damit `UFXFilter_IsPlayer` und
//!   fehlende Zauberstab-Bones auf Remote-Puppets die Effekte niemals verschlucken!

use std::collections::HashMap;
use std::time::{Duration, Instant};

use arcantia_protocol::{Rot3, Vec3};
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
/// Máximo de efeitos por lista.
const MAX_FX_PER_LIST: usize = 3;
/// Maximale Anzahl Effekte pro Slot (Muzzle / Impact / SFX).
const MAX_FX_PER_BUCKET: usize = 2;

const MULTI_FX2_BASE_CLASS: &str = "MultiFX2.MultiFX2_Base";
const MULTI_FX2_NIAGARA_CLASS: &str = "Phoenix.MultiFX2_NiagraVfx";
const MULTI_FX2_NIAGARA_VARS_CLASS: &str = "Phoenix.MultiFX2_NiagraVfxWithVars";
const MULTI_FX2_VFX_CLASS: &str = "Phoenix.MultiFX2_Vfx";
const MULTI_FX2_SFX_CLASS: &str = "Phoenix.MultiFX2_Sfx";
const NIAGARA_SYSTEM_CLASS: &str = "Niagara.NiagaraSystem";
const PARTICLE_SYSTEM_CLASS: &str = "Engine.ParticleSystem";
const MUNITION_SUBSONIC_CLASS: &str = "Munitions.MunitionType_Subsonic";
const INCENDIO_SPELL_CLASS: &str = "Phoenix.IncendioSpellTool";
const CHANNELING_SPELL_CLASS: &str = "Phoenix.ChannelingSpellTool";

// Offsets aus `sdk/headers/Phoenix_classes.h`, `NiagaraHelpers_classes.h` & `Munitions_classes.h`
// (werden zur Laufzeit zusätzlich immer über `engine.is_live` + `engine.is_a` verifiziert!).
const OFF_NIAGARA_VFX_SYSTEM: usize = 0x80; // UMultiFX2_NiagraVfx::NiagaraVFX
const OFF_NIAGARA_WITH_VARS_PTR: usize = 0x80; // UMultiFX2_NiagraVfxWithVars::NiagaraVfxWithVars
const OFF_WITH_VARS_SYSTEM: usize = 0x38; // UNiagaraSystemWithVars::NiagaraSystem
const OFF_VFX_PARTICLE: usize = 0x68; // UMultiFX2_Vfx::VFX
const OFF_INCENDIO_FLAME_FX2: usize = 0x868; // AIncendioSpellTool::FlameFX2
const OFF_CHANNEL_TAP_FX2: usize = 0x800; // AChannelingSpellTool::TapActivateFX2
const OFF_CHANNEL_BEAM_FX2: usize = 0x890; // AChannelingSpellTool::BeamFX2
const OFF_MUNITION_HIT_ACTOR_PS: usize = 0x380; // AMunitionType_Subsonic::m_hitActorFX
const OFF_MUNITION_HIT_TERRAIN_PS: usize = 0x388; // AMunitionType_Subsonic::m_hitTerrainFX
const OFF_MUNITION_HIT_ACTOR_NS: usize = 0x3a0; // AMunitionType_Subsonic::m_hitActorNiagaraFX
const OFF_MUNITION_HIT_TERRAIN_NS: usize = 0x3a8; // AMunitionType_Subsonic::m_hitTerrainNiagaraFX

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum VfxKind {
    Niagara,
    Particle,
    MultiFx2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct VfxRef {
    pub ptr: ObjectPtr,
    pub name: (u32, u32),
    pub kind: VfxKind,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct ResolvedSpellVfx {
    pub muzzle: Vec<VfxRef>,
    pub projectile: Option<VfxRef>,
    pub impact: Vec<VfxRef>,
    pub sfx: Vec<VfxRef>,
    pub fallback: bool,
}

impl ResolvedSpellVfx {
    pub fn is_empty(&self) -> bool {
        self.muzzle.is_empty()
            && self.projectile.is_none()
            && self.impact.is_empty()
            && self.sfx.is_empty()
    }

    pub fn visual_count(&self) -> usize {
        self.muzzle.len() + usize::from(self.projectile.is_some()) + self.impact.len()
    }
}

#[derive(Debug, Clone)]
struct CachedFx {
    resolved: ResolvedSpellVfx,
    at: Instant,
}

/// Einmal pro Karte gescannter Index aller geladenen Zauber-`UNiagaraSystem`s,
/// `UParticleSystem`s und `AMunitionType_Subsonic`-CDOs (vermeidet wiederholte GObjects-Scans).
#[derive(Debug, Default)]
struct GlobalSpellVfxIndex {
    scanned: bool,
    vfx: Vec<(String, VfxRef)>,
    munitions: Vec<(String, ObjectPtr)>,
}

fn is_valid_ref(engine: &Engine, v: VfxRef) -> bool {
    if !engine.is_live(v.ptr) || calls::object_name(v.ptr) != Some(v.name) {
        return false;
    }
    let class_name = match v.kind {
        VfxKind::Niagara => NIAGARA_SYSTEM_CLASS,
        VfxKind::Particle => PARTICLE_SYSTEM_CLASS,
        VfxKind::MultiFx2 => MULTI_FX2_BASE_CLASS,
    };
    engine
        .find_class(class_name)
        // SAFETY: `v.ptr` ist geprüft lebendig mit identischem FName; Klasse aus GObjects.
        .is_none_or(|cls| unsafe { engine.is_a(v.ptr, cls) })
}

fn all_valid(engine: &Engine, r: &ResolvedSpellVfx) -> bool {
    r.muzzle.iter().all(|&v| is_valid_ref(engine, v))
        && r.projectile.is_none_or(|v| is_valid_ref(engine, v))
        && r.impact.iter().all(|&v| is_valid_ref(engine, v))
        && r.sfx.iter().all(|&v| is_valid_ref(engine, v))
}

fn make_ref(engine: &Engine, ptr: ObjectPtr, kind: VfxKind) -> Option<VfxRef> {
    if ptr == 0 || !engine.is_live(ptr) {
        return None;
    }
    let name = calls::object_name(ptr)?;
    let v = VfxRef { ptr, name, kind };
    is_valid_ref(engine, v).then_some(v)
}

fn push_unique(list: &mut Vec<VfxRef>, v: VfxRef, cap: usize) {
    if list.len() < cap && !list.iter().any(|x| x.ptr == v.ptr) {
        list.push(v);
    }
}

/// Kernname eines Zaubers für das Matching von Niagara-Systemen und Munitions-CDOs.
/// Beispiel: `"ConfringoSpellTool"` → `"confringo"`, `"BP_DiffindoSpell_C"` → `"diffindo"`.
pub(crate) fn spell_core_name(effect: &str) -> String {
    let mut s = effect.trim().to_ascii_lowercase();
    for prefix in ["bp_", "fx_", "spell_"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.to_owned();
        }
    }
    for suffix in ["_c", "spelltool", "spell", "heavy", "light", "cast"] {
        if let Some(rest) = s.strip_suffix(suffix)
            && rest.len() >= 3
        {
            s = rest.to_owned();
        }
    }
    s.retain(|c| c.is_ascii_alphanumeric());
    s
}

/// Efeitos visuais por `SpellInfo.effect`.
#[derive(Debug, Default)]
pub(super) struct SpellFx {
    cache: HashMap<String, CachedFx>,
    index: GlobalSpellVfxIndex,
}

impl SpellFx {
    /// Ermittelt alle direkten `UNiagaraSystem*` / `UParticleSystem*` (Muzzle, Projektil,
    /// Einschlag) sowie Audio-`MultiFX2` für `effect`.
    pub fn resolve_vfx(
        &mut self,
        engine: &Engine,
        effect: &str,
        now: Instant,
    ) -> ResolvedSpellVfx {
        if let Some(cached) = self.cache.get(effect) {
            let fresh = (!cached.resolved.is_empty() && !cached.resolved.fallback)
                || now.saturating_duration_since(cached.at) < FX_RETRY;
            if fresh && all_valid(engine, &cached.resolved) {
                return cached.resolved.clone();
            }
        }
        self.ensure_index(engine);

        let mut resolved = resolve_for_spell(engine, &self.index, effect);
        if resolved.visual_count() == 0 {
            for preferred in [
                "Confringo",
                "Incendio",
                "Stupefy",
                "Diffindo",
                "BasicCast",
                "Accio",
                "Expelliarmus",
            ] {
                let fb = resolve_for_spell(engine, &self.index, preferred);
                if fb.visual_count() > 0 {
                    resolved.muzzle = fb.muzzle;
                    resolved.projectile = fb.projectile;
                    resolved.impact = fb.impact;
                    if resolved.sfx.is_empty() {
                        resolved.sfx = fb.sfx;
                    }
                    resolved.fallback = true;
                    break;
                }
            }
        }
        // Letzter Sicherheits-Fallback: irgendein geladenes Zauber-VFX-System aus dem Index.
        if resolved.visual_count() == 0
            && let Some((_, v)) = self.index.vfx.first()
            && is_valid_ref(engine, *v)
        {
            resolved.muzzle.push(*v);
            resolved.projectile = Some(*v);
            resolved.impact.push(*v);
            resolved.fallback = true;
        }

        let describe = |list: &[VfxRef]| -> Vec<String> {
            list.iter()
                .map(|v| unsafe { engine.name_of(v.ptr) }.unwrap_or_else(|| "?".into()))
                .collect()
        };
        let proj_name = resolved
            .projectile
            .and_then(|v| unsafe { engine.name_of(v.ptr) });
        if resolved.visual_count() == 0 {
            info!(
                effect,
                "keine direkten Niagara-/Particle-Effekte für Zauber gefunden"
            );
        } else {
            info!(
                effect,
                fallback = resolved.fallback,
                muzzle = ?describe(&resolved.muzzle),
                projectile = ?proj_name,
                impact = ?describe(&resolved.impact),
                sfx = resolved.sfx.len(),
                "Zauber-VFX aufgelöst (direktes Niagara/Particle)"
            );
        }

        self.cache.insert(
            effect.to_owned(),
            CachedFx {
                resolved: resolved.clone(),
                at: now,
            },
        );
        resolved
    }

    /// Troca de mapa / Fast-Travel: alle gecachten Asset-Zeiger verwerfen.
    pub fn clear(&mut self) {
        self.cache.clear();
        self.index = GlobalSpellVfxIndex::default();
    }

    fn ensure_index(&mut self, engine: &Engine) {
        if self.index.scanned {
            return;
        }
        self.index.scanned = true;
        const SPELL_KEYWORDS: &[&str] = &[
            "confringo",
            "incendio",
            "diffindo",
            "stupefy",
            "basiccast",
            "wandcast",
            "accio",
            "levioso",
            "glacius",
            "bombarda",
            "expelliarmus",
            "depulso",
            "descendo",
            "flipendo",
            "arresto",
            "avada",
            "crucio",
            "imperio",
            "lumos",
            "protego",
            "reparo",
            "revelio",
            "oppugno",
            "petrificus",
            "spell_",
        ];
        const EXCLUDE_KEYWORDS: &[&str] = &[
            "ui_",
            "hud_",
            "decal",
            "weather",
            "ambient",
            "footstep",
            "foliage",
            "splash",
            "dust",
            "menu",
            "minimap",
            "map_",
            "debug",
            "fumble",
            "chunkattached",
            "targetattached",
            "cin_",
            "cinematic",
            "residual",
            "tentflap",
            "spidercore",
            "spiderlimbs",
            "blocked",
            "fizzle",
        ];

        for (class_name, kind) in [
            (NIAGARA_SYSTEM_CLASS, VfxKind::Niagara),
            (PARTICLE_SYSTEM_CLASS, VfxKind::Particle),
        ] {
            if let Some(cls) = engine.find_class(class_name) {
                for obj in engine.instances_of(cls) {
                    // SAFETY: `obj` kommt frisch aus GObjects.
                    let Some(raw_name) = (unsafe { engine.name_of(obj) }) else {
                        continue;
                    };
                    let lower = raw_name.to_ascii_lowercase();
                    if EXCLUDE_KEYWORDS.iter().any(|ex| lower.contains(ex)) {
                        continue;
                    }
                    if !SPELL_KEYWORDS.iter().any(|kw| lower.contains(kw)) {
                        continue;
                    }
                    if let Some(fname) = calls::object_name(obj) {
                        self.index.vfx.push((
                            lower,
                            VfxRef {
                                ptr: obj,
                                name: fname,
                                kind,
                            },
                        ));
                    }
                }
            }
        }
        if let Some(mun_class) = engine.find_class(MUNITION_SUBSONIC_CLASS) {
            for obj in engine.cdos_of(mun_class) {
                // SAFETY: `obj` kommt frisch aus GObjects.
                let Some(raw_name) = (unsafe { engine.name_of(obj) }) else {
                    continue;
                };
                self.index
                    .munitions
                    .push((raw_name.to_ascii_lowercase(), obj));
            }
        }
        info!(
            vfx = self.index.vfx.len(),
            munitions = self.index.munitions.len(),
            "Zauber-VFX-Index aus GObjects aufgebaut"
        );
    }
}

fn unwrap_multifx2(engine: &Engine, fx: ObjectPtr) -> Option<VfxRef> {
    if fx == 0 || !engine.is_live(fx) {
        return None;
    }
    if let Some(cls) = engine.find_class(MULTI_FX2_NIAGARA_CLASS)
        // SAFETY: `fx` geprüft lebendig, `cls` aus GObjects.
        && unsafe { engine.is_a(fx, cls) }
        && let Some(ns) = read_checked::<ObjectPtr>(fx + OFF_NIAGARA_VFX_SYSTEM)
        && let Some(v) = make_ref(engine, ns, VfxKind::Niagara)
    {
        return Some(v);
    }
    if let Some(cls) = engine.find_class(MULTI_FX2_NIAGARA_VARS_CLASS)
        // SAFETY: `fx` geprüft lebendig, `cls` aus GObjects.
        && unsafe { engine.is_a(fx, cls) }
        && let Some(with_vars) = read_checked::<ObjectPtr>(fx + OFF_NIAGARA_WITH_VARS_PTR)
        && engine.is_live(with_vars)
        && let Some(ns) = read_checked::<ObjectPtr>(with_vars + OFF_WITH_VARS_SYSTEM)
        && let Some(v) = make_ref(engine, ns, VfxKind::Niagara)
    {
        return Some(v);
    }
    if let Some(cls) = engine.find_class(MULTI_FX2_VFX_CLASS)
        // SAFETY: `fx` geprüft lebendig, `cls` aus GObjects.
        && unsafe { engine.is_a(fx, cls) }
        && let Some(ps) = read_checked::<ObjectPtr>(fx + OFF_VFX_PARTICLE)
        && let Some(v) = make_ref(engine, ps, VfxKind::Particle)
    {
        return Some(v);
    }
    if let Some(cls) = engine.find_class(MULTI_FX2_SFX_CLASS)
        // SAFETY: `fx` geprüft lebendig, `cls` aus GObjects.
        && unsafe { engine.is_a(fx, cls) }
    {
        return make_ref(engine, fx, VfxKind::MultiFx2);
    }
    None
}

fn read_fx_array(engine: &Engine, obj: ObjectPtr, offset: usize) -> Vec<VfxRef> {
    let mut out = Vec::new();
    let Some(array) = read_checked::<RawArray>(obj + offset) else {
        return out;
    };
    if array.data == 0 || array.num <= 0 || array.num > 64 {
        return out;
    }
    let count = (array.num as usize).min(MAX_FX_PER_LIST);
    for i in 0..count {
        if let Some(fx) = read_checked::<ObjectPtr>(array.data + i * 8)
            && let Some(v) = unwrap_multifx2(engine, fx)
            && !out.iter().any(|x: &VfxRef| x.ptr == v.ptr)
        {
            out.push(v);
        }
    }
    out
}

fn resolve_for_spell(
    engine: &Engine,
    index: &GlobalSpellVfxIndex,
    effect: &str,
) -> ResolvedSpellVfx {
    let mut out = ResolvedSpellVfx::default();

    // 1) Direkt aus dem SpellTool-CDO: MultiFX2 -> echte UNiagaraSystem* / UParticleSystem* auspacken!
    if let Some(spell_tool_class) = engine.find_class(spell_tool::FULL_NAME) {
        for candidate in effect_class_candidates(effect) {
            let Some(cdo_name) = blueprint_cdo_name(&candidate) else {
                continue;
            };
            let Some(cdo) = engine.find_object(&cdo_name) else {
                continue;
            };
            // SAFETY: `cdo` und Klasse kommen aus GObjects.
            if !unsafe { engine.is_a(cdo, spell_tool_class) } {
                debug!(candidate = %candidate, "não é um SpellTool");
                continue;
            }
            for v in read_fx_array(engine, cdo, spell_tool::offsets::MUZZLE_FX2)
                .into_iter()
                .chain(read_fx_array(engine, cdo, spell_tool::offsets::PREP_MUZZLE_FX2))
            {
                match v.kind {
                    VfxKind::MultiFx2 => push_unique(&mut out.sfx, v, MAX_FX_PER_BUCKET),
                    VfxKind::Niagara | VfxKind::Particle => {
                        push_unique(&mut out.muzzle, v, MAX_FX_PER_BUCKET);
                    }
                }
            }
            for v in read_fx_array(engine, cdo, spell_tool::offsets::PROJECTILE_FIRED_FX2) {
                match v.kind {
                    VfxKind::MultiFx2 => push_unique(&mut out.sfx, v, MAX_FX_PER_BUCKET),
                    VfxKind::Niagara | VfxKind::Particle => {
                        if out.projectile.is_none() {
                            out.projectile = Some(v);
                        }
                        push_unique(&mut out.muzzle, v, MAX_FX_PER_BUCKET);
                    }
                }
            }
            for v in read_fx_array(engine, cdo, spell_tool::offsets::STATE_EFFECT_FX2) {
                if v.kind != VfxKind::MultiFx2 {
                    push_unique(&mut out.impact, v, MAX_FX_PER_BUCKET);
                }
            }
            if let Some(inc_cls) = engine.find_class(INCENDIO_SPELL_CLASS)
                // SAFETY: `cdo` und Klasse aus GObjects.
                && unsafe { engine.is_a(cdo, inc_cls) }
            {
                for v in read_fx_array(engine, cdo, OFF_INCENDIO_FLAME_FX2) {
                    if v.kind != VfxKind::MultiFx2 {
                        push_unique(&mut out.muzzle, v, MAX_FX_PER_BUCKET);
                        push_unique(&mut out.impact, v, MAX_FX_PER_BUCKET);
                    }
                }
            }
            if let Some(ch_cls) = engine.find_class(CHANNELING_SPELL_CLASS)
                // SAFETY: `cdo` und Klasse aus GObjects.
                && unsafe { engine.is_a(cdo, ch_cls) }
            {
                for v in read_fx_array(engine, cdo, OFF_CHANNEL_TAP_FX2)
                    .into_iter()
                    .chain(read_fx_array(engine, cdo, OFF_CHANNEL_BEAM_FX2))
                {
                    if v.kind != VfxKind::MultiFx2 {
                        if out.projectile.is_none() {
                            out.projectile = Some(v);
                        }
                        push_unique(&mut out.muzzle, v, MAX_FX_PER_BUCKET);
                    }
                }
            }
            if out.visual_count() > 0 {
                break;
            }
        }
    }

    let core = spell_core_name(effect);
    if core.len() >= 3 {
        // 2) Echte Treffer-/Explosions-Niagara-Systeme aus AMunitionType_Subsonic-CDOs!
        for (mun_name, mun_cdo) in &index.munitions {
            if !mun_name.contains(&core) || !engine.is_live(*mun_cdo) {
                continue;
            }
            for off in [OFF_MUNITION_HIT_ACTOR_NS, OFF_MUNITION_HIT_TERRAIN_NS] {
                if let Some(ns) = read_checked::<ObjectPtr>(*mun_cdo + off)
                    && let Some(v) = make_ref(engine, ns, VfxKind::Niagara)
                {
                    push_unique(&mut out.impact, v, MAX_FX_PER_BUCKET);
                }
            }
            for off in [OFF_MUNITION_HIT_ACTOR_PS, OFF_MUNITION_HIT_TERRAIN_PS] {
                if let Some(ps) = read_checked::<ObjectPtr>(*mun_cdo + off)
                    && let Some(v) = make_ref(engine, ps, VfxKind::Particle)
                {
                    push_unique(&mut out.impact, v, MAX_FX_PER_BUCKET);
                }
            }
        }

        // 3) Geladene Niagara-/Particle-Assets aus dem GObjects-Index nach Priorität bewerten!
        let mut impact_candidates: Vec<(u8, VfxRef)> = Vec::new();
        let mut proj_candidates: Vec<(u8, VfxRef)> = Vec::new();
        let mut muzzle_candidates: Vec<(u8, VfxRef)> = Vec::new();

        for (vfx_name, v) in &index.vfx {
            if !vfx_name.contains(&core) || !is_valid_ref(engine, *v) {
                continue;
            }
            if vfx_name.contains("terrainimpact") || vfx_name.contains("impact_terrain") {
                let score = if vfx_name.contains("skill_") { 80 } else { 100 };
                impact_candidates.push((score, *v));
            } else if vfx_name.contains("impact") {
                let score = if vfx_name.contains("skill_") { 55 } else { 90 };
                impact_candidates.push((score, *v));
            } else if vfx_name.contains("explo")
                || vfx_name.contains("blast")
                || vfx_name.contains("burst")
                || vfx_name.contains("taphit")
                || vfx_name.contains("aoe")
                || vfx_name.contains("hit")
            {
                impact_candidates.push((75, *v));
            } else if vfx_name.contains("proj")
                || vfx_name.contains("bolt")
                || vfx_name.contains("beam")
                || vfx_name.contains("trail")
                || vfx_name.contains("fireball")
                || vfx_name.contains("orb")
                || vfx_name.contains("missile")
                || vfx_name.contains("ribbon")
            {
                proj_candidates.push((100, *v));
            } else if vfx_name.contains("muzzle")
                || vfx_name.contains("cast")
                || vfx_name.contains("wand")
                || vfx_name.contains("prep")
                || vfx_name.contains("flash")
            {
                let score = if vfx_name.contains("prep") { 60 } else { 90 };
                muzzle_candidates.push((score, *v));
            }
        }
        impact_candidates.sort_by(|a, b| b.0.cmp(&a.0));
        proj_candidates.sort_by(|a, b| b.0.cmp(&a.0));
        muzzle_candidates.sort_by(|a, b| b.0.cmp(&a.0));

        for (_, v) in impact_candidates {
            push_unique(&mut out.impact, v, MAX_FX_PER_BUCKET);
        }
        if out.projectile.is_none()
            && let Some((_, v)) = proj_candidates.first()
        {
            out.projectile = Some(*v);
        }
        for (_, v) in muzzle_candidates {
            push_unique(&mut out.muzzle, v, MAX_FX_PER_BUCKET);
        }
    }

    // 4) Lücken auffüllen, damit jeder Zauber Muzzle, Projektil UND Einschlag hat.
    if out.projectile.is_none() {
        out.projectile = out.muzzle.first().copied().or_else(|| out.impact.first().copied());
    }
    if out.muzzle.is_empty()
        && let Some(p) = out.projectile.or_else(|| out.impact.first().copied())
    {
        out.muzzle.push(p);
    }
    if out.impact.is_empty()
        && let Some(p) = out.projectile.or_else(|| out.muzzle.first().copied())
    {
        out.impact.push(p);
    }
    out
}

/// Traduz um lançamento do jogo. `target` é o ator em que o jogo travou a mira (0 = nenhum),
/// `aim_point` ist ein per 3D-`LineTraceSingle` bestimmter echter Boden-/Wand-Trefferpunkt.
pub(super) fn local_cast(
    engine: &Engine,
    raw: &RawCast,
    target: ObjectPtr,
    aim_point: Option<Vec3>,
    aim: Option<Rot3>,
    key_of: impl Fn(ObjectPtr) -> Option<PuppetKey>,
) -> Option<LocalCast> {
    // SAFETY: FName copiado do SpellTool na game thread; o pool foi validado em Engine::init.
    let database = unsafe { engine.names.resolve(raw.database_name) };
    // SAFETY: a classe do SpellTool é um UClass do GObjects (lido no observador).
    let class = unsafe { engine.name_of(raw.tool_class) };
    let game_spell = cast_spell_name(database.as_deref(), class.as_deref())?;
    let target = if target == 0 {
        aim_point.map_or(CastTarget::None, CastTarget::Point)
    } else {
        match key_of(target) {
            Some(PuppetKey::Player(id)) => CastTarget::Player(id),
            Some(PuppetKey::Entity(id)) => CastTarget::Entity(id),
            None => aim_point.map_or(CastTarget::None, CastTarget::Point),
        }
    };
    Some(LocalCast {
        game_spell,
        target,
        aim,
    })
}
