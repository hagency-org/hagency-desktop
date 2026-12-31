//! Native meeting discovery. A focus token service is not a meeting origin.
//! Plain HTTP must be selected explicitly via environment (guest-only; OpenID tokens require HTTPS).

use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
    time::Duration,
};

use makepad_widgets::{Actions, Cx, SignalToUI};
use matrix_sdk::ruma::RoomId;

use crate::shared::navigation_bar_button::NavigationBarButtonRef;

/// Environment variable naming the Hagency Meet app's base URL.
pub const CALL_URL_ENV: &str = "HAGENCY_CALL_URL";

/// Maximum accepted `.well-known/matrix/client` response body size (64 KiB).
const MAX_WELL_KNOWN_BYTES: usize = 64 * 1024;
const WELL_KNOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// Lightweight UI action posted when background `.well-known` discovery resolves
/// a usable Hagency Meet base URL for the active homeserver.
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

pub(crate) fn override_base() -> Option<String> {
    ["HAGENCY_MEET_URL", CALL_URL_ENV]
        .into_iter()
        .find_map(|key| {
            let raw = std::env::var(key).ok()?;
            explicit_env_base(&raw)
        })
}

fn explicit_env_base(raw: &str) -> Option<String> {
    call_base_from(Some(raw)).or_else(|| {
        let url = url::Url::parse(raw.trim()).ok()?;
        (url.scheme() == "http"
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none())
        .then(|| url.as_str().trim_end_matches('/').to_owned())
    })
}

pub fn configured_call_base() -> Option<String> {
    if let Some(base) = override_base() {
        return Some(base);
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
        && let Ok(candidate) =
            url::Url::parse(&format!("https://{server_name}/.well-known/matrix/client"))
        && candidate.host().is_some()
        && !urls
            .iter()
            .any(|existing| existing.as_str() == candidate.as_str())
    {
        urls.push(candidate);
    }
    urls
}

/// Only an explicit native Meet service can receive Matrix OpenID tokens.
/// A LiveKit JWT endpoint and an unrelated web widget are different services.
pub fn parse_well_known_call_base(json: &serde_json::Value) -> Option<String> {
    let mut config = json.clone();
    if config.get("org.hagency.meet").is_none() {
        let focus = ["org.matrix.msc4143.rtc_foci", "m.rtc_foci"]
            .iter()
            .filter_map(|key| json.get(key)?.as_array())
            .flatten()
            .find(|f| f["type"] == "org.hagency.meet")?;
        config = serde_json::json!({"org.hagency.meet":focus});
    }
    let meet = hagency_meet_proto::parse_well_known_meet_config(&config.to_string())?;
    call_base_from(Some(&meet.base_url))
}

/// Extracts a clean validated base URL from either a base URL or a legacy
/// `<base>/room/#?roomId=...` call URL until the native CallWindowHost lands.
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

/// Fetches `/.well-known/matrix/client` from the signed-in client's homeserver
/// (with bounded body size and timeout) and extracts a validated Hagency Meet base URL.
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

/// Validates a server base before applying the fallback chain.
/// Accepts `https://` anywhere and `http://` only on loopback hosts, and
/// refuses embedded credentials, queries and fragments.
pub fn call_base_from(raw: Option<&str>) -> Option<String> {
    let parsed = url::Url::parse(raw?.trim()).ok()?;
    let scheme_ok = match parsed.scheme() {
        "https" => true,
        "http" => is_loopback_host(&parsed),
        _ => false,
    };
    let clean = parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.query().is_none()
        && parsed.fragment().is_none();
    (scheme_ok && clean && parsed.host().is_some())
        .then(|| parsed.as_str().trim_end_matches('/').to_owned())
}

fn is_loopback_host(parsed: &url::Url) -> bool {
    match parsed.host() {
        Some(url::Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// A room without an active meeting creates one at the configured service.
/// Only a meeting code from membership state can select an existing session.
pub fn room_call_url(room_id: Option<&RoomId>) -> Option<String> {
    room_id.map(room_call_url_or_default)
}

pub fn call_button_visible(room_id: Option<&RoomId>) -> bool {
    room_id.is_some()
}

/// Shows or hides the header's call `button` for `room_id`.
pub fn sync_call_button(cx: &mut Cx, button: &NavigationBarButtonRef, room_id: Option<&RoomId>) {
    button.set_visible(cx, call_button_visible(room_id));
}

pub fn room_call_url_or_default(room_id: &RoomId) -> String {
    crate::home::call_window::active_local_call_for_room(room_id)
        .map(|session| session.call_url)
        .or_else(configured_call_base)
        .unwrap_or_else(|| crate::home::room_call_banner::DEFAULT_FALLBACK_CALL_BASE.to_owned())
}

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
    fn missing_blank_or_non_http_base_is_ignored() {
        assert_eq!(call_base_from(None), None);
        assert_eq!(call_base_from(Some("  ")), None);
        assert_eq!(call_base_from(Some("not a url")), None);
        assert_eq!(call_base_from(Some("file:///tmp/call")), None);
    }

    #[test]
    fn http_base_is_kept_without_trailing_slash() {
        assert_eq!(
            call_base_from(Some(" http://127.0.0.1:8093/ ")).as_deref(),
            Some("http://127.0.0.1:8093")
        );
    }

    #[test]
    fn plain_http_is_refused_off_loopback() {
        assert_eq!(call_base_from(Some("http://call.example.org")), None);
        assert_eq!(call_base_from(Some("http://10.0.0.5:8093")), None);
        assert_eq!(call_base_from(Some("http://8.137.186.63")), None);
        assert_eq!(
            explicit_env_base(" http://8.137.186.63/ ").as_deref(),
            Some("http://8.137.186.63")
        );
        assert_eq!(explicit_env_base("http://user:pw@8.137.186.63"), None);
        assert_eq!(explicit_env_base("http://8.137.186.63/?ticket=1"), None);
        assert_eq!(
            call_base_from(Some("http://localhost:8093/")).as_deref(),
            Some("http://localhost:8093")
        );
        assert_eq!(
            call_base_from(Some("http://[::1]:8093")).as_deref(),
            Some("http://[::1]:8093")
        );
    }

    #[test]
    fn https_is_accepted_but_credentials_query_and_fragment_are_not() {
        assert_eq!(
            call_base_from(Some("https://call.example.org/app/")).as_deref(),
            Some("https://call.example.org/app")
        );
        assert_eq!(
            call_base_from(Some("https://user:pw@call.example.org")),
            None
        );
        assert_eq!(call_base_from(Some("https://call.example.org/?x=1")), None);
        assert_eq!(call_base_from(Some("https://call.example.org/#frag")), None);
    }

    #[test]
    fn native_call_button_requires_a_room_even_with_default_service() {
        assert_eq!(room_call_url(None), None);
        assert!(!call_button_visible(None));
        let room = RoomId::parse("!abc:example.org").unwrap();
        assert!(call_button_visible(Some(&room)));
        assert!(room_call_url(Some(&room)).is_some());
    }

    #[test]
    fn native_meet_takes_precedence_over_widget_and_livekit_urls() {
        let mut data = serde_json::json!({
            "org.matrix.msc4143.rtc_foci":[{"type":"livekit","livekit_service_url":"https://token.example.org","widget_url":"https://widget.example.org"}]
        });
        assert_eq!(parse_well_known_call_base(&data), None);
        data["org.hagency.meet"] = serde_json::json!({"base_url":"https://meet.example.org/"});
        assert_eq!(
            parse_well_known_call_base(&data).as_deref(),
            Some("https://meet.example.org")
        );
        data["org.hagency.meet"]["base_url"] =
            serde_json::json!("https://user:pw@evil.example.org/");
        assert_eq!(parse_well_known_call_base(&data), None);
    }

    #[test]
    fn native_foci_validate_the_scheme() {
        for (base, expected) in [
            (
                "https://safe.example.org/",
                Some("https://safe.example.org"),
            ),
            ("http://insecure.example.org", None),
        ] {
            let data =
                serde_json::json!({"m.rtc_foci":[{"type":"org.hagency.meet","base_url":base}]});
            assert_eq!(parse_well_known_call_base(&data).as_deref(), expected);
        }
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
                { "type": "org.hagency.meet", "base_url": "https://meet.example.org/" }
            ]
        }))
        .unwrap();
        let server = MockWellKnownServer::new("200 OK", valid_body);
        let client = matrix_sdk::Client::builder()
            .http_client(
                matrix_sdk::reqwest::Client::builder()
                    .no_proxy()
                    .build()
                    .unwrap(),
            )
            .homeserver_url(&server.url)
            .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11])
            .build()
            .await
            .unwrap();
        assert_eq!(
            fetch_well_known_call_base(&client).await.as_deref(),
            Some("https://meet.example.org")
        );

        let missing = MockWellKnownServer::new("404 Not Found", Vec::new());
        let missing_client = matrix_sdk::Client::builder()
            .http_client(
                matrix_sdk::reqwest::Client::builder()
                    .no_proxy()
                    .build()
                    .unwrap(),
            )
            .homeserver_url(&missing.url)
            .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11])
            .build()
            .await
            .unwrap();
        assert_eq!(fetch_well_known_call_base(&missing_client).await, None);

        let oversized = MockWellKnownServer::new("200 OK", vec![b' '; MAX_WELL_KNOWN_BYTES + 16]);
        let oversized_client = matrix_sdk::Client::builder()
            .http_client(
                matrix_sdk::reqwest::Client::builder()
                    .no_proxy()
                    .build()
                    .unwrap(),
            )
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
            cache.insert(
                key_a.clone(),
                DiscoveryEntry::Resolved(Some("https://call-a.example.org".into())),
            );
            cache.insert(
                key_b.clone(),
                DiscoveryEntry::Resolved(Some("https://call-b.example.org".into())),
            );
            cache.insert(
                key_old.clone(),
                DiscoveryEntry::Resolved(Some("https://stale.example.org".into())),
            );
        }
        {
            let cache = DISCOVERED_BASES.lock().unwrap();
            assert_eq!(
                cache.get(&key_a),
                Some(&DiscoveryEntry::Resolved(Some(
                    "https://call-a.example.org".into()
                )))
            );
            assert_eq!(
                cache.get(&key_b),
                Some(&DiscoveryEntry::Resolved(Some(
                    "https://call-b.example.org".into()
                )))
            );
            assert_ne!(cache.get(&key_a), cache.get(&key_old));
        }
        clear_discovered_cache();
    }
}
