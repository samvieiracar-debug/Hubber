use super::Store;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Mutex,
};

const NEEDS_TRUST: &str = "Abra a aba Git do projeto e autorize esta pasta.";
const CATALOG: &str = "git-autorizacoes-locais.sqlite3";

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct DirectoryId {
    volume: u64,
    index: u64,
    created: u64,
}

#[cfg(windows)]
fn directory_id(path: &Path) -> Result<Option<DirectoryId>> {
    use std::{
        fs::OpenOptions,
        os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    };
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_READ_ATTRIBUTES, GetFileInformationByHandle,
    };
    let handle = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // The directory handle stays open until Windows finishes writing the identity.
    if unsafe { GetFileInformationByHandle(handle.as_raw_handle(), &mut info) } == 0 {
        let error = std::io::Error::last_os_error();
        if matches!(error.raw_os_error(), Some(1 | 50)) && path.metadata()?.is_dir() {
            return Ok(None); // ERROR_INVALID_FUNCTION or ERROR_NOT_SUPPORTED.
        }
        return Err(error).context("Identificar a pasta de código.");
    }
    ensure!(
        info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0,
        "Selecione uma pasta de código."
    );
    let index = ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64;
    Ok((index != 0).then_some(DirectoryId {
        volume: info.dwVolumeSerialNumber.into(),
        index,
        created: ((info.ftCreationTime.dwHighDateTime as u64) << 32)
            | info.ftCreationTime.dwLowDateTime as u64,
    }))
}

#[cfg(unix)]
fn directory_id(path: &Path) -> Result<Option<DirectoryId>> {
    use std::os::unix::fs::MetadataExt;
    let metadata = path.metadata()?;
    ensure!(metadata.is_dir(), "Selecione uma pasta de código.");
    Ok(Some(DirectoryId {
        volume: metadata.dev(),
        index: metadata.ino(),
        created: 0,
    }))
}

#[derive(Clone, Serialize, Deserialize)]
struct Grant {
    profile: PathBuf,
    project: String,
    generation: String,
    selected: PathBuf,
    resolved: PathBuf,
    identity: Option<DirectoryId>,
}

#[derive(Default)]
pub(super) struct Folders(Mutex<HashMap<String, Grant>>);

#[cfg(windows)]
fn protect(grant: &Grant) -> Result<Vec<u8>> {
    use crate::windows_dpapi::{Operation, dpapi};
    dpapi(Operation::Protect, &serde_json::to_vec(grant)?)
}

#[cfg(windows)]
fn unprotect(bytes: &[u8]) -> Result<Grant> {
    use crate::windows_dpapi::{Operation, dpapi};
    Ok(serde_json::from_slice(&dpapi(
        Operation::Unprotect,
        bytes,
    )?)?)
}

#[cfg(not(windows))]
fn protect(_: &Grant) -> Result<Vec<u8>> {
    anyhow::bail!("A autorização permanente neste PC requer a proteção do Windows.")
}

#[cfg(not(windows))]
fn unprotect(_: &[u8]) -> Result<Grant> {
    anyhow::bail!("A autorização permanente neste PC requer a proteção do Windows.")
}

fn attach(store: &Store, db: &Connection, create: bool) -> Result<bool> {
    if !db
        .prepare("SELECT 1 FROM pragma_database_list WHERE name='local_git'")?
        .exists([])?
    {
        let path = store.profile_path().with_file_name(CATALOG);
        if !create && !path.try_exists()? {
            return Ok(false);
        }
        db.execute(
            "ATTACH DATABASE ?1 AS local_git",
            [path.to_str().context("Caminho de perfil inválido.")?],
        )?;
    }
    if create {
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS local_git.grants(
             project TEXT PRIMARY KEY, generation TEXT NOT NULL, protected BLOB)",
        )?;
    } else {
        return Ok(db
            .prepare("SELECT 1 FROM local_git.sqlite_schema WHERE type='table' AND name='grants'")?
            .exists([])?);
    }
    Ok(true)
}

fn configured(db: &Connection, project: &str, folder: &Path) -> Result<bool> {
    let selected: Option<String> = db
        .query_row(
            "SELECT json_extract(data,'$.project.sourcePath') FROM main.projects WHERE id=?1",
            [project],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    Ok(folder.is_absolute() && selected.as_deref().map(Path::new) == Some(folder))
}

pub(crate) fn authorize(store: &Store, project: &str, folder: &Path) -> Result<()> {
    grant_access(store, project, folder, false)
}

pub(crate) fn authorize_on_pc(store: &Store, project: &str, folder: &Path) -> Result<()> {
    grant_access(store, project, folder, true)
}

fn grant_access(store: &Store, project: &str, folder: &Path, persist: bool) -> Result<()> {
    let mut db = store.db()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure!(
        configured(&tx, project, folder)?,
        "A pasta do projeto mudou. Abra novamente a aba Git."
    );
    let resolved = folder.canonicalize().context("Pasta Git indisponível.")?;
    let identity = directory_id(&resolved)?;
    ensure!(
        !persist || identity.is_some(),
        "O sistema de arquivos não fornece uma identidade permanente para esta pasta. Use Só nesta sessão."
    );
    attach(store, &tx, true)?;
    // Windows of the same profile may each explicitly authorize their own session.
    // Only the revocation generation is shared for these grants, never the directory.
    let session_generation: Option<String> = if persist {
        None
    } else {
        tx.query_row(
            "SELECT generation FROM local_git.grants WHERE project=?1 AND protected IS NULL",
            [project],
            |r| r.get(0),
        )
        .optional()?
    };
    let grant = Grant {
        profile: store.profile_path().to_owned(),
        project: project.to_owned(),
        generation: session_generation.unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
        selected: folder.to_owned(),
        resolved,
        identity,
    };
    let protected = persist.then(|| protect(&grant)).transpose()?;
    tx.execute("INSERT INTO local_git.grants(project,generation,protected) VALUES(?1,?2,?3)
        ON CONFLICT(project) DO UPDATE SET generation=excluded.generation, protected=excluded.protected",
        params![project, grant.generation, protected])?;
    tx.commit()?;
    store
        .0
        .git_folders
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(project.to_owned(), grant);
    Ok(())
}

pub(crate) fn check(store: &Store, project: &str, folder: &Path) -> Result<()> {
    resolve(store, project, folder).map(|_| ())
}

pub(crate) fn resolve(store: &Store, project: &str, folder: &Path) -> Result<PathBuf> {
    approved_folder(store, project, folder).map(|(resolved, _)| resolved)
}

pub(crate) fn approved_folder(
    store: &Store,
    project: &str,
    folder: &Path,
) -> Result<(PathBuf, bool)> {
    let db = store.db()?;
    // A path from the project record may originate from an import. Consult local
    // consent before touching that path, including its canonicalization.
    ensure!(
        configured(&db, project, folder)? && attach(store, &db, false)?,
        "{NEEDS_TRUST}"
    );
    let (generation, protected): (String, Option<Vec<u8>>) = db
        .query_row(
            "SELECT generation,protected FROM local_git.grants WHERE project=?1",
            [project],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .context(NEEDS_TRUST)?;
    let mut cache = store
        .0
        .git_folders
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if !cache
        .get(project)
        .is_some_and(|grant| grant.generation == generation)
    {
        let grant = unprotect(protected.as_deref().context(NEEDS_TRUST)?)?;
        ensure!(
            grant.profile == store.profile_path()
                && grant.project == project
                && grant.generation == generation
                && grant.identity.is_some(),
            "{NEEDS_TRUST}"
        );
        cache.insert(project.to_owned(), grant);
    }
    let current = cache.get(project).context(NEEDS_TRUST)?;
    ensure!(current.selected == folder, "{NEEDS_TRUST}");
    let resolved = folder.canonicalize().context(NEEDS_TRUST)?;
    ensure!(
        resolved == current.resolved
            && directory_id(&resolved).context(NEEDS_TRUST)? == current.identity,
        "{NEEDS_TRUST}"
    );
    Ok((resolved, protected.is_some()))
}

pub(crate) fn revoke(store: &Store, project: &str) -> Result<()> {
    let mut db = store.db()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    forget(store, &tx, Some(project))?;
    tx.commit()?;
    Ok(())
}

// Called with the main write transaction held, as part of the folder edit,
// deletion or restore. Every entry point acquires the database before the cache.
pub(super) fn forget(store: &Store, db: &Connection, project: Option<&str>) -> Result<()> {
    if attach(store, db, false)? {
        db.execute(
            "DELETE FROM local_git.grants WHERE ?1 IS NULL OR project=?1",
            [project],
        )?;
    }
    let mut cache = store
        .0
        .git_folders
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(project) = project {
        cache.remove(project);
    } else {
        cache.clear();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project_at(store: &Store, id: &str, folder: &Path) -> Result<()> {
        store.create_project(id, id)?;
        store.set_project_folder(id, Some(folder))
    }

    #[cfg(windows)]
    #[test]
    fn persistent_consent_survives_restart_and_checks_profile_project_and_directory_identity()
    -> Result<()> {
        let temp = tempfile::tempdir()?;
        let profile = temp.path().join("perfil");
        let code = temp.path().join("code");
        std::fs::create_dir(&code)?;
        let app = Store::open_profile(&profile)?;
        project_at(&app, "a", &code)?;
        project_at(&app, "b", &code)?;
        authorize_on_pc(&app, "a", &code)?;
        drop(app);

        let app = Store::open_profile(&profile)?;
        assert!(approved_folder(&app, "a", &code)?.1);
        assert!(check(&app, "b", &code).is_err());
        let other = Store::open_profile(&temp.path().join("segundo-perfil"))?;
        project_at(&other, "a", &code)?;
        std::fs::copy(
            app.profile_path().with_file_name(CATALOG),
            other.profile_path().with_file_name(CATALOG),
        )?;
        assert!(check(&other, "a", &code).is_err());

        let moved = temp.path().join("original-code");
        std::fs::rename(&code, &moved)?;
        std::fs::create_dir(&code)?;
        assert!(check(&app, "a", &code).is_err());
        authorize_on_pc(&app, "a", &code)?;
        let second_window = Store::open_profile(&profile)?;
        assert!(approved_folder(&second_window, "a", &code)?.1);
        revoke(&second_window, "a")?;
        assert!(check(&app, "a", &code).is_err());
        drop((app, second_window));
        assert!(check(&Store::open_profile(&profile)?, "a", &code).is_err());
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn folder_edits_deletes_and_restores_revoke_persistent_grants_at_the_right_scope() -> Result<()>
    {
        let temp = tempfile::tempdir()?;
        let app = Store::open_profile(temp.path())?;
        let code = temp.path().join("code");
        let next = temp.path().join("other");
        std::fs::create_dir(&code)?;
        std::fs::create_dir(&next)?;
        project_at(&app, "a", &code)?;
        project_at(&app, "b", &code)?;
        authorize_on_pc(&app, "a", &code)?;
        authorize_on_pc(&app, "b", &code)?;
        app.set_project_folder("a", Some(&next))?;
        app.set_project_folder("a", Some(&code))?;
        assert!(check(&app, "a", &code).is_err());
        assert!(check(&app, "b", &code).is_ok());
        authorize_on_pc(&app, "a", &code)?;

        let individual = temp.path().join("project.sqlite3");
        app.backup_project("a", &individual)?;
        app.restore_project_backup("a", &individual)?;
        assert!(check(&app, "a", &code).is_err());
        assert!(check(&app, "b", &code).is_ok());
        authorize_on_pc(&app, "a", &code)?;

        let full = temp.path().join("all.sqlite3");
        app.backup(&full)?;
        assert!(
            !Connection::open(&full)?
                .prepare("SELECT 1 FROM sqlite_schema WHERE name='grants'")?
                .exists([])?
        );
        app.restore_backup(&full)?;
        assert!(check(&app, "a", &code).is_err());
        assert!(check(&app, "b", &code).is_err());

        authorize_on_pc(&app, "a", &code)?;
        let project = app.project("a")?;
        app.delete_project("a", &project.name, project.revision)?;
        project_at(&app, "a", &code)?;
        assert!(check(&app, "a", &code).is_err());
        Ok(())
    }

    #[test]
    fn empty_catalog_allows_folder_edits_and_session_grants_are_revoked_across_windows()
    -> Result<()> {
        let temp = tempfile::tempdir()?;
        let profile = temp.path().join("perfil");
        let app = Store::open_profile(&profile)?;
        drop(Connection::open(
            app.profile_path().with_file_name(CATALOG),
        )?);
        let code = temp.path().join("code");
        std::fs::create_dir(&code)?;
        project_at(&app, "a", &code)?;
        authorize(&app, "a", &code)?;
        let other = Store::open_profile(&profile)?;
        assert!(check(&other, "a", &code).is_err());
        authorize(&other, "a", &code)?;
        assert!(!approved_folder(&app, "a", &code)?.1);
        revoke(&other, "a")?;
        assert!(check(&app, "a", &code).is_err());
        Ok(())
    }

    #[test]
    fn consent_is_scoped_to_one_project_folder_and_open_session() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let store = Store::open_profile(&temp.path().join("profile"))?;
        let first = temp.path().join("first");
        let second = temp.path().join("second");
        std::fs::create_dir(&first)?;
        std::fs::create_dir(&second)?;
        for id in ["a", "b"] {
            store.create_project(id, id)?;
            store.set_project_folder(id, Some(&first))?;
        }
        assert!(authorize(&store, "a", &second).is_err());
        authorize(&store, "a", &first)?;
        check(&store.clone(), "a", &first)?;
        assert!(check(&store, "b", &first).is_err());
        assert!(check(&store, "a", &second).is_err());
        store.set_project_folder("a", Some(&second))?;
        store.set_project_folder("a", Some(&first))?;
        assert!(check(&store, "a", &first).is_err());
        authorize(&store, "a", &first)?;
        drop(store);
        let next_session = Store::open_profile(&temp.path().join("profile"))?;
        assert!(check(&next_session, "a", &first).is_err());
        Ok(())
    }
}
