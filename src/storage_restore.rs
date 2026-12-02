use super::*;
use rusqlite::OpenFlags;
use std::{collections::HashMap, fs};

fn integrity(db: &Sqlite) -> Result<()> {
    let result: String = db.pragma_query_value(None, "integrity_check", |r| r.get(0))?;
    ensure!(
        result == "ok",
        "O banco selecionado não passou na verificação de integridade."
    );
    ensure!(
        !db.prepare("PRAGMA foreign_key_check")?.exists([])?,
        "O banco contém referências inválidas."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn credential(store: &Store, name: &str) -> Result<String> {
        store.save_connection(&Connection {
            id: name.to_owned(),
            label: name.to_owned(),
            instructions: "Local".to_owned(),
            guide_format: Default::default(),
            collaboration: false,
            create_permissions: None,
            hub_permissions: Vec::new(),
            grants: vec![Grant {
                project_id: "arena".into(),
                actions: vec!["project.read".into()],
            }],
            enabled: true,
        })?;
        store.issue_token(name)
    }

    #[test]
    fn restores_a_legacy_snapshot_preserves_local_settings_and_keeps_prior_copy() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let store = Store::open_profile(&scratch.path().join("local"))?;
        let remote = Store::open_profile(&scratch.path().join("outro-pc"))?;
        store.create_project("arena", "Atual")?;
        store.create_project("retirado", "Só local")?;
        remote.create_project("arena", "Restaurado")?;
        remote.create_project("inserido", "Só remoto")?;
        let token = credential(&store, "local")?;
        store.db()?.execute(
            "INSERT INTO connection_project_requests VALUES ('local','cadastro','arena','Atual')",
            [],
        )?;
        let foreign = credential(&remote, "remoto")?;
        let local_folder = scratch.path().join("fontes-locais");
        fs::create_dir(&local_folder)?;
        store.set_project_folder("arena", Some(&local_folder))?;
        remote.set_project_folder("arena", Some(scratch.path()))?;
        let edition = store.settings()?;
        let mut prefs = edition.clone();
        prefs.language = crate::settings::Language::English;
        store.update_settings(&edition, &prefs)?;
        let copy = scratch.path().join("backup.sqlite3");
        remote.backup(&copy)?;
        // Schema v1 had only the core tables.
        Sqlite::open(&copy)?
            .execute_batch("DROP TABLE project_exports; DROP TABLE connection_guides; DROP TABLE connection_project_creation; DROP TABLE connection_project_requests; DROP TABLE deleted_projects;")?;
        let previous = store.restore_backup(&copy)?;
        assert_eq!(store.project("arena")?.name, "Restaurado");
        assert!(store.db()?.prepare("SELECT 1 FROM connection_project_requests WHERE connection_id='local' AND request_id='cadastro' AND project_id='arena'")?.exists([])?);
        assert_eq!(store.project_folder("arena")?, Some(local_folder));
        assert!(store.project("retirado").is_err());
        assert_eq!(store.sync_snapshot()?.get("retirado"), Some(&Value::Null));
        assert!(store.project("inserido").is_ok());
        assert!(
            store
                .authorize(&token)?
                .unwrap()
                .allows("arena", "project.read")
        );
        assert!(store.authorize(&foreign)?.is_none());
        assert_eq!(store.settings()?, prefs);
        assert_eq!(Store::open(previous)?.project("arena")?.name, "Atual");
        let bad = scratch.path().join("arquivo-invalido.sqlite3");
        fs::write(&bad, b"not a database")?;
        assert!(store.restore_backup(&bad).is_err());
        assert_eq!(store.project("arena")?.name, "Restaurado");
        Ok(())
    }

    #[test]
    fn public_backup_is_stable_and_restores_only_portable_records_and_deletions() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let source = Store::open_profile(&scratch.path().join("fonte"))?;
        source.create_project("arena", "Arena")?;
        let retired = source.create_project("retirado", "Removido")?;
        source.delete_project(&retired.id, &retired.name, retired.revision)?;
        let private = "REGISTRO-LOCAL-DO-MCP";
        let token = credential(&source, private)?;
        let folder = scratch.path().join("PASTA-SO-NESTE-PC");
        fs::create_dir(&folder)?;
        source.set_project_folder("arena", Some(&folder))?;
        let pat = "ghp_SomenteEmTeste01234567890";
        source.edit(
            "arena",
            pat,
            Change::Upsert {
                collection: "tasks".into(),
                id: "item".into(),
                patch: json!({"title":"Compartilhada","description":pat}),
                expected: None,
            },
        )?;
        let first = scratch.path().join("pub1.sqlite3");
        let second = scratch.path().join("pub2.sqlite3");
        source.backup_public(None, &first)?;
        source.backup_public(None, &second)?;
        let bytes = fs::read(&first)?;
        assert_eq!(bytes, fs::read(&second)?);
        for needle in [
            private.as_bytes(),
            token.as_bytes(),
            &token_digest(&token),
            b"PASTA-SO-NESTE-PC",
            pat.as_bytes(),
        ] {
            assert!(!bytes.windows(needle.len()).any(|w| w == needle));
        }
        let dest = Store::open_profile(&scratch.path().join("destino"))?;
        dest.restore_backup(&first)?;
        assert_eq!(
            dest.project("arena")?.data["tasks"][0]["title"],
            "Compartilhada"
        );
        assert_eq!(dest.sync_snapshot()?.get("retirado"), Some(&Value::Null));
        assert!(dest.connections()?.is_empty());
        let individual = scratch.path().join("individual-publico.sqlite3");
        source.backup_public(Some("arena"), &individual)?;
        assert!(
            !fs::read(&individual)?
                .windows("retirado".len())
                .any(|w| w == b"retirado")
        );
        dest.restore_project_backup("arena", &individual)?;
        Ok(())
    }

    #[test]
    fn project_snapshot_contains_just_its_board_and_history_and_restores_only_that_project()
    -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let store = Store::open_profile(&scratch.path().join("hub"))?;
        store.create_project("arena", "Arena original")?;
        let other = "SENTINELA-APENAS-EM-OUTRO-PROJETO";
        let private = "SENTINELA-CONEXAO-LOCAL";
        store.create_project("outro", other)?;
        store.create_project("terceiro", "Terceiro")?;
        let token = credential(&store, private)?;
        let mut connection = store.authorize(&token)?.unwrap();
        connection.grants.push(Grant {
            project_id: "outro".into(),
            actions: vec!["tasks.read".into(), "tasks.update".into()],
        });
        connection.grants.push(Grant {
            project_id: "terceiro".into(),
            actions: vec!["guide.read".into()],
        });
        connection.collaboration = true;
        store.save_connection(&connection)?;
        let other_token = credential(&store, "SEGUNDA-CONEXAO")?;
        let all_permissions = serde_json::to_value(store.connections()?)?;
        let task = Change::Upsert {
            collection: "tasks".into(),
            id: "tarefa".into(),
            patch: json!({"title":"Objetivo do quadro"}),
            expected: None,
        };
        store.edit("arena", "Autor da tarefa", task)?;
        let copy = scratch.path().join("individual.sqlite3");
        store.backup_project("arena", &copy)?;
        let raw = fs::read(&copy)?;
        assert!(!raw.windows(other.len()).any(|v| v == other.as_bytes()));
        assert!(!raw.windows(private.len()).any(|v| v == private.as_bytes()));
        for secret in [&token, &other_token] {
            let digest = token_digest(secret);
            assert!(
                !raw.windows(secret.len())
                    .any(|bytes| bytes == secret.as_bytes())
            );
            assert!(!raw.windows(digest.len()).any(|bytes| bytes == digest));
        }
        let snapshot = Sqlite::open_with_flags(&copy, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let projects: i64 =
            snapshot.query_row("SELECT COUNT(*) FROM projects", [], |r| r.get(0))?;
        let connections: i64 =
            snapshot.query_row("SELECT COUNT(*) FROM connections", [], |r| r.get(0))?;
        let foreign_history: i64 = snapshot.query_row(
            "SELECT COUNT(*) FROM history WHERE project_id<>'arena'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!((projects, connections, foreign_history), (1, 0, 0));
        drop(snapshot);
        store.edit(
            "arena",
            "Autor",
            Change::PatchProject {
                patch: json!({"name":"Depois"}),
                expected: None,
            },
        )?;
        let other_revision = store.project("outro")?.revision;
        let other_history = store.history("outro", None, 100)?;
        assert!(store.restore_backup(&copy).is_err());
        assert!(store.restore_project_backup("outro", &copy).is_err());
        let previous = store.restore_project_backup("arena", &copy)?;
        assert_eq!(serde_json::to_value(store.connections()?)?, all_permissions);
        assert!(
            store
                .authorize(&token)?
                .unwrap()
                .allows("outro", "tasks.update")
        );
        assert!(
            store
                .authorize(&token)?
                .unwrap()
                .allows("terceiro", "guide.read")
        );
        assert!(
            store
                .authorize(&other_token)?
                .unwrap()
                .allows("arena", "project.read")
        );
        let restored = store.project("arena")?;
        assert_eq!(restored.name, "Arena original");
        assert_eq!(restored.data["tasks"][0]["title"], "Objetivo do quadro");
        assert_eq!(store.project("outro")?.revision, other_revision);
        assert_eq!(
            store.history("outro", None, 100)?.len(),
            other_history.len()
        );
        assert_eq!(Store::open(previous)?.project("arena")?.name, "Depois");
        Ok(())
    }
}

fn validate(source: &Sqlite) -> Result<()> {
    let version: i64 = source.pragma_query_value(None, "user_version", |r| r.get(0))?;
    ensure!(
        version > 0 && version <= SCHEMA_VERSION,
        "Formato ou versão de banco incompatível com este Hub."
    );
    let tables: i64 = source.query_row(
        "SELECT count(*) FROM pragma_table_list WHERE schema='main' AND type='table'
         AND name IN ('settings','projects','history','connections')",
        [],
        |r| r.get(0),
    )?;
    ensure!(tables == 4, "O arquivo não é um backup de projetos do Hub.");
    ensure!(
        !source
            .prepare("SELECT id FROM projects GROUP BY id HAVING count(*) > 1 LIMIT 1")?
            .exists([])?,
        "Identificador duplicado no backup."
    );
    integrity(source)
}

fn safety_copy(path: &Path) -> Result<PathBuf> {
    let folder = path
        .parent()
        .context("Pasta do banco indisponível")?
        .join("backups");
    fs::create_dir_all(&folder)?;
    let destination = folder.join(format!(
        "antes-da-restauracao-{}-{}.sqlite3",
        Utc::now().format("%Y%m%d-%H%M%S"),
        uuid::Uuid::new_v4().simple()
    ));
    // A second handle sees the last commit while the caller's IMMEDIATE transaction bars all writers.
    let original = Sqlite::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    original
        .execute(
            "VACUUM INTO ?1",
            [destination.to_str().context("Caminho de backup inválido")?],
        )
        .context("Criar a cópia de segurança anterior à restauração")?;
    let backup = Sqlite::open_with_flags(&destination, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    integrity(&backup)?;
    Ok(destination)
}

#[derive(Default)]
struct LocalProject {
    revision: i64,
    folder: Option<String>,
    export: Option<String>,
}

fn local_projects(db: &Sqlite, project: Option<&str>) -> Result<HashMap<String, LocalProject>> {
    let mut query = db.prepare("SELECT p.id, p.revision, json_extract(p.data,'$.project.sourcePath'), e.directory
        FROM projects p LEFT JOIN project_exports e ON p.id=e.project_id WHERE ?1 IS NULL OR p.id=?1")?;
    let rows = query.query_map([project], |r| {
        Ok((
            r.get(0)?,
            LocalProject {
                revision: r.get(1)?,
                folder: r.get(2)?,
                export: r.get(3)?,
            },
        ))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn import_projects(
    source: &Sqlite,
    target: &Sqlite,
    local: &HashMap<String, LocalProject>,
) -> Result<()> {
    let mut query = source.prepare("SELECT id,name,revision,data FROM projects ORDER BY rowid")?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let name: String = row.get(1)?;
        let revision: i64 = row.get(2)?;
        validate_id(&id)?;
        validate_name(&name)?;
        ensure!(revision >= 0, "Revisão inválida no backup.");
        let mut data: Value = serde_json::from_str(&row.get::<_, String>(3)?)?;
        ensure!(data.is_object(), "Ficha inválida no backup.");
        let metadata = panel_object(&mut data, "project")?;
        // A source directory and export destinations belong to the PC that is restoring the project.
        metadata.remove("sourcePath");
        let previous = local.get(&id);
        if let Some(path) = previous.and_then(|old| old.folder.as_ref()) {
            metadata.insert("sourcePath".into(), json!(path));
        }
        let revision = revision
            .max(previous.map(|p| p.revision).unwrap_or_default())
            .checked_add(1)
            .context("Limite de revisões atingido")?;
        let project = Project {
            id,
            name,
            data,
            revision,
        };
        if previous.is_some() {
            target.execute(
                "UPDATE projects SET name=?1,revision=?2,data=?3 WHERE id=?4",
                params![
                    project.name,
                    project.revision,
                    serde_json::to_string(&project.data)?,
                    project.id
                ],
            )?;
        } else {
            ensure!(
                insert_project(target, &project)?,
                "Identificador duplicado no backup."
            );
        }
        if let Some(folder) = previous.and_then(|p| p.export.as_ref()) {
            target.execute(
                "INSERT INTO project_exports(project_id,directory) VALUES(?1,?2)",
                params![project.id, folder],
            )?;
        }
    }
    Ok(())
}

fn copy_history(
    source: &Sqlite,
    target: &Sqlite,
    project: Option<&str>,
    keep_ids: bool,
    public: bool,
) -> Result<()> {
    let mut source_query = source.prepare(
        "SELECT id,project_id,actor,description,timestamp,revision FROM history
        WHERE (?1 IS NULL OR project_id=?1) ORDER BY id",
    )?;
    let mut insert = target.prepare("INSERT INTO history(id,project_id,actor,description,timestamp,revision) VALUES(?1,?2,?3,?4,?5,?6)")?;
    let mut rows = source_query.query([project])?;
    while let Some(row) = rows.next()? {
        let id = if keep_ids {
            Some(row.get::<_, i64>(0)?)
        } else {
            None
        };
        let mut actor: String = row.get(2)?;
        let mut description: String = row.get(3)?;
        let mut when: String = row.get(4)?;
        if public {
            for text in [&mut actor, &mut description, &mut when] {
                if !sync::portable_text(text) {
                    *text = "Conteúdo local".into();
                }
            }
        }
        insert.execute(params![
            id,
            row.get::<_, String>(1)?,
            actor,
            description,
            when,
            row.get::<_, i64>(5)?
        ])?;
    }
    Ok(())
}

fn copy_tombstones(source: &Sqlite, target: &Sqlite, public: bool) -> Result<()> {
    if !source.prepare("SELECT 1 FROM pragma_table_list WHERE schema='main' AND type='table' AND name='deleted_projects'")?.exists([])? {
        return Ok(());
    }
    let mut deleted = source.prepare("SELECT id FROM deleted_projects ORDER BY id")?;
    let mut live = target.prepare("SELECT 1 FROM projects WHERE id=?1")?;
    let mut insert = target.prepare("INSERT OR IGNORE INTO deleted_projects(id) VALUES(?1)")?;
    for id in deleted.query_map([], |row| row.get::<_, String>(0))? {
        let id = id?;
        validate_id(&id)?;
        ensure!(
            !public || sync::portable_text(&id),
            "O identificador de um projeto excluído contém conteúdo local."
        );
        ensure!(
            !live.exists([&id])?,
            "O backup contém um projeto ativo e excluído com o mesmo identificador."
        );
        insert.execute([id])?;
    }
    Ok(())
}

fn record_restore(target: &Sqlite, project: Option<&str>) -> Result<()> {
    target.execute(
        "INSERT INTO history(project_id,actor,description,timestamp,revision)
        SELECT id,'Você','Backup restaurado',?1,revision FROM projects WHERE ?2 IS NULL OR id=?2",
        params![timestamp(), project],
    )?;
    Ok(())
}

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn write_project_backup(source: &Sqlite, id: &str, destination: &Path) -> Result<()> {
    write_backup(source, Some(id), destination, false)
}

fn write_backup(
    source: &Sqlite,
    scope: Option<&str>,
    destination: &Path,
    public: bool,
) -> Result<()> {
    ensure!(
        !destination.try_exists()?,
        "Já existe um arquivo nesse destino."
    );
    let folder = destination.parent().context("Pasta de destino inválida")?;
    let temp = Temp(folder.join(format!(".hub-backup-{}.tmp", uuid::Uuid::new_v4())));
    fs::File::create_new(&temp.0)?;
    let mut output = Sqlite::open(&temp.0)?;
    output.pragma_update(None, "foreign_keys", true)?;
    initialize_schema(&mut output)?;
    let tx = output.transaction()?;
    // Only restoreable records belong in a public SQLite file. Create a new database so
    // neither local settings nor deleted pages from the source can enter the backup.
    if public {
        tx.execute("DELETE FROM settings", [])?;
    }
    let mut ids =
        source.prepare("SELECT id FROM projects WHERE ?1 IS NULL OR id=?1 ORDER BY rowid")?;
    let mut found = false;
    for id in ids.query_map([scope], |r| r.get::<_, String>(0))? {
        let mut project = find_project(source, &id?)?;
        if public {
            project.data = sync::entry(&project)?["data"].take();
        }
        insert_project(&tx, &project)?;
        found = true;
    }
    ensure!(scope.is_none() || found, "Projeto não encontrado.");
    copy_history(source, &tx, scope, true, public)?;
    if let Some(id) = scope {
        tx.execute(
            "INSERT INTO settings(key,value) VALUES('backup-project',?1)",
            [id],
        )?;
    } else {
        copy_tombstones(source, &tx, public)?;
    }
    tx.commit()?;
    if public {
        output.execute_batch("VACUUM")?;
    }
    validate(&output)?;
    drop(output);
    profile::publish_new(&temp.0, destination)?;
    Ok(())
}

fn backup_project_id(db: &Sqlite) -> Result<Option<String>> {
    Ok(db
        .query_row(
            "SELECT value FROM settings WHERE key='backup-project'",
            [],
            |r| r.get(0),
        )
        .optional()?)
}

impl Store {
    pub fn backup_public(&self, project: Option<&str>, destination: &Path) -> Result<()> {
        let mut db = self.db()?;
        let snapshot = db.transaction()?;
        write_backup(&snapshot, project, destination, true)
    }

    pub fn backup_project(&self, project_id: &str, destination: &Path) -> Result<()> {
        let mut db = self.db()?;
        let snapshot = db.transaction()?;
        write_project_backup(&snapshot, project_id, destination)
    }

    pub fn restore_project_backup(&self, project_id: &str, source: &Path) -> Result<PathBuf> {
        self.restore_snapshot(source, Some(project_id))
    }

    pub fn restore_backup(&self, source: &Path) -> Result<PathBuf> {
        self.restore_snapshot(source, None)
    }

    fn restore_snapshot(&self, source: &Path, project: Option<&str>) -> Result<PathBuf> {
        ensure!(source.is_file(), "Arquivo de backup indisponível.");
        ensure!(
            source.canonicalize()? != self.path().canonicalize()?,
            "Selecione uma cópia de segurança diferente do banco ativo."
        );
        let mut source = Sqlite::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        source.pragma_update(None, "trusted_schema", false)?;
        let snapshot = source.transaction()?;
        validate(&snapshot)?;
        let scope = backup_project_id(&snapshot)?;
        ensure!(
            scope.as_deref() == project,
            "O escopo do backup não corresponde ao projeto ou à restauração geral escolhida."
        );
        if let Some(id) = project {
            let only: bool = snapshot.query_row(
                "SELECT count(*)=1 AND sum(id=?1)=1 FROM projects",
                [id],
                |r| r.get(0),
            )?;
            ensure!(
                only,
                "Este backup não contém exclusivamente o projeto escolhido."
            );
        }
        let mut db = self.db()?;
        let previous = self.with_project_links(&mut db,project.is_none(),|db| -> Result<_> {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let local = local_projects(&tx, project)?;
        let previous = if let Some(id) = project {
            ensure!(local.contains_key(id), "Projeto de destino não encontrado.");
            let folder = self
                .path()
                .parent()
                .context("Pasta do banco indisponível")?
                .join("backups");
            fs::create_dir_all(&folder)?;
            let previous = folder.join(format!(
                "projeto-antes-da-restauracao-{}.sqlite3",
                uuid::Uuid::new_v4().simple()
            ));
            write_project_backup(&tx, id, &previous)?;
            previous
        } else {
            safety_copy(self.path())?
        };
        if project.is_none() {
            let mut present = snapshot.prepare("SELECT 1 FROM projects WHERE id=?1")?;
            for id in local.keys() {
                if !present.exists([id])? {
                    delete_project_rows(&tx,id)?;
                }
            }
        }
        tx.execute(
            "DELETE FROM project_exports WHERE ?1 IS NULL OR project_id=?1",
            [project],
        )?;
        tx.execute(
            "DELETE FROM history WHERE ?1 IS NULL OR project_id=?1",
            [project],
        )?;
        import_projects(&snapshot, &tx, &local)?;
        copy_history(&snapshot, &tx, project, project.is_none(), false)?;
        record_restore(&tx, project)?;
        if project.is_none() {
            copy_tombstones(&snapshot, &tx, false)?;
            // Only a full restore can remove a project and leave its old grant dangling.
            tx.execute_batch("UPDATE connections SET grants=(SELECT json_group_array(json(g.value))
               FROM json_each(connections.grants) g JOIN projects p ON p.id=json_extract(g.value,'$.project_id'));")?;
        }
        tx.execute(
            "INSERT OR IGNORE INTO settings(key,value) VALUES('initialized',?1)",
            [timestamp()],
        )?;
        git_trust::forget(self, &tx, project)?;
        tx.commit()?;
        Ok(previous)
        })?;
        drop(db);
        self.retry_exports()?;
        Ok(previous)
    }
}
