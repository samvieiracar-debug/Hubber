use super::{HubApp, Section, i18n::choose as t, muted, panel, primary_button, title};
use crate::{
    cloud::{self, Config, GithubAccount, Policy, Provider, Saved},
    cloud_remote, cloud_sync,
    store::Store,
};
use anyhow::Result;
use eframe::egui::{self, Ui};
use std::{path::PathBuf, sync::mpsc};

enum Completed {
    Uploaded,
    PublicBackupReview(cloud_remote::GithubRepo),
    BackupSaved(Saved, Policy, cloud_remote::GithubRepo),
    LocalBackup(PathBuf),
    Restored(PathBuf),
    Downloaded(tempfile::TempDir, Option<String>),
    Browser(BrowserAccount),
    Github(GithubAccount),
    Plan(Saved, cloud_sync::Plan),
    Synced,
}

struct BrowserAccount {
    secret: String,
    google_client: String,
}

fn remember_login(path: &std::path::Path, account: GithubAccount) -> Result<Completed> {
    if let Err(error) = cloud::remember_github_account(path, &account) {
        // The new, uniquely scoped login has not been attached to the catalogue.
        let _ = crate::cloud_oauth::forget_github(&account.marker);
        return Err(error.context("Não foi possível salvar a conta GitHub neste PC."));
    }
    Ok(Completed::Github(account))
}

fn sign_in_github(path: &std::path::Path) -> Result<Completed> {
    remember_login(path, crate::cloud_oauth::github_login()?)
}

fn repo_visibility(private: bool) -> &'static str {
    if private {
        t("Privado", "Private")
    } else {
        t("Público", "Public")
    }
}

fn same_repo(draft: &Config, repo: &cloud_remote::GithubRepo) -> bool {
    draft.owner.eq_ignore_ascii_case(&repo.owner) && draft.repo.eq_ignore_ascii_case(&repo.name)
}

fn backup_location(config: &Config) -> String {
    if config.provider != Provider::Github {
        return config.provider.label().into();
    }
    let scope = if config.allows_public_github() {
        t("envio público autorizado", "public uploads allowed")
    } else {
        t("somente privado", "private only")
    };
    format!(
        "GitHub · {}/{} · {} · {scope}",
        config.owner, config.repo, config.branch
    )
}

fn saved_destination_message() -> String {
    t(
        "Destino salvo. Em Todos os projetos, escolha Fazer backup agora ou Sincronizar PCs.",
        "Destination saved. Under All projects, choose Back up now or Sync PCs.",
    )
    .into()
}

#[derive(Default)]
struct RepoPicker {
    visibility: cloud_remote::GithubVisibility,
    use_account: bool,
    items: Vec<cloud_remote::GithubRepo>,
    next_page: Option<u32>,
    loading: Option<u32>,
    error: Option<String>,
    filter: String,
    request: Option<u32>,
    find_choices: bool,
    autofill: Option<Config>,
}

enum RestoreSource {
    Downloaded(tempfile::TempDir),
    Local(PathBuf),
}
impl RestoreSource {
    fn path(&self) -> PathBuf {
        match self {
            Self::Downloaded(dir) => dir.path().join("hub.sqlite3"),
            Self::Local(file) => file.clone(),
        }
    }
}

struct Conflicts {
    target: Saved,
    plan: cloud_sync::Plan,
    choices: Vec<Option<bool>>,
}

pub(super) struct CloudView {
    path: PathBuf,
    policy: Policy,
    saved: Saved,
    draft: Config,
    secret: String,
    rx: Option<mpsc::Receiver<Result<Completed, String>>>,
    restore: Option<(RestoreSource, Option<String>)>,
    conflicts: Option<Conflicts>,
    forget: bool,
    account: Option<BrowserAccount>,
    app_id: String,
    google_id_input: String,
    google_secret_input: String,
    azure_input: String,
    tenant_input: String,
    signing_in: bool,
    project_sign_in: bool,
    project_login_error: Option<String>,
    login_error: Option<String>,
    github: Option<GithubAccount>,
    github_linked: bool,
    use_github: bool,
    disconnect_account: bool,
    picker: Option<RepoPicker>,
    repo_rx: Option<mpsc::Receiver<Result<cloud_remote::GithubRepos, String>>>,
    reveal_destination: bool,
    resume_repos_on_show: bool,
    suggested_repo: Option<Config>,
    backup_repo: Option<cloud_remote::GithubRepo>,
    default_owner: Option<String>,
}

impl CloudView {
    pub(super) fn project_github_connection(&self) -> super::git_ui::GithubConnection<'_> {
        super::git_ui::GithubConnection {
            account: self.github.as_ref(),
            busy: self.busy(),
            signing_in: self.project_sign_in,
            error: self.project_login_error.as_deref(),
        }
    }

    pub(super) fn sign_in_from_project(&mut self, ctx: &egui::Context) {
        if !self.busy() && self.github.is_none() {
            self.project_sign_in = true;
            self.project_login_error = None;
            let path = self.path.clone();
            self.run(ctx, move || sign_in_github(&path));
        }
    }

    pub(super) fn load(store: &Store) -> Result<Self> {
        let path = cloud::catalogue_path(store);
        let policy = cloud::policy(&path)?;
        let mut saved = cloud::load(&path, policy.provider)?;
        let (github, login_error) = match cloud::github_account(&path) {
            Ok(account) => (account, None),
            Err(error) => (None, Some(format!("{error:#}"))),
        };
        if github.is_some() && !saved.ready() && saved.config.provider != Provider::Github {
            saved = cloud::load(&path, Provider::Github)?;
        }
        let draft = saved.config.clone();
        let app_id = cloud::login_app_id(&path, &saved)?;
        let google_id_input = if draft.provider == Provider::Drive {
            app_id.clone()
        } else {
            String::new()
        };
        let tenant_input = if draft.provider == Provider::Azure {
            cloud::azure_tenant(&path)?
        } else {
            String::new()
        };
        let mut view = Self {
            path,
            policy,
            saved,
            draft,
            secret: String::new(),
            rx: None,
            restore: None,
            conflicts: None,
            forget: false,
            account: None,
            google_id_input,
            google_secret_input: String::new(),
            azure_input: app_id.clone(),
            tenant_input,
            app_id,
            signing_in: false,
            project_sign_in: false,
            project_login_error: None,
            login_error,
            github,
            github_linked: false,
            use_github: false,
            disconnect_account: false,
            picker: None,
            repo_rx: None,
            reveal_destination: false,
            resume_repos_on_show: true,
            suggested_repo: None,
            backup_repo: None,
            default_owner: None,
        };
        view.refresh_github_destination();
        Ok(view)
    }

    fn refresh_github_destination(&mut self) {
        self.github_linked = false;
        self.use_github = false;
        if self.draft.provider == Provider::Github
            && let Some(account) = &self.github
        {
            if self.draft.owner.trim().is_empty() {
                self.draft.owner = account.login.clone();
                self.default_owner = Some(account.login.clone());
            }
            match self.saved.uses_github_account(account) {
                Ok(linked) => {
                    self.github_linked = linked;
                    self.use_github = linked || !self.saved.ready();
                }
                Err(error) => self.login_error = Some(format!("{error:#}")),
            }
        }
    }

    fn select(&mut self, provider: Provider) -> Result<()> {
        self.saved = cloud::load(&self.path, provider)?;
        self.draft = self.saved.config.clone();
        self.secret.clear();
        self.account = None;
        self.app_id = cloud::login_app_id(&self.path, &self.saved)?;
        self.google_id_input = if provider == Provider::Drive {
            self.app_id.clone()
        } else {
            String::new()
        };
        self.google_secret_input.clear();
        self.azure_input = self.app_id.clone();
        self.tenant_input = if provider == Provider::Azure {
            cloud::azure_tenant(&self.path)?
        } else {
            String::new()
        };
        self.forget = false;
        self.login_error = None;
        self.disconnect_account = false;
        self.picker = None;
        self.repo_rx = None;
        self.reveal_destination = false;
        self.suggested_repo = None;
        self.default_owner = None;
        self.backup_repo = None;
        self.resume_repos_on_show = false;
        if provider == Provider::Github {
            match cloud::github_account(&self.path) {
                Ok(account) => self.github = account,
                Err(error) => {
                    self.github = None;
                    self.login_error = Some(format!("{error:#}"));
                }
            }
        }
        self.refresh_github_destination();
        self.resume_repos_on_show = provider == Provider::Github && !self.saved.ready();
        Ok(())
    }

    fn run(&mut self, ctx: &egui::Context, f: impl FnOnce() -> Result<Completed> + Send + 'static) {
        if self.rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        self.rx = Some(rx);
        std::thread::spawn(move || {
            let result = f().map_err(|e| format!("{e:#}"));
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    pub(super) fn poll(
        &mut self,
        ctx: &egui::Context,
        status: &mut Option<(String, bool)>,
    ) -> bool {
        let reload = self.poll_operation(status);
        self.poll_repositories();
        if let Some(page) = self.picker.as_mut().and_then(|p| p.request.take()) {
            self.list_repositories(ctx, page);
        }
        reload
    }

    fn poll_operation(&mut self, status: &mut Option<(String, bool)>) -> bool {
        let Some(rx) = &self.rx else { return false };
        let result = match rx.try_recv() {
            Ok(v) => v,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => Err(t(
                "A operação de nuvem foi interrompida.",
                "The cloud operation stopped.",
            )
            .into()),
        };
        self.rx = None;
        let was_signing_in = std::mem::take(&mut self.signing_in);
        let from_project = std::mem::take(&mut self.project_sign_in);
        let mut reload = false;
        let message = match result {
            Ok(Completed::PublicBackupReview(repo)) => {
                self.draft.github_public_repo = None;
                self.backup_repo = Some(repo);
                self.reveal_destination = true;
                t("O repositório é público. Confira o que será compartilhado e autorize o destino.",
                  "This repository is public. Review what will be shared and authorize the destination.").into()
            }
            Ok(Completed::BackupSaved(saved, policy, repo)) => {
                self.backup_repo = Some(repo);
                self.apply_saved_destination(saved, policy);
                saved_destination_message()
            }
            Err(error) => {
                if from_project {
                    self.project_login_error = Some(error.clone());
                }
                if was_signing_in {
                    self.login_error = Some(error.clone());
                }
                *status = Some((error, true));
                return false;
            }
            Ok(Completed::Uploaded) => {
                if let Ok(saved) = cloud::load(&self.path, self.saved.config.provider) {
                    self.saved.last_backup = saved.last_backup;
                }
                t("Backup enviado.", "Backup uploaded.").to_owned()
            }
            Ok(Completed::LocalBackup(path)) => format!(
                "{} {}",
                t("Backup local salvo em", "Local backup saved at"),
                path.display()
            ),
            Ok(Completed::Restored(previous)) => {
                reload = true;
                format!(
                    "{} {}",
                    t(
                        "Backup restaurado. Cópia local anterior em",
                        "Backup restored. Previous local copy at"
                    ),
                    previous.display()
                )
            }
            Ok(Completed::Downloaded(dir, id)) => {
                self.restore = Some((RestoreSource::Downloaded(dir), id));
                return false;
            }
            Ok(Completed::Browser(account)) => {
                self.secret.clear();
                self.account = Some(account);
                t(
                    "Conta autorizada. Salve o destino para usá-la nos backups e na sincronização.",
                    "Account authorized. Save the destination to use it for backups and sync.",
                )
                .to_owned()
            }
            Ok(Completed::Github(account)) => {
                let message = format!(
                    "{} @{}",
                    t("GitHub conectado como", "Signed in to GitHub as"),
                    account.login
                );
                if from_project {
                    self.github = Some(account);
                    self.refresh_github_destination();
                    *status = Some((message, false));
                    return false;
                }
                if !self.saved.ready() {
                    if self.suggested_repo.as_ref() == Some(&self.draft) {
                        self.draft.owner.clear();
                        self.draft.repo.clear();
                        self.draft.branch = "main".into();
                    } else if self.draft.repo.is_empty()
                        && self.default_owner.as_ref() == Some(&self.draft.owner)
                    {
                        self.draft.owner.clear();
                    }
                }
                self.github = Some(account);
                self.suggested_repo = None;
                self.account = None;
                self.picker = None;
                self.login_error = None;
                self.disconnect_account = false;
                self.refresh_github_destination();
                self.use_github = true;
                self.prepare_repo_search();
                message
            }
            Ok(Completed::Plan(target, plan)) => {
                self.conflicts = Some(Conflicts {
                    choices: vec![None; plan.conflicts.len()],
                    target,
                    plan,
                });
                return false;
            }
            Ok(Completed::Synced) => {
                reload = true;
                t(
                    "Projetos sincronizados com a nuvem.",
                    "Projects synced with the cloud.",
                )
                .to_owned()
            }
        };
        *status = Some((message, false));
        reload
    }

    fn target(&self) -> Result<Saved> {
        cloud::load(&self.path, cloud::policy(&self.path)?.provider)
    }

    fn transfer(
        &mut self,
        ctx: &egui::Context,
        store: &Store,
        target: Saved,
        id: Option<String>,
        restore: bool,
    ) {
        let store = store.clone();
        self.run(ctx, move || {
            let _lock = cloud::open_transfer_lock(&store)?;
            if restore {
                Ok(Completed::Downloaded(
                    cloud::download(&target, id.as_deref())?,
                    id,
                ))
            } else {
                cloud::upload(&store, &target, id.as_deref(), false)?;
                Ok(Completed::Uploaded)
            }
        });
    }

    fn sync(&mut self, ctx: &egui::Context, store: &Store, target: Saved) {
        let store = store.clone();
        self.run(ctx, move || {
            let _lock = cloud::open_transfer_lock(&store)?;
            let plan = cloud_sync::prepare(&store, &target)?;
            if plan.conflicts.is_empty() {
                cloud_sync::apply(&store, &target, plan, &[])?;
                Ok(Completed::Synced)
            } else {
                Ok(Completed::Plan(target, plan))
            }
        });
    }

    #[cfg(windows)]
    fn local_restore(&mut self, id: Option<String>) {
        if let Some(file) = rfd::FileDialog::new()
            .add_filter("SQLite", &["sqlite3", "db", "sqlite"])
            .pick_file()
        {
            self.restore = Some((RestoreSource::Local(file), id));
        }
    }

    pub(super) fn busy(&self) -> bool {
        self.rx.is_some() || self.restore.is_some() || self.conflicts.is_some()
    }

    fn prepare_repo_search(&mut self) {
        self.repo_rx = None;
        self.resume_repos_on_show = false;
        if !self.showing_github() || !self.can_list_backup_repos() {
            return;
        }
        let autofill = !self.saved.ready()
            && self.draft.repo.trim().is_empty()
            && (self.draft.owner.is_empty()
                || self.default_owner.as_ref() == Some(&self.draft.owner))
            && (self.draft.branch.is_empty() || self.draft.branch == "main")
            && self.secret.trim().is_empty();
        self.picker = Some(RepoPicker {
            request: Some(1),
            find_choices: true,
            use_account: self.use_github && self.secret.trim().is_empty(),
            autofill: autofill.then(|| self.draft.clone()),
            ..Default::default()
        });
    }

    fn github_secret(&self) -> &str {
        if self.secret.trim().is_empty()
            && self.use_github
            && !self.github_linked
            && let Some(account) = &self.github
        {
            &account.marker
        } else {
            self.secret.trim()
        }
    }

    fn can_list_backup_repos(&self) -> bool {
        self.saved.ready() || !self.github_secret().is_empty()
    }

    fn list_repositories(&mut self, ctx: &egui::Context, page: u32) {
        if self.repo_rx.is_some() {
            return;
        }
        let saved = self.saved.clone();
        let secret = self.github_secret().to_owned();
        let picker = self.picker.get_or_insert_with(RepoPicker::default);
        let visibility = picker.visibility;
        picker.loading = Some(page);
        picker.error = None;
        let (tx, rx) = mpsc::channel();
        self.repo_rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = saved
                .github_backup_repositories(&secret, page, visibility)
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    fn poll_repositories(&mut self) {
        let Some(rx) = &self.repo_rx else { return };
        let result = match rx.try_recv() {
            Ok(value) => value,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err(t(
                "A consulta aos repositórios foi interrompida.",
                "The repository search stopped.",
            )
            .into()),
        };
        self.repo_rx = None;
        let Some(picker) = self.picker.as_mut() else {
            return;
        };
        let page = picker.loading.take();
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                picker.error = Some(error);
                picker.next_page = page;
                return;
            }
        };
        picker.next_page = result.next_page;
        picker.error = None;
        for repo in result.items {
            if !picker
                .items
                .iter()
                .any(|item| item.name == repo.name && item.owner == repo.owner)
            {
                picker.items.push(repo);
            }
        }
        if !picker.find_choices {
            return;
        }
        if picker.items.len() < 2 && picker.next_page.is_some() {
            picker.request = picker.next_page;
            return;
        }
        picker.find_choices = false;
        if let [repo] = picker.items.as_slice()
            && repo.private
            && picker.next_page.is_none()
            && picker.autofill.take().as_ref() == Some(&self.draft)
            && self.secret.trim().is_empty()
        {
            self.draft.owner = repo.owner.clone();
            self.draft.repo = repo.name.clone();
            self.draft.branch = repo.branch.clone();
            self.draft.github_public_repo = None;
            self.backup_repo = Some(repo.clone());
            self.suggested_repo = Some(self.draft.clone());
            self.use_github = true;
            self.picker = None;
        }
    }

    fn repository_picker(&mut self, ui: &mut Ui) {
        let Some(picker) = self.picker.as_mut() else {
            let choose = if self.draft.repo.is_empty() {
                primary_button(t(
                    "Escolher repositório de backup…",
                    "Choose backup repository…",
                ))
            } else {
                egui::Button::new(t("Trocar repositório…", "Change repository…"))
            };
            if ui.add(choose).clicked() {
                self.prepare_repo_search();
                ui.ctx().request_repaint();
            }
            return;
        };

        let mut visibility = picker.visibility;
        ui.horizontal_wrapped(|ui| {
            for (option, caption) in [
                (cloud_remote::GithubVisibility::All, t("Todos", "All")),
                (
                    cloud_remote::GithubVisibility::Public,
                    t("Públicos", "Public"),
                ),
                (
                    cloud_remote::GithubVisibility::Private,
                    t("Privados", "Private"),
                ),
            ] {
                ui.selectable_value(&mut visibility, option, caption);
            }
        });
        if visibility != picker.visibility {
            self.repo_rx = None;
            *picker = RepoPicker {
                visibility,
                use_account: picker.use_account,
                request: Some(1),
                ..Default::default()
            };
            ui.ctx().request_repaint();
        }
        let loading = picker.loading.is_some() || picker.request.is_some();
        if loading {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(t(
                    "Buscando repositórios de backup…",
                    "Loading backup repositories…",
                ));
            });
        }
        if let Some(error) = &picker.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        let mut selection = None;
        if !picker.items.is_empty() {
            input(
                ui,
                t("Filtrar repositórios", "Filter repositories"),
                &mut picker.filter,
                false,
                t("Nome ou organização", "Name or organization"),
            );
            let filter = picker.filter.trim().to_lowercase();
            egui::ScrollArea::vertical()
                .id_salt("github-repositories")
                .max_height(180.0)
                .show(ui, |ui| {
                    let mut any = false;
                    for repo in &picker.items {
                        let full_name = format!("{}/{}", repo.owner, repo.name);
                        if full_name.to_lowercase().contains(&filter) {
                            any = true;
                            if ui
                                .selectable_label(
                                    self.draft.owner == repo.owner && self.draft.repo == repo.name,
                                    format!("{full_name} · {}", repo_visibility(repo.private)),
                                )
                                .clicked()
                            {
                                selection = Some(repo);
                            }
                        }
                    }
                    if !any {
                        muted(
                            ui,
                            t("Nenhum resultado nesta lista.", "No matches in this list."),
                        );
                    }
                });
        } else if !loading && picker.error.is_none() {
            muted(
                ui,
                t(
                    "Nenhum repositório com permissão de gravação neste filtro. Você pode escolher outro filtro ou criar um repositório.",
                    "No writable repositories match this filter. Choose another filter or create a repository.",
                ),
            );
            ui.hyperlink_to(
                t(
                    "Criar repositório no GitHub",
                    "Create a repository on GitHub",
                ),
                "https://github.com/new",
            );
        }
        let mut load_page = None;
        let mut close = false;
        ui.horizontal_wrapped(|ui| {
            if !loading && let Some(page) = picker.next_page {
                let label = if picker.error.is_some() {
                    t("Tentar novamente", "Try again")
                } else {
                    t("Carregar mais", "Load more")
                };
                if ui.button(label).clicked() {
                    load_page = Some(page);
                }
            }
            if !loading
                && picker.error.is_none()
                && picker.items.is_empty()
                && picker.next_page.is_none()
                && ui.button(t("Atualizar lista", "Refresh list")).clicked()
            {
                picker.find_choices = true;
                load_page = Some(1);
            }
            close = ui.button(t("Fechar lista", "Close list")).clicked();
        });
        if let Some(repo) = selection {
            if picker.use_account {
                self.use_github = true;
                self.secret.clear();
            }
            if repo.private || !same_repo(&self.draft, repo) {
                self.draft.github_public_repo = None;
            }
            self.backup_repo = Some(repo.clone());
            self.draft.owner = repo.owner.clone();
            self.draft.repo = repo.name.clone();
            self.draft.branch = repo.branch.clone();
            self.suggested_repo = None;
            self.picker = None;
            self.repo_rx = None;
            self.reveal_destination = true;
        } else if close {
            self.picker = None;
            self.repo_rx = None;
        } else if let Some(page) = load_page {
            self.list_repositories(ui.ctx(), page);
        }
    }

    fn github_controls(&mut self, ui: &mut Ui) {
        let Some(account) = self.github.as_ref() else {
            return;
        };
        if !self.secret.trim().is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(t(
                    "O destino usará o token pessoal informado.",
                    "The destination will use the personal token you entered.",
                ));
                if ui
                    .button(t("Usar a conta conectada", "Use the signed-in account"))
                    .clicked()
                {
                    self.secret.clear();
                    self.use_github = true;
                    self.picker = None;
                    self.repo_rx = None;
                }
            });
        }
        if !self.github_linked && self.saved.ready() && self.secret.trim().is_empty() {
            if ui
                .checkbox(
                    &mut self.use_github,
                    format!(
                        "{} @{}",
                        t("Ao salvar, usar a conta", "When saving, use account"),
                        account.login
                    ),
                )
                .changed()
            {
                self.picker = None;
                self.repo_rx = None;
            }
        }
        if self.github_linked
            && self.secret.trim().is_empty()
            && self.policy.provider == Provider::Github
            && self.draft == self.saved.config
        {
            ui.label(format!(
                "{} {}/{}",
                t("Destino salvo ·", "Saved destination ·"),
                self.saved.config.owner,
                self.saved.config.repo
            ));
            muted(
                ui,
                t(
                    "Em Todos os projetos, use “Fazer backup agora” ou “Sincronizar PCs”.",
                    "Under All projects, choose “Back up now” or “Sync PCs”.",
                ),
            );
        } else if self.draft.repo.trim().is_empty()
            && self.picker.as_ref().is_some_and(|p| !p.items.is_empty())
        {
            ui.label(t(
                "Escolha o repositório da lista onde o Hub deve guardar os backups.",
                "Choose the repository in this list where the Hub should store backups.",
            ));
        } else if self.suggested_repo.as_ref() == Some(&self.draft) {
            ui.label(format!(
                "{} {}/{}. {}",
                t(
                    "Encontrei um repositório privado para backup e preenchi os campos de",
                    "I found one private repository for backup and filled in the details for"
                ),
                self.draft.owner,
                self.draft.repo,
                t(
                    "Confira e clique em “Salvar e usar este destino”.",
                    "Review the details and click “Save and use this destination”."
                )
            ));
        } else if !self.draft.repo.trim().is_empty() {
            ui.label(t(
                "Confira o repositório abaixo e clique em “Salvar e usar este destino”.",
                "Review the repository below and click “Save and use this destination”.",
            ));
        }
    }

    fn remember_google_app(&mut self, client: &crate::drive_login::DesktopClient) -> Result<()> {
        cloud::save_google_app(&self.path, client)?;
        self.app_id.clone_from(&client.client_id);
        self.google_id_input.clone_from(&client.client_id);
        self.google_secret_input.clear();
        self.login_error = None;
        Ok(())
    }

    fn google_login_client(&mut self) -> Result<crate::drive_login::DesktopClient> {
        let client =
            if self.google_id_input.trim() != self.app_id || !self.google_secret_input.is_empty() {
                crate::drive_login::DesktopClient::from_fields(
                    &self.google_id_input,
                    &self.google_secret_input,
                )?
            } else {
                cloud::google_app(&self.path, &self.saved)?.ok_or_else(|| anyhow::anyhow!(
                "Preencha o Client ID e o Client Secret do aplicativo Google ou importe o JSON."
            ))?
            };
        self.remember_google_app(&client)?;
        Ok(client)
    }

    fn google_setup(&mut self, ui: &mut Ui, status: &mut Option<(String, bool)>) {
        egui::CollapsingHeader::new(t("Aplicativo OAuth do Google Drive", "Google Drive OAuth application"))
            .id_salt("google_desktop_app_setup")
            .default_open(self.app_id.is_empty())
            .show(ui, |ui| {
                muted(ui, t(
                    "No Google Cloud, ative a API do Drive e crie um cliente OAuth do tipo Aplicativo para computador. Cole os dados do cliente aqui ou importe o JSON.",
                    "In Google Cloud, enable the Drive API and create a Desktop app OAuth client. Enter the client details here or import its JSON.",
                ));
                ui.horizontal_wrapped(|ui| {
                    ui.hyperlink_to(t("Ativar API do Drive ↗", "Enable Drive API ↗"), "https://console.cloud.google.com/apis/library/drive.googleapis.com");
                    ui.hyperlink_to(t("Criar cliente OAuth ↗", "Create OAuth client ↗"), "https://console.cloud.google.com/auth/clients");
                });
                input(ui, "Client ID", &mut self.google_id_input, false, "…apps.googleusercontent.com");
                input(ui, "Client Secret", &mut self.google_secret_input, true, if !self.app_id.is_empty() && self.google_id_input.trim() == self.app_id {
                    t("Salvo neste PC", "Saved on this PC")
                } else { "" });
                #[cfg(windows)]
                if ui.button(t("Importar JSON do aplicativo…", "Import application JSON…")).clicked()
                    && let Some(file) = rfd::FileDialog::new().add_filter("OAuth JSON", &["json"]).pick_file() {
                    match crate::drive_login::import_client(&file)
                        .and_then(|client| self.remember_google_app(&client)) {
                        Ok(()) => *status = Some((t("Aplicativo importado. Clique em Entrar com Google no navegador.", "Application imported. Click Sign in with Google in browser.").into(), false)),
                        Err(error) => self.login_error = Some(error.to_string()),
                    }
                }
            });
    }

    fn account_fields(&mut self, ui: &mut Ui, status: &mut Option<(String, bool)>) {
        if std::mem::take(&mut self.resume_repos_on_show) && !self.saved.ready() {
            self.prepare_repo_search();
            ui.ctx().request_repaint();
        }
        let provider = self.draft.provider;
        ui.label(title(t("Conta", "Account"), 16.0));
        let has_app = !self.app_id.is_empty() || provider == Provider::Github;
        let login_label = match provider {
            Provider::Drive => t(
                "Entrar com Google no navegador ↗",
                "Sign in with Google in browser ↗",
            ),
            Provider::Github if self.github.is_some() => t("Trocar conta", "Switch account"),
            Provider::Github => t("Entrar com GitHub", "Sign in with GitHub"),
            Provider::Azure => t("Entrar com Microsoft", "Sign in with Microsoft"),
        };
        if provider == Provider::Github
            && let Some(account) = &self.github
        {
            ui.label(
                egui::RichText::new(format!(
                    "{} @{}",
                    t("GitHub conectado como", "Signed in to GitHub as"),
                    account.login
                ))
                .strong(),
            );
            self.github_controls(ui);
        } else if self.account.is_some() {
            ui.horizontal_wrapped(|ui| {
                ui.label(t(
                    "Conta autorizada · falta salvar o destino",
                    "Account authorized · save the destination",
                ));
                if ui.button(t("Descartar", "Discard")).clicked() {
                    self.account = None;
                }
            });
        } else if self.saved.ready() {
            muted(
                ui,
                t(
                    "Este PC tem uma credencial salva para este destino.",
                    "This PC has a saved credential for this destination.",
                ),
            );
        }
        if provider == Provider::Drive {
            self.google_setup(ui, status);
        }
        if self.signing_in {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                ui.label(t(
                    "Aguardando a autorização no navegador…",
                    "Waiting for browser authorization…",
                ));
            });
        }
        if let Some(error) = &self.login_error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        let sign_in = ui
            .horizontal_wrapped(|ui| {
                let clicked = ui
                    .add_enabled(
                        has_app
                            || (provider == Provider::Drive
                                && !self.google_id_input.trim().is_empty()
                                && !self.google_secret_input.trim().is_empty()),
                        egui::Button::new(login_label),
                    )
                    .on_disabled_hover_text(t(
                        "Configure o aplicativo de login para conectar sua conta.",
                        "Set up the sign-in application to connect your account.",
                    ))
                    .clicked();
                if provider == Provider::Github
                    && self.github.is_some()
                    && ui
                        .button(t("Esquecer conta neste PC…", "Forget account on this PC…"))
                        .clicked()
                {
                    self.disconnect_account = true;
                }
                clicked
            })
            .inner;
        if self.disconnect_account
            && let Some(account) = &self.github
        {
            ui.label(format!(
                "{} @{}?",
                t("Esquecer o login de", "Forget the sign-in for"),
                account.login
            ));
            let confirm = ui
                .horizontal(|ui| {
                    let confirm = ui.button(t("Esquecer conta", "Forget account")).clicked();
                    if ui.button(t("Cancelar", "Cancel")).clicked() {
                        self.disconnect_account = false;
                    }
                    confirm
                })
                .inner;
            if confirm {
                match cloud::disconnect_github_account(&self.path, account) {
                    Ok(()) => {
                        self.github = None;
                        self.github_linked = false;
                        self.use_github = false;
                        self.picker = None;
                        self.repo_rx = None;
                        self.disconnect_account = false;
                        self.login_error = None;
                    }
                    Err(error) => self.login_error = Some(format!("{error:#}")),
                }
            }
        }
        if sign_in {
            let google = if provider == Provider::Drive {
                match self.google_login_client() {
                    Ok(client) => Some(client),
                    Err(error) => {
                        self.login_error = Some(error.to_string());
                        ui.ctx().request_repaint();
                        return;
                    }
                }
            } else {
                None
            };
            self.signing_in = true;
            self.login_error = None;
            self.disconnect_account = false;
            self.picker = None;
            self.repo_rx = None;
            let path = self.path.clone();
            let saved = self.saved.clone();
            self.run(ui.ctx(), move || {
                let mut google_client = String::new();
                let secret = match provider {
                    Provider::Drive => {
                        let (id, key) = crate::drive_login::authorize(
                            google.ok_or_else(|| anyhow::anyhow!("Cliente OAuth indisponível."))?,
                        )?;
                        google_client = id;
                        serde_json::to_string(&key)?
                    }
                    Provider::Azure => crate::cloud_oauth::azure_login(
                        &cloud::login_app_id(&path, &saved)?,
                        &cloud::azure_tenant(&path)?,
                    )?,
                    Provider::Github => {
                        return sign_in_github(&path);
                    }
                };
                Ok(Completed::Browser(BrowserAccount {
                    secret,
                    google_client,
                }))
            });
        }
        if provider == Provider::Azure {
            let setup = |ui: &mut Ui| {
                muted(
                    ui,
                    t(
                        "Use um aplicativo público de desktop para contas organizacionais, com redirecionamento http://localhost e permissão delegada do Azure Storage.",
                        "Use a public desktop app for work accounts, with the http://localhost redirect and delegated Azure Storage permission.",
                    ),
                );
                ui.hyperlink_to(t("Registrar no Microsoft Entra ↗", "Register in Microsoft Entra ↗"), "https://portal.azure.com/#view/Microsoft_AAD_RegisteredApps/ApplicationsListBlade");
                input(
                    ui,
                    t("ID do aplicativo (cliente)", "Application (client) ID"),
                    &mut self.azure_input,
                    false,
                    "",
                );
                input(
                    ui,
                    t("ID do locatário (opcional)", "Tenant ID (optional)"),
                    &mut self.tenant_input,
                    false,
                    t(
                        "Para aplicativos de locatário único",
                        "For single-tenant applications",
                    ),
                );
                if ui
                    .button(t("Salvar ID do aplicativo", "Save application ID"))
                    .clicked()
                {
                    match cloud::save_azure_app(&self.path, &self.azure_input, &self.tenant_input) {
                        Ok(()) => {
                            self.app_id = self.azure_input.trim().to_owned();
                            *status = Some((
                                t(
                                    "Aplicativo configurado. Clique em Entrar com Microsoft.",
                                    "Application configured. Click Sign in with Microsoft.",
                                )
                                .into(),
                                false,
                            ));
                        }
                        Err(e) => *status = Some((format!("{e:#}"), true)),
                    }
                }
            };
            egui::CollapsingHeader::new(t(
                "Configuração do aplicativo de login",
                "Sign-in application setup",
            ))
            .id_salt(("oauth_setup", provider.label()))
            .default_open(!has_app)
            .show(ui, setup);
        } else if provider == Provider::Github && self.github.is_none() {
            muted(
                ui,
                t(
                    "O login no navegador usa o Git Credential Manager do Git para Windows.",
                    "Browser sign-in uses Git Credential Manager from Git for Windows.",
                ),
            );
        }
        let manual_label = match provider {
            Provider::Azure => t("Usar assinatura SAS", "Use a SAS token"),
            Provider::Github => t("Usar token pessoal", "Use a personal access token"),
            Provider::Drive => t("Usar token temporário", "Use a temporary access token"),
        };
        ui.collapsing(manual_label, |ui| {
            let label = match provider {
                Provider::Azure => t("Assinatura SAS do contêiner", "Container SAS token"),
                Provider::Github => t(
                    "Token com leitura e gravação em Contents",
                    "Token with read and write access to Contents",
                ),
                Provider::Drive => t("Token OAuth temporário", "Temporary OAuth token"),
            };
            if input(ui, label, &mut self.secret, true, "").changed() {
                self.account = None;
                self.picker = None;
                self.repo_rx = None;
            }
        });
        if self.showing_github() && self.can_list_backup_repos() {
            self.repository_picker(ui);
        }
    }

    fn destination_fields(&mut self, ui: &mut Ui) {
        match self.draft.provider {
            Provider::Azure => {
                input(
                    ui,
                    t("URL do arquivo no Azure Blob", "Azure blob URL"),
                    &mut self.draft.blob_url,
                    false,
                    "https://conta.blob.core.windows.net/backups/hub.sqlite3",
                );
                muted(
                    ui,
                    t(
                        "A conta ou assinatura SAS precisa poder ler, criar e gravar blobs no contêiner.",
                        "Your account or SAS token needs permission to read, create and write blobs in the container.",
                    ),
                );
            }
            Provider::Github => {
                ui.columns(2, |columns| {
                    if input(
                        &mut columns[0],
                        t("Proprietário", "Owner"),
                        &mut self.draft.owner,
                        false,
                        "",
                    )
                    .changed()
                    {
                        self.default_owner = None;
                        self.draft.github_public_repo = None;
                        self.backup_repo = None;
                    }
                    if input(
                        &mut columns[1],
                        t("Repositório de backup", "Backup repository"),
                        &mut self.draft.repo,
                        false,
                        "",
                    )
                    .changed()
                    {
                        self.draft.github_public_repo = None;
                        self.backup_repo = None;
                    }
                });
                ui.columns(2, |columns| {
                    input(
                        &mut columns[0],
                        "Branch",
                        &mut self.draft.branch,
                        false,
                        "main",
                    );
                    input(
                        &mut columns[1],
                        t("Arquivo no repositório", "Repository file"),
                        &mut self.draft.path,
                        false,
                        "backups/hub.sqlite3",
                    );
                });
                self.public_backup_permission(ui);
            }
            Provider::Drive => {
                input(
                    ui,
                    t("ID da pasta do Google Drive", "Google Drive folder ID"),
                    &mut self.draft.folder,
                    false,
                    "root",
                );
                muted(ui, t("Use root para Meu Drive.", "Use root for My Drive."));
            }
        }
    }

    fn is_public_repo(&self) -> bool {
        self.draft.allows_public_github()
            || self
                .backup_repo
                .as_ref()
                .is_some_and(|repo| !repo.private && same_repo(&self.draft, repo))
    }

    fn public_backup_permission(&mut self, ui: &mut Ui) {
        if self.draft.owner.trim().is_empty() || self.draft.repo.trim().is_empty() {
            return;
        }
        if !self.is_public_repo() {
            if self
                .backup_repo
                .as_ref()
                .is_some_and(|repo| repo.private && same_repo(&self.draft, repo))
            {
                muted(
                    ui,
                    t(
                        "Visibilidade do backup · Privado",
                        "Backup visibility · Private",
                    ),
                );
            } else {
                muted(
                    ui,
                    t(
                        "Ao salvar, o Hub consulta a visibilidade do repositório no GitHub.",
                        "Saving checks repository visibility on GitHub.",
                    ),
                );
            }
            return;
        }
        let target = format!("{}/{}", self.draft.owner, self.draft.repo);
        ui.strong(format!("{} · {}", repo_visibility(false), target));
        ui.label(t("Qualquer pessoa poderá baixar os backups SQLite e ler os dados sincronizados, incluindo fichas, quadros, históricos e instruções de agentes dos projetos.",
                   "Anyone will be able to download the SQLite backups and read synced data, including project details, boards, history and agent instructions."));
        if self.policy.automatic {
            ui.label(t("O backup automático está ligado. A próxima verificação poderá enviar os dados para este repositório após você salvar.",
                       "Automatic backup is on. The next check may upload data to this repository after you save."));
        }
        if self.draft.allows_public_github() {
            muted(
                ui,
                format!(
                    "{} {target}",
                    t(
                        "Envios públicos autorizados para",
                        "Public uploads authorized for"
                    )
                ),
            );
            if self.draft.github_public_repo != self.saved.config.github_public_repo
                && ui
                    .button(t("Cancelar autorização", "Cancel authorization"))
                    .clicked()
            {
                self.draft.github_public_repo = None;
            } else if self.saved.config.allows_public_github()
                && self.saved.config.github_public_repo == self.draft.github_public_repo
                && ui
                    .button(t("Revogar autorização pública", "Revoke public uploads"))
                    .clicked()
            {
                if let Err(error) = self.revoke_public_backup() {
                    self.login_error = Some(format!("{error:#}"));
                }
            }
        } else if ui
            .button(format!(
                "{} {target}",
                t("Autorizar backup público em", "Allow public backup to")
            ))
            .clicked()
        {
            self.draft.github_public_repo = Some(target);
        }
    }

    fn revoke_public_backup(&mut self) -> Result<()> {
        let mut private_only = self.saved.config.clone();
        private_only.github_public_repo = None;
        self.saved = cloud::save(&self.path, &self.saved, private_only, "")?;
        self.draft.github_public_repo = None;
        self.login_error = None;
        Ok(())
    }

    fn apply_saved_destination(&mut self, saved: Saved, policy: Policy) {
        self.saved = saved;
        self.policy = policy;
        self.picker = None;
        self.repo_rx = None;
        self.suggested_repo = None;
        self.account = None;
        self.draft = self.saved.config.clone();
        self.secret.clear();
        self.refresh_github_destination();
    }

    fn save_other_destination(&mut self, store: &Store) -> Result<()> {
        let mut config = self.draft.clone();
        anyhow::ensure!(
            config.provider != Provider::Github,
            "Confira a visibilidade do repositório GitHub."
        );
        let secret = if let Some(account) = &self.account {
            config.google_client = account.google_client.clone();
            account.secret.as_str()
        } else {
            if config.provider == Provider::Drive && !self.secret.trim().is_empty() {
                config.google_client.clear();
            }
            self.secret.as_str()
        };
        let (saved, policy) =
            persist_backup_destination(store, &self.saved, config, secret, self.policy.automatic)?;
        self.apply_saved_destination(saved, policy);
        Ok(())
    }

    fn request_save(
        &mut self,
        ctx: &egui::Context,
        store: &Store,
        status: &mut Option<(String, bool)>,
    ) {
        if !self.showing_github() {
            *status = Some(match self.save_other_destination(store) {
                Ok(()) => (saved_destination_message(), false),
                Err(e) => (format!("{e:#}"), true),
            });
            return;
        }
        if let Err(error) = self.draft.validate() {
            *status = Some((format!("{error:#}"), true));
            return;
        }
        let store = store.clone();
        let current = self.saved.clone();
        let config = self.draft.clone();
        let secret = self.github_secret().to_owned();
        let automatic = self.policy.automatic;
        self.run(ctx, move || {
            let repo = current.github_backup_repository(&config.owner, &config.repo, &secret)?;
            reviewed_backup_destination(&store, &current, config, &secret, automatic, repo)
        });
    }

    pub(super) fn showing_github(&self) -> bool {
        self.draft.provider == Provider::Github
    }

    pub(super) fn show_providers(&mut self, ui: &mut Ui, status: &mut Option<(String, bool)>) {
        ui.label(title(t("Destino na nuvem", "Cloud destination"), 20.0));
        ui.add_enabled_ui(!self.busy(), |ui| {
            ui.horizontal_wrapped(|ui| {
                for provider in Provider::ALL {
                    if ui
                        .selectable_label(self.draft.provider == provider, provider.label())
                        .clicked()
                        && self.draft.provider != provider
                        && let Err(error) = self.select(provider)
                    {
                        *status = Some((format!("{error:#}"), true));
                    }
                }
            });
        });
        ui.add_space(7.0);
    }

    pub(super) fn show(&mut self, ui: &mut Ui, store: &Store, status: &mut Option<(String, bool)>) {
        if self.rx.is_some() && !self.signing_in {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(t("Operação em andamento…", "Operation in progress…"));
            });
        }
        let busy = self.busy();
        ui.add_enabled_ui(!busy, |ui| {
            panel().show(ui,|ui| {
                ui.set_width(ui.available_width());
                ui.label(title(t("Destino do backup e da sincronização","Backup and sync destination"),20.0));
                self.account_fields(ui, status);
                ui.separator();
                ui.label(title(t("Local do backup", "Backup location"),16.0));
                self.destination_fields(ui);
                ui.add_space(7.0);
                ui.horizontal_wrapped(|ui|{
                    let awaiting_approval=self.showing_github() && self.is_public_repo() && !self.draft.allows_public_github();
                    let save=ui.add_enabled(!awaiting_approval,primary_button(t("Salvar e usar este destino","Save and use this destination")));
                    if std::mem::take(&mut self.reveal_destination) {save.scroll_to_me(Some(egui::Align::Center));}
                    if save.clicked() {
                        self.request_save(ui.ctx(),store,status);
                    }
                    if self.saved.ready() && ui.button(t("Desconectar destino…","Disconnect destination…")).clicked(){self.forget=true;}
                });
                if self.forget {
                    ui.label(t("Remover a credencial deste PC e manter os arquivos na nuvem?","Remove the credential from this PC and keep cloud files?"));
                    ui.horizontal(|ui|{
                        if ui.button(t("Remover conexão","Remove connection")).clicked() {
                            let result=(||->Result<()> {
                                if self.policy.provider==self.draft.provider && self.policy.automatic {cloud::set_policy(store,self.policy.provider,false)?;}
                                cloud::forget(&self.path,&self.saved)?;
                                self.policy=cloud::policy(&self.path)?;
                                self.select(self.draft.provider)
                            })();
                            if let Err(e)=result {*status=Some((format!("{e:#}"),true));}
                        }
                        if ui.button(t("Cancelar","Cancel")).clicked(){self.forget=false;}
                    });
                }
            });
            ui.add_space(10.0);
            panel().show(ui,|ui| {
                ui.set_width(ui.available_width());
                ui.label(title(t("Todos os projetos","All projects"),20.0));
                #[cfg(windows)]
                if ui.button(t("Restaurar arquivo SQLite deste PC…","Restore SQLite file from this PC…")).clicked(){self.local_restore(None);}
                let target=match self.target(){Ok(v)=>v, Err(e)=>{*status=Some((format!("{e:#}"),true));return}};
                if !target.ready(){muted(ui,t("Salve um destino para habilitar o backup geral e a sincronização.","Save a destination to enable full backup and sync."));return}
                muted(ui,format!("{} · {}",t("Destino de backup em uso","Current backup destination"),backup_location(&target.config)));
                ui.horizontal_wrapped(|ui|{
                    if ui.add(primary_button(t("Fazer backup agora","Back up now"))).clicked(){self.transfer(ui.ctx(),store,target.clone(),None,false);}
                    if ui.button(t("Restaurar backup…","Restore backup…")).clicked(){self.transfer(ui.ctx(),store,target.clone(),None,true);}
                    if ui.button(t("Sincronizar PCs","Sync PCs")).clicked(){self.sync(ui.ctx(),store,target.clone());}
                });
                let mut automatic=self.policy.automatic;
                if ui.checkbox(&mut automatic,t("Verificar alterações e enviar backup a cada 2 horas","Check for changes and back up every 2 hours")).changed() {
                    match cloud::set_policy(store,target.config.provider,automatic).and_then(|_|cloud::policy(&self.path)){
                        Ok(policy)=>self.policy=policy,Err(e)=>*status=Some((format!("{e:#}"),true)),
                    }
                }
                if let Some(time)=target.last_backup.as_deref(){muted(ui,format!("{} · {}",t("Último envio","Last upload"),local_date(time)));}
                if self.policy.last_check>0 {
                    let time=chrono::DateTime::from_timestamp(self.policy.last_check,0).map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default();
                    muted(ui,format!("{} · {} · {}",t("Última verificação","Last check"),time,super::i18n::tr(&self.policy.outcome)));
                }
                muted(ui,t("No outro PC, configure o mesmo destino e use Sincronizar PCs para trocar as alterações dos projetos.","On the other PC, configure the same destination and use Sync PCs to exchange project changes."));
            });
        });
    }
}

fn persist_backup_destination(
    store: &Store,
    current: &Saved,
    config: Config,
    secret: &str,
    automatic: bool,
) -> Result<(Saved, Policy)> {
    let path = cloud::catalogue_path(store);
    let automatic = automatic && cloud::policy(&path)?.automatic;
    let saved = cloud::save(&path, current, config, secret)?;
    cloud::set_policy(store, saved.config.provider, automatic)?;
    Ok((saved, cloud::policy(&path)?))
}

fn reviewed_backup_destination(
    store: &Store,
    current: &Saved,
    mut config: Config,
    secret: &str,
    automatic: bool,
    repo: cloud_remote::GithubRepo,
) -> Result<Completed> {
    anyhow::ensure!(
        same_repo(&config, &repo),
        "O nome do repositório mudou. Escolha o destino novamente."
    );
    if !repo.private && !config.allows_public_github() {
        return Ok(Completed::PublicBackupReview(repo));
    }
    if repo.private {
        config.github_public_repo = None;
    }
    let (saved, policy) = persist_backup_destination(store, current, config, secret, automatic)?;
    Ok(Completed::BackupSaved(saved, policy, repo))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signing_in_from_project_git_leaves_the_backup_form_and_its_query_untouched() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open_profile(dir.path())?;
        let mut view = CloudView::load(&store)?;
        let draft = view.draft.clone();
        let account = GithubAccount {
            login: "git-example".into(),
            marker: format!("hub-github-gcm-v1:{}", uuid::Uuid::new_v4()),
        };
        let completed = remember_login(&view.path, account.clone())?;
        view.project_sign_in = true;
        complete(&mut view, Ok(completed));
        assert!(view.project_github_connection().account == Some(&account));
        assert!(view.draft == draft);
        assert!(view.picker.is_none() && view.repo_rx.is_none());
        assert!(!view.project_sign_in && !view.saved.ready());
        Ok(())
    }

    fn frame(
        view: &mut CloudView,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> Vec<(String, egui::Pos2)> {
        frame_ui(ctx, events, |ui| view.account_fields(ui, &mut None))
    }

    fn frame_ui(
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        body: impl FnMut(&mut Ui),
    ) -> Vec<(String, egui::Pos2)> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(850.0, 900.0),
            )),
            events,
            ..Default::default()
        };
        let output = ctx.run_ui(input, body);
        output
            .shapes
            .into_iter()
            .filter_map(|shape| match shape.shape {
                egui::Shape::Text(text) => Some((
                    text.galley.text().to_owned(),
                    text.pos + text.galley.size() / 2.0,
                )),
                _ => None,
            })
            .collect()
    }

    fn test_context() -> egui::Context {
        let ctx = egui::Context::default();
        let mut fonts = egui::FontDefinitions::default();
        let defaults = fonts.families[&egui::FontFamily::Proportional].clone();
        fonts.families.insert(
            egui::FontFamily::Name(super::super::TITLE_FAMILY.into()),
            defaults,
        );
        ctx.set_fonts(fonts);
        super::super::i18n::set_english(false);
        ctx
    }

    fn complete(view: &mut CloudView, result: Result<Completed, String>) -> (String, bool) {
        let (tx, rx) = mpsc::channel();
        view.rx = Some(rx);
        tx.send(result).ok().unwrap();
        let mut status = None;
        assert!(!view.poll_operation(&mut status));
        assert!(!view.busy());
        status.unwrap_or_default()
    }

    fn reply(view: &mut CloudView, result: Result<cloud_remote::GithubRepos, String>) {
        let picker = view.picker.as_mut().unwrap();
        picker.loading = picker.request.take().or(picker.next_page).or(Some(1));
        let (tx, rx) = mpsc::channel();
        view.repo_rx = Some(rx);
        tx.send(result).unwrap();
        view.poll_repositories();
        assert!(!view.busy());
    }

    fn repos(names: &[&str], next_page: Option<u32>) -> Result<cloud_remote::GithubRepos, String> {
        Ok(cloud_remote::GithubRepos {
            items: names
                .iter()
                .map(|name| cloud_remote::GithubRepo {
                    owner: "org-exemplo".into(),
                    name: (*name).into(),
                    branch: "trunk".into(),
                    private: true,
                })
                .collect(),
            next_page,
        })
    }

    #[cfg(windows)]
    #[test]
    fn drive_manual_registration_reuses_the_browser_flow_and_preserves_the_saved_account()
    -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open_profile(dir.path())?;
        let mut view = CloudView::load(&store)?;
        view.select(Provider::Drive)?;
        let ctx = test_context();
        let labels = frame(&mut view, &ctx, vec![]);
        for label in [
            "Client ID",
            "Client Secret",
            "Importar JSON do aplicativo…",
            "Entrar com Google no navegador ↗",
        ] {
            assert!(labels.iter().any(|(s, _)| s == label), "{labels:?}");
        }

        let mut old = view.saved.config.clone();
        old.google_client = "existing.apps.googleusercontent.com".to_owned();
        let prior = r#"{"client_secret":"fixture-original","refresh_token":"fixture-session"}"#;
        cloud::save(&view.path, &view.saved, old, prior)?;
        view.select(Provider::Drive)?;
        let previous_client = view.google_login_client()?;
        assert_eq!(previous_client.client_secret, "fixture-original");

        view.google_id_input = "synthetic-api-key".into();
        view.google_secret_input = "fixture-replacement".into();
        assert!(view.google_login_client().is_err());
        assert_eq!(
            cloud::app_id(&view.path, Provider::Drive)?.as_deref(),
            Some(previous_client.client_id.as_str())
        );
        view.google_id_input = " new-app.apps.googleusercontent.com ".into();
        let entered = view.google_login_client()?;
        assert_eq!(entered.client_id, "new-app.apps.googleusercontent.com");
        assert_eq!(entered.client_secret, "fixture-replacement");
        assert!(view.google_secret_input.is_empty());
        assert_eq!(view.google_id_input, entered.client_id);
        assert!(view.saved.ready());

        view.select(Provider::Github)?;
        view.select(Provider::Drive)?;
        let reloaded = view.google_login_client()?;
        assert_eq!(reloaded.client_id, entered.client_id);
        assert_eq!(reloaded.client_secret, entered.client_secret);
        assert_eq!(view.saved.config.google_client, previous_client.client_id);
        assert!(
            matches!(view.saved.remote()?, cloud_remote::Remote::DriveOAuth {
            client_secret, refresh_token, ..
        } if client_secret == "fixture-original" && refresh_token == "fixture-session")
        );
        Ok(())
    }

    #[test]
    fn public_backup_requires_named_consent_even_with_one_repository_and_a_personal_token()
    -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open_profile(dir.path())?;
        let mut view = CloudView::load(&store)?;
        view.select(Provider::Github)?;
        view.secret = "synthetic-pat-for-this-test".into();
        view.prepare_repo_search();
        let public = cloud_remote::GithubRepo {
            owner: "test-org".into(),
            name: "hub-public".into(),
            branch: "trunk".into(),
            private: false,
        };
        reply(
            &mut view,
            Ok(cloud_remote::GithubRepos {
                items: vec![public.clone()],
                next_page: None,
            }),
        );
        assert!(view.draft.repo.is_empty() && !view.draft.allows_public_github());
        let ctx = test_context();
        let rows = frame(&mut view, &ctx, vec![]);
        assert!(
            rows.iter().any(|(s, _)| s == "Públicos") && rows.iter().any(|(s, _)| s == "Privados")
        );
        let pos = rows
            .iter()
            .find(|(s, _)| s == "test-org/hub-public · Público")
            .unwrap()
            .1;
        let click = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(
            &mut view,
            &ctx,
            vec![egui::Event::PointerMoved(pos), click(pos, true)],
        );
        frame(&mut view, &ctx, vec![click(pos, false)]);
        assert!(same_repo(&view.draft, &public) && !view.draft.allows_public_github());
        assert_eq!(view.github_secret(), "synthetic-pat-for-this-test");
        // A typed target is checked again on save before any local configuration is changed.
        view.backup_repo = None;
        let review = reviewed_backup_destination(
            &store,
            &view.saved,
            view.draft.clone(),
            view.github_secret(),
            false,
            public.clone(),
        )?;
        assert!(matches!(review, Completed::PublicBackupReview(_)));
        complete(&mut view, Ok(review));
        assert!(!cloud::load(&view.path, Provider::Github)?.ready());

        let render = |view: &mut CloudView, events| {
            frame_ui(&ctx, events, |ui| view.public_backup_permission(ui))
        };
        render(&mut view, vec![]);
        let rows = render(&mut view, vec![]);
        assert!(
            rows.iter()
                .any(|(s, _)| s.contains("Qualquer pessoa") && s.contains("SQLite"))
        );
        let pos = rows
            .iter()
            .find(|(s, _)| s == "Autorizar backup público em test-org/hub-public")
            .unwrap()
            .1;
        render(
            &mut view,
            vec![egui::Event::PointerMoved(pos), click(pos, true)],
        );
        render(&mut view, vec![click(pos, false)]);
        assert!(view.draft.allows_public_github());
        let saved = reviewed_backup_destination(
            &store,
            &view.saved,
            view.draft.clone(),
            view.github_secret(),
            false,
            public.clone(),
        )?;
        complete(&mut view, Ok(saved));
        assert!(view.saved.config.allows_public_github() && !view.policy.automatic);

        // Changing the selected public repository cannot reuse the previous consent.
        let second = cloud_remote::GithubRepo {
            name: "outro".into(),
            ..public
        };
        view.prepare_repo_search();
        reply(
            &mut view,
            Ok(cloud_remote::GithubRepos {
                items: vec![second.clone()],
                next_page: None,
            }),
        );
        frame(&mut view, &ctx, vec![]);
        let rows = frame(&mut view, &ctx, vec![]);
        let pos = rows
            .iter()
            .find(|(s, _)| s == "test-org/outro · Público")
            .unwrap()
            .1;
        frame(
            &mut view,
            &ctx,
            vec![egui::Event::PointerMoved(pos), click(pos, true)],
        );
        frame(&mut view, &ctx, vec![click(pos, false)]);
        assert!(same_repo(&view.draft, &second) && !view.draft.allows_public_github());
        assert_eq!(
            cloud::load(&view.path, Provider::Github)?.config.repo,
            "hub-public"
        );
        let previously_approved = view.saved.clone();
        view.select(Provider::Github)?;
        render(&mut view, vec![]);
        let rows = render(&mut view, vec![]);
        let pos = rows
            .iter()
            .find(|(text, _)| text == "Revogar autorização pública")
            .unwrap()
            .1;
        render(
            &mut view,
            vec![egui::Event::PointerMoved(pos), click(pos, true)],
        );
        render(&mut view, vec![click(pos, false)]);
        assert!(view.saved.ready() && !view.saved.config.allows_public_github());
        assert!(
            !cloud::load(&view.path, Provider::Github)?
                .config
                .allows_public_github()
        );
        assert!(previously_approved.remote().is_err());
        assert!(!cloud::policy(&view.path)?.automatic);
        cloud::forget(&view.path, &view.saved)?;
        Ok(())
    }

    #[test]
    fn github_callback_persists_identity_without_activating_backup_and_guides_repository_selection()
    -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open_profile(dir.path())?;
        let mut view = CloudView::load(&store)?;
        view.select(Provider::Github)?;
        view.draft.owner = "organizacao-existente".into();
        view.signing_in = true;
        let fake = GithubAccount {
            login: "teste-local".into(),
            marker: format!("hub-github-gcm-v1:{}", uuid::Uuid::new_v4()),
        };
        let completed = remember_login(&view.path, fake.clone())?;
        assert!(cloud::github_account(&view.path)?.as_ref() == Some(&fake));
        assert!(!complete(&mut view, Ok(completed)).1);
        assert_eq!(view.draft.owner, "organizacao-existente");
        reply(&mut view, repos(&["quadros"], None));
        assert_eq!(view.draft.owner, "organizacao-existente");
        assert!(view.draft.repo.is_empty());
        assert_eq!(cloud::policy(&view.path)?.provider, Provider::Azure);
        assert!(!view.saved.ready());
        view.select(Provider::Drive)?;
        view.select(Provider::Github)?;
        let mut view = CloudView::load(&store)?;
        assert_eq!(view.draft.provider, Provider::Github);
        assert_eq!(view.draft.owner, "teste-local");
        assert!(view.picker.is_none());
        let ctx = test_context();
        let labels = frame(&mut view, &ctx, vec![]);
        for label in [
            "GitHub conectado como @teste-local",
            "Buscando repositórios de backup…",
            "Trocar conta",
        ] {
            assert!(labels.iter().any(|(s, _)| s == label), "{labels:?}");
        }
        assert!(view.rx.is_none());
        reply(&mut view, repos(&["quadros"], Some(2)));
        assert_eq!(view.picker.as_ref().unwrap().request, Some(2));
        assert!(view.draft.repo.is_empty());
        reply(&mut view, repos(&["outro"], Some(3)));
        assert!(view.picker.as_ref().unwrap().request.is_none());
        assert!(view.draft.repo.is_empty());
        view.use_github = false;
        view.secret = "rascunho-manual-de-teste".into();
        let labels = frame(&mut view, &ctx, vec![]);
        let pos = labels
            .iter()
            .find(|(s, _)| s == "org-exemplo/quadros · Privado")
            .unwrap()
            .1;
        let click = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(
            &mut view,
            &ctx,
            vec![egui::Event::PointerMoved(pos), click(true)],
        );
        frame(&mut view, &ctx, vec![click(false)]);
        assert_eq!(
            (
                &view.draft.owner[..],
                &view.draft.repo[..],
                &view.draft.branch[..]
            ),
            ("org-exemplo", "quadros", "trunk")
        );
        assert!(view.use_github && view.secret.is_empty() && view.picker.is_none());
        assert!(!view.saved.ready());
        let labels = frame(&mut view, &ctx, vec![]);
        assert!(
            labels
                .iter()
                .any(|(s, _)| s.contains("clique em “Salvar e usar este destino”"))
        );
        let completed = reviewed_backup_destination(
            &store,
            &view.saved,
            view.draft.clone(),
            view.github_secret(),
            false,
            view.backup_repo.clone().unwrap(),
        )?;
        complete(&mut view, Ok(completed));
        assert!(view.saved.uses_github_account(&fake)?);
        assert_eq!(view.policy.provider, Provider::Github);
        assert!(!view.policy.automatic);
        let labels = frame(&mut view, &ctx, vec![]);
        assert!(labels.iter().any(|(s, _)| s.contains("Fazer backup agora")));
        let saved = view.draft.clone();
        let alternate = GithubAccount {
            login: "outra-conta".into(),
            marker: format!("hub-github-gcm-v1:{}", uuid::Uuid::new_v4()),
        };
        let new_login = remember_login(&view.path, alternate)?;
        complete(&mut view, Ok(new_login));
        reply(&mut view, repos(&["backup-da-outra-conta"], None));
        assert!(view.draft == saved && view.saved.config == saved);
        assert!(cloud::load(&view.path, Provider::Github)?.uses_github_account(&fake)?);
        Ok(())
    }

    #[test]
    fn github_unique_repository_is_filled_after_last_page_and_respects_edits_and_account_switches()
    -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open_profile(dir.path())?;
        let mut view = CloudView::load(&store)?;
        view.select(Provider::Github)?;
        let account = |login: &str| GithubAccount {
            login: login.into(),
            marker: format!("hub-github-gcm-v1:{}", uuid::Uuid::new_v4()),
        };
        complete(&mut view, Ok(Completed::Github(account("teste-a"))));
        assert_eq!(view.draft.owner, "teste-a");
        complete(&mut view, Ok(Completed::Github(account("teste-b"))));
        assert_eq!(view.draft.owner, "teste-b");
        reply(&mut view, repos(&["quadros"], Some(2)));
        assert!(view.draft.repo.is_empty());
        reply(&mut view, repos(&[], None));
        assert_eq!(
            (
                &view.draft.owner[..],
                &view.draft.repo[..],
                &view.draft.branch[..]
            ),
            ("org-exemplo", "quadros", "trunk")
        );
        assert!(!view.saved.ready());
        complete(&mut view, Ok(Completed::Github(account("teste-c"))));
        assert_eq!(view.draft.owner, "teste-c");
        assert!(view.draft.repo.is_empty());
        view.draft.repo = "editado-durante-a-consulta".into();
        reply(&mut view, repos(&["unico"], None));
        assert_eq!(view.draft.repo, "editado-durante-a-consulta");
        assert_eq!(view.draft.owner, "teste-c");
        Ok(())
    }

    #[test]
    fn github_callback_and_first_repository_page_errors_offer_local_feedback() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open_profile(dir.path())?;
        let mut view = CloudView::load(&store)?;
        view.select(Provider::Github)?;
        view.signing_in = true;
        let ctx = test_context();
        assert!(
            frame(&mut view, &ctx, vec![])
                .iter()
                .any(|(s, _)| s.contains("Aguardando a autorização"))
        );
        let failure = "O GitHub recusou a autorização.";
        assert!(complete(&mut view, Err(failure.into())).1);
        assert!(
            frame(&mut view, &ctx, vec![])
                .iter()
                .any(|(s, _)| s == failure)
        );
        assert!(cloud::github_account(&view.path)?.is_none());
        let remembered = GithubAccount {
            login: "teste-local".into(),
            marker: format!("hub-github-gcm-v1:{}", uuid::Uuid::new_v4()),
        };
        complete(&mut view, Ok(Completed::Github(remembered.clone())));
        reply(&mut view, Err("Falha ao consultar a página.".into()));
        let labels = frame(&mut view, &ctx, vec![]);
        assert!(view.github.as_ref() == Some(&remembered));
        assert!(labels.iter().any(|(s, _)| s == "Tentar novamente"));
        assert_eq!(view.picker.as_ref().unwrap().next_page, Some(1));
        reply(&mut view, repos(&[], None));
        let labels = frame(&mut view, &ctx, vec![]);
        assert!(
            labels
                .iter()
                .any(|(s, _)| s == "Criar repositório no GitHub")
        );
        assert!(labels.iter().any(|(s, _)| s == "Atualizar lista"));
        Ok(())
    }
}

fn local_date(value: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(value)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| value.into())
}

fn input(
    ui: &mut Ui,
    label: &str,
    value: &mut String,
    password: bool,
    hint: &str,
) -> egui::Response {
    let caption = ui.label(label);
    ui.add(
        egui::TextEdit::singleline(value)
            .password(password)
            .hint_text(hint)
            .desired_width(ui.available_width().min(640.0)),
    )
    .labelled_by(caption.id)
}

pub(super) fn quick_backup(
    app: &mut HubApp,
    ctx: &egui::Context,
    id: Option<String>,
    restore: bool,
) {
    match app.cloud.target() {
        Ok(target) if target.ready() => {
            app.cloud
                .transfer(ctx, &app.settings_store, target, id, restore)
        }
        Ok(_) => {
            app.show_section(Section::Settings);
            app.preferences.tab = super::preferences::Tab::Cloud;
            app.preferences.cloud_code = false;
            app.status = Some((
                t(
                    "Escolha onde salvar os backups.",
                    "Choose where to save backups.",
                )
                .into(),
                false,
            ));
        }
        Err(e) => app.status = Some((format!("{e:#}"), true)),
    }
}

pub(super) fn project(app: &mut HubApp, ui: &mut Ui, project: &crate::store::Project) {
    super::heading(ui, t("Backup do projeto", "Project backup"), &project.name);
    panel().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(title(
            t(
                "Ficha, quadro e histórico",
                "Project details, board and history",
            ),
            20.0,
        ));
        muted(
            ui,
            t(
                "Esta cópia contém somente o projeto selecionado, com tarefas e checklists.",
                "This backup contains this project, including its tasks and checklists.",
            ),
        );
        if let Ok(target) = app.cloud.target()
            && target.ready()
        {
            ui.label(format!(
                "{} · {}",
                t("Destino", "Destination"),
                backup_location(&target.config)
            ));
        }
        ui.add_enabled_ui(!app.cloud.busy(), |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add(primary_button(t(
                        "Fazer backup deste projeto",
                        "Back up this project",
                    )))
                    .clicked()
                {
                    quick_backup(app, ui.ctx(), Some(project.id.clone()), false);
                }
                if ui
                    .button(t("Restaurar este projeto…", "Restore this project…"))
                    .clicked()
                {
                    quick_backup(app, ui.ctx(), Some(project.id.clone()), true);
                }
                if ui
                    .button(t("Configurar destino", "Configure destination"))
                    .clicked()
                {
                    app.show_section(Section::Settings);
                    app.preferences.tab = super::preferences::Tab::Cloud;
                    app.preferences.cloud_code = false;
                }
            });
            #[cfg(windows)]
            ui.horizontal_wrapped(|ui| {
                if ui
                    .button(t("Salvar cópia neste PC…", "Save a copy on this PC…"))
                    .clicked()
                    && let Some(file) = rfd::FileDialog::new()
                        .add_filter("SQLite", &["sqlite3"])
                        .set_file_name("projeto.sqlite3")
                        .save_file()
                {
                    let store = app.settings_store.clone();
                    let id = project.id.clone();
                    app.cloud.run(ui.ctx(), move || {
                        store.backup_project(&id, &file)?;
                        Ok(Completed::LocalBackup(file))
                    });
                }
                if ui
                    .button(t("Restaurar arquivo local…", "Restore local file…"))
                    .clicked()
                {
                    app.cloud.local_restore(Some(project.id.clone()));
                }
            });
        });
        if app.cloud.rx.is_some() {
            ui.spinner();
        }
    });
    if ui
        .link(t(
            "Publicar o código deste projeto no GitHub…",
            "Publish this project's code to GitHub…",
        ))
        .clicked()
    {
        app.show_section(Section::Git);
    }
}

pub(super) fn dialogs(app: &mut HubApp, ctx: &egui::Context) {
    if app.cloud.restore.is_some() {
        let mut confirm = false;
        let mut cancel = false;
        let modal=egui::Modal::new(egui::Id::new("confirm-cloud-restore")).show(ctx,|ui|{
            ui.set_max_width(490.0);
            ui.heading(t("Restaurar backup?","Restore backup?"));
            let id=app.cloud.restore.as_ref().and_then(|r|r.1.as_deref());
            let scope=id.and_then(|id|app.projects.iter().find(|p|p.id==id)).map(|p|p.name.as_str()).unwrap_or(t("Todos os projetos","All projects"));
            ui.label(scope);
            muted(ui,t("O backup substituirá os dados selecionados. O Hub guardará uma cópia do estado atual neste PC antes de restaurar.","The backup will replace the selected data. The Hub will save a recovery copy on this PC first."));
            ui.horizontal(|ui|{cancel=ui.button(t("Cancelar","Cancel")).clicked();confirm=ui.add(primary_button(t("Restaurar","Restore"))).clicked();});
        });
        if confirm && let Some((dir, id)) = app.cloud.restore.take() {
            let store = app.settings_store.clone();
            app.cloud.run(ctx, move || {
                let _lock = cloud::open_transfer_lock(&store)?;
                let file = dir.path();
                let saved = if let Some(id) = id {
                    store.restore_project_backup(&id, &file)?
                } else {
                    store.restore_backup(&file)?
                };
                Ok(Completed::Restored(saved))
            });
        } else if cancel || modal.should_close() {
            app.cloud.restore = None;
        }
    }
    if let Some(conflicts) = &mut app.cloud.conflicts {
        let mut apply = false;
        let mut cancel = false;
        let modal=egui::Modal::new(egui::Id::new("sync-conflicts")).show(ctx,|ui|{
            ui.set_width(610.0_f32.min(ctx.content_rect().width()-80.0));
            ui.heading(t("Resolver conflitos","Resolve conflicts"));
            muted(ui,t("As mudanças independentes já foram combinadas. Escolha a versão de cada campo em conflito.","Independent changes have been merged. Choose the version to keep for each conflicting field."));
            egui::ScrollArea::vertical().max_height(ctx.content_rect().height()*0.55).show(ui,|ui|{
                for (index,(conflict,choice)) in conflicts.plan.conflicts.iter().zip(&mut conflicts.choices).enumerate() {
                    ui.push_id(index,|ui|{
                        ui.separator();
                        ui.label(title(&conflict.path,14.0));
                        ui.columns(2,|cols|{
                            for (col,(local,value)) in cols.iter_mut().zip([(true,&conflict.local),(false,&conflict.remote)]) {
                                col.radio_value(choice,Some(local),if local {t("Deste PC","This PC")} else {t("Da nuvem","Cloud")});
                                let text=value.as_ref().map(|v|v.as_str().map(str::to_owned).unwrap_or_else(||v.to_string())).unwrap_or_else(|| t("Removido","Deleted").into());
                                col.add(egui::Label::new(super::shorten(&text,320)).wrap()).on_hover_text(text);
                            }
                        });
                    });
                }
            });
            ui.horizontal(|ui|{
                cancel=ui.button(t("Cancelar","Cancel")).clicked();
                apply=ui.add_enabled(conflicts.choices.iter().all(Option::is_some),primary_button(t("Aplicar e sincronizar","Apply and sync"))).clicked();
            });
        });
        if apply {
            let conflict = app.cloud.conflicts.take().unwrap();
            let store = app.settings_store.clone();
            app.cloud.run(ctx, move || {
                let _lock = cloud::open_transfer_lock(&store)?;
                let choices: Vec<_> = conflict.choices.into_iter().map(Option::unwrap).collect();
                cloud_sync::apply(&store, &conflict.target, conflict.plan, &choices)?;
                Ok(Completed::Synced)
            });
        } else if cancel || modal.should_close() {
            app.cloud.conflicts = None;
        }
    }
}
