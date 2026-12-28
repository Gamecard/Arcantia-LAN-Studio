use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use arcantia_protocol::accounts::LoginGrant;
use arcantia_protocol::handoff::{LaunchTicket, ModStatus, STATUS_FILE_NAME, TICKET_FILE_NAME};
use serde::Serialize;

use crate::config::mod_handoff_dir;
use crate::i18n;

#[derive(Debug, Clone, Serialize)]
pub struct ModStatusDto {
    pub active: bool,
    pub stage: String,
    pub step: u8,
    pub message: String,
    pub is_error: bool,
}

pub fn write_launch_ticket(
    address: &str,
    fingerprint: Option<String>,
    grant: &LoginGrant,
    lang: &str,
    host_npc_sync: bool,
    game_dir: &str,
) -> Result<PathBuf, String> {
    let dir = mod_handoff_dir(game_dir).ok_or_else(|| {
        i18n::tr(lang, "Konnte Arcantia-Datenordner nicht finden.", "Could not locate Arcantia data folder.").to_owned()
    })?;
    std::fs::create_dir_all(&dir).map_err(|e| {
        format!("{}: {e}", i18n::tr(lang, "Ordner konnte nicht erstellt werden", "Could not create folder"))
    })?;

    // Altes mod-status.json entfernen, damit wir nur frischen Fortschritt lesen
    let _ = std::fs::remove_file(dir.join(STATUS_FILE_NAME));

    let parsed = arcantia_protocol::ServerAddress::parse(address).map_err(|_| {
        i18n::tr(lang, "Ungültige Server-Adresse.", "Invalid server address.").to_owned()
    })?;

    let created_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let ticket = LaunchTicket {
        server_address: parsed.to_string(),
        cert_fingerprint: fingerprint,
        username: grant.username.clone(),
        session_token: grant.session_token.clone(),
        created_at,
    };

    let path = dir.join(TICKET_FILE_NAME);
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_string_pretty(&ticket).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, json).map_err(|e| {
        format!("{}: {e}", i18n::tr(lang, "Ticket konnte nicht geschrieben werden", "Could not write ticket"))
    })?;
    std::fs::rename(&tmp, &path).map_err(|e| {
        format!("{}: {e}", i18n::tr(lang, "Ticket konnte nicht gespeichert werden", "Could not save ticket"))
    })?;
    // Gewählte Sprache (z. B. de, en, fr, es, pt, it oder eigene Locale) und Host-NPC-Sync-Flag für arcantia_mod.dll mitschreiben
    let _ = std::fs::write(dir.join("lang.txt"), arcantia_protocol::normalize_lang(lang));
    let _ = std::fs::write(dir.join("host_npc_sync.txt"), if host_npc_sync { "1" } else { "0" });
    Ok(path)
}

pub fn read_mod_status(lang: &str, game_dir: &str) -> ModStatusDto {
    let Some(dir) = mod_handoff_dir(game_dir) else {
        return ModStatusDto {
            active: false,
            stage: "idle".into(),
            step: 0,
            message: String::new(),
            is_error: false,
        };
    };
    let path = dir.join(STATUS_FILE_NAME);
    let Ok(raw) = std::fs::read_to_string(path) else {
        return ModStatusDto {
            active: false,
            stage: "waiting".into(),
            step: 1,
            message: String::new(),
            is_error: false,
        };
    };
    let Ok(st) = serde_json::from_str::<ModStatus>(&raw) else {
        return ModStatusDto {
            active: false,
            stage: "waiting".into(),
            step: 1,
            message: String::new(),
            is_error: false,
        };
    };
    use arcantia_protocol::handoff::ModStage;
    let step = match st.stage {
        ModStage::Loaded | ModStage::Connecting | ModStage::WaitingEngine => 2,
        ModStage::Connected | ModStage::EnteringWorld => 3,
        ModStage::CreatingCharacter => 4,
        ModStage::Running => 5,
        ModStage::Finished | ModStage::Error => 0,
    };
    ModStatusDto {
        active: !matches!(st.stage, ModStage::Finished | ModStage::Error),
        stage: format!("{:?}", st.stage),
        step,
        message: i18n::translate_mod_message(st.stage, &st.message, lang),
        is_error: matches!(st.stage, ModStage::Error),
    }
}

/// Prüft auf Windows, ob Hogwarts Legacy gerade läuft (verhindert gesperrte `arcantia_mod.dll` beim Update).
#[cfg(windows)]
pub fn is_game_running() -> bool {
    win_find_real_game_pid().is_some()
}

/// Startet das Spiel (auf Linux über Steam; auf Windows inkl. nativem Injector).
pub fn start_game_with_mod(game_dir: &str, lang: &str) -> Result<String, String> {
    #[cfg(not(windows))]
    {
        let _ = game_dir;
        // Startet Hogwarts Legacy regulär über Steam; steam-wrapper.sh + arcantia-inject.exe
        // laden arcantia_mod.dll lautlos im selben Steam-Proton-Container.
        Command::new("steam")
            .arg("steam://rungameid/990080")
            .spawn()
            .or_else(|_| Command::new("xdg-open").arg("steam://rungameid/990080").spawn())
            .map_err(|e| {
                format!("{}: {e}", i18n::tr(lang, "Steam konnte nicht gestartet werden", "Could not start Steam"))
            })?;
        Ok(i18n::tr(
            lang,
            "Steam startet Hogwarts Legacy — Arcantia-Mod wird automatisch geladen.",
            "Steam is launching Hogwarts Legacy — Arcantia mod will load automatically.",
        )
        .into())
    }

    #[cfg(windows)]
    {
        let dll = find_mod_dll(lang)?;
        // Startet den schlanken Hintergrund-Injector (oder Steam + Injektion im Hintergrund-Thread)
        let game_dir_owned = game_dir.to_owned();
        std::thread::spawn(move || {
            let _ = win_launch_and_inject(&game_dir_owned, &dll);
        });
        Ok(i18n::tr(
            lang,
            "Hogwarts Legacy startet — Arcantia-Mod wird injiziert.",
            "Hogwarts Legacy is launching — injecting Arcantia mod.",
        )
        .into())
    }
}

#[cfg(windows)]
fn find_mod_dll(lang: &str) -> Result<PathBuf, String> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let p = dir.join("arcantia_mod.dll");
            if p.is_file() {
                return Ok(p);
            }
        }
    }
    Err(i18n::tr(
        lang,
        "arcantia_mod.dll wurde nicht neben dem Launcher gefunden!",
        "arcantia_mod.dll was not found next to the launcher!",
    )
    .into())
}

#[cfg(windows)]
fn win_launch_and_inject(game_dir: &str, dll: &std::path::Path) -> Result<(), String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::time::{Duration, Instant};

    // Wenn das Spiel noch nicht läuft, über Steam (oder bei Nicht-Steam-Installation direkt über HogwartsLegacy.exe) starten
    if win_find_real_game_pid().is_none() {
        let base = PathBuf::from(game_dir);
        let direct_exe = [
            base.join(r"Phoenix\Binaries\Win64\HogwartsLegacy.exe"),
            base.join("HogwartsLegacy.exe"),
        ]
        .into_iter()
        .find(|p| p.is_file());
        let is_steam_install = crate::config::steamapps_ancestor(&base)
            .is_some_and(|sa| sa.join("appmanifest_990080.acf").is_file());

        if let Some(exe) = direct_exe
            && !is_steam_install
        {
            if Command::new(&exe)
                .current_dir(exe.parent().unwrap_or(&base))
                .spawn()
                .is_err()
            {
                let _ = Command::new("cmd")
                    .args(["/C", "start", "", "steam://rungameid/990080"])
                    .spawn();
            }
        } else {
            let _ = Command::new("cmd")
                .args(["/C", "start", "", "steam://rungameid/990080"])
                .spawn();
        }
    }

    let deadline = Instant::now() + Duration::from_secs(300);
    let pid = loop {
        if let Some(p) = win_find_real_game_pid() {
            break p;
        }
        if Instant::now() > deadline {
            return Err("Timeout beim Warten auf HogwartsLegacy.exe".into());
        }
        std::thread::sleep(Duration::from_millis(300));
    };

    std::thread::sleep(Duration::from_secs(3));
    let wide: Vec<u16> = OsStr::new(dll).encode_wide().chain(Some(0)).collect();
    win_inject_dll(pid, &wide)
}

#[cfg(windows)]
fn win_find_real_game_pid() -> Option<u32> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };

    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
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

#[cfg(windows)]
fn win_inject_dll(pid: u32, dll_wide: &[u16]) -> Result<(), String> {
    use std::ffi::c_void;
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
            return Err("OpenProcess fehlgeschlagen".into());
        }
        let bytes = dll_wide.len() * 2;
        let remote = VirtualAllocEx(proc, std::ptr::null(), bytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
        if remote.is_null() {
            CloseHandle(proc);
            return Err("VirtualAllocEx fehlgeschlagen".into());
        }
        let mut written = 0usize;
        let ok = WriteProcessMemory(proc, remote, dll_wide.as_ptr().cast::<c_void>(), bytes, &mut written);
        if ok == 0 {
            VirtualFreeEx(proc, remote, 0, MEM_RELEASE);
            CloseHandle(proc);
            return Err("WriteProcessMemory fehlgeschlagen".into());
        }
        let k32 = GetModuleHandleA(c"kernel32.dll".as_ptr().cast());
        let load_lib = GetProcAddress(k32, c"LoadLibraryW".as_ptr().cast());
        let Some(func) = load_lib else {
            VirtualFreeEx(proc, remote, 0, MEM_RELEASE);
            CloseHandle(proc);
            return Err("LoadLibraryW nicht gefunden".into());
        };
        let thread = CreateRemoteThread(
            proc,
            std::ptr::null(),
            0,
            Some(std::mem::transmute(func)),
            remote,
            0,
            std::ptr::null_mut(),
        );
        if thread.is_null() {
            VirtualFreeEx(proc, remote, 0, MEM_RELEASE);
            CloseHandle(proc);
            return Err("CreateRemoteThread fehlgeschlagen".into());
        }
        WaitForSingleObject(thread, INFINITE);
        CloseHandle(thread);
        VirtualFreeEx(proc, remote, 0, MEM_RELEASE);
        CloseHandle(proc);
    }
    Ok(())
}
