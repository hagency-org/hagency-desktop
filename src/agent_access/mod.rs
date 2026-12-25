//! Account-scoped agent identities and Matrix AppService administration.
pub mod model;
pub mod commands;
pub mod routing;
#[cfg(feature = "agent_chat")]
pub(crate) mod room_roster;
pub mod ui;
pub use ui::{AgentAccessAction, AgentAccessPanelWidgetRefExt, script_mod};

use std::{
    cell::RefCell,
    sync::{
        Arc, LazyLock, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use matrix_sdk::{
    Client, Room,
    ruma::{OwnedUserId, UserId},
};
use model::{AgentAccessSettings, AgentFramework};

static SETTINGS: LazyLock<RwLock<(Option<OwnedUserId>, Arc<AgentAccessSettings>)>> =
    LazyLock::new(|| RwLock::new((None, Arc::new(AgentAccessSettings::default()))));
static HAS_REGISTERED_AGENTS: AtomicBool = AtomicBool::new(false);
static HAS_ANY_IDENTIFIED: AtomicBool = AtomicBool::new(false);
static SETTINGS_VERSION: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// Cached `(epoch, client_revision, OwnedUserId)` to avoid locking `CLIENT`
    /// on every message row during timeline rendering.
    static VIEWER_CACHE: RefCell<Option<(u64, u64, OwnedUserId)>> = const { RefCell::new(None) };
    /// Per-thread snapshot of `SETTINGS` keyed by `SETTINGS_VERSION`.
    static SETTINGS_SNAPSHOT: RefCell<(u64, Option<OwnedUserId>, Arc<AgentAccessSettings>)> =
        RefCell::new((u64::MAX, None, Arc::new(AgentAccessSettings::default())));
}

fn cached_viewer(epoch: u64) -> Option<OwnedUserId> {
    if crate::sliding_sync::account_changing() {
        return None;
    }
    let revision = crate::sliding_sync::client_revision();
    if let Some(id) = VIEWER_CACHE.with_borrow(|slot| {
        slot.as_ref()
            .filter(|(e, r, _)| *e == epoch && *r == revision)
            .map(|(_, _, id)| id.clone())
    }) {
        if epoch == crate::account_session::epoch() && !crate::sliding_sync::account_changing() {
            return Some(id);
        }
        return None;
    }
    let id = crate::sliding_sync::current_user_id()?;
    let revision_after = crate::sliding_sync::client_revision();
    if epoch == crate::account_session::epoch()
        && revision == revision_after
        && !crate::sliding_sync::account_changing()
    {
        VIEWER_CACHE.with_borrow_mut(|slot| {
            *slot = Some((epoch, revision, id.clone()));
        });
    }
    Some(id)
}

fn with_settings_snapshot<R>(f: impl FnOnce(Option<&UserId>, &AgentAccessSettings) -> R) -> R {
    let version = SETTINGS_VERSION.load(Ordering::Acquire);
    SETTINGS_SNAPSHOT.with_borrow_mut(|(cached_ver, owner, settings)| {
        if *cached_ver != version {
            let state = SETTINGS.read().unwrap();
            *owner = state.0.clone();
            *settings = Arc::clone(&state.1);
            *cached_ver = version;
        }
        f(owner.as_deref(), settings)
    })
}

pub fn publish(owner: Option<OwnedUserId>, settings: &AgentAccessSettings) {
    {
        let state = SETTINGS.read().unwrap();
        if state.0 == owner && state.1.as_ref() == settings {
            return;
        }
    }
    let mut state = SETTINGS.write().unwrap();
    if state.0 != owner || state.1.as_ref() != settings {
        let has_registered = owner.is_some() && !settings.agent_registry.is_empty();
        let has_identified = has_registered
            || (owner.is_some()
                && (settings.bot_settings.enabled || !settings.bot_settings.room_bindings.is_empty()));
        *state = (owner, Arc::new(settings.clone()));
        HAS_REGISTERED_AGENTS.store(has_registered, Ordering::Release);
        HAS_ANY_IDENTIFIED.store(has_identified, Ordering::Release);
        SETTINGS_VERSION.fetch_add(1, Ordering::Release);
    }
}

pub fn current() -> AgentAccessSettings {
    settings_for(crate::sliding_sync::current_user_id().as_deref())
}

fn settings_for(viewer: Option<&UserId>) -> AgentAccessSettings {
    let state = SETTINGS.read().unwrap();
    if state.0.is_some() && state.0.as_deref() == viewer {
        (*state.1).clone()
    } else {
        AgentAccessSettings::default()
    }
}

/// Account-scoped explicit identity registration. A registration affects
/// presentation only; it does not confer execution or room permissions.
pub fn is_registered_agent(user: &UserId) -> bool {
    if !HAS_REGISTERED_AGENTS.load(Ordering::Acquire) {
        return false;
    }
    let epoch = crate::account_session::epoch();
    let Some(current) = cached_viewer(epoch) else {
        return false;
    };
    with_settings_snapshot(|owner, settings| {
        owner == Some(current.as_ref())
            && epoch == crate::account_session::epoch()
            && !crate::sliding_sync::account_changing()
            && settings.agent_registry.contains(user)
    })
}

pub fn framework_label(user: &UserId) -> Option<&'static str> {
    if !HAS_ANY_IDENTIFIED.load(Ordering::Acquire) {
        return None;
    }
    let epoch = crate::account_session::epoch();
    let viewer = cached_viewer(epoch)?;
    with_settings_snapshot(|owner, settings| {
        if owner != Some(viewer.as_ref()) {
            return None;
        }
        settings
            .agent_registry
            .get(user)
            .map(|entry| entry.framework.label())
            .or_else(|| {
                settings
                    .bot_settings
                    .is_identified_bot(user, Some(viewer.as_ref()))
                    .then_some("AppService")
            })
    })
}

/// Resolve a whole roster against one account snapshot.
pub(crate) fn framework_labels() -> impl Fn(&UserId) -> Option<&'static str> {
    let viewer = crate::sliding_sync::current_user_id();
    let settings = settings_for(viewer.as_deref());
    move |user| settings
        .agent_registry
        .get(user)
        .map(|entry| entry.framework.label())
        .or_else(|| {
            settings
                .bot_settings
                .is_identified_bot(user, viewer.as_deref())
                .then_some("AppService")
        })
}

impl AgentFramework {
    pub const ALL: [Self; 5] = [
        Self::Unknown,
        Self::Octos,
        Self::OctosDirect,
        Self::Hermes,
        Self::OpenClaw,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Unknown => "Agent",
            Self::Octos => "Octos AppService",
            Self::OctosDirect => "Octos Direct",
            Self::Hermes => "Hermes",
            Self::OpenClaw => "OpenClaw",
        }
    }
}

pub(crate) const AGENT_CHAT_GUIDANCE: &str =
    "Open your own Agent’s chat from My Agents. To work with someone else’s Agent, mention it in a project room where it is connected.";

/// The DM room to open with `user`. The SDK's lookup goes by `m.direct` only,
/// so it can return a room the other person declined or left; messages sent
/// there reach no one. Prefer a room where they are joined, then one they are
/// still invited to, and skip rooms they left or were banned from. A room whose
/// membership cannot be read stays a candidate rather than being lost.
pub async fn find_dm(client: &Client, user: &UserId) -> Option<Room> {
    use matrix_sdk::ruma::events::room::member::MembershipState;
    let mut invited = None;
    let mut unknown = None;
    for room in client.get_dm_rooms(user) {
        match room.get_member(user).await {
            Ok(Some(member)) => match member.membership() {
                MembershipState::Join => return Some(room),
                MembershipState::Invite => { invited.get_or_insert(room); }
                _ => {}
            },
            Ok(None) => {}
            Err(_) => { unknown.get_or_insert(room); }
        }
    }
    // A plain Matrix invitation never activates a Hagency Agent. Preserve
    // joined conversations, but do not send a collaborator into a pending DM.
    if crate::hagency::backend::is_agent_invitation(user) {
        return None;
    }
    invited.or(unknown)
}

/// Keep the SDK's encrypted default for people. Explicitly registered bots can
/// use a new unencrypted DM; existing rooms and their encryption never change.
pub async fn create_dm(client: &Client, user: &UserId) -> matrix_sdk::Result<Room> {
    let settings = current();
    if settings.should_create_encrypted_dm(user, client.user_id()) {
        return client.create_dm(user).await;
    }
    create_bot_dm(client, user).await
}

async fn create_bot_dm(client: &Client, user: &UserId) -> matrix_sdk::Result<Room> {
    use matrix_sdk::ruma::api::client::room::create_room::v3::{Request, RoomPreset};
    let mut request = Request::new();
    request.invite = vec![user.to_owned()];
    request.is_direct = true;
    request.preset = Some(RoomPreset::TrustedPrivateChat);
    // create_room maintains m.direct when is_direct is set (SDK contract).
    client.create_room(request).await
}

fn create_command(username: &str, name: &str, prompt: &str) -> Result<String, String> {
    let username = username.trim();
    let name = name.trim();
    if username.is_empty()
        || !username
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err("Use letters, numbers, underscores or hyphens for the bot username.".into());
    }
    if name.is_empty() || name.contains(['\n', '\r']) || name.contains("--") {
        return Err("Enter a display name without command options or newlines.".into());
    }
    let mut command = format!("/createbot {username} {name}");
    if !prompt.trim().is_empty() {
        command.push_str(&format!(
            " --prompt \"{}\"",
            prompt
                .trim()
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace(['\n', '\r'], " ")
        ));
    }
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn command_arguments_cannot_inject_options() {
        assert!(create_command("name --admin", "Name", "").is_err());
        assert!(create_command("name", "Name --admin", "").is_err());
        assert_eq!(
            create_command("helper", "My Helper", "say \"hi\"").unwrap(),
            "/createbot helper My Helper --prompt \"say \\\"hi\\\"\""
        );
    }
    #[test]
    fn only_explicit_bot_identities_change_new_dm_encryption() {
        let owner = matrix_sdk::ruma::user_id!("@me:example.org");
        let bot = matrix_sdk::ruma::user_id!("@bot:example.org");
        let mut settings = AgentAccessSettings::default();
        assert!(settings.should_create_encrypted_dm(bot, Some(owner)));
        settings
            .agent_registry
            .register(bot.to_owned(), Default::default());
        settings.bot_settings.set_room_bound(
            matrix_sdk::ruma::room_id!("!r:example.org").to_owned(),
            Some(bot.to_owned()),
            true,
        );
        assert!(!settings.should_create_encrypted_dm(bot, Some(owner)));
        settings.unregister_agent_and_clear_bot_identity(bot, Some(owner));
        assert!(settings.should_create_encrypted_dm(bot, Some(owner)));
        let restored: AgentAccessSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(restored, AgentAccessSettings::default());
    }
}
