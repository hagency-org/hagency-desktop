//! HarmonyOS NEXT (`target_env = "ohos"`) ArkTS <-> Rust N-API bridge.
//!
//! Provides:
//! - Sandbox directory injection from `EntryAbility.onCreate` (`rinx_init_ohos_env` -> JS `rinxInitOhosEnv`)
//! - Native document and media picker requests and descriptor handoff
//! - Outbound external browser URL queue (`rinx_request_open_url` / `rinx_take_open_url` -> JS `rinxTakeOpenUrl`)
//! - Inbound `Want` deep-link URI callback queue + UI signal wakeup (`rinx_deliver_open_url` -> JS `rinxDeliverOpenUrl`)

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use makepad_widgets::SignalToUI;
#[cfg(target_env = "ohos")]
use napi_derive_ohos::napi;
use url::Url;

/// Environment variable storing the injected OpenHarmony application files directory.
pub const OHOS_FILES_DIR_ENV: &str = "HAGENCY_OHOS_FILES_DIR";
/// Environment variable storing the injected OpenHarmony application cache directory.
pub const OHOS_CACHE_DIR_ENV: &str = "HAGENCY_OHOS_CACHE_DIR";
/// Environment variable storing the injected OpenHarmony application temp directory.
pub const OHOS_TEMP_DIR_ENV: &str = "HAGENCY_OHOS_TEMP_DIR";

const MAX_OPEN_URL_BYTES: usize = 8192;
const MAX_INCOMING_URI_BYTES: usize = 8192;
const MAX_QUEUE_LEN: usize = 32;

/// Sandbox directories injected by `EntryAbility.onCreate`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OhosEnvDirs {
    pub files_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub temp_dir: PathBuf,
}

#[derive(Clone, Debug)]
struct QueuedOpenUrl {
    url: String,
    is_oauth: bool,
}

static OHOS_ENV_DIRS: LazyLock<Mutex<Option<OhosEnvDirs>>> = LazyLock::new(|| Mutex::new(None));
static OPEN_URL_QUEUE: LazyLock<Mutex<VecDeque<QueuedOpenUrl>>> =
    LazyLock::new(|| Mutex::new(VecDeque::new()));
static HAS_OUTBOUND_OPEN_URLS: AtomicBool = AtomicBool::new(false);
static INCOMING_OPEN_URL_QUEUE: LazyLock<Mutex<VecDeque<String>>> =
    LazyLock::new(|| Mutex::new(VecDeque::new()));
static HAS_INCOMING_OPEN_URLS: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
pub(crate) static OHOS_BRIDGE_TEST_LOCK: LazyLock<tokio::sync::Mutex<()>> =
    LazyLock::new(|| tokio::sync::Mutex::new(()));

fn validate_sandbox_dir(raw: &str) -> Option<PathBuf> {
    if raw.is_empty() || raw.contains('\0') || raw.chars().any(char::is_control) {
        return None;
    }
    let path = Path::new(raw);
    if !(path.is_absolute() || raw.starts_with('/')) {
        return None;
    }
    Some(path.to_path_buf())
}

/// Injects HarmonyOS sandbox directories from `EntryAbility.onCreate`.
///
/// Exported to ArkTS as `rinxInitOhosEnv(filesDir: string, cacheDir: string, tempDir: string): boolean`.
#[cfg_attr(target_env = "ohos", napi)]
pub fn rinx_init_ohos_env(files_dir: String, cache_dir: String, temp_dir: String) -> bool {
    let Some(files_path) = validate_sandbox_dir(&files_dir) else {
        return false;
    };
    let cache_path = if cache_dir.is_empty() {
        files_path.join("cache")
    } else {
        match validate_sandbox_dir(&cache_dir) {
            Some(path) => path,
            None => return false,
        }
    };
    let temp_path = if temp_dir.is_empty() {
        files_path.join("temp")
    } else {
        match validate_sandbox_dir(&temp_dir) {
            Some(path) => path,
            None => return false,
        }
    };

    let dirs = OhosEnvDirs {
        files_dir: files_path,
        cache_dir: cache_path,
        temp_dir: temp_path,
    };

    let mut slot = OHOS_ENV_DIRS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if slot.as_ref() == Some(&dirs) {
        return true;
    }
    // SAFETY: Invoked during `EntryAbility.onCreate` initialization before
    // background tasks read these variables; writes are serialized under `OHOS_ENV_DIRS`.
    unsafe {
        std::env::set_var(OHOS_FILES_DIR_ENV, &dirs.files_dir);
        std::env::set_var(OHOS_CACHE_DIR_ENV, &dirs.cache_dir);
        std::env::set_var(OHOS_TEMP_DIR_ENV, &dirs.temp_dir);
        #[cfg(target_env = "ohos")]
        if std::env::var_os("HAGENCY_DESKTOP_DATA_DIR").is_none() {
            std::env::set_var("HAGENCY_DESKTOP_DATA_DIR", &dirs.files_dir);
        }
    }
    #[cfg(target_env = "ohos")]
    robius_file_picker::ohos::set_temp_dir(dirs.temp_dir.clone());
    *slot = Some(dirs);
    true
}

/// Returns the HarmonyOS sandbox directories injected via [`rinx_init_ohos_env`], if any.
pub fn ohos_env_dirs() -> Option<OhosEnvDirs> {
    OHOS_ENV_DIRS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// Returns the injected HarmonyOS files directory, if set.
pub fn ohos_files_dir() -> Option<PathBuf> {
    ohos_env_dirs().map(|dirs| dirs.files_dir)
}

/// Returns the injected HarmonyOS cache directory, if set.
pub fn ohos_cache_dir() -> Option<PathBuf> {
    ohos_env_dirs().map(|dirs| dirs.cache_dir)
}

/// Returns the injected HarmonyOS temp directory, if set.
pub fn ohos_temp_dir() -> Option<PathBuf> {
    ohos_env_dirs().map(|dirs| dirs.temp_dir)
}

/// The ability polls once per request. Only the request ID and picker kind cross
/// this boundary; the selected bytes remain on the native side.
#[cfg(target_env = "ohos")]
#[napi]
pub fn rinx_take_picker() -> String {
    let Some(request) = robius_file_picker::ohos::take_picker() else {
        return String::new();
    };
    serde_json::json!({ "id": request.id, "kind": request.kind }).to_string()
}

/// The ability retains ownership of `fd` and closes it on return, even when
/// this response is stale. A matching success duplicates the descriptor here.
#[cfg(target_env = "ohos")]
#[napi]
pub fn rinx_finish_picker(id: String, status: i32, fd: i32, name: String, mime: String) -> bool {
    robius_file_picker::ohos::finish_picker(&id, status, fd, name, mime)
}

/// Validates an outbound external URL before handing it to HarmonyOS `openLink` / `startAbility`.
///
/// Only `https://`, `http://`, and `mailto:` are allowed; all other schemes (such as
/// `javascript:`, `file:`, `data:`, `intent:`, `tel:`, etc.) and control characters are rejected.
pub fn validate_external_open_url(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("URL is empty");
    }
    if trimmed.len() > MAX_OPEN_URL_BYTES {
        return Err("URL exceeds maximum allowed length");
    }
    if trimmed.chars().any(char::is_control) {
        return Err("URL contains control characters");
    }
    let parsed = Url::parse(trimmed).map_err(|_| "Invalid URL")?;
    match parsed.scheme() {
        "https" | "http" => {
            let after_scheme = trimmed.get(parsed.scheme().len()..).unwrap_or_default();
            if !after_scheme.starts_with("://") || after_scheme.starts_with(":///") {
                return Err("HTTP(S) URL must use scheme://host format");
            }
            if parsed.host_str().is_none_or(str::is_empty) {
                return Err("HTTP(S) URL must include a host");
            }
            Ok(parsed.into())
        }
        "mailto" => {
            if parsed.path().trim().is_empty() {
                return Err("mailto URL must include a recipient");
            }
            Ok(parsed.into())
        }
        _ => Err("Unsupported or unsafe URL scheme"),
    }
}

fn enqueue_open_url(raw: &str, is_oauth: bool) -> Result<(), &'static str> {
    let validated = validate_external_open_url(raw)?;
    let mut queue = OPEN_URL_QUEUE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if queue.len() >= MAX_QUEUE_LEN {
        queue.pop_front();
    }
    queue.push_back(QueuedOpenUrl {
        url: validated,
        is_oauth,
    });
    HAS_OUTBOUND_OPEN_URLS.store(true, Ordering::Release);
    Ok(())
}

/// Enqueues an external URL (`https://`, `http://`, or `mailto:`) for ArkTS to open
/// in the system browser via `context.openLink` / `startAbility`.
///
/// Rust-internal helper (not exported to ArkTS). Returns `true` when validated and queued.
pub fn rinx_request_open_url(url: String) -> bool {
    enqueue_open_url(&url, false).is_ok()
}

/// Enqueues an OAuth/SSO authorization URL so it can be cancelled cleanly by `CancelSsoLogin`
/// if ArkTS has not yet consumed it.
#[cfg(any(test, target_env = "ohos"))]
pub(crate) fn request_open_oauth_url(url: &str) -> Result<(), &'static str> {
    enqueue_open_url(url, true)
}

/// Pops the next queued external URL in FIFO order for ArkTS to open.
/// Returns an empty string when the queue is empty.
///
/// Exported to ArkTS as `rinxTakeOpenUrl(): string`.
#[cfg_attr(target_env = "ohos", napi)]
pub fn rinx_take_open_url() -> String {
    if !HAS_OUTBOUND_OPEN_URLS.load(Ordering::Acquire) {
        return String::new();
    }
    let mut queue = OPEN_URL_QUEUE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let next = queue
        .pop_front()
        .map(|entry| entry.url)
        .unwrap_or_default();
    if queue.is_empty() {
        HAS_OUTBOUND_OPEN_URLS.store(false, Ordering::Release);
    }
    next
}

fn is_accepted_incoming_uri(raw: &str) -> bool {
    if raw.is_empty() || raw.len() > MAX_INCOMING_URI_BYTES || raw.chars().any(char::is_control) {
        return false;
    }
    if super::homeserver::is_mobile_oauth_callback_prefix(raw) {
        return true;
    }
    if crate::matrix_links::parse(raw).is_some() {
        return true;
    }
    Url::parse(raw)
        .ok()
        .is_some_and(|url| url.scheme() == super::homeserver::MOBILE_OAUTH_CALLBACK_SCHEME)
}

/// Delivers an incoming HarmonyOS `Want.uri` deep link (from `EntryAbility.onCreate` or
/// `EntryAbility.onNewWant`) into a thread-safe queue and wakes the UI thread via
/// [`SignalToUI::set_ui_signal`].
///
/// Exported to ArkTS as `rinxDeliverOpenUrl(uri: string): boolean`.
#[cfg_attr(target_env = "ohos", napi)]
pub fn rinx_deliver_open_url(uri: String) -> bool {
    let trimmed = uri.trim();
    if !is_accepted_incoming_uri(trimmed) {
        return false;
    }
    {
        let mut queue = INCOMING_OPEN_URL_QUEUE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if queue.len() >= MAX_QUEUE_LEN {
            queue.pop_front();
        }
        queue.push_back(trimmed.to_owned());
        HAS_INCOMING_OPEN_URLS.store(true, Ordering::Release);
    }
    SignalToUI::set_ui_signal();
    true
}

/// Drains queued HarmonyOS `Want` deep-link URIs on the UI thread, delivering OAuth
/// callbacks to the mobile PKCE state machine and routing Matrix permalinks.
pub(crate) fn process_incoming_open_urls() -> usize {
    if !HAS_INCOMING_OPEN_URLS.load(Ordering::Acquire) {
        return 0;
    }
    let drained: Vec<String> = {
        let mut queue = INCOMING_OPEN_URL_QUEUE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        HAS_INCOMING_OPEN_URLS.store(false, Ordering::Release);
        queue.drain(..).collect()
    };
    let mut handled = 0;
    for uri in drained {
        if super::homeserver::try_consume_mobile_oauth_callback(&uri) {
            handled += 1;
        } else if crate::matrix_links::open(&uri) {
            handled += 1;
        }
    }
    handled
}

/// Clears any pending OAuth launch URLs and stale queued OAuth callback URIs
/// when mobile SSO/OAuth is cancelled or times out, preserving unrelated links.
pub fn clear_pending_oauth_bridge_state() {
    {
        let mut out_queue = OPEN_URL_QUEUE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        out_queue.retain(|entry| !entry.is_oauth);
        if out_queue.is_empty() {
            HAS_OUTBOUND_OPEN_URLS.store(false, Ordering::Release);
        }
    }
    {
        let mut in_queue = INCOMING_OPEN_URL_QUEUE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        in_queue.retain(|uri| !super::homeserver::is_mobile_oauth_callback_prefix(uri));
        if in_queue.is_empty() {
            HAS_INCOMING_OPEN_URLS.store(false, Ordering::Release);
        }
    }
}

#[cfg(test)]
pub(crate) fn reset_for_tests() {
    {
        let mut out_queue = OPEN_URL_QUEUE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        out_queue.clear();
        HAS_OUTBOUND_OPEN_URLS.store(false, Ordering::Release);
    }
    {
        let mut in_queue = INCOMING_OPEN_URL_QUEUE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        in_queue.clear();
        HAS_INCOMING_OPEN_URLS.store(false, Ordering::Release);
    }
}

#[cfg(test)]
pub(crate) fn pending_incoming_open_url_count() -> usize {
    INCOMING_OPEN_URL_QUEUE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn init_ohos_env_validates_paths_and_records_sandbox_dirs() {
        let _serial = OHOS_BRIDGE_TEST_LOCK.lock().await;
        reset_for_tests();

        assert!(!rinx_init_ohos_env(String::new(), "/cache".into(), "/tmp".into()));
        assert!(!rinx_init_ohos_env("relative/files".into(), "/cache".into(), "/tmp".into()));
        assert!(!rinx_init_ohos_env("/files".into(), "relative/cache".into(), "/tmp".into()));
        assert!(!rinx_init_ohos_env("/files".into(), "/cache".into(), "relative/tmp".into()));
        assert!(!rinx_init_ohos_env("/files\0evil".into(), "/cache".into(), "/tmp".into()));

        let files = "/data/storage/el2/base/haps/entry/files";
        let cache = "/data/storage/el2/base/haps/entry/cache";
        let temp = "/data/storage/el2/base/haps/entry/temp";
        assert!(rinx_init_ohos_env(files.into(), cache.into(), temp.into()));
        assert_eq!(ohos_files_dir(), Some(PathBuf::from(files)));
        assert_eq!(ohos_cache_dir(), Some(PathBuf::from(cache)));
        assert_eq!(ohos_temp_dir(), Some(PathBuf::from(temp)));
        assert_eq!(std::env::var(OHOS_FILES_DIR_ENV).as_deref(), Ok(files));
        assert_eq!(std::env::var(OHOS_CACHE_DIR_ENV).as_deref(), Ok(cache));
        assert_eq!(std::env::var(OHOS_TEMP_DIR_ENV).as_deref(), Ok(temp));

        // Empty cache/temp fall back to subdirs under files_dir.
        assert!(rinx_init_ohos_env(files.into(), String::new(), String::new()));
        assert_eq!(ohos_cache_dir(), Some(PathBuf::from(files).join("cache")));
        assert_eq!(ohos_temp_dir(), Some(PathBuf::from(files).join("temp")));
    }

    #[tokio::test]
    async fn open_url_queue_filters_dangerous_schemes_and_preserves_fifo() {
        let _serial = OHOS_BRIDGE_TEST_LOCK.lock().await;
        reset_for_tests();

        for rejected in [
            "",
            "   ",
            "javascript:alert(1)",
            "JAVASCRIPT:alert(1)",
            "file:///etc/passwd",
            "data:text/html,<script>alert(1)</script>",
            "vbscript:msgbox(1)",
            "intent://scan/#Intent;end",
            "content://com.example/secret",
            "tel:+1234567890",
            "ftp://example.org/file",
            "org.hagency.hagency:/oauth/callback?code=a&state=b",
            "mailto:",
            "mailto:   ",
            "https://example.org/a\r\nb",
            "https://example.org/a\0b",
            "http:///missing-host",
            "not a url",
        ] {
            assert!(
                !rinx_request_open_url(rejected.to_owned()),
                "expected URL to be rejected: {rejected:?}"
            );
        }
        assert_eq!(rinx_take_open_url(), "");

        let oversized = format!("https://hagency.org/{}", "a".repeat(9000));
        assert!(!rinx_request_open_url(oversized));

        assert!(rinx_request_open_url("https://hagency.org/auth/authorize?client_id=abc".into()));
        assert!(rinx_request_open_url("http://127.0.0.1:8080/login".into()));
        assert!(rinx_request_open_url("mailto:support@hagency.org?subject=Help".into()));

        assert_eq!(
            rinx_take_open_url(),
            "https://hagency.org/auth/authorize?client_id=abc"
        );
        assert_eq!(rinx_take_open_url(), "http://127.0.0.1:8080/login");
        assert_eq!(rinx_take_open_url(), "mailto:support@hagency.org?subject=Help");
        assert_eq!(rinx_take_open_url(), "");
    }

    #[tokio::test]
    async fn deliver_open_url_validates_queues_and_clear_only_removes_oauth_entries() {
        let _serial = OHOS_BRIDGE_TEST_LOCK.lock().await;
        reset_for_tests();

        for bad in [
            "",
            "   ",
            "javascript:alert(1)",
            "file:///data/secret",
            "https://evil.example/phish",
            "org.hagency.hagency:/oauth/callback?code=a\r\n&state=b",
        ] {
            assert!(
                !rinx_deliver_open_url(bad.to_owned()),
                "expected incoming URI to be rejected: {bad:?}"
            );
        }
        assert_eq!(pending_incoming_open_url_count(), 0);

        // Queue one normal link + one OAuth launch link, and one OAuth callback.
        assert!(rinx_request_open_url("https://hagency.org/docs".into()));
        assert!(request_open_oauth_url("https://hagency.org/auth/authorize?state=xyz").is_ok());
        assert!(rinx_deliver_open_url(
            "org.hagency.hagency://oauth/callback?code=abc&state=xyz".into()
        ));
        assert_eq!(pending_incoming_open_url_count(), 1);

        // Clearing OAuth state drops the OAuth launch URL and OAuth callback, keeping normal links.
        clear_pending_oauth_bridge_state();
        assert_eq!(pending_incoming_open_url_count(), 0);
        assert_eq!(rinx_take_open_url(), "https://hagency.org/docs");
        assert_eq!(rinx_take_open_url(), "");
    }
}
