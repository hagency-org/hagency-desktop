//! An indicator that is shown nearby a message that has been edited.
//!
//! The muted metadata label shows an edit timestamp tooltip on hover.
//! Clicking opens the latest edit in the event source modal.

use super::event_source_modal::EventSourceModalAction;
use matrix_sdk::ruma::OwnedRoomId;
use chrono::{DateTime, Local};
use makepad_widgets::*;
use matrix_sdk_ui::timeline::EventTimelineItem;

use crate::utils::unix_time_millis_to_datetime;

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*


    mod.widgets.EDITED_INDICATOR_FONT_SIZE = (9.5 * mod.widgets.RINX_TEXT_SCALE)
    mod.widgets.EDITED_INDICATOR_FONT_COLOR = mod.widgets.RINX_MUTED

    mod.widgets.EditedIndicator = #(EditedIndicator::register_widget(vm)) {
        visible: false, // default to hidden
        width: Fit, height: Fit
        flow: Right,
        padding: 0,
        margin: Inset{ top: 5 }

        edit_label := Label {
            width: Fit, height: Fit
            padding: 0, margin: 0,
            draw_text +: {
                color: mod.widgets.EDITED_INDICATOR_FONT_COLOR
                text_style: theme.font_regular {font_size: mod.widgets.EDITED_INDICATOR_FONT_SIZE}
            }
            text: #(crate::i18n::tr("edited")) i18n_text: "edited"
        }
    }
}

/// A metadata label indicating a message has been edited.
#[derive(Script, ScriptHook, Widget)]
pub struct EditedIndicator {
    #[deref] view: View,
    #[rust] source_action: Option<EventSourceModalAction>,
    #[rust] latest_edit_ts: Option<DateTime<Local>>,
}

impl Widget for EditedIndicator {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        if !self.visible { return; }
        self.view.handle_event(cx, event, scope);

        let area = self.view.area();
        let should_hover_in = match event.hits(cx, area) {
            Hit::FingerLongPress(_)
            | Hit::FingerHoverIn(..) => true,
            Hit::FingerUp(up) if up.is_over && up.is_primary_hit() && up.was_tap() => {
                self.open_source(cx);
                false
            }
            Hit::FingerHoverOut(_) => {
                cx.widget_action(self.widget_uid(),  TooltipAction::HoverOut);
                false
            }
            _ => false,
        };
        if should_hover_in {
            cx.set_cursor(MouseCursor::Hand);
            let locale_extended_fmt_en_us = crate::i18n::full_date_format();
            let text = if let Some(ts) = self.latest_edit_ts {
                crate::i18n::format("Last edited {0}", &[("0", (ts.format(locale_extended_fmt_en_us)).to_string())])
            } else {
                crate::i18n::tr("Last edit time unknown").to_string()
            };
            cx.widget_action(
                self.widget_uid(), 
                TooltipAction::HoverIn {
                    text,
                    widget_rect: area.rect(cx),
                    options: CalloutTooltipOptions {
                        position: TooltipPosition::Right,
                        ..Default::default()
                    }
                },
            );
        }
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        self.view.draw_walk(cx, scope, walk)
    }
}

impl EditedIndicator {
    fn open_source(&self, cx: &mut Cx) {
        if let Some(action) = self.source_action.clone() {
            cx.widget_action(self.widget_uid(), TooltipAction::HoverOut);
            cx.action(action);
        }
    }

    /// Sets this indicator to show the timestamp of the latest edit of the given `EventTimelineItem`.
    pub fn set_latest_edit(&mut self, cx: &mut Cx, room_id: &OwnedRoomId, event_tl_item: &EventTimelineItem) {
        let latest_json = event_tl_item.latest_edit_json().or_else(|| event_tl_item.latest_json())
            .and_then(|raw| serde_json::to_value(raw).ok())
            .and_then(|json| serde_json::to_string_pretty(&json).ok());
        self.source_action = Some(EventSourceModalAction::Open {
            room_id: room_id.clone(), event_id: event_tl_item.event_id().map(ToOwned::to_owned), latest_json,
        });
        let new_ts = event_tl_item
            .latest_edit_json()
            .and_then(|json| json.deserialize().ok())
            .and_then(|aste: matrix_sdk::ruma::events::AnySyncTimelineEvent| {
                unix_time_millis_to_datetime(aste.origin_server_ts())
            });
        if self.visible && self.latest_edit_ts == new_ts {
            return;
        }
        self.latest_edit_ts = new_ts;
        self.visible = true;
        self.redraw(cx);
    }

    /// Hides this indicator, e.g., for a message that has not been edited.
    pub fn hide(&mut self, cx: &mut Cx) {
        self.source_action = None;
        self.latest_edit_ts = None;
        if !self.visible {
            return;
        }
        self.visible = false;
        self.redraw(cx);
    }
}

impl EditedIndicatorRef {
    /// See [`EditedIndicator::set_latest_edit()`].
    pub fn set_latest_edit(&self, cx: &mut Cx, room_id: &OwnedRoomId, event_tl_item: &EventTimelineItem) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.set_latest_edit(cx, room_id, event_tl_item);
        }
    }

    /// See [`EditedIndicator::hide()`].
    pub fn hide(&self, cx: &mut Cx) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.hide(cx);
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_hide_does_not_schedule_redraw_when_already_hidden() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value = script_eval!(vm, { mod.widgets.EditedIndicator {} });
            let mut widget = EditedIndicator::script_from_value(vm, value);
            let cx = vm.cx_mut();
            cx.new_draw_event.redraw_all = false;
            cx.new_draw_event.draw_lists.clear();
            assert!(!widget.visible);
            widget.hide(cx);
            assert!(
                !cx.new_draw_event.redraw_all && cx.new_draw_event.draw_lists.is_empty(),
                "hiding an already-hidden EditedIndicator must not request a redraw"
            );
            widget.visible = true;
            widget.source_action = Some(EventSourceModalAction::Open {
                room_id: matrix_sdk::ruma::owned_room_id!("!a:example.org"),
                event_id: None, latest_json: Some("{}".into()),
            });
            let actions = cx.capture_actions(|cx| widget.open_source(cx));
            assert!(actions.iter().any(|a| matches!(a.downcast_ref(), Some(EventSourceModalAction::Open {latest_json: Some(json), ..}) if json == "{}")));
            widget.hide(cx);
            assert!(widget.source_action.is_none());
            assert!(!widget.visible);
        });
    }
}
