//! Fetching the hub over HTTP, and the date the device compares against.
//! The origin is not trusted: a catalog is verified against the anchor and a
//! pack is unpacked and hashed before anything of it is used.
mod proxy;
use super::pack::Pack;
use std::time::{Duration, Instant};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

static SHARED_AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .proxy(None)
        .timeout_connect(Some(Duration::from_secs(3)))
        .build()
        .new_agent()
});

fn request(
    url: &str,
    etag: Option<&str>,
    deadline: Instant,
    route: proxy::Route,
) -> Result<ureq::http::Response<ureq::Body>, String> {
    let send = |proxy| {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err(ureq::Error::Timeout(ureq::Timeout::Global));
        };
        let mut request = SHARED_AGENT
            .get(url)
            .config()
            .proxy(proxy)
            .timeout_global(Some(remaining))
            .build();
        if let Some(etag) = etag {
            request = request.header("If-None-Match", etag);
        }
        request.call()
    };
    // Only an automatically discovered route can fall back to direct. Do
    // not repeat an HTTP status failure, or bypass explicit proxy settings.
    let response = match send(route.proxy) {
        Err(
            ureq::Error::Io(_)
            | ureq::Error::Timeout(_)
            | ureq::Error::HostNotFound
            | ureq::Error::ConnectionFailed
            | ureq::Error::ConnectProxyFailed(_),
        ) if route.retry_direct => send(None),
        other => other,
    };
    response.map_err(|e| format!("{url}: {e}"))
}

/// A hub reachable as `<base>/catalog.json` and `<base>/<artifact>.pack.json`.
pub struct Remote {
    base: String,
    cached_catalogs: Mutex<HashMap<String, (String, String)>>,
}

impl Remote {
    pub fn new(base: &str) -> Self {
        Remote {
            base: base.trim_end_matches('/').to_string(),
            cached_catalogs: Mutex::new(HashMap::new()),
        }
    }

    fn get(&self, path: &str) -> Result<String, String> {
        let url = format!("{}/{}", self.base, path.trim_start_matches('/'));
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut response = request(&url, None, deadline, proxy::route(&url)?)?;
        response
            .body_mut()
            .with_config()
            .limit(64 * 1024 * 1024)
            .read_to_string()
            .map_err(|e| format!("{url}: {e}"))
    }

    fn get_conditional(&self, path: &str) -> Result<String, String> {
        let url = format!("{}/{}", self.base, path.trim_start_matches('/'));
        let prev = self
            .cached_catalogs
            .lock()
            .ok()
            .and_then(|map| map.get(&url).cloned());
        let etag = prev.as_ref().map(|(etag, _)| etag.as_str());
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut response = request(&url, etag, deadline, proxy::route(&url)?)?;
        if response.status().as_u16() == 304 {
            return prev
                .map(|(_, body)| body)
                .ok_or_else(|| format!("{url}: 304 without a cached catalog"));
        }
        let etag = response
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let body = response
            .body_mut()
            .with_config()
            .limit(64 * 1024 * 1024)
            .read_to_string()
            .map_err(|e| format!("{url}: {e}"))?;
        if let Ok(mut map) = self.cached_catalogs.lock() {
            if let Some(etag) = etag {
                map.insert(url, (etag, body.clone()));
            } else {
                map.remove(&url);
            }
        }
        Ok(body)
    }

    pub(crate) fn icon(&self, path: &str, deadline: Instant) -> Result<Vec<u8>, String> {
        let url = format!("{}/{path}", self.base);
        let deadline = deadline.min(Instant::now() + Duration::from_millis(1500));
        let bytes = request(&url, None, deadline, proxy::route(&url)?)?
            .body_mut()
            .with_config()
            .limit(1024 * 1024)
            .read_to_vec()
            .map_err(|e| format!("{url}: {e}"))?;
        // A misconfigured Pages site may respond with an HTML page and HTTP 200.
        let header = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]);
        let header = header.trim_start_matches('\u{feff}').trim_start();
        let svg = header.starts_with("<svg")
            || ((header.starts_with("<?xml")
                || header.starts_with("<!--")
                || header.starts_with("<!DOCTYPE"))
                && header.contains("<svg"));
        let raster = [
            b"\x89PNG\r\n\x1a\n".as_slice(),
            b"\xff\xd8\xff",
            b"GIF87a",
            b"GIF89a",
            b"BM",
            b"qoif",
            b"\0\0\x01\0",
        ]
        .iter()
        .any(|magic| bytes.starts_with(magic));
        let webp = bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP");
        if !(raster || webp || svg) {
            return Err("Unrecognized App Hub icon".into());
        }
        Ok(bytes)
    }

    /// The legacy catalog's text, unverified.
    pub fn catalog(&self) -> Result<String, String> {
        self.get_conditional("catalog.json")
    }

    /// The GitHub-attested v2 catalog's text, unverified. A missing or invalid
    /// response must never cause a caller to fall back to the legacy catalog.
    pub fn github_catalog(&self) -> Result<String, String> {
        self.get_conditional("catalog-v2.json")
    }

    /// An artifact's pack, unverified.
    pub fn pack(&self, artifact: &str) -> Result<Pack, String> {
        let text = self.get(&format!("{artifact}.pack.json"))?;
        serde_json::from_str(&text).map_err(|e| format!("{artifact}: not a pack: {e}"))
    }
}

/// Today's date as `YYYY-MM-DD` (UTC), from the system clock.
pub fn today() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    // Civil-from-days (Howard Hinnant's algorithm), proleptic Gregorian.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::super::store::days_between;

    #[test]
    fn dead_system_proxy_retries_direct_but_explicit_proxy_does_not() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/catalog-v2.json", server.local_addr().unwrap());
        let dead = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy = ureq::Proxy::new(&format!("http://{}", dead.local_addr().unwrap())).unwrap();
        drop(dead);
        let get = |retry_direct| {
            super::request(
                &url,
                Some("tag"),
                std::time::Instant::now() + std::time::Duration::from_secs(8),
                super::proxy::Route {
                    proxy: Some(proxy.clone()),
                    retry_direct,
                },
            )
        };
        server.set_nonblocking(true).unwrap();
        assert!(get(false).is_err());
        assert_eq!(
            server.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        server.set_nonblocking(false).unwrap();
        let worker = std::thread::spawn(move || {
            let (mut socket, _) = server.accept().unwrap();
            let headers: Vec<_> = BufReader::new(&socket)
                .lines()
                .map(Result::unwrap)
                .take_while(|line| !line.is_empty())
                .collect();
            assert_eq!(headers[0], "GET /catalog-v2.json HTTP/1.1");
            assert!(
                headers
                    .iter()
                    .any(|line| line.eq_ignore_ascii_case("If-None-Match: tag"))
            );
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .unwrap();
        });
        assert_eq!(
            get(true).unwrap().body_mut().read_to_string().unwrap(),
            "ok"
        );
        worker.join().unwrap();
    }

    #[test]
    fn today_is_a_plausible_iso_date() {
        let t = super::today();
        assert_eq!(t.len(), 10);
        assert!(t.starts_with("20"));
        assert_eq!(days_between(&t, &t), Some(0));
    }

    #[test]
    fn days_between_counts_civil_days() {
        assert_eq!(days_between("2026-09-01", "2026-09-20"), Some(19));
        assert_eq!(days_between("2026-02-27", "2026-03-02"), Some(3));
        assert_eq!(days_between("2026-09-20", "2026-09-01"), Some(0));
        assert_eq!(days_between("garbage", "2026-09-20"), None);
    }
}
