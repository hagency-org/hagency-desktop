//! An indicator that is shown nearby a message that has been edited.
//!
//! The muted metadata label shows an edit timestamp tooltip on hover.
//! Clicking opens an edit comparison and raw event source in the event source modal.

use super::event_source_modal::EventSourceModalAction;
use chrono::{DateTime, Local};
use makepad_widgets::*;
use matrix_sdk::ruma::{MilliSecondsSinceUnixEpoch, OwnedEventId, OwnedRoomId};
use matrix_sdk_ui::timeline::{EventTimelineItem, MsgLikeKind, TimelineItemContent};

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

#[derive(Clone, Debug, PartialEq, Eq)]
struct EditDetails {
    room_id: OwnedRoomId,
    event_id: Option<OwnedEventId>,
    sender: String,
    original_ts: Option<DateTime<Local>>,
    latest_edit_ts: Option<DateTime<Local>>,
    original_raw: Option<String>,
    latest_edit_raw: Option<String>,
    current_body: Option<String>,
}

fn extract_body_from_event_json(value: &serde_json::Value, prefer_new_content: bool) -> Option<String> {
    let content = value.get("content")?;
    if prefer_new_content
        && let Some(body) = content
            .get("m.new_content")
            .and_then(|nc| nc.get("body"))
            .and_then(|b| b.as_str())
    {
        return Some(body.to_owned());
    }
    content
        .get("body")
        .and_then(|b| b.as_str())
        .map(ToOwned::to_owned)
}

fn format_edit_history_summary(details: &EditDetails) -> String {
    let fmt = crate::i18n::full_date_format();
    let orig_val = details
        .original_raw
        .as_deref()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok());
    let edit_val = details
        .latest_edit_raw
        .as_deref()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok());

    let orig_body = orig_val
        .as_ref()
        .and_then(|v| extract_body_from_event_json(v, false));
    let latest_body = edit_val
        .as_ref()
        .and_then(|v| extract_body_from_event_json(v, true))
        .or_else(|| details.current_body.clone());
    let edit_event_id = edit_val
        .as_ref()
        .and_then(|v| v.get("event_id"))
        .and_then(|v| v.as_str());

    let mut out = String::new();
    out.push_str("=== Edit History ===\n");
    if !details.sender.is_empty() {
        out.push_str(&format!("Sender: {}\n", details.sender));
    }
    if let Some(ts) = details.original_ts {
        out.push_str(&format!("Original time: {}\n", ts.format(fmt)));
    }
    if let Some(ts) = details.latest_edit_ts {
        out.push_str(&format!("Last edited:   {}\n", ts.format(fmt)));
    }
    if let Some(edit_id) = edit_event_id {
        out.push_str(&format!("Edit Event ID: {edit_id}\n"));
    }

    if let Some(orig) = orig_body.as_deref() {
        out.push_str("\n--- Original Message ---\n");
        out.push_str(orig);
        out.push('\n');
    }
    if let Some(curr) = latest_body.as_deref() {
        out.push_str("\n--- Current Message ---\n");
        out.push_str(curr);
        out.push('\n');
    }

    if let Some(pretty) = edit_val
        .as_ref()
        .and_then(|v| serde_json::to_string_pretty(v).ok())
    {
        out.push_str("\n--- Latest Edit Event JSON ---\n");
        out.push_str(&pretty);
        out.push('\n');
    }
    if let Some(pretty) = orig_val
        .as_ref()
        .and_then(|v| serde_json::to_string_pretty(v).ok())
    {
        out.push_str("\n--- Original Event JSON ---\n");
        out.push_str(&pretty);
        out.push('\n');
    }
    out
}

/// A metadata label indicating a message has been edited.
#[derive(Script, ScriptHook, Widget)]
pub struct EditedIndicator {
    #[deref] view: View,
    #[rust] source_action: Option<EventSourceModalAction>,
    #[rust] edit_details: Option<EditDetails>,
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
            let mut text = if let Some(ts) = self.latest_edit_ts {
                crate::i18n::format("Last edited {0}", &[("0", (ts.format(locale_extended_fmt_en_us)).to_string())])
            } else {
                crate::i18n::tr("Last edit time unknown").to_string()
            };
            if let Some(orig_ts) = self.edit_details.as_ref().and_then(|d| d.original_ts) {
                text.push('\n');
                text.push_str(&crate::i18n::format(
                    "Original: {0}",
                    &[("0", orig_ts.format(locale_extended_fmt_en_us).to_string())],
                ));
            }
            if self.edit_details.is_some() || self.source_action.is_some() {
                text.push('\n');
                text.push_str(crate::i18n::tr("Click to view edit details"));
            }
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
            return;
        }
        if let Some(details) = &self.edit_details {
            let formatted = format_edit_history_summary(details);
            cx.widget_action(self.widget_uid(), TooltipAction::HoverOut);
            cx.action(EventSourceModalAction::Open {
                room_id: details.room_id.clone(),
                event_id: details.event_id.clone(),
                latest_json: Some(formatted),
            });
        }
    }

    /// Sets this indicator to show the timestamp of the latest edit of the given `EventTimelineItem`.
    pub fn set_latest_edit(&mut self, cx: &mut Cx, room_id: &OwnedRoomId, event_tl_item: &EventTimelineItem) {
        let latest_edit_raw = event_tl_item
            .latest_edit_json()
            .or_else(|| event_tl_item.latest_json())
            .map(|raw| raw.json().get().to_owned());
        let original_raw = event_tl_item
            .original_json()
            .map(|raw| raw.json().get().to_owned());
        let new_ts = event_tl_item
            .latest_edit_json()
            .and_then(|json| json.get_field::<MilliSecondsSinceUnixEpoch>("origin_server_ts").ok().flatten())
            .and_then(unix_time_millis_to_datetime);
        let original_ts = unix_time_millis_to_datetime(event_tl_item.timestamp());
        let current_body = match event_tl_item.content() {
            TimelineItemContent::MsgLike(msg_like) => match &msg_like.kind {
                MsgLikeKind::Message(msg) => Some(msg.body().to_owned()),
                _ => None,
            },
            _ => None,
        };
        let new_details = EditDetails {
            room_id: room_id.clone(),
            event_id: event_tl_item.event_id().map(ToOwned::to_owned),
            sender: event_tl_item.sender().to_string(),
            original_ts,
            latest_edit_ts: new_ts,
            original_raw,
            latest_edit_raw,
            current_body,
        };
        self.source_action = None;
        if self.visible && self.latest_edit_ts == new_ts && self.edit_details.as_ref() == Some(&new_details) {
            return;
        }
        self.edit_details = Some(new_details);
        self.latest_edit_ts = new_ts;
        self.visible = true;
        self.redraw(cx);
    }

    /// Hides this indicator, e.g., for a message that has not been edited.
    pub fn hide(&mut self, cx: &mut Cx) {
        self.source_action = None;
        self.edit_details = None;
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

    #[test]
    fn clicking_edited_indicator_formats_before_and_after_edit_comparison() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            let value = script_eval!(vm, { mod.widgets.EditedIndicator {} });
            let mut widget = EditedIndicator::script_from_value(vm, value);
            let cx = vm.cx_mut();
            let room_id = matrix_sdk::ruma::owned_room_id!("!edit:example.org");
            let event_id = matrix_sdk::ruma::owned_event_id!("$orig_evt");
            widget.visible = true;
            widget.edit_details = Some(EditDetails {
                room_id: room_id.clone(),
                event_id: Some(event_id.clone()),
                sender: "@alice:example.org".into(),
                original_ts: unix_time_millis_to_datetime(MilliSecondsSinceUnixEpoch(1_700_000_000_000u64.try_into().unwrap())),
                latest_edit_ts: unix_time_millis_to_datetime(MilliSecondsSinceUnixEpoch(1_700_000_060_000u64.try_into().unwrap())),
                original_raw: Some(r#"{"event_id":"$orig_evt","content":{"body":"Hello wrld","msgtype":"m.text"}}"#.into()),
                latest_edit_raw: Some(r#"{"event_id":"$edit_evt","content":{"body":"* Hello world","m.new_content":{"body":"Hello world","msgtype":"m.text"}}}"#.into()),
                current_body: Some("Hello world".into()),
            });
            let actions = cx.capture_actions(|cx| widget.open_source(cx));
            let opened = actions.iter().find_map(|a| match a.downcast_ref() {
                Some(EventSourceModalAction::Open { latest_json: Some(text), room_id: r, event_id: e })
                    if r == &room_id && e.as_ref() == Some(&event_id) => Some(text.clone()),
                _ => None,
            }).expect("should emit EventSourceModalAction::Open with edit history");
            assert!(opened.contains("=== Edit History ==="));
            assert!(opened.contains("@alice:example.org"));
            assert!(opened.contains("$edit_evt"));
            assert!(opened.contains("--- Original Message ---\nHello wrld"));
            assert!(opened.contains("--- Current Message ---\nHello world"));
            assert!(opened.contains("--- Latest Edit Event JSON ---"));
            assert!(opened.contains("--- Original Event JSON ---"));
        });
    }
}
