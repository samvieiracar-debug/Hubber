use crate::cloud::GithubAccount;
use anyhow::{Context, Result, bail, ensure};
use reqwest::{StatusCode, blocking::Client, redirect::Policy};
use std::{
    io::{Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use uuid::Uuid;

const PREFIX: &str = "hub-github-gcm-v1:";
const REQUEST: &[u8] = b"protocol=https\nhost=github.com\n\n";
const PROFILE: &str = "https://api.github.com/user";

fn marker(secret: &str) -> Result<Option<Uuid>> {
    secret
        .strip_prefix(PREFIX)
        .map(|id| {
            Uuid::parse_str(id).context("A conexão GitHub salva é inválida. Entre novamente.")
        })
        .transpose()
}

pub fn is_github_login(secret: &str) -> bool {
    secret.starts_with(PREFIX)
}

pub fn valid_github_marker(secret: &str) -> bool {
    marker(secret)
        .ok()
        .flatten()
        .is_some_and(|id| format!("{PREFIX}{id}") == secret)
}

fn namespace(id: Uuid) -> String {
    format!("HubProjetos-GitHub-{id}")
}

fn executable() -> Result<PathBuf> {
    let programs = ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .chain(std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Programs")));
    for root in programs.filter(|p| p.is_absolute()) {
        for candidate in [
            "Git/mingw64/bin/git-credential-manager.exe",
            "Git/mingw32/bin/git-credential-manager.exe",
            "Git/clangarm64/bin/git-credential-manager.exe",
            "Git Credential Manager/git-credential-manager.exe",
        ] {
            let exe = root.join(candidate);
            if exe.is_file() {
                return Ok(exe);
            }
        }
    }
    bail!(
        "Para entrar pelo navegador, instale Git for Windows com Git Credential Manager. Também é possível informar um token do GitHub."
    )
}

fn prepared(exe: &std::path::Path, id: Uuid, login: bool) -> Result<Command> {
    let mut command = Command::new(exe);
    command.current_dir(
        exe.parent()
            .context("Pasta do Git Credential Manager inválida.")?,
    );
    // Use the official helper's own OAuth registration. Isolate credentials and disable
    // repository/user Git config so a saved URL, login or shell helper cannot take over.
    for (name, _) in std::env::vars_os() {
        let upper = name.to_string_lossy().to_ascii_uppercase();
        if upper.starts_with("GIT_") || upper.starts_with("GCM_") {
            command.env_remove(name);
        }
    }
    command
        .env("GCM_NAMESPACE", namespace(id))
        .env("GCM_CREDENTIAL_STORE", "wincredman")
        .env("GCM_INTERACTIVE", if login { "true" } else { "false" })
        .env("GCM_GITHUB_AUTHMODES", "browser")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "NUL")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_TRACE", "0")
        .env("GCM_TRACE_SECRETS", "0")
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    if login {
        command
            .args([
                "github",
                "login",
                "--browser",
                "--force",
                "--url",
                "https://github.com",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null());
    } else {
        command
            .arg("get")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
    }
    Ok(command)
}

fn run(id: Uuid, login: bool) -> Result<Vec<u8>> {
    let mut child = prepared(&executable()?, id, login)?
        .spawn()
        .context("Abrir o Git Credential Manager")?;
    let output = child.stdout.take().map(|reader| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            reader.take(64 * 1024 + 1).read_to_end(&mut bytes)?;
            Ok::<_, std::io::Error>(bytes)
        })
    });
    if let Some(mut input) = child.stdin.take()
        && input.write_all(REQUEST).is_err()
    {
        let _ = child.kill();
        let _ = child.wait();
        bail!("O Git Credential Manager interrompeu a leitura da conta.");
    }
    let deadline = Instant::now() + Duration::from_secs(if login { 600 } else { 30 });
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(
                status.success(),
                "{}",
                if login {
                    "O Git Credential Manager não concluiu a autorização pelo navegador. Tente entrar novamente."
                } else {
                    "O Git Credential Manager não conseguiu ler a autorização do GitHub no cofre do Windows. Conecte a conta novamente."
                }
            );
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            if login {
                bail!(
                    "O prazo de 10 minutos para autorizar no navegador terminou. Clique em entrar novamente."
                );
            }
            bail!(
                "O cofre do Windows demorou para responder ao Git Credential Manager. Tente conectar novamente."
            );
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    let bytes = match output {
        Some(job) => job
            .join()
            .map_err(|_| anyhow::anyhow!("Falha ao consultar a autorização do GitHub."))??,
        None => Vec::new(),
    };
    ensure!(
        bytes.len() <= 64 * 1024,
        "Resposta inesperada do Git Credential Manager."
    );
    Ok(bytes)
}

struct Credential {
    username: Option<String>,
    token: String,
}

fn valid_login(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn returned_credential(bytes: &[u8]) -> Result<Credential> {
    let response =
        std::str::from_utf8(bytes).context("Resposta inválida do Git Credential Manager.")?;
    let mut token = None;
    let mut username = None;
    for line in response.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key {
            "protocol" => ensure!(
                value == "https",
                "Protocolo de credencial GitHub inesperado."
            ),
            "host" => ensure!(
                value == "github.com",
                "Host de credencial GitHub inesperado."
            ),
            "password" => {
                ensure!(
                    token.is_none(),
                    "Resposta ambígua do Git Credential Manager."
                );
                token = Some(value);
            }
            "username" => {
                ensure!(
                    username.is_none(),
                    "O Git Credential Manager retornou contas ambíguas."
                );
                username = Some(value);
            }
            _ => {}
        }
    }
    let token = token
        .filter(|v| {
            !v.is_empty() && !v.chars().any(char::is_whitespace) && !v.chars().any(char::is_control)
        })
        .map(str::to_owned)
        .context("O Git Credential Manager não retornou uma autorização válida.")?;
    Ok(Credential {
        username: username.filter(|name| valid_login(name)).map(str::to_owned),
        token,
    })
}

fn confirmed_login(credential: &Credential, endpoint: &str) -> Result<String> {
    // GCM's browser flow resolves the login from GitHub before it saves the credential.
    // A temporary failure on our second profile request can use that verified login.
    let fallback = || {
        credential.username.clone().context(
            "O GitHub está indisponível e a conta não pôde ser identificada. Tente novamente.",
        )
    };
    let client = Client::builder()
        .user_agent(concat!("Hub-de-Projetos/", env!("CARGO_PKG_VERSION")))
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(10))
        .build()
        .context("Preparar a consulta da conta GitHub")?;
    let response = match client
        .get(endpoint)
        .bearer_auth(&credential.token)
        .header("Accept", "application/vnd.github+json")
        .send()
    {
        Ok(response) => response,
        Err(e) if e.is_timeout() || e.is_connect() => return fallback(),
        Err(_) => bail!("Falha ao consultar a conta autorizada no GitHub. Tente novamente."),
    };
    let status = response.status();
    let rate_limited = status == StatusCode::FORBIDDEN
        && (response
            .headers()
            .get("x-ratelimit-remaining")
            .is_some_and(|v| v == "0")
            || response.headers().contains_key("retry-after"));
    if status.is_server_error()
        || rate_limited
        || matches!(
            status,
            StatusCode::TOO_MANY_REQUESTS | StatusCode::REQUEST_TIMEOUT
        )
    {
        return fallback();
    }
    ensure!(
        status == StatusCode::OK,
        "O GitHub recusou a consulta da conta autorizada (HTTP {}). Conecte a conta novamente.",
        status.as_u16()
    );
    let mut bytes = Vec::new();
    if response
        .take(64 * 1024 + 1)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return fallback();
    }
    ensure!(
        bytes.len() <= 64 * 1024,
        "A resposta de perfil do GitHub excedeu o limite."
    );
    #[derive(serde::Deserialize)]
    struct Profile {
        login: String,
    }
    let profile: Profile = serde_json::from_slice(&bytes)
        .map_err(|_| anyhow::anyhow!("Resposta de perfil do GitHub inválida."))?;
    ensure!(
        valid_login(&profile.login),
        "O GitHub retornou um nome de conta inválido."
    );
    Ok(profile.login)
}

pub fn github_login() -> Result<GithubAccount> {
    login_with(run, PROFILE)
}

fn login_with(
    mut helper: impl FnMut(Uuid, bool) -> Result<Vec<u8>>,
    endpoint: &str,
) -> Result<GithubAccount> {
    let id = Uuid::new_v4();
    let pending = format!("{PREFIX}{id}");
    let auth = helper(id, true)
        .and_then(|_| helper(id, false))
        .and_then(|bytes| returned_credential(&bytes))
        .and_then(|credential| confirmed_login(&credential, endpoint));
    match auth {
        Ok(login) => Ok(GithubAccount {
            login,
            marker: pending,
        }),
        Err(error) => {
            let _ = forget_github(&pending);
            Err(error)
        }
    }
}

pub fn github_token(secret: &str) -> Result<Option<String>> {
    let Some(id) = marker(secret)? else {
        return Ok(None);
    };
    Ok(Some(returned_credential(&run(id, false)?)?.token))
}

pub fn forget_github(secret: &str) -> Result<()> {
    let Some(id) = marker(secret)? else {
        return Ok(());
    };
    erase_namespace(id)
}

#[cfg(windows)]
fn erase_namespace(id: Uuid) -> Result<()> {
    use windows_sys::Win32::Security::Credentials::{
        CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredEnumerateW, CredFree,
    };
    let _guard = crate::cloud_secrets::lock_vault()?;
    // The fixed namespace and parsed UUID scope this query to exactly one Hub authorization.
    let filter: Vec<u16> = format!("{}:*", namespace(id))
        .encode_utf16()
        .chain([0])
        .collect();
    let mut count = 0;
    let mut entries: *mut *mut CREDENTIALW = std::ptr::null_mut();
    if unsafe { CredEnumerateW(filter.as_ptr(), 0, &mut count, &mut entries) } == 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(1168) {
            return Ok(());
        }
        return Err(error.into());
    }
    let mut failure = None;
    // Windows owns the entries until CredFree. Deleting a stored credential does not
    // invalidate the enumeration's allocated copy.
    unsafe {
        let list = if count == 0 {
            &[][..]
        } else {
            std::slice::from_raw_parts(entries, count as usize)
        };
        for entry in list {
            if (**entry).Type == CRED_TYPE_GENERIC
                && CredDeleteW((**entry).TargetName, CRED_TYPE_GENERIC, 0) == 0
            {
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() != Some(1168) {
                    failure = Some(error);
                }
            }
        }
        CredFree(entries.cast());
    }
    if let Some(error) = failure {
        return Err(error.into());
    }
    Ok(())
}

#[cfg(not(windows))]
fn erase_namespace(_id: Uuid) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn disconnect_only_removes_the_chosen_github_namespace() -> Result<()> {
        use windows_sys::Win32::Security::Credentials::{
            CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW,
            CredWriteW,
        };
        struct Example(Uuid);
        impl Drop for Example {
            fn drop(&mut self) {
                let _ = erase_namespace(self.0);
            }
        }
        impl Example {
            fn name(&self) -> Vec<u16> {
                format!("{}:https://github.com", namespace(self.0))
                    .encode_utf16()
                    .chain([0])
                    .collect()
            }
            fn create() -> Result<Self> {
                let sample = Self(Uuid::new_v4());
                let mut target = sample.name();
                let mut data = b"synthetic".to_vec();
                let entry = CREDENTIALW {
                    Type: CRED_TYPE_GENERIC,
                    TargetName: target.as_mut_ptr(),
                    CredentialBlob: data.as_mut_ptr(),
                    CredentialBlobSize: data.len() as u32,
                    Persist: CRED_PERSIST_LOCAL_MACHINE,
                    ..Default::default()
                };
                let _guard = crate::cloud_secrets::lock_vault()?;
                if unsafe { CredWriteW(&entry, 0) } == 0 {
                    return Err(std::io::Error::last_os_error().into());
                }
                Ok(sample)
            }
            fn exists(&self) -> Result<bool> {
                let _guard = crate::cloud_secrets::lock_vault()?;
                let mut out = std::ptr::null_mut();
                if unsafe { CredReadW(self.name().as_ptr(), CRED_TYPE_GENERIC, 0, &mut out) } == 0 {
                    let err = std::io::Error::last_os_error();
                    if err.raw_os_error() == Some(1168) {
                        return Ok(false);
                    }
                    return Err(err.into());
                }
                unsafe { CredFree(out.cast()) };
                Ok(true)
            }
        }
        let left = Example::create()?;
        let right = Example::create()?;
        forget_github(&format!("{PREFIX}{}", left.0))?;
        assert!(!left.exists()?);
        assert!(right.exists()?);
        forget_github(&format!("{PREFIX}{}", left.0))?;
        Ok(())
    }

    #[test]
    fn helper_uses_a_dedicated_namespace_and_fixed_https_host() -> Result<()> {
        let id = Uuid::new_v4();
        let path = std::path::Path::new("example/git-credential-manager.exe");
        let cmd = prepared(path, id, true)?;
        assert!(cmd.get_args().any(|v| v == "--browser"));
        assert!(cmd.get_args().any(|v| v == "https://github.com"));
        assert!(
            cmd.get_envs()
                .any(|(k, v)| k == "GCM_NAMESPACE"
                    && v == Some(std::ffi::OsStr::new(&namespace(id))))
        );
        assert!(!namespace(id).contains('*'));
        assert!(github_token("ghp-synthetic")?.is_none());
        assert!(marker("hub-github-gcm-v1:*").is_err());
        assert!(valid_github_marker(&format!("{PREFIX}{id}")));
        assert!(!valid_github_marker(&format!("{PREFIX}{{{id}}}")));
        assert!(returned_credential(b"host=wrong.example\npassword=fake\n").is_err());
        assert_eq!(
            returned_credential(b"protocol=https\nhost=github.com\npassword=fake\n\n")?.token,
            "fake"
        );
        Ok(())
    }

    #[test]
    fn browser_completion_resolves_the_account_and_exposes_only_its_marker() -> Result<()> {
        use std::io::{BufRead, BufReader};
        use std::net::TcpListener;

        for (status, body, expected) in [
            (
                "200 OK",
                r#"{"login":"current-name"}"#,
                Some("current-name"),
            ),
            (
                "503 Service Unavailable",
                "unavailable",
                Some("helper-user"),
            ),
            ("401 Unauthorized", "private-provider-message", None),
            ("302 Found", "", None),
        ] {
            let listener = TcpListener::bind(("127.0.0.1", 0))?;
            let endpoint = format!("http://{}/user", listener.local_addr()?);
            let server = std::thread::spawn(move || -> Result<()> {
                let (mut peer, _) = listener.accept()?;
                peer.set_read_timeout(Some(Duration::from_secs(5)))?;
                let mut headers = Vec::new();
                for line in BufReader::new(peer.try_clone()?).lines() {
                    let line = line?;
                    if line.is_empty() {
                        break;
                    }
                    headers.push(line);
                }
                let auth = headers
                    .iter()
                    .any(|h| h.eq_ignore_ascii_case("authorization: Bearer synthetic"));
                write!(
                    peer,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nLocation: /unexpected\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )?;
                ensure!(auth && headers.first().is_some_and(|h| h == "GET /user HTTP/1.1"));
                Ok(())
            });
            let mut phases = Vec::new();
            let result = login_with(
                |id, login| {
                    phases.push((id, login));
                    Ok(if login {
                        Vec::new()
                    } else {
                        b"protocol=https\r\nhost=github.com\r\nusername=helper-user\r\npassword=synthetic\r\n\r\n".to_vec()
                    })
                },
                &endpoint,
            );
            server.join().unwrap()?;
            assert_eq!(phases.len(), 2);
            let id = phases[0].0;
            assert_eq!(phases, [(id, true), (id, false)]);
            if let Some(name) = expected {
                let account = result?;
                assert_eq!(account.login, name);
                assert_eq!(account.marker, format!("{PREFIX}{id}"));
            } else {
                let error = result.err().expect("profile must be rejected").to_string();
                assert!(error.contains(&status[..3]));
                assert!(
                    !error.contains("private-provider-message") && !error.contains("synthetic")
                );
            }
        }
        Ok(())
    }
}
