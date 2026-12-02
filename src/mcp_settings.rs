use crate::{
    cloud::{
        self, GithubAccount, Provider,
        project_code::{self, Target},
    },
    cloud_remote::{self, GithubRepo},
    store::{Connection, Store},
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::path::{Component, Path, PathBuf};

type Reply<T = Value> = Result<T, &'static str>;
const DENIED: &str = "A conexão não tem essa permissão de configuração.";
const INVALID: &str =
    "Informe uma configuração válida por chamada, com a revisão retornada pela consulta.";
const STALE: &str = "A configuração mudou. Consulte a revisão atual antes de tentar novamente.";
const LOCAL: &str = "Confira o caminho absoluto da pasta no computador do Hub.";
const CLOUD: &str =
    "Confira a conta autorizada e o acesso ao destino nas configurações de nuvem do Hub.";
const PUBLIC: &str = "Um destino público exige permissão para destinos públicos e confirm_public com proprietário/repositório.";

fn access(store: &Store, token: &str, project: Option<&str>, write: bool) -> Reply<Connection> {
    let grant = store.authorize(token).map_err(|_| DENIED)?.ok_or(DENIED)?;
    let allowed = match project {
        Some(id) => {
            grant.allows(id, "project.settings.write")
                || (!write && grant.allows(id, "project.settings.read"))
        }
        None => {
            grant.allows_hub("hub.settings.write")
                || (!write && grant.allows_hub("hub.settings.read"))
        }
    };
    allowed.then_some(grant).ok_or(DENIED)
}

fn revision(payload: &mut Value, scope: &str, account: Option<&GithubAccount>) -> Reply<()> {
    let mut hash = Sha256::new();
    hash.update(
        serde_json::to_vec(&(scope, &*payload, account.map(|a| &a.marker))).map_err(|_| INVALID)?,
    );
    payload["revision"] = json!(format!("{:x}", hash.finalize()));
    Ok(())
}

fn change<'a>(patch: &'a Map<String, Value>, state: &Value) -> Reply<(&'a str, &'a Value)> {
    if patch.len() != 2
        || patch
            .get("expected_revision")
            .and_then(Value::as_str)
            .is_none()
    {
        return Err(INVALID);
    }
    if patch["expected_revision"] != state["revision"] {
        return Err(STALE);
    }
    patch
        .iter()
        .find(|(key, _)| key.as_str() != "expected_revision")
        .map(|(key, v)| (key.as_str(), v))
        .ok_or(INVALID)
}

fn folder(value: &Value) -> Reply<Option<&Path>> {
    if value.is_null() {
        return Ok(None);
    }
    let input = value
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control))
        .ok_or(LOCAL)?;
    let path = Path::new(input);
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return Err(LOCAL);
    }
    #[cfg(windows)]
    if !matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
    {
        return Err(LOCAL);
    }
    Ok(Some(path))
}

struct Repository<'a> {
    owner: &'a str,
    name: &'a str,
    branch: &'a str,
    path: Option<&'a str>,
    public: Option<&'a str>,
}

impl<'a> Repository<'a> {
    fn parse(value: &'a Value, backup: bool) -> Reply<Self> {
        let obj = value.as_object().ok_or(INVALID)?;
        if obj.keys().any(|k| {
            !matches!(k.as_str(), "owner" | "name" | "branch" | "confirm_public")
                && !(backup && k == "path")
        }) {
            return Err(INVALID);
        }
        let word = |key: &str| {
            obj.get(key)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
                .ok_or(INVALID)
        };
        let (owner, name, branch) = (word("owner")?, word("name")?, word("branch")?);
        let valid_part = |s: &str| {
            s.len() <= 100
                && s != "."
                && s != ".."
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        };
        if !valid_part(owner)
            || !valid_part(name)
            || branch.len() > 255
            || !project_code::valid_branch(branch)
        {
            return Err(INVALID);
        }
        let path = backup.then(|| word("path")).transpose()?;
        if path.is_some_and(|p| {
            p.len() > 1024 || p.contains('\\') || p.split('/').any(|s| matches!(s, "" | "." | ".."))
        }) {
            return Err(INVALID);
        }
        let public = obj
            .contains_key("confirm_public")
            .then(|| word("confirm_public"))
            .transpose()?;
        Ok(Self {
            owner,
            name,
            branch,
            path,
            public,
        })
    }

    fn check(&self, remote: &GithubRepo, public_grant: bool) -> Reply<()> {
        if !self.owner.eq_ignore_ascii_case(&remote.owner)
            || !self.name.eq_ignore_ascii_case(&remote.name)
        {
            return Err(CLOUD);
        }
        if !remote.private
            && !(public_grant
                && self.public.is_some_and(|s| {
                    s.eq_ignore_ascii_case(&format!("{}/{}", remote.owner, remote.name))
                }))
        {
            return Err(PUBLIC);
        }
        Ok(())
    }
}

fn project_state(store: &Store, id: &str) -> Reply<(Value, Option<Target>, Option<GithubAccount>)> {
    let path = cloud::catalogue_path(store);
    let target = project_code::load(&path, id).map_err(|_| CLOUD)?;
    let account = cloud::github_account(&path).map_err(|_| CLOUD)?;
    let source = store.project_folder(id).map_err(|_| LOCAL)?;
    let info = store.project_info_folder(id).map_err(|_| LOCAL)?;
    let mut state = json!({
        "project_id":id, "source_folder":source, "project_file_folder":info,
        "repository":target.as_ref().map(|t|json!({"owner":t.owner,"name":t.name,"branch":t.branch,"private":t.private})),
        "github_account":account.as_ref().map(|a|&a.login)
    });
    revision(&mut state, id, account.as_ref())?;
    Ok((state, target, account))
}

pub(crate) fn project(
    store: &Store,
    token: &str,
    id: &str,
    patch: Option<&Map<String, Value>>,
) -> Reply {
    project_with(
        store,
        token,
        id,
        patch,
        cloud_remote::github_project_repository,
    )
}

fn project_with(
    store: &Store,
    token: &str,
    id: &str,
    patch: Option<&Map<String, Value>>,
    lookup: impl FnOnce(&GithubAccount, &str, &str) -> anyhow::Result<GithubRepo>,
) -> Reply {
    access(store, token, Some(id), patch.is_some())?;
    let (state, before, account) = project_state(store, id)?;
    let Some(patch) = patch else {
        return Ok(state);
    };
    let (key, value) = change(patch, &state)?;
    let path = cloud::catalogue_path(store);
    match key {
        "source_folder" => {
            let old = state[key].as_str().map(Path::new);
            store.set_project_folder_checked(id,folder(value)?,Some((token,old))).map_err(|_| "Pasta de código indisponível ou configuração alterada. Consulte novamente.")?;
        }
        "project_file_folder" => {
            let old = state[key].as_str().map(Path::new);
            store
                .set_project_info_checked(id, folder(value)?, Some((token, old)))
                .map_err(
                    |_| "Pasta da ficha indisponível, em conflito ou alterada. Consulte novamente.",
                )?;
        }
        "repository" if value.is_null() => {
            store
                .write_cloud_setting(Some(id), token, false, || {
                    project_code::clear(&path, id, before.as_ref())
                })
                .map_err(|_| STALE)?;
        }
        "repository" => {
            let choice = Repository::parse(value, false)?;
            let account = account.as_ref().ok_or(CLOUD)?;
            let remote = lookup(account, choice.owner, choice.name).map_err(|_| CLOUD)?;
            let allowed = access(store, token, Some(id), true)?;
            choice.check(&remote, allowed.allows(id, "project.settings.public"))?;
            let target = Target {
                owner: remote.owner,
                name: remote.name,
                branch: choice.branch.to_owned(),
                private: remote.private,
            };
            store
                .write_cloud_setting(Some(id), token, !target.private, || {
                    project_code::save(&path, id, account, before.as_ref(), &target)
                })
                .map_err(|_| STALE)?;
        }
        _ => return Err(INVALID),
    }
    access(store, token, Some(id), false)?;
    project_state(store, id).map(|s| s.0)
}

struct HubState {
    view: Value,
    settings: crate::settings::Settings,
    github: cloud::Saved,
    azure: cloud::Saved,
    drive: cloud::Saved,
    account: Option<GithubAccount>,
    active: Provider,
}

impl HubState {
    fn load(store: &Store) -> Reply<Self> {
        let path = cloud::catalogue_path(store);
        let settings = store.settings().map_err(|_| LOCAL)?;
        let github = cloud::load(&path, Provider::Github).map_err(|_| CLOUD)?;
        let azure = cloud::load(&path, Provider::Azure).map_err(|_| CLOUD)?;
        let drive = cloud::load(&path, Provider::Drive).map_err(|_| CLOUD)?;
        let account = cloud::github_account(&path).map_err(|_| CLOUD)?;
        let policy = cloud::policy(&path).map_err(|_| CLOUD)?;
        let cfg = &github.config;
        let mut view = json!({
            "projects_root":(!settings.projects_root.as_os_str().is_empty()).then_some(&settings.projects_root),
            "data_dir":settings.data_dir, "github_account":account.as_ref().map(|a|&a.login),
            "active_provider":policy.provider.label(),"automatic_backup":policy.automatic,
            "active_data_dir":store.path().parent(),
            "azure_blob_url":(azure.ready() && azure.config.validate().is_ok()).then_some(&azure.config.blob_url),
            "drive_folder":(drive.ready() && drive.config.validate().is_ok()).then_some(&drive.config.folder),
            "github_backup":github.ready().then(||json!({"owner":cfg.owner,"name":cfg.repo,"branch":cfg.branch,"path":cfg.path,"public_authorized":cfg.allows_public_github()}))
        });
        revision(&mut view, "hub", account.as_ref())?;
        Ok(Self {
            view,
            settings,
            github,
            azure,
            drive,
            account,
            active: policy.provider,
        })
    }
}

fn retarget(
    store: &Store,
    token: &str,
    state: &HubState,
    key: &str,
    value: &Value,
    probe: impl FnOnce(&cloud::Saved) -> Reply<()>,
) -> Reply<()> {
    let input = value
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 2048 && !s.chars().any(char::is_control))
        .ok_or(INVALID)?;
    let current = if key == "azure_blob_url" {
        &state.azure
    } else {
        &state.drive
    };
    if !current.ready() {
        return Err(
            "Conecte a conta e salve o primeiro destino deste provedor na aba Nuvem do Hub.",
        );
    }
    let mut candidate = current.clone();
    if candidate.config.provider == Provider::Azure {
        let original = reqwest::Url::parse(&current.config.blob_url).map_err(|_| CLOUD)?;
        candidate.config.blob_url = input.to_owned();
        candidate.config.validate().map_err(|_| INVALID)?;
        let new = reqwest::Url::parse(input).map_err(|_| INVALID)?;
        if original.origin() != new.origin() {
            return Err(
                "Escolha um blob da conta de Storage autorizada. Para mudar de conta, conecte-a na aba Nuvem.",
            );
        }
    } else {
        candidate.config.folder = input.to_owned();
        candidate.config.validate().map_err(|_| INVALID)?;
    }
    probe(&candidate)?;
    access(store, token, None, true)?;
    store
        .write_cloud_setting(None, token, false, || {
            cloud::save_and_activate(
                &cloud::catalogue_path(store),
                current,
                candidate.config,
                "",
                state.active,
            )
        })
        .map_err(|_| CLOUD)?;
    Ok(())
}

pub(crate) fn hub(store: &Store, token: &str, patch: Option<&Map<String, Value>>) -> Reply {
    hub_with(
        store,
        token,
        patch,
        |state, choice| {
            if state.github.ready() {
                state
                    .github
                    .github_backup_repository(choice.owner, choice.name, "")
                    .map_err(|_| CLOUD)
            } else {
                cloud_remote::github_project_repository(
                    state.account.as_ref().ok_or(CLOUD)?,
                    choice.owner,
                    choice.name,
                )
                .map_err(|_| CLOUD)
            }
        },
        |candidate| {
            candidate.remote().and_then(|remote|remote.check_backup_destination()).map_err(|_| "Confira o acesso ao contêiner Azure ou à pasta do Drive para a conta conectada.")
        },
    )
}

fn hub_with(
    store: &Store,
    token: &str,
    patch: Option<&Map<String, Value>>,
    github_lookup: impl FnOnce(&HubState, &Repository<'_>) -> Reply<GithubRepo>,
    probe: impl FnOnce(&cloud::Saved) -> Reply<()>,
) -> Reply {
    access(store, token, None, patch.is_some())?;
    let state = HubState::load(store)?;
    let Some(patch) = patch else {
        return Ok(state.view);
    };
    let (key, value) = change(patch, &state.view)?;
    match key {
        "azure_blob_url" | "drive_folder" => retarget(store, token, &state, key, value, probe)?,
        "automatic_backup" => {
            let enabled = value.as_bool().ok_or(INVALID)?;
            access(store, token, None, true)?;
            store
                .write_cloud_setting(None, token, false, || {
                    cloud::set_automatic_checked(
                        store,
                        state.active,
                        state.view["automatic_backup"] == true,
                        enabled,
                    )
                })
                .map_err(|_| "Salve um destino e confira o agendamento na aba Nuvem.")?;
        }
        "projects_root" | "data_dir" => {
            let mut next = state.settings.clone();
            match key {
                "projects_root" => {
                    next.projects_root = folder(value)?.map(Path::to_owned).unwrap_or_default()
                }
                _ => next.data_dir = PathBuf::from(folder(value)?.ok_or(LOCAL)?),
            }
            access(store, token, None, true)?;
            store
                .update_settings_checked(&state.settings, &next, Some(token))
                .map_err(|_| "Pasta indisponível ou alterada. Confira o destino e a revisão.")?;
        }
        "github_backup" => {
            let choice = Repository::parse(value, true)?;
            let remote = github_lookup(&state, &choice)?;
            let credential = if state.github.ready() {
                ""
            } else {
                state.account.as_ref().ok_or(CLOUD)?.marker.as_str()
            };
            let allowed = access(store, token, None, true)?;
            choice.check(&remote, allowed.allows_hub("hub.settings.public"))?;
            let mut cfg = state.github.config.clone();
            cfg.github_public_repo =
                (!remote.private).then(|| format!("{}/{}", remote.owner, remote.name));
            cfg.owner = remote.owner;
            cfg.repo = remote.name;
            cfg.branch = choice.branch.to_owned();
            cfg.path = choice.path.ok_or(INVALID)?.to_owned();
            store
                .write_cloud_setting(None, token, !remote.private, || {
                    cloud::save_and_activate(
                        &cloud::catalogue_path(store),
                        &state.github,
                        cfg,
                        credential,
                        state.active,
                    )
                })
                .map_err(|_| CLOUD)?;
        }
        _ => return Err(INVALID),
    }
    access(store, token, None, false)?;
    HubState::load(store).map(|s| s.view)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::store::Grant;
    use anyhow::Result;
    use std::fs;

    fn setup(root: &Path) -> Result<(Store, Connection, String)> {
        let store = Store::open_profile(root)?;
        store.create_project("p", "Projeto")?;
        let connection = Connection {
            id: "settings".into(),
            label: "Teste".into(),
            instructions: String::new(),
            guide_format: Default::default(),
            collaboration: false,
            create_permissions: None,
            enabled: true,
            grants: vec![Grant {
                project_id: "p".into(),
                actions: vec!["project.settings.write".into()],
            }],
            hub_permissions: vec!["hub.settings.write".into()],
        };
        store.save_connection(&connection)?;
        let token = store.issue_token(&connection.id)?;
        Ok((store, connection, token))
    }

    fn patch(state: &Value, key: &str, value: Value) -> Map<String, Value> {
        Map::from_iter([
            ("expected_revision".into(), state["revision"].clone()),
            (key.to_owned(), value),
        ])
    }

    #[test]
    fn settings_scope_and_revisions_protect_project_folders_and_profile_relocation() -> Result<()> {
        let t = tempfile::tempdir()?;
        let profile = t.path().join("profile");
        let (store, mut connection, token) = setup(&profile)?;
        let src = t.path().join("code");
        fs::create_dir(&src)?;
        let info = t.path().join("export");
        let start = project(&store, &token, "p", None).map_err(anyhow::Error::msg)?;
        let next = project(
            &store,
            &token,
            "p",
            Some(&patch(&start, "source_folder", json!(&src))),
        )
        .map_err(anyhow::Error::msg)?;
        assert!(crate::git_trust::check(&store, "p", &src).is_err());
        assert_eq!(
            project(
                &store,
                &token,
                "p",
                Some(&patch(&start, "project_file_folder", json!(&info)))
            ),
            Err(STALE)
        );
        project(
            &store,
            &token,
            "p",
            Some(&patch(&next, "project_file_folder", json!(&info))),
        )
        .map_err(anyhow::Error::msg)?;
        assert!(info.join("ficha-p.json").is_file());
        let hub_before = hub(&store, &token, None).map_err(anyhow::Error::msg)?;
        let roots = t.path().join("projects");
        let after = hub(
            &store,
            &token,
            Some(&patch(&hub_before, "projects_root", json!(&roots))),
        )
        .map_err(anyhow::Error::msg)?;
        let moved = t.path().join("new-data");
        let result = hub(
            &store,
            &token,
            Some(&patch(&after, "data_dir", json!(&moved))),
        )
        .map_err(anyhow::Error::msg)?;
        assert_eq!(result["active_data_dir"], hub_before["active_data_dir"]);
        assert_eq!(result["data_dir"], json!(&moved));
        connection.hub_permissions.clear();
        store.save_connection(&connection)?;
        assert_eq!(hub(&store, &token, None), Err(DENIED));
        let current = store.settings()?;
        let proposal = crate::settings::Settings {
            projects_root: t.path().join("revoked"),
            ..current.clone()
        };
        assert!(
            store
                .update_settings_checked(&current, &proposal, Some(&token))
                .is_err()
        );
        assert!(!proposal.projects_root.exists());
        assert!(
            store
                .write_cloud_setting::<()>(None, &token, false, || panic!(
                    "revoked token entered the save"
                ))
                .is_err()
        );
        drop(store);
        let reopened = Store::open_profile(&profile)?;
        assert_eq!(reopened.path().parent(), Some(moved.as_path()));
        assert_eq!(reopened.project_folder("p")?, Some(src));
        assert_eq!(reopened.settings()?.projects_root, roots);
        Ok(())
    }

    #[test]
    fn settings_reuse_saved_accounts_for_separate_code_and_backup_destinations() -> Result<()> {
        let t = tempfile::tempdir()?;
        let (store, mut grant, token) = setup(t.path())?;
        let path = cloud::catalogue_path(&store);
        let account = GithubAccount {
            login: "example".into(),
            marker: format!("hub-github-gcm-v1:{}", uuid::Uuid::new_v4()),
        };
        cloud::remember_github_account(&path, &account)?;
        let remote = |name: &str| GithubRepo {
            owner: "example".into(),
            name: name.to_owned(),
            branch: "main".into(),
            private: false,
        };
        let git_input = json!({"owner":"example","name":"code","branch":"main","confirm_public":"example/code"});
        let code_start = project(&store, &token, "p", None).map_err(anyhow::Error::msg)?;
        let set_code = patch(&code_start, "repository", git_input);
        assert_eq!(
            project_with(&store, &token, "p", Some(&set_code), |_, _, n| Ok(remote(
                n
            ))),
            Err(PUBLIC)
        );
        grant.grants[0]
            .actions
            .push("project.settings.public".into());
        store.save_connection(&grant)?;
        let code = project_with(&store, &token, "p", Some(&set_code), |_, _, n| {
            Ok(remote(n))
        })
        .map_err(anyhow::Error::msg)?;
        assert_eq!(code["repository"]["name"], "code");
        let backup_input = json!({"owner":"example","name":"backups","branch":"main","path":"backup.db","confirm_public":"example/backups"});
        let start = hub(&store, &token, None).map_err(anyhow::Error::msg)?;
        let pick = patch(&start, "github_backup", backup_input);
        let with = |settings: &Map<String, Value>| {
            hub_with(
                &store,
                &token,
                Some(settings),
                |_, repo| Ok(remote(repo.name)),
                |_| panic!("unexpected provider"),
            )
        };
        assert_eq!(with(&pick), Err(PUBLIC));
        grant.hub_permissions.push("hub.settings.public".into());
        store.save_connection(&grant)?;
        let selected = with(&pick).map_err(anyhow::Error::msg)?;
        assert_eq!(selected["github_backup"]["name"], "backups");
        assert!(selected["github_backup"]["public_authorized"] == true);
        assert!(!selected.to_string().contains(&account.marker));
        assert_eq!(project_code::load(&path, "p")?.unwrap().name, "code");
        let mut credentials = Vec::new();
        for (provider, key, original, new_value) in [
            (
                Provider::Azure,
                "azure_blob_url",
                "https://example.blob.core.windows.net/container/old.db",
                "https://example.blob.core.windows.net/container/new.db",
            ),
            (Provider::Drive, "drive_folder", "root", "next-drive-folder"),
        ] {
            let empty = cloud::load(&path, provider)?;
            let mut config = empty.config.clone();
            if provider == Provider::Azure {
                config.blob_url = original.into();
            } else {
                config.folder = original.into();
            }
            let secret = format!("test-only-{}", uuid::Uuid::new_v4());
            cloud::save(&path, &empty, config, &secret)?;
            let before = hub(&store, &token, None).map_err(anyhow::Error::msg)?;
            let mut revoked = grant.clone();
            revoked.hub_permissions.clear();
            let pending = patch(&before, key, json!(new_value));
            let stopped = hub_with(
                &store,
                &token,
                Some(&pending),
                |_, _| panic!(),
                |_| {
                    store.save_connection(&revoked).map_err(|_| DENIED)?;
                    Ok(())
                },
            );
            assert_eq!(stopped, Err(DENIED));
            store.save_connection(&grant)?;
            assert_eq!(
                hub(&store, &token, None).map_err(anyhow::Error::msg)?,
                before
            );
            if provider == Provider::Azure {
                let outside = patch(
                    &before,
                    key,
                    json!("https://other.blob.core.windows.net/container/new.db"),
                );
                assert!(
                    hub_with(
                        &store,
                        &token,
                        Some(&outside),
                        |_, _| panic!(),
                        |_| panic!("untrusted host")
                    )
                    .is_err()
                );
            }
            let chosen = hub_with(
                &store,
                &token,
                Some(&patch(&before, key, json!(new_value))),
                |_, _| panic!(),
                |candidate| {
                    assert_eq!(candidate.config.provider, provider);
                    Ok(())
                },
            )
            .map_err(anyhow::Error::msg)?;
            assert_eq!(chosen[key], new_value);
            assert_eq!(chosen["active_provider"], provider.label());
            assert!(!chosen.to_string().contains(&secret));
            assert_eq!(chosen["github_backup"]["name"], "backups");
            credentials.push(cloud::load(&path, provider)?);
        }
        for saved in credentials {
            cloud::forget(&path, &saved)?;
        }
        cloud::forget(&path, &cloud::load(&path, Provider::Github)?)?;
        Ok(())
    }
}
