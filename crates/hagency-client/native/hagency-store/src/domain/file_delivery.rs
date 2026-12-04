//! Dispatch completion guard and runner-capability input validation.
use crate::Error;
use hagency_core::{replies::generation, tasks::RunnerCapability, uploads::digest};
use rusqlite::Connection;

pub(crate) fn cap_input(cap: &RunnerCapability) -> Result<(), Error> {
    hagency_core::project::identifier(&cap.dispatch_id, 128)?;
    hagency_core::project::identifier(&cap.runner_id, 128)?;
    digest(&cap.secret)?;
    generation(cap.fence)?;
    Ok(())
}

pub(super) fn complete_guard(db: &Connection, dispatch_id: &str) -> Result<(), Error> {
    let unsettled: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM file_deliveries f JOIN file_uploads u ON u.id=f.upload_id WHERE f.dispatch_id=?1 AND f.event_state<>'delivered' AND (f.failure IS NULL OR f.event_state='write_possible' OR u.upload_state='write_possible' OR u.outcome_unknown=1))",
        [dispatch_id],
        |r| r.get(0),
    )?;
    if unsettled {
        return Err(Error::State);
    }
    Ok(())
}
