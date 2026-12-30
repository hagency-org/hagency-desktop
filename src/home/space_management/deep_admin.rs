//! Deep Space administration: Space avatar upload/removal, Public/Private/Knock
//! access & history visibility presets, multi-level subspace hierarchy tree &
//! `m.space.child` `suggested` flag, and Space member invite/kick/power-level management.

use std::collections::{HashMap, HashSet};

use anyhow::{Result, anyhow, ensure};
use makepad_widgets::*;
use matrix_sdk::{
    Client, Room, RoomMemberships,
    deserialized_responses::SyncOrStrippedState,
    ruma::{
        OwnedMxcUri, OwnedRoomId, OwnedServerName, OwnedSpaceChildOrder, OwnedUserId, RoomId,
        UserId,
        events::{
            SyncStateEvent,
            room::{
                history_visibility::{HistoryVisibility, RoomHistoryVisibilityEventContent},
                join_rules::{JoinRule, RoomJoinRulesEventContent},
            },
            space::{child::SpaceChildEventContent, parent::SpaceParentEventContent},
        },
    },
};

use crate::{
    home::mobile_chat_info::room_admin::{
        self, ROLE_ADMIN_LEVEL, ROLE_DEFAULT_LEVEL, ROLE_MODERATOR_LEVEL, RoomAdminPermissions,
        ViewerPowerLevel,
    },
    matrix_context,
    utils::RoomNameId,
};

/// Simplified access preset for a Matrix Space (`m.room.join_rules` + `m.room.history_visibility`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SpaceAccessPreset {
    #[default]
    InviteOnly,
    Public,
    Knock,
    /// Preserves an existing `restricted` / `knock_restricted` (or custom) join rule
    /// with its `allow` conditions intact so clicking "Apply access" never silently strips them.
    PreservedRestricted,
}

impl SpaceAccessPreset {
    pub fn from_index(index: usize) -> Self {
        match index {
            1 => Self::Public,
            2 => Self::Knock,
            3 => Self::PreservedRestricted,
            _ => Self::InviteOnly,
        }
    }

    pub fn to_index(self) -> usize {
        match self {
            Self::InviteOnly => 0,
            Self::Public => 1,
            Self::Knock => 2,
            Self::PreservedRestricted => 3,
        }
    }

    pub fn from_join_rule(rule: &JoinRule) -> Self {
        match rule {
            JoinRule::Invite => Self::InviteOnly,
            JoinRule::Public => Self::Public,
            JoinRule::Knock => Self::Knock,
            JoinRule::Restricted(_) | JoinRule::KnockRestricted(_) => Self::PreservedRestricted,
            _ => Self::PreservedRestricted,
        }
    }

    pub fn dropdown_labels(include_preserved: bool) -> Vec<String> {
        let mut labels = vec![
            crate::i18n::tr("Invite only (Private Space)").to_owned(),
            crate::i18n::tr("Public Space (Anyone can join)").to_owned(),
            crate::i18n::tr("Ask to join (Knock)").to_owned(),
        ];
        if include_preserved {
            labels.push(crate::i18n::tr("Restricted (keep existing rules)").to_owned());
        }
        labels
    }
}

/// Metadata for an `m.space.child` link under the selected Space.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpaceChildMeta {
    pub suggested: bool,
    pub order: Option<OwnedSpaceChildOrder>,
    pub via: Vec<OwnedServerName>,
}

/// Single member row inside the Space Members & Roles subtab.
#[derive(Clone, Debug)]
pub struct SpaceMemberEntry {
    pub user_id: OwnedUserId,
    pub display_name: String,
    pub avatar_url: Option<OwnedMxcUri>,
    pub power_level: ViewerPowerLevel,
    pub is_invited: bool,
}

impl SpaceMemberEntry {
    pub fn numeric_level(&self) -> i64 {
        match self.power_level {
            ViewerPowerLevel::Infinite => 1000,
            ViewerPowerLevel::Int(v) => v,
        }
    }

    pub fn role_badge_text(&self) -> String {
        let zh = crate::i18n::language() == crate::i18n::Language::Chinese;
        match self.power_level {
            ViewerPowerLevel::Infinite => {
                if zh { "创建者".into() } else { "Creator".into() }
            }
            ViewerPowerLevel::Int(v) if v >= ROLE_ADMIN_LEVEL => {
                if zh { format!("管理员 ({v})") } else { format!("Admin ({v})") }
            }
            ViewerPowerLevel::Int(v) if v >= ROLE_MODERATOR_LEVEL => {
                if zh { format!("版主 ({v})") } else { format!("Mod ({v})") }
            }
            ViewerPowerLevel::Int(v) => {
                if zh { format!("成员 ({v})") } else { format!("Member ({v})") }
            }
        }
    }
}

/// Snapshot of deep Space settings, subspace tree, and member roles for the selected Space.
#[derive(Clone, Debug, Default)]
pub struct DeepSpaceState {
    pub avatar_url: Option<OwnedMxcUri>,
    pub access_preset: SpaceAccessPreset,
    pub canonical_alias: Option<String>,
    pub permissions: RoomAdminPermissions,
    pub child_meta: HashMap<OwnedRoomId, SpaceChildMeta>,
    /// Maps every joined Space ID to its direct child room/subspace IDs so we can
    /// render nested subspace indentation (`depth >= 1`) without cycles.
    pub space_edges: HashMap<OwnedRoomId, Vec<OwnedRoomId>>,
    pub known_space_ids: HashSet<OwnedRoomId>,
    pub members: Vec<SpaceMemberEntry>,
}

/// UI action posted when the user finishes picking a Space avatar image file.
#[derive(Clone, Debug)]
pub struct SpaceAvatarPicked {
    pub owner: OwnedUserId,
    pub space_id: OwnedRoomId,
    pub request: u64,
    pub result: std::result::Result<(String, String, Vec<u8>), String>,
}

/// Reads local `m.space.child` events on `room`, returning active children (`!via.is_empty()`).
pub async fn read_space_child_meta(room: &Room) -> HashMap<OwnedRoomId, SpaceChildMeta> {
    let mut out = HashMap::new();
    let Ok(events) = room.get_state_events_static::<SpaceChildEventContent>().await else {
        return out;
    };
    for raw in events {
        let Some(SyncOrStrippedState::Sync(SyncStateEvent::Original(ev))) = raw.deserialize().ok() else {
            continue;
        };
        if ev.content.via.is_empty() {
            continue;
        }
        out.insert(
            ev.state_key,
            SpaceChildMeta {
                suggested: ev.content.suggested,
                order: ev.content.order,
                via: ev.content.via,
            },
        );
    }
    out
}

/// Computes each room's subspace nesting depth relative to `root_space_id` (`0` = direct child or unlinked,
/// `1` = child of a direct child subspace, `2` = grandchild, capped at `4` with cycle protection).
pub fn compute_subspace_depths(
    root_space_id: &RoomId,
    space_edges: &HashMap<OwnedRoomId, Vec<OwnedRoomId>>,
) -> HashMap<OwnedRoomId, usize> {
    let mut depths = HashMap::new();
    let mut visited_spaces = HashSet::new();
    visited_spaces.insert(root_space_id.to_owned());

    let mut frontier: Vec<(OwnedRoomId, usize)> = Vec::new();
    if let Some(direct) = space_edges.get(root_space_id) {
        for child in direct {
            depths.entry(child.clone()).or_insert(0);
            if space_edges.contains_key(child) && visited_spaces.insert(child.clone()) {
                frontier.push((child.clone(), 1));
            }
        }
    }
    while let Some((subspace_id, depth)) = frontier.pop() {
        if depth > 4 {
            continue;
        }
        if let Some(children) = space_edges.get(&subspace_id) {
            for child in children {
                depths.entry(child.clone()).or_insert(depth);
                if space_edges.contains_key(child) && visited_spaces.insert(child.clone()) {
                    frontier.push((child.clone(), depth + 1));
                }
            }
        }
    }
    depths
}

/// Formats a room or subspace display label with tree indentation, kind tag, and `★` suggested badge.
pub fn format_hierarchy_row_title(
    room: &RoomNameId,
    is_space: bool,
    is_direct_child: bool,
    depth: Option<usize>,
    suggested: bool,
) -> String {
    let zh = crate::i18n::language() == crate::i18n::Language::Chinese;
    let indent = match depth {
        Some(d) if d > 0 => format!("{}↳ ", "  ".repeat(d)),
        _ if is_direct_child => "↳ ".to_owned(),
        _ => String::new(),
    };
    let kind_tag = if is_space {
        if zh { "[子空间] " } else { "[Subspace] " }
    } else {
        ""
    };
    let star = if suggested {
        if zh { " · ★ 推荐" } else { " · ★ Suggested" }
    } else {
        ""
    };
    format!("{indent}{kind_tag}{}{star}", room.display())
}

/// Collects deep Space administration state for `parent` (if joined).
pub async fn load_deep_space_state(
    client: &Client,
    parent: Option<&OwnedRoomId>,
) -> DeepSpaceState {
    let mut state = DeepSpaceState::default();
    for joined in client.joined_rooms() {
        if joined.is_space() {
            let sid = joined.room_id().to_owned();
            state.known_space_ids.insert(sid.clone());
            let children = read_space_child_meta(&joined).await;
            state
                .space_edges
                .insert(sid, children.keys().cloned().collect());
        }
    }

    let Some(parent_id) = parent else {
        return state;
    };
    let Some(room) = client.get_room(parent_id) else {
        return state;
    };
    let Some(viewer) = client.user_id() else {
        return state;
    };

    state.avatar_url = room.avatar_url();
    if let Some(join_rule) = room.join_rule() {
        state.access_preset = SpaceAccessPreset::from_join_rule(&join_rule);
    }
    state.canonical_alias = room.canonical_alias().map(|a| a.to_string());
    if let Ok(levels) = room.power_levels().await {
        state.permissions = RoomAdminPermissions::from_power_levels(&levels, viewer);
        if let Ok(raw_members) = room
            .members(RoomMemberships::JOIN | RoomMemberships::INVITE)
            .await
        {
            let mut entries: Vec<SpaceMemberEntry> = raw_members
                .into_iter()
                .map(|m| {
                    let uid = m.user_id().to_owned();
                    let pl = ViewerPowerLevel::from(levels.for_user(&uid));
                    let name = m
                        .display_name()
                        .filter(|s| !s.trim().is_empty())
                        .map(ToOwned::to_owned)
                        .unwrap_or_else(|| uid.to_string());
                    SpaceMemberEntry {
                        is_invited: *m.membership() == matrix_sdk::ruma::events::room::member::MembershipState::Invite,
                        avatar_url: m.avatar_url().map(ToOwned::to_owned),
                        user_id: uid,
                        display_name: name,
                        power_level: pl,
                    }
                })
                .collect();
            entries.sort_by(|a, b| {
                b.numeric_level()
                    .cmp(&a.numeric_level())
                    .then_with(|| a.display_name.to_lowercase().cmp(&b.display_name.to_lowercase()))
            });
            state.members = entries;
        }
    }
    state.child_meta = read_space_child_meta(&room).await;
    state
}

/// Applies a `SpaceAccessPreset` (`m.room.join_rules` + `m.room.history_visibility`) to `space_id`.
pub async fn apply_space_access_preset(
    client: &Client,
    space_id: &RoomId,
    preset: SpaceAccessPreset,
) -> Result<String> {
    matrix_context::ensure_current(client)?;
    if preset == SpaceAccessPreset::PreservedRestricted {
        return Ok("Existing restricted access rules preserved.".into());
    }
    let room = client
        .get_room(space_id)
        .ok_or_else(|| anyhow!("The selected space is unavailable."))?;
    let join_rule = match preset {
        SpaceAccessPreset::InviteOnly => JoinRule::Invite,
        SpaceAccessPreset::Public => JoinRule::Public,
        SpaceAccessPreset::Knock => JoinRule::Knock,
        SpaceAccessPreset::PreservedRestricted => unreachable!(),
    };
    room.send_state_event(RoomJoinRulesEventContent::new(join_rule))
        .await?;
    let history = match preset {
        SpaceAccessPreset::Public => HistoryVisibility::WorldReadable,
        SpaceAccessPreset::InviteOnly
        | SpaceAccessPreset::Knock
        | SpaceAccessPreset::PreservedRestricted => HistoryVisibility::Shared,
    };
    let _ = room
        .send_state_event(RoomHistoryVisibilityEventContent::new(history))
        .await;
    Ok("Space access rules updated.".into())
}

fn build_space_child_suggested_content(
    via: Vec<OwnedServerName>,
    suggested: bool,
    existing_order: Option<OwnedSpaceChildOrder>,
) -> SpaceChildEventContent {
    let mut content = SpaceChildEventContent::new(via);
    content.suggested = suggested;
    content.order = existing_order;
    content
}

/// Toggles `m.space.child` `suggested` on an existing child room or subspace,
/// preserving its `via` routing servers and `order` sort key.
pub async fn set_space_child_suggested(
    client: &Client,
    parent_id: &RoomId,
    child_id: &RoomId,
    suggested: bool,
    existing_via: Vec<OwnedServerName>,
    existing_order: Option<OwnedSpaceChildOrder>,
) -> Result<String> {
    matrix_context::ensure_current(client)?;
    let parent = client
        .get_room(parent_id)
        .ok_or_else(|| anyhow!("The selected space is unavailable."))?;
    let mut via = existing_via;
    if via.is_empty() {
        via.push(
            parent_id
                .server_name()
                .map(ToOwned::to_owned)
                .or_else(|| child_id.server_name().map(ToOwned::to_owned))
                .or_else(|| client.user_id().map(|u| u.server_name().to_owned()))
                .ok_or_else(|| anyhow!("Missing routing server name for space link."))?,
        );
    }
    let content = build_space_child_suggested_content(via, suggested, existing_order);
    parent
        .send_state_event_for_key(child_id, content)
        .await?;
    Ok(if suggested {
        "Marked as suggested in space.".into()
    } else {
        "Removed suggested badge.".into()
    })
}

/// Creates a new child Subspace (`RoomType::Space`) and links it under `parent_id`.
pub async fn create_and_link_subspace(
    client: &Client,
    parent_id: &RoomId,
    subspace_name: String,
    public: bool,
) -> Result<String> {
    matrix_context::ensure_current(client)?;
    let parent = client
        .get_room(parent_id)
        .ok_or_else(|| anyhow!("The selected space is unavailable."))?;
    let cfg = super::CreateRoomConfig {
        name: subspace_name.trim().to_owned(),
        topic: String::new(),
        public,
        encrypted: false,
        space: true,
        parent: Some(parent_id.to_owned()),
    };
    let req = cfg.request()?;
    let created = client.create_room(req).await?;
    let child_id = created.room_id().to_owned();
    let via_server = client
        .user_id()
        .map(|u| u.server_name().to_owned())
        .or_else(|| parent_id.server_name().map(ToOwned::to_owned))
        .ok_or_else(|| anyhow!("Missing routing server for subspace."))?;

    let child_event = SpaceChildEventContent::new(vec![via_server.clone()]);
    parent
        .send_state_event_for_key(&child_id, child_event)
        .await?;

    let mut parent_event = SpaceParentEventContent::new(vec![via_server]);
    parent_event.canonical = true;
    let _ = created
        .send_state_event_for_key(parent_id, parent_event)
        .await;

    Ok("Subspace created and linked.".into())
}

/// Invites a user (`@user:server`) into the selected Space.
pub async fn invite_member_to_space(
    client: &Client,
    space_id: &RoomId,
    raw_user_id: String,
) -> Result<String> {
    matrix_context::ensure_current(client)?;
    let trimmed = raw_user_id.trim();
    ensure!(!trimmed.is_empty(), "Enter a Matrix user ID (e.g. @alice:example.org).");
    let uid = <&UserId>::try_from(trimmed)
        .map_err(|_| anyhow!("Enter a valid Matrix user ID starting with @ (e.g. @alice:example.org)."))?
        .to_owned();
    let room = client
        .get_room(space_id)
        .ok_or_else(|| anyhow!("The selected space is unavailable."))?;
    room.invite_user_by_id(&uid).await?;
    Ok("Invitation sent.".into())
}

/// Updates a Space member's power level (`Admin 100 / Mod 50 / Member 0`).
pub async fn set_space_member_power(
    client: &Client,
    space_id: &RoomId,
    target: OwnedUserId,
    new_level: i64,
) -> Result<String> {
    matrix_context::ensure_current(client)?;
    let viewer = client
        .user_id()
        .ok_or_else(|| anyhow!("Sign in first."))?
        .to_owned();
    let room = client
        .get_room(space_id)
        .ok_or_else(|| anyhow!("The selected space is unavailable."))?;
    room_admin::update_member_power_level(&room, &viewer, &target, new_level)
        .await
        .map_err(|e| anyhow!(e))?;
    Ok("Member role updated.".into())
}

/// Kicks a member from the selected Space.
pub async fn kick_member_from_space(
    client: &Client,
    space_id: &RoomId,
    target: OwnedUserId,
) -> Result<String> {
    matrix_context::ensure_current(client)?;
    let room = client
        .get_room(space_id)
        .ok_or_else(|| anyhow!("The selected space is unavailable."))?;
    room.kick_user(&target, None).await?;
    Ok("Member removed from space.".into())
}

/// Opens the system image picker for uploading a new Space avatar.
pub fn pick_space_avatar_file(owner: OwnedUserId, space_id: OwnedRoomId, request: u64) -> Result<(), String> {
    robius_file_picker::FileDialog::new()
        .add_filter("Images", crate::utils::AVATAR_IMAGE_EXTENSIONS)
        .set_media_representation(robius_file_picker::MediaRepresentation::Compatible)
        .pick_image(move |picked| {
            let result = match picked {
                Ok(Some(file)) => {
                    let name = file.file_name().unwrap_or("space-avatar.png").to_owned();
                    let mime = file
                        .mime_type()
                        .map(ToOwned::to_owned)
                        .unwrap_or_else(|| {
                            mime_guess::from_path(&name)
                                .first_or_octet_stream()
                                .essence_str()
                                .to_owned()
                        });
                    file.read_bytes()
                        .map(|bytes| (name, mime, bytes))
                        .map_err(|e| e.to_string())
                }
                Ok(None) => return,
                Err(e) => Err(e.to_string()),
            };
            Cx::post_action(SpaceAvatarPicked {
                owner,
                space_id,
                request,
                result,
            });
        })
        .map_err(|e| e.to_string())
}

pub async fn upload_space_avatar_bytes(
    client: &Client,
    space_id: &RoomId,
    file_name: String,
    mime_str: String,
    bytes: Vec<u8>,
) -> Result<String> {
    matrix_context::ensure_current(client)?;
    let mime = room_admin::validate_room_avatar_bytes(&file_name, &mime_str, &bytes)
        .map_err(|e| anyhow!(e))?;
    let room = client
        .get_room(space_id)
        .ok_or_else(|| anyhow!("The selected space is unavailable."))?;
    room_admin::upload_and_set_room_avatar(&room, &mime, bytes)
        .await
        .map_err(|e| anyhow!(e))?;
    Ok("Space avatar updated.".into())
}

pub async fn clear_space_avatar(client: &Client, space_id: &RoomId) -> Result<String> {
    matrix_context::ensure_current(client)?;
    let room = client
        .get_room(space_id)
        .ok_or_else(|| anyhow!("The selected space is unavailable."))?;
    room_admin::remove_room_avatar(&room)
        .await
        .map_err(|e| anyhow!(e))?;
    Ok("Space avatar removed.".into())
}

pub const fn preset_role_levels() -> [i64; 3] {
    [ROLE_ADMIN_LEVEL, ROLE_MODERATOR_LEVEL, ROLE_DEFAULT_LEVEL]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subspace_tree_depths_handle_nesting_and_break_cycles_cleanly() {
        let root: OwnedRoomId = "!root:example.org".try_into().unwrap();
        let sub_a: OwnedRoomId = "!sub_a:example.org".try_into().unwrap();
        let sub_b: OwnedRoomId = "!sub_b:example.org".try_into().unwrap();
        let room_leaf: OwnedRoomId = "!leaf:example.org".try_into().unwrap();

        let mut edges = HashMap::new();
        edges.insert(root.clone(), vec![sub_a.clone()]);
        // Cycle back to root + nested sub_b
        edges.insert(sub_a.clone(), vec![root.clone(), sub_b.clone()]);
        edges.insert(sub_b.clone(), vec![room_leaf.clone()]);

        let depths = compute_subspace_depths(&root, &edges);
        assert_eq!(depths.get(&sub_a), Some(&0));
        assert_eq!(depths.get(&sub_b), Some(&1));
        assert_eq!(depths.get(&room_leaf), Some(&2));
    }

    #[test]
    fn access_preset_roundtrips_indices_and_join_rules() {
        use matrix_sdk::ruma::events::room::join_rules::Restricted;

        for (idx, preset) in [
            (0, SpaceAccessPreset::InviteOnly),
            (1, SpaceAccessPreset::Public),
            (2, SpaceAccessPreset::Knock),
            (3, SpaceAccessPreset::PreservedRestricted),
        ] {
            assert_eq!(SpaceAccessPreset::from_index(idx), preset);
            assert_eq!(preset.to_index(), idx);
        }
        assert_eq!(SpaceAccessPreset::from_join_rule(&JoinRule::Public), SpaceAccessPreset::Public);
        assert_eq!(SpaceAccessPreset::from_join_rule(&JoinRule::Knock), SpaceAccessPreset::Knock);
        assert_eq!(SpaceAccessPreset::from_join_rule(&JoinRule::Invite), SpaceAccessPreset::InviteOnly);
        assert_eq!(
            SpaceAccessPreset::from_join_rule(&JoinRule::Restricted(Restricted::new(vec![]))),
            SpaceAccessPreset::PreservedRestricted
        );
        assert_eq!(
            SpaceAccessPreset::from_join_rule(&JoinRule::KnockRestricted(Restricted::new(vec![]))),
            SpaceAccessPreset::PreservedRestricted
        );
        assert_eq!(SpaceAccessPreset::dropdown_labels(false).len(), 3);
        assert_eq!(SpaceAccessPreset::dropdown_labels(true).len(), 4);
    }

    #[test]
    fn suggested_child_content_preserves_order_and_via() {
        let server: OwnedServerName = "example.org".try_into().unwrap();
        let order = matrix_sdk::ruma::SpaceChildOrder::parse("001").unwrap();
        let content =
            build_space_child_suggested_content(vec![server.clone()], true, Some(order.clone()));
        assert!(content.suggested);
        assert_eq!(content.via, vec![server]);
        assert_eq!(content.order, Some(order));
    }

    #[test]
    fn hierarchy_row_title_marks_subspaces_and_suggested_rooms() {
        let sub = RoomNameId::new(
            matrix_sdk::RoomDisplayName::Named("Platform".into()),
            "!sub:example.org".try_into().unwrap(),
        );
        let title = format_hierarchy_row_title(&sub, true, true, Some(0), true);
        assert!(title.contains("Platform") && title.contains('★'), "got {title}");
    }
}
