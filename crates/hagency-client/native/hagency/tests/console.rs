#![recursion_limit = "1024"]
#![allow(dead_code)]
#[path = "console/server_login.rs"]
mod server_login;
use hagency::{console::Console, owner_host::OwnerHost};
use salvo::{
    prelude::*,
    test::{ResponseExt, TestClient},
};
use serde_json::{Value, json};
use std::net::SocketAddr;

const BASE: &str = "http://127.0.0.1:13300";

struct Fixture {
    root: tempfile::TempDir,
    host: OwnerHost,
    console: Console,
}
async fn exchange(service: &Service, ticket: &str) -> Response {
    TestClient::post(format!("{BASE}/console/session"))
        .add_header("host", "127.0.0.1:13300", true)
        .add_header("origin", BASE, true)
        .add_header("sec-fetch-site", "same-origin", true)
        .json(&json!({"ticket": ticket}))
        .send(service)
        .await
}

impl Fixture {
    fn new(address: SocketAddr) -> Self {
        let root = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let state = root.path().join("state");
        let host = OwnerHost::open(&state, address).unwrap();
        let console = host.console().clone();
        Self {
            root,
            host,
            console,
        }
    }
    fn service(&self) -> Service {
        Service::new(self.host.clone().router())
    }
    async fn session(&self, service: &Service) -> String {
        let ticket = self.host.access_ticket().unwrap();
        let response = TestClient::post(format!("{BASE}/console/session"))
            .add_header("host", "127.0.0.1:13300", true)
            .add_header("origin", BASE, true)
            .add_header("sec-fetch-site", "same-origin", true)
            .json(&json!({"ticket": ticket}))
            .send(service)
            .await;
        assert_eq!(response.status_code, Some(StatusCode::OK));
        let cookie = response
            .headers()
            .get("set-cookie")
            .unwrap()
            .to_str()
            .unwrap();
        for flag in ["HttpOnly", "SameSite=Strict", "Path=/console"] {
            assert!(cookie.contains(flag));
        }
        assert!(!cookie.contains("Max-Age"));
        cookie.split(';').next().unwrap().to_owned()
    }
    async fn close(self) {
        self.console.retire();
    }
}

fn get(path: &str, cookie: &str) -> salvo::test::RequestBuilder {
    TestClient::get(format!("{BASE}{path}"))
        .add_header("host", "127.0.0.1:13300", true)
        .add_header("sec-fetch-site", "same-origin", true)
        .add_header("cookie", cookie, true)
}
fn head(path: &str, cookie: &str) -> salvo::test::RequestBuilder {
    TestClient::head(format!("{BASE}{path}"))
        .add_header("host", "127.0.0.1:13300", true)
        .add_header("sec-fetch-site", "same-origin", true)
        .add_header("cookie", cookie, true)
}
fn post(path: &str, cookie: &str) -> salvo::test::RequestBuilder {
    TestClient::post(format!("{BASE}{path}"))
        .add_header("host", "127.0.0.1:13300", true)
        .add_header("origin", BASE, true)
        .add_header("sec-fetch-site", "same-origin", true)
        .add_header("cookie", cookie, true)
}
fn delete(path: &str, cookie: &str) -> salvo::test::RequestBuilder {
    TestClient::delete(format!("{BASE}{path}"))
        .add_header("host", "127.0.0.1:13300", true)
        .add_header("origin", BASE, true)
        .add_header("sec-fetch-site", "same-origin", true)
        .add_header("cookie", cookie, true)
}
fn patch(path: &str, cookie: &str) -> salvo::test::RequestBuilder {
    TestClient::patch(format!("{BASE}{path}"))
        .add_header("host", "127.0.0.1:13300", true)
        .add_header("origin", BASE, true)
        .add_header("sec-fetch-site", "same-origin", true)
        .add_header("cookie", cookie, true)
}
fn put(path: &str, cookie: &str) -> salvo::test::RequestBuilder {
    TestClient::put(format!("{BASE}{path}"))
        .add_header("host", "127.0.0.1:13300", true)
        .add_header("origin", BASE, true)
        .add_header("sec-fetch-site", "same-origin", true)
        .add_header("cookie", cookie, true)
}
