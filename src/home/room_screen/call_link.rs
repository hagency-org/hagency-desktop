//! The room header's call button: builds the Element Call link for a room.
//!
//! Priority order for resolving the Element Call base URL:
//! 1. Explicit process override via `HAGENCY_CALL_URL` (e.g. demo scripts or
//!    custom self-hosted deployments).
//! 2. Automatic `.well-known/matrix/client` discovery for the signed-in account's
//!    homeserver (MSC4143 `org.matrix.msc4143.rtc_foci`, `m.rtc_foci`,
//!    `io.element.call`, and `im.vector.riot.e2ee`), cached per `(session_epoch,
//!    homeserver)` in memory.
//!
//! Without a validated base URL, the button stays hidden: HTTPS is required,
//! except plain HTTP on a loopback host for local demos, and embedded
//! credentials, queries and fragments are always refused.

use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
    time::Duration,
};

use makepad_widgets::{Actions, Cx, SignalToUI};
use matrix_sdk::ruma::RoomId;

use crate::shared::navigation_bar_button::NavigationBarButtonRef;

/// Environment variable naming the Element Call app's base URL.
pub const CALL_URL_ENV: &str = "HAGENCY_CALL_URL";

/// Maximum accepted `.well-known/matrix/client` response body size (64 KiB).
const MAX_WELL_KNOWN_BYTES: usize = 64 * 1024;
const WELL_KNOWN_TIMEOUT: Duration = Duration::from_secs(5);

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
    Resolved(Option<String>),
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
            return match entry {
                DiscoveryEntry::Resolved(base) => base.clone(),
                DiscoveryEntry::InFlight => None,
            };
        }
        cache.retain(|existing, _| existing.epoch == epoch);
        cache.insert(key.clone(), DiscoveryEntry::InFlight);
    }
    crate::account_session::spawn(async move {
        let discovered = fetch_well_known_call_base(&client).await;
        if crate::account_session::epoch() != epoch {
            return;
        }
        {
            let mut cache = DISCOVERED_BASES.lock().unwrap_or_else(|e| e.into_inner());
            cache.insert(key, DiscoveryEntry::Resolved(discovered.clone()));
        }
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

/// Extracts and validates an Element Call / MatrixRTC base URL from a parsed
/// `.well-known/matrix/client` JSON document.
///
/// Checks:
/// 1. Explicit Element Call web app config (`io.element.call`).
/// 2. MSC4143 / stable RTC foci (`org.matrix.msc4143.rtc_foci`, `m.rtc_foci`),
///    preferring explicit web call URL fields (`element_call_url`, `widget_url`,
///    `call_url`, `url`) and falling back to `livekit_service_url`.
/// 3. `im.vector.riot.e2ee` when it advertises a call/focus URL field.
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
    for key in ["org.matrix.msc4143.rtc_foci", "m.rtc_foci"] {
        let Some(foci) = root.get(key).and_then(|v| v.as_array()) else {
            continue;
        };
        // First pass: explicit Element Call web frontend URL if advertised on a focus.
        for focus in foci {
            let Some(obj) = focus.as_object() else {
                continue;
            };
            for field in ["element_call_url", "widget_url", "call_url", "url"] {
                if let Some(valid) = call_base_from(obj.get(field).and_then(|v| v.as_str())) {
                    return Some(valid);
                }
            }
        }
        // Second pass: LiveKit focus service URL (`type == "livekit"` first, then any focus).
        for prefer_livekit in [true, false] {
            for focus in foci {
                let Some(obj) = focus.as_object() else {
                    continue;
                };
                let is_livekit = obj
                    .get("type")
                    .and_then(|v| v.as_str())
                    .is_some_and(|t| t.eq_ignore_ascii_case("livekit"));
                if prefer_livekit && !is_livekit {
                    continue;
                }
                if let Some(valid) =
                    call_base_from(obj.get("livekit_service_url").and_then(|v| v.as_str()))
                {
                    return Some(valid);
                }
            }
        }
    }

    // 3. `im.vector.riot.e2ee` custom deployment URL fields, if present.
    if let Some(e2ee) = root.get("im.vector.riot.e2ee").and_then(|v| v.as_object()) {
        for field in [
            "element_call_url",
            "widget_url",
            "call_url",
            "livekit_service_url",
            "url",
        ] {
            if let Some(valid) = call_base_from(e2ee.get(field).and_then(|v| v.as_str())) {
                return Some(valid);
            }
        }
    }

    None
}

/// Fetches `/.well-known/matrix/client` from the signed-in client's homeserver
/// (with bounded body size and timeout) and extracts a validated Element Call base URL.
pub async fn fetch_well_known_call_base(client: &matrix_sdk::Client) -> Option<String> {
    let server_name = client.user_id().map(|u| u.server_name().as_str());
    let urls = well_known_urls(&client.homeserver(), server_name);
    for url in urls {
        let Ok(mut response) = client
            .http_client()
            .get(url)
            .timeout(WELL_KNOWN_TIMEOUT)
            .send()
            .await
        else {
            continue;
        };
        if !response.status().is_success() {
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
        while let Ok(Some(chunk)) = response.chunk().await {
            if body.len().saturating_add(chunk.len()) > MAX_WELL_KNOWN_BYTES {
                too_large = true;
                break;
            }
            body.extend_from_slice(&chunk);
        }
        if too_large {
            continue;
        }
        if let Ok(json) = serde_json::from_slice::<serde_json::Value>(&body)
            && let Some(base) = parse_well_known_call_base(&json)
        {
            return Some(base);
        }
    }
    None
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
    fn well_known_parses_msc4143_rtc_foci_and_explicit_element_call_urls() {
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
            Some("https://livekit-jwt.call.example.org")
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
            Some("https://rtc.example.org")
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
            Some("https://safe-livekit.example.org")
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
            Some("https://livekit.example.org")
        );

        let missing = MockWellKnownServer::new("404 Not Found", Vec::new());
        let missing_client = matrix_sdk::Client::builder()
            .http_client(matrix_sdk::reqwest::Client::builder().no_proxy().build().unwrap())
            .homeserver_url(&missing.url)
            .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11])
            .build()
            .await
            .unwrap();
        assert_eq!(fetch_well_known_call_base(&missing_client).await, None);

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
