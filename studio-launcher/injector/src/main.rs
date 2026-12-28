#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::ffi::{OsStr, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const SESSION_TICKET_MAX_AGE: Duration = Duration::from_secs(600);
const MODULE_READY_TIMEOUT: Duration = Duration::from_secs(25);
const REMOTE_THREAD_TIMEOUT_MS: u32 = 15_000;

fn log_line(msg: &str) {
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        let dir = PathBuf::from(local_app_data)
            .join("arcantia")
            .join("data")
            .join("logs");
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("inject.log"))
        {
            use std::io::Write;
            let _ = writeln!(f, "{msg}");
        }
    }
}

fn main() {
    // Aufruf durch steam-wrapper.sh:
    //   arcantia-inject.exe <Pfad-zu-HogwartsLegacy.exe> [Spiel-Argumente...]
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let game_exe = args.get(1).map(PathBuf::from);
    let game_args = if args.len() > 2 { &args[2..] } else { &[] };

    let mut game_child = if let Some(ref exe) = game_exe {
        let mut cmd = Command::new(exe);
        cmd.args(game_args);
        if let Some(dir) = exe.parent() {
            cmd.current_dir(dir);
        }
        match cmd.spawn() {
            Ok(c) => Some(c),
            Err(e) => {
                log_line(&format!("Konnte Spiel nicht starten ({}): {e}", exe.display()));
                return;
            }
        }
    } else {
        None
    };

    // Nur injizieren, wenn der Arcantia-Launcher ein frisches session.json (< 600 s) geschrieben hat!
    // So funktioniert normales Singleplayer-Starten über Steam (inkl. Vulkan-Shader-Pre-Caching) ungestört.
    let mut inject_handle = None;
    if should_inject()
        && let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let dll = dir.join("arcantia_mod.dll");
        if dll.is_file() {
            inject_handle = Some(std::thread::spawn(move || {
                wait_and_inject(&dll);
            }));
        } else {
            log_line(&format!("arcantia_mod.dll nicht gefunden: {}", dll.display()));
        }
    }

    // Warten bis der Starter-Prozess beendet ist UND die Injektion abgeschlossen wurde
    if let Some(ref mut child) = game_child {
        let _ = child.wait();
    }
    if let Some(handle) = inject_handle {
        let _ = handle.join();
    }
}

fn should_inject() -> bool {
    let Ok(local_app_data) = std::env::var("LOCALAPPDATA") else {
        return false;
    };
    let ticket = PathBuf::from(&local_app_data)
        .join("arcantia")
        .join("data")
        .join("session.json");
    if !ticket.is_file() {
        return false;
    }
    if let Ok(meta) = std::fs::metadata(&ticket)
        && let Ok(modified) = meta.modified()
        && modified
            .elapsed()
            .is_ok_and(|d| d > SESSION_TICKET_MAX_AGE)
    {
        return false;
    }
    true
}

#[derive(Default)]
struct ProcessModulesProbe {
    snapshot_ok: bool,
    has_kernel32: bool,
    has_user32: bool,
    has_graphics: bool,
    has_mod_dll: bool,
}

fn inspect_process_modules(pid: u32, mod_dll_name: &str) -> ProcessModulesProbe {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW,
        TH32CS_SNAPMODULE, TH32CS_SNAPMODULE32,
    };

    let mut probe = ProcessModulesProbe::default();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return probe;
        }
        probe.snapshot_ok = true;
        let mut entry: MODULEENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<MODULEENTRY32W>() as u32;
        if Module32FirstW(snap, &mut entry) != 0 {
            loop {
                let len = entry
                    .szModule
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szModule.len());
                let name = String::from_utf16_lossy(&entry.szModule[..len]);
                if name.eq_ignore_ascii_case("kernel32.dll") {
                    probe.has_kernel32 = true;
                } else if name.eq_ignore_ascii_case("user32.dll") {
                    probe.has_user32 = true;
                } else if name.eq_ignore_ascii_case("dxgi.dll")
                    || name.eq_ignore_ascii_case("d3d12.dll")
                    || name.eq_ignore_ascii_case("d3d11.dll")
                {
                    probe.has_graphics = true;
                } else if name.eq_ignore_ascii_case(mod_dll_name) {
                    probe.has_mod_dll = true;
                }
                if Module32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
    probe
}

fn is_dll_loaded(pid: u32, dll_name: &str) -> bool {
    inspect_process_modules(pid, dll_name).has_mod_dll
}

fn is_process_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return false;
        }
        let mut code: u32 = 0;
        let ok = GetExitCodeProcess(h, &mut code);
        CloseHandle(h);
        ok != 0 && code == STILL_ACTIVE as u32
    }
}

fn wait_and_inject(dll: &Path) {
    log_line(&format!(
        "Warte auf Phoenix\\Binaries\\Win64\\HogwartsLegacy.exe (DLL: {})",
        dll.display()
    ));
    let deadline = Instant::now() + Duration::from_secs(300);
    let pid = loop {
        if let Some(p) = find_real_game_pid() {
            break p;
        }
        if Instant::now() > deadline {
            log_line("Timeout: HogwartsLegacy.exe (Win64) nicht innerhalb von 300 s gefunden.");
            return;
        }
        std::thread::sleep(Duration::from_millis(250));
    };

    if is_dll_loaded(pid, "arcantia_mod.dll") {
        log_line(&format!(
            "arcantia_mod.dll ist in PID {pid} bereits geladen — überspringe Doppel-Injektion."
        ));
        return;
    }

    // Warte (bis max. 25 s), bis kernel32.dll, user32.dll und (dxgi.dll | d3d12.dll | d3d11.dll) geladen sind.
    let mod_deadline = Instant::now() + MODULE_READY_TIMEOUT;
    loop {
        if !is_process_alive(pid) {
            log_line(&format!(
                "Zielprozess PID {pid} wurde vor Abschluss der Modul-Initialisierung beendet."
            ));
            return;
        }
        let probe = inspect_process_modules(pid, "arcantia_mod.dll");
        if probe.has_mod_dll {
            log_line(&format!(
                "arcantia_mod.dll wurde in PID {pid} bereits geladen — überspringe Injektion."
            ));
            return;
        }
        if probe.has_kernel32 && probe.has_user32 && probe.has_graphics {
            break;
        }
        if Instant::now() >= mod_deadline {
            log_line(&format!(
                "Hinweis: Grafik-/Basis-Module nach 25 s noch nicht vollständig sichtbar (snapshot={}, k32={}, u32={}, gfx={}) — starte Injektion.",
                probe.snapshot_ok, probe.has_kernel32, probe.has_user32, probe.has_graphics
            ));
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }

    if is_dll_loaded(pid, "arcantia_mod.dll") {
        log_line(&format!(
            "arcantia_mod.dll ist in PID {pid} bereits aktiv — keine Doppel-Injektion."
        ));
        return;
    }

    let wide: Vec<u16> = OsStr::new(dll).encode_wide().chain(Some(0)).collect();
    match inject_dll(pid, &wide) {
        Ok(()) => log_line(&format!("Injektion erfolgreich in PID {pid}.")),
        Err(e) => log_line(&format!("Injektion fehlgeschlagen in PID {pid}: {e}")),
    }
}

fn find_real_game_pid() -> Option<u32> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };

    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return None;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = None;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
                let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
                if name.eq_ignore_ascii_case("HogwartsLegacy.exe") {
                    let h =
                        OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID);
                    if !h.is_null() {
                        let mut buf = [0u16; 1024];
                        let mut blen = buf.len() as u32;
                        if QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut blen) != 0 {
                            let full = String::from_utf16_lossy(&buf[..blen as usize])
                                .replace('/', "\\")
                                .to_ascii_lowercase();
                            if full.ends_with(r"\phoenix\binaries\win64\hogwartslegacy.exe") {
                                found = Some(entry.th32ProcessID);
                            }
                        }
                        CloseHandle(h);
                        if found.is_some() {
                            break;
                        }
                    }
                }
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
        found
    }
}

fn inject_dll(pid: u32, dll_wide: &[u16]) -> Result<(), &'static str> {
    use std::ptr;
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Diagnostics::Debug::WriteProcessMemory;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAllocEx, VirtualFreeEx,
    };
    use windows_sys::Win32::System::Threading::{
        CreateRemoteThread, GetExitCodeThread, OpenProcess, PROCESS_CREATE_THREAD,
        PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE,
        WaitForSingleObject,
    };

    unsafe {
        let access = PROCESS_CREATE_THREAD
            | PROCESS_QUERY_INFORMATION
            | PROCESS_VM_OPERATION
            | PROCESS_VM_WRITE
            | PROCESS_VM_READ;
        let proc = OpenProcess(access, 0, pid);
        if proc.is_null() {
            return Err("OpenProcess fehlgeschlagen");
        }
        let bytes = dll_wide.len() * 2;
        let remote = VirtualAllocEx(
            proc,
            ptr::null(),
            bytes,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        );
        if remote.is_null() {
            CloseHandle(proc);
            return Err("VirtualAllocEx fehlgeschlagen");
        }
        let mut written = 0usize;
        if WriteProcessMemory(
            proc,
            remote,
            dll_wide.as_ptr().cast::<c_void>(),
            bytes,
            &mut written,
        ) == 0
        {
            VirtualFreeEx(proc, remote, 0, MEM_RELEASE);
            CloseHandle(proc);
            return Err("WriteProcessMemory fehlgeschlagen");
        }
        let k32 = GetModuleHandleA(c"kernel32.dll".as_ptr().cast());
        let Some(func) = GetProcAddress(k32, c"LoadLibraryW".as_ptr().cast()) else {
            VirtualFreeEx(proc, remote, 0, MEM_RELEASE);
            CloseHandle(proc);
            return Err("LoadLibraryW nicht gefunden");
        };
        #[allow(clippy::missing_transmute_annotations)]
        let start_routine: windows_sys::Win32::System::Threading::LPTHREAD_START_ROUTINE =
            Some(std::mem::transmute(func));
        let thread = CreateRemoteThread(
            proc,
            ptr::null(),
            0,
            start_routine,
            remote,
            0,
            ptr::null_mut(),
        );
        if thread.is_null() {
            VirtualFreeEx(proc, remote, 0, MEM_RELEASE);
            CloseHandle(proc);
            return Err("CreateRemoteThread fehlgeschlagen");
        }
        let wait_res = WaitForSingleObject(thread, REMOTE_THREAD_TIMEOUT_MS);
        if wait_res == WAIT_TIMEOUT {
            // WICHTIG: Bei Timeout darf `remote` NICHT freigegeben werden, da der Remote-Thread
            // im Zielprozess sonst in einen Use-After-Free läuft!
            CloseHandle(thread);
            CloseHandle(proc);
            return Err("LoadLibraryW Timeout im Zielprozess (WAIT_TIMEOUT)");
        }
        if wait_res != WAIT_OBJECT_0 {
            CloseHandle(thread);
            CloseHandle(proc);
            return Err("WaitForSingleObject fehlgeschlagen");
        }
        let mut exit_code: u32 = 0;
        let got_exit = GetExitCodeThread(thread, &mut exit_code);
        CloseHandle(thread);
        VirtualFreeEx(proc, remote, 0, MEM_RELEASE);
        CloseHandle(proc);
        if got_exit == 0 || (exit_code == 0 && !is_dll_loaded(pid, "arcantia_mod.dll")) {
            return Err("LoadLibraryW gab im Zielprozess 0 (NULL) zurück");
        }
    }
    Ok(())
}
