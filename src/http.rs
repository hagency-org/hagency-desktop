//! TLS configuration shared by Rinx's auxiliary HTTP clients.

#[cfg(any(target_os = "android", target_env = "ohos"))]
pub(crate) fn android_root_certificates() -> Vec<matrix_sdk::reqwest::Certificate> {
    webpki_root_certs::TLS_SERVER_ROOT_CERTS
        .iter()
        .filter_map(|der| matrix_sdk::reqwest::Certificate::from_der(der.as_ref()).ok())
        .collect()
}

pub(crate) fn client_builder() -> matrix_sdk::reqwest::ClientBuilder {
    let builder = matrix_sdk::reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10));
    // reqwest 0.13 defaults to a JVM-backed verifier on Android. Makepad
    // does not initialize that verifier. OHOS also needs bundled trust roots.
    // Keep certificate and hostname checks enabled, as in the Matrix client.
    #[cfg(any(target_os = "android", target_env = "ohos"))]
    let builder = builder.tls_certs_only(android_root_certificates());
    builder
}

/// Shared HTTP connection pool for login/discovery Matrix SDK clients so
/// TCP+TLS handshakes established during server check are reused immediately
/// when starting OAuth browser sign-in or registration.
pub(crate) fn login_client() -> anyhow::Result<matrix_sdk::reqwest::Client> {
    static CLIENT: std::sync::LazyLock<Result<matrix_sdk::reqwest::Client, String>> =
        std::sync::LazyLock::new(|| {
            client_builder()
                .timeout(std::time::Duration::from_secs(60))
                .build()
                .map_err(|error| error.to_string())
        });
    CLIENT
        .as_ref()
        .cloned()
        .map_err(|error| anyhow::anyhow!("Failed to initialize login HTTP client: {error}"))
}
