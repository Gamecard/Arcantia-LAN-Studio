use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
#[cfg(not(windows))]
use std::time::Instant;

use serde::Serialize;

use crate::i18n;

const MAX_LOGS: usize = 500;

#[derive(Clone, Debug, Serialize)]
pub struct ServerUiStatus {
    pub running: bool,
    pub ready: bool,
    pub fingerprint: Option<String>,
    pub address: String,
    pub logs: Vec<String>,
}

struct SharedState {
    ready: bool,
    fingerprint: Option<String>,
    logs: VecDeque<String>,
}

pub struct ManagedServer {
    child: Option<Child>,
    server_dir: Option<PathBuf>,
    shared: Arc<Mutex<SharedState>>,
}

impl ManagedServer {
    pub fn new(initial_server_dir: &str) -> Self {
        let dir = initial_server_dir.trim();
        Self {
            child: None,
            server_dir: if dir.is_empty() {
                None
            } else {
                Some(PathBuf::from(dir))
            },
            shared: Arc::new(Mutex::new(SharedState {
                ready: false,
                fingerprint: None,
                logs: VecDeque::with_capacity(MAX_LOGS),
            })),
        }
    }

    pub fn set_server_dir(&mut self, server_dir: &str) {
        let trimmed = server_dir.trim();
        if !trimmed.is_empty() {
            self.server_dir = Some(PathBuf::from(trimmed));
        }
    }

    pub fn poll_exit(&mut self) {
        if let Some(child) = self.child.as_mut()
            && let Ok(Some(st)) = child.try_wait()
        {
            self.child = None;
            if let Ok(mut s) = self.shared.lock() {
                s.ready = false;
                push(&mut s.logs, format!("__LAUNCHER_EXIT__{st}"));
            }
        }
    }

    pub fn is_running(&mut self) -> bool {
        self.poll_exit();
        #[cfg(windows)]
        {
            self.child.is_some()
        }
        #[cfg(not(windows))]
        {
            self.child.is_some() || pgrep_exact_user("arcantia-server")
        }
    }

    #[cfg(not(windows))]
    fn is_mysqld_running(&self) -> bool {
        if let Some(ref dir) = self.server_dir {
            let mysqld_path = dir.join("mysql/bin/mysqld");
            if proc_has_user_exe(&mysqld_path) {
                return true;
            }
            let escaped = escape_ere(&mysqld_path.to_string_lossy());
            pgrep_pattern_user(&escaped)
        } else {
            pgrep_pattern_user("mysql/bin/mysqld")
        }
    }

    pub fn snapshot(&mut self, lan_ip: &str, lang: &str) -> ServerUiStatus {
        let running = self.is_running();
        let external_ready = running && self.child.is_none() && is_local_server_listening();
        let s = self.shared.lock().unwrap();
        let logs = s
            .logs
            .iter()
            .filter_map(|line| i18n::translate_server_log_line(line, lang))
            .collect();
        ServerUiStatus {
            running,
            ready: running && (s.ready || external_ready),
            fingerprint: s.fingerprint.clone(),
            address: format!("{lan_ip}:{}", arcantia_protocol::DEFAULT_PORT),
            logs,
        }
    }

    pub fn start(&mut self, server_dir: &str, lang: &str) -> Result<(), String> {
        self.set_server_dir(server_dir);
        if self.is_running() {
            return Err(i18n::tr(
                lang,
                "Der LAN-Server läuft bereits.",
                "The LAN server is already running.",
            )
            .into());
        }
        let dir = Path::new(server_dir.trim());
        let bin = crate::config::server_bin_in(server_dir);
        if !bin.is_file() {
            return Err(format!(
                "{}: {}",
                i18n::tr(
                    lang,
                    "arcantia-server nicht gefunden",
                    "arcantia-server not found"
                ),
                bin.display()
            ));
        }

        // Auf Linux: eventuell verwaiste mysqld-Prozesse vom letzten harten Absturz bereinigen
        #[cfg(not(windows))]
        cleanup_orphan_mysqld(dir);

        let mut cmd = Command::new(&bin);
        cmd.args(["--config", "server.toml"])
            .current_dir(dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }

        let mut child = cmd.spawn().map_err(|e| {
            format!(
                "{}: {e}",
                i18n::tr(
                    lang,
                    "Server konnte nicht gestartet werden",
                    "Could not start server"
                )
            )
        })?;

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        {
            let mut s = self.shared.lock().unwrap();
            s.logs.clear();
            s.ready = false;
            push(&mut s.logs, "__LAUNCHER_START__".into());
        }

        if let Some(out) = stdout {
            spawn_reader(out, Arc::clone(&self.shared));
        }
        if let Some(err) = stderr {
            spawn_reader(err, Arc::clone(&self.shared));
        }

        self.child = Some(child);
        Ok(())
    }

    pub fn stop(&mut self) -> Result<(), String> {
        self.poll_exit();
        #[cfg(not(windows))]
        {
            if let Some(child) = self.child.as_ref() {
                let pid = child.id().to_string();
                let _ = Command::new("kill").args(["-TERM", &pid]).status();
            } else {
                pkill_exact_user("-TERM", "arcantia-server");
            }
        }
        #[cfg(windows)]
        {
            if let Some(mut child) = self.child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        if let Ok(mut s) = self.shared.lock() {
            s.ready = false;
            push(&mut s.logs, "__LAUNCHER_STOP__".into());
        }
        Ok(())
    }

    /// Stoppt den LAN-Server und wartet aktiv (bis `timeout`), bis sowohl `arcantia-server`
    /// als auch das zugehörige portable `mysqld` vollständig beendet sind.
    pub fn stop_and_wait(&mut self, timeout: Duration) {
        self.poll_exit();

        #[cfg(windows)]
        {
            let _ = timeout;
            let _ = self.stop();
        }

        #[cfg(not(windows))]
        {
            let srv_running = self.is_running();
            let sql_running = self.is_mysqld_running();
            if !srv_running && !sql_running {
                return;
            }
            if srv_running {
                let _ = self.stop();
            }

            let start = Instant::now();
            let deadline = start + timeout;
            let mut sent_mysqld_term = false;
            let mysqld_pattern = self
                .server_dir
                .as_ref()
                .map(|d| escape_ere(&d.join("mysql/bin/mysqld").to_string_lossy()))
                .unwrap_or_else(|| "mysql/bin/mysqld".to_owned());

            if !srv_running && sql_running {
                pkill_pattern_user("-TERM", &mysqld_pattern);
                sent_mysqld_term = true;
            }

            while Instant::now() < deadline {
                let srv_alive = self.is_running();
                let sql_alive = self.is_mysqld_running();
                if !srv_alive && !sql_alive {
                    return;
                }
                if !srv_alive && sql_alive && !sent_mysqld_term && start.elapsed() >= Duration::from_millis(1200) {
                    pkill_pattern_user("-TERM", &mysqld_pattern);
                    sent_mysqld_term = true;
                }
                thread::sleep(Duration::from_millis(100));
            }

            // Timeout erreicht: hängende Prozesse hart beenden, damit kein Binary gesperrt bleibt.
            if let Some(mut child) = self.child.take() {
                let _ = child.kill();
                let _ = child.wait();
            } else if self.is_running() {
                pkill_exact_user("-KILL", "arcantia-server");
            }
            if self.is_mysqld_running() {
                if !sent_mysqld_term {
                    pkill_pattern_user("-TERM", &mysqld_pattern);
                    thread::sleep(Duration::from_millis(400));
                }
                if self.is_mysqld_running() {
                    pkill_pattern_user("-KILL", &mysqld_pattern);
                    thread::sleep(Duration::from_millis(200));
                }
            }
        }
    }

    pub fn stop_on_exit(&mut self) {
        if self.child.is_some() {
            self.stop_and_wait(Duration::from_secs(5));
        }
    }
}

fn is_local_server_listening() -> bool {
    let addr: SocketAddr = ([127, 0, 0, 1], arcantia_protocol::DEFAULT_PORT).into();
    TcpStream::connect_timeout(&addr, Duration::from_millis(50)).is_ok()
}

#[cfg(not(windows))]
pub(crate) fn current_uid_str() -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    if let Ok(meta) = std::fs::metadata("/proc/self") {
        return Some(meta.uid().to_string());
    }
    let out = Command::new("id").arg("-u").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if s.is_empty() { None } else { Some(s) }
}

#[cfg(not(windows))]
pub(crate) fn escape_ere(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    for ch in raw.chars() {
        if matches!(
            ch,
            '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '^' | '$'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

#[cfg(not(windows))]
fn proc_has_user_exe(target_exe: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(self_meta) = std::fs::metadata("/proc/self") else {
        return false;
    };
    let uid = self_meta.uid();
    let target_canon = std::fs::canonicalize(target_exe).unwrap_or_else(|_| target_exe.to_path_buf());
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(s) = name.to_str() else {
            continue;
        };
        if !s.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let proc_dir = entry.path();
        let Ok(meta) = std::fs::metadata(&proc_dir) else {
            continue;
        };
        if meta.uid() != uid {
            continue;
        }
        if let Ok(exe) = std::fs::read_link(proc_dir.join("exe")) {
            let clean = exe
                .to_str()
                .and_then(|x| x.strip_suffix(" (deleted)"))
                .map(PathBuf::from)
                .unwrap_or(exe);
            if clean == target_canon || clean == target_exe {
                return true;
            }
        }
    }
    false
}

#[cfg(not(windows))]
fn pgrep_exact_user(proc_name: &str) -> bool {
    let mut cmd = Command::new("pgrep");
    if let Some(uid) = current_uid_str() {
        cmd.args(["-u", &uid]);
    }
    cmd.args(["-x", proc_name])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(not(windows))]
fn pkill_exact_user(sig_flag: &str, proc_name: &str) {
    let mut cmd = Command::new("pkill");
    cmd.arg(sig_flag);
    if let Some(uid) = current_uid_str() {
        cmd.args(["-u", &uid]);
    }
    let _ = cmd
        .args(["-x", proc_name])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(not(windows))]
fn pgrep_pattern_user(escaped_pattern: &str) -> bool {
    let mut cmd = Command::new("pgrep");
    if let Some(uid) = current_uid_str() {
        cmd.args(["-u", &uid]);
    }
    cmd.args(["-f", escaped_pattern])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(not(windows))]
fn pkill_pattern_user(sig_flag: &str, escaped_pattern: &str) {
    let mut cmd = Command::new("pkill");
    cmd.arg(sig_flag);
    if let Some(uid) = current_uid_str() {
        cmd.args(["-u", &uid]);
    }
    let _ = cmd
        .args(["-f", escaped_pattern])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(not(windows))]
fn cleanup_orphan_mysqld(server_dir: &Path) {
    let mysqld_path = server_dir.join("mysql/bin/mysqld");
    let escaped = escape_ere(&mysqld_path.to_string_lossy());
    if !proc_has_user_exe(&mysqld_path) && !pgrep_pattern_user(&escaped) {
        return;
    }
    pkill_pattern_user("-TERM", &escaped);
    for _ in 0..16 {
        if !proc_has_user_exe(&mysqld_path) && !pgrep_pattern_user(&escaped) {
            return;
        }
        thread::sleep(Duration::from_millis(200));
    }
    pkill_pattern_user("-KILL", &escaped);
    thread::sleep(Duration::from_millis(300));
}

fn spawn_reader<R: std::io::Read + Send + 'static>(reader: R, shared: Arc<Mutex<SharedState>>) {
    thread::spawn(move || {
        let buf = BufReader::new(reader);
        for line in buf.lines().map_while(Result::ok) {
            let clean = strip_ansi(&line);
            if let Ok(mut s) = shared.lock() {
                if clean.contains("Ctrl+C")
                    || clean.contains("mapa do servidor publicado")
                    || clean.contains("Portas")
                {
                    s.ready = true;
                }
                if let Some(rest) = clean.split("Fingerprint").nth(1)
                    && let Some(fp) = rest.split(':').nth(1)
                {
                    let fp = fp.trim();
                    if fp.len() == 64 && fp.chars().all(|c| c.is_ascii_hexdigit()) {
                        s.fingerprint = Some(fp.to_owned());
                    }
                }
                push(&mut s.logs, clean);
            }
        }
    });
}

fn push(buf: &mut VecDeque<String>, line: String) {
    if buf.len() >= MAX_LOGS {
        buf.pop_front();
    }
    buf.push_back(line);
}

fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
        } else if c != '\r' {
            out.push(c);
        }
    }
    out
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    #[test]
    fn escapes_regex_special_chars_in_paths() {
        let raw = "/home/user/Games+Mods (v1.5)/[Arcantia]/mysql/bin/mysqld";
        let esc = escape_ere(raw);
        assert_eq!(
            esc,
            r"/home/user/Games\+Mods \(v1\.5\)/\[Arcantia\]/mysql/bin/mysqld"
        );
    }
}
