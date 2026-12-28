//! Cliente de rede rodando em uma thread própria com runtime tokio.
//!
//! O loop do jogo é síncrono; ele conversa com esta thread por canais:
//! - [`NetClient::send_state`], [`NetClient::chat`], [`NetClient::cast_spell`]...: jogo → rede
//!   (não bloqueiam);
//! - [`NetClient::poll`]: rede → jogo (drena eventos pendentes, não bloqueia).
//!
//! Reconexão (#28): se a conexão cair por motivo de rede, a thread tenta de novo com o mesmo
//! token, com espera exponencial ([`super::reconnect::Backoff`]). A cada sucesso chega um novo
//! [`NetEvent::Connected`]; o runtime reconcilia bonecos e entidades.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc as std_mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use arcantia_net::{CertVerification, ClientSession, NetError};
use arcantia_protocol::handoff::LaunchTicket;
use arcantia_protocol::world_map::MAP_EXPORT_CHUNK_MAX;
use arcantia_protocol::{
    CharacterLook, ClientMessage, EntityId, EntityInfo, EntitySnapshot, Gender, Hello, MapObjectId,
    NativeObject, PROTOCOL_VERSION, PlayerState, ServerDatagram, ServerMessage, Snapshot, Target,
    Welcome, validate,
};
use tokio::sync::mpsc;
use tracing::{info, warn};

use super::reconnect::{Backoff, DisconnectCause};

/// Eventos entregues ao loop do jogo.
#[derive(Debug, Clone)]
pub enum NetEvent {
    /// Entrou no servidor (primeira conexão ou reconexão).
    Connected(Box<Welcome>),
    Message(Box<ServerMessage>),
    Snapshot(Snapshot),
    Entities(EntitySnapshot),
    /// A conexão caiu e a thread vai tentar de novo em `retry_in`.
    ConnectionLost {
        reason: String,
        retry_in: Duration,
        attempt: u32,
    },
    /// Fim definitivo da sessão (sem novas tentativas).
    Disconnected(String),
}

#[derive(Debug)]
enum NetCommand {
    State(PlayerState),
    HostNpcStates(EntitySnapshot),
    Control(ClientMessage),
    Leave,
}

/// Opções da conexão.
#[derive(Debug, Clone)]
pub struct NetOptions {
    /// Reconectar sozinho quando a conexão cair.
    pub reconnect: bool,
    pub backoff: Backoff,
}

impl Default for NetOptions {
    fn default() -> Self {
        Self {
            reconnect: true,
            backoff: Backoff::default(),
        }
    }
}

#[derive(Debug)]
pub struct NetClient {
    commands: mpsc::UnboundedSender<NetCommand>,
    events: std_mpsc::Receiver<NetEvent>,
    connected: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl NetClient {
    /// Inicia a conexão em background usando os dados do ticket (com reconexão automática).
    pub fn start(ticket: LaunchTicket) -> Self {
        Self::start_with(ticket, NetOptions::default())
    }

    pub fn start_with(ticket: LaunchTicket, options: NetOptions) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (evt_tx, evt_rx) = std_mpsc::channel();
        let connected = Arc::new(AtomicBool::new(false));
        let connected_bg = Arc::clone(&connected);
        let thread = std::thread::Builder::new()
            .name("arcantia-net".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        connected_bg.store(false, Ordering::Release);
                        let _ = evt_tx.send(NetEvent::Disconnected(format!("tokio: {e}")));
                        return;
                    }
                };
                runtime.block_on(run(ticket, options, cmd_rx, evt_tx, connected_bg));
            })
            .ok();
        Self {
            commands: cmd_tx,
            events: evt_rx,
            connected,
            thread,
        }
    }

    /// `true`, solange eine aktive QUIC-Session steht (`true` direkt nach `Connected`,
    /// sofort `false` bei Verbindungsabbruch/`ConnectionLost`/`Disconnected`).
    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Acquire)
    }

    fn control(&self, msg: ClientMessage) {
        let _ = self.commands.send(NetCommand::Control(msg));
    }

    pub fn send_state(&self, state: PlayerState) {
        let _ = self.commands.send(NetCommand::State(state));
    }

    pub fn send_host_npcs_spawned(&self, npcs: Vec<EntityInfo>) {
        if !npcs.is_empty() {
            self.control(ClientMessage::HostNpcsSpawned(npcs));
        }
    }

    pub fn send_host_npcs_despawned(&self, ids: Vec<EntityId>) {
        if !ids.is_empty() {
            self.control(ClientMessage::HostNpcsDespawned(ids));
        }
    }

    pub fn send_host_npc_states(&self, snap: EntitySnapshot) {
        if !snap.entities.is_empty() {
            let _ = self.commands.send(NetCommand::HostNpcStates(snap));
        }
    }

    /// Envia uma mensagem de chat (já validada pelo HUD; validada de novo aqui).
    pub fn chat(&self, text: String) {
        match validate::chat(&text) {
            Ok(text) => self.control(ClientMessage::Chat { text }),
            Err(why) => warn!(%why, "chat não enviado"),
        }
    }

    /// Envia o corpo e o visual criados no jogo para o servidor gravar.
    pub fn submit_look(&self, gender: Gender, look: CharacterLook) {
        self.control(ClientMessage::SubmitLook { gender, look });
    }

    /// Sendet die aktuell getragene Kleidung / Transmog an den Server (v8).
    pub fn update_outfit(&self, outfit: arcantia_protocol::CharacterOutfit) {
        match validate::character_outfit(&outfit) {
            Ok(()) => self.control(ClientMessage::UpdateOutfit(outfit)),
            Err(why) => warn!(%why, "Outfit-Update ungültig, nicht gesendet"),
        }
    }

    /// Sendet die aktuelle Zauber-Slot-Belegung zum Speichern in der Server-DB (v9).
    pub fn update_spell_slots(&self, slots: Vec<arcantia_protocol::SavedSpellSlot>) {
        match validate::spell_slots(&slots) {
            Ok(()) => self.control(ClientMessage::UpdateSpellSlots(slots)),
            Err(why) => warn!(%why, "Zauber-Slots ungültig, nicht gesendet"),
        }
    }

    /// Sendet ein Vanilla-Story-Koop-Delta vom Gruppenleiter an den Server (v10).
    pub fn report_story_delta(&self, delta: arcantia_protocol::StoryDelta) {
        if delta.is_empty() {
            return;
        }
        match validate::story_delta(&delta) {
            Ok(()) => self.control(ClientMessage::ReportStoryDelta(delta)),
            Err(why) => warn!(%why, "StoryDelta ungültig, nicht gesendet"),
        }
    }

    /// Meldet geänderte Lebenspunkte oder den Tod gespiegelter Story-Gegner vom Gruppenleiter (v11).
    pub fn update_host_npc_vitals(&self, vitals: Vec<arcantia_protocol::HostNpcVitals>) {
        if vitals.is_empty() {
            return;
        }
        for chunk in vitals.chunks(arcantia_protocol::HOST_NPC_VITALS_BATCH_MAX) {
            let batch = chunk.to_vec();
            match validate::host_npc_vitals(&batch) {
                Ok(()) => self.control(ClientMessage::UpdateHostNpcVitals(batch)),
                Err(why) => warn!(%why, "HostNpcVitals ungültig, nicht gesendet"),
            }
        }
    }

    /// Sendet ein lokal ausgelöstes `Hermes`-Rätsel-/Trigger-Event an den Server (v11).
    pub fn report_hermes_event(&self, event: arcantia_protocol::HermesEvent) {
        match validate::hermes_event(&event) {
            Ok(()) => self.control(ClientMessage::ReportHermesEvent(event)),
            Err(why) => warn!(%why, "HermesEvent ungültig, nicht gesendet"),
        }
    }

    /// Sendet ein lokal ausgelöstes Welt-`SceneRigEvent` an den Server (v11 Stufe 3).
    pub fn report_scenerig(&self, event: arcantia_protocol::SceneRigEvent) {
        match validate::scenerig_event(&event) {
            Ok(()) => self.control(ClientMessage::ReportSceneRig(event)),
            Err(why) => warn!(%why, "SceneRigEvent ungültig, nicht gesendet"),
        }
    }

    /// Meldet einen Persistent-Level-/Dungeon-Wechsel vom Gruppenleiter an den Server (v11 Stufe 3).
    pub fn report_level_change(&self, level_name: String, position: arcantia_protocol::Vec3, yaw: f32) {
        match validate::level_change(&level_name, position, yaw) {
            Ok(()) => self.control(ClientMessage::ReportLevelChange {
                level_name,
                position,
                yaw,
            }),
            Err(why) => warn!(%why, "LevelChange ungültig, nicht gesendet"),
        }
    }

    /// Sendet einen zlib-komprimierten Vollspielstand in 64-KiB-Chunks an die Server-DB (v9).
    pub fn send_game_state(&self, transfer_id: u32, compressed: Vec<u8>, sha256: [u8; 32]) {
        use arcantia_protocol::{GAME_STATE_CHUNK_MAX, GAME_STATE_MAX_BYTES};

        if compressed.is_empty() || compressed.len() > GAME_STATE_MAX_BYTES {
            warn!(bytes = compressed.len(), "Spielstand-Snapshot ungültig groß");
            return;
        }
        let chunks: Vec<&[u8]> = compressed.chunks(GAME_STATE_CHUNK_MAX).collect();
        let Ok(total_chunks) = u16::try_from(chunks.len()) else {
            return;
        };
        let Ok(total_len) = u32::try_from(compressed.len()) else {
            return;
        };
        for (idx, part) in chunks.into_iter().enumerate() {
            self.control(ClientMessage::GameStateChunk {
                transfer_id,
                chunk_index: idx as u16,
                total_chunks,
                total_len,
                sha256,
                data: part.to_vec(),
            });
        }
    }

    /// Relata um feitiço lançado (o servidor valida tudo).
    pub fn cast_spell(&self, spell: String, target: Target) {
        match validate::cast(&spell, &target) {
            Ok(()) => self.control(ClientMessage::CastSpell { spell, target }),
            Err(why) => warn!(%why, spell, "feitiço não relatado"),
        }
    }

    /// Pede para reaparecer depois de derrotado.
    pub fn respawn(&self) {
        self.control(ClientMessage::Respawn);
    }

    /// Fala com um NPC.
    pub fn interact(&self, entity: EntityId) {
        self.control(ClientMessage::Interact { entity });
    }

    /// Compra na loja de um NPC.
    pub fn buy(&self, npc: EntityId, item: String, quantity: u32) {
        match validate::purchase(&item, quantity) {
            Ok(()) => self.control(ClientMessage::BuyItem {
                npc,
                item,
                quantity,
            }),
            Err(why) => warn!(%why, item, "compra não enviada"),
        }
    }

    /// Usa um objeto do mapa (o servidor confere distância, chave e estado).
    pub fn interact_object(&self, object: MapObjectId) {
        self.control(ClientMessage::InteractObject { object });
    }

    /// Pede viagem rápida para um ponto já descoberto.
    pub fn travel_to(&self, waypoint: String) {
        if validate::content_id(&waypoint) {
            self.control(ClientMessage::TravelTo { waypoint });
        } else {
            warn!(waypoint, "ponto de viagem inválido: pedido não enviado");
        }
    }

    /// Um pedaço da exportação do mapa do jogo. Objetos que o servidor recusaria (ele derruba a
    /// sessão por isso) são descartados aqui, por garantia, e o pedaço é cortado no limite.
    pub fn map_export(&self, request: u32, mut objects: Vec<NativeObject>, done: bool) {
        let before = objects.len();
        objects.retain(|o| validate::native_object(o).is_ok());
        objects.truncate(MAP_EXPORT_CHUNK_MAX);
        if objects.len() != before {
            warn!(
                descartados = before - objects.len(),
                "objetos inválidos fora da exportação"
            );
        }
        self.control(ClientMessage::MapExport {
            request,
            objects,
            done,
        });
    }

    /// Drena os eventos pendentes sem bloquear.
    pub fn poll(&self) -> impl Iterator<Item = NetEvent> + '_ {
        self.events.try_iter()
    }

    /// Sai do servidor e espera a thread de rede terminar.
    pub fn shutdown(mut self) {
        self.connected.store(false, Ordering::Release);
        let _ = self.commands.send(NetCommand::Leave);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Conecta, serve e reconecta enquanto fizer sentido.
async fn run(
    ticket: LaunchTicket,
    options: NetOptions,
    mut commands: mpsc::UnboundedReceiver<NetCommand>,
    events: std_mpsc::Sender<NetEvent>,
    connected: Arc<AtomicBool>,
) {
    let mut backoff = options.backoff.clone();
    loop {
        let cause = match connect(&ticket).await {
            Ok(session) => {
                backoff.reset();
                connected.store(true, Ordering::Release);
                info!(player_id = session.welcome.player_id, server = %session.welcome.server_name, "conectado");
                let _ = events.send(NetEvent::Connected(Box::new(session.welcome.clone())));
                let cause = serve(session, &mut commands, &events).await;
                connected.store(false, Ordering::Release);
                cause
            }
            Err(NetError::Rejected(reason)) => DisconnectCause::Rejected(reason),
            Err(e) => DisconnectCause::Network(e.to_string()),
        };
        connected.store(false, Ordering::Release);
        info!(cause = %cause.describe(), "sessão de rede terminou");
        if !options.reconnect || !cause.is_retryable() {
            let _ = events.send(NetEvent::Disconnected(cause.describe()));
            return;
        }
        let Some(delay) = backoff.next_delay() else {
            let _ = events.send(NetEvent::Disconnected(format!(
                "{} (tentativas de reconexão esgotadas)",
                cause.describe()
            )));
            return;
        };
        let _ = events.send(NetEvent::ConnectionLost {
            reason: cause.describe(),
            retry_in: delay,
            attempt: backoff.attempt(),
        });
        // Espera atendendo a pedidos de saída; o resto (posição, chat) é descartado.
        let sleep = tokio::time::sleep(delay);
        tokio::pin!(sleep);
        loop {
            tokio::select! {
                () = &mut sleep => break,
                cmd = commands.recv() => match cmd {
                    Some(NetCommand::Leave) | None => {
                        let _ = events.send(NetEvent::Disconnected(DisconnectCause::Left.describe()));
                        return;
                    }
                    Some(_) => {}
                },
            }
        }
        info!(attempt = backoff.attempt(), "reconectando");
    }
}

async fn connect(ticket: &LaunchTicket) -> Result<ClientSession, NetError> {
    let verification = match &ticket.cert_fingerprint {
        Some(fp) => CertVerification::Pinned(fp.clone()),
        None => {
            warn!("ticket sem fingerprint: certificado do servidor NÃO será verificado");
            CertVerification::InsecureAcceptAny
        }
    };
    let hello = Hello {
        protocol_version: PROTOCOL_VERSION,
        client_version: env!("CARGO_PKG_VERSION").into(),
        session_token: ticket.session_token.clone(),
    };
    info!(server = %ticket.server_address, username = %ticket.username, "conectando");
    ClientSession::connect(&ticket.server_address, verification, hello).await
}

/// Atende uma sessão até ela terminar. Devolve o motivo.
async fn serve(
    session: ClientSession,
    commands: &mut mpsc::UnboundedReceiver<NetCommand>,
    events: &std_mpsc::Sender<NetEvent>,
) -> DisconnectCause {
    let ClientSession {
        connection,
        control,
        ..
    } = session;
    let (mut send, recv) = control.split();
    // Leitura em task própria: o `select!` abaixo exige ramos cancel-safe.
    let mut recv = recv.spawn_reader::<ServerMessage>();
    let mut kicked: Option<String> = None;

    loop {
        tokio::select! {
            cmd = commands.recv() => match cmd {
                Some(NetCommand::State(state)) => {
                    let _ = arcantia_net::client::send_datagram(
                        &connection,
                        &arcantia_protocol::ClientDatagram::State(state),
                    );
                }
                Some(NetCommand::HostNpcStates(snap)) => {
                    let _ = arcantia_net::client::send_datagram(
                        &connection,
                        &arcantia_protocol::ClientDatagram::HostNpcStates(snap),
                    );
                }
                Some(NetCommand::Control(msg)) => {
                    if let Err(e) = send.send(&msg).await {
                        break kicked.map_or_else(|| DisconnectCause::Network(e.to_string()), DisconnectCause::Kicked);
                    }
                }
                Some(NetCommand::Leave) | None => {
                    let _ = send.send(&ClientMessage::Leave).await;
                    send.finish();
                    connection.close(0u32.into(), b"leave");
                    break DisconnectCause::Left;
                }
            },
            msg = recv.recv() => match msg.unwrap_or(Err(NetError::StreamClosed)) {
                Ok(msg) => {
                    if let ServerMessage::Kicked { reason } = &msg {
                        kicked = Some(reason.clone());
                    }
                    let _ = events.send(NetEvent::Message(Box::new(msg)));
                }
                Err(e) => {
                    break kicked.map_or_else(|| DisconnectCause::Network(e.to_string()), DisconnectCause::Kicked);
                }
            },
            dg = arcantia_net::client::recv_datagram::<ServerDatagram>(&connection) => match dg {
                Ok(ServerDatagram::Snapshot(snap)) => {
                    let _ = events.send(NetEvent::Snapshot(snap));
                }
                Ok(ServerDatagram::Entities(snap)) => {
                    let _ = events.send(NetEvent::Entities(snap));
                }
                Err(NetError::Codec(e)) => warn!(error = %e, "datagrama inválido"),
                Err(e) => {
                    break kicked.map_or_else(|| DisconnectCause::Network(e.to_string()), DisconnectCause::Kicked);
                }
            },
        }
    }
}
