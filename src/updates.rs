use anyhow::{Context, Result, ensure};
use reqwest::{StatusCode, Url, blocking::Client, redirect::Policy};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

pub const REPOSITORY: &str = "samvieiracar-debug/Hubber";
pub const RELEASES_URL: &str = "https://github.com/samvieiracar-debug/Hubber/releases";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const MANIFEST: &str = "hub-update.json";
const SIZE_LIMIT: u64 = 128 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Version([u16; 3]);

impl Version {
    fn parse(value: &str) -> Option<Self> {
        let mut parsed = [0; 3];
        let mut pieces = value.split('.');
        for slot in &mut parsed {
            let part = pieces.next()?;
            if !part.bytes().all(|b| b.is_ascii_digit())
                || (part.len() > 1 && part.starts_with('0'))
            {
                return None;
            }
            *slot = part.parse().ok()?;
        }
        pieces.next().is_none().then_some(Self(parsed))
    }
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    size: u64,
    digest: Option<String>,
    browser_download_url: String,
}

pub enum Availability {
    NoRelease,
    Current,
    Available(Candidate),
}

#[derive(Clone)]
pub struct Candidate {
    pub tag: String,
    version: Version,
    url: Url,
    size: u64,
    digest: String,
}

fn allowed_host(url: &Url, hosts: &[&str]) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.host_str().is_some_and(|host| hosts.contains(&host))
}

impl Release {
    fn evaluate(self, installed: Version) -> Result<Availability> {
        if self.draft || self.prerelease {
            return Ok(Availability::NoRelease);
        }
        let number = self
            .tag_name
            .strip_prefix('v')
            .context("Tag de release inválida.")?;
        let version =
            Version::parse(number).context("A release precisa usar uma tag como v0.2.11.")?;
        if version <= installed {
            return Ok(Availability::Current);
        }
        let name = format!("Hub-de-Projetos-Setup-{number}.exe");
        let mut matches = self.assets.into_iter().filter(|asset| asset.name == name);
        let asset = matches
            .next()
            .context("A release está sem o instalador Windows correspondente.")?;
        ensure!(
            matches.next().is_none() && asset.state == "uploaded",
            "O instalador Windows da release está indisponível."
        );
        ensure!(
            (1..=SIZE_LIMIT).contains(&asset.size),
            "Tamanho do instalador inválido."
        );
        let digest = asset
            .digest
            .as_deref()
            .and_then(|value| value.strip_prefix("sha256:"))
            .filter(|value| value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()))
            .context("O GitHub não forneceu o SHA-256 do instalador.")?
            .to_ascii_lowercase();
        let url = Url::parse(&asset.browser_download_url)?;
        let path = format!("/{REPOSITORY}/releases/download/{}/{name}", self.tag_name);
        ensure!(
            allowed_host(&url, &["github.com"])
                && url.path() == path
                && url.query().is_none()
                && url.fragment().is_none(),
            "O instalador está fora da release esperada no GitHub."
        );
        Ok(Availability::Available(Candidate {
            tag: self.tag_name,
            version,
            url,
            size: asset.size,
            digest,
        }))
    }
}

fn client(redirect: Policy, timeout: Duration) -> Result<Client> {
    Ok(Client::builder()
        .user_agent(concat!("Hub-de-Projetos/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .redirect(redirect)
        .connect_timeout(Duration::from_secs(10))
        .timeout(timeout)
        .build()?)
}

pub fn check() -> Result<Availability> {
    check_for(Version::parse(APP_VERSION).context("Versão local inválida.")?)
}

fn check_for(installed: Version) -> Result<Availability> {
    let client = client(Policy::none(), Duration::from_secs(20))?;
    let response = client
        .get(format!(
            "https://api.github.com/repos/{REPOSITORY}/releases/latest"
        ))
        .header("Accept", "application/vnd.github+json")
        .send()
        .context("Consultar as releases do Hubber.")?;
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(Availability::NoRelease);
    }
    if response.status() == StatusCode::TOO_MANY_REQUESTS
        || (response.status() == StatusCode::FORBIDDEN
            && (response
                .headers()
                .get("x-ratelimit-remaining")
                .is_some_and(|value| value == "0")
                || response.headers().contains_key("retry-after")))
    {
        return check_manifest(installed);
    }
    evaluate_response(response, installed)
}

fn check_manifest(installed: Version) -> Result<Availability> {
    let client = client(asset_redirects(MANIFEST), Duration::from_secs(25))?;
    let url = format!("{RELEASES_URL}/latest/download/{MANIFEST}");
    let response = client
        .get(url)
        .send()
        .context("Consultar o manifesto de atualização do Hubber.")?;
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(Availability::NoRelease);
    }
    evaluate_response(response, installed)
}

fn evaluate_response(
    response: reqwest::blocking::Response,
    installed: Version,
) -> Result<Availability> {
    let mut bytes = Vec::new();
    response
        .error_for_status()?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 1024 * 1024,
        "A resposta das releases excede o limite."
    );
    let release: Release = serde_json::from_slice(&bytes).context("Ler a release do Hubber.")?;
    release.evaluate(installed)
}

pub struct Prepared {
    file: tempfile::TempPath,
    version: Version,
    digest: String,
    size: u64,
}

fn asset_redirects(name: &str) -> Policy {
    let name = name.to_owned();
    Policy::custom(move |attempt| {
        let url = attempt.url();
        let cdn = allowed_host(
            url,
            &[
                "release-assets.githubusercontent.com",
                "objects.githubusercontent.com",
            ],
        );
        let expected = allowed_host(url, &["github.com"])
            && url.query().is_none()
            && url.fragment().is_none()
            && url
                .path()
                .strip_prefix(&format!("/{REPOSITORY}/releases/download/"))
                .and_then(|path| path.split_once('/'))
                .is_some_and(|(tag, file)| {
                    tag.strip_prefix('v').and_then(Version::parse).is_some() && file == name
                });
        if attempt.previous().len() < 4 && (cdn || expected) {
            attempt.follow()
        } else {
            attempt.error("Redirecionamento fora do GitHub Releases.")
        }
    })
}

pub fn download(candidate: Candidate, directory: PathBuf) -> Result<Prepared> {
    let name = candidate
        .url
        .path()
        .rsplit('/')
        .next()
        .context("Nome de instalador inválido.")?;
    let client = client(asset_redirects(name), Duration::from_secs(180))?;
    let response = client
        .get(candidate.url.clone())
        .send()
        .context("Baixar o instalador do Hubber.")?
        .error_for_status()?;
    if let Some(length) = response.content_length() {
        ensure!(
            length == candidate.size,
            "Tamanho do instalador diferente do anunciado pelo GitHub."
        );
    }
    std::fs::create_dir_all(&directory)?;
    let mut file = tempfile::Builder::new()
        .prefix(&format!("hub-{}-", candidate.tag))
        .suffix(".exe")
        .tempfile_in(&directory)?;
    verify_bytes(
        response,
        file.as_file_mut(),
        candidate.size,
        &candidate.digest,
    )?;
    file.as_file_mut().sync_all()?;
    // Windows loads PE resources by reopening the executable. Release the
    // temporary writer first while retaining ownership of the file's path.
    let file = file.into_temp_path();
    verify_installer(&file, candidate.version)?;
    Ok(Prepared {
        file,
        version: candidate.version,
        digest: candidate.digest,
        size: candidate.size,
    })
}

fn verify_bytes(
    source: impl Read,
    mut destination: impl Write,
    size: u64,
    expected: &str,
) -> Result<()> {
    let mut source = source.take(size + 1);
    let mut hash = Sha256::new();
    let mut length = 0;
    let mut buffer = [0; 32 * 1024];
    loop {
        let count = source.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        let bytes = &buffer[..count];
        hash.update(bytes);
        destination.write_all(bytes)?;
        length += count as u64;
    }
    ensure!(length == size, "O instalador baixado tem tamanho inválido.");
    ensure!(
        format!("{:x}", hash.finalize()) == expected,
        "O SHA-256 do instalador baixado não confere."
    );
    Ok(())
}

impl Prepared {
    pub fn launch(self) -> Result<()> {
        verify_bytes(
            std::fs::File::open(&self.file)?,
            std::io::sink(),
            self.size,
            &self.digest,
        )?;
        verify_installer(&self.file, self.version)?;
        let installer = self
            .file
            .keep()
            .context("Preparar o arquivo do instalador.")?;
        if let Err(error) = std::process::Command::new(&installer)
            .arg("/NORESTART")
            .spawn()
        {
            let _ = std::fs::remove_file(installer);
            return Err(error).context("Abrir o instalador da atualização.");
        }
        Ok(())
    }
}

#[cfg(windows)]
fn verify_installer(path: &Path, version: Version) -> Result<()> {
    use std::{ffi::c_void, os::windows::ffi::OsStrExt, ptr};
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
    };
    let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut handle = 0;
    let size = unsafe { GetFileVersionInfoSizeW(path.as_ptr(), &mut handle) };
    ensure!(
        (1..=1024 * 1024).contains(&size),
        "O arquivo não tem metadados de instalador Windows."
    );
    let mut block = vec![0_u8; size as usize];
    let loaded = unsafe { GetFileVersionInfoW(path.as_ptr(), 0, size, block.as_mut_ptr().cast()) };
    ensure!(loaded != 0, "Não foi possível ler a versão do instalador.");
    let query = |key: &str| -> Option<(*mut c_void, u32)> {
        let key: Vec<_> = key.encode_utf16().chain([0]).collect();
        let (mut value, mut length) = (ptr::null_mut(), 0);
        let found =
            unsafe { VerQueryValueW(block.as_ptr().cast(), key.as_ptr(), &mut value, &mut length) };
        (found != 0 && !value.is_null()).then_some((value, length))
    };
    let (fixed, length) = query("\\").context("A versão do instalador está ausente.")?;
    ensure!(
        length as usize >= std::mem::size_of::<VS_FIXEDFILEINFO>(),
        "Metadados de versão incompletos."
    );
    // VerQueryValueW returned fixed data owned by the live version buffer.
    let fixed = unsafe { ptr::read_unaligned(fixed.cast::<VS_FIXEDFILEINFO>()) };
    let [major, minor, patch] = version.0.map(u32::from);
    ensure!(
        fixed.dwSignature == 0xFEEF04BD
            && fixed.dwFileVersionMS == (major << 16) | minor
            && fixed.dwFileVersionLS == patch << 16,
        "A versão do instalador não corresponde à release."
    );
    let (translations, length) =
        query("\\VarFileInfo\\Translation").context("O instalador não informa seu produto.")?;
    for entry in 0..(length as usize / 4).min(16) {
        // Each translation comprises a language and a code page in the version buffer.
        let table = unsafe { translations.cast::<u16>().add(entry * 2) };
        let language = unsafe { ptr::read_unaligned(table) };
        let codepage = unsafe { ptr::read_unaligned(table.add(1)) };
        let key = format!("\\StringFileInfo\\{language:04x}{codepage:04x}\\FileDescription");
        if let Some((value, length)) = query(&key)
            && length <= 256
        {
            let description: Vec<_> = (0..length as usize)
                .map(|i| unsafe { ptr::read_unaligned(value.cast::<u16>().add(i)) })
                .collect();
            if String::from_utf16_lossy(&description).trim_matches(['\0', ' '])
                == "Instalador do Hub de Projetos"
            {
                return Ok(());
            }
        }
    }
    anyhow::bail!("O arquivo não é o instalador do Hub de Projetos.")
}

#[cfg(not(windows))]
fn verify_installer(_: &Path, _: Version) -> Result<()> {
    anyhow::bail!("A instalação automática está disponível no Windows.")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> Release {
        Release {
            tag_name: "v0.2.11".into(),
            draft: false,
            prerelease: false,
            assets: vec![Asset {
                name: "Hub-de-Projetos-Setup-0.2.11.exe".into(),
                state: "uploaded".into(),
                size: 3,
                digest: Some(format!("sha256:{:x}", Sha256::digest(b"abc"))),
                browser_download_url: format!(
                    "{RELEASES_URL}/download/v0.2.11/Hub-de-Projetos-Setup-0.2.11.exe"
                ),
            }],
        }
    }

    #[test]
    fn only_a_new_stable_matching_asset_from_hubber_is_offered() -> Result<()> {
        let installed = Version::parse("0.2.10").unwrap();
        let Availability::Available(candidate) = example().evaluate(installed)? else {
            anyhow::bail!("Nova versão não encontrada.")
        };
        assert_eq!(candidate.tag, "v0.2.11");
        assert!(matches!(
            example().evaluate(candidate.version)?,
            Availability::Current
        ));
        let mut release = example();
        release.prerelease = true;
        assert!(matches!(
            release.evaluate(installed)?,
            Availability::NoRelease
        ));
        let mut release = example();
        release.assets[0].digest = None;
        assert!(release.evaluate(installed).is_err());
        let mut release = example();
        release.assets[0].browser_download_url = release.assets[0]
            .browser_download_url
            .replace("Hubber", "outro");
        assert!(release.evaluate(installed).is_err());
        Ok(())
    }

    #[test]
    fn truncated_oversized_and_altered_downloads_are_rejected() -> Result<()> {
        let digest = format!("{:x}", Sha256::digest(b"abc"));
        let mut good = Vec::new();
        verify_bytes(&b"abc"[..], &mut good, 3, &digest)?;
        assert_eq!(good, b"abc");
        for bad in [b"ab".as_slice(), b"abcd".as_slice(), b"bad".as_slice()] {
            assert!(verify_bytes(bad, std::io::sink(), 3, &digest).is_err());
        }
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "exige uma release estável publicada no repositório Hubber"]
    fn public_release_can_be_downloaded_and_validated_as_an_update() -> Result<()> {
        let installed = Version::parse("0.2.10").unwrap();
        let Availability::Available(candidate) = check_for(installed)? else {
            anyhow::bail!("Atualização ainda não publicada.")
        };
        let directory = tempfile::tempdir()?;
        let prepared = download(candidate, directory.path().to_owned())?;
        assert!(prepared.file.exists());
        assert!(matches!(
            check_manifest(installed)?,
            Availability::Available(_)
        ));
        Ok(())
    }
}
