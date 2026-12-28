//! Uma task por conexão QUIC: handshake, autenticação, leitura de mensagens/datagramas e
//! escrita da fila de saída.
//!
//! A sessão faz o IO de banco do jogador (autenticar o token, carregar o personagem, gravar o
//! visual, abrir/fechar a sessão de jogo, carregar progresso, inventário e pontos de viagem). O mundo
//! (`world/`) só recebe dados já validados no formato; as regras de jogo (recarga, alcance,
//! PvP, estoque) são dele.

use std::sync::Arc;
use std::time::Duration;

use arcantia_net::{ControlRecv, ControlSend, ControlStream, NetError};
use arcantia_protocol::{
    CharacterLook, ClientDatagram, ClientMessage, Gender, Hello, PROTOCOL_VERSION, PlayerId,
    RejectReason, ServerMessage, codec, validate,
};
use quinn::Connection;
use tokio::sync::mpsc;
use tracing::{Instrument, debug, error, info, info_span, warn};

use crate::Shared;
use crate::db::{Account, AccountId, StoredGameState};
use crate::net::reach::Proto;
use crate::security::auth;
use crate::security::crypto::context;
use crate::world::{JoinRequest, Joined, OUTBOUND_CAPACITY, WorldCmd};

/// Tempo que o cliente tem para abrir o stream e mandar a primeira mensagem.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Maior texto de chat (bytes) que segue inteiro para o mundo, que limpa e valida.
const CHAT_RAW_MAX: usize = validate::CHAT_MAX * 16;
/// Tempo de espera para o cliente ler a resposta antes de fecharmos a conexão.
const LINGER: Duration = Duration::from_secs(2);

pub async fn run(incoming: quinn::Incoming, shared: Arc<Shared>) {
    let remote = incoming.remote_address();
    let span = info_span!("conn", %remote);
    async move {
        let connection = match incoming.await {
            Ok(c) => c,
            Err(e) => {
                debug!(error = %e, "handshake QUIC falhou");
                return;
            }
        };
        shared.contact.note(Proto::Udp, remote.ip());
        if let Err(e) = handle(connection, shared).await {
            debug!(error = %e, "sessão encerrada com erro");
        }
    }
    .instrument(span)
    .await;
}

async fn handle(connection: Connection, shared: Arc<Shared>) -> Result<(), NetError> {
    let (send, recv) = tokio::time::timeout(HANDSHAKE_TIMEOUT, connection.accept_bi())
        .await
        .map_err(|_| NetError::Timeout)??;
    let mut control = ControlStream::new(send, recv);
    let raw = tokio::time::timeout(HANDSHAKE_TIMEOUT, control.recv.recv_raw())
        .await
        .map_err(|_| NetError::Timeout)??;

    let first = match codec::decode::<ClientMessage>(&raw) {
        Ok(msg) => msg,
        Err(e) => {
            // Cliente de outra versão: o layout do Hello mudou, mas o 1º campo é a versão.
            let reason = match codec::peek_hello_version(&raw) {
                Some(v) if v != PROTOCOL_VERSION => RejectReason::VersionMismatch {
                    server: PROTOCOL_VERSION,
                    client: v,
                },
                _ => RejectReason::ProtocolViolation(format!("mensagem inicial inválida: {e}")),
            };
            return reject(&connection, &mut control, reason).await;
        }
    };

    match first {
        ClientMessage::StatusRequest => {
            let status = shared
                .world
                .status()
                .await
                .map_err(|_| NetError::StreamClosed)?;
            control.send(&ServerMessage::Status(status)).await?;
            linger_and_close(&connection, &mut control.send, b"status").await;
            Ok(())
        }
        ClientMessage::Hello(hello) => match authenticate(&shared, &hello).await {
            Ok(account) => enter(connection, control, shared, hello, account).await,
            Err(reason) => {
                info!(%reason, "conexão recusada");
                reject(&connection, &mut control, reason).await
            }
        },
        other => {
            let reason = RejectReason::ProtocolViolation(format!(
                "primeira mensagem deve ser Hello ou StatusRequest, recebido {other:?}"
            ));
            reject(&connection, &mut control, reason).await
        }
    }
}

/// Valida versão, token e banimento. Nada do que o cliente diz sobre si é aceito: a conta
/// vem do token.
async fn authenticate(shared: &Shared, hello: &Hello) -> Result<Account, RejectReason> {
    if hello.protocol_version != PROTOCOL_VERSION {
        return Err(RejectReason::VersionMismatch {
            server: PROTOCOL_VERSION,
            client: hello.protocol_version,
        });
    }
    if !validate::session_token(&hello.session_token) {
        return Err(RejectReason::InvalidSession);
    }
    let now = crate::now_unix();
    let account = shared
        .store
        .session_account(auth::token_hash(&hello.session_token), now)
        .await
        .map_err(|e| {
            error!("banco indisponível ao autenticar: {e}");
            RejectReason::ProtocolViolation("servidor indisponível".into())
        })?
        .ok_or(RejectReason::InvalidSession)?;
    let banned = shared.config.is_banned(&account.username)
        || shared
            .store
            .active_ban(account.id, now)
            .await
            .map_err(|e| {
                error!("banco indisponível ao checar banimento: {e}");
                RejectReason::ProtocolViolation("servidor indisponível".into())
            })?
            .is_some();
    if banned {
        return Err(RejectReason::Banned);
    }
    Ok(account)
}

async fn enter(
    connection: Connection,
    mut control: ControlStream,
    shared: Arc<Shared>,
    hello: Hello,
    account: Account,
) -> Result<(), NetError> {
    let character = match shared.store.load_full_character(&account).await {
        Ok(Some(c)) => c,
        Ok(None) => return reject(&connection, &mut control, RejectReason::NoCharacter).await,
        Err(e) => {
            error!("banco indisponível ao carregar personagem: {e}");
            let reason = RejectReason::ProtocolViolation("servidor indisponível".into());
            return reject(&connection, &mut control, reason).await;
        }
    };

    let (out_tx, out_rx) = mpsc::channel(OUTBOUND_CAPACITY);
    let progress = match shared.store.progress(account.id).await {
        Ok(p) => p,
        Err(e) => {
            error!(
                account_id = account.id,
                "banco indisponível ao carregar progresso: {e}"
            );
            let reason = RejectReason::ProtocolViolation("servidor indisponível".into());
            return reject(&connection, &mut control, reason).await;
        }
    };
    let inventory = match shared
        .store
        .inventory(account.id, shared.config.gameplay.starting_gold)
        .await
    {
        Ok(i) => i,
        Err(e) => {
            error!(
                account_id = account.id,
                "banco indisponível ao carregar inventário: {e}"
            );
            let reason = RejectReason::ProtocolViolation("servidor indisponível".into());
            return reject(&connection, &mut control, reason).await;
        }
    };
    let waypoints = match shared.store.discovered_waypoints(account.id).await {
        Ok(w) => w,
        Err(e) => {
            error!(
                account_id = account.id,
                "banco indisponível ao carregar pontos de viagem: {e}"
            );
            let reason = RejectReason::ProtocolViolation("servidor indisponível".into());
            return reject(&connection, &mut control, reason).await;
        }
    };
    let outfit = match shared.store.load_outfit(account.id).await {
        Ok(o) => o,
        Err(e) => {
            error!(
                account_id = account.id,
                "banco indisponível ao carregar outfit: {e}"
            );
            let reason = RejectReason::ProtocolViolation("servidor indisponível".into());
            return reject(&connection, &mut control, reason).await;
        }
    };
    let spell_slots = match shared.store.load_spell_slots(account.id).await {
        Ok(s) => s,
        Err(e) => {
            error!(
                account_id = account.id,
                "banco indisponível ao carregar spell_slots: {e}"
            );
            let reason = RejectReason::ProtocolViolation("servidor indisponível".into());
            return reject(&connection, &mut control, reason).await;
        }
    };
    let mut game_state = match shared.store.load_game_state(account.id).await {
        Ok(g) => g,
        Err(e) => {
            error!(
                account_id = account.id,
                "banco indisponível ao carregar game_state: {e}"
            );
            let reason = RejectReason::ProtocolViolation("servidor indisponível".into());
            return reject(&connection, &mut control, reason).await;
        }
    };
    if let Some(member_gs) = &game_state
        && let Ok(Some((leader_acc, leader_live_gs))) = shared.world.story_merge_leader().await
        && leader_acc != account.id
    {
        let leader_gs = match leader_live_gs {
            Some(gs) => Some(gs),
            None => shared.store.load_game_state(leader_acc).await.ok().flatten(),
        };
        if let Some(lgs) = leader_gs
            && let Ok(Some(merged)) =
                crate::db::story_merge::merge_compressed_story_tables(&lgs, member_gs).await
        {
            info!(
                account_id = account.id,
                leader_account_id = leader_acc,
                bytes = merged.data.len(),
                "Story-Tabellen des Gruppenleiters in Spielstand des Mitspielers gemergt"
            );
            let _ = shared
                .store
                .save_game_state(account.id, &merged, crate::now_unix())
                .await;
            game_state = Some(merged);
        }
    }
    let request = JoinRequest {
        account_id: account.id,
        username: account.username.clone(),
        role: account.role,
        character,
        progress,
        inventory,
        waypoints,
        outfit,
        spell_slots,
        game_state,
        client_version: hello.client_version.chars().take(32).collect(),
        connection: connection.clone(),
        outbound: out_tx.clone(),
    };
    let joined = match shared.world.join(request).await {
        Ok(Ok(j)) => j,
        Ok(Err(reason)) => {
            info!(%reason, "entrada recusada pelo mundo");
            return reject(&connection, &mut control, reason).await;
        }
        Err(_) => return Err(NetError::StreamClosed),
    };
    let player_id = joined.welcome.player_id;
    if let Err(e) = send_welcome(&mut control, joined).await {
        // Já está no mundo: sem o `Leave`, ficaria online sem ninguém do outro lado.
        let _ = shared.world.send(WorldCmd::Leave { player_id }).await;
        return Err(e);
    }

    let now = crate::now_unix();
    let ip_enc = shared
        .keys
        .seal_ip(context::PLAY_SESSION_IP, connection.remote_address().ip());
    let play_session = shared
        .store
        .start_play_session(account.id, now, &hello.client_version, ip_enc)
        .await
        .map_err(|e| warn!("falha ao registrar sessão de jogo: {e}"))
        .ok();

    let span = info_span!("player", player_id, account_id = account.id);
    let ctx = PlayerCtx {
        player_id,
        account_id: account.id,
        shared: shared.clone(),
        out_tx,
    };
    let reason = play(connection, control, out_rx, &ctx)
        .instrument(span)
        .await;

    if let Some(id) = play_session
        && let Err(e) = shared
            .store
            .end_play_session(id, account.id, crate::now_unix(), reason)
            .await
    {
        warn!("falha ao fechar sessão de jogo: {e}");
    }
    Ok(())
}

/// Tudo o que o cliente precisa antes das mensagens da fila (que são posteriores à entrada):
/// `Welcome`, resto da lista de jogadores e histórico do chat.
async fn send_welcome(control: &mut ControlStream, joined: Joined) -> Result<(), NetError> {
    control
        .send(&ServerMessage::Welcome(Box::new(joined.welcome)))
        .await?;
    for info in joined.roster_rest {
        control.send(&ServerMessage::PlayerJoined(info)).await?;
    }
    if !joined.chat_history.is_empty() {
        control
            .send(&ServerMessage::ChatHistory(joined.chat_history))
            .await?;
    }
    Ok(())
}

async fn reject(
    connection: &Connection,
    control: &mut ControlStream,
    reason: RejectReason,
) -> Result<(), NetError> {
    control.send(&ServerMessage::Rejected(reason)).await?;
    linger_and_close(connection, &mut control.send, b"rejected").await;
    Ok(())
}

async fn linger_and_close(connection: &Connection, send: &mut ControlSend, reason: &[u8]) {
    send.finish();
    // Dá tempo para o cliente ler a resposta e fechar do lado dele.
    let _ = tokio::time::timeout(LINGER, connection.closed()).await;
    connection.close(0u32.into(), reason);
}

struct PlayerCtx {
    player_id: PlayerId,
    account_id: AccountId,
    shared: Arc<Shared>,
    /// Respostas diretas a este jogador (mesma fila usada pelo mundo).
    out_tx: mpsc::Sender<ServerMessage>,
}

/// Loop principal de um jogador conectado. Retorna o motivo do fim.
async fn play(
    connection: Connection,
    control: ControlStream,
    out_rx: mpsc::Receiver<ServerMessage>,
    ctx: &PlayerCtx,
) -> &'static str {
    let (send, recv) = control.split();
    let writer = tokio::spawn(write_outbound(send, out_rx, connection.clone()));

    let reason = read_inbound(&connection, recv, ctx).await;
    debug!(reason, "sessão finalizada");

    let _ = ctx
        .shared
        .world
        .send(WorldCmd::Leave {
            player_id: ctx.player_id,
        })
        .await;
    writer.abort();
    connection.close(0u32.into(), reason.as_bytes());
    reason
}

async fn write_outbound(
    mut send: ControlSend,
    mut out_rx: mpsc::Receiver<ServerMessage>,
    connection: Connection,
) {
    while let Some(msg) = out_rx.recv().await {
        let kicked = matches!(msg, ServerMessage::Kicked { .. });
        if send.send(&msg).await.is_err() {
            break;
        }
        if kicked {
            linger_and_close(&connection, &mut send, b"kicked").await;
            break;
        }
    }
}

/// Visual enviado pelo mod após o criador de personagem: valida, grava uma única vez e avisa.
async fn submit_look(
    ctx: &PlayerCtx,
    gender: Gender,
    look: CharacterLook,
) -> Result<(), &'static str> {
    let reply = match validate::created_character(gender, &look) {
        Err(why) => ServerMessage::LookRejected { reason: why },
        Ok(()) => match ctx
            .shared
            .store
            .save_look(ctx.account_id, gender, &look, crate::now_unix())
            .await
        {
            Ok(true) => {
                info!(account_id = ctx.account_id, "visual do personagem gravado");
                ctx.shared
                    .world
                    .send(WorldCmd::LookSaved {
                        account_id: ctx.account_id,
                        gender,
                        look: look.clone(),
                    })
                    .await
                    .map_err(|_| "world closed")?;
                ServerMessage::LookSaved { gender, look }
            }
            Ok(false) => ServerMessage::LookRejected {
                reason: "o visual deste personagem já foi definido".into(),
            },
            Err(e) => {
                error!("falha ao gravar visual: {e}");
                ServerMessage::LookRejected {
                    reason: "servidor indisponível; tente de novo".into(),
                }
            }
        },
    };
    ctx.out_tx.send(reply).await.map_err(|_| "outbound closed")
}

/// Setzt chunkweise empfangene komprimierte Spielstände pro Verbindung zusammen und prüft SHA-256.
#[derive(Default)]
struct GameStateAssembler {
    transfer_id: u32,
    total_chunks: u16,
    total_len: u32,
    sha256: [u8; 32],
    parts: Vec<Option<Vec<u8>>>,
    received: u16,
}

impl GameStateAssembler {
    fn push(
        &mut self,
        transfer_id: u32,
        chunk_index: u16,
        total_chunks: u16,
        total_len: u32,
        sha256: [u8; 32],
        data: Vec<u8>,
    ) -> Result<Option<StoredGameState>, &'static str> {
        if self.transfer_id != transfer_id || self.total_chunks != total_chunks || self.sha256 != sha256 {
            self.transfer_id = transfer_id;
            self.total_chunks = total_chunks;
            self.total_len = total_len;
            self.sha256 = sha256;
            self.parts = vec![None; usize::from(total_chunks)];
            self.received = 0;
        }
        let slot = self
            .parts
            .get_mut(usize::from(chunk_index))
            .ok_or("chunk_index außerhalb")?;
        if slot.is_none() {
            self.received = self.received.saturating_add(1);
        }
        *slot = Some(data);
        if self.received < self.total_chunks {
            return Ok(None);
        }
        let mut combined = Vec::with_capacity(self.total_len as usize);
        for part in self.parts.drain(..) {
            let bytes = part.ok_or("fehlender Chunk")?;
            if combined.len().saturating_add(bytes.len()) > arcantia_protocol::GAME_STATE_MAX_BYTES {
                return Err("Spielstand überschreitet Maximallimit");
            }
            combined.extend_from_slice(&bytes);
        }
        self.received = 0;
        if combined.len() != self.total_len as usize {
            return Err("Längenabweichung beim Spielstand-Upload");
        }
        use sha2::{Digest, Sha256};
        let actual: [u8; 32] = Sha256::digest(&combined).into();
        if actual != self.sha256 {
            return Err("SHA-256-Prüfsumme des Spielstands stimmt nicht");
        }
        Ok(Some(StoredGameState {
            data: combined,
            sha256: self.sha256,
        }))
    }
}

/// Lê mensagens de controle e datagramas até a sessão terminar. Retorna o motivo.
async fn read_inbound(connection: &Connection, recv: ControlRecv, ctx: &PlayerCtx) -> &'static str {
    let world = &ctx.shared.world;
    let player_id = ctx.player_id;
    // Leitura do controle em task própria: `select!` abaixo precisa de ramos cancel-safe.
    let mut control = recv.spawn_reader::<ClientMessage>();
    let mut game_state_rx = GameStateAssembler::default();
    loop {
        tokio::select! {
            // O controle primeiro: se a conexão cair logo depois de um chat, ele ainda é entregue.
            biased;
            msg = control.recv() => match msg.unwrap_or(Err(NetError::StreamClosed)) {
                Ok(ClientMessage::Chat { mut text }) => {
                    // Um quadro leva até 256 KiB: só segue o bastante para o mundo recusar.
                    if text.len() > CHAT_RAW_MAX {
                        text = text.chars().take(CHAT_RAW_MAX / 4).collect();
                    }
                    if world.send(WorldCmd::Chat { player_id, text }).await.is_err() {
                        return "world closed";
                    }
                }
                Ok(ClientMessage::SubmitLook { gender, look }) => {
                    if let Err(reason) = submit_look(ctx, gender, look).await {
                        return reason;
                    }
                }
                Ok(ClientMessage::Leave) => return "leave",
                Ok(ClientMessage::CastSpell { spell, target }) => {
                    // Formato aqui; regras de jogo (recarga, alcance, PvP) no mundo.
                    let cmd = match validate::cast(&spell, &target) {
                        Ok(()) => WorldCmd::CastSpell { player_id, spell, target },
                        Err(why) => {
                            debug!(why, "feitiço malformado");
                            let reply = ServerMessage::SpellRejected { spell, reason: why.into() };
                            if ctx.out_tx.try_send(reply).is_err() {
                                return "outbound full";
                            }
                            continue;
                        }
                    };
                    if world.send(cmd).await.is_err() {
                        return "world closed";
                    }
                }
                Ok(ClientMessage::Respawn) => {
                    if world.send(WorldCmd::Respawn { player_id }).await.is_err() {
                        return "world closed";
                    }
                }
                Ok(ClientMessage::InteractObject { object }) => {
                    let cmd = WorldCmd::InteractObject { player_id, object };
                    if world.send(cmd).await.is_err() {
                        return "world closed";
                    }
                }
                Ok(ClientMessage::TravelTo { waypoint }) => {
                    if !validate::content_id(&waypoint) {
                        warn!(player_id, "ponto de viagem inválido");
                        return "protocol violation";
                    }
                    let cmd = WorldCmd::TravelTo { player_id, waypoint };
                    if world.send(cmd).await.is_err() {
                        return "world closed";
                    }
                }
                Ok(ClientMessage::MapExport { request, objects, done }) => {
                    let valid = objects.len() <= arcantia_protocol::world_map::MAP_EXPORT_CHUNK_MAX
                        && objects.iter().all(|o| validate::native_object(o).is_ok());
                    if !valid {
                        warn!(player_id, "exportação do mapa inválida");
                        return "protocol violation";
                    }
                    let cmd = WorldCmd::MapExportChunk { player_id, request, objects, done };
                    if world.send(cmd).await.is_err() {
                        return "world closed";
                    }
                }
                Ok(ClientMessage::Interact { entity }) => {
                    if world.send(WorldCmd::Interact { player_id, entity }).await.is_err() {
                        return "world closed";
                    }
                }
                Ok(ClientMessage::BuyItem { npc, item, quantity }) => {
                    let cmd = match validate::purchase(&item, quantity) {
                        Ok(()) => WorldCmd::BuyItem { player_id, npc, item, quantity },
                        Err(why) => {
                            let reply = ServerMessage::PurchaseRejected { reason: why.into() };
                            if ctx.out_tx.try_send(reply).is_err() {
                                return "outbound full";
                            }
                            continue;
                        }
                    };
                    if world.send(cmd).await.is_err() {
                        return "world closed";
                    }
                }
                Ok(ClientMessage::HostNpcsSpawned(npcs)) => {
                    if npcs.len() <= arcantia_protocol::HOST_NPC_MAX {
                        let cmd = WorldCmd::HostNpcsSpawned { player_id, npcs };
                        if world.send(cmd).await.is_err() {
                            return "world closed";
                        }
                    }
                }
                Ok(ClientMessage::HostNpcsDespawned(ids)) => {
                    if ids.len() <= arcantia_protocol::HOST_NPC_MAX * 2 {
                        let cmd = WorldCmd::HostNpcsDespawned { player_id, ids };
                        if world.send(cmd).await.is_err() {
                            return "world closed";
                        }
                    }
                }
                Ok(ClientMessage::UpdateOutfit(outfit)) => {
                    match validate::character_outfit(&outfit) {
                        Ok(()) => {
                            let cmd = WorldCmd::UpdateOutfit { player_id, outfit };
                            if world.send(cmd).await.is_err() {
                                return "world closed";
                            }
                        }
                        Err(why) => {
                            debug!(player_id, why, "ungültiges Outfit-Update verworfen");
                        }
                    }
                }
                Ok(ClientMessage::UpdateSpellSlots(slots)) => {
                    match validate::spell_slots(&slots) {
                        Ok(()) => {
                            let cmd = WorldCmd::UpdateSpellSlots { player_id, slots };
                            if world.send(cmd).await.is_err() {
                                return "world closed";
                            }
                        }
                        Err(why) => {
                            debug!(player_id, why, "ungültige Zauber-Slots verworfen");
                        }
                    }
                }
                Ok(ClientMessage::GameStateChunk {
                    transfer_id,
                    chunk_index,
                    total_chunks,
                    total_len,
                    sha256,
                    data,
                }) => match validate::game_state_chunk(chunk_index, total_chunks, total_len, &data)
                {
                    Ok(()) => match game_state_rx.push(
                        transfer_id,
                        chunk_index,
                        total_chunks,
                        total_len,
                        sha256,
                        data,
                    ) {
                        Ok(Some(state)) => {
                            let cmd = WorldCmd::UpdateGameState { player_id, state };
                            if world.send(cmd).await.is_err() {
                                return "world closed";
                            }
                        }
                        Ok(None) => {}
                        Err(why) => {
                            warn!(player_id, why, "Spielstand-Snapshot verworfen");
                        }
                    },
                    Err(why) => {
                        debug!(player_id, why, "ungültiger GameStateChunk verworfen");
                    }
                },
                Ok(ClientMessage::ReportStoryDelta(delta)) => {
                    match validate::story_delta(&delta) {
                        Ok(()) => {
                            if !delta.is_empty() {
                                let cmd = WorldCmd::ReportStoryDelta { player_id, delta };
                                if world.send(cmd).await.is_err() {
                                    return "world closed";
                                }
                            }
                        }
                        Err(why) => {
                            debug!(player_id, why, "ungültiges StoryDelta verworfen");
                        }
                    }
                }
                Ok(ClientMessage::UpdateHostNpcVitals(vitals)) => {
                    match validate::host_npc_vitals(&vitals) {
                        Ok(()) => {
                            let cmd = WorldCmd::UpdateHostNpcVitals { player_id, vitals };
                            if world.send(cmd).await.is_err() {
                                return "world closed";
                            }
                        }
                        Err(why) => {
                            debug!(player_id, why, "ungültige HostNpcVitals verworfen");
                        }
                    }
                }
                Ok(ClientMessage::ReportHermesEvent(event)) => {
                    match validate::hermes_event(&event) {
                        Ok(()) => {
                            let cmd = WorldCmd::ReportHermesEvent { player_id, event };
                            if world.send(cmd).await.is_err() {
                                return "world closed";
                            }
                        }
                        Err(why) => {
                            debug!(player_id, why, "ungültiges HermesEvent verworfen");
                        }
                    }
                }
                Ok(ClientMessage::ReportSceneRig(event)) => {
                    match validate::scenerig_event(&event) {
                        Ok(()) => {
                            let cmd = WorldCmd::ReportSceneRig { player_id, event };
                            if world.send(cmd).await.is_err() {
                                return "world closed";
                            }
                        }
                        Err(why) => {
                            debug!(player_id, why, "ungültiges SceneRigEvent verworfen");
                        }
                    }
                }
                Ok(ClientMessage::ReportLevelChange {
                    level_name,
                    position,
                    yaw,
                }) => match validate::level_change(&level_name, position, yaw) {
                    Ok(()) => {
                        let cmd = WorldCmd::ReportLevelChange {
                            player_id,
                            level_name,
                            position,
                            yaw,
                        };
                        if world.send(cmd).await.is_err() {
                            return "world closed";
                        }
                    }
                    Err(why) => {
                        debug!(player_id, why, "ungültiger ReportLevelChange verworfen");
                    }
                },
                Ok(other) => {
                    warn!(?other, "mensagem fora de contexto");
                    return "protocol violation";
                }
                Err(NetError::StreamClosed) => return "stream closed",
                Err(NetError::Codec(e)) => {
                    warn!(error = %e, "mensagem malformada");
                    return "malformed message";
                }
                Err(_) => return "connection lost",
            },
            dg = connection.read_datagram() => match dg {
                Ok(bytes) => match codec::decode::<ClientDatagram>(&bytes) {
                    Ok(ClientDatagram::State(state)) => {
                        if world.send(WorldCmd::State { player_id, state }).await.is_err() {
                            return "world closed";
                        }
                    }
                    Ok(ClientDatagram::HostNpcStates(snapshot)) => {
                        if snapshot.entities.len() <= arcantia_protocol::HOST_NPC_MAX {
                            let cmd = WorldCmd::HostNpcStates {
                                player_id,
                                states: snapshot.entities,
                            };
                            if world.send(cmd).await.is_err() {
                                return "world closed";
                            }
                        }
                    }
                    Err(e) => debug!(error = %e, "datagrama malformado descartado"),
                },
                Err(_) => return "connection lost",
            },
        }
    }
}
