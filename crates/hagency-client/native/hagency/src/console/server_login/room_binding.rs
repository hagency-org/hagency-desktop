//! Repair a missing service invitation only after the server has checked the
//! requested binding's owner, Project, Room and creation policy. Never grant
//! power levels, invite arbitrary users, or replace the durable command key.
use super::matrix_creations::{MatrixOperation, same_reply_identity, service_identity};
use super::{OwnerError, OwnerOperation, OwnerReply, ServerLogin};
use serde_json::Value;

impl ServerLogin {
    pub(in crate::console) async fn bind_agent_room(
        &self,
        cookie: &str,
        agent: String,
        project: String,
        room: String,
        command: String,
    ) -> Result<OwnerReply, OwnerError> {
        let operation = || OwnerOperation::Bind {
            agent: agent.clone(),
            project: project.clone(),
            room: room.clone(),
            command: command.clone(),
        };
        let mut first = self.owner_api(cookie, operation()).await;
        if first
            .as_ref()
            .is_err_and(|e| e.code == "private_agent_owner_direct_only")
        {
            // A new local Agent is private, which serves only its owner's direct chat. Binding it to a
            // project Room is the owner asking it to serve that Room, so it becomes public first. This
            // is reversible: making it private again requires leaving its project Rooms.
            self.owner_api(
                cookie,
                OwnerOperation::MakePublic {
                    agent: agent.clone(),
                },
            )
            .await?;
            first = self.owner_api(cookie, operation()).await;
        }
        match first {
            Err(error) if error.code == "service_invitation_denied" => {}
            result => return result,
        }
        let discovery = self.matrix_api(cookie, MatrixOperation::Discovery).await?;
        let service = service_identity(&discovery.value, &discovery.owner)?;
        let state = self
            .matrix_api(cookie, MatrixOperation::State(room.clone()))
            .await?;
        if !same_reply_identity(&discovery, &state) {
            return Err(OwnerError::new(401, "matrix_account_changed"));
        }
        if needs_invitation(&state.value, &state.owner, &service)? {
            let invited = self
                .matrix_api(
                    cookie,
                    MatrixOperation::InviteService {
                        room: room.clone(),
                        owner: state.owner.clone(),
                        discovery: discovery.value.clone(),
                    },
                )
                .await?;
            if !same_reply_identity(&discovery, &invited) {
                return Err(OwnerError::new(401, "matrix_account_changed"));
            }
        }
        // The server accepts the invitation and reconciles puppet membership.
        // An uncertain invite is recovered by reading membership on the next
        // same-key retry; an accepted binding is recovered by command status.
        self.owner_api(cookie, operation()).await
    }
}

fn needs_invitation(state: &Value, owner: &str, service: &str) -> Result<bool, OwnerError> {
    let events = state
        .as_array()
        .ok_or_else(|| OwnerError::new(502, "invalid_matrix_response"))?;
    let content = |kind: &str, key: &str| {
        events
            .iter()
            .find(|event| event["type"] == kind && event["state_key"] == key)
            .map(|event| &event["content"])
    };
    if content("m.room.member", owner).is_none_or(|c| c["membership"] != "join") {
        return Err(OwnerError::new(403, "room_join_required"));
    }
    let membership = content("m.room.member", service).and_then(|c| c["membership"].as_str());
    if membership == Some("ban") {
        return Err(OwnerError::new(403, "agent_service_banned"));
    }
    let powers = content("m.room.power_levels", "")
        .ok_or_else(|| OwnerError::new(502, "invalid_matrix_response"))?;
    let level = |key: &str, default: i64| -> Result<i64, OwnerError> {
        match powers.get(key) {
            None => Ok(default),
            Some(value) => value
                .as_i64()
                .ok_or_else(|| OwnerError::new(502, "invalid_matrix_response")),
        }
    };
    let invite = level("invite", 0)?;
    let default = level("users_default", 0)?;
    let user_level = |user: &str| -> Result<i64, OwnerError> {
        match powers.get("users").and_then(|users| users.get(user)) {
            None => Ok(default),
            Some(value) => value
                .as_i64()
                .ok_or_else(|| OwnerError::new(502, "invalid_matrix_response")),
        }
    };
    if user_level(service)? < invite {
        return Err(OwnerError::new(
            403,
            "agent_service_invite_permission_required",
        ));
    }
    if matches!(membership, Some("join" | "invite")) {
        return Ok(false);
    }
    // From v12 creators have unbounded power and are absent from users.
    // This exception applies to the inviting owner only, never to the service.
    let creator = events
        .iter()
        .find(|e| e["type"] == "m.room.create" && e["state_key"] == "")
        .is_some_and(|event| {
            let create = &event["content"];
            let Some(version) = create["room_version"].as_str() else {
                return false;
            };
            if matches!(version, "" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "10" | "11") {
                return false;
            }
            event["sender"] == owner
                || create["additional_creators"]
                    .as_array()
                    .is_some_and(|creators| creators.iter().any(|id| id == owner))
        });
    if !creator && user_level(owner)? < invite {
        return Err(OwnerError::new(403, "matrix_permission_denied"));
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn v12_creator_can_repair_an_invite_but_never_bypasses_service_power() {
        let owner = "@owner:test";
        let service = "@_hagency_service:test";
        let mut state = json!([
            {"type":"m.room.member","state_key":owner,"content":{"membership":"join"}},
            {"type":"m.room.create","state_key":"","sender":owner,"content":{"room_version":"12"}},
            {"type":"m.room.power_levels","state_key":"","content":{"users":{},"invite":50}}
        ]);
        assert_eq!(
            needs_invitation(&state, owner, service).unwrap_err().code,
            "agent_service_invite_permission_required"
        );
        state[2]["content"]["users"][service] = json!(50);
        assert!(needs_invitation(&state, owner, service).unwrap());
        state[1]["sender"] = json!("@other:test");
        assert_eq!(
            needs_invitation(&state, owner, service).unwrap_err().code,
            "matrix_permission_denied"
        );
        state[1]["content"]["additional_creators"] = json!([owner]);
        assert!(needs_invitation(&state, owner, service).unwrap());
        state[1]["content"]["room_version"] = json!("11");
        state[1]["sender"] = json!(owner);
        assert_eq!(
            needs_invitation(&state, owner, service).unwrap_err().code,
            "matrix_permission_denied"
        );
        for membership in ["invite", "join"] {
            let mut existing = state.clone();
            existing.as_array_mut().unwrap().push(json!({
                "type":"m.room.member","state_key":service,"content":{"membership":membership}
            }));
            assert!(!needs_invitation(&existing, owner, service).unwrap());
        }
    }

    #[test]
    fn service_preparation_respects_membership_and_never_grants_power() {
        let mut state = json!([
            {"type":"m.room.member","state_key":"@owner:test","content":{"membership":"join"}},
            {"type":"m.room.power_levels","state_key":"","content":{"users":{"@owner:test":100},"invite":0}}
        ]);
        assert!(needs_invitation(&state, "@owner:test", "@_hagency_service:test").unwrap());
        state[1]["content"]["invite"] = json!(50);
        assert_eq!(
            needs_invitation(&state, "@owner:test", "@_hagency_service:test")
                .unwrap_err()
                .code,
            "agent_service_invite_permission_required"
        );
        state[1]["content"]["users"]["@_hagency_service:test"] = json!(50);
        assert!(needs_invitation(&state, "@owner:test", "@_hagency_service:test").unwrap());
        state[1]["content"]["users"]["@owner:test"] = json!(0);
        assert_eq!(
            needs_invitation(&state, "@owner:test", "@_hagency_service:test")
                .unwrap_err()
                .code,
            "matrix_permission_denied"
        );
        state.as_array_mut().unwrap().push(json!({"type":"m.room.member","state_key":"@_hagency_service:test","content":{"membership":"ban"}}));
        assert_eq!(
            needs_invitation(&state, "@owner:test", "@_hagency_service:test")
                .unwrap_err()
                .code,
            "agent_service_banned"
        );
        state[0]["content"]["membership"] = json!("leave");
        assert_eq!(
            needs_invitation(&state, "@owner:test", "@_hagency_service:test")
                .unwrap_err()
                .code,
            "room_join_required"
        );
    }
}
