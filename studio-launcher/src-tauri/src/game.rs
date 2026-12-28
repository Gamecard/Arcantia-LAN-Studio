use std::path::{Path, PathBuf};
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

fn sync_custom_toml_locales(handoff_dir: &Path) {
    let dst_locales = handoff_dir.join("locales");
    for src_dir in crate::config::custom_locale_dirs() {
        if src_dir == dst_locales {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&src_dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() || path.extension().and_then(|e| e.to_str()) != Some("toml") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let code = arcantia_protocol::normalize_lang(stem);
            if std::fs::create_dir_all(&dst_locales).is_ok() {
                let target = dst_locales.join(format!("{code}.toml"));
                if std::fs::canonicalize(&path).ok() != std::fs::canonicalize(&target).ok() {
                    let _ = std::fs::copy(&path, &target);
                }
            }
        }
    }
}

pub fn write_launch_ticket(
    address: &str,
    fingerprint: Option<String>,
    grant: &LoginGrant,
    lang: &str,
    host_npc_sync: bool,
    game_dir: &str,
) -> Result<PathBuf, String> {
    #[cfg(not(windows))]
    let missing_dir_err = i18n::tr(
        lang,
        "Proton-Prefix für Hogwarts Legacy wurde noch nicht erstellt. Bitte starte das Spiel einmal kurz direkt in Steam, damit Proton das Prefix initialisiert.",
        "Proton prefix for Hogwarts Legacy has not been created yet. Please launch the game once briefly from Steam so Proton can initialize the prefix.",
    );
    #[cfg(windows)]
    let missing_dir_err = i18n::tr(
        lang,
        "Konnte Arcantia-Datenordner nicht finden.",
        "Could not locate Arcantia data folder.",
    );

    let dir = mod_handoff_dir(game_dir).ok_or_else(|| missing_dir_err.to_owned())?;

    // Auf Linux niemals ein leeres `pfx/drive_c` per `create_dir_all` anlegen, falls kein initialisiertes `pfx/system.reg` existiert!
    #[cfg(not(windows))]
    {
        let has_initialized_pfx = dir
            .ancestors()
            .find(|a| a.file_name().and_then(|n| n.to_str()) == Some("pfx"))
            .is_some_and(|pfx| pfx.join("system.reg").is_file());
        if !has_initialized_pfx {
            return Err(missing_dir_err.to_owned());
        }
    }

    std::fs::create_dir_all(&dir).map_err(|e| {
        format!(
            "{}: {e}",
            i18n::tr(
                lang,
                "Ordner konnte nicht erstellt werden",
                "Could not create folder"
            )
        )
    })?;

    // Altes mod-status.json entfernen, damit wir nur frischen Fortschritt lesen
    let _ = std::fs::remove_file(dir.join(STATUS_FILE_NAME));

    let parsed = arcantia_protocol::ServerAddress::parse(address).map_err(|_| {
        i18n::tr(
            lang,
            "Ungültige Server-Adresse.",
            "Invalid server address.",
        )
        .to_owned()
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
        format!(
            "{}: {e}",
            i18n::tr(
                lang,
                "Ticket konnte nicht geschrieben werden",
                "Could not write ticket"
            )
        )
    })?;
    std::fs::rename(&tmp, &path).map_err(|e| {
        format!(
            "{}: {e}",
            i18n::tr(
                lang,
                "Ticket konnte nicht gespeichert werden",
                "Could not save ticket"
            )
        )
    })?;
    // Gewählte Sprache (z. B. de, en, fr, es, pt, it oder eigene Locale) und Host-NPC-Sync-Flag für arcantia_mod.dll mitschreiben
    let _ = std::fs::write(
        dir.join("lang.txt"),
        arcantia_protocol::normalize_lang(lang),
    );
    let _ = std::fs::write(
        dir.join("host_npc_sync.txt"),
        if host_npc_sync { "1" } else { "0" },
    );
    // Optionale `<lang>.toml`-Dateien aus den Launcher-`locales/`-Suchpfaden in den Handoff-Ordner (inkl. Proton-Prefix) spiegeln
    sync_custom_toml_locales(&dir);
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

/// Prüft, ob Hogwarts Legacy gerade läuft (verhindert gesperrte/aktive `arcantia_mod.dll` beim Update).
pub fn is_game_running() -> bool {
    #[cfg(windows)]
    {
        win_find_real_game_pid().is_some()
    }
    #[cfg(not(windows))]
    {
        use std::process::Stdio;
        let mut cmd = Command::new("pgrep");
        if let Some(uid) = crate::server::current_uid_str() {
            cmd.args(["-u", &uid]);
        }
        cmd.args(["-f", "HogwartsLegacy[.]exe"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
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
            .or_else(|_| {
                Command::new("xdg-open")
                    .arg("steam://rungameid/990080")
                    .spawn()
            })
            .map_err(|e| {
                format!(
                    "{}: {e}",
                    i18n::tr(
                        lang,
                        "Steam konnte nicht gestartet werden",
                        "Could not start Steam"
                    )
                )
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
        let game_dir_owned = game_dir.to_owned();
        let lang_owned = lang.to_owned();
        std::thread::spawn(move || {
            if let Err(err) = win_launch_and_inject(&game_dir_owned, &dll, &lang_owned) {
                write_mod_error_status(&game_dir_owned, &err);
            }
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
fn write_mod_error_status(game_dir: &str, message: &str) {
    use arcantia_protocol::handoff::ModStage;

    let Some(dir) = mod_handoff_dir(game_dir) else {
        return;
    };
    let _ = std::fs::create_dir_all(&dir);
    let updated_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let status = ModStatus {
        stage: ModStage::Error,
        message: message.to_owned(),
        pid: std::process::id(),
        updated_at,
    };
    if let Ok(json) = serde_json::to_string_pretty(&status) {
        let path = dir.join(STATUS_FILE_NAME);
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

#[cfg(windows)]
fn find_mod_dll(lang: &str) -> Result<PathBuf, String> {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let p = dir.join("arcantia_mod.dll");
        if p.is_file() {
            return Ok(p);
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
fn win_open_protocol_uri(uri: &str) -> std::io::Result<std::process::Child> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    Command::new("explorer.exe").arg(uri).spawn().or_else(|_| {
        let mut cmd = Command::new("cmd.exe");
        cmd.raw_arg(format!("/C start \"\" \"{uri}\""))
            .creation_flags(CREATE_NO_WINDOW);
        cmd.spawn()
    })
}

#[cfg(windows)]
fn win_launch_and_inject(game_dir: &str, dll: &Path, lang: &str) -> Result<(), String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::time::{Duration, Instant};

    // Wenn das Spiel noch nicht läuft, passend über Epic, Steam oder direkt über HogwartsLegacy.exe starten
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

        if let Some(epic_uri) = crate::config::detect_epic_launch_uri_for_dir(&base) {
            if win_open_protocol_uri(&epic_uri).is_err()
                && let Some(ref exe) = direct_exe
            {
                Command::new(exe)
                    .current_dir(exe.parent().unwrap_or(&base))
                    .spawn()
                    .map_err(|e| {
                        format!(
                            "{}: {e}",
                            i18n::tr(
                                lang,
                                "Epic Games / HogwartsLegacy.exe konnte nicht gestartet werden",
                                "Could not launch Epic Games / HogwartsLegacy.exe"
                            )
                        )
                    })?;
            }
        } else if let Some(exe) = direct_exe
            && !is_steam_install
        {
            if Command::new(&exe)
                .current_dir(exe.parent().unwrap_or(&base))
                .spawn()
                .is_err()
            {
                win_open_protocol_uri("steam://rungameid/990080").map_err(|e| {
                    format!(
                        "{}: {e}",
                        i18n::tr(
                            lang,
                            "Hogwarts Legacy konnte nicht gestartet werden",
                            "Could not launch Hogwarts Legacy"
                        )
                    )
                })?;
            }
        } else {
            win_open_protocol_uri("steam://rungameid/990080").map_err(|e| {
                format!(
                    "{}: {e}",
                    i18n::tr(
                        lang,
                        "Steam konnte nicht gestartet werden",
                        "Could not start Steam"
                    )
                )
            })?;
        }
    }

    let deadline = Instant::now() + Duration::from_secs(300);
    let pid = loop {
        if let Some(p) = win_find_real_game_pid() {
            break p;
        }
        if Instant::now() > deadline {
            return Err(i18n::tr(
                lang,
                "Zeitüberschreitung beim Warten auf HogwartsLegacy.exe.",
                "Timed out waiting for HogwartsLegacy.exe.",
            )
            .into());
        }
        std::thread::sleep(Duration::from_millis(300));
    };

    if is_dll_loaded(pid, "arcantia_mod.dll") {
        return Ok(());
    }

    // Warte (bis max. 25 s), bis kernel32.dll, user32.dll und (dxgi.dll | d3d12.dll | d3d11.dll) geladen sind.
    let mod_deadline = Instant::now() + Duration::from_secs(25);
    loop {
        if !win_is_process_alive(pid) {
            return Err(i18n::tr(
                lang,
                "HogwartsLegacy.exe wurde vor der Mod-Injektion beendet.",
                "HogwartsLegacy.exe exited before mod injection.",
            )
            .into());
        }
        let probe = win_inspect_process_modules(pid, "arcantia_mod.dll");
        if probe.has_mod_dll {
            return Ok(());
        }
        if probe.has_kernel32 && probe.has_user32 && probe.has_graphics {
            break;
        }
        if Instant::now() >= mod_deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }

    if is_dll_loaded(pid, "arcantia_mod.dll") {
        return Ok(());
    }

    let wide: Vec<u16> = OsStr::new(dll).encode_wide().chain(Some(0)).collect();
    win_inject_dll(pid, &wide)
}

#[cfg(windows)]
#[derive(Default)]
struct WinModulesProbe {
    has_kernel32: bool,
    has_user32: bool,
    has_graphics: bool,
    has_mod_dll: bool,
}

#[cfg(windows)]
fn win_inspect_process_modules(pid: u32, mod_dll_name: &str) -> WinModulesProbe {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW,
        TH32CS_SNAPMODULE, TH32CS_SNAPMODULE32,
    };

    let mut probe = WinModulesProbe::default();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return probe;
        }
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

#[cfg(windows)]
pub fn is_dll_loaded(pid: u32, dll_name: &str) -> bool {
    win_inspect_process_modules(pid, dll_name).has_mod_dll
}

#[cfg(windows)]
fn win_is_process_alive(pid: u32) -> bool {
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

#[cfg(windows)]
fn win_find_real_game_pid() -> Option<u32> {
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
            return Err("OpenProcess fehlgeschlagen".into());
        }
        let bytes = dll_wide.len() * 2;
        let remote = VirtualAllocEx(
            proc,
            std::ptr::null(),
            bytes,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        );
        if remote.is_null() {
            CloseHandle(proc);
            return Err("VirtualAllocEx fehlgeschlagen".into());
        }
        let mut written = 0usize;
        let ok = WriteProcessMemory(
            proc,
            remote,
            dll_wide.as_ptr().cast::<c_void>(),
            bytes,
            &mut written,
        );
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
        #[allow(clippy::missing_transmute_annotations)]
        let start_routine: windows_sys::Win32::System::Threading::LPTHREAD_START_ROUTINE =
            Some(std::mem::transmute(func));
        let thread = CreateRemoteThread(
            proc,
            std::ptr::null(),
            0,
            start_routine,
            remote,
            0,
            std::ptr::null_mut(),
        );
        if thread.is_null() {
            VirtualFreeEx(proc, remote, 0, MEM_RELEASE);
            CloseHandle(proc);
            return Err("CreateRemoteThread fehlgeschlagen".into());
        }
        let wait_res = WaitForSingleObject(thread, 15_000);
        if wait_res == WAIT_TIMEOUT {
            // WICHTIG: Bei Timeout darf der Remote-Pfadpuffer NICHT freigegeben werden,
            // solange LoadLibraryW im Spielprozess noch darauf zugreifen könnte (verhindert Use-After-Free)!
            CloseHandle(thread);
            CloseHandle(proc);
            return Err(
                "Zeitüberschreitung bei LoadLibraryW im Spielprozess (WAIT_TIMEOUT)".into(),
            );
        }
        if wait_res != WAIT_OBJECT_0 {
            CloseHandle(thread);
            CloseHandle(proc);
            return Err(format!("WaitForSingleObject fehlgeschlagen (Code {wait_res})"));
        }
        let mut exit_code: u32 = 0;
        let got_exit = GetExitCodeThread(thread, &mut exit_code);
        CloseHandle(thread);
        VirtualFreeEx(proc, remote, 0, MEM_RELEASE);
        CloseHandle(proc);
        if got_exit == 0 || (exit_code == 0 && !is_dll_loaded(pid, "arcantia_mod.dll")) {
            return Err(
                "LoadLibraryW konnte arcantia_mod.dll im Spielprozess nicht laden (Rückgabewert 0)."
                    .into(),
            );
        }
    }
    Ok(())
}
