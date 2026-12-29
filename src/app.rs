//! The top-level application content.
//!
//! See `handle_startup()` for the first code that runs on app startup.

use crate::hagency::work_review::{WorkReviewAction,WorkReviewWidgetRefExt};
use crate::settings::device_sessions::DeviceSessionsWidgetRefExt;
use crate::home::reaction_picker::{ReactionPickerAction, ReactionPickerWidgetRefExt};
use crate::moderation_modal::{ModerationModalAction, ModerationModalWidgetRefExt};
#[cfg(feature = "agent_chat")]
use crate::agent_chat::approval_inbox::{ApprovalInboxAction, ApprovalInboxWidgetRefExt};
use crate::agent_access::{AgentAccessAction, AgentAccessPanelWidgetRefExt};
use std::{
    cell::RefCell,
    collections::{hash_map::DefaultHasher, HashMap},
    hash::{Hash, Hasher},
    time::Duration,
};
use makepad_widgets::*;
use crate::matrix_links::Controller as MatrixLinkController;
use matrix_sdk::{RoomState, ruma::{OwnedEventId, OwnedRoomId, OwnedUserId, RoomId}};
use serde::{Deserialize, Serialize};
use crate::{
    block_user_modal::{BlockUserModalAction, BlockUserModalWidgetRefExt},
    avatar_cache::clear_avatar_cache, room_preview_cache::clear_room_preview_cache, home::{
        account_menu::{AccountMenuAction, AccountMenuWidgetRefExt},
        event_source_modal::{EventSourceModalAction, EventSourceModalWidgetRefExt}, invite_modal::{InviteModalAction, InviteModalWidgetRefExt}, main_desktop_ui::MainDesktopUiAction, navigation_tab_bar::{NavigationBarAction, SelectedTab}, new_message_context_menu::NewMessageContextMenuWidgetRefExt, room_context_menu::RoomContextMenuWidgetRefExt, room_screen::{InviteAction, MessageAction, clear_timeline_states, invalidate_single_timeline_state}, rooms_list::{RoomsListAction, RoomsListRef, RoomsListUpdate, clear_all_invited_rooms, enqueue_rooms_list_update}
    }, join_leave_room_modal::{
        JoinLeaveModalKind, JoinLeaveRoomModalAction, JoinLeaveRoomModalWidgetRefExt
    }, login::login_screen::{LoginAction, LoginScreenWidgetRefExt}, logout::logout_confirm_modal::{LogoutAction, LogoutConfirmModalAction, LogoutConfirmModalWidgetRefExt}, persistence, profile::user_profile_cache::clear_user_profile_cache, room::BasicRoomDetails, settings::app_preferences::{AppPreferences, UiZoom}, shared::{confirmation_modal::{ConfirmationModalContent, ConfirmationModalWidgetRefExt}, context_menu::{ContextMenuClosed, menu_position_margin}, image_viewer::{ImageViewerAction, ImageViewerWidgetRefExt, LoadState}, popup_list::{PopupKind, enqueue_popup_notification}}, sliding_sync::{DirectMessageRoomAction, MatrixRequest, TimelineKind, current_user_id, submit_async_request}, utils::RoomNameId, verification::{VerificationAction, ScopedVerificationAction}, verification_modal::{
        VerificationModalAction,
        VerificationModalWidgetRefExt,
    }
};
use crate::shared::file_upload_modal::{FileUploadModalWidgetRefExt, FileUploadModalAction};
use crate::home::call_window::CallMiniPanelWidgetRefExt;
use crate::shared::web_browser::{ReaderDismiss, WebBrowserAction, WebBrowserWidgetRefExt};
use crate::shared::web_browser_window::WebBrowserWindowHostWidgetRefExt;
#[cfg(feature = "agent_chat")]
use crate::agent_chat::ops::ui::{AgentOpsAction, AgentOpsPanelWidgetRefExt};
use crate::moments::ui::{MomentsAction, MomentsPanelWidgetRefExt};
use crate::octoscript_apps::{MiniAppsAction, MiniAppsPanelWidgetRefExt};
use crate::miniapps::window::MiniAppsWindowHostWidgetRefExt;
use crate::miniapps::side::MiniAppsSideRegionWidgetRefExt;
use crate::hagency::ui::{HagencyAction, HagencyPanelWidgetRefExt};
use crate::settings::theme_studio::{ThemeStudioAction, ThemeStudioWidgetRefExt};
use crate::article_app::{ArticleAction, ArticlePanelWidgetRefExt};
use crate::mini_app::{MiniAppAction, MiniAppPanelWidgetRefExt};
use crate::forwarding::{ForwardAction, ForwardPanelWidgetRefExt};
use crate::home::caption_menu::CaptionMenuWidgetRefExt;
use crate::home::caption_new_tab_popover::{CaptionNewTabAction, CaptionNewTabPopoverWidgetRefExt};
use crate::home::caption_tabs::{CaptionTabBarAction, CaptionTabBarWidgetRefExt, CaptionTabsSnapshot};
use crate::home::sidebar_action_menu::{SidebarMenuAction, SidebarActionMenuWidgetRefExt};
use crate::shared::navigation_bar_button::NavigationBarButtonWidgetRefExt;
use crate::home::room_history::{RoomHistoryAction, RoomHistoryPanelWidgetRefExt};
use crate::home::space_management::{SpaceManagementAction, SpaceManagementPanelWidgetRefExt};

/// Longest wait for a saved session before sign-in is shown anyway.
const RESTORING_SESSION_MAX_SECS: f64 = 20.0;

/// The app's content without a window, so an OctoSense host can seat it in its
/// own pane (`crate::module`). The standalone window's body holds the same widget.
mod embedded_content {
    use makepad_widgets::*;
    script_mod! {
        use mod.prelude.widgets.*
        use mod.widgets.*

        mod.widgets.RinxContent = View {
            width: Fill, height: Fill
            flow: Overlay
            overlay_container := mod.widgets.RinxOverlay {}
            login_screen_view := View {
                login_screen := LoginScreen {}
            }
            // Shown instead of sign-in while a saved session is restored.
            restoring_view := SolidView {
                visible: false
                width: Fill, height: Fill
                align: Align{x: 0.5, y: 0.5}
                show_bg: true
                draw_bg +: { color: (COLOR_SECONDARY) }
                restoring_spinner := PacedLoadingSpinner {
                    width: 28, height: 28
                    draw_bg.color: (COLOR_ACTIVE_PRIMARY)
                }
            }
            PopupList {}
            app_tooltip := CalloutTooltip {}
            // The avatar hover card: no scrim, so it never blocks the UI under it.
            avatar_hover_card := AvatarHoverCard {}
        }
    }
}

mod account_overlay {
    use makepad_widgets::*;
    use crate::octoscript_apps::MiniAppsPanelWidgetRefExt;
    use crate::{LivePtr, widget_ref_from_live_ptr};

    const MODAL_CAPTION_PADDING: f64 = if cfg!(target_os = "macos") { 32.0 } else { 0.0 };

    /// Lazily instantiates a heavy overlay `Modal` only when first opened.
    /// Until instantiated, it occupies zero layout space, allocates no panel
    /// subtrees, and skips every event and draw pass in O(1).
    #[derive(Script, WidgetRef, WidgetSet, WidgetRegister)]
    pub struct LazyModalSlot {
        #[uid] uid: WidgetUid,
        #[live] template: Option<LivePtr>,
        #[rust] modal_id: LiveId,
        #[rust] modal: WidgetRef,
    }

    impl ScriptHook for LazyModalSlot {
        fn on_after_apply(
            &mut self,
            vm: &mut ScriptVm,
            apply: &Apply,
            scope: &mut Scope,
            _value: ScriptValue,
        ) {
            if apply.is_reload()
                && !self.modal.is_empty()
                && let Some(template) = self.template
            {
                self.modal.script_apply(vm, apply, scope, template);
            }
        }
    }

    impl LazyModalSlot {
        pub fn is_instantiated(&self) -> bool {
            !self.modal.is_empty()
        }

        pub fn is_open(&self) -> bool {
            !self.modal.is_empty() && self.modal.as_modal().is_open()
        }
    }

    impl WidgetNode for LazyModalSlot {
        fn widget_uid(&self) -> WidgetUid { self.uid }
        fn walk(&mut self, _cx: &mut Cx) -> Walk { Walk::empty() }
        fn area(&self) -> Area {
            if self.modal.is_empty() { Area::Empty } else { self.modal.area() }
        }
        fn redraw(&mut self, cx: &mut Cx) {
            if !self.modal.is_empty() {
                self.modal.redraw(cx);
            }
        }
        fn visible(&self) -> bool {
            !self.modal.is_empty() && self.modal.visible()
        }
        fn set_visible(&mut self, cx: &mut Cx, visible: bool) {
            if !self.modal.is_empty() {
                self.modal.set_visible(cx, visible);
            }
        }
        fn children(&self, visit: &mut dyn FnMut(LiveId, WidgetRef)) {
            if !self.modal.is_empty() {
                visit(self.modal_id, self.modal.clone());
            }
        }
        fn find_widgets_from_point(&self, cx: &Cx, point: DVec2, found: &mut dyn FnMut(&WidgetRef)) {
            if !self.modal.is_empty() {
                self.modal.find_widgets_from_point(cx, point, found);
            }
        }
        fn selection_text_len(&self) -> usize {
            if self.modal.is_empty() { 0 } else { self.modal.selection_text_len() }
        }
        fn selection_point_to_char_index(&self, cx: &Cx, abs: DVec2) -> Option<usize> {
            if self.modal.is_empty() { None } else { self.modal.selection_point_to_char_index(cx, abs) }
        }
        fn selection_set(&mut self, anchor: usize, cursor: usize) {
            if !self.modal.is_empty() { self.modal.selection_set(anchor, cursor); }
        }
        fn selection_clear(&mut self) {
            if !self.modal.is_empty() { self.modal.selection_clear(); }
        }
        fn selection_select_all(&mut self) {
            if !self.modal.is_empty() { self.modal.selection_select_all(); }
        }
        fn selection_get_text_for_range(&self, start: usize, end: usize) -> String {
            if self.modal.is_empty() { String::new() } else { self.modal.selection_get_text_for_range(start, end) }
        }
        fn selection_get_full_text(&self) -> String {
            if self.modal.is_empty() { String::new() } else { self.modal.selection_get_full_text() }
        }
    }

    impl Widget for LazyModalSlot {
        fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
            if !self.modal.is_empty() {
                self.modal.handle_event(cx, event, scope);
            }
        }

        fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
            if self.modal.is_empty() {
                DrawStep::done()
            } else {
                self.modal.draw_walk(cx, scope, walk)
            }
        }

        fn is_interactive(&self) -> bool { false }
    }

    impl LazyModalSlotRef {
        pub fn is_instantiated(&self) -> bool {
            self.borrow().is_some_and(|inner| inner.is_instantiated())
        }

        pub fn modal_if_instantiated(&self) -> Option<ModalRef> {
            self.borrow().and_then(|inner| {
                (!inner.modal.is_empty()).then(|| inner.modal.as_modal())
            })
        }

        pub fn ensure(&self, cx: &mut Cx, modal_id: LiveId) -> ModalRef {
            let Some(mut inner) = self.borrow_mut() else {
                return ModalRef::default();
            };
            if inner.modal.is_empty() {
                inner.modal_id = modal_id;
                inner.modal = widget_ref_from_live_ptr(cx, inner.template);
                let uid = inner.uid;
                let modal = inner.modal.clone();
                drop(inner);
                cx.widget_tree_mark_dirty(uid);
                cx.widget_tree_insert_child_deep(uid, modal_id, modal.clone());
                return modal.as_modal();
            }
            inner.modal.as_modal()
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum OverlayChildKind {
        HomeScreen,
        LazySlot,
        Modal,
        Other,
    }

    #[derive(Script, Widget)]
    pub struct AccountOverlay {
        #[deref] view: View,
        #[rust] child_kinds: Vec<OverlayChildKind>,
        #[cfg(test)]
        #[rust] pruned_modal_dispatches: usize,
    }

    impl ScriptHook for AccountOverlay {
        fn on_after_apply(
            &mut self,
            _vm: &mut ScriptVm,
            _apply: &Apply,
            _scope: &mut Scope,
            _value: ScriptValue,
        ) {
            self.child_kinds.clear();
        }
    }

    #[cfg(test)]
    impl AccountOverlay {
        pub(super) fn pruned_modal_dispatches(&self) -> usize {
            self.pruned_modal_dispatches
        }

        pub(super) fn modal_slot_counts(&mut self) -> (usize, usize) {
            self.ensure_child_kinds();
            let lazy = self
                .child_kinds
                .iter()
                .filter(|k| matches!(k, OverlayChildKind::LazySlot))
                .count();
            let eager = self
                .child_kinds
                .iter()
                .filter(|k| matches!(k, OverlayChildKind::Modal))
                .count();
            (lazy, eager)
        }
    }

    impl AccountOverlay {
        fn ensure_child_kinds(&mut self) {
            if self.child_kinds.len() == self.view.children.len() {
                return;
            }
            self.child_kinds.clear();
            self.child_kinds.reserve(self.view.children.len());
            for (id, child) in &self.view.children {
                let kind = if *id == id!(home_screen_view) {
                    OverlayChildKind::HomeScreen
                } else if child.borrow::<LazyModalSlot>().is_some() {
                    OverlayChildKind::LazySlot
                } else if child.borrow::<Modal>().is_some() {
                    OverlayChildKind::Modal
                } else {
                    OverlayChildKind::Other
                };
                self.child_kinds.push(kind);
            }
        }
    }

    impl Widget for AccountOverlay {
        fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
            // Keep the signed-out workspace from reacting to anything but
            // teardown. A hidden View below still drops actions (Makepad holds
            // them for hidden subtrees), so widgets there may never see
            // ClearAppState: session state must be cleared by
            // `clear_session_ui`, which replaces this whole subtree.
            let clearing = matches!(event, Event::Actions(actions) if actions.iter().any(|action|
                matches!(action.downcast_ref(), Some(super::LogoutAction::ClearAppState { .. }))));
            if !(self.view.visible() || clearing) {
                return;
            }
            // Only prune closed modals and uninstantiated lazy slots on background
            // Signal / Timer wakeups. All pointer, scroll, keyboard, NextFrame,
            // BackPressed, LiveEdit, and Actions events must run `View::handle_event`
            // so `EventOrder::Up` dispatches in reverse Z-order (topmost overlay
            // menus/modals before `home_screen_view` underneath) and closing modals
            // finish `tick_fade` and `release_orphaned_scroll_blocks`.
            if !matches!(event, Event::Signal | Event::Timer(_)) {
                self.view.handle_event(cx, event, scope);
                return;
            }
            self.ensure_child_kinds();
            let children_len = self.view.children.len();
            for idx in (0..children_len).rev() {
                let should_dispatch = match self.child_kinds[idx] {
                    OverlayChildKind::HomeScreen => true,
                    OverlayChildKind::LazySlot => self.view.children[idx]
                        .1
                        .borrow::<LazyModalSlot>()
                        .is_some_and(|slot| slot.is_open()),
                    OverlayChildKind::Modal => self.view.children[idx]
                        .1
                        .borrow::<Modal>()
                        .is_some_and(|modal| modal.is_open()),
                    OverlayChildKind::Other => self.view.children[idx].1.visible(),
                };
                if !should_dispatch {
                    // A closed `octoscript_apps_modal` can hold a parked ~64 MB Splash
                    // isolate with an idle-TTL reclaim timer; deliver Timer/Signal
                    // directly to its `MiniAppsPanel` content so it reclaims on expiry.
                    if self.view.children[idx].0 == id!(octoscript_apps_modal) {
                        let panel = self.view.children[idx]
                            .1
                            .mini_apps_panel(cx, ids!(content));
                        if panel.needs_background_events() {
                            panel.handle_event(cx, event, scope);
                            continue;
                        }
                    }
                    #[cfg(test)]
                    {
                        self.pruned_modal_dispatches += 1;
                    }
                    continue;
                }
                let child = self.view.children[idx].1.clone();
                child.handle_event(cx, event, scope);
            }
        }

        fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
            self.view.draw_walk(cx, scope, walk)
        }
    }

    script_mod! {
        use mod.prelude.widgets.*
        use mod.widgets.*

        mod.widgets.LazyModalSlot = #(LazyModalSlot::register_widget(vm)) {}
        let LazyModalSlot = mod.widgets.LazyModalSlot;

        mod.widgets.RinxOverlay = #(AccountOverlay::register_widget(vm)) {
                ..mod.widgets.View
                width: Fill, height: Fill,
                flow: Overlay,

                home_screen_view := View {
                    visible: false
                    home_screen := HomeScreen {}
                }
                join_leave_slot := LazyModalSlot {
                    template: Modal {
                        content := JoinLeaveRoomModal {}
                    }
                }
                work_review_slot := LazyModalSlot {
                    template: Modal {can_dismiss:false content := WorkReview {}}
                }
                image_viewer_slot := LazyModalSlot {
                    template: Modal {
                        content := ImageViewer {}
                    }
                }
                theme_studio_slot := LazyModalSlot {
                    template: Modal {can_dismiss: false content := ThemeStudio {}}
                }
                web_browser_slot := LazyModalSlot {
                    template: Modal {can_dismiss: false content := WebBrowser {}}
                }
                call_slot := LazyModalSlot {
                    template: Modal {
                        can_dismiss: false
                        content := CallMiniPanel {
                            padding: Inset{top: mod.widgets.SAFE_INSET_PAD_TOP bottom: mod.widgets.SAFE_INSET_PAD_BOTTOM}
                        }
                    }
                }
                
                // The popup that lets the user select users to mention, rooms to link,
                // or a slash command to run (via kbd triggers like '@', '#', '/').
                mention_popup := MentionablePopup { }

                // Context menus should be shown in front of other UI elements,
                // but behind verification modals.
                new_message_context_menu := NewMessageContextMenu { }
                moderation_slot := LazyModalSlot {
                    template: Modal {can_dismiss: false content := ModerationModal {}}
                }
                reaction_picker_slot := LazyModalSlot {
                    template: Modal {can_dismiss: false content := ReactionPicker {}}
                }
                room_context_menu := RoomContextMenu { }
                sidebar_action_menu := SidebarActionMenu {}
                caption_menu := CaptionMenu {}
                caption_new_tab_popover := CaptionNewTabPopover {}

                // The account menu popup, anchored at the desktop rail's
                // bottom-left button. Same self-positioning overlay pattern.
                account_menu := AccountMenu { }

                // A modal to confirm sending out an invite to a room.
                invite_confirmation_slot := LazyModalSlot {
                    template: Modal {
                        content := PositiveConfirmationModal {
                            buttons_view +: { accept_button +: {
                                draw_icon +: { svg: (ICON_INVITE) }
                                icon_walk: Walk{width: 16, height: 16, margin: 0 }
                            } }
                        }
                    }
                }

                // Show the logout confirmation modal.
                logout_confirm_slot := LazyModalSlot {
                    template: Modal {
                        content := LogoutConfirmModal {}
                    }
                }

                // Show the event source modal (View Source for messages).
                event_source_slot := LazyModalSlot {
                    template: Modal {
                        content := EventSourceModal {}
                    }
                }

                // Show incoming verification requests in front of the aforementioned UI elements.
                verification_slot := LazyModalSlot {
                    template: Modal {
                        can_dismiss: false,
                        content := VerificationModal {}
                    }
                }
                tsp_verification_slot := LazyModalSlot {
                    template: Modal {
                        content := TspVerificationModal {}
                    }
                }

                approval_inbox_slot := LazyModalSlot {
                    template: Modal {can_dismiss: false content := ApprovalInbox {}}
                }
                agent_access_slot := LazyModalSlot {
                    template: Modal {can_dismiss: false content := AgentAccessPanel {}}
                }
                space_management_slot := LazyModalSlot {
                    template: Modal {can_dismiss: false content := SpaceManagementPanel {}}
                }
                new_room_slot := LazyModalSlot {
                    template: Modal {can_dismiss: false content := NewRoomDialog {}}
                }
                hagency_management_slot := LazyModalSlot {
                    template: Modal {can_dismiss: false content := SolidView {
                        width: Fill height: Fill flow: Down
                        padding: Inset{top: mod.widgets.SAFE_INSET_PAD_TOP + #(MODAL_CAPTION_PADDING) left: mod.widgets.SAFE_INSET_PAD_LEFT right: mod.widgets.SAFE_INSET_PAD_RIGHT bottom: mod.widgets.SAFE_INSET_PAD_BOTTOM}
                        draw_bg +: {color: instance(mod.widgets.RINX_PAGE)}
                        close := RinxBackButton {margin: Inset{left: 16 top: 8}}
                        management := HagencyPanel {}
                    }}
                }

                // Creation completion can open an invitation without closing
                // the wizard. Draw it after its parent so it owns pointer hits.
                invite_slot := LazyModalSlot {
                    template: Modal {
                        content := InviteModal {}
                    }
                }

                // A generic modal to confirm any positive action.
                positive_confirmation_slot := LazyModalSlot {
                    template: Modal {
                        content := PositiveConfirmationModal {}
                    }
                }

                // A modal to confirm any deletion/removal action.
                delete_confirmation_slot := LazyModalSlot {
                    template: Modal {
                        content := NegativeConfirmationModal {}
                    }
                }

                // A modal to confirm blocking or unblocking a user.
                block_user_slot := LazyModalSlot {
                    template: Modal {
                        content := BlockUserModal {}
                    }
                }

                // A modal to preview and confirm file uploads.
                file_upload_slot := LazyModalSlot {
                    template: Modal {
                        content := FileUploadModal {}
                    }
                }

                article_app_slot := LazyModalSlot {
                    template: Modal {can_dismiss: false content := ArticlePanel {}}
                }
                octoscript_apps_modal := Modal {can_dismiss: false content := MiniAppsPanel {
                    modal_host: true
                    panel_chrome +: {
                        padding: Inset{
                            top: mod.widgets.SAFE_INSET_PAD_TOP + #(MODAL_CAPTION_PADDING) + 6
                            right: mod.widgets.SAFE_INSET_PAD_RIGHT + 20
                            bottom: mod.widgets.SAFE_INSET_PAD_BOTTOM + 12
                            left: mod.widgets.SAFE_INSET_PAD_LEFT + 20
                        }
                    }
                }}
                // The assistant's read and send requests: answered only here.
                assistant_sheet_slot := LazyModalSlot {
                    template: Modal {can_dismiss: false content := AssistantSheet {}}
                }
                mini_app_slot := LazyModalSlot {
                    template: Modal {
                        can_dismiss: false
                        content := MiniAppPanel {}
                    }
                }
                forward_slot := LazyModalSlot {
                    template: Modal {
                        can_dismiss: false
                        content := ForwardPanel {}
                    }
                }
                agent_ops_slot := LazyModalSlot {
                    template: Modal {can_dismiss: false content := AgentOpsPanel {}}
                }
                moments_slot := LazyModalSlot {
                    template: Modal {can_dismiss: false content := MomentsPanel {}}
                }
                room_history_slot := LazyModalSlot {
                    template: Modal {
                        can_dismiss: false
                        content := RoomHistoryPanel {
                            width: Fill { max: 640 }
                            height: Fill { max: 680 }
                            margin: Inset{top: 36, bottom: 24, left: 20, right: 20}
                            padding: Inset{top: 8, left: 2, right: 2, bottom: 12}
                            draw_bg +: {
                                border_color: mod.widgets.RINX_BORDER_OVERLAY
                                border_size: 1.0
                                border_radius: mod.widgets.RINX_RADIUS_LG
                            }
                        }
                    }
                }
                create_poll_slot := LazyModalSlot {
                    template: Modal {
                        content := CreatePollModal {}
                    }
                }

                // Last, so it opens above the mini-app panel whose buttons open it.
                create_agent_slot := LazyModalSlot {
                    template: Modal {can_dismiss: false content := CreateAgentDialog {}}
                }
        }
    }
}

use account_overlay::LazyModalSlotWidgetRefExt;

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    load_all_resources() do #(App::script_component(vm)) {
        ui: Root {
            // Not a window itself: builds the separate Moments window on demand.
            moments_window_host := MomentsWindowHost {}
            // Likewise the article editor's window.
            article_window_host := ArticleWindowHost {}
            web_browser_window_host := WebBrowserWindowHost {}
            mini_apps_window_host := MiniAppsWindowHost {}
            space_management_window_host := SpaceManagementWindowHost {}
            settings_window_host := SettingsWindowHost {}
            call_window_host := CallWindowHost {}

            main_window := Window {
                window.inner_size: vec2(1280, 800)
                window.title: "Hagency"
                window.caption_bar_height_override: 36.0
                pass +: {clear_color: mod.widgets.RINX_PAGE}
                caption_bar +: {
                    draw_bg +: {color: instance(mod.widgets.RINX_PAGE)}
                    caption_label +: {
                        flow: Overlay
                        align: Align{x: 0.0, y: 0.5}
                        caption_left_controls := View {
                            visible: false
                            width: Fit, height: Fill
                            flow: Right
                            align: Align{x: 0.0, y: 0.5}
                            padding: Inset{left: 6, right: 4}
                            spacing: 4

                            caption_window_gap := View {
                                visible: false
                                width: 74, height: Fit
                            }
                            caption_sidebar_toggle := mod.widgets.RinxCaptionIconButton {
                                tooltip_text: #(crate::i18n::tr("Collapse sidebar"))
                                icon +: { draw_icon +: { svg: mod.widgets.ICON_PANEL_LEFT_OPEN } }
                            }
                            caption_menu_button := mod.widgets.RinxCaptionIconButton {
                                tooltip_text: #(crate::i18n::tr("Menu"))
                                icon +: { draw_icon +: { svg: mod.widgets.ICON_HAMBURGER_MENU } }
                            }
                            caption_tab_bar := mod.widgets.CaptionTabBar {}
                        }
                        label +: {
                            draw_text +: { color: mod.widgets.RINX_INK }
                            text: "Hagency"
                        }
                    }
                }

                body +: {
                    show_bg: true
                    draw_bg +: {color: instance(mod.widgets.RINX_PAGE)}
                    // Only the top part of safe area inset padding is applied here,
                    // since we don't have any bar or anything on the top.
                    // The other sides are handled by widgets that might draw in those areas,
                    // like the NavigationTabBar or room screen content.
                    padding: Inset{
                        top: (mod.widgets.SAFE_INSET_PAD_TOP),
                        bottom: 0,
                        left: 0,
                        right: 0,
                    }
                    // Reflow the content above the IME so the stack header stays in place.
                    keyboard_resize: true

                    content := RinxContent {}
                } // end of body
            }
        }
    }
}

// iOS 18+ / 27 ships `PingFangUI.ttc` with proprietary `hvgl` outlines that
// `ttf-parser` cannot extract on iOS (`makepad_font_core`'s CoreText outline
// extractor is macOS-only), and HarmonyOS NEXT runs without desktop fontconfig,
// so bundle `FontSet::International` on both iOS and OpenHarmony to ensure
// Latin (`IBMPlexSans`), Chinese (`LXGWWenKai`), and Emoji (`NotoColorEmoji`) render cleanly.
#[cfg(all(feature = "standalone", any(target_os = "ios", target_env = "ohos")))]
app_main!(App, font_set: International);
#[cfg(all(feature = "standalone", not(any(target_os = "ios", target_env = "ohos"))))]
app_main!(App);

#[derive(Script)]
pub struct App {
    #[rust] matrix_link_navigation: MatrixLinkController,
    #[live] ui: WidgetRef,
    #[rust] ui_session: Option<crate::matrix_context::SessionPin>,
    /// Hosted inside OctoSense: `ui` is the window-less `RinxContent`, and the host
    /// owns the window, its geometry and menus.
    #[rust] embedded: bool,
    /// Startup has run: a host forwards its own `Startup` after `create_embedded` ran it.
    #[rust] started: bool,
    /// Hosted on a desktop host: Moments and the article editor in the host's
    /// own windows (see `hosted_window`).
    #[rust] hosted_windows: Vec<(HostedWindow, WidgetRef)>,
    /// The top-level app state, shared across various parts of the app.
    #[rust] app_state: AppState,
    /// The window title last set (window_title); recomputed so a renamed account shows.
    #[rust] window_title: std::cell::RefCell<String>,
    /// Polls pending Agent permission requests while signed in, so the owner
    /// is told within the request's two-minute window wherever they are.
    #[rust] approvals_timer: Timer,
    /// A saved session is being restored: sign-in is not shown until it fails.
    #[rust] restoring_session: bool,
    /// Account hydrated offline from an encrypted startup snapshot during session restore.
    #[rust] hydrated_startup_user: Option<OwnedUserId>,
    /// Last time a background startup hydration snapshot was scheduled for the active session.
    #[rust] last_hydration_snapshot_at: Option<std::time::Instant>,
    /// Shows sign-in if restoring takes longer than this.
    #[rust] restoring_timeout: Timer,
    #[rust] lifecycle: AppLifecycle,
    /// A resume of hosting that Desktop paused at its last quit is running.
    #[rust] hosting_resume: bool,
    /// The details of a room we're waiting on to be loaded so that we can navigate to it.
    /// This can be either a room we're waiting to join, or one we're waiting to be invited to.
    /// Also includes an optional room ID to be closed once the awaited room has been loaded.
    #[rust] waiting_to_navigate_to_room: Option<(BasicRoomDetails, Option<OwnedRoomId>)>,
    /// Preserve the exact signup event while its invitation is accepted/synced.
    #[rust] pending_signup_navigation: Option<(crate::miniapps::palpo::SignupApprovalTarget, std::time::Instant)>,
    /// Whether the desktop left sidebar (navigation rail + rooms list) is collapsed.
    #[rust] sidebar_collapsed: bool,
    /// Prevents a primary click on the caption menu button from closing on MouseDown
    /// and immediately reopening on MouseUp.
    #[rust] suppress_caption_menu_reopen: bool,
    /// Prevents a primary click on the caption `+` button from closing on MouseDown
    /// and immediately reopening on MouseUp.
    #[rust] suppress_new_tab_popover_reopen: bool,
    /// Latest room tab strip + recently closed snapshot published by `MainDesktopUI`.
    #[rust] caption_tabs_snapshot: CaptionTabsSnapshot,
    /// Last synced state of the caption bar controls `(visible, sidebar_collapsed, menu_open, new_tab_open, lang)`
    /// so we only patch icon/tooltip/visibility when state actually changes.
    #[rust] caption_controls_state: RefCell<Option<(bool, bool, bool, bool, crate::i18n::Language)>>,
    /// Last published `(account_epoch, agent_access)` snapshot so `App::handle_event`
    /// avoids locking global `CLIENT` and `SETTINGS` on unchanged events.
    #[rust] published_agent_access: Option<(u64, crate::agent_access::model::AgentAccessSettings)>,
    #[cfg(test)]
    #[rust] agent_access_publish_count: usize,
}

impl ScriptHook for App {
    /// After a hot-reload update, refresh the login/home screen visibility.
    fn on_after_reload(&mut self, vm: &mut ScriptVm) {
        vm.with_cx_mut(|cx| {
            self.caption_controls_state.borrow_mut().take();
            self.update_login_visibility(cx);
        });
    }

    /// After initial creation, set the global singletons for app-level shared widgets. (the PopupList and the mention autocomplete popup).
    fn on_after_new(&mut self, vm: &mut ScriptVm) {
        vm.with_cx_mut(|cx| {
            crate::shared::popup_list::set_global_popup_list(cx, &self.ui);
            crate::shared::mention_popup::set_global_mention_popup(cx, &self.ui);
            crate::profile::hover_card::set_global_hover_card(cx, &self.ui);
        });
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn native_trace_writer(
    output: impl std::io::Write + Send + 'static,
) -> (tracing_appender::non_blocking::NonBlocking, tracing_appender::non_blocking::WorkerGuard) {
    tracing_appender::non_blocking::NonBlockingBuilder::default()
        .buffered_lines_limit(1024)
        .lossy(true)
        .finish(output)
}

pub(crate) fn init_tracing() {
    use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};
    // only init logging/tracing once.
    //
    // We silence a few overly noisy SDK logs:
    // * `matrix_sdk::latest_events` emits a per-room info log whenever it skips computing a `LatestEventValue`.
    // * the timeline warns about "No avatar changes to update" on every user's display name change.
    // Note that this can still be overridden by setting RUST_LOG, e.g. `RUST_LOG=matrix_sdk::latest_events=info`
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(
            "info,matrix_sdk::latest_events=warn,matrix_sdk_ui::timeline::tasks=error",
        ));
    let subscriber = tracing_subscriber::fmt().with_env_filter(filter);
    #[cfg(not(target_arch = "wasm32"))]
    {
        // The global subscriber outlives individual standalone or embedded App widgets.
        static LOGGER: std::sync::OnceLock<Option<tracing_appender::non_blocking::WorkerGuard>> =
            std::sync::OnceLock::new();
        LOGGER.get_or_init(|| {
            let (writer, guard) = native_trace_writer(std::io::stdout());
            subscriber.with_writer(writer).finish()
                .with(crate::sdk_log_noise::OptionalReadNotFound)
                .try_init().ok().map(|()| guard)
        });
    }
    #[cfg(target_arch = "wasm32")]
    let _ = subscriber.finish().with(crate::sdk_log_noise::OptionalReadNotFound).try_init();
}

impl MatchEvent for App {
    fn handle_startup(&mut self, cx: &mut Cx) {
        if self.started { return; }
        self.started = true;
        // TODO(R4): app.rs is over budget; this belongs in a miniapps routing module.
        crate::profile::profile_route::set_side_host(self.docks_mini_apps());
        self.approvals_timer = cx.start_interval(crate::hagency::pending_approvals::POLL_SECONDS);
        crate::hagency::owner_dashboard::register_host_accessibility(cx);
        // Run-status lines this desktop's hosted Agents post follow the UI language.
        ::hagency::agent_run_controls::set_status_text(crate::home::agent_run_card::status_label);
        init_tracing();
        if crate::hagency::ui::SUPPORTS_LOCAL_HOSTING {
            // An update may have left the hosting service at this app's former executable.
            let _ = std::thread::Builder::new()
                .name("owner-hosting-service".into())
                .spawn(crate::hagency::hosting::follow_renamed_executable);
        }

        // On iOS (and potentially other devices), there is a very low limit
        // (albeit a soft limit) on max file descriptors, as little as 256.
        // We increase that preemptively to avoid running out later due to sqlite ops.
        #[cfg(unix)]
        unsafe {
            let mut rlim = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            if libc::getrlimit(libc::RLIMIT_NOFILE, &mut rlim) == 0 && rlim.rlim_cur < 4096 {
                let new_soft = (4096 as libc::rlim_t).min(rlim.rlim_max);
                let bumped = libc::rlimit { rlim_cur: new_soft, rlim_max: rlim.rlim_max };
                libc::setrlimit(libc::RLIMIT_NOFILE, &bumped);
            }
        }

        // Initialize the project directory here from the main UI thread
        // such that background threads/tasks will be able to can access it.
        let _app_data_dir = crate::app_data_dir();
        log!("App::handle_startup(): app_data_dir: {:?}", _app_data_dir);
        // Where this build reads its images and fonts. A packaged build must name a folder
        // that travels with it; the installer check reads this line.
        match makepad_widgets::makepad_platform::app_meta::package_dir() {
            Some(dir) => log!("App::handle_startup(): resources: packaged in {:?}", dir),
            None => log!("App::handle_startup(): resources: source checkout"),
        }

        if !self.embedded {
            if let Err(e) = persistence::load_window_state(self.ui.window(cx, ids!(main_window)), cx) {
                error!("Failed to load window state: {}", e);
            }
            #[cfg(target_os = "macos")]
            self.install_macos_menu(cx);
        }

        self.restoring_session = persistence::has_session_to_restore();
        if self.restoring_session {
            self.restoring_timeout = cx.start_timeout(RESTORING_SESSION_MAX_SECS);
            self.hydrate_startup_snapshot_if_available();
        }
        self.update_login_visibility(cx);

        log!("App::Startup: starting matrix sdk loop");
        // The Matrix runtime is process-wide; a reopened hosted instance keeps it.
        let _tokio_rt_handle = match crate::sliding_sync::start_matrix_tokio() {
            Ok(handle) => handle,
            Err(e) => { error!("Failed to start the Matrix runtime: {e}"); return; }
        };

        #[cfg(feature = "tsp")] {
            log!("App::Startup: initializing TSP (Trust Spanning Protocol) module.");
            crate::tsp::tsp_init(_tokio_rt_handle).unwrap();
        }

        crate::temp_storage::schedule_temp_dir_cleanup();
    }

    fn handle_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        // TODO(R4): app.rs is over budget; session-chrome hooks (title, login visibility) belong in their own module.
        crate::shared::attachment_download::handle_share_actions(actions);
        for action in actions {if let Some(review)=action.downcast_ref::<WorkReviewAction>() {
            match review {
                WorkReviewAction::Open(context) if context.session.is_current() => {
                    let modal = self.ensure_overlay_modal(cx, id!(work_review_modal));
                    let view = self.ui.work_review(cx, ids!(work_review_modal.content));
                    view.open(cx, context.clone());
                    modal.open(cx);
                }
                WorkReviewAction::Close => {
                    if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(work_review_modal)) {
                        self.ui.work_review(cx, ids!(work_review_modal.content)).clear(cx);
                        modal.close(cx);
                    }
                }
                _ => {}
            }
        }}
        crate::memory_budget::process_completed_decodes(cx, actions);
        // TODO(R4): app.rs is over budget; Hagency action observers (bring_agent, plus_menu) belong in one hagency::observe hook.
        crate::hagency::bring_agent::observe(actions);
        for action in actions {
            if let Some(crate::sliding_sync::TimelineCacheEvicted(kind, channel)) = action.downcast_ref() {
                crate::home::room_screen::release_cached_timeline_history(kind, *channel);
            }
        }
        if self.is_overlay_modal_instantiated(cx, id!(hagency_management_modal))
            && self.ui.button(cx, ids!(hagency_management_modal.content.close)).clicked(actions)
        {
            cx.action(HagencyAction::Close);
        }
        if !self.embedded && self.ui.navigation_bar_button(cx, ids!(caption_sidebar_toggle)).clicked(actions) {
            self.ui.callout_tooltip(cx, ids!(app_tooltip)).hide(cx);
            let caption_menu = self.ui.caption_menu(cx, ids!(caption_menu));
            if caption_menu.is_currently_shown() {
                caption_menu.close(cx);
            }
            let new_tab_popover = self.ui.caption_new_tab_popover(cx, ids!(caption_new_tab_popover));
            if new_tab_popover.is_currently_shown() {
                new_tab_popover.close(cx);
            }
            self.sidebar_collapsed = !self.sidebar_collapsed;
            cx.action(NavigationBarAction::SetSidebarCollapsed(self.sidebar_collapsed));
            self.sync_caption_controls(cx);
        }
        if !self.embedded && self.ui.navigation_bar_button(cx, ids!(caption_menu_button)).clicked(actions) {
            self.ui.callout_tooltip(cx, ids!(app_tooltip)).hide(cx);
            if std::mem::take(&mut self.suppress_caption_menu_reopen) {
                self.sync_caption_controls(cx);
            } else {
                let caption_menu = self.ui.caption_menu(cx, ids!(caption_menu));
                if caption_menu.is_currently_shown() {
                    caption_menu.close(cx);
                } else {
                    self.ui.caption_new_tab_popover(cx, ids!(caption_new_tab_popover)).close(cx);
                    self.ui.account_menu(cx, ids!(account_menu)).close(cx);
                    let btn_rect = self.ui.widget(cx, ids!(caption_menu_button)).area().rect(cx);
                    let overlay_rect = self.ui.widget(cx, ids!(overlay_container)).area().rect(cx);
                    caption_menu.show(cx, dvec2(btn_rect.pos.x, overlay_rect.pos.y + 4.0), overlay_rect);
                }
                self.sync_caption_controls(cx);
            }
        }
        if !self.embedded {
            for action in actions {
                if let Some(MainDesktopUiAction::CaptionTabsUpdated(snapshot)) = action.downcast_ref() {
                    self.caption_tabs_snapshot = snapshot.clone();
                    self.ui
                        .caption_tab_bar(cx, ids!(caption_tab_bar))
                        .set_tabs(cx, &self.caption_tabs_snapshot);
                } else if let Some(tab_action) = action.downcast_ref::<CaptionTabBarAction>() {
                    self.ui.callout_tooltip(cx, ids!(app_tooltip)).hide(cx);
                    match tab_action {
                        CaptionTabBarAction::SelectTab(tab_id) => {
                            self.ui.caption_menu(cx, ids!(caption_menu)).close(cx);
                            self.ui.caption_new_tab_popover(cx, ids!(caption_new_tab_popover)).close(cx);
                            self.leave_mini_apps(cx);
                            cx.action(MainDesktopUiAction::SelectRoomTab(*tab_id));
                            self.sync_caption_controls(cx);
                        }
                        CaptionTabBarAction::CloseTab(tab_id) => {
                            self.ui.caption_menu(cx, ids!(caption_menu)).close(cx);
                            self.ui.caption_new_tab_popover(cx, ids!(caption_new_tab_popover)).close(cx);
                            cx.action(MainDesktopUiAction::CloseRoomTab(*tab_id));
                            self.sync_caption_controls(cx);
                        }
                        CaptionTabBarAction::ToggleNewTabPopover { anchor_rect } => {
                            if std::mem::take(&mut self.suppress_new_tab_popover_reopen) {
                                self.sync_caption_controls(cx);
                            } else {
                                let popover = self.ui.caption_new_tab_popover(cx, ids!(caption_new_tab_popover));
                                if popover.is_currently_shown() {
                                    popover.close(cx);
                                } else {
                                    self.ui.caption_menu(cx, ids!(caption_menu)).close(cx);
                                    self.ui.account_menu(cx, ids!(account_menu)).close(cx);
                                    let overlay_rect = self.ui.widget(cx, ids!(overlay_container)).area().rect(cx);
                                    let open_tab_ids: std::collections::HashSet<LiveId> = self
                                        .caption_tabs_snapshot
                                        .tabs
                                        .iter()
                                        .map(|t| t.tab_id)
                                        .collect();
                                    popover.show(
                                        cx,
                                        *anchor_rect,
                                        overlay_rect,
                                        &self.caption_tabs_snapshot.recently_closed,
                                        &open_tab_ids,
                                    );
                                }
                                self.sync_caption_controls(cx);
                            }
                        }
                    }
                } else if let Some(CaptionNewTabAction::OpenRoom(room)) = action.downcast_ref() {
                    self.ui.callout_tooltip(cx, ids!(app_tooltip)).hide(cx);
                    self.ui.caption_menu(cx, ids!(caption_menu)).close(cx);
                    self.leave_mini_apps(cx);
                    cx.action(MainDesktopUiAction::OpenRoomInNewTab(room.clone()));
                    self.sync_caption_controls(cx);
                }
            }
        }
        for action in actions {
            match action.downcast_ref::<crate::hagency::owner_dashboard::HostingAction>() {
                Some(crate::hagency::owner_dashboard::HostingAction::KeepRunning(keep)) => {
                    self.app_state.app_prefs.keep_hosting_after_quit = *keep;
                    self.app_state.app_prefs.on_hosting_changed(cx);
                }
                Some(crate::hagency::owner_dashboard::HostingAction::Resumed { origin, owner, settled }) => {
                    self.hosting_resume = false;
                    if *settled && crate::sliding_sync::get_client().is_some_and(|client|
                        client.user_id().is_some_and(|id| id.as_str() == owner) && client.homeserver().as_str() == origin)
                    {
                        self.app_state.app_prefs.hosting_paused_on_quit = false;
                        self.app_state.app_prefs.hosting_paused_origins.remove(origin);
                        self.app_state.app_prefs.on_hosting_changed(cx);
                    }
                }
                None => {}
            }
        }
        for (modal_id, content_path) in [
            (id!(invite_confirmation_modal), ids!(invite_confirmation_modal.content)),
            (id!(delete_confirmation_modal), ids!(delete_confirmation_modal.content)),
            (id!(positive_confirmation_modal), ids!(positive_confirmation_modal.content)),
        ] {
            if let Some(modal) = self.overlay_modal_if_instantiated(cx, modal_id)
                && self.ui.confirmation_modal(cx, content_path).closed(actions).is_some()
            {
                modal.close(cx);
            }
        }

        for action in actions {
            let effects = self.matrix_link_navigation.observe_navigation(action);
            self.apply_matrix_link_effects(cx, effects);
            if let Some(link) = action.downcast_ref::<crate::matrix_links::LinkAction>() {
                let effects = self.matrix_link_navigation.action(link);
                self.apply_matrix_link_effects(cx, effects);
            }
            if let Some(update) = action.downcast_ref::<crate::hagency::pending_approvals::PendingApprovalsUpdate>() {
                if crate::hagency::pending_approvals::apply(cx, update) {
                    self.ui.redraw(cx);
                }
            }
            if let Some(update) = action.downcast_ref::<crate::hagency::pending_approvals::LocalApprovalsUpdate>()
                && crate::hagency::backend::Service::for_current().is_ok_and(|service| service.identity() == update.identity)
            {
                if crate::hagency::pending_approvals::apply_local(cx, update) {
                    self.ui.redraw(cx);
                }
            }
            if let Some(update) = action.downcast_ref::<crate::hagency::pending_admissions::PendingAdmissionsUpdate>() {
                if crate::hagency::pending_admissions::apply(cx, update) {
                    self.ui.redraw(cx);
                }
            }
            if let Some(decided) = action.downcast_ref::<crate::hagency::pending_approvals::PendingApprovalDecided>() {
                crate::hagency::pending_approvals::activity(cx);
                crate::hagency::pending_approvals::apply_decided(decided);
                self.ui.redraw(cx);
            }
            // Agent questions: a card's click produced an answer to send, an
            // answer was sent (or not), or cards arrived from the room.
            if let Some(request) = action.downcast_ref::<crate::hagency::run_controls::Requested>()
            {
                crate::hagency::pending_approvals::activity(cx);
                crate::hagency::run_controls::send(request.clone());
            }
            if let Some(sent) = action.downcast_ref::<crate::hagency::run_controls::Sent>()
                && crate::hagency::run_controls::sent(sent)
            {
                cx.action(crate::hagency::run_controls::changed(sent.key()));
                self.ui.redraw(cx);
            }
            if let Some(request) = action.downcast_ref::<crate::hagency::pending_questions::QuestionAnswerRequested>() {
                crate::hagency::pending_questions::send(request.clone());
            }
            if let Some(sent) = action.downcast_ref::<crate::hagency::pending_questions::QuestionAnswerSent>()
                && crate::hagency::pending_questions::sent(sent)
            {
                if sent.result.is_err() {
                    enqueue_popup_notification(
                        crate::i18n::tr("Could not send the answer. Please try again."),
                        PopupKind::Error,
                        Some(8.0),
                    );
                }
                cx.action(crate::hagency::pending_questions::changed(&sent.key));
                self.ui.redraw(cx);
            }
            if action.downcast_ref::<crate::hagency::pending_questions::PendingQuestionsChanged>().is_some() {
                crate::hagency::pending_approvals::activity(cx);
                for (_, agent_name) in crate::hagency::pending_questions::take_announcements() {
                    let text = crate::hagency::pending_questions::announcement(&agent_name);
                    enqueue_popup_notification(text.clone(), PopupKind::Info, Some(20.0));
                    // A no-op on backends without system notifications.
                    crate::jit_compat::show_notification(cx, &agent_name, &text);
                }
                self.ui.redraw(cx);
            }
            if let Some(action) = action.downcast_ref::<crate::accounts::AccountAction>() {
                if !crate::sliding_sync::account_changing() {
                    self.persist_runtime_state(cx, "account switch");
                    let target = match action {
                        crate::accounts::AccountAction::Select(user) => Some(user.clone()),
                        crate::accounts::AccountAction::Add | crate::accounts::AccountAction::Reauthenticate => None,
                    };
                    let already_active = target.as_ref().is_some_and(|user| current_user_id().as_ref() == Some(user));
                    if !already_active && (if matches!(action,crate::accounts::AccountAction::Reauthenticate) { crate::sliding_sync::request_reauthenticate() } else { crate::sliding_sync::request_account_change(target) }) {
                        self.preserve_reader_session(cx);
                        self.app_state.logged_in = false;
                        self.update_login_visibility(cx);
                        cx.action(LoginAction::Status { title: crate::i18n::tr("Switching Account").into(), status: crate::i18n::tr("Finishing the previous session…").into() });
                    }
                    self.ui.redraw(cx);
                }
                continue;
            }
            if let Some(action) = action.downcast_ref::<ThemeStudioAction>() {
                if matches!(action, ThemeStudioAction::Close) {
                    if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(theme_studio_modal)) {
                        self.ui
                            .theme_studio(cx, ids!(theme_studio_modal.content))
                            .action(cx, modal, action);
                    }
                } else {
                    if matches!(action, ThemeStudioAction::Open) {
                        self.raise_main_window_if_secondary_open(cx);
                    }
                    let modal = self.ensure_overlay_modal(cx, id!(theme_studio_modal));
                    self.ui
                        .theme_studio(cx, ids!(theme_studio_modal.content))
                        .action(cx, modal, action);
                }
                continue;
            }
            if let Some(dismiss) = action.downcast_ref::<ReaderDismiss>() {
                if self.hosted_windows.iter().any(|(kind, panel)| *kind == HostedWindow::WebBrowser
                    && panel.widget_uid() == dismiss.0)
                {
                    self.close_hosted_window(cx, HostedWindow::WebBrowser, true);
                } else if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(web_browser_modal)) {
                    let browser = self.ui.web_browser(cx, ids!(web_browser_modal.content));
                    if browser.widget_uid() == dismiss.0 {
                        browser.action(cx, modal, &WebBrowserAction::Close);
                    }
                }
                continue;
            }
            if let Some(action) = action.downcast_ref::<WebBrowserAction>() {
                if !action.allowed() { continue; }
                if matches!(action, WebBrowserAction::Close) {
                    self.close_web_browser(cx);
                    self.close_hosted_window(cx, HostedWindow::WebBrowser, true);
                } else if self.docks_mini_apps() {
                    let window = self.ui.mini_apps_window_host(cx, ids!(mini_apps_window_host));
                    if window.is_open() {
                        window.web_action(cx, action);
                    } else {
                        self.ui.mini_apps_side_region(cx, ids!(mini_apps_side)).web_action(cx, action);
                    }
                } else if let Some(panel) = self.hosted_window(cx, HostedWindow::WebBrowser) {
                    panel.as_web_browser().action(cx, ModalRef::default(), action);
                } else {
                    let modal = self.ensure_overlay_modal(cx, id!(web_browser_modal));
                    self.ui.web_browser(cx, ids!(web_browser_modal.content)).action(cx, modal, action);
                }
                continue;
            }
            if let Some(AppStateAction::RoomLoadedSuccessfully { room_name_id, is_invite: false }) = action.downcast_ref() {
                self.resume_signup_navigation(cx, room_name_id, current_user_id().as_deref());
            }
            // Opening a hidden conversation is explicit on both mobile and desktop.
            // Mobile selection does not emit the desktop RoomFocused action.
            if let RoomsListAction::Selected(room) = action.as_widget_action().cast() {
                if self.pending_signup_navigation.as_ref().is_some_and(|(target, _)| target.room_id != *room.room_id()) {
                    self.cancel_signup_navigation();
                }
                // Mobile selection does not emit `RoomFocused`: this is the room shown now.
                crate::assistant::set_current_room(Some(room.room_name()));
                if crate::home::chat_actions::restore(room.room_id()) {
                    cx.action(crate::home::chat_actions::ChatVisibilityChanged);
                }
            }
            match action.downcast_ref() {
                Some(LogoutConfirmModalAction::Open) => {
                    self.raise_main_window_if_secondary_open(cx);
                    let modal = self.ensure_overlay_modal(cx, id!(logout_confirm_modal));
                    self.ui.logout_confirm_modal(cx, ids!(logout_confirm_modal.content)).reset_state(cx);
                    modal.open(cx);
                    continue;
                },
                Some(LogoutConfirmModalAction::Close { was_internal, .. }) => {
                    if *was_internal
                        && let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(logout_confirm_modal))
                    {
                        modal.close(cx);
                    }
                    continue;
                },
                _ => {}
            }

            match action.downcast_ref() {
                Some(LogoutAction::LogoutSuccess { epoch, .. }) if *epoch == crate::account_session::epoch() => {
                    robius_speech::cancel_all();
                    self.app_state.logged_in = false;
                    if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(logout_confirm_modal)) {
                        modal.close(cx);
                    }
                    self.ui.login_screen(cx, ids!(login_screen_view.login_screen)).reset_after_login_success(cx);
                    self.update_login_visibility(cx);
                    cx.action(LoginAction::AccountPickerReady);
                    self.ui.redraw(cx);
                    continue;
                }
                _ => {}
            }

            if let Some(ready) = action.downcast_ref::<SessionReady>() {
                if !ready.session.is_current() { continue; }
                if let Some(hydrated_user) = self.hydrated_startup_user.take()
                    && hydrated_user != *ready.session.owner()
                {
                    enqueue_rooms_list_update(RoomsListUpdate::ClearRooms);
                    enqueue_rooms_list_update(RoomsListUpdate::RoomOrderUpdate(
                        crate::utils::VecDiff::Clear,
                    ));
                }
                self.ui_session = Some(ready.session.clone());
                self.restoring_session = false;
                self.app_state = ready.app_state.clone();
                self.app_state.logged_in = true;
                self.app_state.agent_access.normalize();
                self.app_state.app_prefs.broadcast_all(cx);
                cx.action(MainDesktopUiAction::LoadDockFromAppState);
                crate::shared::recent_emojis::restore_recent_emojis(cx, ready.session.owner(), self.app_state.recent_emojis.clone());
                cx.action(LoginAction::LoginSuccess);
                self.ui.login_screen(cx, ids!(login_screen_view.login_screen)).reset_after_login_success(cx);
                SignalToUI::set_ui_signal();
                // Restore only previously enabled local Room runtimes after the
                // SDK has established this account, even when opening Chats.
                if let Err(code) = crate::hagency::backend::Service::for_current() {
                    error!("Could not initialize Hagency runtime recovery: {code}");
                }
                self.update_login_visibility(cx);
                self.ui.redraw(cx);
                if let Some(account) = current_user_id() {
                    match crate::shared::web_browser_session::ReaderSession::load(&account) {
                        Ok(session) if !session.tabs.is_empty() => cx.action(WebBrowserAction::Restore { session, account: Some(account) }),
                        Ok(_) => {},
                        Err(error) => error!("Could not restore reader tabs: {error}"),
                    }
                }
                continue;
            }

            // If a login failure occurs mid-session (e.g., an expired/revoked token detected
            // by `handle_session_changes`), navigate back to the login screen.
            // When not yet logged in, the login_screen widget handles displaying the failure modal.
            if matches!(action.downcast_ref(), Some(LoginAction::LoginFailure(_) | LoginAction::AccountPickerReady)) {
                self.end_session_restore(cx);
            }
            if let Some(LoginAction::LoginFailure(_)) = action.downcast_ref() {
                crate::article_app::invalidate_sessions();
                crate::octoscript_apps::invalidate_sessions();
                self.close_mini_apps(cx);
                if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(article_app_modal)) {
                    self.ui.article_panel(cx, ids!(article_app_modal.content)).action(cx, modal, &ArticleAction::Close);
                }
                self.article_window_host(cx).close(cx);
                if self.app_state.logged_in {
                    log!("Received LoginAction::LoginFailure while logged in; showing login screen.");
                    self.clear_session_ui(cx);
                    self.update_login_visibility(cx);
                    self.ui.redraw(cx);
                }
                // Do NOT continue here — let the action propagate to the LoginScreen widget,
                // which will open the login_status_modal to show the failure message.
            }

            if let Some(action) = action.downcast_ref::<crate::hagency::create_agent::CreateAgentAction>() {
                use crate::hagency::create_agent::{CreateAgentAction, CreateAgentDialogWidgetRefExt};
                if !crate::hagency::ui::SUPPORTS_LOCAL_HOSTING
                    && matches!(action, CreateAgentAction::Open)
                {
                    continue;
                }
                if matches!(action, CreateAgentAction::Close | CreateAgentAction::Discard) {
                    if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(create_agent_modal)) {
                        self.ui.create_agent_dialog(cx, ids!(create_agent_modal.content)).action(cx, modal, action);
                    }
                } else {
                    let modal = self.ensure_overlay_modal(cx, id!(create_agent_modal));
                    self.ui.create_agent_dialog(cx, ids!(create_agent_modal.content)).action(cx, modal, action);
                }
                continue;
            }
            #[cfg(feature = "agent_chat")]
            if let Some(action) = action.downcast_ref::<ApprovalInboxAction>() {
                if matches!(action, ApprovalInboxAction::Close | ApprovalInboxAction::Saved) {
                    if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(approval_inbox_modal)) {
                        self.ui.approval_inbox(cx, ids!(approval_inbox_modal.content)).action(cx, modal, action, &self.app_state);
                    }
                } else {
                    let modal = self.ensure_overlay_modal(cx, id!(approval_inbox_modal));
                    self.ui.approval_inbox(cx, ids!(approval_inbox_modal.content)).action(cx, modal, action, &self.app_state);
                }
                if matches!(action, ApprovalInboxAction::Saved) {self.persist_runtime_state(cx, "approval discovery");}
            }
            if let Some(action) = action.downcast_ref::<AgentAccessAction>() {
                if matches!(action, AgentAccessAction::Close) {
                    if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(agent_access_modal)) {
                        self.ui.agent_access_panel(cx, ids!(agent_access_modal.content)).action(cx, modal, action, &self.app_state.agent_access);
                    }
                } else {
                    let modal = self.ensure_overlay_modal(cx, id!(agent_access_modal));
                    self.ui.agent_access_panel(cx, ids!(agent_access_modal.content)).action(cx, modal, action, &self.app_state.agent_access);
                }
                if matches!(action, AgentAccessAction::Changed(_)) {
                    self.published_agent_access = None;
                    self.persist_runtime_state(cx, "agent access");
                    cx.redraw_all();
                }
            }
            if let Some(action) = action.downcast_ref::<crate::home::new_room_dialog::NewRoomAction>() {
                use crate::home::new_room_dialog::{NewRoomAction, NewRoomDialogWidgetRefExt};
                if matches!(action, NewRoomAction::Close) {
                    if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(new_room_modal)) {
                        self.ui.new_room_dialog(cx, ids!(new_room_modal.content)).action(cx, modal, action);
                    }
                } else {
                    let modal = self.ensure_overlay_modal(cx, id!(new_room_modal));
                    self.ui.new_room_dialog(cx, ids!(new_room_modal.content)).action(cx, modal, action);
                }
            }
            if let Some(action) = action.downcast_ref::<SpaceManagementAction>() {
                if matches!(action, SpaceManagementAction::Close) {
                    if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(space_management_modal)) {
                        self.ui.space_management_panel(cx, ids!(space_management_modal.content)).action(cx, modal, action);
                    }
                    self.space_management_window_host(cx).close(cx);
                } else if self.docks_mini_apps() && crate::home::home_screen::effective_is_desktop(cx) {
                    self.space_management_window_host(cx).action(cx, action);
                } else {
                    let modal = self.ensure_overlay_modal(cx, id!(space_management_modal));
                    self.ui.space_management_panel(cx, ids!(space_management_modal.content)).action(cx, modal, action);
                }
            }
            if let Some(action) = action.downcast_ref::<crate::home::call_window::CallWindowAction>() {
                if matches!(action, crate::home::call_window::CallWindowAction::HangUp) {
                    self.close_call(cx);
                } else if self.docks_mini_apps() && crate::home::home_screen::effective_is_desktop(cx) {
                    self.call_window_host(cx).action(cx, action);
                } else if let crate::home::call_window::CallWindowAction::Join {
                    room_id, room_name, call_url, with_video,
                } = action {
                    // Phones have no secondary window. Keep call credentials
                    // and the native layer out of the ordinary reader there too.
                    let modal = self.ensure_overlay_modal(cx, id!(call_modal));
                    self.ui.call_mini_panel(cx, ids!(call_modal.content)).start_session(
                        cx, crate::home::call_window::ActiveCallSession::new(
                            room_id.clone(), room_name.clone(), call_url, *with_video,
                        ),
                    );
                    modal.open(cx);
                    self.sync_native_browser_overlays(cx);
                }
            }
            if let Some(nav) = action.downcast_ref::<NavigationBarAction>() {
                match nav {
                    NavigationBarAction::OpenSettings
                        if self.docks_mini_apps() && crate::home::home_screen::effective_is_desktop(cx) =>
                    {
                        crate::settings::window::set_uses_native_window(cx, true);
                        self.settings_window_host(cx).open(cx, &self.app_state, false);
                    }
                    NavigationBarAction::OpenOwnProfile
                        if self.docks_mini_apps() && crate::home::home_screen::effective_is_desktop(cx) =>
                    {
                        crate::settings::window::set_uses_native_window(cx, true);
                        self.settings_window_host(cx).open(cx, &self.app_state, true);
                    }
                    NavigationBarAction::CloseSettings => {
                        self.settings_window_host(cx).close(cx);
                    }
                    _ => {}
                }
            }
            if let Some(focus) = action.downcast_ref::<crate::settings::crypto_settings::CryptoSettingsAction>()
                && focus.pin.is_current()
                && self.docks_mini_apps()
                && crate::home::home_screen::effective_is_desktop(cx)
            {
                self.settings_window_host(cx).open(cx, &self.app_state, false);
            }
            #[cfg(feature = "agent_chat")]
            if let Some(action) = action.downcast_ref::<AgentOpsAction>() {
                if matches!(action, AgentOpsAction::Close) {
                    if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(agent_ops_modal)) {
                        self.ui.agent_ops_panel(cx, ids!(agent_ops_modal.content)).action(cx, modal, action);
                    }
                } else {
                    let modal = self.ensure_overlay_modal(cx, id!(agent_ops_modal));
                    self.ui.agent_ops_panel(cx, ids!(agent_ops_modal.content)).action(cx, modal, action);
                }
            }
            // Desktop Moments is routed by HomeScreen into the chat dock.
            // Mobile keeps its full-screen navigation surface.
            if let Some(action) = action.downcast_ref::<MomentsAction>() {
                if matches!(action, MomentsAction::Close) {
                    if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(moments_modal)) {
                        self.ui.moments_panel(cx, ids!(moments_modal.content)).action(cx, Some(&modal), action);
                    }
                    self.moments_window_host(cx).close(cx);
                    self.close_hosted_window(cx, HostedWindow::Moments, true);
                } else if !crate::home::home_screen::effective_is_desktop(cx) {
                    let modal = self.ensure_overlay_modal(cx, id!(moments_modal));
                    self.ui.moments_panel(cx, ids!(moments_modal.content)).action(cx, Some(&modal), action);
                }
            }
            if let Some(action) = action.downcast_ref::<RoomHistoryAction>() {
                if matches!(action, RoomHistoryAction::Close) {
                    if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(room_history_modal)) {
                        self.ui.room_history_panel(cx, ids!(room_history_modal.content)).action(cx, modal, action);
                    }
                } else {
                    let modal = self.ensure_overlay_modal(cx, id!(room_history_modal));
                    self.ui.room_history_panel(cx, ids!(room_history_modal.content)).action(cx, modal, action);
                }
            }
            if let Some(action) = action.downcast_ref::<crate::home::create_poll_modal::CreatePollModalAction>() {
                use crate::home::create_poll_modal::{CreatePollModalAction, CreatePollModalWidgetRefExt};
                match action {
                    CreatePollModalAction::Open(room_id) => {
                        let modal = self.ensure_overlay_modal(cx, id!(create_poll_modal));
                        self.ui.create_poll_modal(cx, ids!(create_poll_modal.content)).open_for_room(cx, room_id.clone());
                        modal.open(cx);
                    }
                    CreatePollModalAction::Close => {
                        if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(create_poll_modal)) {
                            self.ui.create_poll_modal(cx, ids!(create_poll_modal.content)).reset_form(cx);
                            modal.close(cx);
                        }
                    }
                    CreatePollModalAction::None => {}
                }
                continue;
            }
            if let Some(action) = action.downcast_ref::<ForwardAction>() {
                if matches!(action, ForwardAction::Close) {
                    if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(forward_modal)) {
                        self.ui.forward_panel(cx, ids!(forward_modal.content)).action(cx, modal, action);
                    }
                } else {
                    let modal = self.ensure_overlay_modal(cx, id!(forward_modal));
                    self.ui.forward_panel(cx, ids!(forward_modal.content)).action(cx, modal, action);
                }
                continue;
            }
            // Desktop articles and editing share the mini-app dock. Mobile uses a modal.
            if let Some(action) = action.downcast_ref::<ArticleAction>() {
                if let ArticleAction::Read { room, event } = action {
                    cx.action(WebBrowserAction::ReadArticle { room: room.clone(), event: event.clone() });
                    continue;
                }
                let window_host = self.article_window_host(cx);
                if matches!(action, ArticleAction::Close) {
                    self.ui.mini_apps_side_region(cx, ids!(mini_apps_side)).article_action(cx, action);
                    self.ui.mini_apps_window_host(cx, ids!(mini_apps_window_host)).article_action(cx, action);
                    if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(article_app_modal)) {
                        self.ui.article_panel(cx, ids!(article_app_modal.content)).action(cx, modal, action);
                    }
                    window_host.close(cx);
                    self.close_hosted_window(cx, HostedWindow::Article, true);
                } else if self.docks_mini_apps() {
                    let window = self.ui.mini_apps_window_host(cx, ids!(mini_apps_window_host));
                    if window.is_open() {
                        window.article_action(cx, action);
                    } else {
                        self.ui.mini_apps_side_region(cx, ids!(mini_apps_side)).article_action(cx, action);
                    }
                } else if let Some(panel) = self.hosted_window(cx, HostedWindow::Article) {
                    panel.as_article_panel().action(cx, ModalRef::default(), action);
                } else {
                    let modal = self.ensure_overlay_modal(cx, id!(article_app_modal));
                    self.ui.article_panel(cx, ids!(article_app_modal.content)).action(cx, modal, action);
                }
                continue;
            }
            if let Some(action) = action.downcast_ref::<crate::assistant::AssistantAction>() {
                use crate::assistant::{AssistantAction, sheet::AssistantSheetWidgetRefExt};
                match action {
                    AssistantAction::ShowPrompt(prompt) => {
                        let modal = self.ensure_overlay_modal(cx, id!(assistant_sheet_modal));
                        self.ui.assistant_sheet(cx, ids!(assistant_sheet_modal.content)).show(cx, prompt);
                        modal.open(cx);
                    }
                    AssistantAction::HidePrompt => {
                        if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(assistant_sheet_modal)) {
                            self.ui.assistant_sheet(cx, ids!(assistant_sheet_modal.content)).hide(cx);
                            modal.close(cx);
                        }
                    }
                    AssistantAction::AccountChanged => crate::assistant::account_changed_on_ui(cx),
                    AssistantAction::GrantsChanged => {}
                }
                continue;
            }
            // TODO(R4): app.rs is over budget; move workspace routing of
            // profiles, readers and articles into a miniapps routing module.
            if let Some(crate::profile::profile_route::ShowProfileInSide(info)) = action.downcast_ref() {
                if self.docks_mini_apps() {
                    let window = self.ui.mini_apps_window_host(cx, ids!(mini_apps_window_host));
                    let host = if window.is_open() {window.workspace(cx)} else {self.ui.mini_apps_side_region(cx, ids!(mini_apps_side))};
                    host.show_profile(cx, info);
                }
                continue;
            }
            if let Some(chat) = action.downcast_ref::<crate::hagency::ui::OpenAgentChat>() {
                crate::hagency::ui::open_agent_chat(cx, chat.room_id.clone());
                continue;
            }
            if let Some(action) = action.downcast_ref::<crate::hagency::ui::HagencyAction>() {
                // A native page supersedes a modal that has not started its script yet.
                if !matches!(action, HagencyAction::Close) {
                    let panel = self.ui.mini_apps_panel(cx, ids!(octoscript_apps_modal.content));
                    if panel.is_opening() {
                        let modal = self.ui.modal(cx, ids!(octoscript_apps_modal));
                        panel.action(cx, modal, &MiniAppsAction::Close);
                    }
                }
                if matches!(action,HagencyAction::NewProject) {
                    cx.action(SpaceManagementAction::Open{parent:None});continue;
                }
                // In mobile layout while signed in, HomeScreen switches directly to the full-screen Agents tab.
                if !crate::home::home_screen::effective_is_desktop(cx) && self.app_state.logged_in {
                    if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(hagency_management_modal)) {
                        self.ui.hagency_panel(cx, ids!(hagency_management_modal.content.management)).action(cx, &HagencyAction::Close);
                        modal.close(cx);
                    }
                    continue;
                }
                // Management opens beside chat; it never replaces the chat dock.
                if self.docks_mini_apps() {
                    self.dock_hagency_action(cx, action);
                } else if matches!(action, HagencyAction::Close) {
                    if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(hagency_management_modal)) {
                        self.ui.hagency_panel(cx, ids!(hagency_management_modal.content.management)).action(cx, action);
                        modal.close(cx);
                    }
                } else {
                    let modal = self.ensure_overlay_modal(cx, id!(hagency_management_modal));
                    self.ui.hagency_panel(cx, ids!(hagency_management_modal.content.management)).action(cx, action);
                    modal.open(cx);
                }
                continue;
            }
            if let Some(crate::miniapps::side::MiniAppsSideAction::PopOut) = action.downcast_ref() {
                self.pop_out_mini_app(cx);
                continue;
            }
            if let Some(crate::miniapps::window::MiniAppsWindowAction::DockBack(window)) = action.downcast_ref() {
                self.dock_back_mini_app(cx, *window);
                continue;
            }
            if let Some(action) = action.downcast_ref::<MiniAppsAction>() {
                #[cfg(feature = "agent_chat")]
                if let MiniAppsAction::OpenToolApprovals(target) = action {
                    if current_user_id().as_ref() == Some(&target.account) {
                        self.cancel_signup_navigation();
                        self.leave_mini_apps(cx);
                        cx.action(ApprovalInboxAction::Open { project:Some(target.project_room_id.clone()) });
                    }
                    continue;
                }
                if let MiniAppsAction::OpenSignupApproval(target) = action {
                    if current_user_id().as_ref() == Some(&target.account) {
                        self.waiting_to_navigate_to_room = None;
                        self.leave_mini_apps(cx);
                        let room = RoomNameId::empty(target.room_id.clone());
                        if cx.get_global::<RoomsListRef>().get_room_state(&target.room_id) == Some(RoomState::Joined) {
                            self.pending_signup_navigation = None;
                            cx.action(NavigationBarAction::GoToHome);
                            cx.action(RoomHistoryAction::Jump { room, event: target.event_id.clone() });
                        } else {
                            self.pending_signup_navigation = Some((target.clone(), std::time::Instant::now()));
                            self.navigate_to_room(cx, None, &BasicRoomDetails::RoomId(room));
                        }
                    }
                    continue;
                }
                if let MiniAppsAction::OpenActionsRoom(target) = action {
                    if current_user_id().as_ref() == Some(&target.account) {
                        self.cancel_signup_navigation();
                        self.leave_mini_apps(cx);
                        cx.action(NavigationBarAction::GoToHome);
                        let room = cx.get_global::<RoomsListRef>().get_room_name(&target.room_id)
                            .unwrap_or_else(|| RoomNameId::new(matrix_sdk::RoomDisplayName::Named("My Actions".into()), target.room_id.clone()));
                        self.navigate_to_room(cx, None, &BasicRoomDetails::RoomId(room));
                    }
                    continue;
                }
                if let MiniAppsAction::OpenAgentChat(target) = action {
                    let account = current_user_id();
                    let state = cx.get_global::<RoomsListRef>().get_room_state(&target.room_id);
                    if let Err(message) = self.open_agent_chat(cx, target, account.as_deref(), state) {
                        enqueue_popup_notification(message, PopupKind::Info, None);
                    }
                    continue;
                }
                let modal = self.ui.modal(cx, ids!(octoscript_apps_modal));
                // Docked tabs and the pop-out window close their own apps; this
                // Close comes from the full-screen panel.
                if matches!(action, MiniAppsAction::Close) {
                    self.leave_mini_apps(cx);
                } else if self.docks_mini_apps() {
                    self.dock_mini_apps_action(cx, action);
                } else if let Some(panel) = self.hosted_window(cx, HostedWindow::MiniApps) {
                    panel.as_mini_apps_panel().action(cx, ModalRef::default(), action);
                } else {
                    self.ui.mini_apps_panel(cx, ids!(octoscript_apps_modal.content)).action(cx, modal, action);
                }
                continue;
            }
            if let Some(action) = action.downcast_ref::<MiniAppAction>() {
                if self.docks_mini_apps() {
                    if let MiniAppAction::Open { app, .. } = action {
                        if let Ok(url) = url::Url::parse(&app.url) {
                            if matches!(url.scheme(), "http" | "https") {
                                cx.action(WebBrowserAction::Open(url));
                                continue;
                            }
                        }
                    }
                }
                if matches!(action, MiniAppAction::Close) {
                    if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(mini_app_modal)) {
                        self.ui.mini_app_panel(cx, ids!(mini_app_modal.content)).action(cx, modal, action);
                    }
                } else {
                    let modal = self.ensure_overlay_modal(cx, id!(mini_app_modal));
                    self.ui.mini_app_panel(cx, ids!(mini_app_modal.content)).action(cx, modal, action);
                }
                continue;
            }

            // Handle actions for the file upload modal.
            if let Some(action) = action.downcast_ref::<FileUploadModalAction>() {
                match action {
                    FileUploadModalAction::Show { .. } => {
                        let outer_modal = self.ensure_overlay_modal(cx, id!(file_upload_modal));
                        self.ui.file_upload_modal(cx, ids!(file_upload_modal.content))
                            .handle_file_previewer_action(cx, outer_modal, action);
                    }
                    FileUploadModalAction::PreviewReady { .. } | FileUploadModalAction::Hide => {
                        if let Some(outer_modal) = self.overlay_modal_if_instantiated(cx, id!(file_upload_modal)) {
                            self.ui.file_upload_modal(cx, ids!(file_upload_modal.content))
                                .handle_file_previewer_action(cx, outer_modal, action);
                        }
                    }
                    FileUploadModalAction::None => {}
                }
                continue;
            }

            if let Some(action) = action.downcast_ref::<ModerationModalAction>() {
                match action {
                    ModerationModalAction::Open(request) => {
                        let modal = self.ensure_overlay_modal(cx, id!(moderation_modal));
                        self.ui.moderation_modal(cx, ids!(moderation_modal.content)).set_info(cx, request.clone());
                        modal.open(cx);
                    }
                    ModerationModalAction::Close => {
                        if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(moderation_modal)) {
                            modal.close(cx);
                        }
                    }
                }
                continue;
            }
            if let Some(action) = action.downcast_ref::<ReactionPickerAction>() {
                match action {
                    ReactionPickerAction::Open { details, own_reactions } => {
                        let modal = self.ensure_overlay_modal(cx, id!(reaction_picker_modal));
                        self.ui.reaction_picker(cx, ids!(reaction_picker_modal.content)).show(cx, details.clone(), own_reactions);
                        modal.open(cx);
                    }
                    ReactionPickerAction::Close => {
                        if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(reaction_picker_modal)) {
                            modal.close(cx);
                        }
                    }
                }
            }

            // Handle an action requesting to open the new message context menu.
            if let MessageAction::OpenMessageContextMenu { details, abs_pos, own_reactions } = action.as_widget_action().cast() {
                self.ui.callout_tooltip(cx, ids!(app_tooltip)).hide(cx);
                let new_message_context_menu = self.ui.new_message_context_menu(cx, ids!(new_message_context_menu));
                let expected_dimensions = new_message_context_menu.show(cx, details, &own_reactions);
                // Use the overlay container's rect (not the window's) to correctly position
                // the context menu relative to the body area, which excludes the caption bar.
                let rect = self.ui.widget(cx, ids!(overlay_container)).area().rect(cx);
                let margin = menu_position_margin(rect, abs_pos, expected_dimensions);
                let mut main_content_view = new_message_context_menu.view(cx, ids!(main_content));
                script_apply_eval!(cx, main_content_view, {
                    margin: #(margin)
                });
                self.ui.redraw(cx);
                continue;
            }

            // Handle an action requesting to open the account menu.
            // `Open` anchors its BOTTOM-left corner (rail button near the bottom);
            // `OpenDown` anchors its TOP-left corner (caption bar menu near the top).
            if let Some(account_action) = action.downcast_ref::<AccountMenuAction>()
                && !matches!(account_action, AccountMenuAction::None)
            {
                self.ui.callout_tooltip(cx, ids!(app_tooltip)).hide(cx);
                let account_menu = self.ui.account_menu(cx, ids!(account_menu));
                let expected_dimensions = account_menu.show(cx);
                let rect = self.ui.widget(cx, ids!(overlay_container)).area().rect(cx);
                let (pos_x, pos_y) = match account_action {
                    AccountMenuAction::Open { pos } => (
                        (pos.x - rect.pos.x).min((rect.size.x - expected_dimensions.x).max(0.0)).max(0.0),
                        (pos.y - expected_dimensions.y - rect.pos.y)
                            .min((rect.size.y - expected_dimensions.y).max(0.0))
                            .max(0.0),
                    ),
                    AccountMenuAction::OpenDown { pos } => (
                        (pos.x - rect.pos.x).min((rect.size.x - expected_dimensions.x).max(0.0)).max(0.0),
                        (pos.y - rect.pos.y)
                            .min((rect.size.y - expected_dimensions.y).max(0.0))
                            .max(0.0),
                    ),
                    AccountMenuAction::None => unreachable!(),
                };
                let margin = Inset { left: pos_x, top: pos_y, right: 0.0, bottom: 0.0 };
                let mut main_content_view = account_menu.view(cx, ids!(main_content));
                script_apply_eval!(cx, main_content_view, {
                    margin: #(margin)
                });
                self.ui.redraw(cx);
                continue;
            }

            if let Some(NavigationBarAction::SetSidebarCollapsed(collapsed)) = action.downcast_ref() {
                self.sidebar_collapsed = *collapsed;
                self.sync_caption_controls(cx);
                continue;
            }

            if let Some(SidebarMenuAction::Open {kind, pos}) = action.downcast_ref() {
                self.ui.callout_tooltip(cx, ids!(app_tooltip)).hide(cx);
                let rect = self.ui.widget(cx, ids!(overlay_container)).area().rect(cx);
                self.ui.sidebar_action_menu(cx, ids!(sidebar_action_menu)).show(cx, *kind, *pos, rect);
                self.ui.redraw(cx);
                continue;
            }

            if let Some(SidebarMenuAction::OpenProject {target, pos}) = action.downcast_ref() {
                self.ui.callout_tooltip(cx, ids!(app_tooltip)).hide(cx);
                let rect = self.ui.widget(cx, ids!(overlay_container)).area().rect(cx);
                self.ui.sidebar_action_menu(cx, ids!(sidebar_action_menu)).show_project(cx, target.clone(), *pos, rect);
                self.ui.redraw(cx);
                continue;
            }

            if let Some(SidebarMenuAction::InviteProject {target}) = action.downcast_ref() {
                // Recheck at the receiving boundary: a permission response can
                // be queued before an account transition, then delivered late.
                if target.is_current() {
                    let destination = crate::sliding_sync::get_client()
                        .and_then(|client| client.get_room(&target.space_id))
                        .and_then(|room| room.name())
                        .map(|name| RoomNameId::new(matrix_sdk::RoomDisplayName::Named(name), target.space_id.clone()))
                        .unwrap_or_else(|| RoomNameId::empty(target.space_id.clone()));
                    let modal = self.ensure_overlay_modal(cx, id!(invite_modal));
                    self.ui.invite_modal(cx, ids!(invite_modal.content)).show(cx, destination);
                    modal.open(cx);
                }
                continue;
            }

            // Handle an action requesting to open the room context menu.
            if let RoomsListAction::OpenRoomContextMenu { details, pos } = action.as_widget_action().cast() {
                self.ui.callout_tooltip(cx, ids!(app_tooltip)).hide(cx);
                let room_context_menu = self.ui.room_context_menu(cx, ids!(room_context_menu));
                let expected_dimensions = room_context_menu.show(cx, details);
                // Use the overlay container's rect (not the window's) to correctly position
                // the context menu relative to the body area, which excludes the caption bar.
                let rect = self.ui.widget(cx, ids!(overlay_container)).area().rect(cx);
                let margin = menu_position_margin(rect, pos, expected_dimensions);
                let mut main_content_view = room_context_menu.view(cx, ids!(main_content));
                script_apply_eval!(cx, main_content_view, {
                    margin: #(margin)
                });
                self.ui.redraw(cx);
                continue;
            }

            if action.downcast_ref::<ContextMenuClosed>().is_some() {
                self.sync_caption_controls(cx);
                continue;
            }

            // Handle room name changes by updating all cached instances.
            if let Some(
                AppStateAction::RoomNameUpdated(new_room_name)
                | AppStateAction::RoomLoadedSuccessfully { room_name_id: new_room_name, .. }
            ) = action.downcast_ref() {
                if let Some(selected_room) = self.app_state.selected_room.as_mut() {
                    selected_room.update_room_name(new_room_name);
                }
                self.app_state.selected_tab.update_space_name(new_room_name);
                for saved in std::iter::once(&mut self.app_state.saved_dock_state_home)
                    .chain(self.app_state.saved_dock_state_per_space.values_mut())
                {
                    for room in saved.selected_room.iter_mut().chain(saved.room_order.iter_mut()) {
                        room.update_room_name(new_room_name);
                    }
                    // The tab's name is what actually gets rendered when a saved dock
                    // is loaded, so it has to be updated alongside the `SelectedRoom`.
                    for (tab_id, room) in saved.open_rooms.iter_mut() {
                        if room.update_room_name(new_room_name)
                            && let Some(DockItem::Tab { name, .. }) = saved.dock_items.get_mut(tab_id)
                        {
                            *name = room.display_name();
                        }
                    }
                }
            }

            // Handle actions that instruct us to update the top-level app state.
            match action.downcast_ref() {
                Some(AppStateAction::RoomFocused(selected_room)) => {
                    if crate::home::chat_actions::restore(selected_room.room_id()) {
                        cx.action(crate::home::chat_actions::ChatVisibilityChanged);
                    }
                    self.app_state.selected_room = Some(selected_room.clone());
                    crate::assistant::set_current_room(Some(selected_room.room_name()));
                    continue;
                }
                Some(AppStateAction::FocusNone) => {
                    self.app_state.selected_room = None;
                    crate::assistant::set_current_room(None);
                    continue;
                }
                Some(AppStateAction::UpgradedInviteToJoinedRoom { room_id, is_space }) => {
                    if let Some(selected_room) = self.app_state.selected_room.as_mut()
                        && selected_room.upgrade_invite_to_joined(room_id, *is_space)
                    {
                        self.ui.redraw(cx);
                    }
                    // Make sure that saved docks (for other spaces) get updated too.
                    for saved in std::iter::once(&mut self.app_state.saved_dock_state_home)
                        .chain(self.app_state.saved_dock_state_per_space.values_mut())
                    {
                        for room in saved.selected_room.iter_mut().chain(saved.room_order.iter_mut()) {
                            room.upgrade_invite_to_joined(room_id, *is_space);
                        }
                        // The tab's kind is what decides which screen gets shown when a saved room is loaded,
                        // so we have to change that in addition to the selected room itself.
                        for (tab_id, room) in saved.open_rooms.iter_mut() {
                            if room.upgrade_invite_to_joined(room_id, *is_space)
                                && let Some(DockItem::Tab { kind, name, .. }) = saved.dock_items.get_mut(tab_id)
                            {
                                *kind = room.dock_kind();
                                *name = room.display_name();
                            }
                        }
                    }
                    continue;
                }
                Some(AppStateAction::NavigateToRoom { room_to_close, destination_room }) => {
                    self.navigate_to_room(cx, room_to_close.as_ref(), destination_room);
                    continue;
                }
                // If we successfully loaded a room that we were waiting on,
                // we can now navigate to it and optionally close a previous room.
                Some(AppStateAction::RoomLoadedSuccessfully { room_name_id, .. }) if
                    self.waiting_to_navigate_to_room.as_ref()
                        .is_some_and(|(dr, _)| dr.room_id() == room_name_id.room_id()) =>
                {
                    log!("Loaded awaited room {room_name_id:?}, navigating to it now...");
                    if let Some((dest_room, room_to_close)) = self.waiting_to_navigate_to_room.take() {
                        self.navigate_to_room(cx, room_to_close.as_ref(), &dest_room);
                    }
                    continue;
                }
                _ => {}
            }

            // Handle actions needed to open/close the block user modal.
            match action.downcast_ref() {
                Some(BlockUserModalAction::Open(request)) => {
                    self.raise_main_window_if_secondary_open(cx);
                    let modal = self.ensure_overlay_modal(cx, id!(block_user_modal));
                    self.ui.block_user_modal(cx, ids!(block_user_modal.content))
                        .set_info(cx, request.clone());
                    modal.open(cx);
                    continue;
                }
                Some(BlockUserModalAction::Close) => {
                    if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(block_user_modal)) {
                        modal.close(cx);
                    }
                    continue;
                }
                _ => {}
            }

            // Handle actions needed to open/close the join/leave room modal.
            match action.downcast_ref() {
                Some(JoinLeaveRoomModalAction::Open { kind, show_tip }) => {
                    self.raise_main_window_if_secondary_open(cx);
                    let modal = self.ensure_overlay_modal(cx, id!(join_leave_modal));
                    self.ui
                        .join_leave_room_modal(cx, ids!(join_leave_modal.content))
                        .set_kind(cx, kind.clone(), *show_tip);
                    modal.open(cx);
                    continue;
                }
                Some(JoinLeaveRoomModalAction::Close { was_internal, .. }) => {
                    if *was_internal
                        && let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(join_leave_modal))
                    {
                        modal.close(cx);
                    }
                    continue;
                }
                _ => {}
            }

            // `VerificationAction`s come from a background thread, so they are NOT widget actions.
            // Therefore, we cannot use `as_widget_action().cast()` to match them.
            //
            // Note: other verification actions are handled by the verification modal itself.
            if let Some(scoped) = action.downcast_ref::<ScopedVerificationAction>()
                && scoped.scope.is_current()
                && let VerificationAction::RequestReceived(state) = &scoped.action {
                self.raise_main_window_if_secondary_open(cx);
                let modal = self.ensure_overlay_modal(cx, id!(verification_modal));
                self.ui.verification_modal(cx, ids!(verification_modal.content))
                    .initialize_with_data(cx, state.clone());
                modal.open(cx);
                continue;
            }
            if let Some(VerificationModalAction::Close) = action.downcast_ref() {
                if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(verification_modal)) {
                    modal.close(cx);
                }
                continue;
            }
            match action.downcast_ref() {
                Some(ImageViewerAction::Show(LoadState::Loading(_, _))) => {
                    self.ensure_overlay_modal(cx, id!(image_viewer_modal)).open(cx);
                    continue;
                }
                Some(ImageViewerAction::Hide) => {
                    if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(image_viewer_modal)) {
                        modal.close(cx);
                    }
                    continue;
                }
                _ => {}
            }
            // Handle actions to open/close the TSP verification modal.
            #[cfg(feature = "tsp")] {
                use std::ops::Deref;
                use crate::tsp::{tsp_verification_modal::{TspVerificationModalAction, TspVerificationModalWidgetRefExt}, TspIdentityAction};

                if let Some(TspIdentityAction::ReceivedDidAssociationRequest { details, wallet_db }) = action.downcast_ref() {
                    let modal = self.ensure_overlay_modal(cx, id!(tsp_verification_modal));
                    self.ui.tsp_verification_modal(cx, ids!(tsp_verification_modal.content))
                        .initialize_with_details(cx, details.clone(), wallet_db.deref().clone());
                    modal.open(cx);
                    continue;
                }
                if let Some(TspVerificationModalAction::Close) = action.downcast_ref() {
                    if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(tsp_verification_modal)) {
                        modal.close(cx);
                    }
                    continue;
                }
            }

            // Handle a request to show the invite confirmation modal.
            if let Some(InviteAction::ShowInviteConfirmationModal(content_opt)) = action.downcast_ref() {
                if let Some(content) = content_opt.borrow_mut().take() {
                    let modal = self.ensure_overlay_modal(cx, id!(invite_confirmation_modal));
                    self.ui.confirmation_modal(cx, ids!(invite_confirmation_modal.content)).show(cx, content);
                    modal.open(cx);
                }
                continue;
            }

            // Handle a request to show the generic positive confirmation modal.
            if let Some(PositiveConfirmationModalAction::Show(content_opt)) = action.downcast_ref() {
                if let Some(content) = content_opt.borrow_mut().take() {
                    self.raise_main_window_if_secondary_open(cx);
                    let modal = self.ensure_overlay_modal(cx, id!(positive_confirmation_modal));
                    self.ui.confirmation_modal(cx, ids!(positive_confirmation_modal.content)).show(cx, content);
                    modal.open(cx);
                }
                continue;
            }

            // Handle a request to show the delete confirmation modal.
            if let Some(ConfirmDeleteAction::Show(content_opt)) = action.downcast_ref() {
                if let Some(content) = content_opt.borrow_mut().take() {
                    self.raise_main_window_if_secondary_open(cx);
                    let modal = self.ensure_overlay_modal(cx, id!(delete_confirmation_modal));
                    self.ui.confirmation_modal(cx, ids!(delete_confirmation_modal.content)).show(cx, content);
                    modal.open(cx);
                }
                continue;
            }

            // Handle InviteModalAction to open/close the invite modal.
            match action.downcast_ref() {
                Some(InviteModalAction::Open(room_name_id)) => {
                    self.raise_main_window_if_secondary_open(cx);
                    let modal = self.ensure_overlay_modal(cx, id!(invite_modal));
                    self.ui.invite_modal(cx, ids!(invite_modal.content)).show(cx, room_name_id.clone());
                    modal.open(cx);
                    continue;
                }
                Some(InviteModalAction::Close) => {
                    if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(invite_modal)) {
                        modal.close(cx);
                    }
                    continue;
                }
                _ => {}
            }

            // Handle EventSourceModalAction to open/close the event source modal.
            match action.downcast_ref() {
                Some(EventSourceModalAction::Open { room_id, event_id, latest_json }) => {
                    let modal = self.ensure_overlay_modal(cx, id!(event_source_modal));
                    self.ui.event_source_modal(cx, ids!(event_source_modal.content))
                        .show(cx, room_id.clone(), event_id.clone(), latest_json.clone());
                    modal.open(cx);
                    continue;
                }
                Some(EventSourceModalAction::Close) => {
                    if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(event_source_modal)) {
                        modal.close(cx);
                    }
                    continue;
                }
                _ => {}
            }

            // Handle DirectMessageRoomActions
            match action.downcast_ref() {
                Some(DirectMessageRoomAction::FoundExisting { room_name_id, .. }) => {
                    if crate::home::home_screen::effective_is_desktop(cx) {
                        cx.action(MainDesktopUiAction::ShowChats);
                    }
                    self.navigate_to_room(cx, None, &BasicRoomDetails::RoomId(room_name_id.clone()));
                }
                Some(DirectMessageRoomAction::DidNotExist { user_profile }) => {
                    let user_profile = user_profile.clone();
                    let body_text = match &user_profile.username {
                        Some(un) if !un.is_empty() => crate::i18n::format(
                            "You don't have an existing direct message room with {name} ({user_id}).\n\nWould you like to create one now?",
                            &[("name", un.clone()), ("user_id", user_profile.user_id.to_string())],
                        ),
                        _ => crate::i18n::format(
                            "You don't have an existing direct message room with {user_id}.\n\nWould you like to create one now?",
                            &[("user_id", user_profile.user_id.to_string())],
                        ),
                    };
                    let modal = self.ensure_overlay_modal(cx, id!(positive_confirmation_modal));
                    self.ui.confirmation_modal(cx, ids!(positive_confirmation_modal.content)).show(
                        cx,
                        ConfirmationModalContent {
                            title_text: crate::i18n::tr("Create New Direct Message").into(),
                            body_text: body_text.into(),
                            accept_button_text: Some(crate::i18n::tr("Create DM").into()),
                            on_accept_clicked: Some(Box::new(move |_cx| {
                                submit_async_request(MatrixRequest::OpenOrCreateDirectMessage {
                                    user_profile,
                                    allow_create: true,
                                });
                                enqueue_popup_notification(
                                    crate::i18n::tr("Sending request to create DM room...\n\nThe room will be shown once it has been created by the homeserver.").to_string(),
                                    PopupKind::Info,
                                    Some(10.0),
                                );
                            })),
                            ..Default::default()
                        },
                    );
                    modal.open(cx);
                }
                Some(DirectMessageRoomAction::FailedToCreate { user_profile, error }) => {
                    enqueue_popup_notification(
                        format!("Failed to create a new DM room with {}.\n\nError: {error}", user_profile.displayable_name()),
                        PopupKind::Error,
                        None,
                    );
                }
                Some(DirectMessageRoomAction::NewlyCreated { room_name_id, .. }) => {
                    if crate::home::home_screen::effective_is_desktop(cx) {
                        cx.action(MainDesktopUiAction::ShowChats);
                    }
                    self.navigate_to_room(cx, None, &BasicRoomDetails::RoomId(room_name_id.clone()));
                }
                _ => {}
            }
        }
    }
}

impl App {
    fn lazy_slot_for(modal_id: LiveId) -> Option<&'static [LiveId]> {
        match modal_id {
            id if id == id!(join_leave_modal) => Some(ids!(join_leave_slot)),
            id if id == id!(work_review_modal) => Some(ids!(work_review_slot)),
            id if id == id!(image_viewer_modal) => Some(ids!(image_viewer_slot)),
            id if id == id!(theme_studio_modal) => Some(ids!(theme_studio_slot)),
            id if id == id!(web_browser_modal) => Some(ids!(web_browser_slot)),
            id if id == id!(call_modal) => Some(ids!(call_slot)),
            id if id == id!(moderation_modal) => Some(ids!(moderation_slot)),
            id if id == id!(reaction_picker_modal) => Some(ids!(reaction_picker_slot)),
            id if id == id!(invite_confirmation_modal) => Some(ids!(invite_confirmation_slot)),
            id if id == id!(logout_confirm_modal) => Some(ids!(logout_confirm_slot)),
            id if id == id!(event_source_modal) => Some(ids!(event_source_slot)),
            id if id == id!(verification_modal) => Some(ids!(verification_slot)),
            id if id == id!(tsp_verification_modal) => Some(ids!(tsp_verification_slot)),
            id if id == id!(approval_inbox_modal) => Some(ids!(approval_inbox_slot)),
            id if id == id!(agent_access_modal) => Some(ids!(agent_access_slot)),
            id if id == id!(space_management_modal) => Some(ids!(space_management_slot)),
            id if id == id!(new_room_modal) => Some(ids!(new_room_slot)),
            id if id == id!(hagency_management_modal) => Some(ids!(hagency_management_slot)),
            id if id == id!(invite_modal) => Some(ids!(invite_slot)),
            id if id == id!(positive_confirmation_modal) => Some(ids!(positive_confirmation_slot)),
            id if id == id!(delete_confirmation_modal) => Some(ids!(delete_confirmation_slot)),
            id if id == id!(block_user_modal) => Some(ids!(block_user_slot)),
            id if id == id!(file_upload_modal) => Some(ids!(file_upload_slot)),
            id if id == id!(article_app_modal) => Some(ids!(article_app_slot)),
            id if id == id!(assistant_sheet_modal) => Some(ids!(assistant_sheet_slot)),
            id if id == id!(mini_app_modal) => Some(ids!(mini_app_slot)),
            id if id == id!(forward_modal) => Some(ids!(forward_slot)),
            id if id == id!(agent_ops_modal) => Some(ids!(agent_ops_slot)),
            id if id == id!(moments_modal) => Some(ids!(moments_slot)),
            id if id == id!(room_history_modal) => Some(ids!(room_history_slot)),
            id if id == id!(create_poll_modal) => Some(ids!(create_poll_slot)),
            id if id == id!(create_agent_modal) => Some(ids!(create_agent_slot)),
            _ => None,
        }
    }

    fn ensure_overlay_modal(&self, cx: &mut Cx, modal_id: LiveId) -> ModalRef {
        if let Some(slot) = Self::lazy_slot_for(modal_id) {
            self.ui.lazy_modal_slot(cx, slot).ensure(cx, modal_id)
        } else {
            self.ui.modal(cx, &[modal_id])
        }
    }

    fn is_overlay_modal_instantiated(&self, cx: &Cx, modal_id: LiveId) -> bool {
        if let Some(slot) = Self::lazy_slot_for(modal_id) {
            self.ui.lazy_modal_slot(cx, slot).is_instantiated()
        } else {
            true
        }
    }

    fn overlay_modal_if_instantiated(&self, cx: &Cx, modal_id: LiveId) -> Option<ModalRef> {
        if let Some(slot) = Self::lazy_slot_for(modal_id) {
            self.ui.lazy_modal_slot(cx, slot).modal_if_instantiated()
        } else {
            Some(self.ui.modal(cx, &[modal_id]))
        }
    }

    fn sync_agent_access(&mut self) {
        let epoch = crate::account_session::epoch();
        if self
            .published_agent_access
            .as_ref()
            .is_some_and(|(last_epoch, last_settings)| {
                *last_epoch == epoch && last_settings == &self.app_state.agent_access
            })
        {
            return;
        }
        crate::agent_access::publish(current_user_id(), &self.app_state.agent_access);
        self.published_agent_access = Some((epoch, self.app_state.agent_access.clone()));
        #[cfg(test)]
        {
            self.agent_access_publish_count += 1;
        }
    }

    fn preserve_reader_session(&self, cx: &mut Cx) {
        self.ui.mini_apps_side_region(cx, ids!(mini_apps_side)).reader(cx).prepare_shutdown();
        self.ui.mini_apps_window_host(cx, ids!(mini_apps_window_host)).reader(cx).prepare_shutdown();
        self.ui.web_browser_window_host(cx, ids!(web_browser_window_host)).browser(cx).prepare_shutdown();
        if self.is_overlay_modal_instantiated(cx, id!(web_browser_modal)) {
            self.ui.web_browser(cx, ids!(web_browser_modal.content)).prepare_shutdown();
        }
        if let Some((_, panel)) = self.hosted_windows.iter().find(|(kind, _)| *kind == HostedWindow::WebBrowser) {
            panel.as_web_browser().prepare_shutdown();
        }
    }

    fn close_web_browser(&self, cx: &mut Cx) {
        self.ui.mini_apps_side_region(cx, ids!(mini_apps_side)).web_action(cx, &WebBrowserAction::Close);
        let mini_window = self.ui.mini_apps_window_host(cx, ids!(mini_apps_window_host));
        mini_window.web_action(cx, &WebBrowserAction::Close);
        self.ui.web_browser_window_host(cx, ids!(web_browser_window_host)).close(cx);
        if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(web_browser_modal)) {
            self.ui.web_browser(cx, ids!(web_browser_modal.content)).action(cx, modal, &WebBrowserAction::Close);
        }
    }

    /// Leaves full-screen panels for a chat. Both docked and floating workspace
    /// tabs retain their running apps and drafts; a desktop overlay steps aside.
    fn leave_mini_apps(&mut self, cx: &mut Cx) {
        if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(hagency_management_modal)) {
            self.ui.hagency_panel(cx, ids!(hagency_management_modal.content.management)).action(cx, &HagencyAction::Close);
            modal.close(cx);
        }
        let modal = self.ui.modal(cx, ids!(octoscript_apps_modal));
        self.ui.mini_apps_panel(cx, ids!(octoscript_apps_modal.content)).action(cx, modal, &MiniAppsAction::Close);
        self.close_hosted_window(cx, HostedWindow::MiniApps, true);
        self.ui.mini_apps_side_region(cx, ids!(mini_apps_side)).reveal_chat(cx);
    }

    /// Stops every mini app, docked tabs included: on sign-out, a failed
    /// login, or the main window closing.
    fn close_mini_apps(&mut self, cx: &mut Cx) {
        self.leave_mini_apps(cx);
        self.ui.mini_apps_window_host(cx, ids!(mini_apps_window_host)).close(cx);
        self.ui.mini_apps_side_region(cx, ids!(mini_apps_side)).close_all(cx);
    }

    /// Desktop windows dock mini apps beside the chat (and can pop them all out);
    /// phones and hosted panes keep their full-screen or host-window panels.
    fn docks_mini_apps(&self) -> bool {
        !self.embedded && cfg!(any(target_os = "macos", target_os = "windows", all(target_os = "linux", not(target_env = "ohos"))))
    }

    /// Every new item follows the workspace's current host, including items
    /// opened from a main-window chat while the workspace is floating.
    fn dock_mini_apps_action(&mut self, cx: &mut Cx, action: &MiniAppsAction) {
        let window = self.ui.mini_apps_window_host(cx, ids!(mini_apps_window_host));
        let side = self.ui.mini_apps_side_region(cx, ids!(mini_apps_side));
        if window.is_open() {
            window.action(cx, action);
        } else {
            side.open(cx, action);
        }
    }

    /// Management follows the same workspace host as apps and readers.
    fn dock_hagency_action(&mut self, cx: &mut Cx, action: &HagencyAction) {
        let window = self.ui.mini_apps_window_host(cx, ids!(mini_apps_window_host));
        if window.is_open() {
            window.hagency_action(cx, action);
        } else {
            self.ui.mini_apps_side_region(cx, ids!(mini_apps_side)).hagency_action(cx, action);
        }
    }

    /// Moves every tab, still running, into the workspace window.
    fn pop_out_mini_app(&mut self, cx: &mut Cx) {
        if !self.docks_mini_apps()
            || !crate::hagency::ui::SUPPORTS_LOCAL_HOSTING
            || !crate::home::home_screen::effective_is_desktop(cx)
        {
            return;
        }
        let side = self.ui.mini_apps_side_region(cx, ids!(mini_apps_side));
        let Some(workspace) = side.take_workspace(cx) else { return };
        self.ui.mini_apps_window_host(cx, ids!(mini_apps_window_host)).adopt_workspace(cx, workspace);
    }

    fn dock_back_mini_app(&mut self, cx: &mut Cx, window: WindowId) {
        let host = self.ui.mini_apps_window_host(cx, ids!(mini_apps_window_host));
        let Some(workspace) = host.take_for_dock(cx, window) else { return };
        self.ui.mini_apps_side_region(cx, ids!(mini_apps_side)).restore_workspace(cx, workspace);
        self.ui.redraw(cx);
        // JIT PORT: upstream queues ShowWindow, which brings the window in front
        // and activates the app without re-entering AppKit from this handler.
        #[cfg(target_os = "macos")]
        self.ui.window(cx, ids!(main_window)).set_visible(cx, true);
    }

    fn sync_native_browser_overlays(&self, cx: &mut Cx) {
        let occluded = [
            id!(file_upload_modal), id!(octoscript_apps_modal), id!(hagency_management_modal),
            id!(reaction_picker_modal), id!(moderation_modal), id!(call_modal),
        ]
        .into_iter()
        .any(|id| self.overlay_modal_if_instantiated(cx, id).is_some_and(|m| m.is_open()));
        // Only browsers in this content host are covered. A popped-out reader
        // remains visible in its own window, and background dock tabs stay hidden.
        self.ui.mini_apps_side_region(cx, ids!(mini_apps_side)).reader(cx)
            .set_overlay_occluded(cx, occluded);
        if self.is_overlay_modal_instantiated(cx, id!(web_browser_modal)) {
            self.ui.web_browser(cx, ids!(web_browser_modal.content))
                .set_overlay_occluded(cx, occluded);
        }
    }

    fn apply_matrix_link_effects(&mut self, cx: &mut Cx, effects: Vec<crate::matrix_links::Effect>) {
        use crate::matrix_links::Effect;
        for effect in effects {
            match effect {
                Effect::CloseJoin => {
                    if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(join_leave_modal)) {
                        modal.close(cx);
                    }
                }
                Effect::Join {ticket, details, is_space} if ticket.is_current() => {
                    self.raise_main_window_if_secondary_open(cx);
                    let modal = self.ensure_overlay_modal(cx, id!(join_leave_modal));
                    self.ui.join_leave_room_modal(cx, ids!(join_leave_modal.content)).set_kind(cx,
                        JoinLeaveModalKind::JoinMatrixLink {details: *details, is_space, ticket}, false);
                    modal.open(cx);
                }
                Effect::Navigate(navigation) if navigation.is_current() => {
                    crate::matrix_links::publish_navigation(cx, navigation);
                }
                Effect::Error(epoch, error) => crate::matrix_links::publish_error(epoch, error),
                _ => (),
            }
        }
    }

    fn hydrate_startup_snapshot_if_available(&mut self) {
        let Some(user_id) = persistence::startup_hydration::most_recent_restorable_user_id() else {
            return;
        };
        let start = std::time::Instant::now();
        let Some(snapshot) = persistence::startup_hydration::load_snapshot(&user_id) else {
            return;
        };
        let count = persistence::startup_hydration::enqueue_hydration_snapshot(&snapshot);
        if count > 0 {
            self.hydrated_startup_user = Some(user_id);
            log!(
                "Hydrated {} rooms from encrypted startup snapshot in {:.2}ms.",
                count,
                start.elapsed().as_secs_f64() * 1000.0,
            );
        }
    }

    fn schedule_startup_hydration_save(&mut self, cx: &mut Cx, allow_async_enrich: bool) {
        if crate::logout::logout_state_machine::is_logout_in_progress() {
            return;
        }
        let Some(user_id) = self.persistence_owner() else {
            return;
        };
        if !cx.has_global::<RoomsListRef>() {
            return;
        }
        let rooms_list = cx.get_global::<RoomsListRef>().clone();
        let client = crate::sliding_sync::get_client();
        let Some(snapshot) = persistence::startup_hydration::capture_snapshot_from_ui(
            user_id,
            &rooms_list,
            self.app_state.selected_room.as_ref(),
            client.as_ref(),
        ) else {
            return;
        };
        self.last_hydration_snapshot_at = Some(std::time::Instant::now());
        if allow_async_enrich {
            persistence::startup_hydration::schedule_enriched_background_save(snapshot, client);
        } else {
            persistence::startup_hydration::schedule_background_save(
                crate::app_data_dir().to_path_buf(),
                snapshot,
            );
        }
    }

    fn clear_session_ui(&mut self, cx: &mut Cx) {
        crate::hagency::pending_approvals::reset_cadence(cx);
        self.ui_session = None;
        self.last_hydration_snapshot_at = None;
        if self.hydrated_startup_user.take().is_some() {
            enqueue_rooms_list_update(RoomsListUpdate::ClearRooms);
            enqueue_rooms_list_update(RoomsListUpdate::RoomOrderUpdate(
                crate::utils::VecDiff::Clear,
            ));
        }
        persistence::startup_hydration::clear_runtime_cache();
        persistence::message_search_index::evict_if_owner_mismatch(None);
        if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(work_review_modal)) {
            self.ui.work_review(cx, ids!(work_review_modal.content)).clear(cx);
            modal.close(cx);
        }
        self.ui.device_sessions(cx, ids!(device_sessions)).clear(cx);
        crate::system_notifications::clear();
        self.matrix_link_navigation.cancel();
        {
            use crate::settings::crypto_settings::CryptoSettingsWidgetRefExt;
            self.ui.crypto_settings(cx, ids!(encryption_recovery)).clear(cx);
        }
        if self.is_overlay_modal_instantiated(cx, id!(verification_modal)) {
            self.ui.verification_modal(cx, ids!(verification_modal.content)).clear(cx);
        }
        self.lifecycle.last_app_state_save = None;
        self.pending_signup_navigation = None;
        if self.is_overlay_modal_instantiated(cx, id!(image_viewer_modal)) {
            self.ui.image_viewer(cx, ids!(image_viewer_modal.content)).reset(cx);
        }
        for modal_id in [
            id!(moderation_modal),
            id!(reaction_picker_modal),
            id!(image_viewer_modal),
            id!(file_upload_modal),
            id!(invite_modal),
            id!(invite_confirmation_modal),
            id!(event_source_modal),
            id!(positive_confirmation_modal),
            id!(delete_confirmation_modal),
            id!(block_user_modal),
            id!(join_leave_modal),
            id!(tsp_verification_modal),
            id!(logout_confirm_modal),
            id!(assistant_sheet_modal),
        ] {
            if let Some(modal) = self.overlay_modal_if_instantiated(cx, modal_id) {
                modal.close(cx);
            }
        }
        if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(room_history_modal)) {
            self.ui
                .room_history_panel(cx, ids!(room_history_modal.content))
                .action(cx, modal, &RoomHistoryAction::Close);
        }
        if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(create_poll_modal)) {
            use crate::home::create_poll_modal::CreatePollModalWidgetRefExt;
            self.ui.create_poll_modal(cx, ids!(create_poll_modal.content)).reset_form(cx);
            modal.close(cx);
        }
        self.close_web_browser(cx);
        #[cfg(feature = "agent_chat")]
        if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(approval_inbox_modal)) {
            self.ui.approval_inbox(cx, ids!(approval_inbox_modal.content)).action(cx, modal, &ApprovalInboxAction::Close, &self.app_state);
        }
        if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(create_agent_modal)) {
            use crate::hagency::create_agent::{CreateAgentAction, CreateAgentDialogWidgetRefExt};
            self.ui.create_agent_dialog(cx, ids!(create_agent_modal.content)).action(cx, modal, &CreateAgentAction::Discard);
        }
        if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(agent_access_modal)) {
            self.ui.agent_access_panel(cx, ids!(agent_access_modal.content)).action(cx, modal, &AgentAccessAction::Close, &self.app_state.agent_access);
        }
        crate::agent_access::publish(None, &Default::default());
        self.published_agent_access = None;
        if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(space_management_modal)) {
            self.ui.space_management_panel(cx, ids!(space_management_modal.content)).action(cx, modal, &SpaceManagementAction::Close);
        }
        self.space_management_window_host(cx).close(cx);
        self.settings_window_host(cx).close(cx);
        self.close_call(cx);
        // The New room form holds the old account's draft and request id.
        if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(new_room_modal)) {
            crate::home::new_room_dialog::NewRoomDialogWidgetRefExt::new_room_dialog(&self.ui, cx, ids!(new_room_modal.content)).action(cx, modal, &crate::home::new_room_dialog::NewRoomAction::Close);
        }
        crate::assistant::set_current_room(None);
        for window in [HostedWindow::Moments, HostedWindow::Article, HostedWindow::WebBrowser, HostedWindow::MiniApps] {
            self.close_hosted_window(cx, window, true);
        }
        if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(moments_modal)) {
            self.ui.moments_panel(cx, ids!(moments_modal.content)).action(cx, Some(&modal), &MomentsAction::Close);
        }
        self.moments_window_host(cx).close(cx);
        #[cfg(feature = "agent_chat")]
        {
            crate::agent_chat::reply::clear_session(cx);
            if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(agent_ops_modal)) {
                self.ui.agent_ops_panel(cx, ids!(agent_ops_modal.content)).action(cx, modal, &AgentOpsAction::Close);
            }
        }
        crate::shared::agent_usage::clear_session(cx);
        self.close_mini_apps(cx);
        if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(article_app_modal)) {
            self.ui.article_panel(cx, ids!(article_app_modal.content)).action(cx, modal, &ArticleAction::Close);
        }
        self.article_window_host(cx).close(cx);
        if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(mini_app_modal)) {
            self.ui.mini_app_panel(cx, ids!(mini_app_modal.content)).action(cx, modal, &MiniAppAction::Close);
        }
        if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(forward_modal)) {
            self.ui.forward_panel(cx, ids!(forward_modal.content)).action(cx, modal, &ForwardAction::Close);
        }
        if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(verification_modal)) {
            modal.close(cx);
        }
        clear_all_app_state(cx);
        self.waiting_to_navigate_to_room = None;
        self.sidebar_collapsed = false;
        self.suppress_caption_menu_reopen = false;
        self.suppress_new_tab_popover_reopen = false;
        self.caption_tabs_snapshot = CaptionTabsSnapshot::default();
        self.caption_controls_state.borrow_mut().take();
        self.ui.caption_menu(cx, ids!(caption_menu)).close(cx);
        self.ui.caption_new_tab_popover(cx, ids!(caption_new_tab_popover)).close(cx);
        if !self.embedded {
            self.ui
                .caption_tab_bar(cx, ids!(caption_tab_bar))
                .set_tabs(cx, &self.caption_tabs_snapshot);
        }
        // Retire any pending discovery and account-switch status along with the old session.
        self.ui.login_screen(cx, ids!(login_screen_view.login_screen)).reset_after_login_success(cx);
        self.app_state.clear_for_session_end();
        self.app_state.app_prefs.broadcast_all(cx);
        self.replace_session_views(cx);
    }

    fn replace_session_views(&mut self, cx: &mut Cx) {
        // Keep the native window (or the host's content root). Retire the entire
        // session subtree, including lazy pages, inactive dock tabs and popups.
        let content = if self.embedded {
            self.ui.as_view()
        } else {
            self.ui.view(cx, ids!(main_window.body.content))
        };
        let Some(mut root) = content.borrow_mut() else { return };
        let Some((_, overlay)) = root.children.iter_mut().find(|(id, _)| *id == id!(overlay_container)) else { return };
        *cx.global::<RoomsListRef>() = Default::default();
        crate::home::rooms_sidebar::clear_session(cx);
        *overlay = cx.with_vm(|vm| {
            crate::shared::cached_widget::clear_session(vm);
            let value = script_eval!(vm, {mod.widgets.RinxOverlay {}});
            WidgetRef::script_from_value(vm, value)
        });
        let overlay = overlay.clone();
        let root_uid = root.widget_uid();
        drop(root);
        cx.widget_tree_mark_dirty(root_uid);
        cx.widget_tree_insert_child_deep(root_uid, id!(overlay_container), overlay.clone());
        crate::shared::mention_popup::set_global_mention_popup(cx, &overlay);
        cx.set_key_focus(Area::Empty);
        cx.redraw_all();
    }
}

/// Clears all thread-local UI caches (user profiles, invited rooms, and timeline states).
/// The `cx` parameter ensures that these thread-local caches are cleared on the main UI thread, 
fn clear_all_app_state(cx: &mut Cx) {
    crate::shared::inline_image::clear_inline_image_cache(cx);
    crate::shared::recent_emojis::clear_recent_emojis(cx);
    crate::profile::user_verification_cache::clear_user_verification_cache(cx);
    clear_user_profile_cache(cx);
    clear_all_invited_rooms(cx);
    crate::home::spaces_bar::clear_pending_updates();
    crate::home::space_lobby::clear_session();
    crate::home::room_memory::store::clear();
    crate::home::room_skills::ops::clear();
    clear_timeline_states(cx);
    clear_avatar_cache(cx);
    clear_room_preview_cache(cx);
}

#[derive(Debug)]
struct AppLifecycle {
    is_foreground: bool,
    is_active: bool,
    last_app_state_save: Option<AppStateSaveFingerprint>,
    shutdown_started: bool,
}

impl Default for AppLifecycle {
    fn default() -> Self {
        Self {
            is_foreground: true,
            is_active: true,
            last_app_state_save: None,
            shutdown_started: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AppStateSaveFingerprint {
    user_id: OwnedUserId,
    hash: u64,
    len: usize,
}

impl AppStateSaveFingerprint {
    fn new(user_id: OwnedUserId, bytes: &[u8]) -> Self {
        let mut hasher = DefaultHasher::new();
        bytes.hash(&mut hasher);
        Self {
            user_id,
            hash: hasher.finish(),
            len: bytes.len(),
        }
    }
}

/// Registers Rinx's widgets inside an existing widget universe: the standalone
/// app after its theme and base widgets, or an OctoSense host's isolate.
/// Creates no window and does not replace the host's theme.
pub fn register_widgets(vm: &mut ScriptVm) {
    crate::i18n::install(vm);
    makepad_code_editor::script_mod(vm);
    crate::shared::script_mod(vm);
    crate::mini_app::script_mod(vm);
    crate::article_app::script_mod(vm);
    crate::octoscript_apps::script_mod(vm);
    crate::forwarding::script_mod(vm);

    #[cfg(feature = "tsp")]
    crate::tsp::script_mod(vm);
    #[cfg(not(feature = "tsp"))]
    crate::tsp_dummy::script_mod(vm);

    #[cfg(feature = "agent_chat")]
    crate::agent_chat::script_mod(vm);
    #[cfg(not(feature = "agent_chat"))]
    crate::agent_chat_dummy::script_mod(vm);

    crate::assistant::sheet::script_mod(vm);
    crate::home::account_list::script_mod(vm);
    crate::settings::script_mod(vm);
    // External integration forms share the settings input/dropdown styles.
    crate::agent_access::script_mod(vm);
    // RoomInputBar depends on these Home widgets; preload them before room::script_mod.
    crate::home::location_preview::script_mod(vm);
    crate::home::tombstone_footer::script_mod(vm);
    crate::home::editing_pane::script_mod(vm);
    crate::home::upload_progress::script_mod(vm);
    crate::room::script_mod(vm);
    crate::join_leave_room_modal::script_mod(vm);
    crate::block_user_modal::script_mod(vm);
    crate::hagency::create_agent::script_mod(vm);
    crate::moderation_modal::script_mod(vm);
    crate::verification_modal::script_mod(vm);
    crate::profile::script_mod(vm);
    crate::hagency::work_review::script_mod(vm);
    crate::hagency::issue_watch::section::script_mod(vm);
    crate::hagency::github_access::script_mod(vm);
    crate::hagency::ui::script_mod(vm);
    crate::hagency::owner_dashboard::register(vm);
    // A mini-apps host body, the docked region holding them, and the pop-out window.
    crate::miniapps::surface::script_mod(vm);
    crate::miniapps::side::script_mod(vm);
    crate::miniapps::window::script_mod(vm);
    crate::home::script_mod(vm);
    crate::login::script_mod(vm);
    crate::logout::script_mod(vm);
    crate::settings::window::script_mod(vm);
    account_overlay::script_mod(vm);
    embedded_content::script_mod(vm);
}

impl AppMain for App {
    fn script_mod(vm: &mut ScriptVm) -> makepad_widgets::ScriptValue {
        // Order matters: base widgets first, then app widgets, then app UI.
        makepad_widgets::theme_mod(vm);
        script_eval!(vm, {
            mod.theme = mod.themes.light
        });
        crate::theme::init_standalone(vm);
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        crate::apple_fonts::install_over_theme_builds(vm); // JIT PORT: see the fn
        makepad_widgets::widgets_mod(vm);
        makepad_widgets::desktop_style::apply_widgets(vm);
        register_widgets(vm);
        #[cfg(target_os = "android")]
        crate::theme::sync_android_system_bars(vm);
        self::script_mod(vm)
    }

    fn handle_event(&mut self, cx: &mut Cx, event: &Event) {
        if let Event::Actions(actions) = event {
            let barriers: Vec<_> = actions.iter().filter_map(|action| match action.downcast_ref() {
                Some(LogoutAction::ClearAppState { on_clear_appstate }) => Some(on_clear_appstate),
                _ => None,
            }).collect();
            if let Some(first) = barriers.first() {
                // Deliver cleanup to the retiring widgets only. A queued navigation
                // or dock save in the same batch cannot populate the next session.
                let clear = Event::Actions(vec![Box::new(LogoutAction::ClearAppState {
                    on_clear_appstate: (*first).clone(),
                })]);
                cx.capture_actions(|cx| self.ui.handle_event(cx, &clear, &mut Scope::with_data(&mut self.app_state)));
                robius_speech::cancel_all();
                self.clear_session_ui(cx);
                self.update_login_visibility(cx);
                for barrier in barriers { barrier.notify_one(); }
                return;
            }
        }
        if matches!(event, Event::Timer(_) | Event::Foreground) {
            crate::profile::flush_cache_redraw(cx, event);
        }
        crate::memory_budget::collect_images_if_due(cx);
        // Before anything is asked whether it may scroll.
        if matches!(event, Event::Scroll(_)) { crate::shared::scroll_blocks::release_undrawn(cx); }
        if matches!(event, Event::Timer(_)) { crate::sliding_sync::collect_unclaimed_timelines(); }
        if matches!(event, Event::Signal) {
            crate::login::ohos_bridge::process_incoming_open_urls();
            crate::avatar_cache::process_avatar_updates(cx);
            crate::profile::user_profile_cache::process_user_profile_updates(cx);
            crate::room_preview_cache::process_room_preview_updates(cx);
            crate::profile::user_verification_cache::process_user_verification_updates(cx);
        }
        crate::shared::system_browser::handle_event(cx, event);
        if let Event::AppOpen(open) = event {
            crate::matrix_links::handle_app_open(cx, open);
        }
        let effects = self.matrix_link_navigation.poll();
        self.apply_matrix_link_effects(cx, effects);
        if matches!(event, Event::BackPressed {..} | Event::KeyDown(KeyEvent {key_code: KeyCode::Escape, ..}))
            && self.matrix_link_navigation.cancel_loading() {
            event.back_pressed();
            return;
        }
        crate::theme::system::handle_event(cx, event);
        if self.restoring_timeout.is_event(event).is_some() {
            self.end_session_restore(cx);
        }
        crate::hagency::pending_approvals::handle_timer(cx, event);
        if self.approvals_timer.is_event(event).is_some() {
            crate::hagency::pending_approvals::poll(cx);
            // On the same timer; the module spaces its own reads.
            crate::hagency::pending_admissions::poll();
            // Starts once per account session; the poller spaces its own checks.
            crate::hagency::issue_watch::ensure_running();
            self.resume_hosting_paused_at_quit();
            if self
                .last_hydration_snapshot_at
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(30))
            {
                self.schedule_startup_hydration_save(cx, true);
            }
        }
        // Peek at Back instead of `back_pressed()`, which marks it handled: Back
        // is taken only when it closes one of these modals. Otherwise it goes on
        // to Rinx's views and, at the root of Rinx's navigation, to the host
        // (OctoSense leaves the app; Android backgrounds it).
        let back_unhandled = matches!(event, Event::BackPressed { handled } if !handled.get());
        let escape = matches!(event, Event::KeyDown(k) | Event::KeyUp(k) if k.key_code == KeyCode::Escape);
        if back_unhandled || escape {
            for (modal_id, path) in [
                (id!(moderation_modal), ids!(moderation_modal)),
                (id!(reaction_picker_modal), ids!(reaction_picker_modal)),
            ] {
                let Some(modal) = self.overlay_modal_if_instantiated(cx, modal_id) else { continue };
                if !modal.is_open() {continue;}
                // Consume both halves of Escape so its key-up cannot close the reader underneath.
                if back_unhandled || matches!(event, Event::KeyUp(_)) {
                    event.back_pressed();
                    self.ui.widget(cx, path).handle_event(cx, &Event::Actions(vec![Box::new(ModalAction::Dismissed)]), &mut Scope::empty());
                    modal.close(cx);
                }
                self.sync_native_browser_overlays(cx);
                return;
            }
        }
        if (back_unhandled || escape)
            && self.overlay_modal_if_instantiated(cx, id!(file_upload_modal)).is_some_and(|m| m.is_open())
        {
            self.ui.widget(cx, ids!(file_upload_modal)).handle_event(
                cx, event, &mut Scope::with_data(&mut self.app_state),
            );
            self.sync_native_browser_overlays(cx);
            return;
        }
        let delete_confirm_open = self
            .overlay_modal_if_instantiated(cx, id!(delete_confirmation_modal))
            .is_some_and(|m| m.is_open());
        let positive_confirm_open = self
            .overlay_modal_if_instantiated(cx, id!(positive_confirmation_modal))
            .is_some_and(|m| m.is_open());
        if (back_unhandled || escape)
            && self.overlay_modal_if_instantiated(cx, id!(invite_modal)).is_some_and(|m| m.is_open())
        {
            // Give nested confirmations, then the invitation, the same priority
            // as their draw order. Modal owns the cancel scope (including any
            // dropdown inside it); never dismiss the creation wizard underneath.
            let foreground = if delete_confirm_open {
                ids!(delete_confirmation_modal)
            } else if positive_confirm_open {
                ids!(positive_confirmation_modal)
            } else {
                ids!(invite_modal)
            };
            self.ui.widget(cx, foreground).handle_event(cx, event, &mut Scope::with_data(&mut self.app_state));
            return;
        }
        if (back_unhandled || matches!(event, Event::KeyDown(k) if k.key_code == KeyCode::Escape))
            && let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(theme_studio_modal))
            && modal.is_open()
        {
            event.back_pressed();
            self.ui
                .theme_studio(cx, ids!(theme_studio_modal.content))
                .action(cx, modal, &ThemeStudioAction::Close);
            return;
        }
        // Mini-app panels draw above the reader. Back must close that panel
        // before the covered reader, preserving its live page and history.
        let mini_modal = self.ui.modal(cx, ids!(octoscript_apps_modal));
        if mini_modal.is_open() && event.back_pressed() {
            self.ui.mini_apps_panel(cx, ids!(octoscript_apps_modal.content))
                .back(cx, mini_modal);
            self.sync_native_browser_overlays(cx);
            return;
        }
        if mini_modal.is_open() && escape {
            // Native reviews inside the mini app own Escape. Do not let the
            // reader beneath it handle either half of that key press.
            self.ui.widget(cx, ids!(octoscript_apps_modal)).handle_event(
                cx, event, &mut Scope::with_data(&mut self.app_state),
            );
            self.sync_native_browser_overlays(cx);
            return;
        }
        if back_unhandled || matches!(event, Event::KeyDown(k) if k.key_code == KeyCode::Escape) {
            if self.overlay_modal_if_instantiated(cx, id!(create_agent_modal)).is_some_and(|m| m.is_open()) {
                // Back and Escape close the Create agent dialog like Cancel (not while it is creating).
                event.back_pressed();
                cx.action(crate::hagency::create_agent::CreateAgentAction::Close);
                return;
            }
            if let Some(work) = self.overlay_modal_if_instantiated(cx, id!(work_review_modal))
                && work.is_open()
                && !delete_confirm_open
                && !positive_confirm_open
            {
                event.back_pressed();
                self.ui.work_review(cx, ids!(work_review_modal.content)).clear(cx);
                work.close(cx);
                return;
            }
            if let Some(management) = self.overlay_modal_if_instantiated(cx, id!(hagency_management_modal))
                && management.is_open()
            {
                event.back_pressed();
                self.ui.hagency_panel(cx, ids!(hagency_management_modal.content.management)).action(cx, &HagencyAction::Close);
                management.close(cx);
                self.sync_native_browser_overlays(cx);
                return;
            }
            // Let a nested destructive-action confirmation consume Back first.
            if !delete_confirm_open && !positive_confirm_open {
                #[cfg(feature = "agent_chat")]
                if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(approval_inbox_modal))
                    && modal.is_open()
                {
                    event.back_pressed();
                    self.ui.approval_inbox(cx, ids!(approval_inbox_modal.content)).action(cx, modal, &ApprovalInboxAction::Close, &self.app_state);
                    return;
                }
                if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(agent_access_modal))
                    && modal.is_open()
                {
                    event.back_pressed();
                    self.ui.agent_access_panel(cx, ids!(agent_access_modal.content)).action(cx, modal, &AgentAccessAction::Close, &self.app_state.agent_access);
                    return;
                }
                if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(space_management_modal))
                    && modal.is_open()
                {
                    event.back_pressed();
                    self.ui.space_management_panel(cx, ids!(space_management_modal.content)).action(cx, modal, &SpaceManagementAction::Close);
                    return;
                }
                if self.overlay_modal_if_instantiated(cx, id!(call_modal)).is_some_and(|m| m.is_open()) {
                    event.back_pressed();
                    return;
                }
                if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(web_browser_modal)).filter(|m| m.is_open()) {
                    event.back_pressed();
                    self.ui.web_browser(cx, ids!(web_browser_modal.content)).modal_back(cx, modal);
                    return;
                }
            }
        }
        if let Event::LiveEdit = event {
            self.caption_controls_state.borrow_mut().take();
            self.app_state.app_prefs.broadcast_all(cx);
        }
        if !self.embedded
            && let Event::MouseDown(me) = event
            && me.button == MouseButton::PRIMARY
        {
            self.suppress_caption_menu_reopen = false;
            self.suppress_new_tab_popover_reopen = false;
            let caption_menu = self.ui.caption_menu(cx, ids!(caption_menu));
            if caption_menu.is_currently_shown()
                && self.ui.widget(cx, ids!(caption_menu_button)).area().rect(cx).contains(me.abs)
            {
                caption_menu.close(cx);
                self.suppress_caption_menu_reopen = true;
                self.sync_caption_controls(cx);
            }
            let new_tab_popover = self.ui.caption_new_tab_popover(cx, ids!(caption_new_tab_popover));
            if new_tab_popover.is_currently_shown()
                && self
                    .ui
                    .caption_tab_bar(cx, ids!(caption_tab_bar))
                    .new_tab_button_rect(cx)
                    .contains(me.abs)
            {
                new_tab_popover.close(cx);
                self.suppress_new_tab_popover_reopen = true;
                self.sync_caption_controls(cx);
            }
        }

        // Sync up our UI zoom override with the OS's DPI factor when it changes.
        let main_resize = match event {
            Event::WindowGeomChange(e) if self.ui.window(cx, ids!(main_window)).window_id() == Some(e.window_id) => {
                self.app_state.app_prefs.refresh_ui_zoom_override(cx);
                Some(e.window_id)
            }
            _ => None,
        };

        self.handle_ui_zoom_shortcuts(cx, event);
        if let Event::MacosMenuCommand(command) = event {
            self.handle_ui_zoom_menu_command(cx, *command);
        }

        if self.embedded && !self.hosted_windows.is_empty() {
            self.handle_closed_hosted_windows(cx);
        }

        // Forward events to the MatchEvent trait implementation.
        if owner_dashboard::keyboard::embedded(&self.ui, cx, event) { return; }
        self.match_event(cx, event);
        let hot_pointer_or_frame = matches!(
            event,
            Event::MouseMove(_) | Event::Scroll(_) | Event::NextFrame(_) | Event::Draw(_)
        );
        if !hot_pointer_or_frame {
            self.sync_native_browser_overlays(cx);
            self.sync_agent_access();
        }
        let scope = &mut Scope::with_data(&mut self.app_state);
        if let Some(id) = main_resize {
            let main = self.ui.widget(cx, ids!(main_window));
            crate::shared::secondary_window::handle_geometry(cx, &main, event, scope, id);
        } else {
            self.ui.handle_event(cx, event, scope);
        }
        // Outside-click dismissal happens inside Modal, without a Hide action.
        if !hot_pointer_or_frame {
            self.sync_native_browser_overlays(cx);
        }
        owner_dashboard::accessibility::after_event(&self.ui, cx, event);
        // After the children: a profile change updates the cache there, and the
        // cache's later Signal carries the new name.
        if matches!(event, Event::Actions(_) | Event::Signal) {
            crate::window_title::refresh(cx, &self.ui.window(cx, ids!(main_window)), self.app_state.logged_in, &mut self.window_title.borrow_mut());
        }
        crate::theme::packages::after_event(cx, event);
        if matches!(event, Event::LiveEdit) {
            crate::i18n::refresh_ui(cx, &self.ui);
        }
        if matches!(event, Event::Actions(_) | Event::WindowGeomChange(_) | Event::LiveEdit) {
            self.sync_caption_controls(cx);
        }
        self.handle_lifecycle_event(cx, event);
        // Note: on Android, JIT-line Makepad HAL automatically forwards any
        // unhandled `Event::BackPressed` (`!handled.get()`) to
        // `MakepadActivity.onBackUnhandled()`, backgrounding the root activity.
    }
}

/// The views that are separate windows on a desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HostedWindow {
    Moments,
    Article,
    WebBrowser,
    MiniApps,
}

#[cfg(feature = "octosense-module")]
impl HostedWindow {
    fn key(self) -> LiveId {
        match self {
            Self::Moments => live_id!(moments),
            Self::Article => live_id!(article),
            Self::WebBrowser => live_id!(web_browser),
            Self::MiniApps => live_id!(mini_apps),
        }
    }
}

impl App {
    /// Hosted by a desktop shell, this view's panel in a host window of its own,
    /// opening (or focusing) that window. `None` where the host shows apps
    /// full-screen (a phone shell) or Rinx is not hosted: then the view is a
    /// full-screen modal, which the host keeps within Rinx's pane.
    #[allow(unused_variables)]
    fn hosted_window(&mut self, cx: &mut Cx, window: HostedWindow) -> Option<WidgetRef> {
        if !crate::home::home_screen::effective_is_desktop(cx)
            || !crate::hagency::ui::SUPPORTS_LOCAL_HOSTING
        {
            return None;
        }
        #[cfg(feature = "octosense-module")]
        {
            // The host knows whether it has windows (a desktop shell) or shows
            // apps full-screen (its phone shell), and may switch while we run.
            if !self.embedded || !crate::module::windows_supported() {
                return None;
            }
            if let Some((_, panel)) = self.hosted_windows.iter().find(|(w, _)| *w == window) {
                let panel = panel.clone();
                crate::module::open_window(window.key(), "", panel.clone());
                return Some(panel);
            }
            // The host window has its own title bar, so the panels drop their top inset.
            let panel = cx.with_vm(|vm| {
                let template = match window {
                    HostedWindow::Moments => script_eval!(vm, {
                        use mod.prelude.widgets.*
                        use mod.widgets.*
                        MomentsPanel { padding: Inset{top: 0 bottom: 0} }
                    }),
                    HostedWindow::Article => script_eval!(vm, {
                        use mod.prelude.widgets.*
                        use mod.widgets.*
                        ArticlePanel { padding: Inset{top: 0 bottom: 0} }
                    }),
                    HostedWindow::MiniApps => script_eval!(vm, {
                        use mod.prelude.widgets.*
                        use mod.widgets.*
                        MiniAppsPanel {}
                    }),
                    HostedWindow::WebBrowser => script_eval!(vm, {
                        use mod.prelude.widgets.*
                        use mod.widgets.*
                        WebBrowser { padding: Inset{top: 0 bottom: 0} }
                    }),
                };
                WidgetRef::script_from_value(vm, template)
            });
            if window == HostedWindow::WebBrowser {
                panel.as_web_browser().set_host(cx, crate::shared::web_browser::ReaderHost::Window);
            }
            let title = crate::i18n::tr(match window {
                HostedWindow::Moments => "Moments",
                HostedWindow::Article => "Article editor",
                HostedWindow::WebBrowser => "Website",
                HostedWindow::MiniApps => "Mini apps",
            });
            crate::module::open_window(window.key(), title, panel.clone());
            self.hosted_windows.push((window, panel.clone()));
            Some(panel)
        }
        #[cfg(not(feature = "octosense-module"))]
        None
    }

    /// Ends a hosted view's window: its panel closes (saving any draft), and
    /// the host window closes too unless the person already closed it.
    #[allow(unused_variables)]
    fn close_hosted_window(&mut self, cx: &mut Cx, window: HostedWindow, close_host_window: bool) {
        let Some(index) = self.hosted_windows.iter().position(|(w, _)| *w == window) else { return };
        let (_, panel) = self.hosted_windows.remove(index);
        match window {
            HostedWindow::Moments => {
                use crate::moments::ui::MomentsPanelWidgetRefExt;
                panel.as_moments_panel().action(cx, None, &MomentsAction::Close);
            }
            HostedWindow::Article => panel.as_article_panel().action(cx, ModalRef::default(), &ArticleAction::Close),
            HostedWindow::WebBrowser => panel.as_web_browser().action(cx, ModalRef::default(), &WebBrowserAction::Close),
            HostedWindow::MiniApps => panel.as_mini_apps_panel().action(cx, ModalRef::default(), &MiniAppsAction::Close),
        }
        #[cfg(feature = "octosense-module")]
        if close_host_window {
            crate::module::close_window(window.key());
        }
    }

    /// Hosted views whose windows the person closed in the host.
    fn handle_closed_hosted_windows(&mut self, cx: &mut Cx) {
        #[cfg(feature = "octosense-module")]
        for key in crate::module::take_closed_windows() {
            for window in [HostedWindow::Moments, HostedWindow::Article, HostedWindow::WebBrowser, HostedWindow::MiniApps] {
                if window.key() == key {
                    self.close_hosted_window(cx, window, false);
                }
            }
        }
        #[cfg(not(feature = "octosense-module"))]
        let _ = cx;
    }

    /// Creates Rinx inside an OctoSense host, around the window-less
    /// `RinxContent`, and starts it as the standalone app's startup does.
    pub fn create_embedded(vm: &mut ScriptVm) -> Self {
        let component = App::script_component(vm);
        let value = script_eval!(vm, {
            #(component) { ui: mod.widgets.RinxContent {} }
        });
        let mut app = Self::script_from_value(vm, value);
        app.embedded = true;
        vm.with_cx_mut(|cx| app.handle_startup(cx));
        app
    }

    /// The hosted content widget, which the host seats in its pane.
    pub fn content(&self) -> WidgetRef {
        self.ui.clone()
    }

    /// Native offline fixtures keep the production UI and event routing, but
    /// must never start account restoration or a Matrix backend.
    #[cfg(feature = "onboarding-test-support")]
    pub fn prepare_offline_review(&mut self) {
        assert!(crate::sliding_sync::get_client().is_none());
        self.embedded = true;
        self.started = true;
    }

    /// The module owns this content dynamically, so reapplying its empty
    /// wrapper alone cannot reach the app's new widget prototypes.
    pub fn reapply_embedded(&mut self, vm: &mut ScriptVm) {
        let value = script_eval!(vm, {mod.widgets.RinxContent {}});
        self.ui
            .script_apply(vm, &Apply::ScriptReapply, &mut Scope::empty(), value);
        for (kind, panel) in &mut self.hosted_windows {
            let value = match kind {
                HostedWindow::Moments => script_eval!(vm, {mod.widgets.MomentsPanel {}}),
                HostedWindow::Article => script_eval!(vm, {mod.widgets.ArticlePanel {}}),
                HostedWindow::WebBrowser => script_eval!(vm, {mod.widgets.WebBrowser {padding: 0}}),
                HostedWindow::MiniApps => script_eval!(vm, {mod.widgets.MiniAppsPanel {}}),
            };
            panel.script_apply(vm, &Apply::ScriptReapply, &mut Scope::empty(), value);
        }
        self.on_after_reload(vm);
    }

    pub fn draw_embedded(&mut self, cx: &mut Cx2d, view: &mut View, walk: Walk) -> DrawStep {
        view.draw_walk(cx, &mut Scope::with_data(&mut self.app_state), walk)
    }

    pub fn set_foreground(&mut self, cx: &mut Cx, foreground: bool) {
        if self.lifecycle.is_foreground != foreground {
            self.handle_lifecycle_event(cx, &if foreground { Event::Foreground } else { Event::Background });
        }
    }

    /// Saves state when the host closes the module. The Matrix runtime is
    /// process-wide and stays running for the next instance.
    pub fn close_embedded(&mut self, cx: &mut Cx) {
        if self.lifecycle.shutdown_started { return; }
        self.lifecycle.shutdown_started = true;
        self.preserve_reader_session(cx);
        self.close_web_browser(cx);
        for window in [HostedWindow::Moments, HostedWindow::Article, HostedWindow::WebBrowser, HostedWindow::MiniApps] {
            self.close_hosted_window(cx, window, true);
        }
        self.persist_runtime_state(cx, "module close");
        persistence::space_graph::flush_space_graph_writes();
    }

    fn apply_ui_zoom(&mut self, cx: &mut Cx, new_zoom: UiZoom) {
        if new_zoom != self.app_state.app_prefs.ui_zoom {
            self.app_state.app_prefs.ui_zoom = new_zoom;
            self.app_state.app_prefs.on_ui_zoom_changed(cx);
        }
    }

    fn handle_ui_zoom_shortcuts(&mut self, cx: &mut Cx, event: &Event) {
        let Event::KeyDown(e) = event else { return };
        if !e.modifiers.is_primary() {
            return;
        }
        if e.key_code == KeyCode::Comma && self.app_state.logged_in {
            cx.action(NavigationBarAction::OpenSettings);
            return;
        }
        let current = self.app_state.app_prefs.ui_zoom;
        let new_zoom = match e.key_code {
            KeyCode::Equals | KeyCode::NumpadEquals | KeyCode::NumpadAdd => {
                current.zoom_in_by(UiZoom::STEP)
            }
            KeyCode::Minus | KeyCode::NumpadSubtract => current.zoom_out_by(UiZoom::STEP),
            KeyCode::Key0 | KeyCode::Numpad0 => UiZoom::reset(),
            _ => return,
        };
        self.apply_ui_zoom(cx, new_zoom);
    }

    /// Set up the menu bar entries, currently macOS-only.
    #[cfg(target_os = "macos")]
    fn install_macos_menu(&self, cx: &mut Cx) {
        cx.update_macos_menu(MacosMenu::Main {
            items: vec![
                MacosMenu::Sub {
                    name: "Hagency".into(),
                    items: vec![
                        MacosMenu::Item {
                            name: "Settings…".into(),
                            command: live_id!(open_settings),
                            key: KeyCode::Comma,
                            shift: false,
                            enabled: true,
                            dock: false,
                        },
                        MacosMenu::Line,
                        MacosMenu::Item {
                            name: "Quit Hagency".into(),
                            command: live_id!(quit),
                            key: KeyCode::KeyQ,
                            shift: false,
                            enabled: true,
                            dock: false,
                        },
                    ],
                },
                MacosMenu::Sub {
                    name: "View".into(),
                    items: vec![
                        MacosMenu::Item {
                            name: "Zoom In".into(),
                            command: live_id!(zoom_in),
                            key: KeyCode::Equals,
                            shift: true,
                            enabled: true,
                        dock: false,},
                        MacosMenu::Item {
                            name: "Zoom Out".into(),
                            command: live_id!(zoom_out),
                            key: KeyCode::Minus,
                            shift: false,
                            enabled: true,
                        dock: false,},
                        MacosMenu::Line,
                        MacosMenu::Item {
                            name: "Reset Zoom".into(),
                            command: live_id!(reset_zoom),
                            key: KeyCode::Key0,
                            shift: false,
                            enabled: true,
                        dock: false,},
                    ],
                },
            ],
        });
    }

    /// Connects `MacosMenuCommand`s to the existing zoom shortcut handlers.
    fn handle_ui_zoom_menu_command(&mut self, cx: &mut Cx, command: LiveId) {
        if command == live_id!(open_settings) {
            if self.app_state.logged_in {
                cx.action(NavigationBarAction::OpenSettings);
            }
            return;
        }
        let current = self.app_state.app_prefs.ui_zoom;
        let new_zoom = if command == live_id!(zoom_in) {
            current.zoom_in_by(UiZoom::STEP)
        } else if command == live_id!(zoom_out) {
            current.zoom_out_by(UiZoom::STEP)
        } else if command == live_id!(reset_zoom) {
            UiZoom::reset()
        } else {
            return;
        };
        self.apply_ui_zoom(cx, new_zoom);
    }

    fn handle_lifecycle_event(&mut self, cx: &mut Cx, event: &Event) {
        match event {
            Event::WindowLostFocus(_) | Event::Background => crate::system_notifications::foreground(false),
            Event::WindowGotFocus(_) | Event::Foreground => crate::system_notifications::foreground(true),
            _ => {}
        }
        match event {
            Event::QuitRequested(e) => {
                log!("Received quit request: {:?}. Persisting state before allowing quit.", e.reason);
                self.persist_runtime_state(cx, "quit request");
                // Start stopping sync now, so shutdown finds it stopped instead
                // of waiting out a long-poll after the window has gone.
                crate::sliding_sync::set_sync_service_desired_running(false, "quit request");
            }
            Event::Pause => {
                if self.lifecycle.is_active {
                    log!("App paused; persisting runtime state.");
                    self.lifecycle.is_active = false;
                }
                self.persist_runtime_state(cx, "pause");
            }
            Event::Resume => {
                if !self.lifecycle.is_active {
                    log!("App resumed.");
                    self.lifecycle.is_active = true;
                }
                crate::sliding_sync::set_sync_service_desired_running(true, "app resume");
            }
            Event::Background => {
                robius_speech::cancel_all();
                if self.lifecycle.is_foreground {
                    log!("App entered background; persisting state and stopping Matrix sync.");
                    self.lifecycle.is_foreground = false;
                }
                cx.stop_timer(self.approvals_timer);
                self.approvals_timer = Timer::empty();
                crate::sliding_sync::set_app_foreground(false);
                self.persist_runtime_state(cx, "background");
                crate::sliding_sync::set_sync_service_desired_running(false, "app background");
            }
            Event::WindowCloseRequested(e)
                if self.ui.window(cx, ids!(main_window)).window_id() == Some(e.window_id) => {
                    self.preserve_reader_session(cx);
                    log!("Main window close requested; persisting runtime state.");
                    self.persist_runtime_state(cx, "main window close request");
                    // The app only quits once its last window closes,
                    // so close its secondary windows with the main one.
                    self.moments_window_host(cx).close(cx);
                    self.article_window_host(cx).close(cx);
                    self.space_management_window_host(cx).close(cx);
                    self.settings_window_host(cx).close(cx);
                    self.close_call(cx);
                    self.close_web_browser(cx);
                    self.close_mini_apps(cx);
                }
            // Not every close goes through a close request first, so also catch the close itself.
            Event::WindowClosed(e)
                if self.ui.window(cx, ids!(main_window)).window_id() == Some(e.window_id) => {
                    self.preserve_reader_session(cx);
                    self.moments_window_host(cx).close(cx);
                    self.article_window_host(cx).close(cx);
                    self.space_management_window_host(cx).close(cx);
                    self.settings_window_host(cx).close(cx);
                    self.close_call(cx);
                    self.close_web_browser(cx);
                    self.close_mini_apps(cx);
                }
            Event::Foreground => {
                if !self.lifecycle.is_foreground {
                    log!("App entered foreground; starting Matrix sync.");
                    self.lifecycle.is_foreground = true;
                }
                if self.started && self.approvals_timer.is_empty() {
                    self.approvals_timer = cx.start_interval(crate::hagency::pending_approvals::POLL_SECONDS);
                }
                crate::sliding_sync::set_app_foreground(true);
                crate::sliding_sync::set_sync_service_desired_running(true, "app foreground");
            }
            Event::Shutdown => {
                crate::temp_storage::shutdown_temp_storage();
                #[cfg(not(any(target_os = "ios", target_os = "android")))]
                if !crate::persistence::credential_state::shutdown() { makepad_widgets::warning!("Credential worker shutdown remains unconfirmed"); }
                robius_speech::cancel_all();
                self.handle_shutdown(cx);
            }
            _ => {}
        }
    }

    fn moments_window_host(&self, cx: &mut Cx) -> crate::moments::window::MomentsWindowHostRef {
        use crate::moments::window::MomentsWindowHostWidgetRefExt;
        self.ui.widget(cx, ids!(moments_window_host)).as_moments_window_host()
    }

    fn article_window_host(&self, cx: &mut Cx) -> crate::article_app::window::ArticleWindowHostRef {
        use crate::article_app::window::ArticleWindowHostWidgetRefExt;
        self.ui.widget(cx, ids!(article_window_host)).as_article_window_host()
    }

    fn space_management_window_host(&self, cx: &mut Cx) -> crate::home::space_management_window::SpaceManagementWindowHostRef {
        use crate::home::space_management_window::SpaceManagementWindowHostWidgetRefExt;
        self.ui.widget(cx, ids!(space_management_window_host)).as_space_management_window_host()
    }

    fn settings_window_host(&self, cx: &mut Cx) -> crate::settings::window::SettingsWindowHostRef {
        use crate::settings::window::SettingsWindowHostWidgetRefExt;
        self.ui.widget(cx, ids!(settings_window_host)).as_settings_window_host()
    }

    fn close_call(&self, cx: &mut Cx) {
        self.call_window_host(cx).close(cx);
        if let Some(modal) = self.overlay_modal_if_instantiated(cx, id!(call_modal)) {
            self.ui.call_mini_panel(cx, ids!(call_modal.content)).stop_session(cx);
            modal.close(cx);
            self.sync_native_browser_overlays(cx);
        }
    }

    fn call_window_host(&self, cx: &mut Cx) -> crate::home::call_window::CallWindowHostRef {
        use crate::home::call_window::CallWindowHostWidgetRefExt;
        self.ui.widget(cx, ids!(call_window_host)).as_call_window_host()
    }

    /// Raises `main_window` when opening a main-window overlay modal while a
    /// secondary native window (`Settings`, `Rooms and spaces`, `Call`) is open,
    /// so confirmations and dialogs are never hidden behind the secondary window.
    fn raise_main_window_if_secondary_open(&self, cx: &mut Cx) {
        if !self.embedded
            && (self.settings_window_host(cx).is_open()
                || self.space_management_window_host(cx).is_open()
                || self.call_window_host(cx).is_open())
        {
            self.ui.window(cx, ids!(main_window)).set_visible(cx, true);
        }
    }

    fn persistence_owner(&self) -> Option<OwnedUserId> {
        let session = self.ui_session.as_ref()?;
        (self.app_state.logged_in && session.is_current()).then(|| session.owner().clone())
    }

    fn persist_runtime_state(&mut self, cx: &mut Cx, reason: &'static str) {
        if !self.embedded {
            let window_ref = self.ui.window(cx, ids!(main_window));
            if let Err(e) = persistence::save_window_state(window_ref, cx) {
                error!("Failed to save window state during {reason}. Error: {e}");
            }
        }

        let Some(user_id) = self.persistence_owner() else {
            log!("Skipping app state persistence during {reason}: no active UI session.");
            return;
        };

        if cx.has_global::<RoomsListRef>() {
            cx.get_global::<RoomsListRef>().clone().save_space_graph(&user_id);
        }
        if matches!(reason, "shutdown" | "module close") {
            persistence::space_graph::flush_space_graph_writes();
        }
        if !crate::logout::logout_state_machine::is_logout_in_progress() {
            if reason == "shutdown" {
                if cx.has_global::<RoomsListRef>() {
                    let rooms_list = cx.get_global::<RoomsListRef>().clone();
                    let client = crate::sliding_sync::get_client();
                    if let Some(snapshot) = persistence::startup_hydration::capture_snapshot_from_ui(
                        user_id.clone(),
                        &rooms_list,
                        self.app_state.selected_room.as_ref(),
                        client.as_ref(),
                    ) {
                        if let Err(e) = persistence::startup_hydration::save_snapshot_to_dir(
                            crate::app_data_dir(),
                            &snapshot,
                        ) {
                            error!("Failed to save startup hydration snapshot during {reason}. Error: {e}");
                        }
                    }
                }
            } else {
                self.schedule_startup_hydration_save(cx, false);
            }
        }

        self.app_state.recent_emojis = crate::shared::recent_emojis::save_recent_emojis(cx, &user_id);
        let app_state_json = match persistence::serialize_app_state(&self.app_state) {
            Ok(bytes) => bytes,
            Err(e) => {
                error!("Failed to serialize app state during {reason}. Error: {e}");
                return;
            }
        };
        let fingerprint = AppStateSaveFingerprint::new(user_id.clone(), &app_state_json);
        if self.lifecycle.last_app_state_save.as_ref() == Some(&fingerprint) {
            log!("Skipping app state persistence during {reason}: state is unchanged.");
            return;
        }

        if let Err(e) = persistence::save_app_state_bytes(&app_state_json, &user_id) {
            error!("Failed to save app state during {reason}. Error: {e}");
        } else {
            self.lifecycle.last_app_state_save = Some(fingerprint);
        }
    }

    /// Resume hosting that Desktop paused at its last quit, off the UI thread.
    /// A service that is not reachable yet is retried on the next tick.
    fn resume_hosting_paused_at_quit(&mut self) {
        let prefs = &self.app_state.app_prefs;
        if (prefs.hosting_paused_origins.is_empty() && !prefs.hosting_paused_on_quit)
            || self.hosting_resume || self.lifecycle.shutdown_started
        {
            return;
        }
        let Some(client) = crate::sliding_sync::get_client() else { return };
        let Some(owner) = client.user_id() else { return };
        let origin = client.homeserver().to_string();
        let legacy = !prefs.hosting_paused_origins.contains(&origin);
        if legacy && !prefs.hosting_paused_on_quit { return; }
        let owner = owner.to_string();
        self.hosting_resume = std::thread::Builder::new().name("owner-hosting-resume".into()).spawn(move || {
            let settled = crate::hagency::hosting::resume_after_start(&origin, &owner, legacy);
            Cx::post_action(crate::hagency::owner_dashboard::HostingAction::Resumed { origin, owner, settled });
        }).is_ok();
    }

    fn handle_shutdown(&mut self, cx: &mut Cx) {
        if self.lifecycle.shutdown_started {
            // log!("Ignoring duplicate shutdown lifecycle event.");
            return;
        }
        self.lifecycle.shutdown_started = true;
        crate::hagency::backend::Service::begin_process_shutdown();

        // The owner chose not to keep the resource pool running after Desktop
        // quits: pause hosting now, and resume it at the next start.
        if !self.app_state.app_prefs.keep_hosting_after_quit
            && let Some(client) = crate::sliding_sync::get_client()
            && let Some(owner) = client.user_id()
            && crate::hagency::hosting::pause_for_quit(client.homeserver().as_str(), owner.as_str(), Duration::from_secs(10))
        {
            self.app_state.app_prefs.hosting_paused_origins.insert(client.homeserver().to_string());
        }

        self.persist_runtime_state(cx, "shutdown");
        persistence::space_graph::flush_space_graph_writes();

        // Drain the owned Agent subprocesses, preserving the signed-in owner's
        // exact native enrollment for a freshly verified restart.
        match crate::sliding_sync::block_on_async_with_timeout(
            Some(Duration::from_secs(15)),
            crate::hagency::backend::Service::suspend_current(),
        ) {
            Ok(Ok(())) => {},
            Ok(Err(_)) => error!("Hagency owner drain requires recovery; pending execution remains recorded."),
            Err(_) => error!("Hagency owner shutdown timed out; pending execution remains recorded in its ledger."),
        }

        // Standalone exit: release the assistant and stop only a runtime
        // Rinx owns (a remote server or OctoSense's kernel keeps running).
        crate::octos_service::shutdown();

        if let Err(_e) = crate::sliding_sync::stop_sync_service_for_shutdown(Duration::from_secs(3)) {
            error!("Failed to stop Matrix sync service before shutdown. Error: Timed out.");
        }

        #[cfg(feature = "tsp")] {
            let tsp_state = std::mem::take(&mut *crate::tsp::tsp_state_ref().lock().unwrap());
            let res = crate::sliding_sync::block_on_async_with_timeout(
                Some(Duration::from_secs(3)),
                async move {
                    match tsp_state.close_and_serialize().await {
                        Ok(saved_state) => match persistence::save_tsp_state_async(saved_state).await {
                            Ok(_) => { }
                            Err(e) => error!("Failed to save TSP wallet state. Error: {e}"),
                        }
                        Err(e) => error!("Failed to close and serialize TSP wallet state. Error: {e}"),
                    }
                },
            );
            if let Err(_e) = res {
                error!("Failed to save TSP wallet state before app shutdown. Error: Timed Out.");
            }
        }
    }

    /// Restoring finished without a session, or took too long: show sign-in.
    fn end_session_restore(&mut self, cx: &mut Cx) {
        cx.stop_timer(self.restoring_timeout);
        if self.hydrated_startup_user.take().is_some() {
            enqueue_rooms_list_update(RoomsListUpdate::ClearRooms);
            enqueue_rooms_list_update(RoomsListUpdate::RoomOrderUpdate(
                crate::utils::VecDiff::Clear,
            ));
        }
        if std::mem::take(&mut self.restoring_session) {
            self.update_login_visibility(cx);
            self.ui.redraw(cx);
        }
    }

    fn update_login_visibility(&self, cx: &mut Cx) {
        let show_login = !self.app_state.logged_in;
        let hydrated = show_login && self.restoring_session && self.hydrated_startup_user.is_some();
        let restoring = show_login && self.restoring_session && !hydrated;
        // Sign-in, sign-out and account switch all pass here: recompute the window title.
        self.window_title.borrow_mut().clear();
        if show_login && !hydrated {
            self.ui.callout_tooltip(cx, ids!(app_tooltip)).hide(cx);
            self.close_web_browser(cx);
        }
        if !show_login || hydrated {
            self.ui
                .modal(cx, ids!(login_screen_view.login_screen.login_status_modal))
                .close(cx);
        }
        self.ui.view(cx, ids!(login_screen_view)).set_visible(cx, show_login && !restoring && !hydrated);
        self.ui.view(cx, ids!(restoring_view)).set_visible(cx, restoring);
        self.ui.widget(cx, ids!(overlay_container)).set_visible(cx, !show_login || hydrated);
        self.ui.view(cx, ids!(home_screen_view)).set_visible(cx, !show_login || hydrated);
        self.sync_caption_controls(cx);
    }

    fn sync_caption_controls(&self, cx: &mut Cx) {
        if self.embedded {
            return;
        }
        let controls = self.ui.view(cx, ids!(caption_left_controls));
        if controls.is_empty() {
            return;
        }
        let visible = self.app_state.logged_in && crate::home::account_menu::is_desktop_layout(cx);
        let caption_menu = self.ui.caption_menu(cx, ids!(caption_menu));
        if !visible && caption_menu.is_currently_shown() {
            caption_menu.close(cx);
        }
        let new_tab_popover = self.ui.caption_new_tab_popover(cx, ids!(caption_new_tab_popover));
        if !visible && new_tab_popover.is_currently_shown() {
            new_tab_popover.close(cx);
        }
        let menu_open = visible && caption_menu.is_currently_shown();
        let new_tab_open = visible && new_tab_popover.is_currently_shown();
        let lang = crate::i18n::language();
        let next_state = (visible, self.sidebar_collapsed, menu_open, new_tab_open, lang);
        if *self.caption_controls_state.borrow() == Some(next_state) {
            return;
        }
        *self.caption_controls_state.borrow_mut() = Some(next_state);

        controls.set_visible(cx, visible);
        self.ui
            .label(cx, ids!(main_window.caption_bar.caption_label.label))
            .set_visible(cx, !visible);

        let toggle_btn = self.ui.navigation_bar_button(cx, ids!(caption_sidebar_toggle));
        if let Some(mut inner) = toggle_btn.borrow_mut() {
            let tip = if self.sidebar_collapsed {
                crate::i18n::tr("Expand sidebar")
            } else {
                crate::i18n::tr("Collapse sidebar")
            };
            inner.set_tooltip_text(tip);
        }
        let mut toggle_icon = self.ui.icon(cx, ids!(caption_sidebar_toggle.icon));
        if self.sidebar_collapsed {
            script_apply_eval!(cx, toggle_icon, {
                draw_icon +: { svg: mod.widgets.ICON_PANEL_LEFT color: mod.widgets.RINX_INK }
            });
        } else {
            script_apply_eval!(cx, toggle_icon, {
                draw_icon +: { svg: mod.widgets.ICON_PANEL_LEFT_OPEN color: mod.widgets.RINX_INK }
            });
        }

        let menu_btn = self.ui.navigation_bar_button(cx, ids!(caption_menu_button));
        if let Some(mut inner) = menu_btn.borrow_mut() {
            inner.set_tooltip_text(crate::i18n::tr("Menu"));
        }
        menu_btn.set_selected(cx, menu_open);

        self.ui
            .caption_tab_bar(cx, ids!(caption_tab_bar))
            .set_new_tab_selected(cx, new_tab_open);
    }

    fn cancel_signup_navigation(&mut self) {
        if let Some((target, _)) = self.pending_signup_navigation.take() {
            if self.waiting_to_navigate_to_room.as_ref()
                .is_some_and(|(room, _)| room.room_id() == &target.room_id)
            {
                self.waiting_to_navigate_to_room = None;
            }
        }
    }

    fn resume_signup_navigation(&mut self, cx: &mut Cx, room: &RoomNameId, account: Option<&ruma::UserId>) {
        let Some((target, started)) = self.pending_signup_navigation.as_ref() else { return };
        if &target.room_id != room.room_id() { return; }
        let destination = (account == Some(target.account.as_ref()) && started.elapsed() < Duration::from_secs(300))
            .then(|| target.event_id.clone());
        // Consume the generic join waiter too: an expired/cancelled signup must
        // not navigate later through the ordinary room-loaded handler.
        self.cancel_signup_navigation();
        if let Some(event) = destination {
            cx.action(NavigationBarAction::GoToHome);
            cx.action(RoomHistoryAction::Jump { room: room.clone(), event });
        }
    }

    fn open_agent_chat(&mut self, cx: &mut Cx, target: &crate::miniapps::palpo::AgentChatTarget,
        account: Option<&ruma::UserId>, room_state: Option<RoomState>) -> Result<(), &'static str> {
        if account != Some(target.account.as_ref()) {
            return Err("Your account changed. Reopen Palpo from your current account.");
        }
        if room_state != Some(RoomState::Joined) {
            return Err("The project room is still syncing. Refresh My Agents and try again shortly.");
        }
        self.cancel_signup_navigation();
        self.waiting_to_navigate_to_room = None;
        self.leave_mini_apps(cx);
        cx.action(NavigationBarAction::GoToHome);
        let room_name_id = cx.get_global_ref::<RoomsListRef>()
            .and_then(|rooms| rooms.get_room_name(&target.room_id))
            .unwrap_or_else(|| RoomNameId::empty(target.room_id.clone()));
        cx.widget_action(self.ui.widget_uid(), RoomsListAction::Selected(SelectedRoom::JoinedRoom {
            room_name_id,
        }));
        enqueue_rooms_list_update(RoomsListUpdate::ScrollToRoom(target.room_id.clone()));
        Ok(())
    }

    /// Navigates to the given `destination_room`, optionally closing the `room_to_close`.
    fn navigate_to_room(
        &mut self,
        cx: &mut Cx,
        room_to_close: Option<&OwnedRoomId>,
        destination_room: &BasicRoomDetails,
    ) {
        // A closure that closes the given `room_to_close`, if it exists in an open tab.
        let close_room_closure_opt = room_to_close.map(|to_close| {
            let tab_id = LiveId::from_str(to_close.as_str());
            let widget_uid = self.ui.widget_uid();
            move |cx: &mut Cx| {
                cx.widget_action(
                    widget_uid, 
                    DockAction::TabCloseWasPressed(tab_id),
                );
                enqueue_rooms_list_update(RoomsListUpdate::HideRoom { room_id: to_close.clone() });
            }
        });

        let destination_room_id = destination_room.room_id();
        // A successful create/join can precede the room-list UI update. Consult
        // the SDK too, so an already joined Room does not prompt to join again.
        let sdk_room = crate::sliding_sync::get_client().and_then(|client| client.get_room(destination_room_id));
        let room_state = cx.get_global::<RoomsListRef>().get_room_state(destination_room_id)
            .or_else(|| sdk_room.as_ref().map(|room| room.state()));
        let new_selected_room = match room_state {
            Some(RoomState::Joined) if sdk_room.as_ref().is_some_and(|room| room.is_space()) => SelectedRoom::Space {
                space_name_id: destination_room.room_name_id().clone(),
            },
            Some(RoomState::Joined) => SelectedRoom::JoinedRoom {
                room_name_id: destination_room.room_name_id().clone(),
            },
            Some(RoomState::Invited) => SelectedRoom::InvitedRoom {
                room_name_id: destination_room.room_name_id().clone(),
            },
            // If the destination room is not yet loaded, show a join modal.
            _ => {
                log!("Destination room {:?} not loaded, showing join modal...", destination_room.room_name_id());
                self.waiting_to_navigate_to_room = Some((
                    destination_room.clone(),
                    room_to_close.cloned(),
                ));
                cx.action(JoinLeaveRoomModalAction::Open {
                    kind: JoinLeaveModalKind::JoinRoom {
                        details: destination_room.clone(),
                        is_space: false,
                    },
                    show_tip: false,
                });
                return;
            }
        };


        log!("Navigating to destination room {:?}, closing room {:?}",
            destination_room.room_name_id(),
            room_to_close,
        );

        // Management/settings panels can open a room from any top-level tab.
        if !matches!(self.app_state.selected_tab, SelectedTab::Home | SelectedTab::Space {..}) {
            cx.action(NavigationBarAction::GoToHome);
        }
        cx.widget_action(
            self.ui.widget_uid(), 
            RoomsListAction::Selected(new_selected_room),
        );
        // Select and scroll to the destination room in the rooms list.
        enqueue_rooms_list_update(RoomsListUpdate::ScrollToRoom(destination_room_id.clone()));

        // Close a previously/currently-open room if specified.
        if let Some(closure) = close_room_closure_opt {
            closure(cx);
        }
    }


}

/// App-wide state that is stored persistently across multiple app runs
/// and shared/updated across various parts of the app.
#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct AppState {
    /// The currently-selected room, which is highlighted (selected) in the RoomsList
    /// and considered "active" in the main rooms screen.
    ///
    /// This isn't persisted because in mobile view mode, the rooms list shows no selection,
    /// and in desktop view mode, the selected room is obtained from the saved dock state
    #[serde(skip)]
    pub selected_room: Option<SelectedRoom>,
    /// The currently-selected navigation tab: defines which top-level view is shown.
    ///
    /// This field is only updated by the `HomeScreen` widget, which has the
    /// necessary context to be able to determine how it should be modified.
    ///
    /// This is not saved to or restored from persistent storage,
    /// so the `Home` screen and tab are always selected upon app startup.
    #[serde(skip)]
    pub selected_tab: SelectedTab,
    /// The saved "snapshot" of the dock's UI layout/state for the main "all rooms" home view.
    #[serde(default, deserialize_with = "crate::utils::deserialize_or_default")]
    pub saved_dock_state_home: SavedDockState,
    /// The saved "snapshot" of the dock's UI layout/state for each space,
    /// keyed by the space ID.
    #[serde(default, deserialize_with = "crate::utils::deserialize_or_default")]
    pub saved_dock_state_per_space: HashMap<OwnedRoomId, SavedDockState>,
    /// The docked mini-apps region's width beside the chat, as the person last
    /// dragged it. Kept with the dock layouts above; one width for every space.
    #[serde(default, deserialize_with = "crate::utils::deserialize_or_default")]
    pub mini_apps_width: Option<f64>,
    /// Whether a user is currently logged in to Rinx or not.
    #[serde(default, deserialize_with = "crate::utils::deserialize_or_default")]
    pub logged_in: bool,
    /// App-wide user preferences/settings.
    #[serde(default, deserialize_with = "crate::utils::deserialize_or_default")]
    pub app_prefs: AppPreferences,
    #[serde(default)]
    pub recent_emojis: crate::shared::recent_emojis::RecentEmojis,
    #[serde(default, flatten)]
    pub agent_access: crate::agent_access::model::AgentAccessSettings,
    /// Discovery hints are persisted; their validation is never restored.
    #[cfg(feature = "agent_chat")]
    #[serde(default, deserialize_with = "crate::utils::deserialize_or_default")]
    pub(crate) approval_markers: crate::agent_chat::approval_state::ApprovalMarkerIndex,
}

impl AppState {
    pub(crate) fn retain_accessible_rooms(&mut self, membership: impl Fn(&RoomId) -> Option<RoomState>) {
        self.saved_dock_state_per_space.retain(|id, _| membership(id) == Some(RoomState::Joined));
        for dock in std::iter::once(&mut self.saved_dock_state_home).chain(self.saved_dock_state_per_space.values_mut()) {
            let accessible = |room: &SelectedRoom| match membership(room.room_id()) {
                Some(RoomState::Joined) => true,
                Some(RoomState::Invited) => matches!(room, SelectedRoom::InvitedRoom { .. }),
                _ => false,
            };
            dock.open_rooms.retain(|_, room| accessible(room));
            dock.room_order.retain(&accessible);
            dock.selected_room.take_if(|room| !accessible(room));
            // Repair can reconstruct tabs from any of the three semantic fields.
            // Also discard raw tab titles from legacy snapshots without bookkeeping.
            let known: std::collections::HashSet<_> = dock.open_rooms.values()
                .chain(&dock.room_order).chain(&dock.selected_room).map(SelectedRoom::tab_id).collect();
            dock.dock_items.retain(|id, item| !matches!(item, DockItem::Tab { kind, .. }
                if [id!(room_screen), id!(invite_screen), id!(space_lobby_screen)].contains(kind) && !known.contains(id)));
        }
    }

    fn clear_for_session_end(&mut self) {
        crate::hagency::pending_approvals::forget_identity();
        crate::hagency::pending_admissions::forget_identity();
        crate::hagency::pending_questions::forget_identity();
        crate::hagency::agent_presence::reset();
        *self = Self::default();
    }
}

/// Navigation intents that replace an in-flight permalink.
pub(crate) fn workspace_navigation(action: &Action) -> bool {
    matches!(action.downcast_ref::<NavigationBarAction>(), Some(
        NavigationBarAction::GoToTab(_) | NavigationBarAction::GoToHome
        | NavigationBarAction::GoToAddRoom | NavigationBarAction::GoToSpace {..}
        | NavigationBarAction::OpenSettings | NavigationBarAction::OpenOwnProfile
        | NavigationBarAction::NewChat))
        || matches!(action.downcast_ref::<AppStateAction>(), Some(AppStateAction::NavigateToRoom {..}))
        || action.downcast_ref::<crate::home::room_history::RoomHistoryAction>().is_some()
        || action.downcast_ref::<HagencyAction>().is_some()
        || matches!(action.downcast_ref::<crate::home::main_desktop_ui::MainDesktopUiAction>(),
            Some(crate::home::main_desktop_ui::MainDesktopUiAction::ShowChats))
        || matches!(action.downcast_ref::<WebBrowserAction>(),
            Some(WebBrowserAction::Open(_) | WebBrowserAction::OpenMarkdown {..}
                | WebBrowserAction::OpenAttachment {..} | WebBrowserAction::ReadArticle {..}))
        || matches!(action.downcast_ref::<MiniAppsAction>(), Some(MiniAppsAction::Open | MiniAppsAction::OpenAgent | MiniAppsAction::OpenReviewed))
        || matches!(action.downcast_ref::<ThemeStudioAction>(), Some(ThemeStudioAction::Open))
        || matches!(action.downcast_ref::<AgentAccessAction>(), Some(AgentAccessAction::Open))
        || matches!(action.downcast_ref::<SpaceManagementAction>(), Some(SpaceManagementAction::Open {..}))
}


#[cfg(test)]
mod session_state_tests {
    use super::*;

    #[test]
    fn session_cleanup_closes_hosted_account_windows() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        // Preference broadcasts need a host window slot, but no native window.
        let window = WindowHandle::new(&mut cx);
        window.cancel_initial_create(&mut cx);
        let mut app = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            register_widgets(vm);
            App::script_new(vm)
        });
        app.embedded = true;
        app.hosted_windows = vec![
            (HostedWindow::Moments, WidgetRef::default()),
            (HostedWindow::Article, WidgetRef::default()),
            (HostedWindow::WebBrowser, WidgetRef::default()),
            (HostedWindow::MiniApps, WidgetRef::default()),
        ];
        app.app_state.logged_in = true;
        app.app_state.app_prefs.send_on_enter = false;

        app.clear_session_ui(&mut cx);

        assert!(app.hosted_windows.is_empty());
        assert!(!app.app_state.logged_in);
        assert!(app.app_state.app_prefs.send_on_enter);
    }

    #[test]
    fn account_cleanup_replaces_the_desktop_dock_and_cached_sidebar_before_acknowledgement() {
        use crate::home::rooms_list::RoomsListWidgetRefExt;
        use crate::shared::mention_popup::{MentionablePopupRef, MentionablePopupWidgetRefExt};
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut app = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            register_widgets(vm);
            let component = App::script_component(vm);
            let value = script_eval!(vm, {
                #(component) {ui: mod.widgets.Root {
                    main_window := mod.widgets.Window {body +: {content := mod.widgets.RinxContent {}}}
                }}
            });
            App::script_from_value(vm, value)
        });
        app.app_state.logged_in = true;
        app.update_login_visibility(&mut cx);
        let home = app.ui.widget(&cx, ids!(home_screen));
        let dock = home.page_flip(&cx, ids!(home_screen_page_flip))
            .set_active_page(&mut cx, id!(home_page)).unwrap().dock(&cx, ids!(dock));
        let private = SelectedRoom::JoinedRoom {
            room_name_id: RoomNameId::new(matrix_sdk::RoomDisplayName::Named("Private to A".into()),
                ruma::owned_room_id!("!private:example.org")),
        };
        let old_list = home.rooms_list(&cx, ids!(rooms_list));
        assert!(!old_list.is_empty());
        let actions = cx.capture_actions(|cx| {
            cx.widget_action(old_list.widget_uid(), RoomsListAction::Selected(private.clone()));
        });
        home.handle_event(&mut cx, &Event::Actions(actions), &mut Scope::with_data(&mut app.app_state));
        assert!(!dock.item(private.tab_id()).is_empty());
        let search = home.text_input(&cx, ids!(room_filter_input_bar.input));
        search.set_text(&mut cx, "Account A search");
        let picker = app.ui.widget(&cx, ids!(login_screen));
        let barrier = std::sync::Arc::new(tokio::sync::Notify::new());
        let actions = cx.capture_actions(|cx| {
            cx.action(LogoutAction::ClearAppState { on_clear_appstate: barrier.clone() });
            cx.action(AppStateAction::RoomFocused(private.clone()));
        });
        AppMain::handle_event(&mut app, &mut cx, &Event::Actions(actions));
        use futures_util::FutureExt;
        assert!(barrier.notified().now_or_never().is_some());
        assert!(!app.ui.widget(&cx, ids!(overlay_container)).visible());
        assert!(app.app_state.selected_room.is_none());
        assert_eq!(picker, app.ui.widget(&cx, ids!(login_screen)));
        app.app_state.logged_in = true;
        app.update_login_visibility(&mut cx);
        let next = app.ui.widget(&cx, ids!(home_screen));
        assert_ne!(home.widget_uid(), next.widget_uid());
        let new_dock = next.page_flip(&cx, ids!(home_screen_page_flip))
            .set_active_page(&mut cx, id!(home_page)).unwrap().dock(&cx, ids!(dock));
        let new_list = next.rooms_list(&cx, ids!(rooms_list));
        assert!(!new_list.is_empty());
        assert_ne!(old_list.widget_uid(), new_list.widget_uid());
        assert_eq!(cx.global::<RoomsListRef>().widget_uid(), new_list.widget_uid());
        assert_eq!(cx.global::<MentionablePopupRef>().widget_uid(),
            app.ui.mentionable_popup(&cx, ids!(mention_popup)).widget_uid());
        assert_eq!(next.text_input(&cx, ids!(room_filter_input_bar.input)).text(), "");
        assert!(new_dock.item(private.tab_id()).is_empty());
    }

    #[test]
    fn switching_to_an_account_without_spaces_leaves_none_of_the_previous_accounts_spaces() {
        use crate::home::spaces_bar::{SpacesBarWidgetRefExt, SpacesListUpdate, clear_pending_updates, enqueue_spaces_list_update, test_space};
        use makepad_widgets::makepad_draw::cx_draw::CxDraw;
        use futures_util::FutureExt;
        let size = dvec2(1280.0, 800.0);
        // HomeScreen draws from the AppState in its scope.
        let draw = |cx: &mut Cx, app: &mut App| {
            cx.redraw_all();
            let pass = DrawPass::new(cx);
            pass.set_size(cx, size);
            let mut list = DrawList2d::new(cx);
            let overlay = cx.with_vm(|vm| Overlay::script_new(vm));
            let event = std::mem::take(&mut cx.new_draw_event);
            let mut draw = CxDraw::new(cx, &event);
            let mut cx2d = Cx2d::new(&mut draw);
            cx2d.begin_pass(&pass, None);
            list.begin_always(&mut cx2d);
            overlay.begin(&mut cx2d);
            cx2d.begin_root_turtle(size, Layout::flow_overlay());
            app.ui.draw_walk_all(&mut cx2d, &mut Scope::with_data(&mut app.app_state), Walk::fixed(size.x, size.y));
            cx2d.end_pass_sized_turtle();
            overlay.end(&mut cx2d);
            list.end(&mut cx2d);
            cx2d.end_pass(&pass);
        };
        let mut cx = Cx::new(Box::new(|_, _| {}));
        // A desktop-sized window, so the spaces sit in the left rail.
        cx.display_context.screen_size = size;
        let mut app = super::back_navigation_tests::embedded_app(&mut cx);
        clear_pending_updates();

        // Account A has many spaces and has scrolled down the rail.
        app.app_state.logged_in = true;
        app.update_login_visibility(&mut cx);
        draw(&mut cx, &mut app);
        // The spaces sit behind the rail's "More" item: open it, as the user would.
        let more = app.ui.widget(&cx, ids!(more_button)).widget_uid();
        let pressed = cx.capture_actions(|cx| {
            cx.widget_action(more, crate::shared::navigation_bar_button::NavigationBarButtonAction::Clicked)
        });
        AppMain::handle_event(&mut app, &mut cx, &Event::Actions(pressed));
        draw(&mut cx, &mut app);
        for i in 0..30 {
            enqueue_spaces_list_update(SpacesListUpdate::AddJoinedSpace(test_space(i)));
        }
        app.ui.handle_event(&mut cx, &Event::Signal, &mut Scope::with_data(&mut app.app_state));
        draw(&mut cx, &mut app);
        let old_bar = app.ui.widget(&cx, ids!(root_spaces_bar));
        let old_list = old_bar.portal_list(&cx, ids!(spaces_list));
        let old_profile = app.ui.widget(&cx, ids!(profile_icon));
        assert!(!old_list.is_empty() && !old_profile.is_empty());
        assert_eq!(old_bar.as_spaces_bar().borrow().unwrap().joined_space_counts(), (30, 30));
        old_list.set_first_id_and_scroll(20, 0.0);

        // Switching hides the workspace before the old session is cleared.
        app.app_state.logged_in = false;
        app.update_login_visibility(&mut cx);
        let barrier = std::sync::Arc::new(tokio::sync::Notify::new());
        let actions = cx.capture_actions(|cx| {
            cx.action(LogoutAction::ClearAppState { on_clear_appstate: barrier.clone() });
        });
        AppMain::handle_event(&mut app, &mut cx, &Event::Actions(actions));
        assert!(barrier.notified().now_or_never().is_some());

        // Account B has no spaces: its sync sends nothing for the rail to show.
        app.app_state.logged_in = true;
        app.update_login_visibility(&mut cx);
        app.ui.handle_event(&mut cx, &Event::Signal, &mut Scope::with_data(&mut app.app_state));
        draw(&mut cx, &mut app);
        let bar = app.ui.widget(&cx, ids!(root_spaces_bar));
        let list = bar.portal_list(&cx, ids!(spaces_list));
        let profile = app.ui.widget(&cx, ids!(profile_icon));
        assert!(!bar.is_empty() && !list.is_empty() && !profile.is_empty());
        assert_ne!(old_bar.widget_uid(), bar.widget_uid());
        assert_ne!(old_list.widget_uid(), list.widget_uid());
        assert_ne!(old_profile.widget_uid(), profile.widget_uid());
        assert_eq!(bar.as_spaces_bar().borrow().unwrap().joined_space_counts(), (0, 0));
        assert_eq!(list.first_id(), 0);
    }

    #[test]
    fn switching_between_two_sdk_sessions_only_activates_and_saves_the_matching_ui() {
        use crate::matrix_context::SessionPin;
        use crate::settings::crypto_settings::test_support::{Server, install_link_client};
        const TEST: &str = "app::session_state_tests::switching_between_two_sdk_sessions_only_activates_and_saves_the_matching_ui";
        // The SDK client and action sender are process globals.
        if std::env::var_os("HAGENCY_UI_SWITCH_TEST").is_none() {
            let profile = tempfile::tempdir().unwrap();
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST, "--test-threads=1"])
                .env("HAGENCY_UI_SWITCH_TEST", "1")
                .env("HAGENCY_DESKTOP_DATA_DIR", profile.path())
                .env("HAGENCY_NATIVE_CREDENTIAL_IO", "deny")
                .output().unwrap();
            assert!(result.status.success(), "{}\n{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
            assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
            return;
        }
        crate::sliding_sync::backend_runtime().block_on(async {
            let server = Server::with_handler(false, std::sync::Arc::new(|_| None));
            let alice = server.room().await.client();
            let bob = matrix_sdk::Client::builder().homeserver_url(alice.homeserver())
                .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_0]).build().await.unwrap();
            bob.matrix_auth().restore_session(serde_json::from_value(serde_json::json!({
                "access_token": "fixture", "user_id": "@bob:example.org", "device_id": "BOB"
            })).unwrap(), Default::default()).await.unwrap();
            let workspace = std::rc::Rc::new(RefCell::new(None::<App>));
            let picker_ready = std::rc::Rc::new(std::cell::Cell::new(false));
            let (listener, picker) = (workspace.clone(), picker_ready.clone());
            let mut cx = Cx::new(Box::new(move |cx, event| {
                if let Event::Actions(actions) = event {
                    if actions.iter().any(|a| matches!(a.downcast_ref(), Some(LoginAction::AccountPickerReady))) {
                        picker.set(true);
                    }
                    if let Some(app) = listener.borrow_mut().as_mut() {
                        AppMain::handle_event(app, cx, event);
                    }
                }
            }));
            let mut app = super::back_navigation_tests::embedded_app(&mut cx);
            let mut alice_state = AppState::default();
            alice_state.app_prefs.send_on_enter = false;
            let ready = |client: &matrix_sdk::Client, state: &AppState| Box::new(SessionReady {
                session: SessionPin::capture(client).unwrap(), app_state: state.clone(),
            }) as Action;
            install_link_client(Some(alice.clone()));
            app.handle_actions(&mut cx, &vec![ready(&alice, &alice_state)]);
            assert_eq!(app.persistence_owner().as_deref(), alice.user_id());
            assert!(!app.app_state.app_prefs.send_on_enter);
            *workspace.borrow_mut() = Some(app);
            crate::sliding_sync::start_matrix_tokio().unwrap();
            tokio::time::timeout(Duration::from_secs(15), async {
                while !picker_ready.get() {
                    {
                        let mut guard = workspace.borrow_mut();
                        let app = guard.as_mut().unwrap();
                        if app.app_state.logged_in {
                            app.handle_actions(&mut cx, &[Box::new(crate::accounts::AccountAction::Add)]);
                        }
                    }
                    cx.handle_action_receiver();
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }).await.expect("Add Account must clear the workspace and return to the picker");
            let mut app = workspace.borrow_mut().take().unwrap();
            assert!(!app.app_state.logged_in && app.ui_session.is_none());
            assert!(!app.ui.widget(&cx, ids!(overlay_container)).visible());
            let saved_alice = persistence::load_app_state(alice.user_id().unwrap()).await.unwrap().unwrap();
            assert!(!saved_alice.app_prefs.send_on_enter);
            install_link_client(Some(bob.clone()));
            assert!(app.persistence_owner().is_none());
            app.handle_actions(&mut cx, &vec![ready(&bob, &Default::default()), ready(&alice, &alice_state)]);
            assert_eq!(app.persistence_owner().as_deref(), bob.user_id());
            assert!(app.app_state.app_prefs.send_on_enter);
            install_link_client(Some(alice.clone()));
            assert!(app.persistence_owner().is_none(), "Bob's UI cannot save into Alice's directory");
            app.handle_actions(&mut cx, &[ready(&alice, &saved_alice)]);
            assert!(!app.app_state.app_prefs.send_on_enter);
            install_link_client(None);
            let _ = crate::hagency::backend::Service::suspend_current().await;
        });
    }

    #[test]
    fn restore_omits_inaccessible_rooms_and_spaces_from_legacy_snapshots() {
        let private = SelectedRoom::JoinedRoom { room_name_id: RoomNameId::empty(ruma::owned_room_id!("!old:example.org")) };
        let shared = SelectedRoom::JoinedRoom { room_name_id: RoomNameId::empty(ruma::owned_room_id!("!shared:example.org")) };
        let mut state = AppState::default();
        let dock = &mut state.saved_dock_state_home;
        for room in [&private, &shared] {
            dock.open_rooms.insert(room.tab_id(), room.clone());
            dock.room_order.push(room.clone());
            dock.dock_items.insert(room.tab_id(), DockItem::Tab {
                name: room.display_name(), template: id!(CloseableTab), kind: room.dock_kind(),
            });
        }
        dock.selected_room = Some(private.clone());
        state.saved_dock_state_per_space.insert(private.room_id().clone(), dock.clone());
        state.retain_accessible_rooms(|room| (room == shared.room_id()).then_some(RoomState::Joined));
        let dock = &state.saved_dock_state_home;
        assert!(dock.selected_room.is_none() && state.saved_dock_state_per_space.is_empty());
        assert_eq!(dock.room_order, [shared.clone()]);
        assert!(dock.open_rooms.contains_key(&shared.tab_id()));
        assert!(!dock.dock_items.contains_key(&private.tab_id()) && !dock.open_rooms.contains_key(&private.tab_id()));
    }

    #[test]
    fn expired_session_clears_state_before_another_account_logs_in() {
        let mut state = AppState::default();
        state.logged_in = true;
        state.app_prefs.send_on_enter = false;
        state.saved_dock_state_home.room_order.push(SelectedRoom::JoinedRoom {
            room_name_id: RoomNameId::from((
                Some(matrix_sdk::RoomDisplayName::Named("Private room".into())),
                ruma::room_id!("!private:example.org").to_owned(),
            )),
        });

        state.clear_for_session_end();

        assert!(!state.logged_in);
        assert!(state.app_prefs.send_on_enter);
        assert!(state.saved_dock_state_home.room_order.is_empty());
    }

    #[test]
    fn login_continue_button_recovers_after_session_ready_hides_login_and_logout() {
        use crate::matrix_context::SessionPin;
        use crate::settings::crypto_settings::test_support::install_link_client;
        use futures_util::FutureExt;
        const TEST: &str = "app::session_state_tests::login_continue_button_recovers_after_session_ready_hides_login_and_logout";
        if std::env::var_os("HAGENCY_LOGIN_LOGOUT_CONTINUE_TEST").is_none() {
            let profile = tempfile::tempdir().unwrap();
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST, "--test-threads=1"])
                .env("HAGENCY_LOGIN_LOGOUT_CONTINUE_TEST", "1")
                .env("HAGENCY_DESKTOP_DATA_DIR", profile.path())
                .env("HAGENCY_OWNER_DAEMON_HOME", profile.path().join("owner"))
                .env("HAGENCY_NATIVE_CREDENTIAL_IO", "deny")
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr)
            );
            assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
            return;
        }
        crate::sliding_sync::backend_runtime().block_on(async {
            let client = matrix_sdk::Client::builder()
                .homeserver_url("https://hagency.local")
                .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_0])
                .build()
                .await
                .unwrap();
            client
                .matrix_auth()
                .restore_session(
                    serde_json::from_value(serde_json::json!({
                        "access_token": "fixture",
                        "user_id": "@alice:hagency.local",
                        "device_id": "ALICE",
                    }))
                    .unwrap(),
                    Default::default(),
                )
                .await
                .unwrap();
            install_link_client(Some(client.clone()));

            let mut cx = Cx::new(Box::new(|_, _| {}));
            let mut app = super::back_navigation_tests::embedded_app(&mut cx);
            app.update_login_visibility(&mut cx);
            assert!(app.ui.view(&cx, ids!(login_screen_view)).visible());

            let login = app.ui.widget(&cx, ids!(login_screen_view.login_screen));
            login.text_input(&cx, ids!(user_id_input)).set_text(&mut cx, "@alice:hagency.local");
            login.text_input(&cx, ids!(password_input)).set_text(&mut cx, "secret");
            login.text_input(&cx, ids!(homeserver_input)).set_text(&mut cx, "https://hagency.local");

            // 1. Session restore / sign-in marks LoginScreen pending and disables Continue.
            let status_actions = cx.capture_actions(|cx| {
                cx.action(LoginAction::Status {
                    title: "Connecting".into(),
                    status: "Setting up sync service...".into(),
                });
            });
            AppMain::handle_event(&mut app, &mut cx, &Event::Actions(status_actions));
            assert!(!login.button(&cx, ids!(continue_server_button)).borrow().unwrap().enabled());
            assert!(login.modal(&cx, ids!(login_status_modal)).is_open());

            // 2. SessionReady hides login_screen_view immediately while queuing LoginSuccess
            //    for the next action pass (which the hidden View will drop).
            let ready = Box::new(SessionReady {
                session: SessionPin::capture(&client).unwrap(),
                app_state: AppState::default(),
            }) as Action;
            let follow_up = cx.capture_actions(|cx| {
                AppMain::handle_event(&mut app, cx, &Event::Actions(vec![ready]));
            });
            assert!(follow_up.iter().any(|a| matches!(a.downcast_ref(), Some(LoginAction::LoginSuccess))));
            assert!(!app.ui.view(&cx, ids!(login_screen_view)).visible());
            AppMain::handle_event(&mut app, &mut cx, &Event::Actions(follow_up));

            // 3. Logout resets the picker before the next discovery action is delivered.
            let barrier = std::sync::Arc::new(tokio::sync::Notify::new());
            let clear = cx.capture_actions(|cx| {
                cx.action(LogoutAction::ClearAppState { on_clear_appstate: barrier.clone() });
            });
            AppMain::handle_event(&mut app, &mut cx, &Event::Actions(clear));
            assert!(barrier.notified().now_or_never().is_some());
            let logout_success = cx.capture_actions(|cx| {
                cx.action(LogoutAction::LogoutSuccess {
                    revocation_pending: false,
                    epoch: crate::account_session::epoch(),
                });
            });
            AppMain::handle_event(&mut app, &mut cx, &Event::Actions(logout_success));
            assert!(app.ui.view(&cx, ids!(login_screen_view)).visible());
            assert!(!login.modal(&cx, ids!(login_status_modal)).is_open());
            assert!(login.text_input(&cx, ids!(user_id_input)).text().is_empty());
            assert!(login.text_input(&cx, ids!(password_input)).text().is_empty());
            assert_eq!(login.text_input(&cx, ids!(homeserver_input)).text(), crate::login::login_screen::DEFAULT_HAGENCY_SERVER);
            assert!(login.button(&cx, ids!(continue_server_button)).borrow().unwrap().enabled());

            // 4. Switching servers in the dropdown must keep Continue enabled.
            let dropdown = login.drop_down(&cx, ids!(recent_servers));
            let select = cx.capture_actions(|cx| {
                cx.widget_action(dropdown.widget_uid(), DropDownAction::Select(0));
            });
            AppMain::handle_event(&mut app, &mut cx, &Event::Actions(select));
            assert!(login.view(&cx, ids!(manual_server_row)).visible());
            assert!(login.button(&cx, ids!(continue_server_button)).borrow().unwrap().enabled());

            // 5. LogoutSuccess alone must also recover a pending login screen.
            let pending = cx.capture_actions(|cx| {
                cx.action(LoginAction::Status {
                    title: "Connecting".into(),
                    status: "Restoring session...".into(),
                });
            });
            AppMain::handle_event(&mut app, &mut cx, &Event::Actions(pending));
            assert!(!login.button(&cx, ids!(continue_server_button)).borrow().unwrap().enabled());
            let logout_again = cx.capture_actions(|cx| {
                cx.action(LogoutAction::LogoutSuccess {
                    revocation_pending: false,
                    epoch: crate::account_session::epoch(),
                });
            });
            AppMain::handle_event(&mut app, &mut cx, &Event::Actions(logout_again));
            assert!(login.button(&cx, ids!(continue_server_button)).borrow().unwrap().enabled());
            assert!(!login.modal(&cx, ids!(login_status_modal)).is_open());

            install_link_client(None);
            let _ = crate::hagency::backend::Service::suspend_current().await;
        });
    }
}

/// Delivered once the SDK and the matching user's saved state are both ready.
#[derive(Debug)]
pub(crate) struct SessionReady {
    pub session: crate::matrix_context::SessionPin,
    pub app_state: AppState,
}

/// A snapshot of the main dock: all state needed to restore the dock tabs/layout.
#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct SavedDockState {
    /// All items contained in the dock, keyed by their room or space ID.
    #[serde(with = "crate::dock_serde::dock_items")]
    pub dock_items: HashMap<LiveId, DockItem>,
    /// The rooms that are currently open, keyed by their room or space ID.
    #[serde(with = "crate::dock_serde::live_id_map")]
    pub open_rooms: HashMap<LiveId, SelectedRoom>,
    /// The order in which room/thread tabs were last viewed,
    /// from oldest at the front to most recent at the end.
    pub room_order: Vec<SelectedRoom>,
    /// The selected room tab in this dock when the dock state was saved.
    pub selected_room: Option<SelectedRoom>,
}


/// Represents a room currently or previously selected by the user.
///
/// ## PartialEq/Eq equality comparison behavior
/// Room/Space names are ignored for the purpose of equality comparison.
/// Two `SelectedRoom`s are considered equal if their `room_id`s are equal,
/// unless they are `Thread`s,` in which case their `thread_root_event_id`s
/// are also compared for equality.
/// A `Thread` is never considered equal to a non-`Thread`, even if their `room_id`s are equal.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum SelectedRoom {
    JoinedRoom {
        room_name_id: RoomNameId,
    },
    Thread {
        room_name_id: RoomNameId,
        /// The event ID of the root message of this thread,
        /// which is used to distinguish this thread from the main room timeline.
        thread_root_event_id: OwnedEventId,
    },
    InvitedRoom {
        room_name_id: RoomNameId,
    },
    Space {
        space_name_id: RoomNameId,
    },
}

impl SelectedRoom {
    pub fn room_id(&self) -> &OwnedRoomId {
        match self {
            SelectedRoom::JoinedRoom { room_name_id } => room_name_id.room_id(),
            SelectedRoom::InvitedRoom { room_name_id } => room_name_id.room_id(),
            SelectedRoom::Space { space_name_id } => space_name_id.room_id(),
            SelectedRoom::Thread { room_name_id, .. } => room_name_id.room_id(),
        }
    }

    pub fn room_name(&self) -> &RoomNameId {
        match self {
            SelectedRoom::JoinedRoom { room_name_id } => room_name_id,
            SelectedRoom::InvitedRoom { room_name_id } => room_name_id,
            SelectedRoom::Space { space_name_id } => space_name_id,
            SelectedRoom::Thread { room_name_id, .. } => room_name_id,
        }
    }

    /// Returns the joined variant for the given space/room: `Space` if `is_space`, else `JoinedRoom`.
    pub fn to_joined(room_name_id: RoomNameId, is_space: bool) -> Self {
        match is_space {
            true  => SelectedRoom::Space { space_name_id: room_name_id },
            false => SelectedRoom::JoinedRoom { room_name_id },
        }
    }

    /// Upgrades this room from an invite to a joined room or space
    /// if its `room_id` matches the given `room_id`.
    ///
    /// Returns `true` if the room was an `InvitedRoom` with the same `room_id`
    /// that was successfully upgraded; otherwise, returns `false`.
    pub fn upgrade_invite_to_joined(&mut self, room_id: &RoomId, is_space: bool) -> bool {
        let SelectedRoom::InvitedRoom { room_name_id } = self else { return false };
        if room_name_id.room_id() != room_id { return false }
        *self = Self::to_joined(room_name_id.clone(), is_space);
        true
    }

    /// Updates this room's name if it refers to the same room (same room ID).
    ///
    /// Returns `true` if the name was replaced.
    pub fn update_room_name(&mut self, new_room_name: &RoomNameId) -> bool {
        let (SelectedRoom::JoinedRoom { room_name_id }
            | SelectedRoom::Thread { room_name_id, .. }
            | SelectedRoom::InvitedRoom { room_name_id }
            | SelectedRoom::Space { space_name_id: room_name_id }) = self;
        if room_name_id.room_id() != new_room_name.room_id()
            || room_name_id.display_name() == new_room_name.display_name()
        {
            return false;
        }
        *room_name_id = new_room_name.clone();
        true
    }

    /// Returns the `LiveId` of the room tab corresponding to this `SelectedRoom`.
    pub fn tab_id(&self) -> LiveId {
        match self {
            SelectedRoom::Thread { room_name_id, thread_root_event_id } => {
                LiveId::from_str(
                    &format!("{}##{}", room_name_id.room_id(), thread_root_event_id)
                )
            }
            other => LiveId::from_str(other.room_id().as_str()),
        }
    }

    /// Closes & cleans up the UI-side cached state and stops the backend async task
    /// for this thread timeline (if it is one).
    ///
    /// Does nothing for non-thread room kinds (e.g., main room timelines).
    ///
    /// This should be called only when the RoomScreen showing this room thread
    /// has been hidden (e.g., its tab was closed, or the user navigated back on mobile view mode),
    /// but not when it's still reachable via the mobile nav stack or a saved desktop dock.
    pub fn close_thread_timeline(&self, cx: &mut Cx) {
        let SelectedRoom::Thread { room_name_id, thread_root_event_id } = self else { return };
        let room_id = room_name_id.room_id().clone();
        // Drop the stale UI cache so reopening rebuilds a fresh timeline instead of reusing
        // a cache whose backend is about to be freed.
        invalidate_single_timeline_state(cx, &TimelineKind::Thread {
            room_id: room_id.clone(),
            thread_root_event_id: thread_root_event_id.clone(),
        });
        submit_async_request(MatrixRequest::CloseThreadTimeline {
            room_id,
            thread_root_event_id: thread_root_event_id.clone(),
        });
    }

    /// Returns the display name to be shown for this room in the UI.
    pub fn display_name(&self) -> String {
        match self {
            SelectedRoom::JoinedRoom { room_name_id } => room_name_id.to_string(),
            SelectedRoom::InvitedRoom { room_name_id } => room_name_id.to_string(),
            SelectedRoom::Space { space_name_id } => format!("[Space] {space_name_id}"),
            SelectedRoom::Thread { room_name_id, .. } => format!("[Thread] {room_name_id}"),
        }
    }

    /// Returns the dock-tab `kind` template id used to render this room.
    pub fn dock_kind(&self) -> LiveId {
        match self {
            SelectedRoom::JoinedRoom { .. } | SelectedRoom::Thread { .. } => id!(room_screen),
            SelectedRoom::InvitedRoom { .. } => id!(invite_screen),
            SelectedRoom::Space { .. } => id!(space_lobby_screen),
        }
    }
}

impl PartialEq for SelectedRoom {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                SelectedRoom::Thread {
                    room_name_id: lhs_room_name_id,
                    thread_root_event_id: lhs_thread_root_event_id,
                },
                SelectedRoom::Thread {
                    room_name_id: rhs_room_name_id,
                    thread_root_event_id: rhs_thread_root_event_id,
                },
            ) => {
                lhs_room_name_id.room_id() == rhs_room_name_id.room_id()
                    && lhs_thread_root_event_id == rhs_thread_root_event_id
            }
            (SelectedRoom::Thread { .. }, _) | (_, SelectedRoom::Thread { .. }) => false,
            _ => self.room_id() == other.room_id(),
        }
    }
}
impl Eq for SelectedRoom {}

/// Actions sent to the top-level App in order to update / restore its [`AppState`].
///
/// These are *NOT* widget actions.
#[derive(Debug)]
pub enum AppStateAction {
    /// The given room was focused (selected).
    RoomFocused(SelectedRoom),
    /// Resets the focus to none, meaning that no room is selected.
    FocusNone,
    /// The given room or space has successfully been upgraded from being displayed
    /// as an InviteScreen to a RoomScreen or SpaceLobbyScreen.
    UpgradedInviteToJoinedRoom {
        room_id: OwnedRoomId,
        is_space: bool,
    },
    /// The given room or space has a new name.
    ///
    /// This triggers an update to every cached copy of that room/space name.
    RoomNameUpdated(RoomNameId),
    /// The given room was successfully loaded from the homeserver
    /// and is now known to our client.
    ///
    /// The RoomScreen for this room can now fully display the room's timeline.
    RoomLoadedSuccessfully {
        room_name_id: RoomNameId,
        /// `true` if this room is an invitation, `false` otherwise.
        is_invite: bool,
    },
    /// A request to navigate to a different room, optionally closing a prior/current room.
    NavigateToRoom {
        room_to_close: Option<OwnedRoomId>,
        destination_room: BasicRoomDetails,
    },
    None,
}

/// An action to show the generic top-level positive confirmation modal.
///
/// This is NOT a widget action.
#[derive(Debug)]
pub enum PositiveConfirmationModalAction {
    /// Show the confirmation modal with the given content.
    ///
    /// The content is wrapped in a `RefCell` to ensure that only one entity handles it
    /// and that that one entity can take ownership of the content object,
    /// which avoids having to clone it.
    Show(RefCell<Option<ConfirmationModalContent>>),
}

/// An action to show a deletion/removal confirmation modal.
///
/// This is NOT a widget action.
#[derive(Debug)]
pub enum ConfirmDeleteAction {
    /// Show the deletion confirmation modal with the given content.
    ///
    /// The content is wrapped in a `RefCell` to ensure that only one entity handles it
    /// and that that one entity can take ownership of the content object,
    /// which avoids having to clone it.
    Show(RefCell<Option<ConfirmationModalContent>>),
}

#[cfg(test)]
mod back_navigation_tests {
    use super::*;

    /// Rinx as OctoSense seats it: the window-less `RinxContent`, signed out.
    pub(super) fn embedded_app(cx: &mut Cx) -> App {
        let window = WindowHandle::new(cx);
        window.cancel_initial_create(cx);
        cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            register_widgets(vm);
            let component = App::script_component(vm);
            let value = script_eval!(vm, {
                #(component) { ui: mod.widgets.RinxContent {} }
            });
            let mut app = App::script_from_value(vm, value);
            app.embedded = true;
            app
        })
    }

    /// These Cx instances have a no-op platform handler. Dispatch a real cancel
    /// key through the platform first, to assign the cancel-scope owner before
    /// directly testing App's routing (ownership is normally set by dispatch).
    fn settle_cancel_owner(cx: &mut Cx) {
        let key = KeyEvent { key_code: KeyCode::Escape, ..Default::default() };
        for message in [studio::StudioToApp::KeyDown(key.clone()), studio::StudioToApp::KeyUp(key)] {
            cx.dispatch_studio_msg(message, WindowId(0, 0), dvec2(0.0, 0.0));
        }
    }

    /// Delivers Back as the host shell does and reports whether Rinx took it.
    fn back(cx: &mut Cx, app: &mut App) -> bool {
        settle_cancel_owner(cx);
        let event = Event::BackPressed { handled: std::cell::Cell::new(false) };
        AppMain::handle_event(app, cx, &event);
        matches!(event, Event::BackPressed { handled } if handled.get())
    }

    #[test]
    fn restoring_a_saved_session_shows_no_sign_in_until_it_fails() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut app = embedded_app(&mut cx);
        app.restoring_session = true;
        app.update_login_visibility(&mut cx);
        assert!(app.ui.view(&cx, ids!(restoring_view)).visible());
        assert!(!app.ui.view(&cx, ids!(login_screen_view)).visible());

        let failed = cx.capture_actions(|cx| {
            cx.action(LoginAction::LoginFailure("Could not restore previous user session.".into()));
        });
        AppMain::handle_event(&mut app, &mut cx, &Event::Actions(failed));
        assert!(!app.restoring_session);
        assert!(!app.ui.view(&cx, ids!(restoring_view)).visible());
        assert!(app.ui.view(&cx, ids!(login_screen_view)).visible());
    }

    #[test]
    fn back_closes_original_work_review_without_launching_or_replaying_a_task() {
        let mut cx=Cx::new(Box::new(|_,_|{}));let mut app=embedded_app(&mut cx);
        let modal=app.ensure_overlay_modal(&mut cx,id!(work_review_modal));modal.open(&mut cx);
        assert!(back(&mut cx,&mut app));assert!(!modal.is_open());
        modal.open(&mut cx);app.ui.label(&mut cx,ids!(work_review_modal.content.source)).set_text(&mut cx,"old-original-record");
        app.clear_session_ui(&mut cx);assert!(!modal.is_open());assert!(app.ui.label(&mut cx,ids!(work_review_modal.content.source)).text().is_empty());
    }

    #[test]
    fn back_at_the_root_is_left_to_the_host() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut app = embedded_app(&mut cx);
        assert!(!app.app_state.logged_in);
        assert!(!back(&mut cx, &mut app), "Back on the sign-in screen must leave Rinx");
        app.app_state.logged_in = true;
        assert!(!back(&mut cx, &mut app), "Back on the room list must leave Rinx");
    }

    #[test]
    fn back_closes_an_open_rinx_modal() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut app = embedded_app(&mut cx);
        let modal = app.ensure_overlay_modal(&mut cx, id!(space_management_modal));
        modal.open(&mut cx);
        assert!(back(&mut cx, &mut app), "Back must close the open modal");
        assert!(!modal.is_open());
        assert!(!back(&mut cx, &mut app), "With the modal closed, Back goes to the host");
    }

    #[test]
    fn back_closes_invitation_before_its_creation_wizard() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut app = embedded_app(&mut cx);
        let wizard = app.ensure_overlay_modal(&mut cx, id!(space_management_modal));
        let invite = app.ensure_overlay_modal(&mut cx, id!(invite_modal));
        wizard.open(&mut cx);
        invite.open(&mut cx);
        assert!(back(&mut cx, &mut app));
        assert!(!invite.is_open(), "Back must dismiss the foreground invitation");
        assert!(wizard.is_open(), "The completed creation must remain available");
        assert!(back(&mut cx, &mut app));
        assert!(!wizard.is_open());
        assert!(!back(&mut cx, &mut app));
    }

    #[test]
    fn escape_closes_invitation_without_dismissing_its_creation_wizard() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut app = embedded_app(&mut cx);
        let wizard = app.ensure_overlay_modal(&mut cx, id!(space_management_modal));
        let invite = app.ensure_overlay_modal(&mut cx, id!(invite_modal));
        wizard.open(&mut cx);
        invite.open(&mut cx);
        let key = KeyEvent { key_code: KeyCode::Escape, ..Default::default() };
        settle_cancel_owner(&mut cx);
        AppMain::handle_event(&mut app, &mut cx, &Event::KeyDown(key.clone()));
        assert!(wizard.is_open(), "Escape key-down must not close the parent");
        AppMain::handle_event(&mut app, &mut cx, &Event::KeyUp(key));
        assert!(!invite.is_open());
        assert!(wizard.is_open());
    }

    #[test]
    fn confirmation_above_invitation_keeps_navigation_priority() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut app = embedded_app(&mut cx);
        let wizard = app.ensure_overlay_modal(&mut cx, id!(space_management_modal));
        let invite = app.ensure_overlay_modal(&mut cx, id!(invite_modal));
        let confirmation = app.ensure_overlay_modal(&mut cx, id!(positive_confirmation_modal));
        wizard.open(&mut cx);
        invite.open(&mut cx);
        confirmation.open(&mut cx);
        assert!(back(&mut cx, &mut app));
        assert!(!confirmation.is_open());
        assert!(invite.is_open());
        assert!(wizard.is_open());
        assert!(back(&mut cx, &mut app));
        assert!(!invite.is_open());
        assert!(wizard.is_open());
    }

    #[test]
    fn shared_article_is_routed_to_the_tabbed_reader() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut app = embedded_app(&mut cx);
        let room = ruma::room_id!("!article:example.org").to_owned();
        let event = ruma::event_id!("$article").to_owned();
        let actions: ActionsBuf = vec![Box::new(ArticleAction::Read { room: room.clone(), event: event.clone() })];
        let generated = cx.capture_actions(|cx| app.handle_actions(cx, &actions));
        assert!(generated.iter().any(|action| matches!(action.downcast_ref::<WebBrowserAction>(),
            Some(WebBrowserAction::ReadArticle { room: actual_room, event: actual_event }) if actual_room == &room && actual_event == &event)));
        assert!(!app.ui.modal(&mut cx, ids!(article_app_modal)).is_open());
    }

    #[test]
    fn agent_chat_only_opens_a_joined_room_for_the_current_account() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut app = embedded_app(&mut cx);
        let account = ruma::user_id!("@owner:example.test");
        let target = crate::miniapps::palpo::AgentChatTarget::from_reply(&serde_json::json!({
            "v": 1, "requestId": "fleet_a:request_b", "account": account,
            "roomId": "!project:example.test", "agentMxid": "@fleet_a_agent:example.test",
        }), account.as_str()).unwrap();
        for (actor, state) in [
            (None, Some(RoomState::Joined)),
            (Some(ruma::user_id!("@other:example.test")), Some(RoomState::Joined)),
            (Some(account), None), (Some(account), Some(RoomState::Invited)),
            (Some(account), Some(RoomState::Left)),
        ] {
            let actions = cx.capture_actions(|cx| assert!(app.open_agent_chat(cx, &target, actor, state).is_err()));
            assert!(actions.is_empty(), "refused navigation must not auto-join or select a room");
        }
        let actions = cx.capture_actions(|cx| app.open_agent_chat(cx, &target, Some(account), Some(RoomState::Joined)).unwrap());
        assert!(actions.iter().any(|a| matches!(a.as_widget_action().cast::<RoomsListAction>(),
            RoomsListAction::Selected(SelectedRoom::JoinedRoom { room_name_id }) if room_name_id.room_id() == &target.room_id)));
        assert!(app.waiting_to_navigate_to_room.is_none());
    }

    #[test]
    fn signup_invitation_preserves_the_event_but_not_a_stale_navigation() {
        use crate::miniapps::palpo::SignupApprovalTarget;
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut app = embedded_app(&mut cx);
        let account = ruma::user_id!("@admin:example.test");
        let target = SignupApprovalTarget::from_reply(&serde_json::json!({
            "v": 1, "requestId": "a".repeat(32), "account": account,
            "roomId": "!signups:example.test", "eventId": "$original",
        }), account.as_str()).unwrap();
        let room = RoomNameId::empty(target.room_id.clone());
        let unrelated = RoomNameId::empty(ruma::room_id!("!other:example.test").to_owned());

        for (actor, age, should_jump) in [
            (Some(account), 0, true),
            (Some(account), 301, false),
            (Some(ruma::user_id!("@other:example.test")), 0, false),
            (None, 0, false),
        ] {
            app.pending_signup_navigation = Some((target.clone(), std::time::Instant::now() - Duration::from_secs(age)));
            app.waiting_to_navigate_to_room = Some((BasicRoomDetails::RoomId(room.clone()), None));
            let generated = cx.capture_actions(|cx| app.resume_signup_navigation(cx, &unrelated, actor));
            assert!(generated.is_empty());
            assert!(app.pending_signup_navigation.is_some());
            let generated = cx.capture_actions(|cx| app.resume_signup_navigation(cx, &room, actor));
            let jumps: Vec<_> = generated.iter().filter_map(|a| a.downcast_ref::<RoomHistoryAction>()).collect();
            if should_jump {
                assert!(matches!(jumps.as_slice(), [RoomHistoryAction::Jump { room: actual, event }]
                    if actual.room_id() == room.room_id() && event == &target.event_id));
            } else {
                assert!(generated.is_empty(), "expired or different-account navigation must be discarded");
            }
            assert!(app.pending_signup_navigation.is_none());
            assert!(app.waiting_to_navigate_to_room.is_none());
        }

        app.pending_signup_navigation = Some((target, std::time::Instant::now()));
        app.waiting_to_navigate_to_room = Some((BasicRoomDetails::RoomId(unrelated.clone()), None));
        app.cancel_signup_navigation();
        assert_eq!(app.waiting_to_navigate_to_room.as_ref().unwrap().0.room_id(), unrelated.room_id());
    }

    #[test]
    fn web_browser_mobile_call_keeps_the_reader_and_its_history_separate() {
        use crate::home::call_window::CallWindowAction;
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut app = embedded_app(&mut cx);
        let modal = app.ensure_overlay_modal(&mut cx, id!(web_browser_modal));
        let reader = app.ui.web_browser(&cx, ids!(web_browser_modal.content));
        reader.action(&mut cx, modal.clone(), &WebBrowserAction::Open("https://example.org".parse().unwrap()));
        let original = reader.browser_id();
        for with_video in [false, true] {
            let join = CallWindowAction::Join {
                room_id: "!room:example.org".try_into().unwrap(),
                room_name: "Test".into(),
                call_url: "https://call.example.org/#room".into(),
                with_video,
            };
            app.handle_actions(&mut cx, &[Box::new(join)]);
            let call = app.ui.web_browser(&cx, ids!(call_modal.content.call_browser));
            assert_eq!(call.tab_count(), 1);
            assert!(call.session().tabs.is_empty());
            assert!(reader.overlay_occluded());
        }
        app.handle_actions(&mut cx, &[Box::new(CallWindowAction::HangUp)]);
        assert!(modal.is_open());
        assert!(!reader.overlay_occluded());
        assert_eq!(reader.browser_id(), original);
        assert_eq!(reader.session().tabs.len(), 1);
        assert_eq!(app.ui.web_browser(&cx, ids!(call_modal.content.call_browser)).tab_count(), 0);
    }

    #[test]
    fn back_closes_web_reader_before_navigating_the_chat() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut app = embedded_app(&mut cx);
        let modal = app.ensure_overlay_modal(&mut cx, id!(web_browser_modal));
        let browser = app.ui.web_browser(&mut cx, ids!(web_browser_modal.content));
        browser.action(&mut cx, modal.clone(), &WebBrowserAction::Open("https://example.org".parse().unwrap()));
        assert!(modal.is_open());
        assert!(back(&mut cx, &mut app));
        assert!(!modal.is_open());
        assert!(browser.browser_id().is_none());
        assert!(!back(&mut cx, &mut app));
    }

    #[test]
    fn upload_reaction_and_moderation_cancel_keep_the_covered_web_reader_open() {
        for overlay in [id!(file_upload_modal), id!(reaction_picker_modal), id!(moderation_modal)] {
        for escape in [false, true] {
            let mut cx = Cx::new(Box::new(|_, _| {}));
            let mut app = embedded_app(&mut cx);
            let reader_modal = app.ensure_overlay_modal(&mut cx, id!(web_browser_modal));
            let browser = app.ui.web_browser(&mut cx, ids!(web_browser_modal.content));
            browser.action(&mut cx, reader_modal.clone(), &WebBrowserAction::Open("https://example.org".parse().unwrap()));
            let browser_id = browser.browser_id();
            let upload = app.ensure_overlay_modal(&mut cx, overlay);
            upload.open(&mut cx);
            AppMain::handle_event(&mut app, &mut cx, &Event::Actions(Vec::new()));
            if escape {
                settle_cancel_owner(&mut cx);
                let key = KeyEvent { key_code: KeyCode::Escape, ..Default::default() };
                AppMain::handle_event(&mut app, &mut cx, &Event::KeyDown(key.clone()));
                AppMain::handle_event(&mut app, &mut cx, &Event::KeyUp(key));
            } else {
                assert!(back(&mut cx, &mut app));
            }
            assert!(!upload.is_open());
            assert!(reader_modal.is_open(), "Cancelling an upload must preserve the underlying reader");
            assert_eq!(browser.browser_id(), browser_id);
            assert_eq!(browser.session().tabs.len(), 1);
        }
    }

    }

    #[test]
    fn upload_hide_keeps_the_docked_reader_tab() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut app = embedded_app(&mut cx);
        let side = app.ui.mini_apps_side_region(&mut cx, ids!(mini_apps_side));
        side.web_action(&mut cx, &WebBrowserAction::Open("https://example.org".parse().unwrap()));
        let reader = side.reader(&mut cx);
        assert_eq!(reader.session().tabs.len(), 1);
        let id = reader.browser_id();
        let upload = app.ensure_overlay_modal(&mut cx, id!(file_upload_modal));
        upload.open(&mut cx);
        AppMain::handle_event(&mut app, &mut cx, &Event::Actions(Vec::new()));
        AppMain::handle_event(&mut app, &mut cx, &Event::Actions(vec![Box::new(FileUploadModalAction::Hide)]));
        assert!(!upload.is_open());
        assert_eq!(reader.browser_id(), id);
        assert_eq!(reader.session().tabs.len(), 1);
    }

    #[test]
    fn mini_app_modal_hides_reader_and_back_restores_the_same_session() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut app = embedded_app(&mut cx);
        AppMain::handle_event(&mut app, &mut cx, &Event::Actions(vec![Box::new(
            WebBrowserAction::Open("https://example.org".parse().unwrap()),
        )]));
        let browser = app.ui.web_browser(&mut cx, ids!(web_browser_modal.content));
        let browser_id = browser.browser_id();
        assert!(!browser.overlay_occluded());
        AppMain::handle_event(&mut app, &mut cx, &Event::Actions(vec![Box::new(MiniAppsAction::Open)]));
        assert!(app.ui.modal(&mut cx, ids!(octoscript_apps_modal)).is_open());
        assert!(browser.overlay_occluded());
        settle_cancel_owner(&mut cx);
        let escape = KeyEvent {key_code: KeyCode::Escape, ..Default::default()};
        AppMain::handle_event(&mut app, &mut cx, &Event::KeyDown(escape.clone()));
        AppMain::handle_event(&mut app, &mut cx, &Event::KeyUp(escape));
        assert!(app.ui.modal(&mut cx, ids!(web_browser_modal)).is_open(), "Escape belongs to the panel above the reader");
        assert_eq!(browser.browser_id(), browser_id);
        assert!(back(&mut cx, &mut app));
        assert!(!app.ui.modal(&mut cx, ids!(octoscript_apps_modal)).is_open());
        assert!(app.ui.modal(&mut cx, ids!(web_browser_modal)).is_open());
        assert!(!browser.overlay_occluded(), "Back restores visibility before its early return");
        assert_eq!(browser.browser_id(), browser_id);
        assert_eq!(browser.session().tabs.len(), 1);
    }

    #[test]
    fn closing_one_mini_app_cover_keeps_the_reader_occluded_by_the_other() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut app = embedded_app(&mut cx);
        let modal = app.ensure_overlay_modal(&mut cx, id!(web_browser_modal));
        let browser = app.ui.web_browser(&mut cx, ids!(web_browser_modal.content));
        browser.action(&mut cx, modal, &WebBrowserAction::Open("https://example.org".parse().unwrap()));
        let browser_id = browser.browser_id();
        let management = app.ensure_overlay_modal(&mut cx, id!(hagency_management_modal));
        management.open(&mut cx);
        AppMain::handle_event(&mut app, &mut cx, &Event::Actions(vec![Box::new(MiniAppsAction::Open)]));
        assert!(browser.overlay_occluded());
        assert!(back(&mut cx, &mut app));
        assert!(management.is_open());
        assert!(browser.overlay_occluded(), "Closing one panel must not show through a remaining panel");
        assert!(back(&mut cx, &mut app));
        assert!(!management.is_open());
        assert!(!browser.overlay_occluded());
        assert_eq!(browser.browser_id(), browser_id);
        assert_eq!(browser.session().tabs.len(), 1);
    }

    #[test]
    fn fullscreen_and_compact_modals_clear_macos_window_controls() {
        use makepad_widgets::makepad_draw::cx_draw::CxDraw;
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let app = embedded_app(&mut cx);
        let draw_at = |cx: &mut Cx, ui: &WidgetRef, size: Vec2d| {
            let pass = DrawPass::new(cx);
            pass.set_size(cx, size);
            let mut list = DrawList2d::new(cx);
            let overlay = Overlay {
                draw_list: DrawList::new(cx),
            };
            let event = std::mem::take(&mut cx.new_draw_event);
            let mut draw = CxDraw::new(cx, &event);
            let mut cx2d = Cx2d::new(&mut draw);
            cx2d.begin_pass(&pass, None);
            list.begin_always(&mut cx2d);
            overlay.begin(&mut cx2d);
            cx2d.begin_root_turtle(size, Layout::flow_overlay());
            ui.draw_walk_all(&mut cx2d, &mut Scope::empty(), Walk::fixed(size.x, size.y));
            overlay.end(&mut cx2d);
            cx2d.end_pass_sized_turtle();
            list.end(&mut cx2d);
            cx2d.end_pass(&pass);
        };
        let cases: &[(&[LiveId], &[LiveId], Vec2d, &str)] = &[
            (ids!(octoscript_apps_modal), ids!(octoscript_apps_modal.content.header.close), dvec2(900.0, 720.0), "MiniAppsPanel back"),
            (ids!(hagency_management_modal), ids!(hagency_management_modal.content.close), dvec2(900.0, 720.0), "HagencyPanel modal back"),
            (ids!(hagency_management_modal), ids!(hagency_management_modal.content.close), dvec2(390.0, 760.0), "HagencyPanel modal back (mobile narrow)"),
            (ids!(theme_studio_modal), ids!(theme_studio_modal.content.header.studio_close), dvec2(880.0, 720.0), "ThemeStudio close"),
            (ids!(work_review_modal), ids!(work_review_modal.content.close), dvec2(680.0, 680.0), "WorkReview close"),
            (ids!(space_management_modal), ids!(space_management_modal.content.navigation.close), dvec2(1000.0, 720.0), "SpaceManagement cancel"),
            (ids!(approval_inbox_modal), ids!(approval_inbox_modal.content.close), dvec2(900.0, 720.0), "ApprovalInbox back"),
            (ids!(agent_access_modal), ids!(agent_access_modal.content.close), dvec2(900.0, 720.0), "AgentAccess back"),
            (ids!(agent_ops_modal), ids!(agent_ops_modal.content.close), dvec2(900.0, 720.0), "AgentOps back"),
            (ids!(forward_modal), ids!(forward_modal.content.header.controls.back), dvec2(900.0, 720.0), "ForwardPanel back"),
            (ids!(moments_modal), ids!(moments_modal.content.header.controls.back), dvec2(900.0, 720.0), "MomentsPanel back"),
            (ids!(mini_app_modal), ids!(mini_app_modal.content.header.mini_close), dvec2(900.0, 720.0), "MiniAppPanel close"),
        ];
        for (modal_id, control_id, size, label) in cases {
            let modal = app.ensure_overlay_modal(&mut cx, modal_id[0]);
            modal.open(&mut cx);
            draw_at(&mut cx, &app.ui, *size);
            let rect = app.ui.widget(&mut cx, control_id).area().rect(&cx);
            assert!(
                rect.size.x > 0.0 && rect.size.y > 0.0,
                "{label} must have non-zero drawn rect: {rect:?}"
            );
            if cfg!(target_os = "macos") {
                assert!(
                    rect.pos.y >= 28.0,
                    "{label} must clear macOS traffic lights: {rect:?}"
                );
            }
            assert!(
                rect.pos.x + rect.size.x <= size.x + 0.5,
                "{label} must stay inside viewport width {}: {rect:?}",
                size.x
            );
            modal.close(&mut cx);
        }
    }

    #[test]
    fn heavy_overlay_modals_are_lazy_until_first_open_and_survive_reapply() {
        let start = std::time::Instant::now();
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut app = embedded_app(&mut cx);
        let boot_elapsed = start.elapsed();

        // All 31 App-owned overlay modals are lazy slots on frame 0; only `octoscript_apps_modal`
        // remains eager because `src/module.rs` directly queries its child label on frame 0.
        let overlay = app.ui.widget(&cx, ids!(overlay_container));
        let (lazy_slots, eager_modals) = overlay
            .borrow_mut::<account_overlay::AccountOverlay>()
            .unwrap()
            .modal_slot_counts();
        eprintln!(
            "[RinxOverlay frame-0] lazy_slots={lazy_slots}, eager_modals={eager_modals}, embedded_app_init={:.2}ms",
            boot_elapsed.as_secs_f64() * 1000.0,
        );
        assert_eq!(lazy_slots, 31, "all 31 App-controlled modals must be LazyModalSlot");
        assert_eq!(eager_modals, 1, "only externally-queried octoscript_apps_modal stays eager");

        // None of the 31 lazy overlay modals are instantiated on frame 0.
        for modal_id in [
            id!(join_leave_modal),
            id!(work_review_modal),
            id!(image_viewer_modal),
            id!(theme_studio_modal),
            id!(web_browser_modal),
            id!(moderation_modal),
            id!(reaction_picker_modal),
            id!(invite_confirmation_modal),
            id!(logout_confirm_modal),
            id!(event_source_modal),
            id!(verification_modal),
            id!(tsp_verification_modal),
            id!(approval_inbox_modal),
            id!(agent_access_modal),
            id!(space_management_modal),
            id!(new_room_modal),
            id!(hagency_management_modal),
            id!(invite_modal),
            id!(positive_confirmation_modal),
            id!(delete_confirmation_modal),
            id!(block_user_modal),
            id!(file_upload_modal),
            id!(article_app_modal),
            id!(assistant_sheet_modal),
            id!(mini_app_modal),
            id!(forward_modal),
            id!(agent_ops_modal),
            id!(moments_modal),
            id!(room_history_modal),
            id!(create_poll_modal),
            id!(create_agent_modal),
        ] {
            assert!(
                !app.is_overlay_modal_instantiated(&cx, modal_id),
                "lazy modal {modal_id:?} must stay uninstantiated on startup"
            );
        }

        // Closing actions on uninstantiated modals must NOT instantiate them.
        AppMain::handle_event(
            &mut app,
            &mut cx,
            &Event::Actions(vec![
                Box::new(ThemeStudioAction::Close),
                Box::new(SpaceManagementAction::Close),
                Box::new(ForwardAction::Close),
                Box::new(ModerationModalAction::Close),
                Box::new(ReactionPickerAction::Close),
                Box::new(BlockUserModalAction::Close),
                Box::new(InviteModalAction::Close),
                Box::new(EventSourceModalAction::Close),
                Box::new(FileUploadModalAction::Hide),
                Box::new(ImageViewerAction::Hide),
                Box::new(VerificationModalAction::Close),
                Box::new(crate::assistant::AssistantAction::HidePrompt),
                Box::new(LogoutConfirmModalAction::Close {
                    successful: false,
                    was_internal: true,
                }),
                Box::new(JoinLeaveRoomModalAction::Close {
                    room_id: ruma::owned_room_id!("!unused:example.org"),
                    was_internal: true,
                }),
            ]),
        );
        for modal_id in [
            id!(theme_studio_modal),
            id!(space_management_modal),
            id!(forward_modal),
            id!(moderation_modal),
            id!(reaction_picker_modal),
            id!(block_user_modal),
            id!(invite_modal),
            id!(event_source_modal),
            id!(file_upload_modal),
            id!(image_viewer_modal),
            id!(verification_modal),
            id!(assistant_sheet_modal),
            id!(logout_confirm_modal),
            id!(join_leave_modal),
        ] {
            assert!(
                !app.is_overlay_modal_instantiated(&cx, modal_id),
                "closing uninstantiated modal {modal_id:?} must not instantiate it"
            );
        }

        // First open instantiates on demand and opens the modal cleanly.
        AppMain::handle_event(
            &mut app,
            &mut cx,
            &Event::Actions(vec![
                Box::new(WebBrowserAction::Open(
                    "https://example.org".parse().unwrap(),
                )),
                Box::new(LogoutConfirmModalAction::Open),
            ]),
        );
        assert!(app.is_overlay_modal_instantiated(&cx, id!(web_browser_modal)));
        assert!(app.ui.modal(&cx, ids!(web_browser_modal)).is_open());
        assert!(app.is_overlay_modal_instantiated(&cx, id!(logout_confirm_modal)));
        assert!(app.ui.modal(&cx, ids!(logout_confirm_modal)).is_open());

        // ScriptReapply / LiveEdit reload succeeds with a mix of instantiated & uninstantiated slots.
        cx.with_vm(|vm| {
            vm.with_reload(|vm| {
                let value = script_eval!(vm, { mod.widgets.RinxContent {} });
                app.ui
                    .script_apply(vm, &Apply::ScriptReapply, &mut Scope::empty(), value);
            });
        });
        assert!(app.is_overlay_modal_instantiated(&cx, id!(web_browser_modal)));
        assert!(app.is_overlay_modal_instantiated(&cx, id!(logout_confirm_modal)));
        assert!(!app.is_overlay_modal_instantiated(&cx, id!(hagency_management_modal)));
        assert!(!app.is_overlay_modal_instantiated(&cx, id!(file_upload_modal)));
    }

    #[test]
    fn hydrated_startup_shows_home_immediately_and_clears_cleanly_on_restore_failure() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut app = embedded_app(&mut cx);
        app.restoring_session = true;
        app.hydrated_startup_user = Some(ruma::owned_user_id!("@alice:example.org"));
        app.update_login_visibility(&mut cx);
        assert!(
            app.ui.widget(&cx, ids!(overlay_container)).visible(),
            "hydrated cold boot must reveal overlay_container on frame 1"
        );
        assert!(
            app.ui.view(&cx, ids!(home_screen_view)).visible(),
            "hydrated cold boot must reveal home_screen_view on frame 1"
        );
        assert!(!app.ui.view(&cx, ids!(restoring_view)).visible());
        assert!(!app.ui.view(&cx, ids!(login_screen_view)).visible());

        // If session restore fails, hydration is torn down cleanly and sign-in is shown.
        app.end_session_restore(&mut cx);
        assert!(app.hydrated_startup_user.is_none());
        assert!(!app.restoring_session);
        assert!(!app.ui.widget(&cx, ids!(overlay_container)).visible());
        assert!(!app.ui.view(&cx, ids!(home_screen_view)).visible());
        assert!(app.ui.view(&cx, ids!(login_screen_view)).visible());
    }

    #[test]
    fn account_overlay_prunes_closed_modals_and_deduplicates_agent_access_publish() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut app = embedded_app(&mut cx);
        app.app_state.logged_in = true;
        app.ui.widget(&cx, ids!(overlay_container)).set_visible(&mut cx, true);

        // Background Signal & Timer events prune all closed modals and lazy slots.
        AppMain::handle_event(&mut app, &mut cx, &Event::Signal);
        AppMain::handle_event(&mut app, &mut cx, &Event::Timer(TimerEvent { timer_id: 999, time: Some(1.0) }));
        let overlay = app.ui.widget(&cx, ids!(overlay_container));
        let pruned = overlay
            .borrow::<account_overlay::AccountOverlay>()
            .map(|o| o.pruned_modal_dispatches())
            .unwrap_or(0);
        assert!(
            pruned >= 28,
            "expected closed modals & uninstantiated slots to be pruned on Signal/Timer, got {pruned}"
        );

        // Repeated non-pointer events with unchanged epoch & agent_access publish only once.
        let publishes_after_two = app.agent_access_publish_count;
        assert_eq!(publishes_after_two, 1, "first event publishes once");
        AppMain::handle_event(&mut app, &mut cx, &Event::Signal);
        AppMain::handle_event(&mut app, &mut cx, &Event::Actions(Vec::new()));
        assert_eq!(
            app.agent_access_publish_count, publishes_after_two,
            "unchanged epoch & settings must not re-lock CLIENT/SETTINGS"
        );

        // When the closed `octoscript_apps_modal` has an armed parked-isolate reclaim timer,
        // `AccountOverlay` must still deliver `Event::Timer` to its `MiniAppsPanel` so the
        // timer clears and the parked isolate can reclaim on TTL expiry.
        let mini_apps_panel = app
            .ui
            .mini_apps_panel(&cx, ids!(octoscript_apps_modal.content));
        assert!(!mini_apps_panel.needs_background_events());
        let reclaim_timer = mini_apps_panel.arm_parked_reclaim_timer_for_test(&mut cx);
        assert!(mini_apps_panel.needs_background_events());
        AppMain::handle_event(
            &mut app,
            &mut cx,
            &Event::Timer(TimerEvent {
                timer_id: reclaim_timer.0,
                time: Some(2.0),
            }),
        );
        assert!(
            !mini_apps_panel.needs_background_events(),
            "closed octoscript_apps_modal must receive its parked reclaim Timer event"
        );
    }

    #[test]
    fn native_management_cancels_a_pending_agent_modal() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut app = embedded_app(&mut cx);
        app.app_state.logged_in = true;
        crate::home::home_screen::set_effective_is_desktop_for_test(&mut cx, Some(false));
        let modal = app.ui.modal(&cx, ids!(octoscript_apps_modal));
        let panel = app.ui.mini_apps_panel(&cx, ids!(octoscript_apps_modal.content));
        let open: ActionsBuf = vec![Box::new(MiniAppsAction::OpenPalpo("link".into()))];
        app.handle_actions(&mut cx, &open);
        assert!(modal.is_open() && panel.is_opening());
        let management: ActionsBuf = vec![Box::new(HagencyAction::OpenAgents)];
        app.handle_actions(&mut cx, &management);
        assert!(!modal.is_open() && !panel.is_open() && !panel.is_opening());
        crate::home::home_screen::set_effective_is_desktop_for_test(&mut cx, None);
    }

    #[test]
    fn mobile_mode_routes_hagency_in_page_and_blocks_pop_out_window() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut app = embedded_app(&mut cx);
        app.embedded = false;
        app.app_state.logged_in = true;
        crate::home::home_screen::set_effective_is_desktop_for_test(&mut cx, Some(false));

        // Signed-in mobile HagencyAction is delegated to HomeScreen's Agents tab rather than opening a covering modal.
        let management = app.ensure_overlay_modal(&mut cx, id!(hagency_management_modal));
        management.open(&mut cx);
        let actions: ActionsBuf = vec![Box::new(HagencyAction::OpenAgents)];
        app.handle_actions(&mut cx, &actions);
        assert!(!management.is_open(), "mobile HagencyAction must not leave desktop management modal covering the bottom bar");

        // Mobile mode refuses to pop out docked tabs into a separate window.
        let side = app.ui.mini_apps_side_region(&mut cx, ids!(mini_apps_side));
        side.open(&mut cx, &MiniAppsAction::Open);
        assert_eq!(side.tabs().len(), 1);
        let pop_actions: ActionsBuf = vec![Box::new(crate::miniapps::side::MiniAppsSideAction::PopOut)];
        app.handle_actions(&mut cx, &pop_actions);
        assert_eq!(side.tabs().len(), 1, "mobile mode must keep mini-app tabs inside the main window");
        assert!(!app.ui.mini_apps_window_host(&mut cx, ids!(mini_apps_window_host)).is_open());

        crate::home::home_screen::set_effective_is_desktop_for_test(&mut cx, None);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod trace_backpressure_tests {
    use std::{io::{self, Write}, sync::mpsc, thread, time::Duration};

    #[test]
    fn a_stalled_diagnostic_sink_cannot_park_producers() {
        struct StalledSink(Option<mpsc::Receiver<()>>);
        impl Write for StalledSink {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if let Some(release) = self.0.take() { let _ = release.recv(); }
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> { Ok(()) }
        }

        let (release, gate) = mpsc::channel();
        let (mut writer, _guard) = super::native_trace_writer(StalledSink(Some(gate)));
        let dropped = writer.error_counter();
        let (done, finished) = mpsc::channel();
        let producer = thread::spawn(move || {
            for _ in 0..4096 { writer.write_all(b"synthetic record\n").unwrap(); }
            done.send(()).unwrap();
        });

        let finished_before_release = finished.recv_timeout(Duration::from_secs(5)).is_ok();
        release.send(()).unwrap();
        producer.join().unwrap();
        assert!(finished_before_release);
        assert!(dropped.dropped_lines() > 0);
    }
}

#[cfg(test)]
mod caption_controls_tests {
    use super::*;
    use crate::shared::navigation_bar_button::NavigationBarButtonAction;

    fn standalone_app(cx: &mut Cx) -> App {
        cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            register_widgets(vm);
            let value = self::script_mod(vm);
            App::script_from_value(vm, value)
        })
    }

    #[test]
    fn caption_controls_visibility_toggle_and_downward_account_menu() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        cx.display_context.screen_size = dvec2(1280.0, 800.0);
        crate::home::home_screen::set_effective_is_desktop_for_test(&mut cx, Some(true));
        let mut app = standalone_app(&mut cx);

        // Logged out: caption controls remain hidden and window title stays visible.
        app.update_login_visibility(&mut cx);
        assert!(!app.ui.view(&cx, ids!(caption_left_controls)).visible());
        assert!(app.ui.label(&cx, ids!(main_window.caption_bar.caption_label.label)).visible());

        // Logged in on desktop: caption controls become visible and centered window title hides.
        app.app_state.logged_in = true;
        app.update_login_visibility(&mut cx);
        assert!(app.ui.view(&cx, ids!(caption_left_controls)).visible());
        assert!(!app.ui.label(&cx, ids!(main_window.caption_bar.caption_label.label)).visible());

        // Mobile layout: caption controls hide automatically and window title returns.
        crate::home::home_screen::set_effective_is_desktop_for_test(&mut cx, Some(false));
        app.sync_caption_controls(&mut cx);
        assert!(!app.ui.view(&cx, ids!(caption_left_controls)).visible());
        assert!(app.ui.label(&cx, ids!(main_window.caption_bar.caption_label.label)).visible());

        // Back to desktop: visible again and window title hides.
        crate::home::home_screen::set_effective_is_desktop_for_test(&mut cx, Some(true));
        app.sync_caption_controls(&mut cx);
        assert!(app.ui.view(&cx, ids!(caption_left_controls)).visible());
        assert!(!app.ui.label(&cx, ids!(main_window.caption_bar.caption_label.label)).visible());

        // Clicking sidebar toggle flips state and updates tooltip text.
        let toggle_uid = app.ui.widget(&cx, ids!(caption_sidebar_toggle)).widget_uid();
        let click_toggle = cx.capture_actions(|cx| {
            cx.widget_action(toggle_uid, NavigationBarButtonAction::Clicked);
        });
        let emitted = cx.capture_actions(|cx| {
            app.handle_actions(cx, &click_toggle);
        });
        assert!(app.sidebar_collapsed);
        assert!(emitted.iter().any(|a| matches!(
            a.downcast_ref(),
            Some(NavigationBarAction::SetSidebarCollapsed(true))
        )));
        assert_eq!(
            app.ui.navigation_bar_button(&cx, ids!(caption_sidebar_toggle)).borrow().unwrap().tooltip_text(),
            crate::i18n::tr("Expand sidebar")
        );

        // Clicking menu button opens CaptionMenu; clicking again toggles it closed.
        let menu_uid = app.ui.widget(&cx, ids!(caption_menu_button)).widget_uid();
        let click_menu = cx.capture_actions(|cx| {
            cx.widget_action(menu_uid, NavigationBarButtonAction::Clicked);
        });
        app.handle_actions(&mut cx, &click_menu);
        assert!(app.ui.caption_menu(&cx, ids!(caption_menu)).is_currently_shown());
        assert!(app.ui.navigation_bar_button(&cx, ids!(caption_menu_button)).borrow().unwrap().is_selected(&cx));

        let click_menu_again = cx.capture_actions(|cx| {
            cx.widget_action(menu_uid, NavigationBarButtonAction::Clicked);
        });
        app.handle_actions(&mut cx, &click_menu_again);
        assert!(!app.ui.caption_menu(&cx, ids!(caption_menu)).is_currently_shown());
        assert!(!app.ui.navigation_bar_button(&cx, ids!(caption_menu_button)).borrow().unwrap().is_selected(&cx));

        // AccountMenuAction::OpenDown from near the top clamps safely inside the viewport.
        let open_down = cx.capture_actions(|cx| {
            cx.action(AccountMenuAction::OpenDown { pos: dvec2(120.0, 40.0) });
        });
        app.handle_actions(&mut cx, &open_down);
        let account_menu = app.ui.account_menu(&cx, ids!(account_menu));
        assert!(account_menu.is_currently_shown());
        let margin = account_menu.view(&cx, ids!(main_content)).walk(&mut cx).margin;
        assert!(margin.top >= 0.0, "OpenDown must not clip above top edge: {margin:?}");
        assert!(margin.left >= 0.0, "OpenDown must not clip past left edge: {margin:?}");
    }

    #[test]
    fn caption_tab_bar_is_fit_width_and_leaves_right_caption_bar_draggable() {
        use makepad_widgets::makepad_draw::cx_draw::CxDraw;
        let size = dvec2(1280.0, 800.0);
        let mut cx = Cx::new(Box::new(|_, _| {}));
        cx.display_context.screen_size = size;
        crate::home::home_screen::set_effective_is_desktop_for_test(&mut cx, Some(true));
        let mut app = standalone_app(&mut cx);
        app.app_state.logged_in = true;
        app.update_login_visibility(&mut cx);

        let r1 = SelectedRoom::JoinedRoom {
            room_name_id: RoomNameId::new(
                matrix_sdk::RoomDisplayName::Named("dioxus".into()),
                ruma::owned_room_id!("!dioxus:example.org"),
            ),
        };
        let r2 = SelectedRoom::JoinedRoom {
            room_name_id: RoomNameId::new(
                matrix_sdk::RoomDisplayName::Named("general".into()),
                ruma::owned_room_id!("!general:example.org"),
            ),
        };
        let snapshot = CaptionTabsSnapshot {
            tabs: vec![
                crate::home::caption_tabs::CaptionTabEntry::from_room(r1.clone()),
                crate::home::caption_tabs::CaptionTabEntry::from_room(r2.clone()),
            ],
            active_tab: Some(r2.tab_id()),
            recently_closed: Vec::new(),
        };
        app.ui
            .caption_tab_bar(&cx, ids!(caption_tab_bar))
            .set_tabs(&mut cx, &snapshot);

        // Make caption bar visible as a desktop window does and draw one frame.
        app.ui
            .view(&cx, ids!(main_window.caption_bar))
            .set_visible(&mut cx, true);
        cx.redraw_all();
        let pass = DrawPass::new(&mut cx);
        pass.set_size(&mut cx, size);
        let mut list = DrawList2d::new(&mut cx);
        let overlay = cx.with_vm(|vm| Overlay::script_new(vm));
        let event = std::mem::take(&mut cx.new_draw_event);
        {
            let mut draw = CxDraw::new(&mut cx, &event);
            let mut cx2d = Cx2d::new(&mut draw);
            cx2d.begin_pass(&pass, None);
            list.begin_always(&mut cx2d);
            overlay.begin(&mut cx2d);
            cx2d.begin_root_turtle(size, Layout::flow_overlay());
            app.ui
                .view(cx2d.cx, ids!(main_window.caption_bar))
                .draw_walk_all(&mut cx2d, &mut Scope::with_data(&mut app.app_state), Walk::fixed(size.x, 36.0));
            cx2d.end_pass_sized_turtle();
            overlay.end(&mut cx2d);
            list.end(&mut cx2d);
            cx2d.end_pass(&pass);
        }

        let tab_bar = app.ui.caption_tab_bar(&cx, ids!(caption_tab_bar));
        assert_eq!(tab_bar.walk(&mut cx).width, Size::fit());
        let tab_bar_rect = tab_bar.area().rect(&cx);
        let plus_rect = tab_bar.new_tab_button_rect(&cx);
        assert!(tab_bar_rect.size.x > 0.0 && tab_bar_rect.pos.x + tab_bar_rect.size.x < 700.0,
            "caption_tab_bar must only wrap actual tabs and + button: {tab_bar_rect:?}");
        assert!(plus_rect.size.x > 0.0);

        let window_id = app.ui.window(&cx, ids!(main_window)).window_id().unwrap();
        let query = |cx: &mut Cx, app: &mut App, abs: DVec2| {
            let response = std::rc::Rc::new(std::cell::Cell::new(WindowDragQueryResponse::NoAnswer));
            let ev = Event::WindowDragQuery(WindowDragQueryEvent {
                window_id,
                abs,
                response: response.clone(),
            });
            app.ui.handle_event(cx, &ev, &mut Scope::with_data(&mut app.app_state));
            response.get()
        };

        // Clicking on a tab or '+' is a client interaction.
        assert!(matches!(
            query(&mut cx, &mut app, plus_rect.pos + plus_rect.size * 0.5),
            WindowDragQueryResponse::Client
        ));
        // Empty caption space to the right of '+' remains native window drag area.
        let right_empty_spot = dvec2(plus_rect.pos.x + plus_rect.size.x + 120.0, 18.0);
        assert!(matches!(
            query(&mut cx, &mut app, right_empty_spot),
            WindowDragQueryResponse::Caption
        ));
    }

    #[test]
    fn caption_new_tab_flow_opens_tabs_and_switches_back_from_settings() {
        use makepad_widgets::makepad_draw::cx_draw::CxDraw;
        let size = dvec2(1280.0, 800.0);
        let mut cx = Cx::new(Box::new(|_, _| {}));
        cx.display_context.screen_size = size;
        crate::home::home_screen::set_effective_is_desktop_for_test(&mut cx, Some(true));
        let mut app = standalone_app(&mut cx);
        app.app_state.logged_in = true;
        app.update_login_visibility(&mut cx);

        // Draw one frame so HomeScreen's AdaptiveView activates the Desktop layout.
        cx.redraw_all();
        let pass = DrawPass::new(&mut cx);
        pass.set_size(&mut cx, size);
        let mut list = DrawList2d::new(&mut cx);
        let overlay = cx.with_vm(|vm| Overlay::script_new(vm));
        let event = std::mem::take(&mut cx.new_draw_event);
        {
            let mut draw = CxDraw::new(&mut cx, &event);
            let mut cx2d = Cx2d::new(&mut draw);
            cx2d.begin_pass(&pass, None);
            list.begin_always(&mut cx2d);
            overlay.begin(&mut cx2d);
            cx2d.begin_root_turtle(size, Layout::flow_overlay());
            app.ui
                .view(cx2d.cx, ids!(main_window.body))
                .draw_walk_all(&mut cx2d, &mut Scope::with_data(&mut app.app_state), Walk::fixed(size.x, size.y - 36.0));
            cx2d.end_pass_sized_turtle();
            overlay.end(&mut cx2d);
            list.end(&mut cx2d);
            cx2d.end_pass(&pass);
        }

        let r1 = SelectedRoom::JoinedRoom {
            room_name_id: RoomNameId::new(
                matrix_sdk::RoomDisplayName::Named("dioxus".into()),
                ruma::owned_room_id!("!dioxus:example.org"),
            ),
        };
        let r2 = SelectedRoom::JoinedRoom {
            room_name_id: RoomNameId::new(
                matrix_sdk::RoomDisplayName::Named("general".into()),
                ruma::owned_room_id!("!general:example.org"),
            ),
        };

        // Clicking '+' toggles the quick-open popover on and off.
        let toggle = cx.capture_actions(|cx| {
            cx.action(CaptionTabBarAction::ToggleNewTabPopover {
                anchor_rect: Rect { pos: dvec2(180.0, 4.0), size: dvec2(28.0, 28.0) },
            });
        });
        app.handle_actions(&mut cx, &toggle);
        assert!(app.ui.caption_new_tab_popover(&cx, ids!(caption_new_tab_popover)).is_currently_shown());

        // Picking r1 and r2 from the popover opens both in new tabs and syncs CaptionTabBar.
        let dispatch_all = |cx: &mut Cx, app: &mut App, initial: ActionsBuf| {
            let mut queue = initial;
            for _ in 0..5 {
                if queue.is_empty() {
                    break;
                }
                let batch = std::mem::take(&mut queue);
                queue = cx.capture_actions(|cx| {
                    AppMain::handle_event(app, cx, &Event::Actions(batch));
                });
            }
        };

        let open_r1 = cx.capture_actions(|cx| {
            cx.action(CaptionNewTabAction::OpenRoom(r1.clone()));
        });
        dispatch_all(&mut cx, &mut app, open_r1);
        let open_r2 = cx.capture_actions(|cx| {
            cx.action(CaptionNewTabAction::OpenRoom(r2.clone()));
        });
        dispatch_all(&mut cx, &mut app, open_r2);

        assert_eq!(app.caption_tabs_snapshot.tabs.len(), 2);
        assert_eq!(app.caption_tabs_snapshot.active_tab, Some(r2.tab_id()));
        assert_eq!(app.ui.caption_tab_bar(&cx, ids!(caption_tab_bar)).tab_count(&cx), 2);

        // Navigate to Settings -> on desktop, Settings opens in its own native OS window
        // while keeping the main chat view pinned on Home!
        let open_settings = cx.capture_actions(|cx| {
            cx.action(NavigationBarAction::OpenSettings);
        });
        dispatch_all(&mut cx, &mut app, open_settings);
        assert!(app.settings_window_host(&mut cx).is_open());
        assert_eq!(app.app_state.selected_tab, SelectedTab::Home);

        let select_r1 = cx.capture_actions(|cx| {
            cx.action(CaptionTabBarAction::SelectTab(r1.tab_id()));
        });
        dispatch_all(&mut cx, &mut app, select_r1);
        assert_eq!(app.app_state.selected_tab, SelectedTab::Home);
        assert_eq!(app.caption_tabs_snapshot.active_tab, Some(r1.tab_id()));

        // Close tab r2 -> stays on r1 and records r2 in recently_closed.
        let close_r2 = cx.capture_actions(|cx| {
            cx.action(CaptionTabBarAction::CloseTab(r2.tab_id()));
        });
        dispatch_all(&mut cx, &mut app, close_r2);
        assert_eq!(app.caption_tabs_snapshot.tabs.len(), 1);
        assert_eq!(app.caption_tabs_snapshot.active_tab, Some(r1.tab_id()));
        assert_eq!(app.caption_tabs_snapshot.recently_closed, vec![r2]);
    }

    #[test]
    fn overlay_menus_capture_pointer_hits_above_home_screen() {
        use makepad_widgets::makepad_draw::cx_draw::CxDraw;
        use std::cell::Cell;

        let size = dvec2(1280.0, 800.0);
        let mut cx = Cx::new(Box::new(|_, _| {}));
        cx.display_context.screen_size = size;
        crate::home::home_screen::set_effective_is_desktop_for_test(&mut cx, Some(true));
        let mut app = standalone_app(&mut cx);
        app.app_state.logged_in = true;
        app.update_login_visibility(&mut cx);

        let frame_pass = DrawPass::new(&mut cx);
        frame_pass.set_size(&mut cx, size);
        let mut frame_list = DrawList2d::new(&mut cx);
        let mut draw_frame = |cx: &mut Cx, app: &mut App| {
            cx.redraw_all();
            let event = std::mem::take(&mut cx.new_draw_event);
            let mut draw = CxDraw::new(cx, &event);
            let mut cx2d = Cx2d::new(&mut draw);
            cx2d.begin_pass(&frame_pass, None);
            frame_list.begin_always(&mut cx2d);
            cx2d.begin_root_turtle(size, Layout::flow_overlay());
            app.ui
                .widget(cx2d.cx, ids!(overlay_container))
                .draw_walk_all(
                    &mut cx2d,
                    &mut Scope::with_data(&mut app.app_state),
                    Walk::fixed(size.x, size.y),
                );
            cx2d.end_pass_sized_turtle();
            frame_list.end(&mut cx2d);
            cx2d.end_pass(&frame_pass);
        };

        draw_frame(&mut cx, &mut app);
        let window_id = WindowId(0, 0);

        // 1. Open CaptionMenu directly over RoomsSidebar (`home_screen_view` underneath)
        //    and verify `settings_item` wins MouseMove + click over RoomsSidebar.
        let menu_uid = app.ui.widget(&cx, ids!(caption_menu_button)).widget_uid();
        let open_caption_menu = cx.capture_actions(|cx| {
            cx.widget_action(menu_uid, NavigationBarButtonAction::Clicked);
        });
        app.handle_actions(&mut cx, &open_caption_menu);
        draw_frame(&mut cx, &mut app);
        assert!(app.ui.caption_menu(&cx, ids!(caption_menu)).is_currently_shown());
        assert!(app.ui.widget(&cx, ids!(home_screen_view)).visible());

        let settings_item = app.ui.widget(&cx, ids!(caption_menu.main_content.settings_item));
        let raw_rect = settings_item.area().rect(&cx);
        let pt = raw_rect.pos + raw_rect.size * 0.5;
        assert!(pt.x > 0.0 && pt.y > 0.0);

        let overlay_container = app.ui.widget(&cx, ids!(overlay_container));
        let move_ev = Event::MouseMove(MouseMoveEvent {
            abs: pt,
            lock_delta: DVec2::default(),
            window_id,
            modifiers: KeyModifiers::default(),
            time: 1.0,
            handled: Cell::new(Area::Empty),
        });
        overlay_container.handle_event(
            &mut cx,
            &move_ev,
            &mut Scope::with_data(&mut app.app_state),
        );
        assert_eq!(
            move_ev.pointer_claimed_area(),
            settings_item.area(),
            "CaptionMenu settings_item must capture hover above home_screen_view"
        );

        let down_ev = Event::MouseDown(MouseDownEvent {
            abs: pt,
            button: MouseButton::PRIMARY,
            window_id,
            modifiers: KeyModifiers::default(),
            time: 1.1,
            handled: Cell::new(Area::Empty),
        });
        let up_ev = Event::MouseUp(MouseUpEvent {
            abs: pt,
            button: MouseButton::PRIMARY,
            window_id,
            modifiers: KeyModifiers::default(),
            time: 1.2,
        });
        let mut emitted = ActionsBuf::new();
        for ev in [&down_ev, &up_ev] {
            let widget_actions = cx.capture_actions(|cx| {
                overlay_container.handle_event(
                    cx,
                    ev,
                    &mut Scope::with_data(&mut app.app_state),
                );
            });
            if !widget_actions.is_empty() {
                let follow_up = cx.capture_actions(|cx| {
                    overlay_container.handle_event(
                        cx,
                        &Event::Actions(widget_actions),
                        &mut Scope::with_data(&mut app.app_state),
                    );
                });
                emitted.extend(follow_up);
            }
        }
        if !emitted.is_empty() {
            app.handle_actions(&mut cx, &emitted);
            overlay_container.handle_event(
                &mut cx,
                &Event::Actions(emitted),
                &mut Scope::with_data(&mut app.app_state),
            );
        }
        assert!(!app.ui.caption_menu(&cx, ids!(caption_menu)).is_currently_shown());
        assert!(app.settings_window_host(&mut cx).is_open());

        // 2. Return to Chats and open AccountMenu over RoomsSidebar; verify AccountMenu
        //    settings_item wins MouseMove + click over RoomsSidebar underneath.
        let back_to_chats = cx.capture_actions(|cx| {
            cx.action(NavigationBarAction::GoToHome);
        });
        app.handle_actions(&mut cx, &back_to_chats);
        let open_account_menu = cx.capture_actions(|cx| {
            cx.action(AccountMenuAction::OpenDown { pos: dvec2(72.0, 480.0) });
        });
        app.handle_actions(&mut cx, &open_account_menu);
        draw_frame(&mut cx, &mut app);
        assert!(app.ui.account_menu(&cx, ids!(account_menu)).is_currently_shown());

        let acct_settings = app.ui.widget(&cx, ids!(account_menu.main_content.settings_item));
        let acct_pt =
            acct_settings.area().rect(&cx).pos + acct_settings.area().rect(&cx).size * 0.5;
        let acct_move_ev = Event::MouseMove(MouseMoveEvent {
            abs: acct_pt,
            lock_delta: DVec2::default(),
            window_id,
            modifiers: KeyModifiers::default(),
            time: 2.0,
            handled: Cell::new(Area::Empty),
        });
        overlay_container.handle_event(
            &mut cx,
            &acct_move_ev,
            &mut Scope::with_data(&mut app.app_state),
        );
        assert_eq!(
            acct_move_ev.pointer_claimed_area(),
            acct_settings.area(),
            "AccountMenu settings_item must capture hover above home_screen_view"
        );
    }

}
