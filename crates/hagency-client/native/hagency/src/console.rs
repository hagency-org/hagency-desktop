//! Native management API shared by Desktop and its owner daemon.
//! The historical module name and API routes are retained; no web UI is served.
mod authority;
pub mod device_execution;
pub(crate) mod hosting;
mod lifecycle;
mod matrix_diag;
pub(crate) mod native;
mod owned_agents;
mod owned_runtime;
mod owner_projects;
mod owner_provider;
mod server_login;
mod space_folder;
use crate::refusal;
use authority::{Authority, COOKIE, Session};
use salvo::{http::Method, prelude::*};
use serde::Deserialize;
use std::{path::Path, sync::Arc, time::Duration};
use tokio::sync::Semaphore;

#[derive(Debug, Clone, Copy, thiserror::Error)]
pub enum Error {
    #[error("native console request is invalid")]
    Invalid,
    #[error("native console access is required or expired")]
    Unauthorized,
    #[error("resource publication management scope is required")]
    Forbidden,
    #[error("native console capacity is exhausted")]
    Busy,
    #[error("native console is unavailable")]
    Unavailable,
    /// This computer's clock is ahead of the server's by the whole
    /// authorization window: by the server's date, or without it by more than
    /// the request took. It is decided: the session is kept, and every
    /// renewal reads the same until the clock is set.
    #[error("this computer's clock is ahead of the server's")]
    ClockAhead,
}
pub use server_login::AuthorizedDevice;
pub(crate) use server_login::{CLOCK_AHEAD_FAILURE, proof_refused, without_proof};

struct Inner {
    authority: Authority,
    requests: Arc<Semaphore>,
    server_login: server_login::ServerLogin,
    owned_runtime: owned_runtime::OwnedRuntime,
    owner_provider: owner_provider::OwnerProvider,
    hosting: std::sync::Mutex<Arc<hosting::Admission>>,
    dashboard_telemetry: std::sync::Mutex<Option<native::OwnerTelemetry>>,
}
/// Clones retain the same finite management authority.
#[derive(Clone)]
pub struct Console(Arc<Inner>);
impl Console {
    pub(crate) fn hosting_admission(&self) -> Arc<hosting::Admission> {
        self.0.hosting.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
    /// Owner host startup opens in-memory finite authority and server-login custody.
    pub(crate) fn native_with_state(state: &Path) -> Result<Self, Error> {
        let console = Self(Arc::new(Inner {
            authority: Authority::new(),
            requests: Arc::new(Semaphore::new(8)),
            server_login: server_login::ServerLogin::new(Some(state))?,
            owned_runtime: owned_runtime::OwnedRuntime::default(),
            owner_provider: owner_provider::OwnerProvider::default(),
            hosting: std::sync::Mutex::new(Arc::new(hosting::Admission::running())),
            dashboard_telemetry: std::sync::Mutex::new(None),
        }));
        if tokio::runtime::Handle::try_current().is_ok() {
            server_login::ServerLogin::start_worker(&console);
        }
        Ok(console)
    }
    /// Local process entry point only; no HTTP issuer is mounted by OwnerHost.
    pub fn owner_access_ticket(&self) -> Result<String, Error> {
        self.0.authority.issue_owner_ticket()
    }
    pub(crate) async fn stop_owner_provider(&self) {
        self.0.owner_provider.stop_all().await;
    }
    /// Current owner-scoped device capability for the Rust host runtime.
    pub async fn authorized_device(&self) -> Result<server_login::AuthorizedDevice, Error> {
        self.0.server_login.authorized_device().await
    }
    pub fn retire(&self) {
        self.0.server_login.retire();
        self.0.owned_runtime.request_stop_all();
        self.0.owner_provider.request_stop_all();
        self.0.authority.retire();
    }
    pub(super) async fn stop_owned_runtimes(&self) {
        self.0.owned_runtime.stop_all().await;
    }
}
pub(crate) fn owner_router() -> Router {
    Router::with_path("console")
        .hoop(browser_boundary)
        .push(server_login::router())
        .push(Router::with_path("session").post(exchange).delete(logout))
        .push(
            Router::with_path("api")
                .hoop(authenticate)
                .push(owned_agents::router())
                .push(owner_provider::router())
                .push(owner_projects::router())
                .push(server_login::matrix_creation_router()),
        )
        .push(Router::with_path("{**retired_ui}").get(retired_ui).head(retired_ui))
}
// A removed document is 404, including the bare /console/ prefix that the
// router would otherwise classify as a known path with no allowed method.
#[handler]
async fn retired_ui(res: &mut Response) {
    res.status_code(StatusCode::NOT_FOUND);
}
fn console(depot: &Depot) -> Result<&Console, Error> {
    depot
        .get_typed::<crate::owner_host::OwnerHost>()
        .map(|host| &host.console)
        .map_err(|_| Error::Unavailable)
}
fn failed(res: &mut Response, error: Error) {
    let (status, code) = match error {
        Error::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, "console_unavailable"),
        Error::Invalid => (StatusCode::BAD_REQUEST, "invalid_console_request"),
        Error::Unauthorized => (StatusCode::UNAUTHORIZED, "console_access_required"),
        Error::Forbidden => (StatusCode::FORBIDDEN, "resource_publication_scope_required"),
        Error::Busy => (StatusCode::TOO_MANY_REQUESTS, "console_busy"),
        Error::ClockAhead => (StatusCode::CONFLICT, CLOCK_AHEAD_FAILURE.1),
    };
    refusal(res, status, code);
}
fn host_authority(depot: &Depot) -> Option<&str> {
    depot
        .get_typed::<crate::owner_host::OwnerHost>()
        .ok()
        .map(|host| host.authority.as_str())
}
fn common_authority(req: &Request, depot: &Depot) -> bool {
    let Some(authority) = host_authority(depot) else {
        return false;
    };
    let headers = req.headers();
    headers.get_all("host").iter().count() == 1
        && headers.get("host").and_then(|v| v.to_str().ok()) == Some(authority)
        && !headers
            .keys()
            .any(|k| k == "forwarded" || k.as_str().starts_with("x-forwarded-"))
        && !headers.contains_key("authorization")
}
fn same_origin(req: &Request, depot: &Depot, mutation: bool) -> bool {
    let Some(authority) = host_authority(depot) else {
        return false;
    };
    let origin = format!("http://{authority}");
    let h = req.headers();
    h.get_all("sec-fetch-site").iter().count() == 1
        && h.get("sec-fetch-site").and_then(|v| v.to_str().ok()) == Some("same-origin")
        && h.get_all("origin").iter().count() <= 1
        && match h.get("origin") {
            Some(value) => value.to_str().ok() == Some(origin.as_str()),
            None => !mutation,
        }
}
#[handler]
async fn browser_boundary(
    req: &mut Request,
    depot: &mut Depot,
    res: &mut Response,
    ctrl: &mut FlowCtrl,
) {
    for (name, value) in [
        ("cache-control", "no-store"),
        ("referrer-policy", "no-referrer"),
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
    ] {
        res.headers_mut()
            .insert(name, value.parse().expect("static header"));
    }
    if !common_authority(req, depot) {
        refusal(res, StatusCode::FORBIDDEN, "console_origin_required");
        ctrl.skip_rest();
        return;
    }
    let result = console(depot).and_then(|c| {
        c.0.requests
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error::Busy)
    });
    match result {
        Ok(permit) => {
            depot.insert("console_permit", permit);
        }
        Err(error) => {
            failed(res, error);
            ctrl.skip_rest();
        }
    }
}
fn cookie(req: &Request) -> Result<&str, Error> {
    let headers = req.headers();
    if headers.get_all("cookie").iter().count() != 1 {
        return Err(Error::Unauthorized);
    }
    let value = headers
        .get("cookie")
        .and_then(|v| v.to_str().ok())
        .filter(|v| v.len() <= 4096)
        .ok_or(Error::Unauthorized)?;
    let mut selected = None;
    let mut count = 0;
    for field in value.split(';') {
        count += 1;
        if count > 16 {
            return Err(Error::Unauthorized);
        }
        let (name, value) = field.trim().split_once('=').ok_or(Error::Unauthorized)?;
        if name == COOKIE && selected.replace(value).is_some() {
            return Err(Error::Unauthorized);
        }
    }
    selected.ok_or(Error::Unauthorized)
}
fn current(req: &Request, depot: &Depot) -> Result<Session, Error> {
    let mutation = !matches!(*req.method(), Method::GET | Method::HEAD);
    if !same_origin(req, depot, mutation) {
        return Err(Error::Unauthorized);
    }
    console(depot)?.0.authority.authenticate(cookie(req)?)
}
#[handler]
async fn authenticate(
    req: &mut Request,
    depot: &mut Depot,
    res: &mut Response,
    ctrl: &mut FlowCtrl,
) {
    match current(req, depot) {
        Ok(session) => {
            if let Err(error) = console(depot)
                .unwrap()
                .0
                .server_login
                .validate(cookie(req).unwrap())
                .await
            {
                failed(res, error);
                ctrl.skip_rest();
                return;
            }
            depot.insert_typed(session);
        }
        Err(error) => {
            failed(res, error);
            ctrl.skip_rest();
        }
    }
}
fn recheck(depot: &Depot) -> Result<(), Error> {
    console(depot)?.0.authority.check(
        depot
            .get_typed::<Session>()
            .map_err(|_| Error::Unauthorized)?,
    )
}
async fn body(req: &mut Request, maximum: usize) -> Result<Vec<u8>, Error> {
    tokio::time::timeout(Duration::from_secs(2), req.payload_with_max_size(maximum))
        .await
        .map_err(|_| Error::Invalid)?
        .map(|v| v.to_vec())
        .map_err(|_| Error::Invalid)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Exchange {
    ticket: String,
}
#[handler]
async fn exchange(req: &mut Request, depot: &mut Depot, res: &mut Response) {
    let result = async {
        if req.uri().query().is_some()
            || !same_origin(req, depot, true)
            || req.headers().get_all("content-type").iter().count() != 1
            || req
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.split(';').next())
                .map(str::trim)
                != Some("application/json")
        {
            return Err(Error::Invalid);
        }
        let input: Exchange =
            serde_json::from_slice(&body(req, 256).await?).map_err(|_| Error::Invalid)?;
        console(depot)?.0.authority.exchange(&input.ticket)
    }
    .await;
    match result {
        Ok(value) => {
            // Browser-session cookie; Authority independently enforces the
            // OwnerHost's finite lifetime and process/logout revocation.
            res.headers_mut().insert(
                "set-cookie",
                format!("{COOKIE}={value}; HttpOnly; SameSite=Strict; Path=/console")
                    .parse()
                    .expect("generated cookie"),
            );
            res.render(Json(serde_json::json!({"ok":true})));
        }
        Err(error) => failed(res, error),
    }
}
#[handler]
async fn logout(req: &mut Request, depot: &mut Depot, res: &mut Response) {
    let result = async {
        if req.uri().query().is_some() || !body(req, 1).await?.is_empty() {
            return Err(Error::Invalid);
        }
        let session = current(req, depot)?;
        console(depot)?.0.authority.revoke(&session)?;
        console(depot)?.0.server_login.sign_out(cookie(req)?).await;
        console(depot)?.stop_owned_runtimes().await;
        console(depot)?.0.owner_provider.stop_all().await;
        Ok(())
    }
    .await;
    match result {
        Ok(()) => {
            res.headers_mut().insert(
                "set-cookie",
                format!("{COOKIE}=; HttpOnly; SameSite=Strict; Path=/console; Max-Age=0")
                    .parse()
                    .expect("static cookie"),
            );
            res.render(Json(serde_json::json!({"ok":true})));
        }
        Err(error) => failed(res, error),
    }
}
