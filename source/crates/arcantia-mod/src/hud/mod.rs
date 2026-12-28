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
    theme, wrap_lines,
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

/// Interaktions-Hinweis am nächsten NPC oder Kartenobjekt (mit optionaler 3D-Weltposition
/// für schwebende Callouts direkt am Ziel wie im Originalspiel).
#[derive(Debug, Clone, PartialEq)]
pub struct InteractHint {
    pub action: InteractAction,
    pub text: String,
    pub world: Option<Vec3>,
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

/// Kompakter Koop-Partner-Status für die dezente Anzeige unter dem eigenen HUD oben links
/// sowie den Partner-Kompass am oberen Bildschirmrand.
#[derive(Debug, Clone, PartialEq)]
pub struct PartnerStatus {
    pub name: String,
    /// Lebensanteil `0.0..=1.0`, sofern bekannt.
    pub health: Option<f32>,
    /// Entfernung zum eigenen Charakter in Metern, sofern Positionen bekannt sind.
    pub distance_m: Option<u32>,
    /// Relativer Richtungswinkel zum Partner in Grad (`(-180..=180]`, `0°` = direkt voraus,
    /// `+90°` = rechts, `-90°` = links, `±180°` = hinter uns).
    pub relative_bearing_deg: Option<f32>,
    /// Höhenunterschied zum Partner in Metern (`+` = höher, `-` = tiefer).
    pub height_diff_m: Option<i32>,
    /// `true`, solange der Mitspieler gerade in einer Story-Cutscene (`IN_CINEMATIC`) ist.
    pub in_cutscene: bool,
}

/// Ein einzelner Slash-Befehlsvorschlag im kastenfreien Hogwarts-Chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashSuggestion {
    /// Text, der beim Drücken von `Tab` in das Eingabefeld eingesetzt wird.
    pub insert: String,
    /// Formatiertes Befehlsschema für die Anzeige (z. B. `"/story leader <Spieler>"`).
    pub usage: String,
    /// Kurzbeschreibung des Befehls.
    pub desc: String,
}

/// Kompakter Koop-Quest-Tracker im HUD (gespeist vom Server über `[QUEST] Titel || Ziel`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestTracker {
    pub title: String,
    pub goal: String,
}

/// Trennt ein ASCII-Präfix case-insensitive vom Anfang von `s` ab, ohne `to_lowercase()`-Byte-Shift
/// bei mehrbytigen Unicode-Zeichen wie `'ẞ'` (3 → 2 Bytes) oder `'İ'` (2 → 3 Bytes).
fn strip_ascii_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<(&'a str, &'a str)> {
    debug_assert!(prefix.is_ascii());
    let head = s.get(..prefix.len()).filter(|h| h.eq_ignore_ascii_case(prefix))?;
    let rest = s.get(prefix.len()..)?;
    Some((head, rest))
}

/// Berechnet den relativen Winkel in Grad `(-180..=180]` von `from` (Blickrichtung `from_yaw_deg`)
/// zu `to` im UE4-Koordinatensystem (`yaw=0` = `+X`, `yaw=+90` = `+Y` rechts).
pub fn relative_bearing_deg(from: Vec3, from_yaw_deg: f32, to: Vec3) -> f32 {
    let dx = to.x - from.x;
    let dy = to.y - from.y;
    if dx * dx + dy * dy < 1e-4 {
        return 0.0;
    }
    let target_yaw = dy.atan2(dx).to_degrees();
    let mut rel = (target_yaw - from_yaw_deg).rem_euclid(360.0);
    if rel > 180.0 {
        rel -= 360.0;
    }
    rel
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
    /// Aktuell hervorgehobener Eintrag in der `/`–Befehlsvorschlagsliste des Chats.
    suggestion_idx: usize,
    /// Ursprünglich getipptes Präfix während eines laufenden `Tab`/`↑`/`↓`-Blätterns.
    tab_prefix: Option<String>,
    notifications: VecDeque<Notification>,
    players: Vec<String>,
    partners: Vec<PartnerStatus>,
    quest: Option<QuestTracker>,
    duel_active: bool,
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
            suggestion_idx: 0,
            tab_prefix: None,
            notifications: VecDeque::new(),
            players: Vec::new(),
            partners: Vec::new(),
            quest: None,
            duel_active: false,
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

    pub fn gold(&self) -> u64 {
        self.inventory.gold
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
        self.push_line(
            Some(from.to_owned()),
            text.to_owned(),
            palette::SUBTITLE_TEXT,
            now,
        );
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

    /// Übergibt ausstehende Benachrichtigungen an das native Spiel-UI (`AddTextTickerNotification`)
    /// und entfernt sie aus der 2D-Toast-Liste, sobald das Spiel sie übernommen hat.
    pub fn forward_notifications(&mut self, mut emit_native: impl FnMut(&str) -> bool) {
        self.notifications.retain(|n| !emit_native(&n.text));
    }

    pub fn set_players(&mut self, mut names: Vec<String>) {
        names.sort_by_key(|n| n.to_lowercase());
        self.players = names;
    }

    /// Aktualisiert die kompakte Koop-Partner-Liste (Name, Leben, Entfernung, Richtung).
    pub fn set_partners(&mut self, mut partners: Vec<PartnerStatus>) {
        partners.sort_by_key(|a| a.name.to_lowercase());
        self.partners = partners;
    }

    /// Aktualisiert den kompakten Koop-Quest-Tracker im HUD.
    pub fn set_quest(&mut self, title: impl Into<String>, goal: impl Into<String>) {
        let title = title.into().trim().to_owned();
        let goal = goal.into().trim().to_owned();
        if title.is_empty() && goal.is_empty() {
            self.quest = None;
        } else {
            self.quest = Some(QuestTracker { title, goal });
        }
    }

    /// Blendet den Koop-Quest-Tracker aus.
    pub fn clear_quest(&mut self) {
        self.quest = None;
    }

    /// Zeigt im HUD an, ob gerade ein freundschaftliches Zauberduell aktiv ist.
    pub fn set_duel_active(&mut self, active: bool) {
        self.duel_active = active;
    }

    pub fn set_vitals(&mut self, vitals: Vitals) {
        self.vitals = Some(vitals);
        self.set_dead(vitals.is_dead());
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
        if dead {
            // Offene Dialog- oder Schnellreise-Fenster sofort schließen, damit `F6` (Respawn)
            // niemals verschluckt wird.
            self.dialogue = None;
            self.travel_menu = None;
        }
    }

    /// Schließt bei einem Karten-/Welt-Unload alle Tastatur-fangenden HUD-Overlays.
    pub fn on_world_unloaded(&mut self) {
        self.input = None;
        self.suggestion_idx = 0;
        self.tab_prefix = None;
        self.dialogue = None;
        self.travel_menu = None;
        self.interact = None;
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
            world: None,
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
                self.suggestion_idx = 0;
                self.tab_prefix = None;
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
        if self.input.is_none() {
            return Vec::new();
        }
        match event {
            InputEvent::Char(c) if !c.is_control() => {
                if let Some(buffer) = self.input.as_mut()
                    && buffer.chars().count() < CHAT_MAX
                {
                    buffer.push(c);
                    self.suggestion_idx = 0;
                    self.tab_prefix = None;
                }
            }
            InputEvent::Char(_) => {}
            InputEvent::KeyDown(Key::BACKSPACE) => {
                if let Some(buffer) = self.input.as_mut() {
                    buffer.pop();
                    self.suggestion_idx = 0;
                    self.tab_prefix = None;
                }
            }
            InputEvent::KeyDown(Key::UP) => {
                let len = self.active_chat_suggestions().len();
                if len > 0 {
                    let cur = self.suggestion_idx.min(len - 1);
                    self.suggestion_idx = (cur + len - 1) % len;
                }
            }
            InputEvent::KeyDown(Key::DOWN) => {
                let len = self.active_chat_suggestions().len();
                if len > 0 {
                    let cur = self.suggestion_idx.min(len - 1);
                    self.suggestion_idx = (cur + 1) % len;
                }
            }
            InputEvent::KeyDown(Key::TAB) => {
                let current = self.input.clone().unwrap_or_default();
                let suggestions = self.active_chat_suggestions();
                if !suggestions.is_empty() {
                    let mut idx = self.suggestion_idx.min(suggestions.len() - 1);
                    if current == suggestions[idx].insert && suggestions.len() > 1 {
                        idx = (idx + 1) % suggestions.len();
                    }
                    let chosen = suggestions[idx].insert.clone();
                    if chosen.ends_with(' ') {
                        self.tab_prefix = None;
                        self.suggestion_idx = 0;
                    } else {
                        if self.tab_prefix.is_none() {
                            self.tab_prefix = Some(current);
                        }
                        self.suggestion_idx = idx;
                    }
                    self.input = Some(chosen);
                }
            }
            InputEvent::KeyDown(Key::ESCAPE) => {
                self.input = None;
                self.suggestion_idx = 0;
                self.tab_prefix = None;
            }
            InputEvent::KeyDown(Key::ENTER) => {
                self.suggestion_idx = 0;
                self.tab_prefix = None;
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

    fn active_chat_suggestions(&self) -> Vec<SlashSuggestion> {
        let Some(query) = self.tab_prefix.as_deref().or(self.input.as_deref()) else {
            return Vec::new();
        };
        self.chat_suggestions(query)
    }

    /// Liefert bis zu 6 passende Slash-Befehlsvorschläge (inkl. Mitspieler-Namen) für die
    /// aktuelle Chat-Eingabe `raw_input`.
    pub fn chat_suggestions(&self, raw_input: &str) -> Vec<SlashSuggestion> {
        const MAX_SUGGESTIONS: usize = 6;

        let trimmed_start = raw_input.trim_start();
        if !trimmed_start.starts_with('/') {
            return Vec::new();
        }
        let lower = trimmed_start.to_lowercase();

        // Bekannte Spielernamen sammeln (aus `players` und `partners`, dedupliziert).
        let mut all_names: Vec<String> = self.players.clone();
        for p in &self.partners {
            if !all_names.iter().any(|n| n.eq_ignore_ascii_case(&p.name)) {
                all_names.push(p.name.clone());
            }
        }
        all_names.sort_by_key(|n| n.to_lowercase());

        // 1. Kontextsensitive Mitspieler-Vorschläge für Befehle mit `<Spieler>`-Argument.
        let player_arg_ctx: Option<(&str, &str, bool, &str)> = if let Some((head, rest)) =
            strip_ascii_prefix_ci(trimmed_start, "/story leader ")
                .or_else(|| strip_ascii_prefix_ci(trimmed_start, "/story leiter "))
        {
            Some((
                head,
                rest,
                true,
                crate::lang::t("Als Story-Gruppenleiter setzen", "Set as story party leader"),
            ))
        } else if let Some((head, rest)) = strip_ascii_prefix_ci(trimmed_start, "/geben ")
            .or_else(|| strip_ascii_prefix_ci(trimmed_start, "/give "))
        {
            if !rest.trim_start().contains(' ') {
                Some((
                    head,
                    rest,
                    false,
                    crate::lang::t("Gold oder Item übergeben", "Give gold or item"),
                ))
            } else {
                None
            }
        } else if let Some((head, rest)) = strip_ascii_prefix_ci(trimmed_start, "/zusammen ")
            .or_else(|| strip_ascii_prefix_ci(trimmed_start, "/together "))
        {
            if !rest.trim_start().contains(' ') {
                Some((
                    head,
                    rest,
                    false,
                    crate::lang::t("Zu diesem Mitspieler teleportieren", "Teleport to this partner"),
                ))
            } else {
                None
            }
        } else {
            None
        };

        if let Some((cmd_prefix, arg_raw, allow_self, desc)) = player_arg_ctx {
            let arg_q = arg_raw.trim().to_lowercase();
            let trailing_space = cmd_prefix.to_ascii_lowercase().starts_with("/geben")
                || cmd_prefix.to_ascii_lowercase().starts_with("/give");
            let mut player_hits = Vec::new();
            for name in &all_names {
                if !allow_self && !self.player_name.is_empty() && name.eq_ignore_ascii_case(&self.player_name) {
                    continue;
                }
                if arg_q.is_empty() || name.to_lowercase().starts_with(&arg_q) {
                    let suffix = if trailing_space { " " } else { "" };
                    let insert = format!("{cmd_prefix}{name}{suffix}");
                    let usage = if trailing_space {
                        format!(
                            "{cmd_prefix}{name} {}",
                            crate::lang::t("<Menge> gold | <Item>", "<amount> gold | <item>")
                        )
                    } else {
                        format!("{cmd_prefix}{name}")
                    };
                    player_hits.push(SlashSuggestion {
                        insert,
                        usage,
                        desc: desc.to_owned(),
                    });
                    if player_hits.len() >= MAX_SUGGESTIONS {
                        break;
                    }
                }
            }
            if !player_hits.is_empty() {
                return player_hits;
            }
        }

        // 2. Statischer Katalog aller Slash-Befehle (DE / EN lokalisiert).
        let catalog: [(&str, &str, &str); 17] = [
            (
                "/story",
                "/story",
                crate::lang::t(
                    "Status der Vanilla-Hauptstory & Gruppenleiter",
                    "Vanilla main story status & party leader",
                ),
            ),
            (
                "/story an",
                "/story an",
                crate::lang::t(
                    "Gemeinsame Vanilla-Hauptstory aktivieren",
                    "Enable shared vanilla main story",
                ),
            ),
            (
                "/story aus",
                "/story aus",
                crate::lang::t(
                    "Auf freien Koop-Modus umschalten",
                    "Switch to free co-op mode",
                ),
            ),
            (
                "/story leader ",
                crate::lang::t("/story leader <Spieler>", "/story leader <player>"),
                crate::lang::t(
                    "Gruppenleiter für die Story übergeben",
                    "Transfer story party leadership",
                ),
            ),
            (
                "/story sync",
                "/story sync",
                crate::lang::t(
                    "Missionsstand sofort neu synchronisieren",
                    "Resynchronize mission progress now",
                ),
            ),
            (
                "/story sammeln",
                "/story sammeln",
                crate::lang::t(
                    "Gruppe beim Story-Gruppenleiter sammeln (Dungeon/Mission)",
                    "Gather party at the story leader (dungeon/mission)",
                ),
            ),
            (
                "/zusammen",
                "/zusammen",
                crate::lang::t(
                    "Direkt zum Mitspieler teleportieren",
                    "Teleport straight to your co-op partner",
                ),
            ),
            (
                "/quest",
                "/quest",
                crate::lang::t(
                    "Aktuelles Koop-Quest-Kapitel anzeigen",
                    "Show active co-op quest chapter",
                ),
            ),
            (
                "/quests",
                "/quests",
                crate::lang::t(
                    "Alle 6 Koop-Kapitel auflisten",
                    "List all 6 co-op quest chapters",
                ),
            ),
            (
                "/tpquest",
                "/tpquest",
                crate::lang::t(
                    "Zum aktuellen Koop-Questziel teleportieren",
                    "Teleport near current co-op quest goal",
                ),
            ),
            (
                "/quest weiter",
                "/quest weiter",
                crate::lang::t(
                    "Aktuelles Koop-Kapitel überspringen",
                    "Skip current co-op quest chapter",
                ),
            ),
            (
                "/quest neu",
                "/quest neu",
                crate::lang::t(
                    "Koop-Questreihe ab Kapitel 1 neu starten",
                    "Restart co-op questline from chapter 1",
                ),
            ),
            (
                "/geben ",
                crate::lang::t(
                    "/geben <Spieler> <Menge> gold | <Item>",
                    "/give <player> <amount> gold | <item>",
                ),
                crate::lang::t(
                    "Gold oder Gegenstände an Mitspieler geben",
                    "Give gold or items to another player",
                ),
            ),
            (
                "/duell",
                crate::lang::t("/duell [Spieler]", "/duel [player]"),
                crate::lang::t(
                    "Zum freundschaftlichen 1v1-Zauberduell fordern",
                    "Challenge to a friendly 1v1 wizard duel",
                ),
            ),
            (
                "/duell ja",
                "/duell ja",
                crate::lang::t("Duell-Herausforderung annehmen", "Accept duel challenge"),
            ),
            (
                "/duell nein",
                "/duell nein",
                crate::lang::t("Duell-Herausforderung ablehnen", "Decline duel challenge"),
            ),
            (
                "/duell aufgeben",
                "/duell aufgeben",
                crate::lang::t("Laufendes Zauberduell abbrechen", "Forfeit active duel"),
            ),
        ];

        let query = lower.trim_end();
        let mut out = Vec::new();
        for (insert, usage, desc) in catalog {
            let ins_low = insert.trim_end().to_ascii_lowercase();
            let usage_low = usage.to_ascii_lowercase();
            if ins_low.starts_with(&lower)
                || ins_low.starts_with(query)
                || usage_low.starts_with(&lower)
            {
                out.push(SlashSuggestion {
                    insert: insert.to_owned(),
                    usage: usage.to_owned(),
                    desc: desc.to_owned(),
                });
                if out.len() >= MAX_SUGGESTIONS {
                    break;
                }
            }
        }
        out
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
        self.draw_partner_compass(&mut f);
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

    /// Zonen-Banner im Hogwarts-Legacy-Stil: komplett ohne Kasten, nur weich eingeblendeter
    /// Pergament-Titel, hauchfeine zentrierte Linie und ruhiger Untertitel.
    fn draw_zone_banner(&self, f: &mut HudFrame, now: Instant) {
        let Some(banner) = self.zone_banner.as_ref().filter(|b| b.until > now) else {
            return;
        };
        let fade = banner
            .until
            .saturating_duration_since(now)
            .as_secs_f32()
            .min(1.0);
        let y = 248.0;
        let cx = VIRTUAL_WIDTH / 2.0;
        f.text(
            cx,
            y,
            banner.title.clone(),
            TextStyle::heading(32.0, palette::TEXT.with_alpha(fade)).align(Align::Center),
        );
        f.ornament_line(cx - 210.0, y + 40.0, 420.0, fade);
        if let Some((text, color)) = &banner.subtitle {
            f.text(
                cx,
                y + 60.0,
                text.clone(),
                TextStyle::body(size::SMALL, color.with_alpha(fade)).align(Align::Center),
            );
        }
    }

    /// Namensplaketten im Hogwarts-Legacy-Stil: dezentere Schrift und schlanke 5-px-HP-Leiste.
    fn draw_nameplates(&self, f: &mut HudFrame) {
        for plate in &self.nameplates {
            let color = match plate.kind {
                PlateKind::Player => palette::TEXT,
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
                -28.0,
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
                f.world_bar(plate.world, -6.0, 102.0, 5.0, health, fill);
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
                (Some(crate::lang::fmt_reconnecting(*attempt, secs)), palette::WARN)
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

        // 1) Sanfter, nach rechts komplett ausblendender Schatten-Schleier (8 weiche Streifen,
        // kaum DrawRect-Last, aber ohne sichtbare Stufen).
        const FADE_STEPS: usize = 8;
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
            TextStyle::heading(19.0, title_color),
        );
        if self.level > 0 {
            let lvl = crate::lang::fmt_level_badge(self.level);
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

        // 7) Kompakte Koop-Partner-Zeilen direkt darunter (nur sichtbar, wenn Mitspieler online sind).
        let mut py = y + h + 8.0;
        if self.duel_active {
            let dh = 22.0;
            let dw = 200.0;
            f.gradient(
                x,
                py,
                dw,
                dh,
                Rgba::new(0.42, 0.10, 0.08, 0.88),
                Rgba::new(0.22, 0.05, 0.04, 0.88),
            );
            f.border(x, py, dw, dh, 1.0, BRASS.with_alpha(0.85));
            f.text(
                x + dw / 2.0,
                py + 2.0,
                crate::lang::t("ZAUBERDUELL AKTIV", "WIZARD DUEL ACTIVE"),
                TextStyle::outlined(14.0, palette::GOLD).align(Align::Center),
            );
            py += dh + 6.0;
        }
        for partner in self.partners.iter().take(3) {
            let ph = 32.0;
            let pw = 252.0;
            let p_step = pw / FADE_STEPS as f32;
            for i in 0..FADE_STEPS {
                let t = i as f32 / (FADE_STEPS - 1) as f32;
                let alpha = 0.34 * (1.0 - t) * (1.0 - t);
                if alpha > 0.01 {
                    f.rect(
                        x + i as f32 * p_step,
                        py,
                        p_step + 0.5,
                        ph,
                        Rgba::new(0.03, 0.03, 0.035, alpha),
                    );
                }
            }
            let p_hp = partner.health.unwrap_or(1.0).clamp(0.0, 1.0);
            let p_dot = if p_hp <= 0.01 {
                palette::BAD
            } else {
                EMERALD_TOP
            };
            // Mini-Kompass (11×11 px): Altmessing-Rahmen + smaragdgrüner Richtungszeiger zum Partner.
            let cx = x + 12.0;
            let cy = py + 11.0;
            if let Some(rel_deg) = partner.relative_bearing_deg {
                f.border(cx - 5.5, cy - 5.5, 11.0, 11.0, 1.0, BRASS.with_alpha(0.65));
                f.rect(cx - 1.0, cy - 1.0, 2.0, 2.0, MUTED_PARCH.with_alpha(0.6));
                let rad = rel_deg.to_radians();
                let ox = rad.sin() * 4.0;
                let oy = -rad.cos() * 4.0;
                f.rect(cx + ox - 1.5, cy + oy - 1.5, 3.0, 3.0, p_dot);
            } else {
                f.rect(cx - 2.0, cy - 2.0, 4.0, 4.0, p_dot);
            }
            f.text(
                x + 24.0,
                py + 1.0,
                partner.name.clone(),
                TextStyle::outlined(14.0, PARCHMENT),
            );
            let right_label = if p_hp <= 0.01 {
                crate::lang::t("Besiegt", "Down").to_owned()
            } else if partner.in_cutscene {
                crate::lang::t("Film", "Cutscene").to_owned()
            } else if let Some(m) = partner.distance_m {
                match partner.height_diff_m {
                    Some(dz) if dz >= 4 => format!("{m} m  +{dz}m"),
                    Some(dz) if dz <= -4 => format!("{m} m  {dz}m"),
                    _ => format!("{m} m"),
                }
            } else {
                format!("{:.0}%", p_hp * 100.0)
            };
            let right_color = if p_hp <= 0.01 {
                palette::BAD
            } else if partner.in_cutscene {
                palette::GOLD
            } else {
                MUTED_PARCH
            };
            f.text(
                x + pw - 10.0,
                py + 2.0,
                right_label,
                TextStyle::outlined(13.0, right_color).align(Align::Right),
            );
            let pb_x = x + 24.0;
            let pb_y = py + 21.0;
            let pb_w = 166.0;
            let pb_h = 5.0;
            f.rect(pb_x, pb_y, pb_w, pb_h, HP_BG);
            if p_hp > 0.0 {
                f.gradient(pb_x, pb_y, pb_w * p_hp, pb_h, EMERALD_TOP, EMERALD_BOT);
            }
            f.border(pb_x, pb_y, pb_w, pb_h, 1.0, BRASS.with_alpha(0.45));
            py += ph + 4.0;
        }

        // 8) Kompakter Koop-Quest-Tracker direkt unter den Partner-Zeilen (mit sauberem Umbruch).
        if let Some(quest) = &self.quest {
            py += 4.0;
            let qw = 360.0;
            let goal_lines = if quest.goal.is_empty() {
                Vec::new()
            } else {
                wrap_lines(&quest.goal, qw - 32.0, 14.0, Weight::Regular)
                    .into_iter()
                    .take(2)
                    .collect()
            };
            let qh = 26.0 + goal_lines.len() as f32 * 18.0 + if goal_lines.is_empty() { 2.0 } else { 4.0 };
            let q_step = qw / FADE_STEPS as f32;
            for i in 0..FADE_STEPS {
                let t = i as f32 / (FADE_STEPS - 1) as f32;
                let alpha = 0.38 * (1.0 - t) * (1.0 - t);
                if alpha > 0.01 {
                    f.rect(
                        x + i as f32 * q_step,
                        py,
                        q_step + 0.5,
                        qh,
                        Rgba::new(0.03, 0.03, 0.035, alpha),
                    );
                }
            }
            // Kleine Altmessing-Raute + Titel + umgebrochenes Ziel.
            f.rect(x + 9.0, py + 7.0, 2.0, 6.0, BRASS);
            f.rect(x + 7.0, py + 9.0, 6.0, 2.0, BRASS);
            f.text(
                x + 20.0,
                py + 2.0,
                quest.title.clone(),
                TextStyle::heading(14.0, palette::GOLD),
            );
            for (idx, line) in goal_lines.into_iter().enumerate() {
                f.text(
                    x + 20.0,
                    py + 21.0 + idx as f32 * 18.0,
                    line,
                    TextStyle::body(14.0, PARCHMENT),
                );
            }
        }
    }

    /// Schlanker Koop-Partner-Kompass am oberen Bildschirmrand (zentriert).
    /// Zeigt die relative Richtung und Entfernung jedes Mitspielers im Sichtfeld (±85°),
    /// bzw. geklemmt mit `<` / `>` am Rand, wenn der Partner hinter einem steht.
    fn draw_partner_compass(&self, f: &mut HudFrame) {
        let tracked: Vec<&PartnerStatus> = self
            .partners
            .iter()
            .filter(|p| p.relative_bearing_deg.is_some())
            .take(3)
            .collect();
        if tracked.is_empty() {
            return;
        }
        const BRASS: Rgba = Rgba::new(0.82, 0.69, 0.40, 1.0);
        const EMERALD: Rgba = Rgba::new(0.32, 0.82, 0.52, 0.98);
        const PARCHMENT: Rgba = Rgba::new(0.95, 0.92, 0.84, 1.0);

        let w = 360.0;
        let x = (VIRTUAL_WIDTH - w) / 2.0;
        let y = 10.0;
        let cx = x + w / 2.0;

        // Sanfter Hintergrundstreifen + Altmessing-Haarlinie + Mittelmarkierung.
        f.rect(x, y, w, 24.0, Rgba::new(0.03, 0.03, 0.035, 0.46));
        f.rect(x + 12.0, y + 11.0, w - 24.0, 1.0, BRASS.with_alpha(0.55));
        f.rect(cx - 1.0, y + 6.0, 2.0, 10.0, BRASS.with_alpha(0.75));
        // Viertel-Teilstriche (-45° / +45°).
        f.rect(cx - w * 0.22, y + 8.0, 1.0, 6.0, BRASS.with_alpha(0.45));
        f.rect(cx + w * 0.22, y + 8.0, 1.0, 6.0, BRASS.with_alpha(0.45));

        let half_span = (w / 2.0) - 24.0;
        for (idx, p) in tracked.iter().enumerate() {
            let Some(rel) = p.relative_bearing_deg else {
                continue;
            };
            let clamped = rel.clamp(-85.0, 85.0);
            let mx = cx + (clamped / 85.0) * half_span;
            let marker_color = if p.health.unwrap_or(1.0) <= 0.01 {
                palette::BAD
            } else {
                EMERALD
            };
            // Smaragdgrüne Raute auf dem Kompass-Balken.
            f.rect(mx - 3.0, y + 8.0, 6.0, 6.0, marker_color);
            f.border(mx - 4.0, y + 7.0, 8.0, 8.0, 1.0, BRASS.with_alpha(0.85));

            let dist = p.distance_m.map_or(String::new(), |m| format!(" {m}m"));
            let arrow = if rel < -85.0 {
                "< "
            } else if rel > 85.0 {
                " >"
            } else {
                ""
            };
            let label = if rel < -85.0 {
                format!("{arrow}{}{dist}", p.name)
            } else {
                format!("{}{dist}{arrow}", p.name)
            };
            // Beschriftung knapp unterhalb des Balkens (bei mehreren Partnern leicht gestaffelt).
            let ly = y + 24.0 + (idx as f32) * 14.0;
            f.text(
                mx,
                ly,
                label,
                TextStyle::outlined(12.0, PARCHMENT).align(Align::Center),
            );
        }
    }

    /// Benachrichtigungen oben mittig im Hogwarts-Legacy-Stil:
    /// schmaler Obsidian-Schleier, feine 1-px-Altmessing-Linien, kleine Raute links und
    /// ruhiger Pergament-Text.
    fn draw_notifications(&self, f: &mut HudFrame, now: Instant) {
        let width = 560.0;
        let x = (VIRTUAL_WIDTH - width) / 2.0;
        let mut y = 56.0;
        let h = 34.0;
        for n in self.notifications.iter().filter(|n| n.until > now) {
            let left = n.until.saturating_duration_since(now).as_secs_f32();
            let fade = left.min(1.0);
            let accent = n.kind.color();
            f.gradient(
                x,
                y,
                width,
                h,
                palette::PANEL_LIGHT.with_alpha(0.78 * fade),
                palette::PANEL.with_alpha(0.78 * fade),
            );
            f.rect(x, y, width, 1.0, palette::FRAME.with_alpha(0.55 * fade));
            f.rect(
                x,
                y + h - 1.0,
                width,
                1.0,
                palette::FRAME.with_alpha(0.55 * fade),
            );
            f.diamond(x + 16.0, y + h / 2.0, accent.with_alpha(fade));
            f.text(
                x + width / 2.0 + 6.0,
                y + (h - 17.0) / 2.0,
                n.text.clone(),
                TextStyle::outlined(17.0, palette::TEXT.with_alpha(fade)).align(Align::Center),
            );
            y += h + 6.0;
        }
    }

    /// Chat links über der Minimap im originalen Hogwarts-Legacy-Untertitel-Stil:
    /// komplett kastenfrei direkt über der Spielwelt, Sprechername in warmem Pergamentgold,
    /// Nachricht in hellem Elfenbein-Steingrau, beides mit klarer schwarzer Kontur.
    fn draw_chat(&self, f: &mut HudFrame, now: Instant) {
        let open = self.input.is_some();
        let src_lines: Vec<&ChatLine> = if open {
            self.chat.iter().rev().take(CHAT_VISIBLE_OPEN).collect()
        } else {
            self.chat
                .iter()
                .rev()
                .take(CHAT_VISIBLE_CLOSED)
                .filter(|l| now.saturating_duration_since(l.at) < CHAT_FADE)
                .collect()
        };
        if src_lines.is_empty() && !open {
            return;
        }
        let x = theme::SCREEN_MARGIN + 6.0;
        let width = theme::CHAT_WIDTH;
        let line_h = theme::CHAT_LINE_H;
        let font = theme::CHAT_FONT;
        let inner_w = width;

        // Jede Nachricht an Wortgrenzen auf `inner_w` umbrechen — komplett ohne Kasten.
        let mut visual: Vec<Vec<(String, TextStyle)>> = Vec::new();
        for line in src_lines.iter().rev() {
            let fade = if open {
                1.0
            } else {
                let remaining = CHAT_FADE.saturating_sub(now.saturating_duration_since(line.at));
                (remaining.as_secs_f32() / 2.0).clamp(0.0, 1.0)
            };
            let name_style = TextStyle::subtitle(font, palette::SUBTITLE_NAME.with_alpha(fade));
            let text_style = TextStyle::subtitle(font, palette::SUBTITLE_TEXT.with_alpha(fade));
            match &line.author {
                Some(author) => {
                    let prefix = format!("{author}: ");
                    let full = format!("{prefix}{}", line.text);
                    let wrapped = wrap_lines(&full, inner_w, font, Weight::Regular);
                    for (idx, chunk) in wrapped.into_iter().enumerate() {
                        if idx == 0
                            && let Some(rest) = chunk.strip_prefix(&prefix)
                        {
                            visual.push(vec![
                                (prefix.clone(), name_style),
                                (rest.to_owned(), text_style),
                            ]);
                        } else {
                            visual.push(vec![(chunk, text_style)]);
                        }
                    }
                }
                None => {
                    // System-/Quest-Zeilen mit `[Tag] ...` heben den Tag wie einen Sprechernamen hervor.
                    let tag_prefix = line
                        .text
                        .starts_with('[')
                        .then(|| line.text.find("] ").map(|end| &line.text[..end + 2]))
                        .flatten();
                    let wrapped = wrap_lines(&line.text, inner_w, font, Weight::Regular);
                    for (idx, chunk) in wrapped.into_iter().enumerate() {
                        if idx == 0
                            && let Some(tag) = tag_prefix
                            && let Some(rest) = chunk.strip_prefix(tag)
                        {
                            visual.push(vec![
                                (tag.to_owned(), name_style),
                                (rest.to_owned(), text_style),
                            ]);
                        } else {
                            let style = if line.color == palette::GOLD {
                                name_style
                            } else {
                                TextStyle::subtitle(font, line.color.with_alpha(fade))
                            };
                            visual.push(vec![(chunk, style)]);
                        }
                    }
                }
            }
        }
        let suggestions = self.active_chat_suggestions();
        let sug_rows = suggestions.len();
        let max_rows = if open {
            CHAT_VISIBLE_OPEN.saturating_sub(sug_rows.min(4))
        } else {
            CHAT_VISIBLE_CLOSED + 2
        };
        if visual.len() > max_rows {
            visual.drain(0..visual.len() - max_rows);
        }

        let rows = visual.len() + sug_rows + usize::from(open);
        if rows == 0 {
            return;
        }
        // Über der Spiel-Minimap unten links — komplett kastenfrei.
        let bottom = VIRTUAL_HEIGHT - 300.0;
        let height = line_h * rows as f32;
        let top = bottom - height;
        let chat_count = visual.len();
        for (i, spans) in visual.into_iter().enumerate() {
            let y = top + line_h * i as f32;
            f.spans(x, y, spans);
        }
        if !suggestions.is_empty() {
            let selected = self.suggestion_idx.min(suggestions.len() - 1);
            let tab_hint = crate::lang::t("  [Tab]", "  [Tab]");
            for (si, sug) in suggestions.iter().enumerate() {
                let y = top + line_h * (chat_count + si) as f32;
                let is_sel = si == selected;
                let cmd_color = if is_sel {
                    palette::GOLD
                } else {
                    palette::SUBTITLE_NAME.with_alpha(0.74)
                };
                let desc_color = if is_sel {
                    palette::SUBTITLE_TEXT
                } else {
                    palette::SUBTITLE_TEXT.with_alpha(0.62)
                };
                let marker = if is_sel { "▸ " } else { "  " };
                let tail = if is_sel { tab_hint } else { "" };
                f.spans(
                    x,
                    y,
                    vec![
                        (
                            format!("{marker}{}", sug.usage),
                            TextStyle::subtitle(font - 1.0, cmd_color),
                        ),
                        (
                            format!("  — {}{tail}", sug.desc),
                            TextStyle::subtitle(font - 1.0, desc_color),
                        ),
                    ],
                );
            }
        }
        if let Some(input) = &self.input {
            let y = top + line_h * (rows - 1) as f32 + 4.0;
            let speaker = if self.player_name.is_empty() {
                crate::lang::t("Du", "You")
            } else {
                self.player_name.as_str()
            };
            let prefix = format!("{speaker}: ");
            let max_in = ((inner_w / (font * 0.52)).floor() as usize)
                .saturating_sub(prefix.chars().count() + 2)
                .max(16);
            let shown = if input.chars().count() > max_in {
                let skip = input.chars().count() - max_in;
                input.chars().skip(skip).collect::<String>()
            } else {
                input.clone()
            };
            let content = if shown.is_empty() {
                format!(
                    "_  ({})",
                    crate::lang::t("Enter senden · Esc abbrechen", "Enter send · Esc cancel")
                )
            } else {
                format!("{shown}_")
            };
            let content_color = if shown.is_empty() {
                palette::SUBTITLE_TEXT.with_alpha(0.68)
            } else {
                palette::SUBTITLE_TEXT
            };
            f.spans(
                x,
                y,
                vec![
                    (prefix, TextStyle::subtitle(font, palette::SUBTITLE_NAME)),
                    (content, TextStyle::subtitle(font, content_color)),
                ],
            );
            // Dezente Hogwarts-Legacy-Blattgold-Linie unter der aktiven Eingabezeile (kein Kasten).
            f.ornament_line(x, y + line_h + 2.0, 440.0, 0.90);
        }
    }

    fn draw_side_panels(&self, f: &mut HudFrame) {
        let width = theme::PANEL_WIDTH;
        let x = VIRTUAL_WIDTH - width - theme::SCREEN_MARGIN;
        let mut y = 136.0;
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
            // Originalgetreue, völlig kastenlose Hogwarts-Legacy-Niederlage-Vignette:
            // sanfte vollflächige Abdunklung, ruhiger Titel in Spiel-Schriftart und
            // schwebender `[F6]`-Hinweis ohne Box.
            let cx = VIRTUAL_WIDTH / 2.0;
            f.gradient(
                0.0,
                0.0,
                VIRTUAL_WIDTH,
                VIRTUAL_HEIGHT * 0.5,
                palette::PANEL.with_alpha(0.35),
                palette::PANEL.with_alpha(0.72),
            );
            f.gradient(
                0.0,
                VIRTUAL_HEIGHT * 0.5,
                VIRTUAL_WIDTH,
                VIRTUAL_HEIGHT * 0.5,
                palette::PANEL.with_alpha(0.72),
                palette::PANEL.with_alpha(0.45),
            );
            f.text(
                cx,
                432.0,
                crate::lang::t("DU WURDEST BESIEGT", "YOU WERE DEFEATED"),
                TextStyle::heading(size::HUGE, palette::BAD).align(Align::Center),
            );
            f.ornament_line(cx - 210.0, 488.0, 420.0, 0.95);
            let hint = crate::lang::t("zum Wiedererscheinen", "to respawn");
            let key = b.respawn.label();
            f.prompt(534.0, key, hint);
            return;
        }
        if let Some(hint) = &self.interact {
            let key = b.interact.label();
            f.prompt(784.0, key, hint.text.clone());
        }
    }

    /// Schnellreise-Menü im Hogwarts-Legacy-Handbuch-Stil (`F8`).
    fn draw_travel_menu(&self, f: &mut HudFrame, selected: usize) {
        let width = theme::TRAVEL_WIDTH;
        let x = (VIRTUAL_WIDTH - width) / 2.0;
        let y = 224.0;
        let row_h = 36.0;
        let count = self.destinations.len();
        // Ausschnitt um den gewählten Eintrag.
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
        let header_h = 46.0;
        let footer_h = 44.0;
        let height = header_h + 16.0 + row_h * rows.len() as f32 + footer_h;
        f.frame_box(x, y, width, height);
        f.gradient(
            x + 4.0,
            y + 4.0,
            width - 8.0,
            header_h - 4.0,
            palette::HEADER_TOP,
            palette::HEADER_BOTTOM,
        );
        f.rect(x + 12.0, y + header_h, width - 24.0, 1.0, palette::FRAME);
        f.diamond(x + 24.0, y + header_h / 2.0 + 1.0, palette::GOLD);
        f.text(
            x + 38.0,
            y + (header_h - size::TITLE) / 2.0 + 1.0,
            crate::lang::t("Schnellreise", "Fast Travel"),
            TextStyle::heading(size::TITLE, palette::GOLD),
        );
        f.text(
            x + width - 20.0,
            y + (header_h - size::SMALL) / 2.0 + 2.0,
            format!("{} {} {count}", selected + 1, crate::lang::t("von", "of")),
            TextStyle::body(size::SMALL, palette::MUTED).align(Align::Right),
        );
        let mut row_y = y + header_h + 12.0;
        for (i, waypoint) in rows {
            let chosen = i == selected;
            if chosen {
                f.rect(
                    x + 12.0,
                    row_y - 3.0,
                    width - 24.0,
                    row_h - 4.0,
                    palette::GOLD.with_alpha(0.14),
                );
                f.rect(
                    x + 12.0,
                    row_y - 3.0,
                    width - 24.0,
                    1.0,
                    palette::FRAME.with_alpha(0.55),
                );
                f.diamond(x + 20.0, row_y + (row_h - 10.0) / 2.0, palette::GOLD);
            } else if i % 2 == 0 {
                f.rect(
                    x + 12.0,
                    row_y - 3.0,
                    width - 24.0,
                    row_h - 4.0,
                    palette::STRIPE,
                );
            }
            let mut text_x = x + 32.0;
            if i < 9 {
                text_x += f.key_badge(text_x, row_y + 1.0, &(i + 1).to_string(), 24.0) + 12.0;
            }
            let color = if chosen { palette::GOLD } else { palette::TEXT };
            f.text(
                text_x,
                row_y + 3.0,
                waypoint.name.clone(),
                TextStyle::outlined(20.0, color),
            );
            row_y += row_h;
        }
        f.rect(
            x + 18.0,
            y + height - footer_h + 4.0,
            width - 36.0,
            1.0,
            palette::FRAME_DIM,
        );
        f.text(
            x + width / 2.0,
            y + height - footer_h + 14.0,
            crate::lang::t(
                "Pfeiltasten wählen  ·  Enter reist  ·  Esc schließt",
                "Arrows select  ·  Enter travels  ·  Esc closes",
            ),
            TextStyle::body(size::SMALL, palette::MUTED).align(Align::Center),
        );
    }

    /// NPC-Dialog & Laden im Hogwarts-Legacy-Stil: globales Theme + sauberer Wortumbruch.
    fn draw_dialogue(&self, f: &mut HudFrame, d: &Dialogue) {
        let width = theme::DIALOGUE_WIDTH;
        let x = (VIRTUAL_WIDTH - width) / 2.0;
        let y = 260.0;
        let header_h = 46.0;
        let footer_h = 44.0;
        let offers: Vec<_> = d.shop.iter().take(9).collect();
        let line_h = 27.0;
        let offer_h = 36.0;
        let wrapped_lines: Vec<String> = d
            .lines
            .iter()
            .flat_map(|l| wrap_lines(l, width - 48.0, size::BODY, Weight::Regular))
            .collect();
        let lines_h = line_h * wrapped_lines.len() as f32;
        let offers_h = if offers.is_empty() {
            0.0
        } else {
            16.0 + offer_h * offers.len() as f32
        };
        let height = header_h + 20.0 + lines_h + offers_h + footer_h;
        f.frame_box(x, y, width, height);
        f.gradient(
            x + 4.0,
            y + 4.0,
            width - 8.0,
            header_h - 4.0,
            palette::HEADER_TOP,
            palette::HEADER_BOTTOM,
        );
        f.rect(x + 12.0, y + header_h, width - 24.0, 1.0, palette::FRAME);
        f.diamond(x + 24.0, y + header_h / 2.0 + 1.0, palette::GOLD);
        f.text(
            x + 38.0,
            y + (header_h - size::TITLE) / 2.0 + 1.0,
            d.name.clone(),
            TextStyle::heading(size::TITLE, palette::GOLD),
        );
        let mut row_y = y + header_h + 14.0;
        for line in &wrapped_lines {
            f.text(
                x + 24.0,
                row_y,
                line.clone(),
                TextStyle::body(size::BODY, palette::TEXT),
            );
            row_y += line_h;
        }
        if !offers.is_empty() {
            f.rect(
                x + 18.0,
                row_y + 4.0,
                width - 36.0,
                1.0,
                palette::FRAME_DIM,
            );
            row_y += 14.0;
            for (i, offer) in offers.iter().enumerate() {
                if i % 2 == 0 {
                    f.rect(
                        x + 12.0,
                        row_y - 3.0,
                        width - 24.0,
                        offer_h - 4.0,
                        palette::STRIPE,
                    );
                }
                let kw = f.key_badge(x + 20.0, row_y + 1.0, &(i + 1).to_string(), 24.0);
                f.text(
                    x + 20.0 + kw + 12.0,
                    row_y + 3.0,
                    offer.name.clone(),
                    TextStyle::outlined(20.0, palette::TEXT),
                );
                let affordable = u64::from(offer.price) <= self.inventory.gold;
                let price_color = if affordable {
                    palette::GOLD
                } else {
                    palette::BAD
                };
                f.text(
                    x + width - 22.0,
                    row_y + 3.0,
                    format!("{} Gold", offer.price),
                    TextStyle::bold(19.0, price_color).align(Align::Right),
                );
                if let Some(stock) = offer.stock {
                    f.text(
                        x + width - 170.0,
                        row_y + 5.0,
                        format!("{} {stock}", crate::lang::t("Vorrat", "Stock")),
                        TextStyle::body(size::SMALL, palette::MUTED).align(Align::Right),
                    );
                }
                row_y += offer_h;
            }
        }
        f.rect(
            x + 18.0,
            y + height - footer_h + 4.0,
            width - 36.0,
            1.0,
            palette::FRAME_DIM,
        );
        let hint = if offers.is_empty() {
            crate::lang::t("Esc schließt", "Esc to close").to_owned()
        } else {
            crate::lang::fmt_shop_footer(self.inventory.gold)
        };
        f.text(
            x + width / 2.0,
            y + height - footer_h + 14.0,
            hint,
            TextStyle::body(size::SMALL, palette::MUTED).align(Align::Center),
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
                DrawCmd::Text { text, .. }
                | DrawCmd::WorldText { text, .. }
                | DrawCmd::WorldPrompt { text, .. }
                | DrawCmd::Prompt { text, .. } => Some(text.clone()),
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
        assert!(t.iter().any(|t| t == "Spieler (3)"));
        assert!(t.iter().any(|t| t.contains("BESIEGT")));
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
        for expected in ["Poção", "10 Gold", "Vorrat 2"] {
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
                .any(|t| t.contains("Neuverbindung #2"))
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
        assert!(t.iter().any(|t| t.contains("42 G")));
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
                .any(|t| t.contains("Noch keine Schnellreisepunkte"))
        );
        h.set_destinations(vec![
            waypoint("praca", "Praça"),
            waypoint("torre", "Torre"),
            waypoint("ponte", "Ponte"),
        ]);
        h.on_input(InputEvent::KeyDown(b.travel), now);
        assert!(h.travel_menu_open() && h.wants_capture());
        assert!(texts(&h.frame(now)).iter().any(|t| t == "Schnellreise"));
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
            world: Some(Vec3::new(100.0, 200.0, 50.0)),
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
            world: None,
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
            t.iter().any(|t| t == "Sichere Zone"),
            "segura vem antes do PvP"
        );
        let arena = ZoneInfo {
            safe: false,
            ..zone.clone()
        };
        h.zone_changed(&ZoneChange::Entered(arena), now);
        assert!(texts(&h.frame(now)).iter().any(|t| t == "PvP: aktiv"));
        h.zone_changed(&ZoneChange::Left(zone), now);
        assert!(texts(&h.frame(now)).iter().any(|t| t == "Verlasse Vila"));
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
                .any(|c| matches!(c, DrawCmd::WorldText { text, .. } if text == "Troll  St. 7"))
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

    #[test]
    fn partner_hud_shows_ally_health_and_distance() {
        let now = Instant::now();
        let mut h = hud();
        h.set_partners(vec![
            PartnerStatus {
                name: "Luna".into(),
                health: Some(0.85),
                distance_m: Some(18),
                relative_bearing_deg: Some(25.0),
                height_diff_m: Some(6),
                in_cutscene: false,
            },
            PartnerStatus {
                name: "Bram".into(),
                health: Some(0.0),
                distance_m: Some(5),
                relative_bearing_deg: Some(-120.0),
                height_diff_m: Some(0),
                in_cutscene: false,
            },
        ]);
        h.set_quest("Kapitel 3: Wölfe", "Besiegt Schattenwölfe (1/3)");
        h.set_duel_active(true);
        let t = texts(&h.frame(now));
        assert!(t.iter().any(|s| s == "Luna"), "{t:?}");
        assert!(t.iter().any(|s| s == "18 m  +6m"), "{t:?}");
        assert!(t.iter().any(|s| s == "Luna 18m"), "{t:?}");
        assert!(t.iter().any(|s| s == "Bram"), "{t:?}");
        assert!(t.iter().any(|s| s == "Besiegt"), "{t:?}");
        assert!(t.iter().any(|s| s == "< Bram 5m"), "{t:?}");
        assert!(t.iter().any(|s| s == "Kapitel 3: Wölfe"), "{t:?}");
        assert!(t.iter().any(|s| s == "Besiegt Schattenwölfe (1/3)"), "{t:?}");
        assert!(t.iter().any(|s| s == "ZAUBERDUELL AKTIV"), "{t:?}");
    }

    #[test]
    fn relative_bearing_follows_ue4_yaw_convention() {
        let origin = Vec3::new(0.0, 0.0, 0.0);
        // yaw=0 -> vorwärts ist +X, rechts ist +Y
        assert!(relative_bearing_deg(origin, 0.0, Vec3::new(500.0, 0.0, 0.0)).abs() < 0.01);
        assert!((relative_bearing_deg(origin, 0.0, Vec3::new(0.0, 500.0, 0.0)) - 90.0).abs() < 0.01);
        assert!((relative_bearing_deg(origin, 0.0, Vec3::new(0.0, -500.0, 0.0)) + 90.0).abs() < 0.01);
        assert!((relative_bearing_deg(origin, 0.0, Vec3::new(-500.0, 0.0, 0.0)).abs() - 180.0).abs() < 0.01);
        // Blick nach +Y (yaw=90): +Y liegt jetzt direkt vor uns (0°).
        assert!(relative_bearing_deg(origin, 90.0, Vec3::new(0.0, 500.0, 0.0)).abs() < 0.01);
    }

    #[test]
    fn slash_command_suggestions_and_tab_completion_work() {
        let now = Instant::now();
        let mut h = hud();
        h.set_player_name("Gamecard");
        h.set_players(vec!["Gamecard".into(), "Anna".into(), "Sebastian".into()]);

        // Chat öffnen und `/s` tippen -> `/story` und alle Unterbefehle werden vorgeschlagen.
        h.on_input(InputEvent::KeyDown(Key::ENTER), now);
        h.on_input(InputEvent::Char('/'), now);
        h.on_input(InputEvent::Char('s'), now);
        assert_eq!(h.chat_input(), Some("/s"));

        let sugs = h.chat_suggestions("/s");
        assert!(sugs.len() >= 5, "{sugs:?}");
        assert_eq!(sugs[0].insert, "/story");
        assert_eq!(sugs[1].insert, "/story an");
        assert_eq!(sugs[2].insert, "/story aus");
        assert_eq!(sugs[3].insert, "/story leader ");
        assert_eq!(sugs[4].insert, "/story sync");

        // Im gerenderten Frame erscheint der markierte Vorschlag mit `[Tab]`.
        let rendered = texts(&h.frame(now));
        assert!(rendered.iter().any(|t| t.contains("▸ /story")), "{rendered:?}");
        assert!(rendered.iter().any(|t| t.contains("[Tab]")), "{rendered:?}");

        // 1x Tab -> vervollständigt auf `/story`; nochmal Tab -> blättert auf `/story an`.
        h.on_input(InputEvent::KeyDown(Key::TAB), now);
        assert_eq!(h.chat_input(), Some("/story"));
        h.on_input(InputEvent::KeyDown(Key::TAB), now);
        assert_eq!(h.chat_input(), Some("/story an"));

        // Pfeil runter bis `/story leader ` (2 Schritte) + Tab -> klappt Mitspieler-Vorschläge auf!
        h.on_input(InputEvent::KeyDown(Key::DOWN), now); // /story aus
        h.on_input(InputEvent::KeyDown(Key::DOWN), now); // /story leader
        h.on_input(InputEvent::KeyDown(Key::TAB), now);
        assert_eq!(h.chat_input(), Some("/story leader "));

        // `A` tippen + Tab -> vervollständigt direkt auf `/story leader Anna`!
        h.on_input(InputEvent::Char('A'), now);
        h.on_input(InputEvent::KeyDown(Key::TAB), now);
        assert_eq!(h.chat_input(), Some("/story leader Anna"));
    }

    #[test]
    fn chat_suggestions_utf8_case_folding_never_panics() {
        let mut h = hud();
        h.set_player_name("Gamecard");
        h.set_players(vec![
            "Gamecard".into(),
            "ẞeta".into(),
            "İsmail".into(),
            "Anna".into(),
        ]);

        // `'ẞ'.to_lowercase()` schrumpft von 3 auf 2 Bytes (`"ß"`), `'İ'.to_lowercase()` wächst
        // von 2 auf 3 Bytes (`"i\u{307}"`) — beides darf niemals zu ungültigem UTF-8-Slicing führen!
        for query in [
            "/geben ẞ",
            "/Geben ẞ",
            "/story leader ẞ",
            "/STORY LEADER ẞ",
            "/give İİİİİİİ",
            "/GIVE İ",
            "/zusammen ẞ",
            "/together İİİ",
        ] {
            let _ = h.chat_suggestions(query);
        }

        let beta = h.chat_suggestions("/geben ẞ");
        assert_eq!(beta.len(), 1);
        assert_eq!(beta[0].insert, "/geben ẞeta ");

        let leader_beta = h.chat_suggestions("/story leader ẞ");
        assert_eq!(leader_beta.len(), 1);
        assert_eq!(leader_beta[0].insert, "/story leader ẞeta");

        let ismail = h.chat_suggestions("/GIVE İ");
        assert_eq!(ismail.len(), 1);
        assert_eq!(ismail[0].insert, "/GIVE İsmail ");

        assert!(h.chat_suggestions("/give İİİİİİİ").is_empty());
    }

    #[test]
    fn death_closes_dialogue_and_travel_menu_so_f6_respawn_works() {
        let now = Instant::now();
        let mut h = hud();
        let b = h.bindings();
        h.set_destinations(vec![waypoint("hogsmeade", "Hogsmeade")]);

        // 1. Offenes Schnellreisemenü wird bei Tod geschlossen -> F6 löst Respawn aus.
        h.on_input(InputEvent::KeyDown(b.travel), now);
        assert!(h.travel_menu_open() && h.wants_capture());
        h.set_vitals(Vitals {
            health: 0.0,
            max_health: 100.0,
        });
        assert!(!h.travel_menu_open());
        assert!(!h.wants_capture());
        assert_eq!(
            h.on_input(InputEvent::KeyDown(b.respawn), now),
            vec![HudCommand::Respawn]
        );

        // 2. Offener Dialog wird bei `set_dead(true)` ebenfalls geschlossen -> F6 löst Respawn aus.
        h.set_vitals(Vitals {
            health: 100.0,
            max_health: 100.0,
        });
        h.open_dialogue(Dialogue {
            entity: 1,
            name: "Händler".into(),
            lines: vec!["Hallo".into()],
            shop: Vec::new(),
        });
        assert!(h.dialogue().is_some());
        h.set_dead(true);
        assert!(h.dialogue().is_none());
        assert_eq!(
            h.on_input(InputEvent::KeyDown(b.respawn), now),
            vec![HudCommand::Respawn]
        );
    }
}
