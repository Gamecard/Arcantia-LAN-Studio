//! Estado autoritativo do mundo, implementado como **ator**.
//!
//! Uma única task é dona de [`World`] e processa [`WorldCmd`] em sequência. As sessões
//! (uma task por conexão) só se comunicam com o mundo por meio de [`WorldHandle`].
//! Isso elimina locks e torna a lógica de jogo determinística e testável.
//!
//! O mundo **não faz IO de banco**: quem autentica e carrega o personagem é a sessão (antes
//! do `Join`), e as gravações saem por um canal de persistência ([`PersistCmd`]) consumido
//! por uma task separada (`lib.rs`). **Quando** salvar é decidido por [`persistence`].
//!
//! Regras puras, cada uma testada no próprio módulo:
//! [`combat`] (vida, dano, recargas, morte, proteção), [`entities`] (spawns e IA das
//! criaturas/NPCs), [`economy`] (inventário, lojas, saque), [`clock`] (hora e clima),
//! [`progression`] (XP/nível/PvP), [`chat`] (histórico e limite de envio), [`interest`] (quem vê
//! o quê) e [`rng`]. [`mods`] liga o mundo aos scripts do dono, sem nunca esperar por eles.
//! [`map`] aplica o mapa do servidor (objetos, portas, baús, teleportes, viagem rápida, zonas e os
//! spawns do mapa).
//!
//! Escala: tudo que é por tick usa grades espaciais ([`interest::Grid`]) — a IA só procura
//! jogadores perto de cada criatura. Os eventos de combate vão para os envolvidos e para quem vê
//! o ator pela área de interesse (no máximo `max_visible_players` por jogador, os mesmos que recebem
//! os estados dele); só morte e reaparecimento vão para todos a até `view_distance` (ver
//! [`World::player_watchers`]). Mensagens de controle passam por uma caixa de saída ([`World::flush`])
//! que conta o que foi enviado e desconecta quem não dá conta da própria fila.

pub mod chat;
pub mod clock;
pub mod combat;
pub mod coop;
pub mod economy;
pub mod entities;
pub mod interest;
pub mod map;
pub mod mods;
pub mod persistence;
pub mod progression;
pub mod replication;
pub mod rng;
pub mod story;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use arcantia_protocol::{
    Actor, Character, CharacterLook, ChatEntry, DamageEvent, Dialogue, ENTITY_BATCH_MAX, EntityId,
    EntitySnapshot, Gender, Inventory, PROTOCOL_VERSION, PlayerId, PlayerInfo, PlayerState,
    RejectReason, SavedTransform, ServerDatagram, ServerMessage, ServerStatus, ShopOffer, Snapshot,
    SpellInfo, SpellKind, Target, Vec3, Welcome, is_host_npc_id, validate,
};
use quinn::Connection;
use tokio::sync::{mpsc, oneshot, watch};
use tracing::{debug, info, warn};

use crate::config::ServerConfig;
use crate::content::ContentPack;
use crate::db::{AccountId, Role, SaveReason, StoredGameState};
use crate::map::MapFile;

use self::chat::{ChatHistory, ChatRecord, Flood, FloodGuard};
use self::clock::Clock;
use self::combat::{CastError, Cooldowns, Life};
use self::economy::PurchaseError;
use self::entities::{AiEvent, Attack, Entity, Seen, Sight};
use self::interest::Grid;
use self::mods::{ModAction, ModEvent, ModReply, ModSink, PendingChat};
use self::persistence::SavePolicy;
use self::progression::Progress;
use self::rng::Rng;

pub use self::replication::{ENTITIES_PER_DATAGRAM, PLAYERS_PER_DATAGRAM};

/// Capacidade da fila de saída por jogador. Se encher, o cliente é lento demais e é removido.
/// A folga cobre alguns segundos de rede travada mesmo com o chat global movimentado.
pub const OUTBOUND_CAPACITY: usize = 512;

/// Jogadores enviados dentro do [`Welcome`]. O restante da lista segue logo depois, como
/// `PlayerJoined`, escrito pela própria sessão: assim o `Welcome` cabe num quadro de controle
/// (256 KiB) mesmo com trajes completos, slots de feitiço e estado de história no pior caso.
pub const WELCOME_ROSTER_MAX: usize = 20;

const OUTFIT_UPDATE_MIN_INTERVAL_SECS: f64 = 0.40;
const SPELL_SLOTS_UPDATE_MIN_INTERVAL_SECS: f64 = 0.40;
const STORY_DELTA_MAX_PER_SEC: u32 = 6;
const LEVEL_CHANGE_COOLDOWN_SECS: f64 = 2.0;
const HOST_NPC_REWARD_WINDOW_SECS: f64 = 60.0;
const HOST_NPC_REWARD_MAX_PER_WINDOW: usize = 15;

/// Recálculos por segundo de quais criaturas/NPCs cada jogador vê.
const VISIBILITY_HZ: u16 = 4;
/// Lotes de `EntitiesSpawned` por jogador a cada recálculo (o resto vai no próximo): uma área
/// lotada não enche a fila de saída de uma vez.
const SPAWN_BATCHES_PER_PASS: usize = 4;
/// Vagas livres mínimas na fila de saída para mandar lotes de entidades a um jogador.
const OUTBOUND_HEADROOM: usize = 32;
/// Por quanto tempo, no mínimo, o mundo lembra de quem saiu ([`Departed`]). Folgado em relação à
/// fila de gravações, que termina em segundos.
const DEPARTED_MIN_SECS: f64 = 120.0;
/// Intervalo do `WorldTime` periódico (o cliente avança o relógio sozinho entre um e outro).
const TIME_BROADCAST_SECS: f64 = 60.0;

/// Entrada aceita pelo mundo.
#[derive(Debug)]
pub struct Joined {
    pub welcome: Welcome,
    /// Restante da lista de jogadores (além de [`WELCOME_ROSTER_MAX`]), na ordem de envio.
    pub roster_rest: Vec<PlayerInfo>,
    /// Últimas mensagens do chat até o instante da entrada (as seguintes vão pela fila de saída:
    /// nenhuma se perde nem se repete).
    pub chat_history: Vec<ChatEntry>,
}

/// Divide a lista de jogadores entre o `Welcome` e os `PlayerJoined` seguintes.
pub fn split_roster(mut roster: Vec<PlayerInfo>, max: usize) -> (Vec<PlayerInfo>, Vec<PlayerInfo>) {
    let rest = roster.split_off(roster.len().min(max));
    (roster, rest)
}

/// Pedido de entrada de um jogador **já autenticado** pela sessão.
#[derive(Debug)]
pub struct JoinRequest {
    pub account_id: AccountId,
    pub username: String,
    pub role: Role,
    pub character: Character,
    /// Experiência/nível carregados do banco.
    pub progress: Progress,
    /// Inventário carregado do banco.
    pub inventory: Inventory,
    /// Pontos de viagem rápida já descobertos (do banco).
    pub waypoints: BTreeSet<String>,
    /// Zuletzt gespeicherte Kleidung / Outfits / Transmog aus der DB.
    pub outfit: Option<arcantia_protocol::CharacterOutfit>,
    /// Gespeicherte Zauber-Slot-Belegung aus der DB (v9).
    pub spell_slots: Vec<arcantia_protocol::SavedSpellSlot>,
    /// Kompletter komprimierter Hogwarts-Legacy-In-Memory-Spielstand aus der DB (v9).
    pub game_state: Option<StoredGameState>,
    /// `true`, wenn `game_state` beim Login frisch mit dem Story-Stand des Gruppenleiters gemergt
    /// wurde und deshalb nicht durch einen älteren `departed`-Eintrag überschrieben werden darf.
    pub game_state_merged: bool,
    pub client_version: String,
    pub connection: Connection,
    pub outbound: mpsc::Sender<ServerMessage>,
}

/// Kontext für den SQLite-Story-Merge beim Login eines Mitspielers im `VanillaStory`-Modus.
#[derive(Debug, Clone)]
pub struct StoryMergeContext {
    pub leader_account_id: AccountId,
    pub leader_live_state: Option<StoredGameState>,
    pub member_departed_state: Option<StoredGameState>,
}

#[derive(Debug)]
pub enum WorldCmd {
    Join {
        request: Box<JoinRequest>,
        reply: oneshot::Sender<Result<Joined, RejectReason>>,
    },
    Leave {
        player_id: PlayerId,
    },
    State {
        player_id: PlayerId,
        state: PlayerState,
    },
    Chat {
        player_id: PlayerId,
        text: String,
    },
    /// O visual do personagem foi gravado no banco (pela sessão): atualizar e avisar todos.
    LookSaved {
        account_id: AccountId,
        gender: Gender,
        look: CharacterLook,
    },
    Status {
        reply: oneshot::Sender<ServerStatus>,
    },
    /// Lista dos jogadores online (painel do servidor).
    Players {
        reply: oneshot::Sender<Vec<OnlinePlayer>>,
    },
    /// Salva todos agora (botão do painel / comando de admin).
    SaveNow {
        reply: oneshot::Sender<usize>,
    },
    /// Remove um jogador do servidor.
    Kick {
        player_id: PlayerId,
        reason: String,
    },
    /// Um jogador derrotou outro. O combate do servidor chama isto quando a vida da vítima
    /// chega a zero; o painel/admin também pode registrar um abate. Aplica as regras de
    /// `[gameplay] pvp_mode`: ignorado em `no_pvp`; experiência em `pvp_enforced`.
    PlayerKilled {
        killer: PlayerId,
        victim: PlayerId,
    },
    /// Aviso do administrador para todos os jogadores (`ServerMessage::Notice`).
    Notice {
        text: String,
    },
    /// Métricas locais do mundo (painel do servidor). Nada sai da máquina.
    Metrics {
        reply: oneshot::Sender<WorldMetrics>,
    },
    /// O jogador lançou um feitiço (já validado no formato pela sessão).
    CastSpell {
        player_id: PlayerId,
        spell: String,
        target: Target,
    },
    /// Pedido para reaparecer.
    Respawn {
        player_id: PlayerId,
    },
    /// Falar com um NPC.
    Interact {
        player_id: PlayerId,
        entity: EntityId,
    },
    /// Comprar na loja de um NPC (já validado no formato pela sessão).
    BuyItem {
        player_id: PlayerId,
        npc: EntityId,
        item: String,
        quantity: u32,
    },
    /// Pedido de um mod (ver [`mods`]).
    Mod {
        action: ModAction,
        reply: oneshot::Sender<Result<ModReply, String>>,
    },
    /// Decisão dos mods sobre uma mensagem do chat retida. `None` = cancelada.
    ModChat {
        ticket: u64,
        text: Option<String>,
    },
    // --- Mapa do servidor (ver [`map`]) ---
    /// O mapa que vale agora no mundo (todas as camadas somadas).
    MapGet {
        reply: oneshot::Sender<MapFile>,
    },
    /// Publica um mapa novo (editor do painel): valida, troca e atualiza quem está online.
    MapApply {
        map: Box<MapFile>,
        reply: oneshot::Sender<Result<map::MapApplied, Vec<String>>>,
    },
    /// Pede ao cliente de `player_id` os objetos nativos do jogo a até `radius` cm dele (base para
    /// o editor). A resposta chega quando o cliente terminar de mandar (ou dá erro/tempo).
    MapExport {
        player_id: PlayerId,
        radius: f32,
        reply: oneshot::Sender<Result<Vec<arcantia_protocol::NativeObject>, String>>,
    },
    /// Posições ao vivo de jogadores e entidades (editor do mapa).
    LiveView {
        reply: oneshot::Sender<map::LiveView>,
    },
    /// Leva um jogador a um lugar (editor do mapa, admin, mods).
    TeleportPlayer {
        player_id: PlayerId,
        position: Vec3,
        yaw: f32,
        reason: String,
        /// `Err` com o motivo em pt-BR quando o teleporte é recusado.
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// Um pedaço de [`arcantia_protocol::ClientMessage::MapExport`] (já validado no formato pela sessão).
    MapExportChunk {
        player_id: PlayerId,
        request: u32,
        objects: Vec<arcantia_protocol::NativeObject>,
        done: bool,
    },
    /// O jogador usou um objeto do mapa (porta, baú, ponto de viagem).
    InteractObject {
        player_id: PlayerId,
        object: arcantia_protocol::MapObjectId,
    },
    /// O jogador pediu viagem rápida.
    TravelTo {
        player_id: PlayerId,
        waypoint: String,
    },
    // --- v7: Host-gespiegelte Welt-NPCs (LAN-Koop) ---
    HostNpcsSpawned {
        player_id: PlayerId,
        npcs: Vec<arcantia_protocol::EntityInfo>,
    },
    HostNpcsDespawned {
        player_id: PlayerId,
        ids: Vec<EntityId>,
    },
    HostNpcStates {
        player_id: PlayerId,
        tick: u64,
        states: Vec<arcantia_protocol::EntityState>,
    },
    // --- v8: Live-Synchronisation getragener Kleidung / Outfits / Transmog ---
    UpdateOutfit {
        player_id: PlayerId,
        outfit: arcantia_protocol::CharacterOutfit,
    },
    // --- v9: zentrale Server-DB-Persistenz (Zauber-Slots + kompletter Spielstand) ---
    UpdateSpellSlots {
        player_id: PlayerId,
        slots: Vec<arcantia_protocol::SavedSpellSlot>,
    },
    UpdateGameState {
        player_id: PlayerId,
        state: StoredGameState,
    },
    // --- Lokale LAN-Admin-Steuerung (Stats live ändern) ---
    AdminOnlineStats {
        reply: oneshot::Sender<Vec<(AccountId, u32, u64, u64)>>,
    },
    AdminSetStats {
        account_id: AccountId,
        level: u32,
        experience: u64,
        gold: u64,
        reply: oneshot::Sender<bool>,
    },
    AdminKickAccount {
        account_id: AccountId,
        reason: String,
        reply: oneshot::Sender<bool>,
    },
    // --- v10: Vanilla-Story-Koop ---
    LoadPartyStory(crate::db::StoredPartyStory),
    ReportStoryDelta {
        player_id: PlayerId,
        delta: arcantia_protocol::StoryDelta,
    },
    StoryMergeLeader {
        requester_account_id: AccountId,
        reply: oneshot::Sender<Option<StoryMergeContext>>,
    },
    // --- v11: Vanilla-Story-Koop Stufe 2 & 3 (Story-Gegner, Hermes, SceneRig & Dungeon-Sync) ---
    UpdateHostNpcVitals {
        player_id: PlayerId,
        vitals: Vec<arcantia_protocol::HostNpcVitals>,
    },
    ReportHermesEvent {
        player_id: PlayerId,
        event: arcantia_protocol::HermesEvent,
    },
    ReportSceneRig {
        player_id: PlayerId,
        event: arcantia_protocol::SceneRigEvent,
    },
    ReportLevelChange {
        player_id: PlayerId,
        level_name: String,
        position: Vec3,
        yaw: f32,
    },
}

/// Métricas do mundo exibidas no painel (apenas locais; sem telemetria).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorldMetrics {
    pub players: usize,
    /// Criaturas/NPCs vivos no mundo.
    pub entities_alive: usize,
    pub entities_total: usize,
    pub tick: u64,
    /// Duração média e máxima do tick (ms) desde a última consulta.
    pub tick_avg_ms: f32,
    pub tick_max_ms: f32,
    /// Datagramas e mensagens de controle enviados desde a última consulta.
    pub datagrams_sent: u64,
    pub messages_sent: u64,
    /// Jogadores desconectados por fila de saída cheia (total).
    pub slow_disconnects: u64,
    pub uptime_secs: u64,
}

/// Acumuladores das métricas entre duas consultas.
#[derive(Debug, Default)]
struct MetricsAcc {
    tick_sum_ms: f64,
    tick_count: u64,
    tick_max_ms: f32,
    datagrams: u64,
    messages: u64,
    slow_disconnects: u64,
}

/// Jogador online, como o painel do servidor mostra.
#[derive(Debug, Clone, PartialEq)]
pub struct OnlinePlayer {
    pub player_id: PlayerId,
    pub account_id: AccountId,
    pub nickname: String,
    pub house: arcantia_protocol::House,
    pub position: Option<arcantia_protocol::Vec3>,
    pub online_secs: u64,
}

/// Gravações que o mundo pede à task de persistência.
#[derive(Debug, Clone, PartialEq)]
pub enum PersistCmd {
    SaveTransform {
        account_id: AccountId,
        transform: SavedTransform,
        reason: SaveReason,
    },
    PvpKill {
        killer: AccountId,
        killer_progress: Progress,
        victim: AccountId,
        mode: arcantia_protocol::PvpMode,
        xp: u64,
    },
    /// Progresso mudou fora de PvP (abate de criatura).
    SaveProgress {
        account_id: AccountId,
        progress: Progress,
    },
    /// Inventário mudou (saque, compra).
    SaveInventory {
        account_id: AccountId,
        inventory: Inventory,
    },
    /// O jogador descobriu um ponto de viagem rápida do mapa.
    DiscoverWaypoint {
        account_id: AccountId,
        waypoint: String,
    },
    /// Getragene Kleidung / Outfits / Transmog des Spielers geändert.
    SaveOutfit {
        account_id: AccountId,
        outfit: arcantia_protocol::CharacterOutfit,
    },
    /// Zauber-Slot-Belegung des Spielers geändert (v9).
    SaveSpellSlots {
        account_id: AccountId,
        slots: Vec<arcantia_protocol::SavedSpellSlot>,
    },
    /// Kompletter komprimierter Spielstand-Snapshot des Spielers geändert (v9).
    SaveGameState {
        account_id: AccountId,
        state: StoredGameState,
    },
    /// Gemeinsamer Gruppen-Fortschritt im Vanilla-Story-Koop-Modus geändert (v10).
    SavePartyStory {
        story: crate::db::StoredPartyStory,
        default_mode: arcantia_protocol::StoryMode,
    },
}

/// Ligação do mundo com o banco e com os mods.
#[derive(Debug)]
pub struct WorldIo {
    pub persist: mpsc::Sender<PersistCmd>,
    /// Mensagens do chat a gravar. Fila separada: um pico de conversa não atrasa nem derruba os
    /// saves.
    pub chat: mpsc::Sender<ChatRecord>,
    /// Últimas mensagens gravadas, da mais antiga para a mais nova.
    pub recent_chat: Vec<ChatEntry>,
    /// `None` = mods desligados.
    pub mods: Option<ModSink>,
}

/// Handle clonável para enviar comandos ao mundo.
#[derive(Debug, Clone)]
pub struct WorldHandle {
    tx: mpsc::Sender<WorldCmd>,
}

#[derive(Debug, thiserror::Error)]
#[error("o mundo foi encerrado")]
pub struct WorldClosed;

impl WorldHandle {
    pub async fn join(
        &self,
        request: JoinRequest,
    ) -> Result<Result<Joined, RejectReason>, WorldClosed> {
        let (reply, rx) = oneshot::channel();
        self.send(WorldCmd::Join {
            request: Box::new(request),
            reply,
        })
        .await?;
        rx.await.map_err(|_| WorldClosed)
    }

    pub async fn status(&self) -> Result<ServerStatus, WorldClosed> {
        let (reply, rx) = oneshot::channel();
        self.send(WorldCmd::Status { reply }).await?;
        rx.await.map_err(|_| WorldClosed)
    }

    /// Liefert im `VanillaStory`-Modus den Gruppenleiter-Account (und seinen aktuellsten
    /// In-Memory-Spielstand, falls online/im Cache) sowie einen eventuellen `departed`-Stand des
    /// sich einloggenden Accounts für den SQLite-Story-Merge beim Login.
    pub async fn story_merge_leader(
        &self,
        requester_account_id: AccountId,
    ) -> Result<Option<StoryMergeContext>, WorldClosed> {
        let (reply, rx) = oneshot::channel();
        self.send(WorldCmd::StoryMergeLeader {
            requester_account_id,
            reply,
        })
        .await?;
        rx.await.map_err(|_| WorldClosed)
    }

    pub async fn players(&self) -> Result<Vec<OnlinePlayer>, WorldClosed> {
        let (reply, rx) = oneshot::channel();
        self.send(WorldCmd::Players { reply }).await?;
        rx.await.map_err(|_| WorldClosed)
    }

    /// Salva todos os jogadores online; retorna quantos.
    pub async fn save_now(&self) -> Result<usize, WorldClosed> {
        let (reply, rx) = oneshot::channel();
        self.send(WorldCmd::SaveNow { reply }).await?;
        rx.await.map_err(|_| WorldClosed)
    }

    /// Pede algo ao mundo e espera a resposta, fora do tokio (thread dos mods).
    pub(crate) fn ask_blocking(&self, action: ModAction) -> Result<ModReply, String> {
        let (reply, rx) = oneshot::channel();
        self.send_blocking(WorldCmd::Mod { action, reply })
            .map_err(|e| e.to_string())?;
        rx.blocking_recv().map_err(|_| WorldClosed.to_string())?
    }

    pub(crate) fn send_blocking(&self, cmd: WorldCmd) -> Result<(), WorldClosed> {
        self.tx.blocking_send(cmd).map_err(|_| WorldClosed)
    }

    pub async fn send(&self, cmd: WorldCmd) -> Result<(), WorldClosed> {
        self.tx.send(cmd).await.map_err(|_| WorldClosed)
    }
}

#[derive(Debug)]
struct Player {
    account_id: AccountId,
    role: Role,
    info: PlayerInfo,
    connection: Connection,
    outbound: mpsc::Sender<ServerMessage>,
    state: Option<PlayerState>,
    /// O save de login (primeira posição válida) já foi feito.
    login_saved: bool,
    joined_at: Instant,
    progress: Progress,
    life: Life,
    /// Onde caiu (reaparece aqui se `respawn_point` não estiver definido).
    death_position: Option<Vec3>,
    cooldowns: Cooldowns,
    inventory: Inventory,
    /// Entidades que este jogador conhece (recebeu `EntitiesSpawned`).
    known: BTreeSet<EntityId>,
    /// Host-gespiegelte NPCs/Story-Gegner, die dieser Spieler aktuell sieht (`EntitiesSpawned`).
    known_host_npcs: BTreeSet<EntityId>,
    /// Ganhou ou gastou algo nesta sessão: XP e inventário vão junto nos saves (cobre uma gravação
    /// na hora que tenha falhado).
    touched: bool,
    /// Posição salva com que entrou (vale até chegar o primeiro estado).
    spawn: Option<SavedTransform>,
    /// Zuletzt bekannte Zauber-Slot-Belegung (v9).
    spell_slots: Vec<arcantia_protocol::SavedSpellSlot>,
    /// Zuletzt bekannter komprimierter Spielstand-Snapshot (v9).
    game_state: Option<StoredGameState>,
    /// `true`, wenn ein Outfit-Update gedrosselt wurde und noch nicht in MySQL persistiert ist.
    outfit_dirty: bool,
    /// `true`, wenn ein Zauber-Slot-Update gedrosselt wurde und noch nicht in MySQL persistiert ist.
    slots_dirty: bool,
    /// `true`, wenn ein Spielstand-Snapshot im RAM neuer ist als der zuletzt persistierte Stand.
    game_state_dirty: bool,
    last_outfit_at: f64,
    last_slots_at: f64,
    story_delta_window: (f64, u32),
    last_level_change_at: f64,
}

/// Estado de quem saiu há pouco. Quem volta continua daqui, e não do banco: a gravação pode ainda
/// estar na fila, e sair e entrar não pode devolver a vida nem desfazer uma derrota.
#[derive(Debug)]
struct Departed {
    left_at: f64,
    /// Ver [`Player::touched`]: gravado de novo antes de ser esquecido.
    touched: bool,
    gender: Gender,
    look: Option<CharacterLook>,
    outfit: Option<arcantia_protocol::CharacterOutfit>,
    spell_slots: Vec<arcantia_protocol::SavedSpellSlot>,
    game_state: Option<StoredGameState>,
    transform: Option<SavedTransform>,
    progress: Progress,
    inventory: Inventory,
    life: Life,
    cooldowns: Cooldowns,
    death_position: Option<Vec3>,
    /// Pontos de viagem descobertos (a gravação pode ainda estar na fila).
    waypoints: BTreeSet<String>,
}

impl Player {
    /// Avisa da expulsão. Direto (não pela caixa de saída): quem chama tira o jogador do mapa em
    /// seguida. Com a fila cheia o aviso se perde, mas a conexão não pode ficar aberta.
    fn kick(&self, reason: &str) {
        let msg = ServerMessage::Kicked {
            reason: reason.to_owned(),
        };
        if self.outbound.try_send(msg).is_err() {
            self.connection.close(1u32.into(), b"kicked");
        }
    }

    fn transform(&self) -> Option<SavedTransform> {
        self.state.map(|s| SavedTransform {
            position: s.position,
            yaw: s.rotation.yaw,
        })
    }

    fn position(&self) -> Option<Vec3> {
        self.state.map(|s| s.position)
    }

    fn in_cinematic(&self) -> bool {
        self.state
            .is_some_and(|s| s.flags & arcantia_protocol::state_flags::IN_CINEMATIC != 0)
    }
}

/// Alvo de um feitiço já conferido.
#[derive(Debug, Clone, Copy)]
enum Resolved {
    Caster,
    Player(PlayerId),
    /// Índice em `World::entities` (ver [`World::entity_index`]).
    Entity(usize),
    /// Vom Gruppenleiter gespiegelter angreifbarer Story-Gegner (`World::host_npcs`).
    HostNpc(EntityId),
    Point,
}

#[derive(Debug)]
pub struct World {
    config: ServerConfig,
    content: ContentPack,
    spells: Vec<SpellInfo>,
    items: Vec<arcantia_protocol::ItemInfo>,
    game_port: u16,
    players: BTreeMap<PlayerId, Player>,
    next_id: PlayerId,
    tick: u64,
    persist: mpsc::Sender<PersistCmd>,
    chat_log: mpsc::Sender<ChatRecord>,
    chat_history: ChatHistory,
    /// Limite de envio por conta (sobrevive à reconexão).
    chat_guards: HashMap<AccountId, FloodGuard>,
    departed: HashMap<AccountId, Departed>,
    /// Cobre a espera para reaparecer e a maior recarga: ficar fora não pode encurtá-las.
    departed_secs: f64,
    policy: SavePolicy,
    /// Criaturas e NPCs: primeiro as de `content/` (`entities[i].id == i + 1`), depois as criadas
    /// por mods.
    entities: Vec<Entity>,
    /// Id → posição em `entities`, só das criadas por mods.
    mod_entities: HashMap<EntityId, usize>,
    next_mod_entity: EntityId,
    mods: Option<ModSink>,
    /// Mensagens do chat na ordem de chegada, à espera dos mods (ver [`mods`]).
    pending_chat: VecDeque<PendingChat>,
    next_ticket: u64,
    started: Instant,
    clock: Clock,
    last_time_broadcast: f64,
    rng: Rng,
    /// Posições dos jogadores no último tick (IA e eventos por perto).
    player_grid: Grid<PlayerId>,
    /// Mensagens de controle a enviar (ver [`World::flush`]).
    outbox: Vec<(PlayerId, ServerMessage)>,
    /// Montagem dos datagramas de estado (área de interesse, parados 1×/s, orçamento).
    replication: replication::Replicator,
    metrics: MetricsAcc,
    /// Mapa do servidor e o estado dele no mundo (ver [`map`]).
    map: map::MapWorld,
    /// v7/v11: Host-gespiegelte Welt-NPCs & Story-Gegner (besessen vom Host/Gruppenleiter).
    host_npc_owner: Option<PlayerId>,
    host_npc_last_tick: Option<u64>,
    host_npcs: HashMap<EntityId, arcantia_protocol::EntityInfo>,
    /// Zuletzt von einem Mitspieler auf einem Host-Gegner verursachter Treffer `(attacker, spell_id, now)`.
    host_npc_last_hit: HashMap<EntityId, (PlayerId, String, f64)>,
    /// Bereits mit Koop-XP/Gold belohnte besiegte Story-Gegner (`EntityId`).
    host_npc_rewarded: HashSet<EntityId>,
    /// Zeitstempel (`now_secs`) der zuletzt vergebenen Story-Gegner-Belohnungen (max. 15 / 60 s).
    host_npc_reward_timestamps: VecDeque<f64>,
    /// Freundschaftliche 1v1-Zauberduelle (`/duell`).
    duels: coop::Duels,
    /// v10: Vanilla-Story-Koop-Zustand (Gruppenleiter & synchronisierter Missionsstand).
    story: story::StoryTracker,
}

/// Inicia o ator do mundo. Ele termina quando `shutdown` virar `true` (salvando as posições).
pub fn spawn(
    config: ServerConfig,
    content: ContentPack,
    game_port: u16,
    io: WorldIo,
    mut shutdown: watch::Receiver<bool>,
) -> WorldHandle {
    let (tx, mut rx) = mpsc::channel(1024);
    let tick_period = Duration::from_secs_f64(1.0 / f64::from(config.tick_rate));
    let mut world = World::new(config, content, game_port, io, Rng::from_time());

    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(tick_period);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut autosave = tokio::time::interval(world.policy.autosave_period());
        autosave.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        autosave.tick().await;
        loop {
            tokio::select! {
                Some(cmd) = rx.recv() => world.handle(cmd),
                _ = ticker.tick() => world.tick(),
                _ = autosave.tick() => world.save_all(SaveReason::Autosave),
                _ = shutdown.changed() => {
                    world.shutdown();
                    break;
                }
            }
        }
    });

    WorldHandle { tx }
}

impl World {
    pub fn new(
        config: ServerConfig,
        content: ContentPack,
        game_port: u16,
        io: WorldIo,
        mut rng: Rng,
    ) -> Self {
        let policy = SavePolicy::new(config.persistence.clone());
        let entities = entities::spawn_all(&content, config.rates.spawn, &mut rng);
        if !entities.is_empty() {
            info!(
                entidades = entities.len(),
                ia = config.gameplay.simulate_creatures,
                "criaturas e NPCs do conteúdo no mundo"
            );
        }
        let spells = content.spell_infos();
        for s in content.spells.values() {
            if s.level_required > config.gameplay.max_level {
                warn!(
                    feitico = %s.id,
                    nivel = s.level_required,
                    max_level = config.gameplay.max_level,
                    "feitiço exige nível acima do máximo do servidor: ninguém poderá usá-lo"
                );
            }
        }
        let clock = Clock::new(config.world.clone());
        let grid_cell = config.gameplay.view_distance;
        let items = content.item_infos();
        let departed_secs = content
            .spells
            .values()
            .map(|s| f64::from(s.cooldown_secs))
            .fold(f64::from(config.gameplay.respawn_secs), f64::max)
            .max(DEPARTED_MIN_SECS);
        if let Some(mods) = &io.mods {
            mods.set_paused(config.gameplay.story_mode.is_vanilla());
        }
        Self {
            policy,
            spells,
            items,
            clock,
            content,
            game_port,
            players: BTreeMap::new(),
            next_id: 1,
            tick: 0,
            persist: io.persist,
            chat_log: io.chat,
            chat_history: ChatHistory::new(
                usize::from(config.chat.history_on_join),
                io.recent_chat,
            ),
            chat_guards: HashMap::new(),
            departed: HashMap::new(),
            departed_secs,
            entities,
            mod_entities: HashMap::new(),
            next_mod_entity: mods::MOD_ENTITY_BASE,
            mods: io.mods,
            pending_chat: VecDeque::new(),
            next_ticket: 0,
            started: Instant::now(),
            last_time_broadcast: 0.0,
            rng,
            player_grid: Grid::new(grid_cell),
            outbox: Vec::new(),
            replication: replication::Replicator::default(),
            metrics: MetricsAcc::default(),
            map: map::MapWorld::default(),
            host_npc_owner: None,
            host_npc_last_tick: None,
            host_npcs: HashMap::new(),
            host_npc_last_hit: HashMap::new(),
            host_npc_rewarded: HashSet::new(),
            host_npc_reward_timestamps: VecDeque::new(),
            duels: coop::Duels::default(),
            story: story::StoryTracker::new(config.gameplay.story_mode),
            config,
        }
    }

    /// Segundos desde que o mundo subiu.
    fn now(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    fn sync_mods_paused(&self) {
        if let Some(mods) = &self.mods {
            mods.set_paused(self.story.mode.is_vanilla());
        }
    }

    /// Liefert die für den aktuellen Koop-Modus gültigen Spiel-Freischaltungen (`Welcome::game_unlocks`).
    /// Im `VanillaStory`-Modus wird nur die minimale Intro-Grundausstattung vergeben, damit alle
    /// Missionen, Schnellreisen, Besen & Zauber regulär über die Hauptstory freigeschaltet werden.
    pub(crate) fn effective_game_unlocks(&self) -> Vec<String> {
        if self.story.mode.is_vanilla() {
            vec![
                "Spell_AimMode".into(),
                "Spell_Lumos".into(),
                "Spell_Revelio".into(),
            ]
        } else {
            self.config.gameplay.game_unlocks.clone()
        }
    }

    fn host_npc_broadcast_radius(&self) -> f32 {
        (self.config.gameplay.view_distance * 1.5).max(20_000.0)
    }

    fn entity_index(&self, id: EntityId) -> Option<usize> {
        entities::index_of(&self.entities, &self.mod_entities, id)
    }

    fn handle(&mut self, cmd: WorldCmd) {
        match cmd {
            WorldCmd::Join { request, reply } => {
                let result = self.join(*request);
                let _ = reply.send(result);
            }
            WorldCmd::Leave { player_id } => self.leave(player_id),
            WorldCmd::State { player_id, state } => self.update_state(player_id, state),
            WorldCmd::Chat { player_id, text } => self.chat(player_id, &text),
            WorldCmd::LookSaved {
                account_id,
                gender,
                look,
            } => self.look_saved(account_id, gender, look),
            WorldCmd::Status { reply } => {
                let _ = reply.send(self.status());
            }
            WorldCmd::Players { reply } => {
                let _ = reply.send(self.online_players());
            }
            WorldCmd::SaveNow { reply } => {
                self.save_all(SaveReason::Manual);
                let _ = reply.send(self.players.len());
            }
            WorldCmd::Kick { player_id, reason } => {
                if let Some(player) = self.players.get(&player_id) {
                    player.kick(&reason);
                    info!(player_id, %reason, "jogador expulso");
                }
                self.leave(player_id);
            }
            WorldCmd::PlayerKilled { killer, victim } => self.player_killed(killer, victim),
            WorldCmd::Notice { text } => {
                info!(%text, "aviso do administrador");
                self.broadcast(ServerMessage::Notice { text }, None);
            }
            WorldCmd::Metrics { reply } => {
                let _ = reply.send(self.take_metrics());
            }
            WorldCmd::CastSpell {
                player_id,
                spell,
                target,
            } => self.cast_spell(player_id, spell, target),
            WorldCmd::Respawn { player_id } => self.request_respawn(player_id),
            WorldCmd::Interact { player_id, entity } => self.interact(player_id, entity),
            WorldCmd::BuyItem {
                player_id,
                npc,
                item,
                quantity,
            } => self.buy(player_id, npc, &item, quantity),
            WorldCmd::Mod { action, reply } => {
                let _ = reply.send(self.mod_action(action));
            }
            WorldCmd::ModChat { ticket, text } => self.decide_chat(ticket, text),
            WorldCmd::MapGet { reply } => {
                let _ = reply.send(self.map.file.clone());
            }
            WorldCmd::MapApply { map, reply } => {
                let _ = reply.send(self.apply_map(*map));
            }
            WorldCmd::MapExport {
                player_id,
                radius,
                reply,
            } => self.request_map_export(player_id, radius, reply),
            WorldCmd::LiveView { reply } => {
                let _ = reply.send(self.live_view());
            }
            WorldCmd::TeleportPlayer {
                player_id,
                position,
                yaw,
                reason,
                reply,
            } => {
                let _ = reply.send(self.teleport_player(player_id, position, yaw, &reason));
            }
            WorldCmd::MapExportChunk {
                player_id,
                request,
                objects,
                done,
            } => self.map_export_chunk(player_id, request, objects, done),
            WorldCmd::InteractObject { player_id, object } => {
                self.interact_object(player_id, object)
            }
            WorldCmd::TravelTo {
                player_id,
                waypoint,
            } => self.travel_to(player_id, &waypoint),
            WorldCmd::HostNpcsSpawned { player_id, npcs } => {
                self.host_npcs_spawned(player_id, npcs);
            }
            WorldCmd::HostNpcsDespawned { player_id, ids } => {
                self.host_npcs_despawned(player_id, ids);
            }
            WorldCmd::HostNpcStates {
                player_id,
                tick,
                states,
            } => {
                self.host_npc_states(player_id, tick, states);
            }
            WorldCmd::UpdateOutfit { player_id, outfit } => {
                self.update_outfit(player_id, outfit);
            }
            WorldCmd::UpdateSpellSlots { player_id, slots } => {
                self.update_spell_slots(player_id, slots);
            }
            WorldCmd::UpdateGameState { player_id, state } => {
                self.update_game_state(player_id, state);
            }
            WorldCmd::AdminOnlineStats { reply } => {
                let list = self
                    .players
                    .values()
                    .map(|p| {
                        (
                            p.account_id,
                            p.progress.level,
                            p.progress.experience,
                            p.inventory.gold,
                        )
                    })
                    .collect();
                let _ = reply.send(list);
            }
            WorldCmd::AdminSetStats {
                account_id,
                level,
                experience,
                gold,
                reply,
            } => {
                let updated_live = self.admin_set_stats(account_id, level, experience, gold);
                let _ = reply.send(updated_live);
            }
            WorldCmd::AdminKickAccount {
                account_id,
                reason,
                reply,
            } => {
                let pids: Vec<PlayerId> = self
                    .players
                    .iter()
                    .filter(|(_, p)| p.account_id == account_id)
                    .map(|(&pid, _)| pid)
                    .collect();
                let kicked = !pids.is_empty();
                for pid in pids {
                    if let Some(p) = self.players.get(&pid) {
                        p.kick(&reason);
                    }
                    self.leave(pid);
                }
                self.departed.remove(&account_id);
                if self.story.leader_account_id == Some(account_id) {
                    self.story.leader_account_id = None;
                    self.persist_party_story();
                }
                let _ = reply.send(kicked);
            }
            WorldCmd::LoadPartyStory(stored) => {
                self.story.load_stored(stored);
                self.sync_mods_paused();
                if self.story.mode.is_vanilla() {
                    self.despawn_sandbox_entities_for_all();
                }
                info!(
                    mode = ?self.story.mode,
                    leader_account = ?self.story.leader_account_id,
                    missions = self.story.missions.len(),
                    locks = self.story.unlocked_locks.len(),
                    "persistierter Gruppen-Storystand geladen"
                );
            }
            WorldCmd::ReportStoryDelta { player_id, delta } => {
                self.report_story_delta(player_id, delta);
            }
            WorldCmd::StoryMergeLeader {
                requester_account_id,
                reply,
            } => {
                let target = if !self.story.mode.is_vanilla()
                    || self.story.leader_account_id == Some(requester_account_id)
                {
                    None
                } else {
                    let leader_acc = self.story.leader_account_id.or_else(|| {
                        self.story
                            .leader_id
                            .and_then(|pid| self.players.get(&pid).map(|p| p.account_id))
                    });
                    match leader_acc {
                        Some(acc) if acc != requester_account_id => {
                            let leader_live_state = self
                                .players
                                .values()
                                .find(|p| p.account_id == acc)
                                .and_then(|p| p.game_state.clone())
                                .or_else(|| {
                                    self.departed.get(&acc).and_then(|d| d.game_state.clone())
                                });
                            let member_departed_state = self
                                .players
                                .values()
                                .find(|p| p.account_id == requester_account_id)
                                .and_then(|p| p.game_state.clone())
                                .or_else(|| {
                                    self.departed
                                        .get(&requester_account_id)
                                        .and_then(|d| d.game_state.clone())
                                });
                            Some(StoryMergeContext {
                                leader_account_id: acc,
                                leader_live_state,
                                member_departed_state,
                            })
                        }
                        _ => None,
                    }
                };
                let _ = reply.send(target);
            }
            WorldCmd::UpdateHostNpcVitals { player_id, vitals } => {
                self.host_npc_vitals_updated(player_id, vitals);
            }
            WorldCmd::ReportHermesEvent { player_id, event } => {
                self.report_hermes_event(player_id, event);
            }
            WorldCmd::ReportSceneRig { player_id, event } => {
                self.report_scenerig_event(player_id, event);
            }
            WorldCmd::ReportLevelChange {
                player_id,
                level_name,
                position,
                yaw,
            } => {
                self.report_level_change(player_id, level_name, position, yaw);
            }
        }
        self.flush();
    }

    fn admin_set_stats(
        &mut self,
        account_id: AccountId,
        level: u32,
        experience: u64,
        gold: u64,
    ) -> bool {
        let lvl = level.clamp(1, self.config.gameplay.max_level.max(1));
        // Eventuellen Departed-Cache für diesen Account aktualisieren, damit beim Re-Login die
        // neuen Stats statt alter Cache-Werte greifen.
        if let Some(dep) = self.departed.get_mut(&account_id) {
            dep.progress.level = lvl;
            dep.progress.experience = experience;
            dep.inventory.gold = gold;
            let max_hp = combat::max_health(&self.config.gameplay, lvl);
            dep.life.set_max_health(max_hp);
        }
        let target_pid = self
            .players
            .iter()
            .find(|(_, p)| p.account_id == account_id)
            .map(|(&pid, _)| pid);
        let Some(pid) = target_pid else {
            return false;
        };
        let max_hp = combat::max_health(&self.config.gameplay, lvl);
        let (inv_clone, vitals) = {
            let Some(p) = self.players.get_mut(&pid) else {
                return false;
            };
            p.progress.level = lvl;
            p.progress.experience = experience;
            p.inventory.gold = gold;
            p.life.set_max_health(max_hp);
            p.life.vitals.health = max_hp;
            (p.inventory.clone(), p.life.vitals)
        };
        self.send(
            pid,
            ServerMessage::ExperienceGained {
                amount: 0,
                total: experience,
                level: lvl,
                reason: "Admin".into(),
            },
        );
        self.send(pid, ServerMessage::Inventory(inv_clone));
        self.send(
            pid,
            ServerMessage::VitalsChanged {
                actor: Actor::Player(pid),
                vitals,
            },
        );
        self.send(
            pid,
            ServerMessage::Notice {
                text: format!("Admin: Stufe {lvl} · {experience} XP · {gold} Gold"),
            },
        );
        true
    }

    fn despawn_sandbox_entities_for_all(&mut self) {
        for (&pid, p) in &mut self.players {
            let gone: Vec<EntityId> = p
                .known
                .iter()
                .copied()
                .filter(|&id| !is_host_npc_id(id))
                .collect();
            if gone.is_empty() {
                continue;
            }
            for id in &gone {
                p.known.remove(id);
            }
            for chunk in gone.chunks(ENTITY_BATCH_MAX) {
                self.outbox
                    .push((pid, ServerMessage::EntitiesDespawned(chunk.to_vec())));
            }
        }
    }

    fn sync_host_npcs_for_player(&mut self, pid: PlayerId) {
        if self.host_npc_owner == Some(pid) || self.host_npcs.is_empty() {
            return;
        }
        let r_in = self.host_npc_broadcast_radius();
        let r_out = r_in * 1.1;
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        let Some(pos) = p.position().or(p.spawn.map(|s| s.position)) else {
            return;
        };
        let mut to_spawn = Vec::new();
        let mut to_despawn = Vec::new();
        for (&id, info) in &self.host_npcs {
            let dist = info.position.distance(pos);
            if p.known_host_npcs.contains(&id) {
                if dist > r_out {
                    to_despawn.push(id);
                }
            } else if dist <= r_in {
                to_spawn.push(info.clone());
            }
        }
        for id in &to_despawn {
            p.known_host_npcs.remove(id);
        }
        for info in &to_spawn {
            p.known_host_npcs.insert(info.entity);
        }
        for chunk in to_despawn.chunks(ENTITY_BATCH_MAX) {
            self.outbox
                .push((pid, ServerMessage::EntitiesDespawned(chunk.to_vec())));
        }
        for chunk in to_spawn.chunks(ENTITY_BATCH_MAX) {
            self.outbox
                .push((pid, ServerMessage::EntitiesSpawned(chunk.to_vec())));
        }
    }

    fn sync_host_npcs_for_all(&mut self) {
        if self.host_npcs.is_empty() {
            return;
        }
        let pids: Vec<PlayerId> = self.players.keys().copied().collect();
        for pid in pids {
            self.sync_host_npcs_for_player(pid);
        }
    }

    fn clear_host_npcs(&mut self, except_broadcast: Option<PlayerId>) {
        self.host_npc_owner = None;
        self.host_npc_last_tick = None;
        self.host_npc_last_hit.clear();
        self.host_npc_rewarded.clear();
        let all_gone: Vec<EntityId> = self.host_npcs.drain().map(|(id, _)| id).collect();
        if all_gone.is_empty() {
            return;
        }
        for (&pid, p) in &mut self.players {
            let player_gone: Vec<EntityId> = p.known_host_npcs.iter().copied().collect();
            p.known_host_npcs.clear();
            if Some(pid) == except_broadcast || player_gone.is_empty() {
                continue;
            }
            for chunk in player_gone.chunks(ENTITY_BATCH_MAX) {
                self.outbox
                    .push((pid, ServerMessage::EntitiesDespawned(chunk.to_vec())));
            }
        }
    }

    fn host_npcs_spawned(
        &mut self,
        player_id: PlayerId,
        npcs: Vec<arcantia_protocol::EntityInfo>,
    ) {
        if self.story.mode.is_vanilla() {
            if let Some(leader) = self.story.leader_id
                && leader != player_id
            {
                return;
            }
            if self.host_npc_owner.is_some_and(|owner| owner != player_id) {
                let prev = self.host_npc_owner;
                self.clear_host_npcs(prev);
            }
        } else if let Some(owner) = self.host_npc_owner
            && owner != player_id
        {
            return;
        }
        if self.host_npc_owner != Some(player_id) {
            self.host_npc_owner = Some(player_id);
            self.host_npc_last_tick = None;
        }
        let mut accepted = Vec::new();
        for mut info in npcs {
            if validate::host_npc_info(&info).is_err() {
                continue;
            }
            if !self.host_npcs.contains_key(&info.entity)
                && self.host_npcs.len() >= arcantia_protocol::HOST_NPC_MAX
            {
                continue;
            }
            info.interactive = false;
            info.scale = info.scale.clamp(0.25, 4.0);
            if info.attackable {
                info.kind = arcantia_protocol::EntityKind::Creature;
                info.disposition = arcantia_protocol::Disposition::Hostile;
                info.level = info.level.clamp(1, 50);
                let max_hp = info.vitals.max_health.clamp(1.0, 5_000_000.0);
                let cur_hp = info.vitals.health.clamp(0.0, max_hp);
                info.vitals = arcantia_protocol::Vitals {
                    health: cur_hp,
                    max_health: max_hp,
                };
                let clean_name: String = info
                    .name
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(64)
                    .collect();
                info.name = if clean_name.trim().is_empty() {
                    "Gegner :: en: Enemy".into()
                } else {
                    clean_name
                };
            } else {
                info.attackable = false;
                info.kind = arcantia_protocol::EntityKind::Npc;
                info.disposition = arcantia_protocol::Disposition::Friendly;
                info.vitals = arcantia_protocol::Vitals::full(100.0);
                info.name.clear();
            }
            self.host_npc_rewarded.remove(&info.entity);
            self.host_npcs.insert(info.entity, info.clone());
            accepted.push(info);
        }
        if !accepted.is_empty() {
            let radius = self.host_npc_broadcast_radius();
            for (&pid, p) in &mut self.players {
                if pid == player_id {
                    continue;
                }
                let Some(p_pos) = p.position().or(p.spawn.map(|s| s.position)) else {
                    continue;
                };
                let nearby: Vec<arcantia_protocol::EntityInfo> = accepted
                    .iter()
                    .filter(|info| info.position.distance(p_pos) <= radius)
                    .cloned()
                    .collect();
                for info in &nearby {
                    p.known_host_npcs.insert(info.entity);
                }
                for chunk in nearby.chunks(ENTITY_BATCH_MAX) {
                    self.outbox
                        .push((pid, ServerMessage::EntitiesSpawned(chunk.to_vec())));
                }
            }
        }
    }

    fn host_npcs_despawned(&mut self, player_id: PlayerId, ids: Vec<EntityId>) {
        if self.host_npc_owner != Some(player_id) {
            return;
        }
        let mut removed = Vec::new();
        for id in ids {
            if is_host_npc_id(id) && self.host_npcs.remove(&id).is_some() {
                self.host_npc_last_hit.remove(&id);
                self.host_npc_rewarded.remove(&id);
                removed.push(id);
            }
        }
        if !removed.is_empty() {
            for (&pid, p) in &mut self.players {
                if pid == player_id {
                    continue;
                }
                let player_removed: Vec<EntityId> = removed
                    .iter()
                    .copied()
                    .filter(|id| p.known_host_npcs.remove(id))
                    .collect();
                for chunk in player_removed.chunks(ENTITY_BATCH_MAX) {
                    self.outbox
                        .push((pid, ServerMessage::EntitiesDespawned(chunk.to_vec())));
                }
            }
        }
    }

    fn host_npc_watchers(&self, owner: PlayerId, entity: EntityId, pos: Vec3) -> Vec<PlayerId> {
        let radius = self.host_npc_broadcast_radius();
        self.players
            .iter()
            .filter_map(|(&pid, p)| {
                (pid != owner
                    && (p.known_host_npcs.contains(&entity)
                        || p.position()
                            .or(p.spawn.map(|s| s.position))
                            .is_some_and(|p_pos| p_pos.distance(pos) <= radius)))
                .then_some(pid)
            })
            .collect()
    }

    fn host_npc_vitals_updated(
        &mut self,
        player_id: PlayerId,
        updates: Vec<arcantia_protocol::HostNpcVitals>,
    ) {
        if self.host_npc_owner != Some(player_id) {
            return;
        }
        let now = self.now();
        let mut rewards: Vec<(PlayerId, Vec3, String, u32)> = Vec::new();

        for upd in updates {
            let Some(info) = self.host_npcs.get_mut(&upd.entity) else {
                continue;
            };
            let prev_hp = info.vitals.health;
            let was_dead = info.vitals.is_dead();
            let max_hp = if upd.vitals.max_health.is_finite() && upd.vitals.max_health > 0.0 {
                upd.vitals.max_health.clamp(1.0, 5_000_000.0)
            } else {
                info.vitals.max_health.max(1.0)
            };
            let cur_hp = if upd.vitals.health.is_finite() {
                upd.vitals.health.clamp(0.0, max_hp)
            } else {
                prev_hp.clamp(0.0, max_hp)
            };
            let clean_vitals = arcantia_protocol::Vitals {
                health: cur_hp,
                max_health: max_hp,
            };
            info.vitals = clean_vitals;
            let death_pos = info.position;
            let enemy_name = info.name.clone();
            let enemy_level = info.level.max(1);
            let is_attackable = info.attackable;

            let watchers = self.host_npc_watchers(player_id, upd.entity, death_pos);
            let recent_hit = self
                .host_npc_last_hit
                .get(&upd.entity)
                .filter(|(_, _, ts)| now - *ts <= 3.0)
                .map(|(att, sp, _)| (*att, sp.clone()));

            if prev_hp - cur_hp > 0.5 {
                if let Some((attacker, spell_id)) = &recent_hit {
                    self.send_to_all(
                        &watchers,
                        &ServerMessage::Damaged(DamageEvent {
                            source: Some(Actor::Player(*attacker)),
                            target: Actor::Entity(upd.entity),
                            spell: Some(spell_id.clone()),
                            amount: (prev_hp - cur_hp).max(1.0),
                            vitals: clean_vitals,
                        }),
                    );
                } else {
                    self.send_to_all(
                        &watchers,
                        &ServerMessage::VitalsChanged {
                            actor: Actor::Entity(upd.entity),
                            vitals: clean_vitals,
                        },
                    );
                }
            } else if (cur_hp - prev_hp).abs() > 0.5 {
                self.send_to_all(
                    &watchers,
                    &ServerMessage::VitalsChanged {
                        actor: Actor::Entity(upd.entity),
                        vitals: clean_vitals,
                    },
                );
            }

            if !was_dead && clean_vitals.is_dead() {
                let killer_pid = self
                    .host_npc_last_hit
                    .get(&upd.entity)
                    .filter(|(_, _, ts)| now - *ts <= 10.0)
                    .map(|(att, _, _)| *att)
                    .unwrap_or(player_id);
                self.send_to_all(
                    &watchers,
                    &ServerMessage::Died {
                        actor: Actor::Entity(upd.entity),
                        killer: Some(Actor::Player(killer_pid)),
                    },
                );
                if self.story.mode.is_vanilla()
                    && is_attackable
                    && self.host_npc_rewarded.insert(upd.entity)
                {
                    rewards.push((killer_pid, death_pos, enemy_name, enemy_level));
                }
            }
        }

        for (killer_pid, death_pos, enemy_name, enemy_level) in rewards {
            self.reward_coop_story_enemy(killer_pid, death_pos, &enemy_name, enemy_level, now);
        }
    }

    fn report_hermes_event(&mut self, player_id: PlayerId, event: arcantia_protocol::HermesEvent) {
        if !self.players.contains_key(&player_id) {
            return;
        }
        let now = self.now();
        if !self.story.accept_hermes(player_id, &event, now) {
            return;
        }
        debug!(
            player_id,
            name = %event.name,
            param = ?event.param,
            owned_class = ?event.owned_class,
            "Hermes-Rätsel-/Trigger-Event an Gruppe synchronisiert"
        );
        self.broadcast(ServerMessage::TriggerHermesEvent(event), Some(player_id));
    }

    fn report_scenerig_event(
        &mut self,
        player_id: PlayerId,
        event: arcantia_protocol::SceneRigEvent,
    ) {
        if !self.players.contains_key(&player_id) {
            return;
        }
        let now = self.now();
        if !self.story.accept_scenerig(player_id, &event, now) {
            return;
        }
        debug!(
            player_id,
            actor = %event.actor_name,
            class = %event.class_name,
            "Welt-SceneRig-Event an Gruppe synchronisiert"
        );
        self.broadcast(ServerMessage::TriggerSceneRig(event), Some(player_id));
    }

    fn report_level_change(
        &mut self,
        player_id: PlayerId,
        level_name: String,
        position: Vec3,
        yaw: f32,
    ) {
        if !self.story.mode.is_vanilla() || self.story.leader_id != Some(player_id) {
            return;
        }
        if position.distance(Vec3::ZERO) < 500.0 {
            debug!(
                player_id,
                ?position,
                "ReportLevelChange nahe Ursprung/Mocap verworfen"
            );
            return;
        }
        let same_level = self.story.current_level.eq_ignore_ascii_case(&level_name);
        if same_level {
            return;
        }
        let now = self.now();
        if let Some(p) = self.players.get_mut(&player_id) {
            if now - p.last_level_change_at < LEVEL_CHANGE_COOLDOWN_SECS {
                debug!(
                    player_id,
                    level = %level_name,
                    "ReportLevelChange gedrosselt (Cooldown 2,0 s)"
                );
                return;
            }
            p.last_level_change_at = now;
        }
        self.story.current_level = level_name.clone();
        self.story.reset_leader_motion();
        info!(
            leader = player_id,
            level = %level_name,
            ?position,
            "Gruppenleiter wechselte Story-Level — ziehe Gruppe nach"
        );
        let reason = format!(
            "[Story-Koop] Folge Gruppenleiter nach {level_name} … :: en: [Story Co-op] Following party leader to {level_name} …"
        );
        let members: Vec<(PlayerId, bool, bool)> = self
            .players
            .iter()
            .filter(|(pid, _)| **pid != player_id)
            .map(|(&pid, p)| (pid, p.life.is_dead(), p.in_cinematic()))
            .collect();
        for (idx, (pid, dead, in_cinematic)) in members.into_iter().enumerate() {
            if dead {
                continue;
            }
            let dest = story::offset_around_leader(position, yaw, idx);
            if in_cinematic {
                self.story.defer_member_tether(pid, dest, yaw);
                continue;
            }
            self.map.start_grace(pid, dest, now);
            self.send(
                pid,
                ServerMessage::ChangeLevel {
                    level_name: level_name.clone(),
                    position: dest,
                    yaw,
                    reason: reason.clone(),
                },
            );
        }
    }

    /// Zieht alle zurückgebliebenen Gruppenmitglieder an den Dungeon-/Missionsort des Gruppenleiters.
    fn tether_party_to_leader(&mut self, leader_pos: Vec3, leader_yaw: f32, force_all: bool) {
        let Some(leader_id) = self.story.leader_id else {
            return;
        };
        let reason = "[Story-Koop] Folge Gruppenleiter in Missionsbereich … :: en: [Story Co-op] Following party leader into mission area …";
        let members: Vec<(PlayerId, Option<Vec3>, bool, bool)> = self
            .players
            .iter()
            .filter(|(pid, _)| **pid != leader_id)
            .map(|(&pid, p)| (pid, p.position(), p.life.is_dead(), p.in_cinematic()))
            .collect();

        let mut slot = 0usize;
        for (pid, pos_opt, dead, in_cinematic) in members {
            if dead {
                continue;
            }
            let far = match pos_opt {
                Some(p) => {
                    let threshold = if force_all {
                        300.0
                    } else {
                        story::StoryTracker::TETHER_REQUIRED_DIST_CM
                    };
                    p.distance(leader_pos) > threshold
                }
                None => force_all,
            };
            if !far {
                continue;
            }
            let dest = story::offset_around_leader(leader_pos, leader_yaw, slot);
            slot += 1;
            if in_cinematic {
                self.story.defer_member_tether(pid, dest, leader_yaw);
                continue;
            }
            let _ = self.teleport_player(pid, dest, leader_yaw, reason);
        }
    }

    fn host_npc_states(
        &mut self,
        player_id: PlayerId,
        tick: u64,
        states: Vec<arcantia_protocol::EntityState>,
    ) {
        if self.host_npc_owner != Some(player_id) {
            return;
        }
        if self.host_npc_last_tick.is_some_and(|prev| tick <= prev) {
            return;
        }
        self.host_npc_last_tick = Some(tick);

        let mut valid = Vec::with_capacity(states.len());
        for st in states {
            if !validate::host_npc_state(&st) {
                continue;
            }
            if let Some(info) = self.host_npcs.get_mut(&st.entity) {
                info.position = st.position;
                info.yaw = st.yaw;
                valid.push(st);
            }
        }
        if valid.is_empty() {
            return;
        }
        let radius = self.host_npc_broadcast_radius();
        for (&pid, p) in &self.players {
            if pid == player_id {
                continue;
            }
            let Some(p_pos) = p.position().or(p.spawn.map(|s| s.position)) else {
                continue;
            };
            let nearby: Vec<arcantia_protocol::EntityState> = valid
                .iter()
                .copied()
                .filter(|st| st.position.distance(p_pos) <= radius)
                .collect();
            if nearby.is_empty() {
                continue;
            }
            let dg = ServerDatagram::Entities(EntitySnapshot {
                tick: self.tick,
                entities: nearby,
            });
            match arcantia_net::client::send_datagram(&p.connection, &dg) {
                Ok(()) => self.metrics.datagrams += 1,
                Err(e) => debug!(player_id = pid, error = %e, "host-npc datagram failed"),
            }
        }
    }

    fn take_metrics(&mut self) -> WorldMetrics {
        let m = std::mem::take(&mut self.metrics);
        // O total de desconexões não zera entre consultas.
        self.metrics.slow_disconnects = m.slow_disconnects;
        WorldMetrics {
            players: self.players.len(),
            entities_alive: self.entities.iter().filter(|e| e.alive()).count(),
            entities_total: self.entities.len(),
            tick: self.tick,
            tick_avg_ms: if m.tick_count == 0 {
                0.0
            } else {
                (m.tick_sum_ms / m.tick_count as f64) as f32
            },
            tick_max_ms: m.tick_max_ms,
            datagrams_sent: m.datagrams,
            messages_sent: m.messages,
            slow_disconnects: m.slow_disconnects,
            uptime_secs: self.started.elapsed().as_secs(),
        }
    }

    fn online_players(&self) -> Vec<OnlinePlayer> {
        self.players
            .iter()
            .map(|(&player_id, p)| OnlinePlayer {
                player_id,
                account_id: p.account_id,
                nickname: p.info.nickname.clone(),
                house: p.info.appearance.house,
                position: p.position(),
                online_secs: p.joined_at.elapsed().as_secs(),
            })
            .collect()
    }

    fn status(&self) -> ServerStatus {
        ServerStatus {
            protocol_version: PROTOCOL_VERSION,
            server_name: self.config.name.clone(),
            motd: self.config.motd.clone(),
            players_online: u16::try_from(self.players.len()).unwrap_or(u16::MAX),
            max_players: self.config.max_players,
            game_port: self.game_port,
            registration_open: self.config.registration_open,
            invite_required: self.config.invite_required(),
            rules: self.config.rules(),
        }
    }

    fn join(&mut self, mut req: JoinRequest) -> Result<Joined, RejectReason> {
        // Mesma conta conectada (ex.: o jogo travou e a conexão antiga ainda não caiu):
        // a sessão nova vence.
        if let Some((&old_id, _)) = self
            .players
            .iter()
            .find(|(_, p)| p.account_id == req.account_id)
        {
            info!(
                player_id = old_id,
                account_id = req.account_id,
                "conta reconectou; derrubando a sessão antiga"
            );
            if let Some(old) = self.players.get(&old_id) {
                old.kick("sua conta entrou em outro lugar");
            }
            self.leave(old_id);
        }
        if self.players.len() >= usize::from(self.config.max_players) {
            return Err(RejectReason::ServerFull {
                max_players: self.config.max_players,
            });
        }

        let departed = self.departed.remove(&req.account_id);
        if let Some(d) = &departed {
            req.progress = d.progress;
            req.inventory = d.inventory.clone();
            if let Some(look) = &d.look {
                req.character.appearance.gender = d.gender;
                req.character.look = Some(look.clone());
            }
            if let Some(outfit) = &d.outfit {
                req.outfit = Some(outfit.clone());
            }
            req.spell_slots = d.spell_slots.clone();
            if !req.game_state_merged
                && let Some(state) = &d.game_state
            {
                req.game_state = Some(state.clone());
            }
            req.character.spawn = d.transform.or(req.character.spawn);
            req.waypoints.extend(d.waypoints.iter().cloned());
        }
        // Personagem novo (sem posição gravada): começa no nascimento padrão do mapa, se houver.
        if req.character.spawn.is_none() {
            req.character.spawn = self.map.default_spawn();
        }
        let touched = departed.as_ref().is_some_and(|d| d.touched);
        let spawn = req.character.spawn;

        // A curva de níveis (ou o nível máximo) pode ter mudado desde a última gravação.
        let stored_level = req.progress.level;
        if req.progress.sync_level(&self.config.gameplay.curve()) {
            info!(
                account_id = req.account_id,
                antes = stored_level,
                agora = req.progress.level,
                "nível recalculado pela curva atual"
            );
            self.persist(PersistCmd::SaveProgress {
                account_id: req.account_id,
                progress: req.progress,
            });
        }

        let player_id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let saved_outfit = req.outfit.clone();
        let saved_spell_slots = req.spell_slots.clone();
        let saved_game_state = req.game_state.clone();
        let has_game_state = saved_game_state.is_some();
        let info = PlayerInfo {
            player_id,
            nickname: req.username.clone(),
            appearance: req.character.appearance.clone(),
            look: req.character.look.clone(),
            outfit: req.outfit,
        };
        let max_health = combat::max_health(&self.config.gameplay, req.progress.level);
        let (life, cooldowns, death_position) = match departed {
            Some(d) => (d.life, d.cooldowns, d.death_position),
            None => (Life::new(max_health), Cooldowns::default(), None),
        };
        let defeated = life.is_dead();

        let (players, roster_rest) = split_roster(
            self.players.values().map(|p| p.info.clone()).collect(),
            WELCOME_ROSTER_MAX,
        );
        let leader_changed = self.story.on_player_joined(player_id, req.account_id);
        let joining_name = req.username.clone();
        let party_story = self.story.party_state(|pid| {
            if pid == player_id {
                Some(joining_name.as_str())
            } else {
                self.players.get(&pid).map(|p| p.info.nickname.as_str())
            }
        });
        let welcome = Welcome {
            player_id,
            nickname: req.username,
            server_name: self.config.name.clone(),
            motd: self.config.motd.clone(),
            tick_rate: self.config.tick_rate,
            players,
            character: req.character,
            rules: self.config.rules(),
            vitals: life.vitals,
            level: req.progress.level,
            experience: req.progress.experience,
            inventory: req.inventory.clone(),
            spells: self.spells.clone(),
            world_time: self.clock.at(self.now()),
            items: self.items.clone(),
            game_unlocks: self.effective_game_unlocks(),
            spell_slots: saved_spell_slots.clone(),
            has_game_state,
            party_story: party_story.clone(),
        };

        info!(player_id, account_id = req.account_id, nickname = %info.nickname, client = %req.client_version, "jogador entrou");
        self.broadcast(ServerMessage::PlayerJoined(info.clone()), None);
        self.players.insert(
            player_id,
            Player {
                account_id: req.account_id,
                role: req.role,
                info,
                connection: req.connection,
                outbound: req.outbound,
                state: None,
                login_saved: false,
                joined_at: Instant::now(),
                progress: req.progress,
                life,
                death_position,
                cooldowns,
                inventory: req.inventory,
                known: BTreeSet::new(),
                known_host_npcs: BTreeSet::new(),
                touched,
                spawn,
                spell_slots: saved_spell_slots,
                game_state: saved_game_state.clone(),
                outfit_dirty: false,
                slots_dirty: false,
                game_state_dirty: false,
                last_outfit_at: -10.0,
                last_slots_at: -10.0,
                story_delta_window: (-10.0, 0),
                last_level_change_at: -10.0,
            },
        );
        self.map_join(player_id, req.account_id, req.waypoints);
        if let Some(state) = saved_game_state {
            self.send_game_state_chunks(player_id, &state);
        }
        if let Some(outfit) = saved_outfit {
            self.send(player_id, ServerMessage::PlayerOutfit { player_id, outfit });
        }
        if leader_changed {
            if self.story.mode.is_vanilla()
                && self.host_npc_owner.is_some()
                && self.host_npc_owner != self.story.leader_id
            {
                let prev = self.host_npc_owner;
                self.clear_host_npcs(prev);
            }
            self.persist_party_story();
            self.broadcast(
                ServerMessage::PartyStoryUpdated(party_story),
                Some(player_id),
            );
        }
        if self.story.mode.is_vanilla() && self.story.leader_id != Some(player_id) {
            for batch in self.story.catch_up_deltas() {
                self.send(player_id, ServerMessage::ApplyStoryDelta(batch));
            }
        }
        if self.host_npc_owner.is_some_and(|owner| owner != player_id) && !self.host_npcs.is_empty()
        {
            self.sync_host_npcs_for_player(player_id);
        }
        if defeated {
            // Voltou ainda derrotado: o cliente mostra a derrota e pede para reaparecer.
            self.send(
                player_id,
                ServerMessage::Died {
                    actor: Actor::Player(player_id),
                    killer: None,
                },
            );
        }
        if let Some(view) = self.player_view(player_id) {
            self.emit(ModEvent::PlayerJoin(view));
        }
        let cutoff = self.config.chat.cutoff(crate::now_unix());
        Ok(Joined {
            welcome,
            roster_rest,
            chat_history: self.chat_history.since(cutoff),
        })
    }

    fn leave(&mut self, player_id: PlayerId) {
        if let Some(view) = self.player_view(player_id) {
            self.emit(ModEvent::PlayerLeave(view));
        }
        let waypoints = self.map_leave(player_id);
        self.on_duel_player_left(player_id);
        if self.host_npc_owner == Some(player_id) {
            self.clear_host_npcs(Some(player_id));
        }
        if let Some(player) = self.players.remove(&player_id) {
            info!(player_id, nickname = %player.info.nickname, "jogador saiu");
            self.persist_player(&player, SaveReason::Logout);
            self.departed.insert(
                player.account_id,
                Departed {
                    left_at: self.now(),
                    touched: player.touched,
                    transform: player
                        .transform()
                        .filter(validate::saved_transform)
                        .or(player.spawn),
                    gender: player.info.appearance.gender,
                    look: player.info.look,
                    outfit: player.info.outfit,
                    spell_slots: player.spell_slots,
                    game_state: player.game_state,
                    progress: player.progress,
                    inventory: player.inventory,
                    life: player.life,
                    cooldowns: player.cooldowns,
                    death_position: player.death_position,
                    waypoints,
                },
            );
            self.broadcast(ServerMessage::PlayerLeft { player_id }, None);
            let remaining: Vec<(PlayerId, AccountId)> = self
                .players
                .iter()
                .map(|(&pid, p)| (pid, p.account_id))
                .collect();
            if self.story.on_player_left(player_id, remaining.into_iter()) {
                self.persist_party_story();
                let party = self.current_party_story();
                self.broadcast(ServerMessage::PartyStoryUpdated(party), None);
            }
        }
    }

    fn persist(&self, cmd: PersistCmd) {
        if let Err(e) = self.persist.try_send(cmd) {
            warn!(cmd = ?e.into_inner(), "fila de persistência cheia; gravação perdida");
        }
    }

    /// Visual gravado no banco. Pela conta: a gravação pode terminar depois de uma reconexão.
    fn look_saved(&mut self, account_id: AccountId, gender: Gender, look: CharacterLook) {
        let online = self
            .players
            .iter_mut()
            .find(|(_, p)| p.account_id == account_id);
        if let Some((&id, player)) = online {
            player.info.appearance.gender = gender;
            player.info.look = Some(look);
            let info = player.info.clone();
            self.broadcast(ServerMessage::PlayerUpdated(info), Some(id));
        } else if let Some(d) = self.departed.get_mut(&account_id) {
            d.gender = gender;
            d.look = Some(look);
        }
    }

    /// Aktualisiert die aktuell getragene Kleidung (inkl. Transmog & Kapuze) eines Spielers,
    /// speichert sie dauerhaft in der Datenbank und verteilt Änderungen an alle anderen Spieler.
    fn update_outfit(&mut self, player_id: PlayerId, outfit: arcantia_protocol::CharacterOutfit) {
        let now = self.now();
        let Some(player) = self.players.get_mut(&player_id) else {
            return;
        };
        if player.info.outfit.as_ref() == Some(&outfit) {
            return;
        }
        player.info.outfit = Some(outfit.clone());
        if now - player.last_outfit_at < OUTFIT_UPDATE_MIN_INTERVAL_SECS {
            player.outfit_dirty = true;
            return;
        }
        player.last_outfit_at = now;
        player.outfit_dirty = false;
        let account_id = player.account_id;
        let active = outfit.pieces.iter().filter(|p| !p.piece.is_empty()).count();
        info!(
            player_id,
            account_id,
            pieces = outfit.pieces.len(),
            active,
            "Spieler-Outfit aktualisiert und gespeichert"
        );
        self.persist(PersistCmd::SaveOutfit {
            account_id,
            outfit: outfit.clone(),
        });
        self.broadcast(
            ServerMessage::PlayerOutfit { player_id, outfit },
            Some(player_id),
        );
    }

    /// Speichert eine geänderte Zauber-Slot-Belegung dauerhaft in der Server-DB (v9).
    fn update_spell_slots(
        &mut self,
        player_id: PlayerId,
        mut slots: Vec<arcantia_protocol::SavedSpellSlot>,
    ) {
        let now = self.now();
        let Some(player) = self.players.get_mut(&player_id) else {
            return;
        };
        slots.sort();
        if player.spell_slots == slots {
            return;
        }
        player.spell_slots = slots.clone();
        if now - player.last_slots_at < SPELL_SLOTS_UPDATE_MIN_INTERVAL_SECS {
            player.slots_dirty = true;
            return;
        }
        player.last_slots_at = now;
        player.slots_dirty = false;
        let account_id = player.account_id;
        info!(
            player_id,
            account_id,
            count = slots.len(),
            "Spieler-Zauber-Slots in Server-DB gespeichert"
        );
        self.persist(PersistCmd::SaveSpellSlots { account_id, slots });
    }

    /// Speichert einen vollständigen komprimierten Hogwarts-Legacy-Spielstand in der Server-DB (v9).
    fn update_game_state(&mut self, player_id: PlayerId, state: StoredGameState) {
        let Some(player) = self.players.get_mut(&player_id) else {
            return;
        };
        if player
            .game_state
            .as_ref()
            .is_some_and(|prev| prev.sha256 == state.sha256)
        {
            return;
        }
        let account_id = player.account_id;
        info!(
            player_id,
            account_id,
            bytes = state.data.len(),
            "Spieler-Vollspielstand in Server-DB gespeichert"
        );
        player.game_state = Some(state.clone());
        player.game_state_dirty = false;
        self.persist(PersistCmd::SaveGameState { account_id, state });
    }

    /// Sendet einen gespeicherten komprimierten Spielstand in 64-KiB-Chunks an den beitretenden Spieler.
    fn send_game_state_chunks(&mut self, player_id: PlayerId, state: &StoredGameState) {
        use arcantia_protocol::GAME_STATE_CHUNK_MAX;

        if state.data.is_empty() {
            return;
        }
        let chunks: Vec<&[u8]> = state.data.chunks(GAME_STATE_CHUNK_MAX).collect();
        let Ok(total_chunks) = u16::try_from(chunks.len()) else {
            warn!(player_id, chunks = chunks.len(), "Spielstand hat zu viele Chunks");
            return;
        };
        let Ok(total_len) = u32::try_from(state.data.len()) else {
            warn!(player_id, len = state.data.len(), "Spielstand zu groß");
            return;
        };
        for (idx, part) in chunks.into_iter().enumerate() {
            self.send(
                player_id,
                ServerMessage::GameStateChunk {
                    transfer_id: 1,
                    chunk_index: idx as u16,
                    total_chunks,
                    total_len,
                    sha256: state.sha256,
                    data: part.to_vec(),
                },
            );
        }
        info!(
            player_id,
            bytes = total_len,
            chunks = total_chunks,
            "gespeicherten Vollspielstand an Spieler gesendet"
        );
    }

    fn persist_gains(&self, account_id: AccountId, progress: Progress, inventory: &Inventory) {
        self.persist(PersistCmd::SaveProgress {
            account_id,
            progress,
        });
        self.persist(PersistCmd::SaveInventory {
            account_id,
            inventory: inventory.clone(),
        });
    }

    /// Esquece quem saiu há muito tempo, garantindo antes que o que ganhou está gravado.
    fn forget_departed(&mut self, now: f64) {
        let mut departed = std::mem::take(&mut self.departed);
        departed.retain(|&account_id, d| {
            let keep = now - d.left_at < self.departed_secs;
            if !keep && d.touched {
                self.persist_gains(account_id, d.progress, &d.inventory);
            }
            keep
        });
        self.departed = departed;
    }

    fn persist_player(&self, player: &Player, reason: SaveReason) {
        self.persist_transform(player, reason);
        if player.touched {
            self.persist_gains(player.account_id, player.progress, &player.inventory);
        }
        if player.outfit_dirty
            && let Some(outfit) = &player.info.outfit
        {
            self.persist(PersistCmd::SaveOutfit {
                account_id: player.account_id,
                outfit: outfit.clone(),
            });
        }
        if player.slots_dirty {
            self.persist(PersistCmd::SaveSpellSlots {
                account_id: player.account_id,
                slots: player.spell_slots.clone(),
            });
        }
        if player.game_state_dirty
            && let Some(state) = &player.game_state
        {
            self.persist(PersistCmd::SaveGameState {
                account_id: player.account_id,
                state: state.clone(),
            });
        }
    }

    fn persist_transform(&self, player: &Player, reason: SaveReason) {
        if !self.policy.enabled(reason) {
            return;
        }
        let Some(transform) = player.transform() else {
            return;
        };
        if !validate::saved_transform(&transform) {
            return;
        }
        self.persist(PersistCmd::SaveTransform {
            account_id: player.account_id,
            transform,
            reason,
        });
    }

    fn save_all(&mut self, reason: SaveReason) {
        // Posições primeiro: XP e itens já foram gravados na hora em que mudaram, e o desligamento
        // tem prazo.
        for player in self.players.values() {
            self.persist_transform(player, reason);
        }
        for p in self.players.values().filter(|p| p.touched) {
            self.persist_gains(p.account_id, p.progress, &p.inventory);
        }
        let mut dirty_outfits = Vec::new();
        let mut dirty_slots = Vec::new();
        let mut dirty_states = Vec::new();
        for p in self.players.values_mut() {
            if p.outfit_dirty {
                p.outfit_dirty = false;
                if let Some(outfit) = &p.info.outfit {
                    dirty_outfits.push((p.account_id, outfit.clone()));
                }
            }
            if p.slots_dirty {
                p.slots_dirty = false;
                dirty_slots.push((p.account_id, p.spell_slots.clone()));
            }
            if p.game_state_dirty {
                p.game_state_dirty = false;
                if let Some(state) = &p.game_state {
                    dirty_states.push((p.account_id, state.clone()));
                }
            }
        }
        for (account_id, outfit) in dirty_outfits {
            self.persist(PersistCmd::SaveOutfit { account_id, outfit });
        }
        for (account_id, slots) in dirty_slots {
            self.persist(PersistCmd::SaveSpellSlots { account_id, slots });
        }
        for (account_id, state) in dirty_states {
            self.persist(PersistCmd::SaveGameState { account_id, state });
        }
        if reason == SaveReason::Shutdown {
            for (&account_id, d) in self.departed.iter().filter(|(_, d)| d.touched) {
                self.persist_gains(account_id, d.progress, &d.inventory);
            }
        }
        if !self.players.is_empty() {
            info!(
                players = self.players.len(),
                reason = reason.as_str(),
                "save dos jogadores"
            );
        }
    }

    fn update_state(&mut self, player_id: PlayerId, state: PlayerState) {
        let now = self.now();
        let Some(player) = self.players.get_mut(&player_id) else {
            return;
        };
        // Datagramas podem chegar fora de ordem: só aceitamos sequências mais novas.
        if player.state.is_some_and(|prev| prev.seq >= state.seq) {
            return;
        }
        if let Err(why) = validate::player_state(&state) {
            debug!(player_id, why, "estado descartado");
            return;
        }
        // Logo depois de um teleporte, estados com a posição de antes ainda chegam: são ignorados
        // até o cliente confirmar o destino (ver `map::travel`).
        if !self.map.accept_state(player_id, state.position, now) {
            debug!(player_id, "estado de antes do teleporte descartado");
            return;
        }
        let had_state = player.state.is_some();
        let in_cinematic =
            state.flags & arcantia_protocol::state_flags::IN_CINEMATIC != 0;
        let pos = state.position;
        let yaw = state.rotation.yaw;
        player.state = Some(state);
        if !player.login_saved {
            player.login_saved = true;
            if let Some(player) = self.players.get(&player_id) {
                self.persist_player(player, SaveReason::Login);
            }
        }
        if !had_state {
            self.sync_host_npcs_for_player(player_id);
        }
        match self
            .story
            .observe_player_motion(player_id, pos, yaw, in_cinematic, now)
        {
            story::MotionTrigger::None => {}
            story::MotionTrigger::LeaderDungeonJump { pos, yaw } => {
                info!(
                    leader = player_id,
                    ?pos,
                    "Gruppenleiter betrat Story-Dungeon/Missionsbereich — ziehe Gruppe automatisch nach"
                );
                self.tether_party_to_leader(pos, yaw, false);
            }
            story::MotionTrigger::DeferredMemberTether {
                player_id: member_id,
                pos: dest,
                yaw: dest_yaw,
            } => {
                let reason = "[Story-Koop] Nach Zwischensequenz zum Gruppenleiter aufgeschlossen :: en: [Story Co-op] Joined party leader after cutscene";
                let _ = self.teleport_player(member_id, dest, dest_yaw, reason);
            }
        }
    }

    /// Chat global: confere o limite de envio e o texto, separa os `/comandos` e passa pelos mods
    /// que ouvem o chat (ver [`mods`]).
    fn chat(&mut self, player_id: PlayerId, text: &str) {
        let now = self.now();
        let Some(player) = self.players.get(&player_id) else {
            return;
        };
        let guard = self.chat_guards.entry(player.account_id).or_default();
        // O limite vem antes: texto inválido também gasta a cota (e rende no máximo um aviso).
        let refused = match guard.check(now, &self.config.chat) {
            Flood::Allowed => validate::chat(text).map_err(|why| Some(format!("Chat: {why}."))),
            Flood::Refused { wait_secs, warn } => Err(warn.then(|| {
                format!("Você está enviando mensagens rápido demais. Espere {wait_secs} s.")
            })),
        };
        let text = match refused {
            Ok(text) => text,
            Err(notice) => {
                debug!(player_id, motivo = notice.as_deref(), "chat recusado");
                if let Some(text) = notice {
                    self.send(player_id, ServerMessage::Notice { text });
                }
                return;
            }
        };
        if self.handle_coop_command(player_id, &text, now) {
            return;
        }
        if !self.mod_command(player_id, &text) {
            self.hold_chat(player_id, text, now);
        }
    }

    /// Eingebaute Koop-Chat-Befehle (`/geben`, `/duell`). Gibt `true` zurück, wenn behandelt.
    fn handle_coop_command(&mut self, player_id: PlayerId, text: &str, now: f64) -> bool {
        if let Some(cmd) = coop::parse_give_command(text) {
            self.exec_give_command(player_id, cmd);
            return true;
        }
        if let Some(cmd) = coop::parse_duel_command(text) {
            self.exec_duel_command(player_id, cmd, now);
            return true;
        }
        if let Some(cmd) = story::parse_story_command(text) {
            self.exec_story_command(player_id, cmd);
            return true;
        }
        false
    }

    fn current_party_story(&self) -> arcantia_protocol::PartyStoryState {
        self.story
            .party_state(|pid| self.players.get(&pid).map(|p| p.info.nickname.as_str()))
    }

    fn persist_party_story(&self) {
        self.persist(PersistCmd::SavePartyStory {
            story: self.story.to_stored(),
            default_mode: self.config.gameplay.story_mode,
        });
    }

    fn report_story_delta(
        &mut self,
        player_id: PlayerId,
        delta: arcantia_protocol::StoryDelta,
    ) {
        if !self.story.mode.is_vanilla() || self.story.leader_id != Some(player_id) {
            return;
        }
        let now = self.now();
        if let Some(p) = self.players.get_mut(&player_id) {
            if now - p.story_delta_window.0 >= 1.0 {
                p.story_delta_window = (now, 0);
            }
            if p.story_delta_window.1 >= STORY_DELTA_MAX_PER_SEC {
                debug!(player_id, "ReportStoryDelta gedrosselt (max. 6/s)");
                return;
            }
            p.story_delta_window.1 += 1;
        }
        let Some(clean) = self.story.apply_leader_delta(delta) else {
            return;
        };
        let party_changed = clean.tracked_mission.is_some() || !clean.missions.is_empty();
        self.persist_party_story();
        self.broadcast(ServerMessage::ApplyStoryDelta(clean), Some(player_id));
        if party_changed {
            let party = self.current_party_story();
            self.broadcast(ServerMessage::PartyStoryUpdated(party), None);
        }
    }

    fn can_manage_story(&self, player_id: PlayerId) -> bool {
        let Some(player) = self.players.get(&player_id) else {
            return false;
        };
        player.role == Role::Admin
            || self.config.mods.is_admin(&player.info.nickname)
            || self.story.leader_id.is_none()
            || self.story.leader_id == Some(player_id)
            || self.story.leader_account_id == Some(player.account_id)
    }

    fn exec_story_command(&mut self, player_id: PlayerId, cmd: story::StoryCommand) {
        use arcantia_protocol::StoryMode;
        use story::StoryCommand;

        match cmd {
            StoryCommand::Help => {
                self.send(
                    player_id,
                    ServerMessage::Notice {
                        text: "[Story-Koop] /story (Status) | /story an (Vanilla-Hauptstory) | /story aus (Freier Koop) | /story leader <Spieler> | /story sync | /story sammeln :: en: [Story Co-op] /story (status) | /story on (vanilla main story) | /story off (free co-op) | /story leader <player> | /story sync | /story gather".into(),
                    },
                );
            }
            StoryCommand::Status => {
                let mode_de = if self.story.mode.is_vanilla() {
                    "Vanilla-Hauptstory AKTIV"
                } else {
                    "Freier Koop-Modus"
                };
                let mode_en = if self.story.mode.is_vanilla() {
                    "Vanilla Main Story ACTIVE"
                } else {
                    "Free Co-op Mode"
                };
                let leader = self
                    .story
                    .leader_id
                    .and_then(|id| self.players.get(&id).map(|p| p.info.nickname.as_str()))
                    .unwrap_or("—");
                let mission = self.story.tracked_mission.as_deref().unwrap_or("—");
                let step = self
                    .story
                    .tracked_mission
                    .as_ref()
                    .and_then(|id| self.story.missions.get(id))
                    .map(|m| {
                        if !m.step_journal.is_empty() {
                            m.step_journal.as_str()
                        } else if !m.current_step.is_empty() {
                            m.current_step.as_str()
                        } else {
                            "—"
                        }
                    })
                    .unwrap_or("—");
                self.send(
                    player_id,
                    ServerMessage::Notice {
                        text: format!(
                            "[Story-Koop] {mode_de} | Gruppenleiter: {leader} | Mission: {mission} ({step}) :: en: [Story Co-op] {mode_en} | Party Leader: {leader} | Mission: {mission} ({step})"
                        ),
                    },
                );
            }
            StoryCommand::EnableVanilla => {
                if !self.can_manage_story(player_id) {
                    self.send(
                        player_id,
                        ServerMessage::Notice {
                            text: "[Story-Koop] Nur der Gruppenleiter oder ein Server-Admin darf den Story-Modus ändern. :: en: [Story Co-op] Only the party leader or a server admin can change the story mode.".into(),
                        },
                    );
                    return;
                }
                self.story.mode = StoryMode::VanillaStory;
                self.sync_mods_paused();
                if self.story.leader_id.is_none()
                    && let Some(p) = self.players.get(&player_id)
                {
                    self.story.set_leader(player_id, p.account_id);
                }
                if self.host_npc_owner.is_some() && self.host_npc_owner != self.story.leader_id {
                    let prev = self.host_npc_owner;
                    self.clear_host_npcs(prev);
                }
                self.despawn_sandbox_entities_for_all();
                self.persist_party_story();
                let party = self.current_party_story();
                self.broadcast(ServerMessage::PartyStoryUpdated(party.clone()), None);
                let pids: Vec<PlayerId> = self.players.keys().copied().collect();
                let batches = self.story.catch_up_deltas();
                for pid in pids {
                    if Some(pid) != self.story.leader_id {
                        for batch in &batches {
                            self.send(pid, ServerMessage::ApplyStoryDelta(batch.clone()));
                        }
                    }
                }
                let leader_name = party.leader_name.as_deref().unwrap_or("Host");
                self.broadcast(
                    ServerMessage::Notice {
                        text: format!(
                            "[Story-Koop] Vanilla-Hauptstory aktiviert! Gruppenleiter: {leader_name} :: en: [Story Co-op] Vanilla main story enabled! Party Leader: {leader_name}"
                        ),
                    },
                    None,
                );
            }
            StoryCommand::DisableVanilla => {
                if !self.can_manage_story(player_id) {
                    self.send(
                        player_id,
                        ServerMessage::Notice {
                            text: "[Story-Koop] Nur der Gruppenleiter oder ein Server-Admin darf den Story-Modus ändern. :: en: [Story Co-op] Only the party leader or a server admin can change the story mode.".into(),
                        },
                    );
                    return;
                }
                self.story.mode = StoryMode::FreeCoop;
                self.sync_mods_paused();
                if self.host_npc_owner.is_some() {
                    let prev = self.host_npc_owner;
                    self.clear_host_npcs(prev);
                }
                let now = self.now();
                self.update_visibility(now);
                self.persist_party_story();
                let party = self.current_party_story();
                self.broadcast(ServerMessage::PartyStoryUpdated(party), None);
                self.broadcast(
                    ServerMessage::Notice {
                        text: "[Story-Koop] Freier Koop-Modus aktiviert (Server-Questreihe aktiv). :: en: [Story Co-op] Free co-op mode enabled (server questline active).".into(),
                    },
                    None,
                );
            }
            StoryCommand::SetLeader(query) => {
                if !self.can_manage_story(player_id) {
                    self.send(
                        player_id,
                        ServerMessage::Notice {
                            text: "[Story-Koop] Nur der Gruppenleiter oder ein Server-Admin darf den Gruppenleiter wechseln. :: en: [Story Co-op] Only the party leader or a server admin can change the party leader.".into(),
                        },
                    );
                    return;
                }
                let candidates = self
                    .players
                    .iter()
                    .map(|(&pid, p)| (pid, p.info.nickname.as_str()));
                match coop::resolve_player_name(&query, candidates) {
                    Ok(target_pid) => {
                        if let Some(target) = self.players.get(&target_pid) {
                            let target_acc = target.account_id;
                            let target_name = target.info.nickname.clone();
                            self.story.set_leader(target_pid, target_acc);
                            if self.host_npc_owner.is_some()
                                && self.host_npc_owner != Some(target_pid)
                            {
                                let prev = self.host_npc_owner;
                                self.clear_host_npcs(prev);
                            }
                            self.persist_party_story();
                            let party = self.current_party_story();
                            self.broadcast(ServerMessage::PartyStoryUpdated(party), None);
                            self.broadcast(
                                ServerMessage::Notice {
                                    text: format!(
                                        "[Story-Koop] Neuer Gruppenleiter für die Story: {target_name} :: en: [Story Co-op] New story party leader: {target_name}"
                                    ),
                                },
                                None,
                            );
                        }
                    }
                    Err(coop::ResolveErr::NotFound) => {
                        self.send(
                            player_id,
                            ServerMessage::Notice {
                                text: format!(
                                    "[Story-Koop] Spieler „{query}“ nicht gefunden. :: en: [Story Co-op] Player \"{query}\" not found."
                                ),
                            },
                        );
                    }
                    Err(coop::ResolveErr::Ambiguous(list)) => {
                        let names = list.join(", ");
                        self.send(
                            player_id,
                            ServerMessage::Notice {
                                text: format!(
                                    "[Story-Koop] Name mehrdeutig ({names}). :: en: [Story Co-op] Ambiguous name ({names})."
                                ),
                            },
                        );
                    }
                }
            }
            StoryCommand::SyncNow => {
                if !self.story.mode.is_vanilla() {
                    self.send(
                        player_id,
                        ServerMessage::Notice {
                            text: "[Story-Koop] Vanilla-Story ist aktuell aus (/story an). :: en: [Story Co-op] Vanilla story is currently off (/story on).".into(),
                        },
                    );
                    return;
                }
                let batches = self.story.catch_up_deltas();
                if self.story.leader_id == Some(player_id) {
                    let pids: Vec<PlayerId> = self.players.keys().copied().collect();
                    for pid in pids {
                        if pid != player_id {
                            for b in &batches {
                                self.send(pid, ServerMessage::ApplyStoryDelta(b.clone()));
                            }
                        }
                    }
                } else {
                    for b in batches {
                        self.send(player_id, ServerMessage::ApplyStoryDelta(b));
                    }
                }
                self.send(
                    player_id,
                    ServerMessage::Notice {
                        text: "[Story-Koop] Missionsstand synchronisiert. :: en: [Story Co-op] Mission progress synchronized.".into(),
                    },
                );
            }
            StoryCommand::GatherParty => {
                if !self.story.mode.is_vanilla() {
                    self.send(
                        player_id,
                        ServerMessage::Notice {
                            text: "[Story-Koop] Vanilla-Story ist aktuell aus (/story an). :: en: [Story Co-op] Vanilla story is currently off (/story on).".into(),
                        },
                    );
                    return;
                }
                let Some(leader_id) = self.story.leader_id else {
                    return;
                };
                let Some(leader) = self.players.get(&leader_id) else {
                    return;
                };
                if leader.life.is_dead() {
                    self.send(
                        player_id,
                        ServerMessage::Notice {
                            text: "[Story-Koop] Gruppenleiter ist besiegt — Sammeln aktuell nicht möglich. :: en: [Story Co-op] Party leader is defeated — cannot gather right now.".into(),
                        },
                    );
                    return;
                }
                if leader.in_cinematic() {
                    self.send(
                        player_id,
                        ServerMessage::Notice {
                            text: "[Story-Koop] Gruppenleiter schaut gerade eine Zwischensequenz — bitte kurz warten. :: en: [Story Co-op] Party leader is in a cutscene — please wait a moment.".into(),
                        },
                    );
                    return;
                }
                let Some((l_pos, l_yaw)) = leader
                    .state
                    .map(|s| (s.position, s.rotation.yaw))
                    .filter(|(pos, _)| pos.distance(Vec3::ZERO) >= 500.0)
                else {
                    self.send(
                        player_id,
                        ServerMessage::Notice {
                            text: "[Story-Koop] Gültige Position des Gruppenleiters noch nicht verfügbar. :: en: [Story Co-op] Valid party leader position not available yet.".into(),
                        },
                    );
                    return;
                };
                if player_id == leader_id {
                    self.tether_party_to_leader(l_pos, l_yaw, true);
                } else {
                    let dest = story::offset_around_leader(l_pos, l_yaw, player_id as usize);
                    if self.players.get(&player_id).is_some_and(Player::in_cinematic) {
                        self.story.defer_member_tether(player_id, dest, l_yaw);
                        self.send(
                            player_id,
                            ServerMessage::Notice {
                                text: "[Story-Koop] Nachzug vorgemerkt (wird nach deiner Zwischensequenz ausgeführt). :: en: [Story Co-op] Gather queued (will run after your cutscene).".into(),
                            },
                        );
                    } else {
                        let _ = self.teleport_player(
                            player_id,
                            dest,
                            l_yaw,
                            "[Story-Koop] Zum Gruppenleiter aufgeschlossen :: en: [Story Co-op] Gathered at party leader",
                        );
                    }
                }
            }
        }
    }

    fn resolve_other_player(
        &self,
        sender: PlayerId,
        query: Option<&str>,
    ) -> Result<PlayerId, String> {
        let others: Vec<(PlayerId, &str)> = self
            .players
            .iter()
            .filter(|(id, _)| **id != sender)
            .map(|(&id, p)| (id, p.info.nickname.as_str()))
            .collect();
        if others.is_empty() {
            return Err("Es ist gerade kein anderer Spieler online.".to_owned());
        }
        match query {
            None => {
                if others.len() == 1 {
                    Ok(others[0].0)
                } else {
                    let names: Vec<&str> = others.iter().map(|(_, n)| *n).collect();
                    Err(format!(
                        "Bitte gib den Spielernamen an (online: {}).",
                        names.join(", ")
                    ))
                }
            }
            Some(q) => match coop::resolve_player_name(q, others.into_iter()) {
                Ok(id) => Ok(id),
                Err(coop::ResolveErr::NotFound) => {
                    Err(format!("Spieler „{q}“ ist nicht online."))
                }
                Err(coop::ResolveErr::Ambiguous(list)) => Err(format!(
                    "Spielername „{q}“ ist mehrdeutig: {}.",
                    list.join(", ")
                )),
            },
        }
    }

    fn exec_give_command(&mut self, sender_id: PlayerId, cmd: coop::GiveCommand) {
        let send_notice = |w: &mut Self, to: PlayerId, msg: String| {
            w.send(to, ServerMessage::Notice { text: msg });
        };
        match cmd {
            coop::GiveCommand::Help => {
                send_notice(
                    self,
                    sender_id,
                    "[Übergabe] /geben <Spieler> <Menge> gold  |  /geben <Spieler> <Item> [Menge]"
                        .to_owned(),
                );
            }
            coop::GiveCommand::Invalid(msg) => {
                send_notice(self, sender_id, format!("[Übergabe] {msg}"));
            }
            coop::GiveCommand::Gold { target, amount } => {
                let target_id = match self.resolve_other_player(sender_id, Some(&target)) {
                    Ok(id) => id,
                    Err(msg) => {
                        send_notice(self, sender_id, format!("[Übergabe] {msg}"));
                        return;
                    }
                };
                let (sender_dead, sender_gold, sender_name) = match self.players.get(&sender_id) {
                    Some(p) => (p.life.is_dead(), p.inventory.gold, p.info.nickname.clone()),
                    None => return,
                };
                let (target_dead, target_gold, target_name) = match self.players.get(&target_id) {
                    Some(p) => (p.life.is_dead(), p.inventory.gold, p.info.nickname.clone()),
                    None => return,
                };
                if sender_dead || target_dead {
                    send_notice(
                        self,
                        sender_id,
                        "[Übergabe] Beide Spieler müssen am Leben sein.".to_owned(),
                    );
                    return;
                }
                if sender_gold < amount {
                    send_notice(
                        self,
                        sender_id,
                        format!(
                            "[Übergabe] Nicht genug Gold (du hast {sender_gold} Gold, benötigt: {amount})."
                        ),
                    );
                    return;
                }
                if target_gold.saturating_add(amount) > economy::MAX_GOLD {
                    send_notice(
                        self,
                        sender_id,
                        format!("[Übergabe] {target_name} kann nicht so viel Gold tragen."),
                    );
                    return;
                }
                // Atomare Übergabe: erst abziehen, dann gutschreiben, beide speichern & informieren.
                if let Some(s) = self.players.get_mut(&sender_id) {
                    s.inventory.gold -= amount;
                    let inv = s.inventory.clone();
                    let acc = s.account_id;
                    self.persist(PersistCmd::SaveInventory {
                        account_id: acc,
                        inventory: inv.clone(),
                    });
                    self.send(sender_id, ServerMessage::Inventory(inv));
                }
                if let Some(t) = self.players.get_mut(&target_id) {
                    economy::add_gold(&mut t.inventory, amount);
                    let inv = t.inventory.clone();
                    let acc = t.account_id;
                    self.persist(PersistCmd::SaveInventory {
                        account_id: acc,
                        inventory: inv.clone(),
                    });
                    self.send(target_id, ServerMessage::Inventory(inv));
                }
                info!(sender_id, target_id, amount, "Gold an Mitspieler übergeben");
                send_notice(
                    self,
                    sender_id,
                    format!("[Übergabe] Du hast {amount} Gold an {target_name} übergeben."),
                );
                send_notice(
                    self,
                    target_id,
                    format!("[Übergabe] {sender_name} hat dir {amount} Gold gegeben."),
                );
            }
            coop::GiveCommand::Item {
                target,
                item,
                quantity,
            } => {
                let target_id = match self.resolve_other_player(sender_id, Some(&target)) {
                    Ok(id) => id,
                    Err(msg) => {
                        send_notice(self, sender_id, format!("[Übergabe] {msg}"));
                        return;
                    }
                };
                let def = match coop::resolve_item(&item, &self.content.items) {
                    Ok(d) => d.clone(),
                    Err(coop::ResolveErr::NotFound) => {
                        send_notice(
                            self,
                            sender_id,
                            format!("[Übergabe] Unbekanntes Item „{item}“."),
                        );
                        return;
                    }
                    Err(coop::ResolveErr::Ambiguous(list)) => {
                        send_notice(
                            self,
                            sender_id,
                            format!(
                                "[Übergabe] Item „{item}“ ist mehrdeutig: {}.",
                                list.join(", ")
                            ),
                        );
                        return;
                    }
                };
                let (sender_dead, have, sender_name) = match self.players.get(&sender_id) {
                    Some(p) => (
                        p.life.is_dead(),
                        economy::quantity(&p.inventory, &def.id),
                        p.info.nickname.clone(),
                    ),
                    None => return,
                };
                let (target_dead, space, target_name) = match self.players.get(&target_id) {
                    Some(p) => (
                        p.life.is_dead(),
                        economy::space_for(&p.inventory, &def.id, def.max_stack),
                        p.info.nickname.clone(),
                    ),
                    None => return,
                };
                if sender_dead || target_dead {
                    send_notice(
                        self,
                        sender_id,
                        "[Übergabe] Beide Spieler müssen am Leben sein.".to_owned(),
                    );
                    return;
                }
                if have < quantity {
                    send_notice(
                        self,
                        sender_id,
                        format!(
                            "[Übergabe] Du hast nur {have}× {} (benötigt: {quantity}).",
                            def.name
                        ),
                    );
                    return;
                }
                if space < quantity {
                    send_notice(
                        self,
                        sender_id,
                        format!(
                            "[Übergabe] {target_name} hat keinen Platz für {quantity}× {}.",
                            def.name
                        ),
                    );
                    return;
                }
                let took = self
                    .players
                    .get_mut(&sender_id)
                    .is_some_and(|s| economy::take(&mut s.inventory, &def.id, quantity));
                if !took {
                    return;
                }
                if let Some(s) = self.players.get(&sender_id) {
                    let inv = s.inventory.clone();
                    self.persist(PersistCmd::SaveInventory {
                        account_id: s.account_id,
                        inventory: inv.clone(),
                    });
                    self.send(sender_id, ServerMessage::Inventory(inv));
                }
                if let Some(t) = self.players.get_mut(&target_id) {
                    economy::add(&mut t.inventory, &def.id, quantity, def.max_stack);
                    let inv = t.inventory.clone();
                    let acc = t.account_id;
                    self.persist(PersistCmd::SaveInventory {
                        account_id: acc,
                        inventory: inv.clone(),
                    });
                    self.send(target_id, ServerMessage::Inventory(inv));
                }
                info!(
                    sender_id,
                    target_id,
                    item = %def.id,
                    quantity,
                    "Item an Mitspieler übergeben"
                );
                send_notice(
                    self,
                    sender_id,
                    format!(
                        "[Übergabe] Du hast {quantity}× {} an {target_name} übergeben.",
                        def.name
                    ),
                );
                send_notice(
                    self,
                    target_id,
                    format!(
                        "[Übergabe] {sender_name} hat dir {quantity}× {} gegeben.",
                        def.name
                    ),
                );
            }
        }
    }

    fn exec_duel_command(&mut self, player_id: PlayerId, cmd: coop::DuelCommand, now: f64) {
        match cmd {
            coop::DuelCommand::Help => {
                self.send(
                    player_id,
                    ServerMessage::Notice {
                        text: "[Duell] /duell [Spieler] | /duell ja | /duell nein | /duell aufgeben"
                            .to_owned(),
                    },
                );
            }
            coop::DuelCommand::Challenge(target_opt) => {
                let target_id = match self.resolve_other_player(player_id, target_opt.as_deref()) {
                    Ok(id) => id,
                    Err(msg) => {
                        self.send(
                            player_id,
                            ServerMessage::Notice {
                                text: format!("[Duell] {msg}"),
                            },
                        );
                        return;
                    }
                };
                let (c_dead, c_pos, c_name) = match self.players.get(&player_id) {
                    Some(p) => (p.life.is_dead(), p.position(), p.info.nickname.clone()),
                    None => return,
                };
                let (t_dead, t_pos, t_name) = match self.players.get(&target_id) {
                    Some(p) => (p.life.is_dead(), p.position(), p.info.nickname.clone()),
                    None => return,
                };
                if c_dead || t_dead {
                    self.send(
                        player_id,
                        ServerMessage::Notice {
                            text: "[Duell] Beide Spieler müssen am Leben sein.".to_owned(),
                        },
                    );
                    return;
                }
                if let (Some(a), Some(b)) = (c_pos, t_pos)
                    && a.distance(b) > coop::DUEL_START_MAX_DIST_CM
                {
                    let m = (a.distance(b) / 100.0).round() as u32;
                    self.send(
                        player_id,
                        ServerMessage::Notice {
                            text: format!(
                                "[Duell] {t_name} ist zu weit entfernt ({m} m, max. 60 m). Kommt näher zusammen!"
                            ),
                        },
                    );
                    return;
                }
                match self.duels.invite(player_id, target_id, now) {
                    Ok(()) => {
                        self.send(
                            player_id,
                            ServerMessage::Notice {
                                text: format!(
                                    "[Duell] Du hast {t_name} zu einem freundschaftlichen Zauberduell herausgefordert (30 s)."
                                ),
                            },
                        );
                        self.send(
                            target_id,
                            ServerMessage::Notice {
                                text: format!(
                                    "[Duell] {c_name} fordert dich zum Zauberduell heraus! Tippe /duell ja oder /duell nein."
                                ),
                            },
                        );
                    }
                    Err(coop::DuelErr::ChallengerBusy) => {
                        self.send(
                            player_id,
                            ServerMessage::Notice {
                                text: "[Duell] Du befindest dich bereits in einem Duell (/duell aufgeben)."
                                    .to_owned(),
                            },
                        );
                    }
                    Err(coop::DuelErr::TargetBusy) => {
                        self.send(
                            player_id,
                            ServerMessage::Notice {
                                text: format!("[Duell] {t_name} ist bereits in einem Duell."),
                            },
                        );
                    }
                    Err(_) => {}
                }
            }
            coop::DuelCommand::Accept => {
                let challenger_id = match self.duels.accept(player_id, now) {
                    Ok(c) => c,
                    Err(coop::DuelErr::NoPendingInvite) => {
                        self.send(
                            player_id,
                            ServerMessage::Notice {
                                text: "[Duell] Es liegt keine offene Herausforderung für dich vor."
                                    .to_owned(),
                            },
                        );
                        return;
                    }
                    Err(_) => {
                        self.send(
                            player_id,
                            ServerMessage::Notice {
                                text: "[Duell] Das Duell konnte nicht gestartet werden.".to_owned(),
                            },
                        );
                        return;
                    }
                };
                if !self.players.contains_key(&challenger_id) {
                    self.duels.end_for(player_id);
                    return;
                }
                let c_name = self.players[&challenger_id].info.nickname.clone();
                let t_name = self.players[&player_id].info.nickname.clone();
                // Beide Duellanten auf volle HP heilen + Schutzzeit löschen, damit es fair losgeht.
                for id in [challenger_id, player_id] {
                    self.restore_full_health(id, now);
                }
                info!(challenger_id, target_id = player_id, "Zauberduell gestartet");
                let start_msg = format!(
                    "[DUELL:START] Zauberduell zwischen {c_name} und {t_name} gestartet! Kein Tod – bei 1 HP endet das Duell."
                );
                self.send(challenger_id, ServerMessage::Notice { text: start_msg.clone() });
                self.send(player_id, ServerMessage::Notice { text: start_msg });
            }
            coop::DuelCommand::Decline => {
                if let Some(challenger_id) = self.duels.decline(player_id) {
                    let name = self
                        .players
                        .get(&player_id)
                        .map(|p| p.info.nickname.clone())
                        .unwrap_or_default();
                    self.send(
                        player_id,
                        ServerMessage::Notice {
                            text: "[Duell] Herausforderung abgelehnt.".to_owned(),
                        },
                    );
                    if self.players.contains_key(&challenger_id) {
                        self.send(
                            challenger_id,
                            ServerMessage::Notice {
                                text: format!("[Duell] {name} hat deine Herausforderung abgelehnt."),
                            },
                        );
                    }
                } else {
                    self.send(
                        player_id,
                        ServerMessage::Notice {
                            text: "[Duell] Keine offene Herausforderung vorhanden.".to_owned(),
                        },
                    );
                }
            }
            coop::DuelCommand::Forfeit => {
                if let Some(winner_id) = self.duels.opponent(player_id) {
                    self.finish_duel(winner_id, player_id, true, now);
                } else {
                    self.send(
                        player_id,
                        ServerMessage::Notice {
                            text: "[Duell] Du bist in keinem aktiven Duell.".to_owned(),
                        },
                    );
                }
            }
        }
    }

    /// Heilt einen Spieler voll (für Duell-Start / Duell-Ende) und meldet die neuen Lebenspunkte.
    fn restore_full_health(&mut self, player_id: PlayerId, now: f64) {
        let Some(p) = self.players.get_mut(&player_id) else {
            return;
        };
        if p.life.is_dead() {
            return;
        }
        p.life.vitals.health = p.life.vitals.max_health;
        p.life.protected_until = p.life.protected_until.min(now);
        let vitals = p.life.vitals;
        let to = self.player_watchers(player_id, &[player_id], None);
        self.send_to_all(
            &to,
            &ServerMessage::VitalsChanged {
                actor: Actor::Player(player_id),
                vitals,
            },
        );
    }

    fn finish_duel(&mut self, winner: PlayerId, loser: PlayerId, forfeited: bool, now: f64) {
        if self.duels.end_for(winner).is_none() {
            return;
        }
        let w_name = self
            .players
            .get(&winner)
            .map(|p| p.info.nickname.clone())
            .unwrap_or_else(|| format!("#{winner}"));
        let l_name = self
            .players
            .get(&loser)
            .map(|p| p.info.nickname.clone())
            .unwrap_or_else(|| format!("#{loser}"));
        self.restore_full_health(winner, now);
        self.restore_full_health(loser, now);
        info!(winner, loser, forfeited, "Zauberduell beendet");
        let msg = if forfeited {
            format!("[DUELL:END] {l_name} hat aufgegeben – {w_name} gewinnt das Zauberduell!")
        } else {
            format!(
                "[DUELL:END] Duell beendet! {w_name} besiegt {l_name} im freundschaftlichen Zauberduell!"
            )
        };
        for id in [winner, loser] {
            if self.players.contains_key(&id) {
                self.send(id, ServerMessage::Notice { text: msg.clone() });
            }
        }
    }

    fn on_duel_player_left(&mut self, player_id: PlayerId) {
        let now = self.now();
        let name = self
            .players
            .get(&player_id)
            .map(|p| p.info.nickname.clone())
            .unwrap_or_else(|| format!("#{player_id}"));
        let (opp, notify_invites) = self.duels.remove_player(player_id);
        if let Some(other) = opp {
            self.restore_full_health(other, now);
            if self.players.contains_key(&other) {
                self.send(
                    other,
                    ServerMessage::Notice {
                        text: format!("[DUELL:END] {name} hat den Server verlassen – Duell beendet."),
                    },
                );
            }
        }
        for other in notify_invites {
            if self.players.contains_key(&other) {
                self.send(
                    other,
                    ServerMessage::Notice {
                        text: format!("[Duell] Einladung mit {name} abgebrochen."),
                    },
                );
            }
        }
    }

    fn tick_duels(&mut self, now: f64) {
        for (challenger, target) in self.duels.expire_invites(now) {
            if self.players.contains_key(&challenger) {
                self.send(
                    challenger,
                    ServerMessage::Notice {
                        text: "[Duell] Deine Herausforderung ist abgelaufen.".to_owned(),
                    },
                );
            }
            if self.players.contains_key(&target) {
                self.send(
                    target,
                    ServerMessage::Notice {
                        text: "[Duell] Die Duell-Herausforderung ist abgelaufen.".to_owned(),
                    },
                );
            }
        }
        for (a, b) in self.duels.active_pairs() {
            let too_far = match (
                self.players.get(&a).and_then(Player::position),
                self.players.get(&b).and_then(Player::position),
            ) {
                (Some(pa), Some(pb)) => pa.distance(pb) > coop::DUEL_ABORT_DIST_CM,
                _ => false,
            };
            if too_far {
                self.duels.end_for(a);
                self.restore_full_health(a, now);
                self.restore_full_health(b, now);
                let msg = "[DUELL:END] Duell abgebrochen (zu weit voneinander entfernt)."
                    .to_owned();
                self.send(a, ServerMessage::Notice { text: msg.clone() });
                self.send(b, ServerMessage::Notice { text: msg });
            }
        }
    }

    /// Registra a mensagem (log e banco), guarda no histórico e distribui a todos.
    fn deliver_chat(&mut self, player_id: PlayerId, record: ChatRecord) {
        let text = record.text.clone();
        // `?texto` escapa aspas e afins: uma mensagem não consegue forjar campos do log.
        info!(
            player_id,
            account_id = record.account_id,
            apelido = %record.nickname,
            texto = ?record.text,
            "chat"
        );
        self.chat_history.push(ChatEntry {
            nickname: record.nickname.clone(),
            text: record.text.clone(),
            sent_at: record.sent_at,
        });
        if self.chat_log.try_send(record).is_err() {
            warn!(
                player_id,
                "fila do chat cheia; mensagem só no log, não no banco"
            );
        }
        // Saiu enquanto um mod decidia: fica no histórico, mas os clientes já não o conhecem.
        if self.players.contains_key(&player_id) {
            self.broadcast(
                ServerMessage::Chat {
                    from: player_id,
                    text,
                },
                None,
            );
        }
    }

    // -----------------------------------------------------------------------------------
    // Envio
    // -----------------------------------------------------------------------------------

    fn send(&mut self, to: PlayerId, msg: ServerMessage) {
        self.outbox.push((to, msg));
    }

    /// Mensagem confiável para todos (exceto `except`).
    fn broadcast(&mut self, msg: ServerMessage, except: Option<PlayerId>) {
        let ids: Vec<PlayerId> = self
            .players
            .keys()
            .copied()
            .filter(|&id| Some(id) != except)
            .collect();
        self.send_to_all(&ids, &msg);
    }

    fn send_to_all(&mut self, ids: &[PlayerId], msg: &ServerMessage) {
        self.outbox.reserve(ids.len());
        for &id in ids {
            self.outbox.push((id, msg.clone()));
        }
    }

    /// Jogadores a até `view_distance` de algum ponto de `at` (posições do último tick), mais
    /// `also`, sem repetir. Só para eventos raros que mudam o estado de um jogador e não podem
    /// faltar a quem o encontrar depois (`Died`, `Respawned`): sem o teto da área de interesse.
    fn near(&self, at: &[Vec3], also: &[PlayerId]) -> Vec<PlayerId> {
        let mut seen: HashSet<PlayerId> = HashSet::new();
        let mut out = Vec::new();
        let mut add = |id: PlayerId| {
            if seen.insert(id) {
                out.push(id);
            }
        };
        for &id in also {
            add(id);
        }
        for &pos in at {
            self.player_grid.for_each_within(
                pos,
                self.config.gameplay.view_distance,
                |id, _, _| add(id),
            );
        }
        out
    }

    /// Destinatários de um evento do jogador `actor` (dano, feitiço, cura): os envolvidos
    /// (`also`) e quem vê `actor` pela área de interesse, isto é, quem recebeu os estados dele no
    /// último tick (no máximo `max_visible_players` por observador). Sem repetir e sem `except`.
    /// Quem está perto mas tem outros `max_visible_players` mais perto não vê `actor` e não
    /// recebe o evento: o boneco dele nem está na tela.
    fn player_watchers(
        &self,
        actor: PlayerId,
        also: &[PlayerId],
        except: Option<PlayerId>,
    ) -> Vec<PlayerId> {
        let mut out: Vec<PlayerId> = Vec::new();
        for &id in also {
            if Some(id) != except && !out.contains(&id) {
                out.push(id);
            }
        }
        // Cada observador aparece uma vez no inverso: só `also` (minúsculo) pode repetir.
        out.extend(
            self.replication
                .watchers_of(actor)
                .filter(|&id| Some(id) != except && !also.contains(&id)),
        );
        out
    }

    /// Quem está perto de uma entidade **e a conhece**, mais `also`.
    fn entity_watchers(&self, idx: usize, also: &[PlayerId]) -> Vec<PlayerId> {
        let Some(e) = self.entities.get(idx) else {
            return also.to_vec();
        };
        let id = e.id;
        let mut out: Vec<PlayerId> = also.to_vec();
        // Cada jogador aparece uma vez na grade: só `also` pode repetir (e é minúsculo).
        self.player_grid.for_each_within(
            e.position,
            self.config.gameplay.view_distance,
            |pid, _, _| {
                if !also.contains(&pid)
                    && self
                        .players
                        .get(&pid)
                        .is_some_and(|p| p.known.contains(&id))
                {
                    out.push(pid);
                }
            },
        );
        out
    }

    /// Entrega a caixa de saída. Clientes cuja fila está cheia são desconectados (e os avisos
    /// da saída deles entram na própria caixa, entregues na volta seguinte do laço).
    fn flush(&mut self) {
        while !self.outbox.is_empty() {
            let batch = std::mem::take(&mut self.outbox);
            let mut slow: Vec<PlayerId> = Vec::new();
            for (id, msg) in batch {
                let Some(player) = self.players.get(&id) else {
                    continue;
                };
                match player.outbound.try_send(msg) {
                    Ok(()) => self.metrics.messages += 1,
                    Err(mpsc::error::TrySendError::Full(_)) => {
                        if !slow.contains(&id) {
                            slow.push(id);
                        }
                    }
                    // A sessão está encerrando; o `Leave` vem em seguida.
                    Err(mpsc::error::TrySendError::Closed(_)) => {}
                }
            }
            for id in slow {
                warn!(
                    player_id = id,
                    "fila de saída cheia; desconectando cliente lento"
                );
                if let Some(player) = self.players.get(&id) {
                    player.connection.close(1u32.into(), b"slow client");
                }
                self.metrics.slow_disconnects += 1;
                self.leave(id);
            }
        }
    }

    // -----------------------------------------------------------------------------------
    // Tick
    // -----------------------------------------------------------------------------------

    /// Um tick da simulação: vida dos jogadores, IA, visibilidade, snapshots e relógio.
    fn tick(&mut self) {
        let started = Instant::now();
        self.tick += 1;
        self.expire_map_export(started);
        let now = self.now();
        let tick_rate = u64::from(self.config.tick_rate.max(1));
        let dt = 1.0 / tick_rate as f32;

        self.player_grid = Grid::build(
            self.players
                .iter()
                .filter_map(|(&id, p)| p.position().map(|pos| (id, pos))),
            self.config.gameplay.view_distance,
        );
        let second = self.tick.is_multiple_of(tick_rate);
        self.update_players(now, second);
        if second {
            self.tick_duels(now);
        }
        self.update_entities(now, dt);
        self.reap_mod_entities(now);
        self.release_chat(now);
        let visibility_every = (tick_rate / u64::from(VISIBILITY_HZ)).max(1);
        if self.tick.is_multiple_of(visibility_every) {
            self.update_visibility(now);
        }
        self.map_tick(now);
        if self.tick.is_multiple_of(tick_rate * 10) {
            self.forget_departed(now);
            let chat = &self.config.chat;
            self.chat_guards.retain(|_, g| !g.idle(now, chat));
        }
        self.send_player_snapshots();
        self.send_entity_states();
        self.update_clock(now);
        self.flush();

        let ms = started.elapsed().as_secs_f32() * 1000.0;
        self.metrics.tick_sum_ms += f64::from(ms);
        self.metrics.tick_count += 1;
        self.metrics.tick_max_ms = self.metrics.tick_max_ms.max(ms);
    }

    /// Regeneração (uma vez por segundo) e reaparecimentos pedidos antes da hora.
    fn update_players(&mut self, now: f64, second: bool) {
        let g = &self.config.gameplay;
        let mut respawns = Vec::new();
        let mut regen = Vec::new();
        for (&id, p) in &mut self.players {
            if p.life.is_dead() {
                if p.life.respawn_requested && p.life.can_respawn(now, g.respawn_secs) {
                    respawns.push(id);
                }
            } else if second && p.life.regen(now, g.player_regen_per_sec, 1.0) {
                regen.push((id, p.life.vitals));
            }
        }
        for (id, vitals) in regen {
            self.send(
                id,
                ServerMessage::VitalsChanged {
                    actor: Actor::Player(id),
                    vitals,
                },
            );
        }
        for id in respawns {
            self.respawn(id, now);
        }
        if second {
            self.flush_throttled_player_updates(now);
        }
    }

    fn flush_throttled_player_updates(&mut self, now: f64) {
        let mut outfits = Vec::new();
        let mut slots = Vec::new();
        for (&pid, p) in &mut self.players {
            if p.outfit_dirty && now - p.last_outfit_at >= OUTFIT_UPDATE_MIN_INTERVAL_SECS {
                p.outfit_dirty = false;
                p.last_outfit_at = now;
                if let Some(outfit) = &p.info.outfit {
                    outfits.push((pid, p.account_id, outfit.clone()));
                }
            }
            if p.slots_dirty && now - p.last_slots_at >= SPELL_SLOTS_UPDATE_MIN_INTERVAL_SECS {
                p.slots_dirty = false;
                p.last_slots_at = now;
                slots.push((p.account_id, p.spell_slots.clone()));
            }
        }
        for (pid, account_id, outfit) in outfits {
            self.persist(PersistCmd::SaveOutfit {
                account_id,
                outfit: outfit.clone(),
            });
            self.broadcast(
                ServerMessage::PlayerOutfit {
                    player_id: pid,
                    outfit,
                },
                Some(pid),
            );
        }
        for (account_id, slots) in slots {
            self.persist(PersistCmd::SaveSpellSlots { account_id, slots });
        }
    }

    /// IA das criaturas. Só quem tem jogador por perto (ou está perseguindo/voltando) gasta
    /// mais que uma consulta à grade.
    fn update_entities(&mut self, now: f64, dt: f32) {
        if self.story.mode.is_vanilla() {
            return;
        }
        let simulate = self.config.gameplay.simulate_creatures;
        let mut attacks: Vec<(usize, Attack)> = Vec::new();
        let mut vitals_changed: Vec<usize> = Vec::new();
        {
            let players = &self.players;
            let grid = &self.player_grid;
            let rng = &mut self.rng;
            let map = &self.map;
            let (tick, tick_rate) = (self.tick, self.config.tick_rate);
            let targetable = |pid: PlayerId| -> Option<Seen> {
                let p = players.get(&pid)?;
                // Numa zona segura do mapa ou durante uma cutscene ninguém é atacado.
                if !p.life.damageable(now) || p.in_cinematic() || map.is_safe(pid) {
                    return None;
                }
                Some(Seen {
                    player: pid,
                    position: p.position()?,
                })
            };
            for (idx, e) in self.entities.iter_mut().enumerate() {
                let sight = if !e.alive() {
                    Sight::default()
                } else if !simulate || !e.profile.fights() {
                    continue;
                } else {
                    match e.ai {
                        entities::Ai::Chase(pid) => Sight {
                            target: targetable(pid),
                            nearest: None,
                        },
                        entities::Ai::Idle
                            if e.profile.disposition == arcantia_protocol::Disposition::Hostile =>
                        {
                            // Procura alvo `DECISION_HZ` vezes por segundo (escalonado pelo id).
                            let nearest = entities::scan_due(e.id, tick, tick_rate)
                                .then(|| {
                                    grid.nearest(e.position, e.profile.aggro_radius, |pid| {
                                        targetable(pid).is_some()
                                    })
                                })
                                .flatten()
                                .map(|(player, position)| Seen { player, position });
                            if nearest.is_none() && e.at_rest() {
                                continue;
                            }
                            Sight {
                                target: None,
                                nearest,
                            }
                        }
                        _ => Sight::default(),
                    }
                };
                match entities::think(e, now, dt, sight, rng) {
                    Some(AiEvent::Attack(a)) => attacks.push((idx, a)),
                    Some(AiEvent::Healed | AiEvent::Respawned) => vitals_changed.push(idx),
                    None => {}
                }
            }
        }
        if simulate {
            entities::spread_out(&mut self.entities);
        }
        for idx in vitals_changed {
            let e = &self.entities[idx];
            let msg = ServerMessage::VitalsChanged {
                actor: Actor::Entity(e.id),
                vitals: e.vitals(),
            };
            let to = self.entity_watchers(idx, &[]);
            self.send_to_all(&to, &msg);
        }
        for (idx, attack) in attacks {
            self.entity_attack(idx, attack, now);
        }
    }

    /// Recalcula o que cada jogador vê: `EntitiesSpawned` para quem entrou no raio,
    /// `EntitiesDespawned` para quem saiu (ou sumiu do mundo).
    fn update_visibility(&mut self, now: f64) {
        self.sync_host_npcs_for_all();
        if self.story.mode.is_vanilla() {
            self.despawn_sandbox_entities_for_all();
            return;
        }
        let g = &self.config.gameplay;
        let radius = g.view_distance;
        let cap = usize::from(g.max_visible_entities);
        let entity_grid = Grid::build(
            self.entities
                .iter()
                .filter(|e| e.visible(now))
                .map(|e| (e.id, e.position)),
            radius,
        );
        let (ents, mod_ents) = (&self.entities, &self.mod_entities);
        let lookup = |id: EntityId| Some(&ents[entities::index_of(ents, mod_ents, id)?]);
        for (&pid, p) in &mut self.players {
            let Some(pos) = p.position() else {
                continue;
            };
            // Fila apertada: tenta de novo no próximo recálculo.
            if p.outbound.capacity() < OUTBOUND_HEADROOM {
                continue;
            }
            // Com margem: numa área lotada o conjunto não troca a cada recálculo.
            let wanted: Vec<EntityId> = if entity_grid.is_empty() {
                Vec::new()
            } else {
                let margin = interest::sticky_margin(cap);
                let ranked: Vec<EntityId> = entity_grid
                    .nearest_within(pos, radius, cap + margin)
                    .into_iter()
                    .map(|(id, _)| id)
                    .collect();
                interest::sticky_nearest(&ranked, |id| p.known.contains(&id), cap, margin)
            };
            let wanted_set: HashSet<EntityId> = wanted.iter().copied().collect();
            let gone: Vec<EntityId> = p
                .known
                .iter()
                .copied()
                .filter(|id| !wanted_set.contains(id))
                .collect();
            let new: Vec<EntityId> = wanted
                .iter()
                .copied()
                .filter(|id| !p.known.contains(id))
                .take(SPAWN_BATCHES_PER_PASS * ENTITY_BATCH_MAX)
                .collect();
            for id in &gone {
                p.known.remove(id);
            }
            for chunk in gone.chunks(ENTITY_BATCH_MAX) {
                self.outbox
                    .push((pid, ServerMessage::EntitiesDespawned(chunk.to_vec())));
            }
            for chunk in new.chunks(ENTITY_BATCH_MAX) {
                let infos = chunk
                    .iter()
                    .filter_map(|&id| lookup(id).map(Entity::info))
                    .collect();
                p.known.extend(chunk.iter().copied());
                self.outbox
                    .push((pid, ServerMessage::EntitiesSpawned(infos)));
            }
        }
    }

    /// Estados dos jogadores (ver [`replication`]): cada um recebe os vizinhos da área de
    /// interesse; parados só uma vez por segundo.
    fn send_player_snapshots(&mut self) {
        let g = &self.config.gameplay;
        self.replication.begin_players(
            self.tick,
            u64::from(self.config.tick_rate.max(1)),
            g.view_distance,
            usize::from(g.max_visible_players),
            self.players
                .iter()
                .map(|(&id, p)| (id, p.position(), p.state)),
        );
        if self.players.len() < 2 {
            return;
        }
        let tick = self.tick;
        for (observer, (&pid, player)) in self.players.iter().enumerate() {
            self.replication.players_for(observer, |chunk| {
                let dg = ServerDatagram::Snapshot(Snapshot {
                    tick,
                    players: chunk.to_vec(),
                });
                match arcantia_net::client::send_datagram(&player.connection, &dg) {
                    Ok(()) => self.metrics.datagrams += 1,
                    Err(e) => debug!(player_id = pid, error = %e, "falha ao enviar snapshot"),
                }
            });
        }
    }

    /// Estados das entidades conhecidas: as que mudaram e cada uma uma vez por segundo
    /// (escalonado), com no máximo `ENTITY_DATAGRAMS_PER_TICK` datagramas por jogador por tick
    /// (ver [`replication`]).
    fn send_entity_states(&mut self) {
        if self.story.mode.is_vanilla() {
            return;
        }
        let tick = self.tick;
        let tick_rate = u64::from(self.config.tick_rate.max(1));
        let (ents, mod_ents) = (&self.entities, &self.mod_entities);
        for (&pid, p) in &self.players {
            if p.known.is_empty() {
                continue;
            }
            let known = p
                .known
                .iter()
                .filter_map(|&id| Some(&ents[entities::index_of(ents, mod_ents, id)?]))
                .map(|e| (e.state(), e.dirty));
            let at = p.position().unwrap_or(Vec3::ZERO);
            self.replication
                .entities_for(tick, tick_rate, at, known, |chunk| {
                    let dg = ServerDatagram::Entities(EntitySnapshot {
                        tick,
                        entities: chunk.to_vec(),
                    });
                    match arcantia_net::client::send_datagram(&p.connection, &dg) {
                        Ok(()) => self.metrics.datagrams += 1,
                        Err(e) => debug!(player_id = pid, error = %e, "falha ao enviar entidades"),
                    }
                });
        }
        for e in &mut self.entities {
            e.dirty = false;
        }
    }

    fn update_clock(&mut self, now: f64) {
        let changed = self.clock.update(now, &mut self.rng);
        if changed {
            info!(clima = self.clock.weather().label(), "clima mudou");
        }
        if changed || now - self.last_time_broadcast >= TIME_BROADCAST_SECS {
            self.last_time_broadcast = now;
            let time = self.clock.at(now);
            self.broadcast(ServerMessage::WorldTime(time), None);
        }
    }

    // -----------------------------------------------------------------------------------
    // Combate
    // -----------------------------------------------------------------------------------

    fn cast_spell(&mut self, player_id: PlayerId, spell: String, target: Target) {
        if !self.players.contains_key(&player_id) {
            return;
        }
        let now = self.now();
        if let Err(why) = self.try_cast(player_id, &spell, target, now) {
            debug!(player_id, %spell, %why, "feitiço recusado");
            self.send(
                player_id,
                ServerMessage::SpellRejected {
                    spell,
                    reason: why.to_string(),
                },
            );
        }
    }

    fn try_cast(
        &mut self,
        player_id: PlayerId,
        spell_id: &str,
        target: Target,
        now: f64,
    ) -> Result<(), CastError> {
        if validate::cast(spell_id, &target).is_err() {
            return Err(CastError::InvalidTarget);
        }
        // Reine Effekt-Zauber (`fx_*`, z. B. BasicCast/StupefyHeavy, Accio, Levioso, Lumos,
        // Protego, Revelio) sowie Welt-Tür- & Ausweich-Events (`fx_worlddoor*`, `fx_dodgeroll`,
        // `fx_shadowblink`): kein Schaden/Level-Check, nur Broadcast an Zuschauer in Sichtweite.
        if spell_id.starts_with("fx_") && !self.content.spells.contains_key(spell_id) {
            let caster = self.players.get(&player_id).ok_or(CastError::CasterDead)?;
            if caster.life.is_dead() {
                return Err(CastError::CasterDead);
            }
            let origin = caster.position().ok_or(CastError::NoPosition)?;
            let is_world_door = spell_id.starts_with("fx_worlddoor");
            let cooldown_key = if spell_id == "fx_dodgeroll" || spell_id == "fx_shadowblink" {
                "__fx_dodge"
            } else {
                "__fx_visual"
            };
            if !is_world_door {
                let remaining = caster.cooldowns.remaining(cooldown_key, now);
                if remaining > 0.0 {
                    return Err(CastError::Cooldown {
                        remaining_secs: remaining as f32,
                    });
                }
            }
            if let Target::Point(p) = target
                && !combat::in_range(origin, p, 10_000.0)
            {
                return Err(CastError::OutOfRange);
            }
            let caster_level = caster.progress.level;
            let host_fx_hit = match target {
                Target::Entity(id) if is_offensive_fx_spell(spell_id) => self
                    .host_npcs
                    .get(&id)
                    .filter(|info| info.attackable && !info.vitals.is_dead())
                    .and_then(|info| {
                        combat::in_range(origin, info.position, 3_500.0)
                            .then_some((id, info.level.max(1)))
                    }),
                _ => None,
            };
            if !is_world_door
                && let Some(caster) = self.players.get_mut(&player_id)
            {
                caster.cooldowns.start(cooldown_key, now, 0.10);
            }
            let to = self.player_watchers(player_id, &[], Some(player_id));
            debug!(
                player_id,
                spell = spell_id,
                watchers = to.len(),
                "visueller Zauber weitergeleitet"
            );
            self.send_to_all(
                &to,
                &ServerMessage::SpellCast {
                    caster: Actor::Player(player_id),
                    spell: spell_id.to_owned(),
                    target,
                },
            );
            if let Some((host_id, enemy_level)) = host_fx_hit
                && let Some(owner_pid) = self.host_npc_owner
                && owner_pid != player_id
            {
                let hit_ready = self
                    .players
                    .get(&player_id)
                    .is_some_and(|c| c.cooldowns.ready("__fx_host_hit", now));
                if hit_ready {
                    if let Some(c) = self.players.get_mut(&player_id) {
                        c.cooldowns.start("__fx_host_hit", now, 0.18);
                        c.life.protected_until = c.life.protected_until.min(now);
                        c.life.last_combat_at = now;
                    }
                    let amount = combat::damage(22.0, 0.0, caster_level, enemy_level).max(1.0);
                    self.host_npc_last_hit
                        .insert(host_id, (player_id, spell_id.to_owned(), now));
                    self.send(
                        owner_pid,
                        ServerMessage::ApplyHostNpcDamage {
                            entity: host_id,
                            amount,
                            spell_effect: spell_id.to_owned(),
                            attacker: player_id,
                        },
                    );
                }
            }
            return Ok(());
        }
        let spell = self
            .content
            .spells
            .get(spell_id)
            .cloned()
            .ok_or(CastError::UnknownSpell)?;
        let caster = self.players.get(&player_id).ok_or(CastError::CasterDead)?;
        if caster.life.is_dead() {
            return Err(CastError::CasterDead);
        }
        // Origem: a última posição que o SERVIDOR conhece, nunca a que o cliente diz.
        let origin = caster.position().ok_or(CastError::NoPosition)?;
        if caster.progress.level < spell.level_required {
            return Err(CastError::Level {
                required: spell.level_required,
            });
        }
        let remaining = caster.cooldowns.remaining(&spell.id, now);
        if remaining > 0.0 {
            return Err(CastError::Cooldown {
                remaining_secs: remaining as f32,
            });
        }
        let caster_level = caster.progress.level;
        let heal = spell.kind == SpellKind::Heal;

        let resolved = match target {
            Target::Caster if heal => Resolved::Caster,
            Target::Player(t) if t == player_id && heal => Resolved::Caster,
            Target::Caster => return Err(CastError::InvalidTarget),
            Target::Player(t) => {
                let victim = self.players.get(&t).ok_or(CastError::TargetGone)?;
                let pos = victim.position().ok_or(CastError::TargetGone)?;
                if heal {
                    if victim.life.is_dead() {
                        return Err(CastError::TargetDead);
                    }
                } else {
                    let in_duel = self.duels.are_dueling(player_id, t);
                    // Zonas do mapa: vale o modo mais restritivo entre os lugares dos dois.
                    // Bei aktivem freundschaftlichem `/duell` ist Schaden zwischen den beiden erlaubt.
                    let mode = if in_duel {
                        arcantia_protocol::PvpMode::Pvp
                    } else {
                        self.pvp_mode_between(player_id, t)
                    };
                    combat::check_player_damage(mode, player_id, t, &victim.life, now)?;
                    if !in_duel && self.safe_at(Some(pos)) {
                        return Err(CastError::SafeZone);
                    }
                }
                if !combat::in_range(origin, pos, spell.range) {
                    return Err(CastError::OutOfRange);
                }
                Resolved::Player(t)
            }
            Target::Entity(_) if heal => return Err(CastError::InvalidTarget),
            Target::Entity(id) => {
                if !self.story.mode.is_vanilla()
                    && let Some(idx) = self.entity_index(id)
                {
                    let e = &self.entities[idx];
                    if !e.alive() {
                        return Err(CastError::TargetDead);
                    }
                    if !e.profile.attackable {
                        return Err(CastError::NotAttackable);
                    }
                    if !combat::in_range(origin, e.position, spell.range) {
                        return Err(CastError::OutOfRange);
                    }
                    Resolved::Entity(idx)
                } else if let Some(info) = self.host_npcs.get(&id) {
                    if info.vitals.is_dead() {
                        return Err(CastError::TargetDead);
                    }
                    if !info.attackable {
                        return Err(CastError::NotAttackable);
                    }
                    if !combat::in_range(origin, info.position, spell.range) {
                        return Err(CastError::OutOfRange);
                    }
                    Resolved::HostNpc(id)
                } else {
                    return Err(CastError::TargetGone);
                }
            }
            Target::Point(p) => {
                if !combat::in_range(origin, p, spell.range) {
                    return Err(CastError::OutOfRange);
                }
                Resolved::Point
            }
        };

        // Aceito.
        if let Some(caster) = self.players.get_mut(&player_id) {
            caster.cooldowns.start(&spell.id, now, spell.cooldown_secs);
            if !heal {
                // Atacar encerra a proteção de quem acabou de reaparecer.
                caster.life.protected_until = caster.life.protected_until.min(now);
                caster.life.last_combat_at = now;
            }
        }
        // O alvo de outro jogador sempre vê o feitiço que vem nele.
        let involved: &[PlayerId] = match resolved {
            Resolved::Player(t) => &[t],
            _ => &[],
        };
        let to = self.player_watchers(player_id, involved, Some(player_id));
        self.send_to_all(
            &to,
            &ServerMessage::SpellCast {
                caster: Actor::Player(player_id),
                spell: spell.id.clone(),
                target,
            },
        );
        match resolved {
            Resolved::Caster => self.heal_player(player_id, player_id, spell.amount),
            Resolved::Player(t) if heal => self.heal_player(player_id, t, spell.amount),
            Resolved::Player(t) => self.damage_player(
                Some(Actor::Player(player_id)),
                t,
                spell.amount,
                caster_level,
                Some(spell.id.clone()),
                now,
            ),
            Resolved::Entity(idx) => {
                self.damage_entity(idx, player_id, spell.amount, &spell.school, &spell.id, now);
            }
            Resolved::HostNpc(id) => {
                if let Some(owner_pid) = self.host_npc_owner
                    && owner_pid != player_id
                    && let Some(info) = self.host_npcs.get(&id)
                {
                    let amount =
                        combat::damage(spell.amount, 0.0, caster_level, info.level.max(1)).max(1.0);
                    self.host_npc_last_hit
                        .insert(id, (player_id, spell.id.clone(), now));
                    self.send(
                        owner_pid,
                        ServerMessage::ApplyHostNpcDamage {
                            entity: id,
                            amount,
                            spell_effect: spell.effect.clone(),
                            attacker: player_id,
                        },
                    );
                }
            }
            // Só efeito visual: o mod relata quem foi atingido como `Player`/`Entity`.
            Resolved::Point => {}
        }
        Ok(())
    }

    fn heal_player(&mut self, healer: PlayerId, target: PlayerId, amount: f32) {
        let Some(p) = self.players.get_mut(&target) else {
            return;
        };
        if p.life.heal(amount) <= 0.0 {
            return;
        }
        let vitals = p.life.vitals;
        let to = self.player_watchers(target, &[target, healer], None);
        self.send_to_all(
            &to,
            &ServerMessage::VitalsChanged {
                actor: Actor::Player(target),
                vitals,
            },
        );
    }

    /// Aplica dano a um jogador (feitiço de outro jogador ou ataque de criatura).
    fn damage_player(
        &mut self,
        source: Option<Actor>,
        victim: PlayerId,
        base: f32,
        attacker_level: u32,
        spell: Option<String>,
        now: f64,
    ) {
        let source_player = match source {
            Some(Actor::Player(k)) => Some(k),
            _ => None,
        };
        let in_duel = source_player.is_some_and(|k| self.duels.are_dueling(k, victim));
        let safe = !in_duel && self.safe_at(self.players.get(&victim).and_then(Player::position));
        let Some(v) = self.players.get_mut(&victim) else {
            return;
        };
        if safe || v.in_cinematic() {
            return;
        }
        let amount = combat::damage(base, 0.0, attacker_level, v.progress.level);
        // Freundschaftliches Zauberduell: kein echter Tod, sondern Sieg bei <= 1 HP.
        let (hit, duel_won) = if in_duel && v.life.damageable(now) && amount.is_finite() && amount > 0.0
        {
            if v.life.vitals.health - amount <= 1.0 {
                let applied = (v.life.vitals.health - 1.0).max(0.0);
                v.life.vitals.health = 1.0;
                v.life.last_combat_at = now;
                (
                    combat::Hit {
                        applied,
                        died: false,
                    },
                    true,
                )
            } else {
                (v.life.take_damage(amount, now), false)
            }
        } else {
            (v.life.take_damage(amount, now), false)
        };
        if hit.applied <= 0.0 && !hit.died && !duel_won {
            return;
        }
        let vitals = v.life.vitals;
        let pos = v.position().unwrap_or(Vec3::ZERO);
        if hit.died {
            v.death_position = v.position();
        }
        let mut also = vec![victim];
        also.extend(source_player);
        // Dano: só quem vê a vítima (cosmético e vida da placa de nome; ~90% das mensagens de
        // controle num combate de multidão). Morte: todos por perto (ver `near`).
        let to = self.player_watchers(victim, &also, None);
        self.send_to_all(
            &to,
            &ServerMessage::Damaged(DamageEvent {
                source,
                target: Actor::Player(victim),
                spell,
                amount: hit.applied,
                vitals,
            }),
        );
        if duel_won && let Some(winner) = source_player {
            self.finish_duel(winner, victim, false, now);
            return;
        }
        if hit.died {
            info!(victim, killer = ?source, "jogador derrotado");
            let to = self.near(&[pos], &also);
            self.send_to_all(
                &to,
                &ServerMessage::Died {
                    actor: Actor::Player(victim),
                    killer: source,
                },
            );
            self.emit_player_died(victim, source);
            if let Some(killer) = source_player {
                self.player_killed(killer, victim);
            }
        }
    }

    /// Aplica dano de um jogador a uma criatura/NPC. Golpe final ⇒ XP e saque.
    fn damage_entity(
        &mut self,
        idx: usize,
        attacker: PlayerId,
        base: f32,
        school: &str,
        spell: &str,
        now: f64,
    ) {
        let attacker_level = self
            .players
            .get(&attacker)
            .map(|p| p.progress.level)
            .unwrap_or(1);
        let Some(e) = self.entities.get_mut(idx) else {
            return;
        };
        let amount = combat::damage(
            base,
            e.profile.resistance(school),
            attacker_level,
            e.profile.level,
        );
        let hit = e.take_damage(amount, Some(attacker), now);
        let (id, death_pos, vitals, profile, killer) = (
            e.id,
            e.position,
            e.vitals(),
            e.profile.clone(),
            e.last_hit_by,
        );
        let to = self.entity_watchers(idx, &[attacker]);
        self.send_to_all(
            &to,
            &ServerMessage::Damaged(DamageEvent {
                source: Some(Actor::Player(attacker)),
                target: Actor::Entity(id),
                spell: Some(spell.to_owned()),
                amount: hit.applied,
                vitals,
            }),
        );
        if hit.died {
            let killer = killer.unwrap_or(attacker);
            debug!(entity = id, nome = %profile.name, killer, "entidade derrotada");
            self.send_to_all(
                &to,
                &ServerMessage::Died {
                    actor: Actor::Entity(id),
                    killer: Some(Actor::Player(killer)),
                },
            );
            self.emit_entity_died(idx, killer);
            self.reward_coop(killer, death_pos, &profile);
        }
    }

    /// Ataque decidido pela IA de uma criatura.
    fn entity_attack(&mut self, idx: usize, attack: Attack, now: f64) {
        let Some(e) = self.entities.get(idx) else {
            return;
        };
        let (id, level) = (e.id, e.profile.level);
        if let Some(ability) = &attack.ability {
            let to = self.entity_watchers(idx, &[attack.player]);
            self.send_to_all(
                &to,
                &ServerMessage::SpellCast {
                    caster: Actor::Entity(id),
                    spell: ability.clone(),
                    target: Target::Player(attack.player),
                },
            );
        }
        self.damage_player(
            Some(Actor::Entity(id)),
            attack.player,
            attack.damage,
            level,
            attack.ability,
            now,
        );
    }

    /// Koop-Belohnung für besiegte gespiegelte Vanilla-Story-Gegner (v11): alle lebenden
    /// Gruppenmitglieder im 50-m-Umkreis erhalten faire XP und Gold.
    fn reward_coop_story_enemy(
        &mut self,
        killer: PlayerId,
        death_pos: Vec3,
        enemy_name: &str,
        enemy_level: u32,
        now: f64,
    ) {
        const COOP_REWARD_RADIUS: f32 = 5_000.0;
        if !self.story.mode.is_vanilla() {
            return;
        }
        while self
            .host_npc_reward_timestamps
            .front()
            .is_some_and(|&ts| now - ts >= HOST_NPC_REWARD_WINDOW_SECS)
        {
            self.host_npc_reward_timestamps.pop_front();
        }
        if self.host_npc_reward_timestamps.len() >= HOST_NPC_REWARD_MAX_PER_WINDOW {
            debug!(
                killer,
                enemy = enemy_name,
                "Host-NPC-Kill-Belohnung gedrosselt (max. 15 pro 60 s)"
            );
            return;
        }
        self.host_npc_reward_timestamps.push_back(now);
        let candidates: Vec<(PlayerId, Vec3, bool)> = self
            .players
            .iter()
            .filter_map(|(&pid, p)| Some((pid, p.state?.position, p.life.is_dead())))
            .collect();
        let recipients = coop_reward_recipients(killer, death_pos, candidates, COOP_REWARD_RADIUS);
        let base_xp = 20u64.saturating_add(u64::from(enemy_level.clamp(1, 50)) * 8);
        let base_gold = 5u64.saturating_add(u64::from(enemy_level.clamp(1, 50)) * 2);
        let curve = self.config.gameplay.curve();
        let rates = self.config.rates;
        let label = enemy_name
            .split(arcantia_protocol::BILINGUAL_SEP)
            .next()
            .unwrap_or("Story-Gegner")
            .trim();

        for (pid, is_killer) in recipients {
            let Some(p) = self.players.get_mut(&pid) else {
                continue;
            };
            p.touched = true;
            let account_id = p.account_id;
            let mut msgs = Vec::new();
            let mut level_before = None;

            let xp = progression::scale(base_xp, rates.exp);
            let before = p.progress.level;
            let gained = p.progress.gain(xp, &curve);
            if gained > 0 {
                level_before = Some(before);
                let reason = if is_killer {
                    format!("Story-Sieg: {label} :: en: Story victory: {label}")
                } else {
                    format!("Koop-Story-Sieg: {label} :: en: Co-op story victory: {label}")
                };
                msgs.push(ServerMessage::ExperienceGained {
                    amount: gained,
                    total: p.progress.experience,
                    level: p.progress.level,
                    reason,
                });
                let _ = self.persist.try_send(PersistCmd::SaveProgress {
                    account_id,
                    progress: p.progress,
                });
            }

            let gold_scaled = ((base_gold as f64) * rates.loot.max(0.0)).round() as u64;
            if gold_scaled > 0 {
                let gold_before = p.inventory.gold;
                economy::add_gold(&mut p.inventory, gold_scaled);
                let gold_received = p.inventory.gold - gold_before;
                if gold_received > 0 {
                    msgs.push(ServerMessage::ItemsReceived {
                        items: Vec::new(),
                        gold: gold_received,
                        reason: format!("Koop-Beute: {label} :: en: Co-op loot: {label}"),
                    });
                    msgs.push(ServerMessage::Inventory(p.inventory.clone()));
                    let _ = self.persist.try_send(PersistCmd::SaveInventory {
                        account_id,
                        inventory: p.inventory.clone(),
                    });
                }
            }

            for msg in msgs {
                self.send(pid, msg);
            }
            if let Some(before) = level_before {
                self.level_changed(pid, before);
            }
        }
    }

    /// Koop-Belohnung: `killer` sowie alle lebenden Mitspieler im Umkreis von 50 m erhalten
    /// faire XP und einen eigenen Beute-/Gold-Wurf, damit gemeinsame Kämpfe sich für alle lohnen.
    fn reward_coop(&mut self, killer: PlayerId, death_pos: Vec3, profile: &entities::Profile) {
        /// 50 m in cm.
        const COOP_REWARD_RADIUS: f32 = 5_000.0;
        let candidates: Vec<(PlayerId, Vec3, bool)> = self
            .players
            .iter()
            .filter_map(|(&pid, p)| Some((pid, p.state?.position, p.life.is_dead())))
            .collect();
        let recipients = coop_reward_recipients(killer, death_pos, candidates, COOP_REWARD_RADIUS);
        for (pid, is_killer) in recipients {
            self.reward(pid, profile, is_killer);
        }
    }

    /// XP, ouro e itens para quem participou da derrota de uma criatura.
    fn reward(&mut self, player_id: PlayerId, profile: &entities::Profile, is_killer: bool) {
        let curve = self.config.gameplay.curve();
        let rates = self.config.rates;
        let (items, gold) =
            economy::roll_loot(&profile.loot, profile.gold, rates.loot, &mut self.rng);
        let Some(p) = self.players.get_mut(&player_id) else {
            return;
        };
        p.touched = true;
        let account_id = p.account_id;
        let mut messages = Vec::new();
        let mut level_before = None;
        let xp = progression::scale(u64::from(profile.experience), rates.exp);
        let before = p.progress.level;
        let gained = p.progress.gain(xp, &curve);
        if gained > 0 {
            level_before = Some(before);
            let reason = if is_killer {
                format!("derrotou {}", profile.name)
            } else {
                format!("Koop-Sieg: {}", profile.name)
            };
            messages.push(ServerMessage::ExperienceGained {
                amount: gained,
                total: p.progress.experience,
                level: p.progress.level,
                reason,
            });
            self.persist
                .try_send(PersistCmd::SaveProgress {
                    account_id,
                    progress: p.progress,
                })
                .unwrap_or_else(|_| warn!(account_id, "fila de persistência cheia; XP não salvo"));
        }
        let received = economy::grant(&mut p.inventory, &items, &self.content.items);
        let gold_before = p.inventory.gold;
        economy::add_gold(&mut p.inventory, gold);
        let gold_received = p.inventory.gold - gold_before;
        if !received.is_empty() || gold_received > 0 {
            let reason = if is_killer {
                format!("saque de {}", profile.name)
            } else {
                format!("Koop-Beute: {}", profile.name)
            };
            messages.push(ServerMessage::ItemsReceived {
                items: received,
                gold: gold_received,
                reason,
            });
            messages.push(ServerMessage::Inventory(p.inventory.clone()));
            self.persist
                .try_send(PersistCmd::SaveInventory {
                    account_id,
                    inventory: p.inventory.clone(),
                })
                .unwrap_or_else(|_| {
                    warn!(account_id, "fila de persistência cheia; saque não salvo");
                });
        }
        for msg in messages {
            self.send(player_id, msg);
        }
        if let Some(before) = level_before {
            self.level_changed(player_id, before);
        }
    }

    /// Subiu de nível: vida máxima nova.
    fn level_changed(&mut self, player_id: PlayerId, level_before: u32) {
        let g = &self.config.gameplay;
        let Some(p) = self.players.get_mut(&player_id) else {
            return;
        };
        if p.progress.level == level_before {
            return;
        }
        p.life
            .set_max_health(combat::max_health(g, p.progress.level));
        let (vitals, level) = (p.life.vitals, p.progress.level);
        info!(player_id, level, "subiu de nível");
        if let Some(player) = self.player_view(player_id) {
            self.emit(ModEvent::LevelUp {
                player,
                level,
                previous: level_before,
            });
        }
        self.send(
            player_id,
            ServerMessage::VitalsChanged {
                actor: Actor::Player(player_id),
                vitals,
            },
        );
    }

    fn request_respawn(&mut self, player_id: PlayerId) {
        let now = self.now();
        let respawn_secs = self.config.gameplay.respawn_secs;
        let Some(p) = self.players.get_mut(&player_id) else {
            return;
        };
        if !p.life.is_dead() {
            return;
        }
        if p.life.can_respawn(now, respawn_secs) {
            self.respawn(player_id, now);
        } else {
            // Reaparece sozinho assim que o tempo passar (ver `update_players`).
            p.life.respawn_requested = true;
        }
    }

    fn respawn(&mut self, player_id: PlayerId, now: f64) {
        let g = &self.config.gameplay;
        let (point, protection) = (g.respawn_point, g.respawn_protection_secs);
        let fell_at = self
            .players
            .get(&player_id)
            .and_then(|p| p.death_position.or(p.position()));
        // Mapa primeiro: o `respawn` da zona onde caiu, senão o nascimento padrão do mapa.
        let map_point = self.map.respawn_point(fell_at);
        let Some(p) = self.players.get_mut(&player_id) else {
            return;
        };
        p.life.respawn(now, protection);
        let position = map_point
            .map(|(pos, _)| pos)
            .or(point.map(|[x, y, z]| Vec3::new(x, y, z)))
            .or(p.death_position)
            .or(p.position())
            .unwrap_or(Vec3::ZERO);
        let yaw = map_point
            .and_then(|(_, yaw)| yaw)
            .or(p.state.map(|s| s.rotation.yaw))
            .unwrap_or(0.0);
        if let Some(state) = &mut p.state {
            state.position = position;
            state.rotation.yaw = yaw;
            state.velocity = Vec3::ZERO;
        }
        self.map.start_grace(player_id, position, now);
        self.story.note_server_teleport(player_id, position);
        p.death_position = None;
        let vitals = p.life.vitals;
        info!(player_id, "jogador reapareceu");
        // Também quem estava perto de onde ele caiu (recebeu o `Died`): senão o veria derrotado
        // para sempre quando o reencontrasse.
        let at: &[Vec3] = match fell_at {
            Some(fell) if fell.distance(position) > 1.0 => &[position, fell],
            _ => &[position],
        };
        let to = self.near(at, &[player_id]);
        self.send_to_all(
            &to,
            &ServerMessage::Respawned {
                player_id,
                position,
                yaw,
                vitals,
            },
        );
    }

    fn player_killed(&mut self, killer: PlayerId, victim: PlayerId) {
        let mode = self.pvp_mode_between(killer, victim);
        if killer == victim || !mode.allows_player_damage() {
            warn!(
                killer,
                victim,
                ?mode,
                "abate entre jogadores ignorado pelas regras"
            );
            return;
        }
        let Some((victim_account, victim_progress)) = self
            .players
            .get(&victim)
            .map(|v| (v.account_id, v.progress))
        else {
            return;
        };
        let curve = self.config.gameplay.curve();
        let Some(k) = self.players.get_mut(&killer) else {
            return;
        };
        let level_before = k.progress.level;
        let reward = progression::pvp_kill_xp(
            &self.config.gameplay,
            &self.config.rates,
            &k.progress,
            &victim_progress,
        );
        k.progress.pvp_kills = k.progress.pvp_kills.saturating_add(1);
        let xp = k.progress.gain(reward.xp(), &curve);
        k.touched = true;
        let progress = k.progress;
        let killer_account = k.account_id;
        if let Some(v) = self.players.get_mut(&victim) {
            v.progress.pvp_deaths = v.progress.pvp_deaths.saturating_add(1);
            v.touched = true;
        }
        if xp > 0 {
            self.send(
                killer,
                ServerMessage::ExperienceGained {
                    amount: xp,
                    total: progress.experience,
                    level: progress.level,
                    reason: "abate em PvP".into(),
                },
            );
        }
        info!(
            killer,
            victim,
            xp,
            motivo = reward.label(),
            nivel_matador = level_before,
            nivel_vitima = victim_progress.level,
            nivel_novo = progress.level,
            "abate entre jogadores"
        );
        self.persist(PersistCmd::PvpKill {
            killer: killer_account,
            killer_progress: progress,
            victim: victim_account,
            mode,
            xp,
        });
        self.level_changed(killer, level_before);
    }

    // -----------------------------------------------------------------------------------
    // NPCs e lojas
    // -----------------------------------------------------------------------------------

    fn npc_in_reach(&self, player_id: PlayerId, entity: EntityId) -> Result<usize, PurchaseError> {
        if self.story.mode.is_vanilla() {
            return Err(PurchaseError::NpcGone);
        }
        let p = self.players.get(&player_id).ok_or(PurchaseError::Dead)?;
        if p.life.is_dead() {
            return Err(PurchaseError::Dead);
        }
        let idx = self.entity_index(entity).ok_or(PurchaseError::NpcGone)?;
        let e = &self.entities[idx];
        if !e.alive() || e.profile.kind != arcantia_protocol::EntityKind::Npc {
            return Err(PurchaseError::NpcGone);
        }
        let pos = p.position().ok_or(PurchaseError::TooFar)?;
        if !combat::in_range(pos, e.position, entities::INTERACT_RANGE) {
            return Err(PurchaseError::TooFar);
        }
        Ok(idx)
    }

    fn interact(&mut self, player_id: PlayerId, entity: EntityId) {
        let idx = match self.npc_in_reach(player_id, entity) {
            Ok(idx) => idx,
            Err(why) => {
                debug!(player_id, entity, %why, "interação recusada");
                if why == PurchaseError::TooFar {
                    self.send(
                        player_id,
                        ServerMessage::Notice {
                            text: "Chegue mais perto para conversar.".into(),
                        },
                    );
                }
                return;
            }
        };
        let e = &self.entities[idx];
        let shop = e
            .profile
            .shop
            .iter()
            .map(|s| ShopOffer {
                item: s.item.clone(),
                name: self
                    .content
                    .items
                    .get(&s.item)
                    .map(|i| i.name.clone())
                    .unwrap_or_else(|| s.item.clone()),
                price: s.price,
                stock: e.stock_of(&s.item),
            })
            .collect();
        let dialogue = Dialogue {
            entity,
            name: e.profile.name.clone(),
            lines: e.profile.dialogue.clone(),
            shop,
        };
        self.send(player_id, ServerMessage::Dialogue(dialogue));
    }

    fn buy(&mut self, player_id: PlayerId, npc: EntityId, item: &str, quantity: u32) {
        if !self.players.contains_key(&player_id) {
            return;
        }
        match self.try_buy(player_id, npc, item, quantity) {
            Ok(total_price) => {
                let Some(p) = self.players.get(&player_id) else {
                    return;
                };
                let inventory = p.inventory.clone();
                info!(player_id, npc, item, quantity, total_price, "compra");
                self.persist(PersistCmd::SaveInventory {
                    account_id: p.account_id,
                    inventory: inventory.clone(),
                });
                self.send(
                    player_id,
                    ServerMessage::PurchaseCompleted {
                        item: item.to_owned(),
                        quantity,
                        total_price,
                    },
                );
                self.send(player_id, ServerMessage::Inventory(inventory));
            }
            Err(why) => {
                debug!(player_id, npc, item, %why, "compra recusada");
                self.send(
                    player_id,
                    ServerMessage::PurchaseRejected {
                        reason: why.to_string(),
                    },
                );
            }
        }
    }

    fn try_buy(
        &mut self,
        player_id: PlayerId,
        npc: EntityId,
        item: &str,
        quantity: u32,
    ) -> Result<u64, PurchaseError> {
        if validate::purchase(item, quantity).is_err() {
            return Err(PurchaseError::NotSold);
        }
        let idx = self.npc_in_reach(player_id, npc)?;
        let e = &mut self.entities[idx];
        if e.profile.shop.is_empty() {
            return Err(PurchaseError::NotMerchant);
        }
        let price = e.offer(item).ok_or(PurchaseError::NotSold)?.price;
        let def = self.content.items.get(item).ok_or(PurchaseError::NotSold)?;
        let p = self
            .players
            .get_mut(&player_id)
            .ok_or(PurchaseError::Dead)?;
        let mut stock = e.stock_of(item);
        let total = economy::buy(&mut p.inventory, def, price, &mut stock, quantity)?;
        p.touched = true;
        if let Some(left) = stock {
            e.stock.insert(item.to_owned(), left);
        }
        Ok(total)
    }

    fn shutdown(&mut self) {
        self.release_chat(f64::INFINITY);
        self.save_all(SaveReason::Shutdown);
        for player in self.players.values() {
            let _ = player.outbound.try_send(ServerMessage::Kicked {
                reason: "servidor encerrando".into(),
            });
        }
        self.players.clear();
    }
}

/// `true`, wenn ein `fx_*`-Zauber ein offensiver Kampf-/Basiszauber ist (z. B. `fx_stupefyheavy`,
/// `fx_wandcast`, `fx_confringo`), der auf einem gespiegelten Story-Gegner Trefferschaden auslöst.
fn is_offensive_fx_spell(spell_id: &str) -> bool {
    let Some(rest) = spell_id.strip_prefix("fx_") else {
        return false;
    };
    let lower = rest.to_ascii_lowercase();
    [
        "stupefy",
        "stupify",
        "wandcast",
        "basiccast",
        "pewpew",
        "confringo",
        "incendio",
        "diffindo",
        "bombarda",
        "expelliarmus",
        "expulso",
        "depulso",
        "descendo",
        "flipendo",
        "glacius",
        "crucio",
        "avadakedavra",
        "petrificus",
        "ancientmagic",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
}

/// Wählt alle Empfänger einer Koop-Monster-Belohnung: `killer` ist immer enthalten;
/// alle weiteren lebenden Spieler innerhalb von `radius` (cm) um `death_pos` erhalten ebenfalls Belohnung.
fn coop_reward_recipients(
    killer: PlayerId,
    death_pos: Vec3,
    players: impl IntoIterator<Item = (PlayerId, Vec3, bool)>,
    radius: f32,
) -> Vec<(PlayerId, bool)> {
    let mut ids: Vec<PlayerId> = vec![killer];
    for (pid, pos, is_dead) in players {
        if pid != killer && !is_dead && pos.distance(death_pos) <= radius && !ids.contains(&pid) {
            ids.push(pid);
        }
    }
    ids.sort_unstable();
    ids.into_iter().map(|pid| (pid, pid == killer)).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use arcantia_net::{CertVerification, ServerIdentity};
    use arcantia_protocol::codec::{MAX_FRAME_SIZE, encode_frame};
    use arcantia_protocol::validate::{NICKNAME_MAX, PRESET_NAME_MAX};
    use arcantia_protocol::{
        Appearance, AvatarPreset, AvatarSlot, CharacterOutfit, Disposition, EntityAction,
        EntityInfo, EntityKind, EntityState, HOST_NPC_ID_BASE, House, ItemStack, MAX_OUTFIT_SLOTS,
        MAX_SPELL_SLOTS, MissionEntry, OUTFIT_PIECE_MAX, OUTFIT_SLOT_MAX, OutfitPiece,
        PartyStoryState, Rot3, SPELL_SLOT_NAME_MAX, STORY_MISSION_ID_MAX, STORY_MISSIONS_MAX,
        STORY_STEP_NAME_MAX, STORY_TEXT_MAX, SavedSpellSlot, ServerMessage, ServerRules, StoryMode,
        Vitals, state_flags,
    };

    use super::mods::ModSinkControl;
    use super::*;

    /// Jogador com o maior visual e traje completo que a validação aceita.
    fn heavy_player(player_id: PlayerId) -> PlayerInfo {
        PlayerInfo {
            player_id,
            nickname: "N".repeat(NICKNAME_MAX),
            appearance: Appearance {
                house: House::Ravenclaw,
                gender: Gender::Female,
            },
            look: Some(CharacterLook {
                presets: AvatarSlot::ALL
                    .iter()
                    .map(|&slot| AvatarPreset {
                        slot,
                        name: "x".repeat(PRESET_NAME_MAX),
                    })
                    .collect(),
            }),
            outfit: Some(CharacterOutfit {
                pieces: (0..MAX_OUTFIT_SLOTS)
                    .map(|i| OutfitPiece {
                        slot: format!("{i:0>OUTFIT_SLOT_MAX$}"),
                        piece: "P".repeat(OUTFIT_PIECE_MAX),
                    })
                    .collect(),
            }),
        }
    }

    #[test]
    fn roster_split_keeps_order_and_limit() {
        assert_eq!(WELCOME_ROSTER_MAX, 20);
        let roster: Vec<_> = (1..=250).map(heavy_player).collect();
        let (welcome, rest) = split_roster(roster.clone(), WELCOME_ROSTER_MAX);
        assert_eq!(welcome.len(), WELCOME_ROSTER_MAX);
        assert_eq!(rest.len(), 250 - WELCOME_ROSTER_MAX);
        assert_eq!([welcome, rest].concat(), roster);

        let (welcome, rest) = split_roster(roster[..3].to_vec(), WELCOME_ROSTER_MAX);
        assert_eq!((welcome.len(), rest.len()), (3, 0));
    }

    #[test]
    fn welcome_fits_a_control_frame_in_the_worst_case() {
        use crate::content::validate::{MAX_EFFECT, MAX_SPELLS};
        let spell = SpellInfo {
            id: "s".repeat(64),
            name: "N".repeat(64),
            kind: SpellKind::Damage,
            school: "e".repeat(64),
            effect: "E".repeat(MAX_EFFECT),
            amount: 1.0,
            range: 1.0,
            cooldown_ms: 1,
            level_required: 1,
        };
        let welcome = Welcome {
            player_id: 1,
            nickname: "N".repeat(NICKNAME_MAX),
            server_name: "S".repeat(64),
            motd: "M".repeat(512),
            tick_rate: 30,
            players: (2..2 + WELCOME_ROSTER_MAX as PlayerId)
                .map(heavy_player)
                .collect(),
            character: Character {
                name: "N".repeat(NICKNAME_MAX),
                appearance: Appearance::default(),
                look: heavy_player(1).look,
                spawn: Some(SavedTransform {
                    position: Vec3::new(357_102.0, -455_967.0, -78_069.0),
                    yaw: 180.0,
                }),
            },
            rules: ServerRules::default(),
            vitals: Vitals::full(500.0),
            level: 40,
            experience: u64::MAX,
            inventory: Inventory {
                gold: u64::MAX,
                items: (0..economy::MAX_INVENTORY_STACKS)
                    .map(|i| ItemStack {
                        item: format!("{i:0>64}"),
                        quantity: u32::MAX,
                    })
                    .collect(),
            },
            spells: vec![spell; MAX_SPELLS],
            world_time: arcantia_protocol::WorldTime::default(),
            items: (0..crate::content::validate::MAX_ITEMS)
                .map(|i| arcantia_protocol::ItemInfo {
                    id: format!("{i:0>64}"),
                    name: "N".repeat(64),
                })
                .collect(),
            game_unlocks: vec![
                "U".repeat(arcantia_protocol::validate::GAME_UNLOCK_MAX);
                arcantia_protocol::validate::GAME_UNLOCKS_MAX
            ],
            spell_slots: (0..MAX_SPELL_SLOTS)
                .map(|i| SavedSpellSlot {
                    group: (i / 16) as u8,
                    slot: ((i / 4) % 4) as u8,
                    action: (i % 4) as u8,
                    spell: "S".repeat(SPELL_SLOT_NAME_MAX),
                })
                .collect(),
            has_game_state: true,
            party_story: PartyStoryState {
                mode: StoryMode::VanillaStory,
                leader_id: Some(u32::MAX),
                leader_name: Some("L".repeat(NICKNAME_MAX)),
                tracked_mission: Some("M".repeat(STORY_MISSION_ID_MAX)),
                active_missions: (0..STORY_MISSIONS_MAX)
                    .map(|i| MissionEntry {
                        mission_id: format!("{i:0>STORY_MISSION_ID_MAX$}"),
                        title: "T".repeat(STORY_TEXT_MAX),
                        step_journal: "J".repeat(STORY_TEXT_MAX),
                        status: 2,
                        current_step: "C".repeat(STORY_STEP_NAME_MAX),
                        completed_tasks: Vec::new(),
                        progress_num: 999_999,
                        progress_goal: 1_000_000,
                    })
                    .collect(),
            },
        };
        let size = encode_frame(&ServerMessage::Welcome(Box::new(welcome)))
            .unwrap()
            .len();
        assert!(
            size < MAX_FRAME_SIZE,
            "Welcome mit {size} Bytes überschreitet MAX_FRAME_SIZE ({MAX_FRAME_SIZE})"
        );
    }

    #[test]
    fn inventory_message_fits_a_frame() {
        let inv = Inventory {
            gold: u64::MAX,
            items: (0..economy::MAX_INVENTORY_STACKS)
                .map(|i| ItemStack {
                    item: format!("{i:0>64}"),
                    quantity: u32::MAX,
                })
                .collect(),
        };
        let size = encode_frame(&ServerMessage::Inventory(inv)).unwrap().len();
        assert!(size < 16 * 1024, "{size} bytes");
    }

    #[test]
    fn coop_reward_includes_killer_and_nearby_alive_allies_only() {
        let death = Vec3::new(1000.0, 2000.0, 0.0);
        let players = vec![
            (1, Vec3::new(1200.0, 2000.0, 0.0), false), // Killer (2 m entfernt)
            (2, Vec3::new(4000.0, 2000.0, 0.0), false), // Koop-Partner (30 m entfernt -> dabei!)
            (3, Vec3::new(2000.0, 2000.0, 0.0), true),  // Tot (10 m -> raus)
            (4, Vec3::new(9000.0, 2000.0, 0.0), false), // Zu weit weg (80 m -> raus)
        ];
        let got = coop_reward_recipients(1, death, players, 5_000.0);
        assert_eq!(got, vec![(1, true), (2, false)]);
    }

    struct TestLink {
        _server: quinn::Endpoint,
        _client: quinn::Endpoint,
        _accepted: Connection,
        connection: Connection,
    }

    async fn test_link() -> TestLink {
        let identity = ServerIdentity::generate().unwrap();
        let server = arcantia_net::endpoint::server(([127, 0, 0, 1], 0).into(), &identity).unwrap();
        let addr = server.local_addr().unwrap();
        let client = arcantia_net::endpoint::client(
            CertVerification::Pinned(identity.fingerprint()),
            addr,
        )
        .unwrap();
        let accepting = server.clone();
        let accept = tokio::spawn(async move { accepting.accept().await.unwrap().await.unwrap() });
        let connection = client
            .connect(addr, arcantia_protocol::TLS_SERVER_NAME)
            .unwrap()
            .await
            .unwrap();
        TestLink {
            _accepted: accept.await.unwrap(),
            _server: server,
            _client: client,
            connection,
        }
    }

    fn drain_messages(rx: &mut mpsc::Receiver<ServerMessage>) -> Vec<ServerMessage> {
        let mut out = Vec::new();
        while let Ok(m) = rx.try_recv() {
            out.push(m);
        }
        out
    }

    fn join_test_player(
        w: &mut World,
        link: &TestLink,
        account_id: AccountId,
        name: &str,
        role: Role,
    ) -> (Joined, mpsc::Receiver<ServerMessage>) {
        let (outbound, rx) = mpsc::channel(OUTBOUND_CAPACITY);
        let joined = w
            .join(JoinRequest {
                account_id,
                username: name.into(),
                role,
                character: Character {
                    name: name.into(),
                    appearance: Appearance::default(),
                    look: None,
                    spawn: None,
                },
                progress: Progress {
                    level: 1,
                    ..Progress::default()
                },
                inventory: Inventory::default(),
                waypoints: BTreeSet::new(),
                outfit: None,
                spell_slots: Vec::new(),
                game_state: None,
                game_state_merged: false,
                client_version: "test".into(),
                connection: link.connection.clone(),
                outbound,
            })
            .unwrap();
        w.flush();
        (joined, rx)
    }

    #[tokio::test]
    async fn story_mode_switch_pauses_sandbox_entities_and_mods_and_checks_permissions() {
        let content_src = r#"
            [[creature]]
            id = "wolf"
            name = "Wolf"
            archetype = "BP_Wolf_C"
            level = 2
            health = 50.0
            damage = { min = 5.0, max = 5.0 }
            [[spawn]]
            id = "wolf_spawn"
            entity = "wolf"
            position = [5000.0, 5000.0, 0.0]
            count = 1
        "#;
        let content = ContentPack::from_sources([("t.toml".into(), content_src)]).unwrap();
        let (persist_tx, _persist_rx) = mpsc::channel(64);
        let (chat_tx, _chat_rx) = mpsc::channel(64);
        let (mod_sink, _mod_rx) = ModSink::channel();
        let sink_ctrl = ModSinkControl::of(&mod_sink);
        let mut w = World::new(
            ServerConfig::default(),
            content,
            7777,
            WorldIo {
                persist: persist_tx,
                chat: chat_tx,
                recent_chat: Vec::new(),
                mods: Some(mod_sink),
            },
            Rng::new(1),
        );
        let link = test_link().await;

        let (j_leader, mut rx_leader) = join_test_player(&mut w, &link, 10, "Leader", Role::Player);
        let (j_member, mut rx_member) = join_test_player(&mut w, &link, 20, "Member", Role::Player);
        let p_leader = j_leader.welcome.player_id;
        let p_member = j_member.welcome.player_id;
        assert!(j_leader.welcome.game_unlocks.len() > 3);
        assert!(!sink_ctrl.is_paused());

        let near = Vec3::new(5050.0, 5000.0, 0.0);
        for (pid, seq) in [(p_leader, 1), (p_member, 1)] {
            w.handle(WorldCmd::State {
                player_id: pid,
                state: PlayerState {
                    seq,
                    position: near,
                    ..PlayerState::default()
                },
            });
        }
        w.update_visibility(1.0);
        w.flush();
        assert!(!w.players[&p_leader].known.is_empty());
        assert!(!w.players[&p_member].known.is_empty());
        drain_messages(&mut rx_leader);
        drain_messages(&mut rx_member);

        // Nicht-Leader / Nicht-Admin darf `/story an` nicht ausführen:
        w.handle(WorldCmd::Chat {
            player_id: p_member,
            text: "/story an".into(),
        });
        assert_eq!(w.story.mode, StoryMode::FreeCoop);
        let member_msgs = drain_messages(&mut rx_member);
        assert!(member_msgs.iter().any(|m| matches!(
            m,
            ServerMessage::Notice { text } if text.contains("Nur der Gruppenleiter")
        )));

        // Leader schaltet auf VanillaStory um -> Sandbox-Entitäten despawnen, Mods pausiert, minimale Unlocks:
        w.handle(WorldCmd::Chat {
            player_id: p_leader,
            text: "/story an".into(),
        });
        assert_eq!(w.story.mode, StoryMode::VanillaStory);
        assert!(sink_ctrl.is_paused());
        assert_eq!(
            w.effective_game_unlocks(),
            vec!["Spell_AimMode", "Spell_Lumos", "Spell_Revelio"]
        );
        assert!(w.players[&p_leader].known.is_empty());
        assert!(w.players[&p_member].known.is_empty());
        let despawned_msgs = drain_messages(&mut rx_member);
        assert!(despawned_msgs.iter().any(|m| matches!(
            m,
            ServerMessage::EntitiesDespawned(ids) if ids.contains(&1)
        )));

        // Zurück zu FreeCoop -> Mods laufen wieder und Sandbox-Entitäten spawnen automatisch wieder:
        w.handle(WorldCmd::Chat {
            player_id: p_leader,
            text: "/story aus".into(),
        });
        assert_eq!(w.story.mode, StoryMode::FreeCoop);
        assert!(!sink_ctrl.is_paused());
        assert!(!w.players[&p_member].known.is_empty());
        let respawned_msgs = drain_messages(&mut rx_member);
        assert!(respawned_msgs.iter().any(|m| matches!(
            m,
            ServerMessage::EntitiesSpawned(list) if list.iter().any(|e| e.entity == 1)
        )));
    }

    #[tokio::test]
    async fn host_npcs_enforce_monotonic_tick_distance_filter_and_reward_rate_limit() {
        let (persist_tx, _persist_rx) = mpsc::channel(256);
        let (chat_tx, _chat_rx) = mpsc::channel(64);
        let mut cfg = ServerConfig::default();
        cfg.gameplay.story_mode = StoryMode::VanillaStory;
        cfg.gameplay.view_distance = 20_000.0; // Radius = 30.000 cm (300 m)
        let mut w = World::new(
            cfg,
            ContentPack::default(),
            7777,
            WorldIo {
                persist: persist_tx,
                chat: chat_tx,
                recent_chat: Vec::new(),
                mods: None,
            },
            Rng::new(2),
        );
        let link = test_link().await;
        let (j_host, _rx_host) = join_test_player(&mut w, &link, 1, "Host", Role::Player);
        let (j_near, mut rx_near) = join_test_player(&mut w, &link, 2, "Near", Role::Player);
        let (j_far, mut rx_far) = join_test_player(&mut w, &link, 3, "Far", Role::Player);
        let (p_host, p_near, p_far) = (
            j_host.welcome.player_id,
            j_near.welcome.player_id,
            j_far.welcome.player_id,
        );

        let combat_pos = Vec3::new(10_000.0, 10_000.0, 0.0);
        w.handle(WorldCmd::State {
            player_id: p_host,
            state: PlayerState {
                seq: 1,
                position: combat_pos,
                ..PlayerState::default()
            },
        });
        w.handle(WorldCmd::State {
            player_id: p_near,
            state: PlayerState {
                seq: 1,
                position: Vec3::new(11_000.0, 10_000.0, 0.0),
                ..PlayerState::default()
            },
        });
        w.handle(WorldCmd::State {
            player_id: p_far,
            state: PlayerState {
                seq: 1,
                position: Vec3::new(90_000.0, 90_000.0, 0.0),
                ..PlayerState::default()
            },
        });
        drain_messages(&mut rx_near);
        drain_messages(&mut rx_far);

        let npc_id = HOST_NPC_ID_BASE + 7;
        w.handle(WorldCmd::HostNpcsSpawned {
            player_id: p_host,
            npcs: vec![EntityInfo {
                entity: npc_id,
                kind: EntityKind::Creature,
                name: "Kobold".into(),
                archetype: "BP_Goblin_C".into(),
                level: 5,
                scale: 1.0,
                disposition: Disposition::Hostile,
                vitals: Vitals::full(200.0),
                position: combat_pos,
                yaw: 0.0,
                interactive: false,
                attackable: true,
            }],
        });

        assert!(
            drain_messages(&mut rx_near)
                .iter()
                .any(|m| matches!(m, ServerMessage::EntitiesSpawned(_))),
            "Naher Mitspieler muss Host-NPC erhalten"
        );
        assert!(
            !drain_messages(&mut rx_far)
                .iter()
                .any(|m| matches!(m, ServerMessage::EntitiesSpawned(_))),
            "Weit entfernter Mitspieler (> view_distance * 1.5) darf Host-NPC nicht erhalten"
        );

        // Monotones `tick` bei HostNpcStates:
        let moved_a = Vec3::new(10_500.0, 10_000.0, 0.0);
        let moved_b = Vec3::new(10_900.0, 10_000.0, 0.0);
        w.handle(WorldCmd::HostNpcStates {
            player_id: p_host,
            tick: 10,
            states: vec![EntityState {
                entity: npc_id,
                position: moved_a,
                yaw: 45.0,
                action: EntityAction::Move,
            }],
        });
        assert_eq!(w.host_npcs[&npc_id].position, moved_a);
        // Älterer/gleicher Tick 10 wird verworfen:
        w.handle(WorldCmd::HostNpcStates {
            player_id: p_host,
            tick: 10,
            states: vec![EntityState {
                entity: npc_id,
                position: moved_b,
                yaw: 90.0,
                action: EntityAction::Move,
            }],
        });
        assert_eq!(w.host_npcs[&npc_id].position, moved_a);

        // Rate-Limit max. 15 belohnte Host-NPC-Kills pro 60 s:
        let xp_before = w.players[&p_host].progress.experience;
        for _ in 0..15 {
            w.reward_coop_story_enemy(p_host, combat_pos, "Kobold", 5, 10.0);
        }
        let xp_after_15 = w.players[&p_host].progress.experience;
        assert!(xp_after_15 > xp_before);
        w.reward_coop_story_enemy(p_host, combat_pos, "Kobold", 5, 10.5);
        assert_eq!(
            w.players[&p_host].progress.experience, xp_after_15,
            "16. Kill innerhalb von 60 s muss gedrosselt werden"
        );
        w.reward_coop_story_enemy(p_host, combat_pos, "Kobold", 5, 71.0);
        assert!(
            w.players[&p_host].progress.experience > xp_after_15,
            "Nach Ablauf des 60-s-Fensters greift die Belohnung wieder"
        );
    }

    #[tokio::test]
    async fn clean_blobs_are_not_rewritten_on_login_logout_and_admin_kick_purges_departed_and_leader()
    {
        let (persist_tx, mut persist_rx) = mpsc::channel(128);
        let (chat_tx, _chat_rx) = mpsc::channel(64);
        let mut cfg = ServerConfig::default();
        cfg.gameplay.story_mode = StoryMode::VanillaStory;
        let mut w = World::new(
            cfg,
            ContentPack::default(),
            7777,
            WorldIo {
                persist: persist_tx,
                chat: chat_tx,
                recent_chat: Vec::new(),
                mods: None,
            },
            Rng::new(3),
        );
        let link = test_link().await;
        let (outbound, _rx) = mpsc::channel(OUTBOUND_CAPACITY);
        let joined = w
            .join(JoinRequest {
                account_id: 77,
                username: "Alice".into(),
                role: Role::Player,
                character: Character {
                    name: "Alice".into(),
                    appearance: Appearance::default(),
                    look: None,
                    spawn: None,
                },
                progress: Progress {
                    level: 1,
                    ..Progress::default()
                },
                inventory: Inventory::default(),
                waypoints: BTreeSet::new(),
                outfit: Some(CharacterOutfit {
                    pieces: vec![OutfitPiece {
                        slot: "Robe".into(),
                        piece: "Robe_01".into(),
                    }],
                }),
                spell_slots: vec![SavedSpellSlot {
                    group: 0,
                    slot: 0,
                    action: 0,
                    spell: "Lumos".into(),
                }],
                game_state: Some(StoredGameState {
                    data: vec![1, 2, 3, 4],
                    sha256: [0xAB; 32],
                }),
                game_state_merged: false,
                client_version: "test".into(),
                connection: link.connection.clone(),
                outbound,
            })
            .unwrap();
        let pid = joined.welcome.player_id;
        assert_eq!(w.story.leader_account_id, Some(77));

        // Login-Save beim ersten PlayerState:
        w.handle(WorldCmd::State {
            player_id: pid,
            state: PlayerState {
                seq: 1,
                position: Vec3::new(5_000.0, 5_000.0, 0.0),
                ..PlayerState::default()
            },
        });
        // AdminKickAccount kickt sofort, ruft leave() auf (Logout-Save), löscht departed & setzt leader_account_id = None:
        let (kick_tx, kick_rx) = oneshot::channel();
        w.handle(WorldCmd::AdminKickAccount {
            account_id: 77,
            reason: "reset".into(),
            reply: kick_tx,
        });
        assert!(kick_rx.await.unwrap());
        assert!(!w.players.contains_key(&pid));
        assert!(!w.departed.contains_key(&77));
        assert_eq!(w.story.leader_account_id, None);

        let mut persisted = Vec::new();
        while let Ok(cmd) = persist_rx.try_recv() {
            persisted.push(cmd);
        }
        assert!(
            !persisted.iter().any(|c| matches!(
                c,
                PersistCmd::SaveOutfit { .. }
                    | PersistCmd::SaveSpellSlots { .. }
                    | PersistCmd::SaveGameState { .. }
            )),
            "Unveränderte Outfit-/Slot-/GameState-Blobs dürfen bei Login/Logout nicht erneut geschrieben werden: {persisted:?}"
        );
    }

    #[tokio::test]
    async fn gather_party_protects_dead_or_cinematic_leader_and_defers_cinematic_members() {
        let (persist_tx, _persist_rx) = mpsc::channel(64);
        let (chat_tx, _chat_rx) = mpsc::channel(64);
        let mut cfg = ServerConfig::default();
        cfg.gameplay.story_mode = StoryMode::VanillaStory;
        let mut w = World::new(
            cfg,
            ContentPack::default(),
            7777,
            WorldIo {
                persist: persist_tx,
                chat: chat_tx,
                recent_chat: Vec::new(),
                mods: None,
            },
            Rng::new(4),
        );
        let link = test_link().await;
        let (j_leader, mut rx_leader) = join_test_player(&mut w, &link, 1, "Leader", Role::Player);
        let (j_member, mut rx_member) = join_test_player(&mut w, &link, 2, "Member", Role::Player);
        let (p_leader, p_member) = (j_leader.welcome.player_id, j_member.welcome.player_id);

        // 1. Leader in Cutscene -> GatherParty wird mit Notice abgelehnt:
        w.handle(WorldCmd::State {
            player_id: p_leader,
            state: PlayerState {
                seq: 1,
                position: Vec3::new(20_000.0, 20_000.0, 0.0),
                rotation: Rot3::default(),
                flags: state_flags::IN_CINEMATIC,
                ..PlayerState::default()
            },
        });
        w.handle(WorldCmd::State {
            player_id: p_member,
            state: PlayerState {
                seq: 1,
                position: Vec3::new(5_000.0, 5_000.0, 0.0),
                flags: state_flags::IN_CINEMATIC,
                ..PlayerState::default()
            },
        });
        drain_messages(&mut rx_leader);
        drain_messages(&mut rx_member);

        w.handle(WorldCmd::Chat {
            player_id: p_leader,
            text: "/story sammeln".into(),
        });
        assert!(drain_messages(&mut rx_leader).iter().any(|m| matches!(
            m,
            ServerMessage::Notice { text } if text.contains("Zwischensequenz")
        )));
        assert!(drain_messages(&mut rx_member).is_empty());

        // 2. Leader frei, aber Member noch in Cutscene -> Member wird NICHT sofort teleportiert, sondern vorgemerkt:
        w.handle(WorldCmd::State {
            player_id: p_leader,
            state: PlayerState {
                seq: 2,
                position: Vec3::new(20_000.0, 20_000.0, 0.0),
                flags: 0,
                ..PlayerState::default()
            },
        });
        w.handle(WorldCmd::Chat {
            player_id: p_leader,
            text: "/story sammeln".into(),
        });
        assert!(
            !drain_messages(&mut rx_member)
                .iter()
                .any(|m| matches!(m, ServerMessage::Teleported { .. })),
            "Mitspieler in Cutscene darf nicht sofort teleportiert werden"
        );

        // Sobald Member seine Cutscene beendet, zieht der vorgemerkte Tether ihn automatisch nach:
        w.handle(WorldCmd::State {
            player_id: p_member,
            state: PlayerState {
                seq: 2,
                position: Vec3::new(5_000.0, 5_000.0, 0.0),
                flags: 0,
                ..PlayerState::default()
            },
        });
        assert!(
            drain_messages(&mut rx_member)
                .iter()
                .any(|m| matches!(m, ServerMessage::Teleported { .. })),
            "Nach Ende der Cutscene muss der aufgeschobene Nachzug feuern"
        );
    }
}
