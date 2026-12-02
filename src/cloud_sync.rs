use crate::{
    cloud::{self, Saved},
    store::Store,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

const FORMAT: &str = "hub-projects-sync-v2";
const DELETION_FORMAT: &str = "hub-projects-sync-v3";
const LEGACY_FORMAT: &str = "hub-projects-sync-v1";

pub struct Conflict {
    pub path: String,
    pub local: Option<Value>,
    pub remote: Option<Value>,
}

pub struct Plan {
    pub conflicts: Vec<Conflict>,
    destination: String,
    ancestor: Option<Vec<u8>>,
    base: Value,
    local: Value,
    remote: Value,
    remote_tag: Option<String>,
    legacy_remote: bool,
}

fn document(bytes: &[u8]) -> Result<(Value, bool)> {
    let data: Value =
        serde_json::from_slice(bytes).context("Documento de sincronização inválido.")?;
    let legacy = data["format"] == LEGACY_FORMAT;
    let deletions = data["format"] == DELETION_FORMAT;
    ensure!(
        legacy || deletions || data["format"] == FORMAT,
        "Formato de sincronização incompatível."
    );
    Ok((
        crate::store::read_sync_projects(&data["projects"], legacy, deletions)?,
        legacy,
    ))
}

pub fn prepare(store: &Store, target: &Saved) -> Result<Plan> {
    let destination = cloud::connection_key(&target.config)?;
    prepare_against(store, destination, target.remote()?.sync_get()?)
}

type RemoteState = Option<(String, Vec<u8>)>;

fn prepare_against(store: &Store, destination: String, cloud: RemoteState) -> Result<Plan> {
    let ancestor = cloud::local_ancestor(store, &destination)?;
    ensure!(
        cloud.is_some() || ancestor.is_none(),
        "O documento de sincronização conhecido foi removido. Restaure-o no destino ou configure outro destino."
    );
    let local = store.sync_snapshot()?;
    let (remote_tag, remote, base, legacy_remote) = match cloud {
        Some((tag, bytes)) => {
            let baseline = match &ancestor {
                Some(bytes) => document(bytes)?.0,
                None => json!({}),
            };
            let (remote, legacy) = document(&bytes)?;
            (Some(tag), remote, baseline, legacy)
        }
        None => (None, local.clone(), local.clone(), false),
    };
    let mut plan = Plan {
        conflicts: Vec::new(),
        destination,
        ancestor,
        base,
        local,
        remote,
        remote_tag,
        legacy_remote,
    };
    let (_, conflicts) = merge_projects(&plan.base, &plan.local, &plan.remote, &[]);
    plan.conflicts = conflicts;
    Ok(plan)
}

pub fn apply(store: &Store, target: &Saved, plan: Plan, choices: &[bool]) -> Result<()> {
    let dest = cloud::connection_key(&target.config)?;
    let remote = target.remote()?;
    apply_against(
        store,
        &dest,
        plan,
        choices,
        || remote.sync_get(),
        |tag, bytes| remote.sync_put(tag, bytes),
    )
}

fn apply_against(
    store: &Store,
    destination: &str,
    plan: Plan,
    choices: &[bool],
    read: impl FnOnce() -> Result<RemoteState>,
    write: impl FnOnce(Option<&str>, &[u8]) -> Result<()>,
) -> Result<()> {
    ensure!(
        choices.len() == plan.conflicts.len(),
        "Escolha uma versão para cada conflito."
    );
    ensure!(
        destination == plan.destination,
        "O destino da sincronização mudou."
    );
    ensure!(
        cloud::local_ancestor(store, &plan.destination)? == plan.ancestor,
        "Outra sincronização avançou. Compare novamente."
    );
    let latest = read()?;
    check_remote_revision(
        plan.remote_tag.as_deref(),
        latest.as_ref().map(|(tag, _)| tag.as_str()),
    )?;
    let (merged, _) = merge_projects(&plan.base, &plan.local, &plan.remote, choices);
    let format = if merged
        .as_object()
        .is_some_and(|p| p.values().any(Value::is_null))
    {
        DELETION_FORMAT
    } else {
        FORMAT
    };
    let bytes = serde_json::to_vec(&json!({"format":format,"projects":merged}))?;
    // Apply locally with CAS first. A remote failure leaves all decisions and edits on this PC
    // and the previous ancestor intact. A retry can reconcile those edits with the new head.
    store.apply_sync_snapshot(&plan.local, &merged)?;
    if plan.remote_tag.is_none() || plan.legacy_remote || merged != plan.remote {
        write(plan.remote_tag.as_deref(), &bytes)?;
    }
    cloud::save_ancestor(store, &plan.destination, &bytes)?;
    Ok(())
}

fn check_remote_revision(expected: Option<&str>, actual: Option<&str>) -> Result<()> {
    ensure!(
        expected == actual,
        "O documento remoto mudou durante a comparação. Compare novamente."
    );
    Ok(())
}

fn keyed_path(parent: &str, key: &str) -> String {
    // JSON Pointer escaping keeps paths unambiguous for IDs containing slashes or tildes.
    format!("{parent}/{}", key.replace('~', "~0").replace('/', "~1"))
}

fn display_path(pointer: &str, local: &Value, remote: &Value) -> String {
    let mut pieces = pointer
        .trim_start_matches('/')
        .split('/')
        .map(|v| v.replace("~1", "/").replace("~0", "~"));
    let id = pieces.next().unwrap_or_default();
    let name = [local, remote]
        .into_iter()
        .find_map(|side| side.get(&id)?.get("name")?.as_str())
        .unwrap_or(&id);
    let mut labels = vec![name.to_owned()];
    for (i, key) in pieces.enumerate() {
        if i == 0 && key == "data" {
            continue;
        }
        let key = key
            .strip_prefix("legacy: ")
            .or_else(|| key.strip_prefix("item: "))
            .unwrap_or(&key);
        let label = match key {
            "tasks" => "Tarefas",
            "versions" => "Versões",
            "commits" => "Commits",
            "notes" => "Anotações",
            "reports" => "Relatos",
            "agents" => "Frentes",
            "agentUpdates" => "Atualizações",
            "build" => "Etapas",
            "project" => "Dados do projeto",
            "checklist" => "Checklist",
            "name" => "Nome",
            "title" => "Título",
            "description" => "Descrição",
            "state" => "Estado",
            "done" => "Concluído",
            "text" => "Texto",
            "owner" => "Responsável",
            "priority" => "Prioridade",
            other => other,
        };
        labels.push(label.to_owned());
    }
    labels.join(" › ")
}

fn merge_projects(
    base: &Value,
    local: &Value,
    remote: &Value,
    choices: &[bool],
) -> (Value, Vec<Conflict>) {
    let mut work = Merge {
        choices,
        conflicts: Vec::new(),
    };
    let mut output = Map::new();
    // An absent key may be from an earlier Hub or an incomplete document. Only null marks deletion.
    for id in keys(local).chain(keys(remote)).collect::<BTreeSet<_>>() {
        let mut value = match (local.get(id), remote.get(id)) {
            (Some(left), Some(right)) if left == right => {
                output.insert(id.clone(), left.clone());
                continue;
            }
            (Some(left), Some(right)) if left.is_null() || right.is_null() => {
                let old = base.get(id);
                let chosen = if old == Some(left) {
                    right
                } else if old == Some(right) {
                    left
                } else {
                    // Reuse the conflict dialog's absent-value display for the deleted side.
                    let index = work.conflicts.len();
                    let _ = work.conflict(&keyed_path("", id), left.get("name"), right.get("name"));
                    if choices.get(index).copied().unwrap_or(true) {
                        left
                    } else {
                        right
                    }
                };
                output.insert(id.clone(), chosen.clone());
                continue;
            }
            (Some(left), Some(right)) => {
                let strip_duplicate_name = |item: &Value| {
                    let mut value = item.clone();
                    if let Some(details) = value
                        .pointer_mut("/data/project")
                        .and_then(Value::as_object_mut)
                    {
                        details.remove("name");
                    }
                    value
                };
                let old = base
                    .get(id)
                    .filter(|v| v.is_object())
                    .map(strip_duplicate_name);
                let l = strip_duplicate_name(left);
                let r = strip_duplicate_name(right);
                let mut out = work
                    .value(&keyed_path("", id), old.as_ref(), Some(&l), Some(&r))
                    .expect("both projects exist");
                if old.is_none() {
                    work.unpaired_deletions(id, &mut out["data"], &l["data"], &r["data"]);
                }
                out["data"]["project"]["name"] = out["name"].clone();
                out
            }
            (Some(item), None) | (None, Some(item)) => {
                output.insert(id.clone(), item.clone());
                continue;
            }
            _ => unreachable!(),
        };
        // Choosing to keep a record also cancels its counterpart's deletion marker.
        let data = &mut value["data"];
        if data["deleted"].is_object() {
            let alive: HashSet<String> = [
                "tasks",
                "versions",
                "commits",
                "notes",
                "reports",
                "agents",
                "agentUpdates",
                "build",
                "nativeDrafts",
            ]
            .iter()
            .filter_map(|key| data.get(*key).and_then(Value::as_array))
            .flatten()
            .filter_map(|row| row["id"].as_str().map(str::to_owned))
            .collect();
            if let Some(deleted) = data["deleted"].as_object_mut() {
                let left = &local[id]["data"]["deleted"];
                let right = &remote[id]["data"]["deleted"];
                deleted.retain(|item, _| {
                    !alive.contains(item) || left.get(item).is_some() == right.get(item).is_some()
                });
            }
        }
        output.insert(id.clone(), value);
    }
    for conflict in &mut work.conflicts {
        conflict.path = display_path(&conflict.path, local, remote);
    }
    (Value::Object(output), work.conflicts)
}

fn keys(value: &Value) -> impl Iterator<Item = &String> {
    value.as_object().into_iter().flat_map(Map::keys)
}

struct Merge<'a> {
    choices: &'a [bool],
    conflicts: Vec<Conflict>,
}

impl Merge<'_> {
    /// On first pairing we have no shared baseline. A deletion marker is
    /// evidence that a missing record was deliberately removed on that PC.
    fn unpaired_deletions(
        &mut self,
        project: &str,
        merged: &mut Value,
        local: &Value,
        remote: &Value,
    ) {
        if !local["deleted"].is_object() && !remote["deleted"].is_object() {
            return;
        }
        for key in [
            "tasks",
            "versions",
            "commits",
            "notes",
            "reports",
            "agents",
            "agentUpdates",
            "build",
            "nativeDrafts",
        ] {
            let Some(rows) = merged.get_mut(key).and_then(Value::as_array_mut) else {
                continue;
            };
            let marked_absent = |data: &Value, id: &str| {
                data["deleted"].get(id).is_some()
                    && !data[key].as_array().is_some_and(|records| {
                        records
                            .iter()
                            .any(|record| record["id"].as_str() == Some(id))
                    })
            };
            rows.retain(|row| {
                let Some(id) = row["id"].as_str() else {
                    return true;
                };
                let (left, right) = (marked_absent(local, id), marked_absent(remote, id));
                if left == right {
                    return true;
                }
                let path = keyed_path(&format!("{}/data/{key}", keyed_path("", project)), id);
                self.conflict(&path, (!left).then_some(row), (!right).then_some(row))
                    .is_some()
            });
        }
    }

    fn conflict(
        &mut self,
        path: &str,
        local: Option<&Value>,
        remote: Option<&Value>,
    ) -> Option<Value> {
        let take_local = self
            .choices
            .get(self.conflicts.len())
            .copied()
            .unwrap_or(true);
        self.conflicts.push(Conflict {
            path: path.to_owned(),
            local: local.cloned(),
            remote: remote.cloned(),
        });
        if take_local {
            local.cloned()
        } else {
            remote.cloned()
        }
    }

    fn value(
        &mut self,
        path: &str,
        base: Option<&Value>,
        local: Option<&Value>,
        remote: Option<&Value>,
    ) -> Option<Value> {
        if local == remote || remote == base {
            return local.cloned();
        }
        if local == base {
            return remote.cloned();
        }
        if let (Some(Value::Object(l)), Some(Value::Object(r))) = (local, remote)
            && base.is_none_or(Value::is_object)
        {
            let mut out = Map::new();
            for key in l.keys().chain(r.keys()).collect::<BTreeSet<_>>() {
                let value = if path.ends_with("/data/deleted")
                    && l.get(key).is_some_and(Value::is_string)
                    && r.get(key).is_some_and(Value::is_string)
                {
                    // Two deletion timestamps denote the same action.
                    Some(json!(l[key].as_str().max(r[key].as_str())))
                } else {
                    self.value(
                        &keyed_path(path, key),
                        base.and_then(|v| v.get(key)),
                        l.get(key),
                        r.get(key),
                    )
                };
                if let Some(value) = value {
                    out.insert(key.clone(), value);
                }
            }
            return Some(Value::Object(out));
        }
        if let (Some(Value::Array(l)), Some(Value::Array(r))) = (local, remote)
            && base.is_none_or(Value::is_array)
        {
            let b = base
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            if let Some(value) = self.rows(path, b, l, r) {
                return Some(Value::Array(value));
            }
        }
        self.conflict(path, local, remote)
    }

    fn rows(&mut self, path: &str, b: &[Value], l: &[Value], r: &[Value]) -> Option<Vec<Value>> {
        let [base, local, remote] = row_keys(path, b, l, r)?;
        let by_id = |ids: &[String]| {
            ids.iter()
                .enumerate()
                .map(|(i, id)| (id.clone(), i))
                .collect::<HashMap<_, _>>()
        };
        let (bi, li, ri) = (by_id(&base), by_id(&local), by_id(&remote));
        let mut entries = BTreeMap::new();
        for id in local.iter().chain(&remote).collect::<BTreeSet<_>>() {
            if let Some(value) = self.value(
                &keyed_path(path, id),
                bi.get(id).map(|&i| &b[i]),
                li.get(id).map(|&i| &l[i]),
                ri.get(id).map(|&i| &r[i]),
            ) {
                entries.insert(id.clone(), value);
            }
        }
        let keep = |ids: Vec<String>| {
            ids.into_iter()
                .filter(|id| entries.contains_key(id))
                .collect::<Vec<_>>()
        };
        let (base, local, remote) = (keep(base), keep(local), keep(remote));
        let common: BTreeSet<_> = base
            .iter()
            .filter(|id| li.contains_key(*id) && ri.contains_key(*id))
            .cloned()
            .collect();
        let core = |ids: &[String]| {
            ids.iter()
                .filter(|id| common.contains(*id))
                .cloned()
                .collect::<Vec<_>>()
        };
        let (b, l, r) = (core(&base), core(&local), core(&remote));
        let order = combine_order(&b, &l, &r).unwrap_or_else(|| {
            let idx = self.conflicts.len();
            self.conflict(&format!("{path} (ordem)"), Some(&json!(l)), Some(&json!(r)));
            if self.choices.get(idx).copied().unwrap_or(true) {
                l
            } else {
                r
            }
        });
        let mut placed = common.clone();
        let mut extras: BTreeMap<Option<String>, Vec<String>> = BTreeMap::new();
        for ids in [&local, &remote] {
            let mut anchor = None;
            for id in ids {
                if common.contains(id) {
                    anchor = Some(id.clone());
                } else if placed.insert(id.clone()) {
                    extras.entry(anchor.clone()).or_default().push(id.clone());
                }
            }
        }
        let mut out = Vec::with_capacity(entries.len());
        for anchor in std::iter::once(None).chain(order.into_iter().map(Some)) {
            if let Some(id) = &anchor {
                out.push(entries.remove(id)?);
            }
            for id in extras.remove(&anchor).unwrap_or_default() {
                out.push(entries.remove(&id)?);
            }
        }
        Some(out)
    }
}

fn row_keys(path: &str, b: &[Value], l: &[Value], r: &[Value]) -> Option<[Vec<String>; 3]> {
    let ids = |rows: &[Value], field: &str| -> Option<Vec<String>> {
        let keys = rows
            .iter()
            .map(|v| {
                v.get(field)?
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            })
            .collect::<Option<Vec<_>>>()?;
        (keys.iter().collect::<HashSet<_>>().len() == keys.len()).then_some(keys)
    };
    if let (Some(b), Some(l), Some(r)) = (ids(b, "id"), ids(l, "id"), ids(r, "id")) {
        return Some([b, l, r]);
    }
    // Legacy checklists lack IDs. A unique unchanged label identifies a checkbox safely.
    // Concurrent rename/removal makes identity ambiguous, so the list is compared as one value.
    if !path.ends_with("/checklist") {
        return None;
    }
    let checklist_keys = |rows: &[Value]| {
        let values = rows
            .iter()
            .map(|v| {
                if let Some(id) = v
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                {
                    Some(format!("item: {id}"))
                } else {
                    v.get("text")?
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(|s| format!("legacy: {s}"))
                }
            })
            .collect::<Option<Vec<_>>>()?;
        (values.iter().collect::<HashSet<_>>().len() == values.len()).then_some(values)
    };
    let (b, l, r) = (checklist_keys(b)?, checklist_keys(l)?, checklist_keys(r)?);
    let local: HashSet<_> = l.iter().collect();
    let remote: HashSet<_> = r.iter().collect();
    let stable = b
        .iter()
        .filter(|id| id.starts_with("legacy: "))
        .all(|id| local.contains(id) && remote.contains(id));
    stable.then_some([b, l, r])
}

fn combine_order(base: &[String], local: &[String], remote: &[String]) -> Option<Vec<String>> {
    if local == remote || remote == base {
        return Some(local.to_vec());
    }
    if local == base {
        return Some(remote.to_vec());
    }
    // When both sites reordered, incorporate each changed relative order. In a consistent
    // total order each ID has a distinct count of predecessors; cycles create duplicate ranks.
    let rank = |ids: &[String]| {
        ids.iter()
            .enumerate()
            .map(|(i, id)| (id.clone(), i))
            .collect::<HashMap<_, _>>()
    };
    let (l, r) = (rank(local), rank(remote));
    if base.len() > 1500 {
        // Independent ranges can be merged separately even for very large boards.
        let mut end = 0;
        let mut start = 0;
        let mut merged = Vec::with_capacity(base.len());
        for (i, id) in base.iter().enumerate() {
            end = end.max(l[id]).max(r[id]);
            if end == i {
                if start == 0 && i + 1 == base.len() {
                    return None;
                }
                merged.extend(combine_order(
                    &base[start..=i],
                    &local[start..=i],
                    &remote[start..=i],
                )?);
                start = i + 1;
            }
        }
        return Some(merged);
    }
    let mut ranks = vec![0usize; base.len()];
    for i in 0..base.len() {
        for j in i + 1..base.len() {
            let reversed = l[&base[i]] > l[&base[j]] || r[&base[i]] > r[&base[j]];
            ranks[if reversed { i } else { j }] += 1;
        }
    }
    let mut sort = BTreeMap::new();
    for (id, pos) in base.iter().zip(ranks) {
        if sort.insert(pos, id.clone()).is_some() {
            return None;
        }
    }
    Some(sort.into_values().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn project(rows: Value) -> Value {
        json!({"a":{"name":"Teste","data":{"project":{"name":"Teste"},"tasks":rows}}})
    }

    #[test]
    fn combines_two_computers_independent_checks_and_records_without_a_prompt() -> Result<()> {
        let base = project(
            json!([{"id":"T","title":"Antes","checklist":[{"text":"A","done":false},{"text":"B","done":false}]}]),
        );
        let mut a = base.clone();
        a["a"]["data"]["tasks"][0]["checklist"][0]["done"] = json!(true);
        a["a"]["data"]["tasks"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"nova-a","title":"A"}));
        let mut b = base.clone();
        b["a"]["data"]["tasks"][0]["checklist"][1]["done"] = json!(true);
        b["a"]["data"]["tasks"][0]["title"] = json!("Depois");
        b["a"]["data"]["tasks"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"nova-b","title":"B"}));
        b["novo"] = json!({"name":"Outro","data":{"project":{"name":"Outro"}}});
        let (merged, conflicts) = merge_projects(&base, &a, &b, &[]);
        assert!(conflicts.is_empty());
        let tasks = merged["a"]["data"]["tasks"].as_array().unwrap();
        assert_eq!(tasks.len(), 3);
        assert_eq!(tasks[0]["title"], "Depois");
        assert!(
            tasks[0]["checklist"]
                .as_array()
                .unwrap()
                .iter()
                .all(|c| c["done"] == true)
        );
        assert_eq!(merged["novo"]["name"], "Outro");
        let wire = serde_json::to_vec(&json!({"format":FORMAT,"projects":merged}))?;
        assert_eq!(document(&wire)?, (merged.clone(), false));
        // A crash after publishing but before advancing the saved ancestor must converge on retry.
        let (retry, conflicts) = merge_projects(&base, &merged, &document(&wire)?.0, &[]);
        assert!(conflicts.is_empty() && retry == merged);
        Ok(())
    }

    #[test]
    fn deletion_competes_with_edits_but_identical_deletions_and_name_aliases_do_not_duplicate_conflicts()
     {
        let base = project(json!([{"id":"t","title":"teste"}]));
        let mut local = base.clone();
        local["a"]["data"]["tasks"] = json!([]);
        local["a"]["data"]["deleted"] = json!({"t":"2026-03-02"});
        let mut remote = base.clone();
        remote["a"]["data"]["tasks"][0]["title"] = json!("editado");
        let (_, conflicts) = merge_projects(&base, &local, &remote, &[]);
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].path, "Teste › Tarefas › t");
        assert_eq!(conflicts[0].local, None);
        let (keep, _) = merge_projects(&base, &local, &remote, &[false]);
        assert_eq!(keep["a"]["data"]["tasks"][0]["title"], "editado");
        assert!(keep["a"]["data"]["deleted"].get("t").is_none());
        let (deleted, _) = merge_projects(&base, &local, &remote, &[true]);
        assert!(deleted["a"]["data"]["tasks"].as_array().unwrap().is_empty());
        assert_eq!(deleted["a"]["data"]["deleted"]["t"], "2026-03-02");
        remote = local.clone();
        remote["a"]["data"]["deleted"]["t"] = json!("2026-03-03");
        assert!(merge_projects(&base, &local, &remote, &[]).1.is_empty());
        for (value, name) in [(&mut local, "L"), (&mut remote, "R")] {
            value["a"]["name"] = json!(name);
            value["a"]["data"]["project"]["name"] = json!(name);
        }
        let (renamed, conflicts) = merge_projects(&base, &local, &remote, &[false]);
        assert_eq!(conflicts.len(), 1);
        assert_eq!(renamed["a"]["name"], "R");
        assert_eq!(renamed["a"]["data"]["project"]["name"], "R");
    }

    #[test]
    fn null_and_absence_remain_distinct_and_stale_cloud_revisions_are_rejected() {
        let mut m = Merge {
            choices: &[false],
            conflicts: vec![],
        };
        let v = m.value("/example", Some(&json!("old")), None, Some(&Value::Null));
        assert_eq!(v, Some(Value::Null));
        assert_eq!(m.conflicts[0].local, None);
        assert_eq!(m.conflicts[0].remote, Some(Value::Null));
        assert!(check_remote_revision(None, Some("new")).is_err());
        assert!(check_remote_revision(Some("old"), None).is_err());
        assert!(check_remote_revision(Some("old"), Some("new")).is_err());
        assert!(check_remote_revision(Some("old"), Some("old")).is_ok());
    }

    #[test]
    fn independent_reorders_and_conflicting_order_only_change_list_order() {
        let ids = |str: &str| str.chars().map(|c| c.to_string()).collect::<Vec<_>>();
        assert_eq!(
            combine_order(&ids("abcd"), &ids("bacd"), &ids("abdc")),
            Some(ids("badc"))
        );
        assert_eq!(combine_order(&ids("abc"), &ids("bac"), &ids("acb")), None);
    }

    #[test]
    fn first_pairing_of_empty_pc_pulls_only_cloud_projects_and_preserves_existing_ancestor()
    -> Result<()> {
        let temp = tempfile::tempdir()?;
        let store = Store::open_profile(temp.path())?;
        let cloud = project(json!([{"id":"first","title":"Da nuvem"}]));
        let payload = serde_json::to_vec(&json!({"format": FORMAT, "projects": &cloud}))?;
        let remote = || Some(("v1".to_owned(), payload.clone()));
        let plan = prepare_against(&store, "destino".into(), remote())?;
        assert_eq!(plan.base, json!({}));
        assert!(plan.conflicts.is_empty());
        apply_against(
            &store,
            "destino",
            plan,
            &[],
            || Ok(remote()),
            |_, _| anyhow::bail!("primeiro pull não deve regravar o remoto"),
        )?;
        assert_eq!(store.sync_snapshot()?, cloud);
        let second = prepare_against(&store, "destino".into(), remote())?;
        assert_eq!(second.base, cloud);
        Ok(())
    }

    #[test]
    fn first_pairing_respects_saved_deletions_without_a_bundled_inventory() {
        let existing = project(json!([{"id":"um","title":"Editar"}]));
        let mut removed = project(json!([]));
        removed["a"]["data"]["deleted"] = json!({"um":"data"});
        let (preserve_delete, conflicts) = merge_projects(&json!({}), &removed, &existing, &[true]);
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].local, None);
        assert_eq!(preserve_delete["a"]["data"]["tasks"], json!([]));
        assert_eq!(preserve_delete["a"]["data"]["deleted"]["um"], "data");
        let (restore, _) = merge_projects(&json!({}), &removed, &existing, &[false]);
        assert_eq!(
            restore["a"]["data"]["tasks"],
            existing["a"]["data"]["tasks"]
        );
        assert!(restore["a"]["data"]["deleted"].get("um").is_none());
    }

    #[test]
    fn legacy_sync_filters_private_fields_before_comparison_and_upgrades_on_apply() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = Store::open_profile(directory.path())?;
        let clean = project(json!([{"id":"t","title":"Compartilhado"}]));
        let mut previous = clean.clone();
        previous["a"]["data"]["project"]["evidence"] =
            json!("Consulte https://example.invalid/blob?sig=sample");
        let wire =
            |format: &str| serde_json::to_vec(&json!({"format":format,"projects":&previous}));
        let old = wire(LEGACY_FORMAT)?;
        let remote = || Some(("original".into(), old.clone()));
        cloud::save_ancestor(&store, "destino", &old)?;
        assert!(
            prepare_against(
                &store,
                "destino".into(),
                Some(("atual".into(), wire(FORMAT)?))
            )
            .is_err()
        );
        let plan = prepare_against(&store, "destino".into(), remote())?;
        assert_eq!(plan.remote, clean);
        assert_eq!(plan.base, clean);
        assert!(plan.conflicts.is_empty());
        let mut published = None;
        apply_against(
            &store,
            "destino",
            plan,
            &[],
            || Ok(remote()),
            |tag, bytes| {
                assert_eq!(tag, Some("original"));
                published = Some(bytes.to_vec());
                Ok(())
            },
        )?;
        let published = published.expect("deve migrar o documento aplicado");
        let (safe, legacy) = document(&published)?;
        assert!(!legacy);
        assert_eq!(safe, clean);
        assert!(!std::str::from_utf8(&published)?.contains("?sig="));
        assert_eq!(cloud::local_ancestor(&store, "destino")?, Some(published));
        Ok(())
    }

    #[test]
    fn two_computers_keep_or_remove_a_concurrently_edited_project() -> Result<()> {
        use std::{cell::RefCell, fs};
        for keep_edit in [false, true] {
            let fixture = tempfile::tempdir()?;
            let a = Store::open_profile(&fixture.path().join("a"))?;
            let b = Store::open_profile(&fixture.path().join("b"))?;
            let source = fixture.path().join("codigo");
            fs::create_dir(&source)?;
            fs::write(source.join("README"), "conteúdo")?;
            let remote = RefCell::new(None::<(String, Vec<u8>)>);
            let prepare = |pc: &Store| prepare_against(pc, "sync".into(), remote.borrow().clone());
            let apply = |pc: &Store, plan: Plan, choices: &[bool]| {
                apply_against(
                    pc,
                    "sync",
                    plan,
                    choices,
                    || Ok(remote.borrow().clone()),
                    |_, data| {
                        *remote.borrow_mut() =
                            Some((uuid::Uuid::new_v4().to_string(), data.to_vec()));
                        Ok(())
                    },
                )
            };
            let project = a.create_project("arena", "Arena")?;
            a.create_project("outro", "Outro")?;
            apply(&a, prepare(&a)?, &[])?;
            apply(&b, prepare(&b)?, &[])?;
            b.set_project_folder("arena", Some(&source))?;
            b.edit(
                "arena",
                "Autor",
                crate::store::Change::PatchProject {
                    patch: json!({"description":"Mudou no PC B"}),
                    expected: None,
                },
            )?;
            a.delete_project("arena", "Arena", project.revision)?;
            apply(&a, prepare(&a)?, &[])?;
            {
                let raw = remote.borrow();
                let wire: Value = serde_json::from_slice(&raw.as_ref().unwrap().1)?;
                assert_eq!(wire["format"], DELETION_FORMAT);
                assert_eq!(wire["projects"].get("arena"), Some(&Value::Null));
            }
            let plan = prepare(&b)?;
            assert_eq!(plan.conflicts.len(), 1);
            let conflict = &plan.conflicts[0];
            assert_eq!(conflict.path, "Arena");
            assert_eq!(conflict.local, Some(json!("Arena")));
            assert_eq!(conflict.remote, None);
            apply(&b, plan, &[keep_edit])?;
            apply(&a, prepare(&a)?, &[])?;
            assert_eq!(a.sync_snapshot()?, b.sync_snapshot()?);
            assert!(a.project("outro").is_ok());
            assert_eq!(a.project("arena").is_ok(), keep_edit);
            if keep_edit {
                assert_eq!(
                    a.project("arena")?.data["project"]["description"],
                    "Mudou no PC B"
                );
            }
            assert_eq!(fs::read_to_string(source.join("README"))?, "conteúdo");
        }
        Ok(())
    }

    #[test]
    fn only_explicit_versioned_tombstones_are_deletions() -> Result<()> {
        let project = project(json!([]));
        for old in [LEGACY_FORMAT, FORMAT] {
            assert!(
                document(&serde_json::to_vec(
                    &json!({"format":old,"projects":{"a":null}})
                )?)
                .is_err()
            );
        }
        let (live, conflicts) = merge_projects(&project, &project, &json!({}), &[]);
        assert_eq!(live, project);
        assert!(conflicts.is_empty());
        let (deleted, conflicts) = merge_projects(&project, &project, &json!({"a":null}), &[]);
        assert_eq!(deleted, json!({"a":null}));
        assert!(conflicts.is_empty());
        let mut left = project.clone();
        let mut right = project.clone();
        left["a"]["data"]["project"]["status"] = json!("Em andamento");
        right["a"]["data"]["project"]["description"] = json!("Restaurado");
        let (revived, conflicts) = merge_projects(&deleted, &left, &right, &[]);
        assert!(conflicts.is_empty());
        assert_eq!(revived["a"]["data"]["project"]["status"], "Em andamento");
        assert_eq!(revived["a"]["data"]["project"]["description"], "Restaurado");
        Ok(())
    }

    #[test]
    fn two_profile_sync_checks_remote_and_local_cas_resolves_then_converges() -> Result<()> {
        use crate::store::{Change, Project};
        use std::cell::{Cell, RefCell};
        let fixture = tempfile::tempdir()?;
        let a = Store::open_profile(&fixture.path().join("pc-a"))?;
        let b = Store::open_profile(&fixture.path().join("pc-b"))?;
        for pc in [&a, &b] {
            let value = project(json!([{"id":"t","title":"Base"}]));
            pc.insert_fixture(Project {
                id: "a".into(),
                name: "Teste".into(),
                revision: 1,
                data: value["a"]["data"].clone(),
            })?;
        }
        let dest = "cloud-test";
        let doc = RefCell::new(None::<(String, Vec<u8>)>);
        let sequence = Cell::new(0u32);
        let prepare = |pc: &Store| prepare_against(pc, dest.into(), doc.borrow().clone());
        let write = |tag: Option<&str>, data: &[u8]| {
            let mut doc = doc.borrow_mut();
            check_remote_revision(tag, doc.as_ref().map(|(tag, _)| tag.as_str()))?;
            sequence.set(sequence.get() + 1);
            *doc = Some((sequence.get().to_string(), data.to_vec()));
            Ok(())
        };
        let apply = |pc: &Store, plan, choices: &[bool]| {
            apply_against(pc, dest, plan, choices, || Ok(doc.borrow().clone()), write)
        };
        let edit = |pc: &Store, name: &str, title: &str| -> Result<()> {
            pc.edit(
                "a",
                "teste",
                Change::Upsert {
                    collection: "tasks".into(),
                    id: name.into(),
                    patch: json!({"title":title}),
                    expected: None,
                },
            )?;
            Ok(())
        };
        apply(&a, prepare(&a)?, &[])?;
        apply(&b, prepare(&b)?, &[])?;
        edit(&a, "t", "A")?;
        edit(&b, "t", "B")?;
        edit(&b, "b", "Independente")?;
        apply(&a, prepare(&a)?, &[])?;
        let old = prepare(&b)?;
        assert_eq!(old.conflicts.len(), 1);
        edit(&a, "t", "A2")?;
        apply(&a, prepare(&a)?, &[])?;
        assert!(apply(&b, old, &[false]).is_err());
        assert_eq!(b.sync_snapshot()?["a"]["data"]["tasks"][0]["title"], "B");
        let before = sequence.get();
        let old = prepare(&b)?;
        edit(&b, "b", "Independente + edição")?;
        assert!(apply(&b, old, &[true]).is_err());
        assert_eq!(sequence.get(), before);
        let latest = prepare(&b)?;
        assert_eq!(latest.conflicts[0].local, Some(json!("B")));
        assert_eq!(latest.conflicts[0].remote, Some(json!("A2")));
        let prev_ancestor = cloud::local_ancestor(&b, dest)?;
        let rejected = apply_against(
            &b,
            dest,
            latest,
            &[false],
            || Ok(doc.borrow().clone()),
            |_, _| anyhow::bail!("escrita condicional recusada"),
        );
        assert!(rejected.is_err());
        assert_eq!(cloud::local_ancestor(&b, dest)?, prev_ancestor);
        let again = prepare(&b)?;
        assert!(again.conflicts.is_empty());
        apply(&b, again, &[])?;
        apply(&a, prepare(&a)?, &[])?;
        assert_eq!(a.sync_snapshot()?, b.sync_snapshot()?);
        assert_eq!(a.sync_snapshot()?["a"]["data"]["tasks"][0]["title"], "A2");
        assert_eq!(
            a.sync_snapshot()?["a"]["data"]["tasks"][1]["title"],
            "Independente + edição"
        );
        *doc.borrow_mut() = None;
        assert!(prepare(&a).is_err());
        Ok(())
    }
}
