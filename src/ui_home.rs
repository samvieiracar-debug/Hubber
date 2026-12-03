use super::i18n::{choose as t, tr};
use super::palette;
use super::{
    HubApp, Section, board, items, number, preferences, primary_button, shorten, string, title,
};
use crate::settings::ProjectOrder;
use crate::store::{Project, ProjectSummary};
use eframe::egui::{
    self, Color32, Frame, Label, Margin, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Ui,
};
use std::{cmp::Reverse, collections::HashMap};

#[derive(Clone)]
pub(super) struct ProjectPreview {
    pub(super) revision: i64,
    category: String,
    description: String,
    release: String,
    focus: String,
    status: String,
    tasks: usize,
    active: usize,
}

#[cfg(test)]
mod tests {
    use super::super::{TITLE_FAMILY, i18n};
    use super::*;

    #[test]
    fn home_translates_controls_but_preserves_a_project_named_like_a_label() {
        let ctx = egui::Context::default();
        let mut fonts = egui::FontDefinitions::default();
        let defaults = fonts.families[&egui::FontFamily::Proportional].clone();
        fonts
            .families
            .insert(egui::FontFamily::Name(TITLE_FAMILY.into()), defaults);
        ctx.set_fonts(fonts);
        let project = ProjectSummary {
            id: "demo".into(),
            name: "Versões".into(),
            revision: 1,
        };
        for (english, heading, action, menu) in [
            (true, "Your projects", "Open dashboard", "Open in"),
            (false, "Seus projetos", "Abrir painel", "Abrir em"),
        ] {
            i18n::set_english(english);
            let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                intro(ui, 1, 2);
                project_card(ui, &project, None, false, false);
                project_row(ui, &project, None);
            });
            let labels: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|item| {
                    if let egui::Shape::Text(text) = &item.shape {
                        Some(text.galley.text())
                    } else {
                        None
                    }
                })
                .collect();
            assert!(
                labels.contains(&heading) && labels.contains(&action) && labels.contains(&menu),
                "{labels:?}"
            );
            assert!(labels.contains(&"Versões"), "{labels:?}");
        }
    }

    #[test]
    fn project_order_keeps_registration_order_and_sorts_by_name_or_activity() {
        let make = |id: &str, name: &str| ProjectSummary {
            id: id.into(),
            name: name.into(),
            revision: 1,
        };
        let z = make("z", "Zebra");
        let a = make("a", "abelha");
        let b = make("b", "Beija-flor");
        let project = Project {
            id: "z".into(),
            name: z.name.clone(),
            revision: 1,
            data: serde_json::json!({"tasks": [{"state":"progress"}]}),
        };
        let previews = HashMap::from([("z".to_owned(), ProjectPreview::from_project(&project))]);
        let mut entries = [&z, &a, &b];
        order_projects(&mut entries, ProjectOrder::Added, &previews);
        assert_eq!(entries.map(|project| project.id.as_str()), ["z", "a", "b"]);
        order_projects(&mut entries, ProjectOrder::Name, &previews);
        assert_eq!(entries.map(|project| project.id.as_str()), ["a", "b", "z"]);
        order_projects(&mut entries, ProjectOrder::Active, &previews);
        assert_eq!(entries.map(|project| project.id.as_str()), ["z", "a", "b"]);
    }
}

impl ProjectPreview {
    pub(super) fn from_project(project: &Project) -> Self {
        let data = &project.data;
        let details = &data["project"];
        let tasks = items(data, "tasks");
        let category = if !string(details, "placeId").is_empty() {
            "Jogo Roblox"
        } else {
            ""
        };
        let release = if details["revision"].is_i64() {
            board::version(number(details, "revision"))
        } else {
            let display = string(&details["release"], "displayVersion");
            if display.is_empty() {
                string(&details["release"], "version").into()
            } else {
                display.into()
            }
        };
        let focus = board::focus(project).map_or("", |task| string(task, "title"));
        Self {
            revision: project.revision,
            category: category.to_owned(),
            description: shorten(
                string(details, "description")
                    .lines()
                    .map(str::trim)
                    .find(|line| !line.is_empty() && !line.eq_ignore_ascii_case(&project.name))
                    .unwrap_or_default(),
                108,
            ),
            release,
            focus: focus.to_owned(),
            status: string(details, "status").to_owned(),
            tasks: tasks.iter().filter(|task| task["state"] != "phase").count(),
            active: tasks
                .iter()
                .filter(|task| task["state"] == "progress")
                .count(),
        }
    }
}

pub(super) fn show(app: &mut HubApp, ui: &mut Ui) {
    intro(
        ui,
        app.projects.len(),
        app.previews.values().map(|preview| preview.active).sum(),
    );
    ui.add_space(16.0);
    ui.horizontal(|ui| {
        let label = ui.label(title(tr("Buscar projeto"), 13.0).color(palette::ink()));
        ui.scope(|ui| {
            ui.visuals_mut().widgets.inactive.bg_stroke =
                Stroke::new(1.0, palette::tone((119, 136, 159), (109, 128, 155)));
            ui.add_sized(
                [ui.available_width().min(235.0), 34.0],
                egui::TextEdit::singleline(&mut app.project_filter)
                    .hint_text(tr("Nome do projeto")),
            )
            .labelled_by(label.id);
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add_sized([128.0, 34.0], primary_button(tr("+ Novo projeto")))
                .clicked()
            {
                app.new_project = Some(String::new());
            }
        });
    });
    ui.add_space(8.0);
    let mut prefs = app.preferences.saved.clone();
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(&mut prefs.project_list, false, t("Cartões", "Cards"));
        ui.selectable_value(&mut prefs.project_list, true, t("Lista", "List"));
        ui.separator();
        let label = ui.label(t("Ordenar por", "Sort by"));
        egui::ComboBox::from_id_salt("project-sort")
            .selected_text(order_label(prefs.project_order))
            .show_ui(ui, |ui| {
                for order in [
                    ProjectOrder::Added,
                    ProjectOrder::Name,
                    ProjectOrder::Active,
                ] {
                    ui.selectable_value(&mut prefs.project_order, order, order_label(order));
                }
            })
            .response
            .labelled_by(label.id);
    });
    if prefs != app.preferences.saved {
        preferences::persist(app, prefs);
    }
    ui.add_space(12.0);
    let query = app.project_filter.trim().to_lowercase();
    let mut visible: Vec<_> = app
        .projects
        .iter()
        .filter(|project| query.is_empty() || project.name.to_lowercase().contains(&query))
        .collect();
    if visible.is_empty() {
        ui.label(
            RichText::new(if query.is_empty() {
                tr("Nenhum projeto cadastrado")
            } else {
                tr("Nenhum projeto encontrado")
            })
            .color(palette::secondary()),
        );
        return;
    }
    order_projects(
        &mut visible,
        app.preferences.saved.project_order,
        &app.previews,
    );
    if app.preferences.saved.project_list {
        let mut open = None;
        for project in visible {
            if let Some(section) = project_row(ui, project, app.previews.get(&project.id)) {
                open = Some((project.id.clone(), section));
            }
            ui.add_space(5.0);
        }
        if let Some((id, section)) = open {
            app.open_project_section(id, section);
        }
        return;
    }
    let columns = match ui.available_width() {
        width if width >= 940.0 => 3,
        width if width >= 600.0 => 2,
        _ => 1,
    };
    let compact = columns < 3;
    let mut open = None;
    for row in visible.chunks(columns) {
        let remove_empty_space = compact && row.len() == 1;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = 15.0;
            ui.columns(columns, |columns| {
                for (project, column) in row.iter().zip(columns) {
                    if project_card(
                        column,
                        project,
                        app.previews.get(&project.id),
                        compact,
                        remove_empty_space,
                    ) {
                        open = Some(project.id.clone());
                    }
                }
            });
        });
        ui.add_space(12.0);
    }
    if let Some(id) = open {
        app.open_project(id);
    }
}

fn order_label(order: ProjectOrder) -> &'static str {
    match order {
        ProjectOrder::Added => t("Ordem de cadastro", "Order added"),
        ProjectOrder::Name => t("Nome", "Name"),
        ProjectOrder::Active => t("Atividades em andamento", "Active tasks"),
    }
}

fn order_projects(
    projects: &mut [&ProjectSummary],
    order: ProjectOrder,
    previews: &HashMap<String, ProjectPreview>,
) {
    match order {
        ProjectOrder::Added => {}
        ProjectOrder::Name => projects.sort_by_cached_key(|project| project.name.to_lowercase()),
        ProjectOrder::Active => projects.sort_by_cached_key(|project| {
            let active = previews
                .get(&project.id)
                .map_or(0, |preview| preview.active);
            (Reverse(active), project.name.to_lowercase())
        }),
    }
}

fn project_row(
    ui: &mut Ui,
    project: &ProjectSummary,
    preview: Option<&ProjectPreview>,
) -> Option<Section> {
    ui.push_id(&project.id, |ui| {
        let mut target = None;
        super::panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                ui.menu_button(t("Abrir em", "Open in"), |ui| {
                    for section in [
                        Section::Board,
                        Section::Project,
                        Section::Git,
                        Section::Versions,
                        Section::ProjectBackup,
                    ] {
                        if ui.button(section.title()).clicked() {
                            target = Some(section);
                            ui.close();
                        }
                    }
                });
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    let name = ui.add(
                        egui::Button::new(title(&project.name, 17.0).color(palette::ink()))
                            .truncate(),
                    );
                    if name.on_hover_text(&project.name).clicked() {
                        target = Some(Section::Board);
                    }
                    if let Some(preview) = preview {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(task_count(preview.tasks))
                                    .color(palette::secondary()),
                            );
                            if preview.active > 0 {
                                ui.label(
                                    RichText::new(format!(
                                        "{} {}",
                                        preview.active,
                                        t("em andamento", "in progress")
                                    ))
                                    .color(palette::accent_blue()),
                                );
                            }
                            if !preview.release.is_empty() {
                                ui.label(
                                    RichText::new(&preview.release).color(palette::secondary()),
                                );
                            }
                        });
                    }
                });
            });
            if let Some(preview) = preview
                && [&preview.description, &preview.focus, &preview.status]
                    .iter()
                    .any(|value| !value.is_empty())
            {
                egui::CollapsingHeader::new(t("Detalhes", "Details"))
                    .id_salt("project-details")
                    .show(ui, |ui| {
                        if !preview.description.is_empty() {
                            ui.label(&preview.description);
                        }
                        if !preview.status.is_empty() {
                            ui.label(&preview.status);
                        }
                        if !preview.focus.is_empty() {
                            ui.label(title(tr("Atividade em foco"), 12.5));
                            ui.label(&preview.focus);
                        }
                    });
            }
        });
        target
    })
    .inner
}

fn task_count(tasks: usize) -> String {
    match tasks {
        0 => tr("Sem atividades").into(),
        1 => tr("1 atividade").into(),
        count => format!("{count} {}", tr("atividades")),
    }
}

fn intro(ui: &mut Ui, projects: usize, active: usize) {
    let width = ui.available_width();
    let art = width > 680.0;
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(width, if art { 154.0 } else { 113.0 }),
        Sense::hover(),
    );
    let painter = ui.painter();
    painter.rect_filled(rect, 19, Color32::from_rgb(18, 33, 64));
    if art {
        draw_overview(painter, rect);
    }
    let mut content = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(
                rect.min + egui::vec2(27.0, if art { 27.0 } else { 13.0 }),
                rect.max - egui::vec2(if art { 238.0 } else { 24.0 }, 20.0),
            ))
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    content.label(title(tr("Seus projetos"), if art { 39.0 } else { 33.0 }).color(Color32::WHITE));
    content.add_space(if art { 8.0 } else { 3.0 });
    let project_count = if projects == 1 {
        tr("1 projeto").into()
    } else {
        format!("{projects} {}", tr("projetos"))
    };
    let activity_count = if active == 1 {
        tr("1 atividade em andamento").into()
    } else {
        format!("{active} {}", tr("atividades em andamento"))
    };
    content.label(
        RichText::new(format!("{project_count}  ·  {activity_count}"))
            .size(15.0)
            .color(Color32::from_rgb(188, 207, 238)),
    );
}

fn draw_overview(painter: &egui::Painter, rect: Rect) {
    let center = Pos2::new(rect.right() - 114.0, rect.center().y);
    let halo = Color32::from_rgb(43, 68, 118);
    for radius in [54.0, 70.0] {
        painter.circle_stroke(center, radius, Stroke::new(1.0, halo));
    }
    for (dx, dy) in [(-62.0, -33.0), (52.0, -48.0), (58.0, 40.0), (-47.0, 51.0)] {
        painter.circle_filled(
            center + egui::vec2(dx, dy),
            2.4,
            Color32::from_rgb(123, 156, 224),
        );
    }
    for (dx, dy, color) in [
        (19.0, -19.0, Color32::from_rgb(44, 63, 107)),
        (-12.0, -1.0, Color32::from_rgb(49, 78, 140)),
        (10.0, 19.0, Color32::from_rgb(53, 87, 164)),
    ] {
        let tile = Rect::from_center_size(center + egui::vec2(dx, dy), egui::vec2(74.0, 36.0));
        painter.rect_filled(tile, 7, color);
        painter.rect_stroke(
            tile,
            7,
            Stroke::new(1.0, Color32::from_rgb(97, 133, 208)),
            StrokeKind::Inside,
        );
        painter.rect_filled(
            Rect::from_min_size(tile.min + egui::vec2(9.0, 10.0), egui::vec2(12.0, 12.0)),
            3,
            Color32::from_rgb(155, 183, 255),
        );
        for width in [31.0, 20.0].into_iter().enumerate() {
            let start = tile.min + egui::vec2(27.0, 13.0 + width.0 as f32 * 8.0);
            painter.line_segment(
                [start, start + egui::vec2(width.1, 0.0)],
                Stroke::new(1.4, Color32::from_rgb(168, 192, 248)),
            );
        }
    }
}

fn project_card(
    ui: &mut Ui,
    project: &ProjectSummary,
    preview: Option<&ProjectPreview>,
    compact: bool,
    remove_empty_space: bool,
) -> bool {
    let (accent, tint) = match project.id.bytes().fold(0usize, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(byte as usize)
    }) % 4
    {
        0 => (
            palette::accent_blue(),
            palette::tone((230, 237, 255), (40, 55, 92)),
        ),
        1 => (
            palette::tone((106, 65, 155), (204, 175, 250)),
            palette::tone((242, 232, 253), (55, 41, 77)),
        ),
        2 => (
            palette::tone((11, 109, 100), (124, 223, 201)),
            palette::tone((224, 247, 240), (29, 62, 60)),
        ),
        _ => (
            palette::tone((54, 95, 141), (160, 201, 245)),
            palette::tone((231, 240, 251), (37, 56, 80)),
        ),
    };
    ui.push_id(&project.id, |ui| {
        Frame::new()
            .fill(palette::surface())
            .stroke(Stroke::new(1.0, palette::border()))
            .corner_radius(16)
            .inner_margin(Margin::same(if compact { 14 } else { 17 }))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if compact {
                    ui.spacing_mut().item_spacing.y = 5.0;
                }
                ui.horizontal(|ui| {
                    let (icon, _) = ui.allocate_exact_size(egui::vec2(44.0, 44.0), Sense::hover());
                    ui.painter().rect_filled(icon, 11, tint);
                    let initials: String = project
                        .name
                        .split_whitespace()
                        .filter_map(|word| word.chars().next())
                        .take(2)
                        .flat_map(char::to_uppercase)
                        .collect();
                    ui.painter().text(
                        icon.center(),
                        egui::Align2::CENTER_CENTER,
                        initials,
                        egui::FontId::proportional(15.0),
                        accent,
                    );
                    if let Some(preview) = preview {
                        if !preview.category.is_empty() {
                            ui.label(
                                RichText::new(tr(&preview.category))
                                    .size(12.0)
                                    .color(palette::secondary()),
                            );
                        }
                        if !preview.release.is_empty() {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    Frame::new()
                                        .fill(tint)
                                        .corner_radius(6)
                                        .inner_margin(Margin::symmetric(7, 4))
                                        .show(ui, |ui| {
                                            ui.label(title(&preview.release, 12.0).color(accent));
                                        });
                                },
                            );
                        }
                    }
                });
                ui.add_space(8.0);
                ui.add(Label::new(title(&project.name, 21.0).color(palette::ink())).truncate());
                let description = preview.map_or("", |item| item.description.as_str());
                if !remove_empty_space || !description.is_empty() {
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), 39.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_min_height(39.0);
                            if !description.is_empty() {
                                ui.add(
                                    Label::new(
                                        RichText::new(description)
                                            .size(13.5)
                                            .color(palette::secondary()),
                                    )
                                    .wrap(),
                                );
                            }
                        },
                    );
                }
                ui.separator();
                ui.add_space(3.0);
                let focus = preview.map_or("", |item| item.focus.as_str());
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), 52.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_min_height(52.0);
                        if !focus.is_empty() {
                            ui.label(title(tr("Atividade em foco"), 11.5).color(accent));
                            let mut job = egui::text::LayoutJob::simple(
                                focus.to_owned(),
                                egui::FontId::proportional(13.5),
                                palette::ink(),
                                ui.available_width(),
                            );
                            job.wrap.max_rows = 2;
                            let layout = ui.fonts_mut(|fonts| fonts.layout_job(job));
                            ui.add(Label::new(layout)).on_hover_text(focus);
                        } else if let Some(preview) = preview
                            && !preview.status.is_empty()
                        {
                            ui.label(title("Status", 11.5).color(accent));
                            ui.label(
                                RichText::new(&preview.status)
                                    .size(13.5)
                                    .color(palette::ink()),
                            );
                        } else if let Some(preview) = preview {
                            ui.label(
                                RichText::new(task_count(preview.tasks))
                                    .size(13.0)
                                    .color(palette::secondary()),
                            );
                        }
                    },
                );
                let open = ui.add(
                    egui::Button::new(title(tr("Abrir painel"), 13.0).color(accent))
                        .fill(tint)
                        .stroke(Stroke::NONE)
                        .corner_radius(8)
                        .min_size(egui::vec2(ui.available_width(), 32.0)),
                );
                open.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        ui.is_enabled(),
                        format!("{} {}", tr("Abrir painel de"), project.name),
                    )
                });
                if open.has_focus() {
                    ui.painter().rect_stroke(
                        open.rect,
                        8,
                        Stroke::new(2.0, accent),
                        StrokeKind::Inside,
                    );
                }
                open.clicked()
            })
            .inner
    })
    .inner
}
