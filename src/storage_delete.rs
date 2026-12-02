use super::*;

// Call under an IMMEDIATE transaction; the caller may also attach local-only catalogues.
pub(super) fn delete_project_rows(db: &Sqlite, id: &str) -> Result<()> {
    validate_id(id)?;
    db.execute(
        "INSERT OR IGNORE INTO retired_creation_requests(connection_id,request_id)
         SELECT connection_id,request_id FROM connection_project_requests WHERE project_id=?1",
        [id],
    )?;
    db.execute(
        "UPDATE connections SET grants=(SELECT json_group_array(json(value))
         FROM json_each(connections.grants) WHERE json_extract(value,'$.project_id') IS NOT ?1)
         WHERE EXISTS (SELECT 1 FROM json_each(connections.grants) WHERE json_extract(value,'$.project_id')=?1)",
        [id],
    )?;
    db.execute("DELETE FROM project_exports WHERE project_id=?1", [id])?;
    db.execute("DELETE FROM history WHERE project_id=?1", [id])?;
    db.execute("DELETE FROM projects WHERE id=?1", [id])?;
    db.execute(
        "INSERT OR IGNORE INTO deleted_projects(id) VALUES(?1)",
        [id],
    )?;

    for (_, alias, table, column) in LOCAL_LINKS {
        if db
            .prepare("SELECT 1 FROM pragma_database_list WHERE name=?1")?
            .exists([alias])?
            && db
                .prepare(&format!(
                    "SELECT 1 FROM {alias}.sqlite_schema WHERE type='table' AND name=?1"
                ))?
                .exists([table])?
        {
            db.execute(
                &format!("DELETE FROM {alias}.{table} WHERE {column}=?1"),
                [id],
            )?;
        }
    }
    Ok(())
}

const LOCAL_LINKS: [(&str, &str, &str, &str); 2] = [
    (
        "hub-nuvem.sqlite3",
        "hub_cloud_links",
        "project_code_targets",
        "project",
    ),
    (
        "integracoes-locais.sqlite3",
        "hub_agent_links",
        "integrações",
        "projeto",
    ),
];

impl Store {
    pub(super) fn with_project_links<T>(
        &self,
        db: &mut Sqlite,
        needed: bool,
        operation: impl FnOnce(&mut Sqlite) -> Result<T>,
    ) -> Result<T> {
        if !needed {
            return operation(db);
        }
        let mut attached = Vec::new();
        let outcome = (|| {
            for (file, alias, _, _) in LOCAL_LINKS {
                let path = self.profile_path().with_file_name(file);
                if path.try_exists()? {
                    db.execute(
                        &format!("ATTACH DATABASE ?1 AS {alias}"),
                        [path.to_str().context("Caminho de perfil inválido.")?],
                    )?;
                    attached.push(alias);
                }
            }
            operation(db)
        })();
        let mut cleanup = Ok(());
        for alias in attached.into_iter().rev() {
            if let Err(err) = db.execute_batch(&format!("DETACH DATABASE {alias}")) {
                cleanup = Err(err);
            }
        }
        let value = outcome?;
        cleanup.context("Fechar catálogos locais do projeto")?;
        Ok(value)
    }

    pub fn delete_project(&self, id: &str, name: &str, revision: i64) -> Result<()> {
        let mut db = self.db()?;
        self.with_project_links(&mut db, true, |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let project = find_project(&tx, id)?;
            ensure!(
                project.revision == revision && project.name == name,
                "A ficha mudou. Abra o projeto novamente e confira antes de excluir."
            );
            delete_project_rows(&tx, id)?;
            git_trust::forget(self, &tx, Some(id))?;
            tx.commit()?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delete_only_confirmed_project_and_local_links_preserving_code_and_other_projects()
    -> Result<()> {
        let root = tempfile::tempdir()?;
        let store = Store::open_profile(root.path())?;
        let project = store.create_project("one", "Um")?;
        store.create_project("two", "Dois")?;
        let source = root.path().join("codigo");
        std::fs::create_dir(&source)?;
        std::fs::write(source.join("README.md"), "código independente")?;
        store.set_project_folder("one", Some(&source))?;
        let current = store.project("one")?;
        let connection = Connection {
            id: "test".into(),
            label: "Teste".into(),
            instructions: String::new(),
            guide_format: Default::default(),
            collaboration: false,
            create_permissions: Some(vec!["project.read".into()]),
            hub_permissions: Vec::new(),
            grants: ["one", "two"]
                .into_iter()
                .map(|id| Grant {
                    project_id: id.into(),
                    actions: vec!["project.read".into()],
                })
                .collect(),
            enabled: true,
        };
        store.save_connection(&connection)?;
        let token = store.issue_token(&connection.id)?;
        store.db()?.execute(
            "INSERT INTO connection_project_requests VALUES ('test','req','one','Um')",
            [],
        )?;
        for (file, _, table, column) in LOCAL_LINKS {
            let db = Sqlite::open(store.profile_path().with_file_name(file))?;
            db.execute_batch(&format!("CREATE TABLE {table}({column} TEXT PRIMARY KEY); INSERT INTO {table} VALUES('one'),('two');"))?;
        }
        assert!(
            store
                .delete_project("one", "nome errado", current.revision)
                .is_err()
        );
        assert!(
            store
                .delete_project("one", &project.name, current.revision - 1)
                .is_err()
        );
        store.delete_project("one", &current.name, current.revision)?;
        assert_eq!(store.projects()?.len(), 1);
        assert_eq!(store.project("two")?.name, "Dois");
        assert!(store.history("one", None, 10)?.is_empty());
        assert!(source.join("README.md").exists());
        assert_eq!(store.connections()?[0].grants.len(), 1);
        assert!(
            store
                .create_project_authorized(&token, "Um", Some("req"))
                .is_err()
        );
        for (file, _, table, column) in LOCAL_LINKS {
            let db = Sqlite::open(store.profile_path().with_file_name(file))?;
            assert_eq!(
                db.query_row(&format!("SELECT {column} FROM {table}"), [], |r| r
                    .get::<_, String>(0))?,
                "two"
            );
        }
        Ok(())
    }
}
