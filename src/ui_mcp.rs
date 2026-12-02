use super::i18n::tr;
use super::palette;
use super::{HubApp, Job, heading, muted, panel, primary_button, shorten, title};
use crate::store::{ACTIONS, Connection, Grant, HUB_ACTIONS, ProjectSummary};
use eframe::egui::{self, Color32, Frame, Margin, RichText, Ui};
use std::net::SocketAddr;
use uuid::Uuid;

pub(super) struct PermissionsEditor {
    pub(super) address: String,
    draft: Option<Connection>,
    base: Option<Connection>,
}

impl PermissionsEditor {
    pub(super) fn with_address(address: String) -> Self {
        Self {
            address,
            draft: None,
            base: None,
        }
    }
}

pub(super) fn show(app: &mut HubApp, ui: &mut Ui) {
    ui.scope(|ui| {
        ui.set_max_width(ui.available_width().min(1040.0));
        heading(ui, tr("MCP e permissões"), "");
        server_panel(app, ui);
        if let Some(id) = app.issued_key_connection.clone() {
            ui.add_space(12.0);
            Frame::new()
                .fill(palette::soft_green())
                .corner_radius(10)
                .inner_margin(Margin::symmetric(13, 9))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(title(tr("Credencial emitida"), 14.0).color(palette::positive()));
                        if ui.button(tr("Copiar chave")).clicked() {
                            app.submit(Job::CopyConnectionKey(id));
                        }
                        if ui.button(tr("Ocultar")).clicked() {
                            app.issued_key_connection = None;
                        }
                    });
                });
        }
        ui.add_space(20.0);
        ui.horizontal(|ui| {
            ui.label(title(tr("Conexões"), 21.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(primary_button(tr("+ Nova conexão"))).clicked() {
                    app.issued_key_connection = None;
                    app.permissions.base = None;
                    app.permissions.draft = Some(Connection {
                        id: Uuid::new_v4().to_string(),
                        label: String::new(),
                        instructions: String::new(),
                        guide_format: Default::default(),
                        collaboration: false,
                        create_permissions: None,
                        hub_permissions: Vec::new(),
                        grants: Vec::new(),
                        enabled: true,
                    });
                }
            });
        });
        ui.add_space(5.0);
        connections(app, ui);
    });
    connection_editor(app, ui);
}

fn badge(ui: &mut Ui, label: &str, foreground: Color32, background: Color32) {
    Frame::new()
        .fill(background)
        .corner_radius(6)
        .inner_margin(Margin::symmetric(7, 3))
        .show(ui, |ui| {
            ui.label(title(label, 12.0).color(foreground));
        });
}

fn connections(app: &mut HubApp, ui: &mut Ui) {
    if app.connections.is_empty() {
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            muted(ui, tr("Nenhuma conexão cadastrada."));
        });
        return;
    }
    let mut selected = None;
    for connection in &app.connections {
        ui.push_id(&connection.id, |ui| {
            panel().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(title(&connection.label, 16.0));
                    if connection.enabled {
                        badge(ui, tr("Ativa"), palette::positive(), palette::soft_green());
                    } else {
                        badge(ui, tr("Revogada"), palette::secondary(), palette::soft());
                    }
                    let count = connection.grants.len();
                    muted(
                        ui,
                        match count {
                            0 => tr("Sem projetos vinculados").into(),
                            1 => tr("1 projeto").into(),
                            _ => format!("{count} {}", tr("projetos")),
                        },
                    );
                    if connection.create_permissions.is_some() {
                        muted(ui, tr("Pode criar projetos"));
                    }
                    if !connection.hub_permissions.is_empty() {
                        muted(ui, tr("Acesso às configurações do Hub"));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(tr("Editar conexão")).clicked() {
                            selected = Some(connection.clone());
                        }
                        if ui
                            .add_enabled(connection.enabled, egui::Button::new(tr("Copiar chave")))
                            .on_hover_text(super::i18n::choose(
                                "Copia a chave atual desta conexão.",
                                "Copy this connection’s current key.",
                            ))
                            .clicked()
                        {
                            app.submit(Job::CopyConnectionKey(connection.id.clone()));
                        }
                    });
                });
                if !connection.instructions.is_empty() {
                    let summary = connection
                        .instructions
                        .lines()
                        .find(|line| !line.trim().is_empty())
                        .unwrap_or_default();
                    muted(ui, shorten(summary, 108));
                }
            });
        });
        ui.add_space(6.0);
    }
    if let Some(connection) = selected {
        app.issued_key_connection = None;
        app.permissions.base = Some(connection.clone());
        app.permissions.draft = Some(connection);
    }
}

fn server_panel(app: &mut HubApp, ui: &mut Ui) {
    panel().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(title(tr("Servidor MCP"), 19.0));
            if app.server.is_some() {
                badge(ui, tr("Ligado"), palette::positive(), palette::soft_green());
            } else {
                badge(ui, tr("Desligado"), palette::secondary(), palette::soft());
            }
            if app.server_pending {
                ui.spinner();
            }
        });
        ui.add_space(8.0);
        if let Some(server) = &app.server {
            let endpoint = server.endpoint.clone();
            let stop = ui
                .horizontal_wrapped(|ui| {
                    Frame::new()
                        .fill(palette::soft())
                        .corner_radius(6)
                        .inner_margin(Margin::symmetric(9, 6))
                        .show(ui, |ui| {
                            ui.monospace(&endpoint);
                        });
                    if ui.button(tr("Copiar endereço")).clicked() {
                        ui.ctx().copy_text(endpoint);
                    }
                    ui.add_enabled(!app.server_pending, egui::Button::new(tr("Desligar MCP")))
                        .clicked()
                })
                .inner;
            if let Some(certificate) = &server.certificate {
                let path = certificate.display().to_string();
                if ui
                    .button(tr("Copiar caminho do certificado"))
                    .on_hover_text(path.as_str())
                    .clicked()
                {
                    ui.ctx().copy_text(path);
                }
            }
            if stop {
                app.server_pending = true;
                app.submit(Job::Stop);
            }
        } else {
            ui.label(title(tr("Endereço e porta"), 13.0));
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut app.permissions.address)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(230.0),
                );
                if ui
                    .add_enabled(!app.server_pending, primary_button(tr("Ligar MCP")))
                    .clicked()
                {
                    match app.permissions.address.trim().parse::<SocketAddr>() {
                        Ok(address) => {
                            app.server_pending = true;
                            app.submit(Job::Start(address));
                        }
                        Err(_) => {
                            app.status =
                                Some(("Informe um endereço e uma porta válidos.".into(), true))
                        }
                    }
                }
            });
            muted(
                ui,
                tr("Use 127.0.0.1 para este PC ou o IPv4 privado para outros computadores."),
            );
        }
    });
}

fn connection_editor(app: &mut HubApp, ui: &mut Ui) {
    let Some(draft) = &mut app.permissions.draft else {
        return;
    };
    let mut opened = true;
    let mut action = None;
    let exists = app.connections.iter().any(|item| item.id == draft.id);
    egui::Window::new(if exists {
        tr("Editar conexão")
    } else {
        tr("Nova conexão")
    })
    .id(egui::Id::new("edit-mcp-connection"))
    .open(&mut opened)
    .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
    .collapsible(false)
    .default_width(590.0)
    .show(ui.ctx(), |ui| {
        egui::ScrollArea::vertical()
            .max_height(450.0)
            .show(ui, |ui| {
                ui.label(title(tr("Nome do cliente ou da sessão"), 14.0));
                ui.add(egui::TextEdit::singleline(&mut draft.label).desired_width(f32::INFINITY));
                ui.checkbox(&mut draft.enabled, tr("Conexão ativa"));
                ui.add_space(12.0);
                ui.label(title(tr("Instruções para o agente"), 14.0));
                ui.add(
                    egui::TextEdit::multiline(&mut draft.instructions)
                        .desired_rows(4)
                        .desired_width(f32::INFINITY),
                );
                let format_label = super::i18n::choose("Formato do guia inicial", "Initial guide format");
                egui::ComboBox::from_label(format_label)
                    .selected_text(draft.guide_format.label())
                    .show_ui(ui, |ui| {
                        for format in crate::agent_guide::GuideFormat::ALL {
                            ui.selectable_value(&mut draft.guide_format, format, format.label());
                        }
                    });
                ui.checkbox(&mut draft.collaboration, super::i18n::choose(
                    "Incluir roteiro de colaboração",
                    "Include collaboration workflow",
                )).on_hover_text(super::i18n::choose(
                    "Orienta o agente a acompanhar a tarefa, verificar resultados e registrar o progresso conforme suas permissões.",
                    "Guides the agent through tracking a task, checking results and recording progress within its permissions.",
                ));
                ui.add_space(14.0);
                creation_permissions(ui, &mut draft.create_permissions);
                ui.collapsing(tr("Configurações globais do Hub"), |ui| {
                    for &(key, label, _) in HUB_ACTIONS {
                        permission_toggle(ui, &mut draft.hub_permissions, key, label);
                    }
                });
                ui.add_space(14.0);
                ui.label(title(tr("Permissões por projeto"), 16.0));
                if app.projects.is_empty() {
                    muted(ui, tr("Nenhum projeto cadastrado."));
                }
                for project in &app.projects {
                    project_permissions(ui, project, &mut draft.grants);
                    ui.add_space(4.0);
                }
            });
        ui.separator();
        let valid = !draft.label.trim().is_empty();
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(valid, primary_button(tr("Salvar permissões")))
                .clicked()
            {
                action = Some(false);
            }
            let issue = ui.add_enabled(
                valid && draft.enabled,
                egui::Button::new(tr("Salvar e emitir chave")),
            );
            let issue = if exists {
                issue.on_hover_text(tr("Uma chave nova substitui a chave anterior desta conexão."))
            } else {
                issue
            };
            if issue.clicked() {
                action = Some(true);
            }
            if exists
                && ui
                    .button(RichText::new(tr("Revogar conexão")).color(palette::danger()))
                    .clicked()
            {
                draft.enabled = false;
                action = Some(false);
            }
        });
    });
    if let Some(issue_token) = action {
        let connection = app.permissions.draft.take().unwrap();
        let base = app.permissions.base.take();
        app.submit(Job::SaveConnection {
            connection,
            base,
            issue_token,
        });
    } else if !opened {
        app.permissions.draft = None;
        app.permissions.base = None;
    }
}

#[derive(Clone, Copy)]
enum Preset {
    ReadOnly,
    ProjectAndBoard,
    Full,
}

impl Preset {
    const ALL: [Self; 3] = [Self::ReadOnly, Self::ProjectAndBoard, Self::Full];

    fn label(self) -> &'static str {
        match self {
            Self::ReadOnly => "Somente leitura",
            Self::ProjectAndBoard => "Gerenciar ficha e quadro",
            Self::Full => "Acesso total",
        }
    }

    fn keys(self) -> impl Iterator<Item = &'static str> {
        ACTIONS.iter().filter_map(move |&(key, _, read)| {
            let included = match self {
                Self::ReadOnly => read,
                Self::ProjectAndBoard => {
                    !key.starts_with("git.")
                        && !key.starts_with("project.settings.")
                        && key != "guide.update"
                }
                Self::Full => true,
            };
            included.then_some(key)
        })
    }

    fn actions(self) -> Vec<String> {
        self.keys().map(str::to_owned).collect()
    }

    fn matches(self, actions: &[String]) -> bool {
        actions.len() == self.keys().count()
            && self
                .keys()
                .all(|key| actions.iter().any(|action| action == key))
    }
}

fn creation_permissions(ui: &mut Ui, permissions: &mut Option<Vec<String>>) -> egui::Response {
    ui.label(title(tr("Permissões do Hub"), 16.0));
    let mut allowed = permissions.is_some();
    let toggle = ui.checkbox(&mut allowed, tr("Permitir criar projetos"));
    if toggle.changed() {
        *permissions = allowed.then(|| Preset::ProjectAndBoard.actions());
    }
    if let Some(actions) = permissions {
        ui.push_id("mcp-new-project", |ui| {
            permission_panel(
                ui,
                tr("Acesso aos projetos que esta conexão criar"),
                "Apenas criar",
                actions,
            );
        });
    }
    toggle
}

fn project_permissions(ui: &mut Ui, project: &ProjectSummary, grants: &mut Vec<Grant>) {
    ui.push_id(("mcp-project", &project.id), |ui| {
        if let Some(index) = grants
            .iter()
            .position(|grant| grant.project_id == project.id)
        {
            permission_panel(ui, &project.name, "Sem acesso", &mut grants[index].actions);
            if grants[index].actions.is_empty() {
                grants.remove(index);
            }
        } else {
            let mut actions = Vec::new();
            permission_panel(ui, &project.name, "Sem acesso", &mut actions);
            if !actions.is_empty() {
                grants.push(Grant {
                    project_id: project.id.clone(),
                    actions,
                });
            }
        }
    });
}

fn permission_panel(
    ui: &mut Ui,
    label: &str,
    empty_label: &'static str,
    actions: &mut Vec<String>,
) {
    let preset = if actions.is_empty() {
        empty_label
    } else {
        Preset::ALL
            .into_iter()
            .find(|preset| preset.matches(actions))
            .map_or("Personalizado", Preset::label)
    };
    Frame::new()
        .fill(palette::soft())
        .corner_radius(8)
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(title(label, 14.0));
                egui::ComboBox::from_id_salt("permission-preset")
                    .selected_text(tr(preset))
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(preset == empty_label, tr(empty_label))
                            .clicked()
                        {
                            actions.clear();
                        }
                        for candidate in Preset::ALL {
                            let label = candidate.label();
                            if ui.selectable_label(preset == label, tr(label)).clicked() {
                                *actions = candidate.actions();
                            }
                        }
                    });
            });
            ui.collapsing(
                RichText::new(tr("Permissões individuais")).color(palette::accent_blue()),
                |ui| {
                    for &(key, label, _) in ACTIONS {
                        if key == "git.read" {
                            ui.label(title(tr("Repositório de código"), 13.0));
                            muted(ui, super::i18n::choose(
                                "Na aba Git do projeto, escolha “Confiar nesta pasta neste PC” ou “Só nesta sessão” para liberar o clone.",
                                "In the project’s Git tab, select “Trust this folder on this PC” or “Only this session” to allow access to the clone.",
                            ));
                        } else if key == "project.read" {
                            ui.add_space(5.0);
                            ui.label(title(tr("Ficha e quadro"), 13.0));
                        } else if key == "project.settings.read" {
                            ui.add_space(5.0);
                            ui.label(title(tr("Configurações do projeto"), 13.0));
                        }
                        permission_toggle(ui, actions, key, label);
                    }
                },
            );
        });
}

fn permission_toggle(ui: &mut Ui, actions: &mut Vec<String>, key: &str, label: &str) {
    let mut allowed = actions.iter().any(|action| action == key);
    let mut checkbox = ui.checkbox(&mut allowed, tr(label));
    if key == "hub.settings.read" || key == "hub.settings.write" {
        checkbox = checkbox.on_hover_text(super::i18n::choose(
            "Inclui a pasta do banco, a pasta padrão dos projetos e o destino de nuvem para todos os projetos.",
            "Includes the database folder, the default projects folder, and the cloud destination for all projects.",
        ));
    } else if key == "hub.settings.public" {
        checkbox = checkbox.on_hover_text(super::i18n::choose(
            "Com a permissão de configurar o backup, a conexão pode escolher um repositório público. Qualquer pessoa pode ler as fichas, os quadros e os históricos enviados.",
            "With backup configuration access, the connection can select a public repository. Anyone can read the projects, boards and history uploaded there.",
        ));
    } else if key == "project.settings.public" {
        checkbox = checkbox.on_hover_text(super::i18n::choose(
            "Com a permissão de configurar o projeto, a conexão pode definir um repositório público como destino do código.",
            "With project configuration access, the connection can choose a public repository as the code destination.",
        ));
    }
    if checkbox.changed() {
        if allowed {
            actions.push(key.to_owned());
        } else {
            actions.retain(|action| action != key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::TITLE_FAMILY;
    use super::*;

    #[test]
    fn git_permissions_are_distinct_from_board_records_and_read_only_excludes_writes() {
        let git_keys = |preset: Preset| {
            preset
                .keys()
                .filter(|key| key.starts_with("git."))
                .collect::<Vec<_>>()
        };
        assert_eq!(git_keys(Preset::ReadOnly), ["git.read"]);
        assert_eq!(
            git_keys(Preset::Full),
            ["git.read", "git.commit", "git.push"]
        );
        assert!(git_keys(Preset::ProjectAndBoard).is_empty());
        assert!(
            Preset::ReadOnly
                .keys()
                .any(|key| key == "project.settings.read")
        );
        for write in [
            "project.settings.write",
            "project.settings.public",
            "guide.update",
        ] {
            assert!(Preset::Full.keys().any(|key| key == write));
            assert!(!Preset::ReadOnly.keys().any(|key| key == write));
            assert!(!Preset::ProjectAndBoard.keys().any(|key| key == write));
        }
        assert!(Preset::Full.keys().all(|key| !key.starts_with("hub.")));
        assert!(
            Preset::ProjectAndBoard
                .keys()
                .any(|key| key == "commits.create")
        );
    }

    #[test]
    fn empty_hub_can_enable_project_creation_and_display_its_own_access_preset() {
        let ctx = egui::Context::default();
        let mut fonts = egui::FontDefinitions::default();
        let defaults = fonts.families[&egui::FontFamily::Proportional].clone();
        fonts
            .families
            .insert(egui::FontFamily::Name(TITLE_FAMILY.into()), defaults);
        ctx.set_fonts(fonts);
        super::super::i18n::set_english(true);

        let frame = |permissions: &mut Option<Vec<String>>, events| {
            let mut position = egui::Pos2::ZERO;
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let output = ctx.run_ui(input, |ui| {
                position = creation_permissions(ui, permissions).rect.center();
            });
            let labels: Vec<String> = output
                .shapes
                .iter()
                .filter_map(|item| match &item.shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                    _ => None,
                })
                .collect();
            (position, labels)
        };
        let mut permissions = None;
        let (position, labels) = frame(&mut permissions, vec![]);
        assert!(labels.iter().any(|label| label == "Allow project creation"));
        assert!(permissions.is_none());
        let button = |pressed| egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(
            &mut permissions,
            vec![egui::Event::PointerMoved(position), button(true)],
        );
        let (_, labels) = frame(&mut permissions, vec![button(false)]);
        assert_eq!(permissions, Some(Preset::ProjectAndBoard.actions()));
        assert!(
            labels
                .iter()
                .any(|label| label == "Manage project and board")
        );
        for (actions, label) in [
            (vec![], "Create only"),
            (Preset::ReadOnly.actions(), "Read only"),
            (Preset::Full.actions(), "Full access"),
            (vec!["tasks.create".into()], "Custom"),
        ] {
            permissions = Some(actions.clone());
            let (_, labels) = frame(&mut permissions, vec![]);
            assert!(labels.iter().any(|text| text == label), "{labels:?}");
            assert_eq!(permissions.as_deref(), Some(actions.as_slice()));
        }
        frame(&mut permissions, vec![button(true)]);
        frame(&mut permissions, vec![button(false)]);
        assert!(permissions.is_none());
    }
}
