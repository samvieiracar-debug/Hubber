use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binding {
    pub workspace: String,
    pub manager: String,
    pub place: String,
    pub universe: String,
}

impl Binding {
    pub fn tracked(&self) -> bool {
        !self.workspace.is_empty()
    }
    pub fn publishing(&self) -> bool {
        self.tracked()
            && !self.manager.is_empty()
            && !self.place.is_empty()
            && !self.universe.is_empty()
    }

    fn normalized(&self) -> Result<Self> {
        let value = Self {
            workspace: self.workspace.trim().to_owned(),
            manager: self.manager.trim().to_owned(),
            place: self.place.trim().to_owned(),
            universe: self.universe.trim().to_owned(),
        };
        if value == Self::default() {
            return Ok(value);
        }
        let workspace = Path::new(&value.workspace);
        ensure!(
            is_local_absolute(workspace) && workspace.is_dir(),
            "Escolha uma pasta de trabalho local existente."
        );
        ensure!(
            is_local_absolute(&workspace.canonicalize()?),
            "Escolha uma pasta de trabalho local existente."
        );
        if !value.manager.is_empty() || !value.place.is_empty() || !value.universe.is_empty() {
            ensure!(
                Uuid::parse_str(&value.manager).is_ok(),
                "Informe o UUID do chat gerente."
            );
            for id in [&value.place, &value.universe] {
                ensure!(
                    id.bytes().all(|b| b.is_ascii_digit())
                        && id.parse::<u64>().is_ok_and(|v| v > 0),
                    "Informe Place ID e Universe ID numéricos."
                );
            }
        }
        Ok(value)
    }
}

pub(crate) fn is_local_absolute(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        path.is_absolute()
            && matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
    }
    #[cfg(not(windows))]
    {
        path.is_absolute()
    }
}

fn db_path(profile: &Path) -> PathBuf {
    profile.with_file_name("integracoes-locais.sqlite3")
}

pub fn read(profile: &Path, id: &str) -> Result<Binding> {
    let path = db_path(profile);
    if !path.try_exists()? {
        return Ok(Binding::default());
    }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let entry: Option<String> = conn
        .query_row(
            "SELECT config FROM integrações WHERE projeto=?1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    match entry {
        Some(text) => Ok(
            serde_json::from_str(&text).context("Configuração local de integração inválida.")?
        ),
        None => Ok(Binding::default()),
    }
}

pub fn save(profile: &Path, id: &str, previous: &Binding, new: &Binding) -> Result<Binding> {
    let new = new.normalized()?;
    let mut conn = Connection::open(db_path(profile))?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS integrações(projeto TEXT PRIMARY KEY, config TEXT NOT NULL)",
    )?;
    let old: Option<String> = tx
        .query_row(
            "SELECT config FROM integrações WHERE projeto=?1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    let current: Binding = old
        .map(|s| serde_json::from_str(&s))
        .transpose()?
        .unwrap_or_default();
    ensure!(
        &current == previous,
        "A integração foi alterada em outra janela. Abra o projeto novamente."
    );
    if new == Binding::default() {
        tx.execute("DELETE FROM integrações WHERE projeto=?1", [id])?;
    } else {
        tx.execute("INSERT INTO integrações VALUES (?1,?2) ON CONFLICT(projeto) DO UPDATE SET config=excluded.config",params![id,serde_json::to_string(&new)?])?;
    }
    tx.commit()?;
    Ok(new)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn project_binding_requires_local_opt_in_and_is_scoped_to_profile() -> Result<()> {
        let root = tempfile::tempdir()?;
        let a = root.path().join("a");
        let b = root.path().join("b");
        std::fs::create_dir_all(&a)?;
        std::fs::create_dir_all(&b)?;
        let ap = a.join("hub.sqlite3");
        let bp = b.join("hub.sqlite3");
        let blank = Binding::default();
        assert!(!read(&ap, "example")?.tracked());
        let active = Binding {
            workspace: a.display().to_string(),
            ..Default::default()
        };
        save(&ap, "example", &blank, &active)?;
        assert!(read(&ap, "example")?.tracked());
        assert!(!read(&bp, "example")?.tracked());
        assert!(!read(&ap, "other")?.tracked());
        assert!(save(&ap, "example", &blank, &blank).is_err());
        save(&ap, "example", &active, &blank)?;
        assert!(!read(&ap, "example")?.tracked());
        Ok(())
    }
}
