use super::i18n::tr;
use super::palette;
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};

use eframe::egui::{self, Color32, Frame, Margin, RichText, Ui, Vec2};
use serde_json::{Map, Value, json};

use super::{
    HubApp, Job, Project, board, highlight, items, muted, number, panel, primary, primary_button,
    shorten, string, title,
};
use crate::store::Change;

pub(super) struct Editor {
    project: String,
    collection: &'static str,
    id: String,
    original: Value,
    value: Value,
    fresh: bool,
    confirm_delete: bool,
}

impl Editor {
    pub(super) fn new_task(project: &Project, state: &str) -> Self {
        let mut editor = Self::new_record(project, "tasks");
        editor.value = json!({"title":"", "state":state, "priority":2, "order":0, "checklist":[]});
        editor
    }

    fn new_record(project: &Project, collection: &'static str) -> Self {
        let uid = uuid::Uuid::new_v4().simple().to_string();
        let prefix = match collection {
            "tasks" => "tas",
            "versions" => "ver",
            "commits" => "com",
            "notes" => "not",
            "reports" => "rel",
            "agents" => "age",
            "agentUpdates" => "atu",
            _ => "reg",
        };
        Self {
            project: project.id.clone(),
            collection,
            id: format!("{prefix}-{}", &uid[..10]),
            original: Value::Null,
            value: json!({}),
            fresh: true,
            confirm_delete: false,
        }
    }

    pub(super) fn existing(project: &Project, collection: &'static str, value: &Value) -> Self {
        let mut value = value.clone();
        if !value.is_object() {
            value = json!({});
        }
        if collection == "project" && string(&value, "name").is_empty() {
            value["name"] = json!(project.name);
        }
        Self {
            project: project.id.clone(),
            collection,
            id: string(&value, "id").into(),
            original: value.clone(),
            value,
            fresh: false,
            confirm_delete: false,
        }
    }

    fn caption(&self) -> &'static str {
        match self.collection {
            "tasks" => tr("Tarefa"),
            "versions" => tr("Versão"),
            "commits" => tr("Registro de commit"),
            "notes" => tr("Anotação"),
            "reports" => tr("Relato"),
            "agents" => tr("Frente de trabalho"),
            "agentUpdates" => tr("Atualização de agente"),
            "project" => tr("Dados do projeto"),
            _ => tr("Registro"),
        }
    }

    fn change(&self) -> Option<Change> {
        let mut patch = Map::new();
        let mut expected = Map::new();
        for (key, new) in self.value.as_object()? {
            if self.original.get(key) != Some(new) && key != "id" {
                patch.insert(key.clone(), new.clone());
                expected.insert(
                    key.clone(),
                    self.original.get(key).cloned().unwrap_or(Value::Null),
                );
            }
        }
        if patch.is_empty() {
            return None;
        }
        let patch = Value::Object(patch);
        let expected = (!self.fresh).then_some(Value::Object(expected));
        Some(if self.collection == "project" {
            Change::PatchProject { patch, expected }
        } else {
            Change::Upsert {
                collection: self.collection.into(),
                id: self.id.clone(),
                patch,
                expected,
            }
        })
    }

    fn valid(&self) -> bool {
        let label = match self.collection {
            "project" => "name",
            "agents" => "role",
            "agentUpdates" => "text",
            _ => "title",
        };
        !string(&self.value, label).trim().is_empty()
    }
}

pub(super) fn editor(app: &mut HubApp, ctx: &egui::Context) {
    let Some(draft) = app.editor.as_mut() else {
        return;
    };
    let mut open = true;
    let mut save = false;
    let mut delete = false;
    let mut cancel = false;
    let busy = app.editor_saving;
    let publication_enabled = app.binding.publishing();
    let mut window = egui::Window::new(draft.caption())
        .id(egui::Id::new("record-editor"))
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .collapsible(false)
        .default_width(550.0);
    if !busy {
        window = window.open(&mut open);
    }
    window.show(ctx, |ui| {
        ui.set_min_width(400.0);
        if let Some((error, true)) = &app.status {
            ui.colored_label(palette::danger(), super::i18n::message(error).as_ref());
        }
        if !draft.fresh && !draft.id.is_empty() {
            ui.label(RichText::new(&draft.id).small().color(palette::secondary()));
        }
        ui.add_enabled_ui(!busy, |ui| {
            egui::ScrollArea::vertical()
                .max_height(490.0)
                .id_salt((&draft.project, draft.collection, &draft.id))
                .show(ui, |ui| fields(ui, draft, publication_enabled));
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                save = ui
                    .add_enabled(draft.valid(), primary_button(tr("Salvar")))
                    .clicked();
                cancel = ui.button(tr("Cancelar")).clicked();
                if !draft.fresh && draft.collection != "project" {
                    if draft.confirm_delete {
                        delete = ui
                            .add(egui::Button::new(
                                RichText::new(tr("Confirmar exclusão")).color(palette::danger()),
                            ))
                            .clicked();
                    } else if ui
                        .add(egui::Button::new(
                            RichText::new(tr("Excluir…")).color(palette::danger()),
                        ))
                        .clicked()
                    {
                        draft.confirm_delete = true;
                    }
                }
            });
        });
        if busy {
            ui.spinner();
        }
    });
    if save || delete {
        let change = if delete {
            Some(Change::Delete {
                collection: draft.collection.into(),
                id: draft.id.clone(),
            })
        } else {
            draft.change()
        };
        if let Some(change) = change {
            let project = draft.project.clone();
            app.editor_saving = true;
            app.status = None;
            app.submit(Job::Edit {
                project,
                change,
                close_editor: true,
            });
        } else {
            app.editor = None;
        }
    } else if !open || cancel {
        app.editor = None;
    }
}

fn fields(ui: &mut Ui, draft: &mut Editor, publication_enabled: bool) {
    let value = &mut draft.value;
    match draft.collection {
        "tasks" => {
            text_field(ui, value, "title", tr("Título"), 1);
            text_field(ui, value, "description", tr("Descrição"), 3);
            text_field(ui, value, "owner", tr("Responsável"), 1);
            ui.horizontal_wrapped(|ui| {
                let mut state = string(value, "state").to_owned();
                egui::ComboBox::from_id_salt("task-state")
                    .selected_text(
                        board::STATES
                            .iter()
                            .find(|(id, _)| *id == state)
                            .map_or("Status", |(_, name)| tr(name)),
                    )
                    .show_ui(ui, |ui| {
                        for (id, name) in board::STATES {
                            ui.selectable_value(&mut state, id.into(), tr(name));
                        }
                    });
                if state != string(value, "state") {
                    value["state"] = json!(state);
                }
                let mut priority = number(value, "priority");
                egui::ComboBox::from_id_salt("task-priority")
                    .selected_text(format!("{} P{priority}", tr("Prioridade")))
                    .show_ui(ui, |ui| {
                        for rank in 0..=4 {
                            ui.selectable_value(&mut priority, rank, format!("P{rank}"));
                        }
                    });
                if priority != number(value, "priority") {
                    value["priority"] = json!(priority);
                }
                int_field(ui, value, "order", tr("Ordem"));
            });
            text_field(ui, value, "notes", tr("Anotações"), 3);
            checklist(ui, value);
        }
        "versions" => {
            text_field(ui, value, "title", tr("Título"), 1);
            int_field(ui, value, "revision", tr("Revisão"));
            text_field(ui, value, "publication", tr("Publicação"), 1);
            text_field(ui, value, "description", tr("Descrição"), 4);
            text_field(ui, value, "evidence", tr("Evidência"), 2);
        }
        "commits" => {
            text_field(ui, value, "title", tr("Título"), 1);
            text_field(ui, value, "hash", tr("Hash do commit"), 1);
            text_field(ui, value, "description", tr("Descrição"), 4);
            text_field(ui, value, "url", tr("Referência"), 1);
        }
        "notes" => {
            text_field(ui, value, "title", tr("Título"), 1);
            text_field(ui, value, "author", tr("Autor"), 1);
            text_field(ui, value, "text", tr("Anotação"), 8);
        }
        "reports" => {
            text_field(ui, value, "title", tr("Título"), 1);
            text_field(ui, value, "status", "Status", 1);
            text_field(ui, value, "text", tr("Relato"), 8);
            text_field(ui, value, "evidence", tr("Evidência"), 2);
        }
        "agents" => {
            text_field(ui, value, "role", tr("Papel"), 1);
            text_field(ui, value, "title", tr("Título do chat"), 1);
            text_field(ui, value, "taskId", tr("ID da tarefa"), 1);
            text_field(ui, value, "summary", tr("Resumo"), 3);
            text_field(ui, value, "updateText", tr("Atualização"), 7);
        }
        "agentUpdates" => {
            text_field(ui, value, "taskId", tr("ID da tarefa"), 1);
            text_field(ui, value, "text", tr("Atualização"), 7);
        }
        "project" => {
            text_field(ui, value, "name", tr("Nome"), 1);
            let show_game_fields = publication_enabled
                || !string(value, "placeId").is_empty()
                || !string(value, "universeId").is_empty();
            text_field(
                ui,
                value,
                "description",
                if show_game_fields {
                    tr("Descrição do jogo")
                } else {
                    tr("Sobre o projeto")
                },
                4,
            );
            if show_game_fields {
                text_field(ui, value, "publicTitle", tr("Título público"), 1);
                int_field(ui, value, "revision", tr("Revisão"));
                text_field(ui, value, "publication", tr("Estado da versão salva"), 1);
                text_field(ui, value, "placeId", "Place ID", 1);
                text_field(ui, value, "universeId", "Universe ID", 1);
                text_field(ui, value, "releaseDescription", tr("Notas da versão"), 4);
                ui.label(
                    RichText::new(tr("As notas acompanham a descrição no pedido ao Roblox."))
                        .size(12.0)
                        .color(palette::secondary()),
                );
            } else {
                text_field(ui, value, "version", tr("Versão"), 1);
            }
            text_field(
                ui,
                value,
                "canonicalPath",
                if show_game_fields {
                    tr("Caminho do painel original")
                } else {
                    tr("Caminho de referência do projeto")
                },
                1,
            );
            text_field(ui, value, "guide", tr("Guia para agentes"), 8);
        }
        _ => {}
    }
}

fn text_field(ui: &mut Ui, value: &mut Value, key: &str, label: &str, rows: usize) {
    let mut field = string(value, key).to_owned();
    ui.push_id(key, |ui| {
        let label = ui.label(RichText::new(label).small().strong());
        let edit = if rows == 1 {
            egui::TextEdit::singleline(&mut field)
        } else {
            egui::TextEdit::multiline(&mut field).desired_rows(rows)
        };
        let response = ui
            .add(edit.desired_width(f32::INFINITY))
            .labelled_by(label.id);
        if response.changed() {
            value[key] = json!(field);
        }
    });
}

fn int_field(ui: &mut Ui, value: &mut Value, key: &str, label: &str) {
    let mut field = number(value, key);
    ui.horizontal(|ui| {
        let label = ui.label(label);
        if ui
            .add(egui::DragValue::new(&mut field).range(0..=i64::MAX))
            .labelled_by(label.id)
            .changed()
        {
            value[key] = json!(field);
        }
    });
}

fn checklist(ui: &mut Ui, value: &mut Value) {
    ui.add_space(5.0);
    ui.label(RichText::new("Checklist").size(16.0).strong());
    let mut steps = items(value, "checklist").to_vec();
    let mut remove = None;
    for (index, step) in steps.iter_mut().enumerate() {
        ui.push_id(index, |ui| {
            ui.horizontal(|ui| {
                let mut complete = step["done"].as_bool().unwrap_or(false);
                if ui
                    .checkbox(&mut complete, "")
                    .on_hover_text(tr("Marcar item como concluído"))
                    .changed()
                {
                    if !step.is_object() {
                        *step = json!({"text": step.as_str().unwrap_or_default()});
                    }
                    step["done"] = json!(complete);
                    step["state"] = json!(if complete { "done" } else { "pending" });
                }
                let mut text = step
                    .get("text")
                    .and_then(Value::as_str)
                    .or_else(|| step.as_str())
                    .unwrap_or_default()
                    .to_owned();
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut text)
                            .desired_width((ui.available_width() - 95.0).max(80.0))
                            .hint_text(tr("Descrição do item")),
                    )
                    .changed()
                {
                    if !step.is_object() {
                        *step = json!({});
                    }
                    step["text"] = json!(text);
                }
                if ui.small_button(tr("Remover")).clicked() {
                    remove = Some(index);
                }
            });
            if string(step, "state") == "in_progress" {
                ui.label(
                    RichText::new(tr("Em andamento"))
                        .small()
                        .color(palette::accent_blue()),
                );
            }
        });
    }
    if let Some(index) = remove {
        steps.remove(index);
    }
    if ui.small_button(tr("+ Adicionar item")).clicked() {
        steps.push(json!({
            "id": uuid::Uuid::new_v4().to_string(),
            "text":"",
            "done":false,
            "state":"pending"
        }));
    }
    if steps.as_slice() != items(value, "checklist") {
        value["checklist"] = Value::Array(steps);
    }
}

pub(super) fn versions(app: &mut HubApp, ui: &mut Ui, project: &Arc<Project>) {
    page_actions(ui, tr("Versões e commits"), |ui| {
        if ui.button(tr("Abrir Git do projeto")).clicked() {
            app.show_section(super::Section::Git);
        }
        if primary(ui, tr("+ Nova versão")).clicked() {
            app.editor = Some(Editor::new_record(project, "versions"));
        }
    });
    for (collection, caption, empty) in [
        ("versions", tr("Versões"), tr("Nenhuma versão registrada.")),
        (
            "commits",
            tr("Commits registrados"),
            tr("Nenhum commit registrado."),
        ),
    ] {
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut records = items(&project.data, collection).iter().collect::<Vec<_>>();
            section_label(ui, caption, records.len());
            if collection == "versions" {
                records.sort_by_key(|record| std::cmp::Reverse(number(record, "revision")));
            } else {
                if ui.button(tr("Registrar commit existente")).clicked() {
                    app.editor = Some(Editor::new_record(project, "commits"));
                }
                records.reverse();
            }
            if records.is_empty() {
                muted(ui, empty);
            }
            for record in records {
                ui.add_space(3.0);
                ui.separator();
                ui.add_space(3.0);
                record_card(app, ui, project, collection, record);
            }
        });
        ui.add_space(13.0);
    }
}

pub(super) fn records(
    app: &mut HubApp,
    ui: &mut Ui,
    project: &Arc<Project>,
    collection: &'static str,
) {
    let (page, add, empty) = if collection == "notes" {
        (
            tr("Anotações"),
            tr("+ Nova anotação"),
            tr("Nenhuma anotação registrada."),
        )
    } else {
        (
            tr("Relatos dos chats"),
            tr("+ Novo relato"),
            tr("Nenhum relato registrado."),
        )
    };
    page_actions(ui, page, |ui| {
        if primary(ui, add).clicked() {
            app.editor = Some(Editor::new_record(project, collection));
        }
    });
    let entries = items(&project.data, collection);
    if entries.is_empty() {
        panel().show(ui, |ui| muted(ui, empty));
    }
    if collection == "notes" && ui.available_width() >= 760.0 {
        for row in entries.chunks(2) {
            ui.columns(2, |columns| {
                for (ui, record) in columns.iter_mut().zip(row) {
                    panel().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        record_card(app, ui, project, collection, record);
                    });
                }
            });
            ui.add_space(8.0);
        }
    } else {
        for record in entries {
            panel().show(ui, |ui| {
                ui.set_width(ui.available_width());
                record_card(app, ui, project, collection, record);
            });
            ui.add_space(8.0);
        }
    }
}

fn record_card(
    app: &mut HubApp,
    ui: &mut Ui,
    project: &Arc<Project>,
    collection: &'static str,
    record: &Value,
) {
    ui.push_id((collection, string(record, "id")), |ui| {
        ui.horizontal(|ui| {
            if collection == "versions" && record["revision"].is_i64() {
                badge(
                    ui,
                    &board::version(number(record, "revision")),
                    palette::accent_blue(),
                    palette::tone((232, 239, 254), (37, 53, 83)),
                );
            }
            let label_width = (ui.available_width() - 66.0).max(40.0);
            ui.add_sized(
                [label_width, 0.0],
                egui::Label::new(title(string(record, "title"), 16.0)).wrap(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button(tr("Editar")).clicked() {
                    app.editor = Some(Editor::existing(project, collection, record));
                }
            });
        });
        let body = string(
            record,
            if matches!(collection, "versions" | "commits") {
                "description"
            } else {
                "text"
            },
        );
        if body.chars().count() > 350 {
            muted(ui, shorten(body, 237));
            ui.collapsing(tr("Ler completo"), |ui| {
                ui.add(egui::Label::new(body).selectable(true).wrap());
            });
        } else if !body.is_empty() {
            ui.add(egui::Label::new(body).selectable(true).wrap());
        }
        let metadata = match collection {
            "versions" => string(record, "publication"),
            "commits" => string(record, "hash"),
            "notes" => string(record, "author"),
            "reports" => string(record, "status"),
            _ => "",
        };
        let time = string(record, "updatedAt");
        ui.horizontal_wrapped(|ui| {
            if !metadata.is_empty() {
                ui.label(
                    RichText::new(metadata)
                        .small()
                        .color(palette::accent_blue()),
                );
            }
            if !time.is_empty() {
                ui.label(
                    RichText::new(date_label(time))
                        .small()
                        .color(palette::secondary()),
                )
                .on_hover_text(time);
            }
        });
        evidence(app, ui, project, string(record, "evidence"));
        evidence(app, ui, project, string(record, "url"));
    });
}

fn page_actions(ui: &mut Ui, name: &str, actions: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.label(title(name, 32.0));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), actions);
    });
    ui.add_space(13.0);
}

fn section_label(ui: &mut Ui, caption: &str, tally: usize) {
    ui.horizontal(|ui| {
        ui.label(title(caption, 19.0));
        badge(
            ui,
            &tally.to_string(),
            palette::secondary(),
            palette::tone((237, 242, 249), (38, 51, 70)),
        );
    });
}

fn badge(ui: &mut Ui, text: &str, text_color: Color32, fill: Color32) {
    Frame::new()
        .fill(fill)
        .corner_radius(6)
        .inner_margin(Margin::symmetric(7, 3))
        .show(ui, |ui| ui.label(title(text, 12.0).color(text_color)));
}

fn date_label(value: &str) -> String {
    match (value.get(0..4), value.get(5..7), value.get(8..10)) {
        (Some(year), Some(month), Some(day))
            if value.get(4..5) == Some("-") && value.get(7..8) == Some("-") =>
        {
            if super::i18n::english() {
                format!("{year}-{month}-{day}")
            } else {
                format!("{day}/{month}/{year}")
            }
        }
        _ => value.to_owned(),
    }
}

pub(super) fn evidence(app: &mut HubApp, ui: &mut Ui, project: &Arc<Project>, value: &str) {
    if value.is_empty() {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(shorten(value, 150))
                .small()
                .monospace()
                .color(palette::secondary()),
        )
        .on_hover_text(value);
        if ui.small_button(tr("Copiar referência")).clicked() {
            ui.ctx().copy_text(value.into());
        }
        if (!value.contains("://") || value.starts_with("file:///"))
            && ui.small_button(tr("Abrir evidência")).clicked()
        {
            app.submit(Job::OpenEvidence {
                project: project.clone(),
                value: value.into(),
            });
        }
    });
}

pub(super) fn open_evidence(project: &Project, value: &str) -> anyhow::Result<()> {
    let parsed = value
        .trim()
        .strip_prefix("file:///")
        .unwrap_or(value.trim());
    let path = Path::new(parsed);
    anyhow::ensure!(
        is_local_path(path),
        "Use uma referência a um arquivo local."
    );
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        let bases = [
            string(&project.data["project"], "evidenceBase"),
            string(&project.data, "evidenceBase"),
            string(&project.data["project"], "sourcePath"),
            string(&project.data["project"], "canonicalPath"),
        ];
        let base = bases
            .into_iter()
            .find(|base| !base.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| {
                anyhow::anyhow!("Defina a pasta do projeto para abrir referências relativas.")
            })?;
        anyhow::ensure!(
            is_local_path(&base),
            "A pasta de evidências precisa ser local."
        );
        let base = if base.is_file() {
            base.parent().unwrap_or(&base)
        } else {
            &base
        };
        let canonical = base.canonicalize()?;
        let file = base.join(path).canonicalize()?;
        anyhow::ensure!(
            file.starts_with(&canonical),
            "A referência aponta para fora da pasta do projeto."
        );
        file
    };
    anyhow::ensure!(
        path.exists(),
        "A referência não corresponde a um arquivo ou pasta disponível."
    );
    // Select files in Explorer so imported references cannot launch an executable.
    let windows = std::env::var_os("SystemRoot")
        .ok_or_else(|| anyhow::anyhow!("Pasta do Windows indisponível."))?;
    let mut explorer = Command::new(PathBuf::from(windows).join("explorer.exe"));
    if path.is_dir() {
        explorer.arg(&path);
    } else {
        explorer.arg(format!("/select,{}", path.display()));
    }
    explorer.spawn()?;
    Ok(())
}

fn is_local_path(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    match path.components().next() {
        Some(Component::Prefix(prefix)) => {
            matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        }
        _ => true,
    }
}

fn field_display(ui: &mut Ui, value: &Value, key: &str, caption: &str) {
    let value = string(value, key);
    if !value.is_empty() {
        ui.label(RichText::new(caption).small().color(palette::secondary()));
        ui.add(egui::Label::new(value).selectable(true).wrap());
    }
}

pub(super) fn agents(app: &mut HubApp, ui: &mut Ui, project: &Arc<Project>) {
    let dashboard = &project.data["agentDashboard"];
    let snapshot = app
        .live
        .clone()
        .unwrap_or_else(|| dashboard["snapshot"].clone());
    page_actions(ui, tr("Agente"), |ui| {
        if ui.button(tr("+ Nova frente")).clicked() {
            app.editor = Some(Editor::new_record(project, "agents"));
        }
        if primary(ui, tr("+ Registrar atualização")).clicked() {
            let mut editor = Editor::new_record(project, "agentUpdates");
            editor.value["kind"] = json!("manual");
            app.editor = Some(editor);
        }
    });
    if app.binding.tracked() {
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                if app.live.is_some() {
                    badge(
                        ui,
                        tr("Codex conectado"),
                        palette::positive(),
                        palette::tone((227, 246, 238), (29, 63, 54)),
                    );
                } else {
                    badge(
                        ui,
                        tr("Registros salvos"),
                        palette::secondary(),
                        palette::tone((237, 242, 249), (38, 51, 70)),
                    );
                }
                if ui
                    .add_enabled(
                        !app.live_pending,
                        egui::Button::new(tr("Atualizar chats do Codex")),
                    )
                    .clicked()
                {
                    app.refresh_agent_snapshot(project);
                }
                if app.live_pending {
                    ui.spinner();
                }
            });
            if let Some(message) = &app.live_error {
                ui.colored_label(palette::secondary(), super::i18n::message(message).as_ref());
            }
        });
        ui.add_space(13.0);
    } else if let Some(message) = &app.live_error {
        ui.colored_label(palette::secondary(), super::i18n::message(message).as_ref());
    }
    if let Some(task) = board::focus(project) {
        highlight().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(title(tr("Tarefa atual"), 13.0).color(palette::accent_blue()));
            ui.label(title(string(task, "title"), 23.0));
            let steps = items(task, "checklist");
            let done = steps
                .iter()
                .filter(|step| step["done"].as_bool() == Some(true))
                .count();
            if !steps.is_empty() {
                ui.label(
                    RichText::new(if super::i18n::english() {
                        format!("{done} of {} items completed", steps.len())
                    } else {
                        format!("{done} de {} itens concluídos", steps.len())
                    })
                    .size(12.5)
                    .color(palette::secondary()),
                );
                ui.add(
                    egui::ProgressBar::new(done as f32 / steps.len() as f32)
                        .desired_height(8.0)
                        .fill(palette::accent_blue()),
                );
            }
            let current = steps
                .iter()
                .position(|step| string(step, "state") == "in_progress")
                .or_else(|| {
                    steps
                        .iter()
                        .position(|step| step["done"].as_bool() != Some(true))
                });
            for (index, step) in steps.iter().enumerate() {
                let mut checked = step["done"].as_bool().unwrap_or(false);
                let text = string(step, "text");
                let label = if current == Some(index) {
                    RichText::new(format!("{} · {text}", tr("Agora")))
                        .strong()
                        .color(palette::accent_blue())
                } else {
                    RichText::new(text)
                };
                if ui.checkbox(&mut checked, label).changed() {
                    app.submit(Job::Edit {
                        project: project.id.clone(),
                        change: Change::Checklist {
                            task_id: string(task, "id").into(),
                            index,
                            done: checked,
                            expected_text: Some(text.into()),
                        },
                        close_editor: false,
                    });
                }
            }
            if ui.small_button(tr("Editar tarefa e checklist")).clicked() {
                app.editor = Some(Editor::existing(project, "tasks", task));
            }
        });
        ui.add_space(13.0);
    }

    let headline = string(dashboard, "headline");
    let manager_update = string(dashboard, "managerUpdate");
    let threads = items(&snapshot, "threads");
    if !headline.is_empty() || !manager_update.is_empty() || threads.iter().any(is_manager) {
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(title(tr("Gerente do projeto"), 19.0));
            if !headline.is_empty() {
                ui.label(headline);
            }
            if !manager_update.is_empty() {
                ui.collapsing(tr("Última atualização do gerente"), |ui| {
                    ui.add(egui::Label::new(manager_update).selectable(true).wrap());
                });
            }
            for thread in threads.iter().filter(|thread| is_manager(thread)) {
                thread_status(app, ui, thread);
            }
        });
        ui.add_space(13.0);
    }
    let records = items(&project.data, "agents");
    let extra_threads: Vec<_> = threads
        .iter()
        .filter(|thread| {
            !is_manager(thread)
                && !records
                    .iter()
                    .any(|record| string(record, "id") == string(thread, "id"))
        })
        .collect();
    section_label(
        ui,
        tr("Frentes do projeto"),
        records.len() + extra_threads.len(),
    );
    if records.is_empty() && threads.is_empty() {
        muted(ui, tr("Nenhuma frente registrada."));
    }
    if ui.available_width() >= 850.0 {
        for row in records.chunks(2) {
            ui.columns(2, |columns| {
                for (ui, record) in columns.iter_mut().zip(row) {
                    agent_record(app, ui, project, record, threads);
                }
            });
            ui.add_space(9.0);
        }
    } else {
        for record in records {
            agent_record(app, ui, project, record, threads);
            ui.add_space(9.0);
        }
    }
    for thread in extra_threads {
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            thread_status(app, ui, thread);
        });
        ui.add_space(9.0);
    }
    let history = items(&project.data, "agentUpdates");
    panel().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.collapsing(
            format!("{} ({})", tr("Histórico de atualizações"), history.len()),
            |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("agent-history")
                    .max_height(410.0)
                    .show(ui, |ui| {
                        for entry in history.iter().rev() {
                            ui.push_id(string(entry, "id"), |ui| {
                                ui.separator();
                                let author = string(entry, "role");
                                let kind = string(entry, "kind");
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(title(
                                        if author.is_empty() { kind } else { author },
                                        13.0,
                                    ));
                                    let time = string(entry, "updatedAt");
                                    if !time.is_empty() {
                                        ui.label(
                                            RichText::new(date_label(time))
                                                .small()
                                                .color(palette::secondary()),
                                        )
                                        .on_hover_text(time);
                                    }
                                });
                                ui.add(
                                    egui::Label::new(string(entry, "text"))
                                        .wrap()
                                        .selectable(true),
                                );
                            });
                        }
                    });
            },
        );
    });
}

fn agent_record(
    app: &mut HubApp,
    ui: &mut Ui,
    project: &Arc<Project>,
    record: &Value,
    threads: &[Value],
) {
    let id = string(record, "id");
    let thread = threads.iter().find(|thread| string(thread, "id") == id);
    ui.push_id(id, |ui| {
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(title(string(record, "role"), 16.0));
                if ui.small_button(tr("Editar atualização")).clicked() {
                    app.editor = Some(Editor::existing(project, "agents", record));
                }
            });
            field_display(ui, record, "title", "Chat");
            field_display(ui, record, "summary", tr("Resumo"));
            let update = string(record, "updateText");
            if !update.is_empty() {
                ui.collapsing(tr("Atualização salva"), |ui| {
                    ui.add(egui::Label::new(update).selectable(true).wrap());
                });
            }
            if let Some(thread) = thread {
                thread_status(app, ui, thread);
            } else {
                chat_button(app, ui, id);
            }
        });
    });
}

fn is_manager(thread: &Value) -> bool {
    string(thread, "role") == "Gerente"
        || thread["manager"].as_bool() == Some(true)
        || string(thread, "kind") == "manager"
}

fn thread_status(app: &mut HubApp, ui: &mut Ui, thread: &Value) {
    let id = string(thread, "id");
    ui.push_id(id, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(string(thread, "title")).strong());
            let status = match string(thread, "status") {
                "active" | "running" => "Ativo",
                "idle" => "Inativo",
                "interrupted" => "Interrompido",
                "unknown" | "" => "Sem status",
                other => other,
            };
            let (accent, fill) = match status {
                "Ativo" => (
                    palette::positive(),
                    palette::tone((227, 246, 238), (29, 63, 54)),
                ),
                "Interrompido" => (
                    palette::danger(),
                    palette::tone((253, 235, 237), (75, 42, 50)),
                ),
                _ => (
                    palette::secondary(),
                    palette::tone((237, 242, 249), (38, 51, 70)),
                ),
            };
            badge(ui, tr(status), accent, fill);
            chat_button(app, ui, id);
        });
        field_display(ui, thread, "summary", tr("Última atualização"));
        field_display(ui, thread, "lastMessage", tr("Último relato"));
    });
}

fn chat_button(app: &HubApp, ui: &mut Ui, id: &str) {
    if app.binding.tracked()
        && let Some(project) = &app.selected
        && uuid::Uuid::parse_str(id).is_ok()
        && ui.small_button(tr("Abrir chat no Codex")).clicked()
    {
        app.submit(Job::OpenChat(project.clone(), id.into()));
    }
}
