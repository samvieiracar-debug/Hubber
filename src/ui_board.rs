use super::i18n::tr;
use super::palette;
use std::sync::Arc;

use eframe::egui::{self, Button, Color32, Frame, Margin, RichText, Sense, Stroke, Ui};
use serde_json::{Value, json};

use super::data::Editor;
use super::{HubApp, Job, Project, items, muted, number, panel, primary, shorten, string, title};
use crate::store::Change;

pub(super) const STATES: [(&str, &str); 6] = [
    ("active", "Ativa"),
    ("progress", "Em andamento"),
    ("next", "A seguir"),
    ("backlog", "Backlog"),
    ("done", "Concluído"),
    ("phase", "Próxima fase"),
];

const GUTTER: f32 = 12.0;

pub(super) fn version(revision: i64) -> String {
    format!(
        "{}.{:02}",
        1 + revision.div_euclid(100),
        revision.rem_euclid(100)
    )
}

pub(super) fn focus(project: &Project) -> Option<&Value> {
    let tasks = items(&project.data, "tasks");
    let id = string(&project.data["agentDashboard"], "focusTaskId");
    tasks
        .iter()
        .find(|task| !id.is_empty() && string(task, "id") == id)
        .or_else(|| tasks.iter().find(|task| string(task, "state") == "active"))
}

pub(super) fn show(app: &mut HubApp, ui: &mut Ui, project: &Arc<Project>) {
    board_header(app, ui, project);
    if let Some(task) = focus(project) {
        focus_card(app, ui, project, task);
    }

    let tasks = items(&project.data, "tasks");
    let in_state = |state| {
        tasks
            .iter()
            .filter(|task| string(task, "state") == state)
            .count()
    };
    let metadata = &project.data["project"];
    let release = metadata["revision"]
        .as_i64()
        .map(version)
        .or_else(|| {
            metadata["release"]["displayVersion"]
                .as_str()
                .map(str::to_owned)
        })
        .or_else(|| metadata["version"].as_str().map(str::to_owned))
        .unwrap_or_else(|| "—".into());
    let stats = [
        (
            tr("Neste ciclo"),
            (tasks.len() - in_state("phase")).to_string(),
            palette::secondary(),
        ),
        (
            tr("Em andamento"),
            in_state("progress").to_string(),
            palette::accent_blue(),
        ),
        (
            tr("A seguir"),
            in_state("next").to_string(),
            palette::tone((95, 65, 149), (199, 170, 250)),
        ),
        (tr("Última versão"), release, palette::positive()),
    ];
    metrics(ui, &stats);
    ui.add_space(GUTTER);
    let available = ui.available_width();
    let width = ((available - (GUTTER * 4.0)) / 5.0).max(168.0);
    let overflow = width * 5.0 + GUTTER * 4.0 > available + 1.0;
    filters(app, ui, overflow);
    ui.add_space(6.0);

    let query = app.search.trim().to_lowercase();
    let mut filtered: Vec<&Value> = tasks
        .iter()
        .filter(|task| {
            app.priority
                .is_none_or(|priority| number(task, "priority") == priority)
                && (query.is_empty()
                    || ["id", "title", "description", "owner", "notes"]
                        .iter()
                        .any(|key| string(task, key).to_lowercase().contains(&query)))
        })
        .collect();
    filtered.sort_by_key(|task| (number(task, "priority"), number(task, "order")));

    let mut scroll = egui::ScrollArea::horizontal()
        .id_salt("kanban-horizontal")
        .auto_shrink([false, true]);
    if let Some(index) = app.kanban_jump.take()
        && overflow
    {
        scroll = scroll.horizontal_scroll_offset(index as f32 * (width + GUTTER));
    }
    scroll.show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = GUTTER;
        ui.horizontal_top(|ui| {
            for (state, label) in STATES.into_iter().take(5) {
                column(app, ui, project, state, tr(label), &filtered, width);
            }
        });
    });

    ui.add_space(GUTTER + 4.0);
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(tr("Próxima fase"))
                .size(20.0)
                .strong()
                .color(palette::ink()),
        );
        if ui.button(tr("+ Adicionar etapa")).clicked() {
            app.editor = Some(Editor::new_task(project, "phase"));
        }
    });
    let roadmap: Vec<_> = filtered
        .into_iter()
        .filter(|task| string(task, "state") == "phase")
        .collect();
    if roadmap.is_empty() {
        muted(ui, tr("Nenhuma atividade nesta fase."));
    }
    let slots = if ui.available_width() < 700.0 { 2 } else { 4 };
    for row in roadmap.chunks(slots) {
        ui.columns(slots, |columns| {
            for (ui, task) in columns.iter_mut().zip(row) {
                card(app, ui, project, task);
            }
        });
        ui.add_space(4.0);
    }
    let build = items(&project.data, "build");
    if !build.is_empty() {
        ui.add_space(11.0);
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(tr("Checklist de entrega"))
                    .size(17.0)
                    .strong(),
            );
            for step in build {
                ui.horizontal(|ui| {
                    ui.label(string(step, "title"));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let done = step["done"].as_bool().unwrap_or(false);
                        ui.colored_label(
                            if done {
                                palette::positive()
                            } else {
                                palette::accent_blue()
                            },
                            if done {
                                tr("Concluído")
                            } else {
                                tr("Em andamento")
                            },
                        );
                    });
                });
            }
        });
    }
}

fn board_header(app: &mut HubApp, ui: &mut Ui, project: &Project) {
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.label(title(tr("Atividades"), 34.0));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            ui.add_space(1.0);
            if primary(ui, tr("+ Nova tarefa")).clicked() {
                app.editor = Some(Editor::new_task(project, "backlog"));
            }
        });
    });
    ui.add_space(GUTTER);
}

fn focus_card(app: &mut HubApp, ui: &mut Ui, project: &Project, task: &Value) {
    panel()
        .fill(palette::soft_blue())
        .stroke(Stroke::new(1.0, palette::soft_line()))
        .inner_margin(Margin::symmetric(16, 13))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                let (accent, _) = ui.allocate_exact_size(egui::vec2(4.0, 52.0), Sense::hover());
                ui.painter().rect_filled(accent, 2, palette::accent_blue());
                let main_width = (ui.available_width() - 112.0).max(80.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(main_width, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_min_width(main_width);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                title(tr("Atividade em foco"), 12.0).color(palette::accent_blue()),
                            );
                            if let Some((_, label)) = STATES
                                .iter()
                                .find(|(state, _)| *state == string(task, "state"))
                            {
                                ui.label(
                                    RichText::new(tr(label))
                                        .size(12.0)
                                        .color(palette::secondary()),
                                );
                            }
                        });
                        let title = string(task, "title");
                        ui.label(
                            RichText::new(title)
                                .size(20.0)
                                .strong()
                                .color(palette::ink()),
                        )
                        .on_hover_text(title);
                        let description = string(task, "description");
                        if !description.is_empty() {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(shorten(description, 150))
                                        .size(13.0)
                                        .color(palette::secondary()),
                                )
                                .truncate(),
                            )
                            .on_hover_text(description);
                        }
                    },
                );
                if ui
                    .add_sized([103.0, 30.0], Button::new(tr("Abrir tarefa")))
                    .clicked()
                {
                    app.editor = Some(Editor::existing(project, "tasks", task));
                }
            });
        });
    ui.add_space(GUTTER - 4.0);
}

fn metrics(ui: &mut Ui, stats: &[(&str, String, Color32)]) {
    let columns = if ui.available_width() < 590.0 { 2 } else { 4 };
    for row in stats.chunks(columns) {
        ui.columns(columns, |children| {
            for (ui, (label, value, tone)) in children.iter_mut().zip(row) {
                panel()
                    .inner_margin(Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.horizontal(|ui| {
                            let (marker, _) =
                                ui.allocate_exact_size(egui::vec2(6.0, 13.0), Sense::hover());
                            ui.painter().circle_filled(marker.center(), 3.0, *tone);
                            ui.label(
                                RichText::new(tr(label))
                                    .size(12.0)
                                    .color(palette::secondary()),
                            );
                        });
                        ui.label(title(value, 26.0).color(palette::ink()));
                    });
            }
        });
    }
}

fn filters(app: &mut HubApp, ui: &mut Ui, overflow: bool) {
    panel()
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                let search = ui.add(
                    egui::TextEdit::singleline(&mut app.search)
                        .hint_text(tr("Buscar atividade…"))
                        .desired_width(260.0)
                        .margin(Margin::symmetric(9, 6)),
                );
                search.on_hover_text(tr("Busque por título, descrição, responsável ou ID"));
                egui::ComboBox::from_id_salt("priority-filter")
                    .selected_text(app.priority.map_or_else(
                        || tr("Todas as prioridades").into(),
                        |priority| format!("{} P{priority}", tr("Prioridade")),
                    ))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut app.priority, None, tr("Todas as prioridades"));
                        for priority in 0..=4 {
                            ui.selectable_value(
                                &mut app.priority,
                                Some(priority),
                                format!("P{priority}"),
                            );
                        }
                    });
                if (!app.search.is_empty() || app.priority.is_some())
                    && ui.button(tr("Limpar filtros")).clicked()
                {
                    app.search.clear();
                    app.priority = None;
                }
            });
            if overflow {
                ui.horizontal_wrapped(|ui| {
                    ui.label(title(tr("Ir para coluna"), 12.0).color(palette::secondary()));
                    for (index, (_, label)) in STATES.into_iter().take(5).enumerate() {
                        if ui.button(tr(label)).clicked() {
                            app.kanban_jump = Some(index);
                        }
                    }
                });
            }
        });
}

fn column(
    app: &mut HubApp,
    ui: &mut Ui,
    project: &Arc<Project>,
    state: &str,
    label: &str,
    filtered: &[&Value],
    width: f32,
) {
    let tasks: Vec<_> = filtered
        .iter()
        .copied()
        .filter(|task| string(task, "state") == state)
        .collect();
    let is_collapsed = app.collapsed.contains(state);
    let frame = Frame::new()
        .fill(palette::column_fill())
        .stroke(Stroke::new(1.0, palette::border()))
        .corner_radius(10)
        .inner_margin(Margin::same(8));
    ui.allocate_ui_with_layout(
        egui::vec2(width, 0.0),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.set_width(width);
            ui.push_id(state, |ui| {
                let (_, dropped) = ui.dnd_drop_zone::<DragTask, _>(frame, |ui| {
                    ui.set_width(width - 18.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.spacing_mut().button_padding = egui::vec2(3.0, 4.0);
                        let caret = if is_collapsed { "+" } else { "−" };
                        let tone = match state {
                            "active" => palette::tone((181, 82, 34), (253, 175, 125)),
                            "progress" => palette::accent_blue(),
                            "next" => palette::tone((95, 65, 149), (199, 170, 250)),
                            "done" => palette::positive(),
                            _ => palette::secondary(),
                        };
                        let (marker, _) =
                            ui.allocate_exact_size(egui::vec2(7.0, 18.0), Sense::hover());
                        ui.painter().circle_filled(marker.center(), 3.2, tone);
                        let toggle = ui
                            .add(
                                Button::new(
                                    RichText::new(format!("{label} {caret}"))
                                        .size(12.0)
                                        .strong(),
                                )
                                .frame(false)
                                .min_size(egui::vec2(0.0, 27.0)),
                            )
                            .on_hover_text(tr("Recolher ou expandir a coluna"));
                        toggle.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::Button,
                                ui.is_enabled(),
                                format!(
                                    "{} {label}",
                                    if is_collapsed {
                                        tr("Expandir")
                                    } else {
                                        tr("Recolher")
                                    }
                                ),
                            )
                        });
                        if toggle.clicked() {
                            if is_collapsed {
                                app.collapsed.remove(state);
                            } else {
                                app.collapsed.insert(state.into());
                            }
                        }
                        Frame::new()
                            .fill(palette::surface())
                            .corner_radius(5)
                            .inner_margin(Margin::symmetric(4, 1))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(tasks.len().to_string())
                                        .size(10.5)
                                        .strong()
                                        .color(tone),
                                );
                            });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add(
                                    Button::new(
                                        RichText::new("+")
                                            .size(15.0)
                                            .strong()
                                            .color(palette::accent_blue()),
                                    )
                                    .frame(false)
                                    .min_size(egui::vec2(21.0, 26.0)),
                                )
                                .on_hover_text(tr("Adicionar nesta coluna"))
                                .clicked()
                            {
                                app.editor = Some(Editor::new_task(project, state));
                            }
                        });
                    });
                    if !is_collapsed {
                        if tasks.is_empty() {
                            ui.add_space(12.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new(tr("Sem atividades"))
                                        .size(12.0)
                                        .color(palette::secondary()),
                                );
                            });
                            ui.add_space(18.0);
                        }
                        for task in tasks {
                            card(app, ui, project, task);
                        }
                    }
                });
                if let Some(task) = dropped
                    && task.old_state != state
                {
                    move_task(app, project, &task.id, &task.old_state, state);
                }
            });
        },
    );
}

#[derive(Clone)]
struct DragTask {
    id: String,
    old_state: String,
}

fn card(app: &mut HubApp, ui: &mut Ui, project: &Arc<Project>, task: &Value) {
    let id = string(task, "id");
    let response = ui
        .push_id(id, |ui| {
            Frame::new()
                .fill(palette::surface())
                .stroke(Stroke::new(1.0, palette::border()))
                .corner_radius(9)
                .inner_margin(Margin::symmetric(10, 9))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 5.0;
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(id).size(11.0).color(palette::secondary()));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let priority = number(task, "priority");
                            let (fill, foreground) = match priority {
                                0 => (
                                    palette::tone((255, 235, 229), (79, 44, 42)),
                                    palette::tone((150, 48, 33), (255, 171, 147)),
                                ),
                                1 => (
                                    palette::tone((254, 242, 217), (67, 52, 33)),
                                    palette::tone((129, 75, 11), (255, 205, 131)),
                                ),
                                2 => (
                                    palette::tone((233, 240, 255), (41, 57, 84)),
                                    palette::tone((50, 89, 147), (159, 194, 249)),
                                ),
                                _ => (
                                    palette::tone((239, 242, 248), (41, 54, 74)),
                                    palette::tone((80, 97, 120), (192, 205, 223)),
                                ),
                            };
                            Frame::new()
                                .fill(fill)
                                .corner_radius(4)
                                .inner_margin(Margin::symmetric(5, 2))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(format!("P{priority}"))
                                            .small()
                                            .strong()
                                            .color(foreground),
                                    )
                                });
                        });
                    });
                    let title = string(task, "title");
                    ui.add(
                        egui::Label::new(
                            RichText::new(shorten(title, 104))
                                .size(14.0)
                                .strong()
                                .color(palette::ink()),
                        )
                        .wrap(),
                    )
                    .on_hover_text(title);
                    if let description = string(task, "description")
                        && !description.is_empty()
                    {
                        ui.add(
                            egui::Label::new(
                                RichText::new(shorten(description, 72))
                                    .size(12.0)
                                    .color(palette::secondary()),
                            )
                            .wrap(),
                        )
                        .on_hover_text(description);
                    }
                    let checklist = items(task, "checklist");
                    let owner = string(task, "owner");
                    if !checklist.is_empty() || !owner.is_empty() {
                        ui.separator();
                        ui.horizontal_wrapped(|ui| {
                            let checked = checklist
                                .iter()
                                .filter(|item| item["done"].as_bool() == Some(true))
                                .count();
                            if !checklist.is_empty() {
                                ui.label(
                                    RichText::new(format!(
                                        "{checked}/{} {}",
                                        checklist.len(),
                                        tr("itens")
                                    ))
                                    .size(11.0)
                                    .color(
                                        if checked == checklist.len() {
                                            palette::positive()
                                        } else {
                                            palette::secondary()
                                        },
                                    ),
                                );
                            }
                            if !owner.is_empty() {
                                ui.label(
                                    RichText::new(shorten(owner, 16))
                                        .size(11.0)
                                        .color(palette::secondary()),
                                )
                                .on_hover_text(owner);
                            }
                        });
                    }
                })
                .response
                .interact(Sense::click_and_drag())
        })
        .inner;
    response.dnd_set_drag_payload(DragTask {
        id: id.into(),
        old_state: string(task, "state").into(),
    });
    let response = response.on_hover_cursor(egui::CursorIcon::Grab);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            ui.is_enabled(),
            format!("{} {}", tr("Abrir tarefa"), string(task, "title")),
        )
    });
    if response.hovered() || response.has_focus() {
        ui.painter().rect_stroke(
            response.rect,
            9,
            Stroke::new(1.2, palette::accent_blue()),
            egui::StrokeKind::Inside,
        );
    }
    if response.clicked() {
        app.editor = Some(Editor::existing(project, "tasks", task));
    }
    response.context_menu(|ui| {
        if ui.button(tr("Editar tarefa")).clicked() {
            app.editor = Some(Editor::existing(project, "tasks", task));
            ui.close();
        }
        for (state, label) in STATES {
            let old_state = string(task, "state");
            if state != old_state
                && ui
                    .button(format!("{} {}", tr("Mover para"), tr(label)))
                    .clicked()
            {
                move_task(app, project, id, old_state, state);
                ui.close();
            }
        }
    });
}

fn move_task(app: &HubApp, project: &Project, id: &str, previous: &str, state: &str) {
    app.submit(Job::Edit {
        project: project.id.clone(),
        change: Change::Upsert {
            collection: "tasks".into(),
            id: id.into(),
            patch: json!({"state": state}),
            expected: Some(json!({"state": previous})),
        },
        close_editor: false,
    });
}
