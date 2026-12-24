pub(crate) const PHONE: bool = cfg!(any(target_os = "android", target_os = "ios", target_env = "ohos"));

pub mod addressing;
pub mod agent_presence;
pub mod bring_agent;
pub mod create_agent;
pub(crate) mod quick_setup;
pub mod backend;
pub mod model;
pub mod provisioning;
pub mod ui;
pub mod hosting;
pub mod github_access;
pub mod issue_watch;
pub mod room_send;
pub mod owner_dashboard;
pub mod pending_admissions;
pub mod approval_text;
pub mod pending_approvals;
pub mod pending_questions;
pub mod resend_offers;
pub mod run_controls;
pub mod sent_again_links;

mod approvals;

pub(crate) mod permission_failure;

pub mod work_review;

/// A card can be shown on the triggering message and on its thread root.
#[derive(Clone, Debug, Default)]
pub struct CardChange {
    pub room: Option<matrix_sdk::ruma::OwnedRoomId>,
    pub events: Vec<String>,
}
impl CardChange {
    pub fn room(room: &str) -> Self {
        Self { room: room.try_into().ok(), events: Vec::new() }
    }
    pub fn message(room: &str, event: &str, root: &str) -> Self {
        let mut change = Self::room(room);
        if !event.is_empty() {
            change.events.push(event.to_owned());
            if !root.is_empty() && root != event {
                change.events.push(root.to_owned());
            }
        }
        change
    }
    pub fn matches(&self, room: &matrix_sdk::ruma::RoomId) -> bool {
        self.room.as_deref().is_none_or(|id| id == room)
    }
}
