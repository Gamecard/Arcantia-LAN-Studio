//! Teclado para o HUD: subclasse do procedimento de janela (`WndProc`) da janela do
//! jogo (`UnrealWindow` deste processo).
//!
//! - Sempre: `WM_KEYDOWN` (sem repetição) vira [`InputEvent::KeyDown`] para os atalhos do HUD;
//!   a tecla continua indo para o jogo.
//! - Com a captura ligada (chat ou loja abertos): `WM_KEYDOWN`/`WM_CHAR` vão só para o HUD
//!   (o personagem não anda nem lança feitiços enquanto o jogador digita). `WM_KEYUP` sempre
//!   passa, para o jogo não achar que uma tecla ficou presa.
//!
//! Nada de hook global de teclado: só a janela do próprio jogo, dentro do próprio processo.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use anyhow::{Result, bail};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, DefWindowProcW, EnumWindows, GWLP_WNDPROC, GetClassNameW,
    GetWindowThreadProcessId, IsWindowVisible, SetWindowLongPtrW, WM_CHAR, WM_KEYDOWN,
    WM_SYSKEYDOWN, WNDPROC,
};
use windows_sys::core::BOOL;

use crate::hud::InputEvent;
use crate::hud::keys::Key;

/// Classe de janela das aplicações UE4 no Windows.
const UNREAL_WINDOW_CLASS: &str = "UnrealWindow";
/// Eventos guardados entre dois ticks do runtime.
const QUEUE_MAX: usize = 256;

static ORIGINAL: AtomicIsize = AtomicIsize::new(0);
static CAPTURE: AtomicBool = AtomicBool::new(false);
/// Fängt gezielt nur Ziffern 1–9 ab (z. B. beim Kaufen in einem nativen Hogwarts-Legacy-Shop-Popup),
/// damit Zauber auf 1–4 nicht ausgelöst werden, während OK / Esc / Enter normal ans Spiel gehen.
static CAPTURE_DIGITS: AtomicBool = AtomicBool::new(false);
static EVENTS: Mutex<Vec<InputEvent>> = Mutex::new(Vec::new());

/// `true` se a janela do jogo já foi subclassificada.
pub fn is_installed() -> bool {
    ORIGINAL.load(Ordering::Acquire) != 0
}

/// Janela visível do jogo (classe `UnrealWindow` deste processo), se já existir.
fn game_window() -> Option<HWND> {
    let mut found: HWND = core::ptr::null_mut();
    // SAFETY: `enum_proc` só escreve em `found` (passado como LPARAM) durante a chamada.
    unsafe { EnumWindows(Some(enum_proc), (&raw mut found) as LPARAM) };
    (!found.is_null()).then_some(found)
}

/// Thread dona da janela do jogo: no UE, é a game thread que cria a janela.
pub fn game_window_thread() -> Option<u32> {
    let window = game_window()?;
    // SAFETY: consulta sobre um HWND deste processo; o ponteiro de PID é opcional.
    let thread = unsafe { GetWindowThreadProcessId(window, core::ptr::null_mut()) };
    (thread != 0).then_some(thread)
}

/// Procura a janela do jogo e instala o `WndProc`. Pode falhar enquanto a janela não existe.
pub fn install() -> Result<()> {
    if is_installed() {
        return Ok(());
    }
    let Some(found) = game_window() else {
        bail!("janela do jogo ({UNREAL_WINDOW_CLASS}) não encontrada");
    };
    // SAFETY: janela deste processo; `wndproc` tem a assinatura de WNDPROC e repassa tudo ao
    // procedimento original.
    let previous =
        unsafe { SetWindowLongPtrW(found, GWLP_WNDPROC, wndproc as *const () as usize as isize) };
    if previous == 0 {
        bail!("SetWindowLongPtrW falhou");
    }
    ORIGINAL.store(previous, Ordering::Release);
    Ok(())
}

/// Liga/desliga a captura de texto.
pub fn set_capture(capture: bool) {
    CAPTURE.store(capture, Ordering::Release);
}

/// Schaltet das gezielte Abfangen der Zifferntasten 1–9 (für Shop-Käufe im nativen Popup) ein/aus.
pub fn set_digit_capture(capture: bool) {
    CAPTURE_DIGITS.store(capture, Ordering::Release);
}

/// Eventos desde a última chamada.
pub fn drain() -> Vec<InputEvent> {
    EVENTS
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default()
}

fn push(event: InputEvent) {
    if let Ok(mut q) = EVENTS.try_lock()
        && q.len() < QUEUE_MAX
    {
        q.push(event);
    }
}

unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    std::panic::catch_unwind(|| {
        let mut pid = 0u32;
        // SAFETY: chamadas de consulta sobre um HWND entregue pelo próprio EnumWindows;
        // `lparam` aponta para `found: HWND` válido na pilha de `game_window`.
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid != GetCurrentProcessId() || IsWindowVisible(hwnd) == 0 {
                return 1;
            }
            let mut buf = [0u16; 64];
            let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            let len = usize::try_from(n).unwrap_or(0).min(buf.len());
            let class = String::from_utf16_lossy(&buf[..len]);
            if class == UNREAL_WINDOW_CLASS && lparam != 0 {
                *(lparam as *mut HWND) = hwnd;
                return 0; // para a enumeração
            }
        }
        1
    })
    .unwrap_or(1)
}

/// Decide se a mensagem fica com o HUD (`true` = não repassar ao jogo).
fn handle(msg: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
    let capture = CAPTURE.load(Ordering::Acquire);
    let capture_digits = CAPTURE_DIGITS.load(Ordering::Acquire);
    match msg {
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let repeat = (lparam >> 30) & 1 != 0;
            let key = Key(u16::try_from(wparam & 0xFFFF).unwrap_or(0));
            let swallow = capture || (capture_digits && key.digit().is_some());
            // Backspace se repete (apagar segurando); o resto, só o primeiro toque.
            if !repeat || (capture && key == Key::BACKSPACE) {
                push(InputEvent::KeyDown(key));
            }
            swallow
        }
        WM_CHAR if capture => {
            if let Some(c) = u32::try_from(wparam)
                .ok()
                .and_then(char::from_u32)
                .filter(|c| !c.is_control())
            {
                push(InputEvent::Char(c));
            }
            true
        }
        _ => false,
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // Nenhum pânico pode voltar para o loop de mensagens do jogo.
    let swallow = std::panic::catch_unwind(|| handle(msg, wparam, lparam)).unwrap_or(false);
    if swallow {
        return 0;
    }
    let original = ORIGINAL.load(Ordering::Acquire);
    if original == 0 {
        // Mensagem chegou entre a troca do WndProc e a gravação do original (raro).
        // SAFETY: repasse padrão do Windows para a mesma janela.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: `original` é o WNDPROC anterior devolvido por SetWindowLongPtrW; o tipo é o de
    // WNDPROC (`Option<fn>` tem o mesmo layout de um ponteiro não nulo).
    unsafe {
        let previous: WNDPROC = core::mem::transmute::<isize, WNDPROC>(original);
        CallWindowProcW(previous, hwnd, msg, wparam, lparam)
    }
}
