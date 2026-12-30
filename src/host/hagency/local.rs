//! Local-agent controls for the Agent menu: service, private chat, encryption
//! and Rooms. Uses the same native owner engine and Matrix client as the
//! native panel. Scripts pass only an Agent ID; Room IDs come from bindings.
use super::{parse, Id, ManagementPermission, Value};
use crate::hagency::{
    backend::{LocalAgentHost, Service},
    model::{Command, LocalAction},
};
use serde::Deserialize;
use serde_json::json;
pub(super) const STATUS: &str = "hagency.personal_agents.status";
pub(super) const SERVICE: &str = "hagency.personal_agents.service";
pub(super) const CHAT_OPEN: &str = "hagency.personal_agents.chat.open";
pub(super) const CHAT_ENCRYPT: &str = "hagency.personal_agents.chat.encrypt";
pub(super) const ROOM_ROLES_LIST: &str = "hagency.personal_agents.room_roles.list";
pub(super) const ROOM_ROLES_SAVE: &str = "hagency.personal_agents.room_roles.save";
const MAX_ROOM_ROLE_BYTES: usize = 2000;
pub(super) fn permissions(service: &str) -> &'static [ManagementPermission] {
    use ManagementPermission::*;
    match service {
        STATUS | ROOM_ROLES_LIST => &[ReadPersonalAgentSettings],
        SERVICE | CHAT_OPEN | CHAT_ENCRYPT | ROOM_ROLES_SAVE => &[ReadPersonalAgentSettings, EditPersonalAgentPolicy],
        _ => &[],
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetService {
    id: String,
    running: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SaveRoomRole {
    id: String,
    room_id: String,
    #[serde(default)]
    given_by: Option<String>,
    role: String,
}
pub(super) enum Call {
    Status(String),
    Service(String, bool),
    ChatOpen(String),
    ChatEncrypt(String),
    RoomRolesList(String),
    RoomRolesSave {
        id: String,
        room_id: String,
        given_by: Option<String>,
        role: String,
    },
}
fn agent_id(id: &str) -> Result<(), String> {
    if (1..=128).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        Ok(())
    } else {
        Err("invalid_management_arguments".into())
    }
}
fn matrix_id(value: &str, sigil: char) -> Result<(), String> {
    let valid = value.starts_with(sigil)
        && value.len() <= 255
        && value.contains(':')
        && !value.chars().any(char::is_control)
        && !value.chars().any(char::is_whitespace);
    if valid {
        Ok(())
    } else {
        Err("invalid_management_arguments".into())
    }
}
pub(super) fn parse_call(service: &str, args: Value) -> Result<Option<Call>, String> {
    let call = match service {
        STATUS => Call::Status(parse::<Id>(args)?.id),
        SERVICE => {
            let input: SetService = parse(args)?;
            Call::Service(input.id, input.running)
        }
        CHAT_OPEN => Call::ChatOpen(parse::<Id>(args)?.id),
        CHAT_ENCRYPT => Call::ChatEncrypt(parse::<Id>(args)?.id),
        ROOM_ROLES_LIST => Call::RoomRolesList(parse::<Id>(args)?.id),
        ROOM_ROLES_SAVE => {
            let input: SaveRoomRole = parse(args)?;
            matrix_id(&input.room_id, '!')?;
            if let Some(by) = input.given_by.as_deref() {
                matrix_id(by, '@')?;
            }
            let trimmed = input.role.trim();
            if trimmed.len() > MAX_ROOM_ROLE_BYTES || trimmed.contains('\0') {
                return Err("invalid_room_role".into());
            }
            Call::RoomRolesSave {
                id: input.id,
                room_id: input.room_id,
                given_by: input.given_by,
                role: trimmed.to_owned(),
            }
        }
        _ => return Ok(None),
    };
    match &call {
        Call::Status(id)
        | Call::Service(id, _)
        | Call::ChatOpen(id)
        | Call::ChatEncrypt(id)
        | Call::RoomRolesList(id)
        | Call::RoomRolesSave { id, .. } => agent_id(id)?,
    }
    Ok(Some(call))
}

/// The service's own account must be the mini app's account.
fn service_for(account: &str) -> Result<Service, String> {
    let service = Service::for_current()?;
    if crate::sliding_sync::current_user_id().is_none_or(|user| user.as_str() != account) {
        return Err("matrix_account_changing".into());
    }
    Ok(service)
}
fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or("")
}
/// `hagency.session` says whether this computer runs this account's Agents,
/// so the page offers a local Agent only where one can run, and names what
/// is missing otherwise. Display only: it authorizes nothing, and it is left
/// out when it cannot be told right now.
pub(super) fn display(service: &str, mut value: Value) -> Value {
    if service != "hagency.session" {
        return value;
    }
    if let Ok(host) = Service::for_current().and_then(|service| service.local_agent_host()) {
        host_fields(&mut value, host);
    }
    value
}
fn host_fields(value: &mut Value, host: LocalAgentHost) {
    let Some(object) = value.as_object_mut() else { return };
    object.insert("localAgentsHere".into(), json!(host == LocalAgentHost::Here));
    if let Some(need) = host.need() {
        object.insert("localAgentsNeed".into(), json!(need));
    }
}
/// One state per Agent, worded by the mini app: processing, running,
/// starting, waiting, attention or stopped.
fn service_state(value: &Value, agent: &str) -> &'static str {
    let service = &value["service"];
    let runtime = &value["runtime"];
    let ours = text(runtime, "agentId") == agent;
    let phases: Vec<&str> = if !ours {
        Vec::new()
    } else if let Some(bindings) = runtime["bindings"].as_array().filter(|b| !b.is_empty()) {
        bindings.iter().map(|b| text(b, "phase")).collect()
    } else {
        vec![text(runtime, "phase")]
    };
    let any = |set: &[&str]| phases.iter().any(|p| set.contains(p));
    let attention = !text(service, "lastError").is_empty()
        || (service["enabled"] == true && service["watcherRunning"] == false)
        || service["problems"].as_array().is_some_and(|p| !p.is_empty())
        // The watcher can be healthy with no connected Rooms. Its completed
        // discovery is not an Agent startup still making progress.
        || (service["enabled"] == true && service["phase"] == "serving"
            && service["rooms"].as_array().is_some_and(|rooms| rooms.is_empty())
            && !ours)
        || (ours && !text(runtime, "lastError").is_empty());
    if any(&["executing", "executing_chat_only", "executing_host_files"]) {
        "processing"
    } else if any(&["awaiting_approval", "waiting_owner"]) {
        "waiting"
    } else if attention {
        "attention"
    } else if any(&["online", "online_chat_only"]) {
        "running"
    } else if service["enabled"] == true
        || any(&["starting", "checking_provider", "waiting_for_lease"])
    {
        "starting"
    } else {
        "stopped"
    }
}
fn room_name(room: &matrix_sdk::Room) -> String {
    room.cached_display_name()
        .map(|name| name.to_string())
        .or_else(|| room.name())
        .unwrap_or_default()
}

struct SweepCache {
    identity: String,
    epoch: u64,
    fetched_at: std::time::Instant,
    payload: Value,
}

static DEVICES_SWEEP_CACHE: std::sync::LazyLock<tokio::sync::Mutex<Option<SweepCache>>> =
    std::sync::LazyLock::new(|| tokio::sync::Mutex::new(None));

static SERVICE_STATUSES_SWEEP_CACHE: std::sync::LazyLock<tokio::sync::Mutex<Option<SweepCache>>> =
    std::sync::LazyLock::new(|| tokio::sync::Mutex::new(None));

/// Reuses a single `Command::Devices` read across parallel status calls fired
/// during one My Agents refresh sweep (2 s TTL, keyed by service identity & epoch).
async fn cached_devices(service: &Service) -> Result<Value, String> {
    let identity = service.identity_str();
    let epoch = crate::account_session::epoch();
    let mut slot = DEVICES_SWEEP_CACHE.lock().await;
    if let Some(entry) = slot.as_ref()
        && entry.identity == identity
        && entry.epoch == epoch
        && entry.fetched_at.elapsed() < std::time::Duration::from_secs(2)
    {
        return Ok(entry.payload.clone());
    }
    let devices = service.execute(Command::Devices).await?;
    *slot = Some(SweepCache {
        identity: identity.to_owned(),
        epoch,
        fetched_at: std::time::Instant::now(),
        payload: devices.clone(),
    });
    Ok(devices)
}

/// Reuses one batch `Command::AgentServiceStatuses` read across parallel My Agents
/// status calls during one 2 s sweep, falling back to single-agent status if omitted.
async fn cached_service_status(service: &Service, id: &str) -> Result<Value, String> {
    let identity = service.identity_str();
    let epoch = crate::account_session::epoch();
    let batch_entry = {
        let mut slot = SERVICE_STATUSES_SWEEP_CACHE.lock().await;
        let fresh = slot.as_ref().is_some_and(|entry| {
            entry.identity == identity
                && entry.epoch == epoch
                && entry.fetched_at.elapsed() < std::time::Duration::from_secs(2)
        });
        if !fresh {
            if let Ok(statuses) = service.execute(Command::AgentServiceStatuses).await {
                *slot = Some(SweepCache {
                    identity: identity.to_owned(),
                    epoch,
                    fetched_at: std::time::Instant::now(),
                    payload: statuses,
                });
            }
        }
        slot.as_ref()
            .filter(|entry| {
                entry.identity == identity
                    && entry.epoch == epoch
                    && entry.fetched_at.elapsed() < std::time::Duration::from_secs(2)
            })
            .and_then(|entry| entry.payload.as_object()?.get(id).filter(|v| v.is_object()).cloned())
    };
    if let Some(value) = batch_entry {
        return Ok(value);
    }
    service
        .execute(Command::Local {
            agent_id: id.into(),
            action: LocalAction::AgentServiceStatus,
            input: None,
            binding_id: None,
            requester: None,
        })
        .await
}

struct Agent {
    /// The Agent record's own lifecycle state (`active`, `retiring`, `retired`).
    state: String,
    here: bool,
    device_name: String,
    bindings: Vec<Value>,
}
async fn agent(service: &Service, id: &str) -> Result<Agent, String> {
    let (details, devices, bindings) = tokio::try_join!(
        service.execute(Command::AgentDetails { agent_id: id.into() }),
        cached_devices(service),
        service.execute(Command::Bindings { agent_id: id.into() }),
    )?;
    let record = &details["agent"];
    if text(record, "id") != id {
        return Err("personal_agent_not_found".into());
    }
    let current = text(&devices, "currentDeviceId");
    let device = text(record, "executionDeviceId");
    let state = text(record, "state").to_owned();
    let record = devices["devices"]
        .as_array()
        .and_then(|all| all.iter().find(|d| text(d, "id") == device && d["revoked"] == false));
    let here = !current.is_empty() && device == current && record.is_some();
    let device_name = record.map(|d| text(d, "name").to_owned()).unwrap_or_default();
    let bindings = bindings["bindings"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|b| text(b, "agentId") == id)
        .collect();
    Ok(Agent { state, here, device_name, bindings })
}
/// A retiring or retired Agent stays that way whatever its old service
/// reported: it is never shown as starting or running, nor started again.
fn retirement(state: &str) -> Option<&'static str> {
    match state {
        "retiring" => Some("retiring"),
        "retired" => Some("retired"),
        _ => None,
    }
}
/// The Agent's active owner-direct Room, never a Room the script names.
/// A retired Agent has no chat to open.
fn direct_room(agent: &Agent) -> Result<matrix_sdk::ruma::OwnedRoomId, String> {
    if retirement(&agent.state).is_some() {
        return Err("personal_agent_retired".into());
    }
    let binding = agent
        .bindings
        .iter()
        .find(|b| text(b, "scopeKind") == "owner_direct" && b["projectId"].is_null() && text(b, "state") == "active")
        .ok_or("personal_agent_chat_unavailable")?;
    matrix_sdk::ruma::OwnedRoomId::try_from(text(binding, "roomId")).map_err(|_| "personal_agent_chat_unavailable".into())
}

/// The engine's own words for the state, "" when it gave none: this Agent's
/// runtime error, otherwise the service's.
fn service_detail(value: &Value, agent: &str) -> String {
    let runtime = &value["runtime"];
    let own = if text(runtime, "agentId") == agent { text(runtime, "lastError") } else { "" };
    let words = if own.trim().is_empty() { text(&value["service"], "lastError") } else { own };
    words.trim().chars().take(200).collect()
}

async fn status(account: &str, id: &str) -> Result<Value, String> {
    let service = service_for(account)?;
    let agent = agent(&service, id).await?;
    let mut detail = String::new();
    let state = if let Some(retired) = retirement(&agent.state) {
        retired
    } else if agent.here && service.local_agent_host().is_ok_and(|host| host != LocalAgentHost::Here) {
        // The Agent is assigned to this device, but nothing on this computer
        // runs this account's Agents (another account is hosted here, or
        // hosting is not set up). Its saved service state would only mislead.
        "no_host"
    } else if agent.here {
        let status = cached_service_status(&service, id).await;
        match status {
            Ok(value) => {
                detail = service_detail(&value, id);
                service_state(&value, id)
            }
            Err(_) => "unknown",
        }
    } else {
        "elsewhere"
    };
    let client = crate::sliding_sync::get_client();
    let chat = direct_room(&agent).ok().map(|room_id| {
        let room = client.as_ref().and_then(|c| c.get_room(&room_id));
        json!({
            "roomId": room_id.to_string(),
            "encrypted": room.as_ref().is_some_and(|r| r.encryption_state().is_encrypted()),
        })
    });
    let rooms: Vec<Value> = agent
        .bindings
        .iter()
        .filter(|b| text(b, "scopeKind") != "owner_direct")
        .map(|b| {
            let name = matrix_sdk::ruma::OwnedRoomId::try_from(text(b, "roomId"))
                .ok()
                .and_then(|room_id| client.as_ref().and_then(|c| c.get_room(&room_id)))
                .map(|room| room_name(&room))
                .unwrap_or_default();
            json!({"id": text(b, "id"), "name": name, "state": text(b, "state")})
        })
        .collect();
    // Daily and monthly limits reset at UTC midnight; show it in local time.
    let reset = chrono::Utc::now()
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .map(|midnight| midnight.and_utc().with_timezone(&chrono::Local).format("%H:%M").to_string());
    Ok(json!({"agentId": id, "agentState": agent.state, "here": agent.here, "deviceName": agent.device_name, "service": {"state": state, "detail": detail}, "chat": chat, "rooms": rooms, "resetLocalTime": reset}))
}

fn format_saved_local(unix_seconds: i64) -> String {
    chrono::DateTime::from_timestamp(unix_seconds, 0)
        .map(|dt| dt.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

fn enrich_room_roles(id: &str, agent: &Agent, raw: &Value) -> Value {
    let client = crate::sliding_sync::get_client();
    let resolve_room_name = |room_id: &str| -> String {
        matrix_sdk::ruma::OwnedRoomId::try_from(room_id)
            .ok()
            .and_then(|rid| client.as_ref().and_then(|c| c.get_room(&rid)))
            .map(|room| room_name(&room))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| room_id.to_owned())
    };
    let mut binding_by_room = std::collections::BTreeMap::new();
    let mut rooms = Vec::new();
    for b in &agent.bindings {
        if text(b, "scopeKind") == "owner_direct" {
            continue;
        }
        let room_id = text(b, "roomId");
        if room_id.is_empty() {
            continue;
        }
        let binding_id = text(b, "id");
        binding_by_room.insert(room_id.to_owned(), binding_id.to_owned());
        rooms.push(json!({
            "id": binding_id,
            "roomId": room_id,
            "name": resolve_room_name(room_id),
            "state": text(b, "state"),
        }));
    }
    let roles: Vec<Value> = raw["roles"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| {
            let room_id = text(item, "roomId");
            let saved_unix = item["savedUnixSeconds"].as_i64().unwrap_or(0);
            json!({
                "roomId": room_id,
                "bindingId": binding_by_room.get(room_id).cloned().unwrap_or_default(),
                "roomName": resolve_room_name(room_id),
                "givenBy": text(item, "givenBy"),
                "isOwner": item["isOwner"].as_bool().unwrap_or(false),
                "appliesTo": text(item, "appliesTo"),
                "savedUnixSeconds": saved_unix,
                "savedAtLocal": format_saved_local(saved_unix),
                "role": text(item, "role"),
            })
        })
        .collect();
    json!({
        "agentId": id,
        "here": agent.here,
        "deviceName": agent.device_name,
        "ownerMxid": text(raw, "ownerMxid"),
        "maxBytes": raw["maxBytes"].as_u64().unwrap_or(MAX_ROOM_ROLE_BYTES as u64),
        "roles": roles,
        "rooms": rooms,
    })
}

async fn room_roles_list(account: &str, id: &str) -> Result<Value, String> {
    let service = service_for(account)?;
    let agent = agent(&service, id).await?;
    if !agent.here {
        return Ok(enrich_room_roles(id, &agent, &json!({"roles": [], "maxBytes": MAX_ROOM_ROLE_BYTES})));
    }
    let raw = service
        .execute(Command::Local {
            agent_id: id.into(),
            action: LocalAction::RoomRoles,
            input: None,
            binding_id: None,
            requester: None,
        })
        .await?;
    Ok(enrich_room_roles(id, &agent, &raw))
}

async fn room_roles_save(
    account: &str,
    id: &str,
    room_id: String,
    given_by: Option<String>,
    role: String,
) -> Result<Value, String> {
    let service = service_for(account)?;
    let agent = agent(&service, id).await?;
    if !agent.here {
        return Err("personal_agent_not_on_this_device".into());
    }
    let current = service
        .execute(Command::Local {
            agent_id: id.into(),
            action: LocalAction::RoomRoles,
            input: None,
            binding_id: None,
            requester: None,
        })
        .await?;
    let owner_mxid = text(&current, "ownerMxid");
    let known_in_bindings = agent
        .bindings
        .iter()
        .any(|b| text(b, "roomId") == room_id);
    let known_in_saved = current["roles"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|r| text(r, "roomId") == room_id);
    if !known_in_bindings && !known_in_saved {
        return Err("room_role_room_unknown".into());
    }
    if let Some(by) = given_by.as_deref()
        && by != owner_mxid
        && !role.is_empty()
    {
        return Err("invalid_management_arguments".into());
    }
    let mut payload = json!({
        "roomId": room_id,
        "role": role,
    });
    if let Some(by) = given_by {
        payload["givenBy"] = json!(by);
    }
    let updated = service
        .execute(Command::Local {
            agent_id: id.into(),
            action: LocalAction::SaveRoomRole,
            input: Some(payload),
            binding_id: None,
            requester: None,
        })
        .await?;
    Ok(enrich_room_roles(id, &agent, &updated))
}

impl Call {
    pub(super) async fn execute(self, account: &str) -> Result<Value, String> {
        match self {
            Self::Status(id) => status(account, &id).await,
            Self::RoomRolesList(id) => room_roles_list(account, &id).await,
            Self::RoomRolesSave { id, room_id, given_by, role } => {
                room_roles_save(account, &id, room_id, given_by, role).await
            }
            Self::Service(id, running) => {
                let service = service_for(account)?;
                let agent = agent(&service, &id).await?;
                if running && retirement(&agent.state).is_some() {
                    return Err("personal_agent_retired".into());
                }
                if !agent.here {
                    return Err("personal_agent_not_on_this_device".into());
                }
                service
                    .execute(Command::Local {
                        agent_id: id.clone(),
                        action: if running { LocalAction::StartAgentService } else { LocalAction::StopAgentService },
                        input: running.then(|| json!({})),
                        binding_id: None,
                        requester: None,
                    })
                    .await?;
                *SERVICE_STATUSES_SWEEP_CACHE.lock().await = None;
                status(account, &id).await
            }
            Self::ChatOpen(id) => {
                let service = service_for(account)?;
                let room_id = direct_room(&agent(&service, &id).await?)?;
                makepad_widgets::Cx::post_action(crate::hagency::ui::OpenAgentChat { room_id: room_id.clone() });
                Ok(json!({"roomId": room_id.to_string()}))
            }
            Self::ChatEncrypt(id) => {
                let service = service_for(account)?;
                let room_id = direct_room(&agent(&service, &id).await?)?;
                let room = crate::sliding_sync::get_client()
                    .and_then(|client| client.get_room(&room_id))
                    .ok_or("personal_agent_chat_unavailable")?;
                // Matrix cannot turn a room's encryption off again.
                room.enable_encryption().await.map_err(|_| "personal_agent_encryption_failed")?;
                status(account, &id).await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn service_state_reduces_runtime_phases() {
        let agent = "agt_1";
        let runtime = |phase: &str| json!({"service": {"enabled": true, "watcherRunning": true},
            "runtime": {"agentId": agent, "phase": "online", "bindings": [{"phase": phase}]}});
        assert_eq!(service_state(&runtime("online_chat_only"), agent), "running");
        assert_eq!(service_state(&runtime("executing_chat_only"), agent), "processing");
        assert_eq!(service_state(&runtime("waiting_owner"), agent), "waiting");
        assert_eq!(service_state(&runtime("starting"), agent), "starting");
        assert_eq!(service_state(&json!({"service": {"enabled": false}, "runtime": null}), agent), "stopped");
        assert_eq!(service_state(&json!({"service": {"enabled": true, "lastError": "provider"}, "runtime": null}), agent), "attention");
        let no_rooms = json!({"service":{"enabled":true,"watcherRunning":true,"phase":"serving","rooms":[]},"runtime":null});
        assert_eq!(service_state(&no_rooms, agent), "attention");
        let mut discovering = no_rooms.clone();
        discovering["service"]["phase"] = "starting".into();
        assert_eq!(service_state(&discovering, agent), "starting");
        // Another Agent's runtime never reports this Agent as running.
        let other = json!({"service": {"enabled": false}, "runtime": {"agentId": "agt_2", "phase": "online"}});
        assert_eq!(service_state(&other, agent), "stopped");
    }
    /// The bundle shows `service.detail` under the state; it is always present.
    #[test]
    fn service_detail_is_the_engines_own_error() {
        let agent = "agt_1";
        let reply = |service: Value, runtime: Value| json!({"service": service, "runtime": runtime});
        assert_eq!(service_detail(&reply(json!({"enabled": true}), Value::Null), agent), "");
        let failed = json!({"lastError": " provider login expired "});
        assert_eq!(service_detail(&reply(failed.clone(), Value::Null), agent), "provider login expired");
        let own = json!({"agentId": agent, "lastError": "model unavailable"});
        assert_eq!(service_detail(&reply(failed.clone(), own), agent), "model unavailable");
        let other = json!({"agentId": "agt_2", "lastError": "not ours"});
        assert_eq!(service_detail(&reply(json!({}), other), agent), "");
        assert_eq!(service_detail(&reply(json!({"lastError": "x".repeat(500)}), Value::Null), agent).len(), 200);
    }
    #[test]
    fn session_names_what_a_local_agent_needs_here() {
        use crate::hagency::hosting::{Execution, SetupReason};
        let reply = |execution: Execution| {
            let mut value = json!({"protocol": "hagency-management-v1"});
            host_fields(&mut value, LocalAgentHost::of(&execution));
            value
        };
        let hosted = reply(Execution::Daemon { home: "/daemon".into() });
        assert_eq!(hosted["localAgentsHere"], true);
        assert!(hosted.get("localAgentsNeed").is_none());
        assert_eq!(reply(Execution::InProcess)["localAgentsHere"], true);
        let other = reply(Execution::Setup(SetupReason::OtherOwner));
        assert_eq!((other["localAgentsHere"].clone(), other["localAgentsNeed"].clone()), (json!(false), json!("other_account")));
        for reason in [SetupReason::NotEnrolled, SetupReason::StaleRoot] {
            let setup = reply(Execution::Setup(reason));
            assert_eq!((setup["localAgentsHere"].clone(), setup["localAgentsNeed"].clone()), (json!(false), json!("hosting_setup")));
        }
        // A reply that is not an object is left alone.
        let mut odd = json!("text");
        host_fields(&mut odd, LocalAgentHost::OtherAccount);
        assert_eq!(odd, json!("text"));
    }
    #[test]
    fn a_retired_agent_stays_retired_and_has_no_chat() {
        assert_eq!(retirement("retired"), Some("retired"));
        assert_eq!(retirement("retiring"), Some("retiring"));
        for live in ["active", "", "suspended"] {
            assert_eq!(retirement(live), None);
        }
        let direct = json!({"scopeKind": "owner_direct", "projectId": null, "state": "active", "roomId": "!dm:example.org"});
        let agent = |state: &str| Agent { state: state.into(), here: true, device_name: String::new(), bindings: vec![direct.clone()] };
        assert!(direct_room(&agent("active")).is_ok());
        for state in ["retiring", "retired"] {
            assert_eq!(direct_room(&agent(state)).unwrap_err(), "personal_agent_retired");
        }
    }
    #[test]
    fn only_agent_ids_are_accepted() {
        assert!(parse_call(STATUS, json!({"id": "agt_01m5"})).unwrap().is_some());
        assert!(parse_call(STATUS, json!({"id": "!room:server"})).is_err());
        assert!(parse_call(SERVICE, json!({"id": "agt_1", "running": true, "roomId": "!r:s"})).is_err());
        assert!(parse_call("hagency.personal_agents.list", json!({})).unwrap().is_none());
    }
    #[test]
    fn room_roles_calls_validate_ids_and_role_limits() {
        assert!(parse_call(ROOM_ROLES_LIST, json!({"id": "agt_01m5"})).unwrap().is_some());
        assert!(parse_call(ROOM_ROLES_LIST, json!({"id": "!bad:server"})).is_err());
        assert!(parse_call(
            ROOM_ROLES_SAVE,
            json!({"id": "agt_1", "roomId": "!room:example.org", "role": "Be concise."})
        ).unwrap().is_some());
        assert!(parse_call(
            ROOM_ROLES_SAVE,
            json!({"id": "agt_1", "roomId": "!room:example.org", "givenBy": "@lead:example.org", "role": ""})
        ).unwrap().is_some());
        assert!(parse_call(
            ROOM_ROLES_SAVE,
            json!({"id": "agt_1", "roomId": "not-a-room", "role": "x"})
        ).is_err());
        assert!(parse_call(
            ROOM_ROLES_SAVE,
            json!({"id": "agt_1", "roomId": "!room:example.org", "givenBy": "not-a-user", "role": ""})
        ).is_err());
        assert_eq!(
            parse_call(
                ROOM_ROLES_SAVE,
                json!({"id": "agt_1", "roomId": "!room:example.org", "role": "x".repeat(MAX_ROOM_ROLE_BYTES + 1)})
            ).err().as_deref(),
            Some("invalid_room_role")
        );
        assert_eq!(
            parse_call(
                ROOM_ROLES_SAVE,
                json!({"id": "agt_1", "roomId": "!room:example.org", "role": "a\0b"})
            ).err().as_deref(),
            Some("invalid_room_role")
        );
    }
    #[test]
    fn enrich_room_roles_maps_bindings_and_preserves_full_metadata() {
        let bound = json!({
            "id": "bnd_1",
            "scopeKind": "room",
            "roomId": "!proj:example.org",
            "state": "active",
        });
        let direct = json!({
            "id": "bnd_dm",
            "scopeKind": "owner_direct",
            "roomId": "!dm:example.org",
            "state": "active",
        });
        let ag = Agent {
            state: "active".into(),
            here: true,
            device_name: "Mac Studio".into(),
            bindings: vec![direct, bound],
        };
        let raw = json!({
            "agentId": "agt_1",
            "ownerMxid": "@owner:example.org",
            "maxBytes": 2000,
            "roles": [
                {
                    "roomId": "!proj:example.org",
                    "givenBy": "@owner:example.org",
                    "isOwner": true,
                    "appliesTo": "every conversation in this room",
                    "savedUnixSeconds": 1_700_000_000,
                    "role": "Act as project reviewer.",
                },
                {
                    "roomId": "!old:example.org",
                    "givenBy": "@lead:example.org",
                    "isOwner": false,
                    "appliesTo": "this person's conversations in this room",
                    "savedUnixSeconds": 1_700_000_100,
                    "role": "don't commit",
                }
            ]
        });
        let enriched = enrich_room_roles("agt_1", &ag, &raw);
        assert_eq!(enriched["here"], true);
        assert_eq!(enriched["ownerMxid"], "@owner:example.org");
        assert_eq!(enriched["rooms"].as_array().unwrap().len(), 1);
        assert_eq!(enriched["rooms"][0]["id"], "bnd_1");
        assert_eq!(enriched["rooms"][0]["roomId"], "!proj:example.org");
        let roles = enriched["roles"].as_array().unwrap();
        assert_eq!(roles.len(), 2);
        assert_eq!(roles[0]["bindingId"], "bnd_1");
        assert_eq!(roles[0]["role"], "Act as project reviewer.");
        assert_eq!(roles[0]["isOwner"], true);
        assert!(!roles[0]["savedAtLocal"].as_str().unwrap().is_empty());
        assert_eq!(roles[1]["bindingId"], "");
        assert_eq!(roles[1]["givenBy"], "@lead:example.org");
        assert_eq!(roles[1]["role"], "don't commit");
        assert_eq!(roles[1]["isOwner"], false);
    }
}
