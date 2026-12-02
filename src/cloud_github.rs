use super::*;
use base64::{engine::general_purpose::STANDARD, write::EncoderWriter};
use serde::Deserialize;
use std::io::{Seek, Write};

const CAP: u64 = 100_000_000;

#[derive(Deserialize)]
struct Repository {
    private: bool,
    visibility: Option<String>,
    full_name: Option<String>,
}

impl Repository {
    fn visibility(&self) -> Option<GithubVisibility> {
        match (self.private, self.visibility.as_deref()) {
            (true, Some("private") | None) => Some(GithubVisibility::Private),
            (false, Some("public")) => Some(GithubVisibility::Public),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
struct ListedRepository {
    #[serde(flatten)]
    repository: Repository,
    archived: bool,
    disabled: bool,
    permissions: Option<RepoPermissions>,
    owner: RepoOwner,
    name: String,
    default_branch: String,
}

impl ListedRepository {
    fn into_writable(self, filter: GithubVisibility) -> Option<GithubRepo> {
        let actual = self.repository.visibility()?;
        if (filter != GithubVisibility::All && filter != actual)
            || self.archived
            || self.disabled
            || !self.permissions.is_some_and(|p| p.push)
        {
            return None;
        }
        Some(GithubRepo {
            owner: self.owner.login,
            name: self.name,
            branch: self.default_branch,
            private: self.repository.private,
        })
    }
}

#[derive(Deserialize)]
struct RepoPermissions {
    push: bool,
}

#[derive(Deserialize)]
struct RepoOwner {
    login: String,
}

pub(super) fn repositories(
    api: &Api,
    token: &str,
    page: u32,
    visibility: GithubVisibility,
) -> Result<GithubRepos> {
    ensure!(page > 0, "Página de repositórios inválida.");
    let mut url = Url::parse("https://api.github.com/user/repos")?;
    url.query_pairs_mut()
        .append_pair(
            "visibility",
            match visibility {
                GithubVisibility::Private => "private",
                GithubVisibility::Public => "public",
                GithubVisibility::All => "all",
            },
        )
        .append_pair("affiliation", "owner,collaborator,organization_member")
        .append_pair("sort", "full_name")
        .append_pair("direction", "asc")
        .append_pair("per_page", "50")
        .append_pair("page", &page.to_string());
    let response = checked(send(
        request(api, Method::GET, url, "application/vnd.github+json", token)
            .timeout(Duration::from_secs(20)),
    )?)?;
    // GitHub numbers these pages consecutively. Keep authenticated requests on the fixed API origin.
    let has_next = response
        .headers()
        .get_all(reqwest::header::LINK)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|link| {
            link.split(';')
                .skip(1)
                .any(|param| param.trim() == "rel=\"next\"")
        });
    let repos: Vec<ListedRepository> = json(response)?;
    let items = repos
        .into_iter()
        .filter_map(|r| r.into_writable(visibility))
        .collect();
    Ok(GithubRepos {
        items,
        next_page: if has_next { page.checked_add(1) } else { None },
    })
}

pub(super) fn project_repository(
    api: &Api,
    token: &str,
    owner: &str,
    repo: &str,
) -> Result<GithubRepo> {
    let url = repository_url(owner, repo)?;
    let data: ListedRepository = json(send(
        request(api, Method::GET, url, "application/vnd.github+json", token)
            .timeout(Duration::from_secs(20)),
    )?)?;
    ensure!(
        data.owner.login.eq_ignore_ascii_case(owner) && data.name.eq_ignore_ascii_case(repo),
        "O repositório GitHub mudou. Selecione o destino novamente."
    );
    data.into_writable(GithubVisibility::All)
        .context("Escolha um repositório público ou privado ativo em que a conta possa gravar.")
}

fn repository_url(owner: &str, repo: &str) -> Result<Url> {
    for name in [owner, repo] {
        ensure!(
            !name.is_empty()
                && name != "."
                && name != ".."
                && name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)),
            "Informe um proprietário e um nome de repositório válidos no GitHub."
        );
    }
    let mut url = Url::parse("https://api.github.com/repos/")?;
    url.path_segments_mut()
        .unwrap()
        .pop_if_empty()
        .extend([owner, repo]);
    Ok(url)
}

#[derive(Deserialize)]
struct Existing {
    sha: String,
    #[serde(rename = "type")]
    kind: String,
}

pub(super) fn transfer(
    api: &Api,
    path: &Path,
    upload: bool,
    owner: &str,
    repo: &str,
    branch: &str,
    remote_path: &str,
    token: &str,
    allow_public: bool,
) -> Result<()> {
    let (contents, read_url) = urls(api, owner, repo, branch, remote_path, token, allow_public)?;
    let make = |method, url, media: &str| request(api, method, url, media, token);
    if !upload {
        return save(
            read_request(make(
                Method::GET,
                read_url,
                "application/vnd.github.raw+json",
            ))?,
            path,
            CAP,
        );
    }
    upload_file(path, make, contents, read_url, branch)
}

pub(super) fn request(
    api: &Api,
    method: Method,
    url: Url,
    media: &str,
    token: &str,
) -> RequestBuilder {
    api.request(method, url)
        .bearer_auth(token.trim())
        .header("Accept", media)
        .header("X-GitHub-Api-Version", "2022-11-28")
}

pub(super) fn urls(
    api: &Api,
    owner: &str,
    repo: &str,
    branch: &str,
    remote_path: &str,
    token: &str,
    allow_public: bool,
) -> Result<(Url, Url)> {
    let segment = |s: &str| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && !s.contains(['/', '\\'])
            && !s.chars().any(char::is_control)
    };
    ensure!(
        !branch.trim().is_empty() && remote_path.split('/').all(segment),
        "Preencha proprietário, repositório, branch e caminho relativo do arquivo no GitHub."
    );
    ensure!(!token.trim().is_empty(), "Informe o token do GitHub.");
    let repository = repository_url(owner, repo)?;
    let data: Repository = json(read_request(request(
        api,
        Method::GET,
        repository.clone(),
        "application/vnd.github+json",
        token,
    ))?)?;
    match data.visibility() {
        Some(GithubVisibility::Private) => {}
        Some(GithubVisibility::Public) => {
            ensure!(
                allow_public,
                "O repositório é público. Confirme este destino em Configurações → Nuvem antes de usá-lo."
            );
            ensure!(
                data.full_name
                    .as_deref()
                    .is_some_and(|slug| slug.eq_ignore_ascii_case(&format!("{owner}/{repo}"))),
                "O repositório retornado pelo GitHub mudou. Confira o destino público."
            );
        }
        _ => bail!("A visibilidade deste repositório não foi reconhecida como pública ou privada."),
    }
    let mut contents = repository;
    contents
        .path_segments_mut()
        .unwrap()
        .push("contents")
        .extend(remote_path.split('/'));
    let mut read_url = contents.clone();
    read_url.query_pairs_mut().append_pair("ref", branch);
    Ok((contents, read_url))
}

fn upload_file(
    path: &Path,
    make: impl Fn(Method, Url, &str) -> RequestBuilder,
    contents: Url,
    read_url: Url,
    branch: &str,
) -> Result<()> {
    let (file, _) = snapshot(path, CAP)?;
    let previous = read_request(make(
        Method::GET,
        read_url,
        "application/vnd.github.object+json",
    ))?;
    let old_sha = if previous.status() == StatusCode::NOT_FOUND {
        None
    } else {
        let previous: Existing = json(previous)?;
        ensure!(
            previous.kind == "file" && !previous.sha.is_empty(),
            "O caminho de backup do GitHub deve apontar para um arquivo."
        );
        Some(previous.sha)
    };
    let request = make(Method::PUT, contents, "application/vnd.github+json");
    let write = encoded_request(
        request,
        file,
        "Backup do Hub de Projetos",
        branch,
        old_sha.as_deref(),
    )?;
    checked(send(write)?)?;
    Ok(())
}

pub(super) fn encoded_request(
    request: RequestBuilder,
    mut source: impl Read,
    message: &str,
    branch: &str,
    sha: Option<&str>,
) -> Result<RequestBuilder> {
    // A API de Contents pede JSON em base64. Construir o corpo em disco limita a memória ao buffer de cópia.
    let mut body = tempfile::tempfile().context("Falha ao preparar o envio ao GitHub.")?;
    body.write_all(br#"{"message":"#)?;
    serde_json::to_writer(&mut body, message)?;
    body.write_all(br#","branch":"#)?;
    serde_json::to_writer(&mut body, branch)?;
    if let Some(sha) = sha {
        body.write_all(br#","sha":"#)?;
        serde_json::to_writer(&mut body, &sha)?;
    }
    body.write_all(b",\"content\":\"")?;
    {
        let mut encoded = EncoderWriter::new(&mut body, &STANDARD);
        io::copy(&mut source, &mut encoded)?;
        encoded.finish()?;
    }
    body.write_all(b"\"}")?;
    let len = body.stream_position()?;
    body.rewind()?;
    Ok(request
        .header("Content-Type", "application/json")
        .header("Content-Length", len)
        .body(body))
}
