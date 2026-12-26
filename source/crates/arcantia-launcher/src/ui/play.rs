//! Seção "Jogar": onde está o jogo, o que falta para entrar, a contagem da entrada automática, o
//! botão JOGAR e os passos do mod dentro do jogo.

use std::path::Path;
use std::time::Instant;

use arcantia_protocol::handoff::ModStage;
use arcantia_ui::widgets::{self, Status};
use arcantia_ui::{Icon, theme};
use eframe::egui;

use super::LauncherApp;
use crate::entry::{COUNTDOWN, MOD_SILENCE};
use crate::platform::game::{self, GameInstall};
use crate::platform::launch;

impl LauncherApp {
    pub(super) fn game_panel(&mut self, ui: &mut egui::Ui) {
        let l = self.lang();
        match &self.game {
            Some(g) => match g.problem() {
                None => widgets::status_line(
                    ui,
                    Status::Ok,
                    format!(
                        "Hogwarts Legacy ({}) — {}",
                        g.store_label(),
                        g.root().display()
                    ),
                ),
                Some(problem) => widgets::status_line(ui, Status::Error, problem),
            },
            None => widgets::status_line(
                ui,
                Status::Warn,
                l.pick(
                    "Hogwarts Legacy nicht gefunden",
                    "Hogwarts Legacy not found",
                    "Hogwarts Legacy não encontrado",
                ),
            ),
        }
        ui.horizontal(|ui| {
            if ui
                .button(l.pick("Ordner wählen...", "Choose folder...", "📂 Escolher pasta..."))
                .clicked()
            {
                let title = l
                    .pick(
                        "Hogwarts-Legacy-Ordner auswählen",
                        "Select Hogwarts Legacy folder",
                        "Selecione a pasta do Hogwarts Legacy",
                    )
                    .to_owned();
                let tx = self.events_tx.clone();
                let ctx = self.ctx.clone();
                std::thread::spawn(move || {
                    if let Some(path) = rfd::FileDialog::new().set_title(&title).pick_folder() {
                        let _ = tx.send(super::state::Event::GamePicked(path));
                        ctx.request_repaint();
                    }
                });
            }
            if ui
                .button(l.pick(".exe wählen...", "Choose .exe...", "Escolher .exe..."))
                .clicked()
            {
                let title = l
                    .pick(
                        "HogwartsLegacy.exe auswählen",
                        "Select HogwartsLegacy.exe",
                        "Selecione o HogwartsLegacy.exe",
                    )
                    .to_owned();
                let tx = self.events_tx.clone();
                let ctx = self.ctx.clone();
                std::thread::spawn(move || {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_title(&title)
                        .add_filter("Hogwarts Legacy", &["exe"])
                        .pick_file()
                    {
                        let _ = tx.send(super::state::Event::GamePicked(path));
                        ctx.request_repaint();
                    }
                });
            }
            if ui
                .button(l.pick(
                    "Automatisch erkennen",
                    "Auto-detect",
                    "🔎 Detectar automaticamente",
                ))
                .clicked()
            {
                self.config.game_exe = None;
                self.game = game::detect();
                self.note_game();
                self.save();
            }
        });
    }

    pub(super) fn choose_game(&mut self, path: &Path) {
        let l = self.lang();
        let install = GameInstall::from_path(path);
        let keep = install.problem().is_some()
            && self.game.as_ref().is_some_and(|g| g.problem().is_none());
        if keep {
            let problem = install.problem().unwrap_or_default();
            self.note(format!(
                "{}: {problem}",
                l.pick("Auswahl ignoriert", "Selection ignored", "Escolha ignorada")
            ));
            self.launch_error = Some(problem);
            return;
        }
        self.launch_error = None;
        self.config.game_exe = Some(install.exe.clone());
        self.game = Some(install);
        self.note_game();
        self.save();
    }

    pub(super) fn play_panel(&mut self, ui: &mut egui::Ui, index: usize) {
        let l = self.lang();
        if ui
            .checkbox(
                &mut self.config.auto_play,
                l.pick(
                    "Nach dem Anmelden automatisch ins Spiel starten",
                    "Automatically launch game after signing in",
                    "Entrar no jogo automaticamente ao entrar na conta",
                ),
            )
            .changed()
        {
            if !self.config.auto_play {
                self.auto.cancel();
            }
            self.save();
        }
        ui.add_space(4.0);

        let launching = self.launching.is_some();
        if let Some(left) = self.auto.remaining(Instant::now()) {
            self.countdown(ui, left.as_secs_f32());
        } else if self.mod_active() && !launching {
            widgets::status_line(
                ui,
                Status::Ok,
                l.pick(
                    "Das Spiel läuft bereits mit Arcantia.",
                    "The game is already running with Arcantia.",
                    "Você já está com o jogo aberto pelo ARCANTIA.",
                ),
            );
        } else {
            let missing = self.missing(index);
            ui.horizontal(|ui| {
                let enabled = missing.is_empty() && !launching;
                if widgets::primary_button(
                    ui,
                    &self.art,
                    Icon::Wand,
                    l.pick("SPIELEN", "PLAY", "JOGAR"),
                    enabled,
                )
                .clicked()
                {
                    self.play();
                }
                if launching {
                    ui.spinner();
                    if ui
                        .button(l.pick("Abbrechen", "Cancel", "Cancelar"))
                        .clicked()
                    {
                        self.cancel_entry();
                    }
                }
            });
            if !launching && !missing.is_empty() {
                widgets::hint(
                    ui,
                    l.pick("Zum Spielen fehlt noch:", "Still needed to play:", "Para jogar, falta:"),
                );
                for item in &missing {
                    widgets::status_line(ui, Status::Warn, item);
                }
            } else if !launching && self.game_pid.is_some() && self.injected_at.is_none() {
                widgets::hint(
                    ui,
                    l.pick(
                        "Das Spiel läuft bereits ohne Mod: Klicke auf SPIELEN, um die Mod zu laden.",
                        "The game is already running without the mod: click PLAY to inject it.",
                        "O jogo já está aberto sem o mod: clique em JOGAR e o mod entra nele.",
                    ),
                );
            }
        }

        if let Some(e) = &self.launch_error {
            ui.colored_label(theme::CURSE, e);
        }
        if launching || self.injected_at.is_some() {
            ui.add_space(4.0);
            self.progress_steps(ui);
        }
    }

    fn countdown(&mut self, ui: &mut egui::Ui, left: f32) {
        let l = self.lang();
        ui.label(
            egui::RichText::new(format!(
                "{} {:.0}...",
                l.pick("Spiel startet in", "Launching game in", "Abrindo o jogo em"),
                left.ceil()
            ))
            .size(19.0)
            .strong()
            .color(theme::GOLD),
        );
        ui.add(egui::ProgressBar::new(1.0 - left / COUNTDOWN.as_secs_f32()).desired_width(300.0));
        ui.horizontal(|ui| {
            if ui
                .button(l.pick("Jetzt starten", "Start now", "Entrar agora"))
                .clicked()
            {
                self.play();
            }
            if ui
                .button(l.pick("Abbrechen", "Cancel", "Cancelar"))
                .clicked()
            {
                self.cancel_entry();
            }
        });
    }

    fn progress_steps(&self, ui: &mut egui::Ui) {
        let l = self.lang();
        let done = if self.injected_at.is_some() {
            self.steps.max(2)
        } else {
            usize::from(self.game_pid.is_some())
        };
        let failed = self
            .mod_status
            .as_ref()
            .is_some_and(|s| launch::is_final(s.stage));
        for (i, step) in l.steps().iter().enumerate() {
            let status = match i {
                _ if i < done => Status::Ok,
                _ if i > done => Status::Off,
                _ if failed => Status::Error,
                _ => Status::Pending,
            };
            widgets::status_line(ui, status, *step);
        }
        if let Some(status) = &self.mod_status {
            let color = match status.stage {
                ModStage::Error => theme::CURSE,
                ModStage::Running => theme::POTION,
                _ => theme::ARCANE,
            };
            ui.colored_label(color, &status.message);
            if status.stage == ModStage::Error {
                widgets::hint(
                    ui,
                    format!(
                        "{} {}. {}",
                        l.pick("Details in", "Details in", "Detalhes em"),
                        launch::mod_log_path().display(),
                        l.pick(
                            "Schließe das Spiel, um es erneut zu versuchen.",
                            "Close the game to try again.",
                            "Feche o jogo para tentar de novo."
                        )
                    ),
                );
            }
        } else if self.mod_silent() {
            ui.colored_label(
                theme::EMBER,
                format!(
                    "{} {} s. {} ({})",
                    l.pick(
                        "Die Mod wurde geladen, meldete sich aber nicht innerhalb von",
                        "The mod was loaded, but did not respond within",
                        "O mod foi carregado, mas não deu sinal em"
                    ),
                    MOD_SILENCE.as_secs(),
                    launch::mod_log_path().display(),
                    l.pick(
                        "siehe Log-Ordner und Spiel neu starten",
                        "check logs folder and restart the game",
                        "veja a pasta de logs e reinicie o jogo"
                    )
                ),
            );
        } else if let Some(last) = self.log.last() {
            widgets::hint(ui, last);
        }
    }
}
