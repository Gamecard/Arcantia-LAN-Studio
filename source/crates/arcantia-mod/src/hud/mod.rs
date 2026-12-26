//! HUD do ARCANTIA dentro do jogo (#21, #26): **modelo puro**.
//!
//! Guarda o que o jogador precisa ver (estado da conexão, chat, jogadores, notificações,
//! vida/nível/XP, inventário, diálogo/loja, dica de interação, relógio, zona, menu de viagem
//! rápida e textos do mapa no mundo) e transforma teclas em
//! comandos ([`HudCommand`]). A cada tick o runtime gera um [`draw::HudFrame`] e o entrega ao
//! `GameBridge::render_hud`; a camada gráfica (no jogo: `ue::overlay`, desenhando no canvas do
//! próprio `AHUD` do jogo) só executa os comandos. Nada aqui toca o jogo.

pub mod draw;
pub mod keys;

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use arcantia_protocol::validate::CHAT_MAX;
use arcantia_protocol::{
    Dialogue, EntityId, Inventory, MapObjectId, PvpMode, Vec3, Vitals, WaypointInfo, Weather,
    ZoneInfo,
};

use self::draw::{
    Align, HudFrame, Rgba, Row, TextStyle, VIRTUAL_HEIGHT, VIRTUAL_WIDTH, Weight, palette, size,
    text_width,
};
use self::keys::{Key, KeyBindings};
use crate::sync::map::{MapLabel, ZoneChange};

/// Linhas de chat guardadas.
pub const CHAT_HISTORY: usize = 50;
/// Linhas de chat visíveis com o chat fechado / aberto.
pub const CHAT_VISIBLE_CLOSED: usize = 6;
pub const CHAT_VISIBLE_OPEN: usize = 12;
/// Com o chat fechado, só aparecem mensagens mais novas que isto.
pub const CHAT_FADE: Duration = Duration::from_secs(30);
/// Notificações simultâneas e tempo na tela.
pub const NOTIFICATIONS_MAX: usize = 5;
pub const NOTIFICATION_TTL: Duration = Duration::from_secs(6);
/// Tempo da faixa de zona na tela.
pub const ZONE_BANNER_TTL: Duration = Duration::from_secs(4);
/// Linhas visíveis no menu de viagem rápida.
pub const TRAVEL_VISIBLE: usize = 10;

/// Entrada de teclado já traduzida pela camada de plataforma.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputEvent {
    /// Tecla pressionada (sem repetição automática).
    KeyDown(Key),
    /// Caractere digitado (só chega com a captura de texto ligada).
    Char(char),
}

/// O que o HUD pede ao runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HudCommand {
    SendChat(String),
    Interact(EntityId),
    Buy {
        npc: EntityId,
        item: String,
    },
    Respawn,
    /// Usar um objeto do mapa (porta, baú, ponto de viagem).
    InteractObject(MapObjectId),
    /// Viajar para um ponto de viagem rápida.
    TravelTo(String),
}

/// O que a tecla de interagir faz agora.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InteractAction {
    /// Falar com um NPC do servidor.
    Npc(EntityId),
    /// Usar um objeto do mapa; `travel` = é um ponto de viagem (abre o menu também).
    Object { id: MapObjectId, travel: bool },
}

/// Dica de interação no centro da tela (o mais perto entre NPCs e objetos do mapa).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InteractHint {
    pub action: InteractAction,
    pub text: String,
}

/// Faixa de entrada/saída de zona.
#[derive(Debug, Clone, PartialEq)]
struct ZoneBanner {
    title: String,
    subtitle: Option<(String, Rgba)>,
    until: Instant,
}

/// Estado da conexão exibido no canto da tela.
#[derive(Debug, Clone, PartialEq)]
pub enum ConnectionState {
    Connecting,
    Connected,
    Reconnecting { attempt: u32, retry_at: Instant },
    Disconnected(String),
}

/// Tipo de notificação (define a cor).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeKind {
    Info,
    Good,
    Bad,
    Warn,
}

impl NoticeKind {
    fn color(self) -> Rgba {
        match self {
            Self::Info => palette::INFO,
            Self::Good => palette::GOOD,
            Self::Bad => palette::BAD,
            Self::Warn => palette::WARN,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Notification {
    text: String,
    kind: NoticeKind,
    until: Instant,
}

#[derive(Debug, Clone, PartialEq)]
struct ChatLine {
    at: Instant,
    /// Quem escreveu (mensagens de jogador); `None` = linha de sistema.
    author: Option<String>,
    text: String,
    color: Rgba,
}

/// Quem é o dono de um nome sobre a cabeça (define a cor).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlateKind {
    Player,
    Npc,
    Creature { hostile: bool },
}

/// Nome sobre a cabeça de um boneco.
#[derive(Debug, Clone, PartialEq)]
pub struct Nameplate {
    /// Ponto do mundo onde o nome aparece (acima da cabeça).
    pub world: Vec3,
    pub text: String,
    pub kind: PlateKind,
    /// Nível (criaturas).
    pub level: Option<u32>,
    /// Vida de 0 a 1, quando o servidor informou.
    pub health: Option<f32>,
}

#[derive(Debug)]
pub struct Hud {
    bindings: KeyBindings,
    connection: ConnectionState,
    server_name: String,
    pvp: String,
    player_name: String,
    chat: VecDeque<ChatLine>,
    input: Option<String>,
    notifications: VecDeque<Notification>,
    players: Vec<String>,
    show_players: bool,
    show_inventory: bool,
    vitals: Option<Vitals>,
    level: u32,
    experience: u64,
    inventory: Inventory,
    /// Catálogo do servidor (id → nome), recebido no `Welcome`.
    item_names: std::collections::HashMap<String, String>,
    dialogue: Option<Dialogue>,
    interact: Option<InteractHint>,
    dead: bool,
    clock: Option<(f32, Weather)>,
    nameplates: Vec<Nameplate>,
    map_labels: Vec<MapLabel>,
    zone_banner: Option<ZoneBanner>,
    /// Pontos de viagem rápida já descobertos.
    destinations: Vec<WaypointInfo>,
    /// Menu de viagem aberto, com a linha escolhida.
    travel_menu: Option<usize>,
}

impl Hud {
    pub fn new(bindings: KeyBindings) -> Self {
        Self {
            bindings,
            connection: ConnectionState::Connecting,
            server_name: String::new(),
            pvp: String::new(),
            player_name: String::new(),
            chat: VecDeque::new(),
            input: None,
            notifications: VecDeque::new(),
            players: Vec::new(),
            show_players: false,
            show_inventory: false,
            vitals: None,
            level: 0,
            experience: 0,
            inventory: Inventory::default(),
            item_names: std::collections::HashMap::new(),
            dialogue: None,
            interact: None,
            dead: false,
            clock: None,
            nameplates: Vec::new(),
            map_labels: Vec::new(),
            zone_banner: None,
            destinations: Vec::new(),
            travel_menu: None,
        }
    }

    pub fn bindings(&self) -> KeyBindings {
        self.bindings
    }

    // ----- estado vindo do runtime -----

    pub fn set_connection(&mut self, state: ConnectionState) {
        if matches!(
            state,
            ConnectionState::Disconnected(_) | ConnectionState::Reconnecting { .. }
        ) {
            // Sem conexão: janelas que dependem do servidor fecham.
            self.dialogue = None;
            self.interact = None;
            self.travel_menu = None;
        }
        self.connection = state;
    }

    pub fn connection(&self) -> &ConnectionState {
        &self.connection
    }

    pub fn set_server(&mut self, name: &str, pvp: &str) {
        self.server_name = name.to_owned();
        self.pvp = pvp.to_owned();
    }

    /// Nome do personagem local (cartão de status).
    pub fn set_player_name(&mut self, name: &str) {
        self.player_name = name.to_owned();
    }

    /// Mensagem de chat de um jogador.
    pub fn chat(&mut self, from: &str, text: &str, now: Instant) {
        self.push_line(Some(from.to_owned()), text.to_owned(), palette::TEXT, now);
    }

    /// Mensagens antigas, recebidas ao entrar. Numa reconexão, as que já estão na tela são puladas.
    pub fn chat_history(&mut self, entries: &[arcantia_protocol::ChatEntry], now: Instant) {
        // Só as mais novas: o resto da tela (boas-vindas, regras) precisa continuar visível.
        let skip = entries.len().saturating_sub(CHAT_HISTORY / 2);
        for e in &entries[skip..] {
            let seen = self
                .chat
                .iter()
                .any(|l| l.author.as_deref() == Some(e.nickname.as_str()) && l.text == e.text);
            if !seen {
                self.push_line(Some(e.nickname.clone()), e.text.clone(), palette::TEXT, now);
            }
        }
    }

    /// Linha de sistema no chat (avisos do servidor, entradas/saídas).
    pub fn system(&mut self, text: &str, now: Instant) {
        self.push_line(None, text.to_owned(), palette::GOLD, now);
    }

    fn push_line(&mut self, author: Option<String>, text: String, color: Rgba, now: Instant) {
        if self.chat.len() == CHAT_HISTORY {
            self.chat.pop_front();
        }
        self.chat.push_back(ChatLine {
            at: now,
            author,
            text,
            color,
        });
    }

    /// Notificação temporária no topo da tela.
    pub fn notify(&mut self, text: impl Into<String>, kind: NoticeKind, now: Instant) {
        if self.notifications.len() == NOTIFICATIONS_MAX {
            self.notifications.pop_front();
        }
        self.notifications.push_back(Notification {
            text: text.into(),
            kind,
            until: now + NOTIFICATION_TTL,
        });
    }

    pub fn set_players(&mut self, mut names: Vec<String>) {
        names.sort_by_key(|n| n.to_lowercase());
        self.players = names;
    }

    pub fn set_vitals(&mut self, vitals: Vitals) {
        self.vitals = Some(vitals);
        self.dead = vitals.is_dead();
    }

    pub fn set_progress(&mut self, level: u32, experience: u64) {
        self.level = level;
        self.experience = experience;
    }

    /// Troca o catálogo de itens (nomes exibidos).
    pub fn set_item_names(&mut self, items: &[arcantia_protocol::ItemInfo]) {
        self.item_names = items
            .iter()
            .map(|i| (i.id.clone(), i.name.clone()))
            .collect();
    }

    /// Nome exibido de um item (o id, se o servidor não informou o nome).
    pub fn item_name<'a>(&'a self, id: &'a str) -> &'a str {
        self.item_names.get(id).map_or(id, String::as_str)
    }

    pub fn set_inventory(&mut self, inventory: Inventory) {
        self.inventory = inventory;
    }

    pub fn inventory(&self) -> &Inventory {
        &self.inventory
    }

    pub fn set_dead(&mut self, dead: bool) {
        self.dead = dead;
    }

    pub fn is_dead(&self) -> bool {
        self.dead
    }

    pub fn open_dialogue(&mut self, dialogue: Dialogue) {
        self.dialogue = Some(dialogue);
    }

    pub fn close_dialogue(&mut self) {
        self.dialogue = None;
    }

    pub fn dialogue(&self) -> Option<&Dialogue> {
        self.dialogue.as_ref()
    }

    /// NPC interativo ao alcance (mostra a dica de tecla).
    pub fn set_interact_target(&mut self, target: Option<(EntityId, String)>) {
        self.interact = target.map(|(entity, name)| InteractHint {
            action: InteractAction::Npc(entity),
            text: format!("{} {name}", crate::lang::t("Sprechen mit", "Talk to")),
        });
    }

    /// NPC ou objeto do mapa ao alcance (o runtime escolhe o mais perto).
    pub fn set_interact_hint(&mut self, hint: Option<InteractHint>) {
        self.interact = hint;
    }

    pub fn interact_hint(&self) -> Option<&InteractHint> {
        self.interact.as_ref()
    }

    /// Textos do mapa no mundo (rótulos, pontos de viagem, marcadores de reserva).
    pub fn set_map_labels(&mut self, labels: Vec<MapLabel>) {
        self.map_labels = labels;
    }

    /// Entrou numa zona ou saiu: faixa no alto da tela por [`ZONE_BANNER_TTL`].
    pub fn zone_changed(&mut self, change: &ZoneChange, now: Instant) {
        let (title, subtitle) = match change {
            ZoneChange::Entered(zone) => (zone.name.clone(), zone_subtitle(zone)),
            ZoneChange::Left(zone) => (
                format!("{} {}", crate::lang::t("Verlasse", "Leaving"), zone.name),
                Some((
                    crate::lang::t("Server-Regeln aktiv", "Server rules active").to_owned(),
                    palette::MUTED,
                )),
            ),
        };
        self.zone_banner = Some(ZoneBanner {
            title,
            subtitle,
            until: now + ZONE_BANNER_TTL,
        });
    }

    /// Pontos de viagem rápida descobertos (menu).
    pub fn set_destinations(&mut self, destinations: Vec<WaypointInfo>) {
        self.destinations = destinations;
        if let Some(selected) = self.travel_menu.as_mut() {
            if self.destinations.is_empty() {
                self.travel_menu = None;
            } else {
                *selected = (*selected).min(self.destinations.len() - 1);
            }
        }
    }

    pub fn travel_menu_open(&self) -> bool {
        self.travel_menu.is_some()
    }

    fn open_travel_menu(&mut self, now: Instant) {
        if self.destinations.is_empty() {
            self.notify(
                crate::lang::t(
                    "Noch keine Schnellreisepunkte entdeckt",
                    "No fast-travel points discovered yet",
                ),
                NoticeKind::Info,
                now,
            );
        } else {
            self.travel_menu = Some(0);
        }
    }

    pub fn set_clock(&mut self, clock: Option<(f32, Weather)>) {
        self.clock = clock;
    }

    pub fn set_nameplates(&mut self, plates: Vec<Nameplate>) {
        self.nameplates = plates;
    }

    /// O HUD quer receber o teclado (chat ou loja aberta): a camada de plataforma deve
    /// segurar as teclas para o jogo não reagir a elas.
    pub fn wants_capture(&self) -> bool {
        self.input.is_some() || self.dialogue.is_some() || self.travel_menu.is_some()
    }

    pub fn chat_input(&self) -> Option<&str> {
        self.input.as_deref()
    }

    // ----- teclado -----

    pub fn on_input(&mut self, event: InputEvent, now: Instant) -> Vec<HudCommand> {
        if self.input.is_some() {
            return self.on_chat_input(event, now);
        }
        let InputEvent::KeyDown(key) = event else {
            return Vec::new();
        };
        if self.dialogue.is_some() {
            return self.on_dialogue_key(key);
        }
        if self.travel_menu.is_some() {
            return self.on_travel_key(key);
        }
        let b = self.bindings;
        if key == b.chat {
            if matches!(self.connection, ConnectionState::Connected) {
                self.input = Some(String::new());
            } else {
                self.notify(
                    crate::lang::t("Keine Verbindung zum Server", "Not connected to server"),
                    NoticeKind::Warn,
                    now,
                );
            }
        } else if key == b.players {
            self.show_players = !self.show_players;
        } else if key == b.inventory {
            self.show_inventory = !self.show_inventory;
        } else if key == b.interact {
            match self.interact.as_ref().map(|h| h.action) {
                Some(InteractAction::Npc(entity)) => return vec![HudCommand::Interact(entity)],
                Some(InteractAction::Object { id, travel }) => {
                    if travel {
                        self.open_travel_menu(now);
                    }
                    return vec![HudCommand::InteractObject(id)];
                }
                None => {}
            }
        } else if key == b.respawn && self.dead {
            return vec![HudCommand::Respawn];
        } else if key == b.travel {
            if matches!(self.connection, ConnectionState::Connected) {
                self.open_travel_menu(now);
            } else {
                self.notify(
                    crate::lang::t("Keine Verbindung zum Server", "Not connected to server"),
                    NoticeKind::Warn,
                    now,
                );
            }
        }
        Vec::new()
    }

    /// Menu de viagem: setas escolhem, `Enter` viaja, `1`–`9` viaja direto, `Esc` (ou a tecla
    /// do menu) fecha.
    fn on_travel_key(&mut self, key: Key) -> Vec<HudCommand> {
        let Some(selected) = self.travel_menu else {
            return Vec::new();
        };
        let count = self.destinations.len();
        if count == 0 || key == Key::ESCAPE || key == self.bindings.travel {
            self.travel_menu = None;
            return Vec::new();
        }
        let chosen = match key {
            Key::UP => {
                self.travel_menu = Some((selected + count - 1) % count);
                None
            }
            Key::DOWN => {
                self.travel_menu = Some((selected + 1) % count);
                None
            }
            Key::ENTER => Some(selected),
            k => k.digit().map(|n| n - 1).filter(|i| *i < count),
        };
        match chosen.and_then(|i| self.destinations.get(i)) {
            Some(target) => {
                let id = target.id.clone();
                self.travel_menu = None;
                vec![HudCommand::TravelTo(id)]
            }
            None => Vec::new(),
        }
    }

    fn on_chat_input(&mut self, event: InputEvent, now: Instant) -> Vec<HudCommand> {
        let Some(buffer) = self.input.as_mut() else {
            return Vec::new();
        };
        match event {
            InputEvent::Char(c) if !c.is_control() => {
                if buffer.chars().count() < CHAT_MAX {
                    buffer.push(c);
                }
            }
            InputEvent::Char(_) => {}
            InputEvent::KeyDown(Key::BACKSPACE) => {
                buffer.pop();
            }
            InputEvent::KeyDown(Key::ESCAPE) => self.input = None,
            InputEvent::KeyDown(Key::ENTER) => {
                let text = self.input.take().unwrap_or_default();
                if text.trim().is_empty() {
                    return Vec::new();
                }
                match arcantia_protocol::validate::chat(&text) {
                    Ok(clean) => return vec![HudCommand::SendChat(clean)],
                    Err(why) => {
                        let why_tr = crate::lang::translate_server_text(&why);
                        self.notify(
                            format!(
                                "{}: {why_tr}",
                                crate::lang::t("Nachricht nicht gesendet", "Message not sent")
                            ),
                            NoticeKind::Bad,
                            now,
                        )
                    }
                }
            }
            InputEvent::KeyDown(_) => {}
        }
        Vec::new()
    }

    fn on_dialogue_key(&mut self, key: Key) -> Vec<HudCommand> {
        let Some(dialogue) = &self.dialogue else {
            return Vec::new();
        };
        if key == Key::ESCAPE || key == self.bindings.interact {
            self.dialogue = None;
            return Vec::new();
        }
        if let Some(n) = key.digit()
            && let Some(offer) = dialogue.shop.get(n - 1)
        {
            return vec![HudCommand::Buy {
                npc: dialogue.entity,
                item: offer.item.clone(),
            }];
        }
        Vec::new()
    }

    // ----- desenho -----

    /// Remove o que expirou.
    pub fn prune(&mut self, now: Instant) {
        self.notifications.retain(|n| n.until > now);
        if self.zone_banner.as_ref().is_some_and(|b| b.until <= now) {
            self.zone_banner = None;
        }
    }

    /// Gera os comandos de desenho deste quadro.
    pub fn frame(&self, now: Instant) -> HudFrame {
        let mut f = HudFrame::default();
        self.draw_map_labels(&mut f);
        self.draw_nameplates(&mut f);
        self.draw_status(&mut f, now);
        self.draw_zone_banner(&mut f, now);
        self.draw_notifications(&mut f, now);
        self.draw_chat(&mut f, now);
        self.draw_side_panels(&mut f);
        self.draw_center(&mut f);
        f
    }

    /// Textos do mapa presos ao mundo, com a cor que o servidor mandou.
    fn draw_map_labels(&self, f: &mut HudFrame) {
        for label in &self.map_labels {
            let [r, g, b, a] = label.color.map(|c| f32::from(c) / 255.0);
            f.world_text(
                label.world,
                0.0,
                label.text.clone(),
                TextStyle::outlined(size::BODY, Rgba::new(r, g, b, a)).align(Align::Center),
            );
        }
    }

    /// Faixa de zona: nome grande no alto, com o resumo das regras embaixo; some no último
    /// segundo.
    fn draw_zone_banner(&self, f: &mut HudFrame, now: Instant) {
        let Some(banner) = self.zone_banner.as_ref().filter(|b| b.until > now) else {
            return;
        };
        let fade = banner
            .until
            .saturating_duration_since(now)
            .as_secs_f32()
            .min(1.0);
        let y = 300.0;
        let width = 900.0;
        let x = (VIRTUAL_WIDTH - width) / 2.0;
        f.gradient(
            x,
            y,
            width,
            110.0,
            palette::PANEL.with_alpha(0.0),
            palette::PANEL.with_alpha(0.7 * fade),
        );
        f.rect(
            x,
            y + 108.0,
            width,
            2.0,
            palette::FRAME_DIM.with_alpha(fade),
        );
        f.text(
            VIRTUAL_WIDTH / 2.0,
            y + 14.0,
            banner.title.clone(),
            TextStyle::outlined(size::TITLE + 8.0, palette::GOLD.with_alpha(fade))
                .align(Align::Center),
        );
        if let Some((text, color)) = &banner.subtitle {
            f.text(
                VIRTUAL_WIDTH / 2.0,
                y + 66.0,
                text.clone(),
                TextStyle::outlined(size::BODY, color.with_alpha(fade)).align(Align::Center),
            );
        }
    }

    /// Nomes sobre a cabeça: nome em negrito com contorno, nível das criaturas e barra de vida
    /// de quem está ferido (ou é hostil).
    fn draw_nameplates(&self, f: &mut HudFrame) {
        for plate in &self.nameplates {
            let color = match plate.kind {
                PlateKind::Player => palette::INFO,
                PlateKind::Npc => palette::GOLD,
                PlateKind::Creature { hostile: true } => palette::BAD,
                PlateKind::Creature { hostile: false } => palette::WARN,
            };
            let text = match plate.level {
                Some(level) => format!("{}  {} {level}", plate.text, crate::lang::t("St.", "Lv")),
                None => plate.text.clone(),
            };
            f.world_text(
                plate.world,
                -34.0,
                text,
                TextStyle::outlined(size::SMALL, color).align(Align::Center),
            );
            let hostile = matches!(plate.kind, PlateKind::Creature { hostile: true });
            if let Some(health) = plate.health.filter(|h| hostile || *h < 0.999) {
                let fill = if hostile {
                    palette::HEALTH_TOP
                } else {
                    palette::FRIEND_BAR
                };
                f.world_bar(plate.world, -8.0, 120.0, 9.0, health, fill);
            }
        }
    }

    /// Cartão do canto superior esquerdo: servidor, conexão, personagem, vida, ouro e relógio.
    fn draw_status(&self, f: &mut HudFrame, now: Instant) {
        // Hogwarts-Legacy-Stil oben links: kein klobiger Kasten, sondern nach rechts
        // ausblendender Schatten-Schleier, Altmessing-Raute + auslaufende Haarlinie,
        // smaragdgrüne Spieler-HP-Leiste und konturierte Pergament-Schrift.
        let (x, y, w) = (22.0, 20.0, 268.0);
        let h = 62.0;

        // Farbpalette im Hogwarts-Legacy-Look (Altmessing, Pergament, Smaragdgrün).
        const BRASS: Rgba = Rgba::new(0.82, 0.69, 0.40, 1.0);
        const PARCHMENT: Rgba = Rgba::new(0.95, 0.92, 0.84, 1.0);
        const EMERALD_TOP: Rgba = Rgba::new(0.32, 0.76, 0.49, 0.96);
        const EMERALD_BOT: Rgba = Rgba::new(0.14, 0.44, 0.27, 0.96);
        const EMERALD_GLINT: Rgba = Rgba::new(0.68, 0.95, 0.78, 0.55);
        const HP_BG: Rgba = Rgba::new(0.05, 0.08, 0.06, 0.72);
        const MUTED_PARCH: Rgba = Rgba::new(0.80, 0.77, 0.70, 0.92);

        let (conn_text, status_color) = match &self.connection {
            ConnectionState::Connecting => (
                Some(crate::lang::t("Verbinde...", "Connecting...").to_owned()),
                palette::WARN,
            ),
            ConnectionState::Connected => (None, EMERALD_TOP),
            ConnectionState::Reconnecting { attempt, retry_at } => {
                let secs = retry_at.saturating_duration_since(now).as_secs();
                let txt = if crate::lang::is_en() {
                    format!("Reconnecting #{attempt} ({secs}s)")
                } else {
                    format!("Neuverbindung #{attempt} ({secs}s)")
                };
                (Some(txt), palette::WARN)
            }
            ConnectionState::Disconnected(reason) => (
                Some(format!(
                    "{}: {}",
                    crate::lang::t("Getrennt", "Disconnected"),
                    crate::lang::translate_server_text(reason)
                )),
                palette::BAD,
            ),
        };

        // 1) Sanfter, nach rechts komplett ausblendender Schatten-Schleier (kein Kasten!).
        const FADE_STEPS: usize = 12;
        let step_w = w / FADE_STEPS as f32;
        for i in 0..FADE_STEPS {
            let t = i as f32 / (FADE_STEPS - 1) as f32;
            let alpha = 0.42 * (1.0 - t) * (1.0 - t);
            if alpha > 0.01 {
                f.rect(
                    x + i as f32 * step_w,
                    y,
                    step_w + 0.5,
                    h,
                    Rgba::new(0.03, 0.03, 0.035, alpha),
                );
            }
        }

        // 2) Kleines Hogwarts-Messing-Rauten-Emblem links neben dem Namen.
        let dx = x + 10.0;
        let dy = y + 12.0;
        f.rect(dx - 1.0, dy - 4.0, 2.0, 8.0, BRASS.with_alpha(0.85));
        f.rect(dx - 4.0, dy - 1.0, 8.0, 2.0, BRASS.with_alpha(0.85));
        f.rect(dx - 2.0, dy - 2.0, 4.0, 4.0, status_color);

        // 3) Zeile 1: Charakter-Name (Pergament, konturiert) + dezente Stufe (Altmessing).
        let title = conn_text.unwrap_or_else(|| {
            if self.player_name.is_empty() {
                crate::lang::t("Zauberer", "Wizard").to_owned()
            } else {
                self.player_name.clone()
            }
        });
        let title_color = if matches!(self.connection, ConnectionState::Connected) {
            PARCHMENT
        } else {
            status_color
        };
        f.text(
            x + 22.0,
            y + 3.0,
            title,
            TextStyle::outlined(19.0, title_color),
        );
        if self.level > 0 {
            let lvl = if crate::lang::is_en() {
                format!("Lv. {}", self.level)
            } else {
                format!("St. {}", self.level)
            };
            f.text(
                x + w - 18.0,
                y + 5.0,
                lvl,
                TextStyle::outlined(16.0, BRASS).align(Align::Right),
            );
        }

        // 4) Hauchdünne, nach rechts ausblendende Altmessing-Trennlinie.
        let line_y = y + 25.0;
        for i in 0..FADE_STEPS {
            let t = i as f32 / (FADE_STEPS - 1) as f32;
            let alpha = 0.72 * (1.0 - t);
            if alpha > 0.02 {
                f.rect(
                    x + 6.0 + i as f32 * step_w,
                    line_y,
                    step_w + 0.5,
                    1.0,
                    BRASS.with_alpha(alpha),
                );
            }
        }

        // 5) Zeile 2: Schlanke smaragdgrüne Hogwarts-Legacy-Lebensleiste (7 px) + HP-Wert.
        let (frac, hp_label) = match self.vitals {
            Some(v) => {
                let frac = if v.max_health > 0.0 {
                    (v.health / v.max_health).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                (frac, format!("{:.0}/{:.0}", v.health.max(0.0), v.max_health))
            }
            None => (0.0, "—".to_owned()),
        };
        let bar_x = x + 10.0;
        let bar_y = y + 32.0;
        let bar_w = 166.0;
        let bar_h = 7.0;
        f.rect(bar_x, bar_y, bar_w, bar_h, HP_BG);
        if frac > 0.0 {
            let fill_w = bar_w * frac;
            f.gradient(bar_x, bar_y, fill_w, bar_h, EMERALD_TOP, EMERALD_BOT);
            f.rect(bar_x, bar_y, fill_w, 1.5, EMERALD_GLINT);
        }
        f.border(bar_x, bar_y, bar_w, bar_h, 1.0, BRASS.with_alpha(0.55));
        f.text(
            x + w - 18.0,
            y + 27.0,
            hp_label,
            TextStyle::outlined(14.0, MUTED_PARCH).align(Align::Right),
        );

        // 6) Zeile 3: Dezente Info-Leiste (Galleonen · XP · Spielzeit).
        let mut spans = vec![
            (
                format!("{} G", self.inventory.gold),
                TextStyle::outlined(14.0, BRASS),
            ),
            (
                format!("   {} XP", self.experience),
                TextStyle::outlined(14.0, PARCHMENT.with_alpha(0.90)),
            ),
        ];
        if let Some((hour, _weather)) = self.clock {
            let (hh, mm) = crate::sync::clock::hours_minutes(hour);
            spans.push((
                format!("   {hh:02}:{mm:02}"),
                TextStyle::outlined(14.0, MUTED_PARCH),
            ));
        }
        f.spans(x + 10.0, y + 44.0, spans);
    }

    /// Avisos no topo, ao centro: cartão com faixa colorida à esquerda; somem no último segundo.
    fn draw_notifications(&self, f: &mut HudFrame, now: Instant) {
        let width = 680.0;
        let x = (VIRTUAL_WIDTH - width) / 2.0;
        let mut y = 28.0;
        let h = 48.0;
        for n in self.notifications.iter().filter(|n| n.until > now) {
            let left = n.until.saturating_duration_since(now).as_secs_f32();
            let fade = left.min(1.0);
            let color = n.kind.color();
            f.gradient(
                x,
                y,
                width,
                h,
                palette::PANEL_LIGHT.with_alpha(0.85 * fade),
                palette::PANEL.with_alpha(0.85 * fade),
            );
            f.rect(x, y, 8.0, h, color.with_alpha(fade));
            f.border(
                x,
                y,
                width,
                h,
                2.0,
                palette::FRAME_DIM.with_alpha(0.35 * fade),
            );
            f.text(
                x + width / 2.0 + 4.0,
                y + (h - size::LARGE) / 2.0,
                n.text.clone(),
                TextStyle::outlined(size::LARGE, color.with_alpha(fade)).align(Align::Center),
            );
            y += h + 8.0;
        }
    }

    /// Chat acima do minimapa do jogo: autor em negrito dourado, mensagem em texto corrido.
    fn draw_chat(&self, f: &mut HudFrame, now: Instant) {
        let open = self.input.is_some();
        let lines: Vec<&ChatLine> = if open {
            self.chat.iter().rev().take(CHAT_VISIBLE_OPEN).collect()
        } else {
            self.chat
                .iter()
                .rev()
                .take(CHAT_VISIBLE_CLOSED)
                .filter(|l| now.saturating_duration_since(l.at) < CHAT_FADE)
                .collect()
        };
        let rows = lines.len() + usize::from(open);
        if rows == 0 {
            return;
        }
        let x = 24.0;
        let line_h = 32.0;
        // Acima do minimapa do jogo, que ocupa o canto inferior esquerdo.
        let bottom = VIRTUAL_HEIGHT - 300.0;
        let width = 720.0;
        let height = line_h * rows as f32 + 16.0;
        let top = bottom - height;
        if open {
            f.frame_box(x, top, width, height);
        } else {
            f.gradient(
                x,
                top,
                width,
                height,
                palette::PANEL.with_alpha(0.0),
                palette::PANEL.with_alpha(0.55),
            );
        }
        for (i, line) in lines.iter().rev().enumerate() {
            let y = top + 8.0 + line_h * i as f32;
            let spans = match &line.author {
                Some(author) => vec![
                    (
                        format!("{author}: "),
                        TextStyle::outlined(size::BODY, palette::GOLD),
                    ),
                    (
                        line.text.clone(),
                        TextStyle::body(size::BODY, line.color).align(Align::Left),
                    ),
                ],
                None => vec![(
                    line.text.clone(),
                    TextStyle::outlined(size::BODY, line.color),
                )],
            };
            f.spans(x + 14.0, y, spans);
        }
        if let Some(input) = &self.input {
            let y = top + 8.0 + line_h * lines.len() as f32;
            f.rect(x + 8.0, y - 2.0, width - 16.0, line_h, palette::STRIPE);
            f.text(
                x + 14.0,
                y,
                format!("> {input}_"),
                TextStyle::bold(size::BODY, palette::GOLD),
            );
        }
    }

    fn draw_side_panels(&self, f: &mut HudFrame) {
        let width = 340.0;
        let x = VIRTUAL_WIDTH - width - 24.0;
        let mut y = 140.0;
        if self.show_players {
            let mut rows: Vec<Row> = self
                .players
                .iter()
                .take(24)
                .map(|n| Row::new(n.clone(), palette::TEXT))
                .collect();
            if self.players.len() > 24 {
                rows.push(Row::new(
                    format!(
                        "... {} {}",
                        crate::lang::t("und weitere", "and"),
                        self.players.len() - 24
                    ),
                    palette::MUTED,
                ));
            }
            if rows.is_empty() {
                rows.push(Row::new(
                    crate::lang::t("Nur du bist hier", "Only you are here"),
                    palette::MUTED,
                ));
            }
            let title = format!(
                "{} ({})",
                crate::lang::t("Spieler", "Players"),
                self.players.len() + 1
            );
            y += f.panel(x, y, width, &title, &rows) + 12.0;
        }
        if self.show_inventory {
            let mut rows = vec![
                Row::new(crate::lang::t("Gold", "Gold"), palette::GOLD)
                    .value(self.inventory.gold.to_string(), palette::GOLD),
            ];
            rows.extend(self.inventory.items.iter().take(24).map(|s| {
                Row::new(self.item_name(&s.item), palette::TEXT)
                    .value(format!("×{}", s.quantity), palette::MUTED)
            }));
            if self.inventory.items.is_empty() {
                rows.push(Row::new(
                    crate::lang::t("Inventar leer", "Inventory empty"),
                    palette::MUTED,
                ));
            }
            f.panel(x, y, width, crate::lang::t("Inventar", "Inventory"), &rows);
        }
    }

    fn draw_center(&self, f: &mut HudFrame) {
        let b = self.bindings;
        if let Some(d) = &self.dialogue {
            self.draw_dialogue(f, d);
            return;
        }
        if let Some(selected) = self.travel_menu {
            self.draw_travel_menu(f, selected);
            return;
        }
        if self.dead {
            // Faixa escura de lado a lado, com o aviso grande no meio.
            let y = 420.0;
            f.gradient(
                0.0,
                y,
                VIRTUAL_WIDTH,
                170.0,
                palette::PANEL.with_alpha(0.0),
                palette::PANEL.with_alpha(0.85),
            );
            f.rect(0.0, y + 168.0, VIRTUAL_WIDTH, 2.0, palette::FRAME_DIM);
            f.text(
                VIRTUAL_WIDTH / 2.0,
                y + 30.0,
                crate::lang::t("DU WURDEST BESIEGT", "YOU WERE DEFEATED"),
                TextStyle::outlined(size::HUGE, palette::BAD).align(Align::Center),
            );
            let hint = crate::lang::t("zum Wiedererscheinen", "to respawn");
            let key = b.respawn.label();
            let total = text_width(&key, 30.0, Weight::Bold)
                + 28.0
                + text_width(hint, size::LARGE, Weight::Bold);
            let start = (VIRTUAL_WIDTH - total) / 2.0;
            let kw = f.key_badge(start, y + 108.0, &key, 40.0);
            f.text(
                start + kw + 12.0,
                y + 114.0,
                hint,
                TextStyle::outlined(size::LARGE, palette::TEXT),
            );
            return;
        }
        if let Some(hint) = &self.interact {
            let text = hint.text.clone();
            let key = b.interact.label();
            let w = text_width(&text, size::LARGE, Weight::Bold) + 90.0;
            let (x, y) = ((VIRTUAL_WIDTH - w) / 2.0, 760.0);
            f.frame_box(x, y, w, 56.0);
            let kw = f.key_badge(x + 12.0, y + 10.0, &key, 36.0);
            f.text(
                x + 12.0 + kw + 14.0,
                y + (56.0 - size::LARGE) / 2.0,
                text,
                TextStyle::bold(size::LARGE, palette::GOLD),
            );
        }
    }

    /// Menu de viagem rápida: pontos descobertos, o escolhido destacado, números de atalho.
    fn draw_travel_menu(&self, f: &mut HudFrame, selected: usize) {
        let width = 700.0;
        let x = (VIRTUAL_WIDTH - width) / 2.0;
        let y = 220.0;
        let row_h = 44.0;
        let count = self.destinations.len();
        // Janela de linhas em volta da escolhida.
        let first = selected
            .saturating_sub(TRAVEL_VISIBLE / 2)
            .min(count.saturating_sub(TRAVEL_VISIBLE));
        let rows: Vec<(usize, &WaypointInfo)> = self
            .destinations
            .iter()
            .enumerate()
            .skip(first)
            .take(TRAVEL_VISIBLE)
            .collect();
        let height = draw::HEADER_HEIGHT + 20.0 + row_h * rows.len() as f32 + 60.0;
        f.frame_box(x, y, width, height);
        f.gradient(
            x + 3.0,
            y + 3.0,
            width - 6.0,
            draw::HEADER_HEIGHT + 4.0,
            palette::HEADER_TOP,
            palette::HEADER_BOTTOM,
        );
        f.rect(
            x + 3.0,
            y + draw::HEADER_HEIGHT + 7.0,
            width - 6.0,
            2.0,
            palette::FRAME,
        );
        f.text(
            x + 20.0,
            y + 10.0,
            crate::lang::t("Schnellreise", "Fast Travel"),
            TextStyle::bold(size::TITLE, palette::GOLD),
        );
        f.text(
            x + width - 20.0,
            y + 16.0,
            format!("{} {} {count}", selected + 1, crate::lang::t("von", "of")),
            TextStyle::bold(size::SMALL, palette::MUTED).align(Align::Right),
        );
        let mut row_y = y + draw::HEADER_HEIGHT + 22.0;
        for (i, waypoint) in rows {
            let chosen = i == selected;
            if chosen {
                f.rect(
                    x + 12.0,
                    row_y - 4.0,
                    width - 24.0,
                    row_h - 4.0,
                    palette::GOLD.with_alpha(0.18),
                );
                f.rect(x + 12.0, row_y - 4.0, 4.0, row_h - 4.0, palette::GOLD);
            } else if i % 2 == 0 {
                f.rect(
                    x + 12.0,
                    row_y - 4.0,
                    width - 24.0,
                    row_h - 4.0,
                    palette::STRIPE,
                );
            }
            let mut text_x = x + 28.0;
            if i < 9 {
                text_x += f.key_badge(text_x, row_y, &(i + 1).to_string(), 32.0) + 14.0;
            }
            let color = if chosen { palette::GOLD } else { palette::TEXT };
            f.text(
                text_x,
                row_y + 2.0,
                waypoint.name.clone(),
                TextStyle::bold(size::LARGE, color),
            );
            row_y += row_h;
        }
        f.text(
            x + width / 2.0,
            y + height - 44.0,
            crate::lang::t(
                "Pfeiltasten wählen  ·  Enter reist  ·  Esc schließt",
                "Arrows select  ·  Enter travels  ·  Esc closes",
            ),
            TextStyle::bold(size::BODY, palette::MUTED).align(Align::Center),
        );
    }

    /// Conversa com um NPC: falas e, se for lojista, ofertas numeradas com preço à direita.
    fn draw_dialogue(&self, f: &mut HudFrame, d: &Dialogue) {
        let width = 860.0;
        let x = (VIRTUAL_WIDTH - width) / 2.0;
        let y = 250.0;
        let offers: Vec<_> = d.shop.iter().take(9).collect();
        let lines_h = 34.0 * d.lines.len() as f32;
        let offers_h = if offers.is_empty() {
            0.0
        } else {
            20.0 + 44.0 * offers.len() as f32
        };
        let height = draw::HEADER_HEIGHT + 20.0 + lines_h + offers_h + 60.0;
        f.frame_box(x, y, width, height);
        f.gradient(
            x + 3.0,
            y + 3.0,
            width - 6.0,
            draw::HEADER_HEIGHT + 4.0,
            palette::HEADER_TOP,
            palette::HEADER_BOTTOM,
        );
        f.rect(
            x + 3.0,
            y + draw::HEADER_HEIGHT + 7.0,
            width - 6.0,
            2.0,
            palette::FRAME,
        );
        f.text(
            x + 20.0,
            y + 10.0,
            d.name.clone(),
            TextStyle::bold(size::TITLE, palette::GOLD),
        );
        let mut row_y = y + draw::HEADER_HEIGHT + 22.0;
        for line in &d.lines {
            f.text(
                x + 24.0,
                row_y,
                line.clone(),
                TextStyle::body(size::LARGE, palette::TEXT),
            );
            row_y += 34.0;
        }
        if !offers.is_empty() {
            row_y += 12.0;
            for (i, offer) in offers.iter().enumerate() {
                if i % 2 == 0 {
                    f.rect(x + 12.0, row_y - 4.0, width - 24.0, 40.0, palette::STRIPE);
                }
                let kw = f.key_badge(x + 20.0, row_y, &(i + 1).to_string(), 32.0);
                f.text(
                    x + 20.0 + kw + 14.0,
                    row_y + 2.0,
                    offer.name.clone(),
                    TextStyle::bold(size::LARGE, palette::TEXT),
                );
                let affordable = u64::from(offer.price) <= self.inventory.gold;
                let price_color = if affordable {
                    palette::GOLD
                } else {
                    palette::BAD
                };
                f.text(
                    x + width - 24.0,
                    row_y + 2.0,
                    format!("{} Gold", offer.price),
                    TextStyle::bold(size::LARGE, price_color).align(Align::Right),
                );
                if let Some(stock) = offer.stock {
                    f.text(
                        x + width - 190.0,
                        row_y + 6.0,
                        format!("{} {stock}", crate::lang::t("Vorrat", "Stock")),
                        TextStyle::body(size::SMALL, palette::MUTED).align(Align::Right),
                    );
                }
                row_y += 44.0;
            }
        }
        let hint = if offers.is_empty() {
            crate::lang::t("Esc schließt", "Esc to close").to_owned()
        } else if crate::lang::is_en() {
            format!(
                "1–9 buy  ·  Esc close  ·  you have {} Gold",
                self.inventory.gold
            )
        } else {
            format!(
                "1–9 kaufen  ·  Esc schließt  ·  du hast {} Gold",
                self.inventory.gold
            )
        };
        f.text(
            x + width / 2.0,
            y + height - 44.0,
            hint,
            TextStyle::bold(size::BODY, palette::MUTED).align(Align::Center),
        );
    }
}

/// Resumo das regras da zona para a faixa de entrada.
fn zone_subtitle(zone: &ZoneInfo) -> Option<(String, Rgba)> {
    if zone.safe {
        return Some((
            crate::lang::t("Sichere Zone", "Safe zone").to_owned(),
            palette::GOOD,
        ));
    }
    zone.pvp.map(|pvp| match pvp {
        PvpMode::NoPvp => (
            crate::lang::t("PvP: deaktiviert", "PvP: disabled").to_owned(),
            palette::GOOD,
        ),
        PvpMode::Pvp => (
            crate::lang::t("PvP: aktiv", "PvP: enabled").to_owned(),
            palette::BAD,
        ),
        PvpMode::PvpEnforced => (
            crate::lang::t("PvP: aktiv (Siege geben XP)", "PvP: enabled (kills grant XP)").to_owned(),
            palette::BAD,
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hud::draw::DrawCmd;
    use arcantia_protocol::{ItemStack, ShopOffer};

    fn hud() -> Hud {
        let mut h = Hud::new(KeyBindings::default());
        h.set_connection(ConnectionState::Connected);
        h
    }

    fn texts(f: &HudFrame) -> Vec<String> {
        f.commands
            .iter()
            .filter_map(|c| match c {
                DrawCmd::Text { text, .. } | DrawCmd::WorldText { text, .. } => Some(text.clone()),
                DrawCmd::Spans { spans, .. } => {
                    Some(spans.iter().map(|(t, _)| t.as_str()).collect::<String>())
                }
                _ => None,
            })
            .collect()
    }

    fn type_text(h: &mut Hud, s: &str, now: Instant) {
        for c in s.chars() {
            assert!(h.on_input(InputEvent::Char(c), now).is_empty());
        }
    }

    #[test]
    fn chat_open_type_send() {
        let now = Instant::now();
        let mut h = hud();
        let b = h.bindings();
        assert!(!h.wants_capture());
        h.on_input(InputEvent::KeyDown(b.chat), now);
        assert!(h.wants_capture());
        type_text(&mut h, "olá!x", now);
        h.on_input(InputEvent::KeyDown(Key::BACKSPACE), now);
        assert_eq!(h.chat_input(), Some("olá!"));
        let cmds = h.on_input(InputEvent::KeyDown(Key::ENTER), now);
        assert_eq!(cmds, vec![HudCommand::SendChat("olá!".into())]);
        assert!(!h.wants_capture());
    }

    #[test]
    fn chat_escape_and_empty_send_nothing() {
        let now = Instant::now();
        let mut h = hud();
        let b = h.bindings();
        h.on_input(InputEvent::KeyDown(b.chat), now);
        type_text(&mut h, "rascunho", now);
        assert!(h.on_input(InputEvent::KeyDown(Key::ESCAPE), now).is_empty());
        assert!(h.chat_input().is_none());
        h.on_input(InputEvent::KeyDown(b.chat), now);
        type_text(&mut h, "   ", now);
        assert!(h.on_input(InputEvent::KeyDown(Key::ENTER), now).is_empty());
    }

    #[test]
    fn chat_respects_max_length_and_needs_connection() {
        let now = Instant::now();
        let mut h = hud();
        let b = h.bindings();
        h.on_input(InputEvent::KeyDown(b.chat), now);
        for _ in 0..CHAT_MAX + 50 {
            h.on_input(InputEvent::Char('a'), now);
        }
        assert_eq!(h.chat_input().unwrap().chars().count(), CHAT_MAX);
        h.on_input(InputEvent::KeyDown(Key::ESCAPE), now);

        h.set_connection(ConnectionState::Disconnected("x".into()));
        h.on_input(InputEvent::KeyDown(b.chat), now);
        assert!(h.chat_input().is_none());
    }

    #[test]
    fn toggles_interact_and_respawn() {
        let now = Instant::now();
        let mut h = hud();
        let b = h.bindings();
        assert!(h.on_input(InputEvent::KeyDown(b.interact), now).is_empty());
        h.set_interact_target(Some((7, "Lojista".into())));
        assert_eq!(
            h.on_input(InputEvent::KeyDown(b.interact), now),
            vec![HudCommand::Interact(7)]
        );
        assert!(texts(&h.frame(now)).iter().any(|t| t.contains("Lojista")));
        assert!(h.on_input(InputEvent::KeyDown(b.respawn), now).is_empty());
        h.set_vitals(Vitals {
            health: 0.0,
            max_health: 100.0,
        });
        assert!(h.is_dead());
        assert_eq!(
            h.on_input(InputEvent::KeyDown(b.respawn), now),
            vec![HudCommand::Respawn]
        );
        h.on_input(InputEvent::KeyDown(b.players), now);
        h.set_players(vec!["Zé".into(), "ana".into()]);
        let t = texts(&h.frame(now));
        assert!(t.iter().any(|t| t == "Jogadores (3)"));
        assert!(t.iter().any(|t| t.contains("DERROTADO")));
    }

    #[test]
    fn dialogue_shop_buys_by_number_and_closes() {
        let now = Instant::now();
        let mut h = hud();
        h.open_dialogue(Dialogue {
            entity: 3,
            name: "Lojista".into(),
            lines: vec!["Bem-vindo!".into()],
            shop: vec![ShopOffer {
                item: "pocao".into(),
                name: "Poção".into(),
                price: 10,
                stock: Some(2),
            }],
        });
        assert!(h.wants_capture());
        let t = texts(&h.frame(now));
        for expected in ["Poção", "10 ouro", "estoque 2"] {
            assert!(t.iter().any(|t| t == expected), "{expected}: {t:?}");
        }
        assert_eq!(
            h.on_input(InputEvent::KeyDown(Key(0x31)), now),
            vec![HudCommand::Buy {
                npc: 3,
                item: "pocao".into()
            }]
        );
        assert!(
            h.on_input(InputEvent::KeyDown(Key(0x35)), now).is_empty(),
            "oferta 5 não existe"
        );
        h.on_input(InputEvent::KeyDown(Key::ESCAPE), now);
        assert!(h.dialogue().is_none());
    }

    #[test]
    fn notifications_expire_and_are_bounded() {
        let now = Instant::now();
        let mut h = hud();
        for i in 0..10 {
            h.notify(format!("n{i}"), NoticeKind::Info, now);
        }
        let t = texts(&h.frame(now));
        assert!(!t.iter().any(|t| t == "n0"));
        assert!(t.iter().any(|t| t == "n9"));
        let later = now + NOTIFICATION_TTL + Duration::from_millis(1);
        h.prune(later);
        assert!(!texts(&h.frame(later)).iter().any(|t| t.starts_with('n')));
    }

    #[test]
    fn closed_chat_fades_old_lines() {
        let now = Instant::now();
        let mut h = hud();
        h.chat("Ana", "oi", now);
        assert!(texts(&h.frame(now)).iter().any(|t| t == "Ana: oi"));
        let later = now + CHAT_FADE + Duration::from_secs(1);
        assert!(!texts(&h.frame(later)).iter().any(|t| t == "Ana: oi"));
        let b = h.bindings();
        h.on_input(InputEvent::KeyDown(b.chat), later);
        assert!(
            texts(&h.frame(later)).iter().any(|t| t == "Ana: oi"),
            "aberto mostra histórico"
        );
    }

    #[test]
    fn status_shows_reconnection_and_inventory() {
        let now = Instant::now();
        let mut h = hud();
        h.set_connection(ConnectionState::Reconnecting {
            attempt: 2,
            retry_at: now + Duration::from_secs(4),
        });
        assert!(
            texts(&h.frame(now))
                .iter()
                .any(|t| t.contains("tentativa 2"))
        );
        h.set_inventory(Inventory {
            gold: 42,
            items: vec![ItemStack {
                item: "varinha".into(),
                quantity: 1,
            }],
        });
        let b = h.bindings();
        h.on_input(InputEvent::KeyDown(b.inventory), now);
        let t = texts(&h.frame(now));
        assert!(t.iter().any(|t| t == "varinha"));
        assert!(t.iter().any(|t| t == "×1"));
        assert!(t.iter().any(|t| t.contains("42 ouro")));
    }

    #[test]
    fn inventory_uses_item_names_from_server() {
        let now = Instant::now();
        let mut h = hud();
        h.set_item_names(&[arcantia_protocol::ItemInfo {
            id: "seda_de_aranha".into(),
            name: "Seda de aranha".into(),
        }]);
        assert_eq!(h.item_name("seda_de_aranha"), "Seda de aranha");
        assert_eq!(h.item_name("desconhecido"), "desconhecido");
        h.set_inventory(Inventory {
            gold: 0,
            items: vec![ItemStack {
                item: "seda_de_aranha".into(),
                quantity: 3,
            }],
        });
        let b = h.bindings();
        h.on_input(InputEvent::KeyDown(b.inventory), now);
        let t = texts(&h.frame(now));
        assert!(t.iter().any(|t| t == "Seda de aranha"));
        assert!(t.iter().any(|t| t == "×3"));
    }

    fn waypoint(id: &str, name: &str) -> WaypointInfo {
        WaypointInfo {
            id: id.into(),
            name: name.into(),
            position: Vec3::ZERO,
            discovered: true,
        }
    }

    #[test]
    fn travel_menu_navigates_and_travels() {
        let now = Instant::now();
        let mut h = hud();
        let b = h.bindings();
        h.on_input(InputEvent::KeyDown(b.travel), now);
        assert!(!h.travel_menu_open(), "nada descoberto");
        assert!(
            texts(&h.frame(now))
                .iter()
                .any(|t| t.contains("Nenhum ponto"))
        );
        h.set_destinations(vec![
            waypoint("praca", "Praça"),
            waypoint("torre", "Torre"),
            waypoint("ponte", "Ponte"),
        ]);
        h.on_input(InputEvent::KeyDown(b.travel), now);
        assert!(h.travel_menu_open() && h.wants_capture());
        assert!(texts(&h.frame(now)).iter().any(|t| t == "Viagem rápida"));
        // Para cima a partir do primeiro dá a volta no último.
        h.on_input(InputEvent::KeyDown(Key::UP), now);
        h.on_input(InputEvent::KeyDown(Key::DOWN), now);
        h.on_input(InputEvent::KeyDown(Key::DOWN), now);
        assert_eq!(
            h.on_input(InputEvent::KeyDown(Key::ENTER), now),
            vec![HudCommand::TravelTo("torre".into())]
        );
        assert!(!h.travel_menu_open());
        h.on_input(InputEvent::KeyDown(b.travel), now);
        assert_eq!(
            h.on_input(InputEvent::KeyDown(Key(0x33)), now),
            vec![HudCommand::TravelTo("ponte".into())]
        );
        h.on_input(InputEvent::KeyDown(b.travel), now);
        assert!(h.on_input(InputEvent::KeyDown(Key::ESCAPE), now).is_empty());
        assert!(!h.travel_menu_open());
    }

    #[test]
    fn object_hint_sends_interact_and_opens_travel() {
        let now = Instant::now();
        let mut h = hud();
        let b = h.bindings();
        h.set_interact_hint(Some(InteractHint {
            action: InteractAction::Object {
                id: 5,
                travel: false,
            },
            text: "Abrir porta".into(),
        }));
        assert!(texts(&h.frame(now)).iter().any(|t| t == "Abrir porta"));
        assert_eq!(
            h.on_input(InputEvent::KeyDown(b.interact), now),
            vec![HudCommand::InteractObject(5)]
        );
        h.set_destinations(vec![waypoint("praca", "Praça")]);
        h.set_interact_hint(Some(InteractHint {
            action: InteractAction::Object {
                id: 6,
                travel: true,
            },
            text: "Viajar".into(),
        }));
        assert_eq!(
            h.on_input(InputEvent::KeyDown(b.interact), now),
            vec![HudCommand::InteractObject(6)]
        );
        assert!(h.travel_menu_open(), "ponto de viagem abre o menu");
    }

    #[test]
    fn zone_banner_shows_rules_and_expires() {
        let now = Instant::now();
        let mut h = hud();
        let zone = ZoneInfo {
            id: "vila".into(),
            name: "Vila".into(),
            pvp: Some(PvpMode::Pvp),
            safe: true,
        };
        h.zone_changed(&ZoneChange::Entered(zone.clone()), now);
        let t = texts(&h.frame(now));
        assert!(t.iter().any(|t| t == "Vila"));
        assert!(
            t.iter().any(|t| t == "Área segura"),
            "segura vem antes do PvP"
        );
        let arena = ZoneInfo {
            safe: false,
            ..zone.clone()
        };
        h.zone_changed(&ZoneChange::Entered(arena), now);
        assert!(texts(&h.frame(now)).iter().any(|t| t == "PvP: ligado"));
        h.zone_changed(&ZoneChange::Left(zone), now);
        assert!(texts(&h.frame(now)).iter().any(|t| t == "Saindo de Vila"));
        let later = now + ZONE_BANNER_TTL;
        h.prune(later);
        assert!(!texts(&h.frame(later)).iter().any(|t| t.contains("Vila")));
    }

    #[test]
    fn map_labels_become_world_text_with_their_color() {
        let now = Instant::now();
        let mut h = hud();
        h.set_map_labels(vec![MapLabel {
            world: Vec3::new(1.0, 2.0, 3.0),
            text: "Loja".into(),
            color: [255, 0, 0, 255],
        }]);
        let frame = h.frame(now);
        assert!(frame.commands.iter().any(|c| matches!(
            c,
            DrawCmd::WorldText { text, style, .. }
                if text == "Loja" && style.color == Rgba::new(1.0, 0.0, 0.0, 1.0)
        )));
    }

    #[test]
    fn nameplates_become_world_text() {
        let now = Instant::now();
        let mut h = hud();
        h.set_nameplates(vec![
            Nameplate {
                world: Vec3::new(1.0, 2.0, 3.0),
                text: "Ana".into(),
                kind: PlateKind::Player,
                level: None,
                health: Some(1.0),
            },
            Nameplate {
                world: Vec3::new(5.0, 2.0, 3.0),
                text: "Troll".into(),
                kind: PlateKind::Creature { hostile: true },
                level: Some(7),
                health: Some(1.0),
            },
        ]);
        let frame = h.frame(now);
        assert!(
            frame
                .commands
                .iter()
                .any(|c| matches!(c, DrawCmd::WorldText { text, .. } if text == "Ana"))
        );
        assert!(
            frame
                .commands
                .iter()
                .any(|c| matches!(c, DrawCmd::WorldText { text, .. } if text == "Troll  Nv 7"))
        );
        // Barra de vida: só o hostil (o jogador está com a vida cheia).
        let bars: Vec<Vec3> = frame
            .commands
            .iter()
            .filter_map(|c| match c {
                DrawCmd::WorldBar { world, .. } => Some(*world),
                _ => None,
            })
            .collect();
        assert_eq!(bars, [Vec3::new(5.0, 2.0, 3.0)]);
    }
}
