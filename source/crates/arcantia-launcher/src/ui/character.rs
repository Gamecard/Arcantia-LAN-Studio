//! Personagem da conta: criação (casa e corpo) e resumo do que o servidor guarda.

use arcantia_protocol::accounts::{AccountAction, CharacterCreation};
use arcantia_protocol::validate;
use arcantia_ui::{Icon, theme, widgets};
use eframe::egui::{self, RichText};

use super::LauncherApp;
use super::state::Request;
use crate::config::{GENDERS, HOUSES};

impl LauncherApp {
    pub(super) fn character_panel(&mut self, ui: &mut egui::Ui, index: usize) {
        let l = self.lang();
        let Some(session) = &self.session else {
            return;
        };
        let username = session.grant.username.clone();
        let token = session.grant.session_token.clone();
        match &session.grant.character {
            Some(c) => {
                ui.label(
                    RichText::new(&c.name)
                        .size(18.0)
                        .strong()
                        .color(theme::GOLD),
                );
                ui.label(format!(
                    "{} · {}",
                    l.house(c.appearance.house),
                    l.gender(c.appearance.gender)
                ));
                if c.look.is_some() {
                    widgets::status_line(
                        ui,
                        widgets::Status::Ok,
                        l.pick(
                            "Aussehen auf dem Server gespeichert: wird beim Betreten geladen.",
                            "Appearance saved on server: will be applied when joining.",
                            "Visual salvo no servidor: será aplicado ao entrar.",
                        ),
                    );
                } else {
                    widgets::status_line(
                        ui,
                        widgets::Status::Pending,
                        l.pick(
                            "Aussehen noch nicht erstellt: beim ersten Spielstart öffnet sich der Charakter-Editor von Hogwarts Legacy.",
                            "Appearance not created yet: the in-game character creator will open on first join and save to the server.",
                            "Visual ainda não criado: o criador de personagem do jogo abre na primeira entrada e o resultado é salvo no servidor.",
                        ),
                    );
                }
            }
            None => {
                ui.label(
                    RichText::new(l.pick(
                        "Erstelle deinen Charakter",
                        "Create your character",
                        "Crie seu personagem",
                    ))
                    .strong(),
                );
                widgets::hint(
                    ui,
                    format!(
                        "{}: {username}. {}",
                        l.pick("Name", "Name", "Nome"),
                        l.pick(
                            "Wähle Haus und Körpertyp; Gesicht und Stil gestaltest du beim ersten Spielstart im Spiel.",
                            "Choose your house and body type; you will customize face and style in-game on first join.",
                            "Escolha a casa e o corpo; o rosto e o estilo você define no criador do jogo ao entrar pela primeira vez."
                        )
                    ),
                );
                egui::Grid::new("character")
                    .num_columns(2)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        ui.label(l.pick("Haus", "House", "Casa"));
                        egui::ComboBox::from_id_salt("house")
                            .selected_text(l.house(self.form.house))
                            .show_ui(ui, |ui| {
                                for h in HOUSES {
                                    ui.selectable_value(&mut self.form.house, h, l.house(h));
                                }
                            });
                        ui.end_row();
                        ui.label(l.pick("Körpertyp", "Body type", "Corpo"));
                        egui::ComboBox::from_id_salt("gender")
                            .selected_text(l.gender(self.form.gender))
                            .show_ui(ui, |ui| {
                                for g in GENDERS {
                                    ui.selectable_value(&mut self.form.gender, g, l.gender(g));
                                }
                            });
                        ui.end_row();
                    });
                let valid = validate::character_choice(self.form.house, self.form.gender).is_ok();
                ui.horizontal(|ui| {
                    if widgets::primary_button(
                        ui,
                        &self.art,
                        Icon::Potion,
                        l.pick("Charakter erstellen", "Create character", "Criar personagem"),
                        valid && !self.busy,
                    )
                    .clicked()
                    {
                        let action = AccountAction::CreateCharacter(CharacterCreation {
                            session_token: token,
                            house: self.form.house,
                            gender: self.form.gender,
                        });
                        self.send(index, Request::CreateCharacter, action);
                    }
                    if self.busy {
                        ui.spinner();
                    }
                });
            }
        }
        ui.add_space(4.0);
        if ui
            .small_button(l.pick("Abmelden", "Sign out", "Sair da conta"))
            .clicked()
        {
            self.session = None;
        }
    }
}
