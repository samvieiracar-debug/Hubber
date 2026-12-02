use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    time::{Duration, Instant},
};
use uuid::Uuid;

#[path = "github_browser.rs"]
mod github;
pub use github::{forget_github, github_login, github_token, is_github_login, valid_github_marker};

const SCOPE: &str = "https://storage.azure.com/user_impersonation offline_access";
const AZURE_PREFIX: &str = "hub-entra-v1:";

#[cfg(windows)]
fn launch(url: &Url) -> Result<()> {
    use std::ptr::null;
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: isize,
            op: *const u16,
            file: *const u16,
            args: *const u16,
            dir: *const u16,
            show: i32,
        ) -> isize;
    }
    let open: Vec<_> = "open".encode_utf16().chain([0]).collect();
    let url: Vec<_> = url.as_str().encode_utf16().chain([0]).collect();
    // Both strings stay alive throughout this call. The default browser is selected by Windows.
    let result = unsafe { ShellExecuteW(0, open.as_ptr(), url.as_ptr(), null(), null(), 1) };
    ensure!(
        result > 32,
        "O Windows não conseguiu abrir o navegador padrão."
    );
    Ok(())
}

#[cfg(not(windows))]
fn launch(url: &Url) -> Result<()> {
    std::process::Command::new("xdg-open")
        .arg(url.as_str())
        .spawn()?;
    Ok(())
}

fn authorized_endpoint(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && match url.host_str() {
            Some("accounts.google.com") => url.path() == "/o/oauth2/v2/auth",
            Some("login.microsoftonline.com") => url
                .path()
                .strip_prefix('/')
                .and_then(|path| path.strip_suffix("/oauth2/v2.0/authorize"))
                .is_some_and(|tenant| {
                    tenant == "organizations"
                        || Uuid::parse_str(tenant).is_ok_and(|id| id.to_string() == tenant)
                }),
            _ => false,
        }
}

fn ms_endpoint(tenant: Option<Uuid>, action: &str) -> String {
    let authority = tenant
        .map(|t| t.to_string())
        .unwrap_or_else(|| "organizations".into());
    format!("https://login.microsoftonline.com/{authority}/oauth2/v2.0/{action}")
}

pub fn browser_code(endpoint: Url, localhost: bool) -> Result<(String, String, String)> {
    code_with(endpoint, localhost, launch, Duration::from_secs(180))
}

fn code_with(
    mut endpoint: Url,
    localhost: bool,
    open: impl FnOnce(&Url) -> Result<()>,
    timeout: Duration,
) -> Result<(String, String, String)> {
    ensure!(
        authorized_endpoint(&endpoint),
        "Endereço de autorização desconhecido."
    );
    let listener =
        TcpListener::bind(("127.0.0.1", 0)).context("Abrir retorno local da autorização")?;
    let host = if localhost { "localhost" } else { "127.0.0.1" };
    let redirect = format!("http://{host}:{}/", listener.local_addr()?.port());
    let state = Uuid::new_v4().simple().to_string();
    let mut random = [0; 32];
    getrandom::fill(&mut random).map_err(|_| anyhow::anyhow!("Falha ao preparar autenticação."))?;
    let verifier = URL_SAFE_NO_PAD.encode(random);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    endpoint.query_pairs_mut().extend_pairs([
        ("redirect_uri", redirect.as_str()),
        ("state", &state),
        ("code_challenge_method", "S256"),
        ("code_challenge", &challenge),
    ]);
    listener.set_nonblocking(true)?;
    open(&endpoint)?;
    let deadline = Instant::now() + timeout;
    let redirect_url = Url::parse(&redirect)?;
    while Instant::now() < deadline {
        let (mut stream, _) = match listener.accept() {
            Ok(pair) => pair,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(80));
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        stream.set_write_timeout(Some(Duration::from_secs(2)))?;
        let mut line = String::new();
        if BufReader::new((&stream).take(8192))
            .read_line(&mut line)
            .is_err()
        {
            continue;
        }
        let mut parts = line.split_whitespace();
        if parts.next() != Some("GET") {
            continue;
        }
        let Some(path) = parts.next().filter(|p| p.starts_with("/?")) else {
            continue;
        };
        let Ok(url) = redirect_url.join(path) else {
            continue;
        };
        let find = |name: &str| {
            url.query_pairs()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.into_owned())
        };
        if find("state").as_deref() != Some(&state) {
            continue;
        }
        let _=stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\nVolte ao Hub de Projetos. Voce pode fechar esta janela.");
        if find("error").is_some() {
            bail!("A autorização foi cancelada ou recusada pelo provedor.");
        }
        let code = find("code")
            .filter(|v| !v.is_empty())
            .context("O provedor não retornou o código de autorização.")?;
        return Ok((code, redirect, verifier));
    }
    bail!("O tempo para autorizar a conta terminou. Tente entrar novamente.")
}

#[derive(Serialize, Deserialize)]
struct Entra {
    client: Uuid,
    refresh: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tenant: Option<Uuid>,
}

#[derive(Deserialize)]
struct Token {
    token_type: String,
    access_token: String,
    refresh_token: Option<String>,
}

fn exchange(url: &str, fields: &[(&str, &str)]) -> Result<Token> {
    let http = reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()?;
    let response = http
        .post(url)
        .form(fields)
        .send()
        .map_err(|_| anyhow::anyhow!("Falha de rede ao contatar a Microsoft."))?;
    ensure!(
        response.status().is_success(),
        "A Microsoft recusou a autorização (HTTP {}). Conecte a conta novamente.",
        response.status().as_u16()
    );
    let mut bytes = Vec::new();
    response
        .take(128 * 1024 + 1)
        .read_to_end(&mut bytes)
        .context("Ler resposta da Microsoft")?;
    ensure!(
        bytes.len() <= 128 * 1024,
        "Resposta da Microsoft excedeu o limite."
    );
    let result: Token =
        serde_json::from_slice(&bytes).context("Resposta de autorização da Microsoft inválida.")?;
    ensure!(
        result.token_type.eq_ignore_ascii_case("bearer") && !result.access_token.is_empty(),
        "A Microsoft não forneceu um token de acesso."
    );
    Ok(result)
}

fn pack(key: &Entra) -> Result<String> {
    Ok(format!("{AZURE_PREFIX}{}", serde_json::to_string(key)?))
}

pub fn azure_client(secret: &str) -> Option<String> {
    let key: Entra = serde_json::from_str(secret.strip_prefix(AZURE_PREFIX)?).ok()?;
    Some(key.client.to_string())
}

pub fn azure_login(client_id: &str, tenant: &str) -> Result<String> {
    let client = Uuid::parse_str(client_id.trim())
        .context("Informe o ID do aplicativo público registrado no Microsoft Entra.")?;
    ensure!(
        !client.is_nil(),
        "Informe o ID do aplicativo público registrado no Microsoft Entra."
    );
    let tenant = match tenant.trim() {
        "" | "organizations" => None,
        value => {
            let tenant = Uuid::parse_str(value)
                .context("Informe o ID do diretório Microsoft Entra ou deixe o campo vazio.")?;
            ensure!(
                !tenant.is_nil(),
                "ID do diretório Microsoft Entra inválido."
            );
            Some(tenant)
        }
    };
    let id = client.to_string();
    let mut url = Url::parse(&ms_endpoint(tenant, "authorize"))?;
    url.query_pairs_mut().extend_pairs([
        ("client_id", id.as_str()),
        ("response_type", "code"),
        ("response_mode", "query"),
        ("scope", SCOPE),
        ("prompt", "select_account"),
    ]);
    let (code, redirect, verifier) = browser_code(url, true)?;
    let token = exchange(
        &ms_endpoint(tenant, "token"),
        &[
            ("grant_type", "authorization_code"),
            ("client_id", &id),
            ("code", &code),
            ("redirect_uri", &redirect),
            ("code_verifier", &verifier),
            ("scope", SCOPE),
        ],
    )?;
    let refresh = token
        .refresh_token
        .filter(|s| !s.is_empty())
        .context("A Microsoft não concedeu acesso offline. Autorize a conta novamente.")?;
    pack(&Entra {
        client,
        refresh,
        tenant,
    })
}

pub fn azure_token(secret: &str) -> Result<Option<(String, Option<String>)>> {
    refresh_using(secret, |tenant| ms_endpoint(tenant, "token"))
}

fn refresh_using(
    secret: &str,
    endpoint: impl FnOnce(Option<Uuid>) -> String,
) -> Result<Option<(String, Option<String>)>> {
    let Some(json) = secret.strip_prefix(AZURE_PREFIX) else {
        return Ok(None);
    };
    let mut key: Entra = serde_json::from_str(json)
        .context("A autorização Azure salva é inválida. Conecte novamente.")?;
    let id = key.client.to_string();
    let token = exchange(
        &endpoint(key.tenant),
        &[
            ("grant_type", "refresh_token"),
            ("client_id", &id),
            ("refresh_token", &key.refresh),
            ("scope", SCOPE),
        ],
    )?;
    let mut replacement = None;
    if let Some(new) = token
        .refresh_token
        .filter(|s| !s.is_empty() && s != &key.refresh)
    {
        key.refresh = new;
        replacement = Some(pack(&key)?);
    }
    Ok(Some((token.access_token, replacement)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entra_accepts_the_registration_tenant_and_defaults_legacy_credentials_to_organizations()
    -> Result<()> {
        let tenant = Uuid::new_v4();
        for id in [Some(tenant), None] {
            let auth = Url::parse(&ms_endpoint(id, "authorize"))?;
            assert!(authorized_endpoint(&auth));
            let token = Url::parse(&ms_endpoint(id, "token"))?;
            assert_eq!(auth.host_str(), Some("login.microsoftonline.com"));
            assert_eq!(
                auth.path_segments().unwrap().next(),
                token.path_segments().unwrap().next()
            );
        }
        let legacy: Entra =
            serde_json::from_value(serde_json::json!({"client":tenant,"refresh":"example"}))?;
        assert!(legacy.tenant.is_none());
        assert!(ms_endpoint(legacy.tenant, "token").contains("/organizations/"));
        assert!(!authorized_endpoint(&Url::parse(
            "https://login.microsoftonline.com/unrecognized/oauth2/v2.0/authorize"
        )?));
        Ok(())
    }

    #[test]
    fn browser_callback_returns_the_verified_code_redirect_and_pkce_verifier() -> Result<()> {
        let mut observed = String::new();
        let (code, redirect, verifier) = code_with(
            Url::parse(&ms_endpoint(None, "authorize"))?,
            true,
            |url| {
                let pair = |name: &str| {
                    url.query_pairs()
                        .find(|(key, _)| key == name)
                        .unwrap()
                        .1
                        .to_string()
                };
                let redirect = Url::parse(&pair("redirect_uri"))?;
                assert_eq!(redirect.host_str(), Some("localhost"));
                observed = pair("code_challenge");
                assert_eq!(pair("code_challenge_method"), "S256");
                let port = redirect.port().unwrap();
                let state = pair("state");
                for (state, code) in [("other", "ignored"), (state.as_str(), "expected")] {
                    let mut peer = std::net::TcpStream::connect(("127.0.0.1", port))?;
                    write!(
                        peer,
                        "GET /?state={state}&code={code} HTTP/1.1\r\nHost: localhost\r\n\r\n"
                    )?;
                }
                Ok(())
            },
            Duration::from_secs(3),
        )?;
        assert_eq!(code, "expected");
        assert!(redirect.starts_with("http://localhost:"));
        assert_eq!(
            observed,
            URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
        );
        assert!(!authorized_endpoint(&Url::parse(
            "https://accounts.google.com.example.org/o/oauth2/v2/auth"
        )?));
        Ok(())
    }

    #[test]
    fn azure_refresh_persists_rotation_and_redacts_provider_errors() -> Result<()> {
        let record = pack(&Entra {
            client: Uuid::new_v4(),
            refresh: "test-refresh-before".into(),
            tenant: Some(Uuid::new_v4()),
        })?;
        assert!(azure_token("sr=c&sig=fake")?.is_none());
        assert!(azure_client(&record).is_some());
        let server = TcpListener::bind(("127.0.0.1", 0))?;
        let endpoint = format!("http://{}/token", server.local_addr()?);
        let thread = std::thread::spawn(move || -> Result<()> {
            for (status, text) in [
                (
                    "200 OK",
                    r#"{"access_token":"test-bearer","refresh_token":"test-next","token_type":"Bearer"}"#,
                ),
                (
                    "400 Bad Request",
                    r#"{"error":"invalid_grant","error_description":"sensitive-example"}"#,
                ),
            ] {
                let (mut peer, _) = server.accept()?;
                let mut reader = BufReader::new(peer.try_clone()?);
                let mut len = 0;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line)?;
                    if line == "\r\n" {
                        break;
                    }
                    if let Some(size) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        len = size.trim().parse::<usize>()?;
                    }
                }
                let mut body = vec![0; len];
                reader.read_exact(&mut body)?;
                assert!(String::from_utf8(body)?.contains("grant_type=refresh_token"));
                write!(
                    peer,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                    text.len()
                )?;
            }
            Ok(())
        });
        let (access, rotated) = refresh_using(&record, |tenant| {
            assert!(tenant.is_some());
            endpoint.clone()
        })?
        .unwrap();
        assert_eq!(access, "test-bearer");
        let next = rotated.unwrap();
        assert!(next.contains("test-next") && !next.contains("test-refresh-before"));
        let error = refresh_using(&next, |tenant| {
            assert!(tenant.is_some());
            endpoint.clone()
        })
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("400")
                && !error.contains("sensitive-example")
                && !error.contains("test-next")
        );
        thread.join().unwrap()?;
        Ok(())
    }
}
