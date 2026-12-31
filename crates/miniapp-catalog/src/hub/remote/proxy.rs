//! Pick a route for each destination. An explicit proxy is never silently bypassed.
use std::net::IpAddr;
use ureq::{Proxy, http::Uri};

#[derive(Default)]
pub(super) struct Route {
    pub proxy: Option<Proxy>,
    pub retry_direct: bool,
}

pub(super) fn route(url: &str) -> Result<Route, String> {
    let uri = url.parse::<Uri>().map_err(|_| "Invalid App Hub URL")?;
    choose(&uri, |key| std::env::var(key).ok(), system_proxy)
}

fn choose(
    uri: &Uri,
    env: impl Fn(&str) -> Option<String>,
    system: impl FnOnce(&str) -> Option<Proxy>,
) -> Result<Route, String> {
    let host = uri
        .host()
        .ok_or("Missing App Hub host")?
        .trim_matches(['[', ']'])
        .to_ascii_lowercase();
    let port = uri
        .port_u16()
        .unwrap_or(if uri.scheme_str() == Some("https") {
            443
        } else {
            80
        });
    for list in ["NO_PROXY", "no_proxy"].into_iter().filter_map(&env) {
        if list.split(',').any(|pattern| {
            let pattern = pattern.trim();
            let pattern = match pattern.rsplit_once(':') {
                Some((h, p)) if !h.contains(':') || h.ends_with(']') => {
                    if p.parse::<u16>().ok() != Some(port) {
                        return false;
                    }
                    h
                }
                _ => pattern,
            };
            bypass(&host, pattern, true)
        }) {
            return Ok(Route::default());
        }
    }
    let keys = if uri.scheme_str() == Some("http") {
        ["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"].as_slice()
    } else {
        [
            "HTTPS_PROXY",
            "https_proxy",
            "ALL_PROXY",
            "all_proxy",
            "HTTP_PROXY",
            "http_proxy",
        ]
        .as_slice()
    };
    if let Some(value) = keys
        .iter()
        .filter_map(|key| env(key))
        .find(|v| !v.trim().is_empty())
    {
        let proxy = Proxy::new(value.trim()).map_err(|_| "Invalid App Hub proxy configuration")?;
        return Ok(Route {
            proxy: Some(proxy),
            retry_direct: false,
        });
    }
    let proxy = system(&host);
    Ok(Route {
        retry_direct: proxy.is_some(),
        proxy,
    })
}

fn bypass(host: &str, pattern: &str, subdomains: bool) -> bool {
    let pattern = pattern.trim().trim_matches(['[', ']']).to_ascii_lowercase();
    if let Some((network, bits)) = pattern.split_once('/') {
        let Ok(bits) = bits.parse::<u32>() else {
            return false;
        };
        return match (host.parse::<IpAddr>(), network.parse::<IpAddr>()) {
            (Ok(IpAddr::V4(ip)), Ok(IpAddr::V4(net))) => {
                (ip.to_bits() ^ net.to_bits()).leading_zeros() >= bits
            }
            (Ok(IpAddr::V6(ip)), Ok(IpAddr::V6(net))) => {
                (ip.to_bits() ^ net.to_bits()).leading_zeros() >= bits
            }
            _ => false,
        };
    }
    if let Some(prefix) = pattern.strip_suffix('*') {
        return host.starts_with(prefix);
    }
    if let Some(suffix) = pattern.strip_prefix("*.") {
        return host
            .strip_suffix(suffix)
            .is_some_and(|rest| rest.ends_with('.'));
    }
    if pattern.ends_with('.') && host.parse::<std::net::Ipv4Addr>().is_ok() {
        return host.starts_with(&pattern);
    }
    let domain = pattern.trim_start_matches('.');
    !domain.is_empty()
        && (host == domain
            || ((subdomains || pattern.starts_with('.'))
                && host
                    .strip_suffix(domain)
                    .is_some_and(|rest| rest.ends_with('.'))))
}

#[cfg(not(target_os = "macos"))]
fn system_proxy(_: &str) -> Option<Proxy> {
    None
}

#[cfg(target_os = "macos")]
fn system_proxy(host: &str) -> Option<Proxy> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static CACHE: Mutex<Option<(Instant, String)>> = Mutex::new(None);
    // Serialize cache misses across icon workers. Cache raw settings only:
    // NO_PROXY and ExceptionsList still apply to each individual host.
    let mut cache = CACHE.lock().ok()?;
    if let Some((at, text)) = cache.as_ref()
        && at.elapsed() < Duration::from_secs(15)
    {
        return parse_scutil(text, host);
    }
    let text = std::process::Command::new("/usr/sbin/scutil")
        .arg("--proxy")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        .unwrap_or_default();
    let proxy = parse_scutil(&text, host);
    *cache = Some((Instant::now(), text));
    proxy
}

#[cfg(any(test, target_os = "macos"))]
fn parse_scutil(text: &str, host: &str) -> Option<Proxy> {
    // Only the outer dictionary applies globally. Ignore per-interface scopes.
    let mut depth = 0usize;
    let mut exceptions = false;
    let mut fields = std::collections::HashMap::new();
    for line in text.lines().map(str::trim) {
        if line == "}" {
            depth = depth.saturating_sub(1);
            if depth < 2 {
                exceptions = false;
            }
        } else if line.ends_with('{') {
            if depth == 1 {
                exceptions = line.starts_with("ExceptionsList ");
            }
            depth += 1;
        } else if let Some((key, value)) = line.split_once(':') {
            if depth == 2 && exceptions && bypass(host, value, false) {
                return None;
            }
            if depth == 1 {
                fields.insert(key.trim(), value.trim());
            }
        }
    }
    if fields.get("ExcludeSimpleHostnames") == Some(&"1") && !host.contains(['.', ':']) {
        return None;
    }
    // macOS HTTPSProxy is an HTTP CONNECT endpoint. Let SOCKS resolve the target remotely.
    [("HTTPS", "http"), ("HTTP", "http"), ("SOCKS", "socks5h")]
        .into_iter()
        .find_map(|(kind, scheme)| {
            let get = |name: &str| fields.get(format!("{kind}{name}").as_str()).copied();
            if get("Enable")? != "1" {
                return None;
            }
            let addr = get("Proxy")?;
            let port = get("Port")?.parse::<std::num::NonZeroU16>().ok()?;
            if addr.is_empty() || addr.contains(['/', '@', '?', '#']) {
                return None;
            }
            let host = if addr.parse::<std::net::Ipv6Addr>().is_ok() {
                format!("[{addr}]")
            } else {
                addr.to_string()
            };
            Proxy::new(&format!("{scheme}://{host}:{port}")).ok()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_proxy_priority_and_bypass_are_independent_of_scutil() {
        let uri = crate::HUB_URL.parse().unwrap();
        let no_system = |_: &str| panic!("system proxy must not override the environment");
        let keys = [
            "HTTPS_PROXY",
            "https_proxy",
            "ALL_PROXY",
            "all_proxy",
            "HTTP_PROXY",
            "http_proxy",
        ];
        for start in 0..keys.len() {
            let env = |key: &str| {
                keys.iter()
                    .position(|&k| k == key)
                    .filter(|&i| i >= start)
                    .map(|i| format!("http://localhost:{}", 8000 + i))
            };
            let route = choose(&uri, env, no_system).unwrap();
            assert_eq!(route.proxy.unwrap().port(), 8000 + start as u16);
            assert!(!route.retry_direct);
        }
        for name in ["no_proxy", "NO_PROXY"] {
            let env = |key: &str| match key {
                k if k == name => Some("localhost, .hagency.org:443".into()),
                "HTTPS_PROXY" => Some("http://localhost:8000".into()),
                _ => None,
            };
            assert!(choose(&uri, env, no_system).unwrap().proxy.is_none());
        }
        let route = choose(&uri, |_| None, |_| Proxy::new("http://localhost:8001").ok()).unwrap();
        assert!(route.retry_direct);
        assert!(choose(&uri, |_| None, |_| None).unwrap().proxy.is_none());
    }

    #[test]
    fn macos_reads_only_enabled_global_proxies_in_order() {
        let config = r#"<dictionary> {
          HTTPSEnable : 1
          HTTPSProxy : 127.0.0.1
          HTTPSPort : 7890
          HTTPEnable : 1
          HTTPProxy : local.proxy
          HTTPPort : 8080
          SOCKSEnable : 1
          SOCKSProxy : localhost
          SOCKSPort : 1080
          __SCOPED__ : <dictionary> {
            en0 : <dictionary> {
              HTTPSPort : 9999
            }
          }
        }"#;
        let mac = |text: &str| parse_scutil(text, "apphub.hagency.org").unwrap();
        let proxy = mac(config);
        assert_eq!(proxy.protocol(), ureq::ProxyProtocol::Http);
        assert_eq!(proxy.host(), "127.0.0.1");
        assert_eq!(proxy.port(), 7890);
        let http = config.replace("HTTPSEnable : 1", "HTTPSEnable : 0");
        assert_eq!(mac(&http).port(), 8080);
        let socks = http.replace("HTTPPort : 8080", "HTTPPort : 0");
        assert_eq!(mac(&socks).protocol(), ureq::ProxyProtocol::Socks5h);
        assert!(!mac(&socks).resolve_target());
        let disabled = socks.replace("SOCKSEnable : 1", "SOCKSEnable : 0");
        assert!(parse_scutil(&disabled, "apphub.hagency.org").is_none());
    }

    #[test]
    fn macos_exceptions_match_domains_addresses_prefixes_and_subnets() {
        let config = r#"<dictionary> {
          ExceptionsList : <array> {
            0 : localhost
            1 : 127.0.0.1
            2 : *.intranet.test
            3 : 172.16.0.0/12
            4 : 192.168.*
            5 : 10.
            6 : fc00::/7
          }
          HTTPSEnable : 1
          HTTPSProxy : localhost
          HTTPSPort : 8080
        }"#;
        for host in [
            "localhost",
            "127.0.0.1",
            "foo.intranet.test",
            "172.31.255.255",
            "192.168.1.1",
            "10.1.1.1",
            "fd00::1",
        ] {
            assert!(parse_scutil(config, host).is_none(), "{host}");
        }
        for host in [
            "notintranet.test",
            "127.0.0.10",
            "172.32.0.0",
            "apphub.hagency.org",
            "fe80::1",
        ] {
            assert!(parse_scutil(config, host).is_some(), "{host}");
        }
    }
}
