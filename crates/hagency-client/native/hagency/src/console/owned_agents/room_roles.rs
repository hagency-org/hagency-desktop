//! Owner view and editing of standing room roles sealed in a local Agent's device folder.
//!
//! GET `/console/api/owned-agents/{agent_id}/room-roles` lists every saved role for that
//! Agent (room, who set it, scope, timestamp, and full role text) without creating any
//! directory or key when none exist yet.
//!
//! POST `/console/api/owned-agents/{agent_id}/room-roles` requires this device to be the
//! Agent's execution device:
//! - Non-empty `role` (trimmed, <= `ROLE_BYTES`, no NUL) saves or updates the owner's
//!   standing role for `roomId` (applies to every conversation in that room).
//! - Empty `role` clears the saved role for `(roomId, givenBy)` (defaulting `givenBy` to
//!   the owner; the owner may also clear another member's saved role, never forge one).
use super::*;
use crate::console::owned_runtime::{
    e2ee,
    messages::roles::{self, Role},
};
use hagency_runtime::room_tools::ROLE_BYTES;

const EVERYONE: &str = "every conversation in this room";
const OWN: &str = "this person's conversations in this room";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Change {
    room_id: String,
    #[serde(default)]
    given_by: Option<String>,
    role: String,
}

fn device_root_read_only(profile_dir: &Path, agent: &str) -> PathBuf {
    profile_dir
        .join("agent-devices")
        .join(format!("{:x}", Sha256::digest(agent.as_bytes())))
}

pub(super) async fn handle(
    req: &mut Request,
    depot: &Depot,
    agent: String,
) -> Result<Value, OwnerError> {
    if req.uri().query().is_some() {
        return Err(error(400, "invalid_arguments"));
    }
    let change = match req.method().clone() {
        Method::GET => None,
        Method::POST => {
            require_execution_device(req, depot, &agent).await?;
            let input: Change = parse(req).await?;
            matrix(&input.room_id, '!')?;
            if let Some(by) = input.given_by.as_deref() {
                matrix(by, '@')?;
            }
            let trimmed = input.role.trim();
            if trimmed.len() > ROLE_BYTES || trimmed.contains('\0') {
                return Err(error(400, "invalid_arguments"));
            }
            Some(input)
        }
        _ => return Err(error(405, "unsupported_operation")),
    };
    let reply = api(req, depot, OwnerOperation::Agents).await?;
    let agents: Vec<ServerAgent> = serde_json::from_value(reply.value["agents"].clone())
        .map_err(|_| error(502, "invalid_server_response"))?;
    if !agents.iter().any(|record| record.id == agent) {
        return Err(error(403, "owner_scope_required"));
    }
    let root = console(depot)
        .map_err(|_| error(503, "local_state_unavailable"))?
        .0
        .server_login
        .state_directory()
        .ok_or_else(|| error(503, "local_state_unavailable"))?;
    recheck(depot).map_err(|_| error(401, "sign_in_required"))?;
    tokio::task::spawn_blocking(move || apply(&root, &reply, &agent, change))
        .await
        .map_err(|_| error(503, "local_state_unavailable"))?
}

fn apply(
    root: &Path,
    reply: &OwnerReply,
    agent: &str,
    change: Option<Change>,
) -> Result<Value, OwnerError> {
    let profile_dir = journal_profile_directory(
        root,
        &reply.origin,
        &reply.issuer,
        &reply.subject,
        &reply.owner,
    )
    .map_err(|err| match err {
        Error::Unauthorized => error(403, "owner_scope_required"),
        _ => error(503, "local_state_unavailable"),
    })?;
    if let Some(change) = change {
        let target_by = change.given_by.as_deref().unwrap_or(reply.owner.as_str());
        let trimmed = change.role.trim();
        if target_by != reply.owner && !trimmed.is_empty() {
            // The owner can clear another member's saved role, never author one under their MXID.
            return Err(error(400, "invalid_arguments"));
        }
        if trimmed.is_empty() {
            let device_root = device_root_read_only(&profile_dir, agent);
            if roles::any(&device_root) {
                roles::remove(&device_root, &change.room_id, target_by);
            }
        } else {
            let device_root = e2ee::agent_root(&profile_dir, agent)
                .map_err(|_| error(503, "local_state_unavailable"))?;
            let saved = Role {
                version: 1,
                room: change.room_id,
                by: reply.owner.clone(),
                set: now(),
                text: trimmed.to_owned(),
            };
            roles::save(&device_root, &saved)
                .map_err(|_| error(503, "local_state_unavailable"))?;
        }
    }
    let device_root = device_root_read_only(&profile_dir, agent);
    let mut listed = roles::list(&device_root);
    listed.sort_by(|a, b| {
        a.room
            .cmp(&b.room)
            .then_with(|| (a.by != reply.owner).cmp(&(b.by != reply.owner)))
            .then_with(|| a.by.cmp(&b.by))
    });
    let items: Vec<Value> = listed
        .into_iter()
        .map(|role| {
            let is_owner = role.by == reply.owner;
            json!({
                "roomId": role.room,
                "givenBy": role.by,
                "isOwner": is_owner,
                "appliesTo": if is_owner { EVERYONE } else { OWN },
                "savedUnixSeconds": role.set,
                "role": role.text,
            })
        })
        .collect();
    Ok(json!({
        "agentId": agent,
        "ownerMxid": reply.owner,
        "maxBytes": ROLE_BYTES,
        "roles": items,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(owner: &str) -> OwnerReply {
        OwnerReply {
            origin: "https://hagency.example.test/".into(),
            issuer: "https://hagency.example.test/auth/".into(),
            subject: "sub-owner".into(),
            owner: owner.into(),
            value: Value::Null,
        }
    }

    #[test]
    fn list_edit_and_clear_owner_and_member_roles_without_forging() {
        let temp = hagency_platform::legacy_writer::test_support::initialized_tempdir().unwrap();
        let root = temp.path().join("state");
        let owner = "@owner:example.test";
        let member = "@lead:example.test";
        let room = "!room:example.test";
        let agent = "agt_roles_1";
        let r = reply(owner);

        // Initial read creates no directory or key on disk.
        let empty = apply(&root, &r, agent, None).unwrap();
        assert_eq!(empty["roles"], json!([]));
        let profile = journal_profile_directory(
            &root,
            &r.origin,
            &r.issuer,
            &r.subject,
            &r.owner,
        )
        .unwrap();
        assert!(!roles::any(&device_root_read_only(&profile, agent)));

        // Owner saves a room-wide role.
        let after_save = apply(
            &root,
            &r,
            agent,
            Some(Change {
                room_id: room.into(),
                given_by: None,
                role: "  Review PRs and commit fixes.  ".into(),
            }),
        )
        .unwrap();
        assert_eq!(after_save["roles"].as_array().unwrap().len(), 1);
        assert_eq!(after_save["roles"][0]["role"], "Review PRs and commit fixes.");
        assert_eq!(after_save["roles"][0]["isOwner"], true);
        assert_eq!(after_save["roles"][0]["appliesTo"], EVERYONE);

        // Simulate a member-scoped role saved by the Agent via set_room_role.
        let device_root = e2ee::agent_root(&profile, agent).unwrap();
        roles::save(
            &device_root,
            &Role {
                version: 1,
                room: room.into(),
                by: member.into(),
                set: 1_700_000_000,
                text: "don't commit".into(),
            },
        )
        .unwrap();

        // Listing exposes both the owner role (first) and the member role with full metadata.
        let both = apply(&root, &r, agent, None).unwrap();
        let items = both["roles"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!((items[0]["givenBy"].as_str(), items[0]["isOwner"].as_bool()), (Some(owner), Some(true)));
        assert_eq!((items[1]["givenBy"].as_str(), items[1]["isOwner"].as_bool()), (Some(member), Some(false)));
        assert_eq!(items[1]["role"], "don't commit");
        assert_eq!(items[1]["appliesTo"], OWN);

        // Owner cannot forge a non-empty role attributed to another member.
        let forged = apply(
            &root,
            &r,
            agent,
            Some(Change {
                room_id: room.into(),
                given_by: Some(member.into()),
                role: "forged instruction".into(),
            }),
        );
        assert!(forged.is_err());

        // Owner can clear the member's unwanted role with empty text.
        let cleared_member = apply(
            &root,
            &r,
            agent,
            Some(Change {
                room_id: room.into(),
                given_by: Some(member.into()),
                role: "".into(),
            }),
        )
        .unwrap();
        assert_eq!(cleared_member["roles"].as_array().unwrap().len(), 1);
        assert_eq!(cleared_member["roles"][0]["givenBy"], owner);

        // Owner can clear their own standing role too.
        let cleared_owner = apply(
            &root,
            &r,
            agent,
            Some(Change {
                room_id: room.into(),
                given_by: Some(owner.into()),
                role: "   ".into(),
            }),
        )
        .unwrap();
        assert_eq!(cleared_owner["roles"], json!([]));
    }
}
