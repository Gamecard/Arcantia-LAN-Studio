use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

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
    shared: Arc<Mutex<SharedState>>,
}

impl ManagedServer {
    pub fn new() -> Self {
        Self {
            child: None,
            shared: Arc::new(Mutex::new(SharedState {
                ready: false,
                fingerprint: None,
                logs: VecDeque::with_capacity(MAX_LOGS),
            })),
        }
    }

    pub fn poll_exit(&mut self) {
        if let Some(child) = self.child.as_mut() {
            if let Ok(Some(st)) = child.try_wait() {
                self.child = None;
                if let Ok(mut s) = self.shared.lock() {
                    s.ready = false;
                    push(&mut s.logs, format!("__LAUNCHER_EXIT__{st}"));
                }
            }
        }
    }

    pub fn is_running(&mut self) -> bool {
        self.poll_exit();
        if self.child.is_some() {
            return true;
        }
        #[cfg(not(windows))]
        {
            Command::new("pgrep")
                .args(["-x", "arcantia-server"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        }
        #[cfg(windows)]
        {
            false
        }
    }

    pub fn snapshot(&mut self, lan_ip: &str, lang: &str) -> ServerUiStatus {
        let running = self.is_running();
        let s = self.shared.lock().unwrap();
        let logs = s
            .logs
            .iter()
            .filter_map(|line| i18n::translate_server_log_line(line, lang))
            .collect();
        ServerUiStatus {
            running,
            ready: running && (s.ready || self.child.is_none()),
            fingerprint: s.fingerprint.clone(),
            address: format!("{lan_ip}:{}", arcantia_protocol::DEFAULT_PORT),
            logs,
        }
    }

    pub fn start(&mut self, server_dir: &str, lang: &str) -> Result<(), String> {
        if self.is_running() {
            return Err(i18n::tr(lang, "Der LAN-Server läuft bereits.", "The LAN server is already running.").into());
        }
        let dir = Path::new(server_dir.trim());
        let bin = crate::config::server_bin_in(server_dir);
        if !bin.is_file() {
            return Err(format!(
                "{}: {}",
                i18n::tr(lang, "arcantia-server nicht gefunden", "arcantia-server not found"),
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
            format!("{}: {e}", i18n::tr(lang, "Server konnte nicht gestartet werden", "Could not start server"))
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
                let _ = Command::new("pkill").args(["-TERM", "-x", "arcantia-server"]).status();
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

    pub fn stop_on_exit(&mut self) {
        if self.child.is_some() {
            let _ = self.stop();
            for _ in 0..25 {
                self.poll_exit();
                if self.child.is_none() {
                    return;
                }
                thread::sleep(Duration::from_millis(120));
            }
        }
    }
}

#[cfg(not(windows))]
fn cleanup_orphan_mysqld(server_dir: &Path) {
    let pattern = server_dir.join("mysql/bin/mysqld").to_string_lossy().into_owned();
    let has_orphan = Command::new("pgrep")
        .args(["-f", &pattern])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !has_orphan {
        return;
    }
    let _ = Command::new("pkill").args(["-TERM", "-f", &pattern]).status();
    for _ in 0..16 {
        let still = Command::new("pgrep")
            .args(["-f", &pattern])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !still {
            return;
        }
        thread::sleep(Duration::from_millis(200));
    }
    let _ = Command::new("pkill").args(["-KILL", "-f", &pattern]).status();
    thread::sleep(Duration::from_millis(300));
}

fn spawn_reader<R: std::io::Read + Send + 'static>(reader: R, shared: Arc<Mutex<SharedState>>) {
    thread::spawn(move || {
        let buf = BufReader::new(reader);
        for line in buf.lines().map_while(Result::ok) {
            let clean = strip_ansi(&line);
            if let Ok(mut s) = shared.lock() {
                if clean.contains("Ctrl+C") || clean.contains("mapa do servidor publicado") || clean.contains("Portas") {
                    s.ready = true;
                }
                if let Some(rest) = clean.split("Fingerprint").nth(1) {
                    if let Some(fp) = rest.split(':').nth(1) {
                        let fp = fp.trim();
                        if fp.len() == 64 && fp.chars().all(|c| c.is_ascii_hexdigit()) {
                            s.fingerprint = Some(fp.to_owned());
                        }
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
