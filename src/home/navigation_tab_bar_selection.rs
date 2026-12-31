//! Visual state of the rail: which button is marked, the view mode, and the
//! Agents alert dot. Split out of `navigation_tab_bar.rs` (R4) with no behavior change.

use makepad_widgets::*;
use crate::{
    login::login_screen::LoginAction,
    settings::app_preferences::{AppPreferencesAction, ViewModeOverride},
    shared::navigation_bar_button::NavigationBarButtonWidgetExt,
};
use super::{NavigationBarAction, NavigationTabBar, SelectedTab, profile_icon::ProfileIconWidgetExt};

impl NavigationTabBar {
    /// Installs a variant selector on our root `AdaptiveView` that honors the
    /// given [`ViewModeOverride`] preference and the enclosing pane.
    pub(super) fn apply_view_mode(&mut self, mode: ViewModeOverride) {
        self.view.set_variant_selector(crate::home::home_screen::rail_selector(mode));
        self.applied_view_mode = mode;
    }

    pub(in crate::home) fn set_agent_visibility(&mut self, cx: &mut Cx, active: bool, covers: bool) {
        let covers_page = active && covers;
        if self.agent_in_front != active || self.agent_covers_page != covers_page {
            self.agent_in_front = active;
            self.agent_covers_page = covers_page;
            self.apply_selected_tab(cx, None);
        }
    }

    /// Marks the selected main page and the visible desktop Agent panel.
    ///
    /// If `tab` is `None`, the existing selection is re-applied without changing it.
    pub(super) fn apply_selected_tab(&mut self, cx: &mut Cx, tab: Option<SelectedTab>) {
        if let Some(t) = tab {
            self.selected_tab = t;
        }
        let home    = self.view.navigation_bar_button(cx, ids!(home_button));
        let contacts = self.view.navigation_bar_button(cx, ids!(contacts_button));
        let profile = self.view.profile_icon(cx, ids!(profile_icon));
        // Explore Rooms keeps Home marked: on desktop it is opened from the chat
        // list's "New or Join" menu, so it belongs to Home (as mobile marks Discover).
        self.view.navigation_bar_button(cx, ids!(agent_button)).set_selected(cx, self.agent_in_front);
        let page_visible = !self.agent_covers_page;
        home.set_selected(cx, page_visible && matches!(self.selected_tab, SelectedTab::Home | SelectedTab::AddRoom));
        contacts.set_selected(cx, page_visible && self.selected_tab == SelectedTab::Contacts);
        profile.set_selected(cx, self.avatar_menu_open || (page_visible && matches!(self.selected_tab, SelectedTab::Settings | SelectedTab::Me)));
        let chats_tab = self.view.navigation_bar_button(cx, ids!(chats_tab));
        let has_mobile_tabs = !chats_tab.is_empty();
        let palette = (chats_tab.widget_uid(), self.selected_tab.clone());
        let update_palette = has_mobile_tabs && self.mobile_palette.as_ref() != Some(&palette);
        for (id, selected) in [
            (ids!(chats_tab), matches!(self.selected_tab, SelectedTab::Home | SelectedTab::Space {..})),
            (ids!(agents_tab), self.selected_tab == SelectedTab::Agents),
            (ids!(contacts_tab), self.selected_tab == SelectedTab::Contacts),
            (ids!(discover_tab), matches!(self.selected_tab, SelectedTab::Discover | SelectedTab::AddRoom)),
            (ids!(me_tab), matches!(self.selected_tab, SelectedTab::Me | SelectedTab::Settings)),
        ] {
            let button = self.view.navigation_bar_button(cx, id);
            button.set_selected(cx, selected);
            if update_palette && !button.is_empty() {
                let alert_on_agents = id == ids!(agents_tab)
                    && self.mobile_approval_alert.is_some_and(|(alert, _)| alert);
                let color = if alert_on_agents {
                    self.appearance.role("color.status.danger.foreground")
                } else if selected {
                    self.appearance.accent
                } else {
                    self.appearance.ink
                };
                let mut icon = self.view.icon(cx, &[id[0], id!(icon)]);
                script_apply_eval!(cx, icon, {draw_icon +: {color: #(color)}});
                self.view.label(cx, &[id[0], id!(label)]).set_text_color(cx, color);
            }
        }
        if update_palette {
            self.mobile_approval_alert = None;
            self.mobile_palette = Some(palette);
        }
    }
}

impl NavigationTabBar {
    /// A permission request that waits for this account turns the Agents item
    /// red, with a dot after its label, until the request is decided or gone.
    pub(super) fn apply_approval_alert(&mut self, cx: &mut Cx) {
        // So does a resource admission request that waits for the server's administrator.
        let alert = crate::hagency::pending_approvals::total() > 0
            || crate::hagency::pending_admissions::total() > 0;
        self.apply_approval_alert_state(cx, alert);
    }

    pub(super) fn apply_approval_alert_state(&mut self, cx: &mut Cx, alert: bool) {
        // A dot also invites a first local Agent on platforms that host local Agents;
        // on mobile-only platforms the dot reflects actionable pending approvals.
        let first_agent = crate::hagency::ui::SUPPORTS_LOCAL_HOSTING
            && crate::hagency::agent_presence::needs_first_agent();
        let text = if alert || first_agent {
            format!("{} ●", crate::i18n::tr("Agents"))
        } else {
            crate::i18n::tr("Agents").to_owned()
        };
        let mut changed = false;

        // Desktop left-rail `agent_button` (created lazily by AdaptiveView).
        let label = self.view.label(cx, ids!(agent_button.label));
        let mut icon = self.view.icon(cx, ids!(agent_button.icon));
        if label.is_empty() || icon.is_empty() {
            self.approval_alert = None;
        } else if self.approval_alert != Some(alert) || label.text() != text {
            self.approval_alert = Some(alert);
            // The rail is dark in the light theme (ink-on-accent), so the page ink
            // vanished on it until hover; use the rail's own foreground instead.
            let color = if alert {
                self.appearance.role("color.status.danger.foreground")
            } else {
                self.appearance.nav_ink()
            };
            script_apply_eval!(cx, icon, {draw_icon +: {color: #(color)}});
            label.set_text(cx, &text);
            label.set_text_color(cx, color);
            changed = true;
        }

        // Mobile bottom-bar `agents_tab` (created lazily by AdaptiveView).
        let mobile_label = self.view.label(cx, ids!(agents_tab.label));
        let mut mobile_icon = self.view.icon(cx, ids!(agents_tab.icon));
        let mobile_selected = self.selected_tab == SelectedTab::Agents;
        if mobile_label.is_empty() || mobile_icon.is_empty() {
            self.mobile_approval_alert = None;
        } else if self.mobile_approval_alert != Some((alert, mobile_selected))
            || mobile_label.text() != text
        {
            self.mobile_approval_alert = Some((alert, mobile_selected));
            let color = if alert {
                self.appearance.role("color.status.danger.foreground")
            } else if mobile_selected {
                self.appearance.accent
            } else {
                self.appearance.ink
            };
            script_apply_eval!(cx, mobile_icon, {draw_icon +: {color: #(color)}});
            mobile_label.set_text(cx, &text);
            mobile_label.set_text_color(cx, color);
            changed = true;
        }

        if changed {
            self.view.redraw(cx);
        }
    }

    /// Follows selections made elsewhere, re-login and view-mode changes.
    pub(super) fn handle_nav_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        for action in actions {
            // If another widget programmatically selected a new tab,
            // update our buttons' visual selection state accordingly.
            if let Some(NavigationBarAction::TabSelected(tab)) = action.downcast_ref() {
                self.apply_selected_tab(cx, Some(tab.clone()));
                self.reveal_more_for(cx, tab);
                continue;
            }

            // Upon login (mostly re-login), go back to the home tab
            // because the profile/settings tab will have been selected upon logout.
            if let Some(LoginAction::LoginSuccess) = action.downcast_ref() {
                self.avatar_menu_open = false;
                self.apply_selected_tab(cx, Some(SelectedTab::Home));
                cx.action(NavigationBarAction::GoToHome);
                continue;
            }

            if let Some(AppPreferencesAction::ViewModeChanged(new_mode)) = action.downcast_ref() {
                if *new_mode != self.applied_view_mode {
                    self.apply_view_mode(*new_mode);
                    self.view.redraw(cx);
                }
            }
        }
    }
}
