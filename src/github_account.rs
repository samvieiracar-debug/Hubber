use super::{Provider, db, protect, read_secret, unprotect};
use crate::{cloud_oauth, cloud_secrets};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GithubAccount {
    pub login: String,
    pub marker: String,
}

pub(super) fn read_account(conn: &Connection) -> Result<Option<GithubAccount>> {
    let protected: Option<Vec<u8>> = conn
        .query_row(
            "SELECT protected FROM github_browser_account WHERE id=1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    protected
        .map(|bytes| Ok(serde_json::from_str(&unprotect(&bytes)?)?))
        .transpose()
}

pub fn github_account(path: &Path) -> Result<Option<GithubAccount>> {
    let mut conn = db(path)?;
    sweep_retired(&mut conn);
    read_account(&conn)
}

pub fn remember_github_account(path: &Path, account: &GithubAccount) -> Result<()> {
    ensure!(
        !account.login.trim().is_empty()
            && !account.login.chars().any(char::is_control)
            && cloud_oauth::valid_github_marker(&account.marker),
        "A identificação da conta GitHub é inválida."
    );
    let mut conn = db(path)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let previous = read_account(&tx)?;
    tx.execute(
        "INSERT OR REPLACE INTO github_browser_account(id,protected) VALUES(1,?1)",
        [protect(&serde_json::to_string(account)?)?],
    )?;
    if let Some(previous) = previous
        && previous.marker != account.marker
    {
        retire_credential(&tx, None, Some(&previous.marker))?;
    }
    tx.commit()?;
    sweep_retired(&mut conn);
    Ok(())
}

pub fn disconnect_github_account(path: &Path, expected: &GithubAccount) -> Result<()> {
    let mut conn = db(path)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure!(
        read_account(&tx)?.as_ref() == Some(expected),
        "A conta GitHub mudou. Reabra a aba."
    );
    tx.execute("DELETE FROM github_browser_account WHERE id=1", [])?;
    retire_credential(&tx, None, Some(&expected.marker))?;
    tx.commit()?;
    sweep_retired(&mut conn);
    Ok(())
}

// SQLite and Windows Credential Manager cannot commit together. Queue cleanup in the same
// transaction as the ownership change, so even a crash after commit can be recovered on load.
pub(super) fn retire_credential(
    conn: &Connection,
    key: Option<&str>,
    marker: Option<&str>,
) -> Result<()> {
    conn.execute(
        "INSERT INTO retired_cloud_credentials(vault_key,github_marker) VALUES(?1,?2)",
        params![key, marker.map(protect).transpose()?],
    )?;
    Ok(())
}

fn marker_in_use(conn: &Connection, marker: &str) -> Result<bool> {
    if read_account(conn)?.is_some_and(|account| account.marker == marker) {
        return Ok(true);
    }
    let key: Option<String> = conn
        .query_row(
            "SELECT credential FROM destinations WHERE provider=?1",
            [Provider::Github.label()],
            |row| row.get(0),
        )
        .optional()?;
    match key {
        Some(key) => Ok(read_secret(conn, &key)? == marker),
        None => Ok(false),
    }
}

fn sweep_one(conn: &mut Connection, id: i64) -> Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let entry: Option<(Option<String>, Option<Vec<u8>>)> = tx
        .query_row(
            "SELECT vault_key,github_marker FROM retired_cloud_credentials WHERE id=?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((key, protected)) = entry {
        // Hold the write lock until Windows finishes deletion. Another process can't attach
        // this marker to a destination between the reference check and deletion.
        if let Some(bytes) = protected {
            let marker = unprotect(&bytes)?;
            if !marker_in_use(&tx, &marker)? {
                cloud_oauth::forget_github(&marker)?;
            }
        }
        if let Some(key) = key {
            let used: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM destinations WHERE credential=?1)",
                [&key],
                |row| row.get(0),
            )?;
            if !used {
                cloud_secrets::erase(&key)?;
            }
        }
        tx.execute("DELETE FROM retired_cloud_credentials WHERE id=?1", [id])?;
    }
    tx.commit()?;
    Ok(())
}

pub(super) fn sweep_retired(conn: &mut Connection) {
    let ids = (|| -> rusqlite::Result<Vec<i64>> {
        conn.prepare("SELECT id FROM retired_cloud_credentials ORDER BY id")?
            .query_map([], |row| row.get(0))?
            .collect()
    })();
    if let Ok(ids) = ids {
        for id in ids {
            // A transient Windows/SQLite error leaves this entry available for a retry.
            let _ = sweep_one(conn, id);
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::cloud::{connection_key, forget, load, save};
    use uuid::Uuid;
    use windows_sys::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW, CredWriteW,
    };

    // Each test owns a unique, synthetic authorization, including its Windows vault entry.
    struct Sample {
        account: GithubAccount,
        target: Vec<u16>,
    }
    impl Sample {
        fn create(login: &str) -> Result<Self> {
            let id = Uuid::new_v4();
            let mut target: Vec<u16> = format!("HubProjetos-GitHub-{id}:https://github.com")
                .encode_utf16()
                .chain([0])
                .collect();
            let mut bytes = *b"synthetic";
            let entry = CREDENTIALW {
                Type: CRED_TYPE_GENERIC,
                TargetName: target.as_mut_ptr(),
                CredentialBlobSize: bytes.len() as u32,
                CredentialBlob: bytes.as_mut_ptr(),
                Persist: CRED_PERSIST_LOCAL_MACHINE,
                ..Default::default()
            };
            let _guard = cloud_secrets::lock_vault()?;
            if unsafe { CredWriteW(&entry, 0) } == 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            Ok(Self {
                account: GithubAccount {
                    login: login.to_owned(),
                    marker: format!("hub-github-gcm-v1:{id}"),
                },
                target,
            })
        }
        fn exists(&self) -> Result<bool> {
            let _guard = cloud_secrets::lock_vault()?;
            let mut entry = std::ptr::null_mut();
            if unsafe { CredReadW(self.target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut entry) } == 0 {
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() == Some(1168) {
                    return Ok(false);
                }
                return Err(error.into());
            }
            unsafe {
                CredFree(entry.cast());
            }
            Ok(true)
        }
    }
    impl Drop for Sample {
        fn drop(&mut self) {
            let _ = cloud_oauth::forget_github(&self.account.marker);
        }
    }

    #[test]
    fn github_account_survives_restart_without_selecting_a_backup_destination() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("cloud.sqlite3");
        let first = Sample::create("synthetic-first")?;
        let second = Sample::create("synthetic-second")?;
        remember_github_account(&path, &first.account)?;
        assert!(github_account(&path)?.as_ref() == Some(&first.account));
        assert!(github_account(&folder.path().join("other.sqlite3"))?.is_none());
        let conn = db(&path)?;
        let bytes: Vec<u8> =
            conn.query_row("SELECT protected FROM github_browser_account", [], |row| {
                row.get(0)
            })?;
        for field in [&first.account.login, &first.account.marker] {
            assert!(
                !bytes
                    .windows(field.len())
                    .any(|chunk| chunk == field.as_bytes())
            );
        }
        let untouched: i64 = conn.query_row("SELECT (SELECT count(*) FROM policy) + (SELECT count(*) FROM destinations) + (SELECT count(*) FROM receipts)", [], |row| row.get(0))?;
        assert_eq!(untouched, 0);
        remember_github_account(&path, &second.account)?;
        assert!(!first.exists()?);
        assert!(disconnect_github_account(&path, &first.account).is_err());
        assert!(github_account(&path)?.as_ref() == Some(&second.account));
        assert!(second.exists()?);
        disconnect_github_account(&path, &second.account)?;
        assert!(!second.exists()?);
        Ok(())
    }

    #[test]
    fn github_account_and_destination_retain_only_their_own_credentials() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("cloud.sqlite3");
        let first = Sample::create("synthetic-first")?;
        let second = Sample::create("synthetic-second")?;
        let blank = load(&path, Provider::Github)?;
        let mut config = blank.config.clone();
        config.owner = "test-owner".into();
        config.repo = "test-repo".into();
        let pat = save(&path, &blank, config.clone(), "synthetic-pat")?;
        remember_github_account(&path, &first.account)?;
        assert_eq!(load(&path, Provider::Github)?.secret()?, "synthetic-pat");
        let saved = save(&path, &pat, config.clone(), &first.account.marker)?;
        let conn = db(&path)?;
        conn.execute("UPDATE destinations SET last_backup='sample receipt'", [])?;
        let dest = connection_key(&config)?;
        conn.execute(
            "INSERT INTO receipts(scope,dest,digest) VALUES('all',?1,'test')",
            [&dest],
        )?;
        conn.execute(
            "INSERT INTO ancestors(dest,snapshot) VALUES(?1,x'00')",
            [&dest],
        )?;
        let target = save(
            &path,
            &load(&path, Provider::Github)?,
            config.clone(),
            &first.account.marker,
        )?;
        assert_eq!(target.key, saved.key);
        let records: i64 = conn.query_row(
            "SELECT (SELECT count(*) FROM receipts WHERE dest=?1) + (SELECT count(*) FROM ancestors WHERE dest=?1)",
            [&dest], |row| row.get(0))?;
        assert_eq!(records, 2);
        assert_eq!(target.last_backup.as_deref(), Some("sample receipt"));
        remember_github_account(&path, &second.account)?;
        assert!(first.exists()? && second.exists()?);
        assert!(target.uses_github_account(&first.account)?);
        assert!(!target.uses_github_account(&second.account)?);
        forget(&path, &target)?;
        assert!(!first.exists()? && second.exists()?);
        let blank = load(&path, Provider::Github)?;
        assert!(save(&path, &blank, config.clone(), &first.account.marker).is_err());
        let target = save(&path, &blank, config.clone(), &second.account.marker)?;
        forget(&path, &target)?;
        assert!(second.exists()?);
        let target = save(
            &path,
            &load(&path, Provider::Github)?,
            config,
            &second.account.marker,
        )?;
        disconnect_github_account(&path, &second.account)?;
        assert!(second.exists()? && target.uses_github_account(&second.account)?);
        forget(&path, &target)?;
        assert!(!second.exists()?);
        Ok(())
    }

    #[test]
    fn legacy_github_destination_keeps_its_login_without_an_account_record() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("legacy.sqlite3");
        let sample = Sample::create("legacy-example")?;
        let mut config = load(&path, Provider::Github)?.config;
        config.owner = "legacy-owner".into();
        config.repo = "legacy-repo".into();
        let key = Uuid::new_v4().to_string();
        struct TestKey<'a>(&'a str);
        impl Drop for TestKey<'_> {
            fn drop(&mut self) {
                let _ = cloud_secrets::erase(self.0);
            }
        }
        let _cleanup = TestKey(&key);
        cloud_secrets::save(&key, &sample.account.marker)?;
        assert_eq!(
            cloud_secrets::read_optional(&key)?.as_ref(),
            Some(&sample.account.marker)
        );
        db(&path)?.execute(
            "INSERT INTO destinations(provider,config,credential) VALUES(?1,?2,?3)",
            params![
                Provider::Github.label(),
                serde_json::to_string(&config)?,
                key
            ],
        )?;
        assert!(github_account(&path)?.is_none());
        let target = load(&path, Provider::Github)?;
        config.branch = "existing".into();
        let edited = save(&path, &target, config, "")?;
        assert!(
            sample.exists()?,
            "synthetic namespace missing after editing legacy destination"
        );
        assert!(
            edited.uses_github_account(&sample.account)?,
            "legacy credential no longer holds marker"
        );
        let conn = db(&path)?;
        conn.execute_batch("CREATE TRIGGER simulate_failure BEFORE INSERT ON retired_cloud_credentials BEGIN SELECT RAISE(ABORT,'example failure'); END;")?;
        assert!(forget(&path, &edited).is_err());
        assert!(
            sample.exists()?
                && load(&path, Provider::Github)?.uses_github_account(&sample.account)?
        );
        conn.execute("DROP TRIGGER simulate_failure", [])?;
        forget(&path, &edited)?;
        assert!(!sample.exists()?, "legacy namespace survived cleanup");
        assert!(
            cloud_secrets::read_optional(&key)?.is_none(),
            "legacy key survived cleanup"
        );
        Ok(())
    }

    #[test]
    fn rollback_preserves_authorization_and_restart_retries_deferred_cleanup() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("cloud.sqlite3");
        let sample = Sample::create("test-retry")?;
        remember_github_account(&path, &sample.account)?;
        let mut conn = db(&path)?;
        conn.execute_batch("CREATE TRIGGER simulated_failure BEFORE INSERT ON retired_cloud_credentials BEGIN SELECT RAISE(ABORT,'test rollback'); END;")?;
        assert!(disconnect_github_account(&path, &sample.account).is_err());
        assert!(github_account(&path)?.as_ref() == Some(&sample.account) && sample.exists()?);
        conn.execute("DROP TRIGGER simulated_failure", [])?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM github_browser_account", [])?;
        retire_credential(&tx, None, Some(&sample.account.marker))?;
        tx.commit()?;
        drop(conn);
        assert!(sample.exists()?);
        assert!(github_account(&path)?.is_none());
        assert!(
            !sample.exists()?,
            "orphaned namespace survived deferred cleanup"
        );
        Ok(())
    }
}
