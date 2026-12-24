//! Desktop-only preparation of the signed-in owner's appservice. A puppet,
//! remote room creator or caller never selects the recipient of a power grant.
use matrix_sdk::{
    Client, RoomState,
    ruma::{
        OwnedRoomId, OwnedUserId, UserId,
        api::client::room::create_room::v3::{Request, RoomPreset},
        events::room::power_levels::RoomPowerLevels,
        serde::Raw,
    },
};
use serde_json::{Value, json};
use std::time::Duration;
use crate::{hagency::backend::Service, matrix_context};
use super::space_management::fresh_state;

pub(crate) const HELP: &str =
    "Ask a room administrator to invite the Hagency service and allow it to invite Agents.";
const DENIED: &str = "agent_service_invite_permission_required";

pub(crate) fn identity(viewer: &UserId) -> Option<OwnedUserId> {
    UserId::parse(format!("@_hagency_service:{}", viewer.server_name())).ok()
}

async fn discover(client: &Client) -> Option<OwnedUserId> {
    let viewer = client.user_id()?;
    let expected = identity(viewer)?;
    let metadata = tokio::time::timeout(
        Duration::from_secs(4),
        ::hagency::server_admission::discover(client.homeserver().as_str()),
    )
    .await
    .ok()?
    .ok()?;
    (metadata.service_mxid.as_deref() == Some(expected.as_str())).then_some(expected)
}

fn configure(
    request: &mut Request,
    owner: &UserId,
    service: OwnedUserId,
    privileged_creator: bool,
) {
    if request.is_direct || identity(owner).as_ref() != Some(&service) {
        return;
    }
    if !request.invite.contains(&service) {
        request.invite.push(service.clone());
    }
    if request.preset == Some(RoomPreset::PrivateChat) {
        // Overrides can replace the entire users map. v12 instead forbids
        // listing the implicit, privileged creator.
        let mut content = json!({"invite":50,"users":{(service.as_str()):50}});
        if !privileged_creator {
            content["users"][owner.as_str()] = json!(100);
        }
        request.power_level_content_override = Raw::new(&content).ok().map(Raw::cast_unchecked);
    }
}

pub(super) async fn configure_group(client: &Client, request: &mut Request) {
    if request.is_direct
        || request.creation_content.is_some()
        || !matrix_context::is_current(client)
    {
        return;
    }
    let (Some(owner), Some(service)) = (client.user_id(), discover(client).await) else {
        return;
    };
    let privileged = if request.preset == Some(RoomPreset::PrivateChat) {
        let version = match tokio::time::timeout(
            Duration::from_secs(3),
            client.homeserver_capabilities().room_versions(),
        )
        .await
        {
            Ok(Ok(versions)) => versions.default,
            _ => {
                // Do not risk stripping the creator's permissions on an unknown
                // room version. Binding will recheck the actual power event.
                request.invite.push(service);
                return;
            }
        };
        version
            .rules()
            .is_some_and(|r| r.authorization.additional_room_creators)
    } else {
        false
    };
    configure(request, owner, service, privileged);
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
            repairable: levels.user_can_invite(viewer)
                && levels.user_can_change_user_power_level(viewer, &service),
        }
    }
    pub fn allowed(self, present: bool, banned: bool, can_invite: bool) -> bool {
        !banned && (present || can_invite) && (self.powered || (can_invite && self.repairable))
    }
}

fn grant(content: &mut Value, service: &UserId, levels: &RoomPowerLevels) -> Result<(), String> {
    let obj = content.as_object_mut().ok_or(DENIED)?;
    let users = obj
        .entry("users")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or(DENIED)?;
    users.insert(service.to_string(), json!(levels.invite));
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
    let target = discover(&client).await.ok_or("invalid_service_identity")?;
    let mut raised = false;
    let mut invited = false;
    for delay in [0, 100, 200, 400, 800] {
        if delay > 0 {
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
        service.check()?;
        let mut state = tokio::time::timeout(Duration::from_secs(4), fresh_state(&client, &room))
            .await
            .map_err(|_| "service_invitation_denied")?
            .map_err(|_| "service_invitation_denied")?;
        if state.space || !state.viewer_joined {
            return Err("room_join_required".into());
        }
        let present = matches!(state.service_membership.as_str(), "join" | "invite");
        let access = Access::for_levels(&state.levels, owner);
        if state.service_membership == "ban" {
            return Err("agent_service_banned".into());
        }
        if !access.allowed(present, false, state.levels.user_can_invite(owner)) {
            return Err(DENIED.into());
        }
        if present && access.powered {
            // A pending invitation is sufficient for binding. Give the
            // appservice a short head start when we just changed its access.
            if state.service_membership == "invite" && (raised || invited) && delay < 400 {
                continue;
            }
            return service.check();
        }
        if !access.powered && !raised {
            grant(&mut state.power_content, &target, &state.levels)?;
            service.check()?;
            room.send_state_event_raw("m.room.power_levels", "", state.power_content)
                .await
                .map_err(|_| DENIED)?;
            raised = true;
        }
        if !present && !invited {
            service.check()?;
            // A racing invite or an uncertain response is resolved by reading
            // membership, never by blindly repeating a write.
            let _ = room.invite_user_by_id(&target).await;
            invited = true;
        }
    }
    Err("service_invitation_denied".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_sdk::ruma::{user_id, events::room::power_levels::RoomPowerLevelsEventContent};
    #[test]
    fn private_group_preserves_creator_and_never_invites_foreign_service_or_dm() {
        let owner = user_id!("@me:example.org");
        let service = identity(owner).unwrap();
        let mut request = Request::new();
        request.preset = Some(RoomPreset::PrivateChat);
        configure(
            &mut request,
            owner,
            identity(user_id!("@x:foreign.org")).unwrap(),
            false,
        );
        assert!(request.invite.is_empty());
        request.is_direct = true;
        configure(&mut request, owner, service.clone(), false);
        assert!(request.invite.is_empty());
        request.is_direct = false;
        for privileged in [true, false] {
            configure(&mut request, owner, service.clone(), privileged);
            assert_eq!(request.invite, [service.clone()]);
            let v: Value = serde_json::from_str(
                request
                    .power_level_content_override
                    .as_ref()
                    .unwrap()
                    .json()
                    .get(),
            )
            .unwrap();
            assert_eq!(v["users"][service.as_str()], v["invite"]);
            assert_eq!(v["users"][owner.as_str()].is_null(), privileged);
        }
    }

    #[test]
    fn old_room_grants_only_invite_level_and_checks_both_permissions() {
        let owner = user_id!("@me:example.org");
        let service = identity(owner).unwrap();
        let mut raw = json!({"invite":35,"users":{"@me:example.org":100,"@other:s":9},"custom":{"keep":true}});
        let levels = |v: &Value| {
            RoomPowerLevels::new(
                Some(serde_json::from_value::<RoomPowerLevelsEventContent>(v.clone()).unwrap())
                    .into(),
                &matrix_sdk::ruma::RoomVersionId::V10
                    .rules()
                    .unwrap()
                    .authorization,
                [],
            )
        };
        let mut restricted = raw.clone();
        restricted["users"]["@inviter:example.org"] = json!(35);
        let inviter = Access::for_levels(&levels(&restricted), user_id!("@inviter:example.org"));
        assert!(
            !inviter.allowed(false, false, true),
            "inviting people cannot grant power levels"
        );
        let old = levels(&raw);
        let access = Access::for_levels(&old, owner);
        assert!(access.allowed(false, false, true));
        assert!(!access.allowed(true, false, false));
        assert!(!access.allowed(false, true, true));
        grant(&mut raw, &service, &old).unwrap();
        assert_eq!(
            raw,
            json!({"invite":35,"users":{"@me:example.org":100,"@other:s":9,"@_hagency_service:example.org":35},"custom":{"keep":true}})
        );
        let ready = Access::for_levels(&levels(&raw), user_id!("@member:example.org"));
        assert!(ready.allowed(true, false, false));
        assert!(!ready.allowed(false, false, false));
    }
}
