use crate::store::Store;
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;

const SELECTOR: &str = "perfil-ativo.txt";

pub struct Lease {
    pub root: PathBuf,
    _guard: File,
}

// The selection lock spans the entire life of a Store, including background work.
fn lock(root: &Path, exclusive: bool) -> Result<Lease> {
    let root = std::path::absolute(root)?;
    fs::create_dir_all(&root)?;
    let guard = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join(".hub-selecao.lock"))?;
    if exclusive {
        guard.try_lock().context(
            "Feche as janelas do Hub e aguarde o término do backup antes de alterar as pastas.",
        )?;
    } else {
        guard
            .try_lock_shared()
            .context("O instalador está alterando o perfil. Abra o Hub novamente ao concluir.")?;
    }
    Ok(Lease {
        root,
        _guard: guard,
    })
}

fn selected(root: &Path) -> Result<PathBuf> {
    let value = match fs::read_to_string(root.join(SELECTOR)) {
        Ok(value) => value,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(root.to_owned()),
        Err(error) => return Err(error.into()),
    };
    let id = Uuid::parse_str(value.trim()).context("O seletor de perfil é inválido.")?;
    let profile = root.join("perfis").join(id.to_string());
    ensure!(
        profile.is_dir(),
        "O perfil selecionado está indisponível em {}.",
        profile.display()
    );
    Ok(profile)
}

pub fn open_selection(root: &Path) -> Result<(PathBuf, Lease)> {
    let lease = lock(root, false)?;
    Ok((selected(&lease.root)?, lease))
}

fn suggested(root: &Path) -> PathBuf {
    root.join("perfis").join(Uuid::new_v4().to_string())
}

fn choose_profile(root: &Path, data: Option<&Path>) -> Result<(Uuid, PathBuf)> {
    let parent = root.join("perfis");
    fs::create_dir_all(&parent)?;
    let suggested_id = data
        .filter(|path| !path.exists() && path.parent() == Some(parent.as_path()))
        .and_then(|path| Uuid::parse_str(path.file_name()?.to_str()?).ok());
    let id = suggested_id.unwrap_or_else(Uuid::new_v4);
    let profile = parent.join(id.to_string());
    fs::create_dir(&profile)
        .context("A pasta do novo perfil já está ocupada ou indisponível. Escolha outra pasta.")?;
    Ok((id, profile))
}

fn publish(root: &Path, id: Uuid) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(root)?;
    writeln!(file, "{id}")?;
    file.as_file().sync_all()?;
    file.persist(root.join(SELECTOR))
        .context("Ativar o novo perfil")?;
    Ok(())
}

pub enum Command {
    Query(PathBuf),
    Apply {
        data: PathBuf,
        projects: PathBuf,
        fresh: bool,
    },
    New,
}

pub fn utf16(path: &Path, text: &str) -> Result<()> {
    let bytes: Vec<u8> = std::iter::once(0xfeff)
        .chain(text.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    fs::write(path, bytes).with_context(|| format!("Gravar {}", path.display()))
}

fn query(root: &Path, output: &Path) -> Result<()> {
    let root = std::path::absolute(root)?;
    let profile = selected(&root)?;
    let (data, prefs, present) = Store::inspect_profile(&profile)?;
    let projects = prefs
        .map(|preferences| preferences.projects_root)
        .filter(|path| !path.as_os_str().is_empty());
    let configured = projects.is_some();
    let projects = projects.unwrap_or_else(|| data.join("Projetos"));
    let fresh = suggested(&root);
    let value = |path: &Path| -> Result<String> {
        let text = path
            .to_str()
            .context("O caminho não pode ser representado no instalador.")?;
        ensure!(
            !text.contains(['\r', '\n']),
            "O caminho contém caracteres de controle."
        );
        Ok(text.to_owned())
    };
    utf16(
        output,
        &format!(
            "[Hub]\r\nDataDir={}\r\nProjectsRoot={}\r\nHasProfile={}\r\nFreshDataDir={}\r\nProjectsConfigured={}\r\n",
            value(&data)?,
            value(&projects)?,
            u8::from(present),
            value(&fresh)?,
            u8::from(configured)
        ),
    )
}

fn same_directory(left: &Path, right: &Path) -> bool {
    left == right
        || left
            .canonicalize()
            .ok()
            .zip(right.canonicalize().ok())
            .is_some_and(|(left, right)| left == right)
}

fn configure(profile: &Path, data: &Path, projects: &Path) -> Result<()> {
    let (_, _, present) = Store::inspect_profile(profile)?;
    if !present && !profile.join("hub-perfil.sqlite3").try_exists()? {
        let mut staging = Staging::default();
        staging.initialize(profile, data, projects)?;
        staging.published = true;
        return Ok(());
    }
    let store = Store::open_exact_profile(profile, None)?;
    let before = store.settings()?;
    let mut after = before.clone();
    after.data_dir = data.to_owned();
    after.projects_root = projects.to_owned();
    store.update_settings(&before, &after)?;
    if same_directory(store.path().parent().expect("database has parent"), data) {
        return Ok(());
    }
    drop(store);
    let reopened = Store::open_exact_profile(profile, None)?;
    if !same_directory(reopened.path().parent().expect("database has parent"), data) {
        let error = reopened
            .storage_warning()
            .unwrap_or("Não foi possível transferir o banco.")
            .to_owned();
        let active = reopened.settings()?;
        let mut restore = before;
        restore.data_dir = reopened
            .path()
            .parent()
            .expect("database has parent")
            .to_owned();
        reopened
            .update_settings(&active, &restore)
            .context("Reverter as pastas após falha de transferência")?;
        anyhow::bail!("{error}");
    }
    Ok(())
}

// Track only files that this invocation reserved with create_new. A failed setup
// releases its locks and removes its own files and empty directories in reverse order.
#[derive(Default)]
struct Staging {
    files: Vec<PathBuf>,
    dirs: Vec<PathBuf>,
    session: Option<File>,
    published: bool,
}

impl Staging {
    fn directory(&mut self, path: &Path) -> Result<()> {
        if path.is_dir() {
            return Ok(());
        }
        if let Some(parent) = path.parent() {
            self.directory(parent)?;
        }
        fs::create_dir(path).with_context(|| format!("Criar {}", path.display()))?;
        self.dirs.push(path.to_owned());
        Ok(())
    }

    fn reserve(&mut self, path: PathBuf) -> Result<File> {
        let handle =
            File::create_new(&path).with_context(|| format!("Reservar {}", path.display()))?;
        self.files.push(path);
        Ok(handle)
    }

    fn initialize(&mut self, profile: &Path, data: &Path, projects: &Path) -> Result<()> {
        self.directory(data)?;
        let lock = data.join(".hub-sessao.lock");
        let session = if lock.try_exists()? {
            OpenOptions::new().read(true).write(true).open(lock)?
        } else {
            self.reserve(lock)?
        };
        session.try_lock()?;
        self.session = Some(session);
        drop(self.reserve(data.join("hub.sqlite3"))?);
        drop(self.reserve(profile.join("hub-perfil.sqlite3"))?);
        if !projects.as_os_str().is_empty() {
            self.directory(projects)?;
        }
        Store::initialize_installer_profile(profile, data, projects)
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if self.published {
            return;
        }
        for file in self.files.iter().rev() {
            if file
                .file_name()
                .is_some_and(|name| name == ".hub-sessao.lock")
            {
                drop(self.session.take());
            }
            let _ = fs::remove_file(file);
        }
        for dir in self.dirs.iter().rev() {
            let _ = fs::remove_dir(dir);
        }
    }
}

fn switch(root: &Path, old: &Path, folders: Option<(&Path, &Path)>) -> Result<()> {
    let (old_data, _, _) = Store::inspect_profile(old)?;
    let _old = Store::guard_old_profile(old, &old_data)?;
    if let Some((data, _)) = folders {
        ensure!(
            !same_directory(data, &old_data),
            "Escolha outra pasta para o banco vazio. A pasta atual pertence ao perfil anterior."
        );
        if data.try_exists()? {
            ensure!(
                data.is_dir() && fs::read_dir(data)?.next().is_none(),
                "A pasta do novo banco precisa estar vazia. Escolha outra pasta."
            );
        }
    }
    let catalogue = old.join("hub-nuvem.sqlite3");
    let automatic = catalogue.try_exists()? && crate::cloud::policy(&catalogue)?.automatic;
    let (id, profile) = choose_profile(root, folders.map(|(data, _)| data))?;
    let mut staging = Staging::default();
    staging.dirs.push(profile.clone());
    if let Some((data, projects)) = folders {
        staging.initialize(&profile, data, projects)?;
    }
    publish(root, id)?;
    staging.published = true;
    // A job from the earlier version always uses the stable root. Even if the
    // scheduler service is unavailable it will see the new, disabled policy.
    if automatic && let Err(error) = crate::cloud_scheduler::maintain_installed(root, true) {
        eprintln!("O agendamento inativo será removido na desinstalação. {error:#}");
    }
    Ok(())
}

pub fn execute(root: &Path, action: Command) -> Result<()> {
    if let Command::Query(output) = action {
        return query(root, &output);
    }
    let lease = lock(root, true)?;
    let profile = selected(&lease.root)?;
    match action {
        Command::Query(_) => unreachable!(),
        Command::New => switch(&lease.root, &profile, None),
        Command::Apply {
            data,
            projects,
            fresh,
        } => {
            ensure!(
                data.is_absolute(),
                "Informe o caminho completo da pasta do banco."
            );
            ensure!(
                projects.as_os_str().is_empty() || projects.is_absolute(),
                "Informe o caminho completo da pasta dos projetos."
            );
            if fresh {
                switch(&lease.root, &profile, Some((&data, &projects)))
            } else {
                configure(&profile, &data, &projects)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(root: &Path, out: &Path) -> Result<std::collections::HashMap<String, String>> {
        execute(root, Command::Query(out.to_owned()))?;
        let bytes = fs::read(out)?;
        assert!(bytes.starts_with(&[0xff, 0xfe]));
        let units: Vec<_> = bytes[2..]
            .chunks_exact(2)
            .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
            .collect();
        let ini = String::from_utf16(&units)?;
        Ok(ini
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect())
    }

    fn apply(root: &Path, data: &Path, projects: &Path, fresh: bool) -> Result<()> {
        execute(
            root,
            Command::Apply {
                data: data.to_owned(),
                projects: projects.to_owned(),
                fresh,
            },
        )
    }

    #[test]
    fn factory_query_and_first_install_use_requested_folders() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("perfil");
        let out = dir.path().join("opções.ini");
        let options = fields(&root, &out)?;
        assert_eq!(options["HasProfile"], "0");
        assert_eq!(options["ProjectsConfigured"], "0");
        assert_eq!(Path::new(&options["ProjectsRoot"]), &root.join("Projetos"));
        assert!(!root.exists());
        let custom = dir.path().join("Banco");
        let projects = dir.path().join("Códigos");
        apply(&root, &custom, &projects, false)?;
        let store = Store::open_profile(&root)?;
        assert!(store.projects()?.is_empty());
        assert_eq!(store.path(), custom.join("hub.sqlite3"));
        assert_eq!(store.settings()?.projects_root, projects);
        assert_eq!(store.schedule_root(), root);
        assert_eq!(fields(&root, &out)?["ProjectsConfigured"], "1");
        Ok(())
    }

    #[test]
    fn updates_and_reinstalls_isolate_the_selected_profile_and_preserve_old_data() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("perfil");
        let out = dir.path().join("p.ini");
        let source = dir.path().join("Repos");
        let legacy = Store::open_profile(&root)?;
        legacy.create_project("antigo", "Projeto antigo")?;
        assert!(execute(&root, Command::New).is_err());
        drop(legacy);
        assert_eq!(fields(&root, &out)?["ProjectsConfigured"], "0");
        let moved = dir.path().join("Outro disco");
        apply(&root, &moved, &source, false)?;
        let old = Store::open_profile(&root)?;
        assert_eq!(old.project("antigo")?.name, "Projeto antigo");
        assert_eq!(old.path(), moved.join("hub.sqlite3"));
        let old_anchor = old.profile_path().to_owned();
        drop(old);
        let folder = PathBuf::from(&fields(&root, &out)?["FreshDataDir"]);
        apply(&root, &folder, &source, true)?;
        let fresh = Store::open_profile(&root)?;
        assert!(fresh.projects()?.is_empty());
        assert_eq!(fresh.path(), folder.join("hub.sqlite3"));
        assert_ne!(fresh.profile_path(), old_anchor);
        assert_eq!(fresh.schedule_root(), root);
        assert_eq!(fresh.settings()?.projects_root, source);
        drop(fresh);
        execute(&root, Command::New)?;
        assert_eq!(fields(&root, &out)?["HasProfile"], "0");
        assert!(Store::open_profile(&root)?.projects()?.is_empty());
        assert_eq!(
            Store::open(moved.join("hub.sqlite3"))?
                .project("antigo")?
                .name,
            "Projeto antigo"
        );
        Ok(())
    }

    #[test]
    fn busy_legacy_or_failed_setup_leaves_original_and_requested_target_reusable() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("perfil");
        let busy = Store::open_exact_profile(&root, None)?;
        assert!(execute(&root, Command::New).is_err());
        drop(busy);
        let suggested = suggested(&root);
        let blocked = dir.path().join("arquivo");
        fs::write(&blocked, "original")?;
        assert!(apply(&root, &suggested, &blocked.join("Projeto"), true).is_err());
        assert!(!suggested.exists());
        assert!(!root.join(SELECTOR).exists());
        let external = dir.path().join("Externo");
        fs::create_dir(&external)?;
        assert!(apply(&root, &external, &blocked, true).is_err());
        assert_eq!(fs::read_dir(&external)?.count(), 0);
        fs::write(external.join("alheio"), b"inalterado")?;
        assert!(apply(&root, &external, &dir.path().join("Projetos"), true).is_err());
        assert_eq!(fs::read(external.join("alheio"))?, b"inalterado");
        assert_eq!(selected(&root)?, root);
        apply(&root, &suggested, &dir.path().join("Projetos"), true)?;
        assert!(Store::open_profile(&root)?.projects()?.is_empty());
        Ok(())
    }
}
