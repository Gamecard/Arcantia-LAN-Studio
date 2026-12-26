#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::ffi::{OsStr, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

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

    // Nur injizieren, wenn der Arcantia-Launcher ein frisches session.json (< 180 s) geschrieben hat!
    // So funktioniert normales Singleplayer-Starten über Steam weiterhin völlig ungestört.
    let mut inject_handle = None;
    if should_inject() {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let dll = dir.join("arcantia_mod.dll");
                if dll.is_file() {
                    inject_handle = Some(std::thread::spawn(move || {
                        wait_and_inject(&dll);
                    }));
                } else {
                    log_line(&format!("arcantia_mod.dll nicht gefunden: {}", dll.display()));
                }
            }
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
    if let Ok(meta) = std::fs::metadata(&ticket) {
        if let Ok(modified) = meta.modified() {
            if modified
                .elapsed()
                .map(|d| d > Duration::from_secs(180))
                .unwrap_or(false)
            {
                return false;
            }
        }
    }
    true
}

fn wait_and_inject(dll: &Path) {
    log_line(&format!("Warte auf Phoenix\\Binaries\\Win64\\HogwartsLegacy.exe (DLL: {})", dll.display()));
    let deadline = Instant::now() + Duration::from_secs(180);
    let pid = loop {
        if let Some(p) = find_real_game_pid() {
            break p;
        }
        if Instant::now() > deadline {
            log_line("Timeout: HogwartsLegacy.exe (Win64) nicht innerhalb von 180 s gefunden.");
            return;
        }
        std::thread::sleep(Duration::from_millis(250));
    };

    // Kurz warten bis kernel32/dxgi geladen sind
    std::thread::sleep(Duration::from_secs(3));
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
        if snap == INVALID_HANDLE_VALUE {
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
                    let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID);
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
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Diagnostics::Debug::WriteProcessMemory;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAllocEx, VirtualFreeEx,
    };
    use windows_sys::Win32::System::Threading::{
        CreateRemoteThread, INFINITE, OpenProcess, PROCESS_CREATE_THREAD,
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
        let remote = VirtualAllocEx(proc, ptr::null(), bytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
        if remote.is_null() {
            CloseHandle(proc);
            return Err("VirtualAllocEx fehlgeschlagen");
        }
        let mut written = 0usize;
        if WriteProcessMemory(proc, remote, dll_wide.as_ptr().cast::<c_void>(), bytes, &mut written) == 0 {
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
        let thread = CreateRemoteThread(
            proc,
            ptr::null(),
            0,
            Some(std::mem::transmute(func)),
            remote,
            0,
            ptr::null_mut(),
        );
        if thread.is_null() {
            VirtualFreeEx(proc, remote, 0, MEM_RELEASE);
            CloseHandle(proc);
            return Err("CreateRemoteThread fehlgeschlagen");
        }
        WaitForSingleObject(thread, INFINITE);
        CloseHandle(thread);
        VirtualFreeEx(proc, remote, 0, MEM_RELEASE);
        CloseHandle(proc);
    }
    Ok(())
}
