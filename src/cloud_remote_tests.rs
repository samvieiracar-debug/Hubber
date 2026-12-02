use super::*;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

struct Captured {
    first: String,
    headers: String,
    body: Vec<u8>,
}

fn mock(
    script: Vec<(&'static str, &'static str, &'static str)>,
) -> (Api, Arc<Mutex<Vec<Captured>>>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let endpoint = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let recorder = seen.clone();
    std::thread::spawn(move || {
        for (status, extra, body) in script {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let mut headers = String::new();
            let mut len = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                let lower = line.to_ascii_lowercase();
                if let Some(size) = lower.strip_prefix("content-length:") {
                    len = size.trim().parse().unwrap();
                }
                headers.push_str(&lower);
            }
            let mut bytes = vec![0; len];
            reader.read_exact(&mut bytes).unwrap();
            recorder.lock().unwrap().push(Captured {
                first,
                headers,
                body: bytes,
            });
            let res = format!(
                "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n{extra}\r\n{body}",
                body.len()
            );
            stream.write_all(res.as_bytes()).unwrap();
        }
    });
    let mut api = Api::new().unwrap();
    api.mock = Some(endpoint);
    api.client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    (api, seen)
}

const KEY: &str = "abcdabcdabcdabcdabcdabcd";

#[test]
fn configuration_probes_only_read_existing_provider_metadata() -> Result<()> {
    let (api, requests) = mock(vec![
        ("404 Not Found", "x-ms-error-code: BlobNotFound\r\n", ""),
        (
            "200 OK",
            "",
            r#"{"id":"folder","mimeType":"application/vnd.google-apps.folder","capabilities":{"canAddChildren":true}}"#,
        ),
        (
            "200 OK",
            "",
            r#"{"id":"folder","mimeType":"application/vnd.google-apps.folder","capabilities":{"canAddChildren":false}}"#,
        ),
    ]);
    Remote::AzureBearer {
        blob_url: "https://example.blob.core.windows.net/backups/new.db".into(),
        access_token: "synthetic".into(),
    }
    .check_backup_with(&api)?;
    let drive = Remote::Drive {
        folder_id: "folder".into(),
        access_token: "synthetic".into(),
    };
    drive.check_backup_with(&api)?;
    assert!(drive.check_backup_with(&api).is_err());
    let seen = requests.lock().unwrap();
    assert!(seen[0].first.starts_with("HEAD ") && seen[0].first.contains("/backups/new.db"));
    assert!(seen[1].first.starts_with("GET ") && seen[1].first.contains("/drive/v3/files/folder"));
    assert!(seen.iter().all(|r| r.body.is_empty()));
    Ok(())
}

#[test]
fn github_picker_lists_only_writable_private_repos_and_uses_their_default_branch() {
    let purpose = GithubVisibility::Private;
    let (api, seen) = mock(vec![
        (
            "200 OK",
            "Link: <https://api.github.com/user/repos?page=2>; rel=\"next\"\r\n",
            r#"[
            {"owner":{"login":"grupo"},"name":"aberto","default_branch":"main","private":false,"archived":false,"disabled":false,"permissions":{"push":true}},
            {"owner":{"login":"grupo"},"name":"interno","default_branch":"main","private":true,"visibility":"internal","archived":false,"disabled":false,"permissions":{"push":true}},
            {"owner":{"login":"grupo"},"name":"leitura","default_branch":"main","private":true,"archived":false,"disabled":false,"permissions":{"push":false}},
            {"owner":{"login":"grupo"},"name":"arquivo","default_branch":"main","private":true,"archived":true,"disabled":false,"permissions":{"push":true}},
            {"owner":{"login":"grupo"},"name":"bloqueado","default_branch":"main","private":true,"archived":false,"disabled":true,"permissions":{"push":true}}
        ]"#,
        ),
        (
            "200 OK",
            "Link: <https://api.github.com/user/repos?page=1>; rel=\"prev\"\r\n",
            r#"[
            {"owner":{"login":"grupo"},"name":"dados","default_branch":"trabalho","private":true,"archived":false,"disabled":false,"permissions":{"push":true}}
        ]"#,
        ),
    ]);
    assert!(github::repositories(&api, "synthetic", 0, purpose).is_err());
    let first = github::repositories(&api, "synthetic", 1, purpose).unwrap();
    assert!(first.items.is_empty());
    let second =
        github::repositories(&api, "synthetic", first.next_page.unwrap(), purpose).unwrap();
    assert_eq!(second.next_page, None);
    assert_eq!(
        second.items,
        [GithubRepo {
            owner: "grupo".into(),
            name: "dados".into(),
            branch: "trabalho".into(),
            private: true,
        }]
    );
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    for (index, request) in seen.iter().enumerate() {
        assert!(request.first.starts_with("GET /user/repos?"));
        assert!(request.first.contains("visibility=private"));
        assert!(request.first.contains(&format!("page={} HTTP/", index + 1)));
        assert!(request.headers.contains("authorization: bearer synthetic"));
    }
}

#[test]
fn github_project_picker_includes_writable_public_and_private_repositories() {
    let (api, requests) = mock(vec![
        (
            "200 OK",
            "Link: <https://api.github.com/user/repos?page=2>; rel=\"next\"\r\n",
            r#"[
            {"owner":{"login":"org"},"name":"site","default_branch":"trunk","private":false,"visibility":"public","archived":false,"disabled":false,"permissions":{"push":true}},
            {"owner":{"login":"org"},"name":"interno","default_branch":"main","private":false,"visibility":"internal","archived":false,"disabled":false,"permissions":{"push":true}},
            {"owner":{"login":"org"},"name":"leitura","default_branch":"main","private":false,"visibility":"public","archived":false,"disabled":false,"permissions":{"push":false}},
            {"owner":{"login":"org"},"name":"arquivado","default_branch":"main","private":false,"visibility":"public","archived":true,"disabled":false,"permissions":{"push":true}}
        ]"#,
        ),
        (
            "200 OK",
            "",
            r#"[
            {"owner":{"login":"pessoa"},"name":"app","default_branch":"dev","private":true,"visibility":"private","archived":false,"disabled":false,"permissions":{"push":true}},
            {"owner":{"login":"org"},"name":"bloqueado","default_branch":"main","private":true,"visibility":"private","archived":false,"disabled":true,"permissions":{"push":true}},
            {"owner":{"login":"org"},"name":"visibilidade-ausente","default_branch":"main","private":false,"archived":false,"disabled":false,"permissions":{"push":true}},
            {"owner":{"login":"org"},"name":"visibilidade-inconsistente","default_branch":"main","private":true,"visibility":"public","archived":false,"disabled":false,"permissions":{"push":true}}
        ]"#,
        ),
    ]);
    let purpose = GithubVisibility::All;
    let first = github::repositories(&api, "synthetic", 1, purpose).unwrap();
    assert_eq!(
        first.items,
        [GithubRepo {
            owner: "org".into(),
            name: "site".into(),
            branch: "trunk".into(),
            private: false,
        }]
    );
    let second =
        github::repositories(&api, "synthetic", first.next_page.unwrap(), purpose).unwrap();
    assert_eq!(
        second.items,
        [GithubRepo {
            owner: "pessoa".into(),
            name: "app".into(),
            branch: "dev".into(),
            private: true,
        }]
    );
    assert!(second.next_page.is_none());
    for (index, req) in requests.lock().unwrap().iter().enumerate() {
        assert!(req.first.starts_with("GET /user/repos?"));
        assert!(req.first.contains("visibility=all"));
        assert!(
            req.first
                .contains("affiliation=owner%2Ccollaborator%2Corganization_member")
        );
        assert!(req.first.contains(&format!("page={} HTTP/", index + 1)));
        assert!(req.headers.contains("authorization: bearer synthetic"));
    }
}

#[test]
fn github_picker_reports_denied_access_without_provider_response_body() {
    let (api, _) = mock(vec![("403 Forbidden", "", "sensitive body")]);
    let message = github::repositories(&api, "synthetic", 1, GithubVisibility::Private)
        .unwrap_err()
        .to_string();
    assert!(message.contains("403") && !message.contains("sensitive body"));
}

#[test]
fn github_project_destination_rechecks_canonical_name_visibility_and_push_permission() {
    let (api, requests) = mock(vec![
        (
            "200 OK",
            "",
            r#"{"owner":{"login":"Conta"},"name":"Site","default_branch":"trunk","private":false,"visibility":"public","archived":false,"disabled":false,"permissions":{"push":true}}"#,
        ),
        (
            "200 OK",
            "",
            r#"{"owner":{"login":"Conta"},"name":"Site","default_branch":"trunk","private":true,"visibility":"private","archived":false,"disabled":false,"permissions":{"push":false}}"#,
        ),
        (
            "200 OK",
            "",
            r#"{"owner":{"login":"Outra"},"name":"Site","default_branch":"trunk","private":false,"visibility":"public","archived":false,"disabled":false,"permissions":{"push":true}}"#,
        ),
        (
            "301 Moved Permanently",
            "Location: https://redirect.invalid/repos/another/site\r\n",
            "",
        ),
    ]);
    assert!(github::project_repository(&api, "synthetic", "..", "site").is_err());
    assert!(github::project_repository(&api, "synthetic", "conta", "site/../../user").is_err());
    let meta = github::project_repository(&api, "synthetic", "conta", "site").unwrap();
    assert_eq!(
        meta,
        GithubRepo {
            owner: "Conta".into(),
            name: "Site".into(),
            branch: "trunk".into(),
            private: false
        }
    );
    for _ in 0..3 {
        assert!(github::project_repository(&api, "synthetic", "conta", "site").is_err());
    }
    let seen = requests.lock().unwrap();
    assert_eq!(seen.len(), 4);
    assert!(
        seen.iter()
            .all(|req| req.first.starts_with("GET /repos/conta/site "))
    );
}

#[test]
fn documento_maior_que_limite_drive_sincroniza_no_azure_e_github() {
    use super::sync::Action::Write;
    let large = vec![b' '; 4 * 1024 * 1024 + 1];
    let action = || Write {
        expected: None,
        data: &large,
    };
    let drive = Remote::Drive {
        folder_id: "root".into(),
        access_token: "token".into(),
    };
    let (api, _) = mock(vec![]);
    assert!(
        drive
            .sync_request(&api, action())
            .unwrap_err()
            .to_string()
            .contains("4 MiB")
    );
    let (api, _) = mock(vec![("201 Created", "", "")]);
    azure_remote("sr=c&sig=teste")
        .sync_request(&api, action())
        .unwrap();
    let (api, _) = mock(vec![
        ("200 OK", "", r#"{"private":true}"#),
        ("201 Created", "", "{}"),
    ]);
    github_remote().sync_request(&api, action()).unwrap();
}
fn azure_remote(sas: &str) -> Remote {
    Remote::Azure {
        blob_url: "https://conta123.blob.core.windows.net/backup/dir/global.db".into(),
        sas: sas.into(),
    }
}

#[test]
fn azure_bearer_authenticates_every_blob_request_and_sync_without_putting_tokens_in_urls() {
    let remote = Remote::AzureBearer {
        blob_url: "https://conta123.blob.core.windows.net/backup/dir/global.db".into(),
        access_token: "example-storage-token".into(),
    };
    let (api, seen) = mock(vec![
        ("404 Not Found", "", ""),
        ("201 Created", "", ""),
        ("200 OK", "", "example backup"),
        ("200 OK", "ETag: \"v1\"\r\n", "{}"),
        ("201 Created", "", ""),
    ]);
    let (_dir, path) = fixture();
    remote.transfer(&api, &path, true, None).unwrap();
    remote.transfer(&api, &path, false, Some(KEY)).unwrap();
    remote.sync_request(&api, sync::Action::Read).unwrap();
    remote
        .sync_request(
            &api,
            sync::Action::Write {
                expected: Some("\"v1\""),
                data: b"{}",
            },
        )
        .unwrap();
    let records = seen.lock().unwrap();
    assert_eq!(records.len(), 5);
    assert!(records[0].first.starts_with("HEAD /backup/dir/global.db "));
    assert!(records[2].first.contains("hub-projeto-"));
    assert!(records[3].first.contains("hub-sync.json"));
    assert!(records[4].headers.contains("if-match: \"v1\""));
    for request in records.iter() {
        assert!(
            request
                .headers
                .contains("authorization: bearer example-storage-token")
        );
        assert!(request.headers.contains("x-ms-date:"));
        assert!(!request.first.contains('?') && !request.first.contains("example-storage-token"));
    }
    assert!(
        azure_url(
            "https://example.com/file",
            AzureAuth::Bearer("synthetic"),
            None
        )
        .is_err()
    );
}
fn github_remote() -> Remote {
    Remote::Github {
        owner: "sam".into(),
        repo: "dados".into(),
        branch: "backup/v1".into(),
        path: "dados/global.db".into(),
        token: "segredo-teste".into(),
        allow_public: false,
    }
}

#[test]
fn github_public_filter_asks_for_public_on_each_page() {
    let (api, requests) = mock(vec![
        (
            "200 OK",
            "Link: <https://api.github.com/user/repos?page=2>; rel=\"next\"\r\n",
            r#"[
            {"owner":{"login":"org"},"name":"hidden","default_branch":"main","private":true,"visibility":"private","archived":false,"disabled":false,"permissions":{"push":true}}
        ]"#,
        ),
        (
            "200 OK",
            "",
            r#"[
            {"owner":{"login":"org"},"name":"site","default_branch":"trunk","private":false,"visibility":"public","archived":false,"disabled":false,"permissions":{"push":true}}
        ]"#,
        ),
    ]);
    let first = github::repositories(&api, "example", 1, GithubVisibility::Public).unwrap();
    assert!(first.items.is_empty());
    let second = github::repositories(
        &api,
        "example",
        first.next_page.unwrap(),
        GithubVisibility::Public,
    )
    .unwrap();
    assert_eq!(second.next_page, None);
    assert_eq!(second.items.len(), 1);
    assert!(!second.items[0].private);
    assert_eq!(second.items[0].name, "site");
    assert!(
        requests
            .lock()
            .unwrap()
            .iter()
            .all(|r| r.first.contains("visibility=public"))
    );
}

#[test]
fn github_public_access_is_checked_for_each_transfer_and_sync() -> Result<()> {
    use self::sync::Action;
    let public = (
        "200 OK",
        "",
        r#"{"private":false,"visibility":"public","full_name":"Sam/Dados"}"#,
    );
    let found = ("200 OK", "", "snapshot");
    let missing = ("404 Not Found", "", "");
    let created = ("201 Created", "", "{}");
    let (_dir, path) = fixture();
    let mut remote = github_remote();
    let (api, requests) = mock(vec![public; 6]);
    for scope in [None, Some(KEY)] {
        assert!(remote.transfer(&api, &path, true, scope).is_err());
        assert!(remote.transfer(&api, &path, false, scope).is_err());
    }
    assert!(remote.sync_request(&api, Action::Read).is_err());
    assert!(
        remote
            .sync_request(
                &api,
                Action::Write {
                    expected: None,
                    data: b"{}"
                }
            )
            .is_err()
    );
    assert!(
        requests
            .lock()
            .unwrap()
            .iter()
            .all(|r| r.first.starts_with("GET /repos/sam/dados "))
    );

    let Remote::Github { allow_public, .. } = &mut remote else {
        unreachable!()
    };
    *allow_public = true;
    for scope in [None, Some(KEY)] {
        let (api, requests) = mock(vec![public, missing, created, public, found]);
        remote.transfer(&api, &path, true, scope)?;
        remote.transfer(&api, &path, false, scope)?;
        let requests = requests.lock().unwrap();
        assert!(
            requests[2]
                .first
                .starts_with("PUT /repos/sam/dados/contents/")
        );
        assert_eq!(requests[0].first, requests[3].first);
        assert_eq!(std::fs::read(&path)?, b"snapshot");
    }
    let (api, requests) = mock(vec![public, missing, public, created]);
    assert!(remote.sync_request(&api, Action::Read)?.is_none());
    remote.sync_request(
        &api,
        Action::Write {
            expected: None,
            data: b"{}",
        },
    )?;
    assert!(
        requests.lock().unwrap()[3]
            .first
            .contains("/contents/dados/hub-sync.json")
    );

    for metadata in [
        r#"{"private":false,"visibility":"public","full_name":"other/repo"}"#,
        r#"{"private":true,"visibility":"internal","full_name":"sam/dados"}"#,
        r#"{"private":true,"visibility":"public","full_name":"sam/dados"}"#,
    ] {
        let (api, requests) = mock(vec![("200 OK", "", metadata)]);
        assert!(remote.transfer(&api, &path, true, None).is_err());
        assert_eq!(requests.lock().unwrap().len(), 1);
    }
    Ok(())
}
fn fixture() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("copia.sqlite3");
    std::fs::write(&path, b"hello").unwrap();
    (dir, path)
}

#[test]
fn azure_grava_condicional_e_separa_o_projeto() {
    let (api, seen) = mock(vec![
        ("200 OK", "ETag: \"primeira\"\r\n", ""),
        ("201 Created", "", ""),
    ]);
    let (_dir, path) = fixture();
    azure_remote("sr=c&sig=teste")
        .transfer(&api, &path, true, Some(KEY))
        .unwrap();
    let seen = seen.lock().unwrap();
    assert!(
        seen[0]
            .first
            .starts_with("HEAD /backup/dir/hub-projeto-abcdabcdabcdabcdabcdabcd.sqlite3?")
    );
    assert!(seen[1].headers.contains("if-match: \"primeira\""));
    assert_eq!(seen[1].body, b"hello");
}

#[test]
fn azure_rejeita_sas_de_blob_em_irmao_e_erro_http_preserva_destino() {
    let (api, _) = mock(vec![("403 Forbidden", "", "credencial-secreta")]);
    let (_dir, path) = fixture();
    let invalid = azure_remote("sr=b&sig=teste")
        .transfer(&api, &path, true, Some(KEY))
        .unwrap_err();
    assert!(invalid.to_string().contains("contêiner"));
    let denied = azure_remote("sig=credencial-secreta")
        .transfer(&api, &path, false, None)
        .unwrap_err()
        .to_string();
    assert!(denied.contains("403") && !denied.contains("credencial-secreta"));
    assert_eq!(std::fs::read(&path).unwrap(), b"hello");
}

#[test]
fn github_valida_privacidade_e_envia_sha_com_base64() {
    let (api, seen) = mock(vec![
        ("200 OK", "", r#"{"private":true}"#),
        ("200 OK", "", r#"{"type":"file","sha":"versao1"}"#),
        ("200 OK", "", "{}"),
    ]);
    let (_dir, path) = fixture();
    github_remote()
        .transfer(&api, &path, true, Some(KEY))
        .unwrap();
    let seen = seen.lock().unwrap();
    assert!(seen[0].first.contains("/repos/sam/dados "));
    assert!(
        seen[1]
            .first
            .contains("hub-projeto-abcdabcdabcdabcdabcdabcd.sqlite3?ref=backup%2Fv1")
    );
    let payload: serde_json::Value = serde_json::from_slice(&seen[2].body).unwrap();
    assert_eq!(payload["content"], "aGVsbG8=");
    assert_eq!(payload["sha"], "versao1");
    assert_eq!(payload["branch"], "backup/v1");
}

#[test]
fn github_publico_exige_autorizacao_e_resposta_raw_vai_para_arquivo() {
    let (_dir, path) = fixture();
    let (api, seen) = mock(vec![(
        "200 OK",
        "",
        r#"{"private":false, "visibility":"public","full_name":"sam/dados"}"#,
    )]);
    assert!(
        github_remote()
            .transfer(&api, &path, true, None)
            .unwrap_err()
            .to_string()
            .contains("Confirme")
    );
    assert_eq!(seen.lock().unwrap().len(), 1);
    let (api, seen) = mock(vec![
        ("200 OK", "", r#"{"private":true}"#),
        ("200 OK", "", "backup do github"),
    ]);
    github_remote().transfer(&api, &path, false, None).unwrap();
    assert!(
        seen.lock().unwrap()[1]
            .headers
            .contains("application/vnd.github.raw+json")
    );
    assert_eq!(std::fs::read(path).unwrap(), b"backup do github");
}

const ROOT: &str = r#"{"id":"id-real","mimeType":"application/vnd.google-apps.folder"}"#;
const FILE: &str = r#"{"files":[{"id":"backup1","properties":{"hubBackup":"sqlite-v1"}}]}"#;
const SESSION: &str =
    "Location: https://www.googleapis.com/upload/drive/v3/files?upload_id=fixture\r\n";

#[test]
fn drive_renova_oauth_resolve_root_e_cria_resumable_por_projeto() {
    let (api, seen) = mock(vec![
        ("200 OK", "", r#"{"access_token":"token-curto"}"#),
        ("200 OK", "", ROOT),
        ("200 OK", "", r#"{"files":[]}"#),
        ("200 OK", SESSION, ""),
        ("200 OK", "", "{}"),
    ]);
    let (_dir, path) = fixture();
    let remote = Remote::DriveOAuth {
        folder_id: "root".into(),
        client_id: "cid".into(),
        client_secret: "segredo".into(),
        refresh_token: "refresh".into(),
    };
    remote.transfer(&api, &path, true, Some(KEY)).unwrap();
    let seen = seen.lock().unwrap();
    assert!(String::from_utf8_lossy(&seen[0].body).contains("grant_type=refresh_token"));
    assert!(
        seen[1].first.contains("/files/root?")
            && seen[1]
                .headers
                .contains("authorization: bearer token-curto")
    );
    assert!(seen[2].first.contains("id-real"));
    let metadata: serde_json::Value = serde_json::from_slice(&seen[3].body).unwrap();
    assert_eq!(
        metadata["name"],
        "hub-projeto-abcdabcdabcdabcdabcdabcd.sqlite3"
    );
    assert_eq!(metadata["parents"][0], "id-real");
    assert_eq!(seen[4].body, b"hello");
}

#[test]
fn drive_baixa_e_recusa_destino_de_envio_inesperado() {
    let remote = Remote::Drive {
        folder_id: "root".into(),
        access_token: "token".into(),
    };
    let (_dir, path) = fixture();
    let (api, seen) = mock(vec![
        ("200 OK", "", ROOT),
        ("200 OK", "", FILE),
        ("200 OK", "", "backup do drive"),
    ]);
    remote.transfer(&api, &path, false, None).unwrap();
    assert!(
        seen.lock().unwrap()[2]
            .first
            .contains("/files/backup1?alt=media")
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"backup do drive");
    let (api, _) = mock(vec![
        ("200 OK", "", ROOT),
        ("200 OK", "", FILE),
        ("200 OK", "", r#"{"etag":"\"1\""}"#),
        (
            "200 OK",
            "Location: https://exemplo.invalid/upload/drive/v3/files\r\n",
            "",
        ),
    ]);
    assert!(
        remote
            .transfer(&api, &path, true, None)
            .unwrap_err()
            .to_string()
            .contains("inesperado")
    );
}

#[test]
fn sync_azure_liga_bytes_ao_etag_e_nao_envia_sem_precondicao() {
    use super::sync::Action::*;
    let remote = azure_remote("sr=c&sig=teste");
    let (api, seen) = mock(vec![
        ("200 OK", "ETag: \"a1\"\r\n", "{}"),
        ("412 Precondition Failed", "", ""),
        ("201 Created", "", ""),
    ]);
    let (tag, bytes) = remote.sync_request(&api, Read).unwrap().unwrap();
    assert_eq!(tag, "\"a1\"");
    assert_eq!(bytes, b"{}");
    assert!(
        remote
            .sync_request(
                &api,
                Write {
                    expected: Some(&tag),
                    data: b"{}"
                }
            )
            .is_err()
    );
    remote
        .sync_request(
            &api,
            Write {
                expected: None,
                data: b"{}",
            },
        )
        .unwrap();
    let seen = seen.lock().unwrap();
    assert!(seen[0].first.contains("/backup/dir/hub-sync.json?"));
    assert!(seen[1].headers.contains("if-match: \"a1\""));
    assert!(seen[2].headers.contains("if-none-match: *"));
}

#[test]
fn sync_github_usa_blob_imutavel_e_sha_conferido_no_commit() {
    use super::sync::Action::*;
    let remote = github_remote();
    let private = ("200 OK", "", r#"{"private":true}"#);
    let (api, seen) = mock(vec![
        private,
        (
            "200 OK",
            "",
            r#"{"type":"file","sha":"0123456789012345678901234567890123456789"}"#,
        ),
        ("200 OK", "", "{}"),
        private,
        ("409 Conflict", "", ""),
    ]);
    let (sha, bytes) = remote.sync_request(&api, Read).unwrap().unwrap();
    assert_eq!(bytes, b"{}");
    assert!(
        remote
            .sync_request(
                &api,
                Write {
                    expected: Some(&sha),
                    data: b"{}"
                }
            )
            .is_err()
    );
    let seen = seen.lock().unwrap();
    assert!(seen[1].first.contains("/dados/hub-sync.json?"));
    assert!(
        seen[2]
            .first
            .contains("/git/blobs/0123456789012345678901234567890123456789 ")
    );
    let body: serde_json::Value = serde_json::from_slice(&seen[4].body).unwrap();
    assert_eq!(body["sha"], sha);
}

const SYNC_FILE: &str = r#"{"files":[{"id":"doc1","properties":{"hubBackup":"sync-v1"}}]}"#;

#[test]
fn sync_drive_pareia_id_etag_e_preserva_conflito_de_atualizacao() {
    use super::sync::Action::*;
    let remote = Remote::Drive {
        folder_id: "root".into(),
        access_token: "token".into(),
    };
    let tag = ("200 OK", "", r#"{"etag":"\"forte\""}"#);
    let (api, seen) = mock(vec![
        ("200 OK", "", ROOT),
        ("200 OK", "", SYNC_FILE),
        tag,
        ("200 OK", "", "{}"),
        tag,
        ("200 OK", "", ROOT),
        ("200 OK", "", SYNC_FILE),
        tag,
        ("412 Precondition Failed", "", ""),
    ]);
    let (version, bytes) = remote.sync_request(&api, Read).unwrap().unwrap();
    assert_eq!(bytes, b"{}");
    assert!(
        remote
            .sync_request(
                &api,
                Write {
                    expected: Some(&version),
                    data: b"{}"
                }
            )
            .unwrap_err()
            .to_string()
            .contains("Outro dispositivo")
    );
    let seen = seen.lock().unwrap();
    assert!(seen[8].headers.contains("if-match: \"forte\""));
    assert!(seen[8].first.contains("PUT /upload/drive/v2/files/doc1?"));
}

#[test]
fn sync_drive_primeira_criacao_concorrente_detecta_e_conserva_as_duas_copias() {
    use super::sync::Action::*;
    let remote = Remote::Drive {
        folder_id: "root".into(),
        access_token: "token".into(),
    };
    let (api, seen) = mock(vec![
        ("200 OK", "", ROOT),
        ("200 OK", "", r#"{"files":[]}"#),
        ("200 OK", "", r#"{"id":"doc1"}"#),
        (
            "200 OK",
            "",
            r#"{"files":[{"id":"doc1","properties":{"hubBackup":"sync-v1"}},{"id":"doc2","properties":{"hubBackup":"sync-v1"}}]}"#,
        ),
    ]);
    assert!(
        remote
            .sync_request(
                &api,
                Write {
                    expected: None,
                    data: b"{}"
                }
            )
            .unwrap_err()
            .to_string()
            .contains("duplicadas")
    );
    let seen = seen.lock().unwrap();
    assert!(seen[2].headers.contains("multipart/related"));
    assert!(seen.iter().all(|item| !item.first.starts_with("DELETE")));
}
