use super::{Status, collect_output, current_with, git_command, run, text};
use crate::cloud::GithubAccount;
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::Url;
use std::{fs, path::Path, process::Command};

const TARGET_KEY: &str = "hub.githubTarget";

fn repository_url(owner: &str, name: &str) -> Result<Url> {
    ensure!(
        !owner.is_empty()
            && owner.len() <= 100
            && owner
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            && !name.is_empty()
            && name.len() <= 100
            && name != "."
            && name != ".."
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)),
        "Escolha um repositório válido da conta GitHub."
    );
    Ok(Url::parse(&format!(
        "https://github.com/{owner}/{name}.git"
    ))?)
}

pub(super) fn remembered_target(root: &Path) -> Option<(String, String, String)> {
    let value = text(
        root,
        &["config", "--local", "--no-includes", "--get", TARGET_KEY],
        &[0, 1],
    )
    .ok()?;
    let target: (String, String, String) = serde_json::from_str(&value).ok()?;
    repository_url(&target.0, &target.1).ok()?;
    if target.2.is_empty() || target.2.chars().any(char::is_control) {
        return None;
    }
    Some(target)
}

fn isolated_command(directory: &Path) -> Command {
    let mut cmd = git_command();
    // The authenticated transport reads a fresh bare repository. Source config, remotes,
    // hooks, Git URL rewrites and credential helpers must never receive this account token.
    for (key, _) in std::env::vars_os() {
        let upper = key.to_string_lossy().to_ascii_uppercase();
        if upper.starts_with("GIT_")
            || upper.starts_with("GCM_")
            || matches!(upper.as_str(), "SSLKEYLOGFILE" | "CURL_VERBOSE")
        {
            cmd.env_remove(key);
        }
    }
    cmd.current_dir(directory)
        .args([
            "--git-dir=.",
            "--no-pager",
            "-c",
            "credential.helper=",
            "-c",
            "http.followRedirects=false",
        ])
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", directory.join("hub-empty.gitconfig"))
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C");
    #[cfg(windows)]
    cmd.args(["-c", "http.sslBackend=schannel"]);
    cmd
}

pub(super) fn publish_snapshot_with(
    repo: &Status,
    url: &Url,
    branch: &str,
    token: &str,
    options: &[String],
) -> Result<()> {
    let (target, format) = validate_transfer(repo, branch)?;
    current_with(repo, options)?;
    let objects = objects_path(repo)?;
    let temp = prepare_transport(format)?;
    // Use a read-only alternate rather than copying the project's objects.
    fs::write(
        temp.path().join("objects/info/alternates"),
        format!("{objects}\n"),
    )?;
    let shallow = git_path(repo, "shallow")?;
    if shallow.try_exists()? {
        fs::copy(shallow, temp.path().join("shallow"))?;
    }
    let mut push = authenticated_command(temp.path(), url, token);
    push.args([
        "push",
        "--porcelain",
        "--no-follow-tags",
        "--recurse-submodules=no",
        "--",
        url.as_str(),
        &format!("{}:{target}", repo.head),
    ]);
    let result = collect_output(push, 32768)?;
    if !result.status.success() {
        // Raw authenticated output is deliberately not surfaced.
        let detail = format!(
            "{} {}",
            String::from_utf8_lossy(&result.stderr),
            String::from_utf8_lossy(&result.stdout)
        )
        .to_ascii_lowercase();
        if detail.contains("non-fast-forward") || detail.contains("fetch first") {
            bail!(
                "O branch do GitHub tem commits que faltam no branch local. Use Integrar do GitHub para trazê-los antes de tentar o push novamente."
            );
        }
        if detail.contains("403")
            || detail.contains("401")
            || detail.contains("authentication")
            || detail.contains("repository not found")
        {
            bail!(
                "Confira se a conta conectada tem acesso de escrita ao repositório e autorização da organização."
            );
        }
        if detail.contains("protected branch")
            || detail.contains("repository rule")
            || detail.contains("gh013")
        {
            bail!(
                "Uma regra do GitHub impediu a publicação. Use um branch permitido e abra um pull request."
            );
        }
        if detail.contains("lfs") {
            bail!(
                "O envio exige objetos Git LFS. Use o Git LFS da pasta do projeto para enviá-los."
            );
        }
        if detail.contains("shallow")
            || detail.contains("missing")
            || detail.contains("could not read")
        {
            bail!(
                "O histórico local está incompleto. Busque os objetos que faltam no clone e tente novamente."
            );
        }
        bail!(
            "O Git não conseguiu publicar. Confira a conexão, o acesso ao repositório e as regras do branch."
        );
    }
    Ok(())
}

fn validate_transfer(repo: &Status, branch: &str) -> Result<(String, &'static str)> {
    ensure!(
        !repo.branch.is_empty() && !repo.head.is_empty(),
        "Selecione um branch local com pelo menos um commit."
    );
    let format = match repo.head.len() {
        40 => "sha1",
        64 => "sha256",
        _ => bail!("O identificador do commit é inválido."),
    };
    ensure!(
        repo.head.bytes().all(|b| b.is_ascii_hexdigit()),
        "O identificador do commit é inválido."
    );
    ensure!(
        !branch.starts_with('-') && !branch.is_empty() && branch != "HEAD",
        "Informe um nome de branch válido para o destino."
    );
    let target = format!("refs/heads/{branch}");
    text(&repo.root, &["check-ref-format", &target], &[0])
        .context("Nome de branch de destino inválido.")?;
    Ok((target, format))
}

fn objects_path(repo: &Status) -> Result<String> {
    let objects = text(
        &repo.root,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "objects",
        ],
        &[0],
    )?;
    ensure!(
        Path::new(&objects).is_absolute() && !objects.contains(['\r', '\n']),
        "Diretório de objetos Git inválido."
    );
    Ok(objects)
}

fn git_path(repo: &Status, name: &str) -> Result<std::path::PathBuf> {
    Ok(text(
        &repo.root,
        &["rev-parse", "--path-format=absolute", "--git-path", name],
        &[0],
    )?
    .into())
}

fn prepare_transport(format: &str) -> Result<tempfile::TempDir> {
    let temp = tempfile::tempdir().context("Preparar conexão GitHub")?;
    fs::write(temp.path().join("hub-empty.gitconfig"), "")?;
    let mut init = isolated_command(temp.path());
    init.args([
        "init",
        "--bare",
        "--template=",
        &format!("--object-format={format}"),
    ]);
    ensure!(
        collect_output(init, 8192)?.status.success(),
        "O Git não conseguiu preparar a transferência."
    );
    Ok(temp)
}

fn authenticated_command(directory: &Path, url: &Url, token: &str) -> Command {
    let mut command = isolated_command(directory);
    let header_option = format!(
        "--config-env=http.{}.extraHeader=HUB_GITHUB_HTTP_HEADER",
        url.as_str()
    );
    let basic = STANDARD.encode(format!("x-access-token:{token}"));
    command
        .env("GIT_ALLOW_PROTOCOL", url.scheme())
        .env(
            "HUB_GITHUB_HTTP_HEADER",
            format!("Authorization: Basic {basic}"),
        )
        .arg(header_option);
    command
}

pub(crate) fn integrate_github(
    repo: &Status,
    owner: &str,
    repository: &str,
    branch: &str,
    account: &GithubAccount,
    allow_unrelated: bool,
) -> Result<String> {
    let url = repository_url(owner, repository)?;
    let token = crate::cloud_oauth::github_token(&account.marker)?
        .context("Entre com GitHub para integrar este branch.")?;
    integrate_snapshot(repo, &url, branch, &token, allow_unrelated)
}

fn integrate_snapshot(
    repo: &Status,
    url: &Url,
    branch: &str,
    token: &str,
    allow_unrelated: bool,
) -> Result<String> {
    let (target, format) = validate_transfer(repo, branch)?;
    let check = || -> Result<()> {
        current_with(repo, &[])?;
        super::require_idle(repo)?;
        ensure!(
            repo.files.is_empty(),
            "Conclua o commit das alterações locais antes de integrar o branch do GitHub."
        );
        Ok(())
    };
    check()?;
    ensure!(
        !git_path(repo, "shallow")?.try_exists()?,
        "O clone tem histórico parcial. Complete o histórico do Git (fetch --unshallow) antes de integrar."
    );

    let temp = prepare_transport(format)?;
    let objects = objects_path(repo)?;
    let incoming_ref = "refs/heads/hub-incoming";
    // The network process writes objects only. Its refs and config stay in the isolated
    // repository and the account token never reaches the project's Git commands.
    let mut fetch = authenticated_command(temp.path(), url, token);
    fetch.env("GIT_OBJECT_DIRECTORY", &objects).args([
        "fetch",
        "--no-tags",
        "--no-recurse-submodules",
        "--no-auto-maintenance",
        "--no-write-fetch-head",
        "--",
        url.as_str(),
        &format!("{target}:{incoming_ref}"),
    ]);
    let result = collect_output(fetch, 8192)?;
    if !result.status.success() {
        let detail = String::from_utf8_lossy(&result.stderr);
        ensure!(
            !detail.contains("couldn't find remote ref"),
            "O branch não existe no GitHub. Confira o nome do destino antes de integrar."
        );
        bail!(
            "Não foi possível buscar o branch. Confira a conexão e o acesso ao repositório no GitHub."
        );
    }
    let mut identify = isolated_command(temp.path());
    identify
        .env("GIT_OBJECT_DIRECTORY", &objects)
        .args(["rev-parse", "--verify", incoming_ref]);
    let resolved = collect_output(identify, 1024)?;
    let incoming = std::str::from_utf8(&resolved.stdout)?.trim();
    ensure!(
        resolved.status.success()
            && incoming.len() == repo.head.len()
            && incoming.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "O Git não conseguiu identificar o commit recebido."
    );
    check()?;
    let base = text(&repo.root, &["merge-base", &repo.head, incoming], &[0, 1])?;
    ensure!(
        allow_unrelated || !base.is_empty(),
        "Os dois históricos foram iniciados separadamente. Se são do mesmo projeto, reabra Integrar do GitHub e marque Juntar históricos iniciados separadamente."
    );

    let message = format!("Integra branch {branch} do GitHub");
    let mut args = vec![
        "merge",
        "--ff",
        "--no-edit",
        "--no-autostash",
        "--no-overwrite-ignore",
    ];
    if allow_unrelated {
        args.push("--allow-unrelated-histories");
    }
    args.extend(["-m", &message, "--", incoming]);
    let applied = run(&repo.root, &args, &[0], 32768, true);
    if applied.is_err() && super::merge_in_progress(repo)? {
        bail!(
            "O Git encontrou conflitos. Resolva os arquivos indicados e conclua o merge antes de tentar o push novamente."
        );
    }
    applied?;
    if base == incoming {
        Ok("O branch local já contém os commits do GitHub.".into())
    } else {
        Ok(
            "Commits do GitHub integrados. Revise o push para publicar o histórico combinado."
                .into(),
        )
    }
}

pub(super) fn publish_saved(
    repo: &Status,
    owner: &str,
    repository: &str,
    target_branch: &str,
    account: &GithubAccount,
    options: &[String],
) -> Result<()> {
    let url = repository_url(owner, repository)?;
    let token = crate::cloud_oauth::github_token(&account.marker)?
        .context("Entre com GitHub para publicar este projeto.")?;
    publish_snapshot_with(repo, &url, target_branch, &token, options)
}

#[cfg(test)]
fn publish_snapshot(repo: &Status, url: &Url, branch: &str, token: &str) -> Result<()> {
    publish_snapshot_with(repo, url, branch, token, &[])
}

pub(crate) fn publish_github(
    repo: &Status,
    owner: &str,
    repository: &str,
    target_branch: &str,
    account: &GithubAccount,
) -> Result<String> {
    publish_saved(repo, owner, repository, target_branch, account, &[])?;
    let message = format!(
        "{} → {owner}/{repository} · {target_branch}",
        &repo.head[..12]
    );
    if remember_target(&repo.root, owner, repository, target_branch).is_err() {
        return Ok(format!(
            "{message}\nPublicado. Não foi possível lembrar este destino no clone."
        ));
    }
    Ok(message)
}

fn remember_target(root: &Path, owner: &str, repo: &str, branch: &str) -> Result<()> {
    let target = serde_json::to_string(&(owner, repo, branch))?;
    text(
        root,
        &["config", "--local", "--replace-all", TARGET_KEY, &target],
        &[0],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::status;
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
    };

    fn commit_file(root: &Path, value: &str) -> Result<Status> {
        fs::write(root.join("example.txt"), value)?;
        text(root, &["add", "--", "example.txt"], &[0])?;
        text(root, &["commit", "-m", value], &[0])?;
        status(root)
    }

    fn init(root: &Path) -> Result<()> {
        fs::create_dir(root)?;
        text(root, &["init", "--initial-branch=main"], &[0])?;
        text(root, &["config", "user.name", "Hub Example"], &[0])?;
        text(
            root,
            &["config", "user.email", "test@example.invalid"],
            &[0],
        )?;
        Ok(())
    }

    #[test]
    fn project_push_targets_the_reviewed_commit_and_keeps_existing_upstream() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let source = temp.path().join("pasta; projeto");
        let destination = temp.path().join("chosen.git");
        let existing = temp.path().join("existing.git");
        for folder in [&destination, &existing] {
            fs::create_dir(folder)?;
            text(folder, &["init", "--bare", "--initial-branch=main"], &[0])?;
        }
        init(&source)?;
        let first = commit_file(&source, "initial")?;
        let chosen_url = Url::from_directory_path(&destination).unwrap();
        publish_snapshot(&first, &chosen_url, "release/stable", "synthetic")?;
        assert_eq!(
            text(
                &destination,
                &["rev-parse", "refs/heads/release/stable"],
                &[0]
            )?,
            first.head
        );
        let after = status(&source)?;
        assert!(after.upstream.is_none() && after.remotes.is_empty());

        let existing_url = Url::from_directory_path(&existing).unwrap();
        text(
            &source,
            &["remote", "add", "origin", existing_url.as_str()],
            &[0],
        )?;
        super::super::publish(&status(&source)?, "origin")?;
        text(
            &source,
            &[
                "remote",
                "set-url",
                "--push",
                "origin",
                existing_url.as_str(),
            ],
            &[0],
        )?;
        text(
            &source,
            &[
                "config",
                &format!("url.{}.pushInsteadOf", existing_url),
                chosen_url.as_str(),
            ],
            &[0],
        )?;
        let second = commit_file(&source, "second")?;
        assert!(publish_snapshot(&first, &chosen_url, "release/stable", "synthetic").is_err());
        for branch in ["", "HEAD", "-f", "refs..main", "other:target"] {
            assert!(publish_snapshot(&second, &chosen_url, branch, "synthetic").is_err());
        }
        publish_snapshot(&second, &chosen_url, "release/stable", "synthetic")?;
        remember_target(&source, "Example", "demo", "release/stable")?;
        let after = status(&source)?;
        assert_eq!(
            after.github_target,
            Some(("Example".into(), "demo".into(), "release/stable".into()))
        );
        assert_eq!(after.upstream, second.upstream);
        assert_eq!(after.remotes, ["origin"]);
        assert_eq!(
            text(
                &destination,
                &["rev-parse", "refs/heads/release/stable"],
                &[0]
            )?,
            second.head
        );
        assert_eq!(
            text(&existing, &["rev-parse", "refs/heads/main"], &[0])?,
            first.head
        );
        assert_eq!(
            text(&existing, &["branch", "--list", "release/stable"], &[0])?,
            ""
        );
        text(&source, &["checkout", "-b", "another", &first.head], &[0])?;
        let diverged = commit_file(&source, "independent")?;
        assert!(
            publish_snapshot(&diverged, &chosen_url, "release/stable", "synthetic")
                .unwrap_err()
                .to_string()
                .contains("commits")
        );
        assert_eq!(
            text(
                &destination,
                &["rev-parse", "refs/heads/release/stable"],
                &[0]
            )?,
            second.head
        );
        Ok(())
    }

    #[test]
    fn integrates_the_selected_branch_from_a_separate_history_before_push() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let local = temp.path().join("local");
        let other = temp.path().join("other");
        let remote = temp.path().join("remote.git");
        init(&local)?;
        init(&other)?;
        fs::create_dir(&remote)?;
        text(&remote, &["init", "--bare"], &[0])?;
        let url = Url::from_directory_path(&remote).unwrap();
        let remote_commit = commit_file(&other, "remote README")?;
        publish_snapshot(&remote_commit, &url, "release/v1", "synthetic")?;
        let before = commit_file(&local, "local README")?;
        assert!(publish_snapshot(&before, &url, "release/v1", "synthetic").is_err());
        assert!(
            integrate_snapshot(&before, &url, "release/v1", "synthetic", false)
                .unwrap_err()
                .to_string()
                .contains("separadamente")
        );
        assert_eq!(status(&local)?, before);
        assert!(
            integrate_snapshot(&before, &url, "release/v1", "synthetic", true)
                .unwrap_err()
                .to_string()
                .contains("conflitos")
        );
        let merge = status(&local)?;
        assert!(merge.merging && !merge.can_finish_merge() && merge.files[0].conflicted());
        super::super::finish_merge(&merge, true)?;
        assert_eq!(status(&local)?, before);
        assert!(integrate_snapshot(&before, &url, "release/v1", "synthetic", true).is_err());
        fs::write(local.join("example.txt"), "both contents")?;
        super::super::mark_resolved(&status(&local)?, "example.txt")?;
        super::super::finish_merge(&status(&local)?, false)?;
        let after = status(&local)?;
        assert!(!after.merging && after.files.is_empty() && after.remotes.is_empty());
        assert_eq!(text(&local, &["rev-parse", "HEAD^1"], &[0])?, before.head);
        assert_eq!(
            text(&local, &["rev-parse", "HEAD^2"], &[0])?,
            remote_commit.head
        );
        publish_snapshot(&after, &url, "release/v1", "synthetic")?;
        assert_eq!(
            text(&remote, &["rev-parse", "refs/heads/release/v1"], &[0])?,
            after.head
        );
        let update = commit_file(&local, "next change")?;
        publish_snapshot(&update, &url, "release/v1", "synthetic")?;
        integrate_snapshot(&status(&other)?, &url, "release/v1", "synthetic", false)?;
        assert_eq!(status(&other)?.head, update.head);
        Ok(())
    }

    #[test]
    fn project_transport_authenticates_only_the_selected_url_and_declines_redirects() -> Result<()>
    {
        for (owner, name) in [
            ("../example", "repo"),
            ("actor", "../other"),
            ("actor", "repo?q"),
            ("actor", "repo.git@bad.host"),
            ("actor", ".."),
        ] {
            assert!(repository_url(owner, name).is_err());
        }
        assert_eq!(
            repository_url("owner-org", "game_engine.v2")?.as_str(),
            "https://github.com/owner-org/game_engine.v2.git"
        );
        let temp = tempfile::tempdir()?;
        let source = temp.path().join("source");
        init(&source)?;
        let state = commit_file(&source, "synthetic")?;
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let next = TcpListener::bind(("127.0.0.1", 0))?;
        next.set_nonblocking(true)?;
        let redirect = format!("http://{}/new", next.local_addr()?);
        let first = Url::parse(&format!(
            "http://{}/example/code.git",
            listener.local_addr()?
        ))?;
        listener.set_nonblocking(true)?;
        let server = std::thread::spawn(move || -> Result<()> {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        ensure!(
                            std::time::Instant::now() < deadline,
                            "Git did not contact the local fixture."
                        );
                        std::thread::sleep(std::time::Duration::from_millis(15));
                    }
                    Err(e) => return Err(e.into()),
                }
            };
            stream.set_nonblocking(false)?;
            stream.set_read_timeout(Some(std::time::Duration::from_secs(5)))?;
            let mut reader = BufReader::new(stream.try_clone()?);
            let mut line = String::new();
            reader.read_line(&mut line)?;
            ensure!(line.starts_with("GET /example/code.git/info/refs?service=git-receive-pack "));
            let expected = format!(
                "Authorization: Basic {}",
                STANDARD.encode("x-access-token:synthetic")
            );
            let mut auth = false;
            loop {
                line.clear();
                let n = reader.read_line(&mut line)?;
                if n == 0 || line == "\r\n" {
                    break;
                }
                auth |= line.trim().eq_ignore_ascii_case(&expected);
            }
            write!(
                stream,
                "HTTP/1.1 302 Found\r\nLocation: {redirect}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )?;
            ensure!(auth, "missing account-scoped Authorization header");
            Ok(())
        });
        assert!(publish_snapshot(&state, &first, "main", "synthetic").is_err());
        server.join().unwrap()?;
        assert!(next.accept().is_err());
        Ok(())
    }
}
