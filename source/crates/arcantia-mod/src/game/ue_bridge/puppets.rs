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
    EntityId, EntityInfo, EntityState, PlayerId, PlayerInfo, PlayerState, Vec3,
};
use tracing::{debug, info, warn};

use super::calls::{self, CachedClip, ClipKey, Clips, Dress, LookSpec};
use crate::game::game_gender;
use crate::sync::anim::{
    Clip, NominalSpeeds, PuppetMotion, VelocityEstimator, entity_motion, player_motion,
};
use crate::sync::clips;
use crate::sync::puppets::{PuppetRegistry, SpawnBudget};
use crate::ue::{Engine, ObjectPtr, hooks};

/// Tempo máximo do lote na game thread.
const GAME_THREAD_BUDGET: Duration = Duration::from_micros(1000);
/// Lotes ainda não executados a partir dos quais paramos de mandar movimentos.
const MAX_IN_FLIGHT: usize = 2;
/// Quanto esperar antes de procurar de novo uma classe que não estava carregada.
const CLASS_RETRY: Duration = Duration::from_secs(30);
/// Um boneco parado é reposicionado só de tempos em tempos (o jogo pode escondê-lo).
const REFRESH: Duration = Duration::from_secs(1);
/// Quanto o corpo de quem caiu fica no chão (o jogo só retira o das criaturas).
const BODY_TIME: Duration = Duration::from_secs(8);
/// Duração do golpe na tela.
const ATTACK_TIME: Duration = Duration::from_millis(1200);
/// Esperas entre as buscas das animações de uma espécie: o jogo as carrega aos poucos.
const CLIP_SCANS: [Duration; 3] = [
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(15),
];
/// Criações seguidas permitidas antes de o ritmo por segundo valer.
const SPAWN_BURST: u32 = 2;
/// Wartezeit nach Spawn/ReloadCharacter, bevor PlayAnimation auf dem USkeletalMeshComponent
/// aufgerufen wird (verhindert korrupte LinkedInstances beim UE4-GC).
const ANIM_SETTLE: Duration = Duration::from_millis(1500);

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

/// Efeito visual de feitiço a disparar.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct FxOp {
    pub assets: Vec<ObjectPtr>,
    pub caster: ObjectPtr,
    pub location: Vec3,
    pub pitch: f32,
    pub yaw: f32,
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
    Spawn {
        key: PuppetKey,
        class: ClassRef,
        pose: Pose,
        scale: f32,
        dress: Dress,
        collision: bool,
    },
    Move {
        key: PuppetKey,
        actor: ObjectPtr,
        archetype: Option<String>,
        pose: Pose,
        animate: bool,
    },
    Fx(FxOp),
}

impl Op {
    /// Ordem de execução no lote: destruir e criar antes de mover.
    fn priority(&self) -> u8 {
        match self {
            Op::Destroy { .. } | Op::Kill { .. } => 0,
            Op::Look { .. } | Op::Health { .. } => 1,
            Op::Spawn { .. } => 2,
            Op::Fx(_) => 3,
            Op::Move { .. } => 4,
        }
    }
}

/// Resposta da game thread.
#[derive(Debug, Clone, Copy)]
enum Feedback {
    Spawned {
        key: PuppetKey,
        actor: Option<ObjectPtr>,
    },
    Lost {
        key: PuppetKey,
    },
    /// O movimento não coube no orçamento do tick.
    Skipped {
        key: PuppetKey,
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
    clip_scans: HashMap<String, ClipScan>,
    /// Golpes em andamento: até quando.
    attacks: HashMap<PuppetKey, Instant>,
    bodies: Vec<Body>,
    puppet_class: String,
    collision: bool,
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
            clip_scans: HashMap::new(),
            attacks: HashMap::new(),
            bodies: Vec::new(),
            puppet_class,
            collision,
        }
    }

    /// De quem é este ator (alvo de feitiço local).
    pub fn key_of(&self, actor: ObjectPtr) -> Option<PuppetKey> {
        self.registry.key_of(actor as u64)
    }

    /// O ator é um boneco do mod (vivo ou corpo esperando a retirada).
    pub fn owns(&self, actor: ObjectPtr) -> bool {
        self.key_of(actor).is_some() || self.bodies.iter().any(|b| b.actor == actor)
    }

    pub fn actor(&self, key: PuppetKey) -> Option<ObjectPtr> {
        self.registry.actor(key).map(|a| a as ObjectPtr)
    }

    pub fn pose(&self, key: PuppetKey) -> Option<Pose> {
        self.poses.get(&key).copied()
    }

    // ----- jogadores -----

    pub fn player_joined(&mut self, info: &PlayerInfo) {
        let gender = game_gender(info.appearance.gender);
        let dress = match (&info.look, gender) {
            (Some(look), Some(gender)) => Dress::Look(LookSpec {
                gender,
                look: look.clone(),
            }),
            // Sem visual salvo (jogador simulado): um corpo pronto do jogo, para não ficar invisível.
            _ => Dress::Character(calls::default_body(gender).to_owned()),
        };
        self.registry
            .want(PuppetKey::Player(info.player_id), Desired::Player { dress });
    }

    pub fn player_left(&mut self, player_id: PlayerId) {
        self.forget(PuppetKey::Player(player_id));
    }

    pub fn apply_player(&mut self, player_id: PlayerId, state: &PlayerState, now: Instant) {
        let key = PuppetKey::Player(player_id);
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

    /// O boneco atacou ou lançou um feitiço.
    pub fn attack(&mut self, key: PuppetKey, now: Instant) {
        if self.registry.get(key).is_some() {
            self.attacks.insert(key, now + ATTACK_TIME);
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
        self.registry.actor_lost(key);
    }

    // ----- ciclo de vida -----

    fn forget(&mut self, key: PuppetKey) {
        self.poses.remove(&key);
        self.health.remove(&key);
        self.defeated.remove(&key);
        self.sent.remove(&key);
        self.spawned_at.remove(&key);
        self.reapply_look_at.remove(&key);
        self.attacks.remove(&key);
        if let Some(actor) = self.registry.forget(key) {
            self.ops.push(Op::Destroy {
                actor: actor as ObjectPtr,
            });
        }
    }

    /// Troca de mapa: os atores sumiram junto com o mundo.
    pub fn world_unloaded(&mut self) {
        self.registry.world_unloaded();
        self.ops.clear();
        self.sent.clear();
        self.spawned_at.clear();
        self.reapply_look_at.clear();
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
        self.ops.clear();
        for actor in self.registry.forget_all() {
            self.ops.push(Op::Destroy {
                actor: actor as ObjectPtr,
            });
        }
        self.poses.clear();
        self.estimators.clear();
        self.health.clear();
        self.defeated.clear();
        self.sent.clear();
        self.spawned_at.clear();
        self.reapply_look_at.clear();
        self.attacks.clear();
        self.remove_bodies(|_| true);
        self.flush(world_context);
    }

    pub fn push_fx(&mut self, fx: FxOp) {
        self.ops.push(Op::Fx(fx));
    }

    /// Movimento/criação do boneco `key` com a pose nova.
    fn drive(&mut self, key: PuppetKey, mut pose: Pose, now: Instant) {
        if self.attacks.get(&key).is_some_and(|until| now < *until) {
            pose.motion.clip = Clip::Cast;
            pose.motion.rate = 1.0;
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
                && let Desired::Player { ref dress } = desired
            {
                self.spawned_at.insert(key, now);
                self.ops.push(Op::Look {
                    key,
                    actor,
                    dress: dress.clone(),
                });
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
            let settled = self.sent.get(&key).is_some_and(|(last, at)| {
                last.same_as(&pose) && now.saturating_duration_since(*at) < REFRESH
            });
            if !settled {
                let animate = self
                    .spawned_at
                    .get(&key)
                    .is_some_and(|t| now.saturating_duration_since(*t) >= ANIM_SETTLE);
                self.sent.insert(key, (pose, now));
                self.ops.push(Op::Move {
                    key,
                    actor,
                    archetype: entity_arch,
                    pose,
                    animate,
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
            Desired::Player { dress } => (self.puppet_class.clone(), 1.0, dress),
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
        let found: Clips = Clip::ALL
            .into_iter()
            .filter_map(|clip| {
                let asset = clip.asset();
                let name = format!("AnimSequence {asset}.{asset}");
                let found = self.engine.find_object(&name);
                if found.is_none() {
                    warn!(asset, "animação não encontrada no jogo");
                }
                found.and_then(|a| {
                    let cached = CachedClip {
                        ptr: a,
                        name: calls::object_name(a)?,
                    };
                    Some(((ClipKey::Skeleton(calls::clip_skeleton(a)?), clip), cached))
                })
            })
            .collect();
        info!(encontradas = found.len(), "animações dos bonecos");
        self.human_clips = !found.is_empty();
        Arc::make_mut(&mut self.clips).extend(found);
    }

    /// Procura, entre as animações carregadas, as que servem no modelo da criatura. Uma vez por
    /// arquétipo (z. B. `BP_Troll_Forest_C`, `BP_Spider_Venomous_C`), damit auch Monster mit
    /// geteiltem `Biped_Skeleton` ihre eigenen Animationen (`Trl_*`) bekommen statt `Hu_BM_*`.
    fn scan_creature_clips(&mut self, key: PuppetKey, archetype: &str, actor: ObjectPtr, now: Instant) {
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
                    let (m, sm, sk) = calls::skeleton_debug(actor);
                    info!(?key, archetype, actor, mesh = m, skel_mesh = sm, skel = sk, "Monster hat kein Skeleton auf ACharacter.Mesh");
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
            });
        if now < scan.next {
            return;
        }
        let any_found = Clip::ALL.iter().any(|c| {
            self.clips
                .get(&(arch_key.clone(), *c))
                .is_some_and(|cc| calls::is_valid_clip(&self.engine, *cc, Some(skeleton)))
        });
        if any_found && scan.tries >= CLIP_SCANS.len() {
            return;
        }
        scan.tries = scan.tries.saturating_add(1);
        scan.next = now
            + CLIP_SCANS
                .get(scan.tries)
                .copied()
                .unwrap_or(Duration::from_secs(10));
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
        let sk_name = unsafe { self.engine.name_of(skeleton) }.unwrap_or_default();
        info!(
            archetype,
            skeleton = %sk_name,
            carregadas = names.len(),
            escolhidas = ?chosen.iter().map(|(_, i)| names[*i].as_str()).collect::<Vec<_>>(),
            demora_ms = now.elapsed().as_millis() as u64,
            "animações da criatura"
        );
        if chosen.is_empty() && !names.is_empty() {
            let sample: Vec<&str> = names.iter().take(20).map(String::as_str).collect();
            info!(archetype, skeleton = %sk_name, sample = ?sample, "Monster-Animationen gefunden aber nicht gematcht");
        }
        Arc::make_mut(&mut self.clips).extend(chosen.into_iter().filter_map(|(c, i)| {
            let ptr = assets[i];
            let name = calls::object_name(ptr)?;
            Some(((arch_key.clone(), c), CachedClip { ptr, name }))
        }));
        self.sent.clear();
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
                    } else if let Some(&fraction) = self.health.get(&key) {
                        self.ops.push(Op::Health { actor, fraction });
                    }
                }
                Feedback::Lost { key } => {
                    debug!(?key, "boneco destruído pelo jogo; será recriado");
                    self.sent.remove(&key);
                    self.spawned_at.remove(&key);
                    self.reapply_look_at.remove(&key);
                    self.registry.actor_lost(key);
                }
                Feedback::Skipped { key } => {
                    self.sent.remove(&key);
                }
            }
        }
    }

    /// Envia o lote do tick para a game thread.
    pub fn flush(&mut self, world_context: Option<ObjectPtr>) {
        if self.ops.is_empty() {
            return;
        }
        if !hooks::is_installed() {
            for op in std::mem::take(&mut self.ops) {
                if let Op::Spawn { key, .. } = op {
                    self.registry.cancel_spawn(key);
                }
            }
            return;
        }
        let mut ops = std::mem::take(&mut self.ops);
        if self.in_flight.load(Ordering::Acquire) >= MAX_IN_FLIGHT {
            // A game thread está parada (carregamento): descarta só o que se renova a cada
            // tick (movimentos e efeitos); criar/destruir/visual seguem na fila.
            ops.retain(|op| !matches!(op, Op::Move { .. } | Op::Fx(_)));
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
            execute(&engine, world_context, ops, &clips, &tx);
            in_flight.fetch_sub(1, Ordering::AcqRel);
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
            Op::Look { key, actor, dress } => {
                if !engine.is_live(actor) {
                    let _ = tx.send(Feedback::Lost { key });
                } else if let Err(e) = calls::dress_now(engine, actor, &dress) {
                    warn!(?key, "visual do boneco: {e:#}");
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
            Op::Fx(fx) => {
                if !engine.is_live(fx.caster) {
                    continue;
                }
                for asset in fx.assets.iter().copied().filter(|a| engine.is_live(*a)) {
                    if let Err(e) = calls::spawn_fx_now(
                        engine,
                        asset,
                        fx.caster,
                        fx.caster,
                        fx.location,
                        fx.pitch,
                        fx.yaw,
                    ) {
                        warn!("efeito de feitiço: {e:#}");
                    }
                }
            }
            Op::Move {
                key,
                actor,
                archetype,
                pose,
                animate,
            } => {
                if start.elapsed() > GAME_THREAD_BUDGET {
                    skipped += 1;
                    let _ = tx.send(Feedback::Skipped { key });
                    continue;
                }
                if !engine.is_live(actor) {
                    let _ = tx.send(Feedback::Lost { key });
                    continue;
                }
                // O servidor não conhece o relevo: a altura das criaturas sai do chão do mapa.
                let position = match key {
                    PuppetKey::Player(_) => pose.position,
                    PuppetKey::Entity(_) => calls::on_ground_now(engine, actor, pose.position),
                };
                if let Err(e) = calls::set_pose_now(engine, actor, position, pose.yaw, false) {
                    debug!(?key, "mover boneco: {e:#}");
                }
                if animate {
                    calls::apply_motion_now(engine, actor, archetype.as_deref(), pose.motion, clips);
                }
            }
        }
    }
    if skipped > 0 {
        debug!(skipped, "movimentos adiados (orçamento da game thread)");
    }
    calls::log_play_starts_periodically();
}
