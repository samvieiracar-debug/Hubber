use crate::cloud::GoogleKey;
use anyhow::{Context, Result, ensure};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::{path::Path, time::Duration};

#[derive(Clone, Deserialize, Serialize)]
pub struct DesktopClient {
    pub client_id: String,
    pub client_secret: String,
}
impl DesktopClient {
    pub(crate) fn from_fields(id: &str, secret: &str) -> Result<Self> {
        let client = Self {
            client_id: id.trim().to_owned(),
            client_secret: secret.trim().to_owned(),
        };
        client.validate()?;
        Ok(client)
    }

    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            self.client_id.len() <= 512
                && self
                    .client_id
                    .strip_suffix(".apps.googleusercontent.com")
                    .is_some_and(|prefix| !prefix.is_empty()
                        && prefix
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b'_'))),
            "Informe o Client ID de um cliente OAuth para computador do Google Cloud."
        );
        ensure!(
            !self.client_secret.is_empty()
                && self.client_secret.len() <= 4096
                && !self
                    .client_secret
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control()),
            "Informe o Client Secret correspondente ao cliente OAuth."
        );
        Ok(())
    }
}
#[derive(Deserialize)]
struct Credentials {
    installed: DesktopClient,
}
#[derive(Deserialize)]
struct Token {
    refresh_token: String,
}

pub fn import_client(file: &Path) -> Result<DesktopClient> {
    ensure!(
        file.metadata()?.len() <= 64 * 1024,
        "Escolha o JSON do cliente OAuth de aplicativo desktop."
    );
    let client: Credentials = serde_json::from_reader(std::fs::File::open(file)?)
        .context("Escolha o JSON do cliente OAuth do tipo aplicativo desktop no Google Cloud.")?;
    let client = client.installed;
    client.validate()?;
    Ok(client)
}

pub fn authorize(client: DesktopClient) -> Result<(String, GoogleKey)> {
    authorize_with(
        client,
        |url| crate::cloud_oauth::browser_code(url, false),
        "https://oauth2.googleapis.com/token",
    )
}

fn authorize_with(
    client: DesktopClient,
    open: impl FnOnce(Url) -> Result<(String, String, String)>,
    token_url: &str,
) -> Result<(String, GoogleKey)> {
    client.validate()?;
    let mut endpoint = Url::parse("https://accounts.google.com/o/oauth2/v2/auth")?;
    endpoint.query_pairs_mut().extend_pairs([
        ("client_id", client.client_id.as_str()),
        ("response_type", "code"),
        ("scope", "https://www.googleapis.com/auth/drive.file"),
        ("access_type", "offline"),
        ("prompt", "select_account consent"),
    ]);
    let (code, redirect, verifier) = open(endpoint)?;
    let http = reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()?;
    let response = http
        .post(token_url)
        .form(&[
            ("client_id", client.client_id.as_str()),
            ("client_secret", &client.client_secret),
            ("code", &code),
            ("redirect_uri", &redirect),
            ("code_verifier", &verifier),
            ("grant_type", "authorization_code"),
        ])
        .send()
        .map_err(|_| anyhow::anyhow!("Falha de rede na autorização do Google."))?;
    ensure!(
        response.status().is_success(),
        "O Google recusou a autorização. Confira o cliente desktop e tente novamente."
    );
    let token: Token = response
        .json()
        .context("O Google não forneceu acesso offline. Autorize novamente.")?;
    ensure!(
        !token.refresh_token.trim().is_empty(),
        "O Google não forneceu acesso offline. Autorize novamente."
    );
    Ok((
        client.client_id,
        GoogleKey {
            client_secret: client.client_secret,
            refresh_token: token.refresh_token,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
    };

    #[test]
    fn google_sign_in_opens_consent_and_exchanges_code_for_offline_drive_access() -> Result<()> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let token_url = format!("http://{}/token", listener.local_addr()?);
        let client = DesktopClient {
            client_id: "example.apps.googleusercontent.com".into(),
            client_secret: "test-desktop".into(),
        };
        let responder = std::thread::spawn(move || -> Result<String> {
            let (mut stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(5)))?;
            let mut reader = BufReader::new(&stream);
            let mut length = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line)? == 0 || line == "\r\n" {
                    break;
                }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse()?;
                }
            }
            let mut payload = vec![0; length];
            reader.read_exact(&mut payload)?;
            let body = r#"{"refresh_token":"test-offline"}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            )?;
            Ok(String::from_utf8(payload)?)
        });
        let (id, key) = authorize_with(
            client,
            |url| {
                assert_eq!(url.host_str(), Some("accounts.google.com"));
                assert_eq!(url.path(), "/o/oauth2/v2/auth");
                assert!(!url.query_pairs().any(|(k, _)| k == "client_secret"));
                assert!(url.query_pairs().any(|(k,v)| k=="client_id" && v=="example.apps.googleusercontent.com"));
                assert!(url.query_pairs().any(
                    |(k, v)| k == "scope" && v == "https://www.googleapis.com/auth/drive.file"
                ));
                assert!(
                    url.query_pairs()
                        .any(|(k, v)| k == "access_type" && v == "offline")
                );
                Ok((
                    "test-code".into(),
                    "http://127.0.0.1:33445/".into(),
                    "test-verifier".into(),
                ))
            },
            &token_url,
        )?;
        let request = responder.join().unwrap()?;
        assert!(
            request.contains("code_verifier=test-verifier") && request.contains("code=test-code")
        );
        assert!(request.contains("client_secret=test-desktop"));
        assert_eq!(id, "example.apps.googleusercontent.com");
        assert_eq!(key.refresh_token, "test-offline");
        Ok(())
    }
}
