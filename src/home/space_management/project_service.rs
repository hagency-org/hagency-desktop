//! A project room invites the server's service, independently of the owner's
//! choice to bind an Agent. The service may accept the invitation later.
use super::{CreateRoomConfig, ensure_creation_adoption, parse_state, state_events};
use crate::{hagency::model::Command, home::agent_service, matrix_context};
use anyhow::{Result, anyhow};
use matrix_sdk::{
    Client,
    ruma::{OwnedUserId, RoomId},
};
use serde_json::Value;

pub(in crate::home) fn applies(config: &CreateRoomConfig, project: Option<&str>) -> bool {
    !config.space && !config.encrypted && config.parent.is_some() && project.is_some()
}

pub(in crate::home) async fn discover(client: &Client) -> Result<Option<OwnedUserId>> {
    matrix_context::ensure_current(client)?;
    let metadata = ::hagency::server_admission::discover(client.homeserver().as_str())
        .await
        .map_err(|error| anyhow!(crate::i18n::tr(error.message()).to_owned()))?;
    matrix_context::ensure_current(client)?;
    let service = metadata
        .service_mxid
        .as_deref()
        .and_then(|id| OwnedUserId::try_from(id).ok())
        .filter(|id| id.localpart() == "_hagency_service")
        .ok_or_else(|| {
            anyhow!(crate::i18n::tr(
                "The Hagency server metadata is invalid or does not match the requested server address."
            ))
        })?;
    let owner = client.user_id().ok_or_else(|| anyhow!("Sign in first."))?;
    Ok((owner.server_name() == service.server_name()).then_some(service))
}

/// Both the original journal and a linked room's Finish setup action reach
/// this check. A linked room may have enabled encryption since creation.
pub(super) async fn ensure_invited(client: &Client, room: &RoomId) -> Result<()> {
    let events = state_events(client, room).await?;
    let owner = client.user_id().ok_or_else(|| anyhow!("Sign in first."))?;
    let state = parse_state(room, &events, owner)?;
    // A v12 ID has no server suffix. Use the creator in the same authoritative
    // snapshot as membership and permissions, including on legacy recovery.
    if state.creator_server != owner.server_name()
        || state.space
        || events
            .iter()
            .any(|e| e["type"] == "m.room.encryption" && e["state_key"] == "")
    {
        return Ok(());
    }
    let Some(service) = discover(client).await? else {
        return Ok(());
    };
    // Adoption requires only an invitation. Binding separately checks the
    // service's ability to invite Agents, even when it has already joined.
    if matches!(state.service_membership.as_str(), "join" | "invite") {
        return Ok(());
    }
    if agent_service::needs_invitation(&state, owner, &service).map_err(|code| anyhow!(code))? {
        agent_service::invite_once(client, room, service).await?;
    }
    Ok(())
}

pub(in crate::home) async fn finish<F, Fut>(
    client: &Client,
    room: &RoomId,
    config: &CreateRoomConfig,
    project_id: String,
    adopt: F,
) -> Result<()>
where
    F: FnOnce(Command) -> Fut,
    Fut: std::future::Future<Output = Result<Value, String>>,
{
    if applies(config, Some(&project_id)) {
        ensure_invited(client, room).await?;
    }
    matrix_context::ensure_current(client)?;
    let value = adopt(Command::AdoptRoom {
        project_id: project_id.clone(),
        room_id: room.to_string(),
    })
    .await
    .map_err(|e| anyhow!(e))?;
    ensure_creation_adoption(&value, room, false, Some(&project_id))
}
