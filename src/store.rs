use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use chrono::{SecondsFormat, Utc};
use rusqlite::{Connection as Sqlite, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

#[path = "storage_config.rs"]
mod config;
#[path = "storage_delete.rs"]
mod deletion;
use deletion::delete_project_rows;
#[path = "storage_exports.rs"]
mod exports;
#[path = "git_trust.rs"]
pub(crate) mod git_trust;
#[path = "storage_keys.rs"]
mod keys;
#[path = "storage_profile.rs"]
mod profile;
#[path = "storage_restore.rs"]
mod restore;
#[path = "storage_sync.rs"]
mod sync;
pub(crate) use sync::read_sync_projects;

pub const ACTIONS: &[(&str, &str, bool)] = &[
    ("git.read", "Ver arquivos alterados e diffs", true),
    ("git.commit", "Criar commits na pasta de código", false),
    ("git.push", "Publicar commits com push", false),
    (
        "project.settings.read",
        "Consultar pastas e repositório de código",
        true,
    ),
    (
        "project.settings.write",
        "Configurar pastas e repositório de código",
        false,
    ),
    (
        "project.settings.public",
        "Permitir repositório público no GitHub para o código",
        false,
    ),
    ("project.read", "Ver dados do projeto", true),
    ("project.update", "Editar dados do projeto", false),
    ("guide.read", "Consultar guia", true),
    (
        "guide.update",
        "Editar o guia para agentes deste projeto",
        false,
    ),
    ("history.read", "Consultar histórico de alterações", true),
    ("tasks.read", "Ver tarefas e checklists", true),
    ("tasks.create", "Criar tarefas", false),
    ("tasks.update", "Editar tarefas", false),
    ("tasks.delete", "Excluir tarefas", false),
    ("checklist.update", "Marcar itens do checklist", false),
    ("versions.read", "Ver versões", true),
    ("versions.create", "Criar versões", false),
    ("versions.update", "Editar versões", false),
    ("versions.delete", "Excluir versões", false),
    ("commits.read", "Ver registros de commits na ficha", true),
    (
        "commits.create",
        "Adicionar registros de commits à ficha",
        false,
    ),
    ("commits.update", "Editar registros de commits", false),
    ("commits.delete", "Excluir registros de commits", false),
    ("notes.read", "Ver anotações", true),
    ("notes.create", "Criar anotações", false),
    ("notes.update", "Editar anotações", false),
    ("notes.delete", "Excluir anotações", false),
    ("reports.read", "Ver relatos", true),
    ("reports.create", "Criar relatos", false),
    ("reports.update", "Editar relatos", false),
    ("reports.delete", "Excluir relatos", false),
    ("agents.read", "Ver agentes", true),
    ("agentUpdates.read", "Ver atualizações de agentes", true),
    (
        "agentUpdates.create",
        "Registrar atualizações de agentes",
        false,
    ),
    (
        "agentUpdates.update",
        "Editar atualizações de agentes",
        false,
    ),
    (
        "agentUpdates.delete",
        "Excluir atualizações de agentes",
        false,
    ),
    ("build.read", "Ver etapas de desenvolvimento", true),
    ("build.create", "Criar etapas de desenvolvimento", false),
    ("build.update", "Editar etapas de desenvolvimento", false),
    ("build.delete", "Excluir etapas de desenvolvimento", false),
];

pub const HUB_ACTIONS: &[(&str, &str, bool)] = &[
    (
        "hub.settings.read",
        "Consultar pastas e destino de backup do Hub",
        true,
    ),
    (
        "hub.settings.write",
        "Configurar pastas e destino de backup do Hub",
        false,
    ),
    (
        "hub.settings.public",
        "Permitir repositório público no GitHub para backups",
        false,
    ),
];

const COLLECTIONS: &[&str] = &[
    "tasks",
    "versions",
    "commits",
    "notes",
    "reports",
    "build",
    "agents",
    "agentUpdates",
];

const SCHEMA_VERSION: i64 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub revision: i64,
    pub data: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProjectSummary {
    pub id: String,
    pub name: String,
    pub revision: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Change {
    PatchProject {
        patch: Value,
        expected: Option<Value>,
    },
    Upsert {
        collection: String,
        id: String,
        patch: Value,
        expected: Option<Value>,
    },
    Delete {
        collection: String,
        id: String,
    },
    Checklist {
        task_id: String,
        index: usize,
        done: bool,
        expected_text: Option<String>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: i64,
    pub project_id: String,
    pub actor: String,
    pub description: String,
    pub timestamp: String,
    pub revision: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub project_id: String,
    pub actions: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Connection {
    pub id: String,
    pub label: String,
    pub instructions: String,
    #[serde(default)]
    pub guide_format: crate::agent_guide::GuideFormat,
    #[serde(default)]
    pub collaboration: bool,
    /// None disables creation. Actions in Some apply only to projects this connection creates.
    #[serde(default)]
    pub create_permissions: Option<Vec<String>>,
    #[serde(default)]
    pub hub_permissions: Vec<String>,
    pub grants: Vec<Grant>,
    pub enabled: bool,
}

impl Connection {
    pub fn allows_hub(&self, action: &str) -> bool {
        self.enabled && self.hub_permissions.iter().any(|item| item == action)
    }

    pub fn allows(&self, project_id: &str, action: &str) -> bool {
        self.enabled
            && self.grants.iter().any(|grant| {
                grant.project_id == project_id && grant.actions.iter().any(|item| item == action)
            })
    }
}

#[derive(Clone)]
pub struct Store(Arc<Database>);

struct Database {
    settings_generation: std::sync::atomic::AtomicU64,
    #[cfg(windows)]
    cached_keys: Mutex<std::collections::HashMap<String, [u8; 32]>>,
    git_folders: git_trust::Folders,
    path: PathBuf,
    connection: Mutex<Sqlite>,
    profile_path: PathBuf,
    _session: Option<std::fs::File>,
    selection: Option<crate::installer_profile::Lease>,
    warning: Option<String>,
}

impl Store {
    #[cfg(test)]
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        Self::open_session(&path, &path, None, None, None)
    }

    fn open_session(
        path: &Path,
        profile_path: &Path,
        session: Option<std::fs::File>,
        warning: Option<String>,
        selection: Option<crate::installer_profile::Lease>,
    ) -> Result<Self> {
        if let Some(parent) = path.parent().filter(|item| !item.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).context("Criar a pasta de dados do hub")?;
        }
        let mut connection = Sqlite::open(path).context("Abrir o banco local do hub")?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.pragma_update(None, "foreign_keys", true)?;
        connection.pragma_update_and_check(None, "journal_mode", "WAL", |_| Ok(()))?;
        initialize_schema(&mut connection)?;
        Ok(Self(Arc::new(Database {
            settings_generation: Default::default(),
            #[cfg(windows)]
            cached_keys: Default::default(),
            git_folders: Default::default(),
            path: path.to_owned(),
            connection: Mutex::new(connection),
            profile_path: profile_path.to_owned(),
            _session: session,
            selection,
            warning,
        })))
    }

    pub fn path(&self) -> &Path {
        &self.0.path
    }

    #[cfg(test)]
    pub fn insert_fixture(&self, project: Project) -> Result<()> {
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(insert_project(&tx, &project)?, "Fixture ID in use");
        append_history(
            &tx,
            &project,
            "Fixture",
            "Projeto de teste criado",
            &timestamp(),
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn projects(&self) -> Result<Vec<ProjectSummary>> {
        let db = self.db()?;
        let mut statement = db.prepare("SELECT id, name, revision FROM projects ORDER BY rowid")?;
        let records = statement.query_map([], |row| {
            Ok(ProjectSummary {
                id: row.get(0)?,
                name: row.get(1)?,
                revision: row.get(2)?,
            })
        })?;
        Ok(records.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn project(&self, id: &str) -> Result<Project> {
        let db = self.db()?;
        find_project(&db, id)
    }

    pub fn create_project(&self, id: &str, name: &str) -> Result<Project> {
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (project, folder) = prepare_new_project(&tx, self.path(), id, name.trim(), "Você")?;
        commit_new_project(tx, folder)?;
        Ok(project)
    }

    pub fn create_project_authorized(
        &self,
        token: &str,
        name: &str,
        request_id: Option<&str>,
    ) -> Result<ProjectSummary> {
        let name = name.trim();
        validate_name(name)?;
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let connection = authorize(&tx, token)?.context("Conexão não autorizada")?;
        let actions = connection
            .create_permissions
            .context("Criação de projetos não autorizada")?;
        if let Some(key) = request_id {
            validate_id(key)?;
            ensure!(
                !tx.prepare("SELECT 1 FROM retired_creation_requests WHERE connection_id=?1 AND request_id=?2")?
                    .exists(params![connection.id, key])?,
                "O projeto criado por esta solicitação foi excluído."
            );
            let existing: Option<(String, String)> = tx.query_row(
                "SELECT project_id, name FROM connection_project_requests WHERE connection_id=?1 AND request_id=?2",
                params![connection.id, key], |row| Ok((row.get(0)?, row.get(1)?)),
            ).optional()?;
            if let Some((id, original_name)) = existing {
                ensure!(
                    original_name == name,
                    "O identificador da solicitação já foi usado para outra criação"
                );
                // Replay only the receipt originally returned, even if a grant or name changed later.
                return Ok(ProjectSummary {
                    id,
                    name: original_name,
                    revision: 1,
                });
            }
        }
        let id = uuid::Uuid::new_v4().to_string();
        let actor = format!("MCP · {}", connection.label);
        let (project, folder) = prepare_new_project(&tx, self.path(), &id, name, &actor)?;
        if !actions.is_empty() {
            let grant = Grant {
                project_id: id.clone(),
                actions,
            };
            tx.execute(
                "UPDATE connections SET grants=json_insert(grants, '$[#]', json(?1)) WHERE id=?2",
                params![serde_json::to_string(&grant)?, connection.id],
            )?;
        }
        if let Some(key) = request_id {
            tx.execute("INSERT INTO connection_project_requests(connection_id, request_id, project_id, name) VALUES (?1,?2,?3,?4)",
                params![connection.id, key, id, name])?;
        }
        commit_new_project(tx, folder)?;
        Ok(ProjectSummary {
            id: project.id,
            name: project.name,
            revision: project.revision,
        })
    }

    pub fn edit(&self, project_id: &str, actor: &str, change: Change) -> Result<Project> {
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let project = write_edit(&tx, find_project(&tx, project_id)?, actor, change)?;
        tx.commit()?;
        exports::sync_after_edit(&mut db, project_id);
        Ok(project)
    }

    pub fn edit_authorized(
        &self,
        project_id: &str,
        token: &str,
        action: &str,
        change: Change,
    ) -> Result<Project> {
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let connection = authorize(&tx, token)?.context("Conexão não autorizada")?;
        ensure!(
            connection.allows(project_id, action),
            "Ação não autorizada neste projeto"
        );
        let project = find_project(&tx, project_id)?;
        ensure!(
            required_action(&project, &change)? == action,
            "A ação não corresponde à alteração solicitada"
        );
        let actor = format!("MCP · {}", connection.label);
        let updated = write_edit(&tx, project, &actor, change)?;
        tx.commit()?;
        exports::sync_after_edit(&mut db, project_id);
        Ok(updated)
    }

    pub fn history(
        &self,
        project_id: &str,
        before: Option<i64>,
        limit: usize,
    ) -> Result<Vec<HistoryEntry>> {
        let db = self.db()?;
        let mut statement = db.prepare(
            "SELECT id, project_id, actor, description, timestamp, revision
             FROM history WHERE project_id = ?1 AND id < ?2
             ORDER BY id DESC LIMIT ?3",
        )?;
        let entries = statement.query_map(
            params![
                project_id,
                before.unwrap_or(i64::MAX),
                limit.min(500) as i64
            ],
            |row| {
                Ok(HistoryEntry {
                    id: row.get(0)?,
                    project_id: row.get(1)?,
                    actor: row.get(2)?,
                    description: row.get(3)?,
                    timestamp: row.get(4)?,
                    revision: row.get(5)?,
                })
            },
        )?;
        Ok(entries.collect::<rusqlite::Result<_>>()?)
    }

    pub fn backup(&self, destination: &Path) -> Result<()> {
        ensure!(
            !destination.try_exists()?,
            "Já existe um arquivo nesse destino"
        );
        let destination = destination
            .to_str()
            .context("O caminho do backup não é válido")?;
        self.db()?
            .execute("VACUUM INTO ?1", [destination])
            .context("Gravar a cópia do banco")?;
        Ok(())
    }

    pub fn connections(&self) -> Result<Vec<Connection>> {
        let db = self.db()?;
        let mut statement = db.prepare(&format!("{CONNECTION_QUERY} ORDER BY label, id"))?;
        let records = statement.query_map([], read_connection)?;
        records.map(|record| decode_connection(record?)).collect()
    }

    #[cfg(test)]
    pub fn save_connection(&self, connection: &Connection) -> Result<()> {
        let base = self
            .connections()?
            .into_iter()
            .find(|saved| saved.id == connection.id);
        self.save_connection_checked(connection, base.as_ref())
    }

    pub fn save_connection_checked(
        &self,
        proposed: &Connection,
        original: Option<&Connection>,
    ) -> Result<()> {
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = tx
            .query_row(
                &format!("{CONNECTION_QUERY} WHERE connections.id=?1"),
                [&proposed.id],
                read_connection,
            )
            .optional()?
            .map(decode_connection)
            .transpose()?;
        let connection = match (original, current) {
            (Some(base), Some(current)) => merge_connection(base, proposed, &current)?,
            (None, None) => proposed.clone(),
            _ => bail!("A conexão mudou. Reabra as permissões para conferir."),
        };
        validate_id(&connection.id)?;
        let label = connection.label.trim();
        validate_name(label)?;
        ensure!(
            connection.instructions.len() <= 32_000,
            "Instruções maiores que 32 KB"
        );
        let grants = serde_json::to_string(&connection.grants)?;
        ensure!(
            connection
                .hub_permissions
                .iter()
                .all(|action| HUB_ACTIONS.iter().any(|(key, _, _)| key == action)),
            "A conexão contém uma permissão do Hub desconhecida"
        );
        if let Some(actions) = &connection.create_permissions {
            validate_actions(actions)?;
        }
        for grant in &connection.grants {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
                [&grant.project_id],
                |row| row.get(0),
            )?;
            ensure!(exists, "A permissão aponta para um projeto inexistente");
            validate_actions(&grant.actions)?;
        }
        tx.execute(
            "INSERT INTO connections(id, label, instructions, grants, enabled)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET
                label = excluded.label,
                instructions = excluded.instructions,
                grants = excluded.grants,
                enabled = excluded.enabled,
                token_hash = CASE WHEN excluded.enabled THEN connections.token_hash ELSE NULL END",
            params![
                connection.id,
                label,
                connection.instructions,
                grants,
                connection.enabled
            ],
        )?;
        tx.execute(
            "INSERT INTO connection_guides(id, format, collaboration) VALUES (?1,?2,?3)
             ON CONFLICT(id) DO UPDATE SET format=excluded.format, collaboration=excluded.collaboration",
            params![connection.id, connection.guide_format.code(), connection.collaboration],
        )?;
        if let Some(actions) = &connection.create_permissions {
            tx.execute(
                "INSERT INTO connection_project_creation(id,actions) VALUES (?1,?2)
                 ON CONFLICT(id) DO UPDATE SET actions=excluded.actions",
                params![connection.id, serde_json::to_string(actions)?],
            )?;
        } else {
            tx.execute(
                "DELETE FROM connection_project_creation WHERE id=?1",
                [&connection.id],
            )?;
        }
        tx.execute(
            "INSERT INTO connection_hub_permissions(id, actions) VALUES(?1, ?2)
             ON CONFLICT(id) DO UPDATE SET actions = excluded.actions",
            params![
                connection.id,
                serde_json::to_string(&connection.hub_permissions)?
            ],
        )?;
        tx.commit()?;
        #[cfg(windows)]
        if !connection.enabled {
            self.forget_key_copy(&db, &connection.id);
        }
        Ok(())
    }

    pub fn issue_token(&self, connection_id: &str) -> Result<String> {
        let mut random = [0u8; 32];
        getrandom::fill(&mut random).map_err(|error| anyhow!("Gerar a credencial: {error}"))?;
        let mut token = String::with_capacity(68);
        token.push_str("hub_");
        for byte in random {
            write!(token, "{byte:02x}")?;
        }

        let mut db = self.db()?;
        #[cfg(windows)]
        self.attach_keys(&db)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let digest = token_digest(&token);
        let changed = tx.execute(
            "UPDATE connections SET token_hash = ?1 WHERE id = ?2 AND enabled = 1",
            params![&digest[..], connection_id],
        )?;
        ensure!(
            changed == 1,
            "Ative a conexão antes de gerar uma credencial"
        );
        #[cfg(windows)]
        keys::seal(&tx, connection_id, &digest, &token)?;
        tx.commit()?;
        Ok(token)
    }

    pub fn authorize(&self, token: &str) -> Result<Option<Connection>> {
        let db = self.db()?;
        let connection = authorize(&db, token)?;
        #[cfg(windows)]
        if let Some(connection) = &connection {
            self.remember_valid_key(&db, &connection.id, token);
        }
        Ok(connection)
    }

    pub(crate) fn notify_settings_changed(&self) {
        self.0
            .settings_generation
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    pub(crate) fn settings_generation(&self) -> u64 {
        self.0
            .settings_generation
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    fn db(&self) -> Result<MutexGuard<'_, Sqlite>> {
        self.0
            .connection
            .lock()
            .map_err(|_| anyhow!("Banco local indisponível"))
    }
}

fn initialize_schema(db: &mut Sqlite) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version: i64 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
    ensure!(
        version <= SCHEMA_VERSION,
        "Este banco foi criado por uma versão mais nova do hub"
    );
    if version == 0 {
        tx.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE projects (
                 id TEXT PRIMARY KEY,
                 name TEXT NOT NULL,
                 revision INTEGER NOT NULL CHECK(revision >= 0),
                 data TEXT NOT NULL
             );
             CREATE TABLE history (
                 id INTEGER PRIMARY KEY,
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 actor TEXT NOT NULL,
                 description TEXT NOT NULL,
                 timestamp TEXT NOT NULL,
                 revision INTEGER NOT NULL
             );
             CREATE INDEX history_project ON history(project_id, id DESC);
             CREATE TABLE connections (
                 id TEXT PRIMARY KEY,
                 label TEXT NOT NULL,
                 instructions TEXT NOT NULL,
                 grants TEXT NOT NULL,
                 enabled INTEGER NOT NULL CHECK(enabled IN (0, 1)),
                 token_hash BLOB UNIQUE
             );",
        )?;
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS connection_guides (
        id TEXT PRIMARY KEY REFERENCES connections(id) ON DELETE CASCADE,
        format TEXT NOT NULL, collaboration INTEGER NOT NULL DEFAULT 0 CHECK(collaboration IN (0,1))
    );
    CREATE TABLE IF NOT EXISTS connection_project_creation (
        id TEXT PRIMARY KEY REFERENCES connections(id) ON DELETE CASCADE,
        actions TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS connection_hub_permissions (
        id TEXT PRIMARY KEY REFERENCES connections(id) ON DELETE CASCADE,
        actions TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS connection_project_requests (
        connection_id TEXT NOT NULL REFERENCES connections(id) ON DELETE CASCADE,
        request_id TEXT NOT NULL, project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
        name TEXT NOT NULL, PRIMARY KEY(connection_id, request_id)
    );",
    )?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS project_exports (
        project_id TEXT PRIMARY KEY REFERENCES projects(id),
        directory TEXT NOT NULL, written_revision INTEGER NOT NULL DEFAULT -1
    );
    CREATE TABLE IF NOT EXISTS deleted_projects(id TEXT PRIMARY KEY);
    CREATE TRIGGER IF NOT EXISTS clear_project_deletion AFTER INSERT ON projects
      BEGIN DELETE FROM deleted_projects WHERE id=NEW.id; END;
    CREATE TABLE IF NOT EXISTS retired_creation_requests (
        connection_id TEXT NOT NULL REFERENCES connections(id) ON DELETE CASCADE,
        request_id TEXT NOT NULL, PRIMARY KEY(connection_id,request_id)
    );",
    )?;
    tx.execute(
        "INSERT OR IGNORE INTO settings(key,value) VALUES('export-id',?1)",
        [uuid::Uuid::new_v4().to_string()],
    )?;
    // Older releases seed an inventory when this marker is absent. An empty new
    // profile is already initialized, even before its owner creates a project.
    tx.execute(
        "INSERT OR IGNORE INTO settings(key,value) VALUES('initialized',?1)",
        [timestamp()],
    )?;
    tx.commit()?;
    Ok(())
}

fn prepare_new_project(
    db: &Sqlite,
    db_path: &Path,
    id: &str,
    name: &str,
    actor: &str,
) -> Result<(Project, Option<config::NewFolder>)> {
    validate_id(id)?;
    validate_name(name)?;
    let mut project = Project {
        id: id.to_owned(),
        name: name.to_owned(),
        revision: 1,
        data: json!({ "project": { "name": name } }),
    };
    ensure!(
        insert_project(db, &project)?,
        "Esse identificador de projeto já existe"
    );
    let folder = config::prepare_project_folder(db, db_path, name)?;
    if let Some(folder) = &folder {
        project.data["project"]["sourcePath"] = json!(folder.path);
        db.execute(
            "UPDATE projects SET data=?1 WHERE id=?2",
            params![serde_json::to_string(&project.data)?, id],
        )?;
    }
    append_history(db, &project, actor, "Projeto criado", &timestamp())?;
    Ok((project, folder))
}

fn commit_new_project(
    tx: rusqlite::Transaction<'_>,
    folder: Option<config::NewFolder>,
) -> Result<()> {
    tx.commit()?;
    if let Some(mut folder) = folder {
        folder.committed = true;
    }
    Ok(())
}

fn insert_project(db: &Sqlite, project: &Project) -> Result<bool> {
    let data = serde_json::to_string(&project.data)?;
    let rows = db.execute(
        "INSERT INTO projects(id, name, revision, data) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(id) DO NOTHING",
        params![project.id, project.name, project.revision, data],
    )?;
    Ok(rows == 1)
}

fn find_project(db: &Sqlite, id: &str) -> Result<Project> {
    let (id, name, revision, data): (String, String, i64, String) = db
        .query_row(
            "SELECT id, name, revision, data FROM projects WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?
        .context("Projeto não encontrado")?;
    Ok(Project {
        id,
        name,
        revision,
        data: serde_json::from_str(&data)?,
    })
}

fn append_history(
    db: &Sqlite,
    project: &Project,
    actor: &str,
    description: &str,
    now: &str,
) -> Result<()> {
    db.execute(
        "INSERT INTO history(project_id, actor, description, timestamp, revision)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![project.id, actor, description, now, project.revision],
    )?;
    Ok(())
}

fn write_edit(db: &Sqlite, mut project: Project, actor: &str, change: Change) -> Result<Project> {
    let now = timestamp();
    let Some(description) = apply_change(&mut project, change, &now)? else {
        return Ok(project);
    };
    project.revision = project
        .revision
        .checked_add(1)
        .context("Limite de revisões atingido")?;
    project.data["updatedAt"] = json!(now);
    let serialized = serde_json::to_string(&project.data)?;
    db.execute(
        "UPDATE projects SET name = ?1, revision = ?2, data = ?3 WHERE id = ?4",
        params![project.name, project.revision, serialized, project.id],
    )?;
    append_history(db, &project, actor, &description, &now)?;
    Ok(project)
}

fn required_action(project: &Project, change: &Change) -> Result<String> {
    Ok(match change {
        Change::PatchProject { patch, .. } if patch.get("guide").is_some() => {
            ensure!(
                patch.as_object().is_some_and(|fields| fields.len() == 1),
                "Edite o guia do projeto separadamente dos outros campos."
            );
            "guide.update".to_owned()
        }
        Change::PatchProject { .. } => "project.update".to_owned(),
        Change::Checklist { .. } => "checklist.update".to_owned(),
        Change::Delete { collection, .. } => format!("{collection}.delete"),
        Change::Upsert { collection, id, .. } => {
            let exists = project.data[collection].as_array().is_some_and(|rows| {
                rows.iter()
                    .enumerate()
                    .any(|(index, row)| matches_record(collection, id, row, index))
            });
            format!("{collection}.{}", if exists { "update" } else { "create" })
        }
    })
}

fn apply_change(project: &mut Project, change: Change, now: &str) -> Result<Option<String>> {
    match change {
        Change::PatchProject { patch, expected } => {
            let mut patch = into_object(patch)?;
            if let Some(value) = patch.get_mut("name") {
                let name = value.as_str().context("Nome de projeto inválido")?.trim();
                validate_name(name)?;
                *value = json!(name);
            }
            let record = panel_object(&mut project.data, "project")?;
            ensure_expected(record, expected.as_ref())?;
            if !apply_fields(record, patch) {
                return Ok(None);
            }
            if let Some(name) = record.get("name").and_then(Value::as_str) {
                project.name = name.to_owned();
            }
            record.insert("updatedAt".to_owned(), json!(now));
            Ok(Some("Dados do projeto atualizados".to_owned()))
        }
        Change::Upsert {
            collection,
            id,
            patch,
            expected,
        } => {
            validate_id(&id)?;
            let patch = into_object(patch)?;
            let deleted = project.data["deleted"].get(&id).is_some();
            let records = panel_records(&mut project.data, &collection)?;
            if let Some(index) = records
                .iter()
                .enumerate()
                .position(|(index, row)| matches_record(&collection, &id, row, index))
            {
                let record = records[index]
                    .as_object_mut()
                    .context("Registro inválido")?;
                ensure_expected(record, expected.as_ref())?;
                if !apply_fields(record, patch) {
                    return Ok(None);
                }
                record.insert("id".to_owned(), json!(id));
                record.insert("updatedAt".to_owned(), json!(now));
                return Ok(Some(format!(
                    "{} · {id} atualizado",
                    collection_title(&collection)
                )));
            }
            ensure!(!deleted, "O registro foi excluído");
            ensure!(expected.is_none(), "O registro a editar não existe mais");
            let mut record = Map::new();
            apply_fields(&mut record, patch);
            record.insert("id".to_owned(), json!(id));
            record.insert("updatedAt".to_owned(), json!(now));
            records.push(Value::Object(record));
            Ok(Some(format!(
                "{} · {id} criado",
                collection_title(&collection)
            )))
        }
        Change::Delete { collection, id } => {
            let records = panel_records(&mut project.data, &collection)?;
            let index = records
                .iter()
                .enumerate()
                .position(|(index, row)| matches_record(&collection, &id, row, index))
                .context("Registro não encontrado")?;
            records.remove(index);
            panel_object(&mut project.data, "deleted")?.insert(id.clone(), json!(now));
            Ok(Some(format!(
                "{} · {id} excluído",
                collection_title(&collection)
            )))
        }
        Change::Checklist {
            task_id,
            index,
            done,
            expected_text,
        } => {
            let task = panel_records(&mut project.data, "tasks")?
                .iter_mut()
                .find(|task| task["id"].as_str() == Some(&task_id))
                .context("Tarefa não encontrada")?;
            let item = task["checklist"]
                .as_array_mut()
                .and_then(|items| items.get_mut(index))
                .and_then(Value::as_object_mut)
                .context("Item do checklist não encontrado")?;
            let actual_text = item.get("text").and_then(Value::as_str);
            ensure!(
                expected_text
                    .as_deref()
                    .is_none_or(|text| Some(text) == actual_text),
                "O checklist mudou. Consulte o item novamente antes de atualizar"
            );
            let old_done = item.get("done").and_then(Value::as_bool);
            let old_state = item.get("state").and_then(Value::as_str);
            let new_state = match (done, old_state) {
                (true, Some(_)) => Some("done"),
                (false, Some("done")) => Some("pending"),
                _ => old_state,
            };
            if old_done == Some(done) && old_state == new_state {
                return Ok(None);
            }
            if let Some(state) = new_state {
                let state = json!(state);
                item.insert("state".to_owned(), state);
            }
            item.insert("done".to_owned(), json!(done));
            task["updatedAt"] = json!(now);
            let description = if done { "marcado" } else { "desmarcado" };
            Ok(Some(format!(
                "Checklist · {task_id} · item {} {description}",
                index + 1
            )))
        }
    }
}

fn panel_object<'a>(data: &'a mut Value, key: &str) -> Result<&'a mut Map<String, Value>> {
    data.as_object_mut()
        .context("Dados do projeto inválidos")?
        .entry(key.to_owned())
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .with_context(|| format!("Seção {key} inválida"))
}

fn panel_records<'a>(data: &'a mut Value, collection: &str) -> Result<&'a mut Vec<Value>> {
    ensure!(COLLECTIONS.contains(&collection), "Coleção desconhecida");
    data.as_object_mut()
        .context("Dados do projeto inválidos")?
        .entry(collection.to_owned())
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .with_context(|| format!("Coleção {collection} inválida"))
}

fn matches_record(collection: &str, id: &str, record: &Value, index: usize) -> bool {
    match record["id"].as_str() {
        Some(current) => current == id,
        None => collection == "build" && id == format!("build-legacy-{index}"),
    }
}

fn collection_title(collection: &str) -> &str {
    match collection {
        "tasks" => "Tarefa",
        "versions" => "Versão",
        "commits" => "Commit",
        "notes" => "Anotação",
        "reports" => "Relato",
        "build" => "Etapa de desenvolvimento",
        "agents" => "Frente do painel",
        "agentUpdates" => "Atualização de agente",
        _ => collection,
    }
}

fn into_object(value: Value) -> Result<Map<String, Value>> {
    match value {
        Value::Object(object) => Ok(object),
        _ => bail!("A alteração deve ser um objeto JSON"),
    }
}

fn ensure_expected(record: &Map<String, Value>, expected: Option<&Value>) -> Result<()> {
    if let Some(expected) = expected {
        let fields = expected
            .as_object()
            .context("Comparação de campos inválida")?;
        for (key, value) in fields {
            ensure!(
                record.get(key).unwrap_or(&Value::Null) == value,
                "O campo {key} foi alterado em outra edição. Atualize a ficha e tente novamente"
            );
        }
    }
    Ok(())
}

fn apply_fields(record: &mut Map<String, Value>, fields: Map<String, Value>) -> bool {
    let mut changed = false;
    for (key, value) in fields {
        if !matches!(key.as_str(), "id" | "updatedAt" | "__panelBase")
            && record.get(&key) != Some(&value)
        {
            record.insert(key, value);
            changed = true;
        }
    }
    changed
}

fn validate_id(id: &str) -> Result<()> {
    ensure!(
        !id.is_empty() && id.len() <= 160 && id.trim() == id && !id.chars().any(char::is_control),
        "Identificador inválido"
    );
    Ok(())
}

fn validate_name(name: &str) -> Result<()> {
    ensure!(
        !name.trim().is_empty() && name.len() <= 240 && !name.chars().any(char::is_control),
        "Nome inválido"
    );
    Ok(())
}

fn timestamp() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn validate_actions(actions: &[String]) -> Result<()> {
    ensure!(
        actions
            .iter()
            .all(|action| ACTIONS.iter().any(|(known, _, _)| known == action)),
        "A conexão contém uma ação desconhecida"
    );
    Ok(())
}

fn merge_connection(
    base: &Connection,
    proposed: &Connection,
    current: &Connection,
) -> Result<Connection> {
    use config::merge;
    use std::collections::{BTreeMap, BTreeSet};
    ensure!(base.id == proposed.id, "A conexão selecionada mudou");
    fn grant_map(connection: &Connection) -> BTreeMap<&str, BTreeSet<&str>> {
        let mut map: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for grant in &connection.grants {
            map.entry(grant.project_id.as_str())
                .or_default()
                .extend(grant.actions.iter().map(String::as_str));
        }
        map
    }
    let before = grant_map(base);
    let edited = grant_map(proposed);
    let saved = grant_map(current);
    let ids: BTreeSet<_> = before
        .keys()
        .chain(edited.keys())
        .chain(saved.keys())
        .copied()
        .collect();
    let mut grants = Vec::new();
    for id in ids {
        if let Some(actions) = merge(
            "acesso ao projeto",
            &before.get(id),
            &edited.get(id),
            &saved.get(id),
        )? {
            grants.push(Grant {
                project_id: id.to_owned(),
                actions: actions.iter().map(|s| (*s).to_owned()).collect(),
            });
        }
    }
    Ok(Connection {
        id: proposed.id.clone(),
        label: merge(
            "nome da conexão",
            &base.label,
            &proposed.label,
            &current.label,
        )?,
        instructions: merge(
            "instruções",
            &base.instructions,
            &proposed.instructions,
            &current.instructions,
        )?,
        collaboration: merge(
            "roteiro",
            &base.collaboration,
            &proposed.collaboration,
            &current.collaboration,
        )?,
        guide_format: merge(
            "formato",
            &base.guide_format,
            &proposed.guide_format,
            &current.guide_format,
        )?,
        enabled: merge(
            "ativação",
            &base.enabled,
            &proposed.enabled,
            &current.enabled,
        )?,
        create_permissions: merge(
            "criação de projetos",
            &base.create_permissions,
            &proposed.create_permissions,
            &current.create_permissions,
        )?,
        hub_permissions: merge(
            "permissões do Hub",
            &base.hub_permissions,
            &proposed.hub_permissions,
            &current.hub_permissions,
        )?,
        grants,
    })
}

const CONNECTION_QUERY: &str =
    "SELECT id, label, instructions, grants, enabled, g.format, g.collaboration, c.actions, h.actions
     FROM connections LEFT JOIN connection_guides g USING(id) LEFT JOIN connection_project_creation c USING(id)
     LEFT JOIN connection_hub_permissions h USING(id)";

type StoredConnection = (
    String,
    String,
    String,
    String,
    bool,
    Option<String>,
    Option<bool>,
    Option<String>,
    Option<String>,
);

fn read_connection(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredConnection> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
    ))
}

fn decode_connection(
    (
        id,
        label,
        instructions,
        grants,
        enabled,
        format,
        collaboration,
        create_permissions,
        hub_permissions,
    ): StoredConnection,
) -> Result<Connection> {
    Ok(Connection {
        id,
        label,
        instructions,
        guide_format: format
            .as_deref()
            .and_then(crate::agent_guide::GuideFormat::parse)
            .unwrap_or_default(),
        collaboration: collaboration.unwrap_or_default(),
        create_permissions: create_permissions
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?,
        hub_permissions: serde_json::from_str(hub_permissions.as_deref().unwrap_or("[]"))?,
        grants: serde_json::from_str(&grants)?,
        enabled,
    })
}

fn authorize(db: &Sqlite, token: &str) -> Result<Option<Connection>> {
    if token.len() != 68 || !token.starts_with("hub_") {
        return Ok(None);
    }
    let digest = token_digest(token);
    let stored = db
        .query_row(
            &format!("{CONNECTION_QUERY} WHERE token_hash = ?1 AND enabled = 1"),
            [&digest[..]],
            read_connection,
        )
        .optional()?;
    stored.map(decode_connection).transpose()
}

fn token_digest(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;

    #[test]
    fn project_creation_retry_on_two_connections_persists_one_project_without_extra_access()
    -> Result<()> {
        let directory = tempfile::tempdir()?;
        let database = directory.path().join("hub.sqlite3");
        let first = Store::open(&database)?;
        let second = Store::open(&database)?;
        let prefs = first.settings()?;
        let folders = directory.path().join("Projetos");
        first.update_settings(
            &prefs,
            &crate::settings::Settings {
                projects_root: folders.clone(),
                ..prefs.clone()
            },
        )?;
        let profile = Connection {
            id: "cadastro".into(),
            label: "Triagem".into(),
            instructions: String::new(),
            guide_format: Default::default(),
            collaboration: false,
            create_permissions: Some(vec![]),
            hub_permissions: Vec::new(),
            grants: vec![],
            enabled: true,
        };
        first.save_connection_checked(&profile, None)?;
        let token = first.issue_token(&profile.id)?;
        let gate = Barrier::new(2);
        let create = |db: &Store| -> Result<ProjectSummary> {
            gate.wait();
            db.create_project_authorized(&token, "Rascunho", Some("solicitacao-42"))
        };
        let (a, b) = std::thread::scope(|scope| -> Result<_> {
            let background = scope.spawn(|| create(&second));
            Ok((create(&first)?, background.join().unwrap()?))
        })?;
        assert_eq!(a.id, b.id);
        assert_eq!(std::fs::read_dir(&folders)?.count(), 1);
        assert_eq!(first.history(&a.id, None, 3)?.len(), 1);
        drop((first, second));
        let reopened = Store::open(&database)?;
        assert!(reopened.authorize(&token)?.unwrap().grants.is_empty());
        assert_eq!(
            reopened
                .create_project_authorized(&token, "Rascunho", Some("solicitacao-42"))?
                .id,
            a.id
        );
        assert_eq!(reopened.projects()?.len(), 1);
        // A failure recording the receipt occurs after the folder and history were prepared.
        reopened.db()?.execute_batch(
            "CREATE TEMP TRIGGER falha_recibo BEFORE INSERT ON connection_project_requests
            BEGIN SELECT RAISE(ABORT,'falha de gravação de teste'); END;",
        )?;
        assert!(
            reopened
                .create_project_authorized(&token, "Outra ficha", Some("outra-solicitacao"))
                .is_err()
        );
        assert_eq!(std::fs::read_dir(&folders)?.count(), 1);
        assert_eq!(reopened.projects()?.len(), 1);
        Ok(())
    }
    use std::thread;

    fn seed() -> Project {
        Project {
            id: "teste".into(),
            name: "Projeto de teste".into(),
            revision: 1,
            data: json!({
                "project": {"name": "Projeto de teste", "revision": 12},
                "tasks": [{
                    "id": "T-1",
                    "title": "Tarefa antiga",
                    "checklist": [{"id": "first", "text": "Validar partida", "done": false, "state": "pending"}]
                }],
                "deleted": {"T-2": "2026-11-28T10:00:00Z"}
            }),
        }
    }

    #[test]
    fn empty_install_stays_empty_and_upgrades_preserve_existing_projects() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let store = Store::open_profile(temp.path())?;
        assert!(store.projects()?.is_empty());
        assert!(store.db()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM settings WHERE key='initialized')",
            [],
            |r| r.get::<_, bool>(0)
        )?);
        drop(store);
        let store = Store::open_profile(temp.path())?;
        assert!(store.projects()?.is_empty());
        store.insert_fixture(seed())?;
        let previous = store.project("teste")?;
        let history = store.history("teste", None, 10)?;
        drop(store);
        let reopened = Store::open_profile(temp.path())?;
        assert_eq!(reopened.projects()?.len(), 1);
        let current = reopened.project("teste")?;
        assert_eq!(
            (current.revision, &current.data),
            (previous.revision, &previous.data)
        );
        assert_eq!(reopened.history("teste", None, 10)?[0].id, history[0].id);
        Ok(())
    }

    fn edit_title(value: &str) -> Change {
        Change::Upsert {
            collection: "tasks".into(),
            id: "T-1".into(),
            patch: json!({"title": value}),
            expected: Some(json!({"title": "Tarefa antiga"})),
        }
    }

    #[test]
    fn ui_and_mcp_preserve_simultaneous_changes_and_restart() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("hub.sqlite");
        let store = Store::open(&path)?;
        store.insert_fixture(seed())?;
        store.save_connection(&Connection {
            id: "agent".into(),
            label: "Validador".into(),
            instructions: "Confira a partida".into(),
            guide_format: Default::default(),
            collaboration: false,
            create_permissions: None,
            hub_permissions: Vec::new(),
            grants: vec![Grant {
                project_id: "teste".into(),
                actions: vec!["checklist.update".into()],
            }],
            enabled: true,
        })?;
        let token = store.issue_token("agent")?;
        let gate = Arc::new(Barrier::new(2));
        let ui_gate = gate.clone();
        let ui_store = store.clone();
        let ui = thread::spawn(move || {
            ui_gate.wait();
            ui_store.edit("teste", "Você", edit_title("Tarefa nova"))
        });
        gate.wait();
        let change = Change::Checklist {
            task_id: "T-1".into(),
            index: 0,
            done: true,
            expected_text: Some("Validar partida".into()),
        };
        store.edit_authorized("teste", &token, "checklist.update", change.clone())?;
        ui.join().unwrap()?;
        let latest = store.edit_authorized("teste", &token, "checklist.update", change)?;
        assert_eq!(latest.revision, 3);
        assert!(
            store
                .edit("teste", "Você", edit_title("Edição atrasada"))
                .is_err()
        );
        drop(store);

        let reopened = Store::open(&path)?;
        let record = reopened.project("teste")?;
        assert_eq!(record.data["tasks"][0]["title"], "Tarefa nova");
        assert_eq!(record.data["tasks"][0]["checklist"][0]["state"], "done");
        assert_eq!(record.data["project"]["revision"], 12);
        let first = reopened.history("teste", None, 1)?;
        assert_eq!(reopened.history("teste", Some(first[0].id), 10)?.len(), 2);
        Ok(())
    }

    #[test]
    fn project_guide_requires_its_own_grant_and_cannot_change_connection_instructions() -> Result<()>
    {
        let store = Store::open(":memory:")?;
        store.create_project("one", "Um")?;
        store.create_project("two", "Dois")?;
        let mut connection = Connection {
            id: "reviewer".into(),
            label: "Revisor".into(),
            instructions: "Instrução da conexão".into(),
            guide_format: Default::default(),
            collaboration: false,
            create_permissions: None,
            hub_permissions: Vec::new(),
            grants: vec![Grant {
                project_id: "one".into(),
                actions: vec!["project.update".into()],
            }],
            enabled: true,
        };
        store.save_connection(&connection)?;
        let token = store.issue_token(&connection.id)?;
        let patch = |value| Change::PatchProject {
            patch: value,
            expected: None,
        };
        let guide = patch(json!({"guide":"Guia novo"}));
        assert!(
            store
                .edit_authorized("one", &token, "project.update", guide.clone())
                .is_err()
        );
        connection.grants[0].actions = vec!["guide.update".into()];
        store.save_connection(&connection)?;
        assert!(
            store
                .edit_authorized("two", &token, "guide.update", guide.clone())
                .is_err()
        );
        assert!(
            store
                .edit_authorized(
                    "one",
                    &token,
                    "guide.update",
                    patch(json!({"name":"Outro", "guide":"Junto"}))
                )
                .is_err()
        );
        let updated = store.edit_authorized("one", &token, "guide.update", guide)?;
        assert_eq!(updated.data["project"]["guide"], "Guia novo");
        assert_eq!(
            store.authorize(&token)?.unwrap().instructions,
            "Instrução da conexão"
        );
        Ok(())
    }

    #[test]
    fn credentials_are_scoped_and_rotate_or_revoke_immediately() -> Result<()> {
        let store = Store::open(":memory:")?;
        store.insert_fixture(seed())?;
        store.create_project("other", "Outro projeto")?;
        let mut connection = Connection {
            id: "test".into(),
            label: "Sessão de teste".into(),
            instructions: String::new(),
            guide_format: Default::default(),
            collaboration: false,
            create_permissions: None,
            hub_permissions: Vec::new(),
            grants: vec![Grant {
                project_id: "teste".into(),
                actions: vec!["tasks.create".into(), "commits.create".into()],
            }],
            enabled: true,
        };
        store.save_connection(&connection)?;
        let old = store.issue_token(&connection.id)?;
        // Upgrade the original connection schema while keeping the issued key and its grants.
        {
            let mut db = store.db()?;
            db.execute_batch("DROP TABLE connection_project_requests; DROP TABLE connection_project_creation; DROP TABLE connection_guides; DROP TABLE connection_hub_permissions;")?;
            initialize_schema(&mut db)?;
        }
        let inherited = store.authorize(&old)?.unwrap();
        assert_eq!(
            inherited.guide_format,
            crate::agent_guide::GuideFormat::Markdown
        );
        assert!(!inherited.collaboration);
        assert!(inherited.create_permissions.is_none());
        assert!(inherited.hub_permissions.is_empty());
        assert!(!inherited.allows_hub("hub.settings.write"));
        assert!(inherited.allows("teste", "tasks.create"));
        assert!(inherited.allows("teste", "commits.create"));
        for action in ["git.read", "git.commit", "git.push"] {
            assert!(!inherited.allows("teste", action));
        }
        connection.grants[0].actions.push("git.commit".into());
        connection.grants[0]
            .actions
            .push("project.settings.write".into());
        connection.hub_permissions = vec!["hub.settings.read".into()];
        store.save_connection(&connection)?;
        let updated = store.authorize(&old)?.unwrap();
        assert!(updated.allows("teste", "git.commit"));
        assert!(!updated.allows("teste", "git.push"));
        assert!(!updated.allows("other", "git.commit"));
        assert!(updated.allows_hub("hub.settings.read"));
        assert!(!updated.allows_hub("hub.settings.write"));
        assert!(!updated.allows_hub("hub.settings.public"));
        assert!(updated.allows("teste", "project.settings.write"));
        assert!(!updated.allows("teste", "project.settings.public"));
        assert!(!updated.allows("other", "project.settings.write"));
        let mut mixed_scope = connection.clone();
        mixed_scope.grants[0]
            .actions
            .push("hub.settings.public".into());
        assert!(store.save_connection(&mixed_scope).is_err());
        let mut mixed_scope = connection.clone();
        mixed_scope
            .hub_permissions
            .push("project.settings.public".into());
        assert!(store.save_connection(&mixed_scope).is_err());
        store.db()?.execute(
            "UPDATE connection_guides SET format='unrecognized' WHERE id=?1",
            [&connection.id],
        )?;
        assert_eq!(
            store.authorize(&old)?.unwrap().guide_format,
            crate::agent_guide::GuideFormat::Markdown
        );
        let token = store.issue_token(&connection.id)?;
        assert!(store.authorize(&old)?.is_none());
        assert!(store.authorize(&token)?.is_some());
        let create = Change::Upsert {
            collection: "tasks".into(),
            id: "T-3".into(),
            patch: json!({"title":"Nova"}),
            expected: None,
        };
        assert!(
            store
                .edit_authorized("other", &token, "tasks.create", create.clone())
                .is_err()
        );
        assert!(
            store
                .edit_authorized("teste", &token, "tasks.create", edit_title("Outra"))
                .is_err()
        );
        store.edit_authorized("teste", &token, "tasks.create", create.clone())?;
        assert!(
            store
                .edit_authorized("teste", &token, "tasks.create", create)
                .is_err()
        );
        connection.enabled = false;
        store.save_connection(&connection)?;
        assert!(store.authorize(&token)?.is_none());
        connection.enabled = true;
        store.save_connection(&connection)?;
        assert!(store.authorize(&token)?.is_none());
        Ok(())
    }

    #[test]
    fn deleted_records_stay_deleted_and_backup_keeps_history() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let store = Store::open(":memory:")?;
        store.insert_fixture(seed())?;
        let create = Change::Upsert {
            collection: "tasks".into(),
            id: "T-2".into(),
            patch: json!({"title":"Antiga"}),
            expected: None,
        };
        assert!(store.edit("teste", "Você", create).is_err());
        store.edit(
            "teste",
            "Você",
            Change::Delete {
                collection: "tasks".into(),
                id: "T-1".into(),
            },
        )?;
        let path = temp.path().join("cópia.sqlite");
        store.backup(&path)?;
        assert!(store.backup(&path).is_err());
        let copy = Store::open(path)?;
        assert_eq!(copy.history("teste", None, 10)?.len(), 2);
        assert!(copy.project("teste")?.data["deleted"]["T-1"].is_string());
        Ok(())
    }
}
