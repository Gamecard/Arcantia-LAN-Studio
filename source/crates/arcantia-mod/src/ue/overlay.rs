//! Camada gráfica do HUD do ARCANTIA: desenha o [`HudFrame`] no **canvas do próprio jogo**.
//!
//! Avaliação (ver `docs/mod-runtime.md`): um overlay DX12 (hook de `Present` +
//! `ExecuteCommandLists` com uma crate como `hudhook`) exige criar uma swapchain falsa para
//! achar a vtable, colocar outro MinHook (conflito de símbolos com o `minhook` que já usamos)
//! e mexer no pipeline de renderização — alto risco de derrubar o jogo e impossível de
//! validar sem o jogo instalado. Em vez disso usamos o caminho da própria engine:
//!
//! - `AHUD::DrawHUD` chama o evento `Function Engine.HUD.ReceiveDrawHUD(SizeX, SizeY)` por
//!   ProcessEvent a cada quadro (conferido no dump);
//! - um observador **pós**-ProcessEvent dessa função roda na game thread, com o canvas válido,
//!   e chama `HUD.DrawRect`, `HUD.Project` (nomes sobre a cabeça) e, no `UCanvas` do HUD,
//!   `K2_DrawText` (contorno, sombra, centralizar) e `K2_TextSize` (medir para alinhar) — tudo
//!   por reflexão, com parâmetros resolvidos por nome.
//!
//! Fontes: as que a engine já carrega. `Regular` = Roboto; `Bold` = `RobotoDistanceField`
//! (Roboto Black, fonte de campo de distância: grossa e nítida em qualquer tamanho). A altura de
//! cada fonte é medida no primeiro quadro, e cada texto é escalado para o tamanho pedido.
//!
//! Nada aqui contorna proteção alguma: são as mesmas funções que um Blueprint de HUD usa.
//! O runtime publica um quadro por tick ([`publish`]); o observador desenha o mais recente.

use std::cell::RefCell;
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, Result};
use arcantia_sdk::engine::{canvas, hud};
use arcantia_sdk::types::{FLinearColor, FVector, FVector2D};

use super::call::{CallFrame, UeString};
use super::memory::read_checked;
use super::{Engine, ObjectPtr, hooks};
use crate::hud::draw::{
    Align, DrawCmd, HudFrame, Rgba, TextStyle, Weight, bold_safe, palette, screen_text_size,
    to_screen,
};

/// Limite de comandos desenhados por quadro (custo na game thread).
const MAX_COMMANDS: usize = 700;
/// Fonte do texto corrido. Sem fonte o jogo não desenha nada (a nula, que deveria significar
/// "a padrão", não funciona nesta versão).
const REGULAR_FONT: &str = "Font Roboto.Roboto";
/// Fonte em negrito (Roboto Black, campo de distância).
const BOLD_FONT: &str = "Font RobotoDistanceField.RobotoDistanceField";
/// Altura de linha (px, escala 1) se a medição falhar.
const FALLBACK_HEIGHT: [f32; 2] = [16.0, 48.0];

#[derive(Clone, Copy)]
struct FontChoice {
    /// `[regular, bold]`.
    fonts: [ObjectPtr; 2],
    /// `FName`-Identität `(comparison_index, number)` jedes gewählten `UFont*` gegen GC-Recycling.
    font_names: [(u32, u32); 2],
    line_height: [f32; 2],
    /// `true`, wenn der Bold-Font `RobotoDistanceField` ist (nur Latin-1-Glyphen).
    bold_latin1_only: bool,
}

/// Gecachte originale `UTexture2D` aus dem Spiel (mit FName-Identität gegen Pointer-Recycling).
#[derive(Clone, Copy)]
struct CachedTexture {
    ptr: ObjectPtr,
    name: (u32, u32),
    /// Seitenverhältnis `width / height` (aus `Blueprint_GetSizeX/Y`, Fallback 1.0).
    aspect: f32,
}

/// Geladene Hogwarts-Legacy-Blattgold-Ornament-Texturen (wie unter „HOGSMEADE“).
#[derive(Default, Clone, Copy)]
struct OrnamentTextures {
    /// Geschwungener Schnörkel links (`UI_T_GoldLeaf_HeaderCurlEnd`).
    curl: Option<CachedTexture>,
    /// Nach rechts auslaufende Blattgold-Linie (`UI_T_GoldLeaf_H_fadeR_4k` o. Ä.).
    fade_line: Option<CachedTexture>,
    /// Alternativ vollständige Blattgold-Linie (`UI_T_NotificationGoldLeafWShadow_Bottom` o. Ä.).
    full_line: Option<CachedTexture>,
    /// Zeitpunkt des letzten Hintergrund-Scans (ms seit Start).
    last_scan_ms: u64,
    /// Läuft gerade ein Hintergrund-Scan?
    scanning: bool,
}

struct Overlay {
    engine: Arc<Engine>,
    size_x: usize,
    size_y: usize,
    draw_rect: CallFrame,
    project: CallFrame,
    draw_text: CallFrame,
    text_size: CallFrame,
    draw_texture: Option<CallFrame>,
    tex_size_x: Option<CallFrame>,
    tex_size_y: Option<CallFrame>,
    /// Gecachte `Engine.Font`-`UClass*` inkl. `FName`-Identität für O(1)-Validierung pro Frame.
    font_class: Mutex<Option<(ObjectPtr, (u32, u32))>>,
}

static OVERLAY: OnceLock<Overlay> = OnceLock::new();
static FRAME: Mutex<Option<Arc<HudFrame>>> = Mutex::new(None);
/// Aktiv gewählte und gemessene Spiel-Schriftarten (wird nach Levelwechsel/GC bei Bedarf frisch aufgelöst).
static ACTIVE_FONTS: Mutex<Option<FontChoice>> = Mutex::new(None);
/// Drosselung für Font-Neuauflösung während eines laufenden Levelwechsels (ms seit Start).
static LAST_FONT_RESOLVE_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Gecachte Blattgold-Ornament-Texturen (über Game-Thread lazy-aufgelöst, ohne Vollscan).
static ORNAMENTS: Mutex<OrnamentTextures> = Mutex::new(OrnamentTextures {
    curl: None,
    fade_line: None,
    full_line: None,
    last_scan_ms: 0,
    scanning: false,
});
static START_TIME: OnceLock<std::time::Instant> = OnceLock::new();

const CANVAS_DRAW_TEXTURE: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Engine.Canvas.K2_DrawTexture",
    owner: "Engine.Canvas",
    name: "K2_DrawTexture",
    signature: "void K2_DrawTexture(struct UTexture* RenderTexture, struct FVector2D ScreenPosition, struct FVector2D ScreenSize, struct FVector2D CoordinatePosition, struct FVector2D CoordinateSize, struct FLinearColor RenderColor, enum class EBlendMode BlendMode, float Rotation, struct FVector2D PivotPoint)",
    flags: "Final|Native|Public|HasDefaults|BlueprintCallable",
};
const TEX_GET_SIZE_X: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Engine.Texture2D.Blueprint_GetSizeX",
    owner: "Engine.Texture2D",
    name: "Blueprint_GetSizeX",
    signature: "int32_t Blueprint_GetSizeX()",
    flags: "Final|Native|Public|BlueprintCallable|BlueprintPure|Const",
};
const TEX_GET_SIZE_Y: arcantia_sdk::FunctionRef = arcantia_sdk::FunctionRef {
    full_name: "Function Engine.Texture2D.Blueprint_GetSizeY",
    owner: "Engine.Texture2D",
    name: "Blueprint_GetSizeY",
    signature: "int32_t Blueprint_GetSizeY()",
    flags: "Final|Native|Public|BlueprintCallable|BlueprintPure|Const",
};
/// `EBlendMode::BLEND_Translucent = 2` (aus `Engine_struct.h:1822`).
const BLEND_TRANSLUCENT: u8 = 2;

thread_local! {
    /// Letzter gültiger Frame auf der Game-Thread: verhindert Flackern, falls `publish()`
    /// den Mutex genau im selben Mikrosekunden-Moment hält wie `ReceiveDrawHUD`.
    static LAST_FRAME: RefCell<Option<Arc<HudFrame>>> = const { RefCell::new(None) };
}

/// Bewertet einen geladenen `UFont`-Namen: bevorzugt die echten Hogwarts-Legacy-UI-Fonts
/// (`UI_FNT_Header`, `UI_FNT_Body`), aber `measure_fonts` akzeptiert nur scharfe Fonts
/// (`>= 24 px` Basisgröße oder `DistanceField`), damit auf 4K nichts verwaschen wird!
fn font_preference(name: &str) -> Option<i32> {
    let lower = name.to_ascii_lowercase();
    for bad in [
        "tiny", "smallfont", "console", "debug", "symbol", "icon", "glyph", "button", "gamepad",
        "keycap", "emoji", "barcode", "mono", "courier", "droid", "arial", "tahoma", "verdana",
        "bodyfont_regular", "defaultregularfont", "letter",
    ] {
        if lower.contains(bad) {
            return None;
        }
    }
    if lower.contains("roboto") {
        return None; // RobotoDistanceField / Roboto bleiben feste, scharfe Fallbacks am Ende
    }
    let mut score = 10;
    if lower == "ui_fnt_header" {
        score += 100;
    } else if lower == "ui_fnt_body" {
        score += 90;
    }
    for serif in [
        "garamond", "mason", "cinzel", "serif", "caslon", "minion", "baskerville", "cormorant",
        "trajan", "playfair", "phoenix", "hogwarts",
    ] {
        if lower.contains(serif) {
            score += 40;
        }
    }
    if lower.contains("distancefield") {
        score += 30;
    }
    Some(score)
}

/// Passa a observar `HUD.ReceiveDrawHUD`. Chame fora da game thread (lê a reflexão).
pub fn install(engine: Arc<Engine>) -> Result<()> {
    if OVERLAY.get().is_some() {
        return Ok(());
    }
    let receive = engine.frame(&hud::functions::RECEIVE_DRAW_HUD)?;
    let _roboto_check = engine
        .find_object(REGULAR_FONT)
        .or_else(|| engine.find_object(BOLD_FONT))
        .context("fonte da engine não encontrada")?;

    let initial_font_class = engine.find_class("Engine.Font").and_then(|cls| {
        // SAFETY: `cls` stammt frisch aus `find_class`.
        let h = unsafe { engine.header(cls) }?;
        Some((
            cls,
            (h.name_private.comparison_index, h.name_private.number),
        ))
    });

    let overlay = Overlay {
        font_class: Mutex::new(initial_font_class),
        size_x: receive.offset_of("SizeX")?,
        size_y: receive.offset_of("SizeY")?,
        draw_rect: engine.frame(&hud::functions::DRAW_RECT)?,
        project: engine.frame(&hud::functions::PROJECT)?,
        draw_text: engine.frame(&canvas::functions::K2_DRAW_TEXT)?,
        text_size: engine.frame(&canvas::functions::K2_TEXT_SIZE)?,
        draw_texture: engine.frame(&CANVAS_DRAW_TEXTURE).ok(),
        tex_size_x: engine.frame(&TEX_GET_SIZE_X).ok(),
        tex_size_y: engine.frame(&TEX_GET_SIZE_Y).ok(),
        engine,
    };
    let function = receive.function;
    overlay.engine.ensure_actor_hook();
    let _ = OVERLAY.set(overlay);
    hooks::watch(function, on_draw_hud, hooks::Phase::Post).context("observar HUD.ReceiveDrawHUD")
}

/// Publica o quadro a desenhar (substitui o anterior).
pub fn publish(frame: HudFrame) {
    if let Ok(mut slot) = FRAME.lock() {
        if slot.as_deref() == Some(&frame) {
            return;
        }
        *slot = Some(Arc::new(frame));
    }
}

fn color(c: Rgba) -> FLinearColor {
    FLinearColor {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    }
}

fn vec2(x: f32, y: f32) -> FVector2D {
    FVector2D { x, y }
}

/// O que é preciso para desenhar neste quadro.
struct Target<'a> {
    o: &'a Overlay,
    hud: ObjectPtr,
    canvas: ObjectPtr,
    width: f32,
    height: f32,
    fonts: &'a FontChoice,
}

/// Prüft in O(1), ob `ptr` noch eine lebende `UFont`-Instanz mit identischer `FName`-Identität ist.
fn font_ptr_valid(
    engine: &Engine,
    ptr: ObjectPtr,
    expected_name: (u32, u32),
    font_class: ObjectPtr,
) -> bool {
    if ptr == 0 || font_class == 0 || !engine.is_live(ptr) {
        return false;
    }
    // SAFETY: `ptr` ist als live geprüft; `header` nutzt `read_checked`.
    let Some(h) = (unsafe { engine.header(ptr) }) else {
        return false;
    };
    if (h.name_private.comparison_index, h.name_private.number) != expected_name {
        return false;
    }
    // SAFETY: `ptr` ist live mit identischem FName; `font_class` stammt aus GObjects.
    unsafe { engine.is_a(ptr, font_class) }
}

fn resolve_font_class(o: &Overlay) -> Option<ObjectPtr> {
    if let Ok(guard) = o.font_class.lock()
        && let Some((cls, saved_name)) = *guard
        && o.engine.is_live(cls)
        // SAFETY: `cls` ist live; `header` nutzt `read_checked`.
        && unsafe { o.engine.header(cls) }.is_some_and(|h| {
            (h.name_private.comparison_index, h.name_private.number) == saved_name
        })
    {
        return Some(cls);
    }
    let cls = o.engine.find_class("Engine.Font")?;
    // SAFETY: `cls` wurde gerade aus `find_class` aufgelöst.
    if let Some(h) = unsafe { o.engine.header(cls) }
        && let Ok(mut guard) = o.font_class.lock()
    {
        *guard = Some((cls, (h.name_private.comparison_index, h.name_private.number)));
    }
    Some(cls)
}

fn ensure_active_fonts(o: &Overlay, canvas: ObjectPtr) -> Option<FontChoice> {
    use std::sync::atomic::Ordering;

    let font_class = resolve_font_class(o)?;
    if let Ok(mut guard) = ACTIVE_FONTS.try_lock() {
        if let Some(choice) = *guard {
            let reg_ok = font_ptr_valid(&o.engine, choice.fonts[0], choice.font_names[0], font_class);
            let bold_ok =
                font_ptr_valid(&o.engine, choice.fonts[1], choice.font_names[1], font_class);
            if reg_ok && bold_ok {
                return Some(choice);
            }
            tracing::info!(
                reg_ok,
                bold_ok,
                "HUD-Font-Cache nach Levelwechsel/GC invalidiert — löse Schriften frisch auf"
            );
            *guard = None;
        }
        let now_ms = START_TIME
            .get_or_init(std::time::Instant::now)
            .elapsed()
            .as_millis() as u64;
        let last_ms = LAST_FONT_RESOLVE_MS.load(Ordering::Relaxed);
        if last_ms != 0 && now_ms.saturating_sub(last_ms) < 500 {
            return None;
        }
        LAST_FONT_RESOLVE_MS.store(now_ms.max(1), Ordering::Relaxed);
        let fresh = measure_fonts(o, canvas, font_class)?;
        *guard = Some(fresh);
        Some(fresh)
    } else {
        None
    }
}

/// Observador pós-`ReceiveDrawHUD` (game thread, canvas válido).
fn on_draw_hud(hud_actor: usize, params: usize) {
    let Some(o) = OVERLAY.get() else {
        return;
    };
    // `try_lock`: niemals die Game-Thread blockieren; bei kurzem Konflikt den letzten
    // Frame aus dem Thread-Cache zeichnen, damit kein einziger Frame ausfällt (kein Flackern!).
    let frame = LAST_FRAME.with(|cache| {
        if let Ok(guard) = FRAME.try_lock()
            && let Some(fresh) = guard.as_ref()
        {
            *cache.borrow_mut() = Some(Arc::clone(fresh));
        }
        cache.borrow().clone()
    });
    let Some(frame) = frame else {
        return;
    };
    let width = read_checked::<i32>(params + o.size_x).unwrap_or(0) as f32;
    let height = read_checked::<i32>(params + o.size_y).unwrap_or(0) as f32;
    let canvas = read_checked::<usize>(hud_actor + hud::offsets::CANVAS).unwrap_or(0);
    if width < 1.0 || height < 1.0 || canvas == 0 {
        return;
    }
    let Some(fonts) = ensure_active_fonts(o, canvas) else {
        return;
    };
    let t = Target {
        o,
        hud: hud_actor,
        canvas,
        width,
        height,
        fonts: &fonts,
    };
    for cmd in frame.commands.iter().take(MAX_COMMANDS) {
        if let Err(e) = draw(&t, cmd) {
            // Um erro aqui significa reflexão inesperada: parar de desenhar neste quadro.
            static WARNED: std::sync::Once = std::sync::Once::new();
            WARNED.call_once(|| tracing::warn!("HUD não desenhado: {e:#}"));
            return;
        }
    }
}

/// `UFont`-Feld-Offsets aus `Engine_classes.h`:
/// - `FontCacheType` (`+0x30`, `u8`: `1 = Runtime` echte TrueType-Composite-Font)
/// - `LegacyFontSize` (`+0x13c`, `i32`: Rastergröße für `UCanvas::K2_DrawText`; Slate/UMG
///   ignoriert dieses Feld, sodass das echte Spiel-UI völlig unberührt bleibt!)
const UFONT_CACHE_TYPE_OFFSET: usize = 0x30;
const UFONT_LEGACY_SIZE_OFFSET: usize = 0x13c;
const FONT_CACHE_RUNTIME: u8 = 1;

/// Löst lebende `UFont`-Kandidaten frisch aus der Engine auf, misst ihre Höhe und wählt
/// ausschließlich **scharfe** Fonts inkl. gespeicherter `(u32, u32)`-`FName`-Identität.
fn measure_fonts(o: &Overlay, canvas: ObjectPtr, font_class: ObjectPtr) -> Option<FontChoice> {
    let fname_of = |ptr: ObjectPtr| -> Option<(u32, u32)> {
        // SAFETY: `header` nutzt `read_checked`.
        let h = unsafe { o.engine.header(ptr) }?;
        Some((h.name_private.comparison_index, h.name_private.number))
    };

    let roboto_reg = o
        .engine
        .find_object(REGULAR_FONT)
        .or_else(|| o.engine.find_object(BOLD_FONT))
        .filter(|&p| {
            o.engine.is_live(p)
                // SAFETY: `p` ist live; `font_class` stammt aus `resolve_font_class`.
                && unsafe { o.engine.is_a(p, font_class) }
        });
    let roboto_bold = o
        .engine
        .find_object(BOLD_FONT)
        .filter(|&p| {
            o.engine.is_live(p)
                // SAFETY: `p` ist live; `font_class` stammt aus `resolve_font_class`.
                && unsafe { o.engine.is_a(p, font_class) }
        })
        .or(roboto_reg);

    let mut scored: Vec<(i32, ObjectPtr, String)> = Vec::new();
    for ptr in o.engine.instances_of(font_class) {
        // SAFETY: `ptr` stammt aus `instances_of` (geprüft ohne PendingKill/Unreachable).
        let Some(h) = (unsafe { o.engine.header(ptr) }) else {
            continue;
        };
        let Some(name) = o.engine.names.resolve_checked(h.name_private) else {
            continue;
        };
        if let Some(s) = font_preference(&name) {
            scored.push((s, ptr, name));
        }
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.cmp(&b.2)));

    let mut candidates: Vec<(ObjectPtr, String, bool)> = scored
        .into_iter()
        .take(8)
        .map(|(_, ptr, name)| {
            let latin1 = name.to_ascii_lowercase().contains("distancefield");
            (ptr, name, latin1)
        })
        .collect();
    if let Some(reg) = roboto_reg {
        candidates.push((reg, "Roboto".to_owned(), false));
    }
    if let Some(bold) = roboto_bold {
        candidates.push((bold, "RobotoDistanceField".to_owned(), true));
    }

    let mut measured: Vec<(ObjectPtr, (u32, u32), String, f32, bool)> = Vec::new();
    for (ptr, name, latin1) in &candidates {
        let Some(fn_id) = fname_of(*ptr) else {
            continue;
        };
        if !font_ptr_valid(&o.engine, *ptr, fn_id, font_class) {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if (lower == "ui_fnt_header" || lower == "ui_fnt_body")
            && read_checked::<u8>(*ptr + UFONT_CACHE_TYPE_OFFSET) == Some(FONT_CACHE_RUNTIME)
            && let Some(old_size) = read_checked::<i32>(*ptr + UFONT_LEGACY_SIZE_OFFSET)
            && (6..=24).contains(&old_size)
        {
            // SAFETY: Game-Thread; `ptr` ist eine lebende `UFont`-Instanz mit `Runtime`-Cache;
            // `LegacyFontSize` (`+0x13c`) wurde direkt aus `Engine_classes.h:6851` verifiziert.
            unsafe {
                ((*ptr + UFONT_LEGACY_SIZE_OFFSET) as *mut i32).write(36);
            }
            tracing::info!(
                font = %name,
                old_legacy_size = old_size,
                new_legacy_size = 36,
                "Hogwarts-Legacy-Spielschrift auf 36pt 4K-Schärfe angehoben"
            );
        }
        if let Ok(sz) = text_size(o, canvas, *ptr, "Hg", 1.0)
            && sz.x > 1.0
            && sz.y > 2.0
            && sz.y < 400.0
        {
            measured.push((*ptr, fn_id, name.clone(), sz.y, *latin1));
        }
    }
    tracing::info!(
        kandidaten = ?measured.iter().map(|(_, _, n, h, _)| format!("{n}={h:.1}px")).collect::<Vec<_>>(),
        "gemessene Spiel-Schriften"
    );

    let is_roboto = |n: &str| {
        n.eq_ignore_ascii_case("Roboto") || n.eq_ignore_ascii_case("RobotoDistanceField")
    };
    let sharp_game_header = measured.iter().find(|(_, _, n, h, _)| {
        !is_roboto(n) && (*h >= 24.0 || n.to_ascii_lowercase().contains("distancefield"))
    });
    let sharp_game_body = measured
        .iter()
        .find(|(_, _, n, h, _)| {
            !is_roboto(n)
                && n.to_ascii_lowercase().contains("body")
                && (*h >= 20.0 || n.to_ascii_lowercase().contains("distancefield"))
        })
        .or(sharp_game_header);

    let roboto_reg_hit = measured
        .iter()
        .find(|(_, _, n, _, _)| n.eq_ignore_ascii_case("Roboto"));
    let roboto_sdf_hit = measured
        .iter()
        .find(|(_, _, n, _, _)| n.eq_ignore_ascii_case("RobotoDistanceField"));

    let (bold_ptr, bold_fn, bold_h, bold_name, bold_latin1_only) = sharp_game_header
        .or(roboto_sdf_hit)
        .or(roboto_reg_hit)
        .map(|(p, f, n, h, l)| (*p, *f, *h, n.clone(), *l))
        .or_else(|| {
            let fb = roboto_bold?;
            Some((
                fb,
                fname_of(fb)?,
                FALLBACK_HEIGHT[1],
                "RobotoDistanceField".into(),
                true,
            ))
        })?;
    let (reg_ptr, reg_fn, reg_h, reg_name) = sharp_game_body
        .or(roboto_reg_hit)
        .or(roboto_sdf_hit)
        .map(|(p, f, n, h, _)| (*p, *f, *h, n.clone()))
        .or_else(|| {
            let fb = roboto_reg?;
            Some((fb, fname_of(fb)?, FALLBACK_HEIGHT[0], "Roboto".into()))
        })?;

    tracing::info!(
        regular = %reg_name,
        regular_px = reg_h,
        bold = %bold_name,
        bold_px = bold_h,
        "aktive HUD-Schriftart gewählt"
    );
    Some(FontChoice {
        fonts: [reg_ptr, bold_ptr],
        font_names: [reg_fn, bold_fn],
        line_height: [reg_h, bold_h],
        bold_latin1_only,
    })
}

fn draw(t: &Target<'_>, cmd: &DrawCmd) -> Result<()> {
    match cmd {
        DrawCmd::Rect { x, y, w, h, color } => {
            let (sx, sy) = to_screen(*x, *y, t.width, t.height);
            let (sw, sh) = to_screen(*w, *h, t.width, t.height);
            draw_rect(t, sx, sy, sw, sh, *color)
        }
        DrawCmd::Gradient {
            x,
            y,
            w,
            h,
            top,
            bottom,
        } => {
            let (sx, sy) = to_screen(*x, *y, t.width, t.height);
            let (sw, sh) = to_screen(*w, *h, t.width, t.height);
            // Ruhige, überlappende Streifen ohne Subpixel-Flackern bei 4K/240Hz
            let strips = (sh / 8.0).clamp(1.0, 8.0) as usize;
            let step = sh / strips as f32;
            for i in 0..strips {
                let c = top.lerp(*bottom, (i as f32 + 0.5) / strips as f32);
                draw_rect(t, sx, sy + step * i as f32, sw, step + 1.0, c)?;
            }
            Ok(())
        }
        DrawCmd::Text { x, y, text, style } => {
            let (sx, sy) = to_screen(*x, *y, t.width, t.height);
            draw_text(t, text, sx, sy, style)
        }
        DrawCmd::Spans { x, y, spans } => {
            let (mut sx, sy) = to_screen(*x, *y, t.width, t.height);
            for (text, style) in spans {
                let style = style.align(Align::Left);
                draw_text(t, text, sx, sy, &style)?;
                sx += measure(t, text, &style)?;
            }
            Ok(())
        }
        DrawCmd::WorldText {
            world,
            dy,
            text,
            style,
        } => {
            // Z = 0: atrás da câmera (UCanvas::Project).
            let Some((sx, sy)) = project(t, *world)? else {
                return Ok(());
            };
            let (_, sdy) = to_screen(0.0, *dy, t.width, t.height);
            draw_text(t, text, sx, sy + sdy, style)
        }
        DrawCmd::WorldBar {
            world,
            dy,
            w,
            h,
            fraction,
            fill,
            back,
        } => {
            let Some((cx, cy)) = project(t, *world)? else {
                return Ok(());
            };
            let (sw, sh) = to_screen(*w, *h, t.width, t.height);
            let (_, sdy) = to_screen(0.0, *dy, t.width, t.height);
            let (x, y) = (cx - sw / 2.0, cy + sdy);
            draw_rect(t, x - 1.0, y - 1.0, sw + 2.0, sh + 2.0, palette::OUTLINE)?;
            draw_rect(t, x, y, sw, sh, *back)?;
            if *fraction > 0.0 {
                draw_rect(t, x, y, sw * fraction.clamp(0.0, 1.0), sh, *fill)?;
            }
            Ok(())
        }
        DrawCmd::WorldPrompt {
            world,
            dy,
            key,
            text,
        } => {
            // Schwebender 3D-Callout direkt am NPC/Objekt (komplett ohne 2D-Kasten!) wie im Originalspiel.
            let (cx, cy) = match project(t, *world)? {
                Some((sx, sy)) => {
                    let (_, sdy) = to_screen(0.0, *dy, t.width, t.height);
                    (
                        sx.clamp(t.width * 0.12, t.width * 0.88),
                        (sy + sdy).clamp(t.height * 0.14, t.height * 0.86),
                    )
                }
                None => (t.width * 0.5, t.height * 0.78),
            };
            let key_style = TextStyle::outlined(15.0, palette::TEXT).align(Align::Center);
            let txt_style = TextStyle::outlined(19.0, palette::TEXT).align(Align::Left);
            let key_tw = measure(t, key, &key_style)?;
            let txt_tw = measure(t, text, &txt_style)?;
            let pad_x = (10.0 * t.width / 1920.0).max(6.0);
            let badge_h = (28.0 * t.height / 1080.0).max(20.0);
            let badge_w = (key_tw + pad_x * 2.0).max(badge_h);
            let gap = (10.0 * t.width / 1920.0).max(6.0);
            let total_w = badge_w + gap + txt_tw;
            let start_x = cx - total_w / 2.0;
            let top_y = cy - badge_h / 2.0;
            let border = (1.5 * t.height / 1080.0).max(1.0);
            // Nur die kompakte dunkle Tasten-Kapsel mit feinem Altmessing-Rand — KEINE Box um den Text!
            draw_rect(t, start_x, top_y, badge_w, badge_h, palette::KEY_BG_BOT)?;
            draw_rect(t, start_x, top_y, badge_w, border, palette::FRAME)?;
            draw_rect(
                t,
                start_x,
                top_y + badge_h - border,
                badge_w,
                border,
                palette::FRAME,
            )?;
            draw_rect(t, start_x, top_y, border, badge_h, palette::FRAME)?;
            draw_rect(
                t,
                start_x + badge_w - border,
                top_y,
                border,
                badge_h,
                palette::FRAME,
            )?;
            let key_px = screen_text_size(key_style.size, t.height);
            let txt_px = screen_text_size(txt_style.size, t.height);
            draw_text(
                t,
                key,
                start_x + badge_w / 2.0,
                top_y + (badge_h - key_px) / 2.0,
                &key_style,
            )?;
            draw_text(
                t,
                text,
                start_x + badge_w + gap,
                top_y + (badge_h - txt_px) / 2.0,
                &txt_style,
            )
        }
        DrawCmd::Prompt { y, key, text } => {
            // 1:1 Hogwarts-Legacy-„HOGSMEADE“-Look für `[F4] SPRECHEN MIT ...` / `[F6] ...`:
            // - KEIN grauer Hintergrund-Kasten
            // - Reinweißer `UI_FNT_Header`-Schriftzug mit feiner, scharfer schwarzer Kontur
            // - Taste `[F4]` links in warmem Blattgold/Weiß
            // - Direkt darunter die echte Blattgold-Schnörkel-Linie (`K2_DrawTexture`)!
            let (_, cy) = to_screen(0.0, *y, t.width, t.height);
            let cx = t.width * 0.5;
            let outline = Some(Rgba::new(0.0, 0.0, 0.0, 0.96));
            let key_style = TextStyle {
                size: 19.0,
                weight: Weight::Bold,
                color: palette::GOLD,
                outline,
                shadow: true,
                align: Align::Center,
            };
            let txt_style = TextStyle {
                size: 25.0,
                weight: Weight::Bold,
                color: Rgba::new(0.98, 0.97, 0.95, 1.0),
                outline,
                shadow: true,
                align: Align::Left,
            };
            let key_tw = measure(t, key, &key_style)?;
            let txt_tw = measure(t, text, &txt_style)?;
            let pad_x = (8.0 * t.width / 1920.0).max(5.0);
            let badge_h = (28.0 * t.height / 1080.0).max(20.0);
            let badge_w = (key_tw + pad_x * 2.0).max(badge_h);
            let gap = (12.0 * t.width / 1920.0).max(8.0);
            let inner_w = badge_w + gap + txt_tw;

            let start_x = cx - inner_w / 2.0;
            let txt_px = screen_text_size(txt_style.size, t.height);
            let key_px = screen_text_size(key_style.size, t.height);
            let text_y = cy - txt_px * 0.55;
            let badge_y = text_y + (txt_px - badge_h) * 0.5;

            // Dezenter, offener Altmessing-Rahmen nur um die Taste (ohne graue Box um den Text!).
            let border = (1.3 * t.height / 1080.0).max(1.0);
            draw_rect(
                t,
                start_x,
                badge_y,
                badge_w,
                badge_h,
                Rgba::new(0.02, 0.02, 0.025, 0.45),
            )?;
            draw_rect(t, start_x, badge_y, badge_w, border, palette::GOLD)?;
            draw_rect(
                t,
                start_x,
                badge_y + badge_h - border,
                badge_w,
                border,
                palette::GOLD,
            )?;
            draw_rect(t, start_x, badge_y, border, badge_h, palette::GOLD)?;
            draw_rect(
                t,
                start_x + badge_w - border,
                badge_y,
                border,
                badge_h,
                palette::GOLD,
            )?;

            draw_text(
                t,
                key,
                start_x + badge_w / 2.0,
                badge_y + (badge_h - key_px) / 2.0,
                &key_style,
            )?;
            draw_text(t, text, start_x + badge_w + gap, text_y, &txt_style)?;

            // Originale Hogwarts-Legacy-Blattgold-Schnörkel-Linie direkt unter dem Schriftzug!
            let line_x = start_x - (18.0 * t.width / 1920.0);
            let line_w = inner_w + (60.0 * t.width / 1920.0);
            let line_y = text_y + txt_px * 0.94;
            draw_ornament_line_screen(t, line_x, line_y, line_w, 1.0)
        }
        DrawCmd::OrnamentLine { x, y, w, alpha } => {
            let (sx, sy) = to_screen(*x, *y, t.width, t.height);
            let (sw, _) = to_screen(*w, 0.0, t.width, t.height);
            draw_ornament_line_screen(t, sx, sy, sw, *alpha)
        }
    }
}

/// Prüft, ob eine gecachte `UTexture2D` noch lebt und ihre FName-Identität behalten hat.
fn texture_valid(engine: &Engine, tex: CachedTexture) -> bool {
    if !engine.is_live(tex.ptr) {
        return false;
    }
    // SAFETY: `tex.ptr` ist live; `header` prüft die Speicherlesung.
    unsafe { engine.header(tex.ptr) }.is_some_and(|h| {
        (h.name_private.comparison_index, h.name_private.number) == tex.name
    })
}

/// Sucht eine `Texture2D` **außerhalb** der Game-Thread über `find_object` (0 Game-Thread-Last).
fn find_texture_bg(engine: &Engine, short: &str) -> Option<CachedTexture> {
    let full = format!("Texture2D {short}.{short}");
    let ptr = engine.find_object(&full)?;
    if !engine.is_live(ptr) {
        return None;
    }
    // SAFETY: `ptr` ist live.
    let h = unsafe { engine.header(ptr) }?;
    Some(CachedTexture {
        ptr,
        name: (h.name_private.comparison_index, h.name_private.number),
        aspect: 0.0, // wird einmalig auf der Game-Thread über Blueprint_GetSizeX/Y gemessen
    })
}

/// Misst das exakte Seitenverhältnis einer gefundenen Textur einmalig auf der Game-Thread.
fn ensure_aspect(o: &Overlay, tex: &mut CachedTexture) {
    if tex.aspect > 0.0 {
        return;
    }
    tex.aspect = 1.0;
    if let (Some(mut fx), Some(mut fy)) = (o.tex_size_x.clone(), o.tex_size_y.clone()) {
        // SAFETY: game thread; `tex.ptr` ist live.
        unsafe {
            o.engine.invoke(tex.ptr, &mut fx);
            o.engine.invoke(tex.ptr, &mut fy);
        }
        let w = fx.get::<i32>("ReturnValue").unwrap_or(0) as f32;
        let h_px = fy.get::<i32>("ReturnValue").unwrap_or(0) as f32;
        if w > 1.0 && h_px > 1.0 {
            tex.aspect = (w / h_px).clamp(0.25, 64.0);
        }
    }
}

/// Liefert die gecachten Hogwarts-Legacy-Blattgold-Ornamente in `< 1 µs` auf der Game-Thread.
/// Fehlt noch eine Textur, startet ein einzelner Hintergrund-Thread (max. alle 15 s) den Lookup,
/// sodass die Game-Thread **niemals** durch `find_object` blockiert wird!
fn resolve_ornaments(o: &Overlay) -> OrnamentTextures {
    let now_ms = START_TIME
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64;
    let Ok(mut guard) = ORNAMENTS.try_lock() else {
        return OrnamentTextures::default();
    };
    if guard.curl.is_some_and(|t| !texture_valid(&o.engine, t)) {
        guard.curl = None;
    }
    if guard.fade_line.is_some_and(|t| !texture_valid(&o.engine, t)) {
        guard.fade_line = None;
    }
    if guard.full_line.is_some_and(|t| !texture_valid(&o.engine, t)) {
        guard.full_line = None;
    }
    if let Some(ref mut tex) = guard.curl {
        ensure_aspect(o, tex);
    }
    if let Some(ref mut tex) = guard.fade_line {
        ensure_aspect(o, tex);
    }
    if let Some(ref mut tex) = guard.full_line {
        ensure_aspect(o, tex);
    }

    let ready = (guard.curl.is_some() && guard.fade_line.is_some()) || guard.full_line.is_some();
    if !ready
        && !guard.scanning
        && (guard.last_scan_ms == 0 || now_ms.saturating_sub(guard.last_scan_ms) >= 15_000)
    {
        guard.scanning = true;
        guard.last_scan_ms = now_ms.max(1);
        let engine = Arc::clone(&o.engine);
        let _ = std::thread::Builder::new()
            .name("arcantia-ornaments".into())
            .spawn(move || {
                const CURL_CANDIDATES: &[&str] =
                    &["UI_T_GoldLeaf_HeaderCurlEnd", "UI_T_GL_Div_H_EndOrnament"];
                const FADE_CANDIDATES: &[&str] = &[
                    "UI_T_GoldLeaf_H_fadeR_4k",
                    "UI_T_GoldLeaf_Div_fading",
                    "UI_T_GoldLeaf_DivBottom_fading",
                    "UI_T_GoldLeaf_H_fade",
                    "UI_T_Divider_H_Fade",
                ];
                const FULL_CANDIDATES: &[&str] = &[
                    "UI_T_NotificationGoldLeafWShadow_Bottom",
                    "UI_T_NotificationGoldLeafWShadow_Divider",
                    "UI_T_GoldLeaf_Flourish",
                    "UI_T_PopupOrnamentGL_HorizontalStroke",
                    "UI_T_MainDivider_Horz_4K",
                    "UI_T_Divider1_H_4K",
                    "UI_T_Divider2_H_4K",
                ];
                let mut picked = Vec::new();
                let mut curl = None;
                for &name in CURL_CANDIDATES {
                    if let Some(tex) = find_texture_bg(&engine, name) {
                        curl = Some(tex);
                        picked.push(format!("curl={name}"));
                        break;
                    }
                }
                let mut fade_line = None;
                for &name in FADE_CANDIDATES {
                    if let Some(tex) = find_texture_bg(&engine, name) {
                        fade_line = Some(tex);
                        picked.push(format!("fade={name}"));
                        break;
                    }
                }
                let mut full_line = None;
                for &name in FULL_CANDIDATES {
                    if let Some(tex) = find_texture_bg(&engine, name) {
                        full_line = Some(tex);
                        picked.push(format!("full={name}"));
                        break;
                    }
                }
                if !picked.is_empty() {
                    tracing::info!(
                        texturen = ?picked,
                        "Hogwarts-Legacy-Blattgold-Ornamente geladen"
                    );
                }
                if let Ok(mut g) = ORNAMENTS.lock() {
                    if curl.is_some() {
                        g.curl = curl;
                    }
                    if fade_line.is_some() {
                        g.fade_line = fade_line;
                    }
                    if full_line.is_some() {
                        g.full_line = full_line;
                    }
                    g.scanning = false;
                }
            });
    }
    *guard
}

fn draw_texture(
    t: &Target<'_>,
    tex: ObjectPtr,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    tint: Rgba,
) -> Result<()> {
    let Some(mut f) = t.o.draw_texture.clone() else {
        return Ok(());
    };
    if w <= 0.0 || h <= 0.0 || tint.a <= 0.0 {
        return Ok(());
    }
    f.set("RenderTexture", tex)?;
    f.set("ScreenPosition", vec2(x, y))?;
    f.set("ScreenSize", vec2(w, h))?;
    f.set("CoordinatePosition", vec2(0.0, 0.0))?;
    f.set("CoordinateSize", vec2(1.0, 1.0))?;
    f.set("RenderColor", color(tint))?;
    let _ = f.set::<u8>("BlendMode", BLEND_TRANSLUCENT);
    let _ = f.set::<f32>("Rotation", 0.0);
    let _ = f.set("PivotPoint", vec2(0.5, 0.5));
    // SAFETY: game thread; canvas gültig; `tex` geprüft live.
    unsafe { t.o.engine.invoke(t.canvas, &mut f) };
    Ok(())
}

/// Zeichnet die echte Hogwarts-Legacy-Blattgold-Ornament-Linie (Schnörkel links + nach rechts
/// weich auslaufende Gold-Linie, wie unter „HOGSMEADE“) oder ein dezentes Gold-Fallback.
fn draw_ornament_line_screen(
    t: &Target<'_>,
    x: f32,
    y: f32,
    w: f32,
    alpha: f32,
) -> Result<()> {
    let orn = resolve_ornaments(t.o);
    let tint = Rgba::new(1.0, 1.0, 1.0, alpha.clamp(0.0, 1.0));
    let scale = t.height / 1080.0;

    if let (Some(curl), Some(fade)) = (orn.curl, orn.fade_line) {
        let curl_h = (18.0 * scale).max(12.0);
        let curl_w = curl_h * curl.aspect;
        let line_h = (8.0 * scale).max(5.0);
        let line_x = x + curl_w * 0.72;
        let line_w = (w - curl_w * 0.72).max(40.0 * scale);
        draw_texture(t, curl.ptr, x, y - curl_h * 0.25, curl_w, curl_h, tint)?;
        draw_texture(
            t,
            fade.ptr,
            line_x,
            y + curl_h * 0.28,
            line_w,
            line_h,
            tint,
        )?;
        return Ok(());
    }
    if let Some(full) = orn.full_line {
        let line_h = (14.0 * scale).max(9.0);
        draw_texture(t, full.ptr, x, y, w, line_h, tint)?;
        return Ok(());
    }
    // Fallback: elegante, nach rechts auslaufende Altmessing-Linie mit kleinem Akzent links.
    let thick = (2.0 * scale).max(1.5);
    let accent = (6.0 * scale).max(4.0);
    let gold = palette::GOLD.with_alpha(0.9 * alpha);
    draw_rect(t, x, y - accent * 0.35, accent, accent, gold)?;
    const STEPS: usize = 6;
    let step_w = (w - accent) / STEPS as f32;
    for i in 0..STEPS {
        let frac = 1.0 - (i as f32 / STEPS as f32);
        draw_rect(
            t,
            x + accent + i as f32 * step_w,
            y,
            step_w + 1.0,
            thick,
            palette::GOLD.with_alpha(0.85 * frac * alpha),
        )?;
    }
    Ok(())
}

fn draw_rect(t: &Target<'_>, x: f32, y: f32, w: f32, h: f32, c: Rgba) -> Result<()> {
    if w <= 0.0 || h <= 0.0 || c.a <= 0.0 {
        return Ok(());
    }
    let mut f = t.o.draw_rect.clone();
    f.set("RectColor", color(c))?;
    f.set("ScreenX", x)?;
    f.set("ScreenY", y)?;
    f.set("ScreenW", w)?;
    f.set("ScreenH", h)?;
    // SAFETY: game thread (observador do ProcessEvent); `t.hud` é o AHUD que está desenhando.
    unsafe { t.o.engine.invoke(t.hud, &mut f) };
    Ok(())
}

fn font_index(style: &TextStyle) -> usize {
    match style.weight {
        Weight::Regular => 0,
        Weight::Bold => 1,
    }
}

/// Escala da fonte para chegar ao tamanho pedido na tela real.
fn scale_for(t: &Target<'_>, style: &TextStyle) -> f32 {
    screen_text_size(style.size, t.height) / t.fonts.line_height[font_index(style)]
}

/// Largura do texto na tela real.
fn measure(t: &Target<'_>, text: &str, style: &TextStyle) -> Result<f32> {
    let font = t.fonts.fonts[font_index(style)];
    let text = printable(t, text, style);
    Ok(text_size(t.o, t.canvas, font, &text, scale_for(t, style))?.x)
}

/// Texto como a fonte do estilo consegue desenhar.
fn printable<'t>(t: &Target<'_>, text: &'t str, style: &TextStyle) -> std::borrow::Cow<'t, str> {
    match style.weight {
        Weight::Regular => std::borrow::Cow::Borrowed(text),
        Weight::Bold if t.fonts.bold_latin1_only => bold_safe(text),
        Weight::Bold => std::borrow::Cow::Borrowed(text),
    }
}

fn text_size(
    o: &Overlay,
    canvas: ObjectPtr,
    font: ObjectPtr,
    text: &str,
    scale: f32,
) -> Result<FVector2D> {
    let s = UeString::new(text);
    let mut f = o.text_size.clone();
    f.set("RenderFont", font)?;
    f.set("RenderText", s.as_fstring())?;
    f.set("Scale", vec2(scale, scale))?;
    // SAFETY: game thread; canvas do HUD válido durante o ReceiveDrawHUD; `s` vive até o fim.
    unsafe { o.engine.invoke(canvas, &mut f) };
    f.get("ReturnValue")
}

fn draw_text(t: &Target<'_>, text: &str, x: f32, y: f32, style: &TextStyle) -> Result<()> {
    if text.is_empty() || style.color.a <= 0.0 {
        return Ok(());
    }
    let scale = scale_for(t, style);
    let x = match style.align {
        Align::Left | Align::Center => x,
        Align::Right => x - measure(t, text, style)?,
    };
    let px = screen_text_size(style.size, t.height);
    let fade = style.color.a;
    let s = UeString::new(&printable(t, text, style));
    let font_ptr = t.fonts.fonts[font_index(style)];
    let centre_x = style.align == Align::Center;

    // Bei hoher Auflösung (1440p/4K) liefert UE4s eingebautes `bOutlined` nur 1 px Kontur.
    // Mit 4 feinen Diagonal-Konturpässen entsteht exakt die geschlossene ~2-px-Untertitelkontur
    // aus Hogwarts Legacy (auf hellem Gras, Himmel und Stein kastenfrei lesbar).
    if let Some(outline) = style.outline
        && px >= 26.0
    {
        let r = (px / 24.0).round().clamp(1.0, 2.5);
        let oc = color(outline.with_alpha(outline.a * fade));
        for (dx, dy) in [(-r, -r), (r, -r), (-r, r), (r, r)] {
            let mut of = t.o.draw_text.clone();
            of.set("RenderFont", font_ptr)?;
            of.set("RenderText", s.as_fstring())?;
            of.set("ScreenPosition", vec2(x + dx, y + dy))?;
            of.set("Scale", vec2(scale, scale))?;
            of.set("RenderColor", oc)?;
            of.set("Kerning", 0.0f32)?;
            of.set_bool("bCentreX", centre_x)?;
            of.set_bool("bCentreY", false)?;
            of.set_bool("bOutlined", true)?;
            of.set("OutlineColor", oc)?;
            // SAFETY: game thread; canvas gültig; `s` lebt bis zum Ende von `draw_text`.
            unsafe { t.o.engine.invoke(t.canvas, &mut of) };
        }
    }

    let mut f = t.o.draw_text.clone();
    f.set("RenderFont", font_ptr)?;
    f.set("RenderText", s.as_fstring())?;
    f.set("ScreenPosition", vec2(x, y))?;
    f.set("Scale", vec2(scale, scale))?;
    f.set("RenderColor", color(style.color))?;
    f.set("Kerning", 0.0f32)?;
    if style.shadow {
        let offset = (px / 14.0).max(1.0);
        f.set(
            "ShadowColor",
            color(palette::SHADOW.with_alpha(palette::SHADOW.a * fade)),
        )?;
        f.set("ShadowOffset", vec2(offset, offset))?;
    }
    f.set_bool("bCentreX", centre_x)?;
    f.set_bool("bCentreY", false)?;
    if let Some(outline) = style.outline {
        f.set_bool("bOutlined", true)?;
        f.set("OutlineColor", color(outline.with_alpha(outline.a * fade)))?;
    }
    // SAFETY: game thread; canvas do HUD válido; `s` vive até o fim da chamada (o jogo copia).
    unsafe { t.o.engine.invoke(t.canvas, &mut f) };
    Ok(())
}

/// Ponto do mundo → tela, ou `None` se estiver atrás da câmera.
fn project(t: &Target<'_>, world: arcantia_protocol::Vec3) -> Result<Option<(f32, f32)>> {
    let mut f = t.o.project.clone();
    f.set(
        "Location",
        FVector {
            x: world.x,
            y: world.y,
            z: world.z,
        },
    )?;
    // SAFETY: game thread; o canvas do HUD é válido durante o ReceiveDrawHUD.
    unsafe { t.o.engine.invoke(t.hud, &mut f) };
    let v: FVector = f.get("ReturnValue")?;
    Ok((v.z > 0.0).then_some((v.x, v.y)))
}
