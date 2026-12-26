//! A text input used to filter a list of rooms/spaces
//! with a search icon and a button to clear the input.

use makepad_widgets::*;

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    // The field's height: 35 points, taller with large text so the typed text
    // always fits inside it (one line is up to about 1.9 times the font size
    // with the system fonts, plus the input's and the field's padding). Whole
    // points at the offered text sizes (35, 45, 55), so nothing lands between
    // pixels. Buttons that sit beside it in one row (the desktop chat list's
    // "New or Join") use it too, so the row reads as one unit.
    mod.widgets.ROOM_FILTER_HEIGHT = max(35.0, 20.0 * mod.widgets.RINX_TEXT_SCALE + 15.0)

    mod.widgets.RoomFilterInputBar = set_type_default() do #(RoomFilterInputBar::register_widget(vm)) {
        ..mod.widgets.RoundedView

        width: Fill,
        height: (mod.widgets.ROOM_FILTER_HEIGHT),
        flow: Flow.Right{wrap: false, row_align: RowAlign.Top},

        show_bg: true,
        draw_bg +: {
            // Subtle inset surface so the field reads clearly on white headers /
            // near-white modals as well as on the canvas.
            color: mod.widgets.RINX_FIELD
            border_radius: mod.widgets.RINX_RADIUS_XS
            border_color: mod.widgets.RINX_BORDER
            border_size: 1.0
        }

        padding: Inset{top: 3, bottom: 3, left: 10, right: 4.5}
        margin: 0
        spacing: 6,
        align: Align{x: 0.0, y: 0.5},

        Icon {
            draw_icon +: {
                svg: (ICON_SEARCH),
                color: mod.widgets.RINX_INK_TERTIARY,
            }
            icon_walk: Walk{width: 14, height: 14}
        }

        input := RobrixTextInput {
            width: Fill,
            height: Fit,
            min_height: 0,
            flow: Flow.Right { wrap: false },
            padding: Inset{top: 4, bottom: 4, left: 4, right: 4}
            
            empty_text: #(crate::i18n::tr("Filter rooms & spaces...")) i18n_empty_text: "Filter rooms & spaces..."
            autocapitalize: None,
            
            // Make the input fill match the container so the whole field reads as
            // one inset surface (no white patch over the subtle ring).
            draw_bg +: {
                border_size: 0.0
                color: mod.widgets.RINX_FIELD
                color_hover: mod.widgets.RINX_FIELD
                color_focus: mod.widgets.RINX_FIELD
                color_down: mod.widgets.RINX_FIELD
                color_empty: mod.widgets.RINX_FIELD
            }
            draw_text +: {
                text_style: REGULAR_TEXT { font_size: mod.widgets.RINX_FONT_SM },
            }
        }

        clear_button := RobrixNeutralIconButton {
            visible: false,
            margin: 0
            padding: Inset{top: 5, bottom: 5, left: 9, right: 9},
            spacing: 0,
            align: Align{x: 0.5, y: 0.5}
            draw_icon.svg: (ICON_CLOSE)
            icon_walk: Walk{width: Fit, height: 10, margin: 0}
        }
    }
}

/// A text input (with a search icon and cancel button) used to filter a list of rooms/spaces.
///
/// See the module-level docs for more detail.
#[derive(Script, Widget)]
pub struct RoomFilterInputBar {
    #[deref] view: View,
}

impl ScriptHook for RoomFilterInputBar {
    fn on_after_apply(
        &mut self,
        _vm: &mut ScriptVm,
        apply: &Apply,
        _scope: &mut Scope,
        _value: ScriptValue,
    ) {
        // The clear button mirrors "input has text", which is runtime state, not DSL.
        // Re-derive it after every apply walk so the DSL's `visible: false`
        // doesn't reset it.
        if !apply.is_script_reapply() {
            return;
        }
        let cx = _vm.cx_mut();
        let has_text = !self.text_input(cx, ids!(input)).text().is_empty();
        self.button(cx, ids!(clear_button)).set_visible(cx, has_text);
    }
}

/// Actions emitted by the `RoomFilterInputBar` based on user interaction with it.
#[derive(Clone, Debug, Default)]
pub enum FilterAction {
    /// The user has changed the text entered into the filter bar.
    Changed(String),
    #[default]
    None,
}

impl ActionDefaultRef for FilterAction {
    fn default_ref() -> &'static Self {
        static DEFAULT: FilterAction = FilterAction::None;
        &DEFAULT
    }
}

/// An action emitted by the HomeScreen or RoomsSideBar when the keywords in the
/// main filter input bar (for rooms and spaces) changes.
///
/// This is a separate action type from [`FilterAction`] so that consumers
/// like `RoomsList` and `SpacesBar` only react to filter changes from
/// the home screen's filter bar, ignoring other filter bar instances.
#[derive(Debug)]
pub enum MainFilterAction {
    /// The user changed the home screen's filter text to the given keywords.
    Changed(String),
}

impl Widget for RoomFilterInputBar {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.view.handle_event(cx, event, scope);
        self.widget_match_event(cx, event, scope);
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        self.view.draw_walk(cx, scope, walk)
    }
}

impl RoomFilterInputBar {
    /// Returns `Some(keywords)` if the filter text in this filter input bar
    /// was changed in the given `actions`.
    /// The returned keywords are already trimmed of whitespace.
    pub fn changed(&self, actions: &Actions) -> Option<String> {
        if let Some(item) = actions.find_widget_action(self.widget_uid()) {
            if let FilterAction::Changed(keywords) = item.cast() {
                return Some(keywords);
            }
        }
        None
    }
}

impl RoomFilterInputBarRef {
    /// See [`RoomFilterInputBar::changed()`].
    pub fn changed(&self, actions: &Actions) -> Option<String> {
        self.borrow().and_then(|inner| inner.changed(actions))
    }
}

impl WidgetMatchEvent for RoomFilterInputBar {
    fn handle_actions(&mut self, cx: &mut Cx, actions: &Actions, _scope: &mut Scope) {
        let input = self.text_input(cx, ids!(input));
        let clear_button = self.button(cx, ids!(clear_button));

        // Handle user changing the input text
        if let Some(keywords) = input.changed(actions) {
            // Trim whitespace, and only alloc a new string if it was trimmed.
            let keywords_trimmed = keywords.trim();
            let keywords = if keywords_trimmed.len() < keywords.len() {
                keywords_trimmed.to_string()
            } else {
                keywords
            };
            clear_button.set_visible(cx, !keywords.is_empty());
            clear_button.reset_hover(cx);
            cx.widget_action(
                self.widget_uid(), 
                FilterAction::Changed(keywords)
            );
        }

        if clear_button.clicked(actions) {
            input.set_text(cx, "");
            clear_button.set_visible(cx, false);
            input.set_key_focus(cx);
            cx.widget_action(
                self.widget_uid(), 
                FilterAction::Changed(String::new())
            );
        }
    }
}
