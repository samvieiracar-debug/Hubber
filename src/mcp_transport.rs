use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicU64, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::connect_info::{ConnectInfo, Connected};
use axum::extract::{DefaultBodyLimit, FromRequest, Request, State};
use axum::http::{Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum_server::Handle;
use axum_server::tls_rustls::{RustlsConfig, from_tcp_rustls};
use rcgen::{
    CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, KeyPair, SanType,
};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;

use crate::store::{Connection, Store};

use super::HubTools;

const MAX_BODY_BYTES: usize = 64 * 1024;
const BODY_DEADLINE: Duration = Duration::from_secs(10);

/// Authenticated HTTP sockets still open on this server. No client probing is necessary.
#[derive(Clone, Default)]
pub struct ConnectionActivity(Arc<Mutex<ActivityState>>);

#[derive(Default)]
struct ActivityState {
    epoch: u64,
    sockets: HashMap<u64, HashSet<String>>,
}

impl ConnectionActivity {
    pub fn count(&self) -> usize {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sockets
            .len()
    }

    fn forget(&self, connection_id: &str) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        // A request authorized before rotation must not reinsert a revoked credential.
        state.epoch = state.epoch.wrapping_add(1);
        state.sockets.retain(|_, profiles| {
            profiles.remove(connection_id);
            !profiles.is_empty()
        });
    }
}

// axum-server creates this service extension once per accepted transport, including TLS.
// All requests on the same keep-alive connection share its lease. Closing the socket
// releases the service and its lease even when the MCP client sends no notification.
#[derive(Clone)]
struct SocketLease(Arc<OpenSocket>);

struct OpenSocket {
    id: u64,
    activity: OnceLock<ConnectionActivity>,
}

impl Connected<SocketAddr> for SocketLease {
    fn connect_info(_: SocketAddr) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(Arc::new(OpenSocket {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            activity: OnceLock::new(),
        }))
    }
}

impl OpenSocket {
    fn record(&self, activity: &ConnectionActivity, epoch: u64, profile: String) {
        let mut state = activity.0.lock().unwrap_or_else(|e| e.into_inner());
        if state.epoch == epoch {
            self.activity.get_or_init(|| activity.clone());
            state.sockets.entry(self.id).or_default().insert(profile);
        }
    }
}

impl Drop for OpenSocket {
    fn drop(&mut self) {
        if let Some(activity) = self.activity.get() {
            activity
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .sockets
                .remove(&self.id);
        }
    }
}

#[derive(Clone)]
pub(super) struct Authenticated {
    pub(super) connection: Connection,
    pub(super) token: String,
}

#[derive(Clone)]
struct Access {
    store: Store,
    slots: Arc<Semaphore>,
    activity: ConnectionActivity,
}

pub struct McpServer {
    #[cfg(test)]
    address: SocketAddr,
    endpoint: String,
    certificate: Option<PathBuf>,
    handle: Handle<SocketAddr>,
    worker: Option<JoinHandle<()>>,
    activity: ConnectionActivity,
}

impl McpServer {
    pub fn start(store: Store, address: SocketAddr) -> Result<Self> {
        ensure!(
            is_private(address.ip()),
            "Use 127.0.0.1, ::1 ou o endereço privado deste PC na rede local."
        );
        let listener = TcpListener::bind(address)
            .with_context(|| format!("Não foi possível usar o endereço {address}."))?;
        let address = listener.local_addr()?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .context("Não foi possível criar o executor do MCP.")?;
        let tls = if address.ip().is_loopback() {
            None
        } else {
            let (identity, path) = local_tls_identity(store.profile_path(), address.ip())?;
            let config = runtime.block_on(RustlsConfig::from_pem(
                identity.certificate.into_bytes(),
                identity.private_key.into_bytes(),
            ))?;
            Some((config, path))
        };
        let scheme = if tls.is_some() { "https" } else { "http" };
        let origin = format!("{scheme}://{address}");
        let endpoint = format!("{origin}/mcp");
        let config = StreamableHttpServerConfig::default()
            .with_allowed_hosts([address.to_string()])
            .with_allowed_origins([origin])
            .enforce_origin_validation()
            .with_legacy_session_mode(false)
            .with_json_response(true)
            .with_max_request_body_bytes(MAX_BODY_BYTES);
        let service = StreamableHttpService::new(
            {
                let store = store.clone();
                move || Ok(HubTools::new(store.clone()))
            },
            Arc::new(LocalSessionManager::default()),
            config,
        );
        let activity = ConnectionActivity::default();
        let router =
            Router::new()
                .route_service("/mcp", service)
                .layer(middleware::from_fn_with_state(
                    Access {
                        store,
                        slots: Arc::new(Semaphore::new(24)),
                        activity: activity.clone(),
                    },
                    authenticate,
                ));
        let certificate = tls.as_ref().map(|(_, path)| path.clone());
        let handle = Handle::new();
        let shutdown = handle.clone();
        let worker = thread::Builder::new()
            .name("hub-mcp".into())
            .spawn(move || {
                runtime.block_on(async move {
                    let result = match tls {
                        Some((config, _)) => match from_tcp_rustls(listener, config) {
                            Ok(server) => {
                                server
                                    .handle(shutdown)
                                    .serve(
                                        router.into_make_service_with_connect_info::<SocketLease>(),
                                    )
                                    .await
                            }
                            Err(error) => Err(error),
                        },
                        None => match axum_server::from_tcp(listener) {
                            Ok(server) => {
                                server
                                    .handle(shutdown)
                                    .serve(
                                        router.into_make_service_with_connect_info::<SocketLease>(),
                                    )
                                    .await
                            }
                            Err(error) => Err(error),
                        },
                    };
                    if let Err(error) = result {
                        eprintln!("Servidor MCP encerrado: {error}");
                    }
                });
            })
            .context("Não foi possível iniciar a execução do servidor MCP.")?;
        Ok(Self {
            #[cfg(test)]
            address,
            endpoint,
            certificate,
            handle,
            worker: Some(worker),
            activity,
        })
    }

    #[cfg(test)]
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub fn activity(&self) -> ConnectionActivity {
        self.activity.clone()
    }

    pub fn forget_connection(&self, connection_id: &str) {
        self.activity.forget(connection_id);
    }

    pub fn certificate_path(&self) -> Option<&Path> {
        self.certificate.as_deref()
    }

    pub fn is_running(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|worker| !worker.is_finished())
    }
}

impl Drop for McpServer {
    fn drop(&mut self) {
        self.handle.graceful_shutdown(Some(Duration::from_secs(2)));
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_loopback() || ip.is_private(),
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local(),
    }
}

async fn authenticate(State(access): State<Access>, request: Request, next: Next) -> Response {
    let Ok(_slot) = access.slots.try_acquire() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    let epoch = access
        .activity
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .epoch;
    let request = match authorized_request(&access.store, request).await {
        Ok(request) => request,
        Err(StatusCode::UNAUTHORIZED) => return unauthorized(),
        Err(status) => return status.into_response(),
    };
    let observed = if request.method() == Method::POST && request.uri().path() == "/mcp" {
        request
            .extensions()
            .get::<ConnectInfo<SocketLease>>()
            .zip(request.extensions().get::<Authenticated>())
            .map(|(ConnectInfo(lease), auth)| (lease.clone(), auth.connection.id.clone()))
    } else {
        None
    };
    let mut response = next.run(request).await;
    if response.status().is_success()
        && let Some((lease, profile)) = observed
    {
        lease.0.record(&access.activity, epoch, profile);
    }
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    response
}

pub(super) async fn authorized_request(
    store: &Store,
    mut request: Request,
) -> Result<Request, StatusCode> {
    let token = bearer(request.headers())
        .ok_or(StatusCode::UNAUTHORIZED)?
        .to_owned();
    request.headers_mut().remove(header::AUTHORIZATION);
    let mut connection = active_connection(store, &token).await?;
    if request.method() == Method::POST {
        let incoming = std::mem::take(request.body_mut());
        *request.body_mut() = receive_body(incoming, BODY_DEADLINE).await?;
        // Revocation or a grant change while the body arrived must apply to this operation.
        connection = active_connection(store, &token).await?;
    }
    request
        .extensions_mut()
        .insert(Authenticated { connection, token });
    Ok(request)
}

async fn active_connection(store: &Store, token: &str) -> Result<Connection, StatusCode> {
    let store = store.clone();
    let token = token.to_owned();
    match tokio::task::spawn_blocking(move || store.authorize(&token)).await {
        Ok(Ok(Some(connection))) if connection.enabled => Ok(connection),
        Ok(Ok(_)) => Err(StatusCode::UNAUTHORIZED),
        _ => Err(StatusCode::SERVICE_UNAVAILABLE),
    }
}

async fn receive_body(body: Body, deadline: Duration) -> Result<Body, StatusCode> {
    let mut input = Request::new(body);
    DefaultBodyLimit::max(MAX_BODY_BYTES).apply(&mut input);
    let bytes = tokio::time::timeout(deadline, Bytes::from_request(input, &()))
        .await
        .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
        .map_err(|error| error.status())?;
    Ok(Body::from(bytes))
}

#[cfg(test)]
mod body_tests {
    use super::*;
    use std::{convert::Infallible, task::Poll};

    #[tokio::test]
    async fn completed_body_obeys_the_same_byte_limit_as_the_protocol() {
        let content = Bytes::from(vec![b'a'; MAX_BODY_BYTES]);
        let accepted = receive_body(Body::from(content.clone()), BODY_DEADLINE)
            .await
            .unwrap();
        assert_eq!(
            axum::body::to_bytes(accepted, MAX_BODY_BYTES)
                .await
                .unwrap(),
            content
        );
        let oversized = Body::from(vec![b'a'; MAX_BODY_BYTES + 1]);
        assert_eq!(
            receive_body(oversized, BODY_DEADLINE).await.unwrap_err(),
            StatusCode::PAYLOAD_TOO_LARGE
        );
    }

    #[tokio::test]
    async fn deadline_drops_a_pending_in_memory_body() {
        let resources = Arc::new(Semaphore::new(1));
        let resource = resources.clone().try_acquire_owned().unwrap();
        let pending = futures_util::stream::poll_fn(move |_| {
            let _held = &resource;
            Poll::<Option<Result<Bytes, Infallible>>>::Pending
        });
        let result = receive_body(Body::from_stream(pending), Duration::from_millis(10)).await;
        assert_eq!(result.unwrap_err(), StatusCode::REQUEST_TIMEOUT);
        assert_eq!(resources.available_permits(), 1);
    }
}

fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Bearer realm=\"Hub de Projetos\"")],
    )
        .into_response()
}

fn bearer(headers: &axum::http::HeaderMap) -> Option<&str> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let text = values.next()?.to_str().ok()?;
    if values.next().is_some() {
        return None;
    }
    let (scheme, token) = text.split_once(' ')?;
    (scheme.eq_ignore_ascii_case("bearer")
        && (12..=256).contains(&token.len())
        && token
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && byte != b','))
    .then_some(token)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TlsIdentity {
    certificate: String,
    private_key: String,
}

#[cfg(windows)]
mod tls_storage {
    use super::*;
    use crate::windows_dpapi::{Operation, dpapi};
    use base64::{Engine, engine::general_purpose::STANDARD};

    #[derive(Deserialize, Serialize)]
    #[serde(deny_unknown_fields)]
    struct Protected {
        dpapi_current_user: String,
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Stored {
        Protected(Protected),
        Legacy(TlsIdentity),
    }

    pub(super) fn encode(identity: &TlsIdentity) -> Result<Vec<u8>> {
        let encrypted = dpapi(Operation::Protect, &serde_json::to_vec(identity)?)?;
        Ok(serde_json::to_vec(&Protected {
            dpapi_current_user: STANDARD.encode(encrypted),
        })?)
    }

    fn migrate_plaintext(path: &Path, identity: &TlsIdentity) -> Result<()> {
        write_atomic(path, &encode(identity)?, true)
            .context("Migrar a identidade TLS para a proteção do Windows.")
    }

    pub(super) fn decode(path: &Path, bytes: &[u8]) -> Result<TlsIdentity> {
        match serde_json::from_slice(bytes).context("Identidade local do MCP inválida.")? {
            Stored::Protected(protected) => {
                let encrypted = STANDARD.decode(protected.dpapi_current_user)?;
                let plaintext = dpapi(Operation::Unprotect, &encrypted)?;
                Ok(serde_json::from_slice(&plaintext)?)
            }
            Stored::Legacy(identity) => {
                migrate_plaintext(path, &identity)?;
                Ok(identity)
            }
        }
    }

    fn migrate_entry(entry: fs::DirEntry) -> Result<()> {
        let filename = entry.file_name();
        let Some(stem) = filename.to_str().and_then(|s| s.strip_suffix(".key.json")) else {
            return Ok(());
        };
        if stem.is_empty()
            || !stem.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
            || !entry.file_type()?.is_file()
        {
            return Ok(());
        }
        let path = entry.path();
        let stored: Stored = serde_json::from_slice(&read_identity_file(&path)?)
            .with_context(|| format!("Identidade TLS inválida em {}.", path.display()))?;
        if let Stored::Legacy(identity) = stored {
            migrate_plaintext(&path, &identity)?;
        }
        Ok(())
    }

    pub(super) fn migrate_directory(directory: &Path) -> Result<()> {
        let entries = match fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        let mut first_error = None;
        for entry in entries {
            let result = entry.map_err(anyhow::Error::from).and_then(migrate_entry);
            if let Err(error) = result {
                first_error.get_or_insert(error);
            }
        }
        first_error.map_or(Ok(()), Err)
    }
}

#[cfg(not(windows))]
mod tls_storage {
    use super::*;

    pub(super) fn encode(identity: &TlsIdentity) -> Result<Vec<u8>> {
        Ok(serde_json::to_vec(identity)?)
    }

    pub(super) fn decode(_: &Path, bytes: &[u8]) -> Result<TlsIdentity> {
        serde_json::from_slice(bytes).context("Identidade local do MCP inválida.")
    }
}

fn write_atomic(path: &Path, data: &[u8], replace: bool) -> std::io::Result<()> {
    let mut file =
        tempfile::NamedTempFile::new_in(path.parent().unwrap_or_else(|| Path::new(".")))?;
    file.write_all(data)?;
    file.as_file().sync_all()?;
    if replace {
        file.persist(path)?;
    } else {
        file.persist_noclobber(path)?;
    }
    Ok(())
}

fn read_identity_file(path: &Path) -> std::io::Result<Vec<u8>> {
    const LIMIT: u64 = 64 * 1024;
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > LIMIT as usize {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Arquivo TLS excessivamente grande.",
        ));
    }
    Ok(bytes)
}

fn identity_directory(database: &Path) -> PathBuf {
    database
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("mcp-tls")
}

#[cfg(windows)]
pub fn migrate_tls_identities(database: &Path) -> Result<()> {
    tls_storage::migrate_directory(&identity_directory(database))
}

fn local_tls_identity(database: &Path, ip: IpAddr) -> Result<(TlsIdentity, PathBuf)> {
    let directory = identity_directory(database);
    fs::create_dir_all(&directory)?;
    let basename = ip.to_string().replace(['.', ':'], "-");
    let key_path = directory.join(format!("{basename}.key.json"));
    let certificate_path = directory.join(format!("{basename}.crt"));
    let identity = match read_identity_file(&key_path) {
        Ok(content) => tls_storage::decode(&key_path, &content)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let ip_name = ip.to_string();
            let mut params = CertificateParams::new(vec![ip_name.clone()])?;
            params.distinguished_name = DistinguishedName::new();
            params
                .distinguished_name
                .push(DnType::CommonName, ip_name.clone());
            params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
            if ip.is_ipv4() {
                // Older Windows Schannel/curl clients use the DNS name for IP matching.
                params
                    .subject_alt_names
                    .push(SanType::DnsName(ip_name.try_into()?));
            }
            let signing_key = KeyPair::generate()?;
            let cert = params.self_signed(&signing_key)?;
            let identity = TlsIdentity {
                certificate: cert.pem(),
                private_key: signing_key.serialize_pem(),
            };
            let data = tls_storage::encode(&identity)?;
            match write_atomic(&key_path, &data, false) {
                Ok(()) => identity,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    tls_storage::decode(&key_path, &read_identity_file(&key_path)?)?
                }
                Err(error) => return Err(error).context("Guardar a identidade TLS."),
            }
        }
        Err(error) => return Err(error).context("Não foi possível ler a identidade TLS."),
    };
    if read_identity_file(&certificate_path).ok().as_deref()
        != Some(identity.certificate.as_bytes())
    {
        write_atomic(&certificate_path, identity.certificate.as_bytes(), true)?;
    }
    Ok((identity, certificate_path))
}

#[cfg(all(test, windows))]
#[test]
fn windows_tls_identity_is_protected_and_legacy_clients_keep_their_certificate() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let database = directory.path().join("hub.sqlite3");
    let ip = "192.0.2.1".parse()?;
    let (first, certificate) = local_tls_identity(&database, ip)?;
    let key_file = certificate.with_extension("key.json");
    let protected = |bytes: &[u8]| {
        let stored: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        stored["dpapi_current_user"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
            && stored.get("private_key").is_none()
            && !bytes
                .windows(b"PRIVATE KEY".len())
                .any(|s| s == b"PRIVATE KEY")
    };
    assert!(protected(&fs::read(&key_file)?));
    let trusted_certificate = fs::read(&certificate)?;
    assert_eq!(trusted_certificate, first.certificate.as_bytes());

    // This profile is temporary and its generated identity models an earlier installation.
    fs::write(&key_file, serde_json::to_vec(&first)?)?;
    let corrupt = certificate.with_file_name("192-0-2-2.key.json");
    fs::write(&corrupt, b"incomplete")?;
    assert!(migrate_tls_identities(&database).is_err());
    assert_eq!(fs::read(corrupt)?, b"incomplete");
    let encrypted = fs::read(&key_file)?;
    assert!(protected(&encrypted));
    let (migrated, _) = local_tls_identity(&database, ip)?;
    assert_eq!(migrated.private_key, first.private_key);
    assert_eq!(fs::read(&certificate)?, trusted_certificate);
    let (reopened, _) = local_tls_identity(&database, ip)?;
    assert_eq!(reopened.private_key, first.private_key);
    assert_eq!(reopened.certificate, first.certificate);
    assert_eq!(fs::read(&key_file)?, encrypted);
    Ok(())
}
