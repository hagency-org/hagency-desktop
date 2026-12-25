//! Public, credential-free Hagency server admission shared by native clients.
use reqwest::Url;
use serde_json::Value;
use std::{
    collections::HashMap,
    fmt,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

pub(crate) const SHARED_AGENT_E2EE: &str = "shared-agent-e2ee-v1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerMetadata {
    pub product: String,
    pub version: String,
    pub protocol_version: u64,
    pub capabilities: Vec<String>,
    pub homeserver: String,
    pub issuer: String,
    /// Advertised service identity, only when it exactly matches the advertised server.
    /// Callers must still parse it and match the signed-in account's server.
    pub service_mxid: Option<String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdmissionError {
    InvalidServer,
    Unavailable,
    RequestRejected,
    UnsupportedServer,
    UnsupportedProtocol,
    MissingCapabilities,
    InvalidMetadata,
}
impl AdmissionError {
    pub fn code(self) -> &'static str {
        match self {
            Self::InvalidServer => "invalid_server",
            Self::Unavailable => "hagency_server_unavailable",
            Self::RequestRejected => "hagency_server_rejected",
            Self::UnsupportedServer => "unsupported_hagency_server",
            Self::UnsupportedProtocol => "unsupported_hagency_protocol",
            Self::MissingCapabilities => "unsupported_hagency_capabilities",
            Self::InvalidMetadata => "invalid_hagency_metadata",
        }
    }
    pub fn message(self) -> &'static str {
        match self {
            Self::InvalidServer => {
                "Enter a Hagency server HTTPS address (HTTP is allowed only on local loopback)."
            }
            Self::Unavailable => {
                "The Hagency server could not be reached. Check its address and connection, then retry."
            }
            Self::RequestRejected => {
                "The server rejected the Hagency discovery request. Check the server's public address and reverse proxy configuration."
            }
            Self::UnsupportedServer => {
                "Only Hagency servers are supported. Ordinary Matrix homeservers cannot be used to sign in."
            }
            Self::UnsupportedProtocol => {
                "This Hagency server uses an unsupported API version. Update the client or server."
            }
            Self::MissingCapabilities => {
                "This server does not provide the required Hagency OAuth and agent appservice capabilities."
            }
            Self::InvalidMetadata => {
                "The Hagency server metadata is invalid or does not match the requested server address."
            }
        }
    }
}
impl fmt::Display for AdmissionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}
impl std::error::Error for AdmissionError {}
pub fn normalize_origin(value: &str) -> Result<Url, AdmissionError> {
    let url = Url::parse(value).map_err(|_| AdmissionError::InvalidServer)?;
    let loopback = url.host_str().is_some_and(|h| {
        h.eq_ignore_ascii_case("localhost")
            || h.trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    if value.len() > 2048
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
        || !(url.scheme() == "https" || url.scheme() == "http" && loopback)
    {
        return Err(AdmissionError::InvalidServer);
    }
    Ok(url)
}
pub fn validate_metadata(origin: &str, value: &Value) -> Result<ServerMetadata, AdmissionError> {
    let server = normalize_origin(origin)?;
    if value["product"] != "hagency-server" {
        return Err(AdmissionError::UnsupportedServer);
    }
    let protocol_version = value["protocolVersion"]
        .as_u64()
        .filter(|&version| version == 3)
        .ok_or(AdmissionError::UnsupportedProtocol)?;
    let version = value["version"]
        .as_str()
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 128
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || ['.', '-', '+'].contains(&c))
        })
        .ok_or(AdmissionError::InvalidMetadata)?;
    let core = version.split(['-', '+']).next().unwrap_or("");
    let parts = core.split('.').collect::<Vec<_>>();
    if parts.len() != 3
        || parts.iter().any(|part| {
            part.is_empty()
                || !part.bytes().all(|b| b.is_ascii_digit())
                || part.len() > 1 && part.starts_with('0')
        })
    {
        return Err(AdmissionError::InvalidMetadata);
    }
    let capabilities = value["capabilities"]
        .as_array()
        .filter(|a| a.len() <= 64)
        .ok_or(AdmissionError::MissingCapabilities)?;
    let capabilities = capabilities
        .iter()
        .map(|v| {
            v.as_str()
                .filter(|s| !s.is_empty() && s.len() <= 128)
                .map(str::to_owned)
                .ok_or(AdmissionError::InvalidMetadata)
        })
        .collect::<Result<Vec<_>, _>>()?;
    if [
        "pasion-oauth",
        "owner-agent-appservice-v1",
        "global-agent-identity-v2",
        "execution-device-v1",
        "owner-direct-v1",
    ]
    .iter()
    .any(|required| !capabilities.iter().any(|c| c == required))
    {
        return Err(AdmissionError::MissingCapabilities);
    }
    let issuer = server
        .join("/auth/")
        .map_err(|_| AdmissionError::InvalidMetadata)?
        .to_string();
    if value["homeserver"] != server.as_str() || value["issuer"] != issuer {
        return Err(AdmissionError::InvalidMetadata);
    }
    let service_mxid = value["serverName"]
        .as_str()
        .filter(|server| !server.trim().is_empty())
        .map(|server| format!("@_hagency_service:{server}"))
        .filter(|expected| value["serviceMxid"].as_str() == Some(expected.as_str()));
    Ok(ServerMetadata {
        service_mxid,
        product: "hagency-server".into(),
        version: version.into(),
        protocol_version,
        capabilities,
        homeserver: server.to_string(),
        issuer,
    })
}
fn transport_failure(stage: &'static str, error: &reqwest::Error) -> AdmissionError {
    use std::error::Error;
    let mut cause = error.source();
    let mut io_kind = None;
    let mut os_code = None;
    while let Some(source) = cause {
        if let Some(io) = source.downcast_ref::<std::io::Error>() {
            io_kind = Some(io.kind());
            os_code = io.raw_os_error().or(os_code);
        }
        cause = source.source();
    }
    tracing::warn!(stage, code = "hagency_server_unavailable", timeout = error.is_timeout(),
        connect = error.is_connect(), ?io_kind, ?os_code, "Public Hagency discovery failed");
    AdmissionError::Unavailable
}

const DISCOVERY_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const DISCOVERY_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const DISCOVERY_RETRY_BACKOFF: Duration = Duration::from_millis(250);
const DISCOVERY_MAX_ATTEMPTS: usize = 2;
const DISCOVERY_CACHE_TTL: Duration = Duration::from_secs(30);
const DISCOVERY_CACHE_MAX_ENTRIES: usize = 64;

#[derive(Default)]
struct DiscoveryCache {
    entries: HashMap<String, (ServerMetadata, Instant)>,
}

impl DiscoveryCache {
    fn get(&mut self, origin: &str, now: Instant, ttl: Duration) -> Option<ServerMetadata> {
        let (metadata, fetched_at) = self.entries.get(origin)?;
        if now.saturating_duration_since(*fetched_at) < ttl {
            return Some(metadata.clone());
        }
        self.entries.remove(origin);
        None
    }

    fn insert(&mut self, origin: String, metadata: ServerMetadata, now: Instant, ttl: Duration, max: usize) {
        self.entries
            .retain(|_, (_, fetched_at)| now.saturating_duration_since(*fetched_at) < ttl);
        if !self.entries.contains_key(&origin) && self.entries.len() >= max {
            if let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, (_, fetched_at))| *fetched_at)
                .map(|(k, _)| k.clone())
            {
                self.entries.remove(&oldest);
            }
        }
        self.entries.insert(origin, (metadata, now));
    }
}

static DISCOVERY_CACHE: LazyLock<Mutex<DiscoveryCache>> = LazyLock::new(Default::default);

pub async fn discover(origin: &str) -> Result<ServerMetadata, AdmissionError> {
    let server = normalize_origin(origin)?;
    // Cache successful HTTPS discovery responses for a short TTL to avoid
    // repeated remote TLS/HTTP roundtrips across login, daemon auth and room
    // admission. Loopback plaintext HTTP origins stay uncached so local test
    // fixtures and dev mocks always observe live responses.
    let cacheable = server.scheme() == "https";
    if cacheable
        && let Ok(mut cache) = DISCOVERY_CACHE.lock()
        && let Some(cached) = cache.get(server.as_str(), Instant::now(), DISCOVERY_CACHE_TTL)
    {
        return Ok(cached);
    }
    let url = server
        .join("/hagency/api/v1/discovery")
        .map_err(|_| AdmissionError::InvalidServer)?;
    static DISCOVERY_HTTP: LazyLock<reqwest::Result<reqwest::Client>> = LazyLock::new(|| {
        reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(DISCOVERY_CONNECT_TIMEOUT)
            .timeout(DISCOVERY_REQUEST_TIMEOUT)
            .pool_idle_timeout(Duration::from_secs(60))
            .pool_max_idle_per_host(4)
            .build()
    });
    let client = DISCOVERY_HTTP.as_ref().map_err(|e| transport_failure("build", e))?;
    let mut response = {
        let mut attempt = 1;
        loop {
            match client.get(url.clone()).send().await {
                Ok(resp) => break resp,
                Err(error)
                    if attempt < DISCOVERY_MAX_ATTEMPTS
                        && (error.is_timeout() || error.is_connect() || error.is_request()) =>
                {
                    tracing::warn!(
                        stage = "send_retry",
                        attempt,
                        timeout = error.is_timeout(),
                        connect = error.is_connect(),
                        "Retrying Hagency discovery after transient transport error"
                    );
                    attempt += 1;
                    tokio::time::sleep(DISCOVERY_RETRY_BACKOFF).await;
                }
                Err(error) => return Err(transport_failure("send", &error)),
            }
        }
    };
    if response.status().is_server_error() || response.status().as_u16() == 429 {
        tracing::warn!(stage = "http", code = "hagency_server_unavailable",
            status = response.status().as_u16(), "Public Hagency discovery failed");
        return Err(AdmissionError::Unavailable);
    }
    if matches!(response.status().as_u16(), 401 | 403) {
        return Err(AdmissionError::RequestRejected);
    }
    if !response.status().is_success() {
        return Err(AdmissionError::UnsupportedServer);
    }
    let mut raw = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| transport_failure("read_body", &e))?
    {
        if raw.len() + chunk.len() > 16_384 {
            return Err(AdmissionError::InvalidMetadata);
        }
        raw.extend_from_slice(&chunk);
    }
    let value = serde_json::from_slice(&raw).map_err(|_| AdmissionError::UnsupportedServer)?;
    let validated = validate_metadata(server.as_str(), &value)?;
    if cacheable
        && let Ok(mut cache) = DISCOVERY_CACHE.lock()
    {
        cache.insert(
            server.to_string(),
            validated.clone(),
            Instant::now(),
            DISCOVERY_CACHE_TTL,
            DISCOVERY_CACHE_MAX_ENTRIES,
        );
    }
    Ok(validated)
}
/// Stable storage namespace for the same embedded identity provider. This is
/// never used as an OAuth endpoint or accepted as an advertised issuer.
pub(crate) fn profile_storage_namespace(origin: &str) -> String {
    format!("{origin}_pasion/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn metadata() -> Value {
        json!({"product":"hagency-server","version":"0.1.0","protocolVersion":3,"capabilities":["pasion-oauth","owner-agent-appservice-v1","global-agent-identity-v2","execution-device-v1","owner-direct-v1"],"homeserver":"https://hagency.test/","issuer":"https://hagency.test/auth/"})
    }
    #[test]
    fn discovery_only_exposes_the_declared_servers_exact_service() {
        let mut value = metadata();
        value["serverName"] = json!("example.org");
        for id in ["@other:example.org", "@_hagency_service:foreign.org", "@_hagency_service:example.org"] {
            value["serviceMxid"] = json!(id);
            let metadata = validate_metadata("https://hagency.test/", &value).unwrap();
            assert_eq!(metadata.service_mxid.as_deref(), (id=="@_hagency_service:example.org").then_some(id));
        }
    }

    #[test]
    fn service_mxid_requires_the_exact_discovered_identity() {
        let mut value = metadata();
        let service = |v: &Value| {
            validate_metadata("https://hagency.test/", v)
                .unwrap()
                .service_mxid
        };
        assert_eq!(service(&value), None);
        value["serviceMxid"] = json!("@_hagency_service:matrix.test:8448");
        assert_eq!(service(&value), None);
        value["serverName"] = json!("matrix.test:8448");
        assert_eq!(
            service(&value).as_deref(),
            Some("@_hagency_service:matrix.test:8448")
        );
        for mxid in [
            json!(null),
            json!(false),
            json!("@admin:matrix.test:8448"),
            json!("@_hagency_service:other.test"),
            json!("@_hagency_service:matrix.test:8448 "),
        ] {
            value["serviceMxid"] = mxid;
            assert_eq!(service(&value), None);
        }
        value["serverName"] = json!("");
        value["serviceMxid"] = json!("@_hagency_service:");
        assert_eq!(service(&value), None);
    }

    #[test]
    fn ordinary_matrix_and_service_identity_alone_cannot_gain_admission() {
        for value in [
            json!({"versions":["v1.12"]}),
            json!({"protocolVersion":3,"serviceMxid":"@hagency_appservice:test","homeserver":"https://hagency.test/","issuer":"https://hagency.test/auth/"}),
        ] {
            assert_eq!(
                validate_metadata("https://hagency.test/", &value),
                Err(AdmissionError::UnsupportedServer)
            );
        }
        let server = validate_metadata("https://hagency.test/", &metadata()).unwrap();
        assert_eq!(server.version, "0.1.0");
        assert_eq!(server.protocol_version, 3);
    }
    #[test]
    fn admission_requires_supported_protocol_capabilities_and_same_origin_issuer() {
        let mut value = metadata();
        for version in [1, 2, 4] {
            value["protocolVersion"] = json!(version);
            assert_eq!(
                validate_metadata("https://hagency.test/", &value),
                Err(AdmissionError::UnsupportedProtocol)
            );
        }
        value = metadata();
        value["capabilities"] = json!(["pasion-oauth"]);
        assert_eq!(
            validate_metadata("https://hagency.test/", &value),
            Err(AdmissionError::MissingCapabilities)
        );
        value = metadata();
        value["issuer"] = json!("https://foreign.test/auth/");
        assert_eq!(
            validate_metadata("https://hagency.test/", &value),
            Err(AdmissionError::InvalidMetadata)
        );
        value = metadata();
        value["homeserver"] = json!("https://foreign.test/");
        assert_eq!(
            validate_metadata("https://hagency.test/", &value),
            Err(AdmissionError::InvalidMetadata)
        );
        value = metadata();
        value["version"] = Value::Null;
        assert_eq!(
            validate_metadata("https://hagency.test/", &value),
            Err(AdmissionError::InvalidMetadata)
        );
    }
    #[test]
    fn plaintext_origins_are_only_explicit_loopback_not_local_network_names() {
        for origin in ["http://localhost/", "http://127.0.0.1/", "http://[::1]/"] {
            assert!(normalize_origin(origin).is_ok());
        }
        for origin in [
            "http://hagency.local/",
            "http://evil.localhost/",
            "http://192.168.1.1/",
            "https://u:p@hagency.test/",
            "https://hagency.test/?x=1",
        ] {
            assert!(normalize_origin(origin).is_err());
        }
    }
    #[tokio::test]
    #[ignore = "requires a reachable Hagency HTTPS server trusted by the standard system certificate store"]
    async fn installed_system_ca_https_hagency_admission_probe() {
        let origin =
            std::env::var("HAGENCY_ADMISSION_TEST_ORIGIN").expect("set HTTPS server origin");
        assert!(origin.starts_with("https://"));
        let metadata = discover(&origin)
            .await
            .expect("standard HTTPS certificate/hostname and Hagency metadata validation");
        assert_eq!(metadata.product, "hagency-server");
        assert_eq!(metadata.protocol_version, 3);
    }
    #[tokio::test]
    async fn public_http_admission_never_follows_redirects_or_reads_credentials_for_matrix() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for (status, body, expected) in [
            (
                "200 OK",
                r#"{"versions":["v1.12"]}"#.to_string(),
                AdmissionError::UnsupportedServer,
            ),
            (
                "404 Not Found",
                "{}".into(),
                AdmissionError::UnsupportedServer,
            ),
            ("302 Found", "{}".into(), AdmissionError::UnsupportedServer),
            (
                "401 Unauthorized",
                r#"{"code":"native_origin_required"}"#.into(),
                AdmissionError::RequestRejected,
            ),
            (
                "403 Forbidden",
                r#"{"code":"origin_forbidden"}"#.into(),
                AdmissionError::RequestRejected,
            ),
            (
                "429 Too Many Requests",
                "{}".into(),
                AdmissionError::Unavailable,
            ),
            (
                "200 OK",
                " ".repeat(16_385),
                AdmissionError::InvalidMetadata,
            ),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let origin = format!("http://{}/", listener.local_addr().unwrap());
            let task = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = [0; 4096];
                let n = socket.read(&mut request).await.unwrap();
                let request = String::from_utf8_lossy(&request[..n]);
                assert!(request.starts_with("GET /hagency/api/v1/discovery "));
                assert!(!request.to_lowercase().contains("authorization:"));
                let response = format!(
                    "HTTP/1.1 {status}\r\nLocation: https://foreign.invalid/\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            });
            assert_eq!(discover(&origin).await, Err(expected));
            task.await.unwrap();
        }
        struct ForbiddenSource;
        impl crate::native_owner::MatrixTokenSource for ForbiddenSource {
            fn access_token(
                &self,
            ) -> std::pin::Pin<
                Box<
                    dyn std::future::Future<
                            Output = Result<
                                crate::native_owner::MatrixAccessToken,
                                crate::native_owner::NativeError,
                            >,
                        > + Send
                        + '_,
                >,
            > {
                panic!("ordinary Matrix must be rejected before touching SDK credentials");
            }
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}/", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            let read = socket.read(&mut request).await.unwrap();
            assert!(read > 0);
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .await
                .unwrap();
        });
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let error = crate::native_owner::NativeOwner::open_with_matrix(
            &root.path().join("state"),
            &origin,
            "@owner:test",
            std::sync::Arc::new(ForbiddenSource),
        )
        .await
        .err()
        .unwrap();
        assert_eq!(error.code, "unsupported_hagency_server");
        task.await.unwrap();
    }
    #[tokio::test]
    async fn discovery_retries_once_after_transient_transport_drop() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}/", listener.local_addr().unwrap());
        let expected_origin = origin.clone();
        let task = tokio::spawn(async move {
            // First attempt: close TCP stream immediately without sending HTTP response.
            let (first, _) = listener.accept().await.unwrap();
            drop(first);

            // Second attempt: serve valid discovery metadata.
            let (mut second, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            let n = second.read(&mut request).await.unwrap();
            assert!(String::from_utf8_lossy(&request[..n]).starts_with("GET /hagency/api/v1/discovery "));
            let body = serde_json::json!({
                "product": "hagency-server",
                "version": "0.1.0",
                "protocolVersion": 3,
                "capabilities": [
                    "pasion-oauth",
                    "owner-agent-appservice-v1",
                    "global-agent-identity-v2",
                    "execution-device-v1",
                    "owner-direct-v1"
                ],
                "homeserver": expected_origin,
                "issuer": format!("{expected_origin}auth/"),
            })
            .to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            second.write_all(response.as_bytes()).await.unwrap();
        });
        let metadata = discover(&origin)
            .await
            .expect("discovery should succeed on retry");
        assert_eq!(metadata.product, "hagency-server");
        task.await.unwrap();
    }

    #[test]
    fn discovery_cache_respects_ttl_bounds_and_origin_isolation() {
        let mut cache = DiscoveryCache::default();
        let t0 = Instant::now();
        let ttl = Duration::from_secs(30);
        let meta_a = validate_metadata("https://hagency.test/", &metadata()).unwrap();
        let mut b_val = metadata();
        b_val["homeserver"] = json!("https://other.test/");
        b_val["issuer"] = json!("https://other.test/auth/");
        let meta_b = validate_metadata("https://other.test/", &b_val).unwrap();

        cache.insert("https://hagency.test/".into(), meta_a.clone(), t0, ttl, 2);
        cache.insert(
            "https://other.test/".into(),
            meta_b.clone(),
            t0 + Duration::from_secs(5),
            ttl,
            2,
        );
        assert_eq!(
            cache.get("https://hagency.test/", t0 + Duration::from_secs(10), ttl),
            Some(meta_a.clone())
        );
        assert_eq!(
            cache.get("https://other.test/", t0 + Duration::from_secs(10), ttl),
            Some(meta_b.clone())
        );
        // Bounded capacity evicts the oldest entry (meta_a at t0).
        let mut c_val = metadata();
        c_val["homeserver"] = json!("https://third.test/");
        c_val["issuer"] = json!("https://third.test/auth/");
        let meta_c = validate_metadata("https://third.test/", &c_val).unwrap();
        cache.insert(
            "https://third.test/".into(),
            meta_c.clone(),
            t0 + Duration::from_secs(10),
            ttl,
            2,
        );
        assert_eq!(
            cache.get("https://hagency.test/", t0 + Duration::from_secs(11), ttl),
            None
        );
        assert_eq!(
            cache.get("https://other.test/", t0 + Duration::from_secs(11), ttl),
            Some(meta_b)
        );
        // Expired entries are evicted on read.
        assert_eq!(
            cache.get("https://third.test/", t0 + Duration::from_secs(41), ttl),
            None
        );
    }
}
