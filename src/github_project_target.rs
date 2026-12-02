use super::{GithubAccount, db, read_account};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub owner: String,
    pub name: String,
    pub branch: String,
    pub private: bool,
}

fn read(connection: &Connection, project: &str) -> Result<Option<Target>> {
    Ok(connection
        .query_row(
            "SELECT owner,name,branch,private FROM project_code_targets WHERE project=?1",
            [project],
            |row| {
                Ok(Target {
                    owner: row.get(0)?,
                    name: row.get(1)?,
                    branch: row.get(2)?,
                    private: row.get(3)?,
                })
            },
        )
        .optional()?)
}

pub(crate) fn load(path: &Path, project: &str) -> Result<Option<Target>> {
    read(&db(path)?, project)
}

pub(crate) fn clear(path: &Path, project: &str, expected: Option<&Target>) -> Result<()> {
    let mut catalogue = db(path)?;
    let tx = catalogue.transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure!(
        read(&tx, project)?.as_ref() == expected,
        "O repositório do projeto mudou."
    );
    tx.execute(
        "DELETE FROM project_code_targets WHERE project=?1",
        [project],
    )?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn valid_branch(name: &str) -> bool {
    !name.is_empty()
        && name != "HEAD"
        && name != "@"
        && !name.starts_with('-')
        && !name.ends_with('.')
        && !name.contains("..")
        && !name.contains("@{")
        && !name
            .bytes()
            .any(|b| b <= b' ' || b == 127 || b"~^:?*[\\".contains(&b))
        && name
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"))
}

pub(crate) fn save(
    path: &Path,
    project: &str,
    account: &GithubAccount,
    expected: Option<&Target>,
    target: &Target,
) -> Result<()> {
    ensure!(
        !project.trim().is_empty() && !target.owner.is_empty() && !target.name.is_empty(),
        "Escolha o projeto e o repositório."
    );
    ensure!(
        valid_branch(&target.branch),
        "Informe um nome de branch Git válido."
    );
    let mut conn = db(path)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure!(
        read_account(&tx)?.as_ref() == Some(account),
        "A conta GitHub mudou. Abra novamente o seletor."
    );
    let current = read(&tx, project)?;
    ensure!(
        current.as_ref() == expected || current.as_ref() == Some(target),
        "O destino de código mudou em outra janela. Recarregue o destino antes de salvar."
    );
    tx.execute("INSERT INTO project_code_targets(project,owner,name,branch,private) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(project) DO UPDATE SET owner=excluded.owner,name=excluded.name,branch=excluded.branch,private=excluded.private", params![project,target.owner,target.name,target.branch,target.private])?;
    tx.commit()?;
    Ok(())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[test]
    fn saves_code_per_project_before_cloning_without_changing_backup() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("cloud.sqlite3");
        let account = GithubAccount {
            login: "example".into(),
            marker: format!("hub-github-gcm-v1:{}", uuid::Uuid::new_v4()),
        };
        crate::cloud::remember_github_account(&path, &account)?;
        let public = Target {
            owner: "example".into(),
            name: "code".into(),
            branch: "release/test".into(),
            private: false,
        };
        save(&path, "project-a", &account, None, &public)?;
        assert_eq!(load(&path, "project-a")?, Some(public.clone()));
        assert!(load(&path, "project-b")?.is_none());
        let changed = Target {
            branch: "main".into(),
            ..public.clone()
        };
        assert!(save(&path, "project-a", &account, None, &changed).is_err());
        save(&path, "project-a", &account, Some(&public), &changed)?;
        let other = GithubAccount {
            login: "another".into(),
            marker: account.marker.clone(),
        };
        assert!(save(&path, "project-a", &other, Some(&changed), &public).is_err());
        assert!(!crate::cloud::load(&path, crate::cloud::Provider::Github)?.ready());
        Ok(())
    }
}
