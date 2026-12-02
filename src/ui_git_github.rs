use super::{GithubConnection, git, muted, panel, primary_button, t, title};
use crate::{
    cloud::{
        self, GithubAccount,
        project_code::{self, Target},
    },
    cloud_remote::{self, GithubRepo, GithubRepos, GithubVisibility},
};
use anyhow::{Result, ensure};
use eframe::egui::{self, Ui};
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
};

#[derive(Clone)]
enum Query {
    Page(u32, GithubVisibility),
    Remembered(String, String, String),
}

enum Reply {
    Repos(GithubRepos),
    Target(GithubRepo, String),
}

#[derive(Default)]
struct List {
    items: Vec<GithubRepo>,
    next: Option<u32>,
    text: String,
    private: Option<bool>,
}

impl List {
    fn extend(&mut self, page: GithubRepos) {
        self.next = page.next_page;
        for repo in page.items {
            if !self
                .items
                .iter()
                .any(|r| r.owner == repo.owner && r.name == repo.name)
            {
                self.items.push(repo);
            }
        }
    }

    fn matches(&self, repo: &GithubRepo, text: &str) -> bool {
        self.private.is_none_or(|private| private == repo.private)
            && (text.is_empty()
                || format!("{}/{}", repo.owner, repo.name)
                    .to_ascii_lowercase()
                    .contains(text))
    }
}

#[derive(Default)]
pub(super) struct Publication {
    identity: Option<GithubAccount>,
    list: Option<List>,
    selected: Option<GithubRepo>,
    branch: String,
    pending: Option<(Query, mpsc::Receiver<Result<Reply, String>>)>,
    failure: Option<(Query, String)>,
    review: Option<Transfer>,
    scope: Option<(PathBuf, String)>,
    saved: Option<Target>,
    binding_error: Option<String>,
    legacy_checked: bool,
}

#[derive(Clone, Copy)]
pub(super) struct ProjectContext<'a> {
    pub catalogue: &'a Path,
    pub id: &'a str,
    pub clone: Option<&'a git::Status>,
}

enum Direction {
    Push,
    Integrate { allow_unrelated: bool },
}

pub(super) struct Transfer {
    repo: git::Status,
    target: GithubRepo,
    branch: String,
    account: GithubAccount,
    direction: Direction,
}

impl Transfer {
    pub(super) fn execute(self, catalogue: &Path) -> Result<String> {
        ensure!(
            cloud::github_account(catalogue)?.as_ref() == Some(&self.account),
            "A conta GitHub mudou. Confira a conta e revise a operação novamente."
        );
        let current = cloud_remote::github_project_repository(
            &self.account,
            &self.target.owner,
            &self.target.name,
        )?;
        verify_destination(&self.target, &current)?;
        match self.direction {
            Direction::Push => git::publish_github(
                &self.repo,
                &current.owner,
                &current.name,
                &self.branch,
                &self.account,
            ),
            Direction::Integrate { allow_unrelated } => git::integrate_github(
                &self.repo,
                &current.owner,
                &current.name,
                &self.branch,
                &self.account,
                allow_unrelated,
            ),
        }
    }
}

fn verify_destination(reviewed: &GithubRepo, current: &GithubRepo) -> Result<()> {
    ensure!(
        reviewed.private == current.private
            && reviewed.owner.eq_ignore_ascii_case(&current.owner)
            && reviewed.name.eq_ignore_ascii_case(&current.name),
        "O nome ou a visibilidade do repositório mudou. Escolha o destino novamente e revise a operação."
    );
    Ok(())
}

fn visibility_label(private: bool) -> &'static str {
    if private {
        t("Privado", "Private")
    } else {
        t("Público", "Public")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str, private: bool) -> GithubRepo {
        GithubRepo {
            owner: "exemplo".into(),
            name: name.into(),
            branch: "default".into(),
            private,
        }
    }

    fn context() -> egui::Context {
        let ctx = egui::Context::default();
        let mut fonts = egui::FontDefinitions::default();
        let fonts_list = fonts.families[&egui::FontFamily::Proportional].clone();
        fonts.families.insert(
            egui::FontFamily::Name(crate::ui::TITLE_FAMILY.into()),
            fonts_list,
        );
        ctx.set_fonts(fonts);
        ctx
    }

    fn frame(
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        show: impl FnMut(&mut Ui),
    ) -> Vec<(String, egui::Pos2)> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(740.0, 750.0),
            )),
            events,
            ..Default::default()
        };
        ctx.run_ui(input, show)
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

    #[test]
    fn selecting_a_file_by_name_opens_review_and_commits_only_that_file() -> Result<()> {
        use crate::ui::git_ui::{GitView, show};
        use egui::accesskit::{Node, Role, Toggled, TreeUpdate};
        use std::{
            fs,
            time::{Duration, Instant},
        };

        fn control<'a>(tree: &'a TreeUpdate, role: Role, label: &str) -> Option<&'a Node> {
            tree.nodes.iter().map(|(_, node)| node).find(|node| {
                node.role() == role
                    && (node.label() == Some(label)
                        || node.labelled_by().iter().any(|id| {
                            tree.nodes.iter().any(|(key, reference)| {
                                key == id && reference.value() == Some(label)
                            })
                        }))
            })
        }

        fn assert_checked(tree: &TreeUpdate, file: &str, checked: bool) {
            let checkbox = control(tree, Role::CheckBox, file).expect(file);
            let expected = if checked {
                Toggled::True
            } else {
                Toggled::False
            };
            assert_eq!(checkbox.toggled(), Some(expected), "{file}");
        }

        fn button_enabled(tree: &TreeUpdate, name: &str) -> bool {
            !control(tree, Role::Button, name).expect(name).is_disabled()
        }

        let root = tempfile::tempdir()?;
        let code = root.path().join("code");
        fs::create_dir(&code)?;
        git::initialize_repository(&code, "main")?;
        let git_cmd = |args: &[&str]| -> Result<String> {
            let output = std::process::Command::new("git")
                .current_dir(&code)
                .args(args)
                .output()?;
            anyhow::ensure!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            Ok(String::from_utf8(output.stdout)?.trim_end().to_owned())
        };
        git_cmd(&["config", "--local", "commit.gpgSign", "false"])?;
        git::set_identity(&code, "Hub Test", "hub@example.invalid")?;
        fs::write(code.join("selected.txt"), "for this commit")?;
        fs::write(code.join("later.txt"), "for later")?;
        let store = crate::store::Store::open_profile(&root.path().join("profile"))?;
        store.create_project("test", "Example")?;
        store.set_project_folder("test", Some(&code))?;
        let project = store.project("test")?;
        crate::git_trust::authorize(&store, &project.id, &code)?;

        let ctx = context();
        ctx.enable_accesskit();
        let mut view = GitView::default();
        let frame = |events, view: &mut GitView| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 1000.0),
                )),
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                show(view, ui, &project, &store, Default::default());
            })
            .platform_output
            .accesskit_update
            .expect("accessibility tree")
        };
        let click = |tree: &TreeUpdate, role, name: &str, view: &mut GitView| {
            let node = control(tree, role, name).expect(name);
            let rect = node.bounds().expect("widget bounds");
            let pos = egui::pos2(
                ((rect.x0 + rect.x1) / 2.0) as f32,
                ((rect.y0 + rect.y1) / 2.0) as f32,
            );
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            frame(vec![egui::Event::PointerMoved(pos), button(true)], view);
            frame(vec![button(false)], view);
            frame(vec![], view)
        };
        let wait_for = |label, view: &mut GitView| {
            let from = Instant::now();
            loop {
                let tree = frame(vec![], view);
                if view.pending.is_none()
                    && !view.reload
                    && control(&tree, Role::CheckBox, label).is_some()
                {
                    return tree;
                }
                assert!(
                    from.elapsed() < Duration::from_secs(20),
                    "file row {label} unavailable: {:?}",
                    view.report
                );
                std::thread::sleep(Duration::from_millis(30));
            }
        };
        let tree = wait_for("selected.txt", &mut view);
        assert_checked(&tree, "selected.txt", true);
        assert_checked(&tree, "later.txt", true);
        assert!(button_enabled(&tree, "Revisar commit"));
        let tree = click(&tree, Role::Button, "Desmarcar todos", &mut view);
        assert_checked(&tree, "selected.txt", false);
        assert_checked(&tree, "later.txt", false);
        fs::write(code.join("new.txt"), "new change after clearing selection")?;
        click(&tree, Role::Button, "Atualizar Git", &mut view);
        let tree = wait_for("new.txt", &mut view);
        assert_checked(&tree, "new.txt", false);
        assert!(!button_enabled(&tree, "Revisar commit"));
        let tree = click(&tree, Role::CheckBox, "selected.txt", &mut view);
        assert!(
            button_enabled(&tree, "Revisar commit"),
            "a selected file can be reviewed before writing a message"
        );
        assert_checked(&tree, "selected.txt", true);
        assert_checked(&tree, "later.txt", false);
        let tree = click(&tree, Role::Button, "Selecionar todos", &mut view);
        for file in ["selected.txt", "later.txt", "new.txt"] {
            assert_checked(&tree, file, true);
        }
        let tree = click(&tree, Role::CheckBox, "later.txt", &mut view);
        let tree = click(&tree, Role::CheckBox, "new.txt", &mut view);
        click(&tree, Role::Button, "Atualizar Git", &mut view);
        let tree = wait_for("selected.txt", &mut view);
        assert_checked(&tree, "selected.txt", true);
        assert_checked(&tree, "later.txt", false);
        assert_checked(&tree, "new.txt", false);
        let tree = click(&tree, Role::Button, "Revisar commit", &mut view);
        assert!(!button_enabled(&tree, "Criar commit"));
        click(
            &tree,
            Role::MultilineTextInput,
            "Mensagem do commit",
            &mut view,
        );
        frame(
            vec![egui::Event::Text("Commit da interface".to_owned())],
            &mut view,
        );
        let tree = frame(vec![], &mut view);
        assert!(button_enabled(&tree, "Criar commit"));
        let tree = click(&tree, Role::Button, "Cancelar", &mut view);
        assert_checked(&tree, "selected.txt", true);
        assert_checked(&tree, "later.txt", false);
        assert_checked(&tree, "new.txt", false);
        assert_eq!(view.message, "Commit da interface");
        let tree = click(&tree, Role::Button, "Revisar commit", &mut view);
        click(&tree, Role::Button, "Criar commit", &mut view);
        wait_for("later.txt", &mut view);
        assert_eq!(
            git_cmd(&["log", "-1", "--format=%s"])?,
            "Commit da interface"
        );
        assert_eq!(
            git_cmd(&["ls-tree", "-r", "--name-only", "HEAD"])?,
            "selected.txt"
        );
        assert_eq!(
            git_cmd(&["status", "--short"])?.lines().collect::<Vec<_>>(),
            ["?? later.txt", "?? new.txt"]
        );
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn remembered_git_folder_survives_restart_until_forgotten_from_the_toolbar() -> Result<()> {
        use crate::ui::git_ui::{GitView, show};
        use std::time::{Duration, Instant};

        const REMEMBER: &str = "Confiar nesta pasta neste PC";
        const SESSION: &str = "Só nesta sessão";
        const FORGET: &str = "Esquecer pasta";
        let root = tempfile::tempdir()?;
        let profile = root.path().join("profile");
        let code = root.path().join("code");
        std::fs::create_dir(&code)?;
        git::initialize_repository(&code, "main")?;
        {
            let store = crate::store::Store::open_profile(&profile)?;
            store.create_project("test", "Example")?;
            store.set_project_folder("test", Some(&code))?;
        }
        // Each visit reopens both the store and the view, as a fresh Hub process would.
        let visit = |trusted_on_entry: bool,
                     action: Option<&str>,
                     trusted_at_exit: bool|
         -> Result<()> {
            let store = crate::store::Store::open_profile(&profile)?;
            let project = store.project("test")?;
            let ctx = context();
            let mut view = GitView::default();
            let render = |view: &mut GitView, events| {
                frame(&ctx, events, |ui| {
                    show(view, ui, &project, &store, Default::default());
                })
            };
            let entry_control = if trusted_on_entry { FORGET } else { REMEMBER };
            let from = Instant::now();
            let rows = loop {
                let rows = render(&mut view, vec![]);
                if view.pending.is_none() && rows.iter().any(|(label, _)| label == entry_control) {
                    break rows;
                }
                assert!(
                    from.elapsed() < Duration::from_secs(20),
                    "missing {entry_control}: {rows:?}"
                );
                std::thread::sleep(Duration::from_millis(30));
            };
            assert_eq!(
                rows.iter().any(|(label, _)| label == SESSION),
                !trusted_on_entry
            );
            assert_eq!(view.trusts_folder(), trusted_on_entry);
            if let Some(action) = action {
                let pos = rows
                    .iter()
                    .find(|(label, _)| label == action)
                    .expect(action)
                    .1;
                let button = |pressed| egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                };
                render(
                    &mut view,
                    vec![egui::Event::PointerMoved(pos), button(true)],
                );
                render(&mut view, vec![button(false)]);
                render(&mut view, vec![]);
            }
            assert_eq!(view.trusts_folder(), trusted_at_exit);
            assert_eq!(
                crate::git_trust::check(&store, &project.id, &code).is_ok(),
                trusted_at_exit
            );
            Ok(())
        };
        visit(false, Some(SESSION), true)?;
        visit(false, Some(REMEMBER), true)?;
        visit(true, Some(FORGET), false)?;
        visit(false, None, false)
    }

    #[test]
    fn setup_click_prepares_only_the_selected_folder_and_unlocks_commit_after_inspection()
    -> Result<()> {
        use crate::ui::git_ui::{GitView, show};
        use std::{
            fs,
            time::{Duration, Instant},
        };

        let tmp = tempfile::tempdir()?;
        let outer = tmp.path().join("outer");
        let nested = outer.join("game");
        fs::create_dir_all(&nested)?;
        git::initialize_repository(&outer, "outer")?;
        fs::write(nested.join("game.txt"), "game data")?;
        let store = crate::store::Store::open_profile(&tmp.path().join("profile"))?;
        store.create_project("p", "Example")?;
        store.set_project_folder("p", Some(&nested))?;
        let project = store.project("p")?;
        crate::git_trust::authorize(&store, &project.id, &nested)?;
        let ctx = context();
        let mut view = GitView::default();
        let render = |events, view: &mut GitView| {
            frame(&ctx, events, |ui| {
                show(view, ui, &project, &store, Default::default());
            })
        };
        let wait_for = |label: &str, view: &mut GitView| {
            let start = Instant::now();
            loop {
                let rows = render(vec![], view);
                if rows.iter().any(|(text, _)| text == label) {
                    return rows;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(15),
                    "missing {label}: {rows:?}"
                );
                std::thread::sleep(Duration::from_millis(25));
            }
        };
        let click = |pos, view: &mut GitView| {
            let event = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            render(vec![egui::Event::PointerMoved(pos), event(true)], view);
            render(vec![event(false)], view);
        };
        let rows = wait_for("Configurar ambiente Git", &mut view);
        assert!(
            rows.iter()
                .any(|(s, _)| s.contains("dentro do repositório"))
        );
        assert!(
            !rows
                .iter()
                .any(|(s, _)| s == "Revisar commit" || s == "Criar commit")
        );
        assert!(!nested.join(".git").exists());
        click(
            rows.iter()
                .find(|(s, _)| s == "Configurar ambiente Git")
                .unwrap()
                .1,
            &mut view,
        );
        wait_for("Arquivos alterados", &mut view);
        assert!(nested.join(".git").is_dir());
        assert_eq!(fs::read_to_string(nested.join("game.txt"))?, "game data");
        let git::Environment::Repository(repo) = view.environment.as_ref().unwrap() else {
            unreachable!()
        };
        assert_eq!(repo.root.canonicalize()?, nested.canonicalize()?);
        assert!(repo.head.is_empty());
        assert_eq!(repo.branch, "main");
        // Avoid relying on the identity configured by the machine running the test.
        let clear_name = std::process::Command::new("git")
            .current_dir(&nested)
            .args(["config", "--local", "user.name", ""])
            .output()?;
        assert!(clear_name.status.success());
        view.invalidate();
        let rows = wait_for("Salvar identidade neste repositório", &mut view);
        assert!(!rows.iter().any(|(s, _)| s == "Revisar commit"));
        view.author_name = "Hub Test".into();
        view.author_email = "hub@example.invalid".into();
        let rows = render(vec![], &mut view);
        click(
            rows.iter()
                .find(|(s, _)| s == "Salvar identidade neste repositório")
                .unwrap()
                .1,
            &mut view,
        );
        wait_for("Revisar commit", &mut view);
        // A removed marker while the page is open cannot leave the commit workflow enabled.
        fs::rename(nested.join(".git"), nested.join("old-marker"))?;
        view.last_marker_check = Some(Instant::now() - Duration::from_secs(3));
        let rows = wait_for("Configurar ambiente Git", &mut view);
        assert!(
            !rows
                .iter()
                .any(|(s, _)| s == "Revisar commit" || s == "Criar commit")
        );
        Ok(())
    }

    #[test]
    fn public_and_private_destinations_are_visible_and_switching_accounts_discards_the_prior_choice()
     {
        let ctx = context();
        let a = GithubAccount {
            login: "exemplo".into(),
            marker: "test-one".into(),
        };
        let b = GithubAccount {
            login: "outra".into(),
            marker: "test-two".into(),
        };
        let repo = git::Status {
            branch: "dev".into(),
            head: "abc1337".into(),
            upstream: Some(("origin".into(), "refs/heads/dev".into())),
            ..Default::default()
        };
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("cloud.sqlite3");
        let project = ProjectContext {
            catalogue: &path,
            id: "project",
            clone: Some(&repo),
        };
        let mut view = Publication {
            identity: Some(a.clone()),
            scope: Some((path.clone(), "project".into())),
            list: Some(List::default()),
            ..Default::default()
        };
        let (tx, rx) = mpsc::channel();
        view.pending = Some((Query::Page(1, GithubVisibility::All), rx));
        let public = fixture("codigo", false);
        let private = fixture("dados", true);
        assert!(
            tx.send(Ok(Reply::Repos(GithubRepos {
                items: vec![public.clone(), private],
                next_page: None
            })))
            .is_ok()
        );
        let render = |events, view: &mut Publication| {
            frame(&ctx, events, |ui| {
                view.show(
                    ui,
                    project,
                    GithubConnection {
                        account: Some(&a),
                        ..Default::default()
                    },
                    true,
                );
            })
        };
        render(vec![], &mut view);
        let rows = render(vec![], &mut view);
        assert!(
            rows.iter()
                .any(|(text, _)| text == "exemplo/dados · Privado")
        );
        let pos = rows
            .iter()
            .find(|(text, _)| text == "exemplo/codigo · Público")
            .unwrap()
            .1;
        let click = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        render(vec![egui::Event::PointerMoved(pos), click(true)], &mut view);
        render(vec![click(false)], &mut view);
        assert_eq!(view.selected.as_ref(), Some(&public));
        assert_eq!(view.branch, "dev");
        let rows = render(vec![], &mut view);
        assert!(rows.iter().any(|(text, _)| text == "Revisar push…"));
        frame(&ctx, vec![], |ui| {
            view.show(
                ui,
                project,
                GithubConnection {
                    account: Some(&b),
                    ..Default::default()
                },
                true,
            );
        });
        assert!(view.selected.is_none() && view.review.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn git_tab_saves_a_public_destination_with_no_source_folder() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let store = crate::store::Store::open_profile(tmp.path())?;
        let catalogue = cloud::catalogue_path(&store);
        let account = GithubAccount {
            login: "example".to_owned(),
            marker: format!("hub-github-gcm-v1:{}", uuid::Uuid::new_v4()),
        };
        cloud::remember_github_account(&catalogue, &account)?;
        let project = crate::store::Project {
            id: "project-no-clone".into(),
            name: "Example".into(),
            revision: 1,
            data: serde_json::json!({"project":{}}),
        };
        let public = fixture("code", false);
        let mut view = crate::ui::git_ui::GitView::default();
        view.project = project.id.clone();
        view.github.scope = Some((catalogue.clone(), project.id.clone()));
        view.github.identity = Some(account.clone());
        view.github.list = Some(List {
            items: vec![public.clone()],
            ..Default::default()
        });
        let ctx = context();
        let render = |events, view: &mut crate::ui::git_ui::GitView| {
            frame(&ctx, events, |ui| {
                crate::ui::git_ui::show(
                    view,
                    ui,
                    &project,
                    &store,
                    GithubConnection {
                        account: Some(&account),
                        ..Default::default()
                    },
                );
            })
        };
        let click = |label: &str, view: &mut crate::ui::git_ui::GitView| {
            let rows = render(vec![], view);
            let pos = rows.iter().find(|(text, _)| text == label).unwrap().1;
            let event = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            render(vec![egui::Event::PointerMoved(pos), event(true)], view);
            render(vec![event(false)], view);
        };
        render(vec![], &mut view);
        click("exemplo/code · Público", &mut view);
        assert_eq!(view.github.branch, "default");
        click("Salvar no projeto", &mut view);
        let saved = project_code::load(&catalogue, &project.id)?.unwrap();
        assert!(!saved.private && saved.name == "code" && saved.branch == "default");
        assert!(view.environment.is_none() && view.pending.is_none() && !view.trusts_folder());
        assert!(
            render(vec![], &mut view)
                .iter()
                .any(|(text, _)| text == "Destino de código salvo")
        );
        Ok(())
    }

    #[test]
    fn a_review_expires_when_a_repository_changes_visibility_or_name() {
        let private = fixture("codigo", true);
        assert!(verify_destination(&private, &fixture("codigo", false)).is_err());
        assert!(verify_destination(&private, &fixture("mudou", true)).is_err());
        assert!(verify_destination(&private, &fixture("CODIGO", true)).is_ok());
    }
}

impl Publication {
    pub(super) fn saved_branch(&self) -> Option<&str> {
        self.saved.as_ref().map(|target| target.branch.as_str())
    }

    pub(super) fn cancel_review(&mut self) {
        self.review = None;
    }

    pub(super) fn reviewing(&self) -> bool {
        self.review.is_some()
    }

    fn start(&mut self, ctx: &egui::Context, account: &GithubAccount, query: Query) {
        let (tx, rx) = mpsc::channel();
        self.pending = Some((query.clone(), rx));
        self.failure = None;
        let ctx = ctx.clone();
        let account = account.clone();
        std::thread::spawn(move || {
            let result = match query {
                Query::Page(page, visibility) => {
                    cloud_remote::github_project_repositories(&account, page, visibility)
                        .map(Reply::Repos)
                }
                Query::Remembered(owner, repo, branch) => {
                    cloud_remote::github_project_repository(&account, &owner, &repo)
                        .map(|target| Reply::Target(target, branch))
                }
            };
            let _ = tx.send(result.map_err(|e| format!("{e:#}")));
            ctx.request_repaint();
        });
    }

    fn poll(&mut self) {
        let Some((query, rx)) = &self.pending else {
            return;
        };
        let reply = match rx.try_recv() {
            Ok(value) => value,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(t("Consulta interrompida.", "Request interrupted.").into())
            }
        };
        match reply {
            Ok(Reply::Repos(page)) => {
                if let Some(list) = &mut self.list {
                    list.extend(page);
                }
            }
            Ok(Reply::Target(target, branch)) => {
                self.selected = Some(target);
                self.branch = branch;
            }
            Err(error) => self.failure = Some((query.clone(), error)),
        }
        self.pending = None;
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        project: ProjectContext<'_>,
        connection: GithubConnection<'_>,
        enabled: bool,
    ) -> bool {
        let account = connection.account;
        let new_project = !self
            .scope
            .as_ref()
            .is_some_and(|(path, id)| path == project.catalogue && id == project.id);
        if new_project || self.identity.as_ref() != account {
            *self = Self {
                identity: account.cloned(),
                scope: Some((project.catalogue.to_owned(), project.id.to_owned())),
                ..Default::default()
            };
            if account.is_some() {
                match project_code::load(project.catalogue, project.id) {
                    Ok(saved) => self.saved = saved,
                    Err(e) => self.binding_error = Some(format!("{e:#}")),
                }
            }
            if let (Some(account), Some(target)) = (account, &self.saved) {
                self.start(
                    ui.ctx(),
                    account,
                    Query::Remembered(
                        target.owner.clone(),
                        target.name.clone(),
                        target.branch.clone(),
                    ),
                );
            } else if project
                .clone
                .and_then(|r| r.github_target.as_ref())
                .is_none()
                && let Some(account) = account
            {
                self.list = Some(List::default());
                self.start(ui.ctx(), account, Query::Page(1, GithubVisibility::All));
            }
        }
        if !self.legacy_checked
            && let (Some(repo), Some(account)) = (project.clone, account)
        {
            self.legacy_checked = true;
            if self.saved.is_none()
                && self.selected.is_none()
                && let Some((owner, name, branch)) = &repo.github_target
            {
                self.list = None;
                self.start(
                    ui.ctx(),
                    account,
                    Query::Remembered(owner.clone(), name.clone(), branch.clone()),
                );
            }
        }
        self.poll();
        let mut sign_in = false;
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(title(t("GitHub do projeto", "Project GitHub"), 18.0));
                if let Some(account) = account {
                    muted(ui, format!("@{}", account.login));
                }
            });
            if let Some(account) = account {
                ui.add_enabled_ui(enabled, |ui| self.connected_fields(ui, project, account));
            } else {
                muted(ui, t(
                    "Conecte sua conta para publicar o código em um repositório público ou privado.",
                    "Connect your account to publish code to a public or private repository.",
                ));
                if connection.signing_in {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(t("Aguardando a autorização no navegador…", "Waiting for browser authorization…"));
                    });
                } else {
                    if let Some(error) = connection.error {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    }
                    let button = egui::Button::new(t("Entrar com GitHub", "Sign in with GitHub"));
                    sign_in = ui.add_enabled(!connection.busy && enabled, button).clicked();
                }
            }
            if let Some(error)=&self.binding_error {
                ui.colored_label(ui.visuals().error_fg_color,error);
                if ui.button(t("Recarregar destino salvo","Reload saved destination")).clicked() { self.scope=None; }
            }
        });
        sign_in
    }

    fn connected_fields(
        &mut self,
        ui: &mut Ui,
        project: ProjectContext<'_>,
        account: &GithubAccount,
    ) {
        if self.list.is_some() {
            self.show_list(ui, project.clone, account);
        } else {
            if let Some(target) = &self.selected {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(format!("{}/{}", target.owner, target.name));
                    ui.label(visibility_label(target.private));
                });
            } else if self.pending.is_none() {
                muted(
                    ui,
                    t(
                        "Escolha um repositório público ou privado para receber os commits deste projeto.",
                        "Choose a public or private repository for this project's commits.",
                    ),
                );
            }
            let label = if self.selected.is_some() {
                t("Trocar repositório…", "Change repository…")
            } else {
                t("Escolher repositório…", "Choose repository…")
            };
            if ui.button(label).clicked() {
                self.list = Some(List::default());
                self.legacy_checked = true;
                self.start(ui.ctx(), account, Query::Page(1, GithubVisibility::All));
            }
        }
        if self.pending.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(t("Consultando o GitHub…", "Checking GitHub…"));
            });
        }
        if let Some((request, error)) = &self.failure {
            ui.colored_label(ui.visuals().error_fg_color, error);
            if ui.button(t("Tentar novamente", "Try again")).clicked() {
                self.start(ui.ctx(), account, request.clone());
            }
        }
        if self.list.is_none()
            && let Some(target) = &self.selected
        {
            ui.horizontal_wrapped(|ui| {
                let label = ui.label(t("Branch de destino", "Destination branch"));
                ui.add(egui::TextEdit::singleline(&mut self.branch).desired_width(175.0))
                    .labelled_by(label.id);
                let draft = Target {
                    owner: target.owner.clone(),
                    name: target.name.clone(),
                    branch: self.branch.trim().into(),
                    private: target.private,
                };
                if self.saved.as_ref() == Some(&draft) {
                    muted(ui, t("Destino de código salvo", "Code destination saved"));
                } else if ui
                    .add_enabled(
                        !draft.branch.is_empty(),
                        primary_button(t("Salvar no projeto", "Save to project")),
                    )
                    .clicked()
                {
                    match project_code::save(
                        project.catalogue,
                        project.id,
                        account,
                        self.saved.as_ref(),
                        &draft,
                    ) {
                        Ok(()) => {
                            self.saved = Some(draft);
                            self.binding_error = None;
                        }
                        Err(e) => self.binding_error = Some(format!("{e:#}")),
                    }
                }
                if let Some(repo) = project.clone {
                    let ready = !repo.branch.is_empty()
                        && !repo.head.is_empty()
                        && !self.branch.trim().is_empty()
                        && !repo.merging;
                    for (label, direction, enabled) in [
                        (
                            t("Integrar do GitHub", "Integrate from GitHub"),
                            Direction::Integrate {
                                allow_unrelated: false,
                            },
                            ready && repo.files.is_empty(),
                        ),
                        (t("Revisar push…", "Review push…"), Direction::Push, ready),
                    ] {
                        if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                            self.review = Some(Transfer {
                                repo: repo.clone(),
                                target: target.clone(),
                                branch: self.branch.trim().into(),
                                account: account.clone(),
                                direction,
                            });
                        }
                    }
                }
            });
            if project.clone.is_some_and(|repo| repo.branch.is_empty()) {
                muted(
                    ui,
                    t(
                        "Selecione uma branch local para publicar.",
                        "Switch to a local branch to publish.",
                    ),
                );
            } else if project.clone.is_some_and(|repo| repo.head.is_empty()) {
                muted(
                    ui,
                    t(
                        "Crie o primeiro commit em Arquivos alterados abaixo.",
                        "Create the first commit under Changed files below.",
                    ),
                );
            } else if project
                .clone
                .is_some_and(|repo| !repo.merging && !repo.files.is_empty())
            {
                muted(
                    ui,
                    t(
                        "Faça o commit das alterações locais para liberar a integração do GitHub.",
                        "Commit your local changes to enable integration from GitHub.",
                    ),
                );
            }
        }
    }

    fn show_list(&mut self, ui: &mut Ui, repo: Option<&git::Status>, account: &GithubAccount) {
        let Some(list) = &mut self.list else { return };
        let previous_filter = list.private;
        ui.horizontal_wrapped(|ui| {
            let label = ui.label(t("Filtrar", "Filter"));
            ui.add(
                egui::TextEdit::singleline(&mut list.text)
                    .desired_width(170.0)
                    .hint_text(t("Nome ou organização", "Name or organization")),
            )
            .labelled_by(label.id);
            for (value, label) in [
                (None, t("Todos", "All")),
                (Some(false), t("Públicos", "Public")),
                (Some(true), t("Privados", "Private")),
            ] {
                ui.selectable_value(&mut list.private, value, label);
            }
        });
        let visibility = match list.private {
            Some(true) => GithubVisibility::Private,
            Some(false) => GithubVisibility::Public,
            None => GithubVisibility::All,
        };
        if previous_filter != list.private {
            list.items.clear();
            list.next = None;
            self.legacy_checked = true;
            self.start(ui.ctx(), account, Query::Page(1, visibility));
            return;
        }
        let filter = list.text.trim().to_ascii_lowercase();
        let mut chosen = None;
        let mut count = 0;
        egui::ScrollArea::vertical()
            .id_salt("project-github-repos")
            .max_height(170.0)
            .show(ui, |ui| {
                for item in list.items.iter().filter(|item| list.matches(item, &filter)) {
                    count += 1;
                    let label = format!(
                        "{}/{} · {}",
                        item.owner,
                        item.name,
                        visibility_label(item.private)
                    );
                    if ui
                        .selectable_label(
                            self.selected
                                .as_ref()
                                .is_some_and(|s| s.owner == item.owner && s.name == item.name),
                            &label,
                        )
                        .clicked()
                    {
                        chosen = Some(item.clone());
                    }
                }
            });
        if count == 0 && self.pending.is_none() && self.failure.is_none() {
            if list.items.is_empty() && list.next.is_none() {
                muted(
                    ui,
                    t(
                        "Nenhum repositório com permissão de gravação para esta conta.",
                        "This account has no writable repositories.",
                    ),
                );
            } else {
                muted(
                    ui,
                    t(
                        "Nenhum resultado nos repositórios carregados.",
                        "No matches among the repositories loaded.",
                    ),
                );
            }
        }
        let mut request = None;
        let mut close = false;
        ui.horizontal_wrapped(|ui| {
            if self.pending.is_none() && self.failure.is_none() {
                if let Some(page) = list.next {
                    if ui.button(t("Carregar mais", "Load more")).clicked() {
                        request = Some(page);
                    }
                } else if ui.button(t("Atualizar lista", "Refresh list")).clicked() {
                    list.items.clear();
                    request = Some(1);
                }
            }
            close = ui.button(t("Fechar lista", "Close list")).clicked();
        });
        if let Some(item) = chosen {
            self.legacy_checked = true;
            self.branch = repo
                .filter(|repo| !repo.branch.is_empty())
                .map_or_else(|| item.branch.clone(), |repo| repo.branch.clone());
            self.selected = Some(item);
            close = true;
        }
        if close {
            self.list = None;
            self.pending = None;
            self.failure = None;
        } else if let Some(page) = request {
            self.start(ui.ctx(), account, Query::Page(page, visibility));
        }
    }

    pub(super) fn confirm(&mut self, ctx: &egui::Context) -> Option<Transfer> {
        let request = self.review.as_mut()?;
        let mut yes = false;
        let mut no = false;
        let modal = egui::Modal::new(egui::Id::new("confirm-github-transfer")).show(ctx, |ui| {
            ui.set_max_width(490.0);
            let pulling = matches!(request.direction, Direction::Integrate { .. });
            let caption = if pulling {
                t("Integrar do GitHub", "Integrate from GitHub")
            } else {
                t("Publicar commits", "Publish commits")
            };
            ui.label(title(caption, 19.0));
            ui.label(format!("{} · @{}", visibility_label(request.target.private), request.account.login));
            ui.strong(format!("{}/{}", request.target.owner, request.target.name));
            match &mut request.direction {
                Direction::Push => {
                    ui.label(format!("{} → {}", request.repo.branch, request.branch));
                    ui.monospace(&request.repo.head);
                    let detail = if request.target.private {
                        t("O push envia este commit e o histórico da branch para o repositório privado.",
                          "This push sends this commit and its branch history to the private repository.")
                    } else {
                        t("O código deste commit e o histórico da branch ficarão públicos neste repositório.",
                          "This commit's code and branch history will be public in this repository.")
                    };
                    muted(ui, detail);
                }
                Direction::Integrate { allow_unrelated } => {
                    ui.label(format!("GitHub · {} → {}", request.branch, request.repo.branch));
                    muted(ui, t("Traz os commits do GitHub, preserva o histórico local e atualiza os arquivos do projeto. O push pode ser feito após a integração.",
                        "Bring in the GitHub commits, keep local history, and update project files. You can push after integrating."));
                    ui.checkbox(allow_unrelated, t("Juntar históricos iniciados separadamente", "Join histories that started separately"))
                        .on_hover_text(t("Marque se o repositório do GitHub e o repositório local foram criados separadamente para o mesmo projeto.",
                            "Select this if the GitHub repository and the local repository were initialized separately for the same project."));
                }
            }
            ui.horizontal_wrapped(|ui| {
                yes = ui.add(primary_button(caption)).clicked();
                no = ui.button(t("Cancelar", "Cancel")).clicked();
            });
        });
        if yes {
            return self.review.take();
        }
        if no || modal.should_close() {
            self.review = None;
        }
        None
    }
}
