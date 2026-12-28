//! Feitiços: detecção do lançamento local (#19) e efeito visual dos remotos.
//!
//! - Local: `ue::events` observa `Phoenix.WandTool.OnActiveSpellToolChanged`; a ponte filtra os
//!   do personagem local e aqui traduzimos o alvo (boneco de jogador ou de entidade).
//! - Remoto: só **visual** — extrahiert direkt die echten `UNiagaraSystem*` und
//!   `UParticleSystem*` (aus `MultiFX2_NiagraVfx`/`MultiFX2_Vfx`, aus `AMunitionType_Subsonic`
//!   und aus geladenen Zauber-Niagara-Systemen im GObjects), damit `UFXFilter_IsPlayer` und
//!   fehlende Zauberstab-Bones auf Remote-Puppets die Effekte niemals verschlucken!

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use arcantia_protocol::{Rot3, Vec3};
use arcantia_sdk::phoenix::spell_tool;
use arcantia_sdk::ue::UObjectBase;
use tracing::{debug, info};

use super::calls;
use super::puppets::PuppetKey;
use crate::sync::spells::{
    CastTarget, LocalCast, cast_spell_name, effect_class_candidates, game_spell_name,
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
const NIAGARA_COMPONENT_CLASS: &str = "Niagara.NiagaraComponent";
const PARTICLE_COMPONENT_CLASS: &str = "Engine.ParticleSystemComponent";
const BLUEPRINT_GENERATED_CLASS: &str = "Engine.BlueprintGeneratedClass";
const CORE_CLASS: &str = "CoreUObject.Class";
const MUNITION_BASE_CLASS: &str = "Munitions.MunitionType_Base";
const MUNITION_SUBSONIC_CLASS: &str = "Munitions.MunitionType_Subsonic";
const MUNITION_SUBSONIC_SPELL_CLASS: &str = "Phoenix.MunitionType_SubsonicSpell";
const INCENDIO_SPELL_CLASS: &str = "Phoenix.IncendioSpellTool";
const CHANNELING_SPELL_CLASS: &str = "Phoenix.ChannelingSpellTool";
const PROTEGO_SPELL_CLASS: &str = "Phoenix.ProtegoSpellTool";
const REVELIO_SPELL_CLASS: &str = "Phoenix.RevelioSpellTool";
const DESCENDO_SPELL_CLASS: &str = "Phoenix.DescendoSpellTool";
const GLACIUS_SPELL_CLASS: &str = "Phoenix.GlaciusSpellTool";
const LEVIOSO_SPELL_CLASS: &str = "Phoenix.LeviosoSpellTool";
const ARRESTO_SPELL_CLASS: &str = "Phoenix.ArrestoMomentumSpellTool";

// Offsets aus `sdk/headers/Phoenix_classes.h`, `Phoenix_struct.h`, `Engine_classes.h`,
// `Niagara_classes.h` & `Munitions_classes.h` (werden zur Laufzeit zusätzlich immer über
// `engine.is_live` + `engine.is_a` verifiziert!).
const OFF_NIAGARA_VFX_SYSTEM: usize = 0x80; // UMultiFX2_NiagraVfx::NiagaraVFX
const OFF_NIAGARA_WITH_VARS_PTR: usize = 0x80; // UMultiFX2_NiagraVfxWithVars::NiagaraVfxWithVars
const OFF_WITH_VARS_SYSTEM: usize = 0x38; // UNiagaraSystemWithVars::NiagaraSystem
const OFF_VFX_PARTICLE: usize = 0x68; // UMultiFX2_Vfx::VFX
const OFF_SPELL_IMPACT_LEVEL_ARRAY: usize = 0x3b8; // ASpellTool::ImpactLevelDataArray (TArray<FImpactLevelData>)
const IMPACT_LEVEL_STRIDE: usize = 0x90; // sizeof(FImpactLevelData)
const IMPACT_OFF_MUNITION_ACTOR: usize = 0x08; // FImpactLevelData::MunitionActor
const IMPACT_OFF_HIT_ACTOR_FX2: usize = 0x10; // FImpactLevelData::HitActorFX2
const IMPACT_OFF_HIT_TERRAIN_FX2: usize = 0x20; // FImpactLevelData::HitTerrainFX2
const IMPACT_OFF_AFFECT_TARGET_FX2: usize = 0x80; // FImpactLevelData::AffectTargetFX2
const OFF_BPGC_COMPONENT_TEMPLATES: usize = 0x248; // UBlueprintGeneratedClass::ComponentTemplates
const OFF_BPGC_SCS: usize = 0x278; // UBlueprintGeneratedClass::SimpleConstructionScript
const OFF_SCS_ALL_NODES: usize = 0x38; // USimpleConstructionScript::AllNodes
const OFF_SCS_NODE_TEMPLATE: usize = 0x30; // USCS_Node::ComponentTemplate
const OFF_FX_COMPONENT_ASSET: usize = 0x480; // UNiagaraComponent::Asset / UParticleSystemComponent::Template
const OFF_INCENDIO_FLAME_FX2: usize = 0x870; // AIncendioSpellTool::FlameFX2 (Build 1.0.2206568)
const OFF_CHANNEL_TAP_FX2: usize = 0x808; // AChannelingSpellTool::TapActivateFX2
const OFF_CHANNEL_BEAM_FX2: usize = 0x898; // AChannelingSpellTool::BeamFX2
const OFF_PROTEGO_ACTIVATE_FX2: usize = 0x998; // AProtegoSpellTool::ProtegoActivateFX2
const OFF_PROTEGO_LOOP_FX2: usize = 0x9c8; // AProtegoSpellTool::ProtegoLoopFX2
const OFF_PROTEGO_DEACTIVATE_FX2: usize = 0xa88; // AProtegoSpellTool::ProtegoDeactivateFX2
const OFF_REVELIO_GLOBAL_FX2: usize = 0x848; // ARevelioSpellTool::GlobalFX2
const OFF_REVELIO_INTERACTIVE_FX2: usize = 0x858; // ARevelioSpellTool::InteractiveFX2
const OFF_DESCENDO_SLAM_FX2: usize = 0x880; // ADescendoSpellTool::GroundSlamFX2
const OFF_DESCENDO_PUSH_FX2: usize = 0x890; // ADescendoSpellTool::GroundPushFX2
const OFF_GLACIUS_FROZEN_FX2: usize = 0x870; // AGlaciusSpellTool::FrozenFX2
const OFF_GLACIUS_BREAKOUT_FX2: usize = 0x890; // AGlaciusSpellTool::BreakoutFrozenFX2
const OFF_LEVIOSO_FX2: usize = 0x870; // ALeviosoSpellTool::LeviosoFX2
const OFF_ARRESTO_FX2: usize = 0x890; // AArrestoMomentumSpellTool::ArrestoMomentumFX2
const OFF_SUBSONIC_AOE: usize = 0x378; // AMunitionType_Subsonic::m_AOE
const OFF_SUBSONIC_SPELL_AOE: usize = 0x3c0; // AMunitionType_SubsonicSpell::m_AOE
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
    pub impact_sfx: Vec<VfxRef>,
    pub fallback: bool,
}

impl ResolvedSpellVfx {
    pub fn is_empty(&self) -> bool {
        self.muzzle.is_empty()
            && self.projectile.is_none()
            && self.impact.is_empty()
            && self.sfx.is_empty()
            && self.impact_sfx.is_empty()
    }

    pub fn visual_count(&self) -> usize {
        self.muzzle.len() + usize::from(self.projectile.is_some()) + self.impact.len()
    }
}

#[derive(Debug, Clone)]
struct CachedFx {
    resolved: ResolvedSpellVfx,
    has_cdo: bool,
    at: Instant,
}

/// Einmal pro Karte gescannter O(1)-Index aller geladenen Zauber-`UNiagaraSystem`s,
/// `UParticleSystem`s, `AMunitionType_Subsonic`-CDOs und `ASpellTool`-CDOs (vermeidet
/// teure 500-ms-`find_object`-Scans beim Eintreffen eines Zaubers!).
#[derive(Debug, Default)]
struct GlobalSpellVfxIndex {
    scanned: bool,
    last_scan: Option<Instant>,
    vfx: Vec<(String, VfxRef)>,
    /// `(lower_name, cdo_ptr, fname_identity)` für geladene `AMunitionType_Subsonic`-CDOs.
    munitions: Vec<(String, ObjectPtr, (u32, u32))>,
    /// Key = Klassenname klein geschrieben (z. B. `"bp_confringospell_c"`),
    /// Value = `(Default__*-CDO, fname_identity)`.
    spell_cdos: HashMap<String, (ObjectPtr, (u32, u32))>,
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
        && r.impact_sfx.iter().all(|&v| is_valid_ref(engine, v))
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

fn spell_search_terms(core: &str) -> Vec<&str> {
    match core {
        "stupefy" | "stupify" | "wandcast" | "basiccast" | "pewpew" => {
            vec!["stupefy", "stupify", "wandcast", "basiccast", "pewpew"]
        }
        "shadowblink" | "blink" | "swift" => {
            vec!["shadowblink", "blink", "apparition", "ancientmagic", "depulso"]
        }
        "dodgeroll" | "dodge" => vec!["dodge", "apparition", "depulso"],
        "imperius" | "imperio" => vec!["imperius", "imperio"],
        "avadakedavra" | "avada" => vec!["avadakedavra", "avada"],
        "arrestomomentum" | "arresto" => vec!["arrestomomentum", "arresto"],
        _ => vec![core],
    }
}

fn is_tiny_wand_spark_name(lower_name: &str) -> bool {
    lower_name.contains("wandtip") || lower_name.contains("prepmuzzle")
}

/// Efeitos visuais por `SpellInfo.effect`.
#[derive(Debug, Default)]
pub(super) struct SpellFx {
    cache: HashMap<String, CachedFx>,
    index: GlobalSpellVfxIndex,
    /// Bereits einmal versuchte `SpellTool`-Blueprint-Nachladungen auf der aktuellen Karte.
    tried_blueprints: HashSet<String>,
}

impl SpellFx {
    /// Wärmt den gesamten Zauber-VFX- & CDO-Index bereits beim Welteintritt vor, damit selbst
    /// der allererste empfangene Zauber in < 0,05 ms ohne GObjects-Scan startet.
    pub fn warm(&mut self, engine: &Engine) {
        self.ensure_index(engine, Instant::now());
    }

    /// Prüft in O(1), ob das Original-`SpellTool`-CDO für `effect` noch fehlt und einmalig
    /// asynchron über `WandTool.LoadSpellByName(..., Async = true)` angefordert werden sollte.
    pub fn async_spell_to_request(&mut self, engine: &Engine, effect: &str, now: Instant) -> Option<String> {
        self.ensure_index(engine, now);
        if self.has_loaded_cdo(engine, effect) || !self.tried_blueprints.insert(effect.to_owned()) {
            return None;
        }
        game_spell_name(effect).map(str::to_owned)
    }

    fn has_loaded_cdo(&self, engine: &Engine, effect: &str) -> bool {
        let spell_tool_cls = engine.find_class(spell_tool::FULL_NAME);
        effect_class_candidates(effect).into_iter().any(|candidate| {
            let short = candidate
                .rsplit_once('.')
                .map(|(_, cls)| cls)
                .unwrap_or(&candidate)
                .to_ascii_lowercase();
            self.index
                .spell_cdos
                .get(&short)
                .is_some_and(|&(cdo, saved_name)| {
                    engine.is_live(cdo)
                        && calls::object_name(cdo) == Some(saved_name)
                        // SAFETY: `cdo` ist geprüft lebendig mit identischem FName; `cls` aus GObjects.
                        && spell_tool_cls.is_some_and(|cls| unsafe { engine.is_a(cdo, cls) })
                })
        })
    }

    /// Ermittelt alle direkten `UNiagaraSystem*` / `UParticleSystem*` (Muzzle, Projektil,
    /// Einschlag) sowie Audio-`MultiFX2` für `effect` in O(1) ohne GObjects-Linearscan.
    pub fn resolve_vfx(
        &mut self,
        engine: &Engine,
        effect: &str,
        now: Instant,
    ) -> ResolvedSpellVfx {
        self.ensure_index(engine, now);
        let mut has_cdo_now = self.has_loaded_cdo(engine, effect);
        if let Some(cached) = self.cache.get(effect).cloned() {
            // Falls für diesen Zauber vor >= 2,5 s ein asynchroner Preload lief und das CDO damals
            // noch fehlte, aktualisieren wir einmalig den schnellen Single-Pass-Index (~12 ms).
            if !cached.has_cdo
                && self
                    .index
                    .last_scan
                    .is_some_and(|t| now.saturating_duration_since(t) >= Duration::from_millis(2500))
                && now.saturating_duration_since(cached.at) >= Duration::from_millis(2500)
            {
                self.index.scanned = false;
                self.ensure_index(engine, now);
                has_cdo_now = self.has_loaded_cdo(engine, effect);
            }
            let cdo_upgraded = has_cdo_now && !cached.has_cdo;
            let fresh = !cdo_upgraded
                && ((!cached.resolved.is_empty() && !cached.resolved.fallback && cached.has_cdo)
                    || now.saturating_duration_since(cached.at) < FX_RETRY);
            if fresh && all_valid(engine, &cached.resolved) {
                return cached.resolved.clone();
            }
        }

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
                    if resolved.impact_sfx.is_empty() {
                        resolved.impact_sfx = fb.impact_sfx;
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
                // SAFETY: `v.ptr` wurde bei Aufnahme in `ResolvedSpellVfx` auf `is_live` geprüft.
                .map(|v| unsafe { engine.name_of(v.ptr) }.unwrap_or_else(|| "?".into()))
                .collect()
        };
        let proj_name = resolved
            .projectile
            // SAFETY: `v.ptr` wurde bei Aufnahme in `ResolvedSpellVfx` auf `is_live` geprüft.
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
                impact_sfx = resolved.impact_sfx.len(),
                "Zauber-VFX aufgelöst (direktes Niagara/Particle)"
            );
        }

        self.cache.insert(
            effect.to_owned(),
            CachedFx {
                resolved: resolved.clone(),
                has_cdo: has_cdo_now,
                at: now,
            },
        );
        resolved
    }

    /// Troca de mapa / Fast-Travel: alle gecachten Asset-Zeiger verwerfen.
    pub fn clear(&mut self) {
        self.cache.clear();
        self.index = GlobalSpellVfxIndex::default();
        self.tried_blueprints.clear();
    }

    fn ensure_index(&mut self, engine: &Engine, now: Instant) {
        if self.index.scanned {
            return;
        }
        self.index.scanned = true;
        self.index.last_scan = Some(now);
        self.index.vfx.clear();
        self.index.munitions.clear();
        self.index.spell_cdos.clear();
        const SPELL_KEYWORDS: &[&str] = &[
            "confringo",
            "incendio",
            "diffindo",
            "stupefy",
            "stupify",
            "basiccast",
            "wandcast",
            "pewpew",
            "accio",
            "levioso",
            "glacius",
            "bombarda",
            "expulso",
            "expelliarmus",
            "depulso",
            "descendo",
            "flipendo",
            "arresto",
            "avada",
            "crucio",
            "imperio",
            "imperius",
            "lumos",
            "protego",
            "reparo",
            "revelio",
            "oppugno",
            "petrificus",
            "disillusion",
            "apparition",
            "shadowblink",
            "blink",
            "ancientmagic",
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

        let (niagaras, particles, munitions, spell_cdos) = engine.scan_spell_catalog(
            engine.find_class(NIAGARA_SYSTEM_CLASS),
            engine.find_class(PARTICLE_SYSTEM_CLASS),
            engine.find_class(MUNITION_SUBSONIC_CLASS),
            engine.find_class(spell_tool::FULL_NAME),
        );
        for (cls_key, cdo_ptr) in spell_cdos {
            if let Some(fname) = calls::object_name(cdo_ptr) {
                self.index.spell_cdos.insert(cls_key, (cdo_ptr, fname));
            }
        }

        for (objs, kind) in [
            (niagaras, VfxKind::Niagara),
            (particles, VfxKind::Particle),
        ] {
            for obj in objs {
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
        for obj in munitions {
            // SAFETY: `obj` kommt frisch aus GObjects.
            if let (Some(raw_name), Some(fname)) =
                (unsafe { engine.name_of(obj) }, calls::object_name(obj))
            {
                self.index
                    .munitions
                    .push((raw_name.to_ascii_lowercase(), obj, fname));
            }
        }
        info!(
            vfx = self.index.vfx.len(),
            munitions = self.index.munitions.len(),
            spell_cdos = self.index.spell_cdos.len(),
            "Zauber-VFX-Index im Schnellscan aufgebaut"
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

/// Extrahiert das `UNiagaraSystem*` oder `UParticleSystem*` aus einer `UActorComponent`-Vorlage
/// (z. B. `UNiagaraComponent::Asset` oder `UParticleSystemComponent::Template`, beide an `+0x480`).
fn vfx_from_component_template(engine: &Engine, comp: ObjectPtr) -> Option<VfxRef> {
    if comp == 0 || !engine.is_live(comp) {
        return None;
    }
    if let Some(nc) = engine.find_class(NIAGARA_COMPONENT_CLASS)
        // SAFETY: `comp` lebendig, `nc` aus GObjects.
        && unsafe { engine.is_a(comp, nc) }
        && let Some(asset) = read_checked::<ObjectPtr>(comp + OFF_FX_COMPONENT_ASSET)
        && let Some(v) = make_ref(engine, asset, VfxKind::Niagara)
    {
        return Some(v);
    }
    if let Some(pc) = engine.find_class(PARTICLE_COMPONENT_CLASS)
        // SAFETY: `comp` lebendig, `pc` aus GObjects.
        && unsafe { engine.is_a(comp, pc) }
        && let Some(tmpl) = read_checked::<ObjectPtr>(comp + OFF_FX_COMPONENT_ASSET)
        && let Some(v) = make_ref(engine, tmpl, VfxKind::Particle)
    {
        return Some(v);
    }
    None
}

/// Extrahiert Projektil- und Treffer-VFX direkt aus einem `MunitionActor` (`UClass*` oder CDO
/// einer `AMunitionType_Base` / `AMunitionType_SubsonicSpell` / `AMunitionType_Subsonic`).
fn extract_from_munition(
    engine: &Engine,
    munition_ptr: ObjectPtr,
    out: &mut ResolvedSpellVfx,
    depth: u8,
) {
    if munition_ptr == 0 || !engine.is_live(munition_ptr) || depth > 1 {
        return;
    }
    let class_cls = engine.find_class(CORE_CLASS);
    let mun_base_cls = engine.find_class(MUNITION_BASE_CLASS);

    // `FImpactLevelData::MunitionActor` ist in UE4 ein `TSubclassOf<AMunitionType_Base>` (`UClass*`),
    // im Dump als `AMunitionType_Base*` typisiert -> wir behandeln sowohl `UClass*` als auch CDO!
    let (mun_class, mun_cdo) = if class_cls.is_some_and(|cc| {
        // SAFETY: `munition_ptr` ist `is_live`-geprüft, `cc` aus `find_class`.
        unsafe { engine.is_a(munition_ptr, cc) }
    }) {
        // SAFETY: `munition_ptr` ist `is_live`-geprüft.
        let cdo = unsafe { engine.name_of(munition_ptr) }.and_then(|short| {
            let pkg = short.strip_suffix("_C").unwrap_or(&short);
            engine.find_object(&format!("{short} {pkg}.Default__{short}"))
        });
        (Some(munition_ptr), cdo)
    } else if mun_base_cls.is_some_and(|mc| {
        // SAFETY: `munition_ptr` ist `is_live`-geprüft, `mc` aus `find_class`.
        unsafe { engine.is_a(munition_ptr, mc) }
    }) {
        let cls = read_checked::<UObjectBase>(munition_ptr)
            .map(|h| h.class_private as ObjectPtr)
            .filter(|&c| c != 0 && engine.is_live(c));
        (cls, Some(munition_ptr))
    } else {
        return;
    };

    // 1) Blueprint-Komponenten des Projektil-Actors (`ComponentTemplates` & `SimpleConstructionScript`):
    // Dort liegt das echte fliegende `UNiagaraComponent` des Zauberstrahls/-bolzens!
    if let (Some(cls), Some(bpgc)) = (mun_class, engine.find_class(BLUEPRINT_GENERATED_CLASS))
        // SAFETY: `cls` lebendig, `bpgc` aus GObjects.
        && unsafe { engine.is_a(cls, bpgc) }
    {
        if let Some(arr) = read_checked::<RawArray>(cls + OFF_BPGC_COMPONENT_TEMPLATES)
            && arr.data != 0
            && arr.num > 0
            && arr.num <= 32
        {
            for i in 0..(arr.num as usize) {
                if let Some(comp) = read_checked::<ObjectPtr>(arr.data + i * 8)
                    && let Some(v) = vfx_from_component_template(engine, comp)
                {
                    if depth == 0 && out.projectile.is_none() {
                        out.projectile = Some(v);
                    } else if depth > 0 {
                        push_unique(&mut out.impact, v, MAX_FX_PER_BUCKET);
                    }
                }
            }
        }
        if let Some(scs) = read_checked::<ObjectPtr>(cls + OFF_BPGC_SCS)
            && scs != 0
            && engine.is_live(scs)
            && let Some(nodes) = read_checked::<RawArray>(scs + OFF_SCS_ALL_NODES)
            && nodes.data != 0
            && nodes.num > 0
            && nodes.num <= 32
        {
            for i in 0..(nodes.num as usize) {
                if let Some(node) = read_checked::<ObjectPtr>(nodes.data + i * 8)
                    && node != 0
                    && engine.is_live(node)
                    && let Some(comp) = read_checked::<ObjectPtr>(node + OFF_SCS_NODE_TEMPLATE)
                    && let Some(v) = vfx_from_component_template(engine, comp)
                {
                    if depth == 0 && out.projectile.is_none() {
                        out.projectile = Some(v);
                    } else if depth > 0 {
                        push_unique(&mut out.impact, v, MAX_FX_PER_BUCKET);
                    }
                }
            }
        }
    }

    // 2) Direktfelder auf dem Munitions-CDO (`AMunitionType_Subsonic` & `m_AOE`-Folge-Explosion).
    if let Some(cdo) = mun_cdo.filter(|&c| c != 0 && engine.is_live(c)) {
        if let Some(sub_cls) = engine.find_class(MUNITION_SUBSONIC_CLASS)
            // SAFETY: `cdo` lebendig, `sub_cls` aus GObjects.
            && unsafe { engine.is_a(cdo, sub_cls) }
        {
            for off in [OFF_MUNITION_HIT_TERRAIN_NS, OFF_MUNITION_HIT_ACTOR_NS] {
                if let Some(ns) = read_checked::<ObjectPtr>(cdo + off)
                    && let Some(v) = make_ref(engine, ns, VfxKind::Niagara)
                {
                    push_unique(&mut out.impact, v, MAX_FX_PER_BUCKET);
                }
            }
            for off in [OFF_MUNITION_HIT_TERRAIN_PS, OFF_MUNITION_HIT_ACTOR_PS] {
                if let Some(ps) = read_checked::<ObjectPtr>(cdo + off)
                    && let Some(v) = make_ref(engine, ps, VfxKind::Particle)
                {
                    push_unique(&mut out.impact, v, MAX_FX_PER_BUCKET);
                }
            }
            if let Some(aoe) = read_checked::<ObjectPtr>(cdo + OFF_SUBSONIC_AOE) {
                extract_from_munition(engine, aoe, out, depth + 1);
            }
        }
        if let Some(sub_spell_cls) = engine.find_class(MUNITION_SUBSONIC_SPELL_CLASS)
            // SAFETY: `cdo` lebendig, `sub_spell_cls` aus GObjects.
            && unsafe { engine.is_a(cdo, sub_spell_cls) }
            && let Some(aoe) = read_checked::<ObjectPtr>(cdo + OFF_SUBSONIC_SPELL_AOE)
        {
            extract_from_munition(engine, aoe, out, depth + 1);
        }
    }
}

/// Liest `ASpellTool::ImpactLevelDataArray` (`+0x3b8`, `TArray<FImpactLevelData>`, Stride `0x90`):
/// Dort liegen in Hogwarts Legacy die echten Boden-Einschlags-Effekte (`HitTerrainFX2`),
/// Treffer-Effekte (`HitActorFX2`, `AffectTargetFX2`) und das Projektil (`MunitionActor`)!
fn extract_impact_level_data(engine: &Engine, cdo: ObjectPtr, out: &mut ResolvedSpellVfx) {
    let Some(arr) = read_checked::<RawArray>(cdo + OFF_SPELL_IMPACT_LEVEL_ARRAY) else {
        return;
    };
    if arr.data == 0 || arr.num <= 0 || arr.num > 16 {
        return;
    }
    let levels = (arr.num as usize).min(2);
    for lvl in 0..levels {
        let elem = arr.data + lvl * IMPACT_LEVEL_STRIDE;
        if let Some(munition) = read_checked::<ObjectPtr>(elem + IMPACT_OFF_MUNITION_ACTOR) {
            extract_from_munition(engine, munition, out, 0);
        }
        // Zuerst `HitTerrainFX2` (echter Boden-Einschlag!), danach `HitActorFX2` und `AffectTargetFX2`.
        for off in [
            IMPACT_OFF_HIT_TERRAIN_FX2,
            IMPACT_OFF_HIT_ACTOR_FX2,
            IMPACT_OFF_AFFECT_TARGET_FX2,
        ] {
            for v in read_fx_array(engine, elem, off) {
                match v.kind {
                    VfxKind::MultiFx2 => {
                        push_unique(&mut out.impact_sfx, v, MAX_FX_PER_BUCKET);
                    }
                    VfxKind::Niagara | VfxKind::Particle => {
                        push_unique(&mut out.impact, v, MAX_FX_PER_BUCKET);
                    }
                }
            }
        }
    }
}

fn resolve_for_spell(
    engine: &Engine,
    index: &GlobalSpellVfxIndex,
    effect: &str,
) -> ResolvedSpellVfx {
    let mut out = ResolvedSpellVfx::default();

    // 1) Direkt aus dem O(1)-gecachten SpellTool-CDO (kein `engine.find_object`-GObjects-Scan!):
    //    MuzzleFX2 + ImpactLevelDataArray (HitTerrainFX2 / MunitionActor) + Subklassen-FX2!
    if let Some(spell_tool_class) = engine.find_class(spell_tool::FULL_NAME) {
        for candidate in effect_class_candidates(effect) {
            let short = candidate
                .rsplit_once('.')
                .map(|(_, cls)| cls)
                .unwrap_or(&candidate)
                .to_ascii_lowercase();
            let Some(&(cdo, saved_name)) = index.spell_cdos.get(&short) else {
                continue;
            };
            if !engine.is_live(cdo) || calls::object_name(cdo) != Some(saved_name) {
                continue;
            }
            // SAFETY: `cdo` ist geprüft lebendig mit identischem FName, Klasse aus GObjects.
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
            extract_impact_level_data(engine, cdo, &mut out);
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
                    match v.kind {
                        VfxKind::MultiFx2 => push_unique(&mut out.sfx, v, MAX_FX_PER_BUCKET),
                        VfxKind::Niagara | VfxKind::Particle => {
                            push_unique(&mut out.muzzle, v, MAX_FX_PER_BUCKET);
                            push_unique(&mut out.impact, v, MAX_FX_PER_BUCKET);
                        }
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
            }
            if let Some(pr_cls) = engine.find_class(PROTEGO_SPELL_CLASS)
                // SAFETY: `cdo` und Klasse aus GObjects.
                && unsafe { engine.is_a(cdo, pr_cls) }
            {
                for v in read_fx_array(engine, cdo, OFF_PROTEGO_ACTIVATE_FX2)
                    .into_iter()
                    .chain(read_fx_array(engine, cdo, OFF_PROTEGO_LOOP_FX2))
                    .chain(read_fx_array(engine, cdo, OFF_PROTEGO_DEACTIVATE_FX2))
                {
                    match v.kind {
                        VfxKind::MultiFx2 => push_unique(&mut out.sfx, v, MAX_FX_PER_BUCKET),
                        VfxKind::Niagara | VfxKind::Particle => {
                            push_unique(&mut out.impact, v, MAX_FX_PER_BUCKET);
                            push_unique(&mut out.muzzle, v, MAX_FX_PER_BUCKET);
                        }
                    }
                }
            }
            if let Some(rev_cls) = engine.find_class(REVELIO_SPELL_CLASS)
                // SAFETY: `cdo` und Klasse aus GObjects.
                && unsafe { engine.is_a(cdo, rev_cls) }
            {
                for v in read_fx_array(engine, cdo, OFF_REVELIO_GLOBAL_FX2)
                    .into_iter()
                    .chain(read_fx_array(engine, cdo, OFF_REVELIO_INTERACTIVE_FX2))
                {
                    match v.kind {
                        VfxKind::MultiFx2 => push_unique(&mut out.sfx, v, MAX_FX_PER_BUCKET),
                        VfxKind::Niagara | VfxKind::Particle => {
                            push_unique(&mut out.impact, v, MAX_FX_PER_BUCKET);
                            push_unique(&mut out.muzzle, v, MAX_FX_PER_BUCKET);
                        }
                    }
                }
            }
            for (sub_cls_name, offsets) in [
                (DESCENDO_SPELL_CLASS, &[OFF_DESCENDO_SLAM_FX2, OFF_DESCENDO_PUSH_FX2][..]),
                (GLACIUS_SPELL_CLASS, &[OFF_GLACIUS_FROZEN_FX2, OFF_GLACIUS_BREAKOUT_FX2][..]),
                (LEVIOSO_SPELL_CLASS, &[OFF_LEVIOSO_FX2][..]),
                (ARRESTO_SPELL_CLASS, &[OFF_ARRESTO_FX2][..]),
            ] {
                if let Some(sub_cls) = engine.find_class(sub_cls_name)
                    // SAFETY: `cdo` und Klasse aus GObjects.
                    && unsafe { engine.is_a(cdo, sub_cls) }
                {
                    for &off in offsets {
                        for v in read_fx_array(engine, cdo, off) {
                            match v.kind {
                                VfxKind::MultiFx2 => {
                                    push_unique(&mut out.impact_sfx, v, MAX_FX_PER_BUCKET);
                                }
                                VfxKind::Niagara | VfxKind::Particle => {
                                    push_unique(&mut out.impact, v, MAX_FX_PER_BUCKET);
                                }
                            }
                        }
                    }
                }
            }
            if out.projectile.is_some() && !out.impact.is_empty() && !out.muzzle.is_empty() {
                break;
            }
        }
    }

    let core = spell_core_name(effect);
    if core.len() >= 3 {
        let terms = spell_search_terms(&core);
        let matches_spell = |name: &str| terms.iter().any(|t| name.contains(t));

        // 2) Echte Treffer-/Explosions-Niagara-Systeme aus AMunitionType_Subsonic-CDOs!
        let mun_sub_cls = engine.find_class(MUNITION_SUBSONIC_CLASS);
        for &(ref mun_name, mun_cdo, saved_name) in &index.munitions {
            let Some(sub_cls) = mun_sub_cls else {
                break;
            };
            if !matches_spell(mun_name)
                || !engine.is_live(mun_cdo)
                || calls::object_name(mun_cdo) != Some(saved_name)
                // SAFETY: `mun_cdo` ist geprüft lebendig mit identischem FName; `sub_cls` aus GObjects.
                || !unsafe { engine.is_a(mun_cdo, sub_cls) }
            {
                continue;
            }
            for off in [OFF_MUNITION_HIT_TERRAIN_NS, OFF_MUNITION_HIT_ACTOR_NS] {
                if let Some(ns) = read_checked::<ObjectPtr>(mun_cdo + off)
                    && let Some(v) = make_ref(engine, ns, VfxKind::Niagara)
                {
                    push_unique(&mut out.impact, v, MAX_FX_PER_BUCKET);
                }
            }
            for off in [OFF_MUNITION_HIT_TERRAIN_PS, OFF_MUNITION_HIT_ACTOR_PS] {
                if let Some(ps) = read_checked::<ObjectPtr>(mun_cdo + off)
                    && let Some(v) = make_ref(engine, ps, VfxKind::Particle)
                {
                    push_unique(&mut out.impact, v, MAX_FX_PER_BUCKET);
                }
            }
        }

        // 3) Geladene Niagara-/Particle-Assets aus dem GObjects-Index nach Priorität bewerten
        //    (inkl. Avalanche-Schreibweise `Stupify` / `WandCast` für Basiszauber!).
        let mut impact_candidates: Vec<(u8, VfxRef)> = Vec::new();
        let mut proj_candidates: Vec<(u8, VfxRef)> = Vec::new();
        let mut muzzle_candidates: Vec<(u8, VfxRef)> = Vec::new();

        for (vfx_name, v) in &index.vfx {
            if !matches_spell(vfx_name) || !is_valid_ref(engine, *v) {
                continue;
            }
            let npc_small = vfx_name.contains("_sm") || vfx_name.contains("thief");
            if vfx_name.contains("terrainimpact") || vfx_name.contains("impact_terrain") {
                let score = if npc_small {
                    70
                } else if vfx_name.contains("skill_") {
                    85
                } else {
                    100
                };
                impact_candidates.push((score, *v));
            } else if vfx_name.contains("impact") {
                let score = if npc_small {
                    60
                } else if vfx_name.contains("skill_") {
                    72
                } else {
                    92
                };
                impact_candidates.push((score, *v));
            } else if vfx_name.contains("explo")
                || vfx_name.contains("blast")
                || vfx_name.contains("burst")
                || vfx_name.contains("taphit")
                || vfx_name.contains("aoe")
                || vfx_name.contains("shield")
                || vfx_name.contains("hit")
            {
                impact_candidates.push((80, *v));
            } else if vfx_name.contains("proj")
                || vfx_name.contains("bolt")
                || vfx_name.contains("beam")
                || vfx_name.contains("trail")
                || vfx_name.contains("fireball")
                || vfx_name.contains("orb")
                || vfx_name.contains("missile")
                || vfx_name.contains("ribbon")
                || vfx_name.contains("subsonic")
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
        // Falls bisher nur ein winziger Stabspitzen-Funken (`*WandTip*`) als Projektil stand,
        // durch ein echtes Projektil-/Strahl-Niagara-System ersetzen!
        let proj_is_tiny_spark = out.projectile.is_some_and(|p| {
            // SAFETY: `p.ptr` wurde vor Aufnahme als lebendiges Effekt-Asset validiert.
            unsafe { engine.name_of(p.ptr) }
                .is_some_and(|n| is_tiny_wand_spark_name(&n.to_ascii_lowercase()))
        });
        if (out.projectile.is_none() || proj_is_tiny_spark)
            && let Some((_, v)) = proj_candidates.first()
        {
            out.projectile = Some(*v);
        }
        for (_, v) in muzzle_candidates {
            push_unique(&mut out.muzzle, v, MAX_FX_PER_BUCKET);
        }

        // Wenn bei Basiszaubern (`Stupefy` / `StupefyHeavy`) noch immer kein echtes fliegendes
        // Projektil (sondern nur `WandTip`) gefunden wurde, nehmen wir ein geladenes rotes
        // Projektil-/Impact-System (`wandcast`/`confringo`/`expelliarmus`) hinzu, damit der
        // fliegende Strahl und der Boden-Einschlag auf beiden Bildschirmen kräftig sichtbar sind.
        let still_tiny_proj = out.projectile.is_none_or(|p| {
            // SAFETY: `p.ptr` wurde vor Aufnahme als lebendiges Effekt-Asset validiert.
            unsafe { engine.name_of(p.ptr) }
                .is_some_and(|n| is_tiny_wand_spark_name(&n.to_ascii_lowercase()))
        });
        if still_tiny_proj && terms.contains(&"stupefy") {
            for (vfx_name, v) in &index.vfx {
                if !is_valid_ref(engine, *v) {
                    continue;
                }
                if (vfx_name.contains("wandcast")
                    || vfx_name.contains("confringo")
                    || vfx_name.contains("expelliarmus"))
                    && (vfx_name.contains("proj")
                        || vfx_name.contains("bolt")
                        || vfx_name.contains("trail")
                        || vfx_name.contains("beam")
                        || vfx_name.contains("muzzle"))
                    && !is_tiny_wand_spark_name(vfx_name)
                {
                    out.projectile = Some(*v);
                    break;
                }
            }
        }
    }

    // 4) Lücken auffüllen, damit jeder Zauber Muzzle, Projektil UND Einschlag hat
    //    (bevorzugt echte Impact-/Projektil-Systeme statt winziger `WandTip`-Funken).
    if out.projectile.is_none() {
        out.projectile = out
            .impact
            .first()
            .copied()
            .or_else(|| out.muzzle.first().copied());
    }
    if out.muzzle.is_empty()
        && let Some(p) = out.projectile.or_else(|| out.impact.first().copied())
    {
        out.muzzle.push(p);
    }
    if out.impact.is_empty()
        && let Some(p) = out
            .projectile
            .filter(|p| {
                // SAFETY: `p.ptr` wurde vor Aufnahme als lebendiges Effekt-Asset validiert.
                !unsafe { engine.name_of(p.ptr) }
                    .is_some_and(|n| is_tiny_wand_spark_name(&n.to_ascii_lowercase()))
            })
            .or_else(|| out.muzzle.first().copied())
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
