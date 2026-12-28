//! Bonecos de jogadores remotos e de entidades do servidor no jogo.
//!
//! O estado "o que deveria existir" fica no [`PuppetRegistry`] puro (`sync::puppets`). Aqui
//! acumulamos as operações de um tick (criar, mover, trocar visual, destruir, efeitos) e as
//! enviamos **num único lote** para a game thread no fim do tick (`flush`). A game thread
//! devolve o resultado das criações por um canal.
//!
//! Regras de segurança:
//! - todo ponteiro de ator é conferido com `Engine::is_live` na game thread antes do uso;
//! - o lote respeita um orçamento de tempo (movimentos além dele ficam para o próximo tick);
//! - se a game thread não consumiu os lotes anteriores (tela de carregamento), movimentos
//!   são descartados em vez de acumular.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use arcantia_protocol::{
    CharacterOutfit, EntityId, EntityInfo, EntityState, PlayerId, PlayerInfo, PlayerState, Vec3,
};
use tracing::{debug, info, warn};

use super::calls::{self, CachedClip, ClipKey, Clips, Dress, LookSpec};
use super::spells::{VfxKind, VfxRef};
use crate::game::game_gender;
use crate::sync::anim::{
    Clip, NominalSpeeds, PuppetMotion, VelocityEstimator, entity_motion, movement_mode,
    player_motion, yaw_towards,
};
use crate::sync::clips;
use crate::sync::puppets::{PuppetRegistry, SpawnBudget};
use crate::ue::{Engine, ObjectPtr, hooks};

/// Tempo máximo do lote na game thread (nur für Hintergrund-Monster; Spieler & Zauber haben Vorrang).
const GAME_THREAD_BUDGET: Duration = Duration::from_micros(2500);
/// Lotes ainda não executados a partir dos quais paramos de mandar movimentos.
const MAX_IN_FLIGHT: usize = 2;
/// Quanto esperar antes de procurar de novo uma classe que não estava carregada.
const CLASS_RETRY: Duration = Duration::from_secs(30);
/// Um boneco parado é reposicionado só de tempos em tempos (o jogo pode escondê-lo).
const REFRESH: Duration = Duration::from_secs(1);
/// Quanto o corpo de quem caiu fica no chão (o jogo só retira o das criaturas).
const BODY_TIME: Duration = Duration::from_secs(8);
/// Fallback-Dauer der Vollkörper-Zauber-Animation (wird zur Laufzeit automatisch durch die echte
/// `UAnimSequenceBase::SequenceLength` des geladenen Cast-Clips ersetzt!).
const DEFAULT_CAST_TIME: Duration = Duration::from_millis(980);
/// Leicht knackige Abspielrate für den Zauberstab-Schwung.
const CAST_PLAY_RATE: f32 = 1.05;
/// Maximale Lebensdauer gespawnter Muzzle-/Impact-/Shield-Effekte, damit Endlos-Loops (z. B.
/// `ProtegoLoopFX2` oder `Lumos`) sauber ausblenden und niemals dauerhaft in der Welt stehenbleiben.
const TEMP_FX_LIFETIME: Duration = Duration::from_millis(1600);
/// Esperas entre as buscas das animações de uma espécie: o jogo as carrega aos poucos.
const CLIP_SCANS: [Duration; 3] = [
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(15),
];
/// Criações seguidas permitidas antes de o ritmo por segundo valer.
const SPAWN_BURST: u32 = 2;
/// Kurzer Sicherheits-Puffer direkt nach Spawn/ReloadCharacter; das eigentliche Warten
/// übernimmt das echte `UCustomizableCharacterComponent::IsLoading()`-Gate (+ `Feedback::Skipped`).
const ANIM_SETTLE: Duration = Duration::from_millis(400);
/// Vertikaler Versatz (cm) des visuellen Besen-Props unter dem fliegenden Remote-Spieler.
const BROOM_Z_OFFSET: f32 = -28.0;
/// Vertikaler Versatz (cm) eines Reittiers (`Hippogreif`/`Thestral`/`Graphorn`) unter dem Reiter.
const MOUNT_Z_OFFSET: f32 = -88.0;
/// Mindestzeit (ms) des Kernschwungs einer Zauber-Animation, ab der ein loslaufender Spieler
/// sofort ohne Boden-Gleiten in `Walk`/`Jog`/`Sprint` übergeht.
const CAST_MIN_COMMIT: Duration = Duration::from_millis(380);
/// Dauer einer Ausweich-Rolle (`Clip::Dodge`).
const DODGE_TIME: Duration = Duration::from_millis(560);
/// Bevorzugte Besen-Blueprint-Klassen für die visuelle Darstellung fliegender Mitspieler.
const BROOM_CLASSES: [&str; 2] = ["BP_FlyingBroomProp_C", "BP_FlyingBroomCapsule_C"];
/// Bevorzugte Reittier-Blueprint-Klassen nach `state_flags::MOUNT_*`.
const HIPPOGRIFF_CLASSES: [&str; 3] = [
    "BP_Hippogriff_Mount_C",
    "BP_Hippogriff_Creature_C",
    "BP_Hippogriff_C",
];
const THESTRAL_CLASSES: [&str; 3] = [
    "BP_Thestral_Mount_C",
    "BP_Thestral_Creature_C",
    "BP_Thestral_C",
];
const GRAPHORN_CLASSES: [&str; 3] = [
    "BP_Graphorn_Mount_C",
    "BP_Graphorn_Creature_C",
    "BP_Graphorn_C",
];
/// Bevorzugte Zauberstab-Blueprint-Klassen für die sichtbare Darstellung in der Hand von Mitspielern.
const WAND_CLASSES: [&str; 2] = ["BP_CustomizableWand_C", "BP_PlayerWand_SR_C"];
/// Wartezeit nach einem fehlgeschlagenen/verschobenen Zauberstab-Spawn-Versuch (z. B. Mesh lädt noch).
const WAND_RETRY: Duration = Duration::from_millis(500);

/// Quem o boneco representa.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum PuppetKey {
    Player(PlayerId),
    Entity(EntityId),
}

/// O que o boneco deveria ser (mudou ⇒ reaplicar).
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Desired {
    Player { dress: Dress },
    Entity { archetype: String, scale: f32 },
}

/// Pose atual (interpolada) e locomoção.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Pose {
    pub position: Vec3,
    pub yaw: f32,
    pub motion: PuppetMotion,
}

impl Pose {
    /// Mexer o boneco de `self` para `next` não mudaria nada visível.
    fn same_as(&self, next: &Self) -> bool {
        let (a, b) = (&self.motion, &next.motion);
        self.position.distance(next.position) < 0.5
            && (self.yaw - next.yaw).abs() < 0.5
            && a.clip == b.clip
            && a.movement_mode == b.movement_mode
            && (a.rate - b.rate).abs() < 0.05
            && a.velocity.distance(b.velocity) < 5.0
    }
}

/// Efeito visual de feitiço a disparar (direktes Niagara/Particle + fliegendes Projektil + Einschlag).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct FxOp {
    pub id: u64,
    pub caster: ObjectPtr,
    pub wand: Option<ObjectPtr>,
    pub muzzle: Vec<VfxRef>,
    pub projectile: Option<VfxRef>,
    pub impact: Vec<VfxRef>,
    pub sfx: Vec<VfxRef>,
    pub impact_sfx: Vec<VfxRef>,
    pub start: Vec3,
    pub end: Option<Vec3>,
    pub pitch: f32,
    pub yaw: f32,
}

/// Aktives fliegendes Projektil-Niagara-Component (wird pro Tick von `start` nach `end` bewegt).
#[derive(Debug, Clone)]
struct ActiveProjectile {
    id: u64,
    comp: Option<(ObjectPtr, (u32, u32))>,
    start: Vec3,
    end: Vec3,
    started: Instant,
    duration: Duration,
    impact: Vec<VfxRef>,
    impact_sfx: Vec<VfxRef>,
    caster: ObjectPtr,
    yaw: f32,
}

/// Gespawnte temporäre VFX-Komponente (wird nach `TEMP_FX_LIFETIME` deaktiviert, falls sie ein Loop ist).
#[derive(Debug, Clone, Copy)]
struct TimedFx {
    comp: ObjectPtr,
    name: (u32, u32),
    until: Instant,
}

/// Laufendes Zauber-/Ausweich-Animationsfenster inkl. Startzeit und Ziel-Blickrichtung.
#[derive(Debug, Clone, Copy)]
struct AttackWindow {
    started: Instant,
    until: Instant,
    yaw: Option<f32>,
    clip: Clip,
}

/// Classe do boneco: já carregada (mit FName-Identität gegen GC-Recycling), ou um caminho (`/Game/...`).
#[derive(Debug, Clone)]
enum ClassRef {
    Loaded(ObjectPtr, (u32, u32)),
    Path(String),
}

#[derive(Debug, Clone)]
enum Op {
    Destroy {
        actor: ObjectPtr,
    },
    /// Derrotado: o jogo toca a morte e retira o corpo.
    Kill {
        actor: ObjectPtr,
        ragdoll: bool,
    },
    /// Vida (0 a 1 do máximo) na barra do jogo.
    Health {
        actor: ObjectPtr,
        fraction: f32,
    },
    Look {
        key: PuppetKey,
        actor: ObjectPtr,
        dress: Dress,
    },
    Outfit {
        key: PuppetKey,
        actor: ObjectPtr,
        outfit: CharacterOutfit,
    },
    Spawn {
        key: PuppetKey,
        class: ClassRef,
        pose: Pose,
        scale: f32,
        dress: Dress,
        collision: bool,
    },
    SpawnBroom {
        key: PuppetKey,
        class: ClassRef,
        pose: Pose,
    },
    SpawnMount {
        key: PuppetKey,
        mount_flag: u16,
        archetype: String,
        class: ClassRef,
        pose: Pose,
    },
    SpawnWand {
        key: PuppetKey,
        actor: ObjectPtr,
        class: ClassRef,
        style: String,
    },
    UpdateWand {
        key: PuppetKey,
        actor: ObjectPtr,
        wand: ObjectPtr,
        style: Option<String>,
        hidden: Option<bool>,
        reattach: bool,
    },
    Move {
        key: PuppetKey,
        actor: ObjectPtr,
        broom: Option<ObjectPtr>,
        mount: Option<(ObjectPtr, String)>,
        archetype: Option<String>,
        pose: Pose,
        animate: bool,
        restart_anim: bool,
    },
    LoadHumanIdle {
        paths: Vec<String>,
    },
    LoadHumanCast {
        paths: Vec<String>,
    },
    Fx(FxOp),
    MoveFx {
        comp: ObjectPtr,
        name: (u32, u32),
        location: Vec3,
    },
    StopFx {
        comp: ObjectPtr,
        name: (u32, u32),
    },
    FinishFx {
        fx_id: u64,
        caster: ObjectPtr,
        comp: Option<(ObjectPtr, (u32, u32))>,
        impact: Vec<VfxRef>,
        impact_sfx: Vec<VfxRef>,
        location: Vec3,
        yaw: f32,
    },
    SetActorsHidden {
        actors: Vec<ObjectPtr>,
        hidden: bool,
    },
}

impl Op {
    /// Ordem de execução no lote: destruir e criar antes de mover.
    fn priority(&self) -> u8 {
        match self {
            Op::Destroy { .. } | Op::Kill { .. } => 0,
            Op::Look { .. }
            | Op::Outfit { .. }
            | Op::Health { .. }
            | Op::LoadHumanIdle { .. }
            | Op::LoadHumanCast { .. }
            | Op::SetActorsHidden { .. } => 1,
            Op::Spawn { .. }
            | Op::SpawnBroom { .. }
            | Op::SpawnMount { .. }
            | Op::SpawnWand { .. }
            | Op::UpdateWand { .. } => 2,
            Op::Fx(_) | Op::MoveFx { .. } | Op::StopFx { .. } | Op::FinishFx { .. } => 3,
            Op::Move { .. } => 4,
        }
    }
}

/// Resposta da game thread.
#[derive(Debug, Clone)]
enum Feedback {
    Spawned {
        key: PuppetKey,
        actor: Option<ObjectPtr>,
    },
    BroomSpawned {
        key: PuppetKey,
        broom: Option<ObjectPtr>,
    },
    BroomLost {
        key: PuppetKey,
    },
    MountSpawned {
        key: PuppetKey,
        mount_flag: u16,
        archetype: String,
        mount: Option<ObjectPtr>,
    },
    MountLost {
        key: PuppetKey,
    },
    WandSpawned {
        key: PuppetKey,
        wand: Option<ObjectPtr>,
        style: String,
    },
    WandLost {
        key: PuppetKey,
    },
    Lost {
        key: PuppetKey,
    },
    /// O movimento não coube no orçamento do tick.
    Skipped {
        key: PuppetKey,
    },
    /// Entspannte Steh-Animation (`Hu_BM_Idle_Casual_Loop_anm` o. ä.) auf der Game-Thread geladen.
    HumanIdleLoaded {
        ptr: ObjectPtr,
    },
    /// Vollkörper-Zauber-Animation (`Hu_Cmbt_Atk_Cast_Fwd_Lht_01_anm`) auf der Game-Thread geladen.
    HumanCastLoaded {
        ptr: ObjectPtr,
    },
    /// Fliegendes Projektil-Niagara-Component wurde gespawnt.
    ProjectileSpawned {
        id: u64,
        comp: ObjectPtr,
        name: (u32, u32),
    },
    /// Temporäre Muzzle-/Impact-/Shield-VFX-Komponente wurde gespawnt (für Auto-Deactivate nach `TEMP_FX_LIFETIME`).
    TempFxSpawned {
        comp: ObjectPtr,
        name: (u32, u32),
    },
}

/// Corpo no chão, esperando a retirada.
#[derive(Debug, Clone, Copy)]
struct Body {
    actor: ObjectPtr,
    /// Nome do ator: o jogo pode já ter retirado o corpo e reusado a memória.
    name: (u32, u32),
    until: Instant,
}

/// Busca das animações de um esqueleto.
#[derive(Debug, Clone, Copy)]
struct ClipScan {
    tries: usize,
    next: Instant,
    /// Anzahl beim letzten Scan gefundener Clips (verhindert endlose 200-ms-Wiederholungen).
    last_count: usize,
    /// Scan abgeschlossen, weil trotz vorhandenem Clip keine neuen Assets dazukamen.
    stalled: bool,
}

#[derive(Debug, Clone)]
struct CachedClass {
    class: Option<ClassRef>,
    at: Instant,
}

/// Bonecos no jogo.
#[derive(Debug)]
pub(super) struct Puppets {
    engine: Arc<Engine>,
    registry: PuppetRegistry<PuppetKey, Desired>,
    budget: SpawnBudget,
    poses: HashMap<PuppetKey, Pose>,
    estimators: HashMap<EntityId, VelocityEstimator>,
    /// Vida (0 a 1) dos bonecos que não estão inteiros.
    health: HashMap<PuppetKey, f32>,
    /// Derrotados: ficam sem boneco até reaparecerem.
    defeated: HashSet<PuppetKey>,
    /// Última pose enviada ao jogo.
    sent: HashMap<PuppetKey, (Pose, Instant)>,
    /// Zeitpunkt, an dem das Puppet im Spiel erstellt wurde (für ANIM_SETTLE).
    spawned_at: HashMap<PuppetKey, Instant>,
    /// Einmalige Nach-Anwendung des Remote-Aussehens kurz nach Spawn (falls BP_Student_C::BeginPlay
    /// noch einen asynchronen Standard-Schüler drübergeladen hat).
    reapply_look_at: HashMap<PuppetKey, Instant>,
    /// Zuletzt gemeldete Kleidung / Transmog pro Remote-Spieler (v8).
    player_outfits: HashMap<PlayerId, CharacterOutfit>,
    /// Visuelle Besen-Props für fliegende Remote-Spieler (`MovementMode::Fly`).
    player_brooms: HashMap<PuppetKey, ObjectPtr>,
    /// Laufende Besen-Spawns (verhindert doppelte Besen-Spawns pro Spieler).
    broom_spawning: HashSet<PuppetKey>,
    /// Aktuell gewünschtes Reittier-Flag (`MOUNT_HIPPOGRIFF`/`THESTRAL`/`GRAPHORN`) pro Spieler.
    wanted_mounts: HashMap<PuppetKey, u16>,
    /// Gespawnte visuelle Reittiere `(mount_actor, mount_flag, archetype_short)`.
    player_mounts: HashMap<PuppetKey, (ObjectPtr, u16, String)>,
    /// Laufende Reittier-Spawns pro Spieler.
    mount_spawning: HashSet<PuppetKey>,
    /// Drosselung nach fehlgeschlagenem Reittier-Spawn.
    mount_retry_at: HashMap<PuppetKey, Instant>,
    /// Visuelle Zauberstäbe in der rechten Hand von Remote-Spielern `(wand_actor, style, hidden)`.
    player_wands: HashMap<PuppetKey, (ObjectPtr, String, bool)>,
    /// Laufende Zauberstab-Spawns (verhindert doppelte Spawns pro Spieler).
    wand_spawning: HashSet<PuppetKey>,
    /// Drosselung nach verschobenem Zauberstab-Spawn (z. B. Charakter-Mesh lädt noch).
    wand_retry_at: HashMap<PuppetKey, Instant>,
    /// Synchronisierter Zauberstab-Stil (`Arc_Wand`) pro Remote-Spieler.
    player_wand_styles: HashMap<PlayerId, String>,
    /// Letzter GObjects-Scan nach einer echten Besen-Flug-`AnimSequence`.
    broom_clip_scanned: Option<Instant>,
    /// Wurde bereits eine echte Besen-Flug-Animation (nicht nur Fall-Fallback) gefunden?
    broom_clip_found: bool,
    /// Rodízio de quem se move primeiro, para o orçamento não deixar sempre os mesmos de fora.
    turn: usize,
    ops: Vec<Op>,
    feedback_tx: mpsc::Sender<Feedback>,
    feedback_rx: mpsc::Receiver<Feedback>,
    in_flight: Arc<AtomicUsize>,
    classes: HashMap<String, CachedClass>,
    speeds: NominalSpeeds,
    clips: Arc<Clips>,
    human_clips: bool,
    /// Nächster erlaubter Versuch, die menschlichen Clips zu suchen (nach Weltwechsel gedrosselt).
    human_clips_retry: Option<Instant>,
    /// Wurde das Nachladen einer entspannten Steh-Animation bereits angefordert?
    idle_load_requested: bool,
    /// Wurde das Nachladen der primären Vollkörper-Zauber-Animation bereits angefordert?
    cast_load_requested: bool,
    /// Exakte Echtzeit-Dauer der gewählten menschlichen Cast-`UAnimSequence` (aus `SequenceLength`).
    cast_duration: Duration,
    clip_scans: HashMap<String, ClipScan>,
    /// Golpes em andamento: bis wann + optionale Blickrichtung zum Zauber-Ziel.
    attacks: HashMap<PuppetKey, AttackWindow>,
    /// Cast-Animation muss beim nächsten Tick sicher ab Frame 0 neu starten (auch bei Combos).
    restart_anim: HashSet<PuppetKey>,
    /// Laufende fliegende Zauber-Projektile (werden pro Tick Richtung Ziel bewegt).
    projectiles: Vec<ActiveProjectile>,
    /// Temporäre Muzzle-/Impact-/Shield-VFX, die nach `TEMP_FX_LIFETIME` deaktiviert werden.
    timed_fx: Vec<TimedFx>,
    next_fx_id: u64,
    bodies: Vec<Body>,
    puppet_class: String,
    collision: bool,
    /// `true`, solange alle Remote-Puppets wegen einer laufenden lokalen Cutscene ausgeblendet sind.
    cinematic_hidden: bool,
}

struct InFlightGuard(Arc<AtomicUsize>);

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

impl Puppets {
    pub fn new(
        engine: Arc<Engine>,
        puppet_class: String,
        collision: bool,
        spawns_per_second: f32,
    ) -> Self {
        let (feedback_tx, feedback_rx) = mpsc::channel();
        Self {
            engine,
            registry: PuppetRegistry::default(),
            budget: SpawnBudget::new(SPAWN_BURST, spawns_per_second),
            poses: HashMap::new(),
            estimators: HashMap::new(),
            health: HashMap::new(),
            defeated: HashSet::new(),
            sent: HashMap::new(),
            spawned_at: HashMap::new(),
            reapply_look_at: HashMap::new(),
            player_outfits: HashMap::new(),
            player_brooms: HashMap::new(),
            broom_spawning: HashSet::new(),
            wanted_mounts: HashMap::new(),
            player_mounts: HashMap::new(),
            mount_spawning: HashSet::new(),
            mount_retry_at: HashMap::new(),
            player_wands: HashMap::new(),
            wand_spawning: HashSet::new(),
            wand_retry_at: HashMap::new(),
            player_wand_styles: HashMap::new(),
            broom_clip_scanned: None,
            broom_clip_found: false,
            turn: 0,
            ops: Vec::new(),
            feedback_tx,
            feedback_rx,
            in_flight: Arc::new(AtomicUsize::new(0)),
            classes: HashMap::new(),
            speeds: NominalSpeeds::default(),
            clips: Arc::default(),
            human_clips: false,
            human_clips_retry: None,
            idle_load_requested: false,
            cast_load_requested: false,
            cast_duration: DEFAULT_CAST_TIME,
            clip_scans: HashMap::new(),
            attacks: HashMap::new(),
            restart_anim: HashSet::new(),
            projectiles: Vec::new(),
            timed_fx: Vec::new(),
            next_fx_id: 1,
            bodies: Vec::new(),
            puppet_class,
            collision,
            cinematic_hidden: false,
        }
    }

    /// Blendet während einer lokalen Story-Cutscene (`ABiped_Player::InCinematic`) sämtliche
    /// Remote-Spieler-Puppets, Host-NPC-Puppets, Besen, 3D-Reittiere und Zauberstäbe vorübergehend
    /// aus, damit niemand mitten durch die Kamerafahrt läuft — und blendet sie danach sofort wieder ein.
    pub fn set_cinematic_hidden(&mut self, hidden: bool) {
        if self.cinematic_hidden == hidden {
            return;
        }
        self.cinematic_hidden = hidden;
        calls::set_cinematic_hidden_flag(hidden);
        let mut actors: Vec<ObjectPtr> = self
            .registry
            .actors()
            .map(|(_, a)| a as ObjectPtr)
            .collect();
        actors.extend(self.player_brooms.values().copied());
        actors.extend(self.player_mounts.values().map(|(m, _, _)| *m));
        for (key, (wand_ptr, _, wand_hidden)) in &mut self.player_wands {
            let on_broom_or_mount = self.wanted_mounts.get(key).copied().unwrap_or(0) != 0
                || self.poses.get(key).is_some_and(|p| {
                    p.motion.movement_mode == movement_mode::FLYING
                        || p.motion.clip == Clip::BroomFly
                });
            if hidden {
                *wand_hidden = true;
                actors.push(*wand_ptr);
            } else if !on_broom_or_mount {
                *wand_hidden = false;
                actors.push(*wand_ptr);
            }
        }
        if !actors.is_empty() {
            self.ops.push(Op::SetActorsHidden { actors, hidden });
        }
    }

    /// De quem é este ator (alvo de feitiço local).
    pub fn key_of(&self, actor: ObjectPtr) -> Option<PuppetKey> {
        self.registry.key_of(actor as u64)
    }

    /// O ator é um boneco do mod (vivo ou corpo esperando a retirada).
    pub fn owns(&self, actor: ObjectPtr) -> bool {
        self.key_of(actor).is_some()
            || self.bodies.iter().any(|b| b.actor == actor)
            || self.player_brooms.values().any(|&b| b == actor)
            || self.player_mounts.values().any(|(m, _, _)| *m == actor)
            || self.player_wands.values().any(|(w, _, _)| *w == actor)
    }

    pub fn actor(&self, key: PuppetKey) -> Option<ObjectPtr> {
        self.registry.actor(key).map(|a| a as ObjectPtr)
    }

    pub fn pose(&self, key: PuppetKey) -> Option<Pose> {
        self.poses.get(&key).copied()
    }

    // ----- jogadores -----

    pub fn player_joined(&mut self, info: &PlayerInfo) {
        if let Some(ref outfit) = info.outfit {
            if let Some(style) = calls::extract_wand_style(outfit) {
                self.player_wand_styles.insert(info.player_id, style);
            }
            self.player_outfits.insert(info.player_id, outfit.clone());
        }
        let outfit = self.player_outfits.get(&info.player_id).cloned();
        let gender = game_gender(info.appearance.gender);
        let dress = match (&info.look, gender) {
            (Some(look), Some(gender)) => Dress::Look(LookSpec {
                gender,
                look: look.clone(),
                outfit,
            }),
            // Sem visual salvo (jogador simulado): um corpo pronto do jogo, para não ficar invisível.
            _ => Dress::Character(calls::default_body(gender).to_owned()),
        };
        self.registry
            .want(PuppetKey::Player(info.player_id), Desired::Player { dress });
    }

    pub fn player_outfit(&mut self, player_id: PlayerId, outfit: CharacterOutfit) {
        if let Some(style) = calls::extract_wand_style(&outfit) {
            self.player_wand_styles.insert(player_id, style.clone());
            let key = PuppetKey::Player(player_id);
            if let Some(actor) = self.registry.actor(key).map(|a| a as ObjectPtr)
                && let Some((wand, current_style, _)) = self.player_wands.get_mut(&key)
                && *current_style != style
            {
                *current_style = style.clone();
                self.ops.push(Op::UpdateWand {
                    key,
                    actor,
                    wand: *wand,
                    style: Some(style),
                    hidden: None,
                    reattach: false,
                });
            }
        }
        if self.player_outfits.get(&player_id) == Some(&outfit) {
            return;
        }
        self.player_outfits.insert(player_id, outfit.clone());
        let key = PuppetKey::Player(player_id);
        if let Some(actor) = self.registry.actor(key).map(|a| a as ObjectPtr) {
            self.sent.remove(&key);
            self.ops.push(Op::Outfit {
                key,
                actor,
                outfit,
            });
            if let Some(&(wand, _, _)) = self.player_wands.get(&key) {
                self.ops.push(Op::UpdateWand {
                    key,
                    actor,
                    wand,
                    style: None,
                    hidden: None,
                    reattach: true,
                });
            }
        }
    }

    pub fn player_left(&mut self, player_id: PlayerId) {
        self.player_outfits.remove(&player_id);
        self.player_wand_styles.remove(&player_id);
        self.forget(PuppetKey::Player(player_id));
    }

    pub fn apply_player(&mut self, player_id: PlayerId, state: &PlayerState, now: Instant) {
        let key = PuppetKey::Player(player_id);
        let mount_flag = if (state.flags & arcantia_protocol::state_flags::ON_MOUNT) != 0 {
            state.flags & arcantia_protocol::state_flags::MOUNT_CREATURE_MASK
        } else {
            0
        };
        if mount_flag != 0 {
            self.wanted_mounts.insert(key, mount_flag);
        } else {
            self.wanted_mounts.remove(&key);
        }
        let pose = Pose {
            position: state.position,
            yaw: state.rotation.yaw,
            motion: player_motion(state, &self.speeds),
        };
        self.drive(key, pose, now);
    }

    // ----- entidades -----

    pub fn entity_spawned(&mut self, info: &EntityInfo) {
        let key = PuppetKey::Entity(info.entity);
        self.registry.want(
            key,
            Desired::Entity {
                archetype: info.archetype.clone(),
                scale: info.scale,
            },
        );
        self.poses.entry(key).or_insert(Pose {
            position: info.position,
            yaw: info.yaw,
            motion: PuppetMotion::STILL,
        });
        // Entrou na área já ferida ou derrotada.
        let vitals = info.vitals;
        if vitals.max_health > 0.0 {
            self.set_health(key, (vitals.health / vitals.max_health).clamp(0.0, 1.0));
        }
    }

    pub fn entity_despawned(&mut self, entity: EntityId) {
        self.estimators.remove(&entity);
        self.forget(PuppetKey::Entity(entity));
    }

    pub fn apply_entity(&mut self, entity: EntityId, state: &EntityState, now: Instant) {
        let velocity = self
            .estimators
            .entry(entity)
            .or_default()
            .update(now, state.position);
        let pose = Pose {
            position: state.position,
            yaw: state.yaw,
            motion: entity_motion(state.action, velocity),
        };
        self.drive(PuppetKey::Entity(entity), pose, now);
    }

    // ----- vida -----

    /// Vida do servidor: zero derruba o boneco; acima de zero depois disso, ele volta.
    pub fn set_health(&mut self, key: PuppetKey, fraction: f32) {
        if self.registry.get(key).is_none() {
            return;
        }
        if fraction <= 0.0 {
            self.health.remove(&key);
            if self.defeated.insert(key)
                && let Some(actor) = self.registry.actor(key)
            {
                self.drop_body(key, actor as ObjectPtr);
            }
            return;
        }
        self.defeated.remove(&key);
        if fraction < 1.0 {
            self.health.insert(key, fraction);
        } else {
            self.health.remove(&key);
        }
        if let Some(actor) = self.registry.actor(key) {
            self.ops.push(Op::Health {
                actor: actor as ObjectPtr,
                fraction,
            });
        }
    }

    /// O boneco atacou ou lançou um feitiço: startet die Cast-Animation sofort im selben Tick
    /// (auch wenn der Mitspieler komplett still steht und kein neues Bewegungs-Paket eintrifft).
    pub fn attack(&mut self, key: PuppetKey, now: Instant) {
        if self.registry.get(key).is_none() {
            return;
        }
        let prev_yaw = self.attacks.get(&key).and_then(|a| a.yaw);
        let dur = self.attack_duration_for(key);
        self.attacks.insert(
            key,
            AttackWindow {
                started: now,
                until: now + dur,
                yaw: prev_yaw,
                clip: Clip::Cast,
            },
        );
        self.restart_anim.insert(key);
        self.sent.remove(&key);
        self.emit_attack_move_now(key, now);
    }

    /// Der Mitspieler führt eine Ausweich-Rolle oder einen `ShadowBlink`-Dash aus.
    pub fn dodge(&mut self, key: PuppetKey, now: Instant) {
        if self.registry.get(key).is_none() {
            return;
        }
        self.attacks.insert(
            key,
            AttackWindow {
                started: now,
                until: now + DODGE_TIME,
                yaw: None,
                clip: Clip::Dodge,
            },
        );
        self.restart_anim.insert(key);
        self.sent.remove(&key);
        self.emit_attack_move_now(key, now);
    }

    /// Dreht das zaubernde Puppet sofort zum Zauber-Zielpunkt und hält diese Blickrichtung während
    /// der Cast-Animation aufrecht, damit Stab, Animation und Projektil exakt übereinstimmen.
    pub fn face_towards(&mut self, key: PuppetKey, target: Option<Vec3>, now: Instant) {
        let Some(mut pose) = self.poses.get(&key).copied() else {
            return;
        };
        let Some(target_pos) = target else {
            return;
        };
        let aimed_yaw = yaw_towards(pose.position, target_pos, pose.yaw);
        pose.yaw = aimed_yaw;
        self.poses.insert(key, pose);
        let dur = self.attack_duration_for(key);
        if let Some(win) = self.attacks.get_mut(&key) {
            win.yaw = Some(aimed_yaw);
        } else {
            self.attacks.insert(
                key,
                AttackWindow {
                    started: now,
                    until: now + dur,
                    yaw: Some(aimed_yaw),
                    clip: Clip::Cast,
                },
            );
        }
        self.restart_anim.insert(key);
        self.sent.remove(&key);
        self.emit_attack_move_now(key, now);
    }

    fn attack_duration_for(&self, key: PuppetKey) -> Duration {
        match key {
            PuppetKey::Player(_) => self.cast_duration,
            PuppetKey::Entity(_) => Duration::from_millis(750),
        }
    }

    fn emit_attack_move_now(&mut self, key: PuppetKey, now: Instant) {
        let Some(slot) = self.registry.get(key) else {
            return;
        };
        let desired = slot.desired.clone();
        let actor = slot.actor.map(|a| a as ObjectPtr);
        if let (Some(actor), Some(mut pose)) = (actor, self.poses.get(&key).copied())
            && !self.defeated.contains(&key)
        {
            let active_clip = self
                .attacks
                .get(&key)
                .map(|w| {
                    if let Some(aimed_yaw) = w.yaw {
                        pose.yaw = aimed_yaw;
                    }
                    w.clip
                })
                .unwrap_or(Clip::Cast);
            pose.motion.clip = active_clip;
            pose.motion.rate = if active_clip == Clip::Dodge {
                1.15
            } else {
                CAST_PLAY_RATE
            };
            self.poses.insert(key, pose);
            let entity_arch = match &desired {
                Desired::Entity { archetype, .. } => {
                    let (class, _) = split_archetype(archetype);
                    Some(class.to_owned())
                }
                Desired::Player { .. } => None,
            };
            let broom = self.player_brooms.get(&key).copied();
            let mount = self
                .player_mounts
                .get(&key)
                .map(|(m, _, arch)| (*m, arch.clone()));
            self.restart_anim.remove(&key);
            self.sent.insert(key, (pose, now));
            self.ops.push(Op::Move {
                key,
                actor,
                broom,
                mount,
                archetype: entity_arch,
                pose,
                animate: true,
                restart_anim: true,
            });
        }
    }

    /// O corpo cai e fica um tempo no chão; reaparecer cria outro boneco.
    fn drop_body(&mut self, key: PuppetKey, actor: ObjectPtr) {
        // Só o esqueleto humano tem corrida rápida própria.
        let ragdoll = calls::skeleton_of(actor).is_some_and(|skeleton| {
            self.clips
                .contains_key(&(ClipKey::Skeleton(skeleton), Clip::Sprint))
        });
        self.ops.push(Op::Kill { actor, ragdoll });
        if let Some(name) = calls::object_name(actor) {
            self.bodies.push(Body {
                actor,
                name,
                until: Instant::now() + BODY_TIME,
            });
        }
        self.sent.remove(&key);
        self.despawn_broom(key);
        self.despawn_mount(key);
        self.despawn_wand(key);
        self.registry.actor_lost(key);
    }

    // ----- ciclo de vida -----

    fn despawn_broom(&mut self, key: PuppetKey) {
        self.broom_spawning.remove(&key);
        if let Some(broom) = self.player_brooms.remove(&key) {
            self.ops.push(Op::Destroy { actor: broom });
        }
    }

    fn despawn_mount(&mut self, key: PuppetKey) {
        self.mount_spawning.remove(&key);
        self.mount_retry_at.remove(&key);
        if let Some((mount, _, _)) = self.player_mounts.remove(&key) {
            self.ops.push(Op::Destroy { actor: mount });
        }
    }

    fn ensure_mount_for(&mut self, key: PuppetKey, mount_flag: u16, pose: Pose, now: Instant) {
        use arcantia_protocol::state_flags;

        if let Some(&(mount_actor, current_flag, ref arch)) = self.player_mounts.get(&key) {
            if current_flag == mount_flag {
                let arch_clone = arch.clone();
                self.scan_creature_clips(key, &arch_clone, mount_actor, now);
                return;
            }
            self.despawn_mount(key);
        }
        if self.mount_spawning.contains(&key)
            || calls::in_fast_travel_window()
            || self.mount_retry_at.get(&key).is_some_and(|at| now < *at)
        {
            return;
        }
        let candidates: &[&str] = if (mount_flag & state_flags::MOUNT_THESTRAL) != 0 {
            &THESTRAL_CLASSES
        } else if (mount_flag & state_flags::MOUNT_GRAPHORN) != 0 {
            &GRAPHORN_CLASSES
        } else {
            &HIPPOGRIFF_CLASSES
        };
        let picked = candidates
            .iter()
            .find_map(|&name| Some((name.to_owned(), self.resolve_class(name, now)?)));
        if let Some((archetype, class)) = picked {
            self.mount_spawning.insert(key);
            self.ops.push(Op::SpawnMount {
                key,
                mount_flag,
                archetype,
                class,
                pose,
            });
        } else {
            self.mount_retry_at.insert(key, now + Duration::from_secs(3));
        }
    }

    fn despawn_wand(&mut self, key: PuppetKey) {
        self.wand_spawning.remove(&key);
        self.wand_retry_at.remove(&key);
        if let Some((wand, _, _)) = self.player_wands.remove(&key) {
            self.ops.push(Op::Destroy { actor: wand });
        }
    }

    /// Stellt sicher, dass jeder Remote-Spieler einen sichtbaren Zauberstab in der rechten Hand
    /// hält (während des Besenflugs ausgeblendet).
    fn ensure_wand_for(
        &mut self,
        key: PuppetKey,
        actor: ObjectPtr,
        is_flying: bool,
        now: Instant,
    ) {
        let PuppetKey::Player(pid) = key else {
            return;
        };
        let should_hide = is_flying || self.cinematic_hidden;
        if let Some((wand, current_style, hidden)) = self.player_wands.get_mut(&key) {
            let wanted_style = self.player_wand_styles.get(&pid).cloned();
            let style_update = wanted_style
                .as_ref()
                .filter(|s| *s != current_style)
                .cloned();
            let hidden_update = (*hidden != should_hide).then_some(should_hide);
            if style_update.is_some() || hidden_update.is_some() {
                if let Some(ref s) = style_update {
                    *current_style = s.clone();
                }
                if let Some(h) = hidden_update {
                    *hidden = h;
                }
                self.ops.push(Op::UpdateWand {
                    key,
                    actor,
                    wand: *wand,
                    style: style_update,
                    hidden: hidden_update,
                    reattach: false,
                });
            }
            return;
        }
        if self.wand_spawning.contains(&key)
            || calls::in_fast_travel_window()
            || self.wand_retry_at.get(&key).is_some_and(|at| now < *at)
        {
            return;
        }
        // Kurz warten bis das neue Puppet-Mesh fertig geladen ist.
        if self
            .spawned_at
            .get(&key)
            .is_some_and(|t| now.saturating_duration_since(*t) < ANIM_SETTLE)
        {
            return;
        }
        let class = WAND_CLASSES
            .iter()
            .find_map(|name| self.resolve_class(name, now));
        if let Some(class) = class {
            let style = self
                .player_wand_styles
                .get(&pid)
                .cloned()
                .unwrap_or_else(calls::default_wand_style);
            self.wand_spawning.insert(key);
            self.ops.push(Op::SpawnWand {
                key,
                actor,
                class,
                style,
            });
        }
    }

    /// Stellt sicher, dass für einen fliegenden Remote-Spieler ein visueller Besen gespawnt ist
    /// und (gedrosselt) nach einer echten Besen-Flug-Animation im GObjects gesucht wird.
    fn ensure_broom_for(&mut self, key: PuppetKey, actor: ObjectPtr, pose: Pose, now: Instant) {
        if !self.broom_clip_found
            && self
                .broom_clip_scanned
                .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(5))
        {
            self.broom_clip_scanned = Some(now);
            self.scan_broom_clip(actor);
        }
        if self.player_brooms.contains_key(&key)
            || self.broom_spawning.contains(&key)
            || calls::in_fast_travel_window()
        {
            return;
        }
        let class = BROOM_CLASSES
            .iter()
            .find_map(|name| self.resolve_class(name, now));
        if let Some(class) = class {
            self.broom_spawning.insert(key);
            self.ops.push(Op::SpawnBroom { key, class, pose });
        }
    }

    /// Sucht außerhalb der Game-Thread nach geladenen `AnimSequence`-Assets mit `"Broom"` im Namen,
    /// die exakt zum Skelett des Spielers passen (z. B. sobald Besen-Animationen gestreamt wurden).
    fn scan_broom_clip(&mut self, actor: ObjectPtr) {
        let Some(skeleton) = calls::skeleton_of(actor) else {
            return;
        };
        let Some(anim_class) = self.engine.find_class(arcantia_sdk::engine::anim_sequence::FULL_NAME)
        else {
            return;
        };
        let mut best: Option<(u8, ObjectPtr, String)> = None;
        for obj in self.engine.instances_of(anim_class) {
            if calls::clip_skeleton(obj) != Some(skeleton) || !calls::is_fullbody_anim(obj, 4) {
                continue;
            }
            // SAFETY: `obj` ist ein lebendes UObject aus GObjects.
            let Some(name) = (unsafe { self.engine.name_of(obj) }) else {
                continue;
            };
            let lower = name.to_ascii_lowercase();
            if !lower.contains("broom") {
                continue;
            }
            if lower.contains("dismount")
                || lower.contains("mount")
                || lower.contains("hit")
                || lower.contains("rct")
                || lower.contains("impact")
                || lower.contains("flinch")
                || lower.contains("knock")
                || lower.contains("turn")
                || lower.contains("add")
                || lower.contains("death")
                || lower.contains("barrel")
                || lower.contains("hitch")
            {
                continue;
            }
            let score = if lower.contains("fly") && lower.contains("loop") {
                4
            } else if lower.contains("fly") || lower.contains("hover") {
                3
            } else if lower.contains("idle") {
                2
            } else {
                1
            };
            if best.as_ref().is_none_or(|(s, _, _)| score > *s) {
                best = Some((score, obj, name));
            }
        }
        if let Some((_, ptr, clip_name)) = best
            && let Some(obj_name) = calls::object_name(ptr)
        {
            info!(
                clip = %clip_name,
                "echte Besen-Flug-Animation im Spiel gefunden"
            );
            Arc::make_mut(&mut self.clips).insert(
                (ClipKey::Skeleton(skeleton), Clip::BroomFly),
                CachedClip {
                    ptr,
                    name: obj_name,
                },
            );
            self.broom_clip_found = true;
            self.sent.clear();
        }
    }

    fn forget(&mut self, key: PuppetKey) {
        self.poses.remove(&key);
        self.health.remove(&key);
        self.defeated.remove(&key);
        self.sent.remove(&key);
        self.spawned_at.remove(&key);
        self.reapply_look_at.remove(&key);
        self.attacks.remove(&key);
        self.restart_anim.remove(&key);
        self.wanted_mounts.remove(&key);
        self.despawn_broom(key);
        self.despawn_mount(key);
        self.despawn_wand(key);
        if let Some(actor) = self.registry.forget(key) {
            self.ops.push(Op::Destroy {
                actor: actor as ObjectPtr,
            });
        }
    }

    /// Troca de mapa: os atores sumiram junto com o mundo.
    pub fn world_unloaded(&mut self) {
        self.cinematic_hidden = false;
        calls::set_cinematic_hidden_flag(false);
        self.registry.world_unloaded();
        self.ops.clear();
        self.sent.clear();
        self.spawned_at.clear();
        self.reapply_look_at.clear();
        self.player_brooms.clear();
        self.broom_spawning.clear();
        self.wanted_mounts.clear();
        self.player_mounts.clear();
        self.mount_spawning.clear();
        self.mount_retry_at.clear();
        self.player_wands.clear();
        self.wand_spawning.clear();
        self.wand_retry_at.clear();
        self.projectiles.clear();
        self.timed_fx.clear();
        self.on_fast_travel();
        self.bodies.clear();
    }

    /// Nach Fast-Travel / Sublevel-Streaming: alle gecachten UObject-Pointer (Animationen,
    /// Blueprint-Klassen, laufender Animations-Cache) verwerfen, weil UE4 entladene Objekte
    /// per GC freigibt und deren Speicheradressen neu vergibt.
    pub fn on_fast_travel(&mut self) {
        self.clips = Arc::default();
        self.human_clips = false;
        self.human_clips_retry = None;
        self.idle_load_requested = false;
        self.cast_load_requested = false;
        self.cast_duration = DEFAULT_CAST_TIME;
        self.broom_clip_scanned = None;
        self.broom_clip_found = false;
        self.clip_scans.clear();
        for name in self.classes.keys() {
            self.engine.evict_cached(name);
        }
        self.classes.clear();
        calls::clear_playing_cache();
        self.sent.clear();
    }

    /// Fim da sessão: destrói tudo agora.
    pub fn clear(&mut self, world_context: Option<ObjectPtr>) {
        self.cinematic_hidden = false;
        calls::set_cinematic_hidden_flag(false);
        self.ops.clear();
        for actor in self.registry.forget_all() {
            self.ops.push(Op::Destroy {
                actor: actor as ObjectPtr,
            });
        }
        for (_, broom) in self.player_brooms.drain() {
            self.ops.push(Op::Destroy { actor: broom });
        }
        self.broom_spawning.clear();
        self.wanted_mounts.clear();
        for (_, (mount, _, _)) in self.player_mounts.drain() {
            self.ops.push(Op::Destroy { actor: mount });
        }
        self.mount_spawning.clear();
        self.mount_retry_at.clear();
        for (_, (wand, _, _)) in self.player_wands.drain() {
            self.ops.push(Op::Destroy { actor: wand });
        }
        self.wand_spawning.clear();
        self.wand_retry_at.clear();
        self.player_wand_styles.clear();
        self.broom_clip_scanned = None;
        self.broom_clip_found = false;
        self.poses.clear();
        self.estimators.clear();
        self.health.clear();
        self.defeated.clear();
        self.sent.clear();
        self.spawned_at.clear();
        self.reapply_look_at.clear();
        self.player_outfits.clear();
        self.attacks.clear();
        self.restart_anim.clear();
        self.projectiles.clear();
        self.timed_fx.clear();
        self.remove_bodies(|_| true);
        self.flush(world_context);
    }

    pub fn push_fx(&mut self, mut fx: FxOp, now: Instant) {
        let id = self.next_fx_id;
        self.next_fx_id = self.next_fx_id.wrapping_add(1).max(1);
        fx.id = id;
        if fx.wand.is_none()
            && let Some(key) = self.key_of(fx.caster)
            && let Some(&(wand, _, false)) = self.player_wands.get(&key)
        {
            fx.wand = Some(wand);
        }
        if let Some(end) = fx.end {
            let dist = fx.start.distance(end);
            let secs = (dist / 3200.0).clamp(0.14, 0.55);
            if self.projectiles.len() < 24 {
                self.projectiles.push(ActiveProjectile {
                    id,
                    comp: None,
                    start: fx.start,
                    end,
                    started: now,
                    duration: Duration::from_secs_f32(secs),
                    impact: fx.impact.clone(),
                    impact_sfx: fx.impact_sfx.clone(),
                    caster: fx.caster,
                    yaw: (fx.yaw + 180.0) % 360.0,
                });
            }
        }
        self.ops.push(Op::Fx(fx));
    }

    fn tick_projectiles(&mut self, now: Instant) {
        let mut idx = 0;
        while idx < self.projectiles.len() {
            let elapsed = now.saturating_duration_since(self.projectiles[idx].started);
            if elapsed >= self.projectiles[idx].duration {
                let p = self.projectiles.swap_remove(idx);
                self.ops.push(Op::FinishFx {
                    fx_id: p.id,
                    caster: p.caster,
                    comp: p.comp,
                    impact: p.impact,
                    impact_sfx: p.impact_sfx,
                    location: p.end,
                    yaw: p.yaw,
                });
            } else {
                let p = &self.projectiles[idx];
                if let Some((comp, name)) = p.comp {
                    let t = (elapsed.as_secs_f32() / p.duration.as_secs_f32()).clamp(0.0, 1.0);
                    let loc = Vec3::new(
                        p.start.x + (p.end.x - p.start.x) * t,
                        p.start.y + (p.end.y - p.start.y) * t,
                        p.start.z + (p.end.z - p.start.z) * t,
                    );
                    self.ops.push(Op::MoveFx {
                        comp,
                        name,
                        location: loc,
                    });
                }
                idx += 1;
            }
        }
        for expired in self.timed_fx.extract_if(.., |fx| now >= fx.until) {
            self.ops.push(Op::StopFx {
                comp: expired.comp,
                name: expired.name,
            });
        }
    }

    /// Movimento/criação do boneco `key` com a pose nova.
    fn drive(&mut self, key: PuppetKey, mut pose: Pose, now: Instant) {
        if let Some(win) = self.attacks.get(&key).copied() {
            let speed = pose.motion.velocity.x.hypot(pose.motion.velocity.y);
            // Wenn der Zaubernde nach Abschluss des Kernschwungs (`>= 380 ms`) losrennt, sofort
            // aus der Stand-Cast-Animation ausblenden, damit er nicht über den Boden gleitet!
            let cancel_for_locomotion = win.clip == Clip::Cast
                && now.saturating_duration_since(win.started) >= CAST_MIN_COMMIT
                && (speed >= 95.0
                    || matches!(
                        pose.motion.clip,
                        Clip::BroomFly | Clip::MountRide | Clip::Dodge | Clip::Fall
                    ));
            if now < win.until && !cancel_for_locomotion {
                pose.motion.clip = win.clip;
                pose.motion.rate = if win.clip == Clip::Dodge {
                    1.15
                } else {
                    CAST_PLAY_RATE
                };
                if let Some(aimed_yaw) = win.yaw
                    && win.clip == Clip::Cast
                    && speed < 480.0
                {
                    pose.yaw = aimed_yaw;
                }
            } else {
                self.attacks.remove(&key);
                self.sent.remove(&key);
            }
        }
        self.poses.insert(key, pose);
        if self.defeated.contains(&key) {
            return;
        }
        let Some(slot) = self.registry.get(key) else {
            return;
        };
        let desired = slot.desired.clone();
        if let Some(actor) = slot.actor {
            let actor = actor as ObjectPtr;
            let delayed_look = self
                .reapply_look_at
                .get(&key)
                .is_some_and(|at| now >= *at);
            if delayed_look {
                self.reapply_look_at.remove(&key);
            }
            if (self.registry.take_dirty(key) || delayed_look)
                && let Desired::Player { mut dress } = desired.clone()
            {
                if let (PuppetKey::Player(pid), Dress::Look(spec)) = (key, &mut dress)
                    && let Some(outfit) = self.player_outfits.get(&pid)
                {
                    spec.outfit = Some(outfit.clone());
                }
                self.spawned_at.insert(key, now);
                self.ops.push(Op::Look {
                    key,
                    actor,
                    dress,
                });
                if let Some(&(wand, _, _)) = self.player_wands.get(&key) {
                    self.ops.push(Op::UpdateWand {
                        key,
                        actor,
                        wand,
                        style: None,
                        hidden: None,
                        reattach: true,
                    });
                }
            }
            let entity_arch = match &desired {
                Desired::Entity { archetype, .. } => {
                    let (class, _) = split_archetype(archetype);
                    Some(class.to_owned())
                }
                Desired::Player { .. } => None,
            };
            if let Some(ref arch) = entity_arch
                && !arch.contains("Student")
                && !arch.contains("Vendor")
            {
                self.scan_creature_clips(key, arch, actor, now);
            }
            let wanted_mount = if matches!(key, PuppetKey::Player(_)) {
                self.wanted_mounts.get(&key).copied().unwrap_or(0)
            } else {
                0
            };
            let is_mount_player = wanted_mount != 0;
            let is_broom_player = matches!(key, PuppetKey::Player(_))
                && !is_mount_player
                && pose.motion.clip == Clip::BroomFly;
            if is_broom_player {
                self.despawn_mount(key);
                self.ensure_broom_for(key, actor, pose, now);
            } else if is_mount_player {
                self.despawn_broom(key);
                self.ensure_mount_for(key, wanted_mount, pose, now);
            } else if matches!(key, PuppetKey::Player(_)) {
                self.despawn_broom(key);
                self.despawn_mount(key);
            }
            if matches!(key, PuppetKey::Player(_)) {
                self.ensure_wand_for(key, actor, is_broom_player || is_mount_player, now);
            }
            let broom = if is_broom_player {
                self.player_brooms.get(&key).copied()
            } else {
                None
            };
            let mount = if is_mount_player {
                self.player_mounts
                    .get(&key)
                    .map(|(m, _, arch)| (*m, arch.clone()))
            } else {
                None
            };
            let settled = self.sent.get(&key).is_some_and(|(last, at)| {
                last.same_as(&pose) && now.saturating_duration_since(*at) < REFRESH
            });
            let force_restart = self.restart_anim.remove(&key);
            if !settled || force_restart {
                let animate = self
                    .spawned_at
                    .get(&key)
                    .is_some_and(|t| now.saturating_duration_since(*t) >= ANIM_SETTLE);
                self.sent.insert(key, (pose, now));
                self.ops.push(Op::Move {
                    key,
                    actor,
                    broom,
                    mount,
                    archetype: entity_arch,
                    pose,
                    animate,
                    restart_anim: force_restart,
                });
            }
            return;
        }
        if calls::in_fast_travel_window() {
            return;
        }
        if !self.registry.begin_spawn(key, now, &mut self.budget) {
            return;
        }
        self.resolve_clips();
        let (class_name, scale, dress) = match desired {
            Desired::Player { mut dress } => {
                if let (PuppetKey::Player(pid), Dress::Look(spec)) = (key, &mut dress)
                    && let Some(outfit) = self.player_outfits.get(&pid)
                {
                    spec.outfit = Some(outfit.clone());
                }
                (self.puppet_class.clone(), 1.0, dress)
            }
            Desired::Entity { archetype, scale } => {
                let (class, character) = split_archetype(&archetype);
                let dress = character.map_or(Dress::AsIs, |c| Dress::Character(c.to_owned()));
                (class.to_owned(), scale, dress)
            }
        };
        let class = if class_name.starts_with('/') {
            Some(ClassRef::Path(class_name.clone()))
        } else {
            self.resolve_class(&class_name, now)
        };
        match class {
            Some(class) => self.ops.push(Op::Spawn {
                key,
                class,
                pose,
                scale,
                dress,
                collision: self.collision,
            }),
            None => {
                debug!(?key, class = %class_name, "classe do boneco não carregada");
                self.registry.spawn_finished(key, None, now);
            }
        }
    }

    /// Localiza as animações uma vez por mapa (varre o GObjects, fora da game thread).
    fn resolve_clips(&mut self) {
        if self.human_clips {
            return;
        }
        let now = Instant::now();
        if self.human_clips_retry.is_some_and(|t| now < t) {
            return;
        }
        self.human_clips_retry = Some(now + Duration::from_secs(5));
        let mut casual_idle_found = false;
        let mut human_skel: Option<ObjectPtr> = None;
        let mut cast_found = false;
        let mut missing: Vec<&'static str> = Vec::new();
        let mut found: Clips = Clip::ALL
            .into_iter()
            .filter_map(|clip| {
                let mut picked = None;
                for &asset in clip.assets() {
                    let name = format!("AnimSequence {asset}.{asset}");
                    if let Some(ptr) = self.engine.find_object(&name) {
                        // Bei Cast-Animationen strikt additive Clips überspringen (die sind im
                        // AnimationSingleNode-Modus unsichtbar!).
                        if clip == Clip::Cast && !calls::is_fullbody_anim(ptr, 8) {
                            debug!(asset, "Cast-Clip übersprungen (additiv oder zu kurz)");
                            continue;
                        }
                        picked = Some((asset, ptr));
                        break;
                    }
                }
                let Some((asset, a)) = picked else {
                    missing.push(clip.asset());
                    return None;
                };
                if clip == Clip::Idle {
                    casual_idle_found = asset != "Hu_BM_RF_Idle_anm";
                    info!(
                        clip = asset,
                        entspannt = casual_idle_found,
                        "Steh-Animation für Menschen gewählt"
                    );
                }
                if clip == Clip::Cast {
                    cast_found = true;
                    if let Some(dur) = calls::cast_anim_duration(a, CAST_PLAY_RATE) {
                        self.cast_duration = dur;
                    }
                    info!(
                        clip = asset,
                        duration_ms = self.cast_duration.as_millis() as u64,
                        "Vollkörper-Zauber-Animation gewählt"
                    );
                }
                let sk = calls::clip_skeleton(a)?;
                if human_skel.is_none() {
                    human_skel = Some(sk);
                }
                let cached = CachedClip {
                    ptr: a,
                    name: calls::object_name(a)?,
                };
                Some(((ClipKey::Skeleton(sk), clip), cached))
            })
            .collect();

        // Falls keiner der festen Cast-Namen eine echte Vollkörper-Animation war, dynamisch
        // nach einer geladenen non-additiven Cast-Animation auf demselben Skelett suchen!
        if !cast_found
            && let Some(skel) = human_skel
            && let Some(anim_class) = self
                .engine
                .find_class(arcantia_sdk::engine::anim_sequence::FULL_NAME)
        {
            let mut best: Option<(u8, ObjectPtr, String)> = None;
            for obj in self.engine.instances_of(anim_class) {
                if calls::clip_skeleton(obj) != Some(skel) || !calls::is_fullbody_anim(obj, 8) {
                    continue;
                }
                // SAFETY: `obj` ist ein lebendes UObject aus GObjects.
                let Some(name) = (unsafe { self.engine.name_of(obj) }) else {
                    continue;
                };
                let lower = name.to_ascii_lowercase();
                if !lower.starts_with("hu_") && !lower.starts_with("stu") {
                    continue;
                }
                if lower.contains("pose")
                    || lower.contains("add")
                    || lower.contains("broom")
                    || lower.contains("rct")
                    || lower.contains("death")
                    || lower.contains("turn")
                {
                    continue;
                }
                let score = if lower.contains("cast_fwd") && lower.contains("lht") {
                    100
                } else if lower.contains("cast_fwd") {
                    90
                } else if lower.contains("atk_cast") || lower.contains("wandcast") {
                    80
                } else if lower.contains("cast") || lower.contains("wand") {
                    60
                } else {
                    0
                };
                if score > 0 && best.as_ref().is_none_or(|(s, _, _)| score > *s) {
                    best = Some((score, obj, name));
                }
            }
            if let Some((_, ptr, clip_name)) = best
                && let Some(obj_name) = calls::object_name(ptr)
            {
                if let Some(dur) = calls::cast_anim_duration(ptr, CAST_PLAY_RATE) {
                    self.cast_duration = dur;
                }
                info!(
                    clip = %clip_name,
                    duration_ms = self.cast_duration.as_millis() as u64,
                    "dynamische Vollkörper-Zauber-Animation gewählt"
                );
                found.insert(
                    (ClipKey::Skeleton(skel), Clip::Cast),
                    CachedClip {
                        ptr,
                        name: obj_name,
                    },
                );
            }
        }

        // Dynamische Suche nach geladenen Vollkörper-Clips für Ausweich-Rolle (`Dodge`),
        // Schleich-Haltung (`CrouchIdle`/`CrouchWalk`) und Reittier-Sitz (`MountRide`).
        if let Some(skel) = human_skel
            && let Some(anim_class) = self
                .engine
                .find_class(arcantia_sdk::engine::anim_sequence::FULL_NAME)
        {
            let mut best_dodge: Option<(u8, ObjectPtr, String)> = None;
            let mut best_crouch_idle: Option<(u8, ObjectPtr, String)> = None;
            let mut best_crouch_walk: Option<(u8, ObjectPtr, String)> = None;
            let mut best_mount: Option<(u8, ObjectPtr, String)> = None;

            let need_dodge = !found.contains_key(&(ClipKey::Skeleton(skel), Clip::Dodge));
            let need_ci = !found.contains_key(&(ClipKey::Skeleton(skel), Clip::CrouchIdle));
            let need_cw = !found.contains_key(&(ClipKey::Skeleton(skel), Clip::CrouchWalk));
            let need_mount = !found.contains_key(&(ClipKey::Skeleton(skel), Clip::MountRide));

            if need_dodge || need_ci || need_cw || need_mount {
                for obj in self.engine.instances_of(anim_class) {
                    if calls::clip_skeleton(obj) != Some(skel) || !calls::is_fullbody_anim(obj, 5) {
                        continue;
                    }
                    // SAFETY: `obj` ist ein lebendes UObject aus GObjects.
                    let Some(name) = (unsafe { self.engine.name_of(obj) }) else {
                        continue;
                    };
                    let lower = name.to_ascii_lowercase();
                    if !lower.starts_with("hu_") && !lower.starts_with("stu") {
                        continue;
                    }
                    if lower.contains("add")
                        || lower.contains("rct")
                        || lower.contains("death")
                        || lower.contains("pose")
                    {
                        continue;
                    }
                    if need_dodge
                        && (lower.contains("dodge")
                            || lower.contains("ddge")
                            || lower.contains("evade"))
                    {
                        let s = if lower.contains("fwd") && lower.contains("roll") {
                            100
                        } else if lower.contains("fwd") {
                            90
                        } else {
                            75
                        };
                        if best_dodge.as_ref().is_none_or(|(b, _, _)| s > *b) {
                            best_dodge = Some((s, obj, name.clone()));
                        }
                    }
                    if (need_ci || need_cw)
                        && (lower.contains("crouch")
                            || lower.contains("stealth")
                            || lower.contains("sneak"))
                    {
                        if need_ci && lower.contains("idle") {
                            let s = if lower.contains("loop") { 100 } else { 80 };
                            if best_crouch_idle.as_ref().is_none_or(|(b, _, _)| s > *b) {
                                best_crouch_idle = Some((s, obj, name.clone()));
                            }
                        } else if need_cw
                            && (lower.contains("walk") || lower.contains("fwd") || lower.contains("move"))
                        {
                            let s = if lower.contains("fwd") && lower.contains("loop") {
                                100
                            } else if lower.contains("fwd") {
                                85
                            } else {
                                70
                            };
                            if best_crouch_walk.as_ref().is_none_or(|(b, _, _)| s > *b) {
                                best_crouch_walk = Some((s, obj, name.clone()));
                            }
                        }
                    }
                    if need_mount
                        && (lower.contains("mount")
                            || lower.contains("hippogriff")
                            || lower.contains("graphorn"))
                        && !lower.contains("dismount")
                    {
                        let s = if lower.contains("idle") && lower.contains("loop") {
                            100
                        } else if lower.contains("idle") || lower.contains("ride") {
                            80
                        } else {
                            60
                        };
                        if best_mount.as_ref().is_none_or(|(b, _, _)| s > *b) {
                            best_mount = Some((s, obj, name));
                        }
                    }
                }
                for (clip_kind, hit) in [
                    (Clip::Dodge, best_dodge),
                    (Clip::CrouchIdle, best_crouch_idle),
                    (Clip::CrouchWalk, best_crouch_walk),
                    (Clip::MountRide, best_mount),
                ] {
                    if let Some((_, ptr, clip_name)) = hit
                        && let Some(obj_name) = calls::object_name(ptr)
                    {
                        info!(clip = %clip_name, ?clip_kind, "dynamische Spieler-Animation gewählt");
                        found.insert(
                            (ClipKey::Skeleton(skel), clip_kind),
                            CachedClip { ptr, name: obj_name },
                        );
                    }
                }
            }
        }
        if found.is_empty() {
            // Während Welt-Unload oder Menü-Übergang sind noch keine AnimSequences geladen –
            // kein 7-facher WARN-Spam.
            debug!(
                fehlend = missing.len(),
                "noch keine menschlichen Animationen im Speicher (Welt lädt/entlädt)"
            );
        } else {
            for asset in missing {
                warn!(asset, "animação não encontrada no jogo");
            }
            info!(encontradas = found.len(), "animações dos bonecos");
        }
        self.human_clips = !found.is_empty();
        Arc::make_mut(&mut self.clips).extend(found);

        // Falls im Speicher nur der angespannte Fallback `Hu_BM_RF_Idle_anm` lag, laden wir die
        // entspannte Steh-Schleife einmalig gezielt über die Asset-Registry nach.
        if self.human_clips && !casual_idle_found && !self.idle_load_requested {
            let paths: Vec<String> = Clip::Idle
                .assets()
                .iter()
                .copied()
                .filter(|a| *a != "Hu_BM_RF_Idle_anm")
                .filter_map(|a| self.engine.names.asset_path(a))
                .collect();
            if !paths.is_empty() {
                self.idle_load_requested = true;
                info!(kandidaten = ?paths, "entspannte Steh-Animation wird nachgeladen");
                self.ops.push(Op::LoadHumanIdle { paths });
            }
        }
        // Falls die primäre Vollkörper-Zauber-Animation (`Hu_Cmbt_Atk_Cast_Fwd_Lht_01_anm`) auf
        // diesem PC noch nicht im Speicher geladen war, einmalig deterministisch nachladen, damit
        // BEIDE PCs garantiert exakt dieselbe Zauber-Animation abspielen!
        if self.human_clips && !cast_found && !self.cast_load_requested {
            let paths: Vec<String> = Clip::Cast
                .assets()
                .iter()
                .copied()
                .filter_map(|a| self.engine.names.asset_path(a))
                .collect();
            if !paths.is_empty() {
                self.cast_load_requested = true;
                info!(kandidaten = ?paths, "Vollkörper-Zauber-Animation wird nachgeladen");
                self.ops.push(Op::LoadHumanCast { paths });
            }
        }
    }

    /// Procura, entre as animações carregadas, as que servem no modelo da criatura. Uma vez por
    /// arquétipo (z. B. `BP_Troll_Forest_C`, `BP_Spider_Venomous_C`), damit auch Monster mit
    /// geteiltem `Biped_Skeleton` ihre eigenen Animationen (`Trl_*`) bekommen statt `Hu_BM_*`.
    fn scan_creature_clips(&mut self, key: PuppetKey, archetype: &str, actor: ObjectPtr, now: Instant) {
        if !self.engine.is_live(actor) {
            return;
        }
        let arch_key = ClipKey::Archetype(archetype.to_owned());
        let skeleton_opt = calls::skeleton_of(actor).filter(|sk| self.engine.is_live(*sk));
        let complete = [Clip::Idle, Clip::Walk, Clip::Cast].iter().all(|c| {
            self.clips
                .get(&(arch_key.clone(), *c))
                .is_some_and(|cc| calls::is_valid_clip(&self.engine, *cc, skeleton_opt))
        });
        if complete {
            return;
        }
        let Some(skeleton) = skeleton_opt else {
            static LOGGED_NO_SKEL: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
            if let PuppetKey::Entity(id) = key
                && self
                    .spawned_at
                    .get(&key)
                    .is_some_and(|t| now.saturating_duration_since(*t) > Duration::from_secs(3))
            {
                let (m, sm, sk) = calls::skeleton_debug(actor);
                // Nur loggen, wenn wirklich kein Skeleton gesetzt ist (beim Welt-Unload ist `sk`
                // noch gesetzt, aber `is_live(sk)` bereits false -> kein Fehl-Alarm).
                if sk == 0 {
                    let first = LOGGED_NO_SKEL
                        .lock()
                        .map(|mut v| {
                            if v.contains(&id) {
                                false
                            } else {
                                v.push(id);
                                true
                            }
                        })
                        .unwrap_or(false);
                    if first {
                        info!(?key, archetype, actor, mesh = m, skel_mesh = sm, skel = sk, "Monster hat kein Skeleton auf ACharacter.Mesh");
                    }
                }
            }
            return; // modelo ainda carregando
        };
        let scan = self
            .clip_scans
            .entry(archetype.to_owned())
            .or_insert(ClipScan {
                tries: 0,
                next: now + CLIP_SCANS[0],
                last_count: 0,
                stalled: false,
            });
        if now < scan.next {
            return;
        }
        let any_found = Clip::ALL.iter().any(|c| {
            self.clips
                .get(&(arch_key.clone(), *c))
                .is_some_and(|cc| calls::is_valid_clip(&self.engine, *cc, Some(skeleton)))
        });
        if any_found && (scan.stalled || scan.tries >= CLIP_SCANS.len()) {
            return;
        }
        let prev_count = scan.last_count;
        scan.tries = scan.tries.saturating_add(1);
        scan.next = now
            + CLIP_SCANS
                .get(scan.tries)
                .copied()
                .unwrap_or(Duration::from_secs(15));
        let Some(class) = self
            .engine
            .find_class(arcantia_sdk::engine::anim_sequence::FULL_NAME)
        else {
            return;
        };
        let arch_lower = archetype.to_ascii_lowercase();
        let wanted_prefix: Option<&str> = if arch_lower.contains("troll") {
            Some("trl_")
        } else if arch_lower.contains("spider") {
            Some("spd_")
        } else if arch_lower.contains("goblin") {
            Some("gob_")
        } else if arch_lower.contains("dugbog") {
            Some("dug_")
        } else if arch_lower.contains("inferi") {
            Some("inf_")
        } else if arch_lower.contains("wolf") || arch_lower.contains("mongrel") {
            Some("wlf_")
        } else {
            None
        };

        let all_for_skel: Vec<(ObjectPtr, String)> = self
            .engine
            .instances_of(class)
            .into_iter()
            .filter(|a| calls::clip_skeleton(*a) == Some(skeleton))
            // SAFETY: o objeto acabou de sair do GObjects; `name_of` só lê o cabeçalho.
            .filter_map(|a| Some((a, unsafe { self.engine.name_of(a) }?)))
            .collect();

        // Erst nach artspezifischem Präfix filtern (z. B. `Trl_` bei Trollen auf Biped_Skeleton),
        // sonst alle nicht-menschlichen Clips auf diesem Skelett.
        let filtered: Vec<(ObjectPtr, String)> = if let Some(pfx) = wanted_prefix {
            let pfx_hits: Vec<_> = all_for_skel
                .iter()
                .filter(|(_, n)| n.to_ascii_lowercase().starts_with(pfx))
                .cloned()
                .collect();
            if !pfx_hits.is_empty() {
                pfx_hits
            } else {
                // Fallback: auch ohne Skelett-Match nach Präfix suchen (falls Monster separates Skelett/Retarget hat)
                let by_name: Vec<_> = self
                    .engine
                    .instances_of(class)
                    .into_iter()
                    .filter_map(|a| {
                        // SAFETY: `a` stammt frisch aus `instances_of` (live geprüft).
                        let n = unsafe { self.engine.name_of(a) }?;
                        if n.to_ascii_lowercase().starts_with(pfx) {
                            Some((a, n))
                        } else {
                            None
                        }
                    })
                    .collect();
                if !by_name.is_empty() {
                    by_name
                } else {
                    all_for_skel
                        .iter()
                        .filter(|(_, n)| !n.to_ascii_lowercase().starts_with("hu_"))
                        .cloned()
                        .collect()
                }
            }
        } else {
            all_for_skel
                .iter()
                .filter(|(_, n)| !n.to_ascii_lowercase().starts_with("hu_"))
                .cloned()
                .collect()
        };

        let (assets, names): (Vec<ObjectPtr>, Vec<String>) = filtered.into_iter().unzip();
        let chosen = clips::choose(&names);
        // SAFETY: `skeleton` wurde zu Beginn der Funktion mit `is_live` geprüft.
        let sk_name = unsafe { self.engine.name_of(skeleton) }.unwrap_or_default();
        if let Some(s) = self.clip_scans.get_mut(archetype) {
            if !chosen.is_empty() && names.len() == prev_count {
                // Keine neuen Clips dazugekommen -> nicht wiederholt 200 ms scannen.
                s.stalled = true;
            }
            s.last_count = names.len();
        }
        let has_idle = chosen.iter().any(|(c, _)| *c == Clip::Idle);
        info!(
            archetype,
            skeleton = %sk_name,
            carregadas = names.len(),
            escolhidas = ?chosen.iter().map(|(_, i)| names[*i].as_str()).collect::<Vec<_>>(),
            demora_ms = now.elapsed().as_millis() as u64,
            "animações da criatura"
        );
        if (chosen.is_empty() || !has_idle) && !names.is_empty() && prev_count == 0 {
            let sample: Vec<&str> = names
                .iter()
                .filter(|n| {
                    let l = n.to_ascii_lowercase();
                    !l.contains("walk") && !l.contains("run") && !l.contains("gallop")
                })
                .take(20)
                .map(String::as_str)
                .collect();
            info!(
                archetype,
                skeleton = %sk_name,
                has_idle,
                sample = ?sample,
                "Monster-Animationen (Diagnose-Sample)"
            );
        }
        let clips_map = Arc::make_mut(&mut self.clips);
        let mut added = 0usize;
        for (c, i) in chosen {
            let ptr = assets[i];
            let Some(name) = calls::object_name(ptr) else {
                continue;
            };
            let entry = CachedClip { ptr, name };
            if clips_map.insert((arch_key.clone(), c), entry) != Some(entry) {
                added += 1;
            }
        }
        if added > 0 {
            self.sent.clear();
        }
    }

    /// Classe pelo nome completo do dump (`BlueprintGeneratedClass P.C`) ou curto
    /// (`BP_Troll_Forest_C`). Classe ainda não carregada vira caminho, e a game thread a carrega.
    /// Varre o GObjects e os nomes do jogo: só fora da game thread e com cache.
    fn resolve_class(&mut self, name: &str, now: Instant) -> Option<ClassRef> {
        if let Some(cached) = self.classes.get(name) {
            match &cached.class {
                Some(ClassRef::Loaded(c, saved_name))
                    if !self.engine.is_live(*c) || calls::object_name(*c) != Some(*saved_name) =>
                {
                    self.engine.evict_cached(name);
                }
                Some(class) => return Some(class.clone()),
                None if now.saturating_duration_since(cached.at) < CLASS_RETRY => return None,
                None => {}
            }
        }
        let loaded = |ptr: ObjectPtr| {
            calls::object_name(ptr).map(|n| ClassRef::Loaded(ptr, n))
        };
        let class = if name.contains(' ') {
            self.engine.find_object(name).and_then(loaded)
        } else {
            self.engine
                .find_class_named(name)
                .and_then(loaded)
                .or_else(|| self.engine.names.blueprint_path(name).map(ClassRef::Path))
        };
        info!(class = name, resultado = ?class, "classe de boneco procurada");
        self.classes.insert(
            name.to_owned(),
            CachedClass {
                class: class.clone(),
                at: now,
            },
        );
        class
    }

    fn remove_bodies(&mut self, done: impl Fn(&Body) -> bool) {
        for body in self.bodies.extract_if(.., |b| done(b)) {
            if calls::object_name(body.actor) == Some(body.name) {
                self.ops.push(Op::Destroy { actor: body.actor });
            }
        }
    }

    /// Resultados da game thread.
    pub fn drain_feedback(&mut self, now: Instant) {
        self.remove_bodies(|body| now >= body.until);
        self.tick_projectiles(now);
        self.finish_expired_attacks(now);
        while let Ok(feedback) = self.feedback_rx.try_recv() {
            match feedback {
                Feedback::Spawned { key, actor } => {
                    if let Some(orphan) =
                        self.registry
                            .spawn_finished(key, actor.map(|a| a as u64), now)
                    {
                        self.ops.push(Op::Destroy {
                            actor: orphan as ObjectPtr,
                        });
                    }
                    let Some(actor) = self.registry.actor(key).map(|a| a as ObjectPtr) else {
                        continue;
                    };
                    self.spawned_at.insert(key, now);
                    if matches!(key, PuppetKey::Player(_)) {
                        self.reapply_look_at
                            .insert(key, now + Duration::from_millis(800));
                    }
                    debug!(?key, "boneco criado");
                    if self.defeated.contains(&key) {
                        self.drop_body(key, actor); // caiu enquanto era criado
                    } else {
                        if let Some(&fraction) = self.health.get(&key) {
                            self.ops.push(Op::Health { actor, fraction });
                        }
                        if self.cinematic_hidden {
                            self.ops.push(Op::SetActorsHidden {
                                actors: vec![actor],
                                hidden: true,
                            });
                        }
                    }
                }
                Feedback::BroomSpawned { key, broom } => {
                    self.broom_spawning.remove(&key);
                    let still_flying = self
                        .poses
                        .get(&key)
                        .is_some_and(|p| p.motion.movement_mode == movement_mode::FLYING)
                        && self.registry.actor(key).is_some()
                        && !self.defeated.contains(&key);
                    match (broom, still_flying) {
                        (Some(b), true) => {
                            if let Some(old) = self.player_brooms.insert(key, b)
                                && old != b
                            {
                                self.ops.push(Op::Destroy { actor: old });
                            }
                            if self.cinematic_hidden {
                                self.ops.push(Op::SetActorsHidden {
                                    actors: vec![b],
                                    hidden: true,
                                });
                            }
                            self.sent.remove(&key);
                            info!(?key, "visueller Remote-Besen gespawnt");
                        }
                        (Some(b), false) => {
                            self.ops.push(Op::Destroy { actor: b });
                        }
                        (None, _) => {}
                    }
                }
                Feedback::BroomLost { key } => {
                    self.player_brooms.remove(&key);
                    self.broom_spawning.remove(&key);
                }
                Feedback::MountSpawned {
                    key,
                    mount_flag,
                    archetype,
                    mount,
                } => {
                    self.mount_spawning.remove(&key);
                    let still_wanted = self.wanted_mounts.get(&key) == Some(&mount_flag)
                        && self.registry.actor(key).is_some()
                        && !self.defeated.contains(&key);
                    match (mount, still_wanted) {
                        (Some(m), true) => {
                            if let Some((old, _, _)) =
                                self.player_mounts.insert(key, (m, mount_flag, archetype.clone()))
                                && old != m
                            {
                                self.ops.push(Op::Destroy { actor: old });
                            }
                            if self.cinematic_hidden {
                                self.ops.push(Op::SetActorsHidden {
                                    actors: vec![m],
                                    hidden: true,
                                });
                            }
                            self.sent.remove(&key);
                            info!(?key, archetype, "visuelles Remote-Reittier gespawnt");
                        }
                        (Some(m), false) => {
                            self.ops.push(Op::Destroy { actor: m });
                        }
                        (None, true) => {
                            self.mount_retry_at.insert(key, now + Duration::from_secs(3));
                        }
                        (None, false) => {}
                    }
                }
                Feedback::MountLost { key } => {
                    self.player_mounts.remove(&key);
                    self.mount_spawning.remove(&key);
                    self.mount_retry_at.insert(key, now + Duration::from_secs(1));
                }
                Feedback::WandSpawned { key, wand, style } => {
                    self.wand_spawning.remove(&key);
                    let still_alive =
                        self.registry.actor(key).is_some() && !self.defeated.contains(&key);
                    match (wand, still_alive) {
                        (Some(w), true) => {
                            let on_mount = self.wanted_mounts.get(&key).copied().unwrap_or(0) != 0;
                            let is_flying = on_mount
                                || self
                                    .poses
                                    .get(&key)
                                    .is_some_and(|p| p.motion.movement_mode == movement_mode::FLYING);
                            let should_hide = is_flying || self.cinematic_hidden;
                            if let Some((old, _, _)) =
                                self.player_wands.insert(key, (w, style, should_hide))
                                && old != w
                            {
                                self.ops.push(Op::Destroy { actor: old });
                            }
                            if should_hide
                                && let Some(actor) = self.registry.actor(key).map(|a| a as ObjectPtr)
                            {
                                self.ops.push(Op::UpdateWand {
                                    key,
                                    actor,
                                    wand: w,
                                    style: None,
                                    hidden: Some(true),
                                    reattach: false,
                                });
                            }
                        }
                        (Some(w), false) => {
                            self.ops.push(Op::Destroy { actor: w });
                        }
                        (None, true) => {
                            self.wand_retry_at.insert(key, now + WAND_RETRY);
                        }
                        (None, false) => {}
                    }
                }
                Feedback::WandLost { key } => {
                    self.player_wands.remove(&key);
                    self.wand_spawning.remove(&key);
                    self.wand_retry_at.insert(key, now + WAND_RETRY);
                }
                Feedback::Lost { key } => {
                    debug!(?key, "boneco destruído pelo jogo; será recriado");
                    self.sent.remove(&key);
                    self.spawned_at.remove(&key);
                    self.reapply_look_at.remove(&key);
                    self.despawn_broom(key);
                    self.despawn_mount(key);
                    self.despawn_wand(key);
                    self.registry.actor_lost(key);
                }
                Feedback::Skipped { key } => {
                    self.sent.remove(&key);
                    if self.attacks.get(&key).is_some_and(|w| now < w.until) {
                        self.restart_anim.insert(key);
                    }
                }
                Feedback::HumanIdleLoaded { ptr } => {
                    if self.engine.is_live(ptr)
                        && let Some(skel) = calls::clip_skeleton(ptr)
                        && let Some(name) = calls::object_name(ptr)
                    {
                        // SAFETY: `ptr` ist `is_live`-geprüft.
                        let clip_name = unsafe { self.engine.name_of(ptr) }.unwrap_or_default();
                        info!(
                            clip = %clip_name,
                            "entspannte Steh-Animation aktiv für alle menschlichen NPCs"
                        );
                        Arc::make_mut(&mut self.clips)
                            .insert((ClipKey::Skeleton(skel), Clip::Idle), CachedClip { ptr, name });
                        self.sent.clear();
                    }
                }
                Feedback::HumanCastLoaded { ptr } => {
                    if self.engine.is_live(ptr)
                        && calls::is_fullbody_anim(ptr, 8)
                        && let Some(skel) = calls::clip_skeleton(ptr)
                        && let Some(name) = calls::object_name(ptr)
                    {
                        if let Some(dur) = calls::cast_anim_duration(ptr, CAST_PLAY_RATE) {
                            self.cast_duration = dur;
                        }
                        // SAFETY: `ptr` ist `is_live`-geprüft.
                        let clip_name = unsafe { self.engine.name_of(ptr) }.unwrap_or_default();
                        info!(
                            clip = %clip_name,
                            duration_ms = self.cast_duration.as_millis() as u64,
                            "nachgeladene Vollkörper-Zauber-Animation aktiv"
                        );
                        Arc::make_mut(&mut self.clips)
                            .insert((ClipKey::Skeleton(skel), Clip::Cast), CachedClip { ptr, name });
                        self.sent.clear();
                    }
                }
                Feedback::ProjectileSpawned { id, comp, name } => {
                    if let Some(p) = self.projectiles.iter_mut().find(|p| p.id == id) {
                        p.comp = Some((comp, name));
                    }
                }
                Feedback::TempFxSpawned { comp, name } => {
                    if self.timed_fx.len() < 96 {
                        self.timed_fx.push(TimedFx {
                            comp,
                            name,
                            until: now + TEMP_FX_LIFETIME,
                        });
                    }
                }
            }
        }
    }

    /// Schaltet Puppets unmittelbar am Ende ihrer Cast-`SequenceLength` wieder weich in ihre
    /// normale Ruhe-/Geh-Animation zurück — auch wenn der Spieler völlig stillsteht und kein
    /// neues Bewegungs-Paket vom Netzwerk eintrifft (kein kurzes Einfrieren am Ende des Clips!).
    fn finish_expired_attacks(&mut self, now: Instant) {
        let expired: Vec<PuppetKey> = self
            .attacks
            .iter()
            .filter_map(|(&k, w)| (now >= w.until).then_some(k))
            .collect();
        for key in expired {
            self.attacks.remove(&key);
            self.sent.remove(&key);
            if self.defeated.contains(&key) {
                continue;
            }
            let Some(slot) = self.registry.get(key) else {
                continue;
            };
            let Some(actor) = slot.actor.map(|a| a as ObjectPtr) else {
                continue;
            };
            let Some(mut pose) = self.poses.get(&key).copied() else {
                continue;
            };
            if pose.motion.clip == Clip::Cast {
                let speed = pose.motion.velocity.x.hypot(pose.motion.velocity.y);
                pose.motion.clip = if pose.motion.movement_mode == movement_mode::FLYING {
                    Clip::BroomFly
                } else if speed >= self.speeds.sprint * 0.85 {
                    Clip::Sprint
                } else if speed >= self.speeds.jog * 0.6 {
                    Clip::Jog
                } else if speed >= 20.0 {
                    Clip::Walk
                } else {
                    Clip::Idle
                };
                pose.motion.rate = 1.0;
                self.poses.insert(key, pose);
            }
            let entity_arch = match &slot.desired {
                Desired::Entity { archetype, .. } => {
                    let (class, _) = split_archetype(archetype);
                    Some(class.to_owned())
                }
                Desired::Player { .. } => None,
            };
            let broom = self.player_brooms.get(&key).copied();
            let mount = self
                .player_mounts
                .get(&key)
                .map(|(m, _, arch)| (*m, arch.clone()));
            self.sent.insert(key, (pose, now));
            self.ops.push(Op::Move {
                key,
                actor,
                broom,
                mount,
                archetype: entity_arch,
                pose,
                animate: true,
                restart_anim: false,
            });
        }
    }

    /// Envia o lote do tick para a game thread.
    pub fn flush(&mut self, world_context: Option<ObjectPtr>) {
        if self.ops.is_empty() {
            return;
        }
        if !hooks::is_installed() {
            for op in std::mem::take(&mut self.ops) {
                match op {
                    Op::Spawn { key, .. } => self.registry.cancel_spawn(key),
                    Op::SpawnBroom { key, .. } => {
                        self.broom_spawning.remove(&key);
                    }
                    Op::SpawnMount { key, .. } => {
                        self.mount_spawning.remove(&key);
                    }
                    Op::SpawnWand { key, .. } => {
                        self.wand_spawning.remove(&key);
                    }
                    _ => {}
                }
            }
            return;
        }
        let mut raw_ops = std::mem::take(&mut self.ops);
        // Doppelte `Op::Move` für dasselbe Puppet innerhalb eines Ticks (z. B. `attack()` gefolgt
        // von `apply_player()`) zusammenführen, damit `restart_anim: true` niemals verloren geht
        // oder durch `rotate_left` in die falsche Reihenfolge gerät!
        let mut merged_moves: HashMap<PuppetKey, usize> = HashMap::new();
        let mut ops: Vec<Op> = Vec::with_capacity(raw_ops.len());
        for op in raw_ops.drain(..) {
            if let Op::Move {
                key,
                restart_anim: new_restart,
                ..
            } = &op
            {
                let key = *key;
                let new_restart = *new_restart;
                if let Some(&idx) = merged_moves.get(&key) {
                    let prev_restart = match &ops[idx] {
                        Op::Move { restart_anim, .. } => *restart_anim,
                        _ => false,
                    };
                    let mut replacement = op;
                    if let Op::Move { restart_anim, .. } = &mut replacement {
                        *restart_anim = new_restart || prev_restart;
                    }
                    ops[idx] = replacement;
                    continue;
                }
                merged_moves.insert(key, ops.len());
            }
            ops.push(op);
        }
        if self.in_flight.load(Ordering::Acquire) >= MAX_IN_FLIGHT {
            // A game thread está parada (carregamento): descarta só o que se renova a cada
            // tick (movimentos e efeitos); criar/destruir/visual seguem na fila.
            ops.retain(|op| !matches!(op, Op::Move { .. } | Op::Fx(_) | Op::MoveFx { .. }));
            self.sent.clear();
            if ops.is_empty() {
                return;
            }
        }
        ops.sort_by_key(Op::priority);
        let moves = ops.partition_point(|op| !matches!(op, Op::Move { .. }));
        if let Some(moves) = ops.get_mut(moves..).filter(|m| !m.is_empty()) {
            self.turn = self.turn.wrapping_add(1);
            moves.rotate_left(self.turn % moves.len());
        }
        let engine = Arc::clone(&self.engine);
        let tx = self.feedback_tx.clone();
        let in_flight = Arc::clone(&self.in_flight);
        let clips = Arc::clone(&self.clips);
        in_flight.fetch_add(1, Ordering::AcqRel);
        hooks::run_on_game_thread(move || {
            let _guard = InFlightGuard(in_flight);
            execute(&engine, world_context, ops, &clips, &tx);
        });
    }
}

/// `Classe` ou `Classe:Personagem` (o personagem veste a classe).
fn split_archetype(text: &str) -> (&str, Option<&str>) {
    match text.split_once(':') {
        Some((class, character)) => (class, Some(character)),
        None => (text, None),
    }
}

/// Executa o lote (game thread).
fn execute(
    engine: &Engine,
    world_context: Option<ObjectPtr>,
    ops: Vec<Op>,
    clips: &Clips,
    tx: &mpsc::Sender<Feedback>,
) {
    let start = Instant::now();
    let context = world_context.filter(|c| engine.is_live(*c));
    let mut skipped = 0usize;
    for op in ops {
        match op {
            Op::Destroy { actor } => {
                if engine.is_live(actor)
                    && let Err(e) = calls::destroy_now(engine, actor)
                {
                    debug!("destruir boneco: {e:#}");
                }
            }
            Op::Kill { actor, ragdoll } => {
                if engine.is_live(actor)
                    && let Err(e) = calls::kill_now(engine, actor, ragdoll)
                {
                    debug!("derrubar boneco: {e:#}");
                }
            }
            Op::Health { actor, fraction } => {
                if engine.is_live(actor)
                    && let Err(e) = calls::set_health_now(engine, actor, fraction)
                {
                    debug!("vida do boneco: {e:#}");
                }
            }
            Op::SetActorsHidden { actors, hidden } => {
                for a in actors {
                    let _ = calls::set_actor_hidden_now(engine, a, hidden);
                }
            }
            Op::Look { key, actor, dress } => {
                if !engine.is_live(actor) {
                    let _ = tx.send(Feedback::Lost { key });
                } else if let Err(e) = calls::dress_now(engine, actor, &dress) {
                    warn!(?key, "visual do boneco: {e:#}");
                }
            }
            Op::Outfit { key, actor, outfit } => {
                if !engine.is_live(actor) {
                    let _ = tx.send(Feedback::Lost { key });
                } else if let Err(e) = calls::apply_outfit_now(engine, actor, &outfit) {
                    debug!(?key, "Remote-Outfit noch nicht angewendet: {e:#}");
                }
            }
            Op::Spawn {
                key,
                class,
                pose,
                scale,
                dress,
                collision,
            } => {
                let class = match class {
                    ClassRef::Loaded(class, saved_name) => Some(class)
                        .filter(|c| engine.is_live(*c) && calls::object_name(*c) == Some(saved_name)),
                    ClassRef::Path(path) => calls::load_class_now(engine, &path)
                        .inspect_err(|e| warn!(?key, path, "classe do boneco: {e:#}"))
                        .ok(),
                };
                let result = match (context, class) {
                    (Some(ctx), Some(class)) => calls::spawn_now(
                        engine,
                        ctx,
                        class,
                        pose.position,
                        pose.yaw,
                        scale,
                        collision,
                    ),
                    (Some(_), None) => Err(anyhow::anyhow!("classe do boneco não carregada")),
                    (None, _) => Err(anyhow::anyhow!("sem personagem local (contexto do mundo)")),
                };
                let actor = match result {
                    Ok(actor) => {
                        if let Err(e) = calls::dress_now(engine, actor, &dress) {
                            warn!(?key, "visual do boneco novo: {e:#}");
                        }
                        if let Err(e) = calls::set_native_damage_now(engine, actor, false) {
                            debug!(?key, "dano do jogo no boneco novo: {e:#}");
                        }
                        if calls::is_cinematic_hidden() {
                            let _ = calls::set_actor_hidden_now(engine, actor, true);
                        }
                        // Kein PlayAnimation direkt im Spawn-Frame (erst nach ANIM_SETTLE),
                        // damit ReloadCharacter() das USkeletalMeshComponent sauber fertig laden kann.
                        Some(actor)
                    }
                    Err(e) => {
                        warn!(?key, "boneco não criado: {e:#}");
                        None
                    }
                };
                let _ = tx.send(Feedback::Spawned { key, actor });
            }
            Op::LoadHumanIdle { paths } => {
                if calls::is_fast_traveling_now(engine) {
                    continue;
                }
                for path in paths {
                    match calls::load_asset_now(engine, &path) {
                        Ok(ptr) if engine.is_live(ptr) && calls::clip_skeleton(ptr).is_some() => {
                            let _ = tx.send(Feedback::HumanIdleLoaded { ptr });
                            break;
                        }
                        Ok(_) => {
                            debug!(path, "geladenes Idle-Asset hat kein Skelett");
                        }
                        Err(e) => {
                            debug!(path, "Idle-Asset nicht geladen: {e:#}");
                        }
                    }
                }
            }
            Op::LoadHumanCast { paths } => {
                if calls::is_fast_traveling_now(engine) {
                    continue;
                }
                for path in paths {
                    match calls::load_asset_now(engine, &path) {
                        Ok(ptr)
                            if engine.is_live(ptr)
                                && calls::clip_skeleton(ptr).is_some()
                                && calls::is_fullbody_anim(ptr, 8) =>
                        {
                            let _ = tx.send(Feedback::HumanCastLoaded { ptr });
                            break;
                        }
                        Ok(_) => {
                            debug!(path, "geladenes Cast-Asset ist additiv oder ohne Skelett");
                        }
                        Err(e) => {
                            debug!(path, "Cast-Asset nicht geladen: {e:#}");
                        }
                    }
                }
            }
            Op::Fx(fx) => {
                let world_ctx = context
                    .filter(|c| engine.is_live(*c))
                    .or_else(|| engine.is_live(fx.caster).then_some(fx.caster));
                let Some(world_ctx) = world_ctx else {
                    continue;
                };
                let spawn_one = |v: VfxRef, loc: Vec3, pitch: f32, yaw: f32, scale: f32| -> ObjectPtr {
                    if !engine.is_live(v.ptr) || calls::object_name(v.ptr) != Some(v.name) {
                        return 0;
                    }
                    let res = match v.kind {
                        VfxKind::Niagara => calls::spawn_niagara_at_now(
                            engine, world_ctx, v.ptr, loc, pitch, yaw, scale,
                        ),
                        VfxKind::Particle => calls::spawn_emitter_at_now(
                            engine, world_ctx, v.ptr, loc, pitch, yaw, scale,
                        ),
                        VfxKind::MultiFx2 => {
                            let target = if engine.is_live(fx.caster) {
                                fx.caster
                            } else {
                                world_ctx
                            };
                            calls::spawn_fx_now(engine, v.ptr, target, target, loc, pitch, yaw)
                                .map(|_| 0)
                        }
                    };
                    match res {
                        Ok(comp) => comp,
                        Err(e) => {
                            warn!(kind = ?v.kind, "Zauber-VFX Spawn fehlgeschlagen: {e:#}");
                            0
                        }
                    }
                };
                let track_temp = |comp: ObjectPtr| {
                    if comp != 0
                        && engine.is_live(comp)
                        && let Some(name) = calls::object_name(comp)
                    {
                        let _ = tx.send(Feedback::TempFxSpawned { comp, name });
                    }
                };

                let start_loc = fx
                    .wand
                    .and_then(|w| calls::wand_tip_location_now(engine, w))
                    .unwrap_or(fx.start);
                let mut spawned_visual = 0usize;
                for &v in &fx.muzzle {
                    let comp = spawn_one(v, start_loc, fx.pitch, fx.yaw, 1.25);
                    if comp != 0 {
                        spawned_visual += 1;
                        track_temp(comp);
                    }
                }
                for &v in &fx.sfx {
                    let _ = spawn_one(v, start_loc, fx.pitch, fx.yaw, 1.0);
                }
                if fx.end.is_some() {
                    if let Some(proj) = fx.projectile {
                        let comp = spawn_one(proj, start_loc, fx.pitch, fx.yaw, 1.35);
                        if comp != 0
                            && engine.is_live(comp)
                            && let Some(name) = calls::object_name(comp)
                        {
                            spawned_visual += 1;
                            let _ = tx.send(Feedback::ProjectileSpawned {
                                id: fx.id,
                                comp,
                                name,
                            });
                        }
                    }
                } else {
                    for &v in &fx.impact {
                        let comp = spawn_one(v, start_loc, 0.0, fx.yaw, 1.25);
                        if comp != 0 {
                            spawned_visual += 1;
                            track_temp(comp);
                        }
                    }
                    for &v in &fx.impact_sfx {
                        let _ = spawn_one(v, start_loc, 0.0, fx.yaw, 1.0);
                    }
                }
                info!(
                    fx_id = fx.id,
                    spawned_visual,
                    has_flight = fx.end.is_some(),
                    "Fremdzauber-Niagara/Particle gespawnt"
                );
            }
            Op::MoveFx {
                comp,
                name,
                location,
            } => {
                if engine.is_live(comp) && calls::object_name(comp) == Some(name) {
                    let _ = calls::move_component_world_now(engine, comp, location);
                }
            }
            Op::StopFx { comp, name } => {
                if engine.is_live(comp) && calls::object_name(comp) == Some(name) {
                    let _ = calls::deactivate_component_now(engine, comp);
                }
            }
            Op::FinishFx {
                fx_id,
                caster,
                comp,
                impact,
                impact_sfx,
                location,
                yaw,
            } => {
                let mut impact_loc = location;
                if let Some(world_ctx) = context.filter(|c| engine.is_live(*c)) {
                    // Boden-Snap: Wenn der Einschlagpunkt unter dem Gelände ODER bis zu ~190 cm
                    // darüber schwebt (typischer horizontaler Schuss ohne Boden-Raycast), exakt
                    // auf die Bodenoberfläche setzen, damit Boden-Effekte (`HitTerrainFX2`) immer
                    // sichtbar auf dem Boden erscheinen!
                    if let Some(surface_z) = calls::surface_z_now(engine, world_ctx, location)
                        && impact_loc.z < surface_z + 190.0
                    {
                        impact_loc.z = surface_z + 20.0;
                    }
                    if let Some((c, name)) = comp
                        && engine.is_live(c)
                        && calls::object_name(c) == Some(name)
                    {
                        let _ = calls::move_component_world_now(engine, c, impact_loc);
                        let _ = calls::deactivate_component_now(engine, c);
                    }
                    let mut spawned_impact = 0usize;
                    for &v in &impact {
                        if !engine.is_live(v.ptr) || calls::object_name(v.ptr) != Some(v.name) {
                            continue;
                        }
                        let res = match v.kind {
                            VfxKind::Niagara => calls::spawn_niagara_at_now(
                                engine, world_ctx, v.ptr, impact_loc, 0.0, yaw, 1.45,
                            ),
                            VfxKind::Particle => calls::spawn_emitter_at_now(
                                engine, world_ctx, v.ptr, impact_loc, 0.0, yaw, 1.45,
                            ),
                            VfxKind::MultiFx2 => Ok(0),
                        };
                        match res {
                            Ok(p) if p != 0 => {
                                spawned_impact += 1;
                                if engine.is_live(p)
                                    && let Some(name) = calls::object_name(p)
                                {
                                    let _ = tx.send(Feedback::TempFxSpawned { comp: p, name });
                                }
                            }
                            Ok(_) => {}
                            Err(e) => warn!("Einschlag-VFX fehlgeschlagen: {e:#}"),
                        }
                    }
                    let sfx_target = if engine.is_live(caster) {
                        caster
                    } else {
                        world_ctx
                    };
                    for &v in &impact_sfx {
                        if engine.is_live(v.ptr) && calls::object_name(v.ptr) == Some(v.name) {
                            let _ = calls::spawn_fx_now(
                                engine, v.ptr, sfx_target, sfx_target, impact_loc, 0.0, yaw,
                            );
                        }
                    }
                    info!(
                        fx_id,
                        spawned_impact,
                        loc = ?impact_loc,
                        "Einschlag-VFX am Zielpunkt gespawnt"
                    );
                } else if let Some((c, name)) = comp
                    && engine.is_live(c)
                    && calls::object_name(c) == Some(name)
                {
                    let _ = calls::deactivate_component_now(engine, c);
                }
            }
            Op::SpawnBroom { key, class, pose } => {
                if calls::in_fast_travel_window() {
                    let _ = tx.send(Feedback::BroomSpawned { key, broom: None });
                    continue;
                }
                let class = match class {
                    ClassRef::Loaded(c, saved_name) => Some(c)
                        .filter(|c| engine.is_live(*c) && calls::object_name(*c) == Some(saved_name)),
                    ClassRef::Path(path) => {
                        if calls::is_fast_traveling_now(engine) {
                            None
                        } else {
                            calls::load_class_now(engine, &path)
                                .inspect_err(|e| debug!(?key, path, "Besen-Klasse nicht geladen: {e:#}"))
                                .ok()
                        }
                    }
                };
                let broom_pos = Vec3::new(
                    pose.position.x,
                    pose.position.y,
                    pose.position.z + BROOM_Z_OFFSET,
                );
                let broom = match (context, class) {
                    (Some(ctx), Some(cls)) => {
                        match calls::spawn_broom_prop_now(engine, ctx, cls, broom_pos, pose.yaw) {
                            Ok(b) => Some(b),
                            Err(e) => {
                                debug!(?key, "Remote-Besen-Spawn fehlgeschlagen: {e:#}");
                                None
                            }
                        }
                    }
                    _ => None,
                };
                let _ = tx.send(Feedback::BroomSpawned { key, broom });
            }
            Op::SpawnMount {
                key,
                mount_flag,
                archetype,
                class,
                pose,
            } => {
                if calls::in_fast_travel_window() {
                    let _ = tx.send(Feedback::MountSpawned {
                        key,
                        mount_flag,
                        archetype,
                        mount: None,
                    });
                    continue;
                }
                let class = match class {
                    ClassRef::Loaded(c, saved_name) => Some(c)
                        .filter(|c| engine.is_live(*c) && calls::object_name(*c) == Some(saved_name)),
                    ClassRef::Path(path) => {
                        if calls::is_fast_traveling_now(engine) {
                            None
                        } else {
                            calls::load_class_now(engine, &path)
                                .inspect_err(|e| debug!(?key, path, "Reittier-Klasse nicht geladen: {e:#}"))
                                .ok()
                        }
                    }
                };
                let mount_pos = Vec3::new(
                    pose.position.x,
                    pose.position.y,
                    pose.position.z + MOUNT_Z_OFFSET,
                );
                let mount = match (context, class) {
                    (Some(ctx), Some(cls)) => {
                        match calls::spawn_mount_prop_now(engine, ctx, cls, mount_pos, pose.yaw) {
                            Ok(m) => Some(m),
                            Err(e) => {
                                debug!(?key, "Remote-Reittier-Spawn fehlgeschlagen: {e:#}");
                                None
                            }
                        }
                    }
                    _ => None,
                };
                let _ = tx.send(Feedback::MountSpawned {
                    key,
                    mount_flag,
                    archetype,
                    mount,
                });
            }
            Op::SpawnWand {
                key,
                actor,
                class,
                style,
            } => {
                if calls::in_fast_travel_window() || !engine.is_live(actor) {
                    let _ = tx.send(Feedback::WandSpawned {
                        key,
                        wand: None,
                        style,
                    });
                    continue;
                }
                let class = match class {
                    ClassRef::Loaded(c, saved_name) => Some(c)
                        .filter(|c| engine.is_live(*c) && calls::object_name(*c) == Some(saved_name)),
                    ClassRef::Path(path) => calls::load_class_now(engine, &path)
                        .inspect_err(|e| debug!(?key, path, "Zauberstab-Klasse nicht geladen: {e:#}"))
                        .ok(),
                };
                let wand = match (context, class) {
                    (Some(ctx), Some(cls)) => {
                        match calls::spawn_wand_prop_now(engine, ctx, actor, cls, &style) {
                            Ok(w) => w,
                            Err(e) => {
                                debug!(?key, "Remote-Zauberstab-Spawn fehlgeschlagen: {e:#}");
                                None
                            }
                        }
                    }
                    _ => None,
                };
                let _ = tx.send(Feedback::WandSpawned { key, wand, style });
            }
            Op::UpdateWand {
                key,
                actor,
                wand,
                style,
                hidden,
                reattach,
            } => {
                if !engine.is_live(wand) {
                    let _ = tx.send(Feedback::WandLost { key });
                    continue;
                }
                if reattach && engine.is_live(actor) {
                    let _ = calls::ensure_wand_attached_now(engine, actor, wand);
                }
                if let Some(ref s) = style {
                    let _ = calls::set_wand_style_now(engine, wand, s);
                }
                if let Some(h) = hidden {
                    let _ = calls::set_actor_hidden_now(
                        engine,
                        wand,
                        h || calls::is_cinematic_hidden(),
                    );
                }
            }
            Op::Move {
                key,
                actor,
                broom,
                mount,
                archetype,
                pose,
                animate,
                restart_anim,
            } => {
                // Spieler-Puppets und aktive Zauber-/Dodge-Animationen (`Clip::Cast` / `Clip::Dodge`)
                // dürfen NIEMALS vom Game-Thread-Budget übersprungen werden.
                let high_priority = matches!(key, PuppetKey::Player(_))
                    || restart_anim
                    || matches!(pose.motion.clip, Clip::Cast | Clip::Dodge);
                if !high_priority && start.elapsed() > GAME_THREAD_BUDGET {
                    skipped += 1;
                    let _ = tx.send(Feedback::Skipped { key });
                    continue;
                }
                if !engine.is_live(actor) {
                    let _ = tx.send(Feedback::Lost { key });
                    continue;
                }
                if restart_anim {
                    calls::reset_playing_for_actor(actor);
                }
                // O servidor não conhece o relevo: a altura das criaturas sai do chão do mapa.
                let position = match key {
                    PuppetKey::Player(_) => pose.position,
                    PuppetKey::Entity(_) => calls::on_ground_now(engine, actor, pose.position),
                };
                if let Err(e) = calls::set_pose_now(engine, actor, position, pose.yaw, false) {
                    debug!(?key, "mover boneco: {e:#}");
                }
                if let Some(broom_actor) = broom {
                    if engine.is_live(broom_actor) {
                        let broom_pos = Vec3::new(
                            position.x,
                            position.y,
                            position.z + BROOM_Z_OFFSET,
                        );
                        let _ =
                            calls::set_pose_now(engine, broom_actor, broom_pos, pose.yaw, false);
                    } else {
                        let _ = tx.send(Feedback::BroomLost { key });
                    }
                }
                if let Some((mount_actor, mount_arch)) = mount {
                    if engine.is_live(mount_actor) {
                        let raw_mount_pos = Vec3::new(
                            position.x,
                            position.y,
                            position.z + MOUNT_Z_OFFSET,
                        );
                        let mount_pos = if pose.motion.movement_mode == movement_mode::FLYING {
                            raw_mount_pos
                        } else {
                            calls::on_ground_now(engine, mount_actor, raw_mount_pos)
                        };
                        let _ =
                            calls::set_pose_now(engine, mount_actor, mount_pos, pose.yaw, false);
                        let speed = pose.motion.velocity.x.hypot(pose.motion.velocity.y);
                        let mount_clip = if speed >= 340.0 {
                            Clip::Jog
                        } else if speed >= 25.0 {
                            Clip::Walk
                        } else {
                            Clip::Idle
                        };
                        let mount_motion = PuppetMotion {
                            velocity: pose.motion.velocity,
                            movement_mode: pose.motion.movement_mode,
                            clip: mount_clip,
                            rate: 1.0,
                        };
                        let _ = calls::apply_motion_now(
                            engine,
                            mount_actor,
                            Some(&mount_arch),
                            mount_motion,
                            clips,
                        );
                    } else {
                        let _ = tx.send(Feedback::MountLost { key });
                    }
                }
                if animate
                    && !calls::apply_motion_now(
                        engine,
                        actor,
                        archetype.as_deref(),
                        pose.motion,
                        clips,
                    )
                {
                    // `IsLoading()` ist noch `true` — im nächsten Tick sofort erneut versuchen,
                    // damit nach dem Mesh-Laden 0 T-Poses stehen bleiben.
                    let _ = tx.send(Feedback::Skipped { key });
                }
            }
        }
    }
    if skipped > 0 {
        debug!(skipped, "movimentos adiados (orçamento da game thread)");
    }
    calls::log_play_starts_periodically();
}
