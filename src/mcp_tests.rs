use super::*;
use crate::store::Grant;
use anyhow::{Context, Result, ensure};
use std::io::Write;
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::process::{Command, Stdio};
use std::time::Duration;

fn rpc(
    server: &McpServer,
    token: Option<&str>,
    method: &str,
    params: Value,
) -> Result<(u16, Value)> {
    let mut curl = Command::new("curl.exe");
    curl.args([
        "--silent",
        "--show-error",
        "--noproxy",
        "*",
        "--max-time",
        "8",
        "-H",
        "Content-Type: application/json",
        "-H",
        "Accept: application/json, text/event-stream",
        "-H",
        if method == "server/discover" {
            "MCP-Protocol-Version: 2026-07-28"
        } else {
            "MCP-Protocol-Version: 2025-11-25"
        },
        "--data-binary",
        "@-",
        "--write-out",
        "\n%{http_code}",
    ]);
    if method == "server/discover" {
        curl.args(["-H", "Mcp-Method: server/discover"]);
    }
    if let Some(token) = token {
        curl.args(["-H", &format!("Authorization: Bearer {token}")]);
    }
    if let Some(path) = server.certificate_path() {
        curl.arg("--cacert").arg(path);
    }
    let mut child = curl
        .arg(server.endpoint())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Iniciar cliente MCP de teste")?;
    child
        .stdin
        .take()
        .context("Entrada do cliente indisponível")?
        .write_all(&serde_json::to_vec(
            &json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}),
        )?)?;
    let output = child.wait_with_output()?;
    ensure!(
        output.status.success(),
        "Falha do cliente MCP: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let body = String::from_utf8(output.stdout)?;
    let (body, status) = body.rsplit_once('\n').context("Status HTTP ausente")?;
    let status: u16 = status.parse()?;
    let value = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(body).unwrap_or_else(|_| json!(body))
    };
    Ok((status, value))
}

fn call(server: &McpServer, key: &str, name: &str, arguments: Value) -> Result<Value> {
    let (http, response) = rpc(
        server,
        Some(key),
        "tools/call",
        json!({"name":name,"arguments":arguments}),
    )?;
    ensure!(http == 200, "Status inesperado {http}: {response}");
    Ok(response["result"].clone())
}

fn payload(response: &Value) -> Result<Value> {
    ensure!(
        response["isError"] != true,
        "Ferramenta recusou: {response}"
    );
    Ok(serde_json::from_str(
        response["content"][0]["text"]
            .as_str()
            .context("Resultado ausente")?,
    )?)
}

fn fixture() -> Result<(tempfile::TempDir, Store, String, String)> {
    let directory = tempfile::tempdir()?;
    let store = Store::open(directory.path().join("test.sqlite3"))?;
    store.create_project("primeiro", "Projeto um")?;
    store.create_project("segundo", "Projeto dois")?;
    store.edit(
        "primeiro",
        "desktop",
        Change::Upsert {
            collection: "tasks".into(),
            id: "ticket-1".into(),
            patch: json!({"title":"Revisar", "state":"active", "checklist":[{"text":"Conferir", "done":false}]}),
            expected: None,
        },
    )?;

    let connection = |id: &str, instructions: &str, actions: &[&str]| Connection {
        id: id.into(),
        label: id.into(),
        instructions: instructions.into(),
        guide_format: if id == "executor" {
            GuideFormat::Yaml
        } else {
            GuideFormat::Markdown
        },
        collaboration: id == "executor",
        create_permissions: None,
        hub_permissions: Vec::new(),
        enabled: true,
        grants: vec![Grant {
            project_id: "primeiro".into(),
            actions: actions.iter().map(|action| (*action).into()).collect(),
        }],
    };
    store.save_connection(&connection(
        "revisor",
        "Revise as evidências.",
        &["project.read", "guide.read", "tasks.read"],
    ))?;
    store.save_connection(&connection(
        "executor",
        "Marque o checklist após verificar.",
        &["project.read", "tasks.read", "checklist.update"],
    ))?;
    let read = store.issue_token("revisor")?;
    let write = store.issue_token("executor")?;
    Ok((directory, store, read, write))
}

#[test]
fn project_guide_and_long_metadata_use_independent_field_revisions() -> Result<()> {
    let (_directory, store, reader, editor) = fixture()?;
    let project_id = "primeiro";
    let original_profile = store.authorize(&editor)?.context("Agente de teste")?;
    let mut grant = original_profile.clone();
    grant.grants[0].actions = [
        "project.read",
        "project.update",
        "guide.read",
        "guide.update",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    store.save_connection(&grant)?;
    let server = McpServer::start(store.clone(), "127.0.0.1:0".parse()?)?;
    let invoke = |tool, args| call(&server, &editor, tool, args);
    let read_guide = || payload(&invoke("get_project_context", json!({"section":"guide"}))?);
    let empty = read_guide()?;
    let set = |revision: &Value, text: &str| json!({"expected_revision":revision,"text":text});
    let initial = set(&empty["guide_revision"], "Versão inicial");
    assert_eq!(
        call(&server, &reader, "update_project_guide", initial.clone())?["isError"],
        true
    );
    payload(&invoke("update_project_guide", initial.clone())?)?;
    assert_eq!(invoke("update_project_guide", initial)?["isError"], true);
    // An imported field may exceed the HTTP transport limit. Editing it sends only its digest.
    let imported = "orientação de projeto\n".repeat(4100);
    store.edit(
        project_id,
        "desktop",
        Change::PatchProject {
            patch: json!({"guide":imported,"description":imported}),
            expected: None,
        },
    )?;
    let long = read_guide()?;
    assert_eq!(long["guide"]["next_offset"], 1800);
    let later = payload(&invoke(
        "get_project_context",
        json!({"section":"guide","offset":1800}),
    )?)?;
    assert_eq!(later["guide_revision"], long["guide_revision"]);
    let description = payload(&invoke(
        "get_project_context",
        json!({"field":"description"}),
    )?)?;
    assert_eq!(description["value"]["next_offset"], 1800);
    let new_description = "texto final ".repeat(1100);
    let edit = json!({"patch":{"description":new_description},
        "field_revisions":{"description":description["field_revision"]}});
    payload(&invoke("update_project", edit.clone())?)?;
    assert_eq!(invoke("update_project", edit)?["isError"], true);
    // Editing a different field keeps the reviewed guide revision valid.
    payload(&invoke(
        "update_project_guide",
        set(&long["guide_revision"], "Acompanhe os testes."),
    )?)?;
    let name = payload(&invoke("get_project_context", json!({"field":"name"}))?)?;
    payload(&invoke(
        "update_project",
        json!({"patch":{"name":"Nome completo"},
        "field_revisions":{"name":name["field_revision"]}}),
    )?)?;
    let project = store.project(project_id)?;
    assert_eq!(project.name, "Nome completo");
    assert_eq!(project.data["project"]["description"], new_description);
    assert_eq!(project.data["project"]["guide"], "Acompanhe os testes.");
    assert_eq!(
        store.authorize(&editor)?.unwrap().instructions,
        original_profile.instructions
    );
    grant.grants[0].actions = vec!["guide.update".into()];
    store.save_connection(&grant)?;
    let write_only = read_guide()?;
    assert!(write_only.get("guide").is_none() && write_only["guide_revision"].is_string());
    Ok(())
}

#[test]
fn settings_tools_isolate_hub_and_project_and_reject_stale_writes() -> Result<()> {
    let (directory, store, reader, owner) = fixture()?;
    let mut scoped = store.authorize(&reader)?.context("Conexão de teste")?;
    scoped.grants[0].actions = vec!["project.settings.write".into()];
    store.save_connection(&scoped)?;
    let mut global = store.authorize(&owner)?.context("Conexão de teste")?;
    global.grants.clear();
    global.hub_permissions = vec!["hub.settings.write".into()];
    store.save_connection(&global)?;
    let server = McpServer::start(store.clone(), "127.0.0.1:0".parse()?)?;
    let endpoint = |token: &str, name: &str, args| call(&server, token, name, args);
    let (_, list) = rpc(&server, Some(&reader), "tools/list", json!({}))?;
    let list = list["result"]["tools"].as_array().context("ferramentas")?;
    assert!(list.iter().any(|t| t["name"] == "update_project_settings"));
    assert!(!list.iter().any(|t| t["name"] == "update_hub_settings"));
    assert_eq!(
        endpoint(&reader, "get_hub_settings", json!({}))?["isError"],
        true
    );
    assert_eq!(
        endpoint(
            &owner,
            "get_project_settings",
            json!({"project_id":"primeiro"})
        )?["isError"],
        true
    );
    assert_eq!(
        endpoint(
            &reader,
            "get_project_settings",
            json!({"project_id":"segundo"})
        )?["isError"],
        true
    );
    let summary = payload(&endpoint(&owner, "get_project_context", json!({}))?)?;
    assert_eq!(summary["scope"], "hub");
    assert_eq!(summary["can_create_projects"], false);
    let before = payload(&endpoint(&owner, "get_hub_settings", json!({}))?)?;
    let folder = directory.path().join("raiz-do-teste");
    std::fs::create_dir(&folder)?;
    let args = json!({"patch":{"expected_revision":before["revision"],"projects_root":folder}});
    payload(&endpoint(&owner, "update_hub_settings", args.clone())?)?;
    assert_eq!(store.settings()?.projects_root, folder);
    assert_eq!(
        endpoint(&owner, "update_hub_settings", args)?["isError"],
        true
    );
    let own = payload(&endpoint(&reader, "get_project_settings", json!({}))?)?;
    let args = json!({"patch":{"expected_revision":own["revision"], "source_folder":folder}});
    payload(&endpoint(&reader, "update_project_settings", args.clone())?)?;
    assert_eq!(
        store.project_folder("primeiro")?.as_deref(),
        Some(folder.as_path())
    );
    assert_eq!(
        endpoint(&reader, "update_project_settings", args)?["isError"],
        true
    );
    Ok(())
}

#[test]
fn indicator_counts_authenticated_open_http_sockets_and_forgets_revoked_credentials() -> Result<()>
{
    use reqwest::blocking::Client;
    use std::time::Instant;

    let (_directory, store, reader, editor) = fixture()?;
    let server = McpServer::start(store.clone(), "127.0.0.1:0".parse()?)?;
    let activity = server.activity();
    let client = || {
        Client::builder()
            .no_proxy()
            .http1_only()
            .timeout(Duration::from_secs(8))
            .build()
    };
    let post = |client: &Client, token: &str| -> Result<u16> {
        let response = client
            .post(server.endpoint())
            .bearer_auth(token)
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", "2025-11-25")
            .json(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}))
            .send()?;
        let status = response.status().as_u16();
        let body = response.bytes()?; // drain for HTTP/1.1 keep-alive
        if status == 200 {
            ensure!(serde_json::from_slice::<Value>(&body)?["result"]["tools"].is_array());
        }
        Ok(status)
    };
    let wait_for = |expected| {
        let deadline = Instant::now() + Duration::from_secs(4);
        while activity.count() != expected && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(activity.count(), expected);
    };
    let a = client()?;
    let b = client()?;
    let unauthenticated = TcpStream::connect(server.address())?;
    wait_for(0);
    assert_eq!(post(&a, "credencial-invalida")?, 401);
    wait_for(0);
    assert_eq!(post(&a, &reader)?, 200);
    assert_eq!(post(&a, &reader)?, 200);
    wait_for(1);
    // Two physical connections using the same credential still count independently.
    assert_eq!(post(&b, &reader)?, 200);
    wait_for(2);
    // A pool may also multiplex more than one authorized profile on a socket.
    assert_eq!(post(&b, &editor)?, 200);
    wait_for(2);
    let new_reader = store.issue_token("revisor")?;
    server.forget_connection("revisor");
    wait_for(1);
    assert_eq!(post(&a, &reader)?, 401);
    wait_for(1);
    assert_eq!(post(&a, &new_reader)?, 200);
    wait_for(2);
    drop(unauthenticated);
    drop(b);
    wait_for(1);
    drop(a);
    wait_for(0);
    Ok(())
}

#[test]
fn git_commit_refuses_an_unprepared_folder_and_preserves_the_index() -> Result<()> {
    let (temp, store, _, token) = fixture()?;
    let parent = temp.path().join("parent");
    let project = parent.join("project");
    std::fs::create_dir_all(&project)?;
    let git = |dir: &std::path::Path, args: &[&str]| -> Result<String> {
        let output = Command::new("git").current_dir(dir).args(args).output()?;
        ensure!(
            output.status.success(),
            "Git de teste não concluiu {args:?}"
        );
        Ok(String::from_utf8(output.stdout)?.trim_end().to_owned())
    };
    git(&parent, &["init", "--initial-branch=main"])?;
    std::fs::write(project.join("alteracao.txt"), "ainda local")?;
    store.set_project_folder("primeiro", Some(&project))?;
    let mut access = store.authorize(&token)?.context("Conexão de teste")?;
    access.grants[0].actions = vec!["git.read".into(), "git.commit".into()];
    store.save_connection(&access)?;
    crate::git_trust::authorize(&store, "primeiro", &project)?;
    let server = McpServer::start(store, "127.0.0.1:0".parse()?)?;
    let commit = |revision: &str| {
        call(
            &server,
            &token,
            "git_commit",
            json!({"project_id":"primeiro","expected_revision":revision,"paths":["alteracao.txt"],"message":"Primeiro commit"}),
        )
    };
    let review = || {
        call(
            &server,
            &token,
            "git_review",
            json!({"project_id":"primeiro"}),
        )
    };
    assert_eq!(review()?["isError"], true);
    let denied = commit(&"0".repeat(64))?;
    assert_eq!(denied["isError"], true);
    assert!(
        denied["content"][0]["text"]
            .as_str()
            .is_some_and(|s| s.contains("aba Git"))
    );
    assert!(!project.join(".git").exists());
    assert!(git(&parent, &["ls-files", "--cached"])?.is_empty());

    git(&project, &["init", "--initial-branch=main"])?;
    git(
        &project,
        &["config", "--local", "user.useConfigOnly", "true"],
    )?;
    git(&project, &["config", "--local", "user.name", ""])?;
    git(&project, &["config", "--local", "user.email", ""])?;
    let current = payload(&review()?)?;
    assert!(current["commit_blocked"].is_string());
    let denied = commit(
        current["revision"]
            .as_str()
            .context("Revisão do repositório")?,
    )?;
    assert_eq!(denied["isError"], true);
    assert!(
        denied["content"][0]["text"]
            .as_str()
            .is_some_and(|s| s.contains("identidade"))
    );
    assert!(git(&project, &["ls-files", "--cached"])?.is_empty());
    assert!(git(&project, &["show-ref", "--heads"]).is_err());
    assert_eq!(
        std::fs::read_to_string(project.join("alteracao.txt"))?,
        "ainda local"
    );
    Ok(())
}

#[test]
fn git_tools_review_and_commit_only_the_selected_files_of_a_trusted_project() -> Result<()> {
    let (directory, store, reader, editor) = fixture()?;
    let folder = directory.path().join("codigo");
    std::fs::create_dir(&folder)?;
    let local_git = |args: &[&str]| -> Result<String> {
        let output = Command::new("git")
            .current_dir(&folder)
            .args(args)
            .output()?;
        ensure!(
            output.status.success(),
            "Git de teste não concluiu {args:?}"
        );
        Ok(String::from_utf8(output.stdout)?.trim_end().to_owned())
    };
    local_git(&["init", "--initial-branch=main"])?;
    local_git(&["config", "user.name", "Hub Test"])?;
    local_git(&["config", "user.email", "hub@example.invalid"])?;
    std::fs::write(folder.join("selecionado.txt"), "alteração revisada\n")?;
    std::fs::write(folder.join("outro.txt"), "pendente\n")?;
    store.set_project_folder("primeiro", Some(&folder))?;

    let mut grants = store.authorize(&editor)?.context("Conexão de teste")?;
    grants.grants[0].actions = vec!["git.read".into(), "git.commit".into()];
    grants.grants.push(Grant {
        project_id: "segundo".into(),
        actions: vec!["git.push".into()],
    });
    store.save_connection(&grants)?;
    let server = McpServer::start(store.clone(), "127.0.0.1:0".parse()?)?;
    let first = json!({"project_id":"primeiro"});
    let catalog = |token: &str| -> Result<Vec<String>> {
        let (_, response) = rpc(&server, Some(token), "tools/list", json!({}))?;
        Ok(response["result"]["tools"]
            .as_array()
            .context("Catálogo MCP")?
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .filter(|name| name.starts_with("git_"))
            .map(str::to_owned)
            .collect())
    };
    assert!(catalog(&reader)?.is_empty());
    assert_eq!(catalog(&editor)?, ["git_review", "git_commit", "git_push"]);
    assert_eq!(
        call(&server, &reader, "git_review", first.clone())?["isError"],
        true
    );
    // A saved project folder needs local approval before the MCP can inspect it.
    assert_eq!(
        call(&server, &editor, "git_review", first.clone())?["isError"],
        true
    );
    crate::git_trust::authorize(&store, "primeiro", &folder)?;
    let review = payload(&call(&server, &editor, "git_review", first.clone())?)?;
    assert_eq!(review["branch"], "main");
    assert!(
        review["files"]
            .as_array()
            .is_some_and(|files| files.len() == 2)
    );
    let revision = review["revision"].as_str().context("Revisão Git")?;
    let diff = payload(&call(
        &server,
        &editor,
        "git_review",
        json!({"project_id":"primeiro","path":"selecionado.txt"}),
    )?)?;
    assert!(diff.to_string().contains("alteração revisada"));
    let commit = json!({"project_id":"primeiro", "expected_revision":revision,
        "paths":["selecionado.txt"], "message":"Selecionado pelo teste MCP"});
    let mut other = commit.clone();
    other["project_id"] = json!("segundo");
    assert_eq!(
        call(&server, &editor, "git_commit", other)?["isError"],
        true
    );
    let created = payload(&call(&server, &editor, "git_commit", commit.clone())?)?;
    assert_eq!(created["head"], local_git(&["rev-parse", "HEAD"])?);
    assert_eq!(
        local_git(&["ls-tree", "-r", "--name-only", "HEAD"])?,
        "selecionado.txt"
    );
    assert_eq!(
        call(&server, &editor, "git_commit", commit)?["isError"],
        true
    );

    let push = json!({"project_id":"primeiro","expected_revision":revision,
        "expected_repository":"example/dummy","expected_branch":"main","expected_private":false});
    assert_eq!(
        call(&server, &editor, "git_push", push.clone())?["isError"],
        true
    );
    grants.grants[0].actions = vec!["git.push".into()];
    store.save_connection(&grants)?;
    assert_eq!(catalog(&editor)?, ["git_review", "git_push"]);
    let tip = payload(&call(&server, &editor, "git_review", first)?)?;
    assert_eq!(tip["head"], created["head"]);
    assert!(tip.get("files").is_none() && tip["target"].is_null());
    assert_eq!(
        call(
            &server,
            &editor,
            "git_review",
            json!({"project_id":"primeiro","path":"outro.txt"})
        )?["isError"],
        true
    );
    let mut no_target = push;
    no_target["expected_revision"] = tip["revision"].clone();
    assert_eq!(
        call(&server, &editor, "git_push", no_target)?["isError"],
        true
    );
    Ok(())
}

#[test]
fn unbound_creator_can_start_and_work_on_its_own_project_in_the_same_session() -> Result<()> {
    let (_directory, store, reader, _) = fixture()?;
    let server = McpServer::start(store.clone(), "127.0.0.1:0".parse()?)?;
    let mut creator = Connection {
        id: "livre".into(),
        label: "Planejamento".into(),
        instructions: String::new(),
        guide_format: GuideFormat::Json,
        collaboration: false,
        grants: vec![],
        enabled: true,
        create_permissions: Some(vec!["project.read".into(), "tasks.create".into()]),
        hub_permissions: Vec::new(),
    };
    store.save_connection_checked(&creator, None)?;
    let key = store.issue_token(&creator.id)?;
    let list = || payload(&call(&server, &key, "list_projects", json!({}))?);
    let args = json!({"name":"Planejamento", "request_id":"primeira-ficha"});
    assert_eq!(list()?["projects"], json!([]));
    let hub = payload(&call(&server, &key, "get_project_context", json!({}))?)?;
    assert_eq!(hub["scope"], "hub");
    assert_eq!(hub["can_create_projects"], true);
    let (_, catalog) = rpc(&server, Some(&key), "tools/list", json!({}))?;
    let catalog = catalog["result"]["tools"].as_array().context("catálogo")?;
    assert!(catalog.iter().any(|tool| tool["name"] == "create_project"));
    assert!(catalog.iter().any(|tool| tool["name"] == "create_record"));
    assert!(!catalog.iter().any(|tool| tool["name"] == "delete_record"));
    for format in GuideFormat::ALL {
        let (_, res) = rpc(
            &server,
            Some(&key),
            "resources/read",
            json!({"uri":format.uri()}),
        )?;
        assert!(
            res["result"]["contents"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .contains("create_project")
        );
    }
    assert_eq!(
        call(&server, &reader, "create_project", args.clone())?["isError"],
        true
    );
    let before = store.projects()?.len();
    let first = payload(&call(&server, &key, "create_project", args.clone())?)?;
    let id = first["project_id"].as_str().context("id criado")?;
    assert!(uuid::Uuid::parse_str(id).is_ok());
    assert_eq!(
        payload(&call(&server, &key, "create_project", args.clone())?)?,
        first
    );
    assert_eq!(
        call(
            &server,
            &key,
            "create_project",
            json!({"name":"Outro","request_id":"primeira-ficha"})
        )?["isError"],
        true
    );
    assert_eq!(store.projects()?.len(), before + 1);
    assert_eq!(list()?["projects"][0]["id"], id);
    assert_eq!(list()?["projects"].as_array().unwrap().len(), 1);
    assert_eq!(store.history(id, None, 4)?[0].actor, "MCP · Planejamento");
    let task = json!({"project_id":id, "collection":"tasks", "id":"primeira", "patch":{"title":"Planejar","state":"active"}});
    assert_eq!(
        payload(&call(&server, &key, "create_record", task.clone())?)?["ok"],
        true
    );
    let mut other = task.clone();
    other["project_id"] = json!("primeiro");
    assert_eq!(
        call(&server, &key, "create_record", other)?["isError"],
        true
    );
    let mut notes = task;
    notes["collection"] = json!("notes");
    assert_eq!(
        call(&server, &key, "create_record", notes)?["isError"],
        true
    );
    assert_eq!(
        call(
            &server,
            &reader,
            "get_project_context",
            json!({"project_id":id})
        )?["isError"],
        true
    );
    // This editor opened before the MCP creation. Saving a label change must retain the new grant.
    let initial = creator.clone();
    creator.label = "Conta livre".into();
    store.save_connection_checked(&creator, Some(&initial))?;
    let effective = store.authorize(&key)?.context("credencial")?;
    assert!(effective.allows(id, "tasks.create"));
    // Downgrade the grant and turn off creation without rotating the token.
    let mut restricted = effective.clone();
    restricted.grants[0].actions = vec!["project.read".into()];
    restricted.create_permissions = None;
    store.save_connection_checked(&restricted, Some(&effective))?;
    assert_eq!(
        call(&server, &key, "create_project", args)?["isError"],
        true
    );
    let (_, new_catalog) = rpc(&server, Some(&key), "tools/list", json!({}))?;
    assert!(
        !new_catalog["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == "create_project" || tool["name"] == "create_record")
    );
    assert_eq!(store.projects()?.len(), before + 1);
    Ok(())
}

#[tokio::test]
async fn receiving_a_post_uses_the_current_grants_and_key() -> Result<()> {
    use axum::body::{Body, Bytes};
    use axum::http::{Request, StatusCode, header};
    use futures_util::stream;

    let (_directory, store, read, _write) = fixture()?;
    for revoke in [false, true] {
        let mut connection = store
            .authorize(&read)?
            .context("Credencial de teste ausente")?;
        let writer = store.clone();
        let body = Body::from_stream(stream::once(async move {
            if revoke {
                connection.enabled = false;
            } else {
                connection.grants.clear();
            }
            writer.save_connection(&connection)?;
            Ok::<_, anyhow::Error>(Bytes::from_static(b"{}"))
        }));
        let request = Request::post("/mcp")
            .header(header::AUTHORIZATION, format!("Bearer {read}"))
            .body(body)?;
        let result = transport::authorized_request(&store, request).await;
        if revoke {
            assert!(matches!(result, Err(StatusCode::UNAUTHORIZED)));
        } else {
            let request = result.expect("chave ainda ativa");
            assert!(
                request
                    .extensions()
                    .get::<Authenticated>()
                    .unwrap()
                    .connection
                    .grants
                    .is_empty()
            );
        }
    }
    Ok(())
}

#[test]
fn two_clients_have_distinct_instructions_and_project_permissions() -> Result<()> {
    let (_directory, store, read, write) = fixture()?;
    let server = McpServer::start(store.clone(), "127.0.0.1:0".parse()?)?;
    let address = server.address();
    assert_eq!(rpc(&server, None, "tools/list", json!({}))?.0, 401);

    let (http, info) = rpc(
        &server,
        Some(&read),
        "initialize",
        json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"hub-test","version":"1"}}),
    )?;
    assert_eq!(http, 200, "{info}");
    assert!(
        info["result"]["instructions"]
            .as_str()
            .unwrap_or_default()
            .contains("get_project_context")
    );
    let (_, catalog) = rpc(&server, Some(&read), "tools/list", json!({}))?;
    assert!(
        catalog["result"]["tools"]
            .as_array()
            .context("Catálogo ausente")?
            .iter()
            .all(|tool| tool["name"] != "update_checklist")
    );

    let first = payload(&call(&server, &read, "get_project_context", json!({}))?)?;
    let second = payload(&call(&server, &write, "get_project_context", json!({}))?)?;
    assert_eq!(first["profile"], "revisor");
    assert_eq!(second["profile"], "executor");
    assert!(first.get("workflow").is_none() && second.get("workflow").is_none());
    assert!(first.get("instructions").is_none() && second.get("instructions").is_none());
    let custom = payload(&call(
        &server,
        &read,
        "get_project_context",
        json!({"section":"instructions"}),
    )?)?;
    assert_eq!(custom["instructions"]["text"], "Revise as evidências.");
    assert!(first["revision"] != second["revision"]);
    let unchanged = payload(&call(
        &server,
        &read,
        "get_project_context",
        json!({"known_revision": first["revision"]}),
    )?)?;
    assert_eq!(unchanged["unchanged"], true);
    assert!(unchanged.to_string().len() < 90);
    assert_eq!(
        call(
            &server,
            &read,
            "get_project_context",
            json!({"project_id":"segundo"})
        )?["isError"],
        true
    );

    let check = json!({"id":"ticket-1","index":0,"done":true,"expected_text":"Conferir"});
    assert_eq!(
        call(&server, &read, "update_checklist", check.clone())?["isError"],
        true
    );
    let mut desktop = None;
    std::thread::scope(|scope| -> Result<()> {
        let job = scope.spawn(|| {
            store.edit(
                "primeiro",
                "desktop",
                Change::Upsert {
                    collection: "tasks".into(),
                    id: "ticket-1".into(),
                    patch: json!({"title":"Revisar após teste"}),
                    expected: Some(json!({"title":"Revisar"})),
                },
            )
        });
        let ack = payload(&call(&server, &write, "update_checklist", check)?)?;
        assert_eq!(ack["ok"], true);
        desktop = Some(job.join().expect("edição desktop")?);
        Ok(())
    })?;
    assert!(desktop.is_some());
    let record = store.project("primeiro")?;
    assert_eq!(record.data["tasks"][0]["title"], "Revisar após teste");
    assert_eq!(record.data["tasks"][0]["checklist"][0]["done"], true);

    let mut revoked = store
        .connections()?
        .into_iter()
        .find(|entry| entry.id == "executor")
        .unwrap();
    revoked.enabled = false;
    store.save_connection(&revoked)?;
    assert_eq!(rpc(&server, Some(&write), "tools/list", json!({}))?.0, 401);
    drop(server);
    assert!(TcpStream::connect_timeout(&address, Duration::from_millis(300)).is_err());
    Ok(())
}

#[test]
fn native_initialize_and_resources_deliver_only_the_authenticated_guide() -> Result<()> {
    let (_directory, store, reader, editor) = fixture()?;
    let server = McpServer::start(store.clone(), "127.0.0.1:0".parse()?)?;
    let initialize = |token: &str, format: Option<&str>| -> Result<String> {
        let capabilities = format.map_or(
            json!({}),
            |format| json!({"experimental":{(FORMAT_EXTENSION):{"format":format}}}),
        );
        let (http, body) = rpc(
            &server,
            Some(token),
            "initialize",
            json!({
                "protocolVersion":"2025-11-25","capabilities":capabilities,"clientInfo":{"name":"agent","version":"1"}
            }),
        )?;
        ensure!(
            http == 200 && body["result"]["capabilities"]["resources"].is_object(),
            "{body}"
        );
        Ok(body["result"]["instructions"]
            .as_str()
            .context("Guia inicial ausente")?
            .to_owned())
    };
    let md = initialize(&reader, None)?;
    assert!(md.starts_with("# Hub · revisor"));
    assert!(
        md.contains("Revise as evidências.")
            && !md.contains("update_checklist")
            && !md.contains("Roteiro")
    );
    let yaml = initialize(&editor, None)?;
    let (http, discovery) = rpc(
        &server,
        Some(&editor),
        "server/discover",
        json!({"_meta":{
            "io.modelcontextprotocol/protocolVersion":"2026-07-28",
            "io.modelcontextprotocol/clientInfo":{"name":"hub-test","version":"1"},
            "io.modelcontextprotocol/clientCapabilities":{}
        }}),
    )?;
    assert_eq!(http, 200, "{discovery}");
    assert_eq!(discovery["result"]["instructions"], yaml, "{discovery}");
    assert!(
        yaml.starts_with("perfil: \"executor\"")
            && yaml.contains("roteiro:")
            && yaml.contains("update_checklist")
    );
    assert_eq!(initialize(&editor, Some("desconhecido"))?, yaml);
    let json_guide: Value = serde_json::from_str(&initialize(&editor, Some("application/json"))?)?;
    assert_eq!(
        json_guide["instrucao"],
        "Marque o checklist após verificar."
    );
    let (_, catalog) = rpc(&server, Some(&editor), "tools/list", json!({}))?;
    let tools: JsonObject = catalog["result"]["tools"]
        .as_array()
        .context("tools/list")?
        .iter()
        .map(|tool| {
            (
                tool["name"].as_str().unwrap().to_owned(),
                tool["description"].clone(),
            )
        })
        .collect();
    assert_eq!(json_guide["ferramentas"], json!(tools));
    for (token, pref) in [
        (&reader, GuideFormat::Markdown),
        (&editor, GuideFormat::Yaml),
    ] {
        let (_, list) = rpc(&server, Some(token), "resources/list", json!({}))?;
        let resources = list["result"]["resources"]
            .as_array()
            .context("resources/list")?;
        assert_eq!(resources.len(), 3);
        assert_eq!(resources[0]["name"], pref.filename());
        for format in GuideFormat::ALL {
            assert!(
                resources
                    .iter()
                    .any(|item| item["name"] == format.filename()
                        && item["mimeType"] == format.mime())
            );
            let (_, result) = rpc(
                &server,
                Some(token),
                "resources/read",
                json!({"uri":format.uri()}),
            )?;
            let content = &result["result"]["contents"][0];
            assert_eq!(content["mimeType"], format.mime());
            assert_eq!(content["text"], initialize(token, Some(format.code()))?);
        }
    }
    assert_eq!(
        rpc(
            &server,
            None,
            "resources/read",
            json!({"uri":GuideFormat::Json.uri()})
        )?
        .0,
        401
    );
    let (_, bad) = rpc(
        &server,
        Some(&reader),
        "resources/read",
        json!({"uri":"hub://instructions/other.json"}),
    )?;
    assert_eq!(bad["error"]["code"], -32002);
    let mut limited = store.authorize(&reader)?.unwrap();
    limited.grants.clear();
    limited.instructions = format!("{}fim", "á".repeat(600));
    store.save_connection(&limited)?;
    let updated: Value = serde_json::from_str(&initialize(&reader, Some("json"))?)?;
    assert_eq!(updated["instrucao"].as_str().unwrap().chars().count(), 600);
    assert!(
        updated["continuar"]
            .as_str()
            .unwrap()
            .contains("offset=600")
    );
    assert_eq!(updated["ferramentas"].as_object().unwrap().len(), 2);
    let rest = payload(&call(
        &server,
        &reader,
        "get_project_context",
        json!({"section":"instructions","offset":600}),
    )?)?;
    assert_eq!(rest["instructions"]["text"], "fim");
    Ok(())
}

#[test]
#[ignore = "informe o endereço privado do host em HUB_TEST_LAN_IP"]
fn reaches_the_local_network_adapter_over_trusted_tls() -> Result<()> {
    let ip: IpAddr = std::env::var("HUB_TEST_LAN_IP")
        .context("Sem HUB_TEST_LAN_IP")?
        .parse()?;
    let (_directory, store, read, _) = fixture()?;
    let server = McpServer::start(store, SocketAddr::new(ip, 0))?;
    assert!(server.endpoint().starts_with("https://"));
    assert!(server.certificate_path().is_some_and(|path| path.is_file()));
    let response = payload(&call(&server, &read, "get_project_context", json!({}))?)?;
    assert_eq!(response["profile"], "revisor");
    Ok(())
}
