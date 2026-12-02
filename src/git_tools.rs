use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::HashMap,
    fs::File,
    io::{BufWriter, Read, Seek, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
    time::{Duration, Instant},
};

#[path = "git_github.rs"]
mod github;
pub(super) use github::{integrate_github, publish_github};

#[path = "git_environment.rs"]
mod environment;
pub(super) use environment::{
    Environment, initialize_repository, inspect_environment, set_identity,
};

#[path = "git_agent.rs"]
pub(crate) mod agent;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct FileStatus {
    pub path: String,
    pub index: char,
    pub worktree: char,
}

impl FileStatus {
    pub fn conflicted(&self) -> bool {
        matches!(
            (self.index, self.worktree),
            ('U', _) | (_, 'U') | ('A', 'A') | ('D', 'D')
        )
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct Status {
    pub root: PathBuf,
    pub branch: String,
    pub head: String,
    pub identity_ready: bool,
    pub merging: bool,
    pub upstream: Option<(String, String)>,
    pub remotes: Vec<String>,
    pub github_target: Option<(String, String, String)>,
    pub files: Vec<FileStatus>,
}

impl Status {
    pub fn can_finish_merge(&self) -> bool {
        self.merging
            && self.identity_ready
            && self
                .files
                .iter()
                .all(|file| !file.conflicted() && matches!(file.worktree, ' ' | '?'))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn cmd(dir: &Path, args: &[&str]) -> Result<String> {
        text(dir, args, &[0])
    }
    fn setup(dir: &Path) -> Result<()> {
        cmd(dir, &["config", "user.name", "Hub Test"])?;
        cmd(dir, &["config", "user.email", "hub@example.invalid"])?;
        Ok(())
    }

    #[test]
    fn commits_long_path_list_and_preserves_unselected_index_entries_after_rollback() -> Result<()>
    {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        cmd(root, &["init", "--initial-branch=main"])?;
        setup(root)?;
        fs::write(root.join("already-staged.txt"), "keep staged\n")?;
        cmd(root, &["add", "--", "already-staged.txt"])?;
        fs::write(root.join("unselected.txt"), "keep untracked\n")?;
        let suffix = "x".repeat(110);
        let paths: Vec<_> = (0..280)
            .map(|i| format!("batch [x] {i:03}-{suffix}.txt"))
            .collect();
        assert!(paths.iter().map(String::len).sum::<usize>() > 32_767);
        for path in &paths {
            fs::write(root.join(path), "selected\n")?;
        }

        let initial = status(root)?;
        let broken_signer = root.join("missing-signer.exe");
        let signing_options = vec![
            "-c".into(),
            "commit.gpgSign=true".into(),
            "-c".into(),
            "gpg.format=openpgp".into(),
            "-c".into(),
            format!("gpg.program={}", broken_signer.display()),
        ];
        assert!(commit_with(&initial, &paths, "Should fail", &signing_options).is_err());
        assert_eq!(cmd(root, &["ls-files"])?, "already-staged.txt");
        assert_eq!(status(root)?, initial);

        commit_with(
            &initial,
            &paths,
            "Selected only",
            &["-c".into(), "commit.gpgSign=false".into()],
        )?;
        let committed = run(
            root,
            &["ls-tree", "-rz", "--name-only", "HEAD"],
            &[0],
            1024 * 1024,
            false,
        )?;
        let expected: Vec<_> = paths.iter().map(|path| path.as_bytes()).collect();
        assert_eq!(
            committed
                .split(|b| *b == 0)
                .filter(|name| !name.is_empty())
                .collect::<Vec<_>>(),
            expected,
        );
        assert_eq!(cmd(root, &["show", ":already-staged.txt"])?, "keep staged");
        let remaining = status(root)?.files;
        assert_eq!(remaining.len(), 2);
        assert!(
            remaining
                .iter()
                .any(|f| f.path == "already-staged.txt" && f.index == 'A')
        );
        assert!(
            remaining
                .iter()
                .any(|f| f.path == "unselected.txt" && f.index == '?')
        );
        Ok(())
    }

    #[test]
    fn reviews_selective_commits_and_fast_forwards_with_a_local_bare_remote() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let base = temp.path();
        let local = base.join("maquina-a");
        let other = base.join("maquina-b");
        let remote = base.join("remoto.git");
        fs::create_dir(&local)?;
        fs::create_dir(&remote)?;
        cmd(&remote, &["init", "--bare", "--initial-branch=main"])?;
        cmd(&local, &["init", "--initial-branch=main"])?;
        setup(&local)?;
        fs::write(local.join("a.txt"), "primeira\n")?;
        let initial = status(&local)?;
        assert!(diff(&initial, "a.txt")?.1.contains("+primeira"));
        commit(&initial, &["a.txt".into()], "Inicial")?;
        cmd(
            &local,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        )?;
        let unpublished = status(&local)?;
        assert_eq!(unpublished.remotes, ["origin"]);
        assert!(unpublished.upstream.is_none());
        assert!(publish(&unpublished, "inexistente").is_err());
        publish(&unpublished, "origin")?;
        assert_eq!(
            status(&local)?.upstream,
            Some(("origin".into(), "refs/heads/main".into()))
        );
        cmd(
            base,
            &["clone", remote.to_str().unwrap(), other.to_str().unwrap()],
        )?;
        setup(&other)?;
        fs::write(local.join("a.txt"), "no stage\n")?;
        cmd(&local, &["add", "--", "a.txt"])?;
        fs::write(local.join("a.txt"), "na pasta\n")?;
        fs::write(local.join("b [1].txt"), "selecionado\n")?;
        let st = status(&local)?;
        let (index, work) = diff(&st, "a.txt")?;
        assert!(index.contains("+no stage") && work.contains("+na pasta"));
        commit(&st, &["b [1].txt".into()], "Apenas b")?;
        assert_eq!(cmd(&local, &["show", "HEAD:a.txt"])?, "primeira");
        assert_eq!(cmd(&local, &["show", ":a.txt"])?, "no stage");
        assert!(std::fs::read_to_string(local.join("a.txt"))?.contains("na pasta"));
        transfer(&status(&local)?, true)?;
        transfer(&status(&other)?, false)?;
        assert_eq!(
            fs::read_to_string(other.join("b [1].txt"))?.trim_end(),
            "selecionado"
        );
        fs::write(other.join("de-b.txt"), "remoto\n")?;
        commit(&status(&other)?, &["de-b.txt".into()], "Alteração de B")?;
        transfer(&status(&other)?, true)?;
        // Git can reject a dirty tree; preserve the pending work before this fast-forward.
        commit(
            &status(&local)?,
            &["a.txt".into()],
            "Alteração independente de A",
        )?;
        assert!(transfer(&status(&local)?, false).is_err());
        assert_eq!(cmd(&local, &["show", "HEAD:a.txt"])?, "na pasta");
        assert!(!local.join("de-b.txt").exists());
        Ok(())
    }
}

fn read_capped(mut stream: impl Read, cap: usize) -> std::io::Result<(Vec<u8>, bool)> {
    let mut result = Vec::new();
    stream
        .by_ref()
        .take(cap as u64 + 1)
        .read_to_end(&mut result)?;
    let too_large = result.len() > cap;
    if too_large {
        result.truncate(cap);
        std::io::copy(&mut stream, &mut std::io::sink())?;
    }
    Ok((result, too_large))
}

pub(super) fn redact(message: &str) -> String {
    static SENSITIVE: OnceLock<regex::Regex> = OnceLock::new();
    let regex = SENSITIVE.get_or_init(|| {
        regex::Regex::new(
            r"(?i)(https?://)[^/\s@]+@|\b(?:gh[pours]_|github_pat_|glpat-)[a-z0-9_-]{12,}",
        )
        .unwrap()
    });
    regex.replace_all(message, "${1}[…]").into_owned()
}

fn git_command() -> Command {
    let mut cmd = Command::new("git");
    cmd.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd
}

fn run(
    root: &Path,
    args: &[&str],
    accepted: &[i32],
    cap: usize,
    truncate: bool,
) -> Result<Vec<u8>> {
    run_with(root, args, accepted, cap, truncate, &[])
}

fn run_with(
    root: &Path,
    args: &[&str],
    accepted: &[i32],
    cap: usize,
    truncate: bool,
    options: &[String],
) -> Result<Vec<u8>> {
    run_with_input(root, args, accepted, cap, truncate, options, None)
}

fn run_with_input(
    root: &Path,
    args: &[&str],
    accepted: &[i32],
    cap: usize,
    truncate: bool,
    options: &[String],
    input: Option<&File>,
) -> Result<Vec<u8>> {
    let mut cmd = git_command();
    if let Some(input) = input {
        let mut reader = input.try_clone()?;
        reader.rewind()?;
        cmd.stdin(reader);
    }
    // Never let a removed .git redirect an operation on the selected worktree to its parent.
    if matches!(
        args.first(),
        Some(&"status" | &"diff" | &"add" | &"rm" | &"commit" | &"merge" | &"pull" | &"push")
    ) {
        cmd.arg("--git-dir=.git");
    }
    // Read operations must not start the repository's file-system monitor or refresh its index.
    if matches!(
        args.first(),
        Some(&"status" | &"diff" | &"rev-parse" | &"branch" | &"remote")
    ) {
        cmd.env("GIT_OPTIONAL_LOCKS", "0")
            .args(["-c", "core.fsmonitor=false"]);
    }
    cmd.current_dir(root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .args(["--no-pager", "--literal-pathspecs", "-c", "color.ui=false"])
        .args(options)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "Never");
    let GitOutput {
        status,
        mut stdout,
        stderr,
        cut,
    } = collect_output(cmd, cap)?;
    if !status.code().is_some_and(|v| accepted.contains(&v)) {
        let message = if stderr.is_empty() { &stdout } else { &stderr };
        bail!(
            "Git ({status}): {}",
            redact(String::from_utf8_lossy(message).trim())
        );
    }
    if cut {
        ensure!(
            truncate,
            "A lista de arquivos do repositório excede o limite de visualização."
        );
        stdout.extend_from_slice(b"\n[... diff truncado ...]\n");
    }
    if matches!(args.first(), Some(&"push" | &"pull" | &"commit")) && !stderr.is_empty() {
        stdout.push(b'\n');
        stdout.extend(stderr);
    }
    Ok(stdout)
}

struct GitOutput {
    status: std::process::ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    cut: bool,
}

fn collect_output(mut cmd: Command, cap: usize) -> Result<GitOutput> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().context(
        "Abrir o Git nesta pasta. Confira se o Git está instalado e se a pasta está disponível.",
    )?;
    let stdout = child.stdout.take().context("Saída Git indisponível")?;
    let stderr = child
        .stderr
        .take()
        .context("Diagnóstico Git indisponível")?;
    let out = std::thread::spawn(move || read_capped(stdout, cap));
    let err = std::thread::spawn(move || read_capped(stderr, 32 * 1024));
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if start.elapsed() > Duration::from_secs(180) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("O Git excedeu três minutos. Confira o repositório antes de tentar novamente.");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let (stdout, cut) = out
        .join()
        .map_err(|_| anyhow::anyhow!("Falha ao ler a saída do Git."))??;
    let (stderr, _) = err
        .join()
        .map_err(|_| anyhow::anyhow!("Falha ao ler o diagnóstico do Git."))??;
    Ok(GitOutput {
        status,
        stdout,
        stderr,
        cut,
    })
}

fn text(root: &Path, args: &[&str], codes: &[i32]) -> Result<String> {
    Ok(String::from_utf8(run(root, args, codes, 8192, false)?)?
        .trim_end_matches(['\n', '\r'])
        .to_owned())
}

pub(super) fn status(folder: &Path) -> Result<Status> {
    status_with(folder, &[])
}

fn status_with(folder: &Path, options: &[String]) -> Result<Status> {
    let root = environment::exact_root(folder)?;
    let branch = text(&root, &["branch", "--show-current"], &[0])?;
    let head = text(
        &root,
        &["rev-parse", "--verify", "--quiet", "HEAD"],
        &[0, 1],
    )?;
    let remote = text(
        &root,
        &["config", "--get", &format!("branch.{branch}.remote")],
        &[0, 1],
    )?;
    let target = text(
        &root,
        &["config", "--get", &format!("branch.{branch}.merge")],
        &[0, 1],
    )?;
    let upstream = if remote.is_empty() || !target.starts_with("refs/heads/") {
        None
    } else {
        Some((remote, target))
    };
    let remotes = text(&root, &["remote"], &[0])?
        .lines()
        .map(str::to_owned)
        .collect();
    let changes = run_with(
        &root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--no-renames",
        ],
        &[0],
        4 * 1024 * 1024,
        false,
        options,
    )?;
    let mut files = Vec::new();
    for record in changes.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        ensure!(
            record.len() > 3 && record[2] == b' ',
            "Formato inesperado no status do Git."
        );
        files.push(FileStatus {
            path: std::str::from_utf8(&record[3..])
                .context("O Git retornou um caminho fora de UTF-8.")?
                .to_owned(),
            index: record[0] as char,
            worktree: record[1] as char,
        });
    }
    let github_target = github::remembered_target(&root);
    let identity_ready = environment::identity_ready(&root)?;
    let merging = git_dir(&root)?.join("MERGE_HEAD").try_exists()?;
    Ok(Status {
        root,
        branch,
        head,
        identity_ready,
        merging,
        upstream,
        remotes,
        github_target,
        files,
    })
}

pub(super) fn diff(repo: &Status, path: &str) -> Result<(String, String)> {
    diff_with(repo, path, &[])
}

fn diff_with(repo: &Status, path: &str, options: &[String]) -> Result<(String, String)> {
    let file = repo
        .files
        .iter()
        .find(|s| s.path == path)
        .context("Arquivo ausente na lista de alterações.")?;
    let mut index = String::new();
    let mut work = String::new();
    let view = |args: &[&str], codes: &[i32]| -> Result<String> {
        Ok(String::from_utf8_lossy(&run_with(
            &repo.root,
            args,
            codes,
            128 * 1024,
            true,
            options,
        )?)
        .into_owned())
    };
    if file.index == '?' {
        work = view(
            &[
                "diff",
                "--no-index",
                "--no-ext-diff",
                "--no-textconv",
                "--",
                "/dev/null",
                path,
            ],
            &[0, 1],
        )?;
    } else {
        if file.index != ' ' {
            index = view(
                &[
                    "diff",
                    "--cached",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--",
                    path,
                ],
                &[0],
            )?;
        }
        if file.worktree != ' ' {
            work = view(
                &["diff", "--no-ext-diff", "--no-textconv", "--", path],
                &[0],
            )?;
        }
    }
    Ok((index, work))
}

fn current(expected: &Status) -> Result<()> {
    current_with(expected, &[])
}

fn current_with(expected: &Status, options: &[String]) -> Result<()> {
    ensure!(
        status_with(&expected.root, options)? == *expected,
        "O estado do Git mudou. Atualize o painel antes de confirmar."
    );
    Ok(())
}

fn git_dir(root: &Path) -> Result<PathBuf> {
    Ok(text(root, &["rev-parse", "--absolute-git-dir"], &[0])?.into())
}

fn merge_in_progress(repo: &Status) -> Result<bool> {
    Ok(git_dir(&repo.root)?.join("MERGE_HEAD").try_exists()?)
}

fn require_idle(repo: &Status) -> Result<()> {
    let git_dir = git_dir(&repo.root)?;
    for operation in [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-merge",
        "rebase-apply",
        "sequencer",
    ] {
        ensure!(
            !git_dir.join(operation).try_exists()?,
            "Conclua a operação Git em andamento antes de iniciar outra."
        );
    }
    Ok(())
}

pub(super) fn mark_resolved(repo: &Status, path: &str) -> Result<String> {
    current(repo)?;
    ensure!(
        repo.merging && repo.files.iter().any(|f| f.path == path && f.conflicted()),
        "O arquivo não está mais em conflito."
    );
    run(&repo.root, &["add", "--", path], &[0], 8192, false)?;
    Ok(format!("Arquivo marcado como resolvido: {path}"))
}

pub(super) fn finish_merge(repo: &Status, abort: bool) -> Result<String> {
    current(repo)?;
    ensure!(repo.merging, "A integração já foi encerrada.");
    if abort {
        run(&repo.root, &["merge", "--abort"], &[0], 8192, false)?;
        return Ok("Merge cancelado.".into());
    }
    ensure!(
        repo.can_finish_merge(),
        "Resolva os conflitos e marque os arquivos resolvidos antes de concluir."
    );
    run(&repo.root, &["commit", "--no-edit"], &[0], 32768, true)?;
    Ok("Merge concluído. Revise o push para publicar o histórico combinado.".into())
}

pub(super) fn commit(repo: &Status, paths: &[String], message: &str) -> Result<String> {
    commit_with(repo, paths, message, &[])
}

// Git reads a literal NUL-separated list on stdin, independent of the system's command-line limit.
fn path_list<'a>(paths: impl Iterator<Item = &'a str>) -> Result<File> {
    let file = tempfile::tempfile().context("Preparar a lista de arquivos do Git.")?;
    let mut writer = BufWriter::new(&file);
    for path in paths {
        writer.write_all(path.as_bytes())?;
        writer.write_all(&[0])?;
    }
    writer.flush()?;
    drop(writer);
    Ok(file)
}

fn commit_with(
    repo: &Status,
    paths: &[String],
    message: &str,
    options: &[String],
) -> Result<String> {
    ensure!(
        !paths.is_empty() && !message.trim().is_empty(),
        "Selecione arquivos e escreva a mensagem."
    );
    ensure!(
        !repo.branch.is_empty(),
        "Faça checkout de um branch antes de criar o commit."
    );
    current_with(repo, options)?;
    ensure!(
        repo.identity_ready,
        "Configure o nome e o e-mail do autor na aba Git antes de criar o commit."
    );
    require_idle(repo)?;
    let status_by_path: HashMap<_, _> = repo
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.index))
        .collect();
    let mut untracked = Vec::new();
    for path in paths {
        let index = status_by_path
            .get(path.as_str())
            .context("A seleção inclui um caminho que não aparece no status.")?;
        if *index == '?' {
            untracked.push(path.as_str());
        }
    }
    let selected = path_list(paths.iter().map(String::as_str))?;
    let new_paths = if untracked.is_empty() {
        None
    } else {
        Some(path_list(untracked.into_iter())?)
    };
    let run_selection = |args: &[&str], input: &File| {
        let mut command = args.to_vec();
        command.extend(["--pathspec-from-file=-", "--pathspec-file-nul"]);
        run_with_input(
            &repo.root,
            &command,
            &[0],
            32768,
            true,
            options,
            Some(input),
        )
    };
    if let Some(new_paths) = &new_paths {
        run_selection(&["add", "--intent-to-add"], new_paths)?;
    }
    let output = run_selection(&["commit", "--only", "-m", message.trim()], &selected);
    if output.is_err()
        && let Some(new_paths) = &new_paths
    {
        run_selection(
            &["rm", "--cached", "--ignore-unmatch", "--force"],
            new_paths,
        )
        .context("Falha ao remover a marca de inclusão dos novos arquivos. Confira o stage.")?;
    }
    let output = output.context("Falha no commit. Confira a seleção e a identidade do Git.")?;
    Ok(redact(String::from_utf8_lossy(&output).trim()))
}

pub(super) fn transfer(repo: &Status, push: bool) -> Result<String> {
    current(repo)?;
    let (remote, target) = repo
        .upstream
        .as_ref()
        .context("O branch não tem upstream configurado.")?;
    let refspec = format!("HEAD:{target}");
    let args = if push {
        vec![
            "push",
            "--no-follow-tags",
            "--recurse-submodules=no",
            "--",
            remote.as_str(),
            &refspec,
        ]
    } else {
        vec![
            "pull",
            "--ff-only",
            "--no-rebase",
            "--no-autostash",
            "--recurse-submodules=no",
            "--",
            remote.as_str(),
            target.as_str(),
        ]
    };
    let output = run(&repo.root, &args, &[0], 32768, true)?;
    Ok(redact(String::from_utf8_lossy(&output).trim()))
}

pub(super) fn publish(repo: &Status, remote: &str) -> Result<String> {
    ensure!(
        repo.upstream.is_none() && !repo.branch.is_empty() && !repo.head.is_empty(),
        "Selecione um branch local com ao menos um commit e sem upstream."
    );
    ensure!(
        repo.remotes.iter().any(|value| value == remote),
        "Selecione um remoto configurado neste repositório."
    );
    current(repo)?;
    let full = format!("refs/heads/{}", repo.branch);
    run(&repo.root, &["check-ref-format", &full], &[0], 1024, false)?;
    let exact = format!("{full}:{full}");
    let args = [
        "push",
        "--set-upstream",
        "--no-follow-tags",
        "--recurse-submodules=no",
        "--",
        remote,
        &exact,
    ];
    let output = run(&repo.root, &args, &[0], 32768, true)?;
    Ok(redact(String::from_utf8_lossy(&output).trim()))
}
