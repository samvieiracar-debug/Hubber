use super::{Status, run, status, text};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub(crate) enum Environment {
    Uninitialized { parent: Option<PathBuf> },
    Repository(Status),
}

// symlink_metadata also sees a broken .git link. Do not offer to initialize over it.
fn has_marker(folder: &Path) -> Result<bool> {
    match fs::symlink_metadata(folder.join(".git")) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).context("Não foi possível verificar o .git na pasta de código."),
    }
}

pub(super) fn exact_root(folder: &Path) -> Result<PathBuf> {
    ensure!(
        has_marker(folder)?,
        "Esta pasta ainda não contém um repositório Git."
    );
    let root = PathBuf::from(
        text(folder, &["rev-parse", "--show-toplevel"], &[0]).context(
            "Existe um .git nesta pasta, mas o Git não conseguiu abrir a árvore de trabalho.",
        )?,
    );
    ensure!(
        folder.canonicalize()? == root.canonicalize()?,
        "A raiz deste repositório Git é diferente da pasta de código selecionada."
    );
    Ok(root)
}

pub(super) fn identity_ready(folder: &Path) -> Result<bool> {
    for id in ["GIT_AUTHOR_IDENT", "GIT_COMMITTER_IDENT"] {
        if text(
            folder,
            &["-c", "user.useConfigOnly=true", "var", id],
            &[0, 128],
        )?
        .is_empty()
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn inspect_location(folder: &Path) -> Result<Option<PathBuf>> {
    ensure!(
        folder.is_absolute() && folder.is_dir(),
        "Selecione uma pasta de código existente e acessível."
    );
    // Probe the executable independently to distinguish an absent Git from an empty folder.
    text(folder, &["--version"], &[0])
        .context("Git indisponível. Instale o Git e confira se ele está no PATH do Hub.")?;
    let info = text(
        folder,
        &[
            "rev-parse",
            "--is-inside-git-dir",
            "--is-bare-repository",
            "--show-toplevel",
        ],
        &[0, 128],
    )?;
    let mut lines = info.lines();
    let administrative = lines.next() == Some("true");
    let bare = lines.next() == Some("true");
    ensure!(
        !bare,
        "Esta pasta pertence a um repositório bare. Selecione uma pasta de trabalho para editar e criar commits."
    );
    ensure!(
        !administrative
            && !folder.components().any(|p| p
                .as_os_str()
                .eq_ignore_ascii_case(std::ffi::OsStr::new(".git"))),
        "Esta é uma pasta interna de metadados Git. Selecione a pasta de código do projeto."
    );
    Ok(lines.next().map(PathBuf::from))
}

pub(crate) fn inspect_environment(folder: &Path) -> Result<Environment> {
    let discovered = inspect_location(folder)?;
    if has_marker(folder)? {
        return Ok(Environment::Repository(status(folder)?));
    }
    Ok(Environment::Uninitialized { parent: discovered })
}

pub(crate) fn initialize_repository(folder: &Path, branch: &str) -> Result<()> {
    ensure!(
        crate::cloud::project_code::valid_branch(branch),
        "Informe um nome de branch Git válido."
    );
    inspect_location(folder)?;
    ensure!(
        !has_marker(folder)?,
        "O .git já existe nesta pasta. Atualize o painel para conferir o repositório."
    );
    // Prepare in the same filesystem. Until rename succeeds, no partial repository is exposed.
    let staging = tempfile::Builder::new()
        .prefix(".hub-git-")
        .tempdir_in(folder)
        .context("Criar o ambiente Git temporário na pasta selecionada.")?;
    text(
        staging.path(),
        &[
            "init",
            "--template=",
            &format!("--initial-branch={branch}"),
            ".",
        ],
        &[0],
    )
    .context("Preparar o repositório com o Git instalado.")?;
    ensure!(
        !has_marker(folder)?,
        "Outro processo já preparou o repositório. Atualize a aba Git."
    );
    fs::rename(staging.path().join(".git"), folder.join(".git"))
        .context("Concluir a criação do .git na pasta selecionada.")?;
    Ok(())
}

pub(crate) fn set_identity(folder: &Path, name: &str, email: &str) -> Result<()> {
    let root = exact_root(folder)?;
    let name = name.trim();
    let email = email.trim();
    ensure!(
        !name.is_empty()
            && name.len() <= 256
            && !name.contains(['<', '>'])
            && !name.chars().any(char::is_control),
        "Informe o nome que deve aparecer nos commits."
    );
    ensure!(
        email.len() <= 320
            && !email.contains(['<', '>'])
            && !email.chars().any(|c| c.is_control() || c.is_whitespace())
            && email
                .split_once('@')
                .is_some_and(|(local, domain)| !local.is_empty()
                    && !domain.is_empty()
                    && !domain.contains('@')),
        "Informe um e-mail de autor válido."
    );
    let worktree_config = text(
        &root,
        &[
            "--git-dir=.git",
            "config",
            "--bool",
            "--get",
            "extensions.worktreeConfig",
        ],
        &[0, 1],
    )? == "true";
    let file = if worktree_config {
        "config.worktree"
    } else {
        "config"
    };
    let config = PathBuf::from(text(
        &root,
        &[
            "--git-dir=.git",
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            file,
        ],
        &[0],
    )?);
    // Acquire the same lock used by 'git config'. Commit the pair of fields together.
    let lock = config.with_file_name(format!("{file}.lock"));
    let mut pending = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&lock)
        .context("A configuração local do Git está ocupada ou sem permissão de escrita.")?;
    let outcome = (|| -> Result<()> {
        match fs::symlink_metadata(&config) {
            Ok(meta) if meta.file_type().is_file() => {
                std::io::copy(&mut fs::File::open(&config)?, &mut pending)?;
                pending.set_permissions(meta.permissions())?;
            }
            Ok(_) => bail!("O arquivo de configuração local não é um arquivo regular."),
            Err(e) if e.kind() == ErrorKind::NotFound && worktree_config => (),
            Err(e) => return Err(e.into()),
        }
        drop(pending);
        let target = lock
            .to_str()
            .context("Caminho da configuração Git inválido.")?;
        for (key, value) in [("user.name", name), ("user.email", email)] {
            run(
                &root,
                &["config", "--file", target, "--replace-all", key, value],
                &[0],
                8192,
                false,
            )?;
        }
        fs::rename(&lock, &config).context("Salvar a identidade na configuração local do Git.")?;
        Ok(())
    })();
    if outcome.is_err() {
        let _ = fs::remove_file(lock);
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git_tools::commit;

    #[test]
    fn missing_child_initializes_in_place_and_keeps_parent_and_source() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let outer = temp.path().join("parent");
        let child = outer.join("meu projeto");
        fs::create_dir_all(&child)?;
        initialize_repository(&outer, "trunk")?;
        set_identity(&outer, "Parent", "parent@example.invalid")?;
        fs::write(outer.join("parent.txt"), "parent")?;
        commit(&status(&outer)?, &["parent.txt".to_owned()], "parent")?;
        let parent_head = status(&outer)?.head;
        fs::write(child.join("src.txt"), "original")?;
        let Environment::Uninitialized {
            parent: Some(discovered),
        } = inspect_environment(&child)?
        else {
            bail!("expected a new folder inside a parent repo")
        };
        assert_eq!(discovered.canonicalize()?, outer.canonicalize()?);
        assert!(status(&child).is_err());
        assert!(initialize_repository(&child, "../bad").is_err());
        assert!(!child.join(".git").exists());
        initialize_repository(&child, "feature/start")?;
        let Environment::Repository(repo) = inspect_environment(&child)? else {
            bail!("expected a repository")
        };
        assert_eq!(repo.branch, "feature/start");
        assert!(repo.head.is_empty() && repo.remotes.is_empty());
        assert!(initialize_repository(&child, "other").is_err());
        assert_eq!(fs::read_to_string(child.join("src.txt"))?, "original");
        assert_eq!(status(&outer)?.head, parent_head);
        assert_eq!(
            text(
                &outer,
                &["status", "--porcelain", "--untracked-files=no"],
                &[0]
            )?,
            ""
        );
        Ok(())
    }

    #[test]
    fn malformed_marker_bare_and_internal_directories_cannot_be_initialized() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        let bare = dir.join("objects.git");
        fs::create_dir(&bare)?;
        text(&bare, &["init", "--bare", "--template="], &[0])?;
        assert!(inspect_environment(&bare).is_err());
        assert!(initialize_repository(&bare, "main").is_err());
        let broken = dir.join("broken");
        fs::create_dir(&broken)?;
        fs::write(broken.join(".git"), "gitdir: missing")?;
        assert!(inspect_environment(&broken).is_err());
        assert!(initialize_repository(&broken, "main").is_err());
        assert_eq!(fs::read_to_string(broken.join(".git"))?, "gitdir: missing");
        let valid = dir.join("valid");
        fs::create_dir(&valid)?;
        initialize_repository(&valid, "main")?;
        assert!(inspect_environment(&valid.join(".git").join("refs")).is_err());
        assert!(inspect_environment(&dir.join("not-here")).is_err());
        Ok(())
    }

    #[test]
    fn identity_gate_precedes_staging_and_repository_config_is_updated_as_a_pair() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        initialize_repository(dir, "main")?;
        // Override any identity inherited from the host to exercise a new user's setup.
        text(dir, &["config", "--local", "user.name", ""], &[0])?;
        text(dir, &["config", "--local", "user.email", ""], &[0])?;
        fs::write(dir.join("a.txt"), "a")?;
        let repo = status(dir)?;
        assert!(!repo.identity_ready);
        assert!(commit(&repo, &["a.txt".to_owned()], "initial").is_err());
        assert_eq!(text(dir, &["ls-files"], &[0])?, "");
        assert!(set_identity(dir, "Alice", "invalid").is_err());
        assert_eq!(text(dir, &["config", "--local", "user.name"], &[0])?, "");
        let lock = dir.join(".git").join("config.lock");
        fs::write(&lock, "other process")?;
        assert!(set_identity(dir, "Alice", "a@example.invalid").is_err());
        assert_eq!(fs::read_to_string(&lock)?, "other process");
        fs::remove_file(lock)?;
        set_identity(dir, "Alice", "a@example.invalid")?;
        let repo = status(dir)?;
        assert!(repo.identity_ready);
        commit(&repo, &["a.txt".to_owned()], "initial")?;
        assert_eq!(
            text(dir, &["log", "-1", "--format=%an <%ae>"], &[0])?,
            "Alice <a@example.invalid>"
        );
        Ok(())
    }

    #[test]
    fn linked_worktree_accepts_a_gitfile_and_commits_to_its_own_branch() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let base = temp.path().join("base");
        let linked = temp.path().join("linked");
        fs::create_dir(&base)?;
        initialize_repository(&base, "main")?;
        set_identity(&base, "Base", "base@example.invalid")?;
        fs::write(base.join("common"), "one")?;
        commit(&status(&base)?, &["common".to_owned()], "base")?;
        let initial = status(&base)?.head;
        text(
            &base,
            &["worktree", "add", "-b", "topic", linked.to_str().unwrap()],
            &[0],
        )?;
        assert!(linked.join(".git").is_file());
        assert!(matches!(
            inspect_environment(&linked)?,
            Environment::Repository(_)
        ));
        assert!(initialize_repository(&linked, "no").is_err());
        text(
            &base,
            &["config", "extensions.worktreeConfig", "true"],
            &[0],
        )?;
        set_identity(&linked, "Worktree", "worktree@example.invalid")?;
        fs::write(linked.join("second"), "two")?;
        commit(&status(&linked)?, &["second".to_owned()], "linked")?;
        assert_eq!(status(&base)?.head, initial);
        assert_eq!(text(&base, &["config", "user.name"], &[0])?, "Base");
        assert_eq!(
            text(&linked, &["log", "-1", "--format=%an"], &[0])?,
            "Worktree"
        );
        Ok(())
    }
}
