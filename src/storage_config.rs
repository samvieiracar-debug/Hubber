use super::*;
use crate::settings::Settings;
use std::{
    fs,
    net::{IpAddr, SocketAddr},
};

pub(super) fn read(db: &Sqlite, path: &Path) -> Result<Settings> {
    let value: Option<String> = db
        .query_row(
            "SELECT value FROM settings WHERE key='preferences'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    let mut prefs: Settings = match value {
        Some(value) => serde_json::from_str(&value).context("Ler as configurações salvas")?,
        None => Settings::default(),
    };
    if prefs.data_dir.as_os_str().is_empty() {
        prefs.data_dir = path.parent().context("Banco sem pasta")?.to_owned();
    }
    Ok(prefs)
}

pub(super) fn directory(path: &Path, create: bool) -> Result<PathBuf> {
    ensure!(path.is_absolute(), "Informe o caminho completo da pasta.");
    if create {
        fs::create_dir_all(path).with_context(|| format!("Criar a pasta {}", path.display()))?;
    }
    ensure!(path.is_dir(), "Pasta indisponível: {}", path.display());
    Ok(path.to_owned())
}

pub(super) fn same_dir(left: &Path, right: &Path) -> bool {
    left == right
        || left
            .canonicalize()
            .ok()
            .zip(right.canonicalize().ok())
            .is_some_and(|(left, right)| left == right)
}

impl Store {
    pub(crate) fn write_cloud_setting<T>(
        &self,
        project: Option<&str>,
        token: &str,
        public: bool,
        save: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        // Project deletion and permission changes take the primary write lock.
        // Keep it until the small catalogue write completes; network I/O must
        // already be finished before entering this transaction.
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let access = authorize(&tx, token)?.context("Conexão inválida")?;
        if let Some(id) = project {
            ensure!(
                access.allows(id, "project.settings.write")
                    && (!public || access.allows(id, "project.settings.public")),
                "Acesso negado"
            );
            ensure!(
                tx.prepare("SELECT 1 FROM projects WHERE id=?1")?
                    .exists([id])?,
                "Projeto indisponível."
            );
        } else {
            ensure!(
                access.allows_hub("hub.settings.write")
                    && (!public || access.allows_hub("hub.settings.public")),
                "Acesso negado"
            );
        }
        let result = save()?;
        tx.commit()?;
        Ok(result)
    }

    pub fn settings(&self) -> Result<Settings> {
        read(&*self.db()?, self.path())
    }

    #[cfg(test)]
    pub fn save_settings(&self, value: &Settings) -> Result<()> {
        self.update_settings(&self.settings()?, value).map(|_| ())
    }

    pub fn update_settings(&self, base: &Settings, proposed: &Settings) -> Result<Settings> {
        self.update_settings_checked(base, proposed, None)
    }

    pub(crate) fn update_settings_checked(
        &self,
        base: &Settings,
        proposed: &Settings,
        token: Option<&str>,
    ) -> Result<Settings> {
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(token) = token {
            let access = authorize(&tx, token)?.context("Conexão inválida")?;
            ensure!(access.allows_hub("hub.settings.write"), "Acesso negado");
        }
        let current = read(&tx, self.path())?;
        let mut value = Settings {
            reduce_motion: merge(
                "animações",
                &base.reduce_motion,
                &proposed.reduce_motion,
                &current.reduce_motion,
            )?,
            project_list: merge(
                "lista de projetos",
                &base.project_list,
                &proposed.project_list,
                &current.project_list,
            )?,
            project_order: merge(
                "ordem dos projetos",
                &base.project_order,
                &proposed.project_order,
                &current.project_order,
            )?,
            check_updates_on_startup: merge(
                "verificação de atualizações",
                &base.check_updates_on_startup,
                &proposed.check_updates_on_startup,
                &current.check_updates_on_startup,
            )?,
            theme: merge("tema", &base.theme, &proposed.theme, &current.theme)?,
            language: merge(
                "idioma",
                &base.language,
                &proposed.language,
                &current.language,
            )?,
            mcp_address: merge(
                "endereço MCP",
                &base.mcp_address,
                &proposed.mcp_address,
                &current.mcp_address,
            )?,
            projects_root: merge(
                "pasta dos projetos",
                &base.projects_root,
                &proposed.projects_root,
                &current.projects_root,
            )?,
            data_dir: merge(
                "pasta dos dados",
                &base.data_dir,
                &proposed.data_dir,
                &current.data_dir,
            )?,
        };
        if value.mcp_address != current.mcp_address {
            let address: SocketAddr = value
                .mcp_address
                .trim()
                .parse()
                .context("Informe um IP e uma porta válidos para o MCP.")?;
            let local = match address.ip() {
                IpAddr::V4(ip) => ip.is_loopback() || ip.is_private(),
                IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local(),
            };
            ensure!(
                local && address.port() > 0,
                "Use um IP local ou privado e uma porta entre 1 e 65535."
            );
            value.mcp_address = address.to_string();
        }
        if value.projects_root != current.projects_root
            && !value.projects_root.as_os_str().is_empty()
        {
            value.projects_root = directory(&value.projects_root, true)?;
        }
        if value.data_dir != current.data_dir {
            value.data_dir = directory(&value.data_dir, true)?;
            let active = self.path().parent().context("Banco sem pasta")?;
            if same_dir(&value.data_dir, active) {
                value.data_dir = active.to_owned();
            } else {
                ensure!(
                    !value.data_dir.join("hub.sqlite3").try_exists()?,
                    "A pasta já contém outro banco do Hub. Selecione uma pasta livre."
                );
                profile::check_destination(&value.data_dir)?;
            }
        }
        tx.execute(
            "INSERT INTO settings(key,value) VALUES('preferences',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [serde_json::to_string(&value)?],
        )?;
        tx.commit()?;
        Ok(value)
    }

    pub fn project_folder(&self, id: &str) -> Result<Option<PathBuf>> {
        let project = self.project(id)?;
        Ok(project.data["project"]["sourcePath"]
            .as_str()
            .filter(|v| !v.is_empty())
            .map(PathBuf::from))
    }

    pub fn set_project_folder(&self, id: &str, folder: Option<&Path>) -> Result<()> {
        self.set_project_folder_checked(id, folder, None)
    }

    pub(crate) fn set_project_folder_checked(
        &self,
        id: &str,
        folder: Option<&Path>,
        agent: Option<(&str, Option<&Path>)>,
    ) -> Result<()> {
        let folder = folder.map(|p| directory(p, false)).transpose()?;
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let project = find_project(&tx, id)?;
        let old = &project.data["project"]["sourcePath"];
        let actor = if let Some((token, expected)) = agent {
            let access = authorize(&tx, token)?.context("Conexão inválida")?;
            ensure!(access.allows(id, "project.settings.write"), "Acesso negado");
            ensure!(
                old.as_str().filter(|p| !p.is_empty()).map(Path::new) == expected,
                "A pasta mudou."
            );
            format!("MCP · {}", access.label)
        } else {
            "Você".to_owned()
        };
        let patch = json!({"sourcePath": folder});
        if old != &patch["sourcePath"] {
            write_edit(
                &tx,
                project,
                &actor,
                Change::PatchProject {
                    patch,
                    expected: None,
                },
            )?;
            git_trust::forget(self, &tx, Some(id))?;
            tx.commit()?;
            exports::sync_after_edit(&mut db, id);
        }
        Ok(())
    }
}

pub(super) fn merge<T: Eq + Clone>(field: &str, base: &T, proposed: &T, current: &T) -> Result<T> {
    if proposed == base {
        return Ok(current.clone());
    }
    ensure!(
        current == base || current == proposed,
        "Outra janela alterou a configuração de {field}. Reabra as configurações para conferir."
    );
    Ok(proposed.clone())
}

pub(super) struct NewFolder {
    pub(super) path: PathBuf,
    pub(super) committed: bool,
}

impl Drop for NewFolder {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_dir(&self.path);
        }
    }
}

pub(super) fn prepare_project_folder(
    db: &Sqlite,
    path: &Path,
    name: &str,
) -> Result<Option<NewFolder>> {
    let root = read(db, path)?.projects_root;
    if root.as_os_str().is_empty() {
        return Ok(None);
    }
    // Use an ordinary Windows component even for project names containing drive letters or devices.
    let cleaned: String = name
        .chars()
        .take(72)
        .map(|c| {
            if c.is_alphanumeric() || " -_".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect();
    let stem = cleaned.trim_matches([' ', '-']);
    let upper = stem.to_ascii_uppercase();
    let reserved = matches!(
        upper.as_str(),
        "" | "CON" | "PRN" | "AUX" | "NUL" | "CONIN" | "CONOUT"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        upper.strip_prefix(prefix).is_some_and(|n| {
            ["1", "2", "3", "4", "5", "6", "7", "8", "9", "¹", "²", "³"].contains(&n)
        })
    });
    let stem = if reserved {
        format!("Projeto-{stem}")
    } else {
        stem.to_owned()
    };
    let mut path = root.join(&stem);
    if path.try_exists()? {
        path = root.join(format!("{stem}-{}", uuid::Uuid::new_v4().simple()));
    }
    fs::create_dir(&path)
        .with_context(|| format!("Criar a pasta do projeto {}", path.display()))?;
    Ok(Some(NewFolder {
        path,
        committed: false,
    }))
}
