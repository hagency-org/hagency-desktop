//! A modal dialog for creating and sending MSC3381 Matrix polls (`org.matrix.msc3381.poll.start`).

use std::collections::HashSet;
use std::fmt;

use makepad_widgets::*;
use matrix_sdk::{
    Room,
    ruma::{
        OwnedRoomId, UInt,
        events::poll::{
            start::PollKind,
            unstable_start::{
                NewUnstablePollStartEventContent, UnstablePollAnswer, UnstablePollAnswers,
                UnstablePollStartContentBlock, UnstablePollStartEventContent,
            },
        },
    },
};

use crate::shared::popup_list::{PopupKind, enqueue_popup_notification};
use crate::sliding_sync::get_client;

/// Minimum number of answer options required by Matrix MSC3381 polls.
pub const MIN_POLL_OPTIONS: usize = 2;
/// Maximum number of answer options supported by the poll creation modal.
pub const MAX_POLL_OPTIONS: usize = 10;
/// Soft character limit for a poll question.
pub const MAX_QUESTION_CHARS: usize = 500;
/// Soft character limit for an individual poll option.
pub const MAX_OPTION_CHARS: usize = 200;

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    mod.widgets.CreatePollOptionRow = View {
        width: Fill
        height: Fit
        flow: Right
        spacing: 8
        align: Align{x: 0.0, y: 0.5}

        option_input := RobrixTextInput {
            width: Fill
            height: Fit
            draw_text +: {
                text_style: REGULAR_TEXT {font_size: (11 * mod.widgets.RINX_TEXT_SCALE)}
                color: mod.widgets.RINX_INK
            }
            empty_text: #(crate::i18n::tr("Poll option")) i18n_empty_text: "Poll option"
        }

        remove_option_button := RobrixIconButton {
            width: 34
            height: 34
            padding: 0
            spacing: 0
            margin: 0
            align: Align{x: 0.5, y: 0.5}
            draw_icon.svg: (ICON_CLOSE)
            draw_icon.color: mod.widgets.RINX_MUTED
            icon_walk: Walk{width: 14, height: 14, margin: 0}
            draw_bg +: {
                color: mod.widgets.RINX_FIELD
                color_hover: mod.widgets.RINX_HOVER
                color_down: mod.widgets.RINX_PRESSED
                border_color: mod.widgets.RINX_BORDER
                border_size: 1.0
                border_radius: 6.0
            }
        }
    }

    mod.widgets.CreatePollToggleButton = RinxButton {
        width: Fill
        height: (36.0 * mod.widgets.RINX_TEXT_SCALE)
        padding: Inset{left: 10, right: 10, top: 0, bottom: 0}
        align: Align{x: 0.0, y: 0.5}
        draw_bg +: {
            color: mod.widgets.RINX_SURFACE
            color_hover: mod.widgets.RINX_HOVER
            color_down: mod.widgets.RINX_PRESSED
            border_color: mod.widgets.RINX_BORDER
            border_size: 1.0
            border_radius: 6.0
        }
    }

    mod.widgets.CreatePollModal = set_type_default() do #(CreatePollModal::register_widget(vm)) {
        ..mod.widgets.SmallModal
        width: Fill { max: 500 }
        spacing: 12
        draw_bg +: {
            color: mod.widgets.RINX_SURFACE
            border_color: mod.widgets.RINX_BORDER
            border_size: 1.0
            border_radius: 10.0
        }

        title := ModalTitle {
            margin: Inset{bottom: 6}
            text: #(crate::i18n::tr("Create poll")) i18n_text: "Create poll"
        }

        View {
            width: Fill
            height: Fit
            flow: Down
            spacing: 6

            RinxLabel {
                width: Fill
                height: Fit
                text: #(crate::i18n::tr("Question")) i18n_text: "Question"
                draw_text +: {
                    text_style: theme.font_bold {font_size: (11 * mod.widgets.RINX_TEXT_SCALE)}
                    color: mod.widgets.RINX_INK
                }
            }

            question_input := RobrixTextInput {
                width: Fill
                height: Fit
                draw_text +: {
                    text_style: REGULAR_TEXT {font_size: (11.5 * mod.widgets.RINX_TEXT_SCALE)}
                    color: mod.widgets.RINX_INK
                }
                empty_text: #(crate::i18n::tr("Ask a question…")) i18n_empty_text: "Ask a question…"
            }
        }

        View {
            width: Fill
            height: Fit
            flow: Down
            spacing: 8

            View {
                width: Fill
                height: Fit
                flow: Right
                align: Align{x: 0.0, y: 0.5}
                spacing: 8

                RinxLabel {
                    width: Fill
                    height: Fit
                    text: #(crate::i18n::tr("Options")) i18n_text: "Options"
                    draw_text +: {
                        text_style: theme.font_bold {font_size: (11 * mod.widgets.RINX_TEXT_SCALE)}
                        color: mod.widgets.RINX_INK
                    }
                }

                options_count_label := RinxLabel {
                    width: Fit
                    height: Fit
                    draw_text +: {
                        color: mod.widgets.RINX_MUTED
                        text_style: REGULAR_TEXT {font_size: (10 * mod.widgets.RINX_TEXT_SCALE)}
                    }
                    text: "2 / 10"
                }
            }

            options_container := View {
                width: Fill
                height: Fit
                flow: Down
                spacing: 8
            }

            add_option_button := RinxButton {
                width: Fit
                height: (34.0 * mod.widgets.RINX_TEXT_SCALE)
                padding: Inset{left: 12, right: 12, top: 0, bottom: 0}
                text: #(crate::i18n::tr("+ Add option")) i18n_text: "+ Add option"
            }
        }

        RoundedView {
            width: Fill
            height: Fit
            flow: Down
            spacing: 8
            padding: 12
            show_bg: true
            draw_bg +: {
                color: mod.widgets.RINX_FIELD
                border_color: mod.widgets.RINX_BORDER
                border_size: 1.0
                border_radius: 8.0
            }

            RinxLabel {
                width: Fill
                height: Fit
                text: #(crate::i18n::tr("Selection mode")) i18n_text: "Selection mode"
                draw_text +: {
                    text_style: theme.font_bold {font_size: (10.5 * mod.widgets.RINX_TEXT_SCALE)}
                    color: mod.widgets.RINX_INK
                }
            }

            View {
                width: Fill
                height: Fit
                flow: Right
                spacing: 8

                single_choice_button := mod.widgets.CreatePollToggleButton {
                    text: "● Single choice"
                }

                multi_choice_button := mod.widgets.CreatePollToggleButton {
                    text: "○ Multiple choice"
                }
            }

            max_selections_row := View {
                visible: false
                width: Fill
                height: Fit
                flow: Right
                align: Align{x: 0.0, y: 0.5}
                spacing: 8
                padding: Inset{top: 2}

                max_selections_label := RinxLabel {
                    width: Fill
                    height: Fit
                    draw_text +: {
                        color: mod.widgets.RINX_INK
                        text_style: REGULAR_TEXT {font_size: (10.5 * mod.widgets.RINX_TEXT_SCALE)}
                    }
                    text: "Up to 2 selections"
                }

                decrease_max_button := RinxButton {
                    width: 34
                    height: 32
                    padding: 0
                    text: "−"
                }

                increase_max_button := RinxButton {
                    width: 34
                    height: 32
                    padding: 0
                    text: "+"
                }
            }
        }

        RoundedView {
            width: Fill
            height: Fit
            flow: Down
            spacing: 8
            padding: 12
            show_bg: true
            draw_bg +: {
                color: mod.widgets.RINX_FIELD
                border_color: mod.widgets.RINX_BORDER
                border_size: 1.0
                border_radius: 8.0
            }

            RinxLabel {
                width: Fill
                height: Fit
                text: #(crate::i18n::tr("Result visibility")) i18n_text: "Result visibility"
                draw_text +: {
                    text_style: theme.font_bold {font_size: (10.5 * mod.widgets.RINX_TEXT_SCALE)}
                    color: mod.widgets.RINX_INK
                }
            }

            View {
                width: Fill
                height: Fit
                flow: Down
                spacing: 6

                disclosed_button := mod.widgets.CreatePollToggleButton {
                    text: "● Show results immediately"
                }

                undisclosed_button := mod.widgets.CreatePollToggleButton {
                    text: "○ Hide results until poll ends"
                }
            }

            visibility_hint := RinxLabel {
                width: Fill
                height: Fit
                flow: Flow.Right{wrap: true}
                draw_text +: {
                    color: mod.widgets.RINX_MUTED
                    text_style: REGULAR_TEXT {font_size: (10 * mod.widgets.RINX_TEXT_SCALE)}
                }
                text: "Voters see live results as soon as votes are cast."
            }
        }

        error_label := RinxLabel {
            visible: false
            width: Fill
            height: Fit
            flow: Flow.Right{wrap: true}
            draw_text +: {
                color: mod.widgets.RINX_DANGER_FG
                text_style: REGULAR_TEXT {font_size: (10.5 * mod.widgets.RINX_TEXT_SCALE)}
            }
            text: ""
        }

        buttons_view := ModalButtonsRow {
            padding: Inset{top: 8, bottom: 2}

            cancel_button := RinxModalNeutralButton {
                width: Fit{min: FitBound.Abs(104.0)}
                spacing: 0
                icon_walk: Walk{width: 0, height: 0, margin: 0}
                text: #(crate::i18n::tr("Cancel")) i18n_text: "Cancel"
            }

            submit_button := RinxPrimaryButton {
                width: Fit{min: FitBound.Abs(128.0)}
                height: (38.0 * mod.widgets.RINX_TEXT_SCALE)
                padding: Inset{left: 16, right: 16, top: 0, bottom: 0}
                text: #(crate::i18n::tr("Create poll")) i18n_text: "Create poll"
            }
        }
    }
}

/// Actions emitted to open or close the [`CreatePollModal`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CreatePollModalAction {
    /// Open the poll creation modal for the given room.
    Open(OwnedRoomId),
    /// Close the poll creation modal.
    Close,
    #[default]
    None,
}

/// Internal result posted back to the UI thread when sending a poll completes.
#[derive(Clone, Debug)]
struct CreatePollResultAction {
    request: u64,
    room_id: OwnedRoomId,
    result: Result<(), String>,
}

/// Unvalidated poll creation form input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreatePollDraft {
    pub question: String,
    pub options: Vec<String>,
    /// Maximum number of answers a voter may choose (`1` for single-choice, `2..=options.len()` for multi-choice).
    pub max_selections: usize,
    pub kind: PollKind,
}

/// Validated, normalized poll draft ready to construct an MSC3381 event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatedPollDraft {
    pub question: String,
    pub options: Vec<String>,
    pub max_selections: usize,
    pub kind: PollKind,
}

/// Form validation errors for creating a poll.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CreatePollValidationError {
    EmptyQuestion,
    QuestionTooLong(usize),
    TooFewOptions,
    TooManyOptions,
    EmptyOption(usize),
    OptionTooLong(usize, usize),
    DuplicateOption(String),
    InvalidMaxSelections { requested: usize, max_allowed: usize },
}

impl fmt::Display for CreatePollValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyQuestion => write!(f, "Enter a poll question."),
            Self::QuestionTooLong(limit) => {
                write!(f, "Poll question must be at most {limit} characters.")
            }
            Self::TooFewOptions => {
                write!(f, "Add at least {MIN_POLL_OPTIONS} poll options.")
            }
            Self::TooManyOptions => {
                write!(f, "A poll can have at most {MAX_POLL_OPTIONS} options.")
            }
            Self::EmptyOption(index) => {
                write!(f, "Option {} cannot be empty.", index + 1)
            }
            Self::OptionTooLong(index, limit) => {
                write!(
                    f,
                    "Option {} must be at most {limit} characters.",
                    index + 1
                )
            }
            Self::DuplicateOption(text) => {
                write!(f, "Duplicate option \"{text}\". Each option must be unique.")
            }
            Self::InvalidMaxSelections {
                requested,
                max_allowed,
            } => write!(
                f,
                "Max selections ({requested}) must be between 1 and {max_allowed}."
            ),
        }
    }
}

impl CreatePollDraft {
    /// Validates and trims the poll question, options, and selection bounds.
    pub fn validate(&self) -> Result<ValidatedPollDraft, CreatePollValidationError> {
        let question = self.question.trim().to_owned();
        if question.is_empty() {
            return Err(CreatePollValidationError::EmptyQuestion);
        }
        if question.chars().count() > MAX_QUESTION_CHARS {
            return Err(CreatePollValidationError::QuestionTooLong(
                MAX_QUESTION_CHARS,
            ));
        }

        if self.options.len() < MIN_POLL_OPTIONS {
            return Err(CreatePollValidationError::TooFewOptions);
        }
        if self.options.len() > MAX_POLL_OPTIONS {
            return Err(CreatePollValidationError::TooManyOptions);
        }

        let mut normalized = Vec::with_capacity(self.options.len());
        let mut seen = HashSet::with_capacity(self.options.len());
        for (idx, raw) in self.options.iter().enumerate() {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(CreatePollValidationError::EmptyOption(idx));
            }
            if trimmed.chars().count() > MAX_OPTION_CHARS {
                return Err(CreatePollValidationError::OptionTooLong(
                    idx,
                    MAX_OPTION_CHARS,
                ));
            }
            let key = trimmed.to_lowercase();
            if !seen.insert(key) {
                return Err(CreatePollValidationError::DuplicateOption(
                    trimmed.to_owned(),
                ));
            }
            normalized.push(trimmed.to_owned());
        }

        let max_allowed = normalized.len();
        if self.max_selections == 0 || self.max_selections > max_allowed {
            return Err(CreatePollValidationError::InvalidMaxSelections {
                requested: self.max_selections,
                max_allowed,
            });
        }

        Ok(ValidatedPollDraft {
            question,
            options: normalized,
            max_selections: self.max_selections,
            kind: self.kind.clone(),
        })
    }
}

/// Formats the plain-text fallback (`org.matrix.msc1767.text`) shown by clients
/// that do not render MSC3381 polls natively.
pub fn build_poll_fallback_text(question: &str, options: &[String]) -> String {
    let mut lines = Vec::with_capacity(options.len() + 1);
    lines.push(question.to_owned());
    for (idx, option) in options.iter().enumerate() {
        lines.push(format!("{}. {}", idx + 1, option));
    }
    lines.join("\n")
}

/// Validates a [`CreatePollDraft`] and builds an MSC3381 `org.matrix.msc3381.poll.start`
/// event payload ready to pass to `room.send(...)`.
pub fn build_poll_start_event(
    draft: &CreatePollDraft,
) -> Result<UnstablePollStartEventContent, CreatePollValidationError> {
    let validated = draft.validate()?;
    let fallback = build_poll_fallback_text(&validated.question, &validated.options);
    let answers_vec: Vec<UnstablePollAnswer> = validated
        .options
        .into_iter()
        .map(|text| UnstablePollAnswer::new(uuid::Uuid::new_v4().to_string(), text))
        .collect();
    let answers: UnstablePollAnswers = answers_vec
        .try_into()
        .map_err(|_| CreatePollValidationError::TooFewOptions)?;

    let mut content_block = UnstablePollStartContentBlock::new(validated.question, answers);
    content_block.kind = validated.kind;
    content_block.max_selections = UInt::try_from(validated.max_selections).unwrap_or_else(|_| {
        UInt::try_from(1u8).expect("1 fits in UInt")
    });

    Ok(UnstablePollStartEventContent::New(
        NewUnstablePollStartEventContent::plain_text(fallback, content_block),
    ))
}

/// Sends an MSC3381 poll start event to `room`, first confirming the room's encryption state
/// via [`crate::room_encryption::confirmed_state`] to prevent accidental plaintext sends.
pub async fn send_poll_to_room(
    room: &Room,
    content: UnstablePollStartEventContent,
) -> Result<(), String> {
    crate::room_encryption::confirmed_state(room)
        .await
        .map_err(|e| format!("Could not confirm room encryption state: {e}"))?;
    room.send(content)
        .await
        .map(|_| ())
        .map_err(|e| format!("Failed to send poll: {e}"))
}

/// Looks up `room_id` via the active Matrix client and sends `content` on a background task,
/// posting a [`CreatePollResultAction`] back to the UI thread.
fn launch_send_poll(room_id: OwnedRoomId, request: u64, content: UnstablePollStartEventContent) {
    crate::account_session::spawn(async move {
        let result = match get_client().and_then(|c| c.get_room(&room_id)) {
            Some(room) => send_poll_to_room(&room, content).await,
            None => Err("Could not find the target room. Sign in and try again.".to_owned()),
        };
        Cx::post_action(CreatePollResultAction {
            request,
            room_id,
            result,
        });
    });
}

#[derive(Script, Widget)]
pub struct CreatePollModal {
    #[source]
    source: ScriptObjectRef,
    #[deref]
    view: View,
    #[rust]
    room_id: Option<OwnedRoomId>,
    #[rust]
    multi_choice: bool,
    #[rust]
    max_selections: usize,
    #[rust]
    kind: PollKind,
    #[rust]
    busy: bool,
    #[rust]
    request: u64,
    #[rust]
    error_text: String,
    #[rust]
    next_option_row_id: u64,
}

impl ScriptHook for CreatePollModal {
    fn on_after_new(&mut self, vm: &mut ScriptVm) {
        self.max_selections = 1;
        self.multi_choice = false;
        self.kind = PollKind::Disclosed;
        self.next_option_row_id = 1;
        vm.with_cx_mut(|cx| {
            self.reset_option_rows(cx, MIN_POLL_OPTIONS);
            self.sync_ui(cx);
        });
    }
}

impl Widget for CreatePollModal {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.view.handle_event(cx, event, scope);

        let Event::Actions(actions) = event else {
            return;
        };

        for action in actions {
            if let Some(result_action) = action.downcast_ref::<CreatePollResultAction>() {
                if result_action.request != self.request
                    || self.room_id.as_ref() != Some(&result_action.room_id)
                {
                    continue;
                }
                self.busy = false;
                match &result_action.result {
                    Ok(()) => {
                        self.error_text.clear();
                        enqueue_popup_notification(
                            crate::i18n::tr("Poll created."),
                            PopupKind::Info,
                            Some(3.0),
                        );
                        cx.action(CreatePollModalAction::Close);
                    }
                    Err(err) => {
                        self.error_text = err.clone();
                    }
                }
                self.sync_ui(cx);
            }
        }

        if self.busy {
            return;
        }

        if self.view.button(cx, ids!(cancel_button)).clicked(actions) {
            self.error_text.clear();
            cx.action(CreatePollModalAction::Close);
            self.sync_ui(cx);
            return;
        }

        if self.view.button(cx, ids!(add_option_button)).clicked(actions) {
            self.add_option_row(cx);
            self.error_text.clear();
            self.sync_ui(cx);
            return;
        }

        if let Some(remove_idx) = self.clicked_remove_option_index(cx, actions) {
            self.remove_option_row(cx, remove_idx);
            self.error_text.clear();
            self.sync_ui(cx);
            return;
        }

        if self
            .view
            .button(cx, ids!(single_choice_button))
            .clicked(actions)
        {
            self.multi_choice = false;
            self.max_selections = 1;
            self.error_text.clear();
            self.sync_ui(cx);
            return;
        }

        if self
            .view
            .button(cx, ids!(multi_choice_button))
            .clicked(actions)
        {
            self.multi_choice = true;
            let count = self.option_count(cx).max(MIN_POLL_OPTIONS);
            self.max_selections = self.max_selections.clamp(2, count);
            self.error_text.clear();
            self.sync_ui(cx);
            return;
        }

        if self
            .view
            .button(cx, ids!(decrease_max_button))
            .clicked(actions)
        {
            if self.multi_choice {
                let count = self.option_count(cx).max(MIN_POLL_OPTIONS);
                self.max_selections = self.max_selections.saturating_sub(1).clamp(2, count);
                self.sync_ui(cx);
            }
            return;
        }

        if self
            .view
            .button(cx, ids!(increase_max_button))
            .clicked(actions)
        {
            if self.multi_choice {
                let count = self.option_count(cx).max(MIN_POLL_OPTIONS);
                self.max_selections = (self.max_selections + 1).clamp(2, count);
                self.sync_ui(cx);
            }
            return;
        }

        if self.view.button(cx, ids!(disclosed_button)).clicked(actions) {
            self.kind = PollKind::Disclosed;
            self.sync_ui(cx);
            return;
        }

        if self
            .view
            .button(cx, ids!(undisclosed_button))
            .clicked(actions)
        {
            self.kind = PollKind::Undisclosed;
            self.sync_ui(cx);
            return;
        }

        if self.view.button(cx, ids!(submit_button)).clicked(actions) {
            self.submit(cx);
        }
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        self.view.draw_walk(cx, scope, walk)
    }
}

impl CreatePollModal {
    /// Resets the modal state and binds it to `room_id`.
    pub fn open_for_room(&mut self, cx: &mut Cx, room_id: OwnedRoomId) {
        self.room_id = Some(room_id);
        self.reset_form(cx);
        self.view
            .text_input(cx, ids!(question_input))
            .set_key_focus(cx);
    }

    /// Resets every input and option row to a clean two-option single-choice disclosed poll.
    pub fn reset_form(&mut self, cx: &mut Cx) {
        // Advance the request token so any in-flight CreatePollResultAction from a
        // previously dismissed submission cannot collide with a reopened modal for the same room.
        self.request = self.request.wrapping_add(1);
        self.multi_choice = false;
        self.max_selections = 1;
        self.kind = PollKind::Disclosed;
        self.busy = false;
        self.error_text.clear();
        self.view
            .text_input(cx, ids!(question_input))
            .set_text(cx, "");
        self.reset_option_rows(cx, MIN_POLL_OPTIONS);
        self.sync_ui(cx);
    }

    /// Collects the current UI inputs into a [`CreatePollDraft`].
    pub fn current_draft(&self, cx: &Cx) -> CreatePollDraft {
        let question = self.view.text_input(cx, ids!(question_input)).text();
        let options = self.option_texts(cx);
        let max_selections = if self.multi_choice {
            self.max_selections.clamp(2, options.len().max(2))
        } else {
            1
        };
        CreatePollDraft {
            question,
            options,
            max_selections,
            kind: self.kind.clone(),
        }
    }

    fn submit(&mut self, cx: &mut Cx) {
        let Some(room_id) = self.room_id.clone() else {
            self.error_text = "No target room selected.".to_owned();
            self.sync_ui(cx);
            return;
        };

        let draft = self.current_draft(cx);
        let content = match build_poll_start_event(&draft) {
            Ok(content) => content,
            Err(err) => {
                self.error_text = err.to_string();
                self.sync_ui(cx);
                return;
            }
        };

        self.error_text.clear();
        self.busy = true;
        self.request = self.request.wrapping_add(1);
        launch_send_poll(room_id, self.request, content);
        self.sync_ui(cx);
    }

    fn option_count(&self, cx: &Cx) -> usize {
        self.view
            .view(cx, ids!(options_container))
            .borrow()
            .map_or(0, |container| container.children.len())
    }

    fn option_texts(&self, cx: &Cx) -> Vec<String> {
        let container_ref = self.view.view(cx, ids!(options_container));
        let Some(container) = container_ref.borrow() else {
            return Vec::new();
        };
        container
            .children
            .iter()
            .map(|(_, row)| row.text_input(cx, ids!(option_input)).text())
            .collect()
    }

    fn reset_option_rows(&mut self, cx: &mut Cx, count: usize) {
        let count = count.clamp(MIN_POLL_OPTIONS, MAX_POLL_OPTIONS);
        let container = self.view.view(cx, ids!(options_container));
        if let Some(mut list) = container.borrow_mut() {
            list.children.clear();
        }
        for _ in 0..count {
            self.add_option_row(cx);
        }
    }

    fn add_option_row(&mut self, cx: &mut Cx) {
        if self.option_count(cx) >= MAX_POLL_OPTIONS {
            return;
        }
        let row_widget = cx.with_vm(|vm| {
            let value = script_eval!(vm, { mod.widgets.CreatePollOptionRow {} });
            WidgetRef::script_from_value(vm, value)
        });
        let row_id = LiveId(self.next_option_row_id);
        self.next_option_row_id = self.next_option_row_id.wrapping_add(1).max(1);
        let container = self.view.view(cx, ids!(options_container));
        if let Some(mut list) = container.borrow_mut() {
            list.children.push((row_id, row_widget));
        }
    }

    fn remove_option_row(&mut self, cx: &mut Cx, index: usize) {
        let container = self.view.view(cx, ids!(options_container));
        let Some(mut list) = container.borrow_mut() else {
            return;
        };
        if list.children.len() <= MIN_POLL_OPTIONS || index >= list.children.len() {
            return;
        }
        list.children.remove(index);
        let remaining = list.children.len();
        drop(list);
        if self.multi_choice {
            self.max_selections = self.max_selections.clamp(2, remaining.max(2));
        }
    }

    fn clicked_remove_option_index(&self, cx: &Cx, actions: &Actions) -> Option<usize> {
        let container_ref = self.view.view(cx, ids!(options_container));
        let container = container_ref.borrow()?;
        container
            .children
            .iter()
            .position(|(_, row)| row.button(cx, ids!(remove_option_button)).clicked(actions))
    }

    fn sync_ui(&mut self, cx: &mut Cx) {
        let count = self.option_count(cx);
        let can_remove = count > MIN_POLL_OPTIONS;
        if self.multi_choice {
            self.max_selections = self.max_selections.clamp(2, count.max(2));
        } else {
            self.max_selections = 1;
        }

        self.view
            .label(cx, ids!(options_count_label))
            .set_text(cx, &format!("{count} / {MAX_POLL_OPTIONS}"));

        if let Some(container) = self.view.view(cx, ids!(options_container)).borrow() {
            for (idx, (_, row)) in container.children.iter().enumerate() {
                let input = row.text_input(cx, ids!(option_input));
                let option_placeholder = if crate::i18n::language() == crate::i18n::Language::Chinese {
                    format!("选项 {}", idx + 1)
                } else {
                    format!("Option {}", idx + 1)
                };
                input.set_empty_text(cx, option_placeholder);
                input.set_disabled(cx, self.busy);
                let remove = row.button(cx, ids!(remove_option_button));
                remove.set_visible(cx, can_remove);
                remove.set_enabled(cx, !self.busy && can_remove);
            }
        }

        let zh = crate::i18n::language() == crate::i18n::Language::Chinese;
        let bi = |en: &'static str, cn: &'static str| if zh { cn } else { en };

        self.view
            .text_input(cx, ids!(question_input))
            .set_disabled(cx, self.busy);

        let add_btn = self.view.button(cx, ids!(add_option_button));
        add_btn.set_visible(cx, count < MAX_POLL_OPTIONS);
        add_btn.set_enabled(cx, !self.busy && count < MAX_POLL_OPTIONS);

        let single_btn = self.view.button(cx, ids!(single_choice_button));
        let multi_btn = self.view.button(cx, ids!(multi_choice_button));
        single_btn.set_text(
            cx,
            if !self.multi_choice {
                bi("● Single choice", "● 单选")
            } else {
                bi("○ Single choice", "○ 单选")
            },
        );
        multi_btn.set_text(
            cx,
            if self.multi_choice {
                bi("● Multiple choice", "● 多选")
            } else {
                bi("○ Multiple choice", "○ 多选")
            },
        );
        single_btn.set_enabled(cx, !self.busy);
        multi_btn.set_enabled(cx, !self.busy);

        self.view
            .widget(cx, ids!(max_selections_row))
            .set_visible(cx, self.multi_choice);
        let max_sel_text = if zh {
            format!("最多可选：{} 项（共 {} 项）", self.max_selections, count)
        } else {
            format!("Max selections: {} (of {})", self.max_selections, count)
        };
        self.view
            .label(cx, ids!(max_selections_label))
            .set_text(cx, &max_sel_text);
        self.view
            .button(cx, ids!(decrease_max_button))
            .set_enabled(cx, !self.busy && self.multi_choice && self.max_selections > 2);
        self.view
            .button(cx, ids!(increase_max_button))
            .set_enabled(cx, !self.busy && self.multi_choice && self.max_selections < count);

        let is_disclosed = matches!(self.kind, PollKind::Disclosed);
        let disclosed_btn = self.view.button(cx, ids!(disclosed_button));
        let undisclosed_btn = self.view.button(cx, ids!(undisclosed_button));
        disclosed_btn.set_text(
            cx,
            if is_disclosed {
                bi("● Show results immediately", "● 投票后立即公开结果")
            } else {
                bi("○ Show results immediately", "○ 投票后立即公开结果")
            },
        );
        undisclosed_btn.set_text(
            cx,
            if !is_disclosed {
                bi("● Hide results until poll ends", "● 投票结束前隐藏结果")
            } else {
                bi("○ Hide results until poll ends", "○ 投票结束前隐藏结果")
            },
        );
        disclosed_btn.set_enabled(cx, !self.busy);
        undisclosed_btn.set_enabled(cx, !self.busy);

        self.view.label(cx, ids!(visibility_hint)).set_text(
            cx,
            if is_disclosed {
                bi(
                    "Voters see live results as soon as votes are cast.",
                    "成员投票后可实时查看当前票数统计。",
                )
            } else {
                bi(
                    "Results remain hidden until the poll creator or a moderator ends the poll.",
                    "结果将在发起人或管理员结束投票后公开。",
                )
            },
        );

        let err_label = self.view.label(cx, ids!(error_label));
        err_label.set_text(cx, &self.error_text);
        self.view
            .widget(cx, ids!(error_label))
            .set_visible(cx, !self.error_text.is_empty());

        let submit_btn = self.view.button(cx, ids!(submit_button));
        submit_btn.set_text(
            cx,
            if self.busy {
                bi("Creating poll…", "正在创建投票…")
            } else {
                crate::i18n::tr("Create poll")
            },
        );
        submit_btn.set_enabled(cx, !self.busy);
        self.view
            .button(cx, ids!(cancel_button))
            .set_enabled(cx, !self.busy);

        self.view.redraw(cx);
    }
}

impl CreatePollModalRef {
    /// Opens and resets the poll creation modal for `room_id`.
    pub fn open_for_room(&self, cx: &mut Cx, room_id: OwnedRoomId) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.open_for_room(cx, room_id);
        }
    }

    /// Resets the form back to its initial empty state.
    pub fn reset_form(&self, cx: &mut Cx) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.reset_form(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_sdk::ruma::room_id;

    fn sample_draft() -> CreatePollDraft {
        CreatePollDraft {
            question: "Where should we eat lunch?".to_owned(),
            options: vec!["Ramen".to_owned(), "Tacos".to_owned(), "Sushi".to_owned()],
            max_selections: 1,
            kind: PollKind::Disclosed,
        }
    }

    #[test]
    fn validates_question_options_duplicates_and_selection_limits() {
        let mut draft = sample_draft();
        draft.question = "   ".to_owned();
        assert_eq!(
            draft.validate(),
            Err(CreatePollValidationError::EmptyQuestion)
        );

        let mut draft = sample_draft();
        draft.question = "q".repeat(MAX_QUESTION_CHARS + 1);
        assert_eq!(
            draft.validate(),
            Err(CreatePollValidationError::QuestionTooLong(
                MAX_QUESTION_CHARS
            ))
        );

        let mut draft = sample_draft();
        draft.options = vec!["Only one".to_owned()];
        assert_eq!(
            draft.validate(),
            Err(CreatePollValidationError::TooFewOptions)
        );

        let mut draft = sample_draft();
        draft.options = (0..=MAX_POLL_OPTIONS)
            .map(|i| format!("Choice {i}"))
            .collect();
        assert_eq!(
            draft.validate(),
            Err(CreatePollValidationError::TooManyOptions)
        );

        let mut draft = sample_draft();
        draft.options[1] = "   ".to_owned();
        assert_eq!(
            draft.validate(),
            Err(CreatePollValidationError::EmptyOption(1))
        );

        let mut draft = sample_draft();
        draft.options[2] = "x".repeat(MAX_OPTION_CHARS + 1);
        assert_eq!(
            draft.validate(),
            Err(CreatePollValidationError::OptionTooLong(
                2,
                MAX_OPTION_CHARS
            ))
        );

        let mut draft = sample_draft();
        draft.options = vec!["Ramen".to_owned(), "  ramen ".to_owned()];
        assert_eq!(
            draft.validate(),
            Err(CreatePollValidationError::DuplicateOption(
                "ramen".to_owned()
            ))
        );

        let mut draft = sample_draft();
        draft.max_selections = 0;
        assert_eq!(
            draft.validate(),
            Err(CreatePollValidationError::InvalidMaxSelections {
                requested: 0,
                max_allowed: 3,
            })
        );

        let mut draft = sample_draft();
        draft.max_selections = 4;
        assert_eq!(
            draft.validate(),
            Err(CreatePollValidationError::InvalidMaxSelections {
                requested: 4,
                max_allowed: 3,
            })
        );
    }

    #[test]
    fn builds_msc3381_poll_start_event_with_fallback_kind_and_unique_ids() {
        let draft = CreatePollDraft {
            question: "  Pick two topics  ".to_owned(),
            options: vec![
                "  Rust  ".to_owned(),
                "Matrix".to_owned(),
                "Makepad".to_owned(),
            ],
            max_selections: 2,
            kind: PollKind::Undisclosed,
        };

        let event = build_poll_start_event(&draft).expect("valid poll draft");
        let UnstablePollStartEventContent::New(new_content) = &event else {
            panic!("expected New poll start event");
        };

        assert_eq!(new_content.poll_start.question.text, "Pick two topics");
        assert_eq!(new_content.poll_start.kind, PollKind::Undisclosed);
        assert_eq!(u64::from(new_content.poll_start.max_selections), 2);
        assert_eq!(new_content.poll_start.answers.len(), 3);
        assert_eq!(
            new_content.text.as_deref(),
            Some("Pick two topics\n1. Rust\n2. Matrix\n3. Makepad")
        );

        let ids: HashSet<&str> = new_content
            .poll_start
            .answers
            .iter()
            .map(|a| a.id.as_str())
            .collect();
        assert_eq!(ids.len(), 3, "each poll answer must have a unique ID");

        let serialized = serde_json::to_value(&event).expect("event serializes to JSON");
        assert_eq!(
            serialized["org.matrix.msc3381.poll.start"]["kind"],
            "org.matrix.msc3381.poll.undisclosed"
        );
        assert_eq!(
            serialized["org.matrix.msc3381.poll.start"]["max_selections"],
            2
        );
        assert_eq!(
            serialized["org.matrix.msc1767.text"],
            "Pick two topics\n1. Rust\n2. Matrix\n3. Makepad"
        );
    }

    #[test]
    fn create_poll_modal_instantiates_and_manages_dynamic_options_and_modes() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut modal = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            vm.bx.captured_errors = Some(Vec::new());
            let value = script_eval!(vm, { mod.widgets.CreatePollModal {} });
            let modal = CreatePollModal::script_from_value(vm, value);
            let errors = vm.take_errors();
            assert!(errors.is_empty(), "CreatePollModal script errors: {errors:?}");
            modal
        });

        let click = |modal: &mut CreatePollModal, cx: &mut Cx, btn: &[LiveId; 1]| {
            let uid = modal.view.button(cx, btn).widget_uid();
            let actions = cx.capture_actions(|cx| {
                cx.widget_action(uid, ButtonAction::Clicked(KeyModifiers::default()))
            });
            modal.handle_event(cx, &Event::Actions(actions), &mut Scope::empty());
        };

        modal.open_for_room(&mut cx, room_id!("!poll:example.org").to_owned());
        assert_eq!(modal.option_count(&cx), MIN_POLL_OPTIONS);
        assert!(!modal.multi_choice);
        assert_eq!(modal.max_selections, 1);
        assert_eq!(modal.kind, PollKind::Disclosed);
        assert!(!modal.view.widget(&cx, ids!(max_selections_row)).visible());

        // Add options up to MAX_POLL_OPTIONS, then verify clicking add does not exceed it.
        for _ in 0..12 {
            click(&mut modal, &mut cx, ids!(add_option_button));
        }
        assert_eq!(modal.option_count(&cx), MAX_POLL_OPTIONS);
        assert!(!modal.view.button(&cx, ids!(add_option_button)).visible());

        // Switch to multi-choice and bump max selections.
        click(&mut modal, &mut cx, ids!(multi_choice_button));
        assert!(modal.multi_choice);
        assert_eq!(modal.max_selections, 2);
        assert!(modal.view.widget(&cx, ids!(max_selections_row)).visible());
        click(&mut modal, &mut cx, ids!(increase_max_button));
        assert_eq!(modal.max_selections, 3);

        // Switch to undisclosed results.
        click(&mut modal, &mut cx, ids!(undisclosed_button));
        assert_eq!(modal.kind, PollKind::Undisclosed);

        // Removing options down to 2 clamps max_selections down to 2 and keeps the remaining text intact.
        {
            let container_ref = modal.view.view(&cx, ids!(options_container));
            let container = container_ref.borrow().unwrap();
            container.children[0]
                .1
                .text_input(&cx, ids!(option_input))
                .set_text(&mut cx, "First");
            container.children[2]
                .1
                .text_input(&cx, ids!(option_input))
                .set_text(&mut cx, "Third");
        }
        modal.remove_option_row(&mut cx, 1);
        modal.sync_ui(&mut cx);
        let texts = modal.option_texts(&cx);
        assert_eq!(texts[0], "First");
        assert_eq!(texts[1], "Third");

        while modal.option_count(&cx) > MIN_POLL_OPTIONS {
            let last = modal.option_count(&cx) - 1;
            modal.remove_option_row(&mut cx, last);
        }
        modal.sync_ui(&mut cx);
        assert_eq!(modal.option_count(&cx), MIN_POLL_OPTIONS);
        assert_eq!(modal.max_selections, 2);

        // Submitting without a question shows a validation error inline instead of becoming busy.
        click(&mut modal, &mut cx, ids!(submit_button));
        assert!(!modal.busy);
        assert_eq!(modal.error_text, "Enter a poll question.");
        assert!(modal.view.widget(&cx, ids!(error_label)).visible());

        // Reopening the modal for the same room while a previous request is in flight
        // advances `request` so the stale result is ignored and does not close or inject errors.
        let room_id = room_id!("!poll:example.org").to_owned();
        modal.busy = true;
        let stale_request = modal.request;
        modal.open_for_room(&mut cx, room_id.clone());
        assert!(!modal.busy);
        assert_ne!(modal.request, stale_request);
        let stale_actions = cx.capture_actions(|cx| {
            cx.action(CreatePollResultAction {
                request: stale_request,
                room_id,
                result: Err("stale network failure".to_owned()),
            });
        });
        let emitted = cx.capture_actions(|cx| {
            modal.handle_event(cx, &Event::Actions(stale_actions), &mut Scope::empty());
        });
        assert!(modal.error_text.is_empty());
        assert!(
            !emitted
                .iter()
                .any(|a| matches!(a.downcast_ref::<CreatePollModalAction>(), Some(CreatePollModalAction::Close)))
        );
    }

    #[test]
    fn send_poll_to_room_checks_encryption_and_sends_msc3381_event() {
        use serde_json::{Value, json};
        use std::sync::{Arc, Mutex};
        use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate, matchers::any};

        #[derive(Clone, Default)]
        struct PollServer {
            sent: Arc<Mutex<Vec<(String, Value)>>>,
        }

        impl Respond for PollServer {
            fn respond(&self, request: &Request) -> ResponseTemplate {
                let path = request.url.path().to_owned();
                let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
                if path.ends_with("/sync") {
                    return ResponseTemplate::new(200).set_body_json(json!({
                        "next_batch": "s1",
                        "rooms": {
                            "join": {
                                "!poll:example.org": {
                                    "state": {
                                        "events": [
                                            {
                                                "type": "m.room.create",
                                                "state_key": "",
                                                "event_id": "$create",
                                                "sender": "@alice:example.org",
                                                "origin_server_ts": 1,
                                                "content": { "creator": "@alice:example.org", "room_version": "10" }
                                            },
                                            {
                                                "type": "m.room.member",
                                                "state_key": "@alice:example.org",
                                                "event_id": "$member",
                                                "sender": "@alice:example.org",
                                                "origin_server_ts": 2,
                                                "content": { "membership": "join" }
                                            }
                                        ]
                                    },
                                    "timeline": { "events": [], "limited": false }
                                }
                            }
                        }
                    }));
                }
                if path.contains("/state/m.room.encryption") {
                    return ResponseTemplate::new(404).set_body_json(json!({
                        "errcode": "M_NOT_FOUND",
                        "error": "No encryption state"
                    }));
                }
                if path.contains("/send/org.matrix.msc3381.poll.start/") {
                    self.sent.lock().unwrap().push((path, body));
                    return ResponseTemplate::new(200).set_body_json(json!({
                        "event_id": "$poll_event_1"
                    }));
                }
                ResponseTemplate::new(404).set_body_json(json!({
                    "errcode": "M_NOT_FOUND",
                    "error": "Not found"
                }))
            }
        }

        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let server = MockServer::start().await;
            let responder = PollServer::default();
            Mock::given(any())
                .respond_with(responder.clone())
                .mount(&server)
                .await;

            let client = matrix_sdk::Client::builder()
                .http_client(
                    matrix_sdk::reqwest::Client::builder()
                        .no_proxy()
                        .build()
                        .unwrap(),
                )
                .homeserver_url(server.uri())
                .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11])
                .build()
                .await
                .unwrap();
            client
                .matrix_auth()
                .restore_session(
                    serde_json::from_value(json!({
                        "access_token": "fixture",
                        "user_id": "@alice:example.org",
                        "device_id": "POLLTEST"
                    }))
                    .unwrap(),
                    Default::default(),
                )
                .await
                .unwrap();
            client
                .sync_once(
                    matrix_sdk::config::SyncSettings::default()
                        .timeout(std::time::Duration::ZERO),
                )
                .await
                .unwrap();

            let room = client
                .get_room(room_id!("!poll:example.org"))
                .expect("joined room");
            let content = build_poll_start_event(&sample_draft()).unwrap();
            send_poll_to_room(&room, content)
                .await
                .expect("poll send should succeed");

            let sent = responder.sent.lock().unwrap();
            assert_eq!(sent.len(), 1);
            assert_eq!(
                sent[0].1["org.matrix.msc3381.poll.start"]["question"]["org.matrix.msc1767.text"],
                "Where should we eat lunch?"
            );
        });
    }
}
