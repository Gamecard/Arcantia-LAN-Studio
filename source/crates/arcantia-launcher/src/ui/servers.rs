//! Lista de servidores (painel esquerdo) e cartão do servidor selecionado: endereço,
//! certificado, ocupação do mundo público e regras (modo PvP).

use arcantia_protocol::{PROTOCOL_VERSION, PvpMode, ServerStatus};
use arcantia_ui::widgets::{self, Status};
use arcantia_ui::{Icon, theme};
use eframe::egui::{self, RichText};

use super::LauncherApp;
use super::format::short_fp;
use super::state::Probe;
use crate::config::{NEW_SERVER_NAME, ServerEntry};
use crate::i18n::Lang;

fn pvp_color(mode: PvpMode) -> egui::Color32 {
    match mode {
        PvpMode::NoPvp => theme::POTION,
        PvpMode::Pvp => theme::EMBER,
        PvpMode::PvpEnforced => theme::CURSE,
    }
}

fn pvp_badge(ui: &mut egui::Ui, l: Lang, mode: PvpMode) {
    let color = pvp_color(mode);
    egui::Frame::new()
        .stroke(egui::Stroke::new(1.0, color))
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(6, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(l.pvp_label(mode)).small().strong().color(color));
        });
}

fn probe_status(l: Lang, probe: &Probe) -> (Status, String) {
    match probe {
        Probe::Ok(s, _) if s.protocol_version != PROTOCOL_VERSION => (
            Status::Warn,
            format!(
                "{} {} ({})",
                l.pick("Version", "version", "versão"),
                s.protocol_version,
                l.pick("inkompatibel", "incompatible", "incompatível")
            ),
        ),
        Probe::Ok(s, rtt) => (
            Status::Ok,
            format!(
                "{}/{} · {} ms",
                s.players_online,
                s.max_players,
                rtt.as_millis()
            ),
        ),
        Probe::Pending => (
            Status::Pending,
            l.pick("prüfe...", "checking...", "consultando...").into(),
        ),
        Probe::Failed(_) => (Status::Error, "offline".into()),
        Probe::Mismatch(_) => (
            Status::Warn,
            l.pick("Zertifikat geändert", "certificate changed", "certificado mudou")
                .into(),
        ),
        Probe::Unknown => (
            Status::Off,
            l.pick("nicht geprüft", "not checked", "não consultado").into(),
        ),
    }
}

impl LauncherApp {
    pub(super) fn servers_panel(&mut self, ui: &mut egui::Ui) {
        let l = self.lang();
        widgets::section(
            ui,
            &self.art,
            Icon::Crystal,
            l.pick("Server", "Servers", "Servidores"),
        );
        let mut clicked = None;
        egui::ScrollArea::vertical()
            .max_height(ui.available_height() - 44.0)
            .show(ui, |ui| {
                for (i, server) in self.config.servers.iter().enumerate() {
                    let selected = self.config.selected == Some(i);
                    let (status, text) = probe_status(l, &self.probes[i]);
                    let fill = if selected {
                        theme::AMETHYST
                    } else {
                        theme::VELVET
                    };
                    let stroke = if selected { theme::GOLD } else { theme::BRASS };
                    let response = egui::Frame::new()
                        .fill(fill)
                        .stroke(egui::Stroke::new(1.0, stroke))
                        .corner_radius(egui::CornerRadius::same(8))
                        .inner_margin(egui::Margin::same(8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&server.name).strong());
                                if let Some(s) = self.probes[i].status() {
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| pvp_badge(ui, l, s.rules.pvp),
                                    );
                                }
                            });
                            widgets::hint(ui, &server.address);
                            widgets::status_line(ui, status, text);
                        })
                        .response
                        .interact(egui::Sense::click());
                    if response.clicked() {
                        clicked = Some(i);
                    }
                    ui.add_space(4.0);
                }
            });
        ui.separator();
        ui.horizontal(|ui| {
            if ui
                .button(l.pick("+ Hinzufügen", "+ Add", "➕ Adicionar"))
                .clicked()
            {
                self.config.servers.push(ServerEntry::new(
                    NEW_SERVER_NAME,
                    &format!("127.0.0.1:{}", arcantia_protocol::DEFAULT_PORT),
                ));
                self.probes.push(Probe::Unknown);
                self.config.selected = Some(self.config.servers.len() - 1);
                self.session = None;
                self.save();
            }
            if let Some(i) = self.selected()
                && ui
                    .button(l.pick("Entfernen", "Remove", "🗑 Remover"))
                    .clicked()
            {
                self.config.servers.remove(i);
                self.probes.remove(i);
                self.config.selected = None;
                self.session = None;
                self.save();
            }
        });
        if let Some(i) = clicked {
            self.select_server(i);
        }
    }

    pub(super) fn server_card(&mut self, ui: &mut egui::Ui, index: usize) {
        let l = self.lang();
        widgets::card(ui, |ui| {
            widgets::section(
                ui,
                &self.art,
                Icon::Crystal,
                &self.config.servers[index].name,
            );

            match &self.probes[index] {
                Probe::Ok(s, rtt) => world_summary(ui, l, s, rtt.as_millis()),
                Probe::Failed(e) => {
                    widgets::status_line(
                        ui,
                        Status::Error,
                        l.pick("Server offline", "Server offline", "Servidor offline"),
                    );
                    widgets::hint(ui, e.clone());
                    widgets::hint(
                        ui,
                        l.pick(
                            "Prüfe Adresse und ob der LAN-Server gestartet ist (Port 7777 TCP & UDP).",
                            "Check the address and make sure the server is running (port 7777 TCP & UDP).",
                            "Confira o endereço e peça ao dono para ver \"Como entrar\" no painel do servidor: lá aparece se as portas (UDP e TCP) estão abertas.",
                        ),
                    );
                }
                Probe::Mismatch(m) => {
                    let m = m.clone();
                    ui.colored_label(
                        theme::CURSE,
                        l.pick(
                            "Warnung: Das Zertifikat dieses Servers hat sich geändert. Nur vertrauen, wenn der Server neu eingerichtet wurde.",
                            "Warning: This server's certificate has changed since first connection. Only trust it if the host confirms the new fingerprint.",
                            "⚠ O certificado deste servidor mudou desde o primeiro acesso. Só confie se o dono do servidor confirmar o novo código.",
                        ),
                    );
                    ui.monospace(format!(
                        "{}:  {}\n{}:  {}",
                        l.pick("vorher", "before", "antes"),
                        m.expected,
                        l.pick("jetzt", "now", "agora"),
                        m.actual
                    ));
                    if ui
                        .button(l.pick(
                            "Neuem Zertifikat vertrauen",
                            "Trust new certificate",
                            "Confiar no novo certificado",
                        ))
                        .clicked()
                    {
                        self.config.servers[index].fingerprint = m.actual;
                        self.save();
                        self.refresh(index);
                    }
                }
                Probe::Pending => widgets::status_line(
                    ui,
                    Status::Pending,
                    l.pick("prüfe...", "checking...", "consultando..."),
                ),
                Probe::Unknown => widgets::status_line(
                    ui,
                    Status::Off,
                    l.pick("noch nicht geprüft", "not checked yet", "ainda não consultado"),
                ),
            }

            ui.horizontal(|ui| {
                let pending = matches!(self.probes[index], Probe::Pending);
                if ui
                    .add_enabled(
                        !pending,
                        egui::Button::new(l.pick("Aktualisieren", "Refresh", "🔄 Atualizar")),
                    )
                    .clicked()
                {
                    self.refresh(index);
                }
            });
            self.address_editor(ui, index);
        });
    }

    fn address_editor(&mut self, ui: &mut egui::Ui, index: usize) {
        let l = self.lang();
        let mut changed = false;
        egui::CollapsingHeader::new(l.pick(
            "Adresse & Zertifikat",
            "Address & certificate",
            "Endereço e certificado",
        ))
        .default_open(self.config.servers[index].pinned().is_none())
        .show(ui, |ui| {
            egui::Grid::new("server")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    let server = &mut self.config.servers[index];
                    ui.label(l.pick("Name", "Name", "Nome"));
                    changed |= ui.text_edit_singleline(&mut server.name).changed();
                    ui.end_row();
                    ui.label(l.pick("Adresse", "Address", "Endereço"));
                    changed |= ui
                        .add(
                            egui::TextEdit::singleline(&mut server.address).hint_text(l.pick(
                                "z. B. 192.168.1.100:7777",
                                "e.g. 192.168.1.100:7777",
                                "o endereço que o dono do servidor divulgou",
                            )),
                        )
                        .changed();
                    ui.end_row();
                    ui.label(l.pick("Zertifikat", "Certificate", "Certificado"));
                    ui.monospace(if server.fingerprint.is_empty() {
                        l.pick(
                            "wird beim ersten Kontakt gespeichert",
                            "will be saved on first contact",
                            "será registrado no primeiro contato",
                        )
                        .to_owned()
                    } else {
                        short_fp(&server.fingerprint)
                    });
                    ui.end_row();
                });
        });
        if changed {
            self.config.servers[index].fingerprint.clear();
            self.probes[index] = Probe::Unknown;
            self.session = None;
            self.save();
        }
    }
}

fn world_summary(ui: &mut egui::Ui, l: Lang, s: &ServerStatus, rtt_ms: u128) {
    if s.protocol_version != PROTOCOL_VERSION {
        ui.colored_label(
            theme::CURSE,
            format!(
                "{}: {} {}, Launcher {PROTOCOL_VERSION}.",
                l.pick("Inkompatible Version", "Incompatible version", "Versão incompatível"),
                l.pick("Server", "server", "servidor"),
                s.protocol_version
            ),
        );
    }
    let full = s.players_online >= s.max_players;
    widgets::status_line(
        ui,
        if full { Status::Warn } else { Status::Ok },
        format!(
            "{} — {}/{} {}{}",
            l.pick("Welt", "World", "Mundo público"),
            s.players_online,
            s.max_players,
            l.pick("Spieler online", "players online", "bruxos online"),
            if full {
                l.pick(" (voll)", " (full)", " (lotado)")
            } else {
                ""
            }
        ),
    );
    widgets::status_line(
        ui,
        Status::Ok,
        format!(
            "{} {}",
            l.pick("Latenz", "Latency", "Latência"),
            l.ping_label(rtt_ms)
        ),
    );
    if !s.motd.is_empty() {
        ui.label(RichText::new(&s.motd).italics().color(theme::PARCHMENT));
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(l.pick("Kampf:", "Combat:", "Combate:")).strong());
        pvp_badge(ui, l, s.rules.pvp);
        ui.label(l.pvp_desc(s.rules.pvp));
    });
    if s.rules.pvp.rewards_kills() {
        widgets::hint(ui, s.rules.kill_xp_label());
    }
    widgets::hint(ui, format!("Rates: {}", s.rules.rates_label()));
    let signup = match (s.registration_open, s.invite_required) {
        (false, _) => l.pick(
            "Registrierung geschlossen: nur bestehende Accounts können sich anmelden.",
            "Registration closed: only existing accounts can sign in.",
            "Cadastro fechado: só contas existentes podem entrar.",
        ),
        (true, true) => l.pick(
            "Registrierung nur mit Einladungscode.",
            "Registration requires an invite code.",
            "Cadastro com código de convite.",
        ),
        (true, false) => l.pick(
            "Registrierung offen.",
            "Registration open.",
            "Cadastro aberto.",
        ),
    };
    widgets::hint(ui, signup);
}
