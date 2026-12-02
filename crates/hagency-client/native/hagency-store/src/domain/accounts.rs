//! Separate Codex sign-in folders, the namespaces this host once prepared for
//! Codex, are retired. Hagency no longer prepares, signs in to, retires or
//! launches from them: a Codex pool runs on the owner's own Codex sign-in. A
//! resource still bound to such a folder, by its association, its seat or its
//! preset, never runs again. It is refused rather than moved onto the owner's
//! sign-in, whose quota it never drew on; its rows stay as history.
use crate::Error;
use hagency_core::project::Resource;
use rusqlite::{Connection, params};

/// Refuses a resource bound to a retired sign-in folder.
pub(crate) fn check_resource(db: &Connection, resource: &Resource) -> Result<(), Error> {
    let bound: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM resource_accounts WHERE preset_id=?1) \
         OR EXISTS(SELECT 1 FROM managed_accounts WHERE seat_id=?2)",
        params![resource.preset_id, resource.seat_id],
        |r| r.get(0),
    )?;
    if bound
        || resource.seat_id.starts_with("seat_native_")
        || resource.preset_id.starts_with("owner_ns_")
    {
        return Err(Error::Unqualified);
    }
    Ok(())
}

/// Refuses a claim profile bound to a retired sign-in folder.
pub(crate) fn check_profile(profile: Option<&str>) -> Result<(), Error> {
    let Some(profile) = profile else {
        return Ok(());
    };
    let value: serde_json::Value = serde_json::from_str(profile)?;
    if value.get("account").is_some() {
        return Err(Error::Unqualified);
    }
    Ok(())
}
