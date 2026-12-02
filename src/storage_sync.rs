use super::*;
use regex::Regex;
use std::sync::OnceLock;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Area {
    Root,
    Dashboard,
    Agents,
    Nested,
}

fn child_area(area: Area, key: &str) -> Area {
    match (area, key) {
        (Area::Root, "agentDashboard") => Area::Dashboard,
        (Area::Root, "agents") => Area::Agents,
        _ => Area::Nested,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn portable_snapshot_omits_machine_data_and_applies_with_local_compare_and_swap() -> Result<()>
    {
        let temp = tempfile::tempdir()?;
        let a = Store::open_profile(&temp.path().join("a"))?;
        let b = Store::open_profile(&temp.path().join("b"))?;
        a.create_project("p", "Projeto")?;
        let folder = temp.path().join("code");
        fs::create_dir(&folder)?;
        a.set_project_folder("p", Some(&folder))?;
        let extra = json!({"description":"Primeira", "privateKey":"sentinela", "story":r"arquivo C:\pessoal\algo",
             "url":"https://example.org/notes", "other":"prévia comum"});
        a.edit(
            "p",
            "Autor",
            Change::PatchProject {
                patch: extra,
                expected: None,
            },
        )?;
        let baseline = a.sync_snapshot()?;
        let meta = &baseline["p"]["data"]["project"];
        assert_eq!(meta["url"], "https://example.org/notes");
        for key in ["sourcePath", "privateKey", "story", "updatedAt"] {
            assert!(meta.get(key).is_none());
        }
        b.apply_sync_snapshot(&json!({}), &baseline)?;
        assert_eq!(b.sync_snapshot()?, baseline);
        b.edit(
            "p",
            "Autor",
            Change::PatchProject {
                patch: json!({"description":"Segunda"}),
                expected: None,
            },
        )?;
        let changed = b.sync_snapshot()?;
        a.apply_sync_snapshot(&baseline, &changed)?;
        assert_eq!(a.sync_snapshot()?, changed);
        let saved = a.project("p")?;
        assert_eq!(a.project_folder("p")?, Some(folder));
        assert_eq!(saved.data["project"]["privateKey"], "sentinela");
        assert_eq!(saved.data["project"]["story"], r"arquivo C:\pessoal\algo");
        assert!(a.apply_sync_snapshot(&baseline, &changed).is_err());
        assert!(a.apply_sync_snapshot(&changed, &json!({})).is_err());
        let mut bad = changed.clone();
        bad["p"]["data"]["project"]["sourcePath"] = json!(r"C:\malicioso");
        assert!(a.apply_sync_snapshot(&changed, &bad).is_err());
        assert_eq!(a.sync_snapshot()?, changed);
        Ok(())
    }

    #[test]
    fn portable_inventory_tracks_stored_projects_and_omits_private_draft_data() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let store = Store::open_profile(temp.path())?;
        assert_eq!(store.sync_snapshot()?, json!({}));
        store.insert_fixture(Project {
            id: "sintetico".into(),
            name: "Projeto de teste".into(),
            revision: 3,
            data: json!({"project":{"name":"Projeto de teste"},
                "tasks":[{"id":"T-1","title":"Teste"}],
                "agentDashboard":{"snapshot":{"private":true}},
                "nativeDrafts":[{"id":"D-1","rawBackup":"somente local"}]}),
        })?;
        let data = store.sync_snapshot()?;
        let project = &data["sintetico"]["data"];
        assert_eq!(project["tasks"][0]["id"], "T-1");
        assert!(project["agentDashboard"].get("snapshot").is_none());
        assert!(project["nativeDrafts"][0].get("rawBackup").is_none());
        Ok(())
    }

    #[test]
    fn signed_links_and_local_chat_rows_stay_on_their_original_computer() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let local = Store::open_profile(&temp.path().join("a"))?;
        let remote = Store::open_profile(&temp.path().join("b"))?;
        let signed = "Evidência do build em https://example.invalid/b?sv=sample&sig=sample.";
        let userinfo = "Veja (https://user:sample@example.invalid/board) para detalhes.";
        let token_url = "https://sample@example.invalid/path";
        let public = "Detalhes em https://example.invalid/notes?id=7";
        let local_chat = "00000000-0000-7000-8000-000000000001";
        let data = json!({
            "project":{"name":"Teste","evidence":signed,"summary":userinfo,"link":public},
            "notes":[{"id":token_url,"title":"Privada"},{"title":"Sem identificador"}],
            "agents":[{"id":local_chat,"role":"Local"},{"id":"age-test","role":"Ambos"}],
            "tasks":[{"id":local_chat,"title":"Identificador comum de tarefa"}]
        });
        local.insert_fixture(Project {
            id: "p".into(),
            name: "Teste".into(),
            revision: 1,
            data: data.clone(),
        })?;
        let baseline = local.sync_snapshot()?;
        let shared = &baseline["p"]["data"];
        assert_eq!(shared["project"], json!({"name":"Teste","link":public}));
        assert_eq!(shared["notes"], json!([{"title":"Sem identificador"}]));
        assert_eq!(shared["agents"], json!([{"id":"age-test","role":"Ambos"}]));
        assert_eq!(shared["tasks"], data["tasks"]);
        assert_eq!(local.project("p")?.data, data);
        for link in [
            signed,
            userinfo,
            token_url,
            "https://example.invalid/blob?%73%69%67=sample",
        ] {
            let mut invalid = baseline.clone();
            invalid["p"]["data"]["project"]["evidence"] = json!(link);
            assert!(remote.apply_sync_snapshot(&json!({}), &invalid).is_err());
            assert!(remote.projects()?.is_empty());
        }
        let mut incoming_local_chat = baseline.clone();
        incoming_local_chat["p"]["data"]["agents"] = data["agents"].clone();
        assert!(
            remote
                .apply_sync_snapshot(&json!({}), &incoming_local_chat)
                .is_err()
        );
        remote.apply_sync_snapshot(&json!({}), &baseline)?;
        let mut updated = baseline.clone();
        updated["p"]["data"]["project"]["status"] = json!("Feito");
        local.apply_sync_snapshot(&baseline, &updated)?;
        let saved = local.project("p")?;
        assert_eq!(saved.data["project"]["evidence"], signed);
        assert_eq!(saved.data["project"]["summary"], userinfo);
        assert_eq!(saved.data["notes"], data["notes"]);
        assert_eq!(saved.data["agents"], data["agents"]);
        let mut collision = updated.clone();
        collision["p"]["data"]["project"]["evidence"] = json!("Texto público");
        assert!(local.apply_sync_snapshot(&updated, &collision).is_err());
        assert_eq!(local.project("p")?.data, saved.data);
        Ok(())
    }
}

fn shared_field(area: Area, key: &str) -> bool {
    if area == Area::Root {
        return COLLECTIONS.contains(&key)
            || matches!(
                key,
                "project" | "schemaVersion" | "deleted" | "agentDashboard" | "nativeDrafts"
            );
    }
    if area == Area::Dashboard && key == "snapshot" {
        return false;
    }
    let normalized = key.replace(['-', '_'], "").to_ascii_lowercase();
    !matches!(
        normalized.as_str(),
        "updatedat"
            | "sourcepath"
            | "canonicalpath"
            | "evidencebase"
            | "installerpath"
            | "projectfolder"
            | "rawbackup"
            | "rawhtmlsha256"
            | "rolloutpath"
            | "threadid"
            | "chatid"
            | "sessionid"
            | "settings"
            | "connections"
            | "grants"
            | "mobileaccess"
            | "mcp"
            | "authorization"
            | "cookie"
            | "apikey"
            | "tls"
            | "token"
            | "tokenhash"
            | "accesstoken"
            | "refreshtoken"
            | "idtoken"
            | "bearertoken"
            | "privatekey"
            | "password"
            | "secret"
            | "clientsecret"
            | "credentials"
    )
}

pub(super) fn portable_text(value: &str) -> bool {
    static LOCAL: OnceLock<Regex> = OnceLock::new();
    let pattern = LOCAL.get_or_init(|| Regex::new(r"(?i)(?:^|[^\pL\pN_])(?:[a-z]:[\\/]|\\\\[^\\\s]+\\|file://|/(?:home|users|volumes|mnt|media|tmp|etc|opt|var)/)|\bhub_[a-f0-9]{64}\b|\bbearer\s+[a-z0-9._+/=-]{12,}|\b(?:gh[pours]_|github_pat_|sk-)[a-z0-9_-]{16,}|-----BEGIN (?:[A-Z0-9 ]+ )?PRIVATE KEY-----").expect("valid portable data pattern"));
    static URL_CREDENTIAL: OnceLock<Regex> = OnceLock::new();
    let credential = URL_CREDENTIAL.get_or_init(|| {
        // URI authority with userinfo, or a signed query parameter in a URL embedded in prose.
        Regex::new(r"(?i)//[^/@?#\s\\]+@|[?&](?:amp;)?(?:(?:s|%[57]3)(?:i|%[46]9)(?:g|%[46]7)|access_token|refresh_token|client_secret|x-amz-signature|x-goog-signature)=")
            .expect("valid credential URL pattern")
    });
    !pattern.is_match(value) && !credential.is_match(value)
}

fn private_item(item: &Value, area: Area) -> bool {
    if let Some(text) = item.as_str() {
        return !portable_text(text);
    }
    item.get("id").and_then(Value::as_str).is_some_and(|id| {
        !portable_text(id)
            || (area == Area::Agents
                && uuid::Uuid::try_parse(id).is_ok_and(|uuid| uuid.get_version_num() == 7))
    })
}

fn projection(raw: &Value, area: Area) -> Option<Value> {
    match raw {
        Value::Object(data) => Some(Value::Object(
            data.iter()
                .filter_map(|(key, value)| {
                    if !shared_field(area, key) || !portable_text(key) {
                        return None;
                    }
                    projection(value, child_area(area, key)).map(|value| (key.clone(), value))
                })
                .collect(),
        )),
        Value::Array(items) => Some(Value::Array(
            items
                .iter()
                .filter(|item| !private_item(item, area))
                .filter_map(|v| projection(v, Area::Nested))
                .collect(),
        )),
        Value::String(text) if !portable_text(text) => None,
        value => Some(value.clone()),
    }
}

fn reinstate_local(shared: &mut Value, local: &Value, area: Area) -> Result<()> {
    match (shared, local) {
        (Value::Object(merged), Value::Object(original)) => {
            for (key, value) in original {
                let next = child_area(area, key);
                if let Some(target) = merged.get_mut(key) {
                    ensure!(
                        !value.as_str().is_some_and(|s| !portable_text(s)),
                        "Um campo compartilhado coincide com um valor privado deste PC. Mova o conteúdo local desse campo antes de sincronizar."
                    );
                    reinstate_local(target, value, next)?;
                } else if !shared_field(area, key)
                    || !portable_text(key)
                    || value.as_str().is_some_and(|s| !portable_text(s))
                {
                    merged.insert(key.clone(), value.clone());
                }
            }
        }
        (Value::Array(merged), Value::Array(original)) => {
            // Stable record IDs attach private fields to the same task after reordering.
            let visible: Vec<_> = original
                .iter()
                .filter(|item| !private_item(item, area))
                .collect();
            let by_id: std::collections::HashMap<_, _> = visible
                .iter()
                .filter_map(|v| v.get("id")?.as_str().map(|id| (id, *v)))
                .collect();
            for (index, item) in merged.iter_mut().enumerate() {
                let old = match item.get("id").and_then(Value::as_str) {
                    Some(id) => by_id.get(id).copied(),
                    None => visible.get(index).copied(),
                };
                if let Some(old) = old {
                    reinstate_local(item, old, Area::Nested)?;
                }
            }
            let mut public = std::mem::take(merged).into_iter();
            for old in original {
                if private_item(old, area) {
                    merged.push(old.clone());
                } else if let Some(item) = public.next() {
                    merged.push(item);
                }
            }
            merged.extend(public);
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn entry(project: &Project) -> Result<Value> {
    projected_entry(&project.id, &project.name, &project.data)
}

fn projected_entry(id: &str, name: &str, data: &Value) -> Result<Value> {
    validate_id(id)?;
    validate_name(name)?;
    ensure!(
        portable_text(name) && portable_text(id),
        "O nome ou identificador de um projeto contém um caminho local ou uma credencial. Altere-o antes de sincronizar."
    );
    ensure!(
        data.is_object() && data["project"]["name"].as_str() == Some(name),
        "Nome do projeto inconsistente no documento compartilhado."
    );
    Ok(json!({"name":name,"data":projection(data,Area::Root).context("Ficha inválida")?}))
}

pub(crate) fn read_sync_projects(
    projects: &Value,
    legacy: bool,
    allow_deletions: bool,
) -> Result<Value> {
    let mut shared = Map::new();
    for (id, value) in projects.as_object().context("Mapa de projetos inválido.")? {
        if allow_deletions && value.is_null() {
            validate_id(id)?;
            ensure!(portable_text(id), "Identificador de exclusão inválido.");
            shared.insert(id.clone(), Value::Null);
            continue;
        }
        let name = value["name"]
            .as_str()
            .context("Projeto sem nome no documento compartilhado.")?;
        let safe = projected_entry(id, name, &value["data"])?;
        ensure!(
            legacy || &safe == value,
            "O documento compartilhado contém informações reservadas ao PC."
        );
        shared.insert(id.clone(), safe);
    }
    Ok(Value::Object(shared))
}

fn snapshot(db: &Sqlite) -> Result<Value> {
    let ids: Vec<String> = db
        .prepare("SELECT id FROM projects ORDER BY id")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut map = Map::new();
    for id in ids {
        map.insert(id.clone(), entry(&find_project(db, &id)?)?);
    }
    for id in db
        .prepare("SELECT id FROM deleted_projects ORDER BY id")?
        .query_map([], |r| r.get::<_, String>(0))?
    {
        let id = id?;
        validate_id(&id)?;
        ensure!(portable_text(&id), "Identificador de exclusão inválido.");
        ensure!(
            map.insert(id, Value::Null).is_none(),
            "Um projeto ativo foi marcado como excluído."
        );
    }
    Ok(Value::Object(map))
}

impl Store {
    pub fn sync_snapshot(&self) -> Result<Value> {
        let mut db = self.db()?;
        let tx = db.transaction()?;
        snapshot(&tx)
    }

    pub fn apply_sync_snapshot(&self, expected: &Value, merged: &Value) -> Result<()> {
        let after = merged
            .as_object()
            .context("Snapshot deve ser um mapa de projetos.")?;
        let mut db = self.db()?;
        let needs_cleanup = after
            .iter()
            .any(|(id, value)| value.is_null() && expected.get(id).is_some_and(Value::is_object));
        self.with_project_links(&mut db, needs_cleanup, |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let current = snapshot(&tx)?;
            ensure!(
                expected == &current,
                "O painel mudou durante a sincronização. Recarregue e compare novamente."
            );
            let before = current.as_object().context("Snapshot local inválido")?;
            ensure!(
                before.keys().all(|id| after.contains_key(id)),
                "O documento está incompleto. Uma exclusão precisa ser marcada explicitamente."
            );
            let now = timestamp();
            for (id, value) in after {
                if before.get(id) == Some(value) {
                    continue;
                }
                validate_id(id)?;
                if value.is_null() {
                    ensure!(portable_text(id), "Identificador de exclusão inválido.");
                    if before.get(id).is_some_and(Value::is_object) {
                        delete_project_rows(&tx, id)?;
                        git_trust::forget(self, &tx, Some(id))?;
                    } else {
                        tx.execute(
                            "INSERT OR IGNORE INTO deleted_projects(id) VALUES(?1)",
                            [id],
                        )?;
                    }
                    continue;
                }
                let name = value["name"].as_str().context("Nome ausente no snapshot")?;
                validate_name(name)?;
                let mut data = value["data"].clone();
                ensure!(
                    data.is_object() && data["project"]["name"].as_str() == Some(name),
                    "Metadados de projeto inválidos no snapshot."
                );
                let mut project = Project {
                    id: id.clone(),
                    name: name.into(),
                    data: data.clone(),
                    revision: 1,
                };
                ensure!(
                    entry(&project)? == *value,
                    "O snapshot contém campos locais ou campos que o Hub não compartilha."
                );
                if before.get(id).is_some_and(Value::is_object) {
                    let local = find_project(&tx, id)?;
                    project.revision = local
                        .revision
                        .checked_add(1)
                        .context("Limite de revisões atingido")?;
                    reinstate_local(&mut data, &local.data, Area::Root)?;
                    data["updatedAt"] = json!(now);
                    project.data = data;
                    tx.execute(
                        "UPDATE projects SET name=?1,data=?2,revision=?3 WHERE id=?4",
                        params![
                            name,
                            serde_json::to_string(&project.data)?,
                            project.revision,
                            id
                        ],
                    )?;
                } else {
                    insert_project(&tx, &project)?;
                }
                append_history(
                    &tx,
                    &project,
                    "Sincronização",
                    "Alterações entre computadores",
                    &now,
                )?;
            }
            tx.commit()?;
            Ok(())
        })?;
        drop(db);
        self.retry_exports()?;
        Ok(())
    }
}
