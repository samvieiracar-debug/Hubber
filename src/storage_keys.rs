use super::*;
#[cfg(windows)]
use crate::windows_dpapi::{Operation, dpapi};

#[cfg(windows)]
pub(super) fn seal(db: &Sqlite, id: &str, digest: &[u8; 32], token: &str) -> Result<()> {
    let sealed = dpapi(Operation::Protect, token.as_bytes())?;
    db.execute(
        "INSERT INTO mcp_keys.saved(id,digest,sealed) VALUES(?1,?2,?3)
         ON CONFLICT(id) DO UPDATE SET digest=excluded.digest,sealed=excluded.sealed",
        params![id, &digest[..], sealed],
    )?;
    Ok(())
}

impl Store {
    #[cfg(windows)]
    pub(super) fn attach_keys(&self, db: &Sqlite) -> Result<()> {
        if !db
            .prepare("SELECT 1 FROM pragma_database_list WHERE name='mcp_keys'")?
            .exists([])?
        {
            let path = self.profile_path().with_file_name("chaves-mcp.sqlite3");
            db.execute(
                "ATTACH DATABASE ?1 AS mcp_keys",
                [path
                    .to_str()
                    .context("Pasta de credenciais indisponível.")?],
            )?;
        }
        db.execute_batch("CREATE TABLE IF NOT EXISTS mcp_keys.saved(id TEXT PRIMARY KEY,digest BLOB NOT NULL,sealed BLOB NOT NULL)")?;
        Ok(())
    }

    #[cfg(windows)]
    pub(super) fn forget_key_copy(&self, db: &Sqlite, id: &str) {
        if self
            .profile_path()
            .with_file_name("chaves-mcp.sqlite3")
            .exists()
            && self.attach_keys(db).is_ok()
        {
            let _ = db.execute("DELETE FROM mcp_keys.saved WHERE id=?1", [id]);
        }
        self.0
            .cached_keys
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
    }

    // Older releases stored only a digest. A successful request presents the original key.
    #[cfg(windows)]
    pub(super) fn remember_valid_key(&self, db: &Sqlite, id: &str, token: &str) {
        let digest = token_digest(token);
        let mut cached = self.0.cached_keys.lock().unwrap_or_else(|e| e.into_inner());
        if cached.get(id) == Some(&digest) {
            return;
        }
        // Failure to retain a local copy must not invalidate an authenticated client.
        if self
            .attach_keys(db)
            .and_then(|_| seal(db, id, &digest, token))
            .is_ok()
        {
            cached.insert(id.to_owned(), digest);
        }
    }

    #[cfg(windows)]
    pub fn copy_connection_key(&self, id: &str) -> Result<String> {
        let db = self.db()?;
        self.attach_keys(&db)?;
        let (digest, sealed): (Option<Vec<u8>>, Option<Vec<u8>>) = db
            .query_row(
                "SELECT c.token_hash,s.sealed FROM connections c LEFT JOIN mcp_keys.saved s
             ON s.id=c.id AND s.digest=c.token_hash WHERE c.id=?1 AND c.enabled=1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .context("A conexão está revogada ou já foi removida.")?;
        let digest = digest.context("Emita a primeira chave desta conexão.")?;
        let sealed = sealed.context("A versão anterior guardava apenas a verificação da chave. Reconecte um cliente que ainda tem a chave para recuperá-la aqui, ou emita uma nova.")?;
        let token = String::from_utf8(dpapi(Operation::Unprotect, &sealed)?)?;
        ensure!(
            token_digest(&token).as_slice() == digest,
            "A cópia local da chave está indisponível."
        );
        Ok(token)
    }

    #[cfg(not(windows))]
    pub fn copy_connection_key(&self, _: &str) -> Result<String> {
        bail!("A cópia protegida da chave MCP requer Windows.")
    }
}

#[cfg(all(windows, test))]
mod tests {
    use super::*;

    #[test]
    fn local_key_survives_restart_rotates_and_recovers_legacy_on_authentication() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let profile = temp.path().join("profile");
        let store = Store::open_profile(&profile)?;
        let mut connection = Connection {
            id: "test-copy".into(),
            label: "Teste".into(),
            instructions: String::new(),
            guide_format: Default::default(),
            collaboration: false,
            create_permissions: None,
            hub_permissions: vec![],
            grants: vec![],
            enabled: true,
        };
        store.save_connection(&connection)?;
        assert!(store.copy_connection_key(&connection.id).is_err());
        let first = store.issue_token(&connection.id)?;
        assert!(store.copy_connection_key(&connection.id)? == first);
        drop(store);
        let store = Store::open_profile(&profile)?;
        assert!(store.copy_connection_key(&connection.id)? == first);
        let current = store.issue_token(&connection.id)?;
        assert!(store.copy_connection_key(&connection.id)? == current);
        assert!(store.authorize(&first)?.is_none());
        let backup = temp.path().join("backup.sqlite3");
        store.backup(&backup)?;
        let copy = Sqlite::open(&backup)?;
        assert!(
            !copy
                .prepare("SELECT 1 FROM sqlite_schema WHERE name='saved'")?
                .exists([])?
        );
        let db = store.db()?;
        let sealed: Vec<u8> = db.query_row(
            "SELECT sealed FROM mcp_keys.saved WHERE id=?1",
            [&connection.id],
            |r| r.get(0),
        )?;
        assert!(
            !sealed
                .windows(current.len())
                .any(|part| part == current.as_bytes())
        );
        db.execute("DELETE FROM mcp_keys.saved", [])?;
        drop(db);
        drop(store);
        let store = Store::open_profile(&profile)?;
        assert!(store.copy_connection_key(&connection.id).is_err());
        assert!(store.authorize(&first)?.is_none());
        assert!(store.copy_connection_key(&connection.id).is_err());
        assert!(store.authorize(&current)?.is_some());
        assert!(store.copy_connection_key(&connection.id)? == current);
        connection.enabled = false;
        store.save_connection(&connection)?;
        assert!(store.copy_connection_key(&connection.id).is_err());
        connection.enabled = true;
        store.save_connection(&connection)?;
        assert!(store.authorize(&current)?.is_none());
        assert!(store.copy_connection_key(&connection.id).is_err());
        Ok(())
    }
}
