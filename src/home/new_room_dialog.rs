//! "+" → New room: one screen, Buzz style. Name, optional topic, optional parent
//! Space (defaulting to the currently selected Space when writable), Public
//! (off; hidden for Agent spaces), End-to-end encryption (off: hosted Agents
//! only answer in unencrypted rooms), and Cancel/Create pinned.
//!
//! Creating a room inside a Space follows the authoritative `space_management`
//! and `creation_journal` pipeline so `m.space.child` linking, Agent-space
//! Project `AdoptRoom` registration, and retry recovery stay consistent and
//! never create duplicate rooms.
//!
//! After creation the room opens. The owner's newest Agent joins it through
//! `bring_agent::owner_created_room` only when "Add my newest Agent" is ticked;
//! it is off on every opening, because binding lets the room's members @ it.
use super::creation_journal::Intent;
use super::rooms_list::RoomsListRef;
use super::space_management::{
    self, CreateRoomConfig, RemoteKind, Snapshot, SpaceChoice, SpaceManagementAction,
    SpaceManagementChanged,
};
use crate::matrix_context::{self, SessionPin};
use crate::sliding_sync::{current_user_id, get_client, spawn_async_task};
use crate::utils::RoomNameId;
use anyhow::{anyhow, ensure};
use makepad_widgets::*;
use matrix_sdk::ruma::{OwnedRoomId, OwnedUserId, events::StateEventType};
use std::sync::atomic::{AtomicU64, Ordering};

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*
    let Text = Label {width: Fill height: Fit flow: Flow.Right{wrap: true} draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_regular{font_size: (12 * mod.widgets.RINX_TEXT_SCALE)}}}
    let Hint = Text {draw_text +: {color: mod.widgets.RINX_MUTED text_style.font_size: (10.5 * mod.widgets.RINX_TEXT_SCALE)}}
    let Field = View {width: Fill height: Fit flow: Down spacing: 4}
    let Input = RobrixTextInput {
        width: Fill height: 40 margin: 0 padding: Inset{left: 12 right: 12 top: 8 bottom: 8}
        draw_text.text_style: theme.font_regular{font_size: (12 * mod.widgets.RINX_TEXT_SCALE)}
    }
    mod.widgets.NewRoomSpacePopupMenu = RobrixSettingsPopupMenu {
        width: 420
        menu_item: RobrixSettingsPopupMenuItem {
            height: 36
            padding: Inset{top: 0 bottom: 0 left: 28 right: 14}
            draw_text +: {
                text_overflow: TextOverflow.Ellipsis
                text_style: theme.font_regular{font_size: (12 * mod.widgets.RINX_TEXT_SCALE)}
            }
        }
    }
    let Select = RobrixSettingsDropDown {
        width: Fill height: 40 margin: 0
        popup_menu_position: PopupMenuPosition.BelowInput
        popup_max_height: 288.0
        draw_text +: {
            text_overflow: TextOverflow.Ellipsis
            text_style: theme.font_regular{font_size: (12 * mod.widgets.RINX_TEXT_SCALE)}
        }
        popup_menu: mod.widgets.NewRoomSpacePopupMenu {}
    }
    let Action = RobrixNeutralIconButton {height: 40 icon_walk: Walk{width: 0 height: 0} spacing: 0 padding: Inset{left: 14 right: 14 top: 0 bottom: 0}}
    let Primary = RobrixIconButton {height: 40 icon_walk: Walk{width: 0 height: 0} spacing: 0 padding: Inset{left: 14 right: 14 top: 0 bottom: 0}}

    mod.widgets.NewRoomDialog = #(NewRoomDialog::register_widget(vm)) {
        ..mod.widgets.SmallModal
        width: Fill{max: 480} spacing: 14
        ModalTitle {text: #(crate::i18n::tr("New room")) i18n_text: "New room" margin: Inset{bottom: 6}}
        // Fields scroll; the title and Cancel/Create row stay visible on short windows.
        fields := ScrollYView {
            width: Fill height: Fit{max: FitBound.Rel{base: Base.Full, factor: 0.56}} flow: Down spacing: 14
            Field {Text {text: #(crate::i18n::tr("Name")) i18n_text: "Name"} room_name := Input {empty_text: #(crate::i18n::tr("Give it a name")) i18n_empty_text: "Give it a name"}}
            Field {Text {text: #(crate::i18n::tr("Description · optional")) i18n_text: "Description · optional"} room_topic := Input {empty_text: #(crate::i18n::tr("What is this place for?")) i18n_empty_text: "What is this place for?"}}
            Field {
                Text {text: #(crate::i18n::tr("Space")) i18n_text: "Space"}
                parent_space := Select {labels: [#(crate::i18n::tr("None (standalone room)"))]}
                space_hint := Hint {visible: false}
            }
            public_field := Field {
                public := CheckBox {width: Fill text: #(crate::i18n::tr("Public")) i18n_text: "Public"}
                Hint {text: #(crate::i18n::tr("Allow people to discover and join.")) i18n_text: "Allow people to discover and join."}
            }
            Field {
                encrypted := CheckBox {width: Fill text: #(crate::i18n::tr("End-to-end encryption")) i18n_text: "End-to-end encryption"}
                Hint {text: #(crate::i18n::tr("Off by default: hosted agents only answer in unencrypted rooms.")) i18n_text: "Off by default: hosted agents only answer in unencrypted rooms."}
            }
            Field {
                bring_agent := CheckBox {width: Fill text: #(crate::i18n::tr("Add my newest Agent")) i18n_text: "Add my newest Agent"}
                Hint {text: #(crate::i18n::tr("Off by default: members of this room can @ it, and its replies use its budget.")) i18n_text: "Off by default: members of this room can @ it, and its replies use its budget."}
            }
        }
        status := Text {visible: false}
        ModalButtonsRow {
            padding: Inset{top: 4 bottom: 0}
            cancel := Action {text: #(crate::i18n::tr("Cancel")) i18n_text: "Cancel"}
            open_recovery := Action {visible: false text: #(crate::i18n::tr("Open recovery")) i18n_text: "Open recovery"}
            create := Primary {text: #(crate::i18n::tr("Create room")) i18n_text: "Create room"}
        }
    }
}

/// Opens or closes the dialog; the app shell owns its modal.
#[derive(Clone, Debug)]
pub enum NewRoomAction {
    Open,
    Close,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SpaceHint {
    pub(crate) text: String,
    pub(crate) warning: bool,
}

#[derive(Debug)]
struct SpacesLoaded {
    request: u64,
    session: SessionPin,
    has_saved_creation: bool,
    result: Result<Snapshot, String>,
}

#[derive(Debug)]
enum CreatedOutcome {
    Ready {
        room: RoomNameId,
        owner: Option<OwnedUserId>,
        parent: Option<OwnedRoomId>,
        project_identity: Option<String>,
    },
    SetupPending {
        intent: Intent,
        message: String,
    },
    Failed {
        error: String,
        blocks_space: bool,
    },
}

#[derive(Debug)]
struct Created {
    request: u64,
    session: Option<SessionPin>,
    outcome: CreatedOutcome,
}

static REQUEST: AtomicU64 = AtomicU64::new(1);
fn next_request() -> u64 {
    REQUEST.fetch_add(1, Ordering::Relaxed)
}

/// Whether the user can safely create and register a new room in `choice`.
pub(super) fn is_space_writable(choice: &SpaceChoice, projects_known: bool) -> bool {
    projects_known && choice.can_link && choice.can_register_rooms()
}

/// Formats one dropdown row for a joined Space.
pub(super) fn space_choice_label(choice: &SpaceChoice, projects_known: bool) -> String {
    format!(
        "{} · {}",
        choice.name.display(),
        crate::i18n::tr(choice.type_label(projects_known))
    )
}

pub(super) struct SpaceSelection {
    pub(super) writable: Vec<SpaceChoice>,
    pub(super) selected_index: usize,
    pub(super) fallback_hint: Option<SpaceHint>,
}

/// Resolves the list of selectable spaces, the initial dropdown index (`0` =
/// standalone room), and any fallback warning when the currently selected space
/// cannot accept a new room.
pub(super) fn resolve_space_selection(
    initial: Option<&RoomNameId>,
    snapshot: &Snapshot,
) -> SpaceSelection {
    let writable: Vec<SpaceChoice> = snapshot
        .spaces
        .iter()
        .filter(|choice| is_space_writable(choice, snapshot.projects_known))
        .cloned()
        .collect();
    let Some(target) = initial else {
        let fallback_hint = (!snapshot.projects_known && !snapshot.spaces.is_empty()).then(|| {
            SpaceHint {
                text: crate::i18n::tr(
                    "Space types could not be checked right now; only standalone rooms are available.",
                )
                .to_owned(),
                warning: true,
            }
        });
        return SpaceSelection {
            writable,
            selected_index: 0,
            fallback_hint,
        };
    };
    if let Some(position) = writable
        .iter()
        .position(|choice| choice.name.room_id() == target.room_id())
    {
        return SpaceSelection {
            writable,
            selected_index: position + 1,
            fallback_hint: None,
        };
    }
    let space_name = target.display().into_owned();
    let existing = snapshot
        .spaces
        .iter()
        .find(|choice| choice.name.room_id() == target.room_id());
    let text = match existing {
        Some(choice) if choice.remote_kind == Some(RemoteKind::Agent) => crate::i18n::tr(
            "Ask a project manager on the home server to add rooms to this Agent space. Defaulted to a standalone room.",
        )
        .to_owned(),
        Some(choice) if !snapshot.projects_known || !choice.can_register_rooms() => {
            crate::i18n::format(
                "Space types could not be checked, so \"{space}\" could not be preselected. Defaulted to a standalone room.",
                &[("space", space_name)],
            )
        }
        Some(choice) if !choice.can_link => crate::i18n::format(
            "You do not have permission to add rooms to \"{space}\". Defaulted to a standalone room.",
            &[("space", space_name)],
        ),
        None if !snapshot.projects_known => crate::i18n::format(
            "Space types could not be checked, so \"{space}\" could not be preselected. Defaulted to a standalone room.",
            &[("space", space_name)],
        ),
        _ => crate::i18n::format(
            "\"{space}\" is currently unavailable for new rooms. Defaulted to a standalone room.",
            &[("space", space_name)],
        ),
    };
    SpaceSelection {
        writable,
        selected_index: 0,
        fallback_hint: Some(SpaceHint { text, warning: true }),
    }
}

/// What the form asks the server for: a plain room, never a space, with an
/// optional parent space. Rooms inside an Agent space are always private.
pub(crate) fn new_room_config_in_space(
    name: &str,
    topic: &str,
    public: bool,
    encrypted: bool,
    parent: Option<OwnedRoomId>,
    agent_space: bool,
) -> CreateRoomConfig {
    let public = public && !agent_space;
    CreateRoomConfig {
        name: name.trim().to_owned(),
        topic: topic.trim().to_owned(),
        public,
        // A public room cannot use the encrypted preset; the form keeps them exclusive.
        encrypted: encrypted && !public,
        space: false,
        parent,
    }
}

/// What the form asks the server for when creating a standalone room (no parent).
#[cfg(test)]
pub(crate) fn new_room_config(
    name: &str,
    topic: &str,
    public: bool,
    encrypted: bool,
) -> CreateRoomConfig {
    new_room_config_in_space(name, topic, public, encrypted, None, false)
}

#[derive(Script, ScriptHook, Widget)]
pub struct NewRoomDialog {
    #[source] source: ScriptObjectRef,
    #[deref] view: View,
    #[rust] request: u64,
    #[rust] busy: bool,
    /// "Add my newest Agent" as it was when Create was pressed.
    #[rust] bring_agent: bool,
    /// The space active in the sidebar when the dialog opened, if any.
    #[rust] initial_space: Option<RoomNameId>,
    #[rust] loading_spaces: bool,
    #[rust] projects_known: bool,
    #[rust] writable_spaces: Vec<SpaceChoice>,
    /// Index in `parent_space` dropdown: `0` = standalone room, `1..` = `writable_spaces[i - 1]`
    /// (or the provisional `initial_space` placeholder while `loading_spaces` is true).
    #[rust] selected_space_index: usize,
    #[rust] user_selected_space: bool,
    #[rust] fallback_hint: Option<SpaceHint>,
    /// Last synced width of the overlay popup menu for `parent_space`.
    #[rust] space_menu_width: f64,
    /// True when `creation_journal` holds an uncompleted creation that must be recovered
    /// before starting another space-backed room creation.
    #[rust] saved_creation_blocks_space: bool,
    /// Set when the Matrix room was created inside a Space, but linking or Project
    /// registration did not finish; retrying finishes this exact intent without duplicating.
    #[rust] pending_intent: Option<Intent>,
}

impl Widget for NewRoomDialog {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.sync_space_menu_width(cx);
        self.view.handle_event(cx, event, scope);
        if let Event::Actions(actions) = event {
            self.handle_actions(cx, actions);
        }
    }
    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        self.view.draw_walk(cx, scope, walk)
    }
}

impl NewRoomDialog {
    /// Popup menus draw in the window overlay where `width: Fill` cannot see the
    /// field's parent; synchronize the menu width to the laid-out picker width.
    pub(crate) fn sync_space_menu_width(&mut self, cx: &mut Cx) {
        let mut picker = self.view.drop_down(cx, ids!(parent_space));
        let width = picker.area().rect(cx).size.x;
        if width <= 0.0 || (width - self.space_menu_width).abs() < 0.5 {
            return;
        }
        script_apply_eval!(cx, picker, {
            popup_menu: mod.widgets.NewRoomSpacePopupMenu {
                width: #(width)
            }
        });
        self.space_menu_width = width;
    }

    fn selected_space(&self) -> Option<&SpaceChoice> {
        if self.loading_spaces {
            return None;
        }
        self.selected_space_index
            .checked_sub(1)
            .and_then(|i| self.writable_spaces.get(i))
    }

    fn selected_space_is_loading_placeholder(&self) -> bool {
        self.loading_spaces && self.initial_space.is_some() && self.selected_space_index == 1
    }

    fn selected_is_agent_space(&self) -> bool {
        self.selected_space()
            .is_some_and(|space| space.project_id.is_some())
    }

    fn set_status(&mut self, cx: &mut Cx, text: &str) {
        self.view.label(cx, ids!(status)).set_text(cx, text);
        self.view.label(cx, ids!(status)).set_visible(cx, !text.is_empty());
    }

    fn handle_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        for action in actions {
            if let Some(loaded) = action.downcast_ref::<SpacesLoaded>()
                && loaded.request == self.request
                && loaded.session.is_current()
            {
                self.apply_loaded_spaces(cx, loaded.result.clone(), loaded.has_saved_creation);
            }
            if let Some(created) = action.downcast_ref::<Created>()
                && created.request == self.request
                && created.session.as_ref().is_none_or(SessionPin::is_current)
            {
                self.finish(cx, &created.outcome);
            }
        }
        if self.view.button(cx, ids!(cancel)).clicked(actions) {
            cx.action(NewRoomAction::Close);
            return;
        }
        if self.view.button(cx, ids!(open_recovery)).clicked(actions) {
            cx.action(NewRoomAction::Close);
            cx.action(SpaceManagementAction::Open { parent: None });
            return;
        }
        if self.view.button(cx, ids!(create)).clicked(actions) {
            self.create(cx);
        }
        if self.view.text_input(cx, ids!(room_name)).returned(actions).is_some() {
            self.create(cx);
        }
        if self.view.text_input(cx, ids!(room_name)).changed(actions).is_some() {
            self.render_create(cx);
        }
        if let Some(index) = self.view.drop_down(cx, ids!(parent_space)).selected(actions) {
            if self.pending_intent.is_some() || self.busy {
                // Keep the dropdown aligned with the locked intent while finishing setup.
                self.view
                    .drop_down(cx, ids!(parent_space))
                    .set_selected_item(cx, self.selected_space_index);
            } else {
                self.select_space_index(cx, index);
            }
        }
        // Public rooms cannot be encrypted with this preset; ticking one clears the other.
        if self.view.check_box(cx, ids!(public)).changed(actions) == Some(true) {
            if self.selected_is_agent_space() {
                self.view
                    .check_box(cx, ids!(public))
                    .set_active(cx, false, Animate::No);
            } else {
                self.view
                    .check_box(cx, ids!(encrypted))
                    .set_active(cx, false, Animate::Yes);
            }
        }
        if self.view.check_box(cx, ids!(encrypted)).changed(actions) == Some(true) {
            self.view
                .check_box(cx, ids!(public))
                .set_active(cx, false, Animate::Yes);
        }
    }

    fn select_space_index(&mut self, cx: &mut Cx, index: usize) {
        self.user_selected_space = true;
        self.selected_space_index = index;
        self.fallback_hint = None;
        if self.selected_is_agent_space() {
            self.view
                .check_box(cx, ids!(public))
                .set_active(cx, false, Animate::No);
        }
        self.render_space_state(cx);
        self.render_create(cx);
    }

    fn open(&mut self, cx: &mut Cx) {
        let selected_space = cx
            .get_global_ref::<RoomsListRef>()
            .and_then(|rooms| rooms.get_selected_space());
        self.open_with_space(cx, selected_space);
    }

    pub(crate) fn open_with_space(&mut self, cx: &mut Cx, initial_space: Option<RoomNameId>) {
        self.request = next_request();
        self.busy = false;
        self.bring_agent = false;
        self.initial_space = initial_space;
        self.projects_known = false;
        self.writable_spaces.clear();
        self.user_selected_space = false;
        self.fallback_hint = None;
        self.saved_creation_blocks_space = false;
        self.pending_intent = None;
        for id in [ids!(room_name), ids!(room_topic)] {
            self.view.text_input(cx, id).set_text(cx, "");
        }
        for id in [ids!(public), ids!(encrypted), ids!(bring_agent)] {
            self.view.check_box(cx, id).set_active(cx, false, Animate::No);
        }
        self.view
            .view(cx, ids!(fields))
            .set_scroll_pos(cx, dvec2(0.0, 0.0));
        self.set_status(cx, "");

        if let Some(client) = get_client()
            && let Some(session) = SessionPin::capture(&client)
        {
            self.loading_spaces = true;
            self.selected_space_index = usize::from(self.initial_space.is_some());
            let ticket = self.request;
            spawn_async_task(async move {
                let has_saved_creation = match super::creation_journal::Journal::for_client(&client) {
                    Ok(journal) => match journal.review_records().await {
                        Ok(records) => records.current.is_some(),
                        Err(_) => true,
                    },
                    Err(_) => true,
                };
                let result = space_management::snapshot(&client, None)
                    .await
                    .map_err(|error| error.to_string());
                if session.is_current() {
                    Cx::post_action(SpacesLoaded {
                        request: ticket,
                        session,
                        has_saved_creation,
                        result,
                    });
                }
            });
        } else {
            self.loading_spaces = false;
            self.selected_space_index = 0;
        }

        self.render_space_picker(cx);
        self.render_create(cx);
        self.view.text_input(cx, ids!(room_name)).set_key_focus(cx);
    }

    pub(super) fn apply_loaded_spaces(
        &mut self,
        cx: &mut Cx,
        result: Result<Snapshot, String>,
        has_saved_creation: bool,
    ) {
        self.loading_spaces = false;
        self.saved_creation_blocks_space = has_saved_creation;
        match result {
            Ok(snapshot) => {
                self.projects_known = snapshot.projects_known;
                let resolved = resolve_space_selection(self.initial_space.as_ref(), &snapshot);
                self.writable_spaces = resolved.writable;
                if self.user_selected_space {
                    // User manually picked standalone (`0`) while spaces were loading.
                    self.selected_space_index = 0;
                    self.fallback_hint = None;
                } else {
                    self.selected_space_index = resolved.selected_index;
                    self.fallback_hint = resolved.fallback_hint;
                }
            }
            Err(_) => {
                self.projects_known = false;
                self.writable_spaces.clear();
                self.selected_space_index = 0;
                self.fallback_hint = if self.user_selected_space {
                    None
                } else {
                    let text = match &self.initial_space {
                        Some(space) => crate::i18n::format(
                            "Could not check space permissions for \"{space}\". Defaulted to a standalone room.",
                            &[("space", space.display().into_owned())],
                        ),
                        None => crate::i18n::tr(
                            "Could not load joined spaces. You can still create a standalone room.",
                        )
                        .to_owned(),
                    };
                    Some(SpaceHint { text, warning: true })
                };
            }
        }
        if self.selected_is_agent_space() {
            self.view
                .check_box(cx, ids!(public))
                .set_active(cx, false, Animate::No);
        }
        self.render_space_picker(cx);
        self.render_create(cx);
    }

    fn render_space_picker(&mut self, cx: &mut Cx) {
        let mut labels = vec![crate::i18n::tr("None (standalone room)").to_owned()];
        if self.loading_spaces {
            if let Some(space) = &self.initial_space {
                labels.push(format!(
                    "{} · {}",
                    space.display(),
                    crate::i18n::tr("Checking space…")
                ));
            }
        } else {
            labels.extend(
                self.writable_spaces
                    .iter()
                    .map(|space| space_choice_label(space, self.projects_known)),
            );
        }
        let max_index = labels.len().saturating_sub(1);
        self.selected_space_index = self.selected_space_index.min(max_index);
        let dropdown = self.view.drop_down(cx, ids!(parent_space));
        dropdown.set_labels(cx, labels);
        dropdown.set_selected_item(cx, self.selected_space_index);
        self.render_space_state(cx);
    }

    fn current_space_hint(&self) -> Option<SpaceHint> {
        if self.loading_spaces {
            let text = if self.selected_space_is_loading_placeholder() {
                crate::i18n::tr("Checking space permissions and type…")
            } else {
                crate::i18n::tr("Loading joined spaces…")
            };
            return Some(SpaceHint {
                text: text.to_owned(),
                warning: false,
            });
        }
        if self.saved_creation_blocks_space && self.selected_space().is_some() {
            return Some(SpaceHint {
                text: crate::i18n::tr(
                    "A saved creation needs review in Rooms and spaces before creating another room in a space.",
                )
                .to_owned(),
                warning: true,
            });
        }
        if self.selected_is_agent_space() {
            return Some(SpaceHint {
                text: crate::i18n::tr(
                    "Rooms in an Agent space are private and connected for Agents automatically.",
                )
                .to_owned(),
                warning: false,
            });
        }
        self.fallback_hint.clone()
    }

    fn render_space_state(&mut self, cx: &mut Cx) {
        let is_agent = self.selected_is_agent_space();
        self.view
            .view(cx, ids!(public_field))
            .set_visible(cx, !is_agent);
        if is_agent {
            self.view
                .check_box(cx, ids!(public))
                .set_active(cx, false, Animate::No);
        }
        let hint = self.current_space_hint();
        let mut hint_label = self.view.label(cx, ids!(space_hint));
        match hint {
            Some(hint) => {
                hint_label.set_text(cx, &hint.text);
                hint_label.set_visible(cx, true);
                let theme = crate::theme::snapshot(cx);
                let color = if hint.warning {
                    theme.role("color.status.warning.foreground")
                } else {
                    theme.muted
                };
                script_apply_eval!(cx, hint_label, { draw_text +: { color: #(color) } });
            }
            None => {
                hint_label.set_text(cx, "");
                hint_label.set_visible(cx, false);
            }
        }
        let show_recovery = self.saved_creation_blocks_space
            && self.pending_intent.is_none()
            && self.selected_space().is_some();
        self.view
            .button(cx, ids!(open_recovery))
            .set_visible(cx, show_recovery);
    }

    fn config(&mut self, cx: &mut Cx) -> CreateRoomConfig {
        let selected = self.selected_space();
        let parent = selected.map(|space| space.name.room_id().clone());
        let agent_space = selected.is_some_and(|space| space.project_id.is_some());
        new_room_config_in_space(
            &self.view.text_input(cx, ids!(room_name)).text(),
            &self.view.text_input(cx, ids!(room_topic)).text(),
            self.view.check_box(cx, ids!(public)).active(cx),
            self.view.check_box(cx, ids!(encrypted)).active(cx),
            parent,
            agent_space,
        )
    }

    fn can_submit(&self, cx: &mut Cx) -> bool {
        if self.busy {
            return false;
        }
        if self.pending_intent.is_some() {
            return true;
        }
        if self.selected_space_is_loading_placeholder() {
            return false;
        }
        if self.saved_creation_blocks_space && self.selected_space().is_some() {
            return false;
        }
        !self
            .view
            .text_input(cx, ids!(room_name))
            .text()
            .trim()
            .is_empty()
    }

    fn render_create(&mut self, cx: &mut Cx) {
        let enabled = self.can_submit(cx);
        let button = self.view.button(cx, ids!(create));
        button.set_enabled(cx, enabled);
        let label = if self.pending_intent.is_some() {
            if self.busy {
                "Finishing setup…"
            } else {
                "Finish setup"
            }
        } else if self.busy {
            "Creating…"
        } else {
            "Create room"
        };
        button.set_text(cx, crate::i18n::tr(label));
        self.view.redraw(cx);
    }

    fn create(&mut self, cx: &mut Cx) {
        if !self.can_submit(cx) {
            return;
        }
        if let Some(intent) = self.pending_intent.clone() {
            self.retry_pending_setup(cx, intent);
            return;
        }
        let config = self.config(cx);
        let request = match config.request() {
            Ok(request) => request,
            Err(error) => {
                self.set_status(cx, crate::i18n::tr(&error.to_string()));
                return;
            }
        };
        let Some(client) = get_client() else {
            self.set_status(cx, crate::i18n::tr("Sign in again"));
            return;
        };
        let session = SessionPin::capture(&client);
        let owner = client.user_id().map(ToOwned::to_owned);
        self.busy = true;
        self.bring_agent = self.view.check_box(cx, ids!(bring_agent)).active(cx);
        self.set_status(cx, crate::i18n::tr("Creating…"));
        self.render_create(cx);
        let ticket = self.request;

        let Some(selected) = self.selected_space().cloned() else {
            let name = config.name.clone();
            spawn_async_task(async move {
                let mut request = request;
                super::agent_service::configure_group(&client, &mut request).await;
                if !crate::matrix_context::is_current(&client) {return;}
                let outcome = match client.create_room(request).await {
                    Ok(room) => CreatedOutcome::Ready {
                        room: RoomNameId::new(
                            matrix_sdk::RoomDisplayName::Named(name.into()),
                            room.room_id().to_owned(),
                        ),
                        owner,
                        parent: None,
                        project_identity: None,
                    },
                    Err(error) => CreatedOutcome::Failed {
                        error: error.to_string(),
                        blocks_space: false,
                    },
                };
                Cx::post_action(Created {
                    request: ticket,
                    session,
                    outcome,
                });
            });
            return;
        };

        let parent_id = selected.name.room_id().clone();
        let expected_project = selected.project_id.clone();
        let remote_parent = selected.remote_kind == Some(RemoteKind::Ordinary);
        spawn_async_task(async move {
            let outcome = create_in_space(
                &client,
                owner,
                config,
                parent_id,
                expected_project,
                remote_parent,
            )
            .await;
            Cx::post_action(Created {
                request: ticket,
                session,
                outcome,
            });
        });
    }

    fn retry_pending_setup(&mut self, cx: &mut Cx, intent: Intent) {
        let Some(client) = get_client() else {
            self.set_status(cx, crate::i18n::tr("Sign in again"));
            return;
        };
        let session = SessionPin::capture(&client);
        let owner = client.user_id().map(ToOwned::to_owned);
        self.busy = true;
        self.set_status(cx, crate::i18n::tr("Finishing setup…"));
        self.render_create(cx);
        let ticket = self.request;
        spawn_async_task(async move {
            let project_identity = if intent.project.is_some() {
                crate::hagency::backend::Service::for_current()
                    .ok()
                    .map(|service| service.identity())
            } else {
                None
            };
            let outcome = finish_space_intent(&client, owner, intent, project_identity).await;
            Cx::post_action(Created {
                request: ticket,
                session,
                outcome,
            });
        });
    }

    /// Opens the new room, notifies space/project views, and brings the owner's
    /// newest Agent along when asked.
    fn finish(&mut self, cx: &mut Cx, outcome: &CreatedOutcome) {
        self.busy = false;
        match outcome {
            CreatedOutcome::Ready {
                room,
                owner,
                parent,
                project_identity,
            } => {
                self.pending_intent = None;
                if let (Some(owner), Some(parent_id)) = (owner.as_ref(), parent.as_ref()) {
                    cx.action(SpaceManagementChanged {
                        owner: owner.clone(),
                        parent: Some(parent_id.clone()),
                    });
                } else if let Some(owner) = current_user_id()
                    && let Some(parent_id) = parent.as_ref()
                {
                    cx.action(SpaceManagementChanged {
                        owner,
                        parent: Some(parent_id.clone()),
                    });
                }
                if let Some(identity) = project_identity {
                    cx.action(crate::home::project_tree::ProjectTreeChanged {
                        identity: identity.clone(),
                    });
                }
                crate::hagency::bring_agent::owner_created_room(
                    room.room_id().clone(),
                    self.bring_agent,
                );
                cx.action(NewRoomAction::Close);
                cx.action(crate::app::AppStateAction::NavigateToRoom {
                    room_to_close: None,
                    destination_room: crate::room::BasicRoomDetails::RoomId(room.clone()),
                });
            }
            CreatedOutcome::SetupPending { intent, message } => {
                self.pending_intent = Some(intent.clone());
                self.set_status(cx, message);
                self.render_space_state(cx);
                self.render_create(cx);
            }
            CreatedOutcome::Failed {
                error,
                blocks_space,
            } => {
                if *blocks_space {
                    self.saved_creation_blocks_space = true;
                }
                let message = format!("{}: {error}", crate::i18n::tr("Could not create the room"));
                self.set_status(cx, &message);
                self.render_space_state(cx);
                self.render_create(cx);
            }
        }
    }
}

async fn create_in_space(
    client: &matrix_sdk::Client,
    owner: Option<OwnedUserId>,
    config: CreateRoomConfig,
    parent_id: OwnedRoomId,
    expected_project: Option<String>,
    remote_parent: bool,
) -> CreatedOutcome {
    let preflight: anyhow::Result<Option<String>> = async {
        config.request()?;
        matrix_context::ensure_current(client)?;
        if remote_parent {
            space_management::ensure_remote_ordinary(client, &parent_id).await?;
        }
        space_management::editable_space(client, &parent_id, StateEventType::SpaceChild).await?;
        let mut project_identity = None;
        if !remote_parent {
            let service =
                crate::hagency::backend::Service::for_current().map_err(|e| anyhow!(e))?;
            let projects = service
                .execute(crate::hagency::model::Command::Projects)
                .await
                .map_err(|e| anyhow!(e))?;
            let actual_project = space_management::project_for_space(&projects, &parent_id)?;
            ensure!(
                actual_project == expected_project,
                "{}",
                crate::i18n::tr("The space type changed. Reopen or refresh before creating the room.")
            );
            if expected_project.is_some() {
                project_identity = Some(service.identity());
            }
        }
        matrix_context::ensure_current(client)?;
        Ok(project_identity)
    }
    .await;

    let project_identity = match preflight {
        Ok(identity) => identity,
        Err(error) => {
            return CreatedOutcome::Failed {
                error: error.to_string(),
                blocks_space: false,
            };
        }
    };

    let intent = match super::creation_journal::create(
        client,
        config,
        false,
        expected_project,
        None,
    )
    .await
    {
        Ok(intent) => intent,
        Err(error) => {
            let blocks_space = match super::creation_journal::Journal::for_client(client) {
                Ok(journal) => journal
                    .review_records()
                    .await
                    .map_or(true, |records| records.current.is_some()),
                Err(_) => true,
            };
            return CreatedOutcome::Failed {
                error: error.to_string(),
                blocks_space,
            };
        }
    };

    finish_space_intent(client, owner, intent, project_identity).await
}

async fn finish_space_intent(
    client: &matrix_sdk::Client,
    owner: Option<OwnedUserId>,
    intent: Intent,
    project_identity: Option<String>,
) -> CreatedOutcome {
    match space_management::finish_recorded_creation(client, intent.clone()).await {
        Ok((_, Some(room), false)) => CreatedOutcome::Ready {
            room,
            owner,
            parent: intent.config.parent,
            project_identity,
        },
        Ok((message, _, _)) => CreatedOutcome::SetupPending { intent, message },
        Err(error) => CreatedOutcome::SetupPending {
            intent,
            message: format!(
                "{}: {error}",
                crate::i18n::tr("Created, but setup is incomplete. Use Finish setup to retry.")
            ),
        },
    }
}

impl NewRoomDialogRef {
    pub fn action(&self, cx: &mut Cx, modal: ModalRef, action: &NewRoomAction) {
        let Some(mut inner) = self.borrow_mut() else {
            return;
        };
        match action {
            NewRoomAction::Open => {
                inner.open(cx);
                modal.open(cx);
            }
            NewRoomAction::Close => {
                // A late creation result for this opening is ignored.
                inner.request = next_request();
                inner.busy = false;
                modal.close(cx);
            }
        }
    }
}

#[cfg(test)]
#[path = "new_room_dialog_tests.rs"]
mod tests;
