use super::{Status, commit_with, diff_with, github, run, status_with, text};
use crate::{
    cloud::{self, GithubAccount, project_code::Target},
    cloud_remote::{self, GithubRepo},
    git_trust,
    store::{Connection, Store},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashSet},
    fs,
    io::{ErrorKind, Read},
    path::{Component, Path, PathBuf},
    sync::{Mutex, OnceLock},
};

type Reply<T = Value> = Result<T, &'static str>;
const DENIED: &str = "A conexão não tem essa permissão Git neste projeto.";
const FOLDER: &str = "Configure a pasta de código do projeto e autorize-a na aba Git deste PC.";
const ROOT: &str =
    "A pasta autorizada precisa ser a raiz do repositório deste projeto. Confira a aba Git no Hub.";
const NOT_INITIALIZED: &str =
    "A pasta do projeto ainda não tem repositório. Abra a aba Git no Hub para prepará-la.";
const IDENTITY: &str =
    "Configure a identidade de commit na aba Git do projeto antes de criar o commit.";
const CHANGED: &str = "A revisão mudou. Consulte git_review novamente.";
const ACCOUNT: &str =
    "Confira a conta GitHub conectada e o repositório de código salvo no projeto.";
const STATUS: &str = "Git indisponível ou status incompatível. Confira a aba Git no Hub.";

fn connection(store: &Store, token: &str, project: &str, action: &str) -> Reply<Connection> {
    let access = store.authorize(token).map_err(|_| DENIED)?.ok_or(DENIED)?;
    let allowed = if action == "review" {
        ["git.read", "git.commit", "git.push"]
            .iter()
            .any(|key| access.allows(project, key))
    } else {
        access.allows(project, action)
    };
    allowed.then_some(access).ok_or(DENIED)
}

fn trusted(store: &Store, project: &str) -> Reply<PathBuf> {
    let folder = store
        .project_folder(project)
        .map_err(|_| FOLDER)?
        .ok_or(FOLDER)?;
    let folder = git_trust::resolve(store, project, &folder).map_err(|_| FOLDER)?;
    match fs::symlink_metadata(folder.join(".git")) {
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => return Err(NOT_INITIALIZED),
        Err(_) => return Err(ROOT),
    }
    let root = text(&folder, &["rev-parse", "--show-toplevel"], &[0]).map_err(|_| ROOT)?;
    if Path::new(&root).canonicalize().map_err(|_| ROOT)? != folder {
        return Err(ROOT);
    }
    Ok(folder)
}

// MCP is unattended. Preserve the desktop client's normal Git behavior, but run
// the agent's status/diff/commit without installed hooks, filter processes or signers.
struct Options {
    args: Vec<String>,
    _hooks: tempfile::TempDir,
}

impl Options {
    fn new(folder: &Path) -> Reply<Self> {
        let hooks = tempfile::tempdir().map_err(|_| STATUS)?;
        let mut args = Vec::new();
        let mut option = |value: String| {
            args.push("-c".into());
            args.push(value);
        };
        option(format!("core.hooksPath={}", hooks.path().display()));
        for setting in [
            "core.fsmonitor=false",
            "commit.gpgSign=false",
            "status.submoduleSummary=false",
            "submodule.recurse=false",
        ] {
            option(setting.to_owned());
        }
        let names = run(
            folder,
            &[
                "config",
                "--null",
                "--name-only",
                "--get-regexp",
                r"^filter\..*\.(clean|smudge|process|required)$",
            ],
            &[0, 1],
            32 * 1024,
            false,
        )
        .map_err(|_| STATUS)?;
        let text = std::str::from_utf8(&names).map_err(|_| STATUS)?;
        for key in text
            .split('\0')
            .filter(|name| !name.is_empty())
            .collect::<BTreeSet<_>>()
        {
            if key.chars().any(char::is_control) || key.contains('=') {
                return Err(STATUS);
            }
            option(format!(
                "{key}={}",
                if key.ends_with(".required") {
                    "false"
                } else {
                    ""
                }
            ));
        }
        Ok(Self {
            args,
            _hooks: hooks,
        })
    }
}

struct Snapshot {
    repo: Status,
    target: Option<Target>,
    account: Option<GithubAccount>,
    options: Options,
    revision: String,
}

impl Snapshot {
    fn read(store: &Store, project: &str, folder: &Path, review_files: bool) -> Reply<Self> {
        let options = Options::new(folder)?;
        let repo = status_with(folder, &options.args).map_err(|_| STATUS)?;
        if repo.root.canonicalize().map_err(|_| ROOT)? != folder {
            return Err(ROOT);
        }
        let path = cloud::catalogue_path(store);
        let target = cloud::project_code::load(&path, project).map_err(|_| ACCOUNT)?;
        let account = if target.is_some() {
            cloud::github_account(&path).map_err(|_| ACCOUNT)?
        } else {
            None
        };
        let mut hash = Sha256::new();
        let target_key = target
            .as_ref()
            .map(|t| (&t.owner, &t.name, &t.branch, t.private));
        let identity = account.as_ref().map(|a| (&a.login, &a.marker));
        hash.update(
            serde_json::to_vec(&(
                project,
                folder,
                &repo.head,
                &repo.branch,
                target_key,
                identity,
            ))
            .map_err(|_| STATUS)?,
        );
        if review_files {
            hash_changes(&mut hash, &repo, folder, &options.args)?;
        }
        let revision = format!("{:x}", hash.finalize());
        Ok(Self {
            repo,
            target,
            account,
            options,
            revision,
        })
    }
}

// Only commit-capable connections need a revision of the selected working state.
// A status code and timestamp cannot distinguish two edits with the same size and
// mtime. Hash changed data as a stream; Git supplies object IDs for staged content.
fn hash_changes(hash: &mut Sha256, repo: &Status, folder: &Path, options: &[String]) -> Reply<()> {
    let index = super::run_with(
        folder,
        &[
            "diff",
            "--cached",
            "--raw",
            "--no-abbrev",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "-z",
        ],
        &[0],
        8 * 1024 * 1024,
        false,
        options,
    )
    .map_err(|_| STATUS)?;
    hash.update(Sha256::digest(index));
    let mut buffer = [0u8; 64 * 1024];
    for change in &repo.files {
        hash.update(
            serde_json::to_vec(&(&change.path, change.index, change.worktree))
                .map_err(|_| STATUS)?,
        );
        if change.worktree == ' ' {
            continue;
        }
        if !valid_path(&change.path) {
            return Err(STATUS);
        }
        let file = folder.join(&change.path);
        match fs::symlink_metadata(&file) {
            Ok(meta) if meta.file_type().is_symlink() => {
                let link = fs::read_link(&file).map_err(|_| STATUS)?;
                hash.update(Sha256::digest(link.as_os_str().as_encoded_bytes()));
            }
            Ok(meta) if meta.is_file() => {
                let resolved = file.canonicalize().map_err(|_| STATUS)?;
                if !resolved.starts_with(folder) {
                    return Err(ROOT);
                }
                let mut file = fs::File::open(&resolved).map_err(|_| STATUS)?;
                let mut content = Sha256::new();
                loop {
                    let n = file.read(&mut buffer).map_err(|_| STATUS)?;
                    if n == 0 {
                        break;
                    }
                    content.update(&buffer[..n]);
                }
                hash.update(content.finalize());
            }
            Ok(_) => hash.update(b"directory"),
            Err(e) if e.kind() == ErrorKind::NotFound => hash.update(b"deleted"),
            Err(_) => return Err(STATUS),
        }
    }
    Ok(())
}

fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 4096
        && !path.contains(['\\', ':'])
        && !path.chars().any(char::is_control)
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

fn file_path(folder: &Path, name: &str) -> Reply<()> {
    if !valid_path(name) {
        return Err("Informe um arquivo listado por git_review.");
    }
    let path = folder.join(name);
    // A deleted file may also have lost its parent directory. Check the closest
    // existing parent so directory junctions never widen a project's scope.
    let mut ancestor = path.parent().ok_or(ROOT)?;
    loop {
        match ancestor.canonicalize() {
            Ok(existing) if existing.starts_with(folder) => break,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                ancestor = ancestor.parent().ok_or(ROOT)?
            }
            _ => return Err(ROOT),
        }
    }
    match fs::symlink_metadata(&path) {
        Ok(m) if m.file_type().is_symlink() => Ok(()),
        Ok(m) if m.is_file() && path.canonicalize().is_ok_and(|p| p.starts_with(folder)) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        _ => Err(
            "Selecione arquivos individuais do clone. Diretórios e submódulos exigem o cliente local.",
        ),
    }
}

pub(crate) fn review(
    store: &Store,
    token: &str,
    project: &str,
    path: Option<&str>,
    offset: usize,
) -> Reply {
    let access = connection(store, token, project, "review")?;
    let read = access.allows(project, "git.read");
    if path.is_some() && !read {
        return Err(DENIED);
    }
    let folder = trusted(store, project)?;
    let state = Snapshot::read(
        store,
        project,
        &folder,
        access.allows(project, "git.commit"),
    )?;
    let target = state.target.as_ref().map(|t| json!({"repository":format!("{}/{}",t.owner,t.name),"branch":t.branch,"private":t.private}));
    let mut result = json!({"revision":state.revision,"branch":state.repo.branch,"head":state.repo.head,"target":target});
    if access.allows(project, "git.commit") && !state.repo.identity_ready {
        result["commit_blocked"] = json!(IDENTITY);
    }
    if let Some(path) = path {
        file_path(&folder, path)?;
        let (index, working) = diff_with(&state.repo, path, &state.options.args)
            .map_err(|_| "O arquivo precisa aparecer no status Git do projeto.")?;
        let mut sections = Vec::new();
        if !index.is_empty() {
            sections.push(format!("[index]\n{index}"));
        }
        if !working.is_empty() {
            sections.push(format!("[worktree]\n{working}"));
        }
        let whole = sections.join("\n");
        let chunk: String = whole.chars().skip(offset).take(3500).collect();
        let end = offset.saturating_add(chunk.chars().count());
        result["path"] = json!(path);
        result["diff"] = json!(chunk);
        result["next_offset"] = json!((end < whole.chars().count()).then_some(end));
    } else if read {
        let files = &state.repo.files;
        result["files"] = json!(
            files
                .iter()
                .skip(offset)
                .take(15)
                .map(|c| json!({"path":c.path, "status":format!("{}{}",c.index,c.worktree)}))
                .collect::<Vec<_>>()
        );
        let end = offset.saturating_add(15);
        result["next_offset"] = json!((end < files.len()).then_some(end));
    }
    connection(
        store,
        token,
        project,
        if read { "git.read" } else { "review" },
    )?;
    Ok(result)
}

// Serialize mutations made by MCP connections to the same local clone. Git continues
// to use its normal index and ref locks for operations from other applications.
static ACTIVE: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
struct Active(PathBuf);
impl Active {
    fn acquire(folder: PathBuf) -> Reply<Self> {
        if !ACTIVE
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(folder.clone())
        {
            return Err("Outra operação Git está em andamento neste clone. Tente novamente.");
        }
        Ok(Self(folder))
    }
}
impl Drop for Active {
    fn drop(&mut self) {
        ACTIVE
            .get()
            .unwrap()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

pub(crate) fn commit(
    store: &Store,
    token: &str,
    project: &str,
    expected_revision: &str,
    paths: &[String],
    message: &str,
) -> Reply {
    connection(store, token, project, "git.commit")?;
    if paths.is_empty()
        || paths.len() > 100
        || paths.iter().any(|p| !valid_path(p))
        || message.trim().is_empty()
        || message.len() > 4096
        || message.contains('\0')
    {
        return Err("Selecione de 1 a 100 arquivos do status e escreva a mensagem de commit.");
    }
    let active = Active::acquire(trusted(store, project)?)?;
    let state = Snapshot::read(store, project, &active.0, true)?;
    if !state.repo.identity_ready {
        return Err(IDENTITY);
    }
    if state.revision != expected_revision {
        return Err(CHANGED);
    }
    if !paths
        .iter()
        .all(|p| state.repo.files.iter().any(|f| &f.path == p))
    {
        return Err("A seleção precisa conter apenas arquivos alterados deste projeto.");
    }
    for path in paths {
        file_path(&active.0, path)?;
    }
    // Disabling a required clean filter could commit raw Git LFS data or the
    // incorrect representation. Leave these paths to a client running the filter.
    let selected = super::path_list(paths.iter().map(String::as_str)).map_err(|_| STATUS)?;
    let attrs = super::run_with_input(
        &active.0,
        &["check-attr", "-z", "--stdin", "filter"],
        &[0],
        1024 * 1024,
        false,
        &[],
        Some(&selected),
    )
    .map_err(|_| STATUS)?;
    if attrs
        .split(|b| *b == 0)
        .skip(2)
        .step_by(3)
        .any(|v| v != b"unspecified" && v != b"unset")
    {
        return Err(
            "Um arquivo selecionado usa um filtro Git. Faça esse commit no cliente local com o filtro instalado.",
        );
    }
    connection(store, token, project, "git.commit")?;
    if trusted(store, project)? != active.0 {
        return Err(CHANGED);
    }
    commit_with(&state.repo, paths, message, &state.options.args).map_err(|_| "Falha no commit. Confira os arquivos selecionados, a identidade Git e se há um merge ou rebase em andamento.")?;
    let head = text(&active.0, &["rev-parse", "--verify", "HEAD"], &[0]).map_err(|_| STATUS)?;
    Ok(json!({"head":head,"branch":state.repo.branch}))
}

pub(crate) fn push(
    store: &Store,
    token: &str,
    project: &str,
    expected_revision: &str,
    expected_repository: &str,
    expected_branch: &str,
    expected_private: bool,
) -> Reply {
    let access = connection(store, token, project, "git.push")?;
    let active = Active::acquire(trusted(store, project)?)?;
    let state = Snapshot::read(
        store,
        project,
        &active.0,
        access.allows(project, "git.commit"),
    )?;
    if state.revision != expected_revision {
        return Err(CHANGED);
    }
    let target = state.target.as_ref().ok_or(ACCOUNT)?;
    if expected_repository != format!("{}/{}", target.owner, target.name)
        || expected_branch != target.branch
        || expected_private != target.private
    {
        return Err(
            "O destino precisa corresponder ao repositório, branch e visibilidade de git_review.",
        );
    }
    let account = state.account.as_ref().ok_or(ACCOUNT)?;
    publish_checked(
        &state.repo,
        target,
        account,
        |a, t| cloud_remote::github_project_repository(a, &t.owner, &t.name).map_err(|_| ACCOUNT),
        || {
            connection(store, token, project, "git.push")?;
            let path = cloud::catalogue_path(store);
            if trusted(store, project)? != active.0
                || cloud::project_code::load(&path, project)
                    .map_err(|_| ACCOUNT)?
                    .as_ref()
                    != Some(target)
                || cloud::github_account(&path).map_err(|_| ACCOUNT)?.as_ref() != Some(account)
            {
                return Err(CHANGED);
            }
            github::publish_saved(&state.repo, &target.owner, &target.name, &target.branch, account, &state.options.args)
            .map_err(|_| "O GitHub recusou o push ou o envio falhou. Confira o histórico remoto, regras do branch, credencial e conexão.")
        },
    )
}

fn publish_checked(
    repo: &Status,
    target: &Target,
    account: &GithubAccount,
    lookup: impl FnOnce(&GithubAccount, &Target) -> Reply<GithubRepo>,
    publish: impl FnOnce() -> Reply<()>,
) -> Reply {
    if repo.head.is_empty() || repo.branch.is_empty() {
        return Err("Selecione um branch com pelo menos um commit.");
    }
    let remote = lookup(account, target)?;
    if !target.owner.eq_ignore_ascii_case(&remote.owner)
        || !target.name.eq_ignore_ascii_case(&remote.name)
        || target.private != remote.private
    {
        return Err(
            "O nome ou a visibilidade do repositório mudou no GitHub. Confira o destino no Hub.",
        );
    }
    publish()?;
    Ok(
        json!({"head":repo.head,"repository":format!("{}/{}",target.owner,target.name),"branch":target.branch,"private":target.private}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Grant;
    use anyhow::{Context, Result};

    #[test]
    fn commit_rejects_stale_contents_filters_and_parent_repositories() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let store = Store::open_profile(&temp.path().join("profile"))?;
        let folder = temp.path().join("clone");
        fs::create_dir(&folder)?;
        text(&folder, &["init", "--initial-branch=main"], &[0])?;
        text(&folder, &["config", "user.name", "Test"], &[0])?;
        text(
            &folder,
            &["config", "user.email", "test@example.invalid"],
            &[0],
        )?;
        store.create_project("p", "Projeto")?;
        store.set_project_folder("p", Some(&folder))?;
        store.save_connection(&Connection {
            id: "conn".into(),
            label: "Teste".into(),
            instructions: String::new(),
            guide_format: Default::default(),
            collaboration: false,
            create_permissions: None,
            hub_permissions: Vec::new(),
            enabled: true,
            grants: vec![Grant {
                project_id: "p".into(),
                actions: vec!["git.commit".into(), "git.read".into()],
            }],
        })?;
        let token = store.issue_token("conn")?;
        git_trust::authorize(&store, "p", &store.project_folder("p")?.unwrap())?;
        fs::write(folder.join("a.txt"), "aaa")?;
        let review_here = || -> Result<String> {
            let response = review(&store, &token, "p", None, 0).map_err(anyhow::Error::msg)?;
            Ok(response["revision"]
                .as_str()
                .context("revision")?
                .to_owned())
        };
        let rev = review_here()?;
        let modified = fs::metadata(folder.join("a.txt"))?.modified()?;
        fs::write(folder.join("a.txt"), "bbb")?;
        fs::File::options()
            .write(true)
            .open(folder.join("a.txt"))?
            .set_modified(modified)?;
        let selection = vec!["a.txt".into()];
        assert_eq!(
            commit(&store, &token, "p", &rev, &selection, "Inicial"),
            Err(CHANGED)
        );
        fs::write(folder.join(".gitattributes"), "*.txt filter=design\n")?;
        assert!(commit(&store, &token, "p", &review_here()?, &selection, "Inicial").is_err());
        assert!(text(&folder, &["ls-files", "--cached"], &[0])?.is_empty());
        fs::remove_file(folder.join(".gitattributes"))?;
        let result = commit(&store, &token, "p", &review_here()?, &selection, "Inicial")
            .map_err(anyhow::Error::msg)?;
        assert_eq!(result["head"], text(&folder, &["rev-parse", "HEAD"], &[0])?);
        let child = folder.join("sub");
        fs::create_dir(&child)?;
        store.set_project_folder("p", Some(&child))?;
        git_trust::authorize(&store, "p", &store.project_folder("p")?.unwrap())?;
        assert_eq!(review(&store, &token, "p", None, 0), Err(NOT_INITIALIZED));
        Ok(())
    }

    #[test]
    fn push_checks_remote_visibility_and_fast_forwards_the_exact_reviewed_commit_locally()
    -> Result<()> {
        let temp = tempfile::tempdir()?;
        let remote = temp.path().join("remote.git");
        let folder = temp.path().join("clone");
        fs::create_dir(&remote)?;
        fs::create_dir(&folder)?;
        text(&remote, &["init", "--bare", "--initial-branch=main"], &[0])?;
        text(&folder, &["init", "--initial-branch=main"], &[0])?;
        text(&folder, &["config", "user.name", "Test"], &[0])?;
        text(
            &folder,
            &["config", "user.email", "test@example.invalid"],
            &[0],
        )?;
        text(
            &folder,
            &[
                "-c",
                "commit.gpgSign=false",
                "commit",
                "--allow-empty",
                "-m",
                "Inicial",
            ],
            &[0],
        )?;
        let repo = super::super::status(&folder)?;
        let target = Target {
            owner: "sample".into(),
            name: "code".into(),
            branch: "release".into(),
            private: true,
        };
        let account = GithubAccount {
            login: "sample".into(),
            marker: "synthetic".into(),
        };
        let metadata = |private| GithubRepo {
            owner: target.owner.clone(),
            name: target.name.clone(),
            branch: "main".into(),
            private,
        };
        assert!(
            publish_checked(
                &repo,
                &target,
                &account,
                |_, _| Ok(metadata(false)),
                || panic!("unexpected transfer")
            )
            .is_err()
        );
        let result = publish_checked(
            &repo,
            &target,
            &account,
            |_, _| Ok(metadata(true)),
            || {
                let url = reqwest::Url::from_directory_path(&remote).map_err(|_| ROOT)?;
                github::publish_snapshot_with(&repo, &url, &target.branch, "synthetic", &[])
                    .map_err(|_| STATUS)
            },
        )
        .map_err(anyhow::Error::msg)?;
        assert_eq!(
            result["head"],
            text(&remote, &["rev-parse", "refs/heads/release"], &[0])?
        );
        assert_eq!(
            text(&remote, &["for-each-ref", "--format=%(refname)"], &[0])?,
            "refs/heads/release"
        );
        Ok(())
    }
}
