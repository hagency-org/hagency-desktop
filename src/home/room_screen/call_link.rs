//! The room header's call button: builds the Element Call link for a room.
//!
//! Priority order for resolving the Element Call base URL:
//! 1. Explicit process override via `HAGENCY_CALL_URL` (e.g. demo scripts or
//!    custom self-hosted deployments).
//! 2. Automatic `.well-known/matrix/client` discovery for the signed-in account's
//!    homeserver (`io.element.call` explicit frontend URL, or `https://call.element.io`
//!    fallback when MSC4143 `org.matrix.msc4143.rtc_foci` / `m.rtc_foci` advertises
//!    MatrixRTC support without a custom frontend URL), cached per
//!    `(session_epoch, homeserver)` in memory.
//!
//! Without a validated base URL, the button stays hidden: HTTPS is required,
//! except plain HTTP on a loopback host for local demos, and embedded
//! credentials, queries and fragments are always refused.

use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

use makepad_widgets::{Actions, Cx, SignalToUI};
use matrix_sdk::ruma::RoomId;

use crate::shared::navigation_bar_button::NavigationBarButtonRef;

/// Environment variable naming the Element Call app's base URL.
pub const CALL_URL_ENV: &str = "HAGENCY_CALL_URL";

/// Maximum accepted `.well-known/matrix/client` response body size (64 KiB).
const MAX_WELL_KNOWN_BYTES: usize = 64 * 1024;
const WELL_KNOWN_TIMEOUT: Duration = Duration::from_secs(5);
/// Cooldown before retrying `.well-known/matrix/client` after a transient
/// transport, timeout, or 5xx error (prevents per-frame fetch storms offline).
const WELL_KNOWN_RETRY_BACKOFF: Duration = Duration::from_secs(30);

/// Lightweight UI action posted when background `.well-known` discovery resolves
/// a usable Element Call base URL for the active homeserver.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallLinkDiscovered {
    pub homeserver: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct DiscoveryKey {
    epoch: u64,
    homeserver: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum DiscoveryEntry {
    InFlight,
    RetryAfter(Instant),
    Resolved(Option<String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum WellKnownFetchOutcome {
    Found(String),
    NotConfigured,
    TransientError,
}

static DISCOVERED_BASES: LazyLock<Mutex<HashMap<DiscoveryKey, DiscoveryEntry>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn homeserver_origin(url: &url::Url) -> String {
    url.origin().ascii_serialization()
}

/// The configured or discovered Element Call base URL, if it is a usable http(s) URL.
///
/// `HAGENCY_CALL_URL` takes precedence over `.well-known/matrix/client`. When the env
/// var is unset and a Matrix client is signed in, background `.well-known` discovery
/// is started once per `(session_epoch, homeserver)` and notifies the UI upon completion.
pub fn configured_call_base() -> Option<String> {
    if let Some(env_base) = call_base_from(std::env::var(CALL_URL_ENV).ok().as_deref()) {
        return Some(env_base);
    }
    let client = crate::sliding_sync::get_client()?;
    let epoch = crate::account_session::epoch();
    let homeserver = homeserver_origin(&client.homeserver());
    let key = DiscoveryKey {
        epoch,
        homeserver: homeserver.clone(),
    };
    {
        let mut cache = DISCOVERED_BASES.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = cache.get(&key) {
            match entry {
                DiscoveryEntry::Resolved(base) => return base.clone(),
                DiscoveryEntry::InFlight => return None,
                DiscoveryEntry::RetryAfter(until) if Instant::now() < *until => return None,
                DiscoveryEntry::RetryAfter(_) => {}
            }
        }
        cache.retain(|existing, _| existing.epoch == epoch);
        cache.insert(key.clone(), DiscoveryEntry::InFlight);
    }
    crate::account_session::spawn(async move {
        let outcome = fetch_well_known_call_base_outcome(&client).await;
        if crate::account_session::epoch() != epoch {
            return;
        }
        let discovered = match outcome {
            WellKnownFetchOutcome::Found(base) => {
                let mut cache = DISCOVERED_BASES.lock().unwrap_or_else(|e| e.into_inner());
                cache.insert(key, DiscoveryEntry::Resolved(Some(base.clone())));
                Some(base)
            }
            WellKnownFetchOutcome::NotConfigured => {
                let mut cache = DISCOVERED_BASES.lock().unwrap_or_else(|e| e.into_inner());
                cache.insert(key, DiscoveryEntry::Resolved(None));
                None
            }
            WellKnownFetchOutcome::TransientError => {
                let mut cache = DISCOVERED_BASES.lock().unwrap_or_else(|e| e.into_inner());
                cache.insert(
                    key,
                    DiscoveryEntry::RetryAfter(Instant::now() + WELL_KNOWN_RETRY_BACKOFF),
                );
                None
            }
        };
        if discovered.is_some() {
            Cx::post_action(CallLinkDiscovered { homeserver });
            SignalToUI::set_ui_signal();
        }
    });
    None
}

/// Clears all cached `.well-known` RTC discovery entries.
#[allow(dead_code)]
pub fn clear_discovered_cache() {
    DISCOVERED_BASES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}

/// Builds candidate `/.well-known/matrix/client` URLs for `homeserver` (and, when
/// `homeserver` uses HTTPS and differs from `server_name`, the server's own domain).
/// Non-HTTPS non-loopback origins are refused.
pub fn well_known_urls(homeserver: &url::Url, server_name: Option<&str>) -> Vec<url::Url> {
    let mut urls = Vec::new();
    let hs_scheme_ok = match homeserver.scheme() {
        "https" => true,
        "http" => is_loopback_host(homeserver),
        _ => false,
    };
    if hs_scheme_ok
        && homeserver.host().is_some()
        && let Ok(mut candidate) = url::Url::parse(&homeserver_origin(homeserver))
    {
        candidate.set_path("/.well-known/matrix/client");
        urls.push(candidate);
    }
    if homeserver.scheme() == "https"
        && let Some(server_name) = server_name.map(str::trim).filter(|s| !s.is_empty())
        && let Ok(candidate) = url::Url::parse(&format!("https://{server_name}/.well-known/matrix/client"))
        && candidate.host().is_some()
        && !urls.iter().any(|existing| existing.as_str() == candidate.as_str())
    {
        urls.push(candidate);
    }
    urls
}

/// Extracts and validates an Element Call web frontend base URL from a parsed
/// `.well-known/matrix/client` JSON document.
///
/// Checks:
/// 1. Explicit Element Call web app config (`io.element.call`).
/// 2. Explicit web frontend URLs on MSC4143 / stable RTC foci or
///    `im.vector.riot.e2ee` (`element_call_url`, `widget_url`, `call_url`).
/// 3. If MSC4143 (`org.matrix.msc4143.rtc_foci`) or stable (`m.rtc_foci`)
///    advertises a valid LiveKit focus (`livekit_service_url`) without a custom
///    web frontend URL, falls back cleanly to [`crate::home::room_call_banner::DEFAULT_FALLBACK_CALL_BASE`]
///    (`https://call.element.io`) — NEVER returning `livekit_service_url` itself
///    as an Element Call web frontend URL (that endpoint is a LiveKit JWT token
///    service and 404s on `/room/#?...`).
///
/// Every candidate URL is validated through [`call_base_from`].
pub fn parse_well_known_call_base(json: &serde_json::Value) -> Option<String> {
    let root = json.as_object()?;

    // 1. Explicit Element Call web app configuration.
    if let Some(ec) = root.get("io.element.call") {
        if let Some(raw) = ec.as_str()
            && let Some(valid) = call_base_from(Some(raw))
        {
            return Some(valid);
        }
        if let Some(obj) = ec.as_object() {
            for field in ["widget_url", "url", "base_url", "element_call_url"] {
                if let Some(valid) = call_base_from(obj.get(field).and_then(|v| v.as_str())) {
                    return Some(valid);
                }
            }
        }
    }

    // 2. MSC4143 (`org.matrix.msc4143.rtc_foci`) and stable (`m.rtc_foci`).
    let mut has_valid_rtc_focus = false;
    for key in ["org.matrix.msc4143.rtc_foci", "m.rtc_foci"] {
        let Some(foci) = root.get(key).and_then(|v| v.as_array()) else {
            continue;
        };
        for focus in foci {
            let Some(obj) = focus.as_object() else {
                continue;
            };
            // Explicit Element Call web frontend URL, if advertised on a focus.
            for field in ["element_call_url", "widget_url", "call_url"] {
                if let Some(valid) = call_base_from(obj.get(field).and_then(|v| v.as_str())) {
                    return Some(valid);
                }
            }
            // A valid `livekit_service_url` confirms the homeserver supports MatrixRTC,
            // but it is a JWT token endpoint (NOT a web frontend): record capability so
            // we fall back to `https://call.element.io` if no custom frontend is configured.
            if call_base_from(obj.get("livekit_service_url").and_then(|v| v.as_str())).is_some() {
                has_valid_rtc_focus = true;
            }
        }
    }

    // 3. `im.vector.riot.e2ee` custom web frontend URL fields, if present.
    if let Some(e2ee) = root.get("im.vector.riot.e2ee").and_then(|v| v.as_object()) {
        for field in ["element_call_url", "widget_url", "call_url"] {
            if let Some(valid) = call_base_from(e2ee.get(field).and_then(|v| v.as_str())) {
                return Some(valid);
            }
        }
    }

    if has_valid_rtc_focus {
        return Some(crate::home::room_call_banner::DEFAULT_FALLBACK_CALL_BASE.to_owned());
    }

    None
}

async fn fetch_well_known_call_base_outcome(client: &matrix_sdk::Client) -> WellKnownFetchOutcome {
    let server_name = client.user_id().map(|u| u.server_name().as_str());
    let urls = well_known_urls(&client.homeserver(), server_name);
    if urls.is_empty() {
        return WellKnownFetchOutcome::NotConfigured;
    }
    let mut had_transient_error = false;
    for url in urls {
        let Ok(mut response) = client
            .http_client()
            .get(url)
            .timeout(WELL_KNOWN_TIMEOUT)
            .send()
            .await
        else {
            had_transient_error = true;
            continue;
        };
        let status = response.status();
        if status.is_server_error() || status.as_u16() == 408 || status.as_u16() == 429 {
            had_transient_error = true;
            continue;
        }
        if !status.is_success() {
            continue;
        }
        if response
            .content_length()
            .is_some_and(|len| len > MAX_WELL_KNOWN_BYTES as u64)
        {
            continue;
        }
        let mut body = Vec::new();
        let mut too_large = false;
        let mut stream_error = false;
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if body.len().saturating_add(chunk.len()) > MAX_WELL_KNOWN_BYTES {
                        too_large = true;
                        break;
                    }
                    body.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(_) => {
                    had_transient_error = true;
                    stream_error = true;
                    break;
                }
            }
        }
        if too_large || stream_error {
            continue;
        }
        if let Ok(json) = serde_json::from_slice::<serde_json::Value>(&body)
            && let Some(base) = parse_well_known_call_base(&json)
        {
            return WellKnownFetchOutcome::Found(base);
        }
    }
    if had_transient_error {
        WellKnownFetchOutcome::TransientError
    } else {
        WellKnownFetchOutcome::NotConfigured
    }
}

/// Fetches `/.well-known/matrix/client` from the signed-in client's homeserver
/// (with bounded body size and timeout) and extracts a validated Element Call base URL.
#[cfg(test)]
pub async fn fetch_well_known_call_base(client: &matrix_sdk::Client) -> Option<String> {
    match fetch_well_known_call_base_outcome(client).await {
        WellKnownFetchOutcome::Found(base) => Some(base),
        WellKnownFetchOutcome::NotConfigured | WellKnownFetchOutcome::TransientError => None,
    }
}

/// Validates a raw `HAGENCY_CALL_URL` or `.well-known` base URL value; `None` hides the call button.
/// Accepts `https://` anywhere and `http://` only on loopback hosts, and
/// refuses embedded credentials, queries and fragments.
pub fn call_base_from(raw: Option<&str>) -> Option<String> {
    let parsed = url::Url::parse(raw?.trim()).ok()?;
    let scheme_ok = match parsed.scheme() {
        "https" => true,
        "http" => is_loopback_host(&parsed),
        _ => false,
    };
    let clean = parsed.username().is_empty() && parsed.password().is_none()
        && parsed.query().is_none() && parsed.fragment().is_none();
    (scheme_ok && clean && parsed.host().is_some()).then(|| parsed.as_str().trim_end_matches('/').to_owned())
}

/// Extracts a clean validated Element Call base URL from either a base URL
/// or an Element Call room URL (`<base>/room/#?roomId=...`), stripping the
/// `/room` suffix, query, and fragment before validating via [`call_base_from`].
pub fn call_base_from_room_url(raw_url: &str) -> Option<String> {
    let mut parsed = url::Url::parse(raw_url.trim()).ok()?;
    parsed.set_query(None);
    parsed.set_fragment(None);
    let stripped = parsed
        .path()
        .trim_end_matches('/')
        .strip_suffix("/room")
        .map(str::to_owned);
    if let Some(stripped) = stripped {
        parsed.set_path(&stripped);
    }
    call_base_from(Some(parsed.as_str()))
}

fn is_loopback_host(parsed: &url::Url) -> bool {
    match parsed.host() {
        Some(url::Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// Element Call's room link: `<base>/room/#?roomId=…&viaServers=…`, the
/// same shape Element Call builds for its own share links.
pub fn element_call_room_url(base: &str, room_id: &RoomId) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query.append_pair("roomId", room_id.as_str());
    if let Some(server) = room_id.server_name() {
        query.append_pair("viaServers", server.as_str());
    }
    format!("{}/room/#?{}", base.trim_end_matches('/'), query.finish())
}

/// The link the call button opens for this room, or `None` to hide it.
pub fn room_call_url(room_id: Option<&RoomId>) -> Option<String> {
    Some(element_call_room_url(&configured_call_base()?, room_id?))
}

/// Whether the call button is shown: only with a room and a usable base URL.
pub fn call_button_visible(room_id: Option<&RoomId>) -> bool {
    room_call_url(room_id).is_some()
}

/// Shows or hides the header's call `button` for `room_id`.
pub fn sync_call_button(cx: &mut Cx, button: &NavigationBarButtonRef, room_id: Option<&RoomId>) {
    button.set_visible(cx, call_button_visible(room_id));
}

/// Builds a room Element Call link using the configured/discovered base URL,
/// falling back to `DEFAULT_FALLBACK_CALL_BASE` (`https://call.element.io`) for
/// explicit user-initiated call actions.
pub fn room_call_url_or_default(room_id: &RoomId) -> String {
    let base = configured_call_base()
        .unwrap_or_else(|| crate::home::room_call_banner::DEFAULT_FALLBACK_CALL_BASE.to_owned());
    element_call_room_url(&base, room_id)
}

/// Opens the room's MatrixRTC / Element Call session inside the standalone native
/// OS Call Mini-Window (`CallWindowHost`) when the header call button is clicked.
pub fn handle_call_button(
    cx: &mut Cx,
    button: &NavigationBarButtonRef,
    actions: &Actions,
    room_id: Option<&RoomId>,
    room_name: Option<&str>,
) -> bool {
    if !button.clicked(actions) {
        return false;
    }
    if let (Some(rid), Some(url)) = (room_id, room_call_url(room_id)) {
        cx.action(crate::home::call_window::CallWindowAction::Join {
            room_id: rid.to_owned(),
            room_name: room_name.unwrap_or(rid.as_str()).to_owned(),
            call_url: url,
            with_video: false,
        });
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };

    #[test]
    fn missing_blank_or_non_http_base_hides_the_button() {
        assert_eq!(call_base_from(None), None);
        assert_eq!(call_base_from(Some("  ")), None);
        assert_eq!(call_base_from(Some("not a url")), None);
        assert_eq!(call_base_from(Some("file:///tmp/call")), None);
    }

    #[test]
    fn http_base_is_kept_without_trailing_slash() {
        assert_eq!(call_base_from(Some(" http://127.0.0.1:8093/ ")).as_deref(), Some("http://127.0.0.1:8093"));
    }

    #[test]
    fn plain_http_is_refused_off_loopback() {
        assert_eq!(call_base_from(Some("http://call.example.org")), None);
        assert_eq!(call_base_from(Some("http://10.0.0.5:8093")), None);
        assert_eq!(call_base_from(Some("http://localhost:8093/")).as_deref(), Some("http://localhost:8093"));
        assert_eq!(call_base_from(Some("http://[::1]:8093")).as_deref(), Some("http://[::1]:8093"));
    }

    #[test]
    fn https_is_accepted_but_credentials_query_and_fragment_are_not() {
        assert_eq!(call_base_from(Some("https://call.example.org/app/")).as_deref(), Some("https://call.example.org/app"));
        assert_eq!(call_base_from(Some("https://user:pw@call.example.org")), None);
        assert_eq!(call_base_from(Some("https://call.example.org/?x=1")), None);
        assert_eq!(call_base_from(Some("https://call.example.org/#frag")), None);
    }

    #[test]
    fn room_url_encodes_room_id_and_via_server() {
        let room = RoomId::parse("!abc:localhost:8452").unwrap();
        assert_eq!(
            element_call_room_url("http://127.0.0.1:8094/", &room),
            "http://127.0.0.1:8094/room/#?roomId=%21abc%3Alocalhost%3A8452&viaServers=localhost%3A8452"
        );
    }

    #[test]
    fn no_room_means_no_link() {
        assert_eq!(room_call_url(None), None);
        assert!(!call_button_visible(None));
    }

    #[test]
    fn button_is_shown_only_with_a_room_and_a_configured_base() {
        // Only this test touches the variable, so the set/remove pair cannot race.
        let room = RoomId::parse("!abc:example.org").unwrap();
        unsafe { std::env::remove_var(CALL_URL_ENV) };
        assert!(!call_button_visible(Some(&room)));
        unsafe { std::env::set_var(CALL_URL_ENV, "https://call.example.org") };
        assert!(call_button_visible(Some(&room)));
        assert_eq!(room_call_url(Some(&room)).as_deref(),
            Some("https://call.example.org/room/#?roomId=%21abc%3Aexample.org&viaServers=example.org"));
        unsafe { std::env::remove_var(CALL_URL_ENV) };
    }

    #[test]
    fn well_known_never_uses_livekit_jwt_url_as_web_frontend_and_uses_explicit_or_default() {
        let msc4143 = serde_json::json!({
            "m.homeserver": { "base_url": "https://matrix.example.org" },
            "org.matrix.msc4143.rtc_foci": [
                {
                    "type": "livekit",
                    "livekit_service_url": "https://livekit-jwt.call.example.org/"
                }
            ]
        });
        assert_eq!(
            parse_well_known_call_base(&msc4143).as_deref(),
            Some("https://call.element.io")
        );

        let with_explicit_web = serde_json::json!({
            "io.element.call": { "widget_url": "https://call.example.org/app/" },
            "org.matrix.msc4143.rtc_foci": [
                {
                    "type": "livekit",
                    "livekit_service_url": "https://livekit-jwt.call.example.org"
                }
            ]
        });
        assert_eq!(
            parse_well_known_call_base(&with_explicit_web).as_deref(),
            Some("https://call.example.org/app")
        );

        let stable_rtc = serde_json::json!({
            "m.rtc_foci": [
                { "type": "livekit", "livekit_service_url": "https://rtc.example.org" }
            ]
        });
        assert_eq!(
            parse_well_known_call_base(&stable_rtc).as_deref(),
            Some("https://call.element.io")
        );

        let e2ee_custom = serde_json::json!({
            "im.vector.riot.e2ee": {
                "default": true,
                "element_call_url": "https://e2ee-call.example.org/"
            }
        });
        assert_eq!(
            parse_well_known_call_base(&e2ee_custom).as_deref(),
            Some("https://e2ee-call.example.org")
        );

        let plain_homeserver = serde_json::json!({
            "m.homeserver": { "base_url": "https://matrix.example.org" }
        });
        assert_eq!(parse_well_known_call_base(&plain_homeserver), None);
    }

    #[test]
    fn well_known_rejects_insecure_http_and_credentials_and_falls_back_to_safe_entry() {
        let unsafe_only = serde_json::json!({
            "io.element.call": { "widget_url": "http://insecure.example.org" },
            "org.matrix.msc4143.rtc_foci": [
                { "type": "livekit", "livekit_service_url": "https://user:secret@evil.example.org" },
                { "type": "livekit", "livekit_service_url": "https://call.example.org/?inject=1" },
                { "type": "livekit", "livekit_service_url": "javascript:alert(1)" }
            ]
        });
        assert_eq!(parse_well_known_call_base(&unsafe_only), None);

        let mixed = serde_json::json!({
            "org.matrix.msc4143.rtc_foci": [
                { "type": "livekit", "livekit_service_url": "http://insecure.example.org" },
                { "type": "livekit", "livekit_service_url": "https://safe-livekit.example.org/" }
            ]
        });
        assert_eq!(
            parse_well_known_call_base(&mixed).as_deref(),
            Some("https://call.element.io")
        );
    }

    #[test]
    fn call_base_from_room_url_strips_room_suffix_and_fragment() {
        assert_eq!(
            call_base_from_room_url(
                "https://call.element.io/room/#?roomId=%21abc%3Aexample.org&intent=StartCallAudio"
            )
            .as_deref(),
            Some("https://call.element.io")
        );
        assert_eq!(
            call_base_from_room_url("https://call.example.org/app/room/#?roomId=%21a%3Ab")
                .as_deref(),
            Some("https://call.example.org/app")
        );
        assert_eq!(
            call_base_from_room_url("http://insecure.example.org/room/#?roomId=%21a%3Ab"),
            None
        );
        assert_eq!(
            call_base_from_room_url("https://user:pw@call.example.org/room/#?roomId=%21a%3Ab"),
            None
        );
    }

    #[test]
    fn well_known_urls_respect_https_and_loopback_rules() {
        let https = url::Url::parse("https://matrix.example.org").unwrap();
        let urls = well_known_urls(&https, Some("example.org"));
        assert_eq!(
            urls.iter().map(|u| u.as_str()).collect::<Vec<_>>(),
            vec![
                "https://matrix.example.org/.well-known/matrix/client",
                "https://example.org/.well-known/matrix/client",
            ]
        );

        let loopback = url::Url::parse("http://127.0.0.1:8008").unwrap();
        let urls = well_known_urls(&loopback, Some("example.org"));
        assert_eq!(
            urls.iter().map(|u| u.as_str()).collect::<Vec<_>>(),
            vec!["http://127.0.0.1:8008/.well-known/matrix/client"]
        );

        let remote_http = url::Url::parse("http://insecure.example.org").unwrap();
        assert!(well_known_urls(&remote_http, Some("example.org")).is_empty());
    }

    struct MockWellKnownServer {
        url: String,
        done: Arc<AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl MockWellKnownServer {
        fn new(status: &'static str, body: Vec<u8>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let done = Arc::new(AtomicBool::new(false));
            let stop = done.clone();
            let thread = std::thread::spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    let Ok((mut socket, _)) = listener.accept() else {
                        std::thread::sleep(Duration::from_millis(2));
                        continue;
                    };
                    socket.set_nonblocking(false).unwrap();
                    let _ = socket.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut buf = [0u8; 4096];
                    let _ = socket.read(&mut buf);
                    let req = String::from_utf8_lossy(&buf);
                    if req.contains("GET /.well-known/matrix/client ") {
                        let _ = write!(
                            socket,
                            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = socket.write_all(&body);
                    } else {
                        let _ = write!(
                            socket,
                            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        );
                    }
                }
            });
            Self {
                url,
                done,
                thread: Some(thread),
            }
        }
    }

    impl Drop for MockWellKnownServer {
        fn drop(&mut self) {
            self.done.store(true, Ordering::Release);
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        }
    }

    #[tokio::test]
    async fn fetch_well_known_discovers_msc4143_and_rejects_oversized_or_unsafe_payloads() {
        let valid_body = serde_json::to_vec(&serde_json::json!({
            "org.matrix.msc4143.rtc_foci": [
                { "type": "livekit", "livekit_service_url": "https://livekit.example.org/" }
            ]
        }))
        .unwrap();
        let server = MockWellKnownServer::new("200 OK", valid_body);
        let client = matrix_sdk::Client::builder()
            .http_client(matrix_sdk::reqwest::Client::builder().no_proxy().build().unwrap())
            .homeserver_url(&server.url)
            .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11])
            .build()
            .await
            .unwrap();
        assert_eq!(
            fetch_well_known_call_base(&client).await.as_deref(),
            Some("https://call.element.io")
        );

        let custom_body = serde_json::to_vec(&serde_json::json!({
            "io.element.call": { "widget_url": "https://custom-call.example.org/app/" }
        }))
        .unwrap();
        let custom_server = MockWellKnownServer::new("200 OK", custom_body);
        let custom_client = matrix_sdk::Client::builder()
            .http_client(matrix_sdk::reqwest::Client::builder().no_proxy().build().unwrap())
            .homeserver_url(&custom_server.url)
            .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11])
            .build()
            .await
            .unwrap();
        assert_eq!(
            fetch_well_known_call_base(&custom_client).await.as_deref(),
            Some("https://custom-call.example.org/app")
        );

        let missing = MockWellKnownServer::new("404 Not Found", Vec::new());
        let missing_client = matrix_sdk::Client::builder()
            .http_client(matrix_sdk::reqwest::Client::builder().no_proxy().build().unwrap())
            .homeserver_url(&missing.url)
            .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11])
            .build()
            .await
            .unwrap();
        assert_eq!(
            fetch_well_known_call_base_outcome(&missing_client).await,
            WellKnownFetchOutcome::NotConfigured
        );

        let unavailable = MockWellKnownServer::new("503 Service Unavailable", Vec::new());
        let unavailable_client = matrix_sdk::Client::builder()
            .http_client(matrix_sdk::reqwest::Client::builder().no_proxy().build().unwrap())
            .homeserver_url(&unavailable.url)
            .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11])
            .build()
            .await
            .unwrap();
        assert_eq!(
            fetch_well_known_call_base_outcome(&unavailable_client).await,
            WellKnownFetchOutcome::TransientError
        );

        let oversized = MockWellKnownServer::new("200 OK", vec![b' '; MAX_WELL_KNOWN_BYTES + 16]);
        let oversized_client = matrix_sdk::Client::builder()
            .http_client(matrix_sdk::reqwest::Client::builder().no_proxy().build().unwrap())
            .homeserver_url(&oversized.url)
            .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11])
            .build()
            .await
            .unwrap();
        assert_eq!(fetch_well_known_call_base(&oversized_client).await, None);
    }

    #[test]
    fn discovery_cache_is_isolated_by_session_epoch_and_homeserver() {
        clear_discovered_cache();
        let epoch = crate::account_session::epoch();
        let key_a = DiscoveryKey {
            epoch,
            homeserver: "https://a.example.org".into(),
        };
        let key_b = DiscoveryKey {
            epoch,
            homeserver: "https://b.example.org".into(),
        };
        let key_old = DiscoveryKey {
            epoch: epoch.wrapping_sub(1),
            homeserver: "https://a.example.org".into(),
        };
        {
            let mut cache = DISCOVERED_BASES.lock().unwrap();
            cache.insert(key_a.clone(), DiscoveryEntry::Resolved(Some("https://call-a.example.org".into())));
            cache.insert(key_b.clone(), DiscoveryEntry::Resolved(Some("https://call-b.example.org".into())));
            cache.insert(key_old.clone(), DiscoveryEntry::Resolved(Some("https://stale.example.org".into())));
        }
        {
            let cache = DISCOVERED_BASES.lock().unwrap();
            assert_eq!(
                cache.get(&key_a),
                Some(&DiscoveryEntry::Resolved(Some("https://call-a.example.org".into())))
            );
            assert_eq!(
                cache.get(&key_b),
                Some(&DiscoveryEntry::Resolved(Some("https://call-b.example.org".into())))
            );
            assert_ne!(cache.get(&key_a), cache.get(&key_old));
        }
        clear_discovered_cache();
    }
}
