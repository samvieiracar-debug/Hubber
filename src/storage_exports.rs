use super::*;
use std::{
    fs,
    io::{BufReader, Write},
};

const FORMAT: &str = "hub-projetos/ficha-1";

fn filename(id: &str) -> String {
    if id.len() <= 70
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        format!("ficha-{id}.json")
    } else {
        format!("ficha-{:x}.json", Sha256::digest(id.as_bytes()))
    }
}

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[derive(Deserialize)]
struct Header {
    format: String,
    origin: String,
    project: ProjectId,
}
#[derive(Deserialize)]
struct ProjectId {
    id: String,
}

fn write_snapshot(db: &Sqlite, project: &Project, directory: &Path) -> Result<()> {
    let origin: String = db.query_row(
        "SELECT value FROM settings WHERE key='export-id'",
        [],
        |r| r.get(0),
    )?;
    let destination = directory.join(filename(&project.id));
    let existing = destination.try_exists()?;
    if existing {
        let header: Header = serde_json::from_reader(BufReader::new(fs::File::open(&destination)?))
            .context("A pasta contém um arquivo com o mesmo nome que não pertence a este Hub.")?;
        ensure!(
            header.format == FORMAT && header.origin == origin && header.project.id == project.id,
            "O arquivo existente pertence a outro projeto ou perfil do Hub."
        );
    }
    let temp = Scratch(directory.join(format!(".hub-{}.tmp", uuid::Uuid::new_v4())));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp.0)?;
    #[derive(Serialize)]
    struct Export<'a> {
        format: &'a str,
        origin: &'a str,
        project: &'a Project,
    }
    let mut writer = std::io::BufWriter::new(&mut file);
    serde_json::to_writer_pretty(
        &mut writer,
        &Export {
            format: FORMAT,
            origin: &origin,
            project,
        },
    )?;
    writer.flush()?;
    drop(writer);
    file.sync_all()?;
    drop(file);
    if existing {
        fs::rename(&temp.0, &destination)?;
    } else {
        profile::publish_new(&temp.0, &destination)?;
    }
    Ok(())
}

fn sync_in_transaction(db: &Sqlite, id: &str) -> Result<()> {
    let target: Option<String> = db
        .query_row(
            "SELECT directory FROM project_exports WHERE project_id=?1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(target) = target {
        let project = find_project(db, id)?;
        write_snapshot(db, &project, Path::new(&target))
            .with_context(|| format!("Gravar a ficha em {target}"))?;
        db.execute(
            "UPDATE project_exports SET written_revision=?2 WHERE project_id=?1",
            params![id, project.revision],
        )?;
    }
    Ok(())
}

fn sync(db: &mut Sqlite, id: &str) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    sync_in_transaction(&tx, id)?;
    tx.commit()?;
    Ok(())
}

pub(super) fn sync_after_edit(db: &mut Sqlite, id: &str) {
    // The committed revision doubles as a durable retry signal when removable storage is offline.
    let pending = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM project_exports e JOIN projects p ON p.id=e.project_id
         WHERE p.id=?1 AND e.written_revision<>p.revision)",
        [id],
        |row| row.get::<_, bool>(0),
    );
    if matches!(pending, Ok(true)) {
        let _ = sync(db, id);
    }
}

impl Store {
    pub fn project_info_folder(&self, id: &str) -> Result<Option<PathBuf>> {
        let value: Option<String> = self
            .db()?
            .query_row(
                "SELECT directory FROM project_exports WHERE project_id=?1",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(value.map(PathBuf::from))
    }

    pub fn project_info_pending(&self, id: &str) -> Result<bool> {
        Ok(self.db()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM project_exports e JOIN projects p ON p.id=e.project_id
             WHERE p.id=?1 AND e.written_revision<>p.revision)",
            [id],
            |row| row.get(0),
        )?)
    }

    pub fn set_project_info_folder(&self, id: &str, folder: Option<&Path>) -> Result<()> {
        self.set_project_info_checked(id, folder, None)
    }

    pub(crate) fn set_project_info_checked(
        &self,
        id: &str,
        folder: Option<&Path>,
        agent: Option<(&str, Option<&Path>)>,
    ) -> Result<()> {
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some((token, expected)) = agent {
            let access = authorize(&tx, token)?.context("Conexão inválida")?;
            ensure!(access.allows(id, "project.settings.write"), "Acesso negado");
            let current: Option<String> = tx
                .query_row(
                    "SELECT directory FROM project_exports WHERE project_id=?1",
                    [id],
                    |row| row.get(0),
                )
                .optional()?;
            ensure!(
                current.as_deref().map(Path::new) == expected,
                "A pasta da ficha mudou."
            );
        }
        if let Some(folder) = folder {
            let folder = config::directory(folder, true)?;
            let folder = folder.to_str().context("Pasta da ficha inválida")?;
            tx.execute(
                "INSERT INTO project_exports(project_id,directory) VALUES(?1,?2) ON CONFLICT(project_id) DO UPDATE SET directory=excluded.directory, written_revision=-1",
                params![id, folder],
            )?;
            sync_in_transaction(&tx, id)?;
        } else {
            tx.execute("DELETE FROM project_exports WHERE project_id=?1", [id])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn sync_project_info(&self, id: &str) -> Result<()> {
        sync(&mut *self.db()?, id)
    }

    pub(super) fn retry_exports(&self) -> Result<()> {
        let ids: Vec<String> = self.db()?.prepare(
            "SELECT p.id FROM projects p JOIN project_exports e ON p.id=e.project_id WHERE e.written_revision<>p.revision",
        )?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        for id in ids {
            let _ = self.sync_project_info(&id);
        }
        Ok(())
    }
}
