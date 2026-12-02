use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use reqwest::blocking::{Client, RequestBuilder, Response};
use reqwest::header::{ETAG, IF_MATCH, IF_NONE_MATCH};
use reqwest::{Method, StatusCode, Url};
use serde::de::DeserializeOwned;

#[path = "cloud_drive.rs"]
mod drive;
#[path = "cloud_github.rs"]
mod github;
#[path = "cloud_sync_remote.rs"]
mod sync;
#[cfg(test)]
#[path = "cloud_remote_tests.rs"]
mod tests;

pub enum Remote {
    Azure {
        blob_url: String,
        sas: String,
    },
    AzureBearer {
        blob_url: String,
        access_token: String,
    },
    Github {
        owner: String,
        repo: String,
        branch: String,
        path: String,
        token: String,
        allow_public: bool,
    },
    Drive {
        folder_id: String,
        access_token: String,
    },
    DriveOAuth {
        folder_id: String,
        client_id: String,
        client_secret: String,
        refresh_token: String,
    },
}

const MAX_BACKUP: u64 = 2 * 1024 * 1024 * 1024;
const MIME: &str = "application/octet-stream";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GithubRepo {
    pub owner: String,
    pub name: String,
    pub branch: String,
    pub private: bool,
}

#[derive(Clone, Debug)]
pub struct GithubRepos {
    pub items: Vec<GithubRepo>,
    pub next_page: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GithubVisibility {
    #[default]
    All,
    Public,
    Private,
}

pub fn github_project_repositories(
    account: &crate::cloud::GithubAccount,
    page: u32,
    visibility: GithubVisibility,
) -> Result<GithubRepos> {
    github_repositories_for_token(&github_account_token(account)?, page, visibility)
}

pub(super) fn github_repositories_for_token(
    token: &str,
    page: u32,
    visibility: GithubVisibility,
) -> Result<GithubRepos> {
    github::repositories(&Api::new()?, token, page, visibility)
}

pub fn github_project_repository(
    account: &crate::cloud::GithubAccount,
    owner: &str,
    repo: &str,
) -> Result<GithubRepo> {
    github_repository_for_token(&github_account_token(account)?, owner, repo)
}

pub(super) fn github_repository_for_token(
    token: &str,
    owner: &str,
    repo: &str,
) -> Result<GithubRepo> {
    github::project_repository(&Api::new()?, token, owner, repo)
}

fn github_account_token(account: &crate::cloud::GithubAccount) -> Result<String> {
    crate::cloud_oauth::github_token(&account.marker)?
        .context("Entre com GitHub novamente para consultar os repositórios.")
}

impl Remote {
    pub(crate) fn check_backup_destination(&self) -> Result<()> {
        self.check_backup_with(&Api::new()?)
    }

    fn check_backup_with(&self, api: &Api) -> Result<()> {
        let check_blob = |blob: &str, auth: AzureAuth<'_>| -> Result<()> {
            let url = azure_url(blob, auth, None)?;
            let response = read_request(auth.request(api, &url, Method::HEAD))?;
            if response.status() == StatusCode::NOT_FOUND {
                let missing_container = response
                    .headers()
                    .get("x-ms-error-code")
                    .and_then(|v| v.to_str().ok())
                    == Some("ContainerNotFound");
                ensure!(!missing_container, "O contêiner Azure precisa existir.");
            } else {
                checked(response)?;
            }
            Ok(())
        };
        match self {
            Self::Azure { blob_url, sas } => check_blob(blob_url, AzureAuth::Sas(sas)),
            Self::AzureBearer {
                blob_url,
                access_token,
            } => check_blob(blob_url, AzureAuth::Bearer(access_token)),
            Self::Drive {
                folder_id,
                access_token,
            } => drive::writable_folder(api, folder_id, access_token),
            Self::DriveOAuth {
                folder_id,
                client_id,
                client_secret,
                refresh_token,
            } => {
                let token = drive::refresh(api, client_id, client_secret, refresh_token)?;
                drive::writable_folder(api, folder_id, &token)
            }
            Self::Github { .. } => bail!("Confira repositório e visibilidade pelo seletor GitHub."),
        }
    }

    pub fn upload(&self, path: &Path) -> Result<()> {
        self.upload_named(path, None)
    }

    pub fn download(&self, path: &Path) -> Result<()> {
        self.download_named(path, None)
    }

    pub fn upload_named(&self, path: &Path, project_key: Option<&str>) -> Result<()> {
        self.transfer(&Api::new()?, path, true, project_key)
    }

    pub fn download_named(&self, path: &Path, project_key: Option<&str>) -> Result<()> {
        self.transfer(&Api::new()?, path, false, project_key)
    }

    fn transfer(
        &self,
        api: &Api,
        path: &Path,
        upload: bool,
        project_key: Option<&str>,
    ) -> Result<()> {
        let named = project_key
            .map(|key| {
                ensure!(
                    (24..=64).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_hexdigit()),
                    "Identificador de projeto inválido."
                );
                Ok::<_, anyhow::Error>(format!("hub-projeto-{}.sqlite3", key.to_ascii_lowercase()))
            })
            .transpose()?;
        let drive_name = named.as_deref().unwrap_or("hub-projetos.sqlite3");
        match self {
            Self::Azure { blob_url, sas } => azure(
                api,
                path,
                upload,
                blob_url,
                AzureAuth::Sas(sas),
                named.as_deref(),
            ),
            Self::AzureBearer {
                blob_url,
                access_token,
            } => azure(
                api,
                path,
                upload,
                blob_url,
                AzureAuth::Bearer(access_token),
                named.as_deref(),
            ),
            Self::Github {
                owner,
                repo,
                branch,
                path: remote_path,
                token,
                allow_public,
            } => {
                let remote_path = if let Some(name) = &named {
                    let (base, filename) =
                        remote_path.rsplit_once('/').unwrap_or(("", remote_path));
                    ensure!(
                        !filename.is_empty() && filename != name,
                        "Informe um caminho de backup global distinto do arquivo por projeto."
                    );
                    if base.is_empty() {
                        name.clone()
                    } else {
                        format!("{base}/{name}")
                    }
                } else {
                    remote_path.clone()
                };
                github::transfer(
                    api,
                    path,
                    upload,
                    owner,
                    repo,
                    branch,
                    &remote_path,
                    token,
                    *allow_public,
                )
            }
            Self::Drive {
                folder_id,
                access_token,
            } => drive::transfer(api, path, upload, folder_id, access_token, drive_name),
            Self::DriveOAuth {
                folder_id,
                client_id,
                client_secret,
                refresh_token,
            } => {
                let token = drive::refresh(api, client_id, client_secret, refresh_token)?;
                drive::transfer(api, path, upload, folder_id, &token, drive_name)
            }
        }
    }
}

struct Api {
    client: Client,
    #[cfg(test)]
    mock: Option<Url>,
}

impl Api {
    fn new() -> Result<Self> {
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(600))
            .user_agent(concat!("Hub-de-Projetos/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|_| anyhow::anyhow!("Falha ao preparar o cliente HTTPS."))?;
        Ok(Self {
            client,
            #[cfg(test)]
            mock: None,
        })
    }

    fn request(&self, method: Method, url: Url) -> RequestBuilder {
        #[cfg(test)]
        let url = match &self.mock {
            Some(mock) => {
                let mut out = mock.clone();
                out.set_path(url.path());
                out.set_query(url.query());
                out
            }
            None => url,
        };
        self.client.request(method, url)
    }
}

// Erros do cliente HTTP podem carregar a URL inteira, inclusive SAS e sessões de upload.
fn send(request: RequestBuilder) -> Result<Response> {
    request.send().map_err(|e| {
        if e.is_timeout() {
            anyhow::anyhow!("O provedor demorou a responder. Tente novamente.")
        } else {
            anyhow::anyhow!("Falha na comunicação HTTPS. Confira a conexão e tente novamente.")
        }
    })
}

fn read_request(request: RequestBuilder) -> Result<Response> {
    for attempt in 0..2 {
        let copy = request
            .try_clone()
            .context("Falha ao preparar a consulta.")?;
        match send(copy) {
            Ok(response)
                if !matches!(
                    response.status().as_u16(),
                    408 | 429 | 500 | 502 | 503 | 504
                ) =>
            {
                return Ok(response);
            }
            Ok(response) if response.headers().contains_key("Retry-After") => {
                let delay = response
                    .headers()
                    .get("Retry-After")
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| value.parse::<u64>().ok());
                match delay {
                    Some(seconds @ 0..=2) => std::thread::sleep(Duration::from_secs(seconds)),
                    _ => return Ok(response),
                }
            }
            Ok(_) | Err(_) => std::thread::sleep(Duration::from_millis(250 << attempt)),
        }
    }
    send(request)
}

fn strong_tag(tag: &str) -> Result<&str> {
    ensure!(
        tag.len() >= 2
            && tag.starts_with('"')
            && tag.ends_with('"')
            && tag[1..tag.len() - 1]
                .bytes()
                .all(|b| b == b'!' || (0x23..=0x7e).contains(&b)),
        "O provedor não forneceu uma versão forte para uma atualização segura."
    );
    Ok(tag)
}

fn checked(response: Response) -> Result<Response> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let detail = match status.as_u16() {
        400 => "Confira os dados do destino e as credenciais.",
        401 | 403 => "Confira a validade da credencial e as permissões de acesso.",
        404 => "O destino ou o arquivo de backup não foi encontrado.",
        409 | 412 => "O backup remoto mudou. Confira a versão remota e tente de novo.",
        413 => "O arquivo ultrapassa o limite do provedor.",
        422 => "Confira o repositório, a branch e o caminho do arquivo.",
        429 => "Limite temporário de requisições. Aguarde e tente novamente.",
        500..=599 => "Serviço temporariamente indisponível. Tente novamente.",
        _ => "O provedor recusou a operação.",
    };
    bail!("HTTP {}. {detail}", status.as_u16())
}

fn json<T: DeserializeOwned>(response: Response) -> Result<T> {
    serde_json::from_reader(checked(response)?.take(3 * 1024 * 1024))
        .map_err(|_| anyhow::anyhow!("Resposta inesperada do provedor."))
}

fn snapshot(path: &Path, cap: u64) -> Result<(File, u64)> {
    let file = File::open(path).context("Não foi possível abrir a cópia local.")?;
    let size = file.metadata()?.len();
    ensure!(
        size > 0 && size <= cap,
        "O backup deve ter entre 1 byte e {} MiB.",
        cap / (1024 * 1024)
    );
    Ok((file, size))
}

fn save(response: Response, path: &Path, cap: u64) -> Result<()> {
    let response = checked(response)?;
    let declared = response.content_length();
    ensure!(
        declared.is_none_or(|size| size <= cap),
        "O backup remoto excede o limite de tamanho."
    );
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut out = tempfile::NamedTempFile::new_in(parent)
        .context("Falha ao abrir um arquivo temporário para restauração.")?;
    let bytes = io::copy(&mut response.take(cap + 1), &mut out)
        .map_err(|_| anyhow::anyhow!("O download foi interrompido. Tente novamente."))?;
    ensure!(
        bytes > 0 && bytes <= cap && declared.is_none_or(|n| n == bytes),
        "O backup remoto está vazio, incompleto ou excede o limite."
    );
    out.as_file().sync_all()?;
    out.persist(path)
        .map_err(|_| anyhow::anyhow!("Não foi possível concluir a gravação do backup local."))?;
    Ok(())
}

#[derive(Clone, Copy)]
enum AzureAuth<'a> {
    Sas(&'a str),
    Bearer(&'a str),
}

impl AzureAuth<'_> {
    fn request(self, api: &Api, url: &Url, method: Method) -> RequestBuilder {
        let request = api
            .request(method, url.clone())
            .header("x-ms-version", "2023-11-03");
        match self {
            Self::Sas(_) => request,
            Self::Bearer(token) => request.bearer_auth(token).header(
                "x-ms-date",
                chrono::Utc::now()
                    .format("%a, %d %b %Y %H:%M:%S GMT")
                    .to_string(),
            ),
        }
    }
}

fn azure(
    api: &Api,
    path: &Path,
    upload: bool,
    blob: &str,
    auth: AzureAuth<'_>,
    named: Option<&str>,
) -> Result<()> {
    let url = azure_url(blob, auth, named)?;
    let request = |method| auth.request(api, &url, method);
    if !upload {
        return save(read_request(request(Method::GET))?, path, MAX_BACKUP);
    }
    let (file, size) = snapshot(path, MAX_BACKUP)?;
    let previous = read_request(request(Method::HEAD))?;
    let write = request(Method::PUT)
        .header("x-ms-blob-type", "BlockBlob")
        .header("Content-Type", MIME);
    let write = if previous.status() == StatusCode::NOT_FOUND {
        write.header(IF_NONE_MATCH, "*")
    } else {
        let previous = checked(previous)?;
        write.header(
            IF_MATCH,
            previous
                .headers()
                .get(ETAG)
                .context("O blob não forneceu a versão para uma atualização segura.")?
                .clone(),
        )
    };
    checked(send(write.header("Content-Length", size).body(file))?)?;
    Ok(())
}

fn azure_url(blob: &str, auth: AzureAuth<'_>, named: Option<&str>) -> Result<Url> {
    let mut url = Url::parse(blob.trim()).map_err(|_| anyhow::anyhow!("URL do blob inválida."))?;
    let account = url
        .host_str()
        .and_then(|s| s.strip_suffix(".blob.core.windows.net"))
        .unwrap_or("");
    let valid_path = url.path_segments().is_some_and(|s| {
        let parts: Vec<_> = s.collect();
        parts.len() >= 2 && parts.iter().all(|part| !part.is_empty())
    });
    ensure!(
        url.scheme() == "https"
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && valid_path
            && (3..=24).contains(&account.len())
            && account
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()),
        "Use a URL HTTPS do blob no Azure, incluindo contêiner e arquivo, sem parâmetros."
    );
    if let AzureAuth::Sas(sas) = auth {
        url.set_query(Some(sas.trim().trim_start_matches('?')));
        ensure!(
            url.query_pairs().any(|(k, v)| k == "sig" && !v.is_empty())
                && !url.query_pairs().any(|(k, _)| matches!(
                    k.as_ref(),
                    "comp" | "restype" | "snapshot" | "versionid"
                )),
            "Informe um SAS de leitura e gravação para o blob."
        );
    }
    if let Some(name) = named {
        ensure!(
            !url.query_pairs()
                .any(|(k, v)| k == "sr" && v != "c" && v != "d"),
            "Este recurso grava um blob irmão. Use um SAS de contêiner com acesso de leitura e gravação."
        );
        ensure!(
            url.path_segments().and_then(|mut s| s.next_back()) != Some(name),
            "A URL global deve ser distinta do blob do projeto."
        );
        url.path_segments_mut().unwrap().pop().push(name);
    }
    Ok(url)
}
