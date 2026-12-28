use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter};

use crate::config::server_bin_in;
use crate::i18n;

const LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/Gamecard/Arcantia-LAN-Studio/releases/latest";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Serialize)]
pub struct UpdateInfoDto {
    pub current_version: String,
    pub latest_version: String,
    pub tag: String,
    pub has_update: bool,
    pub release_name: String,
    pub notes: String,
    pub published_at: String,
    pub html_url: String,
    pub assets_summary: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateProgressDto {
    pub stage: String,
    pub file: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub percent: u8,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateInstallResultDto {
    pub tag: String,
    pub updated_files: Vec<String>,
    pub restarting: bool,
    pub message: String,
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    published_at: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

#[derive(Debug, Deserialize, Clone)]
pub(crate) struct GithubAsset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub digest: Option<String>,
}

/// Parst eine SemVer-Zeichenkette (`"v1.5.2"`, `"1.5.2-beta.1"`) in `(major, minor, patch)`.
pub fn parse_semver(raw: &str) -> Option<(u32, u32, u32)> {
    let clean = raw.trim().trim_start_matches(['v', 'V']);
    let core = clean.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

/// Erlaubt Downloads ausschließlich über HTTPS von offiziellen GitHub-Domains.
pub fn is_allowed_download_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split('/').next().unwrap_or("");
    matches!(
        host,
        "github.com"
            | "api.github.com"
            | "objects.githubusercontent.com"
            | "release-assets.githubusercontent.com"
            | "github-releases.githubusercontent.com"
    )
}

fn verify_asset_magic(asset_name: &str, head: &[u8]) -> Result<(), &'static str> {
    let lower = asset_name.to_ascii_lowercase();
    if lower.ends_with(".zip") {
        if head.starts_with(b"PK\x03\x04") {
            Ok(())
        } else {
            Err("Ungültige ZIP-Signatur (Magic-Bytes PK\\x03\\x04 fehlen)")
        }
    } else if lower.ends_with(".exe") || lower.ends_with(".dll") {
        if head.starts_with(b"MZ") {
            Ok(())
        } else {
            Err("Ungültige PE-Signatur (Magic-Bytes MZ fehlen)")
        }
    } else if head.starts_with(b"\x7fELF") {
        Ok(())
    } else {
        Err("Ungültige ELF-Signatur (Magic-Bytes \\x7fELF fehlen)")
    }
}

fn verify_sha256_digest(digest_opt: Option<&str>, actual_hex: &str) -> Result<(), String> {
    let Some(raw_digest) = digest_opt else {
        return Ok(());
    };
    let trimmed = raw_digest.trim();
    if let Some(expected_hex) = trimmed.strip_prefix("sha256:") {
        let expected = expected_hex.trim();
        if expected.len() != 64 || !actual_hex.eq_ignore_ascii_case(expected) {
            return Err(format!(
                "erwartet {expected}, berechnet {actual_hex}"
            ));
        }
    }
    Ok(())
}

fn http_client(timeout_secs: u64) -> Result<reqwest::Client, String> {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let redirect_policy = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 10 {
            return attempt.error("Zu viele HTTP-Weiterleitungen");
        }
        if !is_allowed_download_url(attempt.url().as_str()) {
            return attempt.error("Unsicheres Redirect-Ziel außerhalb offizieller GitHub-Domains abgelehnt");
        }
        attempt.follow()
    });
    reqwest::Client::builder()
        .user_agent(format!("Arcantia-Launcher/{CURRENT_VERSION}"))
        .redirect(redirect_policy)
        .timeout(Duration::from_secs(timeout_secs))
        .connect_timeout(Duration::from_secs(12))
        .build()
        .map_err(|e| format!("HTTP-Client-Fehler: {e}"))
}

async fn fetch_latest_release(lang: &str) -> Result<GithubRelease, String> {
    let client = http_client(20)?;
    let resp = client
        .get(LATEST_RELEASE_URL)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| {
            format!(
                "{}: {e}",
                i18n::tr(
                    lang,
                    "GitHub konnte nicht erreicht werden",
                    "Could not reach GitHub"
                )
            )
        })?;
    if !resp.status().is_success() {
        let code = resp.status().as_u16();
        return Err(format!(
            "{} (HTTP {code})",
            i18n::tr(
                lang,
                "GitHub Release-Abfrage fehlgeschlagen",
                "GitHub release check failed"
            )
        ));
    }
    resp.json::<GithubRelease>()
        .await
        .map_err(|e| format!("GitHub JSON-Fehler: {e}"))
}

fn summarize_assets(release: &GithubRelease, has_server: bool) -> Vec<String> {
    let mut list = Vec::new();
    #[cfg(windows)]
    {
        let _ = has_server;
        if release
            .assets
            .iter()
            .any(|a| a.name == "Arcantia-Client-Windows.zip")
        {
            list.push("Arcantia-Launcher.exe".to_owned());
            list.push("arcantia_mod.dll".to_owned());
            list.push("WebView2Loader.dll".to_owned());
        } else if release.assets.iter().any(|a| a.name == "arcantia_mod.dll") {
            list.push("arcantia_mod.dll".to_owned());
        }
    }
    #[cfg(not(windows))]
    {
        if release.assets.iter().any(|a| a.name == "Arcantia-Launcher") {
            list.push("Arcantia-Launcher".to_owned());
        }
        if release.assets.iter().any(|a| a.name == "arcantia_mod.dll") {
            list.push("arcantia_mod.dll".to_owned());
        }
        if has_server && release.assets.iter().any(|a| a.name == "arcantia-server") {
            list.push("arcantia-server".to_owned());
        }
    }
    list
}

fn clean_notes(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= 1400 {
        return trimmed.to_owned();
    }
    let truncated: String = trimmed.chars().take(1400).collect();
    format!("{truncated}…")
}

pub async fn check_for_updates(server_dir: &str, lang: &str) -> Result<UpdateInfoDto, String> {
    let release = fetch_latest_release(lang).await?;
    let latest_clean = release
        .tag_name
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_owned();
    let has_server = server_bin_in(server_dir).is_file();
    let has_update = is_newer_version(CURRENT_VERSION, &release.tag_name);
    let assets_summary = summarize_assets(&release, has_server);
    let release_name = if release.name.trim().is_empty() {
        release.tag_name.clone()
    } else {
        release.name.trim().to_owned()
    };

    Ok(UpdateInfoDto {
        current_version: CURRENT_VERSION.to_owned(),
        latest_version: latest_clean,
        tag: release.tag_name,
        has_update,
        release_name,
        notes: clean_notes(&release.body),
        published_at: release.published_at,
        html_url: release.html_url,
        assets_summary,
    })
}

fn emit_progress(
    app: &AppHandle,
    stage: &str,
    file: &str,
    downloaded: u64,
    total: u64,
    message: String,
) {
    let percent = downloaded
        .saturating_mul(100)
        .checked_div(total)
        .map_or(0, |p| p.min(100) as u8);
    let _ = app.emit(
        "update-progress",
        UpdateProgressDto {
            stage: stage.to_owned(),
            file: file.to_owned(),
            downloaded_bytes: downloaded,
            total_bytes: total,
            percent,
            message,
        },
    );
}

async fn download_asset_inner(
    client: &reqwest::Client,
    app: &AppHandle,
    asset: &GithubAsset,
    dest: &Path,
    lang: &str,
) -> Result<(), String> {
    let mut resp = client
        .get(&asset.browser_download_url)
        .header("Accept", "application/octet-stream")
        .send()
        .await
        .map_err(|e| format!("Download-Fehler ({}): {e}", asset.name))?;

    if !is_allowed_download_url(resp.url().as_str()) {
        return Err(format!(
            "{}: {}",
            i18n::tr(
                lang,
                "Unsicheres Download-Ziel abgelehnt",
                "Blocked untrusted download target"
            ),
            resp.url()
        ));
    }

    if !resp.status().is_success() {
        return Err(format!(
            "Download fehlgeschlagen für {} (HTTP {})",
            asset.name,
            resp.status().as_u16()
        ));
    }

    let content_length = resp.content_length();
    let total = content_length.unwrap_or(asset.size);
    let mut file = tokio::fs::File::create(dest)
        .await
        .map_err(|e| format!("Datei konnte nicht erstellt werden ({}): {e}", dest.display()))?;

    use tokio::io::AsyncWriteExt;
    let mut hasher = Sha256::new();
    let mut magic_head: Vec<u8> = Vec::with_capacity(4);
    let mut downloaded: u64 = 0;
    let mut last_emit = Instant::now();

    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("Download abgebrochen ({}): {e}", asset.name))?
    {
        file.write_all(&chunk)
            .await
            .map_err(|e| format!("Schreibfehler ({}): {e}", dest.display()))?;
        hasher.update(&chunk);
        if magic_head.len() < 4 {
            let take = (4 - magic_head.len()).min(chunk.len());
            magic_head.extend_from_slice(&chunk[..take]);
        }
        downloaded = downloaded.saturating_add(chunk.len() as u64);

        if last_emit.elapsed() >= Duration::from_millis(120) {
            let mb_done = downloaded as f64 / (1024.0 * 1024.0);
            let mb_tot = total as f64 / (1024.0 * 1024.0);
            let msg = if total > 0 {
                format!(
                    "{} {} ({mb_done:.1} / {mb_tot:.1} MB)",
                    i18n::tr(lang, "Lade", "Downloading"),
                    asset.name
                )
            } else {
                format!(
                    "{} {} ({mb_done:.1} MB)",
                    i18n::tr(lang, "Lade", "Downloading"),
                    asset.name
                )
            };
            emit_progress(app, "downloading", &asset.name, downloaded, total, msg);
            last_emit = Instant::now();
        }
    }
    file.flush()
        .await
        .map_err(|e| format!("Flush-Fehler ({}): {e}", dest.display()))?;
    drop(file);

    if downloaded == 0 {
        return Err(format!("Leere Datei heruntergeladen: {}", asset.name));
    }
    if asset.size > 0 && downloaded != asset.size {
        return Err(format!(
            "{} ({}): {} / {} Bytes",
            i18n::tr(
                lang,
                "Unvollständiger Download",
                "Incomplete download size mismatch"
            ),
            asset.name,
            downloaded,
            asset.size
        ));
    }
    if let Some(cl) = content_length
        && cl > 0
        && downloaded != cl
    {
        return Err(format!(
            "{} ({}): {} / {} Bytes (Content-Length)",
            i18n::tr(
                lang,
                "Unvollständiger Download",
                "Incomplete download size mismatch"
            ),
            asset.name,
            downloaded,
            cl
        ));
    }

    let actual_sha256 = hex::encode(hasher.finalize());
    verify_sha256_digest(asset.digest.as_deref(), &actual_sha256).map_err(|detail| {
        format!(
            "{} ({}): {detail}",
            i18n::tr(
                lang,
                "SHA-256-Integritätsprüfung fehlgeschlagen",
                "SHA-256 integrity check failed"
            ),
            asset.name
        )
    })?;

    verify_asset_magic(&asset.name, &magic_head).map_err(|why| {
        format!(
            "{} ({}): {why}",
            i18n::tr(
                lang,
                "Heruntergeladene Datei ist beschädigt oder ungültig",
                "Downloaded file is corrupted or has invalid format"
            ),
            asset.name
        )
    })?;

    emit_progress(
        app,
        "downloading",
        &asset.name,
        downloaded,
        total.max(downloaded),
        format!(
            "{} {}",
            i18n::tr(lang, "Verifiziert:", "Verified:"),
            asset.name
        ),
    );
    Ok(())
}

async fn download_asset(
    client: &reqwest::Client,
    app: &AppHandle,
    asset: &GithubAsset,
    dest: &Path,
    lang: &str,
) -> Result<(), String> {
    if !is_allowed_download_url(&asset.browser_download_url) {
        return Err(format!(
            "{}: {}",
            i18n::tr(
                lang,
                "Unsichere Download-URL abgelehnt",
                "Blocked untrusted download URL"
            ),
            asset.browser_download_url
        ));
    }
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("Ordner-Fehler ({}): {e}", parent.display()))?;
    }

    emit_progress(
        app,
        "downloading",
        &asset.name,
        0,
        asset.size,
        format!(
            "{} {}…",
            i18n::tr(lang, "Lade herunter:", "Downloading:"),
            asset.name
        ),
    );

    let res = download_asset_inner(client, app, asset, dest, lang).await;
    if res.is_err() {
        let _ = tokio::fs::remove_file(dest).await;
    }
    res
}

fn update_done_message(lang: &str, launcher_updated: bool) -> String {
    if launcher_updated {
        i18n::tr(
            lang,
            "Update erfolgreich installiert — Launcher startet neu.",
            "Update installed successfully — restarting launcher.",
        )
        .to_owned()
    } else {
        i18n::tr(
            lang,
            "Update erfolgreich installiert.",
            "Update installed successfully.",
        )
        .to_owned()
    }
}

#[cfg(not(windows))]
fn find_linux_mod_dll_target(exe_path: &Path) -> PathBuf {
    if let Some(bin_dir) = exe_path.parent() {
        let parent_client = bin_dir
            .parent()
            .map(|p| p.join("client").join("arcantia_mod.dll"));
        if let Some(p) = parent_client
            && (p.is_file() || p.parent().is_some_and(Path::is_dir))
        {
            return p;
        }
        let sub_client = bin_dir.join("client").join("arcantia_mod.dll");
        if sub_client.is_file() || sub_client.parent().is_some_and(Path::is_dir) {
            return sub_client;
        }
        let sibling = bin_dir.join("arcantia_mod.dll");
        if sibling.is_file() {
            return sibling;
        }
        if let Some(base) = directories::BaseDirs::new() {
            let home_arc = base.home_dir().join("Arcantia/client/arcantia_mod.dll");
            if home_arc.is_file() || home_arc.parent().is_some_and(Path::is_dir) {
                return home_arc;
            }
        }
        return bin_dir.join("arcantia_mod.dll");
    }
    PathBuf::from("arcantia_mod.dll")
}

#[cfg(not(windows))]
fn atomic_install_file(tmp: &Path, dst: &Path, executable: bool) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    let mode = if executable { 0o755 } else { 0o644 };
    std::fs::set_permissions(tmp, std::fs::Permissions::from_mode(mode))
        .map_err(|e| format!("Berechtigungen fehlgeschlagen ({}): {e}", tmp.display()))?;
    std::fs::rename(tmp, dst).map_err(|e| {
        let _ = std::fs::remove_file(tmp);
        format!("Konnte {} nicht ersetzen: {e}", dst.display())
    })
}

#[cfg(not(windows))]
fn clean_current_exe() -> Result<PathBuf, String> {
    let raw = std::env::current_exe()
        .map_err(|e| format!("Eigener Programmpfad unbekannt: {e}"))?;
    let s = raw.to_string_lossy();
    if let Some(stripped) = s.strip_suffix(" (deleted)") {
        return Ok(PathBuf::from(stripped));
    }
    Ok(raw)
}

#[cfg(not(windows))]
pub async fn install_update(
    app: &AppHandle,
    server_dir: &str,
    lang: &str,
) -> Result<UpdateInstallResultDto, String> {
    let release = fetch_latest_release(lang).await?;
    if !is_newer_version(CURRENT_VERSION, &release.tag_name) {
        return Err(i18n::tr(
            lang,
            "Keine neuere Version verfügbar (Downgrade-Schutz aktiv).",
            "No newer version available (downgrade protection active).",
        )
        .to_owned());
    }

    let client = http_client(300)?;
    let exe_path = clean_current_exe()?;

    let mut updated_files = Vec::new();
    let mut launcher_updated = false;

    // 1. arcantia_mod.dll (nur ersetzen, wenn HogwartsLegacy.exe nicht gerade unter Proton läuft)
    if let Some(asset) = release.assets.iter().find(|a| a.name == "arcantia_mod.dll") {
        if crate::game::is_game_running() {
            return Err(i18n::tr(
                lang,
                "Bitte schließe zuerst Hogwarts Legacy, bevor das Update installiert wird.",
                "Please close Hogwarts Legacy first before installing the update.",
            )
            .to_owned());
        }
        let dst = find_linux_mod_dll_target(&exe_path);
        let tmp = dst.with_extension("dll.new");
        download_asset(&client, app, asset, &tmp, lang).await?;
        if crate::game::is_game_running() {
            let _ = std::fs::remove_file(&tmp);
            return Err(i18n::tr(
                lang,
                "Bitte schließe zuerst Hogwarts Legacy, bevor das Update installiert wird.",
                "Please close Hogwarts Legacy first before installing the update.",
            )
            .to_owned());
        }
        atomic_install_file(&tmp, &dst, false)?;
        updated_files.push("arcantia_mod.dll".to_owned());
    }

    // 2. arcantia-server (nur wenn dieser PC den LAN-Server hat; main.rs hat ihn per stop_and_wait gestoppt)
    let server_bin = server_bin_in(server_dir);
    if server_bin.is_file()
        && let Some(asset) = release.assets.iter().find(|a| a.name == "arcantia-server")
    {
        let tmp = server_bin.with_extension("new");
        download_asset(&client, app, asset, &tmp, lang).await?;
        atomic_install_file(&tmp, &server_bin, true)?;
        updated_files.push("arcantia-server".to_owned());
    }

    // 3. Arcantia-Launcher selbst (Linux erlaubt atomares rename bei laufendem Prozess!)
    if let Some(asset) = release
        .assets
        .iter()
        .find(|a| a.name == "Arcantia-Launcher")
    {
        let tmp = exe_path.with_extension("new");
        download_asset(&client, app, asset, &tmp, lang).await?;
        atomic_install_file(&tmp, &exe_path, true)?;
        updated_files.push("Arcantia-Launcher".to_owned());
        launcher_updated = true;
    }

    if updated_files.is_empty() {
        return Err(i18n::tr(
            lang,
            "Im GitHub-Release wurden keine passenden Linux-Dateien gefunden.",
            "No matching Linux release files were found on GitHub.",
        )
        .to_owned());
    }

    let message = update_done_message(lang, launcher_updated);
    emit_progress(
        app,
        if launcher_updated {
            "restarting"
        } else {
            "finished"
        },
        "",
        100,
        100,
        message.clone(),
    );

    if launcher_updated {
        let relaunch = exe_path;
        let handle = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(450));
            let _ = Command::new(&relaunch).spawn();
            handle.exit(0);
        });
    }

    Ok(UpdateInstallResultDto {
        tag: release.tag_name,
        updated_files,
        restarting: launcher_updated,
        message,
    })
}

#[cfg(windows)]
fn extract_zip_safe(zip_path: &Path, out_dir: &Path) -> Result<Vec<String>, String> {
    let file = std::fs::File::open(zip_path)
        .map_err(|e| format!("ZIP konnte nicht geöffnet werden: {e}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("Ungültiges ZIP-Archiv: {e}"))?;

    std::fs::create_dir_all(out_dir)
        .map_err(|e| format!("Entpack-Ordner fehlgeschlagen: {e}"))?;

    let mut extracted = Vec::new();
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("ZIP-Eintrag #{i} fehlerhaft: {e}"))?;
        if entry.is_dir() {
            continue;
        }
        let Some(enclosed) = entry.enclosed_name() else {
            continue;
        };
        // Nur direkte Dateien im Zielordner entpacken (kein Pfad-Traversal).
        let Some(fname) = enclosed.file_name() else {
            continue;
        };
        let fname_str = fname.to_string_lossy().into_owned();
        let target = out_dir.join(fname);
        let mut out = std::fs::File::create(&target)
            .map_err(|e| format!("Konnte {} nicht schreiben: {e}", target.display()))?;
        std::io::copy(&mut entry, &mut out)
            .map_err(|e| format!("Entpackfehler ({fname_str}): {e}"))?;
        extracted.push(fname_str);
    }
    Ok(extracted)
}

#[cfg(windows)]
fn old_backup_path(dst: &Path) -> PathBuf {
    let mut os = dst.as_os_str().to_os_string();
    os.push(".old");
    PathBuf::from(os)
}

#[cfg(windows)]
fn apply_extracted_windows_update(
    extracted_dir: &Path,
    extracted_files: &[String],
    exe_dir: &Path,
    current_exe_path: &Path,
    lang: &str,
) -> Result<(), String> {
    let mut renamed_backups: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut newly_written: Vec<PathBuf> = Vec::new();

    let rollback = |backups: &[(PathBuf, PathBuf)], written: &[PathBuf]| {
        for w in written {
            let _ = std::fs::remove_file(w);
        }
        for (orig_dst, old_dst) in backups.iter().rev() {
            let _ = std::fs::remove_file(orig_dst);
            let _ = std::fs::rename(old_dst, orig_dst);
        }
    };

    for fname in extracted_files {
        let src = extracted_dir.join(fname);
        let dst = if fname.eq_ignore_ascii_case("Arcantia-Launcher.exe") {
            current_exe_path.to_path_buf()
        } else {
            exe_dir.join(fname)
        };

        if dst.exists() {
            let dst_old = old_backup_path(&dst);
            let _ = std::fs::remove_file(&dst_old);
            if let Err(e) = std::fs::rename(&dst, &dst_old) {
                rollback(&renamed_backups, &newly_written);
                return Err(format!(
                    "{} ({}): {e}",
                    i18n::tr(
                        lang,
                        "Laufende Datei konnte nicht für das Update umbenannt werden",
                        "Could not rename existing file for update"
                    ),
                    dst.display()
                ));
            }
            renamed_backups.push((dst.clone(), dst_old));
        }

        // Versuche erst schnelles rename (selbes Laufwerk), sonst copy (z. B. %TEMP% auf C:\ -> Spiel/Launcher auf D:\).
        let placed = std::fs::rename(&src, &dst)
            .or_else(|_| std::fs::copy(&src, &dst).map(|_| ()));
        if let Err(e) = placed {
            let _ = std::fs::remove_file(&dst);
            rollback(&renamed_backups, &newly_written);
            return Err(format!(
                "{} ({}): {e}",
                i18n::tr(
                    lang,
                    "Update-Datei konnte nicht installiert werden (Änderungen wurden zurückgerollt)",
                    "Could not install update file (changes were rolled back)"
                ),
                dst.display()
            ));
        }
        newly_written.push(dst);
    }

    // Nicht gesperrte `.old`-Dateien sofort wegräumen; gesperrte (`.exe.old`, `WebView2Loader.dll.old`)
    // räumt die neue Instanz beim Start in `main()` automatisch auf.
    for (_, old_dst) in &renamed_backups {
        let _ = std::fs::remove_file(old_dst);
    }
    Ok(())
}

#[cfg(windows)]
pub async fn install_update(
    app: &AppHandle,
    _server_dir: &str,
    lang: &str,
) -> Result<UpdateInstallResultDto, String> {
    let release = fetch_latest_release(lang).await?;
    if !is_newer_version(CURRENT_VERSION, &release.tag_name) {
        return Err(i18n::tr(
            lang,
            "Keine neuere Version verfügbar (Downgrade-Schutz aktiv).",
            "No newer version available (downgrade protection active).",
        )
        .to_owned());
    }

    if crate::game::is_game_running() {
        return Err(i18n::tr(
            lang,
            "Bitte schließe zuerst Hogwarts Legacy, bevor das Update installiert wird.",
            "Please close Hogwarts Legacy first before installing the update.",
        )
        .to_owned());
    }

    let client = http_client(300)?;
    let exe_path = std::env::current_exe()
        .map_err(|e| format!("Eigener Programmpfad unbekannt: {e}"))?;
    let exe_dir = exe_path
        .parent()
        .ok_or_else(|| "Launcher-Ordner konnte nicht bestimmt werden.".to_owned())?
        .to_path_buf();

    let pid = std::process::id();
    let stage_root = std::env::temp_dir().join(format!("arcantia-update-{pid}"));
    let _ = std::fs::remove_dir_all(&stage_root);
    std::fs::create_dir_all(&stage_root)
        .map_err(|e| format!("Temp-Ordner konnte nicht erstellt werden: {e}"))?;

    if let Some(zip_asset) = release
        .assets
        .iter()
        .find(|a| a.name == "Arcantia-Client-Windows.zip")
    {
        let zip_path = stage_root.join("Arcantia-Client-Windows.zip");
        if let Err(e) = download_asset(&client, app, zip_asset, &zip_path, lang).await {
            let _ = std::fs::remove_dir_all(&stage_root);
            return Err(e);
        }

        emit_progress(
            app,
            "extracting",
            "Arcantia-Client-Windows.zip",
            100,
            100,
            i18n::tr(
                lang,
                "Entpacke Update-Paket…",
                "Extracting update package…",
            )
            .to_owned(),
        );

        let extracted_dir = stage_root.join("extracted");
        let extracted = match extract_zip_safe(&zip_path, &extracted_dir) {
            Ok(list) => list,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&stage_root);
                return Err(e);
            }
        };
        let launcher_updated = extracted
            .iter()
            .any(|f| f.eq_ignore_ascii_case("Arcantia-Launcher.exe"));
        if !launcher_updated {
            let _ = std::fs::remove_dir_all(&stage_root);
            return Err(i18n::tr(
                lang,
                "Update-ZIP enthält keine Arcantia-Launcher.exe.",
                "Update ZIP does not contain Arcantia-Launcher.exe.",
            )
            .to_owned());
        }

        if crate::game::is_game_running() {
            let _ = std::fs::remove_dir_all(&stage_root);
            return Err(i18n::tr(
                lang,
                "Bitte schließe zuerst Hogwarts Legacy, bevor das Update installiert wird.",
                "Please close Hogwarts Legacy first before installing the update.",
            )
            .to_owned());
        }

        if let Err(e) = apply_extracted_windows_update(
            &extracted_dir,
            &extracted,
            &exe_dir,
            &exe_path,
            lang,
        ) {
            let _ = std::fs::remove_dir_all(&stage_root);
            return Err(e);
        }
        let _ = std::fs::remove_dir_all(&stage_root);

        let message = update_done_message(lang, true);
        emit_progress(app, "restarting", "", 100, 100, message.clone());

        let relaunch = exe_path;
        let handle = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(350));
            let _ = Command::new(&relaunch).spawn();
            handle.exit(0);
        });

        return Ok(UpdateInstallResultDto {
            tag: release.tag_name,
            updated_files: extracted,
            restarting: true,
            message,
        });
    }

    // Fallback: nur arcantia_mod.dll aktualisieren, falls kein Windows-ZIP vorhanden ist.
    if let Some(dll_asset) = release.assets.iter().find(|a| a.name == "arcantia_mod.dll") {
        let tmp = exe_dir.join("arcantia_mod.dll.new");
        let dst = exe_dir.join("arcantia_mod.dll");
        if let Err(e) = download_asset(&client, app, dll_asset, &tmp, lang).await {
            let _ = std::fs::remove_dir_all(&stage_root);
            return Err(e);
        }
        let dst_old = old_backup_path(&dst);
        if dst.exists() {
            let _ = std::fs::remove_file(&dst_old);
            let _ = std::fs::rename(&dst, &dst_old);
        }
        if let Err(e) = std::fs::rename(&tmp, &dst) {
            let _ = std::fs::remove_file(&tmp);
            if dst_old.exists() {
                let _ = std::fs::rename(&dst_old, &dst);
            }
            let _ = std::fs::remove_dir_all(&stage_root);
            return Err(format!("arcantia_mod.dll konnte nicht ersetzt werden: {e}"));
        }
        let _ = std::fs::remove_file(&dst_old);
        let _ = std::fs::remove_dir_all(&stage_root);

        let message = update_done_message(lang, false);
        emit_progress(app, "finished", "", 100, 100, message.clone());
        return Ok(UpdateInstallResultDto {
            tag: release.tag_name,
            updated_files: vec!["arcantia_mod.dll".to_owned()],
            restarting: false,
            message,
        });
    }

    let _ = std::fs::remove_dir_all(&stage_root);
    Err(i18n::tr(
        lang,
        "Im GitHub-Release wurden keine Windows-Dateien gefunden.",
        "No Windows release files were found on GitHub.",
    )
    .to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_parsing_and_comparison() {
        assert_eq!(parse_semver("v1.3.1"), Some((1, 3, 1)));
        assert_eq!(parse_semver("1.5.2-rc1"), Some((1, 5, 2)));
        assert_eq!(parse_semver("V2.0"), Some((2, 0, 0)));
        assert_eq!(parse_semver("invalid"), None);

        assert!(is_newer_version("1.5.1", "v1.5.2"));
        assert!(is_newer_version("1.5.2", "v1.6.0"));
        assert!(is_newer_version("1.5.2", "v2.0.0"));
        assert!(!is_newer_version("1.5.2", "v1.5.2"));
        assert!(!is_newer_version("1.5.2", "v1.5.1"));
    }

    #[test]
    fn download_url_allowlist() {
        assert!(is_allowed_download_url(
            "https://github.com/Gamecard/Arcantia-LAN-Studio/releases/download/v1.5.2/Arcantia-Client-Windows.zip"
        ));
        assert!(is_allowed_download_url(
            "https://objects.githubusercontent.com/github-production-release-asset-123/test"
        ));
        assert!(!is_allowed_download_url("http://github.com/test"));
        assert!(!is_allowed_download_url(
            "https://evil.example.com/payload.exe"
        ));
    }

    #[test]
    fn magic_bytes_and_sha256_verification() {
        assert!(verify_asset_magic("Arcantia-Launcher", b"\x7fELF\x02\x01").is_ok());
        assert!(verify_asset_magic("arcantia-server", b"\x7fELF").is_ok());
        assert!(verify_asset_magic("Arcantia-Launcher", b"<html>").is_err());

        assert!(verify_asset_magic("arcantia_mod.dll", b"MZ\x90\x00").is_ok());
        assert!(verify_asset_magic("Arcantia-Launcher.exe", b"MZ\x90\x00").is_ok());
        assert!(verify_asset_magic("arcantia_mod.dll", b"\x7fELF").is_err());

        assert!(verify_asset_magic("Arcantia-Client-Windows.zip", b"PK\x03\x04").is_ok());
        assert!(verify_asset_magic("Arcantia-Client-Windows.zip", b"MZ\x90\x00").is_err());

        let mut h = Sha256::new();
        h.update(b"arcantia-v1.5.2");
        let hex_digest = hex::encode(h.finalize());
        assert!(verify_sha256_digest(Some(&format!("sha256:{hex_digest}")), &hex_digest).is_ok());
        assert!(
            verify_sha256_digest(
                Some(&format!("sha256:{}", hex_digest.to_ascii_uppercase())),
                &hex_digest
            )
            .is_ok()
        );
        assert!(verify_sha256_digest(None, &hex_digest).is_ok());
        assert!(
            verify_sha256_digest(
                Some("sha256:0000000000000000000000000000000000000000000000000000000000000000"),
                &hex_digest
            )
            .is_err()
        );
    }
}
