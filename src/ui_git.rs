#[path = "ui_github_code_settings.rs"]
mod code_config;
use crate::git_tools as git;
#[path = "ui_git_github.rs"]
mod github;
pub(super) use code_config::{code_settings, open_code_settings};

use super::{heading, i18n::choose as t, muted, panel, primary_button, title};
use crate::store::{Project, Store};
use eframe::egui::{self, Ui};
use std::{
    collections::{BTreeSet, HashSet},
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Eq, PartialEq)]
enum Decision {
    Commit,
    Pull,
    Push,
    Publish,
    FinishMerge,
    AbortMerge,
}

enum Done {
    Inspection(Result<git::Environment, String>),
    Changed(String),
    Committed {
        output: String,
        paths: Vec<String>,
        message: String,
    },
}

enum GitFailure {
    Trust(String),
    Operation(String),
}

type Answer = Result<Done, GitFailure>;
type DiffPreview = (String, String, String);

#[derive(Clone, Copy, Default)]
pub(super) struct GithubConnection<'a> {
    pub account: Option<&'a crate::cloud::GithubAccount>,
    pub busy: bool,
    pub signing_in: bool,
    pub error: Option<&'a str>,
}

#[derive(Default)]
pub(super) struct GitView {
    project: String,
    folder: PathBuf,
    environment: Option<git::Environment>,
    last_marker_check: Option<Instant>,
    marker_check: Option<mpsc::Receiver<bool>>,
    initial_branch: Option<String>,
    author_name: String,
    author_email: String,
    pending: Option<mpsc::Receiver<(String, PathBuf, Answer)>>,
    selection: BTreeSet<String>,
    known_files: HashSet<String>,
    new_files_unselected: bool,
    diff: Option<DiffPreview>,
    pending_diff: Option<mpsc::Receiver<Result<DiffPreview, GitFailure>>>,
    message: String,
    focus_commit_message: bool,
    remote: String,
    report: Option<String>,
    confirm: Option<Decision>,
    reload: bool,
    folder_authorized: bool,
    folder_persistent: bool,
    github: github::Publication,
    code_project: Option<String>,
    code_context: Option<String>,
}

impl GitView {
    pub(super) fn reload_code_target(&mut self) {
        self.github = Default::default();
    }
    #[cfg(feature = "captura-interface")]
    pub(super) fn captured_state_ready(&self) -> bool {
        !self.trusts_folder()
            || self.pending.is_none()
                && !self.reload
                && (self.environment.is_some()
                    || self.report.is_some()
                    || self.folder.as_os_str().is_empty())
    }

    fn trusts_folder(&self) -> bool {
        self.folder_authorized
    }

    fn clear_trust(&mut self) {
        self.folder_authorized = false;
        self.folder_persistent = false;
        self.invalidate();
        self.selection.clear();
        self.known_files.clear();
        self.new_files_unselected = false;
    }

    fn show_failure(&mut self, failure: GitFailure, refresh: bool) {
        match failure {
            GitFailure::Trust(message) => {
                self.clear_trust();
                self.report = Some(message);
            }
            GitFailure::Operation(message) => {
                if refresh {
                    self.invalidate();
                }
                self.report = Some(message);
            }
        }
    }

    fn invalidate(&mut self) {
        self.environment = None;
        self.confirm = None;
        self.github.cancel_review();
        self.diff = None;
        self.pending_diff = None;
        self.reload = true;
        self.marker_check = None;
        self.last_marker_check = None;
    }

    // The user can remove .git or initialize the folder while the Hub is open.
    // Check only its marker between refreshes, without launching Git or waiting on disk in a frame.
    fn watch_marker(&mut self, ui: &Ui) {
        let Some(environment) = &self.environment else {
            return;
        };
        let was_repository = matches!(environment, git::Environment::Repository(_));
        if let Some(receiver) = &self.marker_check {
            match receiver.try_recv() {
                Ok(present) => {
                    self.marker_check = None;
                    if present != was_repository {
                        self.invalidate();
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => self.marker_check = None,
            }
            return;
        }
        let now = Instant::now();
        if now.duration_since(*self.last_marker_check.get_or_insert(now)) < Duration::from_secs(2) {
            return;
        }
        self.last_marker_check = Some(now);
        let marker = self.folder.join(".git");
        let (tx, rx) = mpsc::channel();
        self.marker_check = Some(rx);
        let ctx = ui.ctx().clone();
        std::thread::spawn(move || {
            let _ = tx.send(std::fs::symlink_metadata(marker).is_ok());
            ctx.request_repaint();
        });
    }

    fn start(
        &mut self,
        ui: &Ui,
        store: &Store,
        operation: impl FnOnce(&Path) -> anyhow::Result<Done> + Send + 'static,
    ) {
        if !self.trusts_folder() || self.pending.is_some() {
            return;
        }
        self.pending_diff = None;
        let (tx, rx) = mpsc::channel();
        let ctx = ui.ctx().clone();
        let key = (self.project.clone(), self.folder.clone());
        let store = store.clone();
        self.pending = Some(rx);
        std::thread::spawn(move || {
            let result = match crate::git_trust::resolve(&store, &key.0, &key.1) {
                Ok(path) => operation(&path).map_err(|e| GitFailure::Operation(format!("{e:#}"))),
                Err(error) => Err(GitFailure::Trust(error.to_string())),
            };
            let _ = tx.send((key.0, key.1, result));
            ctx.request_repaint();
        });
    }

    fn configure(
        &mut self,
        ui: &Ui,
        store: &Store,
        success: &'static str,
        operation: impl FnOnce(&Path) -> anyhow::Result<()> + Send + 'static,
    ) {
        self.report = None;
        self.start(ui, store, move |folder| {
            operation(folder)?;
            Ok(Done::Changed(success.to_owned()))
        });
    }

    fn poll(&mut self, ui: &Ui, store: &Store) {
        if let Some(preview) = &self.pending_diff {
            match preview.try_recv() {
                Ok(result) => {
                    self.pending_diff = None;
                    match result {
                        Ok(diff) => self.diff = Some(diff),
                        Err(error) => self.show_failure(error, false),
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => self.pending_diff = None,
            }
        }
        if let Some(receiver) = &self.pending {
            match receiver.try_recv() {
                Ok((id, dir, result)) => {
                    self.pending = None;
                    if (id.as_str(), dir.as_path())
                        == (self.project.as_str(), self.folder.as_path())
                    {
                        match result {
                            Ok(Done::Inspection(Ok(environment))) => {
                                if let git::Environment::Repository(repo) = &environment {
                                    let current: HashSet<_> =
                                        repo.files.iter().map(|f| f.path.clone()).collect();
                                    self.selection.retain(|path| current.contains(path));
                                    if !self.new_files_unselected {
                                        self.selection
                                            .extend(current.difference(&self.known_files).cloned());
                                    }
                                    self.known_files = current;
                                } else {
                                    self.selection.clear();
                                    self.known_files.clear();
                                    self.new_files_unselected = false;
                                }
                                self.environment = Some(environment);
                            }
                            Ok(Done::Inspection(Err(error))) => {
                                self.report = Some(error);
                            }
                            Ok(Done::Committed {
                                output,
                                paths,
                                message,
                            }) => {
                                if self.selection.iter().eq(paths.iter()) {
                                    self.selection.clear();
                                    for path in &paths {
                                        self.known_files.remove(path);
                                    }
                                }
                                if self.message == message {
                                    self.message.clear();
                                }
                                self.report = Some(output);
                                self.invalidate();
                            }
                            Ok(Done::Changed(output)) => {
                                self.report = Some(output);
                                self.invalidate();
                            }
                            Err(error) => self.show_failure(error, true),
                        }
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.pending = None;
                    self.environment = None;
                    self.confirm = None;
                    self.github.cancel_review();
                    self.report = Some(
                        t(
                            "O processo Git foi interrompido.",
                            "The Git process was interrupted.",
                        )
                        .into(),
                    );
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if !self.trusts_folder() {
            return;
        }
        self.watch_marker(ui);
        if self.reload && self.pending.is_none() && !self.folder.as_os_str().is_empty() {
            self.invalidate();
            self.reload = false;
            self.start(ui, store, move |path| {
                Ok(Done::Inspection(
                    git::inspect_environment(path).map_err(|e| format!("{e:#}")),
                ))
            });
        }
    }
}

fn grant_folder(view: &mut GitView, store: &Store, persistent: bool) {
    let result = if persistent {
        crate::git_trust::authorize_on_pc(store, &view.project, &view.folder)
    } else {
        crate::git_trust::authorize(store, &view.project, &view.folder)
    };
    match result {
        Ok(()) => {
            view.folder_persistent = persistent;
            view.folder_authorized = true;
            view.report = None;
            view.reload = true;
        }
        Err(error) => view.report = Some(error.to_string()),
    }
}

fn show_setup(view: &mut GitView, ui: &mut Ui, store: &Store) {
    if view.folder.as_os_str().is_empty() {
        panel().show(ui, |ui| {
            muted(
                ui,
                t(
                    "Selecione a pasta de código deste projeto em Configurações → Pastas.",
                    "Select this project's source folder in Settings → Folders.",
                ),
            );
        });
        ui.add_space(6.0);
        return;
    }
    if !view.trusts_folder() {
        panel().show(ui, |ui| {
            ui.label(title(t("Verificar o ambiente Git", "Check Git environment"), 18.0));
            ui.monospace(view.folder.display().to_string());
            muted(ui, t("Autorize a pasta para verificar se já é um repositório ou preparar o Git aqui. O Git pode executar ferramentas desta pasta. A autorização também vale para as conexões MCP com permissão Git neste projeto.",
                "Trust this folder to check for an existing repository or set up Git here. Git may run tools from this folder. Trust also applies to MCP connections with Git permissions on this project."));
            ui.horizontal_wrapped(|ui| {
                if ui.add(primary_button(t("Confiar nesta pasta neste PC", "Trust this folder on this PC"))).clicked() {
                    grant_folder(view, store, true);
                    ui.ctx().request_repaint();
                }
                if ui.button(t("Só nesta sessão", "Only this session")).clicked() {
                    grant_folder(view, store, false);
                    ui.ctx().request_repaint();
                }
            });
            if let Some(error) = &view.report {
                ui.label(error);
            }
        });
        ui.add_space(6.0);
        return;
    }
    match &view.environment {
        Some(git::Environment::Uninitialized { parent }) => {
            let branch = view
                .initial_branch
                .get_or_insert_with(|| view.github.saved_branch().unwrap_or("main").to_owned());
            let mut initialize = false;
            panel().show(ui, |ui| {
                ui.label(title(t("Pasta sem repositório Git", "Folder has no Git repository"), 18.0));
                ui.monospace(view.folder.display().to_string());
                if let Some(parent) = parent {
                    muted(ui, t("A pasta está dentro do repositório abaixo. Para usar esse repositório, selecione a raiz dele em Pastas.",
                        "This folder is inside the repository below. To use that repository, select its root in Folders."));
                    ui.monospace(parent.display().to_string());
                }
                muted(ui, t("O Hub pode criar um repositório independente na pasta do projeto. Os arquivos existentes ficam disponíveis para você escolher no primeiro commit.",
                    "The Hub can initialize a separate repository in the project folder. You can choose which existing files to include in your first commit."));
                let label = ui.label(t("Branch inicial", "Initial branch"));
                ui.text_edit_singleline(branch).labelled_by(label.id);
                initialize = ui.add_enabled(view.pending.is_none() && !branch.trim().is_empty(), primary_button(t("Configurar ambiente Git", "Set up Git environment"))).clicked();
            });
            if initialize {
                let branch = branch.trim().to_owned();
                view.configure(
                    ui,
                    store,
                    t(
                        "Repositório Git inicializado.",
                        "Git repository initialized.",
                    ),
                    move |path| git::initialize_repository(path, &branch),
                );
            }
            ui.add_space(6.0);
        }
        Some(git::Environment::Repository(repo)) if !repo.identity_ready => {
            let mut save = false;
            panel().show(ui, |ui| {
                ui.label(title(t("Configurar autor dos commits", "Set up commit identity"), 18.0));
                muted(ui, t("O Git precisa de nome e e-mail para criar commits. Estes dados serão salvos neste repositório e aparecerão nos commits.",
                    "Git needs a name and email to create commits. These details will be saved in this repository and shown on its commits."));
                let name_label = ui.label(t("Nome do autor", "Author name"));
                ui.text_edit_singleline(&mut view.author_name).labelled_by(name_label.id);
                let email_label = ui.label(t("E-mail do autor", "Author email"));
                ui.text_edit_singleline(&mut view.author_email).labelled_by(email_label.id);
                save = ui.add_enabled(view.pending.is_none() && !view.author_name.trim().is_empty() && !view.author_email.trim().is_empty(),
                    primary_button(t("Salvar identidade neste repositório", "Save identity in this repository"))).clicked();
            });
            if save {
                let name = view.author_name.clone();
                let email = view.author_email.clone();
                view.configure(
                    ui,
                    store,
                    t(
                        "Identidade Git salva neste repositório.",
                        "Git identity saved in this repository.",
                    ),
                    move |path| git::set_identity(path, &name, &email),
                );
            }
            ui.add_space(6.0);
        }
        Some(git::Environment::Repository(repo)) if repo.branch.is_empty() => {
            muted(
                ui,
                t(
                    "Selecione uma branch local no Git para criar commits.",
                    "Check out a local Git branch before creating commits.",
                ),
            );
        }
        _ => {}
    }
}

#[cfg(test)]
mod trust_tests {
    use super::*;

    #[test]
    fn initial_git_view_requires_consent_for_the_selected_project_and_folder() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open_profile(&temp.path().join("profile")).unwrap();
        let ctx = egui::Context::default();
        let mut fonts = egui::FontDefinitions::default();
        let defaults = fonts.families[&egui::FontFamily::Proportional].clone();
        fonts.families.insert(
            egui::FontFamily::Name(super::super::TITLE_FAMILY.into()),
            defaults,
        );
        ctx.set_fonts(fonts);
        let mut view = GitView::default();
        let mut project = Project {
            id: "example".into(),
            name: "Example".into(),
            revision: 1,
            data: serde_json::json!({"project":{"sourcePath":"first-folder"}}),
        };
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            show(&mut view, ui, &project, &store, Default::default());
        });
        assert!(!view.trusts_folder());
        assert!(view.pending.is_none());
        assert!(view.environment.is_none());
        view.folder_authorized = true;
        assert!(view.trusts_folder());
        project.data["project"]["sourcePath"] = "other-folder".into();
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            show(&mut view, ui, &project, &store, Default::default());
        });
        assert!(!view.trusts_folder());
        assert!(view.pending.is_none());
        project.data["project"]["sourcePath"] = "first-folder".into();
        project.id = "another-project".into();
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            show(&mut view, ui, &project, &store, Default::default());
        });
        assert!(!view.trusts_folder());
        assert!(view.pending.is_none());
    }
}

pub(super) fn show(
    view: &mut GitView,
    ui: &mut Ui,
    project: &Project,
    store: &Store,
    connection: GithubConnection<'_>,
) -> bool {
    let path = PathBuf::from(
        project.data["project"]["sourcePath"]
            .as_str()
            .unwrap_or_default(),
    );
    if project.id != view.project || path != view.folder {
        let pending = view.pending.take();
        let consent = crate::git_trust::approved_folder(store, &project.id, &path).ok();
        let folder_authorized = consent.is_some();
        let folder_persistent = consent.is_some_and(|(_, persistent)| persistent);
        let mut github = std::mem::take(&mut view.github);
        github.cancel_review();
        *view = GitView {
            project: project.id.clone(),
            folder: path,
            reload: true,
            pending,
            folder_authorized,
            folder_persistent,
            github,
            ..Default::default()
        };
    }
    heading(ui, t("Controle de versão", "Version control"), "");
    if view.trusts_folder() {
        view.poll(ui, store);
    }
    show_setup(view, ui, store);
    if view.trusts_folder() {
        show_toolbar(view, ui, store);
    }
    let repo = match &view.environment {
        Some(git::Environment::Repository(repo)) => Some(repo),
        _ => None,
    };
    let can_edit = view.confirm.is_none()
        && !view.github.reviewing()
        && (view.pending.is_none() || repo.is_none());
    let sign_in = view.github.show(
        ui,
        github::ProjectContext {
            catalogue: &crate::cloud::catalogue_path(store),
            id: &project.id,
            clone: repo,
        },
        connection,
        can_edit,
    );
    ui.add_space(6.0);
    if view.folder.as_os_str().is_empty() || !view.trusts_folder() {
        return sign_in;
    }
    let Some(git::Environment::Repository(repo)) = &view.environment else {
        return sign_in;
    };
    let upstream = repo
        .upstream
        .as_ref()
        .map(|(remote, r)| format!("{remote}/{}", r.trim_start_matches("refs/heads/")));
    let can_send = view.pending.is_none() && view.confirm.is_none() && !view.github.reviewing();
    let can_commit = repo.identity_ready && !repo.branch.is_empty() && !repo.merging;
    let mut choice = None;
    let mut resolved = None;
    ui.horizontal_wrapped(|ui| {
        let branch = if repo.branch.is_empty() {
            "HEAD (detached)"
        } else {
            &repo.branch
        };
        ui.label(title(branch, 18.0));
        if repo.merging {
            ui.label(t("Merge em andamento", "Merge in progress"));
        } else if let Some(target) = &upstream {
            ui.monospace(format!("→ {target}"));
            if ui
                .add_enabled(can_send, egui::Button::new("Pull"))
                .clicked()
            {
                view.confirm = Some(Decision::Pull);
            }
            if ui
                .add_enabled(can_send, egui::Button::new("Push"))
                .clicked()
            {
                view.confirm = Some(Decision::Push);
            }
        } else if repo.remotes.is_empty() {
            muted(
                ui,
                t(
                    "Nenhum remoto Git configurado.",
                    "No Git remote configured.",
                ),
            );
        } else if repo.branch.is_empty() || repo.head.is_empty() {
            muted(
                ui,
                t(
                    "A publicação requer um branch com pelo menos um commit.",
                    "Publishing requires a branch with at least one commit.",
                ),
            );
        } else {
            if !repo.remotes.contains(&view.remote) {
                view.remote = repo
                    .remotes
                    .iter()
                    .find(|s| s.as_str() == "origin")
                    .unwrap_or(&repo.remotes[0])
                    .clone();
            }
            ui.add_enabled_ui(can_send, |ui| {
                egui::ComboBox::from_label(t("Remoto", "Remote"))
                    .selected_text(&view.remote)
                    .show_ui(ui, |ui| {
                        for remote in &repo.remotes {
                            ui.selectable_value(&mut view.remote, remote.clone(), remote);
                        }
                    });
                if ui.button(t("Publicar branch", "Publish branch")).clicked() {
                    view.confirm = Some(Decision::Publish);
                }
            });
        }
    });
    ui.add_space(6.0);
    if repo.merging {
        panel().show(ui, |ui| {
            muted(ui, t(
                "Edite os arquivos em conflito no seu editor. Salve cada arquivo e clique em Marcar resolvido. Depois, conclua o merge para liberar o push.",
                "Edit the conflicting files in your editor. Save each file and click Mark resolved. Finish the merge to enable push."
            ));
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled(can_send && repo.can_finish_merge(),
                    primary_button(t("Concluir merge", "Finish merge"))).clicked() {
                    view.confirm = Some(Decision::FinishMerge);
                }
                if ui.add_enabled(can_send, egui::Button::new(t("Cancelar merge…", "Abort merge…"))).clicked() {
                    view.confirm = Some(Decision::AbortMerge);
                }
            });
        });
        ui.add_space(6.0);
    }
    panel().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(title(t("Arquivos alterados", "Changed files"), 18.0));
        if repo.files.is_empty() {
            muted(ui, t("A árvore de trabalho está limpa.", "Working tree is clean."));
            return;
        }
        if can_commit {
            let all = view.selection.len() == repo.files.len();
            let (action, help) = if all {
                (
                    t("Desmarcar todos", "Deselect all"),
                    t(
                        "Arquivos novos também ficarão desmarcados ao atualizar, até você voltar a selecionar algum.",
                        "New files will also stay unchecked on refresh until you select a file again.",
                    ),
                )
            } else {
                (
                    t("Selecionar todos", "Select all"),
                    t(
                        "Inclui todos os arquivos listados e os que aparecerem ao atualizar.",
                        "Include all listed files and any that appear on refresh.",
                    ),
                )
            };
            if ui
                .add_enabled(can_send, egui::Button::new(action))
                .on_hover_text(help)
                .clicked()
            {
                view.new_files_unselected = all;
                if all {
                    view.selection.clear();
                } else {
                    view.selection.extend(repo.files.iter().map(|f| f.path.clone()));
                }
            }
        }
        let row_height = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical()
            .id_salt(("git-file-list", &view.project))
            .max_height(220.0)
            .show_rows(ui, row_height, repo.files.len(), |ui, visible| {
                for file in &repo.files[visible] {
                    ui.push_id(&file.path, |ui| ui.horizontal(|ui| {
                        ui.monospace(format!("{}{}", file.index, file.worktree))
                            .on_hover_text(t("Primeira coluna: stage. Segunda: árvore de trabalho. ?? indica arquivo novo.",
                                             "First column: staged. Second: working tree. ?? means untracked."));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if repo.merging && file.conflicted() && ui.add_enabled(can_send,
                                egui::Button::new(t("Marcar resolvido", "Mark resolved"))).clicked() {
                                resolved = Some(file.path.clone());
                            }
                            let active = view.diff.as_ref().is_some_and(|d| d.0 == file.path);
                            if ui.add_enabled(can_send && view.pending_diff.is_none(),
                                egui::Button::selectable(active, t("Ver diff", "View diff"))).clicked() {
                                choice = Some(file.path.clone());
                            }
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                                if repo.merging {
                                    ui.label(file.path.as_str()).on_hover_text(&file.path);
                                } else {
                                    let mut selected = view.selection.contains(&file.path);
                                    let check = ui.add_enabled(can_send && can_commit,
                                        egui::Checkbox::new(&mut selected, file.path.as_str()));
                                    if check.on_hover_text(&file.path).changed() {
                                        if selected {
                                            view.selection.insert(file.path.clone());
                                            view.new_files_unselected = false;
                                        } else {
                                            view.selection.remove(&file.path);
                                        }
                                    }
                                }
                            });
                        });
                    }));
                }
            });
        if !can_commit {
            return;
        }
        ui.add_space(8.0);
        let label = ui.label(title(t("Mensagem do commit (opcional nesta etapa)", "Commit message (optional at this step)"), 14.0));
        ui.add_enabled(can_send, egui::TextEdit::multiline(&mut view.message)
            .id_salt("git-commit-draft").desired_rows(2).desired_width(f32::INFINITY)).labelled_by(label.id);
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(can_send && !view.selection.is_empty(),
                primary_button(t("Revisar commit", "Review commit"))).clicked() {
                view.confirm = Some(Decision::Commit);
                view.focus_commit_message = view.message.trim().is_empty();
            }
            let selected = if view.selection.len() == 1 {
                t("selecionado", "selected")
            } else {
                t("selecionados", "selected")
            };
            ui.label(format!("{} {} {} {selected}", view.selection.len(), t("de", "of"), repo.files.len()));
        });
        if view.selection.is_empty() {
            muted(ui, t("Clique no nome de pelo menos um arquivo para liberar a revisão.",
                        "Select at least one file by name to enable review."));
        } else if view.pending.is_some() {
            muted(ui, t("Aguarde o Git concluir a operação para revisar.", "Wait for the Git operation to finish before reviewing."));
        }
    });
    if let Some(path) = resolved {
        let repo = repo.clone();
        view.report = None;
        view.start(ui, store, move |_| {
            Ok(Done::Changed(git::mark_resolved(&repo, &path)?))
        });
        return sign_in;
    }
    if let Some(path) = choice {
        let repo = repo.clone();
        let (tx, rx) = mpsc::channel();
        view.pending_diff = Some(rx);
        let ctx = ui.ctx().clone();
        let store = store.clone();
        let project = view.project.clone();
        let folder = view.folder.clone();
        std::thread::spawn(move || {
            let diff = crate::git_trust::check(&store, &project, &folder)
                .map_err(|e| GitFailure::Trust(e.to_string()))
                .and_then(|_| {
                    git::diff(&repo, &path)
                        .map(|(staged, work)| (path, staged, work))
                        .map_err(|e| GitFailure::Operation(format!("{e:#}")))
                });
            let _ = tx.send(diff);
            ctx.request_repaint();
        });
    }
    if view.pending_diff.is_some() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(t("Carregando diff…", "Loading diff…"));
        });
    }
    if let Some((path, stage, work)) = &view.diff {
        ui.add_space(8.0);
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.monospace(path);
            for (label, text) in [
                (t("No stage", "Staged"), stage),
                (t("Na pasta de trabalho", "Working tree"), work),
            ] {
                if !text.is_empty() {
                    ui.label(title(label, 14.0));
                    egui::ScrollArea::both()
                        .id_salt(("git-diff", label))
                        .max_height(230.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(egui::RichText::new(text).monospace())
                                    .extend()
                                    .selectable(true),
                            );
                        });
                }
            }
            if work.is_empty() && stage.is_empty() {
                muted(
                    ui,
                    t(
                        "O arquivo não tem diferenças de texto.",
                        "This file has no text differences.",
                    ),
                );
            }
        });
    }
    if let Some(action) = view.confirm {
        confirm(
            view,
            ui,
            store,
            action,
            upstream.as_deref().unwrap_or_default(),
        );
    }
    if let Some(request) = view.github.confirm(ui.ctx()) {
        let catalogue = crate::cloud::catalogue_path(store);
        view.report = None;
        view.start(ui, store, move |_| {
            Ok(Done::Changed(request.execute(&catalogue)?))
        });
    }
    sign_in
}

fn show_toolbar(view: &mut GitView, ui: &mut Ui, store: &Store) {
    ui.horizontal_wrapped(|ui| {
        if !matches!(
            view.environment,
            Some(git::Environment::Uninitialized { .. })
        ) {
            ui.monospace(view.folder.display().to_string());
        }
        if ui
            .add_enabled(
                view.pending.is_none(),
                egui::Button::new(t("Atualizar Git", "Refresh Git")),
            )
            .clicked()
        {
            view.report = None;
            view.invalidate();
            ui.ctx().request_repaint();
        }
        if view.pending.is_some() {
            ui.spinner();
        }
        ui.add_enabled_ui(
            view.pending.is_none() && view.confirm.is_none() && !view.github.reviewing(),
            |ui| {
                if !view.folder_persistent
                    && ui
                        .link(t("Lembrar neste PC", "Remember on this PC"))
                        .clicked()
                {
                    grant_folder(view, store, true);
                }
                if ui.link(t("Esquecer pasta", "Forget folder")).clicked() {
                    match crate::git_trust::revoke(store, &view.project) {
                        Ok(()) => {
                            view.clear_trust();
                            view.report = None;
                        }
                        Err(error) => view.report = Some(error.to_string()),
                    }
                    ui.ctx().request_repaint();
                }
            },
        );
    });
    if let Some(message) = &view.report {
        panel().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(title(t("Resultado do Git", "Git output"), 15.0));
                if ui.button(t("Copiar", "Copy")).clicked() {
                    ui.ctx().copy_text(message.clone());
                }
            });
            ui.add(
                egui::Label::new(egui::RichText::new(message).monospace())
                    .selectable(true)
                    .wrap(),
            );
        });
    }
}

fn confirm(view: &mut GitView, ui: &Ui, store: &Store, action: Decision, upstream: &str) {
    let Some(git::Environment::Repository(repo)) = &view.environment else {
        return;
    };
    if action == Decision::Commit
        && (!repo.identity_ready || repo.branch.is_empty() || view.selection.is_empty())
    {
        view.confirm = None;
        return;
    }
    let caption = match action {
        Decision::Commit => t("Criar commit", "Create commit"),
        Decision::Pull => "Pull",
        Decision::Push => "Push",
        Decision::Publish => t("Publicar branch", "Publish branch"),
        Decision::FinishMerge => t("Concluir merge", "Finish merge"),
        Decision::AbortMerge => t("Cancelar merge", "Abort merge"),
    };
    let mut yes = false;
    let mut no = false;
    let modal=egui::Modal::new(egui::Id::new("git-confirm")).show(ui.ctx(),|ui| {
        ui.set_max_width(480.0);
        ui.label(title(caption,19.0));
        match action {
            Decision::Commit => {
                muted(ui,t("O commit inclui as alterações completas destes arquivos, inclusive trechos ainda fora do stage.","The commit includes all working-tree changes in these files, including unstaged hunks."));
                let files = if view.selection.len() == 1 {
                    t("arquivo no commit", "file in this commit")
                } else {
                    t("arquivos no commit", "files in this commit")
                };
                ui.label(format!("{} {files}", view.selection.len()));
                let row_height = ui.text_style_height(&egui::TextStyle::Monospace);
                egui::ScrollArea::vertical().id_salt("git-confirm-files").max_height(160.0)
                    .show_rows(ui, row_height, view.selection.len(), |ui, rows| {
                        for path in view.selection.iter().skip(rows.start).take(rows.len()) {
                            ui.add(egui::Label::new(egui::RichText::new(path).monospace()).truncate())
                                .on_hover_text(path);
                        }
                    });
                let label = ui.label(title(t("Mensagem do commit", "Commit message"), 14.0));
                let message = ui.add(egui::TextEdit::multiline(&mut view.message)
                    .id_salt("git-review-message").desired_rows(2).desired_width(f32::INFINITY))
                    .labelled_by(label.id);
                if std::mem::take(&mut view.focus_commit_message) {
                    message.request_focus();
                }
                if view.message.trim().is_empty() {
                    muted(ui,t("Escreva uma mensagem para criar o commit.", "Enter a message to create the commit."));
                }
            }
            Decision::Pull => {
                ui.label(format!("{upstream} → {}",repo.branch));
                muted(ui,t("O pull pode atualizar arquivos locais. O Git só avança o branch se for possível usar fast-forward.","Pull may update local files. Git will only advance the branch with a fast-forward."));
            }
            Decision::Push => {
                ui.label(format!("{} → {upstream}",repo.branch));
                muted(ui,t("Os commits locais serão publicados neste branch remoto.","Local commits will be published to this remote branch."));
            }
            Decision::Publish => {
                ui.label(format!("{} → {}/{}",repo.branch,view.remote,repo.branch));
                muted(ui,t("O Git enviará os commits e configurará esse branch remoto como upstream.","Git will publish the commits and set this remote branch as the upstream."));
            }
            Decision::FinishMerge => {
                muted(ui, t("Cria o commit que une os dois históricos com os arquivos já resolvidos.",
                    "Create the commit joining both histories with the resolved files."));
            }
            Decision::AbortMerge => {
                muted(ui, t("Encerra o merge e descarta as resoluções feitas durante a integração.",
                    "Abort the merge and discard resolutions made during the integration."));
            }
        }
        ui.horizontal(|ui| {
            let ready = action != Decision::Commit || !view.message.trim().is_empty();
            yes = ui.add_enabled(ready, primary_button(caption)).clicked();
            no = ui.button(t("Cancelar","Cancel")).clicked();
        });
    });
    if no || modal.should_close() {
        view.confirm = None;
    }
    if yes {
        let repo = repo.clone();
        view.confirm = None;
        view.report = None;
        match action {
            Decision::Commit => {
                let paths = view.selection.iter().cloned().collect::<Vec<_>>();
                let message = view.message.clone();
                view.start(ui, store, move |_| {
                    let output = git::commit(&repo, &paths, &message)?;
                    Ok(Done::Committed {
                        output,
                        paths,
                        message,
                    })
                });
            }
            Decision::Pull | Decision::Push => {
                view.start(ui, store, move |_| {
                    Ok(Done::Changed(git::transfer(
                        &repo,
                        action == Decision::Push,
                    )?))
                });
            }
            Decision::Publish => {
                let remote = view.remote.clone();
                view.start(ui, store, move |_| {
                    Ok(Done::Changed(git::publish(&repo, &remote)?))
                });
            }
            Decision::FinishMerge | Decision::AbortMerge => {
                view.start(ui, store, move |_| {
                    Ok(Done::Changed(git::finish_merge(
                        &repo,
                        action == Decision::AbortMerge,
                    )?))
                });
            }
        }
    }
}
