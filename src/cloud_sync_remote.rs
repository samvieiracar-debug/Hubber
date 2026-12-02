use super::*;
use serde::Deserialize;
use serde_json::json;

const NAME: &str = "hub-sync.json";
#[derive(Clone, Copy)]
struct Limit(usize, &'static str);
const AZURE: Limit = Limit(256 * 1024 * 1024, "256 MiB");
const GITHUB: Limit = Limit(100_000_000, "100 MB");
const DRIVE: Limit = Limit(4 * 1024 * 1024, "4 MiB");
const MARKER: &str = "sync-v1";
const DRIVE_META: &str = "https://www.googleapis.com/drive/v2/files";
const CONFLICT: &str =
    "Outro dispositivo alterou a sincronização. Leia o estado remoto e tente novamente.";
type State = Option<(String, Vec<u8>)>;

pub(super) enum Action<'a> {
    Read,
    Write {
        expected: Option<&'a str>,
        data: &'a [u8],
    },
}

impl Remote {
    pub fn sync_get(&self) -> Result<Option<(String, Vec<u8>)>> {
        self.sync_request(&Api::new()?, Action::Read)
    }

    pub fn sync_put(&self, expected: Option<&str>, data: &[u8]) -> Result<()> {
        self.sync_request(&Api::new()?, Action::Write { expected, data })?;
        Ok(())
    }

    pub(super) fn sync_request(&self, api: &Api, action: Action<'_>) -> Result<State> {
        if let Action::Write { data, .. } = action {
            let limit = match self {
                Self::Azure { .. } | Self::AzureBearer { .. } => AZURE,
                Self::Github { .. } => GITHUB,
                _ => DRIVE,
            };
            ensure!(
                !data.is_empty() && data.len() <= limit.0,
                "O documento de sincronização deve ter até {} neste destino.",
                limit.1
            );
        }
        match self {
            Self::Azure { blob_url, sas } => azure_sync(api, blob_url, AzureAuth::Sas(sas), action),
            Self::AzureBearer {
                blob_url,
                access_token,
            } => azure_sync(api, blob_url, AzureAuth::Bearer(access_token), action),
            Self::Github {
                owner,
                repo,
                branch,
                path,
                token,
                allow_public,
            } => github_sync(api, owner, repo, branch, path, token, *allow_public, action),
            Self::Drive {
                folder_id,
                access_token,
            } => drive_sync(api, folder_id, access_token, action),
            Self::DriveOAuth {
                folder_id,
                client_id,
                client_secret,
                refresh_token,
            } => {
                let token = drive::refresh(api, client_id, client_secret, refresh_token)?;
                drive_sync(api, folder_id, &token, action)
            }
        }
    }
}

fn content(response: Response, limit: Limit) -> Result<Vec<u8>> {
    let response = checked(response)?;
    let declared = response.content_length();
    ensure!(
        declared.is_none_or(|n| n <= limit.0 as u64),
        "O documento remoto excede {}.",
        limit.1
    );
    let mut data = Vec::new();
    response
        .take(limit.0 as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|_| anyhow::anyhow!("Download incompleto da sincronização."))?;
    ensure!(
        !data.is_empty()
            && data.len() <= limit.0
            && declared.is_none_or(|n| n == data.len() as u64),
        "O documento de sincronização está vazio, incompleto ou excede {}.",
        limit.1
    );
    Ok(data)
}

fn committed(response: Response) -> Result<State> {
    if matches!(response.status().as_u16(), 409 | 412) {
        bail!("{CONFLICT}");
    }
    checked(response)?;
    Ok(None)
}

fn azure_sync(api: &Api, blob: &str, auth: AzureAuth<'_>, action: Action<'_>) -> Result<State> {
    let url = azure_url(blob, auth, Some(NAME))?;
    let request = |method| auth.request(api, &url, method);
    match action {
        Action::Read => {
            let response = read_request(request(Method::GET))?;
            if response.status() == StatusCode::NOT_FOUND {
                return Ok(None);
            }
            let response = checked(response)?;
            let etag = strong_tag(
                response
                    .headers()
                    .get(ETAG)
                    .and_then(|v| v.to_str().ok())
                    .context("O Azure não forneceu um ETag.")?,
            )?
            .to_owned();
            Ok(Some((etag, content(response, AZURE)?)))
        }
        Action::Write { expected, data } => {
            let write = request(Method::PUT)
                .header("x-ms-blob-type", "BlockBlob")
                .header("Content-Type", "application/json");
            let write = if let Some(tag) = expected {
                write.header(IF_MATCH, strong_tag(tag)?)
            } else {
                write.header(IF_NONE_MATCH, "*")
            };
            committed(send(write.body(data.to_vec()))?)
        }
    }
}

fn git_sha(value: &str) -> Result<&str> {
    ensure!(
        matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit()),
        "Identificador de versão do GitHub inválido."
    );
    Ok(value)
}

fn github_sync(
    api: &Api,
    owner: &str,
    repo: &str,
    branch: &str,
    path: &str,
    token: &str,
    allow_public: bool,
    action: Action<'_>,
) -> Result<State> {
    let (base, last) = path.rsplit_once('/').unwrap_or(("", path));
    ensure!(
        !last.is_empty() && last != NAME,
        "O backup global do GitHub deve ser distinto de hub-sync.json."
    );
    let sync_path = if base.is_empty() {
        NAME.to_owned()
    } else {
        format!("{base}/{NAME}")
    };
    let (put, get) = github::urls(api, owner, repo, branch, &sync_path, token, allow_public)?;
    let req = |method, url, accept| github::request(api, method, url, accept, token);
    match action {
        Action::Read => {
            let response =
                read_request(req(Method::GET, get, "application/vnd.github.object+json"))?;
            if response.status() == StatusCode::NOT_FOUND {
                return Ok(None);
            }
            #[derive(Deserialize)]
            struct Blob {
                sha: String,
                #[serde(rename = "type")]
                kind: String,
            }
            let blob: Blob = super::json(response)?;
            ensure!(
                blob.kind == "file",
                "hub-sync.json deve ser um arquivo no GitHub."
            );
            let sha = git_sha(&blob.sha)?;
            let mut immutable = Url::parse("https://api.github.com/repos/")?;
            immutable
                .path_segments_mut()
                .unwrap()
                .pop_if_empty()
                .extend([owner, repo, "git", "blobs", sha]);
            let data = content(
                read_request(req(
                    Method::GET,
                    immutable,
                    "application/vnd.github.raw+json",
                ))?,
                GITHUB,
            )?;
            Ok(Some((blob.sha, data)))
        }
        Action::Write { expected, data } => {
            let request = req(Method::PUT, put, "application/vnd.github+json");
            let response = send(github::encoded_request(
                request,
                data,
                "Sincronizar Hub de Projetos",
                branch,
                expected.map(git_sha).transpose()?,
            )?)?;
            // Contents exige SHA para substituir um arquivo. Uma criação concorrente também pode gerar 422.
            if expected.is_none() && response.status().as_u16() == 422 {
                bail!("{CONFLICT} Confira também as regras da branch.");
            }
            committed(response)
        }
    }
}

fn drive_sync(api: &Api, folder_id: &str, token: &str, action: Action<'_>) -> Result<State> {
    let folder = drive::folder(api, folder_id, token)?;
    let locate = || drive::find(api, &folder, NAME, MARKER, token);
    let found = locate()?;
    match action {
        Action::Read => {
            let Some(id) = found else {
                return Ok(None);
            };
            let tag = drive::file_etag(api, &id, token)?;
            let mut url = drive::file_url(DRIVE_META, &id)?;
            url.query_pairs_mut()
                .append_pair("alt", "media")
                .append_pair("supportsAllDrives", "true");
            let data = content(
                read_request(api.request(Method::GET, url).bearer_auth(token))?,
                DRIVE,
            )?;
            ensure!(drive::file_etag(api, &id, token)? == tag, "{CONFLICT}");
            Ok(Some((serde_json::to_string(&(id, tag))?, data)))
        }
        Action::Write {
            expected: Some(version),
            data,
        } => {
            let (id, tag): (String, String) =
                serde_json::from_str(version).context("Versão do Drive inválida.")?;
            ensure!(
                found.as_deref() == Some(&id) && drive::file_etag(api, &id, token)? == tag,
                "{CONFLICT}"
            );
            let mut url = drive::file_url("https://www.googleapis.com/upload/drive/v2/files", &id)?;
            url.query_pairs_mut()
                .append_pair("uploadType", "media")
                .append_pair("supportsAllDrives", "true");
            let write = api
                .request(Method::PUT, url)
                .bearer_auth(token)
                .header(IF_MATCH, strong_tag(&tag)?)
                .header("Content-Type", "application/json")
                .body(data.to_vec());
            committed(send(write)?)
        }
        Action::Write {
            expected: None,
            data,
        } => {
            ensure!(found.is_none(), "{CONFLICT}");
            let mut url = Url::parse("https://www.googleapis.com/upload/drive/v3/files")?;
            url.query_pairs_mut()
                .append_pair("uploadType", "multipart")
                .append_pair("supportsAllDrives", "true")
                .append_pair("fields", "id");
            let metadata = json!({"name":NAME,"parents":[folder.id],"mimeType":"application/json","properties":{"hubBackup":MARKER}});
            // CRLF só ocorre como escape dentro de strings JSON válidas. Ainda assim, verifique a fronteira.
            let boundary = "hub-sync-part";
            let delimiter = b"\r\n--hub-sync-part";
            ensure!(
                !data.windows(delimiter.len()).any(|w| w == delimiter),
                "Documento de sincronização inválido."
            );
            let mut body = format!("--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{metadata}\r\n--{boundary}\r\nContent-Type: application/json\r\n\r\n").into_bytes();
            body.extend_from_slice(data);
            body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
            let request = api
                .request(Method::POST, url)
                .bearer_auth(token)
                .header(
                    "Content-Type",
                    format!("multipart/related; boundary={boundary}"),
                )
                .body(body);
            #[derive(Deserialize)]
            struct Created {
                id: String,
            }
            let created: Created = super::json(send(request)?)?;
            ensure!(
                locate()?.as_deref() == Some(created.id.as_str()),
                "A criação ainda não foi confirmada pelo Drive. Consulte a pasta e sincronize novamente."
            );
            Ok(None)
        }
    }
}
