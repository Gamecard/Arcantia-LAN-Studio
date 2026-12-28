//! Implementação real de [`GameBridge`] sobre a memória do Hogwarts Legacy.
//!
//! O que já foi conferido no jogo real e o que falta está em `docs/mod-runtime.md`.
//! Organização:
//! - `mod.rs` — a ponte: personagem local, fases, instalação dos observadores, despacho;
//! - [`entry`] — entrada no mundo sem menu nem introdução e criador de personagem;
//! - [`calls`] — chamadas ao jogo que só rodam na game thread;
//! - [`puppets`] — bonecos de jogadores e entidades (lote por tick para a game thread);
//! - [`map`] — objetos do mapa do servidor (criar, estado, destruir) e varredura de exportação;
//! - [`population`] — população do modo história e regras nativas do servidor;
//! - [`spells`] — feitiços locais (detecção) e remotos (efeito visual).
//!
//! Leituras de memória acontecem fora da game thread (valores podem estar "no meio" de uma
//! atualização; aceitável para posição). **Escritas e chamadas de função** vão para a game
//! thread via `ue::hooks::run_on_game_thread`.

mod calls;
mod entry;
pub(crate) mod hermes;
mod host_npcs;
mod locks;
pub(crate) mod map;
mod missions;
mod population;
mod puppets;
mod scenerig;
mod spells;
mod world_doors;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use arcantia_protocol::{
    Actor, Character, EntityId, EntityInfo, EntityState, MapObjectKind, NativeRule, PlayerId,
    PlayerInfo, PlayerState, Rot3, Vec3, Vitals, Weather,
};
use arcantia_sdk::types::{EMovementMode, FRotator, FVector};
use arcantia_sdk::{
    FunctionRef, customizablecharacter, engine, gamescheduler, multifx2, persistentdata, phoenix,
    umg, utilitiesruntime, weather,
};
use tracing::{debug, info, warn};

use self::calls::LookSpec;
use self::host_npcs::HostNpcMirror;
use self::map::MapActors;
use self::missions::MissionSync;
use self::population::Population;
use self::puppets::{FxOp, PuppetKey, Puppets};
use self::spells::SpellFx;
use self::world_doors::WorldDoorSync;
use super::{
    CreatedCharacter, GameBridge, GameLock, HostNpcDelta, MapActor, MapSpawnRequest,
    MapSpawnResult, MovementSample, MovementThresholds, NativeCandidate, SpellVisual, WorldPhase,
    classify_movement_with, game_gender, game_house_id,
};
use crate::diagnostics::VerificationReport;
use crate::handoff::config::ModConfig;
use crate::hud::InputEvent;
use crate::hud::draw::HudFrame;
use crate::sync::anim::yaw_towards;
use crate::sync::clock::{hours_minutes, pick_weather_preset};
use crate::sync::loadout::{Loadout, SpellSlot};
use crate::sync::puppets::SpawnBudget;
use crate::sync::spells::LocalCast;
use crate::ue::call::RawArray;
use crate::ue::memory::{read_checked, write};
use crate::ue::{Engine, ObjectPtr, events, hooks, input, overlay};

/// Intervalo entre buscas de telas (título, criador, carregamento) no GObjects (busca é cara).
const PROBE_INTERVAL: Duration = Duration::from_secs(1);
/// Im `StoryMode::FreeCoop` wird eine direkt nach `NewGame(false)` anlaufende Intro-Cutscene nur
/// innerhalb der ersten 20 s nach Welteintritt beendet — im `StoryMode::VanillaStory` niemals!
const FREE_COOP_CINEMATIC_RELEASE_WINDOW: Duration = Duration::from_secs(20);
/// Sitzungsweites Prüfintervall für hängengebliebene `IgnoreMoveInput`-/`MovingDisabledStack`-Sperren.
const MOVE_UNLOCK_CHECK_INTERVAL: Duration = Duration::from_secs(2);
/// Prüfintervall für In-World-Schnellreisen über die Karte (`M`).
const FAST_TRAVEL_PROBE_INTERVAL: Duration = Duration::from_millis(350);
/// Até esta distância (cm) o chão já está carregado.
const NEARBY: f32 = 3_000.0;
/// Quanto esperamos uma tarefa agendada na game thread.
const GAME_THREAD_TIMEOUT: Duration = Duration::from_secs(5);
/// Intervalo entre tentativas de instalar os observadores (HUD, teclado, feitiços).
const INSTALL_RETRY: Duration = Duration::from_secs(5);
/// Efeitos de feitiço remotos: rajada e ritmo máximo por segundo.
const FX_BURST: u32 = 8;
const FX_PER_SECOND: f32 = 12.0;

/// Funções do jogo usadas pelo mod. O autoteste confere que todas existem.
pub const REQUIRED_FUNCTIONS: &[&FunctionRef] = &[
    &phoenix::phoenix_game_instance::functions::NEW_GAME,
    &phoenix::phoenix_game_instance::functions::SET_PLAYING_FROM_FRONTEND,
    &phoenix::phoenix_game_instance::functions::PHOENIX_OPEN_LEVEL,
    &phoenix::biped_player::functions::PUT_PLAYER_INTO_CINEMATIC_STATE,
    &phoenix::ui_manager::functions::SET_PLAYER_HOUSE_ENUM,
    &phoenix::ui_manager::functions::SET_PLAYER_FIRST_AND_LAST_NAME,
    &engine::primitive_component::functions::SET_COLLISION_PROFILE_NAME,
    &engine::skeletal_mesh_component::functions::SET_ALL_BODIES_SIMULATE_PHYSICS,
    &engine::skeletal_mesh_component::functions::SET_ALL_BODIES_PHYSICS_BLEND_WEIGHT,
    &persistentdata::persistent_data::functions::HAS_EVER_LAUNCHED_GAME,
    &persistentdata::persistent_data::functions::GET_IS_PLAYABLE_CHARACTER_USED,
    &persistentdata::persistent_data::functions::GET_CURRENT_PLAYER_ID,
    &persistentdata::persistent_data::functions::REMOVE_PLAYABLE_CHARACTER,
    &umg::user_widget::functions::IS_IN_VIEWPORT,
    &phoenix::fast_travel_manager::functions::FAST_TRAVEL_TELEPORT_TO_XYZ,
    &utilitiesruntime::managed_state_component::functions::BP_START_SETTING_HIDDEN_PRIORITIZED,
    &utilitiesruntime::managed_state_component::functions::BP_FINISH_SETTING_HIDDEN_PRIORITIZED,
    &customizablecharacter::customizable_character_component::functions::SET_CHARACTER_ID,
    &customizablecharacter::customizable_character_component::functions::RELOAD_CHARACTER,
    &phoenix::avatar_presets_manager::functions::LOAD_FULL_BODY_PRESET,
    &engine::actor::functions::GET_COMPONENT_BY_CLASS,
    &engine::actor::functions::K2_SET_ACTOR_ROTATION,
    &engine::actor_component::functions::SET_COMPONENT_TICK_ENABLED,
    &engine::skeletal_mesh_component::functions::PLAY_ANIMATION,
    &engine::skeletal_mesh_component::functions::SET_PLAY_RATE,
    &engine::skeletal_mesh_component::functions::PLAY,
    &engine::skeletal_mesh_component::functions::IS_PLAYING,
    &engine::skeletal_mesh_component::functions::SET_ANIMATION_MODE,
    &engine::skeletal_mesh_component::functions::GET_ANIMATION_MODE,
    &engine::skeletal_mesh_component::functions::OVERRIDE_ANIMATION_DATA,
    &engine::kismet_system_library::functions::MAKE_SOFT_CLASS_PATH,
    &engine::kismet_system_library::functions::LINE_TRACE_SINGLE,
    &engine::kismet_system_library::functions::LOAD_CLASS_ASSET_BLOCKING,
    &phoenix::avatar_presets_manager::functions::SET_PLAYER_GENDER_RIG,
    &phoenix::avatar_presets_manager::functions::GET_AVATAR_PRESET_DEFINITION,
    &phoenix::avatar_presets_manager::functions::SAVE_AVATAR_LOOK,
    &phoenix::avatar_presets_manager::functions::LOAD_PRESET,
    &customizablecharacter::customizable_character_component::functions::GET_CHARACTER_ID,
    &phoenix::avatar_presets_manager::functions::LOAD_AVATAR_PRESET_DEFINITIONS_FROM_SAVE_GAME_DB,
    &phoenix::avatar_presets_manager::functions::GET_AVATAR_PRESET_NAMES,
    &phoenix::social_enums_blueprint_library::functions::GET_HOUSE_ID_NAME_FROM_ID,
    &phoenix::save_manager::functions::ADD_BLOCK_REQUEST,
    &phoenix::save_manager::functions::IS_SAVE_GAME_BLOCKED,
    &phoenix::wand_tool::functions::ON_ACTIVE_SPELL_TOOL_CHANGED,
    &phoenix::wand_tool::functions::LOAD_ALL_SLOTTED_SPELLS,
    &phoenix::wand_tool::functions::LOAD_ALL_ACCESSIBLE_SPELLS,
    &phoenix::spell_tool::functions::GET_ACTIVE_TARGET,
    &phoenix::lock_manager_interface::functions::UNLOCK,
    &phoenix::quick_action_manager::functions::GET,
    &phoenix::quick_action_manager::functions::SLOT_SPELL_FROM_CODE,
    &phoenix::quick_action_manager::functions::GET_ITEM_NAME,
    &phoenix::quick_action_manager::functions::GET_ACTION_GROUP_COUNT,
    &phoenix::ui_manager::functions::UNLOCK_ALL_PAUSE_MENU_TABS,
    &phoenix::ui_manager::functions::SET_TEMP_PAUSE_LOCK,
    &phoenix::ui_manager::functions::SET_IN_MENU_TRANSITION,
    &phoenix::ui_manager::functions::IS_IN_PRE_GAMEPLAY_STATE,
    &phoenix::ui_manager::functions::IS_IN_FRONTEND_LEVEL,
    &phoenix::ui_manager::functions::SET_IN_PRE_GAMEPLAY_STATE,
    &phoenix::ui_manager::functions::SET_IN_FRONTEND_LEVEL,
    &phoenix::ui_manager::functions::LOAD_FIELD_GUIDE_SCREEN,
    &phoenix::ui_manager::functions::SET_PLAYER_GENDER,
    &phoenix::biped_player::functions::SET_PLAYER_GENDER_PRONOUN,
    &entry::SET_PLAYER_GENDER_VOICE,
    &entry::GET_PLAYER_GENDER_VOICE,
    &entry::PERSISTENT_DATA_GET_INSTANCE,
    &entry::PERSISTENT_DATA_GAME_DB_SAVE,
    &entry::PERSISTENT_DATA_GAME_DB_LOAD,
    &engine::actor::functions::K2_GET_COMPONENTS_BY_CLASS,
    &phoenix::base_character::functions::GET_OBJECT_STATE_INFO,
    &phoenix::object_state_info::functions::SET_INVULNERABLE_TO_DAMAGE,
    &phoenix::object_state_info::functions::SET_HEALTH,
    &phoenix::object_state_info::functions::GET_MAX_HEALTH,
    &phoenix::npc_character::functions::KILL,
    &phoenix::phoenix_hud_widget::functions::ON_ADD_SPECIAL_ITEM_NOTIFICATION,
    &phoenix::biped_player::functions::SET_INVULNERABLE,
    &engine::kismet_string_library::functions::CONV_STRING_TO_NAME,
    &engine::actor::functions::K2_SET_ACTOR_LOCATION_AND_ROTATION,
    &engine::actor::functions::K2_GET_ACTOR_LOCATION,
    &engine::actor::functions::K2_DESTROY_ACTOR,
    &engine::actor::functions::SET_ACTOR_ENABLE_COLLISION,
    &engine::gameplay_statics::functions::BEGIN_DEFERRED_ACTOR_SPAWN_FROM_CLASS,
    &engine::gameplay_statics::functions::FINISH_SPAWNING_ACTOR,
    &engine::hud::functions::RECEIVE_DRAW_HUD,
    &engine::hud::functions::DRAW_TEXT,
    &engine::hud::functions::DRAW_RECT,
    &engine::hud::functions::PROJECT,
    &multifx2::multi_fx2_manager::functions::SPAWN_FX,
    &calls::SPAWN_SYSTEM_AT_LOCATION,
    &calls::SCENE_SET_WORLD_LOCATION,
    &engine::gameplay_statics::functions::SPAWN_EMITTER_AT_LOCATION,
    &engine::actor_component::functions::DEACTIVATE,
    &gamescheduler::scheduler::functions::GET,
    &gamescheduler::scheduler::functions::GET_SIMULATED_HOUR_BP,
    &gamescheduler::scheduler::functions::GET_SIMULATED_MINUTE_BP,
    &gamescheduler::scheduler::functions::ADVANCE_TIME_TO,
    &gamescheduler::scheduler::functions::STOP_TIME,
    &weather::weather_master_component::functions::GET_VALID_WEATHER_PRESETS,
    &weather::weather_master_component::functions::SET_OVERRIDE_WEATHER,
    &phoenix::ambient_creature_spawn_manager::functions::GET,
    &phoenix::ambient_creature_spawn_manager::functions::SET_SPAWNING_ENABLED,
    &phoenix::ambient_creature_spawn_manager::functions::CULL_ALL_CREATURES,
    &phoenix::population_manager::functions::GET,
    &phoenix::population_manager::functions::ENABLE_SEAT_FILLERS,
    &engine::actor::functions::SET_ACTOR_HIDDEN_IN_GAME,
    &engine::scene_component::functions::SET_VISIBILITY,
    &engine::primitive_component::functions::SET_COLLISION_RESPONSE_TO_CHANNEL,
    &engine::pawn::functions::DETACH_FROM_CONTROLLER_PENDING_DESTROY,
    &engine::canvas::functions::K2_DRAW_TEXT,
    &engine::canvas::functions::K2_TEXT_SIZE,
    &engine::controller::functions::SET_CONTROL_ROTATION,
    &phoenix::door::functions::SET_STATE,
    &phoenix::door::functions::CLOSE_DOOR,
];

/// Classes cujo objeto padrão (CDO) é usado para funções estáticas.
const STATIC_CLASSES: &[&str] = &[
    engine::gameplay_statics::FULL_NAME,
    engine::kismet_string_library::FULL_NAME,
    engine::kismet_system_library::FULL_NAME,
    utilitiesruntime::managed_state_component::FULL_NAME,
    phoenix::avatar_presets_manager::FULL_NAME,
    phoenix::social_enums_blueprint_library::FULL_NAME,
    phoenix::save_manager::FULL_NAME,
    phoenix::wand_tool::FULL_NAME,
    phoenix::lock_manager_interface::FULL_NAME,
    phoenix::quick_action_manager::FULL_NAME,
    persistentdata::persistent_data::FULL_NAME,
    multifx2::multi_fx2_manager::FULL_NAME,
    gamescheduler::scheduler::FULL_NAME,
    weather::weather_master_component::FULL_NAME,
    phoenix::ambient_creature_spawn_manager::FULL_NAME,
    phoenix::population_manager::FULL_NAME,
];

/// Estado da instalação dos observadores opcionais.
#[derive(Debug, Default)]
struct Installs {
    overlay: bool,
    input: bool,
    casts: bool,
    hermes: bool,
    scenerig: bool,
    last_try: Option<Instant>,
    warned: bool,
}

pub struct UeBridge {
    engine: Arc<Engine>,
    config: ModConfig,
    thresholds: MovementThresholds,
    player_class: Option<ObjectPtr>,
    local_player: Option<ObjectPtr>,
    /// `PhoenixGameInstance`: uma só, do início ao fim do processo.
    game_instance: Option<ObjectPtr>,
    phase: WorldPhase,
    /// Última busca de telas no GObjects.
    last_probe: Option<Instant>,
    /// Ator `RootLevel_C` do mapa de abertura.
    root_level: Option<ObjectPtr>,
    /// Personagens locais do jogador antes de o mod criar o desta sessão.
    known_characters: Option<Vec<i32>>,
    /// O jogador acabou de sair do criador: o estado de jogo novo já existe.
    created: bool,
    entered_world: Option<Instant>,
    puppets: Puppets,
    /// Limpeza da população do modo história no mapa atual.
    population: Population,
    /// v7: Host-gespiegelte Welt-NPCs (aktiv wenn `config.host_npc_sync`).
    host_npcs: HostNpcMirror,
    pending_host_despawn: Vec<EntityId>,
    /// Objetos do mapa do servidor e varredura de exportação.
    map: MapActors,
    /// A lista de travas do jogo já foi lida (ou falhou) uma vez: só para o log.
    locks_logged: bool,
    spell_fx: SpellFx,
    fx_budget: SpawnBudget,
    installs: Installs,
    /// Presets de clima válidos no mapa atual (lidos uma vez por mapa).
    weather_presets: Option<Vec<String>>,
    /// Último estado de "relógio parado" aplicado.
    time_frozen: Option<bool>,
    /// As funções do jogo já foram localizadas.
    caches_ready: bool,
    /// Geschätzte Geschwindigkeit auf Besen / Reittier (`AFlyingBroom` hat keinen `CharacterMovementComponent`).
    mount_velocity: crate::sync::anim::VelocityEstimator,
    /// Aktuell geöffnetes natives Hogwarts-Legacy-Dialog-Popup (`UIManager.ShowOkPopup`).
    native_popup: Option<calls::NativePopupHandle>,
    /// Zeitpunkt der letzten Statusprüfung von `native_popup`.
    last_popup_check: Option<Instant>,
    /// Vom Server empfangener zlib-komprimierter Vollspielstand (v9), wartend auf `start_world`.
    pending_game_state: Option<Vec<u8>>,
    /// Vom Server gemeldetes Charakter-Geschlecht (`0 = Male`, `1 = Female`) für `start_world`.
    pending_gender: Option<u8>,
    /// Letzte Prüfung auf hängengebliebenes `AController::IgnoreMoveInput` nach Cutscene/Login.
    last_move_unlock_check: Option<Instant>,
    /// Aktives Ausweich-Fenster des lokalen Spielers (`state_flags::DODGING`).
    local_dodge_until: Option<Instant>,
    /// Synthetische Ereignisse (z. B. `DodgeRoll`, `ShadowBlink`, Welt-Tür-Aktionen) für `poll_local_casts`.
    synthetic_casts: Vec<LocalCast>,
    /// Live-Synchronisation der Welt-Türen & `Alohomora`-Schlösser (`Phoenix.Door` / `Phoenix.Lockable`).
    world_doors: WorldDoorSync,
    /// v10: Vanilla-Story-Koop (`MissionManager` / `MissionBPLibrary` Gruppenleiter-Sync).
    missions: Arc< std::sync::Mutex<MissionSync> >,
    /// v11: Eingehender Mitspieler-Schaden auf gespiegelte Story-Gegner (`(entity, amount)`).
    pending_host_damage: Vec<(EntityId, f32)>,
    /// v11: Vom Server empfangene `Hermes`-Rätsel-Events zur Ausführung auf der Game-Thread.
    pending_hermes: Vec<arcantia_protocol::HermesEvent>,
    /// v11 Stufe 3: Vom Server empfangene Welt-`SceneRigEvent`s zur Ausführung auf der Game-Thread.
    pending_scenerigs: Vec<arcantia_protocol::SceneRigEvent>,
    /// v11 Stufe 3: War der lokale Spieler im letzten Tick in einer Cutscene (`IN_CINEMATIC`)?
    was_in_cinematic: bool,
    /// v11 Stufe 3: Letzte Prüfung des Persistent-Level-Namens auf dem Gruppenleiter.
    last_level_poll: Option<Instant>,
    /// v11 Stufe 3: Zuletzt gemeldeter Persistent-Level-Name des Gruppenleiters.
    last_reported_level: Option<String>,
    /// v11 Stufe 3: Zielposition nach einem `PhoenixOpenLevel`-Dungeonwechsel auf Mitspielern.
    pending_level_arrival: Option<(String, Vec3, f32)>,
    /// Aktiver Koop-Story-Modus (`FreeCoop` vs. `VanillaStory`).
    story_mode: arcantia_protocol::StoryMode,
    /// `true`, wenn dieser Client im `VanillaStory`-Modus aktuell Gruppenleiter ist.
    is_story_leader: bool,
    /// Wurde `set_story_mode` bereits mindestens einmal vom Server gesetzt?
    story_role_initialized: bool,
    /// Nach einem Leader-Wechsel `false -> true` aktuelles Level einmalig an den Server melden.
    force_level_report_on_leader_switch: bool,
    /// `true`, solange während `WorldPhase::InWorld` eine Karten-Schnellreise (`M`) / Ladescreen aktiv ist.
    in_game_fast_travel: bool,
    /// Letzte gedrosselte Schnellreise-Abfrage in `InWorld` (350 ms).
    last_fast_travel_probe: Option<Instant>,
    /// Letzte GObjects-Aktualisierung gecachter `LOADING_WIDGET`-Instanzen.
    last_loading_widget_scan: Option<Instant>,
    cached_loading_widgets: Vec<ObjectPtr>,
    fast_travel_probe_active: Arc<AtomicBool>,
    fast_travel_probe_pending: Arc<AtomicBool>,
}

impl std::fmt::Debug for UeBridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UeBridge")
            .field("local_player", &self.local_player)
            .field("phase", &self.phase)
            .field("installs", &self.installs)
            .finish_non_exhaustive()
    }
}

impl UeBridge {
    pub fn new(engine: Arc<Engine>, config: ModConfig) -> Self {
        let thresholds = config.thresholds();
        let puppets = Puppets::new(
            Arc::clone(&engine),
            config.puppet_class.clone(),
            config.puppet_collision,
            config.puppet_spawns_per_second,
        );
        let map = MapActors::new(Arc::clone(&engine));
        let mut population = Population::default();
        population.host_mirror = config.host_npc_sync;
        let host_npcs = HostNpcMirror::new(Arc::clone(&engine), config.host_npc_sync);
        let world_doors = WorldDoorSync::new(Arc::clone(&engine));
        if config.host_npc_sync {
            info!("Host-NPC-Sync aktiv: Welt-NPCs bleiben sichtbar und werden an Mitspieler gespiegelt");
        }
        Self {
            engine,
            thresholds,
            player_class: None,
            local_player: None,
            game_instance: None,
            phase: WorldPhase::NotReady,
            last_probe: None,
            root_level: None,
            known_characters: None,
            created: false,
            entered_world: None,
            puppets,
            population,
            host_npcs,
            pending_host_despawn: Vec::new(),
            map,
            locks_logged: false,
            spell_fx: SpellFx::default(),
            fx_budget: SpawnBudget::new(FX_BURST, FX_PER_SECOND),
            installs: Installs::default(),
            weather_presets: None,
            time_frozen: None,
            config,
            caches_ready: false,
            mount_velocity: crate::sync::anim::VelocityEstimator::default(),
            native_popup: None,
            last_popup_check: None,
            pending_game_state: None,
            pending_gender: None,
            last_move_unlock_check: None,
            local_dodge_until: None,
            synthetic_casts: Vec::new(),
            world_doors,
            missions: Arc::new(std::sync::Mutex::new(MissionSync::default())),
            pending_host_damage: Vec::new(),
            pending_hermes: Vec::new(),
            pending_scenerigs: Vec::new(),
            was_in_cinematic: false,
            last_level_poll: None,
            last_reported_level: None,
            pending_level_arrival: None,
            story_mode: arcantia_protocol::StoryMode::default(),
            is_story_leader: false,
            story_role_initialized: false,
            force_level_report_on_leader_switch: false,
            in_game_fast_travel: false,
            last_fast_travel_probe: None,
            last_loading_widget_scan: None,
            cached_loading_widgets: Vec::new(),
            fast_travel_probe_active: Arc::new(AtomicBool::new(false)),
            fast_travel_probe_pending: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Resolve agora (fora da game thread) tudo que a game thread vai usar: as buscas no
    /// GObjects são caras e não podem acontecer dentro do tick do jogo. `false` = os módulos
    /// do jogo ainda estão carregando (tentar de novo).
    fn warm_caches(&self) -> bool {
        // O objeto padrão nasce depois das funções do módulo: sem ele, nem vale procurar.
        if self
            .engine
            .default_object(phoenix::biped_player::FULL_NAME)
            .is_none()
        {
            return false;
        }
        let started = Instant::now();
        for class in [
            engine::pawn::FULL_NAME,
            engine::character::FULL_NAME,
            engine::character_movement_component::FULL_NAME,
            customizablecharacter::customizable_character_component::FULL_NAME,
            phoenix::spell_tool::FULL_NAME,
            phoenix::base_character::FULL_NAME,
            phoenix::npc_character::FULL_NAME,
            engine::anim_sequence::FULL_NAME,
            engine::actor::FULL_NAME,
            phoenix::door::FULL_NAME,
        ] {
            if self.engine.find_class(class).is_none() {
                warn!(class, "classe não encontrada no GObjects");
            }
        }
        for class in STATIC_CLASSES {
            if self.engine.default_object(class).is_none() {
                warn!(class, "objeto padrão não encontrado no GObjects");
            }
        }
        let mut missing = 0;
        for function in REQUIRED_FUNCTIONS {
            if let Err(e) = self.engine.frame(function) {
                missing += 1;
                warn!("{e:#}");
            }
        }
        info!(
            missing,
            elapsed_ms = started.elapsed().as_millis() as u64,
            "caches da engine preparados"
        );
        true
    }

    /// Executa `f` na game thread e espera o resultado (com timeout).
    fn on_game_thread<R: Send + 'static>(
        &self,
        what: &'static str,
        f: impl FnOnce(&Engine) -> Result<R> + Send + 'static,
    ) -> Result<R> {
        if !hooks::is_installed() {
            bail!("{what}: hook de ProcessEvent não instalado (sem acesso à game thread)");
        }
        let engine = Arc::clone(&self.engine);
        let (tx, rx) = mpsc::sync_channel(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancelled);
        hooks::run_on_game_thread(move || {
            // Quem pediu já desistiu: rodar agora agiria sobre um estado que mudou.
            if !flag.load(Ordering::Acquire) {
                let started = Instant::now();
                let res = f(&engine);
                let ms = started.elapsed().as_secs_f32() * 1000.0;
                if ms >= 4.0 {
                    warn!(what, ms = format_args!("{ms:.2}"), "langsamer Game-Thread-Aufruf");
                }
                let _ = tx.send(res);
            }
        });
        rx.recv_timeout(GAME_THREAD_TIMEOUT).map_err(|_| {
            cancelled.store(true, Ordering::Release);
            anyhow!("{what}: a game thread não respondeu a tempo")
        })?
    }

    /// Instala (com novas tentativas) o desenho do HUD, o teclado e a captura de feitiços.
    fn ensure_installs(&mut self) {
        if !hooks::is_installed() {
            return;
        }
        let want_hud = self.config.hud;
        let want_casts = self.config.report_spells;
        let done = self.caches_ready
            && (!want_hud || (self.installs.overlay && self.installs.input))
            && (!want_casts || self.installs.casts)
            && self.installs.hermes
            && self.installs.scenerig;
        if done
            || self
                .installs
                .last_try
                .is_some_and(|t| t.elapsed() < INSTALL_RETRY)
        {
            return;
        }
        self.installs.last_try = Some(Instant::now());
        if !self.caches_ready {
            self.caches_ready = self.warm_caches();
            if !self.caches_ready {
                return;
            }
        }
        let mut errors = Vec::new();
        if want_hud && !self.installs.overlay {
            match overlay::install(Arc::clone(&self.engine)) {
                Ok(()) => {
                    self.installs.overlay = true;
                    info!("HUD: desenho no canvas do jogo ativo (HUD.ReceiveDrawHUD)");
                }
                Err(e) => errors.push(format!("HUD: {e:#}")),
            }
        }
        if want_hud && !self.installs.input {
            match input::install() {
                Ok(()) => {
                    self.installs.input = true;
                    info!("teclado do HUD ativo");
                }
                Err(e) => errors.push(format!("teclado: {e:#}")),
            }
        }
        if want_casts && !self.installs.casts {
            match events::install_cast_capture(&self.engine) {
                Ok(()) => {
                    self.installs.casts = true;
                    info!("detecção de feitiços ativa (WandTool.OnActiveSpellToolChanged)");
                }
                Err(e) => errors.push(format!("feitiços: {e:#}")),
            }
        }
        if !self.installs.hermes {
            match hermes::install(&self.engine) {
                Ok(()) => {
                    self.installs.hermes = true;
                    info!("Hermes-Rätsel-Observer aktiv (HermesBPLibrary.HermesExecute*)");
                }
                Err(e) => errors.push(format!("hermes: {e:#}")),
            }
        }
        if !self.installs.scenerig {
            match scenerig::install(&self.engine) {
                Ok(()) => {
                    self.installs.scenerig = true;
                    info!("SceneRig-Welt-Observer aktiv (SceneRigActor.Play*)");
                }
                Err(e) => errors.push(format!("scenerig: {e:#}")),
            }
        }
        if !errors.is_empty() {
            // Avisa uma vez; depois só em debug (as tentativas continuam).
            if self.installs.warned {
                debug!(?errors, "observadores ainda não instalados");
            } else {
                warn!(
                    ?errors,
                    "observadores ainda não instalados (nova tentativa em 5 s)"
                );
                self.installs.warned = true;
            }
        }
    }

    /// Controle do jogador pela cadeia da engine, sem varrer o GObjects:
    /// `GameInstance.LocalPlayers[0]` → `PlayerController`.
    fn player_controller(&mut self) -> Option<ObjectPtr> {
        let instance = match self.game_instance.filter(|i| self.engine.is_live(*i)) {
            Some(i) => i,
            None => {
                let i = self
                    .engine
                    .first_instance(phoenix::phoenix_game_instance::FULL_NAME)?;
                self.game_instance = Some(i);
                i
            }
        };
        let players: RawArray =
            read_checked(instance + engine::game_instance::offsets::LOCAL_PLAYERS)?;
        if players.data == 0 || players.num < 1 {
            return None;
        }
        let player: usize = read_checked(players.data)?;
        read_checked(player + engine::player::offsets::PLAYER_CONTROLLER).filter(|p| *p != 0)
    }

    /// Personagem (ou montaria) que o jogador controla agora.
    fn controlled_pawn(&mut self) -> Option<ObjectPtr> {
        let controller = self.player_controller()?;
        read_checked(controller + engine::controller::offsets::PAWN).filter(|p| *p != 0)
    }

    /// Liga o desenho do HUD da engine. O jogo desenha a interface dele com widgets e deixa
    /// `bShowHUD` desligado; sem ele a engine nunca chama `ReceiveDrawHUD`.
    fn keep_hud_drawing(&mut self) {
        let Some(hud) = self
            .player_controller()
            .and_then(|c| read_checked::<usize>(c + engine::player_controller::offsets::MY_HUD))
            .filter(|h| *h != 0)
        else {
            return;
        };
        let flag = engine::hud::offsets::B_SHOW_HUD;
        let shown = read_checked::<u8>(hud + flag.offset).is_none_or(|b| b & flag.mask() != 0);
        if shown {
            return;
        }
        if let Err(e) = self.on_game_thread("show_hud", move |engine| {
            if engine.is_live(hud)
                && let Some(flags) = read_checked::<u8>(hud + flag.offset)
            {
                // SAFETY: game thread, AHUD vivo; o campo é um byte de bits sem invariantes.
                unsafe { write(hud + flag.offset, flags | flag.mask()) };
            }
            Ok(())
        }) {
            debug!("desenho do HUD não ligado: {e:#}");
        }
    }

    fn find_local_player(&mut self) -> Option<ObjectPtr> {
        let class = match self.player_class {
            Some(c) => c,
            None => {
                let c = self.engine.find_class(phoenix::biped_player::FULL_NAME)?;
                self.player_class = Some(c);
                c
            }
        };
        let is_player = |engine: &Engine, p: ObjectPtr| {
            // SAFETY: as leituras de `is_a` são conferidas; `class` veio do GObjects.
            engine.is_live(p) && unsafe { engine.is_a(p, class) }
        };
        let pawn = self
            .controlled_pawn()
            .filter(|p| is_player(&self.engine, *p))
            // Montado (vassoura, criatura) o controle pode estar em outro ator: vale o
            // personagem que já conhecemos.
            .or_else(|| self.local_player.filter(|p| is_player(&self.engine, *p)));
        if pawn != self.local_player {
            match pawn {
                Some(p) => info!(ptr = format_args!("0x{p:x}"), "personagem local encontrado"),
                None => info!("personagem local saiu do mundo (carregamento de mapa?)"),
            }
            self.local_player = pawn;
            entry::reset_cinematic_timer();
            // Personagem novo = mapa novo: a fase precisa ser conferida de novo.
            self.phase = WorldPhase::NotReady;
            self.last_probe = None;
            self.native_popup = None;
            self.last_popup_check = None;
            if self.installs.input {
                input::set_digit_capture(false);
            }
        }
        pawn
    }

    /// Telas (widgets) vivas da classe, fora os modelos embutidos em outros widgets.
    fn widgets(&self, class_short: &str) -> Vec<ObjectPtr> {
        self.engine
            .find_objects_by_class_short(class_short)
            .into_iter()
            .filter(|w| {
                // SAFETY: as leituras são conferidas.
                unsafe { self.engine.full_name(*w) }.is_some_and(|n| !n.contains("WidgetTree"))
            })
            .collect()
    }

    /// `true` se alguma tela da classe está à mostra.
    fn is_showing(&self, class_short: &str) -> Result<bool> {
        let widgets = self.widgets(class_short);
        if widgets.is_empty() {
            return Ok(false);
        }
        self.on_game_thread("is_showing", move |engine| {
            for widget in widgets.into_iter().filter(|w| engine.is_live(*w)) {
                let mut frame = engine.frame(&umg::user_widget::functions::IS_IN_VIEWPORT)?;
                // SAFETY: game thread; widget vivo.
                unsafe { engine.invoke(widget, &mut frame) };
                if frame.get_bool("ReturnValue")? {
                    return Ok(true);
                }
            }
            Ok(false)
        })
    }

    fn detect_phase(&mut self) -> WorldPhase {
        let Some(player) = self.find_local_player() else {
            return WorldPhase::NotReady;
        };
        if self.phase == WorldPhase::InWorld
            || self
                .last_probe
                .is_some_and(|t| t.elapsed() < PROBE_INTERVAL)
        {
            return self.phase;
        }
        self.last_probe = Some(Instant::now());
        let Some(world) = self.engine.world_name(player) else {
            return WorldPhase::NotReady;
        };
        if !world.eq_ignore_ascii_case(entry::FRONT_END_WORLD) {
            return match self.is_showing(entry::LOADING_WIDGET) {
                Ok(false) => WorldPhase::InWorld,
                // Tela de carregamento, ou game thread ocupada carregando.
                _ => WorldPhase::NotReady,
            };
        }
        if self.root_level.is_none_or(|r| !self.engine.is_live(r)) {
            self.root_level = self
                .engine
                .find_objects_by_class_short(entry::ROOT_LEVEL_CLASS)
                .into_iter()
                .next();
        }
        if self.root_level.is_none() {
            WorldPhase::NotReady
        } else if !self.widgets(entry::CREATOR_WIDGET).is_empty() {
            WorldPhase::Creator
        } else if !self.widgets(entry::TITLE_WIDGET).is_empty() {
            WorldPhase::Title
        } else {
            WorldPhase::FrontEnd
        }
    }

    /// Guarda os personagens locais do jogador antes de o jogo criar o desta sessão.
    fn remember_characters(&mut self) -> Result<()> {
        if self.known_characters.is_none() {
            let known = self.on_game_thread("local_characters", entry::local_characters_now)?;
            debug!(?known, "personagens locais do jogador");
            self.known_characters = Some(known);
        }
        Ok(())
    }

    /// Prüft gedrosselt (alle 350 ms) während `WorldPhase::InWorld`, ob eine Karten-Schnellreise (`M`)
    /// über `FastTravelManager.IsFastTravelling()` oder `LOADING_WIDGET` aktiv ist.
    /// Solange aktiv: `calls::mark_fast_travel()`; beim Übergang `true -> false`: alle gecachten
    /// UObject-Pointer in `puppets`, `spell_fx` und `world_doors` invalidieren.
    fn poll_in_world_fast_travel(&mut self) {
        if self.phase != WorldPhase::InWorld || !hooks::is_installed() {
            return;
        }
        let now = Instant::now();
        let should_probe = self
            .last_fast_travel_probe
            .is_none_or(|t| now.saturating_duration_since(t) >= FAST_TRAVEL_PROBE_INTERVAL);
        if should_probe {
            self.last_fast_travel_probe = Some(now);
            if self
                .last_loading_widget_scan
                .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_millis(1500))
            {
                self.last_loading_widget_scan = Some(now);
                self.cached_loading_widgets
                    .retain(|w| self.engine.is_live(*w));
                if self.cached_loading_widgets.is_empty() {
                    self.cached_loading_widgets = self.widgets(entry::LOADING_WIDGET);
                }
            }
            if !self
                .fast_travel_probe_pending
                .swap(true, Ordering::AcqRel)
            {
                let engine = Arc::clone(&self.engine);
                let widgets = self.cached_loading_widgets.clone();
                let active_flag = Arc::clone(&self.fast_travel_probe_active);
                let pending_flag = Arc::clone(&self.fast_travel_probe_pending);
                let (tx, rx) = mpsc::sync_channel(1);
                hooks::run_on_game_thread(move || {
                    let active = calls::query_in_game_fast_travel_now(&engine, &widgets);
                    active_flag.store(active, Ordering::Release);
                    pending_flag.store(false, Ordering::Release);
                    let _ = tx.send(active);
                });
                let _ = rx.recv_timeout(Duration::from_millis(40));
            }
        }

        let active = self.fast_travel_probe_active.load(Ordering::Acquire);
        if active {
            if !self.in_game_fast_travel {
                info!("In-World-Schnellreise / Ladebildschirm erkannt");
            }
            self.in_game_fast_travel = true;
            calls::mark_fast_travel();
        } else if self.in_game_fast_travel {
            self.in_game_fast_travel = false;
            info!("In-World-Schnellreise beendet — leere UObject-Pointer-Caches");
            self.puppets.on_fast_travel();
            self.spell_fx.clear();
            self.world_doors.clear();
        }
    }

    /// Im `StoryMode::FreeCoop` wird eine direkt nach Welteintritt (<= 20 s) anlaufende Cutscene
    /// abgebrochen (niemals im `StoryMode::VanillaStory`!). Unabhängig davon bleibt die Prüfung
    /// auf hängengebliebene Bewegungs-Sperren (`reset_move_input_lock_now`) über die gesamte
    /// Sitzung aktiv und löst nach jeder beendeten Cutscene sofort (sonst alle 2 s) klemmende Locks.
    fn release_from_cinematic(&mut self) {
        let Some(player) = self.local_player.filter(|p| self.engine.is_live(*p)) else {
            return;
        };
        let in_cinematic =
            read_checked::<u8>(player + phoenix::biped_player::offsets::IN_CINEMATIC)
                .is_some_and(|b| b != 0);

        if self.story_mode == arcantia_protocol::StoryMode::FreeCoop
            && in_cinematic
            && self
                .entered_world
                .is_some_and(|t| t.elapsed() <= FREE_COOP_CINEMATIC_RELEASE_WINDOW)
        {
            if let Err(e) = self.on_game_thread("leave_cinematic", move |engine| {
                entry::leave_cinematic_now(engine, player)
            }) {
                debug!("cutscene não encerrada: {e:#}");
            }
            return;
        }

        if self.was_in_cinematic && !in_cinematic {
            self.last_move_unlock_check = None;
        }

        if !in_cinematic
            && !calls::in_fast_travel_window()
            && !self.in_game_fast_travel
            && self.controlled_pawn() == Some(player)
            && self
                .last_move_unlock_check
                .is_none_or(|t| t.elapsed() >= MOVE_UNLOCK_CHECK_INTERVAL)
        {
            self.last_move_unlock_check = Some(Instant::now());
            if let Err(e) = self.on_game_thread("reset_move_input_lock", move |engine| {
                entry::reset_move_input_lock_now(engine, player)
            }) {
                debug!("Prüfung auf Move-Input-Sperre fehlgeschlagen: {e:#}");
            }
        }
    }

    /// `CharacterMovementComponent` do personagem local: (modo cru, velocidade).
    fn local_movement(&mut self, actor: ObjectPtr) -> (u8, Vec3) {
        let Some(cmc) =
            read_checked::<usize>(actor + engine::character::offsets::CHARACTER_MOVEMENT)
        else {
            return (0, Vec3::ZERO);
        };
        let velocity: FVector =
            read_checked(cmc + engine::movement_component::offsets::VELOCITY).unwrap_or_default();
        let mode =
            read_checked::<u8>(cmc + engine::character_movement_component::offsets::MOVEMENT_MODE)
                .unwrap_or(0);
        (mode, vec3(velocity))
    }

    fn travel_manager(&self) -> Option<ObjectPtr> {
        self.engine
            .first_instance(phoenix::fast_travel_manager::FULL_NAME)
    }

    /// Mundo multiplayer sem a população do modo história (ver `population`): desliga os bichos
    /// do ambiente, esconde guardas, aldeões e companhia, e deixa os vendedores atravessáveis.
    fn clean_world(&mut self) {
        // Im Host-NPC-Sync-Modus bzw. auf dem Story-Gruppenleiter bleiben die normalen
        // Hogwarts-/Hogsmeade-NPCs komplett lebendig & unangetastet.
        if self.population.keeps_full_world() {
            return;
        }
        if !self.population.systems_off {
            match self.on_game_thread("population_off", population::systems_off_now) {
                Ok(()) => {
                    self.population.systems_off = true;
                    info!("bichos do ambiente e figurantes sentados do modo história desligados");
                }
                Err(e) => debug!("bichos do ambiente ainda ligados: {e:#}"),
            }
        }
        let player = self.local_player;
        let pawn = self.controlled_pawn();
        let puppets = &self.puppets;
        let engine = &self.engine;
        let pending = self.population.take_pending(|actor| {
            Some(actor) == player
                || Some(actor) == pawn
                || puppets.owns(actor)
                || map::is_ours_or_attached(engine, actor)
        });
        if !pending.is_empty() {
            match self.on_game_thread("native_population", move |engine| {
                population::apply_now(engine, &pending)
            }) {
                Ok(applied) => {
                    let count = |action| applied.iter().filter(|a| a.2 == action).count();
                    debug!(
                        escondidos = count(super::NativeAction::Hide),
                        atravessaveis = count(super::NativeAction::Passable),
                        fora_de_cena = count(super::NativeAction::Clear),
                        devolvidos = count(super::NativeAction::Keep),
                        "população e barreiras do modo história tratadas"
                    );
                    self.population.mark_done(&applied);
                }
                Err(e) => debug!("personagens do modo história não tratados: {e:#}"),
            }
        }
        self.population.start_scan(&self.engine);
    }

    fn puppet_key(actor: Actor) -> PuppetKey {
        match actor {
            Actor::Player(id) => PuppetKey::Player(id),
            Actor::Entity(id) => PuppetKey::Entity(id),
        }
    }
}

/// Põe o jogador em `position`: perto, direto; longe, pelo teleporte do jogo (que espera o
/// chão carregar).
fn place_now(
    engine: &Engine,
    travel: Option<ObjectPtr>,
    actor: ObjectPtr,
    position: Vec3,
    yaw: f32,
) -> Result<()> {
    if !engine.is_live(actor) {
        bail!("o personagem local saiu do mundo");
    }
    let far = actor_position(actor).is_none_or(|p| p.distance(position) > NEARBY);
    match travel.filter(|t| far && engine.is_live(*t)) {
        Some(manager) => calls::travel_now(engine, manager, actor, position, yaw)?,
        None => {
            calls::set_pose_now(engine, actor, position, yaw, true)?;
        }
    }
    info!(?position, far, "posição do servidor aplicada");
    Ok(())
}

fn health_fraction(v: Vitals) -> f32 {
    if v.is_dead() || v.max_health <= 0.0 {
        0.0
    } else {
        (v.health / v.max_health).clamp(0.0, 1.0)
    }
}

/// Posição do ator (a do `RootComponent`).
fn actor_position(actor: ObjectPtr) -> Option<Vec3> {
    let root: usize = read_checked(actor + engine::actor::offsets::ROOT_COMPONENT)?;
    read_checked(root + engine::scene_component::offsets::RELATIVE_LOCATION).map(vec3)
}

fn vec3(v: FVector) -> Vec3 {
    Vec3::new(v.x, v.y, v.z)
}

fn rot3(r: FRotator) -> Rot3 {
    Rot3::new(r.pitch, r.yaw, r.roll)
}

impl GameBridge for UeBridge {
    fn world_phase(&mut self) -> WorldPhase {
        self.ensure_installs();
        let phase = self.detect_phase();
        if phase != self.phase {
            info!(?phase, "fase do jogo mudou");
            self.phase = phase;
            if phase == WorldPhase::InWorld {
                self.spell_fx.warm(&self.engine);
            }
        }
        if phase == WorldPhase::InWorld {
            self.poll_in_world_fast_travel();
            self.release_from_cinematic();
            self.clean_world();
        }
        phase
    }

    fn start_world(&mut self) -> Result<()> {
        use std::io::Read as _;

        self.remember_characters()?;
        let instance = self.game_instance.context("PhoenixGameInstance ausente")?;
        let root_level = self.root_level.context("mapa de abertura ausente")?;
        let title_seen = self.phase != WorldPhase::FrontEnd || self.created;
        let created = self.created;
        let raw_game_db = self.pending_game_state.take().and_then(|compressed| {
            const MAX_UNCOMPRESSED: u64 = 16 * 1024 * 1024;
            let mut decoder = flate2::read::ZlibDecoder::new(compressed.as_slice()).take(MAX_UNCOMPRESSED);
            let mut raw = Vec::new();
            match decoder.read_to_end(&mut raw) {
                Ok(_) if !raw.is_empty() => Some(raw),
                Ok(_) => None,
                Err(e) => {
                    warn!("Entpacken des Server-Vollspielstands fehlgeschlagen: {e:#}");
                    None
                }
            }
        });
        let pending_gender = self.pending_gender;
        self.on_game_thread("start_world", move |engine| {
            entry::start_world_now(
                engine,
                instance,
                root_level,
                title_seen,
                created,
                raw_game_db,
                pending_gender,
            )
        })
    }

    fn open_creator(&mut self) -> Result<()> {
        self.remember_characters()?;
        entry::watch_creator(&self.engine)?;
        let root_level = self.root_level.context("mapa de abertura ausente")?;
        let _ = entry::take_creator_finished();
        self.on_game_thread("open_creator", move |engine| {
            entry::open_creator_now(engine, root_level)
        })
    }

    fn creator_finished(&mut self) -> bool {
        let finished = entry::take_creator_finished();
        self.created |= finished;
        finished
    }

    fn apply_character(&mut self, character: &Character) -> Result<()> {
        let actor = self
            .find_local_player()
            .context("personagem local não está no mundo")?;
        let gender =
            game_gender(character.appearance.gender).context("personagem sem tipo de corpo")?;
        let house = if self.config.apply_house {
            game_house_id(character.appearance.house)
        } else {
            None
        };
        let look = character.look.clone().map(|look| LookSpec {
            gender,
            look,
            outfit: None,
        });
        let spawn = character.spawn;
        let ui_manager = self.engine.first_instance(phoenix::ui_manager::FULL_NAME);
        let name = character.name.clone();
        let travel = self.travel_manager();
        let known = self.known_characters.clone();
        self.created = false;
        self.entered_world = Some(Instant::now());
        self.on_game_thread("apply_character", move |engine| {
            if let Some(ui) = ui_manager
                && let Err(e) = entry::set_name_now(engine, ui, &name)
            {
                warn!("nome do personagem não aplicado: {e:#}");
            }
            if let (Some(ui), Some(house)) = (ui_manager, house) {
                let ok = entry::set_house_now(engine, ui, house)?;
                debug!(ok, house, "casa do servidor aplicada");
            }
            entry::set_gender_and_voice_now(engine, ui_manager, gender);
            if let Some(look) = &look {
                calls::apply_look_now(engine, actor, look)?;
                info!("visual do servidor aplicado");
            }
            if let Some(spawn) = spawn {
                place_now(engine, travel, actor, spawn.position, spawn.yaw)?;
            }
            if let Some(known) = &known
                && let Err(e) = entry::forget_session_character_now(engine, known)
            {
                warn!("personagem temporário continua na lista local do jogo: {e:#}");
            }
            Ok(())
        })
    }

    fn capture_look(&mut self) -> Option<CreatedCharacter> {
        let actor = self.find_local_player()?;
        match self.on_game_thread("capture_look", move |engine| {
            calls::capture_look_now(engine, actor)
        }) {
            Ok(look) => look,
            Err(e) => {
                warn!("não foi possível ler o visual: {e:#}");
                None
            }
        }
    }

    fn local_state(&mut self) -> Option<PlayerState> {
        use arcantia_protocol::state_flags;

        // No mapa de abertura também existe um personagem; a posição dele não é do mundo.
        if self.phase != WorldPhase::InWorld {
            return None;
        }
        self.poll_in_world_fast_travel();
        let actor = self.find_local_player()?;
        let pawn = self.controlled_pawn().filter(|p| self.engine.is_live(*p));

        let in_cinematic = read_checked::<u8>(actor + phoenix::biped_player::offsets::IN_CINEMATIC)
            .is_some_and(|b| b != 0);
        self.puppets.set_cinematic_hidden(in_cinematic);
        if self.was_in_cinematic && !in_cinematic {
            // Cutscene gerade beendet: Bewegungssperre beim nächsten Tick sofort prüfen & freigeben!
            self.last_move_unlock_check = None;
        }
        self.was_in_cinematic = in_cinematic;

        // Wenn der Spieler auf einem echten Besen (`AFlyingBroom`) oder echten Kreaturen-Reittier
        // (`Thestral`/`Graphorn`/`Hippogriff`) sitzt, steuert der PlayerController das Reittier/den
        // Besen. Alle anderen temporären UI-/Minispiel-Pawns (Field-Guide-/Zaubermenü-3D-Bühne auf
        // `z = -58277`, Karte, Schlösserknacken, Teleskop) fallen normal auf `actor` (`ABiped_Player`
        // in der echten Spielwelt) durch!
        if let Some(mount) = pawn.filter(|p| *p != actor) {
            let is_broom = calls::is_flying_broom(&self.engine, mount);
            let creature_mount = if is_broom {
                None
            } else {
                calls::detect_creature_mount_flag(&self.engine, mount)
            };
            if is_broom || creature_mount.is_some() {
                let now = Instant::now();
                let position = actor_position(mount).or_else(|| actor_position(actor))?;
                let root: usize = read_checked(mount + engine::actor::offsets::ROOT_COMPONENT)?;
                let rotation: FRotator =
                    read_checked(root + engine::scene_component::offsets::RELATIVE_ROTATION)?;
                let velocity = self.mount_velocity.update(now, position);
                let (movement, mut flags) = if is_broom {
                    (
                        arcantia_protocol::MovementMode::Fly,
                        state_flags::FLYING | state_flags::ON_MOUNT,
                    )
                } else {
                    let mount_flag = creature_mount.unwrap_or(0);
                    let (mount_mode, _) = self.local_movement(mount);
                    let mount_flying = EMovementMode(mount_mode) == EMovementMode::MOVE_Flying
                        || velocity.z.abs() > 140.0;
                    let mut f = state_flags::ON_MOUNT | mount_flag;
                    let mv = if mount_flying {
                        f |= state_flags::FLYING;
                        arcantia_protocol::MovementMode::Fly
                    } else {
                        arcantia_protocol::MovementMode::Mounted
                    };
                    (mv, f)
                };
                if in_cinematic {
                    flags |= state_flags::IN_CINEMATIC;
                }
                return Some(PlayerState {
                    seq: 0,
                    position,
                    rotation: rot3(rotation),
                    velocity,
                    movement,
                    flags,
                });
            }
        }

        let now = Instant::now();
        let position = actor_position(actor)?;
        let root: usize = read_checked(actor + engine::actor::offsets::ROOT_COMPONENT)?;
        let rotation: FRotator =
            read_checked(root + engine::scene_component::offsets::RELATIVE_ROTATION)?;
        let (mode, velocity) = self.local_movement(actor);

        // Ausweich-Rollen (`SetDodgeDirection`) und `ShadowBlink`-Dashes einsammeln.
        for dodge in events::drain_dodges() {
            if dodge.actor == actor {
                self.local_dodge_until = Some(now + Duration::from_millis(560));
                let horiz = velocity.x.hypot(velocity.y);
                let dash_yaw = if horiz > 20.0 {
                    velocity.y.atan2(velocity.x).to_degrees()
                } else {
                    rotation.yaw
                };
                let rad = dash_yaw.to_radians();
                let dash_end = Vec3::new(
                    position.x + rad.cos() * 420.0,
                    position.y + rad.sin() * 420.0,
                    position.z,
                );
                let spell_name = if dodge.shadow_blink {
                    "ShadowBlink"
                } else {
                    "DodgeRoll"
                };
                if self.synthetic_casts.len() < 16 {
                    self.synthetic_casts.push(LocalCast {
                        game_spell: spell_name.into(),
                        target: crate::sync::spells::CastTarget::Point(dash_end),
                        aim: Some(rot3(rotation)),
                    });
                }
            }
        }

        // Welt-Türen & `Alohomora`-Schlösser in unmittelbarer Nähe auf lokale Änderungen prüfen.
        let door_events = self.world_doors.poll_local_changes(position, now);
        for ev in door_events {
            if self.synthetic_casts.len() < 24 {
                self.synthetic_casts.push(ev);
            }
        }

        let raw_movement = classify_movement_with(EMovementMode(mode), velocity, &self.thresholds);
        // WICHTIGER FIX (Live-Log 16:55): Zu Fuß setzt Hogwarts Legacy beim Ausweichen/Klettern
        // kurz `EMovementMode::MOVE_Flying (5)`. Ohne echten Besen (`pawn == actor`) darf das
        // NIEMALS als `MovementMode::Fly` oder `state_flags::FLYING` gesendet werden!
        let movement = if raw_movement == arcantia_protocol::MovementMode::Fly {
            let speed = velocity.x.hypot(velocity.y);
            if velocity.z.abs() > 140.0 {
                arcantia_protocol::MovementMode::Jump
            } else if speed >= self.thresholds.sprint {
                arcantia_protocol::MovementMode::Sprint
            } else if speed >= self.thresholds.jog {
                arcantia_protocol::MovementMode::Jog
            } else if speed >= self.thresholds.idle {
                arcantia_protocol::MovementMode::Walk
            } else {
                arcantia_protocol::MovementMode::Idle
            }
        } else {
            raw_movement
        };

        let mut flags = 0u16;
        if movement == arcantia_protocol::MovementMode::Swim {
            flags |= state_flags::SWIMMING;
        }
        let crouch_bf = engine::character::offsets::B_IS_CROUCHED;
        if read_checked::<u8>(actor + crouch_bf.offset)
            .is_some_and(|b| (b & crouch_bf.mask()) != 0)
        {
            flags |= state_flags::CROUCHING;
        }
        if read_checked::<u8>(actor + phoenix::biped_player::offsets::IN_STEALTH_MODE)
            .is_some_and(|b| b != 0)
        {
            flags |= state_flags::STEALTH | state_flags::CROUCHING;
        }
        if self.local_dodge_until.is_some_and(|until| now < until) {
            flags |= state_flags::DODGING;
        } else {
            self.local_dodge_until = None;
        }
        if in_cinematic {
            flags |= state_flags::IN_CINEMATIC;
        }
        Some(PlayerState {
            seq: 0,
            position,
            rotation: rot3(rotation),
            velocity,
            movement,
            flags,
        })
    }

    fn on_player_joined(&mut self, info: &PlayerInfo) {
        info!(
            player_id = info.player_id,
            nickname = %info.nickname,
            gender = ?info.appearance.gender,
            house = ?info.appearance.house,
            presets = info.look.as_ref().map_or(0, |l| l.presets.len()),
            "boneco de jogador desejado"
        );
        self.puppets.player_joined(info);
    }

    fn on_player_left(&mut self, player_id: PlayerId) {
        self.puppets.player_left(player_id);
    }

    fn read_local_outfit(&mut self) -> Option<arcantia_protocol::CharacterOutfit> {
        if self.phase != WorldPhase::InWorld || calls::in_fast_travel_window() {
            return None;
        }
        let actor = self.find_local_player()?;
        match self.on_game_thread("read_outfit", move |engine| {
            calls::read_outfit_now(engine, actor)
        }) {
            Ok(outfit) => outfit,
            Err(e) => {
                debug!("read_local_outfit fehlgeschlagen: {e:#}");
                None
            }
        }
    }

    fn apply_local_outfit(
        &mut self,
        outfit: &arcantia_protocol::CharacterOutfit,
    ) -> Result<bool> {
        if self.phase != WorldPhase::InWorld || calls::in_fast_travel_window() {
            return Ok(false);
        }
        let Some(actor) = self.find_local_player() else {
            return Ok(false);
        };
        let outfit = outfit.clone();
        self.on_game_thread("apply_local_outfit", move |engine| {
            calls::apply_local_outfit_now(engine, actor, &outfit)
        })
    }

    fn on_player_outfit(
        &mut self,
        player_id: PlayerId,
        outfit: &arcantia_protocol::CharacterOutfit,
    ) {
        self.puppets.player_outfit(player_id, outfit.clone());
    }

    fn set_pending_game_state(&mut self, compressed: Option<Vec<u8>>) {
        self.pending_game_state = compressed;
    }

    fn set_pending_gender(&mut self, gender: Option<u8>) {
        self.pending_gender = gender;
    }

    fn set_story_mode(&mut self, mode: arcantia_protocol::StoryMode, is_leader: bool) {
        let vanilla = mode.is_vanilla();
        let effective_leader = vanilla && is_leader;
        let prev_effective_leader = self.is_story_leader;
        self.story_mode = mode;
        self.is_story_leader = effective_leader;
        if !self.story_role_initialized {
            self.story_role_initialized = true;
        } else if !prev_effective_leader && effective_leader {
            self.force_level_report_on_leader_switch = true;
            self.last_reported_level = None;
            self.last_level_poll = None;
        }
        self.population.set_story_mode(vanilla, is_leader);
        let dropped = self.host_npcs.set_story_leader(vanilla, is_leader);
        if !dropped.is_empty() {
            self.pending_host_despawn.extend(dropped);
        }
        if let Ok(mut m) = self.missions.lock() {
            m.set_mode(mode, is_leader);
        }
        hermes::set_enabled(vanilla);
        scenerig::set_enabled(vanilla);
        if !vanilla {
            self.pending_hermes.clear();
            self.pending_scenerigs.clear();
            self.pending_level_arrival = None;
        }
        if !effective_leader {
            self.pending_host_damage.clear();
            self.last_reported_level = None;
            self.force_level_report_on_leader_switch = false;
        }
        info!(
            ?mode,
            is_leader,
            keeps_full_world = self.population.keeps_full_world(),
            "Koop-Story-Modus in UE-Bridge aktualisiert"
        );
    }

    fn poll_story_delta(&mut self) -> Option<arcantia_protocol::StoryDelta> {
        if self.phase != WorldPhase::InWorld || calls::in_fast_travel_window() {
            return None;
        }
        let now = Instant::now();
        {
            let Ok(mut m) = self.missions.lock() else {
                return None;
            };
            if !m.ready_for_poll(self.entered_world, now) {
                return None;
            }
            m.mark_polled(now);
        }
        let actor = self.find_local_player()?;
        let missions = Arc::clone(&self.missions);
        match self.on_game_thread("poll_story_missions", move |engine| {
            let Ok(mut m) = missions.lock() else {
                return Ok(None);
            };
            m.poll_leader_now(engine, actor)
        }) {
            Ok(delta) => delta,
            Err(e) => {
                debug!("poll_story_delta fehlgeschlagen: {e:#}");
                None
            }
        }
    }

    fn apply_story_delta(&mut self, delta: arcantia_protocol::StoryDelta) {
        if let Ok(mut m) = self.missions.lock() {
            m.enqueue_delta(delta);
        }
    }

    fn apply_host_npc_damage(&mut self, entity: EntityId, amount: f32, _spell_effect: &str) {
        if amount.is_finite() && amount > 0.0 && self.pending_host_damage.len() < 64 {
            self.pending_host_damage.push((entity, amount));
        }
    }

    fn poll_hermes_events(&mut self) -> Vec<arcantia_protocol::HermesEvent> {
        if self.phase != WorldPhase::InWorld || calls::in_fast_travel_window() {
            return Vec::new();
        }
        hermes::drain_events(&self.engine)
    }

    fn trigger_hermes_event(&mut self, event: arcantia_protocol::HermesEvent) {
        if self.pending_hermes.len() < 64 {
            self.pending_hermes.push(event);
        }
    }

    fn poll_scenerig_events(&mut self) -> Vec<arcantia_protocol::SceneRigEvent> {
        if self.phase != WorldPhase::InWorld || calls::in_fast_travel_window() {
            return Vec::new();
        }
        scenerig::drain_events(&self.engine, self.local_player)
    }

    fn trigger_scenerig_event(&mut self, event: arcantia_protocol::SceneRigEvent) {
        if self.pending_scenerigs.len() < 32 {
            self.pending_scenerigs.push(event);
        }
    }

    fn poll_level_change(&mut self) -> Option<(String, Vec3, f32)> {
        if self.phase != WorldPhase::InWorld
            || self.was_in_cinematic
            || calls::in_fast_travel_window()
            || self.in_game_fast_travel
        {
            return None;
        }
        let now = Instant::now();
        if self
            .last_level_poll
            .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(2))
        {
            return None;
        }
        let actor = self.find_local_player()?;
        let pos = actor_position(actor)?;
        if !pos.is_finite() || pos.distance(Vec3::ZERO) < 500.0 {
            return None;
        }
        self.last_level_poll = Some(now);
        let root: usize = read_checked(actor + engine::actor::offsets::ROOT_COMPONENT)?;
        let rot: FRotator =
            read_checked(root + engine::scene_component::offsets::RELATIVE_ROTATION)?;
        let level_name = self
            .on_game_thread("poll_level_name", move |engine| {
                Ok(calls::current_level_name_now(engine, actor))
            })
            .ok()
            .flatten()?;
        let force_report = std::mem::take(&mut self.force_level_report_on_leader_switch);
        if !force_report
            && self
                .last_reported_level
                .as_deref()
                .is_some_and(|prev| prev.eq_ignore_ascii_case(&level_name))
        {
            return None;
        }
        let first_report = self.last_reported_level.is_none();
        self.last_reported_level = Some(level_name.clone());
        // Beim allerersten Auslesen auf `"Overland"` keinen unnötigen Wechsel melden
        // (außer wenn `is_leader` von `false` auf `true` gewechselt ist, damit
        // `story.current_level` auf dem Server sofort synchronisiert wird).
        if !force_report && first_report && level_name.eq_ignore_ascii_case("Overland") {
            return None;
        }
        Some((level_name, pos, rot.yaw))
    }

    fn change_story_level(&mut self, level_name: &str, position: Vec3, yaw: f32) {
        let Some(actor) = self.find_local_player() else {
            self.pending_level_arrival = Some((level_name.to_owned(), position, yaw));
            return;
        };
        let cur = self
            .on_game_thread("check_current_level", move |engine| {
                Ok(calls::current_level_name_now(engine, actor))
            })
            .ok()
            .flatten();
        if cur
            .as_deref()
            .is_some_and(|c| c.eq_ignore_ascii_case(level_name))
        {
            let _ = self.teleport_local(position, yaw);
            return;
        }
        let instance = self
            .game_instance
            .filter(|i| self.engine.is_live(*i))
            .or_else(|| {
                self.engine
                    .first_instance(phoenix::phoenix_game_instance::FULL_NAME)
            });
        if let Some(gi) = instance {
            self.game_instance = Some(gi);
            let target_lvl = level_name.to_owned();
            self.pending_level_arrival = Some((target_lvl.clone(), position, yaw));
            let _ = self.on_game_thread("open_story_level", move |engine| {
                calls::open_story_level_now(engine, gi, actor, &target_lvl)
            });
        } else {
            let _ = self.teleport_local(position, yaw);
        }
    }

    fn reset_reconnect_caches(&mut self) {
        let _ = self.host_npcs.reset();
        self.pending_host_despawn.clear();
        if let Ok(mut m) = self.missions.lock() {
            m.reset_leader_export_cache();
        }
        self.last_reported_level = None;
        self.last_level_poll = None;
        if self.is_story_leader {
            self.force_level_report_on_leader_switch = true;
        }
    }

    fn capture_game_state(&mut self) -> Option<Vec<u8>> {
        use std::io::Write as _;

        if self.phase != WorldPhase::InWorld || calls::in_fast_travel_window() {
            return None;
        }
        let actor = self.find_local_player()?;
        let raw = match self.on_game_thread("export_game_db", move |engine| {
            entry::export_game_db_raw_now(engine, actor)
        }) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => return None,
            Err(e) => {
                debug!("capture_game_state (GameDBSave) fehlgeschlagen: {e:#}");
                return None;
            }
        };
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        if let Err(e) = encoder.write_all(&raw) {
            warn!("Komprimierung des Spielstands fehlgeschlagen: {e:#}");
            return None;
        }
        let compressed = match encoder.finish() {
            Ok(bytes) => bytes,
            Err(e) => {
                warn!("Abschluss der Spielstand-Komprimierung fehlgeschlagen: {e:#}");
                return None;
            }
        };
        if compressed.is_empty() || compressed.len() > arcantia_protocol::GAME_STATE_MAX_BYTES {
            warn!(
                raw = raw.len(),
                compressed = compressed.len(),
                "Spielstand-Snapshot überschreitet das Größenlimit"
            );
            return None;
        }
        debug!(
            raw_bytes = raw.len(),
            compressed_bytes = compressed.len(),
            "Spielstand-Snapshot aus Spiel-RAM erstellt"
        );
        Some(compressed)
    }

    fn apply_remote(&mut self, player_id: PlayerId, state: &PlayerState) {
        self.puppets.apply_player(player_id, state, Instant::now());
    }

    fn show_message(&mut self, text: &str) {
        // O texto na tela vem do modelo do HUD (`render_hud`); aqui só o log.
        info!("[mensagem] {text}");
    }

    fn end_tick(&mut self) {
        self.puppets.drain_feedback(Instant::now());
        let context = self.local_player.filter(|p| self.engine.is_live(*p));
        self.puppets.flush(context);
        self.map.flush(context);
        if self.phase == WorldPhase::InWorld
            && !calls::in_fast_travel_window()
            && let Some(actor) = context
        {
            let batches = self
                .missions
                .lock()
                .ok()
                .map(|mut m| m.drain_pending_for_apply(self.entered_world, Instant::now()))
                .unwrap_or_default();
            if !batches.is_empty() {
                let missions_arc = Arc::clone(&self.missions);
                let missions_for_gt = Arc::clone(&self.missions);
                let clone_for_retry = batches.clone();
                let applied = self
                    .on_game_thread("apply_story_missions", move |engine| {
                        let Ok(mut m) = missions_for_gt.lock() else {
                            return Ok(false);
                        };
                        m.apply_story_deltas_now(engine, actor, &batches)
                    })
                    .unwrap_or(false);
                if !applied
                    && let Ok(mut m) = missions_arc.lock()
                {
                    for d in clone_for_retry {
                        m.enqueue_delta(d);
                    }
                }
            }

            if !self.pending_host_damage.is_empty() {
                let dmg_ops: Vec<(EntityId, ObjectPtr, (u32, u32), f32)> = self
                    .pending_host_damage
                    .drain(..)
                    .filter_map(|(ent, amt)| {
                        let (ptr, fname) = self.host_npcs.actor_for_id(ent)?;
                        Some((ent, ptr, fname, amt))
                    })
                    .collect();
                if !dmg_ops.is_empty()
                    && let Ok(updated) = self.on_game_thread("apply_host_npc_damage", move |engine| {
                        let mut out = Vec::with_capacity(dmg_ops.len());
                        for (ent, ptr, fname, amt) in dmg_ops {
                            if let Ok(Some(vitals)) =
                                calls::apply_host_npc_damage_now(engine, ptr, fname, amt)
                            {
                                out.push((ent, vitals));
                            }
                        }
                        Ok(out)
                    })
                {
                    for (ent, vitals) in updated {
                        self.host_npcs.push_immediate_vitals(ent, vitals);
                    }
                }
            }

            if !self.pending_hermes.is_empty() {
                let hermes_batch = std::mem::take(&mut self.pending_hermes);
                let prepared = hermes::prepare_remote_events(&self.engine, actor, hermes_batch);
                if !prepared.is_empty() {
                    let _ = self.on_game_thread("trigger_hermes_events", move |engine| {
                        hermes::trigger_prepared_events_now(engine, actor, &prepared);
                        Ok(())
                    });
                }
            }

            if !self.pending_scenerigs.is_empty() {
                let sr_batch = std::mem::take(&mut self.pending_scenerigs);
                let prepared = scenerig::prepare_remote_events(&self.engine, actor, &sr_batch);
                if !prepared.is_empty() {
                    let _ = self.on_game_thread("trigger_scenerig_events", move |engine| {
                        scenerig::trigger_prepared_events_now(engine, actor, &prepared);
                        Ok(())
                    });
                }
            }

            if self
                .entered_world
                .is_some_and(|t| t.elapsed() >= Duration::from_millis(1500))
                && let Some((wanted_lvl, dest_pos, dest_yaw)) = self.pending_level_arrival.clone()
            {
                let cur = self
                    .on_game_thread("verify_arrival_level", move |engine| {
                        Ok(calls::current_level_name_now(engine, actor))
                    })
                    .ok()
                    .flatten();
                if cur
                    .as_deref()
                    .is_some_and(|c| c.eq_ignore_ascii_case(&wanted_lvl))
                {
                    self.pending_level_arrival = None;
                    let _ = self.teleport_local(dest_pos, dest_yaw);
                }
            }
        }
    }

    fn on_world_unloaded(&mut self) {
        self.local_player = None;
        self.root_level = None;
        self.in_game_fast_travel = false;
        self.last_fast_travel_probe = None;
        self.last_loading_widget_scan = None;
        self.cached_loading_widgets.clear();
        self.fast_travel_probe_active
            .store(false, Ordering::Release);
        entry::reset_cinematic_timer();
        if self.installs.input {
            input::set_capture(false);
            input::set_digit_capture(false);
        }
        self.puppets.world_unloaded();
        self.population.world_unloaded();
        self.pending_host_despawn.extend(self.host_npcs.reset());
        self.map.world_unloaded();
        self.spell_fx.clear();
        self.world_doors.clear();
        if let Ok(mut m) = self.missions.lock() {
            m.on_world_unloaded();
        }
        hermes::clear();
        scenerig::clear();
        self.pending_hermes.clear();
        self.pending_scenerigs.clear();
        self.pending_host_damage.clear();
        self.was_in_cinematic = false;
        self.synthetic_casts.clear();
        self.local_dodge_until = None;
        self.weather_presets = None;
        self.time_frozen = None;
        // Descarta feitiços capturados no mapa anterior.
        let _ = events::drain_casts();
        let _ = events::drain_dodges();
    }

    fn clear_remotes(&mut self) {
        let context = self.local_player.filter(|p| self.engine.is_live(*p));
        self.puppets.clear(context);
        self.map.clear(context);
        let _ = self.host_npcs.reset();
        self.pending_host_despawn.clear();
    }

    fn on_entity_spawned(&mut self, info: &EntityInfo) {
        self.puppets.entity_spawned(info);
    }

    fn on_entity_despawned(&mut self, entity: EntityId) {
        self.puppets.entity_despawned(entity);
    }

    fn apply_entity(&mut self, entity: EntityId, state: &EntityState) {
        self.puppets.apply_entity(entity, state, Instant::now());
    }

    fn teleport_local(&mut self, position: Vec3, yaw: f32) -> Result<()> {
        let actor = self
            .find_local_player()
            .context("personagem local não está no mundo")?;
        let travel = self.travel_manager();
        let controller = self.player_controller();
        let res = self.on_game_thread("teleport_local", move |engine| {
            place_now(engine, travel, actor, position, yaw)?;
            // A câmera olha para onde o servidor mandou (o yaw do ator sozinho não vira a
            // câmera: ela segue a rotação do controle).
            if let Some(controller) = controller.filter(|c| engine.is_live(*c))
                && let Err(e) = calls::set_control_yaw_now(engine, controller, yaw)
            {
                debug!("rotação do controle após o teleporte: {e:#}");
            }
            Ok(())
        });
        if res.is_ok() {
            // Nach Fast-Travel / Sublevel-Streaming alle gecachten UObject-Pointer (Clips,
            // Klassen, FX) leeren, damit keine durch GC recycelten Pointer übergeben werden.
            self.puppets.on_fast_travel();
            self.spell_fx.clear();
        }
        res
    }

    fn poll_local_casts(&mut self) -> Vec<LocalCast> {
        let mut out = std::mem::take(&mut self.synthetic_casts);
        let raw = events::drain_casts();
        if raw.is_empty() {
            return out;
        }
        let local = self.local_player;
        let mine: Vec<_> = raw
            .into_iter()
            .filter(|r| Some(r.caster) == local)
            .collect();
        if mine.is_empty() {
            return out;
        }
        let mut distinct_classes = Vec::with_capacity(mine.len());
        for r in &mine {
            if !distinct_classes.contains(&r.tool_class) {
                distinct_classes.push(r.tool_class);
            }
        }
        // Beim Welteintritt / `LoadAllSlottedSpells` aktiviert `WandTool` alle ausgerüsteten
        // `SpellTool`s in derselben Mikrosekunde (typisch 8–10 verschiedene Klassen in 1 Tick).
        // Ein echter Spieler kann niemals >= 4 verschiedene Zauber im selben 33ms-Tick auslösen.
        if distinct_classes.len() >= 4 {
            debug!(
                count = mine.len(),
                distinct = distinct_classes.len(),
                "WandTool-Equip-Burst beim Loadout ignoriert"
            );
            return out;
        }
        let aim = self
            .player_controller()
            .and_then(|c| {
                read_checked::<FRotator>(c + engine::controller::offsets::CONTROL_ROTATION)
            })
            .map(rot3);
        let tools: Vec<_> = mine.iter().map(|r| r.tool).collect();
        let local_actor = local.unwrap_or(0);
        let caster_start = local
            .and_then(actor_position)
            .map(|p| Vec3::new(p.x, p.y, p.z + 55.0));
        let targets_and_hit = self
            .on_game_thread("cast_targets", move |engine| {
                let targets = tools
                    .into_iter()
                    .map(|tool| calls::active_target_now(engine, tool))
                    .collect::<Result<Vec<_>>>()?;
                let aim_hit = match (caster_start, aim) {
                    (Some(start), Some(rot)) if local_actor != 0 && engine.is_live(local_actor) => {
                        calls::aim_hit_point_now(
                            engine,
                            local_actor,
                            start,
                            rot.pitch,
                            rot.yaw,
                            5500.0,
                        )
                    }
                    _ => None,
                };
                Ok((targets, aim_hit))
            })
            .unwrap_or_else(|e| {
                debug!("alvo do feitiço indisponível: {e:#}");
                (vec![0; mine.len()], None)
            });
        let (targets, aim_hit) = targets_and_hit;
        let puppets = &self.puppets;
        out.extend(mine.iter().zip(targets).filter_map(|(r, target)| {
            spells::local_cast(&self.engine, r, target, aim_hit, aim, |a| puppets.key_of(a))
        }));
        out
    }

    fn game_locks(&mut self) -> Vec<GameLock> {
        let locks = locks::read_locks(&self.engine);
        if !self.locks_logged {
            self.locks_logged = true;
            match &locks {
                Some(l) => info!(
                    travas = l.len(),
                    fechadas = l.iter().filter(|l| l.locked).count(),
                    "lista de travas do jogo lida"
                ),
                None => warn!(
                    "lista de travas do jogo não lida (layout mudou?): só os nomes exatos do \
                     servidor serão liberados"
                ),
            }
        }
        locks.unwrap_or_default()
    }

    fn apply_loadout(&mut self, loadout: &Loadout) -> Result<()> {
        if calls::in_fast_travel_window() {
            bail!("FastTravel aktiv — Zauber-Loadout zurückgestellt");
        }
        let player = self
            .find_local_player()
            .context("personagem local não está no mundo")?;
        let ui_manager = self
            .engine
            .first_instance(phoenix::ui_manager::FULL_NAME)
            .filter(|ptr| self.engine.is_live(*ptr))
            .context("UIManager ainda não está disponível")?;
        let loadout = loadout.clone();
        self.on_game_thread("apply_loadout", move |engine| {
            calls::apply_loadout_now(engine, player, ui_manager, &loadout)
        })
    }

    fn read_spell_slots(&mut self) -> Option<Vec<SpellSlot>> {
        if calls::in_fast_travel_window() {
            return None;
        }
        self.find_local_player()?;
        match self.on_game_thread("read_spell_slots", calls::read_spell_slots_now) {
            Ok(slots) => Some(slots),
            Err(e) => {
                debug!("read_spell_slots fehlgeschlagen: {e:#}");
                None
            }
        }
    }

    fn open_pause_menu(&mut self) {
        let Some(player) = self.local_player.filter(|ptr| self.engine.is_live(*ptr)) else {
            return;
        };
        let Some(ui_manager) = self
            .engine
            .first_instance(phoenix::ui_manager::FULL_NAME)
            .filter(|ptr| self.engine.is_live(*ptr))
        else {
            return;
        };
        if let Err(e) = self.on_game_thread("open_pause_menu", move |engine| {
            calls::open_pause_menu_now(engine, player, ui_manager)
        }) {
            warn!("open_pause_menu fehlgeschlagen: {e:#}");
        }
    }

    fn show_native_notification(&mut self, text: &str) -> bool {
        if self.phase != WorldPhase::InWorld
            || !hooks::is_installed()
            || calls::in_fast_travel_window()
            || text.trim().is_empty()
        {
            return false;
        }
        // Vorab (gecacht, ohne Game-Thread-Wait) prüfen, ob die Native-Funktion existiert.
        if self.engine.frame(&calls::UI_ADD_TICKER).is_err() {
            return false;
        }
        let engine = Arc::clone(&self.engine);
        let msg = text.to_owned();
        hooks::run_on_game_thread(move || {
            if let Err(e) = calls::show_native_ticker_now(&engine, &msg) {
                debug!("AddTextTickerNotification fehlgeschlagen: {e:#}");
            }
        });
        true
    }

    fn show_native_popup(&mut self, title: &str, body: &str) -> bool {
        if self.phase != WorldPhase::InWorld
            || !hooks::is_installed()
            || calls::in_fast_travel_window()
        {
            return false;
        }
        let title = title.to_owned();
        let body = body.to_owned();
        match self.on_game_thread("native_popup", move |engine| {
            calls::show_native_popup_now(engine, &title, &body)
        }) {
            Ok(Some(handle)) => {
                self.native_popup = Some(handle);
                self.last_popup_check = Some(Instant::now());
                true
            }
            Ok(None) => false,
            Err(e) => {
                debug!("ShowOkPopup fehlgeschlagen (Fallback auf Overlay): {e:#}");
                false
            }
        }
    }

    fn is_native_popup_open(&mut self) -> bool {
        let Some(handle) = self.native_popup else {
            return false;
        };
        if self.phase != WorldPhase::InWorld || !hooks::is_installed() {
            self.native_popup = None;
            self.last_popup_check = None;
            return false;
        }
        // Drosseln (max. alle 80 ms), damit im Normalbetrieb kein unnötiger Game-Thread-Wait entsteht.
        let now = Instant::now();
        if self
            .last_popup_check
            .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(80))
        {
            return true;
        }
        self.last_popup_check = Some(now);
        let open = self
            .on_game_thread("native_popup_open", move |engine| {
                Ok(calls::is_native_popup_open_now(engine, handle))
            })
            .unwrap_or(false);
        if !open {
            self.native_popup = None;
            self.last_popup_check = None;
        }
        open
    }

    fn update_native_popup(&mut self, body: &str) -> bool {
        let Some(handle) = self.native_popup else {
            return false;
        };
        if self.phase != WorldPhase::InWorld || !hooks::is_installed() {
            self.native_popup = None;
            self.last_popup_check = None;
            return false;
        }
        let body = body.to_owned();
        match self.on_game_thread("native_popup_update", move |engine| {
            calls::update_native_popup_body_now(engine, handle, &body)
        }) {
            Ok(true) => {
                self.last_popup_check = Some(Instant::now());
                true
            }
            Ok(false) => {
                self.native_popup = None;
                self.last_popup_check = None;
                false
            }
            Err(e) => {
                debug!("SetPopupDescription fehlgeschlagen: {e:#}");
                false
            }
        }
    }

    fn close_native_popup(&mut self) {
        let Some(handle) = self.native_popup.take() else {
            return;
        };
        self.last_popup_check = None;
        if self.phase != WorldPhase::InWorld || !hooks::is_installed() {
            return;
        }
        let engine = Arc::clone(&self.engine);
        hooks::run_on_game_thread(move || {
            if let Err(e) = calls::close_native_popup_now(&engine, handle) {
                debug!("ClosePopup fehlgeschlagen: {e:#}");
            }
        });
    }

    fn set_digit_capture(&mut self, capture: bool) {
        if self.installs.input {
            input::set_digit_capture(capture);
        }
    }

    fn set_vitals(&mut self, actor: Actor, vitals: Vitals) {
        self.puppets
            .set_health(Self::puppet_key(actor), health_fraction(vitals));
    }

    fn on_attack(&mut self, actor: Actor) {
        self.puppets.attack(Self::puppet_key(actor), Instant::now());
    }

    fn on_dodge(&mut self, actor: Actor) {
        self.puppets.dodge(Self::puppet_key(actor), Instant::now());
    }

    fn set_local_vitals(&mut self, vitals: Vitals) {
        let Some(player) = self.local_player.filter(|_| hooks::is_installed()) else {
            return;
        };
        let engine = Arc::clone(&self.engine);
        hooks::run_on_game_thread(move || {
            if engine.is_live(player)
                && let Err(e) = calls::set_health_now(&engine, player, health_fraction(vitals))
            {
                debug!("barra de vida do jogo: {e:#}");
            }
        });
    }

    fn head_position(&self, actor: Actor) -> Option<Vec3> {
        /// Folga entre a cabeça e o nome.
        const GAP: f32 = 25.0;
        let actor = self.puppets.actor(Self::puppet_key(actor))?;
        let center = actor_position(actor)?;
        let half = calls::half_height(actor)?;
        Some(Vec3::new(center.x, center.y, center.z + half + GAP))
    }

    fn play_spell_effect(&mut self, visual: &SpellVisual) {
        let now = Instant::now();
        // Welt-Türen & `Alohomora`-Schlösser (`WorldDoorUnlock` / `WorldDoorOpen` / `WorldDoorClose`)
        // direkt auf die echte `Phoenix.Door`-Instanz anwenden (kein Zauber-Projektil!).
        if self
            .world_doors
            .try_apply_remote(&visual.effect, visual.target_position, now)
        {
            return;
        }
        let key = Self::puppet_key(visual.caster);
        // Puppet sofort zum Zielpunkt drehen & Cast-Animation sicherstellen (selbst wenn das VFX-Budget
        // drosselt oder das Asset erst geladen wird!).
        self.puppets.face_towards(key, visual.target_position, now);
        let (Some(caster), Some(pose)) = (self.puppets.actor(key), self.puppets.pose(key)) else {
            info!(
                caster = ?visual.caster,
                effect = %visual.effect,
                "Fremdzauber übersprungen (Puppet nicht aktiv)"
            );
            return; // quem lançou não tem boneco agora (fora da tela/ainda criando)
        };
        if !self.fx_budget.take(now) {
            return;
        }
        // Falls das `BP_<Spell>Spell_C`-Blueprint auf diesem PC noch nicht im Speicher geladen
        // war, fordern wir es rein ASYNCHRON über `WandTool.LoadSpellByName(..., Async = true)`
        // an (KEIN `LoadClassAsset_Blocking` / KEIN `FlushAsyncLoading` -> 100 % crashfrei auch
        // während Overland/Hogsmeade im Hintergrund Sublevels streamt!).
        if !calls::in_fast_travel_window()
            && let Some(local_player) = self.local_player.filter(|p| self.engine.is_live(*p))
            && let Some(spell_short) =
                self.spell_fx
                    .async_spell_to_request(&self.engine, &visual.effect, now)
        {
            let engine = Arc::clone(&self.engine);
            hooks::run_on_game_thread(move || {
                if engine.is_live(local_player) && !calls::is_fast_traveling_now(&engine) {
                    let ok = calls::preload_spell_async_now(&engine, local_player, &spell_short);
                    debug!(spell = %spell_short, ok, "Zauber-Blueprint asynchron angefordert");
                }
            });
        }
        let resolved = self.spell_fx.resolve_vfx(&self.engine, &visual.effect, now);
        if resolved.is_empty() {
            return;
        }
        let yaw = visual
            .target_position
            .map(|t| yaw_towards(pose.position, t, pose.yaw))
            .unwrap_or(pose.yaw);
        let yaw_rad = yaw.to_radians();
        // Startpunkt leicht vor dem Zauberer auf Stabhand-Höhe statt im Kapsel-Zentrum.
        let wand_loc = Vec3::new(
            pose.position.x + yaw_rad.cos() * 75.0,
            pose.position.y + yaw_rad.sin() * 75.0,
            pose.position.z + 50.0,
        );
        let pitch = visual
            .target_position
            .map(|t| {
                let flat = (t.x - wand_loc.x).hypot(t.y - wand_loc.y);
                if flat > 10.0 {
                    (t.z - wand_loc.z).atan2(flat).to_degrees().clamp(-60.0, 60.0)
                } else {
                    0.0
                }
            })
            .unwrap_or(0.0);
        let impact_loc = visual
            .target_position
            .filter(|t| {
                let d = t.distance(pose.position);
                d > 40.0 && d < 6500.0
            })
            .map(|t| Vec3::new(t.x, t.y, t.z + 20.0));
        info!(
            caster = ?visual.caster,
            effect = %visual.effect,
            muzzle = resolved.muzzle.len(),
            has_proj = resolved.projectile.is_some(),
            impact = resolved.impact.len(),
            sfx = resolved.sfx.len(),
            impact_sfx = resolved.impact_sfx.len(),
            fallback = resolved.fallback,
            has_flight = impact_loc.is_some(),
            "Fremdzauber-VFX geplant (Niagara/Particle + Flugbahn)"
        );
        self.puppets.push_fx(
            FxOp {
                id: 0,
                caster,
                wand: None,
                muzzle: resolved.muzzle,
                projectile: resolved.projectile,
                impact: resolved.impact,
                sfx: resolved.sfx,
                impact_sfx: resolved.impact_sfx,
                start: wand_loc,
                end: impact_loc,
                pitch,
                yaw,
            },
            now,
        );
    }

    fn game_hour(&mut self) -> Option<f32> {
        match self.on_game_thread("game_hour", calls::game_hour_now) {
            Ok(h) => Some(h),
            Err(e) => {
                debug!("hora do jogo indisponível: {e:#}");
                None
            }
        }
    }

    fn set_game_time(&mut self, hour: f32, frozen: bool) -> Result<()> {
        let (hours, minutes) = hours_minutes(hour);
        let lock = (self.time_frozen != Some(frozen)).then_some(frozen);
        self.on_game_thread("set_game_time", move |engine| {
            calls::set_time_now(engine, hours, minutes, lock)
        })?;
        self.time_frozen = Some(frozen);
        Ok(())
    }

    fn set_weather(&mut self, weather: Weather) -> Result<()> {
        let context = self
            .find_local_player()
            .context("personagem local não está no mundo")?;
        if self.weather_presets.is_none() {
            let presets = self.on_game_thread("weather_presets", move |engine| {
                calls::weather_presets_now(engine, context)
            })?;
            info!(?presets, "presets de clima do mapa");
            self.weather_presets = Some(presets);
        }
        let valid = self.weather_presets.as_deref().unwrap_or_default();
        let preset = pick_weather_preset(weather, valid, &self.config.weather_presets)
            .with_context(|| {
                format!("nenhum preset de clima do jogo corresponde a {weather:?} (configure weather_presets no mod.toml)")
            })?;
        self.on_game_thread("set_weather", move |engine| {
            calls::set_weather_now(engine, context, &preset)
        })
    }

    fn protect_local_save(&mut self) -> Result<bool> {
        self.on_game_thread("protect_local_save", calls::block_saves_now)
    }

    fn render_hud(&mut self, frame: &HudFrame) {
        if self.installs.overlay {
            overlay::publish(frame.clone());
            self.keep_hud_drawing();
        }
    }

    fn poll_input(&mut self) -> Vec<InputEvent> {
        if self.installs.input {
            input::drain()
        } else {
            Vec::new()
        }
    }

    fn set_text_capture(&mut self, capture: bool) {
        if self.installs.input {
            input::set_capture(capture);
        }
    }

    fn spawn_map_objects(&mut self, requests: &[MapSpawnRequest]) {
        self.map.spawn(requests);
    }

    fn poll_map_spawns(&mut self) -> Vec<MapSpawnResult> {
        self.map.poll()
    }

    fn destroy_map_actor(&mut self, actor: MapActor) {
        self.map.destroy(actor);
    }

    fn apply_map_state(&mut self, actor: MapActor, kind: &MapObjectKind) {
        self.map.apply_state(actor, kind);
    }

    fn set_native_rules(&mut self, rules: &[NativeRule]) {
        info!(regras = rules.len(), "regras nativas do servidor recebidas");
        self.population.set_rules(rules);
    }

    fn begin_native_scan(&mut self, radius: f32) -> bool {
        let Some(origin) = self.find_local_player().and_then(actor_position) else {
            return false;
        };
        self.map.begin_scan(origin, radius)
    }

    fn poll_native_scan(&mut self) -> Option<Vec<NativeCandidate>> {
        let player = self.local_player;
        let pawn = self.controlled_pawn();
        let puppets = &self.puppets;
        self.map
            .poll_scan(|actor| Some(actor) == player || Some(actor) == pawn || puppets.owns(actor))
    }

    fn poll_host_npcs(&mut self) -> HostNpcDelta {
        let mut delta = HostNpcDelta::default();
        if !self.pending_host_despawn.is_empty() {
            delta.despawned.append(&mut self.pending_host_despawn);
        }
        if !self.host_npcs.is_enabled() {
            return delta;
        }
        let Some(origin) = self.local_player.and_then(actor_position) else {
            return delta;
        };
        let player = self.local_player;
        let pawn = self.controlled_pawn();
        let puppets = &self.puppets;
        let engine = Arc::clone(&self.engine);
        let engine_for_protect = Arc::clone(&engine);
        let next = self.host_npcs.poll(
            origin,
            |actor| {
                Some(actor) == player
                    || Some(actor) == pawn
                    || puppets.owns(actor)
                    || map::is_ours_or_attached(&engine_for_protect, actor)
            },
            |actors| {
                if !hooks::is_installed() || actors.is_empty() {
                    return Vec::new();
                }
                let (tx, rx) = mpsc::sync_channel(1);
                let eng = Arc::clone(&engine);
                hooks::run_on_game_thread(move || {
                    let res = host_npcs::resolve_host_npcs_now(&eng, &actors);
                    let _ = tx.send(res);
                });
                rx.recv_timeout(Duration::from_millis(250))
                    .unwrap_or_default()
            },
            |query| {
                if !hooks::is_installed() || query.is_empty() {
                    return Vec::new();
                }
                let (tx, rx) = mpsc::sync_channel(1);
                let eng = Arc::clone(&engine);
                hooks::run_on_game_thread(move || {
                    let res = calls::read_host_npc_vitals_batch_now(&eng, &query);
                    let _ = tx.send(res);
                });
                rx.recv_timeout(Duration::from_millis(200))
                    .unwrap_or_default()
            },
        );
        delta.spawned.extend(next.spawned);
        delta.despawned.extend(next.despawned);
        delta.states.extend(next.states);
        delta.vitals.extend(next.vitals);
        delta
    }

    fn run_diagnostics(&mut self) -> Option<VerificationReport> {
        let local = self.find_local_player();
        Some(crate::ue::diagnostics::verify(
            &self.engine,
            local,
            REQUIRED_FUNCTIONS,
        ))
    }

    fn movement_sample(&mut self) -> Option<MovementSample> {
        let actor = self.find_local_player()?;
        let (engine_mode, velocity) = self.local_movement(actor);
        Some(MovementSample {
            engine_mode,
            velocity,
        })
    }
}
