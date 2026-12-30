//! One-way room encryption controls shared by desktop and mobile chat info.
use makepad_widgets::*;
use matrix_sdk::{
    Client, RoomState,
    ruma::{OwnedRoomId, UserId, events::{StateEventType, room::power_levels::RoomPowerLevels}},
};
use std::{sync::{Arc, Weak}, time::Duration};
use crate::{matrix_context::SessionPin, room_encryption::{self, EnableResult}, sliding_sync::{get_client, spawn_async_task}};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Checking,
    Off,
    Confirm,
    Enabling,
    On,
    Denied,
    Unknown,
}

fn available(levels: &RoomPowerLevels, user: &UserId) -> Phase {
    if levels.user_can_send_state(user, StateEventType::RoomEncryption) { Phase::Off } else { Phase::Denied }
}

#[derive(Debug)]
pub(super) struct Reply {
    request: Weak<()>,
    phase: Phase,
}

#[derive(Default)]
pub(super) struct Control {
    target: Option<(SessionPin, OwnedRoomId)>,
    request: Option<Arc<()>>,
    phase: Phase,
}

impl Control {
    pub(super) fn load(&mut self, client: &Client, room: &OwnedRoomId) {
        let target = SessionPin::capture(client).map(|pin| (pin, room.clone()));
        if self.target == target && self.phase == Phase::Enabling { return; }
        *self = Self {target, ..Self::default()};
        self.start(false);
    }

    pub(super) fn current(&self) -> bool {
        self.target.as_ref().is_none_or(|(pin, _)| pin.is_current())
    }

    // Sync can enable encryption on another device while this panel is open.
    pub(super) fn observe_sync(&mut self) -> bool {
        if self.phase == Phase::On { return false; }
        let Some((pin, id)) = &self.target else { return false };
        if get_client().and_then(|c| c.get_room(id)).is_some_and(|r| r.encryption_state().is_encrypted())
            && pin.is_current()
        {
            self.request = None;
            self.phase = Phase::On;
            return true;
        }
        false
    }

    fn start(&mut self, write: bool) {
        if self.request.is_some() || (write && self.phase != Phase::Confirm) { return; }
        let Some((pin, id)) = self.target.clone() else { return };
        let Some(room) = get_client().and_then(|client| client.get_room(&id)) else {
            self.phase = Phase::Unknown;
            return;
        };
        if !pin.is_current() { return; }
        self.phase = if write {Phase::Enabling} else {Phase::Checking};
        // Clearing or rebinding the panel retires its ticket, including a
        // confirmation still awaiting the authoritative power-level read.
        let request = Arc::downgrade(self.request.insert(Arc::new(())));
        spawn_async_task(async move {
            let current = || request.upgrade().is_some() && pin.is_current();
            let run = async {
                if !current() || room.state() != RoomState::Joined || room.is_space() { return Phase::Unknown; }
                if write {
                    return match room_encryption::enable(&room, super::super::space_management::may_encrypt(&room), current).await {
                        EnableResult::Enabled => Phase::On,
                        EnableResult::Forbidden => Phase::Denied,
                        EnableResult::Unconfirmed => Phase::Unknown,
                    };
                }
                match room_encryption::recheck(&room).await {
                    Ok(state) if state.is_encrypted() => Phase::On,
                    Ok(matrix_sdk::EncryptionState::NotEncrypted) => room.power_levels().await
                        .map(|levels| available(&levels, room.own_user_id())).unwrap_or(Phase::Unknown),
                    _ => Phase::Unknown,
                }
            };
            let phase = tokio::time::timeout(Duration::from_secs(30), run).await.unwrap_or(Phase::Unknown);
            if current() { Cx::post_action(Reply {request, phase}); }
        });
    }

    pub(super) fn finish(&mut self, reply: &Reply) -> bool {
        if !self.current() || !self.request.as_ref().is_some_and(|r| reply.request.ptr_eq(&Arc::downgrade(r))) {
            return false;
        }
        self.request = None;
        self.phase = reply.phase;
        true
    }

    pub(super) fn click(&mut self, cx: &mut Cx, widget: &WidgetRef, actions: &Actions) -> bool {
        if !self.current() { return false; }
        match self.phase {
            Phase::Off if widget.button(cx, ids!(enable)).clicked(actions) => self.phase = Phase::Confirm,
            Phase::Confirm if widget.button(cx, ids!(cancel)).clicked(actions) => self.phase = Phase::Off,
            Phase::Confirm if widget.button(cx, ids!(confirm)).clicked(actions) => self.start(true),
            Phase::Unknown if widget.button(cx, ids!(check)).clicked(actions) => self.start(false),
            _ => return false,
        }
        true
    }

    pub(super) fn draw(&self, cx: &mut Cx, widget: &WidgetRef) {
        let text = |en, zh| if crate::i18n::language() == crate::i18n::Language::Chinese {zh} else {en};
        let message = match self.phase {
            Phase::Checking => text("Checking room encryption...", "正在检查房间加密状态…"),
            Phase::Off => text("End-to-end encryption is off. Hosted agents only answer in unencrypted rooms.", "端到端加密未开启。托管智能体只能在未加密的房间中回复。"),
            Phase::Confirm => text("Encryption cannot be turned off once enabled. Earlier messages stay unencrypted. Hosted agents will no longer reply.", "加密开启后无法关闭。之前的消息仍未加密。托管智能体将不再回复。"),
            Phase::Enabling => text("Enabling end-to-end encryption...", "正在开启端到端加密…"),
            Phase::On => text("End-to-end encryption is on.", "端到端加密已开启。"),
            Phase::Denied => text("You do not have permission to enable end-to-end encryption.", "你没有权限开启端到端加密。"),
            Phase::Unknown => text("Room encryption could not be confirmed. Check the status before trying again.", "无法确认房间加密状态，请先检查状态再重试。"),
        };
        widget.label(cx, ids!(explanation)).set_text(cx, message);
        for (path, phase, title) in [
            (ids!(enable), Phase::Off, text("Enable encryption", "开启加密")),
            (ids!(confirm), Phase::Confirm, text("Confirm encryption", "确认开启加密")),
            (ids!(cancel), Phase::Confirm, crate::i18n::tr("Cancel")),
            (ids!(check), Phase::Unknown, text("Check status", "检查状态")),
        ] {
            let button = widget.button(cx, path);
            button.set_visible(cx, self.phase == phase);
            if self.phase == phase { button.set_text(cx, title); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_sdk::ruma::{events::room::power_levels::RoomPowerLevelsEventContent, int, user_id};
    use ruma::room_version_rules::AuthorizationRules;

    #[test]
    fn encryption_uses_the_specific_state_event_threshold() {
        let mut content = RoomPowerLevelsEventContent::new(&AuthorizationRules::V1);
        content.users.insert(user_id!("@moderator:s").to_owned(), int!(50));
        content.users.insert(user_id!("@admin:s").to_owned(), int!(100));
        content.events.insert(StateEventType::RoomEncryption.into(), int!(75));
        let levels = RoomPowerLevels::new(content.into(), &AuthorizationRules::V1, []);
        assert_eq!(available(&levels, user_id!("@moderator:s")), Phase::Denied);
        assert_eq!(available(&levels, user_id!("@admin:s")), Phase::Off);
    }

    #[test]
    fn replaced_and_duplicate_encryption_replies_cannot_reopen_the_action() {
        let old = Arc::new(());
        let live = Arc::new(());
        let mut state = Control {request: Some(live.clone()), phase: Phase::Enabling, ..Control::default()};
        let reply = |id, phase| Reply {request: Arc::downgrade(id), phase};
        assert!(!state.finish(&reply(&old, Phase::Off)));
        assert_eq!(state.phase, Phase::Enabling);
        assert!(state.finish(&reply(&live, Phase::On)));
        assert!(!state.finish(&reply(&live, Phase::Off)));
        assert_eq!(state.phase, Phase::On);
    }
}
