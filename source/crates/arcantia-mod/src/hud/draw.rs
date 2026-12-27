//! Comandos de desenho do HUD: o modelo ([`super::Hud`]) gera um [`HudFrame`] puro, e a camada
//! gráfica (no jogo: `ue::overlay`, sobre o canvas do `AHUD`) só executa os comandos.
//!
//! Coordenadas em uma tela **virtual de 1920×1080**; quem desenha escala para o tamanho real
//! (`x · largura/1920`, `y · altura/1080`). O tamanho do texto ([`TextStyle::size`]) é a altura
//! da linha em pixels virtuais; a camada gráfica mede a fonte e escala para chegar nela.
//!
//! Os blocos visuais (painéis com faixa de título e moldura dourada, barras com degradê, selos de
//! tecla) ficam aqui, puros e testados; a camada gráfica só conhece retângulos e texto.

use arcantia_protocol::Vec3;

pub const VIRTUAL_WIDTH: f32 = 1920.0;
pub const VIRTUAL_HEIGHT: f32 = 1080.0;

/// Cor RGBA (0–1), igual ao `FLinearColor` do UE.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    /// A mesma cor com outra opacidade.
    pub const fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }

    /// Mistura linear com `other` (`t` = 0 → esta, 1 → a outra).
    pub fn lerp(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        let mix = |a: f32, b: f32| a + (b - a) * t;
        Self::new(
            mix(self.r, other.r),
            mix(self.g, other.g),
            mix(self.b, other.b),
            mix(self.a, other.a),
        )
    }
}

/// Farbpalette im authentischen Hogwarts-Legacy-Stil:
/// tiefes Schiefer-Obsidian, gedämpftes Altmessing, warmes Pergament, Smaragd und Karmesin.
pub mod palette {
    use super::Rgba;
    /// Dunkles Schiefer-Obsidian für Dialoge, Menüs und Panels (leicht transluzent).
    pub const PANEL: Rgba = Rgba::new(0.032, 0.036, 0.044, 0.86);
    pub const PANEL_LIGHT: Rgba = Rgba::new(0.068, 0.072, 0.082, 0.86);
    /// Dezenter Kopfbereich von Menüs/Dialogen (warmes Schiefer-Antikgold).
    pub const HEADER_TOP: Rgba = Rgba::new(0.11, 0.095, 0.072, 0.90);
    pub const HEADER_BOTTOM: Rgba = Rgba::new(0.045, 0.045, 0.052, 0.90);
    /// Zarte Zeilen-Hervorhebung in Listen.
    pub const STRIPE: Rgba = Rgba::new(0.88, 0.80, 0.62, 0.055);
    /// Altmessing-Rahmen & feine Haarlinien (wie im Hogwarts-Legacy-Handbuch).
    pub const FRAME: Rgba = Rgba::new(0.82, 0.69, 0.40, 0.82);
    pub const FRAME_DIM: Rgba = Rgba::new(0.82, 0.69, 0.40, 0.32);
    /// Warmes Pergament (Haupttext) & gedämpftes Pergament (Hinweise).
    pub const TEXT: Rgba = Rgba::new(0.95, 0.92, 0.84, 1.0);
    pub const MUTED: Rgba = Rgba::new(0.75, 0.72, 0.65, 0.92);
    /// Hogwarts-Legacy-Untertitel-Stil (1:1 nach Originalspiel):
    /// Sprechername in warmem Pergament-/Aprikotgold, Text in hellem Elfenbein-Steingrau.
    pub const SUBTITLE_NAME: Rgba = Rgba::new(0.97, 0.78, 0.48, 1.0);
    pub const SUBTITLE_TEXT: Rgba = Rgba::new(0.89, 0.87, 0.82, 1.0);
    /// Gedämpftes Altmessing-Gold statt grellem Gelb.
    pub const GOLD: Rgba = Rgba::new(0.86, 0.74, 0.45, 1.0);
    /// Smaragdgrün (Leben / Erfolg / sichere Zone).
    pub const GOOD: Rgba = Rgba::new(0.36, 0.78, 0.52, 1.0);
    /// Karmesinrot (Niederlage / feindlich / Warnung).
    pub const BAD: Rgba = Rgba::new(0.86, 0.30, 0.27, 1.0);
    /// Warmes Bernstein-Altmessing (Hinweise).
    pub const WARN: Rgba = Rgba::new(0.88, 0.72, 0.38, 1.0);
    /// Kühles Hogwarts-Stahlblau (Mitspieler / Info).
    pub const INFO: Rgba = Rgba::new(0.58, 0.77, 0.92, 1.0);
    pub const HEALTH_TOP: Rgba = Rgba::new(0.84, 0.24, 0.22, 0.96);
    pub const HEALTH_BOTTOM: Rgba = Rgba::new(0.48, 0.09, 0.09, 0.96);
    pub const HEALTH_BACK: Rgba = Rgba::new(0.05, 0.055, 0.065, 0.78);
    pub const FRIEND_BAR: Rgba = Rgba::new(0.32, 0.76, 0.49, 0.96);
    /// Tastenkapsel-Hintergrund (wie Hogwarts-Legacy-Prompts `[F]`, `[Esc]`).
    pub const KEY_BG_TOP: Rgba = Rgba::new(0.11, 0.12, 0.14, 0.94);
    pub const KEY_BG_BOT: Rgba = Rgba::new(0.05, 0.055, 0.065, 0.94);
    /// Feine Text-Kontur (auf jedem Hintergrund sauber lesbar).
    pub const OUTLINE: Rgba = Rgba::new(0.0, 0.0, 0.0, 0.96);
    pub const SHADOW: Rgba = Rgba::new(0.0, 0.0, 0.0, 0.70);
}

/// Peso da fonte: no jogo, `Regular` = Roboto e `Bold` = Roboto Black (a fonte de campo de
/// distância da engine, nítida em qualquer tamanho).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    Regular,
    Bold,
}

/// Alinhamento horizontal em relação ao `x` do texto.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// Aparência de um texto.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextStyle {
    /// Altura da linha em pixels da tela virtual.
    pub size: f32,
    pub weight: Weight,
    pub color: Rgba,
    /// Contorno em volta das letras.
    pub outline: Option<Rgba>,
    /// Sombra projetada (para baixo e à direita).
    pub shadow: bool,
    pub align: Align,
}

impl TextStyle {
    /// Fließtext (`UI_FNT_Body`, normale Groß-/Kleinschreibung, weicher Schatten).
    pub const fn body(size: f32, color: Rgba) -> Self {
        Self {
            size,
            weight: Weight::Regular,
            color,
            outline: None,
            shadow: true,
            align: Align::Left,
        }
    }

    /// Akzent-/Überschrift (`UI_FNT_Header`, Display-Serif in Kapitälchen/Großbuchstaben).
    pub const fn bold(size: f32, color: Rgba) -> Self {
        Self {
            weight: Weight::Bold,
            ..Self::body(size, color)
        }
    }

    /// Überschrift im Hogwarts-Legacy-Stil (`UI_FNT_Header`, weicher Schatten).
    pub const fn heading(size: f32, color: Rgba) -> Self {
        Self::bold(size, color)
    }

    /// Über der Spielwelt: gut lesbare normale Groß-/Kleinschreibung (`UI_FNT_Body`) mit
    /// weichem Schatten – nie ALL-CAPS-Display-Schrift und keine dicke Cartoon-Outline.
    pub const fn outlined(size: f32, color: Rgba) -> Self {
        Self::body(size, color)
    }

    /// Hogwarts-Legacy-Untertitel-Stil (`UI_FNT_Body`, normale Groß-/Kleinschreibung,
    /// satte schwarze Buchstabenkontur + feiner Schatten – komplett kastenfrei lesbar).
    pub const fn subtitle(size: f32, color: Rgba) -> Self {
        Self {
            size,
            weight: Weight::Regular,
            color,
            outline: Some(palette::OUTLINE),
            shadow: true,
            align: Align::Left,
        }
    }

    pub const fn align(self, align: Align) -> Self {
        Self { align, ..self }
    }
}

/// Globale Layout- & Schrift-Konstanten für das gesamte Arcantia-HUD (1920×1080 virtuell).
/// Jedes HUD-Element (Status, Partner, Quest-Tracker, Chat, Dialoge, Menüs, Prompts) bezieht
/// seine Größen und Abstände zentral aus diesem Modul.
pub mod theme {
    pub const SCREEN_MARGIN: f32 = 22.0;
    pub const PAD_X: f32 = 14.0;
    pub const PAD_Y: f32 = 10.0;
    pub const LINE_GAP: f32 = 6.0;
    pub const HAIRLINE: f32 = 1.0;

    pub const CHAT_WIDTH: f32 = 880.0;
    pub const CHAT_LINE_H: f32 = 29.0;
    pub const CHAT_FONT: f32 = 22.0;

    pub const PROMPT_FONT: f32 = 20.0;
    pub const PROMPT_KEY_FONT: f32 = 14.0;
    pub const PROMPT_BADGE_H: f32 = 26.0;

    pub const PANEL_WIDTH: f32 = 310.0;
    pub const DIALOGUE_WIDTH: f32 = 760.0;
    pub const TRAVEL_WIDTH: f32 = 620.0;
}

/// Klare, gestochen scharfe Schriftgrößen im Hogwarts-Legacy-Maßstab (virtuelle 1920×1080-Fläche).
pub mod size {
    pub const SMALL: f32 = 17.0;
    pub const BODY: f32 = 20.0;
    pub const LARGE: f32 = 23.0;
    pub const TITLE: f32 = 26.0;
    pub const HUGE: f32 = 44.0;
}

/// Um comando de desenho.
#[derive(Debug, Clone, PartialEq)]
pub enum DrawCmd {
    /// Retângulo preenchido.
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: Rgba,
    },
    /// Retângulo em degradê vertical (`top` em cima, `bottom` embaixo).
    Gradient {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        top: Rgba,
        bottom: Rgba,
    },
    /// Texto; `y` é o topo da linha e `x` depende do alinhamento.
    Text {
        x: f32,
        y: f32,
        text: String,
        style: TextStyle,
    },
    /// Trechos com estilos diferentes na mesma linha, um depois do outro (quem desenha mede
    /// cada trecho): `Ana:` em negrito dourado e a mensagem em texto corrido.
    Spans {
        x: f32,
        y: f32,
        spans: Vec<(String, TextStyle)>,
    },
    /// Texto preso a um ponto do mundo (nome sobre a cabeça), deslocado `dy` pixels virtuais na
    /// tela. A camada gráfica projeta com a câmera do jogo e descarta o que estiver atrás dela.
    WorldText {
        world: Vec3,
        dy: f32,
        text: String,
        style: TextStyle,
    },
    /// Barra (vida) centrada num ponto do mundo, deslocada `dy` pixels virtuais na tela.
    WorldBar {
        world: Vec3,
        dy: f32,
        w: f32,
        h: f32,
        fraction: f32,
        fill: Rgba,
        back: Rgba,
    },
    /// Schwebender 3D-Interaktions-Hinweis direkt am NPC oder Objekt (wie im Originalspiel,
    /// komplett ohne 2D-Kasten): Taste `[F4]` + konturierter Text.
    WorldPrompt {
        world: Vec3,
        dy: f32,
        key: String,
        text: String,
    },
    /// Zentrierter, exakt vermessener Hogwarts-Legacy-Tasten-Prompt (`[F4] SPRECHEN MIT ...`,
    /// `[F6] ZUM WIEDERERSCHEINEN`) im originalen „HOGSMEADE“-Look: weißer `UI_FNT_Header`-
    /// Schriftzug mit feiner schwarzer Kontur + echte Blattgold-Schnörkel-Linie darunter,
    /// komplett ohne grauen Kasten.
    Prompt {
        y: f32,
        key: String,
        text: String,
    },
    /// Originale Hogwarts-Legacy-Blattgold-Ornament-Linie (`K2_DrawTexture` mit Schnörkel links
    /// und weichem Auslauf rechts, wie unter „HOGSMEADE“).
    OrnamentLine {
        x: f32,
        y: f32,
        w: f32,
        alpha: f32,
    },
}

/// Tudo o que o HUD desenha em um quadro.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HudFrame {
    pub commands: Vec<DrawCmd>,
}

/// Altura da faixa de título dos painéis.
pub const HEADER_HEIGHT: f32 = 42.0;
/// Altura de uma linha de lista nos painéis.
pub const ROW_HEIGHT: f32 = 32.0;
/// Margem interna dos painéis.
pub const PAD: f32 = 14.0;

/// Linha de um painel: texto à esquerda e, opcionalmente, um valor alinhado à direita.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub text: String,
    pub color: Rgba,
    pub value: Option<(String, Rgba)>,
}

impl Row {
    pub fn new(text: impl Into<String>, color: Rgba) -> Self {
        Self {
            text: text.into(),
            color,
            value: None,
        }
    }

    pub fn value(mut self, value: impl Into<String>, color: Rgba) -> Self {
        self.value = Some((value.into(), color));
        self
    }
}

impl HudFrame {
    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: Rgba) {
        self.commands.push(DrawCmd::Rect { x, y, w, h, color });
    }

    pub fn gradient(&mut self, x: f32, y: f32, w: f32, h: f32, top: Rgba, bottom: Rgba) {
        self.commands.push(DrawCmd::Gradient {
            x,
            y,
            w,
            h,
            top,
            bottom,
        });
    }

    /// Moldura de espessura `t` por dentro do retângulo.
    pub fn border(&mut self, x: f32, y: f32, w: f32, h: f32, t: f32, color: Rgba) {
        self.rect(x, y, w, t, color);
        self.rect(x, y + h - t, w, t, color);
        self.rect(x, y + t, t, h - 2.0 * t, color);
        self.rect(x + w - t, y + t, t, h - 2.0 * t, color);
    }

    pub fn text(&mut self, x: f32, y: f32, text: impl Into<String>, style: TextStyle) {
        self.commands.push(DrawCmd::Text {
            x,
            y,
            text: text.into(),
            style,
        });
    }

    pub fn spans(&mut self, x: f32, y: f32, spans: Vec<(String, TextStyle)>) {
        self.commands.push(DrawCmd::Spans { x, y, spans });
    }

    pub fn world_text(&mut self, world: Vec3, dy: f32, text: impl Into<String>, style: TextStyle) {
        self.commands.push(DrawCmd::WorldText {
            world,
            dy,
            text: text.into(),
            style,
        });
    }

    pub fn world_bar(&mut self, world: Vec3, dy: f32, w: f32, h: f32, fraction: f32, fill: Rgba) {
        self.commands.push(DrawCmd::WorldBar {
            world,
            dy,
            w,
            h,
            fraction: fraction.clamp(0.0, 1.0),
            fill,
            back: palette::HEALTH_BACK,
        });
    }

    pub fn world_prompt(
        &mut self,
        world: Vec3,
        dy: f32,
        key: impl Into<String>,
        text: impl Into<String>,
    ) {
        self.commands.push(DrawCmd::WorldPrompt {
            world,
            dy,
            key: key.into(),
            text: text.into(),
        });
    }

    pub fn prompt(&mut self, y: f32, key: impl Into<String>, text: impl Into<String>) {
        self.commands.push(DrawCmd::Prompt {
            y,
            key: key.into(),
            text: text.into(),
        });
    }

    pub fn ornament_line(&mut self, x: f32, y: f32, w: f32, alpha: f32) {
        self.commands.push(DrawCmd::OrnamentLine { x, y, w, alpha });
    }

    /// Kleines Hogwarts-Messing-Rauten-Ornament um den Mittelpunkt `(cx, cy)`.
    pub fn diamond(&mut self, cx: f32, cy: f32, color: Rgba) {
        self.rect(cx - 1.0, cy - 4.0, 2.0, 8.0, color);
        self.rect(cx - 4.0, cy - 1.0, 8.0, 2.0, color);
        self.rect(cx - 2.0, cy - 2.0, 4.0, 4.0, color);
    }

    /// Symmetrische Altmessing-Haarlinie mit zentraler Raute (Hogwarts-Legacy-Trenner).
    pub fn hairline_centered(&mut self, cx: f32, y: f32, width: f32, color: Rgba) {
        let half = width / 2.0;
        let inner = half * 0.62;
        // Äußerer zarter Auslauf + stärkerer Mittelteil + Raute in der Mitte.
        self.rect(cx - half, y, width, 1.0, color.with_alpha(color.a * 0.35));
        self.rect(cx - inner, y, inner * 2.0, 1.0, color.with_alpha(color.a * 0.85));
        self.diamond(cx, y + 0.5, color);
    }

    /// Offene, rahmenlose Fläche im Hogwarts-Legacy-Handbuch-Stil:
    /// sanft abgedunkelter Schleier + nur oben & unten eine hauchfeine `1 px`-Altmessing-Haarlinie
    /// (keine eckigen Kästen und keine klobigen Ecken mehr).
    pub fn frame_box(&mut self, x: f32, y: f32, w: f32, h: f32) {
        self.gradient(
            x,
            y,
            w,
            h,
            palette::PANEL_LIGHT.with_alpha(0.74),
            palette::PANEL.with_alpha(0.80),
        );
        self.rect(x, y, w, 1.0, palette::FRAME.with_alpha(0.75));
        self.rect(x, y + h - 1.0, w, 1.0, palette::FRAME.with_alpha(0.75));
    }

    /// Schlankes Hogwarts-Seitenpanel (Spielerliste, Inventar): Überschrift in Altmessing,
    /// feine Haarlinie, ruhige Zeilen mit rechtsbündigem Wert. Gibt die Gesamthöhe zurück.
    pub fn panel(&mut self, x: f32, y: f32, width: f32, title: &str, rows: &[Row]) -> f32 {
        let height = HEADER_HEIGHT + ROW_HEIGHT * rows.len() as f32 + PAD;
        self.frame_box(x, y, width, height);
        self.gradient(
            x + 4.0,
            y + 4.0,
            width - 8.0,
            HEADER_HEIGHT - 4.0,
            palette::HEADER_TOP,
            palette::HEADER_BOTTOM,
        );
        self.rect(x + 8.0, y + HEADER_HEIGHT, width - 16.0, 1.0, palette::FRAME);
        self.diamond(x + 15.0, y + HEADER_HEIGHT / 2.0 + 1.0, palette::GOLD);
        self.text(
            x + 26.0,
            y + (HEADER_HEIGHT - size::LARGE) / 2.0 + 1.0,
            title,
            TextStyle::heading(size::LARGE, palette::GOLD),
        );
        let mut row_y = y + HEADER_HEIGHT + PAD / 2.0;
        for (i, row) in rows.iter().enumerate() {
            if i % 2 == 1 {
                self.rect(x + 6.0, row_y, width - 12.0, ROW_HEIGHT, palette::STRIPE);
            }
            let text_y = row_y + (ROW_HEIGHT - size::BODY) / 2.0;
            self.text(
                x + PAD,
                text_y,
                row.text.clone(),
                TextStyle::body(size::BODY, row.color),
            );
            if let Some((value, color)) = &row.value {
                self.text(
                    x + width - PAD,
                    text_y,
                    value.clone(),
                    TextStyle::bold(size::BODY, *color).align(Align::Right),
                );
            }
            row_y += ROW_HEIGHT;
        }
        height
    }

    /// Barra com fundo, preenchimento em degradê, brilho no topo, moldura e texto central.
    #[allow(clippy::too_many_arguments)]
    pub fn bar(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fraction: f32,
        (top, bottom): (Rgba, Rgba),
        label: Option<String>,
    ) {
        let fraction = fraction.clamp(0.0, 1.0);
        self.rect(x, y, w, h, palette::HEALTH_BACK);
        if fraction > 0.0 {
            let fill = (w - 4.0) * fraction;
            self.gradient(x + 2.0, y + 2.0, fill, h - 4.0, top, bottom);
            self.rect(
                x + 2.0,
                y + 2.0,
                fill,
                (h - 4.0) * 0.3,
                Rgba::new(1.0, 1.0, 1.0, 0.18),
            );
        }
        self.border(x, y, w, h, 2.0, palette::FRAME);
        if let Some(label) = label {
            let s = (h - 4.0).clamp(size::SMALL, size::BODY);
            self.text(
                x + w / 2.0,
                y + (h - s) / 2.0,
                label,
                TextStyle::outlined(s, palette::TEXT).align(Align::Center),
            );
        }
    }

    /// Schlichte, edle Tastenkapsel im Hogwarts-Legacy-Stil (`[F4]`, `[F6]`, `[1]`):
    /// dunkler Schiefer-Hintergrund, ein einzelner feiner `1 px`-Altmessing-Rand, klare Schrift.
    pub fn key_badge(&mut self, x: f32, y: f32, label: &str, height: f32) -> f32 {
        let font_size = (height * 0.56).max(12.0);
        let w = (text_width(label, font_size, Weight::Bold) + 12.0).max(height);
        self.rect(x, y, w, height, palette::KEY_BG_BOT);
        self.border(x, y, w, height, 1.0, palette::FRAME);
        self.text(
            x + w / 2.0,
            y + (height - font_size) / 2.0,
            label,
            TextStyle::bold(font_size, palette::TEXT).align(Align::Center),
        );
        w
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }
}

/// A fonte em negrito do jogo (de campo de distância, gerada só com Latin-1) não tem travessões,
/// reticências nem aspas curvas: viram os equivalentes ASCII, e o resto fora do Latin-1 vira `?`
/// (melhor que um quadrado vazio).
pub fn bold_safe(text: &str) -> std::borrow::Cow<'_, str> {
    if text.chars().all(|c| (c as u32) < 0x100) {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\u{2013}' | '\u{2014}' | '\u{2212}' => out.push('-'),
            '\u{2018}' | '\u{2019}' => out.push('\''),
            '\u{201C}' | '\u{201D}' => out.push('"'),
            '\u{2026}' => out.push_str("..."),
            '\u{2022}' | '\u{25CF}' => out.push('\u{B7}'),
            c if (c as u32) < 0x100 => out.push(c),
            _ => out.push('?'),
        }
    }
    std::borrow::Cow::Owned(out)
}

/// Largura aproximada de um texto na tela virtual (para montar caixas e quebras de linha).
/// A camada gráfica mede de verdade para alinhar; aqui a conta erra ligeiramente para mais,
/// para nenhum texto vazar para fora dos painéis.
pub fn text_width(text: &str, size: f32, weight: Weight) -> f32 {
    let per_char = match weight {
        Weight::Regular => 0.56,
        Weight::Bold => 0.64,
    };
    text.chars().count() as f32 * size * per_char
}

/// Bricht einen langen Text an Wortgrenzen auf maximal `max_width` virtuelle Pixel um,
/// damit im gesamten HUD (Chat, Dialoge, Quest-Tracker, Hinweise) niemals Text aus einem
/// Panel überläuft.
pub fn wrap_lines(text: &str, max_width: f32, font_size: f32, weight: Weight) -> Vec<String> {
    if text.is_empty() {
        return vec![String::new()];
    }
    let char_w = (font_size
        * match weight {
            Weight::Regular => 0.56,
            Weight::Bold => 0.64,
        })
    .max(1.0);
    let max_chars = ((max_width / char_w).floor() as usize).max(8);

    let mut out = Vec::new();
    for paragraph in text.split('\n') {
        let mut current = String::new();
        let mut current_len = 0usize;
        for word in paragraph.split_whitespace() {
            let word_len = word.chars().count();
            if current.is_empty() {
                if word_len <= max_chars {
                    current.push_str(word);
                    current_len = word_len;
                } else {
                    // Sehr langes Einzelwort hart trennen, damit es nie überläuft.
                    let mut buf = String::new();
                    for ch in word.chars() {
                        buf.push(ch);
                        if buf.chars().count() >= max_chars {
                            out.push(std::mem::take(&mut buf));
                        }
                    }
                    current = buf;
                    current_len = current.chars().count();
                }
            } else if current_len + 1 + word_len <= max_chars {
                current.push(' ');
                current.push_str(word);
                current_len += 1 + word_len;
            } else {
                out.push(std::mem::take(&mut current));
                if word_len <= max_chars {
                    current.push_str(word);
                    current_len = word_len;
                } else {
                    let mut buf = String::new();
                    for ch in word.chars() {
                        buf.push(ch);
                        if buf.chars().count() >= max_chars {
                            out.push(std::mem::take(&mut buf));
                        }
                    }
                    current = buf;
                    current_len = current.chars().count();
                }
            }
        }
        if !current.is_empty() || paragraph.is_empty() {
            out.push(current);
        }
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

/// Converte coordenadas virtuais para a tela real.
pub fn to_screen(x: f32, y: f32, width: f32, height: f32) -> (f32, f32) {
    (x * width / VIRTUAL_WIDTH, y * height / VIRTUAL_HEIGHT)
}

/// Altura de texto na tela real para um tamanho virtual (mínimo de 10 px para continuar legível).
pub fn screen_text_size(size: f32, height: f32) -> f32 {
    (size * height / VIRTUAL_HEIGHT).max(10.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaling() {
        assert_eq!(to_screen(960.0, 540.0, 3840.0, 2160.0), (1920.0, 1080.0));
        assert!((screen_text_size(24.0, 2160.0) - 48.0).abs() < 1e-4);
        assert!((screen_text_size(24.0, 200.0) - 10.0).abs() < 1e-4);
    }

    #[test]
    fn panel_has_frame_title_rows_and_right_aligned_values() {
        let mut f = HudFrame::default();
        let h = f.panel(
            10.0,
            10.0,
            300.0,
            "Inventário",
            &[
                Row::new("Poção", palette::TEXT).value("×3", palette::GOLD),
                Row::new("Seda", palette::TEXT),
            ],
        );
        assert!(h >= HEADER_HEIGHT + 2.0 * ROW_HEIGHT);
        let texts: Vec<(&str, Align)> = f
            .commands
            .iter()
            .filter_map(|c| match c {
                DrawCmd::Text { text, style, .. } => Some((text.as_str(), style.align)),
                _ => None,
            })
            .collect();
        assert_eq!(
            texts,
            [
                ("Inventário", Align::Left),
                ("Poção", Align::Left),
                ("×3", Align::Right),
                ("Seda", Align::Left)
            ]
        );
        // A moldura cobre o painel inteiro.
        assert!(f.commands.iter().any(
            |c| matches!(c, DrawCmd::Gradient { x, y, w, h: hh, .. } if *x == 10.0 && *y == 10.0 && *w == 300.0 && (*hh - h).abs() < 1e-3)
        ));
    }

    #[test]
    fn bar_fill_follows_fraction_and_stays_inside() {
        let fills = |fraction: f32| {
            let mut f = HudFrame::default();
            f.bar(
                0.0,
                0.0,
                204.0,
                20.0,
                fraction,
                (palette::HEALTH_TOP, palette::HEALTH_BOTTOM),
                None,
            );
            f.commands
                .iter()
                .filter_map(|c| match c {
                    DrawCmd::Gradient { w, .. } => Some(*w),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(fills(0.5), [100.0]);
        assert_eq!(fills(2.0), [200.0], "nunca passa da moldura");
        assert!(fills(0.0).is_empty());
    }

    #[test]
    fn bold_font_gets_only_latin1() {
        assert!(matches!(
            bold_safe("Nível 3 ×2"),
            std::borrow::Cow::Borrowed(_)
        ));
        assert_eq!(bold_safe("PvP — duelo… “ok” ●"), "PvP - duelo... \"ok\" ·");
        assert_eq!(bold_safe("魔法"), "??");
    }

    #[test]
    fn lerp_mixes_colors() {
        let c = Rgba::new(0.0, 0.0, 0.0, 0.0).lerp(Rgba::new(1.0, 0.5, 0.0, 1.0), 0.5);
        assert_eq!(c, Rgba::new(0.5, 0.25, 0.0, 0.5));
    }

    #[test]
    fn wrap_lines_keeps_long_chat_inside_box() {
        let long = "Ziel: Öffnet die Versteckte Truhe von Hogsmeade (0/1) | Schnellreise: /tpquest | Zum Partner: /zusammen";
        let lines = wrap_lines(long, 600.0, 19.0, Weight::Regular);
        assert!(lines.len() >= 2, "{lines:?}");
        for l in &lines {
            assert!(
                text_width(l, 19.0, Weight::Regular) <= 620.0,
                "Zeile zu breit: {l}"
            );
        }
    }
}
