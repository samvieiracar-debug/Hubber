use crate::{cloud_remote::Remote, cloud_secrets, store::Store};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

#[path = "github_account.rs"]
mod github_account_store;
#[path = "github_project_target.rs"]
pub(crate) mod project_code;
pub use github_account_store::{
    GithubAccount, disconnect_github_account, github_account, remember_github_account,
};
use github_account_store::{read_account, retire_credential, sweep_retired};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Provider {
    #[default]
    Azure,
    Github,
    Drive,
}

impl Provider {
    pub const ALL: [Self; 3] = [Self::Azure, Self::Github, Self::Drive];
    pub fn label(self) -> &'static str {
        match self {
            Self::Azure => "Azure Blob Storage",
            Self::Github => "GitHub",
            Self::Drive => "Google Drive",
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Config {
    pub provider: Provider,
    pub blob_url: String,
    pub owner: String,
    pub repo: String,
    pub branch: String,
    pub path: String,
    pub folder: String,
    pub google_client: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub github_public_repo: Option<String>,
}

impl Config {
    pub fn allows_public_github(&self) -> bool {
        self.provider == Provider::Github
            && self.github_public_repo.as_deref().is_some_and(|slug| {
                slug.split_once('/').is_some_and(|(owner, repo)| {
                    owner.eq_ignore_ascii_case(&self.owner) && repo.eq_ignore_ascii_case(&self.repo)
                })
            })
    }

    fn empty(provider: Provider) -> Self {
        Self {
            provider,
            branch: "main".into(),
            path: "backups/hub.sqlite3".into(),
            folder: "root".into(),
            ..Self::default()
        }
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.github_public_repo.is_none() || self.allows_public_github(),
            "O destino mudou. Confirme a visibilidade do novo repositório GitHub."
        );
        match self.provider {
            Provider::Azure => {
                let url = reqwest::Url::parse(self.blob_url.trim())
                    .context("Informe a URL HTTPS completa do blob.")?;
                ensure!(
                    url.scheme() == "https"
                        && url
                            .host_str()
                            .is_some_and(|h| h.ends_with(".blob.core.windows.net"))
                        && url.username().is_empty()
                        && url.password().is_none()
                        && url.port().is_none()
                        && url.query().is_none()
                        && url.fragment().is_none()
                        && url.path().trim_matches('/').split('/').count() >= 2,
                    "Informe a URL HTTPS do Azure Blob com o contêiner e o nome do arquivo, sem parâmetros de consulta."
                );
            }
            Provider::Github => {
                for part in [&self.owner, &self.repo] {
                    ensure!(
                        !part.is_empty()
                            && part
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                            && part != "."
                            && part != "..",
                        "Informe o proprietário e o nome do repositório."
                    );
                }
                ensure!(
                    !self.branch.trim().is_empty()
                        && !self.path.trim().is_empty()
                        && self
                            .path
                            .split('/')
                            .all(|part| !part.is_empty() && part != "." && part != ".."),
                    "Confira a branch e o caminho do arquivo no GitHub."
                );
            }
            Provider::Drive => ensure!(
                !self.folder.is_empty()
                    && self
                        .folder
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
                "Informe o ID da pasta do Drive ou root."
            ),
        }
        Ok(())
    }

    fn remote(&self, secret: String) -> Result<Remote> {
        self.validate()?;
        Ok(match self.provider {
            Provider::Azure => Remote::Azure {
                blob_url: self.blob_url.clone(),
                sas: secret,
            },
            Provider::Github => Remote::Github {
                owner: self.owner.clone(),
                repo: self.repo.clone(),
                branch: self.branch.clone(),
                path: self.path.clone(),
                token: secret,
                allow_public: self.allows_public_github(),
            },
            Provider::Drive if self.google_client.is_empty() => Remote::Drive {
                folder_id: self.folder.clone(),
                access_token: secret,
            },
            Provider::Drive => {
                let keys: GoogleKey =
                    serde_json::from_str(&secret).context("Autorize o Google Drive novamente.")?;
                Remote::DriveOAuth {
                    folder_id: self.folder.clone(),
                    client_id: self.google_client.clone(),
                    client_secret: keys.client_secret,
                    refresh_token: keys.refresh_token,
                }
            }
        })
    }
}

#[derive(Serialize, Deserialize)]
pub struct GoogleKey {
    pub client_secret: String,
    pub refresh_token: String,
}

#[derive(Clone)]
pub struct Saved {
    pub config: Config,
    catalogue: PathBuf,
    key: Option<String>,
    pub last_backup: Option<String>,
}

impl Saved {
    fn github_backup_token(&self, secret: &str) -> Result<String> {
        ensure!(
            self.config.provider == Provider::Github,
            "Selecione o provedor GitHub."
        );
        let secret = match secret.trim() {
            "" => self.secret()?,
            supplied => supplied.to_owned(),
        };
        Ok(crate::cloud_oauth::github_token(&secret)?.unwrap_or(secret))
    }

    pub fn github_backup_repository(
        &self,
        owner: &str,
        repo: &str,
        secret: &str,
    ) -> Result<crate::cloud_remote::GithubRepo> {
        crate::cloud_remote::github_repository_for_token(
            &self.github_backup_token(secret)?,
            owner,
            repo,
        )
    }

    pub fn github_backup_repositories(
        &self,
        secret: &str,
        page: u32,
        visibility: crate::cloud_remote::GithubVisibility,
    ) -> Result<crate::cloud_remote::GithubRepos> {
        crate::cloud_remote::github_repositories_for_token(
            &self.github_backup_token(secret)?,
            page,
            visibility,
        )
    }

    pub fn ready(&self) -> bool {
        self.key.is_some()
    }

    pub fn uses_github_account(&self, account: &GithubAccount) -> Result<bool> {
        Ok(self.github_marker(&db(&self.catalogue)?)?.as_deref() == Some(&account.marker))
    }

    fn github_marker(&self, conn: &Connection) -> Result<Option<String>> {
        if self.config.provider == Provider::Github
            && let Some(key) = &self.key
        {
            return Ok(
                optional_secret(conn, key)?.filter(|s| crate::cloud_oauth::valid_github_marker(s))
            );
        }
        Ok(None)
    }
    fn secret(&self) -> Result<String> {
        let key = self
            .key
            .as_deref()
            .context("Configure o destino e a credencial primeiro.")?;
        read_secret(&db(&self.catalogue)?, key)
    }

    pub fn remote(&self) -> Result<Remote> {
        self.config.validate()?;
        if self.config.allows_public_github() {
            let persisted = load(&self.catalogue, Provider::Github)?;
            ensure!(
                self.key == persisted.key && self.config == persisted.config,
                "A autorização para este destino público mudou. Reabra as configurações."
            );
        }
        let secret = self.secret()?;
        match self.config.provider {
            Provider::Azure => {
                if let Some((access_token, rotated)) = crate::cloud_oauth::azure_token(&secret)? {
                    if let Some(next) = rotated {
                        let mut db = db(&self.catalogue)?;
                        let tx =
                            db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                        let key = self.key.as_deref().context("Destino sem credencial.")?;
                        let active: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM destinations WHERE provider=?1 AND credential=?2)", params![Provider::Azure.label(), key], |row| row.get(0))?;
                        ensure!(
                            active,
                            "A conexão Azure mudou durante a renovação. Tente novamente."
                        );
                        if read_secret(&tx, key)? == secret {
                            save_protected(&tx, key, &next)?;
                        }
                        tx.commit()?;
                    }
                    return Ok(Remote::AzureBearer {
                        blob_url: self.config.blob_url.clone(),
                        access_token,
                    });
                }
            }
            Provider::Github => {
                if let Some(token) = crate::cloud_oauth::github_token(&secret)? {
                    return self.config.remote(token);
                }
            }
            Provider::Drive => {}
        }
        self.config.remote(secret)
    }
}

#[cfg(windows)]
fn protect(value: &str) -> Result<Vec<u8>> {
    crate::windows_dpapi::dpapi(crate::windows_dpapi::Operation::Protect, value.as_bytes())
}
#[cfg(windows)]
fn unprotect(bytes: &[u8]) -> Result<String> {
    Ok(String::from_utf8(crate::windows_dpapi::dpapi(
        crate::windows_dpapi::Operation::Unprotect,
        bytes,
    )?)?)
}
#[cfg(not(windows))]
fn protect(_: &str) -> Result<Vec<u8>> {
    anyhow::bail!("O cofre de credenciais requer Windows.")
}
#[cfg(not(windows))]
fn unprotect(_: &[u8]) -> Result<String> {
    anyhow::bail!("O cofre de credenciais requer Windows.")
}

fn save_protected(db: &Connection, key: &str, value: &str) -> Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO protected_credentials(id,protected) VALUES(?1,?2)",
        params![key, protect(value)?],
    )?;
    Ok(())
}

fn read_secret(db: &Connection, key: &str) -> Result<String> {
    optional_secret(db, key)?
        .context("Credencial indisponível no Windows. Salve a conexão novamente.")
}

fn optional_secret(db: &Connection, key: &str) -> Result<Option<String>> {
    let value: Option<Vec<u8>> = db
        .query_row(
            "SELECT protected FROM protected_credentials WHERE id=?1",
            [key],
            |row| row.get(0),
        )
        .optional()?;
    match value {
        Some(bytes) => Ok(Some(unprotect(&bytes)?)),
        None => cloud_secrets::read_optional(key),
    }
}

pub fn save_google_app(path: &Path, client: &crate::drive_login::DesktopClient) -> Result<()> {
    client.validate()?;
    db(path)?.execute(
        "INSERT OR REPLACE INTO oauth_apps(provider,client_id,protected) VALUES(?1,?2,?3)",
        params![
            Provider::Drive.label(),
            client.client_id,
            protect(&client.client_secret)?
        ],
    )?;
    Ok(())
}

pub fn google_app(path: &Path, saved: &Saved) -> Result<Option<crate::drive_login::DesktopClient>> {
    let entry: Option<(String, Vec<u8>)> = db(path)?
        .query_row(
            "SELECT client_id,protected FROM oauth_apps WHERE provider=?1",
            [Provider::Drive.label()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((client_id, bytes)) = entry {
        return Ok(Some(crate::drive_login::DesktopClient {
            client_id,
            client_secret: unprotect(&bytes)?,
        }));
    }
    if saved.config.provider == Provider::Drive
        && !saved.config.google_client.is_empty()
        && saved.ready()
    {
        let key: GoogleKey = serde_json::from_str(&saved.secret()?)
            .context("Importe o cliente desktop do Google novamente.")?;
        return Ok(Some(crate::drive_login::DesktopClient {
            client_id: saved.config.google_client.clone(),
            client_secret: key.client_secret,
        }));
    }
    Ok(packaged_apps()?.google)
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct AppRegistrations {
    google: Option<crate::drive_login::DesktopClient>,
    azure: Option<uuid::Uuid>,
    azure_tenant: Option<uuid::Uuid>,
}

fn packaged_apps() -> Result<AppRegistrations> {
    let file = std::env::current_exe()?.with_file_name("oauth-apps.json");
    let file = match std::fs::File::open(file) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(AppRegistrations::default());
        }
        Err(err) => return Err(err.into()),
    };
    ensure!(
        file.metadata()?.len() <= 64 * 1024,
        "Registro de login do instalador inválido."
    );
    let apps: AppRegistrations = serde_json::from_reader(file)?;
    if let Some(google) = &apps.google {
        google.validate()?;
    }
    Ok(apps)
}

pub fn login_app_id(path: &Path, saved: &Saved) -> Result<String> {
    if let Some(id) = app_id(path, saved.config.provider)? {
        return Ok(id);
    }
    if saved.config.provider == Provider::Drive && !saved.config.google_client.is_empty() {
        return Ok(saved.config.google_client.clone());
    }
    let apps = packaged_apps().unwrap_or_default();
    Ok(match saved.config.provider {
        Provider::Drive => apps.google.map(|app| app.client_id),
        Provider::Azure => apps.azure.map(|id| id.to_string()),
        Provider::Github => None,
    }
    .unwrap_or_default())
}

pub fn app_id(path: &Path, provider: Provider) -> Result<Option<String>> {
    Ok(db(path)?
        .query_row(
            "SELECT client_id FROM oauth_apps WHERE provider=?1",
            [provider.label()],
            |r| r.get(0),
        )
        .optional()?)
}

pub fn azure_tenant(path: &Path) -> Result<String> {
    let local: Option<Option<String>> = db(path)?
        .query_row(
            "SELECT tenant FROM oauth_apps WHERE provider=?1",
            [Provider::Azure.label()],
            |r| r.get(0),
        )
        .optional()?;
    Ok(match local {
        Some(tenant) => tenant.unwrap_or_default(),
        None => packaged_apps()
            .unwrap_or_default()
            .azure_tenant
            .map(|id| id.to_string())
            .unwrap_or_default(),
    })
}

pub fn save_azure_app(path: &Path, id: &str, tenant: &str) -> Result<()> {
    let id = uuid::Uuid::parse_str(id.trim())
        .context("Informe o ID do aplicativo (cliente) do Microsoft Entra.")?;
    let tenant = if tenant.trim().is_empty() {
        None
    } else {
        Some(
            uuid::Uuid::parse_str(tenant.trim())
                .context("Informe o ID do locatário (diretório) do Microsoft Entra.")?
                .to_string(),
        )
    };
    db(path)?.execute(
        "INSERT OR REPLACE INTO oauth_apps(provider,client_id,tenant) VALUES(?1,?2,?3)",
        params![Provider::Azure.label(), id.to_string(), tenant],
    )?;
    Ok(())
}

pub fn catalogue_path(store: &Store) -> PathBuf {
    store.profile_path().with_file_name("hub-nuvem.sqlite3")
}

fn db(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path)?;
    conn.busy_timeout(std::time::Duration::from_secs(3))?;
    conn.execute_batch("CREATE TABLE IF NOT EXISTS destinations(provider TEXT PRIMARY KEY, config TEXT NOT NULL, credential TEXT NOT NULL, last_backup TEXT);
      CREATE TABLE IF NOT EXISTS policy(id INTEGER PRIMARY KEY CHECK(id=1), provider TEXT NOT NULL, automatic INTEGER NOT NULL, last_check INTEGER NOT NULL, outcome TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS receipts(scope TEXT NOT NULL, dest TEXT NOT NULL, digest TEXT NOT NULL, PRIMARY KEY(scope,dest));
      CREATE TABLE IF NOT EXISTS ancestors(dest TEXT PRIMARY KEY, snapshot BLOB NOT NULL);
      CREATE TABLE IF NOT EXISTS protected_credentials(id TEXT PRIMARY KEY, protected BLOB NOT NULL);
      CREATE TABLE IF NOT EXISTS github_browser_account(id INTEGER PRIMARY KEY CHECK(id=1), protected BLOB NOT NULL);
      CREATE TABLE IF NOT EXISTS project_code_targets(project TEXT PRIMARY KEY, owner TEXT NOT NULL, name TEXT NOT NULL, branch TEXT NOT NULL, private INTEGER NOT NULL);
      CREATE TABLE IF NOT EXISTS retired_cloud_credentials(id INTEGER PRIMARY KEY, vault_key TEXT, github_marker BLOB);
      CREATE TABLE IF NOT EXISTS oauth_apps(provider TEXT PRIMARY KEY,client_id TEXT NOT NULL,protected BLOB,tenant TEXT);")?;
    Ok(conn)
}

pub fn load(path: &Path, provider: Provider) -> Result<Saved> {
    let row: Option<(String, String, Option<String>)> = db(path)?
        .query_row(
            "SELECT config, credential, last_backup FROM destinations WHERE provider=?1",
            [provider.label()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    if let Some((json, key, last_backup)) = row {
        let config: Config = serde_json::from_str(&json)?;
        ensure!(
            config.provider == provider,
            "Perfil de nuvem inconsistente."
        );
        Ok(Saved {
            config,
            catalogue: path.to_owned(),
            key: Some(key),
            last_backup,
        })
    } else {
        Ok(Saved {
            catalogue: path.to_owned(),
            config: Config::empty(provider),
            key: None,
            last_backup: None,
        })
    }
}

pub fn save(path: &Path, current: &Saved, config: Config, secret: &str) -> Result<Saved> {
    save_destination(path, current, config, secret, None)
}

pub(crate) fn save_and_activate(
    path: &Path,
    current: &Saved,
    config: Config,
    secret: &str,
    expected_active: Provider,
) -> Result<Saved> {
    save_destination(path, current, config, secret, Some(expected_active))
}

fn save_destination(
    path: &Path,
    current: &Saved,
    config: Config,
    secret: &str,
    activate: Option<Provider>,
) -> Result<Saved> {
    config.validate()?;
    let mut db = db(path)?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if let Some(expected) = activate {
        let existing: Option<String> = tx
            .query_row("SELECT provider FROM policy WHERE id=1", [], |r| r.get(0))
            .optional()?;
        ensure!(
            existing.as_deref().unwrap_or(Provider::default().label()) == expected.label(),
            "O destino ativo mudou."
        );
    }
    let prior: Option<(String, String)> = tx
        .query_row(
            "SELECT credential,config FROM destinations WHERE provider=?1",
            [config.provider.label()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    ensure!(
        prior.as_ref().map(|p| &p.0) == current.key.as_ref()
            && prior.as_ref().is_none_or(
                |p| serde_json::from_str::<Config>(&p.1).ok().as_ref() == Some(&current.config)
            ),
        "A conexão foi alterada em outra janela. Reabra a aba."
    );
    let secret = secret.trim();
    let old_github = if !secret.is_empty() {
        current.github_marker(&tx)?
    } else {
        None
    };
    let use_browser =
        config.provider == Provider::Github && crate::cloud_oauth::is_github_login(secret);
    if use_browser && old_github.as_deref() != Some(secret) {
        ensure!(
            read_account(&tx)?.is_some_and(|account| account.marker == secret),
            "A conta GitHub mudou. Reabra a aba e selecione a conta atual."
        );
    }
    let replacement = !secret.is_empty() && old_github.as_deref() != Some(secret);
    let key = if replacement {
        let key = uuid::Uuid::new_v4().to_string();
        if use_browser
            || secret.len() > 2560
            || (config.provider == Provider::Azure
                && crate::cloud_oauth::azure_client(secret).is_some())
        {
            save_protected(&tx, &key, secret)?;
        } else {
            cloud_secrets::save(&key, secret)?;
        }
        key
    } else {
        current
            .key
            .clone()
            .context("Informe uma credencial para este destino.")?
    };
    let changed = connection_key(&config)? != connection_key(&current.config)?;
    let commit = (|| -> Result<()> {
        tx.execute("INSERT INTO destinations(provider,config,credential) VALUES (?1,?2,?3) ON CONFLICT(provider) DO UPDATE SET config=excluded.config,credential=excluded.credential,last_backup=CASE WHEN ?4 THEN NULL ELSE last_backup END",
            params![config.provider.label(),serde_json::to_string(&config)?,key,changed || replacement])?;
        if replacement || changed {
            clear_destination_state(&tx, &current.config)?;
            clear_destination_state(&tx, &config)?;
        }
        if replacement && let Some(old) = &current.key {
            retire_credential(&tx, Some(old), old_github.as_deref())?;
            tx.execute("DELETE FROM protected_credentials WHERE id=?1", [old])?;
        }
        if activate.is_some() {
            tx.execute("INSERT INTO policy VALUES(1,?1,0,0,'') ON CONFLICT(id) DO UPDATE SET provider=excluded.provider", [config.provider.label()])?;
        }
        tx.commit()?;
        Ok(())
    })();
    if let Err(error) = commit {
        if replacement {
            let _ = cloud_secrets::erase(&key);
        }
        return Err(error);
    }
    sweep_retired(&mut db);
    Ok(Saved {
        config,
        catalogue: path.to_owned(),
        key: Some(key),
        last_backup: if replacement || changed {
            None
        } else {
            current.last_backup.clone()
        },
    })
}

pub fn forget(path: &Path, saved: &Saved) -> Result<()> {
    if let Some(key) = &saved.key {
        let mut connection = db(path)?;
        let tx = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let removed = tx.execute(
            "DELETE FROM destinations WHERE provider=?1 AND credential=?2 AND config=?3",
            params![
                saved.config.provider.label(),
                key,
                serde_json::to_string(&saved.config)?
            ],
        )?;
        ensure!(removed == 1, "A conexão mudou. Reabra a aba.");
        let old_marker = saved.github_marker(&tx)?;
        retire_credential(&tx, Some(key), old_marker.as_deref())?;
        clear_destination_state(&tx, &saved.config)?;
        tx.execute("DELETE FROM protected_credentials WHERE id=?1", [key])?;
        tx.commit()?;
        sweep_retired(&mut connection);
    }
    Ok(())
}

fn clear_destination_state(tx: &Connection, config: &Config) -> Result<()> {
    let dest = connection_key(config)?;
    tx.execute("DELETE FROM receipts WHERE dest=?1", [&dest])?;
    tx.execute("DELETE FROM ancestors WHERE dest=?1", [&dest])?;
    Ok(())
}

pub fn connection_key(config: &Config) -> Result<String> {
    // Revoking or granting public visibility changes the authorization, not the remote file.
    let mut destination = config.clone();
    destination.github_public_repo = None;
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&destination)?)
    ))
}

fn project_key(id: &str) -> String {
    format!("{:x}", Sha256::digest(id.as_bytes()))
}

pub fn upload(
    store: &Store,
    target: &Saved,
    project: Option<&str>,
    only_changes: bool,
) -> Result<bool> {
    backup_with(store, target, project, only_changes, |snapshot, key| {
        let remote = target.remote()?;
        match key {
            Some(key) => remote.upload_named(snapshot, Some(key)),
            None => remote.upload(snapshot),
        }
    })
}

fn backup_with(
    store: &Store,
    target: &Saved,
    project: Option<&str>,
    only_changes: bool,
    send: impl FnOnce(&Path, Option<&str>) -> Result<()>,
) -> Result<bool> {
    let scratch = tempfile::tempdir_in(
        store
            .path()
            .parent()
            .context("Pasta do banco indisponível.")?,
    )?;
    let snapshot = scratch.path().join("hub.sqlite3");
    if target.config.allows_public_github() {
        store.backup_public(project, &snapshot)?;
    } else {
        match project {
            Some(id) => store.backup_project(id, &snapshot)?,
            None => store.backup(&snapshot)?,
        }
    }
    let dest = connection_key(&target.config)?;
    let scope = project.map(project_key).unwrap_or_default();
    let mut digest = Sha256::new();
    std::io::copy(&mut std::fs::File::open(&snapshot)?, &mut digest)?;
    let digest = format!("{:x}", digest.finalize());
    let catalogue = db(&catalogue_path(store))?;
    let previous: Option<String> = catalogue
        .query_row(
            "SELECT digest FROM receipts WHERE scope=?1 AND dest=?2",
            params![scope, dest],
            |r| r.get(0),
        )
        .optional()?;
    if only_changes && previous.as_deref() == Some(&digest) {
        return Ok(false);
    }
    send(&snapshot, project.map(|_| scope.as_str()))?;
    catalogue.execute("INSERT INTO receipts VALUES(?1,?2,?3) ON CONFLICT(scope,dest) DO UPDATE SET digest=excluded.digest",params![scope,dest,digest])?;
    if project.is_none() {
        catalogue.execute("UPDATE destinations SET last_backup=?1 WHERE provider=?2 AND credential=?3 AND config=?4",params![chrono::Utc::now().to_rfc3339(), target.config.provider.label(), target.key, serde_json::to_string(&target.config)?])?;
    }
    Ok(true)
}

pub fn download(target: &Saved, project: Option<&str>) -> Result<tempfile::TempDir> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("hub.sqlite3");
    let remote = target.remote()?;
    if let Some(id) = project {
        remote.download_named(&path, Some(&project_key(id)))?;
    } else {
        remote.download(&path)?;
    }
    Ok(temp)
}

#[derive(Default)]
pub struct Policy {
    pub provider: Provider,
    pub automatic: bool,
    pub last_check: i64,
    pub outcome: String,
}

pub fn policy(path: &Path) -> Result<Policy> {
    Ok(db(path)?
        .query_row(
            "SELECT provider,automatic,last_check,outcome FROM policy WHERE id=1",
            [],
            |r| {
                let label: String = r.get(0)?;
                Ok(Policy {
                    provider: Provider::ALL
                        .into_iter()
                        .find(|p| p.label() == label)
                        .unwrap_or_default(),
                    automatic: r.get(1)?,
                    last_check: r.get(2)?,
                    outcome: r.get(3)?,
                })
            },
        )
        .optional()?
        .unwrap_or_default())
}
pub fn set_policy(store: &Store, provider: Provider, automatic: bool) -> Result<()> {
    update_policy(store, provider, automatic, None)
}

pub(crate) fn set_automatic_checked(
    store: &Store,
    provider: Provider,
    before: bool,
    automatic: bool,
) -> Result<()> {
    update_policy(store, provider, automatic, Some(before))
}

fn update_policy(
    store: &Store,
    provider: Provider,
    automatic: bool,
    expected: Option<bool>,
) -> Result<()> {
    let path = catalogue_path(store);
    let mut conn = db(&path)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let (old_provider, old_auto) = tx
        .query_row(
            "SELECT provider,automatic FROM policy WHERE id=1",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)),
        )
        .optional()?
        .unwrap_or_else(|| (Provider::default().label().into(), false));
    if let Some(expected) = expected {
        ensure!(
            provider.label() == old_provider && expected == old_auto,
            "O agendamento mudou."
        );
    }
    ensure!(
        !automatic
            || tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM destinations WHERE provider=?1)",
                [provider.label()],
                |r| r.get::<_, bool>(0)
            )?,
        "Salve o destino antes de ativar backups automáticos."
    );
    let profile = store.schedule_root();
    if automatic != old_auto {
        crate::cloud_scheduler::configure(profile, automatic)?;
    }
    if let Err(e)=tx.execute("INSERT INTO policy VALUES(1,?1,?2,0,'') ON CONFLICT(id) DO UPDATE SET provider=excluded.provider,automatic=excluded.automatic",params![provider.label(),automatic]).and_then(|_|tx.commit()) {
        if automatic != old_auto {let _ = crate::cloud_scheduler::configure(profile,old_auto);}
        return Err(e.into());
    }
    Ok(())
}

pub fn open_transfer_lock(store: &Store) -> Result<std::fs::File> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(store.profile_path().with_file_name(".hub-nuvem.lock"))?;
    file.try_lock()
        .context("Já há uma operação de nuvem em andamento neste PC.")?;
    Ok(file)
}

pub fn automatic(store: &Store) -> Result<()> {
    let _lock = open_transfer_lock(store)?;
    let path = catalogue_path(store);
    let cfg = policy(&path)?;
    if !cfg.automatic {
        return Ok(());
    }
    let now = chrono::Utc::now().timestamp();
    if cfg.last_check > 0 && now >= cfg.last_check && now - cfg.last_check < 7100 {
        return Ok(());
    }
    let result = (|| -> Result<bool> {
        let target = load(&path, cfg.provider)?;
        upload(store, &target, None, true)
    })();
    let summary = match &result {
        Ok(true) => "Enviado".into(),
        Ok(false) => "Sem alterações".into(),
        Err(error) => format!("{error:#}"),
    };
    db(&path)?.execute(
        "UPDATE policy SET last_check=?1,outcome=?2 WHERE id=1",
        params![now, summary],
    )?;
    result.map(|_| ())
}

pub(super) fn local_ancestor(store: &Store, dest: &str) -> Result<Option<Vec<u8>>> {
    Ok(db(&catalogue_path(store))?
        .query_row(
            "SELECT snapshot FROM ancestors WHERE dest=?1",
            [dest],
            |r| r.get(0),
        )
        .optional()?)
}
pub(super) fn save_ancestor(store: &Store, dest: &str, snapshot: &[u8]) -> Result<()> {
    db(&catalogue_path(store))?.execute("INSERT INTO ancestors VALUES(?1,?2) ON CONFLICT(dest) DO UPDATE SET snapshot=excluded.snapshot",params![dest,snapshot])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_public_consent_is_bound_to_the_destination_and_preserves_legacy_state() -> Result<()>
    {
        let legacy = r#"{"provider":"Github","blob_url":"","owner":"pessoa","repo":"projeto","branch":"main","path":"hub.db","folder":"root","google_client":""}"#;
        let config: Config = serde_json::from_str(legacy)?;
        assert_eq!(serde_json::to_string(&config)?, legacy);
        assert!(!config.allows_public_github());
        let key = connection_key(&config)?;
        assert_eq!(key, format!("{:x}", Sha256::digest(legacy.as_bytes())));
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("cloud.sqlite3");
        let conn = db(&path)?;
        conn.execute("INSERT INTO destinations(provider,config,credential,last_backup) VALUES('GitHub',?1,'fixture','before')",[legacy])?;
        conn.execute(
            "INSERT INTO ancestors(dest,snapshot) VALUES(?1,x'01')",
            [&key],
        )?;
        conn.execute(
            "INSERT INTO receipts(scope,dest,digest) VALUES('',?1,'digest')",
            [&key],
        )?;
        let mut approved = config.clone();
        approved.github_public_repo = Some("Pessoa/Projeto".into());
        let confirmed = save(&path, &load(&path, Provider::Github)?, approved.clone(), "")?;
        assert!(load(&path, Provider::Github)?.config.allows_public_github());
        assert_eq!(confirmed.last_backup.as_deref(), Some("before"));
        assert_eq!(connection_key(&approved)?, key);
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM ancestors WHERE dest=?1",
                [&key],
                |r| r.get::<_, i64>(0)
            )?,
            1
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM receipts WHERE dest=?1", [&key], |r| r
                .get::<_, i64>(0))?,
            1
        );
        approved.owner = "outra".into();
        assert!(!approved.allows_public_github() && approved.validate().is_err());
        let reverted = save(&path, &confirmed, config, "")?;
        assert!(!reverted.config.allows_public_github());
        assert!(
            confirmed
                .remote()
                .err()
                .is_some_and(|err| err.to_string().contains("autorização"))
        );
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn browser_registration_survives_restart_and_is_separate_from_account_and_profile() -> Result<()>
    {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("cloud.sqlite3");
        let client_file = folder.path().join("cliente.json");
        std::fs::write(
            &client_file,
            r#"{"installed":{"client_id":"sample.apps.googleusercontent.com","client_secret":"example-desktop-material"}}"#,
        )?;
        let client = crate::drive_login::import_client(&client_file)?;
        save_google_app(&path, &client)?;
        std::fs::remove_file(client_file)?;
        let saved = load(&path, Provider::Drive)?;
        assert!(!saved.ready());
        assert_eq!(
            google_app(&path, &saved)?.unwrap().client_secret,
            client.client_secret
        );
        assert!(app_id(&folder.path().join("other.sqlite3"), Provider::Drive)?.is_none());
        let bytes: Vec<u8> = db(&path)?.query_row(
            "SELECT protected FROM oauth_apps WHERE provider=?1",
            [Provider::Drive.label()],
            |r| r.get(0),
        )?;
        assert!(
            !bytes
                .windows(client.client_secret.len())
                .any(|w| w == client.client_secret.as_bytes())
        );
        let old = load(&folder.path().join("legacy.sqlite3"), Provider::Drive)?;
        let mut config = old.config.clone();
        config.google_client = client.client_id;
        let legacy = save(
            &old.catalogue,
            &old,
            config,
            r#"{"client_secret":"legacy-app","refresh_token":"example-refresh"}"#,
        )?;
        let legacy_app = google_app(&old.catalogue, &legacy)?;
        forget(&old.catalogue, &legacy)?;
        assert_eq!(legacy_app.unwrap().client_secret, "legacy-app");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn large_provider_credentials_use_windows_protection_and_disconnect_removes_them() -> Result<()>
    {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("nuvem.sqlite3");
        let blank = load(&path, Provider::Azure)?;
        let mut config = blank.config.clone();
        config.blob_url = "https://sample.blob.core.windows.net/backup/hub.db".into();
        let material = "example-credential-data".repeat(250);
        let saved = save(&path, &blank, config, &material)?;
        assert_eq!(saved.secret()?, material);
        forget(&path, &saved)?;
        let count: i64 =
            db(&path)?.query_row("SELECT count(*) FROM protected_credentials", [], |r| {
                r.get(0)
            })?;
        assert_eq!(count, 0);
        assert!(!load(&path, Provider::Azure)?.ready());
        Ok(())
    }
    use std::cell::Cell;

    #[test]
    fn two_hour_check_skips_identical_backup_and_retries_a_failed_change() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open_profile(dir.path())?;
        let target = load(&catalogue_path(&store), Provider::Github)?;
        let sends = Cell::new(0);
        let send = |file: &Path, key: Option<&str>| -> Result<()> {
            ensure!(file.metadata()?.len() > 0 && key.is_none());
            sends.set(sends.get() + 1);
            Ok(())
        };
        assert!(backup_with(&store, &target, None, true, send)?);
        assert!(!backup_with(&store, &target, None, true, send)?);
        store.create_project("novo", "Novo")?;
        assert!(backup_with(&store, &target, None, true, |_, _| anyhow::bail!("offline")).is_err());
        assert!(backup_with(&store, &target, None, true, send)?);
        assert!(!backup_with(&store, &target, None, true, send)?);
        assert!(backup_with(&store, &target, None, false, send)?);
        assert_eq!(sends.get(), 3);
        let mut key = String::new();
        backup_with(&store, &target, Some("novo"), false, |_, id| {
            key = id.unwrap().to_owned();
            Ok(())
        })?;
        assert_ne!(key, project_key("outro-projeto"));
        assert_ne!(key, "");
        Ok(())
    }
}
