#[path = "ui_palette.rs"]
mod palette;
use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    path::PathBuf,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use eframe::egui::{self, Button, Color32, Frame, Margin, RichText, Stroke, Ui, Vec2};
use serde_json::{Value, json};

use crate::{
    arena,
    mcp::McpServer,
    store::{Change, Connection, Project, ProjectSummary, Store},
};

#[path = "i18n.rs"]
mod i18n;
use i18n::tr;

#[path = "ui_board.rs"]
mod board;
#[cfg(feature = "captura-interface")]
#[path = "ui_capture.rs"]
mod capture;
#[path = "cloud_ui.rs"]
mod cloud_ui;
#[path = "ui_data.rs"]
mod data;
#[path = "ui_git.rs"]
mod git_ui;
#[path = "ui_home.rs"]
mod home;
#[path = "ui_mcp.rs"]
mod mcp;
#[path = "ui_settings.rs"]
mod preferences;
#[path = "ui_project.rs"]
mod project_panel;

const NAV: Color32 = Color32::from_rgb(16, 25, 42);
const NAV_MUTED: Color32 = Color32::from_rgb(157, 174, 201);

const OWNER: &str = "desktop";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Hub,
    Board,
    Agents,
    Versions,
    Notes,
    Reports,
    Project,
    Mcp,
    Settings,
    Git,
    ProjectBackup,
}

impl Section {
    const PANELS: [Self; 8] = [
        Self::Board,
        Self::Agents,
        Self::Versions,
        Self::Notes,
        Self::Reports,
        Self::Project,
        Self::Git,
        Self::ProjectBackup,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::Hub => tr("Projetos"),
            Self::Board => tr("Atividades"),
            Self::Agents => tr("Agente"),
            Self::Versions => tr("Versões e commits"),
            Self::Notes => tr("Anotações"),
            Self::Reports => tr("Relatos dos chats"),
            Self::Project => tr("Dados do projeto"),
            Self::Mcp => tr("MCP e permissões"),
            Self::Settings => tr("Configurações"),
            Self::Git => "Git",
            Self::ProjectBackup => i18n::choose("Backup do projeto", "Project backup"),
        }
    }
}

enum Job {
    ResetOverview,
    Projects,
    Project(String),
    Connections,
    Create {
        id: String,
        name: String,
    },
    DeleteProject(ProjectSummary),
    Edit {
        project: String,
        change: Change,
        close_editor: bool,
    },
    SaveConnection {
        connection: Connection,
        base: Option<Connection>,
        issue_token: bool,
    },
    Start(SocketAddr),
    CopyConnectionKey(String),
    Stop,
    Snapshot(Arc<Project>, arena::local::Binding),
    RefreshReceipt(Arc<Project>),
    RequestRoblox(Arc<Project>, arena::local::Binding),
    OpenChat(String, String),
    OpenEvidence {
        project: Arc<Project>,
        value: String,
    },
    Backup(PathBuf),
    Shutdown,
}

enum Event {
    Projects(Vec<ProjectSummary>, HashMap<String, home::ProjectPreview>),
    Project(Project),
    Created(Project),
    Deleted(ProjectSummary),
    Changed(Project, bool),
    Connections(Vec<Connection>),
    KeyIssued(String),
    CopyKey(String),
    Server(Option<ServerDisplay>),
    Snapshot(String, arena::local::Binding, Result<Value, String>),
    Roblox(String, Result<Value, String>),
    Notice(String),
    EditFailed(String),
    ServerFailed(String),
    Error(String),
}

struct ServerDisplay {
    activity: crate::mcp::ConnectionActivity,
    endpoint: String,
    certificate: Option<PathBuf>,
}

fn result<T, E: std::fmt::Display>(value: Result<T, E>, make: impl FnOnce(T) -> Event) -> Event {
    match value {
        Ok(value) => make(value),
        Err(error) => Event::Error(error.to_string()),
    }
}

fn run_worker(
    store: Store,
    jobs: mpsc::Receiver<Job>,
    events: mpsc::Sender<Event>,
    ctx: egui::Context,
) {
    let mut server: Option<McpServer> = None;
    let mut previews = HashMap::new();
    let send = |event| {
        let _ = events.send(event);
        ctx.request_repaint();
    };
    for job in jobs {
        match job {
            Job::Shutdown => break,
            Job::ResetOverview => {
                previews.clear();
                send(project_overview(&store, &mut previews));
            }
            Job::Projects => {
                send(project_overview(&store, &mut previews));
                if server
                    .as_ref()
                    .is_some_and(|server: &McpServer| !server.is_running())
                {
                    server = None;
                    send(Event::Server(None));
                    send(Event::ServerFailed(
                        "A execução do servidor MCP foi encerrada.".into(),
                    ));
                }
            }
            Job::Project(id) => send(result(store.project(&id), Event::Project)),
            Job::Connections => send(result(store.connections(), Event::Connections)),
            Job::Create { id, name } => {
                send(result(store.create_project(&id, &name), Event::Created));
                send(project_overview(&store, &mut previews));
            }
            Job::DeleteProject(project) => {
                send(result(
                    store.delete_project(&project.id, &project.name, project.revision),
                    |_| Event::Deleted(project),
                ));
                send(project_overview(&store, &mut previews));
                send(result(store.connections(), Event::Connections));
            }
            Job::Edit {
                project,
                change,
                close_editor,
            } => match store.edit(&project, OWNER, change) {
                Ok(saved) => send(Event::Changed(saved, close_editor)),
                Err(error) => {
                    let warning = if close_editor {
                        Event::EditFailed
                    } else {
                        Event::Error
                    };
                    send(warning(error.to_string()));
                    send(result(store.project(&project), Event::Project));
                }
            },
            Job::SaveConnection {
                connection,
                base,
                issue_token,
            } => match store.save_connection_checked(&connection, base.as_ref()) {
                Ok(_) => {
                    send(result(store.connections(), Event::Connections));
                    send(Event::Notice("Permissões salvas.".into()));
                    if issue_token {
                        send(result(store.issue_token(&connection.id), |_| {
                            if let Some(server) = &server {
                                server.forget_connection(&connection.id);
                            }
                            Event::KeyIssued(connection.id.clone())
                        }));
                    } else if !connection.enabled
                        && let Some(server) = &server
                    {
                        server.forget_connection(&connection.id);
                    }
                }
                Err(error) => send(Event::Error(error.to_string())),
            },
            Job::CopyConnectionKey(id) => {
                send(result(store.copy_connection_key(&id), Event::CopyKey))
            }
            Job::Start(address) => {
                if server.is_none() {
                    match McpServer::start(store.clone(), address) {
                        Ok(started) => {
                            send(Event::Server(Some(ServerDisplay {
                                activity: started.activity(),
                                endpoint: started.endpoint().to_string(),
                                certificate: started.certificate_path().map(PathBuf::from),
                            })));
                            server = Some(started);
                        }
                        Err(error) => send(Event::ServerFailed(error.to_string())),
                    }
                }
            }
            Job::Stop => {
                server = None;
                send(Event::Server(None));
            }
            Job::Snapshot(project, approved) => {
                let profile = store.profile_path().to_owned();
                let (events, ctx) = (events.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let live = arena::snapshot(&project, &profile, &approved)
                        .map_err(|error| error.to_string());
                    let _ = events.send(Event::Snapshot(project.id.clone(), approved, live));
                    ctx.request_repaint();
                });
            }
            Job::RefreshReceipt(project) => {
                if let Some(receipt) = arena::latest_receipt(&project, store.profile_path()) {
                    let previous = &project.data["project"]["lastRobloxRequest"];
                    if previous != &receipt {
                        send(result(
                            store.edit(
                                &project.id,
                                OWNER,
                                Change::PatchProject {
                                    patch: json!({"lastRobloxRequest": receipt}),
                                    expected: Some(json!({"lastRobloxRequest": previous})),
                                },
                            ),
                            |saved| Event::Changed(saved, false),
                        ));
                    }
                }
            }
            Job::RequestRoblox(project, approved) => {
                let (events, ctx, store) = (events.clone(), ctx.clone(), store.clone());
                std::thread::spawn(move || {
                    let response = arena::queue_update(&project, store.profile_path(), &approved)
                        .and_then(|receipt| {
                            let changed = store.edit(
                                &project.id,
                                OWNER,
                                Change::PatchProject {
                                    patch: json!({"lastRobloxRequest": receipt}),
                                    expected: None,
                                },
                            )?;
                            let _ = events.send(Event::Changed(changed, false));
                            Ok(receipt)
                        })
                        .map_err(|error| error.to_string());
                    let _ = events.send(Event::Roblox(project.id.clone(), response));
                    ctx.request_repaint();
                });
            }
            Job::OpenChat(project, id) => send(result(
                arena::open_chat(store.profile_path(), &project, &id),
                |_| Event::Notice("Chat solicitado no Codex.".into()),
            )),
            Job::OpenEvidence { project, value } => {
                send(result(data::open_evidence(&project, &value), |_| {
                    Event::Notice("Evidência aberta.".into())
                }));
            }
            Job::Backup(path) => send(result(store.backup(&path), |_| {
                Event::Notice(format!("Backup gravado em {}", path.display()))
            })),
        }
    }
    drop(server);
}

fn project_overview(store: &Store, previews: &mut HashMap<String, home::ProjectPreview>) -> Event {
    let projects = match store.projects() {
        Ok(projects) => projects,
        Err(error) => return Event::Error(error.to_string()),
    };
    previews.retain(|id, _| projects.iter().any(|project| &project.id == id));
    for summary in &projects {
        if previews
            .get(&summary.id)
            .is_none_or(|item| item.revision != summary.revision)
            && let Ok(project) = store.project(&summary.id)
        {
            previews.insert(
                summary.id.clone(),
                home::ProjectPreview::from_project(&project),
            );
        }
    }
    Event::Projects(projects, previews.clone())
}

#[path = "ui_updates.rs"]
mod update_ui;

#[path = "ui_motion.rs"]
mod motion;

pub struct HubApp {
    #[cfg(feature = "captura-interface")]
    capture: Option<capture::Sequence>,
    jobs: mpsc::Sender<Job>,
    worker: Option<std::thread::JoinHandle<()>>,
    events: mpsc::Receiver<Event>,
    projects: Vec<ProjectSummary>,
    previews: HashMap<String, home::ProjectPreview>,
    project_filter: String,
    selected: Option<String>,
    project: Option<Arc<Project>>,
    section: Section,
    refresh_at: Instant,
    status: Option<(String, bool)>,
    search: String,
    priority: Option<i64>,
    collapsed: HashSet<String>,
    kanban_jump: Option<usize>,
    editor: Option<data::Editor>,
    editor_saving: bool,
    new_project: Option<String>,
    delete_confirmation: Option<ProjectSummary>,
    backup: Option<String>,
    live: Option<Value>,
    live_error: Option<String>,
    live_pending: bool,
    live_refresh: Option<Instant>,
    roblox_pending: bool,
    confirm_roblox: bool,
    binding: arena::local::Binding,
    binding_editor: Option<arena::local::Binding>,
    connections: Vec<Connection>,
    permissions: mcp::PermissionsEditor,
    issued_key_connection: Option<String>,
    server: Option<ServerDisplay>,
    server_pending: bool,
    settings_store: Store,
    seen_settings_generation: u64,
    preferences: preferences::Preferences,
    icon: egui::TextureHandle,
    cloud: cloud_ui::CloudView,
    git: git_ui::GitView,
    updates: update_ui::UpdatesView,
    transition: motion::Transition,
    system_reduces_motion: bool,
}

impl HubApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        store: Store,
        tls_warning: Option<String>,
        update_directory: PathBuf,
        send_update: mpsc::Sender<crate::updates::Prepared>,
        check_updates: bool,
    ) -> anyhow::Result<Self> {
        let preferences = preferences::Preferences::load(&store)?;
        i18n::set_english(preferences.saved.language == crate::settings::Language::English);
        let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/hub.png"))?;
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [icon.width as usize, icon.height as usize],
            &icon.rgba,
        );
        let icon = cc
            .egui_ctx
            .load_texture("hub-symbol", image, egui::TextureOptions::LINEAR);
        configure_colors(&cc.egui_ctx, preferences.dark(&cc.egui_ctx));
        configure_style(&cc.egui_ctx);
        let (jobs_tx, jobs_rx) = mpsc::channel();
        let (events_tx, events_rx) = mpsc::channel();
        let ctx = cc.egui_ctx.clone();
        let cloud = cloud_ui::CloudView::load(&store)?;
        let warnings = [store.storage_warning(), tls_warning.as_deref()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("\n");
        let settings_store = store.clone();
        let worker = std::thread::spawn(move || run_worker(store, jobs_rx, events_tx, ctx));
        let mut updates = update_ui::UpdatesView::new(update_directory, send_update);
        if check_updates && preferences.saved.check_updates_on_startup {
            updates.check(&cc.egui_ctx);
        }
        let app = Self {
            #[cfg(feature = "captura-interface")]
            capture: None,
            jobs: jobs_tx,
            worker: Some(worker),
            events: events_rx,
            projects: Vec::new(),
            previews: HashMap::new(),
            project_filter: String::new(),
            selected: None,
            project: None,
            section: Section::Hub,
            refresh_at: Instant::now(),
            status: (!warnings.is_empty()).then_some((warnings, true)),
            search: String::new(),
            priority: None,
            collapsed: HashSet::new(),
            kanban_jump: None,
            editor: None,
            editor_saving: false,
            new_project: None,
            delete_confirmation: None,
            backup: None,
            live: None,
            live_error: None,
            live_pending: false,
            live_refresh: None,
            roblox_pending: false,
            confirm_roblox: false,
            binding: Default::default(),
            binding_editor: None,
            connections: Vec::new(),
            permissions: mcp::PermissionsEditor::with_address(
                preferences.saved.mcp_address.clone(),
            ),
            preferences,
            seen_settings_generation: settings_store.settings_generation(),
            settings_store,
            icon,
            cloud,
            git: git_ui::GitView::default(),
            updates,
            transition: motion::Transition::default(),
            system_reduces_motion: motion::system_reduces_motion(),
            issued_key_connection: None,
            server: None,
            server_pending: false,
        };
        app.submit(Job::Projects);
        app.submit(Job::Connections);
        Ok(app)
    }

    fn submit(&self, job: Job) {
        let _ = self.jobs.send(job);
    }

    fn active_is(&self, project: &str) -> bool {
        self.selected.as_deref() == Some(project)
    }

    fn motion_reduced(&self) -> bool {
        self.system_reduces_motion || self.preferences.saved.reduce_motion
    }

    fn open_project(&mut self, id: String) {
        self.open_project_section(id, Section::Board);
    }

    fn open_project_section(&mut self, id: String, section: Section) {
        if !self.active_is(&id) {
            self.project = None;
            self.confirm_roblox = false;
            self.binding_editor = None;
            self.binding = match arena::local::read(self.settings_store.profile_path(), &id) {
                Ok(binding) => binding,
                Err(error) => {
                    self.status = Some((error.to_string(), true));
                    Default::default()
                }
            };
            self.search.clear();
            self.priority = None;
            self.editor = None;
            self.collapsed.clear();
            self.kanban_jump = None;
            self.live = None;
            self.live_error = None;
            self.live_refresh = None;
            self.live_pending = false;
        }
        self.submit(Job::Project(id.clone()));
        self.selected = Some(id);
        self.section = section;
    }

    fn show_section(&mut self, section: Section) {
        self.section = section;
        self.status = None;
        if section == Section::Mcp {
            self.submit(Job::Connections);
        } else {
            self.issued_key_connection = None;
        }
        if section == Section::Project
            && self.binding.publishing()
            && let Some(project) = &self.project
        {
            self.submit(Job::RefreshReceipt(project.clone()));
        }
    }

    fn refresh(&mut self) {
        self.submit(Job::Projects);
        if self.section == Section::Mcp {
            self.submit(Job::Connections);
        }
        if let Some(project) = &self.selected {
            self.submit(Job::Project(project.clone()));
        }
        if self.section == Section::Project
            && self.binding.publishing()
            && let Some(project) = &self.project
        {
            self.submit(Job::RefreshReceipt(project.clone()));
        }
        self.refresh_at = Instant::now();
    }

    fn refresh_agent_snapshot(&mut self, project: &Arc<Project>) {
        if !self.live_pending && self.binding.tracked() {
            self.live_pending = true;
            self.live_refresh = Some(Instant::now());
            self.submit(Job::Snapshot(project.clone(), self.binding.clone()));
        }
    }

    fn store_project(&mut self, project: Project) {
        if let Some(summary) = self
            .projects
            .iter_mut()
            .find(|summary| summary.id == project.id)
        {
            summary.name.clone_from(&project.name);
            summary.revision = project.revision;
        }
        if self.active_is(&project.id)
            && self
                .project
                .as_ref()
                .is_none_or(|old| old.revision < project.revision)
        {
            self.project = Some(Arc::new(project));
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Projects(projects, previews) => {
                    self.projects = projects;
                    self.previews = previews;
                }
                Event::Project(project) => self.store_project(project),
                Event::Created(project) => {
                    self.open_project(project.id.clone());
                    self.store_project(project);
                    self.status = Some(("Projeto criado.".into(), false));
                }
                Event::Deleted(project) => {
                    if self.active_is(&project.id) {
                        self.selected = None;
                        self.project = None;
                        self.editor = None;
                        self.binding_editor = None;
                        self.git = git_ui::GitView::default();
                        self.preferences.invalidate_project();
                        self.show_section(Section::Hub);
                    }
                    self.status = Some((
                        format!(
                            "{} {}",
                            i18n::choose(
                                "Projeto excluído do Hub ·",
                                "Project deleted from the Hub ·"
                            ),
                            project.name
                        ),
                        false,
                    ));
                }
                Event::Changed(project, close_editor) => {
                    self.store_project(project);
                    self.status = Some(("Alteração salva.".into(), false));
                    if close_editor {
                        self.editor = None;
                        self.editor_saving = false;
                    }
                }
                Event::Connections(connections) => self.connections = connections,
                Event::KeyIssued(id) => {
                    self.issued_key_connection = Some(id);
                    self.status = Some((
                        i18n::choose(
                            "Chave emitida. Ela pode ser copiada no cartão da conexão.",
                            "Key issued. You can copy it from the connection card.",
                        )
                        .into(),
                        false,
                    ));
                }
                Event::CopyKey(key) => {
                    if self.section == Section::Mcp {
                        ctx.copy_text(key);
                        self.status = Some((
                            i18n::choose("Chave da conexão copiada.", "Connection key copied.")
                                .into(),
                            false,
                        ));
                    }
                }
                Event::Server(display) => {
                    self.server_pending = false;
                    self.status = Some((
                        if display.is_some() {
                            "Servidor MCP ligado na rede local.".into()
                        } else {
                            "Servidor MCP desligado.".into()
                        },
                        false,
                    ));
                    self.server = display;
                }
                Event::ServerFailed(error) => {
                    self.server_pending = false;
                    self.status = Some((error, true));
                }
                Event::Snapshot(id, binding, result) => {
                    if self.active_is(&id) && self.binding == binding {
                        self.live_pending = false;
                        match result {
                            Ok(snapshot) => {
                                self.live = Some(snapshot);
                                self.live_error = None;
                            }
                            Err(error) => self.live_error = Some(error),
                        }
                    }
                }
                Event::Roblox(id, result) => {
                    self.roblox_pending = false;
                    if self.active_is(&id) {
                        self.status = Some(match result {
                            Ok(receipt) if receipt["status"] == "send_failed" => (
                                receipt["error"]
                                    .as_str()
                                    .unwrap_or("O Codex não confirmou o envio.")
                                    .into(),
                                true,
                            ),
                            Ok(receipt) if receipt["status"] == "blocked" => (
                                receipt["error"]
                                    .as_str()
                                    .unwrap_or("O pedido está bloqueado.")
                                    .into(),
                                true,
                            ),
                            Ok(_) => ("Solicitação registrada para o chat gerente.".into(), false),
                            Err(error) => (error, true),
                        });
                    }
                }
                Event::Notice(message) => self.status = Some((message, false)),
                Event::EditFailed(error) => {
                    self.editor_saving = false;
                    self.status = Some((error, true));
                }
                Event::Error(error) => self.status = Some((error, true)),
            }
        }
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let (mark, _) = ui.allocate_exact_size(egui::vec2(39.0, 39.0), egui::Sense::hover());
            ui.painter().image(
                self.icon.id(),
                mark,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
            ui.add_space(2.0);
            ui.label(title("Hub de Projetos", 17.5).color(Color32::WHITE));
        });
        ui.add_space(22.0);
        let menu_height = (ui.available_height() - 58.0).max(60.0);
        egui::ScrollArea::vertical()
            .id_salt("menu-sections")
            .max_height(menu_height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if nav(ui, Section::Hub, self.section) {
                    self.show_section(Section::Hub);
                    self.refresh();
                }
                if nav(ui, Section::Mcp, self.section) {
                    self.show_section(Section::Mcp);
                }
                if nav(ui, Section::Settings, self.section) {
                    self.show_section(Section::Settings);
                }
                if let Some(version) = self.updates.available_tag()
                    && ui
                        .link(format!(
                            "{} {version}",
                            i18n::choose("Atualizar para", "Update to")
                        ))
                        .clicked()
                {
                    self.show_section(Section::Settings);
                    self.preferences.tab = preferences::Tab::Updates;
                }
                if let Some(name) = self.project.as_ref().map(|project| project.name.clone()) {
                    ui.add_space(15.0);
                    sidebar_rule(ui);
                    ui.add_space(9.0);
                    ui.add(egui::Label::new(title(name, 13.0).color(NAV_MUTED)).truncate());
                    ui.add_space(4.0);
                    for section in Section::PANELS {
                        if nav(ui, section, self.section) {
                            self.show_section(section);
                        }
                    }
                }
            });
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            Frame::new()
                .fill(Color32::from_rgb(25, 40, 65))
                .corner_radius(9)
                .inner_margin(Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let running = self.server.is_some();
                        let (mark, _) =
                            ui.allocate_exact_size(egui::vec2(9.0, 13.0), egui::Sense::hover());
                        ui.painter().circle_filled(
                            mark.center(),
                            3.3,
                            if running {
                                Color32::from_rgb(105, 223, 178)
                            } else {
                                Color32::from_rgb(129, 148, 180)
                            },
                        );
                        ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(
                            RichText::new(if running {
                                tr("MCP ligado")
                            } else {
                                tr("MCP desligado")
                            })
                            .size(12.0)
                            .color(Color32::from_rgb(195, 209, 231)),
                        );
                        let count = self.server.as_ref().map_or(0, |s| s.activity.count());
                        let unit = if count == 1 {
                            i18n::choose("conexão aberta", "open connection")
                        } else {
                            i18n::choose("conexões abertas", "open connections")
                        };
                        ui.label(RichText::new(format!("{count} {unit}")).size(11.0).color(Color32::from_rgb(180, 197, 219)))
                          .on_hover_text(i18n::choose("Conexões HTTP autenticadas abertas agora. Um cliente pode abrir mais de uma ou desconectar enquanto está ocioso.", "Authenticated HTTP connections open now. A client can open several or disconnect when idle."));
                        });
                    });
                });
        });
    }

    fn header(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            match self.section {
                Section::Hub => {
                    ui.label(title(tr("Visão geral"), 14.0).color(palette::ink()));
                }
                Section::Settings => {
                    ui.label(title(tr("Configurações"), 14.0).color(palette::ink()));
                }
                Section::Mcp => {
                    ui.label(title(tr("Conexões de agentes"), 14.0).color(palette::ink()));
                }
                _ => {
                    let name = self.project.as_ref().map(|project| project.name.clone());
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(tr("Projetos")).color(palette::secondary()),
                            )
                            .frame(false),
                        )
                        .clicked()
                    {
                        self.show_section(Section::Hub);
                        self.refresh();
                    }
                    if let Some(name) = name {
                        ui.label(RichText::new("›").color(palette::secondary()));
                        ui.add(egui::Label::new(title(name, 14.0)).truncate());
                    }
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button(i18n::choose("Backup local", "Local backup"))
                    .on_hover_text(tr("Fazer backup do banco local"))
                    .clicked()
                {
                    self.backup = Some(String::new());
                }
                if self.section == Section::Hub
                    && ui
                        .add_enabled(
                            !self.cloud.busy(),
                            egui::Button::new(i18n::choose("Backup na nuvem", "Cloud backup")),
                        )
                        .clicked()
                {
                    cloud_ui::quick_backup(self, ui.ctx(), None, false);
                }
                if ui.button(tr("Atualizar")).clicked() {
                    self.refresh();
                    if self.section == Section::Agents
                        && let Some(project) = self.project.clone()
                    {
                        self.refresh_agent_snapshot(&project);
                    }
                }
            });
        });
    }

    fn central(&mut self, ui: &mut Ui) {
        Frame::new()
            .fill(palette::surface())
            .inner_margin(Margin::symmetric(28, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                self.header(ui);
                let generation = self.settings_store.settings_generation();
                if generation != self.seen_settings_generation {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(i18n::choose("Um agente atualizou as configurações.", "An agent updated the settings."));
                        if ui.add_enabled(!self.cloud.busy(), egui::Button::new(i18n::choose("Recarregar configurações", "Reload settings")))
                            .on_hover_text(i18n::choose("Reabre as pastas e os destinos salvos. Edições pendentes nesses formulários serão descartadas.", "Reload saved folders and destinations. Unsaved edits to those forms will be discarded.")).clicked() {
                            let settings = self.preferences.reload(&self.settings_store).and_then(|prefs|
                                cloud_ui::CloudView::load(&self.settings_store).map(|cloud| (prefs,cloud)));
                            match settings {
                                Ok((prefs,cloud)) => {
                                    self.preferences = prefs;
                                    self.cloud = cloud;
                                    self.git.reload_code_target();
                                    self.seen_settings_generation = generation;
                                    self.refresh();
                                }
                                Err(error) => self.status = Some((error.to_string(),true))
                            }
                        }
                    });
                }
            });
        sidebar_rule_with_color(ui, palette::border());
        let project = self
            .project
            .as_ref()
            .filter(|_| Section::PANELS.contains(&self.section))
            .map(|project| project.id.clone());
        let page = motion::Page {
            section: self.section,
            project,
        };
        let animate = !self.motion_reduced();
        let margin = self.transition.margins(ui.ctx(), page, animate);
        egui::ScrollArea::vertical()
            .id_salt(("page", self.section.title(), &self.selected))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Frame::new().inner_margin(margin).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if let Some((message, error)) = &self.status {
                        Frame::new()
                            .fill(if *error {
                                palette::tone((253, 234, 237), (75, 42, 50))
                            } else {
                                palette::tone((228, 245, 236), (27, 62, 50))
                            })
                            .corner_radius(8)
                            .inner_margin(Margin::symmetric(12, 8))
                            .show(ui, |ui| {
                                ui.colored_label(
                                    if *error {
                                        palette::danger()
                                    } else {
                                        palette::positive()
                                    },
                                    i18n::message(message).as_ref(),
                                );
                            });
                        ui.add_space(10.0);
                    }
                    match self.section {
                        Section::Hub => content_column(ui, 1320.0, |ui| home::show(self, ui)),
                        Section::Settings => {
                            content_column(ui, 1000.0, |ui| preferences::show(self, ui))
                        }
                        Section::Mcp => content_column(ui, 1240.0, |ui| mcp::show(self, ui)),
                        section => {
                            if let Some(project) = self.project.clone() {
                                match section {
                                    Section::Board => board::show(self, ui, &project),
                                    Section::Git => {
                                        if git_ui::show(
                                            &mut self.git,
                                            ui,
                                            &project,
                                            &self.settings_store,
                                            self.cloud.project_github_connection(),
                                        ) {
                                            self.cloud.sign_in_from_project(ui.ctx());
                                        }
                                        if string(&project.data["project"], "sourcePath").is_empty()
                                            && ui
                                                .button(i18n::choose(
                                                    "Escolher pasta do projeto",
                                                    "Choose project folder",
                                                ))
                                                .clicked()
                                        {
                                            preferences::open_project_folders(self, &project.id);
                                        }
                                    }
                                    Section::ProjectBackup => cloud_ui::project(self, ui, &project),
                                    Section::Agents => data::agents(self, ui, &project),
                                    Section::Versions => data::versions(self, ui, &project),
                                    Section::Notes => data::records(self, ui, &project, "notes"),
                                    Section::Reports => {
                                        data::records(self, ui, &project, "reports")
                                    }
                                    Section::Project => content_column(ui, 1180.0, |ui| {
                                        project_panel::show(self, ui, &project);
                                    }),
                                    _ => {}
                                }
                            } else {
                                ui.spinner();
                            }
                        }
                    }
                });
            });
    }

    fn small_dialogs(&mut self, ctx: &egui::Context) {
        if let Some(project) = &self.delete_confirmation {
            let mut remove = false;
            let mut cancel = false;
            let modal = egui::Modal::new(egui::Id::new("delete-project")).show(ctx, |ui| {
                ui.set_max_width(460.0);
                ui.heading(format!("{} “{}”?", i18n::choose("Excluir", "Delete"), project.name));
                ui.label(i18n::choose(
                    "A ficha, o quadro, o histórico e as permissões deste projeto serão removidos do Hub. A próxima sincronização levará essa exclusão aos outros PCs.",
                    "This removes the project's record, board, history and permissions from the Hub. The next sync shares the deletion with other PCs.",
                ));
                ui.label(i18n::choose("A pasta de código e o repositório no GitHub são preservados.", "Your code folder and GitHub repository are kept."));
                ui.horizontal_wrapped(|ui| {
                    cancel = ui.button(i18n::choose("Cancelar", "Cancel")).clicked();
                    remove = ui.button(egui::RichText::new(i18n::choose("Excluir projeto", "Delete project")).color(palette::danger())).clicked();
                });
            });
            if remove {
                let project = self.delete_confirmation.take().expect("confirmed project");
                self.submit(Job::DeleteProject(project));
            } else if cancel || modal.should_close() {
                self.delete_confirmation = None;
            }
        }
        if let Some(name) = &mut self.new_project {
            let mut create = false;
            let mut open = true;
            egui::Window::new(tr("Novo projeto"))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(tr("Nome do projeto"));
                    let input = ui.add(egui::TextEdit::singleline(name).desired_width(290.0));
                    let enter =
                        input.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    create = ui
                        .add_enabled(!name.trim().is_empty(), primary_button(tr("Criar projeto")))
                        .clicked()
                        || (enter && !name.trim().is_empty());
                });
            if create {
                let title = name.trim().to_string();
                self.submit(Job::Create {
                    id: uuid::Uuid::new_v4().to_string(),
                    name: title,
                });
                self.new_project = None;
            } else if !open {
                self.new_project = None;
            }
        }
        if let Some(destination) = &mut self.backup {
            let mut save = false;
            let mut open = true;
            egui::Window::new(tr("Backup do banco"))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(tr("Caminho completo do novo arquivo .sqlite3"));
                    ui.add(
                        egui::TextEdit::singleline(destination)
                            .desired_width(360.0)
                            .hint_text(i18n::choose(
                                r"C:\pasta\hub-backup.sqlite3",
                                r"C:\folder\hub-backup.sqlite3",
                            )),
                    );
                    save = ui
                        .add_enabled(
                            !destination.trim().is_empty(),
                            primary_button(tr("Gravar backup")),
                        )
                        .clicked();
                });
            if save {
                let path = PathBuf::from(destination.trim().trim_matches('"'));
                self.submit(Job::Backup(path));
                self.backup = None;
            } else if !open {
                self.backup = None;
            }
        }
    }

    fn tick(&mut self, ctx: &egui::Context) {
        self.poll(ctx);
        if self.refresh_at.elapsed() >= Duration::from_secs(3) {
            self.refresh();
        }
        if self.section == Section::Agents
            && self
                .live_refresh
                .is_none_or(|time| time.elapsed() >= Duration::from_secs(15))
            && let Some(project) = self.project.clone()
        {
            self.refresh_agent_snapshot(&project);
        }
        ctx.request_repaint_after(Duration::from_secs(2));
    }
}

fn content_column(ui: &mut Ui, max: f32, body: impl FnOnce(&mut Ui)) {
    let available = ui.available_width();
    let width = available.min(max);
    let item_spacing = ui.spacing().item_spacing;
    ui.horizontal(|ui| {
        if available > width {
            ui.add_space((available - width) * 0.5);
        }
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.allocate_ui_with_layout(
            egui::vec2(width, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing = item_spacing;
                body(ui);
            },
        );
    });
}

impl eframe::App for HubApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let dark = self.preferences.dark(ctx);
        if dark != palette::is_dark() {
            configure_colors(ctx, dark);
        }
        let animation = if self.motion_reduced() {
            0.0
        } else {
            motion::EXPAND_SECONDS
        };
        if ctx.global_style().animation_time != animation {
            ctx.global_style_mut(|style| style.animation_time = animation);
        }
        self.tick(ctx);
        self.updates.poll(ctx);
        if self.cloud.poll(ctx, &mut self.status) {
            self.project = None;
            self.editor = None;
            self.previews.clear();
            self.preferences.invalidate_project();
            self.submit(Job::ResetOverview);
            self.refresh();
            self.submit(Job::Connections);
            if self.selected.is_some() {
                self.section = Section::Hub;
                self.selected = None;
            }
            self.git = git_ui::GitView::default();
        }
        #[cfg(feature = "captura-interface")]
        if let Some(mut sequence) = self.capture.take() {
            sequence.update(self, ctx);
            self.capture = Some(sequence);
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        egui::Panel::left("nav")
            .resizable(false)
            .exact_size(231.0)
            .frame(
                Frame::new()
                    .fill(NAV)
                    .inner_margin(Margin::symmetric(16, 19)),
            )
            .show_inside(ui, |ui| self.sidebar(ui));
        egui::CentralPanel::default()
            .frame(Frame::new().fill(palette::canvas()))
            .show_inside(ui, |ui| self.central(ui));
        self.small_dialogs(&ctx);
        cloud_ui::dialogs(self, &ctx);
        data::editor(self, &ctx);
    }
}

impl Drop for HubApp {
    fn drop(&mut self) {
        let _ = self.jobs.send(Job::Shutdown);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

const TITLE_FAMILY: &str = "Hub títulos";

fn configure_style(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    if let Some(windows) = std::env::var_os("WINDIR") {
        let directory = PathBuf::from(windows).join("Fonts");
        for (file, name, family) in [
            ("segoeui.ttf", "segoe-ui", egui::FontFamily::Proportional),
            (
                "segoeuib.ttf",
                "segoe-ui-bold",
                egui::FontFamily::Name(TITLE_FAMILY.into()),
            ),
        ] {
            if let Ok(bytes) = std::fs::read(directory.join(file)) {
                fonts
                    .font_data
                    .insert(name.into(), Arc::new(egui::FontData::from_owned(bytes)));
                fonts
                    .families
                    .entry(family)
                    .or_default()
                    .insert(0, name.into());
            }
        }
    }
    let fallback = fonts
        .families
        .get(&egui::FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    fonts
        .families
        .entry(egui::FontFamily::Name(TITLE_FAMILY.into()))
        .or_default()
        .extend(fallback);
    ctx.set_fonts(fonts);
}

fn configure_colors(ctx: &egui::Context, dark: bool) {
    palette::set_dark(dark);
    ctx.set_theme(if dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    });
    let mut style = (*ctx.global_style()).clone();
    style.text_styles.insert(
        egui::TextStyle::Heading,
        egui::FontId::new(23.0, egui::FontFamily::Name(TITLE_FAMILY.into())),
    );
    style
        .text_styles
        .insert(egui::TextStyle::Body, egui::FontId::proportional(14.0));
    style
        .text_styles
        .insert(egui::TextStyle::Button, egui::FontId::proportional(14.0));
    style
        .text_styles
        .insert(egui::TextStyle::Small, egui::FontId::proportional(12.0));
    style.spacing.item_spacing = egui::vec2(9.0, 7.0);
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    style.spacing.interact_size.y = 29.0;
    style.visuals = if palette::is_dark() {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    style.visuals.override_text_color = Some(palette::ink());
    style.visuals.window_fill = palette::surface();
    style.visuals.panel_fill = palette::canvas();
    style.visuals.faint_bg_color = palette::tone((237, 242, 249), (38, 51, 70));
    style.visuals.extreme_bg_color = palette::surface();
    style.visuals.selection.bg_fill = palette::tone((218, 232, 255), (50, 73, 114));
    style.visuals.selection.stroke = Stroke::new(1.0, palette::accent_blue());
    style.visuals.widgets.inactive.bg_fill = palette::surface();
    style.visuals.widgets.inactive.weak_bg_fill = palette::surface();
    style.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, palette::border());
    style.visuals.widgets.inactive.corner_radius = 7.into();
    style.visuals.widgets.hovered.corner_radius = 7.into();
    style.visuals.widgets.active.corner_radius = 7.into();
    style.visuals.widgets.hovered.bg_fill = palette::tone((231, 239, 252), (47, 63, 88));
    style.visuals.widgets.hovered.weak_bg_fill = palette::tone((231, 239, 252), (47, 63, 88));
    ctx.set_global_style(style);
}

fn nav(ui: &mut Ui, section: Section, current: Section) -> bool {
    let selected = section == current;
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 36.0), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), section.title())
    });
    let painter = ui.painter();
    if selected || response.hovered() || response.has_focus() {
        painter.rect_filled(
            rect,
            8,
            if selected {
                Color32::from_rgb(45, 64, 112)
            } else {
                Color32::from_rgb(29, 45, 73)
            },
        );
    }
    if selected {
        painter.rect_filled(
            egui::Rect::from_center_size(
                egui::pos2(rect.left() + 1.8, rect.center().y),
                egui::vec2(3.0, 20.0),
            ),
            1,
            Color32::from_rgb(119, 151, 255),
        );
    }
    if response.has_focus() {
        painter.rect_stroke(
            rect,
            8,
            Stroke::new(1.0, Color32::from_rgb(139, 163, 215)),
            egui::StrokeKind::Inside,
        );
    }
    let foreground = if selected {
        Color32::WHITE
    } else {
        Color32::from_rgb(199, 212, 234)
    };
    draw_symbol(
        painter,
        egui::pos2(rect.left() + 19.0, rect.center().y),
        section,
        if selected {
            Color32::from_rgb(183, 201, 255)
        } else {
            NAV_MUTED
        },
    );
    painter.text(
        egui::pos2(rect.left() + 37.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        section.title(),
        egui::FontId::proportional(14.0),
        foreground,
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

fn sidebar_rule(ui: &mut Ui) {
    sidebar_rule_with_color(ui, Color32::from_rgb(42, 55, 80));
}

fn sidebar_rule_with_color(ui: &mut Ui, color: Color32) {
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter().line_segment(
        [rect.left_center(), rect.right_center()],
        Stroke::new(1.0, color),
    );
}

fn draw_symbol(painter: &egui::Painter, center: egui::Pos2, section: Section, color: Color32) {
    let point = |x, y| center + egui::vec2(x, y);
    let stroke = Stroke::new(1.4, color);
    let line = |x1, y1, x2, y2| painter.line_segment([point(x1, y1), point(x2, y2)], stroke);
    let outline = |x1, y1, x2, y2, radius| {
        painter.rect_stroke(
            egui::Rect::from_min_max(point(x1, y1), point(x2, y2)),
            radius,
            stroke,
            egui::StrokeKind::Inside,
        )
    };
    match section {
        Section::Hub => {
            for x in [-7.5, 1.2] {
                for y in [-7.5, 1.2] {
                    outline(x, y, x + 6.3, y + 6.3, 1);
                }
            }
        }
        Section::Board => {
            for x in [-8.0, -2.4, 3.2] {
                outline(x, -7.0, x + 4.7, 6.8, 1);
            }
        }
        Section::Agents => {
            painter.circle_stroke(point(0.0, -3.7), 3.1, stroke);
            painter.add(egui::Shape::line(
                vec![
                    point(-6.5, 6.8),
                    point(-6.0, 3.6),
                    point(-3.4, 1.4),
                    point(3.4, 1.4),
                    point(6.0, 3.6),
                    point(6.5, 6.8),
                ],
                stroke,
            ));
        }
        Section::Versions => {
            painter.circle_stroke(center, 6.8, stroke);
            line(0.0, -4.3, 0.0, 0.2);
            line(0.0, 0.2, 3.7, 1.8);
        }
        Section::Notes => {
            outline(-6.3, -7.3, 6.3, 7.3, 2);
            line(-3.5, -3.0, 3.5, -3.0);
            line(-3.5, 0.1, 3.5, 0.1);
            line(-3.5, 3.2, 1.2, 3.2);
        }
        Section::Reports => {
            outline(-7.4, -6.2, 7.4, 4.9, 2);
            line(-3.2, 4.9, -5.2, 7.3);
            line(-4.0, -2.3, 4.0, -2.3);
            line(-4.0, 0.8, 2.0, 0.8);
        }
        Section::Project => {
            for (y, x) in [(-5.2, -2.3), (0.0, 3.0), (5.2, -0.1)] {
                line(-7.4, y, 7.4, y);
                painter.circle_filled(point(x, y), 1.9, color);
            }
        }
        Section::Git => {
            line(-4.0, -5.5, -4.0, 5.5);
            line(-4.0, 2.0, 4.0, -2.0);
            line(4.0, -2.0, 4.0, -5.5);
            for (x, y) in [(-4.0, -6.0), (-4.0, 6.0), (4.0, -6.0)] {
                painter.circle_stroke(point(x, y), 1.8, stroke);
            }
        }
        Section::ProjectBackup => {
            outline(-7.0, 0.0, 7.0, 6.5, 2);
            line(0.0, -7.0, 0.0, 2.0);
            line(-3.0, -4.0, 0.0, -7.0);
            line(0.0, -7.0, 3.0, -4.0);
        }
        Section::Settings => {
            painter.circle_stroke(center, 4.5, stroke);
            painter.circle_filled(center, 1.5, color);
            for i in 0..8 {
                let angle = i as f32 * std::f32::consts::TAU / 8.0;
                let ray = egui::vec2(angle.cos(), angle.sin());
                painter.line_segment(
                    [center + ray * 4.7, center + ray * 7.0],
                    Stroke::new(2.4, color),
                );
            }
        }
        Section::Mcp => {
            line(-4.7, -1.6, -0.1, -5.3);
            line(-0.1, -5.3, 4.7, -1.6);
            line(4.7, -1.6, 0.0, 5.6);
            line(0.0, 5.6, -4.7, -1.6);
            for (x, y) in [(-4.7, -1.6), (0.0, -5.3), (4.7, -1.6), (0.0, 5.6)] {
                painter.circle_filled(point(x, y), 1.9, color);
            }
        }
    }
}

fn panel() -> Frame {
    Frame::new()
        .fill(palette::surface())
        .stroke(Stroke::new(1.0, palette::border()))
        .corner_radius(13)
        .inner_margin(Margin::same(16))
}

fn highlight() -> Frame {
    Frame::new()
        .fill(palette::tone((232, 240, 255), (34, 49, 76)))
        .stroke(Stroke::new(
            1.0,
            palette::tone((204, 221, 249), (65, 87, 124)),
        ))
        .corner_radius(12)
        .inner_margin(Margin::same(14))
}

fn heading(ui: &mut Ui, title: &str, subtitle: &str) {
    ui.label(self::title(title, 34.0));
    if !subtitle.is_empty() {
        ui.label(
            RichText::new(subtitle)
                .size(14.0)
                .color(palette::secondary()),
        );
    }
    ui.add_space(11.0);
}

fn title(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text.into()).font(egui::FontId::new(
        size,
        egui::FontFamily::Name(TITLE_FAMILY.into()),
    ))
}

fn muted(ui: &mut Ui, label: impl Into<String>) {
    ui.label(RichText::new(label.into()).color(palette::secondary()));
}

fn primary_button(label: &str) -> Button<'_> {
    Button::new(title(label, 14.0).color(Color32::WHITE))
        .fill(Color32::from_rgb(41, 75, 218))
        .stroke(Stroke::NONE)
        .corner_radius(8)
}

fn primary(ui: &mut Ui, label: &str) -> egui::Response {
    ui.add(primary_button(label))
}

fn string<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn number(value: &Value, key: &str) -> i64 {
    value.get(key).and_then(Value::as_i64).unwrap_or_default()
}

fn items<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn shorten(value: &str, characters: usize) -> String {
    let limited: String = value.chars().take(characters).collect();
    if limited.len() < value.len() {
        format!("{limited}…")
    } else {
        limited
    }
}
