//! Desktop invitations target only the discovered local appservice.
//! Neither room setup nor Agent binding may change room permissions.
use super::space_management::{FreshState, fresh_state, project_service};
use crate::{hagency::backend::Service, matrix_context};
use matrix_sdk::{
    Client, RoomState,
    config::RequestConfig,
    ruma::{
        OwnedRoomId, OwnedUserId, RoomId, UserId,
        api::{
            client::membership::invite_user::v3::{InvitationRecipient, InviteUserId, Request},
            error::ErrorKind,
        },
        events::room::power_levels::RoomPowerLevels,
    },
};
use std::time::Duration;

pub(crate) const HELP: &str =
    "Ask a room administrator to invite the Hagency service and allow it to invite Agents.";
const DENIED: &str = "agent_service_invite_permission_required";

pub(crate) fn identity(viewer: &UserId) -> Option<OwnedUserId> {
    UserId::parse(format!("@_hagency_service:{}", viewer.server_name())).ok()
}

#[derive(Default, Debug, Clone, Copy, PartialEq)]
pub(crate) struct Access {
    pub powered: bool,
    pub repairable: bool,
}
impl Access {
    pub fn for_levels(levels: &RoomPowerLevels, viewer: &UserId) -> Self {
        let Some(service) = identity(viewer) else {
            return Self::default();
        };
        Self {
            powered: levels.user_can_invite(&service),
            repairable: false,
        }
    }
    pub fn allowed(self, present: bool, banned: bool, can_invite: bool) -> bool {
        !banned && (present || can_invite) && self.powered
    }
}

pub(super) fn needs_invitation(
    state: &FreshState,
    owner: &UserId,
    target: &UserId,
) -> Result<bool, &'static str> {
    if state.creator_server != owner.server_name() || identity(owner).as_deref() != Some(target) {
        return Err("invalid_service_identity");
    }
    if state.service_membership == "ban" {
        return Err("agent_service_banned");
    }
    if !state.levels.user_can_invite(target) {
        return Err(DENIED);
    }
    if matches!(state.service_membership.as_str(), "join" | "invite") {
        return Ok(false);
    }
    if !state.levels.user_can_invite(owner) {
        return Err("matrix_permission_denied");
    }
    Ok(true)
}

pub(super) async fn invite_once(
    client: &Client,
    room: &RoomId,
    service: OwnedUserId,
) -> anyhow::Result<()> {
    matrix_context::ensure_current(client)?;
    let recipient = InvitationRecipient::UserId(InviteUserId::new(service));
    // A lost response is resolved by reading membership on the next attempt.
    let result = client
        .send(Request::new(room.to_owned(), recipient))
        .with_request_config(RequestConfig::new().retry_limit(0))
        .await;
    matrix_context::ensure_current(client)?;
    if let Err(error) = result {
        if error.client_api_error_kind() == Some(&ErrorKind::Forbidden) {
            anyhow::bail!("matrix_permission_denied");
        }
        return Err(error.into());
    }
    Ok(())
}

static PREPARING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(crate) async fn prepare(service: &Service, id: &str) -> Result<(), String> {
    let _serial = PREPARING.lock().await;
    service.check()?;
    let client = crate::sliding_sync::get_client().ok_or("matrix_sign_in_required")?;
    let owner = client.user_id().ok_or("matrix_sign_in_required")?;
    let id = OwnedRoomId::try_from(id).map_err(|_| "invalid_room_id")?;
    // A newly created Space child may reach the creation journal just
    // before the first sync that installs its joined Room in the client.
    let mut joined = client
        .get_room(&id)
        .filter(|r| r.state() == RoomState::Joined);
    for delay in [100, 200, 400, 800] {
        if joined.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(delay)).await;
        service.check()?;
        joined = client
            .get_room(&id)
            .filter(|r| r.state() == RoomState::Joined);
    }
    let room = joined.ok_or("room_join_required")?;
    if room.is_direct().await.unwrap_or(true) {
        return Err(super::room_registration::DIRECT_CHAT.into());
    }
    let target = tokio::time::timeout(Duration::from_secs(4), project_service::discover(&client))
        .await
        .map_err(|_| "invalid_service_identity")?
        .map_err(|_| "invalid_service_identity")?
        .ok_or("invalid_service_identity")?;
    service.check()?;
    let state = tokio::time::timeout(Duration::from_secs(4), fresh_state(&client, &room))
        .await
        .map_err(|_| "service_invitation_denied")?
        .map_err(|_| "service_invitation_denied")?;
    service.check()?;
    if state.space || !state.viewer_joined {
        return Err("room_join_required".into());
    }
    if needs_invitation(&state, owner, &target)? {
        invite_once(&client, &id, target)
            .await
            .map_err(|error| error.to_string())?;
    }
    service.check()
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_sdk::ruma::{room_id, user_id};
    use serde_json::json;

    fn snapshot(creator: &UserId, membership: &str, power: u8) -> FreshState {
        let viewer = user_id!("@alice:example.org");
        let service = identity(viewer).unwrap();
        super::super::space_management::parse_state(
            room_id!("!opaque"),
            &[
                json!({"type":"m.room.create","state_key":"","sender":creator,"content":{"room_version":"12"}}),
                json!({"type":"m.room.member","state_key":viewer,"content":{"membership":"join"}}),
                json!({"type":"m.room.member","state_key":service,"content":{"membership":membership}}),
                json!({"type":"m.room.power_levels","state_key":"","content":{"invite":50,"users":{(service.as_str()):power}}}),
            ],
            viewer,
        ).unwrap()
    }

    #[test]
    fn administrator_cannot_automatically_raise_service_power() {
        let owner = user_id!("@alice:example.org");
        let service = identity(owner).unwrap();
        for membership in ["leave", "invite", "join"] {
            let state = snapshot(owner, membership, 0);
            assert!(state.levels.user_can_invite(owner));
            let access = Access::for_levels(&state.levels, owner);
            assert!(!access.repairable && !access.powered);
            assert!(!access.allowed(membership != "leave", false, true));
            assert_eq!(needs_invitation(&state, owner, &service), Err(DENIED));
            assert_eq!(
                state.power_content,
                json!({"invite":50,"users":{(service.as_str()):0}})
            );
        }
    }

    #[test]
    fn binding_accepts_pending_or_joined_service_and_only_invites_when_permitted() {
        let owner = user_id!("@alice:example.org");
        let creator = user_id!("@bob:example.org");
        let service = identity(owner).unwrap();
        let decide = |state: FreshState| needs_invitation(&state, owner, &service);
        for membership in ["invite", "join"] {
            let state = snapshot(creator, membership, 50);
            assert!(!state.levels.user_can_invite(owner));
            assert!(Access::for_levels(&state.levels, owner).allowed(true, false, false));
            assert_eq!(decide(state), Ok(false));
        }
        assert_eq!(decide(snapshot(owner, "leave", 50)), Ok(true));
        assert_eq!(
            decide(snapshot(creator, "leave", 50)),
            Err("matrix_permission_denied")
        );
        assert_eq!(
            decide(snapshot(owner, "ban", 0)),
            Err("agent_service_banned")
        );
        assert_eq!(
            decide(snapshot(user_id!("@bob:other.org"), "join", 50)),
            Err("invalid_service_identity")
        );
    }
}
