use super::*;
use std::{
    fs::{self, File, OpenOptions},
    io::ErrorKind,
};

fn lock_file(path: &Path) -> Result<File> {
    Ok(OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{Language, Theme};

    fn edit_title(store: &Store, title: &str) -> Result<()> {
        store.edit(
            "arena",
            "Teste",
            Change::PatchProject {
                patch: json!({"name":title}),
                expected: None,
            },
        )?;
        Ok(())
    }

    #[test]
    fn upgrade_and_relocate_a_live_legacy_database() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let base = temp.path().join("antigo");
        let next = temp.path().join("novo");
        let old_db = base.join("hub.sqlite3");
        {
            let legacy = Store::open(&old_db)?;
            legacy.create_project("arena", "Arena")?;
        }
        let app = Store::open_profile(&base)?;
        let second = Store::open_profile(&base)?;
        assert!(app.storage_warning().is_none());
        let prefs = crate::settings::Settings {
            projects_root: temp.path().join("Projetos"),
            data_dir: next.clone(),
            theme: Theme::Dark,
            language: Language::English,
            mcp_address: "192.168.1.20:8888".into(),
            check_updates_on_startup: false,
            reduce_motion: true,
            project_list: true,
            project_order: crate::settings::ProjectOrder::Name,
        };
        app.save_settings(&prefs)?;
        let project = app.create_project("new", "Projeto: teste")?;
        assert!(app.project_folder(&project.id)?.unwrap().is_dir());
        let busy = Store::open_profile(&base)?;
        assert!(busy.storage_warning().is_some());
        assert_eq!(busy.path(), app.path());
        edit_title(&second, "Alterado antes da transferência")?;
        drop((busy, app, second));
        let relocated = Store::open_profile(&base)?;
        assert!(
            relocated.storage_warning().is_none(),
            "{:?}",
            relocated.storage_warning()
        );
        assert!(config::same_dir(relocated.path().parent().unwrap(), &next));
        assert_eq!(relocated.settings()?, prefs);
        assert_eq!(
            relocated.project("arena")?.name,
            "Alterado antes da transferência"
        );
        let mut back = prefs;
        back.data_dir = base.clone();
        relocated.save_settings(&back)?;
        drop(relocated);
        let restored = Store::open_profile(&base)?;
        assert!(config::same_dir(restored.path().parent().unwrap(), &base));
        assert_eq!(restored.projects()?.len(), 2);
        let other = Store::open_profile(&temp.path().join("isolado"))?;
        assert!(other.projects()?.is_empty());
        assert_eq!(other.settings()?.language, Language::Portuguese);
        Ok(())
    }

    #[test]
    fn archives_queue_and_resume_without_overwriting_unrelated_files() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let base = temp.path().join("perfil");
        let folder = temp.path().join("fichas");
        let elsewhere = temp.path().join("indisponivel");
        let store = Store::open_profile(&base)?;
        store.create_project("arena", "Arena")?;
        store.set_project_info_folder("arena", Some(&folder))?;
        let exported = folder.join("ficha-arena.json");
        let read = || -> Result<Value> { Ok(serde_json::from_slice(&fs::read(&exported)?)?) };
        assert_eq!(read()?["project"]["revision"], 1);
        edit_title(&store, "Arena II")?;
        assert_eq!(read()?["project"]["name"], "Arena II");
        fs::rename(&folder, &elsewhere)?;
        edit_title(&store, "Arena III")?;
        assert!(store.project_info_pending("arena")?);
        fs::rename(&elsewhere, &folder)?;
        drop(store);
        let store = Store::open_profile(&base)?;
        assert!(!store.project_info_pending("arena")?);
        assert_eq!(read()?["project"]["name"], "Arena III");
        fs::create_dir(&elsewhere)?;
        fs::write(elsewhere.join("ficha-arena.json"), "original")?;
        assert!(
            store
                .set_project_info_folder("arena", Some(&elsewhere))
                .is_err()
        );
        assert_eq!(fs::read(elsewhere.join("ficha-arena.json"))?, b"original");
        assert_eq!(store.project_info_folder("arena")?, Some(folder));
        Ok(())
    }

    #[test]
    fn refuses_overwriting_a_foreign_database_or_using_an_invalid_endpoint() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let store = Store::open_profile(&temp.path().join("origem"))?;
        let mut prefs = store.settings()?;
        for address in ["0.0.0.0:1234", "8.8.8.8:80", "127.0.0.1:0", "host"] {
            prefs.mcp_address = address.to_string();
            assert!(store.save_settings(&prefs).is_err());
        }
        let foreign = temp.path().join("estranho");
        fs::create_dir(&foreign)?;
        fs::write(foreign.join("hub.sqlite3"), b"original")?;
        let mut prefs = store.settings()?;
        prefs.data_dir = foreign.clone();
        assert!(store.save_settings(&prefs).is_err());
        assert_eq!(fs::read(foreign.join("hub.sqlite3"))?, b"original");
        Ok(())
    }

    #[test]
    fn preference_edits_merge_across_windows_and_do_not_require_unmodified_paths() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let profile = temp.path().join("perfil");
        let first = Store::open_profile(&profile)?;
        let second = Store::open_profile(&profile)?;
        let configured = crate::settings::Settings {
            projects_root: temp.path().join("unidade"),
            ..first.settings()?
        };
        first.save_settings(&configured)?;
        fs::remove_dir(&configured.projects_root)?;
        fs::write(&configured.projects_root, b"offline")?;
        let base = second.settings()?;
        first.update_settings(
            &base,
            &crate::settings::Settings {
                theme: Theme::Dark,
                ..base.clone()
            },
        )?;
        let local = crate::settings::Settings {
            language: Language::English,
            ..base.clone()
        };
        let merged = second.update_settings(&base, &local)?;
        assert_eq!(
            (merged.theme, merged.language),
            (Theme::Dark, Language::English)
        );
        assert!(
            second
                .update_settings(
                    &base,
                    &crate::settings::Settings {
                        theme: Theme::System,
                        ..base.clone()
                    }
                )
                .is_err()
        );
        assert_eq!(first.settings()?, merged);
        Ok(())
    }
}

#[cfg(windows)]
pub(super) fn publish_new(source: &Path, destination: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(old: *const u16, new: *const u16, flags: u32) -> i32;
    }
    let old: Vec<u16> = source.as_os_str().encode_wide().chain([0]).collect();
    let new: Vec<u16> = destination.as_os_str().encode_wide().chain([0]).collect();
    // WRITE_THROUGH without REPLACE_EXISTING publishes a complete file without overwriting one.
    if unsafe { MoveFileExW(old.as_ptr(), new.as_ptr(), 8) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
pub(super) fn publish_new(source: &Path, destination: &Path) -> std::io::Result<()> {
    fs::hard_link(source, destination)?;
    fs::remove_file(source)
}

pub(super) fn check_destination(directory: &Path) -> Result<()> {
    let probe = directory.join(format!(".hub-{}.tmp", uuid::Uuid::new_v4()));
    File::create_new(&probe).context("A pasta escolhida não permite gravar o banco.")?;
    fs::remove_file(probe)?;
    Ok(())
}

struct Temporary(PathBuf);
impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn session(directory: &Path) -> Result<File> {
    let file = lock_file(&directory.join(".hub-sessao.lock"))?;
    file.try_lock_shared().context(
        "Outra janela está transferindo os dados. Abra o Hub novamente após a transferência.",
    )?;
    Ok(file)
}

fn readonly(path: &Path) -> Result<Sqlite> {
    Ok(Sqlite::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?)
}

fn open_layout(path: &Path) -> Result<Sqlite> {
    let layout = Sqlite::open(path).context("Abrir o localizador de dados do Hub")?;
    layout.execute_batch(
        "CREATE TABLE IF NOT EXISTS layout (
        id INTEGER PRIMARY KEY CHECK(id=1), active TEXT NOT NULL, target TEXT, transfer TEXT
    )",
    )?;
    Ok(layout)
}

fn copy_database(source: &Path, destination: &Path, id: &str) -> Result<()> {
    let db = Sqlite::open_with_flags(source, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(Duration::from_secs(3))?;
    let (busy, _, _): (i64, i64, i64) =
        db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
    ensure!(
        busy == 0,
        "O banco ainda está em uso. Feche as outras janelas."
    );
    db.execute(
        "VACUUM INTO ?1",
        [destination.to_str().context("Caminho inválido")?],
    )?;
    let copy = Sqlite::open_with_flags(destination, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    // The sealed snapshot travels as one file, independent of SQLite WAL sidecars.
    copy.pragma_update_and_check(None, "journal_mode", "DELETE", |_| Ok(()))?;
    copy.execute(
        "INSERT OR REPLACE INTO settings VALUES('storage-transfer',?1)",
        [id],
    )?;
    let valid: String = copy.pragma_query_value(None, "integrity_check", |row| row.get(0))?;
    ensure!(
        valid == "ok",
        "Falhou a verificação de integridade da cópia."
    );
    ensure!(
        copy.prepare("PRAGMA foreign_key_check")?
            .query([])?
            .next()?
            .is_none(),
        "A cópia possui referências inválidas."
    );
    drop(copy);
    OpenOptions::new()
        .write(true)
        .open(destination)?
        .sync_all()?;
    Ok(())
}

#[cfg(windows)]
fn check_legacy_handles(path: &Path) -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(path)
        .context("O banco está aberto em outra janela ou programa. Feche-o antes de transferir.")?;
    Ok(())
}
#[cfg(not(windows))]
fn check_legacy_handles(_: &Path) -> Result<()> {
    Ok(())
}

fn migrate(layout: &Sqlite, current: &Path, next: &Path) -> Result<()> {
    config::directory(next, false)?;
    let source_lock = lock_file(&current.join(".hub-sessao.lock"))?;
    source_lock
        .try_lock()
        .context("Feche as outras janelas do Hub para transferir os dados.")?;
    let target_lock = lock_file(&next.join(".hub-sessao.lock"))?;
    target_lock
        .try_lock()
        .context("A pasta de destino está sendo usada por outra janela.")?;
    let old = current.join("hub.sqlite3");
    let new = next.join("hub.sqlite3");
    check_legacy_handles(&old)?;
    let next_text = next.to_str().context("Caminho de destino inválido")?;
    let pending: Option<String> = layout
        .query_row(
            "SELECT transfer FROM layout WHERE target=?1",
            [next_text],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let transfer = pending.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    // Persist the operation identity first, so an interruption after publication is recoverable.
    layout.execute(
        "UPDATE layout SET target=?1,transfer=?2",
        params![next_text, transfer],
    )?;
    let exists = new.try_exists()?;
    if exists {
        let marker: Option<String> = readonly(&new)?
            .query_row(
                "SELECT value FROM settings WHERE key='storage-transfer'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        ensure!(
            marker.as_deref() == Some(&transfer),
            "A pasta já contém outro banco do Hub."
        );
        check_legacy_handles(&new)?;
    }
    let temp = Temporary(next.join(format!(".hub-{}.sqlite3.tmp", uuid::Uuid::new_v4())));
    copy_database(&old, &temp.0, &transfer)?;
    if exists {
        // This file is our unactivated copy from an interrupted transfer. Preserve it.
        publish_new(
            &new,
            &next.join(format!("hub-recuperado-{}.sqlite3", uuid::Uuid::new_v4())),
        )?;
    }
    publish_new(&temp.0, &new)?;
    layout.execute(
        "UPDATE layout SET active=?1, target=NULL, transfer=NULL",
        [next_text],
    )?;
    // Leave a coherent snapshot for recovery. Keeping the old name on a rename failure is safe.
    let _ = publish_new(
        &old,
        &current.join(format!("hub-anterior-{}.sqlite3", uuid::Uuid::new_v4())),
    );
    Ok(())
}

impl Store {
    pub fn profile_path(&self) -> &Path {
        &self.0.profile_path
    }

    pub fn schedule_root(&self) -> &Path {
        self.0
            .selection
            .as_ref()
            .map(|lease| lease.root.as_path())
            .unwrap_or_else(|| {
                self.profile_path()
                    .parent()
                    .expect("profile file has a parent")
            })
    }

    pub fn storage_warning(&self) -> Option<&str> {
        self.0.warning.as_deref()
    }

    pub fn open_profile(base: &Path) -> Result<Self> {
        let (selected, lease) = crate::installer_profile::open_selection(base)?;
        Self::open_exact_profile(&selected, Some(lease))
    }

    pub(crate) fn open_exact_profile(
        base: &Path,
        selection: Option<crate::installer_profile::Lease>,
    ) -> Result<Self> {
        let base = std::path::absolute(base)?;
        fs::create_dir_all(&base)?;
        let startup = lock_file(&base.join(".hub-inicializacao.lock"))?;
        startup.lock().context("Aguardar inicialização do perfil")?;
        let layout = open_layout(&base.join("hub-perfil.sqlite3"))?;
        let active: Option<String> = layout
            .query_row("SELECT active FROM layout WHERE id=1", [], |r| r.get(0))
            .optional()?;
        let new_profile = active.is_none();
        let mut directory = active.map(PathBuf::from).unwrap_or_else(|| base.clone());
        let mut shared = session(&directory)
            .with_context(|| format!("Abrir pasta de dados {}", directory.display()))?;
        let mut warning = None;
        let path = directory.join("hub.sqlite3");
        let anchor = base.join("hub.sqlite3");
        if path.try_exists()? && fs::metadata(&path)?.len() > 0 {
            let requested = config::read(&readonly(&path)?, &path)?.data_dir;
            if !config::same_dir(&requested, &directory) {
                drop(shared);
                // An imported legacy profile has no locator entry until its initial open.
                if new_profile {
                    layout.execute(
                        "INSERT INTO layout(id,active) VALUES(1,?1)",
                        [directory.to_str().context("Caminho inválido")?],
                    )?;
                }
                match migrate(&layout, &directory, &requested) {
                    Ok(()) => directory = requested,
                    Err(error) => {
                        warning = Some(format!(
                            "A transferência da pasta de dados está pendente. {error:#}"
                        ))
                    }
                }
                shared = session(&directory)?;
            }
        } else if !new_profile {
            return Err(std::io::Error::new(
                ErrorKind::NotFound,
                format!(
                    "Banco de dados não encontrado em {}. Reconecte a pasta para abrir o Hub.",
                    path.display()
                ),
            )
            .into());
        }
        let store = Self::open_session(
            &directory.join("hub.sqlite3"),
            &anchor,
            Some(shared),
            warning,
            selection,
        )?;
        layout.execute(
            "INSERT OR IGNORE INTO layout(id,active) VALUES(1,?1)",
            [directory.to_str().context("Caminho inválido")?],
        )?;
        store.retry_exports()?;
        Ok(store)
    }

    pub(crate) fn initialize_installer_profile(
        base: &Path,
        data: &Path,
        projects: &Path,
    ) -> Result<()> {
        let path = data.join("hub.sqlite3");
        let store = Self::open_session(&path, &base.join("hub.sqlite3"), None, None, None)?;
        let before = store.settings()?;
        let mut after = before.clone();
        after.projects_root = projects.to_owned();
        store.update_settings(&before, &after)?;
        open_layout(&base.join("hub-perfil.sqlite3"))?.execute(
            "INSERT INTO layout(id,active) VALUES(1,?1)",
            [data.to_str().context("Pasta inválida")?],
        )?;
        Ok(())
    }

    pub(crate) fn inspect_profile(
        base: &Path,
    ) -> Result<(PathBuf, Option<crate::settings::Settings>, bool)> {
        let locator = base.join("hub-perfil.sqlite3");
        let active: Option<String> = if locator.try_exists()? {
            readonly(&locator)?
                .query_row("SELECT active FROM layout WHERE id=1", [], |row| row.get(0))
                .optional()?
        } else {
            None
        };
        let registered = active.is_some();
        let data = active.map(PathBuf::from).unwrap_or_else(|| base.to_owned());
        ensure!(data.is_absolute(), "Localizador de banco inválido.");
        let path = data.join("hub.sqlite3");
        if path.try_exists()? {
            let settings = config::read(&readonly(&path)?, &path)?;
            Ok((data, Some(settings), true))
        } else {
            Ok((data, None, registered))
        }
    }

    pub(crate) fn guard_old_profile(base: &Path, data: &Path) -> Result<Vec<File>> {
        let mut handles = Vec::new();
        if base.is_dir() {
            let startup = lock_file(&base.join(".hub-inicializacao.lock"))?;
            startup
                .try_lock()
                .context("Feche as outras janelas do Hub antes de alterar o perfil.")?;
            handles.push(startup);
        }
        if data.is_dir() {
            let lock = lock_file(&data.join(".hub-sessao.lock"))?;
            lock.try_lock()
                .context("Feche as outras janelas do Hub antes de alterar o perfil.")?;
            handles.push(lock);
            let db = data.join("hub.sqlite3");
            if db.try_exists()? {
                check_legacy_handles(&db)?;
            }
        }
        Ok(handles)
    }
}
