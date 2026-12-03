use super::{HubApp, Job, Section, heading, i18n, muted, panel, primary_button, title};
use crate::settings::{Language, Settings, Theme};
use crate::store::Store;
use anyhow::Result;
use eframe::egui::{self, Ui};
use std::path::{Path, PathBuf};

use i18n::choose as t;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tab {
    General,
    Folders,
    Mcp,
    Cloud,
    Updates,
}

pub(super) struct Preferences {
    pub(super) saved: Settings,
    pub(super) tab: Tab,
    pub(super) cloud_code: bool,
    root: String,
    database: String,
    address: String,
    project_id: Option<String>,
    source: String,
    info: String,
    pending: bool,
}

impl Preferences {
    pub(super) fn load(store: &Store) -> Result<Self> {
        let saved = store.settings()?;
        Ok(Self {
            root: saved.projects_root.to_string_lossy().into_owned(),
            database: saved.data_dir.to_string_lossy().into_owned(),
            address: saved.mcp_address.clone(),
            saved,
            tab: Tab::General,
            cloud_code: false,
            project_id: None,
            source: String::new(),
            info: String::new(),
            pending: false,
        })
    }

    pub(super) fn dark(&self, ctx: &egui::Context) -> bool {
        match self.saved.theme {
            Theme::Light => false,
            Theme::Dark => true,
            Theme::System => ctx.system_theme() == Some(egui::Theme::Dark),
        }
    }

    pub(super) fn invalidate_project(&mut self) {
        self.project_id = None;
    }

    pub(super) fn reload(&self, store: &Store) -> Result<Self> {
        let mut fresh = Self::load(store)?;
        fresh.tab = self.tab;
        fresh.cloud_code = self.cloud_code;
        if let Some(id) = &self.project_id
            && store.project(id).is_ok()
        {
            fresh.select_project(store, id.clone())?;
        }
        Ok(fresh)
    }

    fn select_project(&mut self, store: &Store, id: String) -> Result<()> {
        let source = store.project_folder(&id)?.unwrap_or_default();
        let folder = store.project_info_folder(&id)?.unwrap_or_default();
        let pending = store.project_info_pending(&id)?;
        self.source = source.to_string_lossy().into_owned();
        self.info = folder.to_string_lossy().into_owned();
        self.pending = pending;
        self.project_id = Some(id);
        Ok(())
    }
}

pub(super) fn show(app: &mut HubApp, ui: &mut Ui) {
    heading(ui, t("Configurações", "Settings"), "");
    ui.horizontal_wrapped(|ui| {
        for (tab, name) in [
            (
                Tab::General,
                t("Aparência e idioma", "Appearance and language"),
            ),
            (Tab::Folders, t("Pastas", "Folders")),
            (Tab::Mcp, "MCP"),
            (Tab::Cloud, t("Nuvem", "Cloud")),
            (Tab::Updates, t("Atualizações", "Updates")),
        ] {
            ui.selectable_value(&mut app.preferences.tab, tab, name);
        }
    });
    ui.add_space(10.0);
    match app.preferences.tab {
        Tab::General => appearance(app, ui),
        Tab::Folders => directories(app, ui),
        Tab::Mcp => network(app, ui),
        Tab::Updates => {
            let mut settings = app.preferences.saved.clone();
            app.updates.show(ui, &mut settings.check_updates_on_startup);
            if settings != app.preferences.saved {
                persist(app, settings);
            }
        }
        Tab::Cloud => {
            app.cloud.show_providers(ui, &mut app.status);
            if app.cloud.showing_github() {
                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(
                        &mut app.preferences.cloud_code,
                        true,
                        t("Código do projeto", "Project code"),
                    );
                    ui.selectable_value(
                        &mut app.preferences.cloud_code,
                        false,
                        t("Backup e sincronização", "Backup and sync"),
                    );
                });
                ui.add_space(8.0);
                if app.preferences.cloud_code {
                    super::git_ui::code_settings(app, ui);
                    return;
                }
            }
            app.cloud.show(ui, &app.settings_store, &mut app.status);
        }
    }
}

fn appearance(app: &mut HubApp, ui: &mut Ui) {
    let mut value = app.preferences.saved.clone();
    panel().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(title(t("Tema", "Theme"), 19.0));
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut value.theme, Theme::Light, t("Claro", "Light"));
            ui.selectable_value(&mut value.theme, Theme::Dark, t("Escuro", "Dark"));
            ui.selectable_value(
                &mut value.theme,
                Theme::System,
                t("Acompanhar o Windows", "Follow Windows"),
            );
        });
        ui.add_space(13.0);
        ui.separator();
        ui.add_space(9.0);
        ui.label(title(t("Idioma da interface", "Interface language"), 19.0));
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(
                &mut value.language,
                Language::Portuguese,
                "Português (Brasil)",
            );
            ui.selectable_value(&mut value.language, Language::English, "English");
        });
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(8.0);
        let system_reduces = app.system_reduces_motion;
        ui.label(title(t("Animações", "Animations"), 19.0));
        let mut reduce = value.reduce_motion || system_reduces;
        let preference = egui::Checkbox::new(&mut reduce, t("Reduzir movimento", "Reduce motion"));
        if ui.add_enabled(!system_reduces, preference).changed() {
            value.reduce_motion = reduce;
        }
        if system_reduces {
            muted(
                ui,
                t(
                    "Os efeitos de animação estão desativados no Windows.",
                    "Animation effects are disabled in Windows.",
                ),
            );
        }
    });
    if value != app.preferences.saved && persist(app, value) {
        i18n::set_english(app.preferences.saved.language == Language::English);
        super::configure_colors(ui.ctx(), app.preferences.dark(ui.ctx()));
        app.status = None;
        ui.ctx().request_repaint();
    }
}

pub(super) fn persist(app: &mut HubApp, new: Settings) -> bool {
    match app
        .settings_store
        .update_settings(&app.preferences.saved, &new)
    {
        Ok(saved) => {
            app.preferences.saved = saved;
            true
        }
        Err(error) => {
            app.status = Some((format!("{error:#}"), true));
            false
        }
    }
}

fn path_field(ui: &mut Ui, label: &str, path: &mut String) {
    let caption = ui.label(title(label, 15.0));
    ui.horizontal(|ui| {
        let width = (ui.available_width() - 120.0).clamp(110.0, 680.0);
        ui.add(egui::TextEdit::singleline(path).desired_width(width))
            .labelled_by(caption.id);
        #[cfg(windows)]
        if ui.button(t("Escolher…", "Browse…")).clicked() {
            let mut dialog = rfd::FileDialog::new().set_title(label);
            if let Some(parent) = Path::new(path.trim()).ancestors().find(|dir| dir.is_dir()) {
                dialog = dialog.set_directory(parent);
            }
            if let Some(selected) = dialog.pick_folder() {
                *path = selected.to_string_lossy().into_owned();
            }
        }
    });
}

fn directories(app: &mut HubApp, ui: &mut Ui) {
    panel().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(title(t("Pastas do Hub", "Hub folders"), 20.0));
        ui.add_space(4.0);
        path_field(ui, t("Pasta padrão dos novos projetos", "Default folder for new projects"), &mut app.preferences.root);
        muted(ui, t("Cada novo projeto ganha uma subpasta aqui. Deixe em branco para escolher por projeto.", "New projects get a subfolder here. Leave this empty to choose one per project."));
        ui.add_space(8.0);
        path_field(ui, t("Pasta do banco de dados", "Database folder"), &mut app.preferences.database);
        muted(ui, t("Guarda os projetos, o histórico e as permissões. A mudança de pasta acontece ao reabrir o Hub.", "Holds projects, history and permissions. Reopen the Hub to move the database."));
        if let Some(active) = app.settings_store.path().parent()
            && active != app.preferences.saved.data_dir {
            ui.label(format!("{} {}", t("Pasta em uso ·", "Current folder ·"), active.display()));
        }
        let mut value = app.preferences.saved.clone();
        value.data_dir = PathBuf::from(app.preferences.database.trim());
        value.projects_root = PathBuf::from(app.preferences.root.trim());
        ui.add_space(6.0);
        if ui.add_enabled(value != app.preferences.saved, primary_button(t("Salvar pastas do Hub", "Save hub folders"))).clicked() {
            let moving = value.data_dir != app.preferences.saved.data_dir;
            if persist(app, value) {
                app.status = Some((if moving { t("Pastas salvas. Reabra o Hub para mudar o banco de lugar.", "Folders saved. Reopen the Hub to move the database.") } else { t("Pastas do Hub salvas.", "Hub folders saved.") }.into(), false));
            }
        }
    });
    ui.add_space(9.0);
    panel().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(title(t("Pastas por projeto", "Project folders"), 20.0));
        let mut id = app.preferences.project_id.clone()
            .or_else(|| app.selected.clone())
            .or_else(|| app.projects.first().map(|p| p.id.clone()));
        let Some(selected) = &id else { muted(ui, t("Crie um projeto para escolher suas pastas.", "Create a project to choose its folders.")); return };
        let name = app.projects.iter().find(|p| p.id == *selected).map_or("—", |p| p.name.as_str());
        egui::ComboBox::from_id_salt("folder-project").selected_text(name).show_ui(ui, |ui| {
            for project in &app.projects { ui.selectable_value(&mut id, Some(project.id.clone()), &project.name); }
        }).response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, t("Projeto", "Project")));
        let Some(id) = id else { return };
        if app.preferences.project_id.as_ref() != Some(&id)
            && let Err(error) = app.preferences.select_project(&app.settings_store, id.clone()) {
            app.status = Some((format!("{error:#}"), true));
            return;
        }
        ui.add_space(4.0);
        path_field(ui, t("Pasta do código e dos arquivos", "Source and files folder"), &mut app.preferences.source);
        if ui.button(t("Salvar pasta do projeto", "Save source folder")).clicked() {
            let path = optional_path(&app.preferences.source);
            match app.settings_store.set_project_folder(&id, path) {
                Ok(()) => {
                    app.submit(Job::Project(id.clone()));
                    app.status = Some((t("Pasta do projeto salva.", "Project folder saved.").into(), false));
                }
                Err(error) => app.status = Some((format!("{error:#}"), true)),
            }
        }
        ui.add_space(8.0);
        path_field(ui, t("Pasta da ficha do projeto (JSON)", "Project file folder (JSON)"), &mut app.preferences.info);
        muted(ui, t("O Hub atualiza a ficha nesta pasta após cada edição. Deixe em branco para desativar a cópia.", "The Hub updates the project file here after every edit. Leave empty to turn off the copy."));
        ui.horizontal_wrapped(|ui| {
            if ui.button(t("Salvar pasta da ficha", "Save project file folder")).clicked() {
                match app.settings_store.set_project_info_folder(&id, optional_path(&app.preferences.info)) {
                    Ok(()) => { app.preferences.pending = false; app.status = Some((t("Destino da ficha salvo.", "Project file destination saved.").into(), false)); }
                    Err(error) => app.status = Some((format!("{error:#}"), true)),
                }
            }
            if !app.preferences.info.trim().is_empty() && ui.button(t("Sincronizar ficha salva", "Sync saved project file")).clicked() {
                match app.settings_store.sync_project_info(&id) {
                    Ok(()) => { app.preferences.pending = false; app.status = Some((t("Ficha sincronizada.", "Project file synced.").into(), false)); }
                    Err(error) => { app.preferences.pending = true; app.status = Some((format!("{error:#}"), true)); }
                }
            }
        });
        if app.preferences.pending { ui.label(t("A ficha aguarda sincronização.", "The project file is waiting to sync.")); }
    });
}

fn optional_path(input: &str) -> Option<&Path> {
    let input = input.trim();
    (!input.is_empty()).then(|| Path::new(input))
}

fn network(app: &mut HubApp, ui: &mut Ui) {
    panel().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(title(t("Servidor MCP", "MCP server"), 20.0));
        let caption = ui.label(t("Endereço IP e porta padrão", "Default IP address and port"));
        ui.add(egui::TextEdit::singleline(&mut app.preferences.address).desired_width(275.0)).labelled_by(caption.id);
        muted(ui, t("Use 127.0.0.1 neste PC ou o IP privado do PC para a rede local. O endereço é usado ao ligar o servidor.", "Use 127.0.0.1 on this PC or its private IP for the local network. The address applies when starting the server."));
        ui.add_space(6.0);
        let mut value = app.preferences.saved.clone();
        value.mcp_address = app.preferences.address.trim().into();
        if ui.add_enabled(value != app.preferences.saved, primary_button(t("Salvar endereço", "Save address"))).clicked() && persist(app, value) {
            app.permissions.address.clone_from(&app.preferences.saved.mcp_address);
            app.status = Some((t("Endereço salvo para a próxima conexão.", "Address saved for the next connection.").into(), false));
        }
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(4.0);
        ui.label(title(t("Conexões e instruções", "Connections and instructions"), 17.0));
        muted(ui, t("Escolha os projetos, as ferramentas e o formato do guia de cada conexão.", "Choose the projects, tools and guide format for each connection."));
        if ui.button(t("Abrir MCP e permissões", "Open MCP and permissions")).clicked() { app.show_section(Section::Mcp); }
    });
}

pub(super) fn open_project_folders(app: &mut HubApp, id: &str) {
    app.show_section(Section::Settings);
    app.preferences.tab = Tab::Folders;
    if let Err(error) = app
        .preferences
        .select_project(&app.settings_store, id.to_owned())
    {
        app.status = Some((format!("{error:#}"), true));
    }
}
