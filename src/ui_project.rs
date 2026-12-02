use super::i18n::tr;
use super::palette;
use std::sync::Arc;

use chrono::{DateTime, Local, NaiveDate};
use eframe::egui::{self, Color32, Frame, Margin, RichText, Ui};
use serde_json::Value;

use super::{
    HubApp, Job, board,
    data::{Editor, evidence},
    panel, primary, primary_button, shorten, string, title,
};
use crate::store::Project;

pub(super) fn show(app: &mut HubApp, ui: &mut Ui, project: &Arc<Project>) {
    let metadata = &project.data["project"];
    let linked = app.binding.publishing();
    let is_game = linked
        || !string(metadata, "placeId").is_empty()
        || !string(metadata, "universeId").is_empty();
    page_header(app, ui, project, metadata);
    binding_editor(app, ui.ctx(), project);

    let fields = summary_fields(metadata);
    if !fields.is_empty() {
        field_panel(ui, tr("Resumo"), &fields);
        ui.add_space(11.0);
    }
    if is_game {
        publication(app, ui, project, metadata);
        ui.add_space(11.0);
    }

    let description = string(metadata, "description");
    let guide = string(metadata, "guide");
    let version_notes = string(metadata, "releaseDescription");
    let has_sources = source_paths(project, metadata).next().is_some();
    let has_ids =
        !string(metadata, "placeId").is_empty() || !string(metadata, "universeId").is_empty();
    let extra = [
        ("documentedCapabilities", tr("Funcionalidades documentadas")),
        ("recentWork", tr("Trabalho recente")),
    ];
    let has_extra = extra
        .iter()
        .any(|(key, _)| details_list(project, metadata, key).is_some());

    if fields.is_empty()
        && description.is_empty()
        && guide.is_empty()
        && version_notes.is_empty()
        && !has_sources
        && !has_ids
        && !has_extra
        && !is_game
    {
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(title(tr("Só o nome está cadastrado"), 19.0));
            ui.label(
                RichText::new(tr(
                    "Em Editar dados, você pode adicionar uma descrição e um guia para os agentes.",
                ))
                .color(palette::secondary()),
            );
        });
        return;
    }

    if !description.is_empty() {
        let name = if is_game {
            tr("Descrição do jogo")
        } else {
            tr("Sobre o projeto")
        };
        text_panel(ui, name, description, &project.name);
        ui.add_space(9.0);
    }
    if !version_notes.is_empty() {
        text_panel(ui, tr("Notas da versão"), version_notes, "");
        ui.add_space(9.0);
    }
    if !guide.is_empty() {
        text_panel(ui, tr("Guia para agentes"), guide, "");
        ui.add_space(9.0);
    }
    for (key, name) in extra {
        if let Some(lines) = details_list(project, metadata, key) {
            panel().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(title(name, 17.0));
                for line in lines.iter().filter_map(Value::as_str) {
                    ui.label(format!("• {line}"));
                }
            });
            ui.add_space(9.0);
        }
    }
    if has_sources || has_ids {
        references(app, ui, project, metadata);
    }
    if linked && app.confirm_roblox {
        confirm_publication(app, ui, project, metadata);
    }
}

fn page_header(app: &mut HubApp, ui: &mut Ui, project: &Project, metadata: &Value) {
    use super::i18n::choose as t;
    ui.label(title(tr("Dados do projeto"), 34.0));
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_sized([115.0, 34.0], primary_button(tr("Editar dados")))
            .clicked()
        {
            app.editor = Some(Editor::existing(project, "project", metadata));
        }
        if ui
            .button(t("Configurar repositório", "Configure repository"))
            .clicked()
        {
            super::git_ui::open_code_settings(app, &project.id);
        }
        if ui
            .add_sized(
                [110.0, 34.0],
                egui::Button::new(super::i18n::choose("Integrações", "Integrations")),
            )
            .clicked()
        {
            match crate::arena::local::read(app.settings_store.profile_path(), &project.id) {
                Ok(saved) => {
                    app.binding = saved.clone();
                    app.binding_editor = Some(saved);
                }
                Err(error) => app.status = Some((error.to_string(), true)),
            }
        }
        if ui
            .add_sized(
                [70.0, 34.0],
                egui::Button::new(super::i18n::choose("Pastas", "Folders")),
            )
            .clicked()
        {
            super::preferences::open_project_folders(app, &project.id);
        }
        if ui
            .button(t("Excluir projeto…", "Delete project…"))
            .clicked()
        {
            app.delete_confirmation = Some(crate::store::ProjectSummary {
                id: project.id.clone(),
                name: project.name.clone(),
                revision: project.revision,
            });
        }
    });
    ui.add_space(12.0);
}

fn summary_fields(metadata: &Value) -> Vec<(&'static str, String)> {
    let mut fields = Vec::with_capacity(5);
    let mut field = |key, value: &str| {
        if !value.trim().is_empty() {
            fields.push((key, value.to_owned()));
        }
    };
    if let Some(revision) = metadata["revision"].as_i64() {
        field(tr("Versão"), &board::version(revision));
        field(tr("Revisão"), &revision.to_string());
        field("Estado da versão salva", string(metadata, "publication"));
    } else {
        let release = &metadata["release"];
        let public = string(release, "displayVersion");
        field(
            tr("Versão"),
            if public.is_empty() {
                string(metadata, "version")
            } else {
                public
            },
        );
        field(tr("Versão instalada"), string(release, "version"));
        let date = string(release, "installedOn");
        let date = if date.is_empty() {
            string(metadata, "installedOn")
        } else {
            date
        };
        field(tr("Instalação"), &format_date(date));
        field("Status", string(metadata, "status"));
    }
    fields
}

fn field_panel(ui: &mut Ui, name: &str, fields: &[(&str, String)]) {
    panel().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(title(name, 17.0));
        ui.add_space(4.0);
        field_grid(ui, fields);
    });
}

fn field_grid(ui: &mut Ui, fields: &[(&str, String)]) {
    let cols = if ui.available_width() >= 600.0 {
        fields.len().min(4)
    } else {
        fields.len().min(2)
    };
    if cols == 0 {
        return;
    }
    for group in fields.chunks(cols) {
        ui.columns(cols, |columns| {
            for (ui, (caption, value)) in columns.iter_mut().zip(group) {
                ui.label(
                    RichText::new(tr(caption))
                        .size(12.0)
                        .color(palette::secondary()),
                );
                let (value, detail) = if *caption == "Estado da versão salva" {
                    value
                        .split_once(" · ")
                        .map_or((value.as_str(), None), |(value, detail)| {
                            (value, Some(detail))
                        })
                } else {
                    (value.as_str(), None)
                };
                ui.add(
                    egui::Label::new(title(value, 15.0).color(palette::ink()))
                        .selectable(true)
                        .wrap(),
                );
                if let Some(detail) = detail {
                    ui.add(
                        egui::Label::new(
                            RichText::new(detail).size(12.0).color(palette::secondary()),
                        )
                        .selectable(true)
                        .wrap(),
                    );
                }
            }
        });
    }
}

fn text_panel(ui: &mut Ui, name: &str, text: &str, project_name: &str) {
    panel().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(title(name, 17.0));
        let first = text
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty() && !line.eq_ignore_ascii_case(project_name))
            .unwrap_or(text);
        if text.chars().count() > 235 {
            ui.add(
                egui::Label::new(shorten(first, 180))
                    .selectable(true)
                    .wrap(),
            );
            egui::CollapsingHeader::new(tr("Ler texto completo"))
                .id_salt(name)
                .show(ui, |ui| {
                    ui.add(egui::Label::new(text).selectable(true).wrap());
                });
        } else {
            ui.add(egui::Label::new(text).selectable(true).wrap());
        }
    });
}

fn publication(app: &mut HubApp, ui: &mut Ui, project: &Project, metadata: &Value) {
    panel().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let left = (ui.available_width() - 195.0).max(145.0);
            ui.allocate_ui(egui::vec2(left, 0.0), |ui| {
                ui.set_min_width(left);
                ui.label(title(tr("Publicação no Roblox"), 17.0));
            });
            if ui.add_enabled(app.binding.publishing() && !app.roblox_pending, primary_button(tr("Solicitar atualização…")).min_size(egui::vec2(186.0, 32.0))).clicked() {
                app.confirm_roblox = true;
            }
        });
        let public_title = string(metadata, "publicTitle");
        if !public_title.is_empty() {
            ui.label(RichText::new(tr("Título público")).size(12.0).color(palette::secondary()));
            ui.add(egui::Label::new(title(public_title, 15.0)).selectable(true).wrap());
        }
        let request = &project.data["project"]["lastRobloxRequest"];
        let status = string(request, "status");
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(tr("Última solicitação")).size(12.0).color(palette::secondary()));
            let (label, tone, fill) = request_state(status);
            Frame::new().fill(fill).corner_radius(6).inner_margin(Margin::symmetric(7, 3)).show(ui, |ui| {
                ui.label(title(label, 12.0).color(tone));
            });
            let date = format_date(string(request, "requestedAt"));
            if !date.is_empty() {
                ui.label(RichText::new(date).size(12.0).color(palette::secondary()));
            }
            if app.roblox_pending {
                ui.spinner();
            }
        });
        let metadata_status = string(metadata, "publicMetadataStatus");
        let error = string(request, "error");
        let warning = request["resumeWarning"].as_bool() == Some(true);
        if matches!(status, "blocked" | "send_failed") && !error.trim().is_empty() {
            ui.add(egui::Label::new(RichText::new(shorten(error.trim(), 180)).size(13.0).color(palette::ink())).wrap());
        }
        if !metadata_status.is_empty() || !error.is_empty() || warning {
            ui.collapsing(tr("Detalhes da publicação"), |ui| {
                if !metadata_status.is_empty() {
                    ui.add(egui::Label::new(metadata_status).selectable(true).wrap());
                }
                if !error.is_empty() {
                    ui.add(egui::Label::new(error).selectable(true).wrap());
                }
                if warning {
                    ui.label(tr("O pedido foi enfileirado, mas o chat pode precisar ser aberto manualmente."));
                }
            });
        }
    });
}

fn request_state(state: &str) -> (&str, Color32, Color32) {
    match state {
        "blocked" => (
            tr("Bloqueada"),
            palette::danger(),
            palette::tone((251, 229, 232), (77, 42, 50)),
        ),
        "send_failed" => (
            tr("Falhou no envio"),
            palette::danger(),
            palette::tone((251, 229, 232), (77, 42, 50)),
        ),
        "completed" => (
            tr("Confirmada"),
            palette::positive(),
            palette::tone((228, 246, 236), (28, 64, 51)),
        ),
        "queued" => (
            tr("Enfileirada"),
            palette::accent_blue(),
            palette::tone((229, 236, 255), (41, 55, 85)),
        ),
        "sending" | "prepared" => (
            tr("Em envio"),
            palette::accent_blue(),
            palette::tone((229, 236, 255), (41, 55, 85)),
        ),
        "" => (
            tr("Nenhuma registrada"),
            palette::secondary(),
            palette::tone((237, 242, 249), (38, 51, 70)),
        ),
        other => (
            other,
            palette::secondary(),
            palette::tone((237, 242, 249), (38, 51, 70)),
        ),
    }
}

fn confirm_publication(app: &mut HubApp, ui: &mut Ui, project: &Arc<Project>, metadata: &Value) {
    let mut confirm = false;
    let mut cancel = false;
    let modal = egui::Modal::new(egui::Id::new("confirm-roblox")).show(ui.ctx(), |ui| {
        ui.set_width(400.0);
        ui.heading(tr("Encaminhar ao chat gerente?"));
        ui.label(tr(
            "O Codex vai receber o título, a descrição e as notas da versão salvos no projeto.",
        ));
        ui.monospace(format!(
            "Place ID {} · Universe ID {}",
            app.binding.place, app.binding.universe
        ));
        ui.monospace(format!(
            "{} {}",
            super::i18n::choose("Chat gerente", "Manager chat"),
            app.binding.manager
        ));
        let public_title = string(metadata, "publicTitle");
        if !public_title.is_empty() {
            ui.add(egui::Label::new(title(public_title, 15.0)).wrap());
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            confirm = primary(ui, tr("Encaminhar pedido")).clicked();
            cancel = ui.button(tr("Cancelar")).clicked();
        });
    });
    if confirm || cancel || modal.should_close() {
        app.confirm_roblox = false;
    }
    if confirm {
        app.roblox_pending = true;
        app.submit(Job::RequestRoblox(project.clone(), app.binding.clone()));
    }
}

fn details_list<'a>(
    project: &'a Project,
    metadata: &'a Value,
    key: &str,
) -> Option<&'a Vec<Value>> {
    metadata
        .get(key)
        .or_else(|| project.data.get(key))
        .and_then(Value::as_array)
        .filter(|list| !list.is_empty())
}

fn source_paths<'a>(
    project: &'a Project,
    metadata: &'a Value,
) -> impl Iterator<Item = (&'a str, &'a str)> {
    [
        (tr("Painel original"), "canonicalPath"),
        (tr("Código-fonte"), "sourcePath"),
        (tr("Instalador"), "installerPath"),
        (tr("Pasta de evidências"), "evidenceBase"),
    ]
    .into_iter()
    .map(|(label, key)| (label, string(metadata, key)))
    .chain(
        metadata
            .get("sources")
            .or_else(|| project.data.get("sources"))
            .and_then(Value::as_object)
            .into_iter()
            .flat_map(|paths| {
                paths.iter().filter_map(|(key, path)| {
                    let caption = match key.as_str() {
                        "readme" => tr("Documentação"),
                        "saveSource" => tr("Código da seleção do save"),
                        "installer" => tr("Instalador"),
                        key => key,
                    };
                    Some((caption, path.as_str()?))
                })
            }),
    )
    .filter(|(_, path)| !path.is_empty())
}

fn references(app: &mut HubApp, ui: &mut Ui, project: &Arc<Project>, metadata: &Value) {
    panel().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(title(tr("Referências do projeto"), 17.0));
        let ids: Vec<_> = [
            ("Place ID", string(metadata, "placeId")),
            ("Universe ID", string(metadata, "universeId")),
        ]
        .into_iter()
        .filter(|(_, value)| !value.is_empty())
        .collect();
        if !ids.is_empty() {
            ui.columns(ids.len(), |columns| {
                for (ui, &(name, value)) in columns.iter_mut().zip(&ids) {
                    ui.label(RichText::new(name).size(12.0).color(palette::secondary()));
                    ui.horizontal_wrapped(|ui| {
                        ui.add(egui::Label::new(RichText::new(value).monospace()).selectable(true));
                        let copy = ui.small_button(tr("Copiar"));
                        copy.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::Button,
                                ui.is_enabled(),
                                format!("{} {name}", tr("Copiar")),
                            )
                        });
                        if copy.clicked() {
                            ui.ctx().copy_text(value.to_owned());
                        }
                    });
                }
            });
            ui.add_space(7.0);
        }
        for (caption, path) in source_paths(project, metadata) {
            ui.push_id((caption, path), |ui| {
                ui.label(title(caption, 13.0));
                evidence(app, ui, project, path);
            });
        }
    });
}

fn format_date(value: &str) -> String {
    if let Ok(date) = DateTime::parse_from_rfc3339(value) {
        date.with_timezone(&Local)
            .format(super::i18n::choose("%d/%m/%Y, %H:%M", "%Y-%m-%d, %H:%M"))
            .to_string()
    } else if let Ok(date) = NaiveDate::parse_from_str(value, "%Y-%m-%d") {
        date.format(super::i18n::choose("%d/%m/%Y", "%Y-%m-%d"))
            .to_string()
    } else {
        value.to_owned()
    }
}

fn binding_editor(app: &mut HubApp, ctx: &egui::Context, project: &Project) {
    use super::i18n::choose as t;
    let Some(draft) = app.binding_editor.as_mut() else {
        return;
    };
    let mut open = true;
    let mut save = false;
    let mut disable = false;
    egui::Window::new(t(
        "Integrações locais do projeto",
        "Local project integrations",
    ))
    .id("project-integrations".into())
    .open(&mut open)
    .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
    .collapsible(false)
    .default_width(520.0)
    .show(ctx, |ui| {
        ui.label(t("Acompanhamento de chats do Codex", "Codex chat tracking"));
        ui.label(t(
            "Selecione a pasta de trabalho usada pelos chats deste projeto neste PC.",
            "Choose the working directory used by this project’s chats on this PC.",
        ));
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut draft.workspace)
                    .desired_width(340.0)
                    .hint_text(t("Pasta de trabalho", "Working directory")),
            );
            #[cfg(windows)]
            if ui.button(t("Escolher…", "Browse…")).clicked()
                && let Some(path) = rfd::FileDialog::new().pick_folder()
            {
                draft.workspace = path.display().to_string();
            }
        });
        ui.separator();
        ui.label(t(
            "Publicação no Roblox pelo chat gerente (opcional)",
            "Roblox publishing via a manager chat (optional)",
        ));
        for (label, field) in [
            (
                t("UUID do chat gerente", "Manager chat UUID"),
                &mut draft.manager,
            ),
            ("Place ID", &mut draft.place),
            ("Universe ID", &mut draft.universe),
        ] {
            let caption = ui.label(label);
            ui.add(egui::TextEdit::singleline(field).desired_width(420.0))
                .labelled_by(caption.id);
        }
        if let Some((error, true)) = &app.status {
            ui.colored_label(palette::danger(), super::i18n::message(error).as_ref());
        }
        ui.horizontal(|ui| {
            save = ui
                .add(primary_button(t("Salvar neste PC", "Save on this PC")))
                .clicked();
            if app.binding.tracked() {
                disable = ui
                    .button(t("Desativar integração", "Disable integration"))
                    .clicked();
            }
        });
    });
    if save || disable {
        let selected = if disable {
            Default::default()
        } else {
            draft.clone()
        };
        match crate::arena::local::save(
            app.settings_store.profile_path(),
            &project.id,
            &app.binding,
            &selected,
        ) {
            Ok(binding) => {
                app.binding = binding;
                app.live_pending = false;
                app.live = None;
                app.live_error = None;
                app.live_refresh = None;
                app.confirm_roblox = false;
                app.status = Some((
                    t("Integração local salva.", "Local integration saved.").into(),
                    false,
                ));
                open = false;
            }
            Err(error) => {
                app.status = Some((error.to_string(), true));
            }
        }
    }
    if !open {
        app.binding_editor = None;
    }
}
