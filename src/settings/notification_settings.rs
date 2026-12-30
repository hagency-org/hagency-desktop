//! Global Notifications & Matrix `m.push_rules` settings pane (`NotificationSettings`).
//!
//! Synchronizes local OS desktop notification preferences with Matrix account
//! push rules (`RuleKind::Override`, `RuleKind::Underride`, and `RuleKind::Content`
//! keyword highlight/notification rules) via `client.notification_settings()`.

use std::sync::atomic::{AtomicU64, Ordering};

use makepad_widgets::*;
use matrix_sdk::{
    Client,
    notification_settings::{IsEncrypted, IsOneToOne, RoomNotificationMode},
    ruma::push::{PredefinedContentRuleId, PredefinedOverrideRuleId, PredefinedRuleId, RuleKind},
};

use crate::{
    app::AppState,
    matrix_context::SessionPin,
    shared::popup_list::{PopupKind, enqueue_popup_notification},
    sliding_sync::{get_client, spawn_async_task},
};

fn next_request() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Converts Matrix `.m.rule.master` enabled state into human "Account push enabled".
/// Per Matrix spec, enabling `.m.rule.master` silences all notifications.
#[inline]
pub const fn account_push_enabled_from_master_rule(master_rule_enabled: bool) -> bool {
    !master_rule_enabled
}

#[inline]
pub const fn master_rule_enabled_from_account_push(account_push_enabled: bool) -> bool {
    !account_push_enabled
}

#[inline]
pub fn mode_to_dropdown_index(mode: RoomNotificationMode) -> usize {
    match mode {
        RoomNotificationMode::AllMessages => 0,
        RoomNotificationMode::MentionsAndKeywordsOnly => 1,
        RoomNotificationMode::Mute => 2,
    }
}

#[inline]
pub fn dropdown_index_to_mode(index: usize) -> RoomNotificationMode {
    match index {
        0 => RoomNotificationMode::AllMessages,
        1 => RoomNotificationMode::MentionsAndKeywordsOnly,
        _ => RoomNotificationMode::Mute,
    }
}

pub fn normalize_keyword(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 128 {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

#[derive(Clone, Debug)]
pub struct PushRulesSnapshot {
    pub account_push_enabled: bool,
    pub dm_mode: RoomNotificationMode,
    pub group_mode: RoomNotificationMode,
    pub user_mentions_enabled: bool,
    pub room_mentions_enabled: bool,
    pub invites_enabled: bool,
    pub keywords: Vec<String>,
}

impl Default for PushRulesSnapshot {
    fn default() -> Self {
        Self {
            account_push_enabled: true,
            dm_mode: RoomNotificationMode::AllMessages,
            group_mode: RoomNotificationMode::MentionsAndKeywordsOnly,
            user_mentions_enabled: true,
            room_mentions_enabled: true,
            invites_enabled: true,
            keywords: Vec::new(),
        }
    }
}

#[derive(Clone, Debug)]
struct PushRulesLoaded {
    pin: SessionPin,
    request: u64,
    result: Result<PushRulesSnapshot, String>,
}

#[derive(Clone, Debug)]
struct PushRuleMutated {
    pin: SessionPin,
    request: u64,
    snapshot: PushRulesSnapshot,
    result: Result<String, String>,
}

#[derive(Clone, Debug)]
struct RemoveKeywordAction(String);

#[allow(deprecated)]
fn user_mention_rule_ids() -> [PredefinedRuleId; 3] {
    [
        PredefinedRuleId::Override(PredefinedOverrideRuleId::IsUserMention),
        PredefinedRuleId::Override(PredefinedOverrideRuleId::ContainsDisplayName),
        PredefinedRuleId::Content(PredefinedContentRuleId::ContainsUserName),
    ]
}

#[allow(deprecated)]
fn room_mention_rule_ids() -> [PredefinedRuleId; 2] {
    [
        PredefinedRuleId::Override(PredefinedOverrideRuleId::IsRoomMention),
        PredefinedRuleId::Override(PredefinedOverrideRuleId::RoomNotif),
    ]
}

async fn is_any_push_rule_enabled(
    ns: &matrix_sdk::notification_settings::NotificationSettings,
    rules: &[PredefinedRuleId],
    default: bool,
) -> bool {
    let mut found = false;
    let mut any_enabled = false;
    for rule in rules {
        if let Ok(enabled) = ns.is_push_rule_enabled(rule.kind(), rule).await {
            found = true;
            any_enabled |= enabled;
        }
    }
    if found { any_enabled } else { default }
}

/// Toggles a group of equivalent push rules (e.g. modern Matrix 1.7+ rule plus
/// deprecated legacy rules). Missing rules (`RuleNotFound`) are tolerated as
/// long as at least one rule in the group was updated.
async fn set_push_rules_enabled(
    ns: &matrix_sdk::notification_settings::NotificationSettings,
    rules: &[PredefinedRuleId],
    enabled: bool,
) -> Result<(), String> {
    let mut updated_any = false;
    let mut first_not_found: Option<String> = None;
    for rule in rules {
        match ns.set_push_rule_enabled(rule.kind(), rule, enabled).await {
            Ok(()) => updated_any = true,
            Err(err) if err.is_rule_not_found() => {
                if first_not_found.is_none() {
                    first_not_found = Some(err.to_string());
                }
            }
            Err(err) => return Err(err.to_string()),
        }
    }
    if updated_any {
        Ok(())
    } else {
        Err(first_not_found.unwrap_or_else(|| "No matching push rule found.".to_owned()))
    }
}

async fn read_snapshot(client: &Client) -> PushRulesSnapshot {
    let ns = client.notification_settings().await;
    let master_enabled = ns
        .is_push_rule_enabled(RuleKind::Override, PredefinedOverrideRuleId::Master)
        .await
        .unwrap_or(false);
    let dm_mode = ns
        .get_default_room_notification_mode(IsEncrypted::Yes, IsOneToOne::Yes)
        .await;
    let group_mode = ns
        .get_default_room_notification_mode(IsEncrypted::Yes, IsOneToOne::No)
        .await;
    let user_mentions_enabled = is_any_push_rule_enabled(&ns, &user_mention_rule_ids(), true).await;
    let room_mentions_enabled = is_any_push_rule_enabled(&ns, &room_mention_rule_ids(), true).await;
    let invites_enabled = ns
        .is_push_rule_enabled(RuleKind::Override, PredefinedOverrideRuleId::InviteForMe)
        .await
        .unwrap_or(true);
    let mut keywords: Vec<String> = ns.enabled_keywords().await.into_iter().collect();
    keywords.sort_by_cached_key(|k| k.to_lowercase());
    PushRulesSnapshot {
        account_push_enabled: account_push_enabled_from_master_rule(master_enabled),
        dm_mode,
        group_mode,
        user_mentions_enabled,
        room_mentions_enabled,
        invites_enabled,
        keywords,
    }
}

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    mod.widgets.KeywordRuleEntry = #(KeywordRuleEntry::register_widget(vm)) {
        width: Fill, height: Fit
        flow: Down

        View {
            width: Fill, height: Fit
            flow: Right,
            padding: Inset{left: 12, right: 12, top: 8, bottom: 8},
            spacing: 10,
            align: Align{y: 0.5}

            keyword_badge := RoundedView {
                width: Fit, height: Fit
                padding: Inset{left: 8, right: 8, top: 3, bottom: 3}
                show_bg: true
                draw_bg +: {
                    color: mod.widgets.RINX_SELECTED
                    border_radius: mod.widgets.RINX_RADIUS_XS
                }
                keyword_label := Label {
                    width: Fit, height: Fit
                    padding: 0
                    draw_text +: {
                        color: mod.widgets.RINX_INK
                        text_style: theme.font_bold { font_size: mod.widgets.RINX_FONT_MD }
                    }
                    text: ""
                }
            }

            View { width: Fill, height: 1 }

            remove_keyword_button := RobrixNegativeIconButton {
                width: Fit,
                height: 30,
                padding: Inset{left: 10, right: 10, top: 0, bottom: 0},
                icon_walk: Walk{width: 0, height: 0},
                spacing: 0,
                text: #(crate::i18n::tr("Remove")) i18n_text: "Remove"
            }
        }

        LineH { padding: 0, margin: Inset{left: 10, right: 10} }
    }

    mod.widgets.NotificationSettings = #(NotificationSettings::register_widget(vm)) {
        width: Fill, height: Fit
        flow: Down
        spacing: 6

        LineH { width: Fill, padding: 10, margin: Inset{top: 12, bottom: 4} }

        View {
            width: Fill, height: Fit, flow: Right, align: Align{y: 0.5}, spacing: 10
            TitleLabel {
                width: Fill
                text: #(crate::i18n::tr("Notifications")) i18n_text: "Notifications"
            }
            refresh_rules_btn := RinxButton {
                width: Fit, height: 32
                padding: Inset{left: 12, right: 12, top: 0, bottom: 0}
                text: #(crate::i18n::tr("Refresh")) i18n_text: "Refresh"
            }
        }

        push_status_label := Label {
            visible: false
            width: Fill, height: Fit
            margin: Inset{left: 8, right: 8, top: 2, bottom: 2}
            flow: Flow.Right{wrap: true}
            draw_text +: {
                color: mod.widgets.RINX_MUTED
                text_style: theme.font_regular { font_size: mod.widgets.RINX_FONT_SM }
            }
            text: ""
        }

        SubsectionLabel {
            text: #(crate::i18n::tr("Global & System Switches")) i18n_text: "Global & System Switches"
        }

        account_push_toggle := ToggleFlat {
            margin: Inset{left: 6.5, top: 4, bottom: 2}
            padding: Inset{left: 15}
            draw_bg +: { size: 21 }
            text: #(crate::i18n::tr("Enable Matrix account push notifications (m.push_rules)")) i18n_text: "Enable Matrix account push notifications (m.push_rules)"
            draw_text +: { text_style: mod.widgets.SETTINGS_BOLD_TEXT_STYLE {} }
        }

        desktop_os_toggle := ToggleFlat {
            margin: Inset{left: 6.5, top: 4, bottom: 4}
            padding: Inset{left: 15}
            draw_bg +: { size: 21 }
            text: #(crate::i18n::tr("Show desktop system notifications when in background")) i18n_text: "Show desktop system notifications when in background"
            draw_text +: { text_style: mod.widgets.SETTINGS_BOLD_TEXT_STYLE {} }
        }

        View {
            width: Fill, height: Fit, flow: Flow.Right{wrap: true}, spacing: 10, align: Align{y: 0.5}
            margin: Inset{left: 8, right: 8, bottom: 4}
            test_desktop_notif_btn := RinxButton {
                width: Fit, height: 34
                padding: Inset{left: 12, right: 12, top: 0, bottom: 0}
                text: #(crate::i18n::tr("Enable permission and test notification")) i18n_text: "Enable permission and test notification"
            }
            desktop_notif_status := Label {
                width: Fill, height: Fit, flow: Flow.Right{wrap: true}
                draw_text +: {
                    color: mod.widgets.RINX_MUTED
                    text_style: theme.font_regular { font_size: mod.widgets.RINX_FONT_SM }
                }
            }
        }

        SubsectionLabel {
            text: #(crate::i18n::tr("Default Room Notification Levels")) i18n_text: "Default Room Notification Levels"
        }

        View {
            width: Fill, height: Fit, flow: Down, spacing: 10
            margin: Inset{left: 8, right: 8, top: 4}

            View {
                width: Fill, height: Fit, flow: Flow.Right{wrap: true}, spacing: 12, align: Align{y: 0.5}
                Label {
                    width: 220, height: Fit
                    text: #(crate::i18n::tr("Direct messages (1-on-1)")) i18n_text: "Direct messages (1-on-1)"
                    draw_text +: {
                        color: mod.widgets.RINX_INK
                        text_style: theme.font_bold { font_size: mod.widgets.RINX_FONT_MD }
                    }
                }
                dm_default_dropdown := mod.widgets.RobrixSettingsDropDown {
                    width: 260
                    labels: ["All Messages", "Mentions and Keywords", "Mute Notifications"]
                }
            }

            View {
                width: Fill, height: Fit, flow: Flow.Right{wrap: true}, spacing: 12, align: Align{y: 0.5}
                Label {
                    width: 220, height: Fit
                    text: #(crate::i18n::tr("Group rooms & channels")) i18n_text: "Group rooms & channels"
                    draw_text +: {
                        color: mod.widgets.RINX_INK
                        text_style: theme.font_bold { font_size: mod.widgets.RINX_FONT_MD }
                    }
                }
                group_default_dropdown := mod.widgets.RobrixSettingsDropDown {
                    width: 260
                    labels: ["All Messages", "Mentions and Keywords", "Mute Notifications"]
                }
            }
        }

        SubsectionLabel {
            text: #(crate::i18n::tr("Mentions & Invitations")) i18n_text: "Mentions & Invitations"
        }

        user_mention_toggle := ToggleFlat {
            margin: Inset{left: 6.5, top: 4, bottom: 2}
            padding: Inset{left: 15}
            draw_bg +: { size: 21 }
            text: #(crate::i18n::tr("Notify when my display name or @user ID is mentioned")) i18n_text: "Notify when my display name or @user ID is mentioned"
            draw_text +: { text_style: mod.widgets.SETTINGS_BOLD_TEXT_STYLE {} }
        }

        room_mention_toggle := ToggleFlat {
            margin: Inset{left: 6.5, top: 4, bottom: 2}
            padding: Inset{left: 15}
            draw_bg +: { size: 21 }
            text: #(crate::i18n::tr("Notify on @room announcements")) i18n_text: "Notify on @room announcements"
            draw_text +: { text_style: mod.widgets.SETTINGS_BOLD_TEXT_STYLE {} }
        }

        invite_rule_toggle := ToggleFlat {
            margin: Inset{left: 6.5, top: 4, bottom: 4}
            padding: Inset{left: 15}
            draw_bg +: { size: 21 }
            text: #(crate::i18n::tr("Notify when invited to a room or space")) i18n_text: "Notify when invited to a room or space"
            draw_text +: { text_style: mod.widgets.SETTINGS_BOLD_TEXT_STYLE {} }
        }

        SubsectionLabel {
            text: #(crate::i18n::tr("Keyword Highlight & Push Rules")) i18n_text: "Keyword Highlight & Push Rules"
        }

        mod.widgets.SettingsSectionDescription {
            body: #(crate::i18n::tr("<ul><li>Messages containing any keyword below trigger a highlight notification across your rooms (stored in Matrix <code>m.push_rules</code> content rules).</li></ul>")) i18n_body: "<ul><li>Messages containing any keyword below trigger a highlight notification across your rooms (stored in Matrix <code>m.push_rules</code> content rules).</li></ul>"
        }

        View {
            width: Fill, height: Fit, flow: Right, spacing: 8, align: Align{y: 0.5}
            margin: Inset{left: 8, right: 8, top: 4, bottom: 4}
            keyword_input := RinxInput {
                width: Fill { max: 360 }
                empty_text: #(crate::i18n::tr("Enter a keyword (e.g. urgent, release, deploy)…")) i18n_empty_text: "Enter a keyword (e.g. urgent, release, deploy)…"
            }
            add_keyword_btn := RinxPrimaryButton {
                width: Fit
                padding: Inset{left: 14, right: 14, top: 0, bottom: 0}
                text: #(crate::i18n::tr("Add keyword")) i18n_text: "Add keyword"
            }
        }

        no_keywords_label := View {
            width: Fill, height: Fit
            Label {
                width: Fill, height: Fit
                margin: Inset{top: 6, bottom: 6, left: 12, right: 10}
                flow: Flow.Right{wrap: true}
                draw_text +: {
                    color: mod.widgets.RINX_MUTED
                    text_style: theme.font_regular { font_size: mod.widgets.RINX_FONT_MD }
                }
                text: #(crate::i18n::tr("No keyword push rules configured yet.")) i18n_text: "No keyword push rules configured yet."
            }
        }

        RoundedView {
            width: Fill, height: Fit
            margin: Inset{left: 8, right: 8, top: 2, bottom: 12}
            show_bg: true
            draw_bg +: {
                color: mod.widgets.RINX_SURFACE
                border_color: mod.widgets.RINX_BORDER_SUBTLE
                border_size: 1.0
                border_radius: mod.widgets.RINX_RADIUS_MD
            }
            keywords_list := FlatList {
                width: Fill
                height: Fit
                spacing: 0.0
                flow: Down
                grab_key_focus: false
                drag_scrolling: false
                scroll_bars: ScrollBars { show_scroll_x: false, show_scroll_y: false }
                keyword_entry := mod.widgets.KeywordRuleEntry {}
            }
        }
    }
}

#[derive(Script, ScriptHook, Widget)]
pub struct KeywordRuleEntry {
    #[deref]
    view: View,
    #[rust]
    keyword: Option<String>,
}

impl Widget for KeywordRuleEntry {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.view.handle_event(cx, event, scope);
        let Event::Actions(actions) = event else {
            return;
        };
        if let Some(ref kw) = self.keyword
            && self.view.button(cx, ids!(remove_keyword_button)).clicked(actions)
        {
            cx.action(RemoveKeywordAction(kw.clone()));
        }
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        if let Some(kw) = scope.props.get::<String>() {
            self.view.label(cx, ids!(keyword_label)).set_text(cx, kw);
            self.keyword = Some(kw.clone());
        }
        self.view.draw_walk(cx, scope, walk)
    }
}

#[derive(Script, ScriptHook, Widget)]
pub struct NotificationSettings {
    #[deref]
    view: View,
    #[rust]
    snapshot: PushRulesSnapshot,
    #[rust]
    busy: bool,
    #[rust]
    request: u64,
}

impl Widget for NotificationSettings {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.view.handle_event(cx, event, scope);
        let Event::Actions(actions) = event else {
            return;
        };

        for action in actions {
            if let Some(loaded) = action.downcast_ref::<PushRulesLoaded>()
                && loaded.pin.is_current()
                && loaded.request == self.request
            {
                self.busy = false;
                match &loaded.result {
                    Ok(snap) => {
                        self.snapshot = snap.clone();
                        self.set_status(cx, "");
                        self.apply_snapshot_to_controls(cx);
                    }
                    Err(err) => self.set_status(cx, err),
                }
            }
            if let Some(done) = action.downcast_ref::<PushRuleMutated>()
                && done.pin.is_current()
                && done.request == self.request
            {
                self.busy = false;
                self.snapshot = done.snapshot.clone();
                self.apply_snapshot_to_controls(cx);
                match &done.result {
                    Ok(msg) => {
                        self.set_status(cx, "");
                        enqueue_popup_notification(
                            crate::i18n::tr(msg).to_owned(),
                            PopupKind::Success,
                            Some(2.5),
                        );
                    }
                    Err(err) => {
                        self.set_status(cx, err);
                        enqueue_popup_notification(err.clone(), PopupKind::Error, Some(4.0));
                    }
                }
            }
            if let Some(RemoveKeywordAction(kw)) = action.downcast_ref::<RemoveKeywordAction>() {
                self.remove_keyword(cx, kw.clone());
            }
            if let Some(status) = action.downcast_ref::<crate::system_notifications::NotificationStatus>()
                && status.pin.is_current()
            {
                self.view
                    .label(cx, ids!(desktop_notif_status))
                    .set_text(cx, crate::i18n::tr(status.text));
            }
        }

        if let Some(app_state) = scope.data.get_mut::<AppState>() {
            if let Some(enabled) = self.view.check_box(cx, ids!(desktop_os_toggle)).changed(actions) {
                app_state.app_prefs.system_notifications = enabled;
                app_state.app_prefs.on_system_notifications_changed(cx);
                self.sync_os_controls(cx, &app_state.app_prefs);
            }
            if self.view.button(cx, ids!(test_desktop_notif_btn)).clicked(actions)
                && app_state.app_prefs.system_notifications
            {
                crate::system_notifications::request_permission_and_test();
            }
        }

        if self.view.button(cx, ids!(refresh_rules_btn)).clicked(actions) {
            self.refresh_from_server(cx);
            return;
        }
        if self.busy {
            return;
        }

        if let Some(account_enabled) = self.view.check_box(cx, ids!(account_push_toggle)).changed(actions) {
            let master_rule = master_rule_enabled_from_account_push(account_enabled);
            self.mutate_rules(cx, "Notification rules updated.", move |client| async move {
                client
                    .notification_settings()
                    .await
                    .set_push_rule_enabled(RuleKind::Override, PredefinedOverrideRuleId::Master, master_rule)
                    .await
                    .map_err(|e| e.to_string())
            });
            return;
        }
        if let Some(idx) = self.view.drop_down(cx, ids!(dm_default_dropdown)).selected(actions) {
            let mode = dropdown_index_to_mode(idx);
            self.mutate_rules(cx, "Direct message notifications updated.", move |client| async move {
                let ns = client.notification_settings().await;
                ns.set_default_room_notification_mode(IsEncrypted::Yes, IsOneToOne::Yes, mode)
                    .await
                    .map_err(|e| e.to_string())?;
                ns.set_default_room_notification_mode(IsEncrypted::No, IsOneToOne::Yes, mode)
                    .await
                    .map_err(|e| e.to_string())
            });
            return;
        }
        if let Some(idx) = self.view.drop_down(cx, ids!(group_default_dropdown)).selected(actions) {
            let mode = dropdown_index_to_mode(idx);
            self.mutate_rules(cx, "Group notification defaults updated.", move |client| async move {
                let ns = client.notification_settings().await;
                ns.set_default_room_notification_mode(IsEncrypted::Yes, IsOneToOne::No, mode)
                    .await
                    .map_err(|e| e.to_string())?;
                ns.set_default_room_notification_mode(IsEncrypted::No, IsOneToOne::No, mode)
                    .await
                    .map_err(|e| e.to_string())
            });
            return;
        }
        if let Some(enabled) = self.view.check_box(cx, ids!(user_mention_toggle)).changed(actions) {
            self.mutate_rules(cx, "Mention notification rule updated.", move |client| async move {
                let ns = client.notification_settings().await;
                set_push_rules_enabled(&ns, &user_mention_rule_ids(), enabled).await
            });
            return;
        }
        if let Some(enabled) = self.view.check_box(cx, ids!(room_mention_toggle)).changed(actions) {
            self.mutate_rules(cx, "@room notification rule updated.", move |client| async move {
                let ns = client.notification_settings().await;
                set_push_rules_enabled(&ns, &room_mention_rule_ids(), enabled).await
            });
            return;
        }
        if let Some(enabled) = self.view.check_box(cx, ids!(invite_rule_toggle)).changed(actions) {
            self.mutate_rules(cx, "Invitation notification rule updated.", move |client| async move {
                client
                    .notification_settings()
                    .await
                    .set_push_rule_enabled(RuleKind::Override, PredefinedOverrideRuleId::InviteForMe, enabled)
                    .await
                    .map_err(|e| e.to_string())
            });
            return;
        }

        let submitted = self
            .view
            .text_input(cx, ids!(keyword_input))
            .returned(actions)
            .map(|(text, _)| text);
        let clicked_add = self.view.button(cx, ids!(add_keyword_btn)).clicked(actions);
        if clicked_add || submitted.is_some() {
            let raw = submitted.unwrap_or_else(|| self.view.text_input(cx, ids!(keyword_input)).text());
            if let Some(kw) = normalize_keyword(&raw) {
                self.view.text_input(cx, ids!(keyword_input)).set_text(cx, "");
                self.mutate_rules(cx, "Keyword push rule added.", move |client| async move {
                    client
                        .notification_settings()
                        .await
                        .add_keyword(kw)
                        .await
                        .map_err(|e| e.to_string())
                });
            }
        }
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        self.view
            .view(cx, ids!(no_keywords_label))
            .set_visible(cx, self.snapshot.keywords.is_empty());

        while let Some(subview) = self.view.draw_walk(cx, scope, walk).step() {
            let flat_list_ref = subview.as_flat_list();
            let Some(mut list) = flat_list_ref.borrow_mut() else {
                continue;
            };
            for kw in &self.snapshot.keywords {
                if let Some(item) = list.item(cx, LiveId::from_str(kw), id!(keyword_entry)) {
                    item.draw_all(cx, &mut Scope::with_props(kw));
                }
            }
            list.items.retain_visible();
        }
        DrawStep::done()
    }
}

impl NotificationSettings {
    fn set_status(&self, cx: &mut Cx, text: &str) {
        let label = self.view.label(cx, ids!(push_status_label));
        label.set_visible(cx, !text.is_empty());
        label.set_text(cx, text);
    }

    fn sync_os_controls(&self, cx: &mut Cx, prefs: &crate::settings::app_preferences::AppPreferences) {
        self.view
            .check_box(cx, ids!(desktop_os_toggle))
            .set_active(cx, prefs.system_notifications, Animate::No);
        self.view
            .button(cx, ids!(test_desktop_notif_btn))
            .set_enabled(cx, prefs.system_notifications);
        self.view
            .label(cx, ids!(desktop_notif_status))
            .set_text(cx, crate::i18n::tr(crate::system_notifications::status()));
    }

    fn apply_snapshot_to_controls(&mut self, cx: &mut Cx) {
        let labels = vec![
            crate::i18n::tr("All Messages").to_owned(),
            crate::i18n::tr("Mentions and Keywords").to_owned(),
            crate::i18n::tr("Mute Notifications").to_owned(),
        ];
        let dm_dd = self.view.drop_down(cx, ids!(dm_default_dropdown));
        dm_dd.set_labels(cx, labels.clone());
        dm_dd.set_selected_item(cx, mode_to_dropdown_index(self.snapshot.dm_mode));

        let grp_dd = self.view.drop_down(cx, ids!(group_default_dropdown));
        grp_dd.set_labels(cx, labels);
        grp_dd.set_selected_item(cx, mode_to_dropdown_index(self.snapshot.group_mode));

        self.view
            .check_box(cx, ids!(account_push_toggle))
            .set_active(cx, self.snapshot.account_push_enabled, Animate::No);
        self.view
            .check_box(cx, ids!(user_mention_toggle))
            .set_active(cx, self.snapshot.user_mentions_enabled, Animate::No);
        self.view
            .check_box(cx, ids!(room_mention_toggle))
            .set_active(cx, self.snapshot.room_mentions_enabled, Animate::No);
        self.view
            .check_box(cx, ids!(invite_rule_toggle))
            .set_active(cx, self.snapshot.invites_enabled, Animate::No);
        self.view.redraw(cx);
    }

    pub fn restore_after_reapply(
        &mut self,
        cx: &mut Cx,
        prefs: &crate::settings::app_preferences::AppPreferences,
    ) {
        self.sync_os_controls(cx, prefs);
        self.apply_snapshot_to_controls(cx);
    }

    pub fn refresh_from_server(&mut self, cx: &mut Cx) {
        let Some(client) = get_client() else {
            self.busy = false;
            return;
        };
        let Some(pin) = SessionPin::capture(&client) else {
            self.busy = false;
            return;
        };
        self.request = next_request();
        let request = self.request;
        self.busy = true;
        spawn_async_task(async move {
            let snap = read_snapshot(&client).await;
            Cx::post_action(PushRulesLoaded {
                pin,
                request,
                result: Ok(snap),
            });
        });
        self.view.redraw(cx);
    }

    fn remove_keyword(&mut self, cx: &mut Cx, kw: String) {
        if self.busy {
            return;
        }
        self.mutate_rules(cx, "Keyword push rule removed.", move |client| async move {
            client
                .notification_settings()
                .await
                .remove_keyword(&kw)
                .await
                .map_err(|e| e.to_string())
        });
    }

    fn mutate_rules<F, Fut>(&mut self, cx: &mut Cx, ok_message: &'static str, op: F)
    where
        F: FnOnce(Client) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<(), String>> + Send + 'static,
    {
        let Some(client) = get_client() else {
            self.busy = false;
            self.apply_snapshot_to_controls(cx);
            return;
        };
        let Some(pin) = SessionPin::capture(&client) else {
            self.busy = false;
            self.apply_snapshot_to_controls(cx);
            return;
        };
        self.request = next_request();
        let request = self.request;
        self.busy = true;
        spawn_async_task(async move {
            let op_result = op(client.clone()).await;
            // Always re-read server snapshot, even on partial mutation failure,
            // so the UI reflects the true server push-rule state.
            let snapshot = read_snapshot(&client).await;
            let result = op_result.map(|()| ok_message.to_owned());
            Cx::post_action(PushRuleMutated {
                pin,
                request,
                snapshot,
                result,
            });
        });
        self.view.redraw(cx);
    }
}

impl NotificationSettingsRef {
    pub fn populate(&self, cx: &mut Cx, prefs: &crate::settings::app_preferences::AppPreferences) {
        let Some(mut inner) = self.borrow_mut() else {
            return;
        };
        inner.busy = false;
        inner.sync_os_controls(cx, prefs);
        inner.apply_snapshot_to_controls(cx);
        inner.refresh_from_server(cx);
    }

    pub fn restore_after_reapply(
        &self,
        cx: &mut Cx,
        prefs: &crate::settings::app_preferences::AppPreferences,
    ) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.restore_after_reapply(cx, prefs);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn master_push_rule_inverts_cleanly_per_matrix_spec() {
        // When `.m.rule.master` is enabled on the server, all notifications are silenced.
        assert!(!account_push_enabled_from_master_rule(true));
        assert!(account_push_enabled_from_master_rule(false));
        assert!(!master_rule_enabled_from_account_push(true));
        assert!(master_rule_enabled_from_account_push(false));
    }

    #[test]
    fn room_notification_mode_dropdown_indices_roundtrip_and_keywords_normalize() {
        assert_eq!(mode_to_dropdown_index(RoomNotificationMode::AllMessages), 0);
        assert_eq!(mode_to_dropdown_index(RoomNotificationMode::MentionsAndKeywordsOnly), 1);
        assert_eq!(mode_to_dropdown_index(RoomNotificationMode::Mute), 2);
        assert_eq!(dropdown_index_to_mode(0), RoomNotificationMode::AllMessages);
        assert_eq!(dropdown_index_to_mode(1), RoomNotificationMode::MentionsAndKeywordsOnly);
        assert_eq!(dropdown_index_to_mode(2), RoomNotificationMode::Mute);
        assert_eq!(normalize_keyword("  deploy  ").as_deref(), Some("deploy"));
        assert!(normalize_keyword("   ").is_none());
    }
}
