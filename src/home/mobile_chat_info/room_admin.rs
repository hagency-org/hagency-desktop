//! Matrix room administration domain model, permission checks, state-event builders,
//! member power-level safety rules, and knock request queue helpers.

use matrix_sdk::{
    Room,
    room::RoomMember,
    ruma::{
        Int, OwnedMxcUri, OwnedUserId, UInt, UserId,
        events::{
            StateEventType,
            room::{
                avatar::{ImageInfo, RoomAvatarEventContent},
                history_visibility::{HistoryVisibility, RoomHistoryVisibilityEventContent},
                join_rules::{JoinRule, RoomJoinRulesEventContent},
                power_levels::{RoomPowerLevels, UserPowerLevel},
                topic::RoomTopicEventContent,
            },
        },
    },
};
use mime::Mime;
use std::collections::HashSet;

use crate::profile::user_profile::UserProfile;

/// Standard Matrix role power level presets.
pub const ROLE_ADMIN_LEVEL: i64 = 100;
pub const ROLE_MODERATOR_LEVEL: i64 = 50;
pub const ROLE_DEFAULT_LEVEL: i64 = 0;

/// Maximum avatar file size accepted before uploading (15 MB).
pub const MAX_ROOM_AVATAR_BYTES: usize = 15 * 1024 * 1024;

#[inline]
pub(crate) fn bilingual(en: &'static str, zh: &'static str) -> &'static str {
    if crate::i18n::language() == crate::i18n::Language::Chinese {
        zh
    } else {
        en
    }
}

/// Viewer's effective power level in a room, distinguishing v12 privileged creators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewerPowerLevel {
    Infinite,
    Int(i64),
}

impl From<UserPowerLevel> for ViewerPowerLevel {
    fn from(value: UserPowerLevel) -> Self {
        match value {
            UserPowerLevel::Infinite => Self::Infinite,
            UserPowerLevel::Int(n) => Self::Int(i64::from(n)),
            _ => Self::Int(0),
        }
    }
}

impl ViewerPowerLevel {
    pub fn allows_assigning(self, target_level: i64) -> bool {
        match self {
            Self::Infinite => true,
            Self::Int(own) => target_level <= own,
        }
    }

    pub fn strictly_exceeds(self, other: Self) -> bool {
        match (self, other) {
            (Self::Infinite, Self::Infinite) => false,
            (Self::Infinite, Self::Int(_)) => true,
            (Self::Int(_), Self::Infinite) => false,
            (Self::Int(a), Self::Int(b)) => a > b,
        }
    }
}

/// Capabilities derived from `RoomPowerLevels` for the current viewer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomAdminPermissions {
    pub can_edit_topic: bool,
    pub can_edit_avatar: bool,
    pub can_edit_join_rules: bool,
    pub can_edit_history_visibility: bool,
    pub can_edit_power_levels: bool,
    pub can_invite: bool,
    pub can_kick: bool,
    pub viewer_power_level: ViewerPowerLevel,
    pub users_default: i64,
}

impl Default for RoomAdminPermissions {
    fn default() -> Self {
        Self {
            can_edit_topic: false,
            can_edit_avatar: false,
            can_edit_join_rules: false,
            can_edit_history_visibility: false,
            can_edit_power_levels: false,
            can_invite: false,
            can_kick: false,
            viewer_power_level: ViewerPowerLevel::Int(0),
            users_default: 0,
        }
    }
}

impl RoomAdminPermissions {
    pub fn from_power_levels(levels: &RoomPowerLevels, viewer: &UserId) -> Self {
        Self {
            can_edit_topic: levels.user_can_send_state(viewer, StateEventType::RoomTopic),
            can_edit_avatar: levels.user_can_send_state(viewer, StateEventType::RoomAvatar),
            can_edit_join_rules: levels.user_can_send_state(viewer, StateEventType::RoomJoinRules),
            can_edit_history_visibility: levels
                .user_can_send_state(viewer, StateEventType::RoomHistoryVisibility),
            can_edit_power_levels: levels
                .user_can_send_state(viewer, StateEventType::RoomPowerLevels),
            can_invite: levels.user_can_invite(viewer),
            can_kick: levels.user_can_kick(viewer),
            viewer_power_level: ViewerPowerLevel::from(levels.for_user(viewer)),
            users_default: i64::from(levels.users_default),
        }
    }

    pub fn can_edit_access_or_history(self) -> bool {
        self.can_edit_join_rules || self.can_edit_history_visibility
    }
}

/// Editable Matrix room join rule choices (`m.room.join_rules`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RoomJoinRuleOption {
    Invite,
    Knock,
    Public,
    Other(String),
}

impl RoomJoinRuleOption {
    pub fn from_join_rule(rule: Option<&JoinRule>) -> Self {
        match rule {
            Some(JoinRule::Invite) | None => Self::Invite,
            Some(JoinRule::Knock) => Self::Knock,
            Some(JoinRule::Public) => Self::Public,
            Some(other) => Self::Other(other.as_str().to_owned()),
        }
    }

    pub fn from_dropdown_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::Invite),
            1 => Some(Self::Knock),
            2 => Some(Self::Public),
            _ => None,
        }
    }

    pub fn dropdown_index(&self) -> usize {
        match self {
            Self::Invite => 0,
            Self::Knock => 1,
            Self::Public => 2,
            Self::Other(_) => 3,
        }
    }

    pub fn dropdown_labels() -> Vec<String> {
        vec![
            bilingual("Invite only", "仅邀请加入").to_owned(),
            bilingual("Knock (request to join)", "允许敲门申请").to_owned(),
            bilingual("Public", "公开加入").to_owned(),
        ]
    }

    /// Returns dropdown labels for the current room join rule, appending a 4th preserved
    /// entry for non-editable Matrix join rules such as `restricted` or `knock_restricted`
    /// so opening Access & History never maps them to "Invite only".
    pub fn dropdown_labels_for(&self) -> Vec<String> {
        let mut labels = Self::dropdown_labels();
        if let Self::Other(raw) = self {
            labels.push(format!("{} ({raw})", bilingual("Current", "当前规则")));
        }
        labels
    }

    pub fn short_label(&self) -> String {
        match self {
            Self::Invite => bilingual("Invite only", "仅邀请").to_owned(),
            Self::Knock => bilingual("Knock", "允许敲门").to_owned(),
            Self::Public => bilingual("Public", "公开").to_owned(),
            Self::Other(raw) => raw.clone(),
        }
    }

    pub fn to_state_event_content(&self) -> Option<RoomJoinRulesEventContent> {
        match self {
            Self::Invite => Some(RoomJoinRulesEventContent::new(JoinRule::Invite)),
            Self::Knock => Some(RoomJoinRulesEventContent::new(JoinRule::Knock)),
            Self::Public => Some(RoomJoinRulesEventContent::new(JoinRule::Public)),
            Self::Other(_) => None,
        }
    }
}

/// Editable Matrix room history visibility choices (`m.room.history_visibility`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomHistoryVisibilityOption {
    Shared,
    Invited,
    Joined,
    WorldReadable,
}

impl RoomHistoryVisibilityOption {
    pub fn from_history_visibility(value: HistoryVisibility) -> Self {
        match value {
            HistoryVisibility::Invited => Self::Invited,
            HistoryVisibility::Joined => Self::Joined,
            HistoryVisibility::WorldReadable => Self::WorldReadable,
            _ => Self::Shared,
        }
    }

    pub fn from_dropdown_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::Shared),
            1 => Some(Self::Invited),
            2 => Some(Self::Joined),
            3 => Some(Self::WorldReadable),
            _ => None,
        }
    }

    pub fn dropdown_index(self) -> usize {
        match self {
            Self::Shared => 0,
            Self::Invited => 1,
            Self::Joined => 2,
            Self::WorldReadable => 3,
        }
    }

    pub fn dropdown_labels() -> Vec<String> {
        vec![
            bilingual("Shared (all members)", "入群后共享").to_owned(),
            bilingual("Since invited", "邀请起可见").to_owned(),
            bilingual("Since joined", "加入起可见").to_owned(),
            bilingual("World readable (public)", "公开可读").to_owned(),
        ]
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Shared => bilingual("Shared", "共享历史"),
            Self::Invited => bilingual("Since invited", "邀请起可见"),
            Self::Joined => bilingual("Since joined", "加入起可见"),
            Self::WorldReadable => bilingual("World readable", "公开可读"),
        }
    }

    pub fn to_state_event_content(self) -> RoomHistoryVisibilityEventContent {
        let vis = match self {
            Self::Shared => HistoryVisibility::Shared,
            Self::Invited => HistoryVisibility::Invited,
            Self::Joined => HistoryVisibility::Joined,
            Self::WorldReadable => HistoryVisibility::WorldReadable,
        };
        RoomHistoryVisibilityEventContent::new(vis)
    }
}

/// Role preset categorization for a member's power level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RolePreset {
    Creator,
    Admin,
    Moderator,
    Default,
    Custom(i64),
}

impl RolePreset {
    pub fn from_power_level(level: ViewerPowerLevel, users_default: i64) -> Self {
        match level {
            ViewerPowerLevel::Infinite => Self::Creator,
            ViewerPowerLevel::Int(pl) if pl >= ROLE_ADMIN_LEVEL => Self::Admin,
            ViewerPowerLevel::Int(pl) if pl >= ROLE_MODERATOR_LEVEL => Self::Moderator,
            ViewerPowerLevel::Int(pl) if pl == users_default => Self::Default,
            ViewerPowerLevel::Int(pl) => Self::Custom(pl),
        }
    }

    pub fn badge_label(self) -> String {
        match self {
            Self::Creator => bilingual("Creator", "创建者").to_owned(),
            Self::Admin => format!("{} (100)", bilingual("Admin", "管理员")),
            Self::Moderator => format!("{} (50)", bilingual("Moderator", "版主")),
            Self::Default => format!("{} (0)", bilingual("Member", "成员")),
            Self::Custom(pl) => format!("PL {pl}"),
        }
    }
}

/// One member's power-level entry shown in the Roles & Permissions sub-panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberRoleEntry {
    pub user_id: OwnedUserId,
    pub display_name: String,
    pub power_level: ViewerPowerLevel,
    pub can_edit: bool,
}

impl MemberRoleEntry {
    pub fn role_badge(&self, users_default: i64) -> String {
        match self.power_level {
            ViewerPowerLevel::Infinite => RolePreset::Creator.badge_label(),
            ViewerPowerLevel::Int(pl) => {
                if pl == ROLE_ADMIN_LEVEL {
                    RolePreset::Admin.badge_label()
                } else if pl == ROLE_MODERATOR_LEVEL {
                    RolePreset::Moderator.badge_label()
                } else if pl == users_default {
                    format!("{} ({pl})", bilingual("Member", "成员"))
                } else {
                    format!("PL {pl}")
                }
            }
        }
    }
}

/// Errors returned when validating a requested power-level change against Matrix rules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RoleChangeError {
    NoPermission,
    CannotModifyCreator,
    TargetNotLowerThanViewer,
    NewLevelExceedsViewer,
    OutOfRange,
}

impl RoleChangeError {
    pub fn message(&self) -> &'static str {
        match self {
            Self::NoPermission => bilingual(
                "You do not have permission to change member power levels.",
                "你没有权限修改成员角色等级。",
            ),
            Self::CannotModifyCreator => bilingual(
                "The room creator's power level cannot be modified.",
                "无法修改房间创建者的权限等级。",
            ),
            Self::TargetNotLowerThanViewer => bilingual(
                "You can only modify members with a lower power level than yours.",
                "你只能修改权限等级低于自己的成员。",
            ),
            Self::NewLevelExceedsViewer => bilingual(
                "You cannot assign a power level higher than your own.",
                "不能授予高于自身的权限等级。",
            ),
            Self::OutOfRange => bilingual(
                "Enter a valid power level integer.",
                "请输入有效的权限等级整数。",
            ),
        }
    }
}

/// Checks whether `viewer` may modify `target`'s power level in the room.
pub fn can_modify_member_power_level(
    levels: &RoomPowerLevels,
    viewer: &UserId,
    target: &UserId,
) -> bool {
    if !levels.user_can_send_state(viewer, StateEventType::RoomPowerLevels) {
        return false;
    }
    let target_pl = ViewerPowerLevel::from(levels.for_user(target));
    if target_pl == ViewerPowerLevel::Infinite {
        return false;
    }
    if viewer == target {
        return true;
    }
    let viewer_pl = ViewerPowerLevel::from(levels.for_user(viewer));
    viewer_pl.strictly_exceeds(target_pl) && levels.user_can_change_user_power_level(viewer, target)
}

/// Validates a power-level update according to Matrix authorization rules:
/// - Viewer must be allowed to send `m.room.power_levels`.
/// - Privileged creators cannot be modified.
/// - Other users can only be modified if strictly below viewer's own level.
/// - Assigned level must be `<= viewer`'s own level (and a valid canonical JSON `Int`).
pub fn validate_power_level_change(
    levels: &RoomPowerLevels,
    viewer: &UserId,
    target: &UserId,
    new_level: i64,
) -> Result<Int, RoleChangeError> {
    if !levels.user_can_send_state(viewer, StateEventType::RoomPowerLevels) {
        return Err(RoleChangeError::NoPermission);
    }
    let target_pl = ViewerPowerLevel::from(levels.for_user(target));
    if target_pl == ViewerPowerLevel::Infinite {
        return Err(RoleChangeError::CannotModifyCreator);
    }
    let viewer_pl = ViewerPowerLevel::from(levels.for_user(viewer));
    if target != viewer
        && (!viewer_pl.strictly_exceeds(target_pl)
            || !levels.user_can_change_user_power_level(viewer, target))
    {
        return Err(RoleChangeError::TargetNotLowerThanViewer);
    }
    if !viewer_pl.allows_assigning(new_level) {
        return Err(RoleChangeError::NewLevelExceedsViewer);
    }
    Int::try_from(new_level).map_err(|_| RoleChangeError::OutOfRange)
}

/// A pending Matrix knock request (`MembershipState::Knock`) awaiting approval or rejection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnockRequest {
    pub user_id: OwnedUserId,
    pub display_name: String,
    pub reason: Option<String>,
    pub avatar_url: Option<OwnedMxcUri>,
    pub can_approve: bool,
    pub can_reject: bool,
}

/// Returns `true` when at least one member other than `viewer` holds administrator-level
/// power (`Infinite` or `>= ROLE_ADMIN_LEVEL`), used to warn sole admins before self-demotion.
pub fn has_other_admin(member_roles: &[MemberRoleEntry], viewer: &UserId) -> bool {
    member_roles.iter().any(|entry| {
        entry.user_id != viewer
            && match entry.power_level {
                ViewerPowerLevel::Infinite => true,
                ViewerPowerLevel::Int(pl) => pl >= ROLE_ADMIN_LEVEL,
            }
    })
}

fn sort_member_roles(entries: &mut Vec<MemberRoleEntry>) {
    let mut role_keys: Vec<(u8, i64, String, MemberRoleEntry)> = entries
        .drain(..)
        .map(|entry| {
            let sort_name = entry.display_name.to_lowercase();
            let (tier, numeric_pl) = match entry.power_level {
                ViewerPowerLevel::Infinite => (0u8, i64::MAX),
                ViewerPowerLevel::Int(pl) => (1u8, pl),
            };
            (tier, numeric_pl, sort_name, entry)
        })
        .collect();
    role_keys.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| a.3.user_id.as_str().cmp(b.3.user_id.as_str()))
    });
    entries.extend(role_keys.into_iter().map(|(_, _, _, entry)| entry));
}

/// Complete room administration snapshot kept alongside `ChatInfoData` and cached for SWR.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomAdminData {
    pub permissions: RoomAdminPermissions,
    pub avatar_url: Option<OwnedMxcUri>,
    pub join_rule: RoomJoinRuleOption,
    pub history_visibility: RoomHistoryVisibilityOption,
    pub member_roles: Vec<MemberRoleEntry>,
    pub knock_requests: Vec<KnockRequest>,
}

impl RoomAdminData {
    pub fn build(
        avatar_url: Option<OwnedMxcUri>,
        join_rule: Option<JoinRule>,
        history_visibility: HistoryVisibility,
        levels: Option<&RoomPowerLevels>,
        viewer: &UserId,
        members: &[UserProfile],
        banned: &HashSet<OwnedUserId>,
        invited: &HashSet<OwnedUserId>,
        knock_members: &[RoomMember],
    ) -> Self {
        let permissions = levels
            .map(|l| RoomAdminPermissions::from_power_levels(l, viewer))
            .unwrap_or_default();

        // Build joined member roles list sorted by power level descending, then name ascending.
        let mut member_roles: Vec<MemberRoleEntry> = members
            .iter()
            .filter(|m| !banned.contains(&m.user_id) && !invited.contains(&m.user_id))
            .map(|m| {
                let power_level = levels
                    .map(|l| ViewerPowerLevel::from(l.for_user(&m.user_id)))
                    .unwrap_or(ViewerPowerLevel::Int(0));
                let can_edit = levels.is_some_and(|l| {
                    !super::is_hagency_service(&m.user_id, viewer)
                        && can_modify_member_power_level(l, viewer, &m.user_id)
                });
                let display_name = m.displayable_name().to_owned();
                MemberRoleEntry {
                    user_id: m.user_id.clone(),
                    display_name,
                    power_level,
                    can_edit,
                }
            })
            .collect();
        sort_member_roles(&mut member_roles);

        let mut knock_requests: Vec<KnockRequest> = knock_members
            .iter()
            .map(|member| knock_request_from_member(member, levels, viewer))
            .collect();
        knock_requests.sort_by(|a, b| {
            a.display_name
                .to_lowercase()
                .cmp(&b.display_name.to_lowercase())
                .then_with(|| a.user_id.as_str().cmp(b.user_id.as_str()))
        });

        Self {
            permissions,
            avatar_url,
            join_rule: RoomJoinRuleOption::from_join_rule(join_rule.as_ref()),
            history_visibility: RoomHistoryVisibilityOption::from_history_visibility(
                history_visibility,
            ),
            member_roles,
            knock_requests,
        }
    }

    /// Immediately updates `target`'s power level, recomputes viewer capabilities and
    /// per-member `can_edit` flags, and re-sorts `member_roles` so cached UI state stays
    /// consistent while background revalidation confirms exact room thresholds.
    pub fn apply_role_update(&mut self, viewer: &UserId, target: &UserId, new_level: i64) {
        if let Some(entry) = self.member_roles.iter_mut().find(|r| r.user_id == target) {
            entry.power_level = ViewerPowerLevel::Int(new_level);
        }
        if target == viewer {
            let prev = self.permissions.viewer_power_level;
            self.permissions.viewer_power_level = ViewerPowerLevel::Int(new_level);
            if matches!(prev, ViewerPowerLevel::Int(old) if new_level < old) {
                if new_level < ROLE_ADMIN_LEVEL {
                    self.permissions.can_edit_power_levels = false;
                    self.permissions.can_edit_join_rules = false;
                    self.permissions.can_edit_history_visibility = false;
                }
                if new_level < ROLE_MODERATOR_LEVEL {
                    self.permissions.can_edit_topic = false;
                    self.permissions.can_edit_avatar = false;
                    self.permissions.can_invite = false;
                    self.permissions.can_kick = false;
                }
            }
        }
        let viewer_pl = self.permissions.viewer_power_level;
        let can_edit_pl = self.permissions.can_edit_power_levels;
        for entry in &mut self.member_roles {
            entry.can_edit = can_edit_pl
                && !super::is_hagency_service(&entry.user_id, viewer)
                && entry.power_level != ViewerPowerLevel::Infinite
                && (entry.user_id == viewer || viewer_pl.strictly_exceeds(entry.power_level));
        }
        sort_member_roles(&mut self.member_roles);
    }

    pub fn access_summary(&self) -> String {
        format!(
            "{} · {}",
            self.join_rule.short_label(),
            self.history_visibility.short_label()
        )
    }

    pub fn knock_count(&self) -> usize {
        self.knock_requests.len()
    }
}

pub fn knock_request_from_member(
    member: &RoomMember,
    levels: Option<&RoomPowerLevels>,
    viewer: &UserId,
) -> KnockRequest {
    let reason = match member.event().as_ref() {
        matrix_sdk::deserialized_responses::MemberEvent::Sync(ev) => {
            ev.as_original().and_then(|orig| orig.content.reason.clone())
        }
        matrix_sdk::deserialized_responses::MemberEvent::Stripped(ev) => ev.content.reason.clone(),
    };
    let user_id = member.user_id().to_owned();
    let display_name = member
        .display_name()
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| user_id.localpart().to_owned());
    let can_approve = levels.is_some_and(|l| l.user_can_invite(viewer));
    let can_reject = levels.is_some_and(|l| l.user_can_kick_user(viewer, &user_id));
    KnockRequest {
        user_id,
        display_name,
        reason,
        avatar_url: member.avatar_url().map(ToOwned::to_owned),
        can_approve,
        can_reject,
    }
}

/// Builds a `RoomTopicEventContent` state event (`m.room.topic`).
pub fn build_topic_event_content(topic: &str) -> RoomTopicEventContent {
    RoomTopicEventContent::new(topic.trim().to_owned())
}

/// Builds a `RoomAvatarEventContent` state event (`m.room.avatar`).
pub fn build_avatar_event_content(
    url: Option<OwnedMxcUri>,
    mimetype: Option<String>,
    size: Option<u64>,
    width: Option<u32>,
    height: Option<u32>,
    blurhash: Option<String>,
) -> RoomAvatarEventContent {
    let mut content = RoomAvatarEventContent::new();
    content.url = url;
    if content.url.is_some() {
        let mut info = ImageInfo::new();
        info.mimetype = mimetype;
        info.size = size.and_then(|s| UInt::try_from(s).ok());
        info.width = width.map(UInt::from);
        info.height = height.map(UInt::from);
        info.blurhash = blurhash;
        content.info = Some(Box::new(info));
    }
    content
}

/// Validates a picked room avatar file's MIME type and byte length before upload.
pub fn validate_room_avatar_bytes(
    file_name: &str,
    mime_type: &str,
    bytes: &[u8],
) -> Result<Mime, String> {
    if !crate::utils::is_supported_avatar_mimetype(mime_type) {
        return Err(format!(
            "\"{file_name}\" {}",
            bilingual(
                "is not a supported image format (PNG, JPEG, GIF, WebP, or AVIF).",
                "不是支持的图片格式（支持 PNG、JPEG、GIF、WebP、AVIF）。",
            )
        ));
    }
    if bytes.is_empty() {
        return Err(format!(
            "\"{file_name}\" {}",
            bilingual("is empty (0 bytes).", "文件内容为空。")
        ));
    }
    if bytes.len() > MAX_ROOM_AVATAR_BYTES {
        return Err(format!(
            "\"{file_name}\" {}",
            bilingual(
                "exceeds the 15 MB avatar upload limit.",
                "超过了 15 MB 头像上传大小限制。",
            )
        ));
    }
    mime_type.parse::<Mime>().map_err(|e| e.to_string())
}

/// Reads image dimensions from headers only without decoding full pixel buffers.
pub fn read_image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
}

/// Uploads an avatar image via `client.media().upload(...)` and sends `m.room.avatar`.
pub async fn upload_and_set_room_avatar(
    room: &Room,
    mime: &Mime,
    bytes: Vec<u8>,
) -> Result<OwnedMxcUri, String> {
    let size = bytes.len() as u64;
    let dims = read_image_dimensions(&bytes);
    let upload = room
        .client()
        .media()
        .upload(mime, bytes, None)
        .await
        .map_err(|e| e.to_string())?;
    let content = build_avatar_event_content(
        Some(upload.content_uri.clone()),
        Some(mime.to_string()),
        Some(size),
        dims.map(|(w, _)| w),
        dims.map(|(_, h)| h),
        upload.blurhash,
    );
    room.send_state_event(content)
        .await
        .map_err(|e| e.to_string())?;
    Ok(upload.content_uri)
}

/// Clears the room avatar by sending an empty `RoomAvatarEventContent`.
pub async fn remove_room_avatar(room: &Room) -> Result<(), String> {
    let content = build_avatar_event_content(None, None, None, None, None, None);
    room.send_state_event(content)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Updates the room topic by sending `RoomTopicEventContent`.
pub async fn update_room_topic(room: &Room, topic: &str) -> Result<String, String> {
    let content = build_topic_event_content(topic);
    let saved = content.topic.clone();
    room.send_state_event(content)
        .await
        .map_err(|e| e.to_string())?;
    Ok(saved)
}

/// Updates `m.room.join_rules`.
pub async fn update_room_join_rule(
    room: &Room,
    rule: &RoomJoinRuleOption,
) -> Result<RoomJoinRuleOption, String> {
    let content = rule
        .to_state_event_content()
        .ok_or_else(|| bilingual("Unsupported join rule.", "不支持该加入规则。").to_owned())?;
    room.send_state_event(content)
        .await
        .map_err(|e| e.to_string())?;
    Ok(rule.clone())
}

/// Updates `m.room.history_visibility`.
pub async fn update_room_history_visibility(
    room: &Room,
    visibility: RoomHistoryVisibilityOption,
) -> Result<RoomHistoryVisibilityOption, String> {
    let content = visibility.to_state_event_content();
    room.send_state_event(content)
        .await
        .map_err(|e| e.to_string())?;
    Ok(visibility)
}

/// Validates and updates a member's power level in `m.room.power_levels`.
pub async fn update_member_power_level(
    room: &Room,
    viewer: &UserId,
    target: &UserId,
    new_level: i64,
) -> Result<i64, String> {
    let levels = room.power_levels().await.map_err(|e| e.to_string())?;
    let validated = validate_power_level_change(&levels, viewer, target, new_level)
        .map_err(|e| e.message().to_owned())?;
    room.update_power_levels(vec![(target, validated)])
        .await
        .map_err(|e| e.to_string())?;
    Ok(i64::from(validated))
}

/// Approves a knock request by inviting the knocking user.
pub async fn approve_knock_request(room: &Room, user_id: &UserId) -> Result<(), String> {
    room.invite_user_by_id(user_id)
        .await
        .map_err(|e| e.to_string())
}

/// Rejects a knock request by kicking the knocking user.
pub async fn reject_knock_request(
    room: &Room,
    user_id: &UserId,
    reason: Option<&str>,
) -> Result<(), String> {
    room.kick_user(user_id, reason)
        .await
        .map_err(|e| e.to_string())
}

/// Formats an optional custom power-level input string.
pub fn parse_power_level_input(raw: &str) -> Result<i64, RoleChangeError> {
    raw.trim()
        .parse::<i64>()
        .map_err(|_| RoleChangeError::OutOfRange)
}

/// Quick helper to build a default `Int` power level for tests/callers.
pub fn default_power_int(value: i64) -> Option<Int> {
    Int::try_from(value).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_sdk::ruma::{
        events::room::power_levels::RoomPowerLevelsEventContent, int, mxc_uri, user_id,
    };
    use ruma::room_version_rules::AuthorizationRules;

    fn sample_power_levels() -> RoomPowerLevels {
        let mut content = RoomPowerLevelsEventContent::new(&AuthorizationRules::V10);
        content.users.insert(user_id!("@admin:s").to_owned(), int!(100));
        content.users.insert(user_id!("@peer_admin:s").to_owned(), int!(100));
        content.users.insert(user_id!("@mod:s").to_owned(), int!(50));
        content.users.insert(user_id!("@member:s").to_owned(), int!(0));
        content.events.insert(StateEventType::RoomTopic.into(), int!(50));
        content.events.insert(StateEventType::RoomAvatar.into(), int!(50));
        content.events.insert(StateEventType::RoomJoinRules.into(), int!(100));
        content
            .events
            .insert(StateEventType::RoomHistoryVisibility.into(), int!(100));
        content.events.insert(StateEventType::RoomPowerLevels.into(), int!(100));
        content.invite = int!(50);
        content.kick = int!(50);
        RoomPowerLevels::new(content.into(), &AuthorizationRules::V10, [])
    }

    #[test]
    fn permissions_reflect_power_level_thresholds_per_role() {
        let levels = sample_power_levels();

        let admin = RoomAdminPermissions::from_power_levels(&levels, user_id!("@admin:s"));
        assert!(admin.can_edit_topic);
        assert!(admin.can_edit_avatar);
        assert!(admin.can_edit_join_rules);
        assert!(admin.can_edit_history_visibility);
        assert!(admin.can_edit_power_levels);
        assert!(admin.can_invite);
        assert!(admin.can_kick);
        assert_eq!(admin.viewer_power_level, ViewerPowerLevel::Int(100));

        let moderator = RoomAdminPermissions::from_power_levels(&levels, user_id!("@mod:s"));
        assert!(moderator.can_edit_topic);
        assert!(moderator.can_edit_avatar);
        assert!(!moderator.can_edit_join_rules);
        assert!(!moderator.can_edit_history_visibility);
        assert!(!moderator.can_edit_power_levels);
        assert!(moderator.can_invite);
        assert!(moderator.can_kick);

        let member = RoomAdminPermissions::from_power_levels(&levels, user_id!("@member:s"));
        assert!(!member.can_edit_topic);
        assert!(!member.can_edit_avatar);
        assert!(!member.can_edit_join_rules);
        assert!(!member.can_edit_history_visibility);
        assert!(!member.can_edit_power_levels);
        assert!(!member.can_invite);
        assert!(!member.can_kick);
    }

    #[test]
    fn power_level_change_enforces_matrix_security_rules() {
        let levels = sample_power_levels();

        // Admin (100) can promote a regular member (0) to Moderator (50) or Admin (100).
        assert_eq!(
            validate_power_level_change(&levels, user_id!("@admin:s"), user_id!("@member:s"), 50),
            Ok(int!(50))
        );
        assert_eq!(
            validate_power_level_change(&levels, user_id!("@admin:s"), user_id!("@member:s"), 100),
            Ok(int!(100))
        );
        // Admin (100) cannot grant > 100.
        assert_eq!(
            validate_power_level_change(&levels, user_id!("@admin:s"), user_id!("@member:s"), 101),
            Err(RoleChangeError::NewLevelExceedsViewer)
        );
        // Admin (100) cannot modify another equal-level Admin (100).
        assert!(!can_modify_member_power_level(
            &levels,
            user_id!("@admin:s"),
            user_id!("@peer_admin:s")
        ));
        assert_eq!(
            validate_power_level_change(
                &levels,
                user_id!("@admin:s"),
                user_id!("@peer_admin:s"),
                0
            ),
            Err(RoleChangeError::TargetNotLowerThanViewer)
        );
        // Admin can demote themselves (<= 100), but cannot raise themselves above 100.
        assert_eq!(
            validate_power_level_change(&levels, user_id!("@admin:s"), user_id!("@admin:s"), 50),
            Ok(int!(50))
        );
        assert_eq!(
            validate_power_level_change(&levels, user_id!("@admin:s"), user_id!("@admin:s"), 150),
            Err(RoleChangeError::NewLevelExceedsViewer)
        );
        // Moderator (50) cannot change power levels when m.room.power_levels requires 100.
        assert_eq!(
            validate_power_level_change(&levels, user_id!("@mod:s"), user_id!("@member:s"), 25),
            Err(RoleChangeError::NoPermission)
        );
    }

    #[test]
    fn privileged_v12_creator_cannot_be_modified_and_can_assign_any_level() {
        let content = RoomPowerLevelsEventContent::new(&AuthorizationRules::V12);
        let levels = RoomPowerLevels::new(
            content.into(),
            &AuthorizationRules::V12,
            [user_id!("@creator:s").to_owned()],
        );
        assert!(!can_modify_member_power_level(
            &levels,
            user_id!("@creator:s"),
            user_id!("@creator:s")
        ));
        assert_eq!(
            validate_power_level_change(
                &levels,
                user_id!("@creator:s"),
                user_id!("@creator:s"),
                50
            ),
            Err(RoleChangeError::CannotModifyCreator)
        );
        assert_eq!(
            validate_power_level_change(
                &levels,
                user_id!("@creator:s"),
                user_id!("@member:s"),
                100
            ),
            Ok(int!(100))
        );
    }

    #[test]
    fn state_event_builders_construct_valid_matrix_payloads() {
        let topic = build_topic_event_content("  Release planning  ");
        assert_eq!(topic.topic, "Release planning");

        let avatar = build_avatar_event_content(
            Some(mxc_uri!("mxc://example.org/abc123").to_owned()),
            Some("image/png".into()),
            Some(2048),
            Some(128),
            Some(128),
            Some("L6PZfSi_.AyE_3t7t7R**0o#DgR4".into()),
        );
        assert_eq!(
            avatar.url.as_deref(),
            Some(mxc_uri!("mxc://example.org/abc123"))
        );
        let info = avatar.info.expect("avatar metadata populated");
        assert_eq!(info.mimetype.as_deref(), Some("image/png"));
        assert_eq!(info.width, Some(UInt::from(128u32)));
        assert_eq!(info.height, Some(UInt::from(128u32)));

        let cleared_avatar = build_avatar_event_content(None, None, None, None, None, None);
        assert!(cleared_avatar.url.is_none());
        assert!(cleared_avatar.info.is_none());

        assert_eq!(
            RoomJoinRuleOption::Invite
                .to_state_event_content()
                .unwrap()
                .join_rule,
            JoinRule::Invite
        );
        assert_eq!(
            RoomJoinRuleOption::Knock
                .to_state_event_content()
                .unwrap()
                .join_rule,
            JoinRule::Knock
        );
        assert_eq!(
            RoomJoinRuleOption::Public
                .to_state_event_content()
                .unwrap()
                .join_rule,
            JoinRule::Public
        );
        assert!(RoomJoinRuleOption::Other("restricted".into())
            .to_state_event_content()
            .is_none());

        assert_eq!(
            RoomHistoryVisibilityOption::Shared
                .to_state_event_content()
                .history_visibility,
            HistoryVisibility::Shared
        );
        assert_eq!(
            RoomHistoryVisibilityOption::Invited
                .to_state_event_content()
                .history_visibility,
            HistoryVisibility::Invited
        );
        assert_eq!(
            RoomHistoryVisibilityOption::Joined
                .to_state_event_content()
                .history_visibility,
            HistoryVisibility::Joined
        );
        assert_eq!(
            RoomHistoryVisibilityOption::WorldReadable
                .to_state_event_content()
                .history_visibility,
            HistoryVisibility::WorldReadable
        );
    }

    #[test]
    fn avatar_validation_rejects_empty_svg_and_oversized_payloads() {
        assert!(validate_room_avatar_bytes("pic.png", "image/png", &[1, 2, 3]).is_ok());
        assert!(validate_room_avatar_bytes("vec.svg", "image/svg+xml", &[1, 2, 3]).is_err());
        assert!(validate_room_avatar_bytes("empty.png", "image/png", &[]).is_err());
        assert_eq!(parse_power_level_input(" 50 "), Ok(50));
        assert_eq!(parse_power_level_input("abc"), Err(RoleChangeError::OutOfRange));
    }

    #[test]
    fn room_admin_data_orders_roles_by_power_level_and_excludes_banned_and_invited() {
        let levels = sample_power_levels();
        let make = |id: &str, name: &str| UserProfile {
            user_id: OwnedUserId::try_from(id).unwrap(),
            username: Some(name.into()),
            avatar_state: crate::shared::avatar::AvatarState::Known(None),
        };
        let members = vec![
            make("@member:s", "Zoe"),
            make("@mod:s", "Mod"),
            make("@admin:s", "Admin"),
            make("@banned:s", "Banned"),
            make("@invited:s", "Invited"),
        ];
        let banned = HashSet::from([OwnedUserId::try_from("@banned:s").unwrap()]);
        let invited = HashSet::from([OwnedUserId::try_from("@invited:s").unwrap()]);
        let admin_data = RoomAdminData::build(
            None,
            Some(JoinRule::Knock),
            HistoryVisibility::Joined,
            Some(&levels),
            user_id!("@admin:s"),
            &members,
            &banned,
            &invited,
            &[],
        );
        let ids: Vec<_> = admin_data
            .member_roles
            .iter()
            .map(|r| r.user_id.as_str())
            .collect();
        assert_eq!(ids, vec!["@admin:s", "@mod:s", "@member:s"]);
        assert!(admin_data.member_roles[0].can_edit);
        assert!(admin_data.member_roles[1].can_edit);
        assert!(admin_data.member_roles[2].can_edit);
        assert_eq!(admin_data.join_rule, RoomJoinRuleOption::Knock);
        assert_eq!(
            admin_data.history_visibility,
            RoomHistoryVisibilityOption::Joined
        );
    }

    #[test]
    fn restricted_and_knock_restricted_join_rules_preserve_fourth_dropdown_entry() {
        use matrix_sdk::ruma::events::room::join_rules::Restricted;

        let restricted = RoomJoinRuleOption::from_join_rule(Some(&JoinRule::Restricted(
            Restricted::new(vec![]),
        )));
        assert_eq!(restricted, RoomJoinRuleOption::Other("restricted".into()));
        assert_eq!(restricted.dropdown_index(), 3);
        let labels = restricted.dropdown_labels_for();
        assert_eq!(labels.len(), 4);
        assert!(labels[3].contains("restricted"));
        assert_eq!(RoomJoinRuleOption::from_dropdown_index(3), None);
        assert!(restricted.to_state_event_content().is_none());

        let knock_restricted = RoomJoinRuleOption::from_join_rule(Some(
            &JoinRule::KnockRestricted(Restricted::new(vec![])),
        ));
        assert_eq!(
            knock_restricted,
            RoomJoinRuleOption::Other("knock_restricted".into())
        );
        assert_eq!(knock_restricted.dropdown_index(), 3);
        let kr_labels = knock_restricted.dropdown_labels_for();
        assert_eq!(kr_labels.len(), 4);
        assert!(kr_labels[3].contains("knock_restricted"));

        // Standard join rules keep 3 dropdown items.
        assert_eq!(RoomJoinRuleOption::Invite.dropdown_labels_for().len(), 3);
        assert_eq!(RoomJoinRuleOption::Invite.dropdown_index(), 0);
    }

    #[test]
    fn apply_role_update_recomputes_permissions_editability_and_order() {
        let levels = sample_power_levels();
        let make = |id: &str, name: &str| UserProfile {
            user_id: OwnedUserId::try_from(id).unwrap(),
            username: Some(name.into()),
            avatar_state: crate::shared::avatar::AvatarState::Known(None),
        };
        let members = vec![
            make("@admin:s", "Admin"),
            make("@mod:s", "Mod"),
            make("@member:s", "Member"),
        ];
        let mut admin_data = RoomAdminData::build(
            None,
            Some(JoinRule::Invite),
            HistoryVisibility::Shared,
            Some(&levels),
            user_id!("@admin:s"),
            &members,
            &HashSet::new(),
            &HashSet::new(),
            &[],
        );
        assert!(!has_other_admin(&admin_data.member_roles, user_id!("@admin:s")));

        // Promoting @member:s to 100 makes them non-editable by peer @admin:s and re-sorts above @mod:s.
        admin_data.apply_role_update(user_id!("@admin:s"), user_id!("@member:s"), 100);
        assert!(has_other_admin(&admin_data.member_roles, user_id!("@admin:s")));
        let ids: Vec<_> = admin_data
            .member_roles
            .iter()
            .map(|r| r.user_id.as_str())
            .collect();
        assert_eq!(ids, vec!["@admin:s", "@member:s", "@mod:s"]);
        assert!(!admin_data.member_roles[1].can_edit);

        // Self-demoting @admin:s to 0 immediately drops admin capabilities, disables all edits, and re-sorts to bottom.
        admin_data.apply_role_update(user_id!("@admin:s"), user_id!("@admin:s"), 0);
        assert_eq!(
            admin_data.permissions.viewer_power_level,
            ViewerPowerLevel::Int(0)
        );
        assert!(!admin_data.permissions.can_edit_power_levels);
        assert!(!admin_data.permissions.can_kick);
        assert!(admin_data.member_roles.iter().all(|r| !r.can_edit));
        let ids_after: Vec<_> = admin_data
            .member_roles
            .iter()
            .map(|r| r.user_id.as_str())
            .collect();
        assert_eq!(ids_after, vec!["@member:s", "@mod:s", "@admin:s"]);
    }

    #[test]
    fn read_image_dimensions_reads_png_header_without_full_decode() {
        // Complete valid 1x1 RGB PNG (IHDR + IDAT + IEND) so `image::ImageReader::into_dimensions`
        // can parse header metadata cleanly without allocating full decoded image buffers.
        const TINY_PNG: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D,
            0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01,
            0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53, 0xDE, 0x00, 0x00, 0x00,
            0x0C, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x60, 0x60, 0x60, 0x00,
            0x00, 0x00, 0x04, 0x00, 0x01, 0xF6, 0x17, 0x38, 0x55, 0x00, 0x00, 0x00,
            0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        assert_eq!(read_image_dimensions(TINY_PNG), Some((1, 1)));
        assert_eq!(read_image_dimensions(b"not-an-image"), None);
    }
}
