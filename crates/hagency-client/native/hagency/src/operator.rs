//! Operator fleet registration on the running service's own store owner
//! (task #28). This is the trusted-local writer the offline CLI verb
//! (`bootstrap::registration`) performed by opening the state directory a
//! second time — which forced the service to be stopped. Now the running
//! service performs it through its `DomainStore`, so the operator command
//! works while the service runs.
//!
//! The `authorize` hoop (loopback + operator bearer token) already gates every
//! route mounted here; the handler adds only the store's own contract and
//! renders the store's own fields, never the operator token.

use crate::{App, refusal};
use hagency_core::authority::Registration;
use hagency_store::{DomainStore, Error};
use salvo::prelude::*;
use std::time::Duration;

pub(crate) fn router() -> Router {
    Router::new().push(Router::with_path("project-sides").post(register))
}

fn domain(depot: &Depot, res: &mut Response) -> Option<DomainStore> {
    match depot.get_typed::<App>().ok().and_then(|a| a.domain.clone()) {
        Some(store) => Some(store),
        None => {
            refusal(res, StatusCode::SERVICE_UNAVAILABLE, "domain_unavailable");
            None
        }
    }
}

/// The route's own refusal classes, one word each — never a guessed figure.
fn store_error(res: &mut Response, error: Error) {
    let (status, code) = match error {
        Error::Invalid(_) => (StatusCode::BAD_REQUEST, "invalid_domain_command"),
        Error::NotFound => (StatusCode::NOT_FOUND, "not_found"),
        Error::State => (StatusCode::CONFLICT, "state_conflict"),
        Error::Conflict => (StatusCode::CONFLICT, "revision_conflict"),
        Error::Generation => (StatusCode::CONFLICT, "stale_generation"),
        Error::Capacity => (StatusCode::SERVICE_UNAVAILABLE, "capacity"),
        Error::Busy => (StatusCode::SERVICE_UNAVAILABLE, "busy"),
        Error::OutcomeUnknown => (StatusCode::GATEWAY_TIMEOUT, "outcome_unknown"),
        _ => (StatusCode::SERVICE_UNAVAILABLE, "native_unavailable"),
    };
    refusal(res, status, code);
}

async fn read_body(req: &mut Request, res: &mut Response) -> Option<Vec<u8>> {
    match tokio::time::timeout(Duration::from_secs(2), req.payload_with_max_size(64 * 1024)).await {
        Ok(Ok(bytes)) => Some(bytes.to_vec()),
        Ok(Err(_)) => {
            refusal(res, StatusCode::PAYLOAD_TOO_LARGE, "body_rejected");
            None
        }
        Err(_) => {
            refusal(res, StatusCode::REQUEST_TIMEOUT, "body_timeout");
            None
        }
    }
}

/// The operator's fleet registration, mirroring the offline
/// `registration register --file` writer and the console `POST
/// /console/api/project-sides` route: the store owns every guarantee.
#[handler]
async fn register(req: &mut Request, depot: &mut Depot, res: &mut Response) {
    let Some(store) = domain(depot, res) else {
        return;
    };
    let Some(raw) = read_body(req, res).await else {
        return;
    };
    let registration: Registration = match serde_json::from_slice(&raw) {
        Ok(registration) => registration,
        Err(_) => {
            refusal(res, StatusCode::BAD_REQUEST, "invalid_domain_command");
            return;
        }
    };
    match store.register(registration.clone()).await {
        Ok(()) => res.render(Json(serde_json::json!({
            "ok": true,
            "side": {
                "id": registration.fleet_id,
                "generation": registration.generation,
            },
        }))),
        Err(error) => store_error(res, error),
    }
}
