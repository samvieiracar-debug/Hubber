use super::*;
use reqwest::header::LOCATION;
use serde::Deserialize;
use serde_json::json;

const FILES: &str = "https://www.googleapis.com/drive/v3/files";
const UPLOADS: &str = "https://www.googleapis.com/upload/drive/v3/files";
const FOLDER: &str = "application/vnd.google-apps.folder";

#[derive(Deserialize)]
struct Token {
    access_token: String,
}

pub(super) fn refresh(
    api: &Api,
    client_id: &str,
    client_secret: &str,
    refresh_token: &str,
) -> Result<String> {
    ensure!(
        !client_id.is_empty() && !refresh_token.is_empty(),
        "Reconecte a conta Google para renovar a autorização."
    );
    let mut fields = vec![
        ("grant_type", "refresh_token"),
        ("client_id", client_id),
        ("refresh_token", refresh_token),
    ];
    if !client_secret.is_empty() {
        fields.push(("client_secret", client_secret));
    }
    let request = api
        .request(
            Method::POST,
            Url::parse("https://oauth2.googleapis.com/token")?,
        )
        .form(&fields);
    let data: Token = json(send(request)?)
        .context("Falha ao renovar a autorização do Google Drive. Reconecte a conta.")?;
    ensure!(
        !data.access_token.is_empty(),
        "O Google não retornou uma autorização de acesso."
    );
    Ok(data.access_token)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Folder {
    pub(super) id: String,
    mime_type: String,
    drive_id: Option<String>,
    #[serde(default)]
    trashed: bool,
    #[serde(default)]
    capabilities: FolderCapabilities,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FolderCapabilities {
    #[serde(default)]
    can_add_children: bool,
}

pub(super) fn writable_folder(api: &Api, id: &str, token: &str) -> Result<()> {
    let folder = folder(api, id, token)?;
    ensure!(
        !folder.trashed && folder.capabilities.can_add_children,
        "A conta precisa poder criar arquivos nesta pasta do Drive."
    );
    Ok(())
}
#[derive(Deserialize)]
struct DriveFile {
    id: String,
    #[serde(default)]
    properties: serde_json::Value,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    files: Vec<DriveFile>,
    next_page_token: Option<String>,
    #[serde(default)]
    incomplete_search: bool,
}

fn valid_id(id: &str) -> bool {
    (1..=512).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub(super) fn file_url(base: &str, id: &str) -> Result<Url> {
    ensure!(
        valid_id(id),
        "Identificador de arquivo ou pasta do Drive inválido."
    );
    let mut url = Url::parse(base)?;
    url.path_segments_mut().unwrap().push(id);
    Ok(url)
}

fn google_url(url: &Url, upload: bool) -> bool {
    let host = url.host_str().unwrap_or("");
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && if upload {
            matches!(host, "www.googleapis.com" | "content.googleapis.com")
                && url.path().starts_with("/upload/drive/")
        } else {
            host == "drive.usercontent.google.com"
                || host == "googleusercontent.com"
                || host.ends_with(".googleusercontent.com")
        }
}

pub(super) fn find(
    api: &Api,
    folder: &Folder,
    name: &str,
    marker: &str,
    token: &str,
) -> Result<Option<String>> {
    let mut url = Url::parse(FILES)?;
    ensure!(
        valid_id(&folder.id),
        "O Google retornou um identificador de pasta inválido."
    );
    url.query_pairs_mut()
        .append_pair(
            "q",
            &format!(
                "'{}' in parents and trashed = false and name = '{}'",
                folder.id, name
            ),
        )
        .append_pair(
            "fields",
            "nextPageToken,incompleteSearch,files(id,properties)",
        )
        .append_pair("pageSize", "100")
        .append_pair("supportsAllDrives", "true")
        .append_pair("includeItemsFromAllDrives", "true");
    if let Some(drive_id) = &folder.drive_id {
        url.query_pairs_mut()
            .append_pair("corpora", "drive")
            .append_pair("driveId", drive_id);
    }
    let mut found = None;
    let mut token_page: Option<String> = None;
    loop {
        let mut cursor = url.clone();
        if let Some(cursor_value) = token_page.as_deref() {
            cursor
                .query_pairs_mut()
                .append_pair("pageToken", cursor_value);
        }
        let page: Page = json(read_request(
            api.request(Method::GET, cursor).bearer_auth(token),
        )?)?;
        ensure!(
            !page.incomplete_search,
            "O Drive retornou uma busca incompleta. Tente novamente."
        );
        for file in page.files {
            ensure!(
                found.is_none(),
                "Há cópias com o mesmo nome no Drive. Mova ou renomeie as duplicadas antes de continuar."
            );
            ensure!(
                file.properties.get("hubBackup").and_then(|p| p.as_str()) == Some(marker),
                "Já existe um arquivo de outro aplicativo com o nome reservado para o backup. Escolha outra pasta no Drive."
            );
            ensure!(
                valid_id(&file.id),
                "O Google retornou um identificador de arquivo inválido."
            );
            found = Some(file.id);
        }
        match page.next_page_token {
            None => return Ok(found),
            Some(next) if Some(&next) != token_page.as_ref() && !next.is_empty() => {
                token_page = Some(next)
            }
            _ => bail!("O Drive não concluiu a consulta à pasta. Tente novamente."),
        }
    }
}

pub(super) fn folder(api: &Api, folder_id: &str, token: &str) -> Result<Folder> {
    ensure!(
        !token.trim().is_empty(),
        "Conecte sua conta do Google Drive."
    );
    let token = token.trim();
    let mut folder_url = file_url(FILES, folder_id.trim())?;
    folder_url
        .query_pairs_mut()
        .append_pair(
            "fields",
            "id,mimeType,driveId,trashed,capabilities(canAddChildren)",
        )
        .append_pair("supportsAllDrives", "true");
    let folder: Folder = json(read_request(
        api.request(Method::GET, folder_url).bearer_auth(token),
    )?)?;
    ensure!(
        folder.mime_type == FOLDER,
        "O destino no Google Drive deve ser uma pasta."
    );
    Ok(folder)
}

pub(super) fn transfer(
    api: &Api,
    path: &Path,
    upload: bool,
    folder_id: &str,
    token: &str,
    name: &str,
) -> Result<()> {
    let token = token.trim();
    let folder = folder(api, folder_id, token)?;
    let existing = find(api, &folder, name, "sqlite-v1", token)?;
    if !upload {
        let mut url = file_url(
            FILES,
            &existing.context("Nenhum backup encontrado nessa pasta do Google Drive.")?,
        )?;
        url.query_pairs_mut()
            .append_pair("alt", "media")
            .append_pair("supportsAllDrives", "true");
        let mut response = read_request(api.request(Method::GET, url).bearer_auth(token))?;
        for _ in 0..3 {
            if !response.status().is_redirection() {
                break;
            }
            let next = location(&response)?;
            ensure!(
                google_url(&next, false),
                "O Google informou um destino de download inesperado."
            );
            response = read_request(api.request(Method::GET, next))?;
        }
        return save(response, path, MAX_BACKUP);
    }

    let (file, len) = snapshot(path, MAX_BACKUP)?;
    let (method, mut url, meta) = match existing.as_deref() {
        Some(id) => (
            Method::PUT,
            file_url("https://www.googleapis.com/upload/drive/v2/files", id)?,
            json!({}),
        ),
        None => (
            Method::POST,
            Url::parse(UPLOADS)?,
            json!({"name":name, "parents":[folder.id], "properties":{"hubBackup":"sqlite-v1"}}),
        ),
    };
    url.query_pairs_mut()
        .append_pair("uploadType", "resumable")
        .append_pair("supportsAllDrives", "true");
    let mut start = api
        .request(method, url)
        .bearer_auth(token)
        .header("X-Upload-Content-Type", MIME)
        .header("X-Upload-Content-Length", len)
        .json(&meta);
    let etag = existing
        .as_deref()
        .map(|id| file_etag(api, id, token))
        .transpose()?;
    if let Some(tag) = etag.as_deref() {
        start = start.header(IF_MATCH, tag);
    }
    let session = location(&checked(send(start)?)?)?;
    ensure!(
        google_url(&session, true),
        "O Google informou um destino de envio inesperado."
    );
    let mut write = api
        .request(Method::PUT, session)
        .bearer_auth(token)
        .header("Content-Type", MIME)
        .header("Content-Length", len)
        .body(file);
    if let Some(tag) = etag {
        write = write.header(IF_MATCH, tag);
    }
    checked(send(write)?)?;
    Ok(())
}

pub(super) fn file_etag(api: &Api, id: &str, token: &str) -> Result<String> {
    // A API v2 expõe o ETag do arquivo no recurso File inclusive em consultas com fields.
    let mut url = file_url("https://www.googleapis.com/drive/v2/files", id)?;
    url.query_pairs_mut()
        .append_pair("fields", "etag")
        .append_pair("supportsAllDrives", "true");
    #[derive(Deserialize)]
    struct Version {
        etag: String,
    }
    let data: Version = super::json(read_request(
        api.request(Method::GET, url).bearer_auth(token),
    )?)?;
    Ok(strong_tag(&data.etag)?.to_owned())
}

fn location(response: &Response) -> Result<Url> {
    response
        .headers()
        .get(LOCATION)
        .and_then(|val| val.to_str().ok())
        .and_then(|url| Url::parse(url).ok())
        .context("O Google não informou um endereço válido para a transferência.")
}
