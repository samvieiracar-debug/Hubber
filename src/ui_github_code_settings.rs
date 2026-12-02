use super::{github::ProjectContext, muted, t};
use crate::ui::{HubApp, Section};
use eframe::egui::{self, Ui};

pub(in crate::ui) fn open_code_settings(app: &mut HubApp, id: &str) {
    if !app.active_is(id) {
        app.open_project(id.to_owned());
    }
    app.show_section(Section::Git);
}

pub(in crate::ui) fn code_settings(app: &mut HubApp, ui: &mut Ui) {
    if app.projects.is_empty() {
        muted(
            ui,
            t(
                "Crie um projeto no Hub para vincular seu repositório de código.",
                "Create a Hub project to link its code repository.",
            ),
        );
        if ui.button(t("Criar projeto…", "Create project…")).clicked() {
            app.new_project = Some(String::new());
        }
        return;
    }
    if app.git.code_context != app.selected {
        app.git.code_context = app.selected.clone();
        app.git.code_project = app.selected.clone();
    }
    if app
        .git
        .code_project
        .as_ref()
        .is_some_and(|id| !app.projects.iter().any(|p| &p.id == id))
    {
        app.git.code_project = None;
    }
    if app.git.code_project.is_none()
        && let [p] = app.projects.as_slice()
    {
        app.git.code_project = Some(p.id.clone());
    }
    let selected = app
        .projects
        .iter()
        .find(|p| Some(&p.id) == app.git.code_project.as_ref());
    egui::ComboBox::from_label(t("Projeto do Hub", "Hub project"))
        .selected_text(
            selected.map_or(t("Selecione um projeto", "Select a project"), |p| {
                p.name.as_str()
            }),
        )
        .show_ui(ui, |ui| {
            for project in &app.projects {
                ui.selectable_value(
                    &mut app.git.code_project,
                    Some(project.id.clone()),
                    &project.name,
                );
            }
        });
    ui.add_space(6.0);
    if let Some(id) = app.git.code_project.clone() {
        let path = crate::cloud::catalogue_path(&app.settings_store);
        if app.git.github.show(
            ui,
            ProjectContext {
                catalogue: &path,
                id: &id,
                clone: None,
            },
            app.cloud.project_github_connection(),
            true,
        ) {
            app.cloud.sign_in_from_project(ui.ctx());
        }
        if ui
            .link(t("Abrir Git deste projeto", "Open this project’s Git tab"))
            .clicked()
        {
            open_code_settings(app, &id);
        }
    }
}
