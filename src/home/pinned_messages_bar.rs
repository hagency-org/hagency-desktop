//! Compact pinned-messages top bar with an expandable list of all pinned messages
//! in a room, supporting jump-to-event and permission-gated unpinning.

use makepad_widgets::*;
use matrix_sdk::ruma::{
    OwnedEventId, OwnedRoomId, OwnedUserId,
    events::{AnySyncMessageLikeEvent, AnySyncTimelineEvent, StateEventType, SyncMessageLikeEvent},
};
use std::time::Duration;

use crate::{
    home::room_screen::MessageAction,
    matrix_context::SessionPin,
    shared::{
        navigation_bar_button::{NavigationBarButtonWidgetExt, NavigationBarButtonWidgetRefExt},
        popup_list::{PopupKind, enqueue_popup_notification},
    },
    sliding_sync::{get_client, spawn_async_task},
};

const PIN_LOAD_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_PIN_SNIPPET_CHARS: usize = 120;
const MAX_CONCURRENT_PIN_FETCHES: usize = 6;

#[inline]
fn bilingual(en: &'static str, zh: &'static str) -> &'static str {
    if crate::i18n::language() == crate::i18n::Language::Chinese {
        zh
    } else {
        en
    }
}

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    mod.widgets.PinnedMessagesBar = #(PinnedMessagesBar::register_widget(vm)) {
        ..mod.widgets.SolidView
        visible: false
        width: Fill height: Fit flow: Down
        draw_bg.color: mod.widgets.RINX_SURFACE

        header_bar := NavigationBarButton {
            width: Fill height: 42 flow: Right spacing: 8
            padding: Inset{left: 14 right: 14 top: 6 bottom: 6}
            align: Align{y: 0.5}
            draw_bg +: {
                color_hover: mod.widgets.RINX_HOVER
                color_active: mod.widgets.RINX_HOVER
                border_radius: 0.0
            }
            pin_icon := Icon {
                icon_walk: Walk{width: 14 height: 14}
                draw_icon +: {svg: ICON_PIN color: mod.widgets.RINX_ACCENT}
            }
            summary_col := View {
                width: Fill height: Fit flow: Down spacing: 1
                count_label := Label {
                    width: Fill height: Fit max_lines: 1 text_overflow: Ellipsis
                    draw_text +: {
                        color: mod.widgets.RINX_ACCENT
                        text_style: theme.font_bold {font_size: (10 * mod.widgets.RINX_TEXT_SCALE)}
                    }
                }
                latest_label := Label {
                    width: Fill height: Fit max_lines: 1 text_overflow: Ellipsis
                    draw_text +: {
                        color: mod.widgets.RINX_INK
                        text_style: theme.font_regular {font_size: (11 * mod.widgets.RINX_TEXT_SCALE)}
                    }
                }
            }
            expand_hint := Label {
                width: Fit height: Fit
                draw_text +: {
                    color: mod.widgets.RINX_MUTED
                    text_style: theme.font_regular {font_size: (10 * mod.widgets.RINX_TEXT_SCALE)}
                }
            }
        }

        expanded_container := View {
            visible: false
            width: Fill height: 220 flow: Down
            mod.widgets.MobileDivider {margin: Inset{left: 0}}
            pinned_list := PortalList {
                width: Fill height: Fill flow: Down
                PinnedItem := View {
                    width: Fill height: Fit flow: Down
                    row_body := View {
                        width: Fill height: Fit flow: Right spacing: 8
                        padding: Inset{left: 14 right: 12 top: 8 bottom: 8}
                        align: Align{y: 0.5}
                        jump_btn := NavigationBarButton {
                            width: Fill height: Fit flow: Down spacing: 2
                            padding: Inset{left: 4 right: 4 top: 2 bottom: 2}
                            draw_bg +: {
                                color_hover: mod.widgets.RINX_HOVER
                                color_active: mod.widgets.RINX_HOVER
                                border_radius: 4.0
                            }
                            sender := Label {
                                width: Fill height: Fit max_lines: 1 text_overflow: Ellipsis
                                draw_text +: {
                                    color: mod.widgets.RINX_MUTED
                                    text_style: theme.font_bold {font_size: (10 * mod.widgets.RINX_TEXT_SCALE)}
                                }
                            }
                            body := Label {
                                width: Fill height: Fit max_lines: 2 text_overflow: Ellipsis
                                draw_text +: {
                                    color: mod.widgets.RINX_INK
                                    text_style: theme.font_regular {font_size: (11 * mod.widgets.RINX_TEXT_SCALE)}
                                }
                            }
                        }
                        unpin_btn := RobrixNeutralIconButton {
                            visible: false
                            width: Fit height: 28
                            padding: Inset{left: 8 right: 8 top: 0 bottom: 0}
                            icon_walk: Walk{width: 0 height: 0}
                            text: #(crate::i18n::tr("Unpin"))
                        }
                    }
                    mod.widgets.MobileDivider {margin: Inset{left: 14}}
                }
                Filler := View {width: Fill height: 12}
            }
        }
        mod.widgets.MobileDivider {margin: Inset{left: 0}}
    }
}

/// Summary of one pinned message displayed inside [`PinnedMessagesBar`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinnedMessageSummary {
    pub event_id: OwnedEventId,
    pub sender_id: Option<OwnedUserId>,
    pub sender_name: String,
    pub body: String,
}

impl PinnedMessageSummary {
    pub fn one_line_preview(&self) -> String {
        if self.sender_name.is_empty() {
            self.body.clone()
        } else {
            format!("{}: {}", self.sender_name, self.body)
        }
    }
}

/// Actions emitted by [`PinnedMessagesBar`].
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum PinnedMessagesBarAction {
    JumpToEvent {
        room_id: OwnedRoomId,
        event_id: OwnedEventId,
    },
    UnpinRequested {
        room_id: OwnedRoomId,
        event_id: OwnedEventId,
    },
    #[default]
    None,
}

#[derive(Debug)]
struct PinnedMessagesLoaded {
    pin: SessionPin,
    room_id: OwnedRoomId,
    request: u64,
    items: Vec<PinnedMessageSummary>,
    can_unpin: bool,
}

#[derive(Debug)]
struct UnpinCompleted {
    pin: SessionPin,
    room_id: OwnedRoomId,
    result: Result<bool, String>,
}

/// Clips and flattens a message body to a single-line summary snippet.
pub fn summarize_pinned_body(raw: &str) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return bilingual("(Message)", "（消息）").to_owned();
    }
    let mut chars = collapsed.chars();
    let snippet: String = chars.by_ref().take(MAX_PIN_SNIPPET_CHARS).collect();
    if chars.next().is_some() {
        format!("{snippet}…")
    } else {
        snippet
    }
}

/// Extracts a [`PinnedMessageSummary`] from a raw Matrix sync timeline event JSON string.
pub fn extract_pinned_summary_from_json(
    event_id: OwnedEventId,
    raw_json: &str,
) -> PinnedMessageSummary {
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(raw_json) {
        let sender_str = value["sender"].as_str().unwrap_or("");
        let sender_id = OwnedUserId::try_from(sender_str).ok();
        let sender_name = sender_id
            .as_ref()
            .map(|id| id.localpart().to_owned())
            .unwrap_or_default();
        let content = &value["content"];
        let poll_question = content["org.matrix.msc3381.poll.start"]["question"]
            ["org.matrix.msc1767.text"]
            .as_str()
            .or_else(|| content["org.matrix.msc3381.poll.start"]["question"]["m.text"].as_str())
            .or_else(|| content["org.matrix.msc3381.poll.start"]["question"]["body"].as_str())
            .or_else(|| content["m.poll.start"]["question"]["m.text"].as_str())
            .or_else(|| content["m.poll.start"]["question"]["org.matrix.msc1767.text"].as_str())
            .or_else(|| content["m.poll.start"]["question"]["body"].as_str());
        let body = poll_question
            .or_else(|| content["body"].as_str())
            .or_else(|| content["org.matrix.msc1767.text"].as_str())
            .or_else(|| content["m.text"].as_str())
            .map(summarize_pinned_body)
            .unwrap_or_else(|| bilingual("(Message)", "（消息）").to_owned());
        return PinnedMessageSummary {
            event_id,
            sender_id,
            sender_name,
            body,
        };
    }
    PinnedMessageSummary {
        event_id,
        sender_id: None,
        sender_name: String::new(),
        body: bilingual("Pinned message", "置顶消息").to_owned(),
    }
}

fn format_pinned_count(count: usize) -> String {
    if crate::i18n::language() == crate::i18n::Language::Chinese {
        format!("置顶消息 ({count})")
    } else if count == 1 {
        "1 pinned message".to_owned()
    } else {
        format!("{count} pinned messages")
    }
}

#[derive(Script, ScriptHook, Widget)]
pub struct PinnedMessagesBar {
    #[source]
    source: ScriptObjectRef,
    #[deref]
    view: View,
    #[rust]
    room_id: Option<OwnedRoomId>,
    #[rust]
    pin: Option<SessionPin>,
    #[rust]
    request: u64,
    #[rust]
    items: Vec<PinnedMessageSummary>,
    #[rust]
    can_unpin: bool,
    #[rust]
    expanded: bool,
}

impl PinnedMessagesBar {
    pub fn pinned_count(&self) -> usize {
        self.items.len()
    }

    pub fn is_expanded(&self) -> bool {
        self.expanded
    }

    pub fn latest_summary(&self) -> Option<&PinnedMessageSummary> {
        self.items.last()
    }

    pub fn set_items(
        &mut self,
        cx: &mut Cx,
        room_id: OwnedRoomId,
        items: Vec<PinnedMessageSummary>,
        can_unpin: bool,
    ) {
        self.room_id = Some(room_id);
        self.items = items;
        self.can_unpin = can_unpin;
        if self.items.is_empty() {
            self.expanded = false;
        }
        self.view.set_visible(cx, !self.items.is_empty());
        self.view.redraw(cx);
    }

    pub fn toggle_expanded(&mut self, cx: &mut Cx) {
        if self.items.is_empty() {
            self.expanded = false;
        } else {
            self.expanded = !self.expanded;
        }
        self.view.redraw(cx);
    }

    pub fn clear(&mut self, cx: &mut Cx) {
        self.room_id = None;
        self.pin = None;
        self.request = 0;
        self.items.clear();
        self.can_unpin = false;
        self.expanded = false;
        self.view.set_visible(cx, false);
        self.view.redraw(cx);
    }

    /// Loads pinned message summaries for `room_id` asynchronously from the Matrix SDK cache / server.
    pub fn load_for_room(&mut self, cx: &mut Cx, room_id: OwnedRoomId) {
        let Some(client) = get_client() else {
            self.clear(cx);
            return;
        };
        let Some(pin) = SessionPin::capture(&client) else {
            self.clear(cx);
            return;
        };
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let request = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if self.room_id.as_ref() != Some(&room_id) {
            self.items.clear();
            self.expanded = false;
            self.view.set_visible(cx, false);
        }
        self.room_id = Some(room_id.clone());
        self.pin = Some(pin.clone());
        self.request = request;

        spawn_async_task(async move {
            let loaded = tokio::time::timeout(PIN_LOAD_TIMEOUT, async {
                let Some(room) = client.get_room(&room_id) else {
                    return (Vec::new(), false);
                };
                let pinned_ids = room.pinned_event_ids().unwrap_or_default();
                let levels = room.power_levels().await.ok();
                let can_unpin = levels.as_ref().is_some_and(|l| {
                    l.user_can_send_state(room.own_user_id(), StateEventType::RoomPinnedEvents)
                });
                if pinned_ids.is_empty() {
                    return (Vec::new(), can_unpin);
                }
                let cache = crate::sliding_sync::event_cache(&client)
                    .room(&room_id)
                    .await
                    .ok();
                let cache_ref = cache.as_ref().map(|(c, _)| c);
                let room_ref = &room;
                use futures_util::stream::{self, StreamExt};
                let mut indexed: Vec<(usize, PinnedMessageSummary)> =
                    stream::iter(pinned_ids.into_iter().enumerate())
                        .map(|(idx, eid)| async move {
                            let event = if let Some(c) = cache_ref {
                                if let Ok(Some(ev)) = c.find_event(&eid).await {
                                    Some(ev)
                                } else {
                                    room_ref.event(&eid, None).await.ok()
                                }
                            } else {
                                room_ref.event(&eid, None).await.ok()
                            };
                            let summary = match event {
                                Some(ev) => {
                                    if let Ok(AnySyncTimelineEvent::MessageLike(
                                        AnySyncMessageLikeEvent::RoomMessage(
                                            SyncMessageLikeEvent::Original(msg),
                                        ),
                                    )) = ev.raw().deserialize()
                                    {
                                        PinnedMessageSummary {
                                            event_id: msg.event_id,
                                            sender_name: msg.sender.localpart().to_owned(),
                                            sender_id: Some(msg.sender),
                                            body: summarize_pinned_body(msg.content.body()),
                                        }
                                    } else {
                                        extract_pinned_summary_from_json(
                                            eid.clone(),
                                            ev.raw().json().get(),
                                        )
                                    }
                                }
                                None => PinnedMessageSummary {
                                    event_id: eid.clone(),
                                    sender_id: None,
                                    sender_name: String::new(),
                                    body: bilingual("Pinned message", "置顶消息").to_owned(),
                                },
                            };
                            (idx, summary)
                        })
                        .buffer_unordered(MAX_CONCURRENT_PIN_FETCHES)
                        .collect()
                        .await;
                indexed.sort_by_key(|(idx, _)| *idx);
                let fetched = indexed.into_iter().map(|(_, s)| s).collect();
                (fetched, can_unpin)
            })
            .await;

            if let Ok((items, can_unpin)) = loaded {
                Cx::post_action(PinnedMessagesLoaded {
                    pin,
                    room_id,
                    request,
                    items,
                    can_unpin,
                });
            }
        });
    }

    fn emit_jump(&mut self, cx: &mut Cx, event_id: OwnedEventId) {
        let Some(room_id) = self.room_id.clone() else {
            return;
        };
        self.expanded = false;
        cx.widget_action(
            self.widget_uid(),
            PinnedMessagesBarAction::JumpToEvent {
                room_id,
                event_id: event_id.clone(),
            },
        );
        cx.widget_action(self.widget_uid(), MessageAction::JumpToEvent(event_id));
        self.view.redraw(cx);
    }

    fn request_unpin(&mut self, cx: &mut Cx, event_id: OwnedEventId) {
        if !self.can_unpin {
            return;
        }
        let Some(room_id) = self.room_id.clone() else {
            return;
        };
        cx.widget_action(
            self.widget_uid(),
            PinnedMessagesBarAction::UnpinRequested {
                room_id: room_id.clone(),
                event_id: event_id.clone(),
            },
        );
        // Optimistic removal from local bar list.
        self.items.retain(|item| item.event_id != event_id);
        if self.items.is_empty() {
            self.expanded = false;
            self.view.set_visible(cx, false);
        }
        if let (Some(client), Some(pin)) = (get_client(), self.pin.clone())
            && pin.is_current()
        {
            spawn_async_task(async move {
                let result = tokio::time::timeout(PIN_LOAD_TIMEOUT, async {
                    let room = client
                        .get_room(&room_id)
                        .ok_or_else(|| "Room not found".to_owned())?;
                    room.unpin_event(&event_id).await.map_err(|e| e.to_string())
                })
                .await
                .unwrap_or_else(|_| Err("Timed out".to_owned()));
                Cx::post_action(UnpinCompleted {
                    pin,
                    room_id,
                    result,
                });
            });
        }
        self.view.redraw(cx);
    }
}

impl Widget for PinnedMessagesBar {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.view.handle_event(cx, event, scope);
        if let Event::Actions(actions) = event {
            for action in actions {
                if let Some(loaded) = action.downcast_ref::<PinnedMessagesLoaded>()
                    && loaded.pin.is_current()
                    && self.pin.as_ref() == Some(&loaded.pin)
                    && self.request == loaded.request
                    && self.room_id.as_ref() == Some(&loaded.room_id)
                {
                    self.items = loaded.items.clone();
                    self.can_unpin = loaded.can_unpin;
                    if self.items.is_empty() {
                        self.expanded = false;
                    }
                    self.view.set_visible(cx, !self.items.is_empty());
                    self.view.redraw(cx);
                }
                if let Some(done) = action.downcast_ref::<UnpinCompleted>()
                    && done.pin.is_current()
                    && self.room_id.as_ref() == Some(&done.room_id)
                {
                    if let Err(err) = &done.result {
                        enqueue_popup_notification(
                            format!(
                                "{}: {err}",
                                bilingual("Could not unpin message", "取消置顶失败")
                            ),
                            PopupKind::Error,
                            Some(5.0),
                        );
                        self.load_for_room(cx, done.room_id.clone());
                    }
                }
            }

            if self.view.navigation_bar_button(cx, ids!(header_bar)).clicked(actions) {
                if self.items.len() == 1 && !self.can_unpin {
                    if let Some(only) = self.items.first().map(|i| i.event_id.clone()) {
                        self.emit_jump(cx, only);
                    }
                } else {
                    self.toggle_expanded(cx);
                }
                return;
            }

            if self.expanded {
                let list = self.view.portal_list(cx, ids!(pinned_list));
                for (index, widget) in list.items_with_actions(actions) {
                    if list.was_scrolling() {
                        continue;
                    }
                    // Display newest pinned message first.
                    let Some(item) = self.items.iter().rev().nth(index).cloned() else {
                        continue;
                    };
                    if widget.button(cx, ids!(unpin_btn)).clicked(actions) {
                        self.request_unpin(cx, item.event_id);
                        break;
                    }
                    if widget.navigation_bar_button(cx, ids!(jump_btn)).clicked(actions) {
                        self.emit_jump(cx, item.event_id);
                        break;
                    }
                }
            }
        }
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        let has_items = !self.items.is_empty();
        self.view.set_visible(cx, has_items);
        if !has_items {
            return DrawStep::done();
        }
        self.view
            .label(cx, ids!(count_label))
            .set_text(cx, &format_pinned_count(self.items.len()));
        if let Some(latest) = self.latest_summary() {
            self.view
                .label(cx, ids!(latest_label))
                .set_text(cx, &latest.one_line_preview());
        }
        self.view.label(cx, ids!(expand_hint)).set_text(
            cx,
            if self.expanded {
                bilingual("Hide", "收起")
            } else {
                bilingual("All", "展开")
            },
        );
        self.view
            .view(cx, ids!(expanded_container))
            .set_visible(cx, self.expanded);

        let item_count = self.items.len();
        while let Some(step) = self.view.draw_walk(cx, scope, walk).step() {
            if let Some(mut list) = step.borrow_mut::<PortalList>() {
                list.set_item_range(cx, 0, item_count);
                while let Some(index) = list.next_visible_item(cx) {
                    let Some(entry) = self.items.iter().rev().nth(index) else {
                        list.item(cx, index, id!(Filler)).draw_all(cx, scope);
                        continue;
                    };
                    let row = list.item(cx, index, id!(PinnedItem));
                    row.label(cx, ids!(sender)).set_text(
                        cx,
                        if entry.sender_name.is_empty() {
                            bilingual("Pinned", "置顶")
                        } else {
                            entry.sender_name.as_str()
                        },
                    );
                    row.label(cx, ids!(body)).set_text(cx, &entry.body);
                    let unpin = row.button(cx, ids!(unpin_btn));
                    unpin.set_visible(cx, self.can_unpin);
                    unpin.set_text(cx, bilingual("Unpin", "取消置顶"));
                    row.draw_all(cx, scope);
                }
            }
        }
        DrawStep::done()
    }
}

impl PinnedMessagesBarRef {
    pub fn load_for_room(&self, cx: &mut Cx, room_id: OwnedRoomId) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.load_for_room(cx, room_id);
        }
    }

    pub fn set_items(
        &self,
        cx: &mut Cx,
        room_id: OwnedRoomId,
        items: Vec<PinnedMessageSummary>,
        can_unpin: bool,
    ) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.set_items(cx, room_id, items, can_unpin);
        }
    }

    pub fn clear(&self, cx: &mut Cx) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.clear(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_sdk::ruma::{owned_event_id, owned_room_id, owned_user_id};

    fn new_bar(cx: &mut Cx) -> PinnedMessagesBar {
        cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            vm.bx.captured_errors = Some(Vec::new());
            crate::app::register_widgets(vm);
            let value = script_eval!(vm, { mod.widgets.PinnedMessagesBar {} });
            let bar = PinnedMessagesBar::script_from_value(vm, value);
            assert!(
                vm.take_errors().is_empty(),
                "PinnedMessagesBar script_mod must instantiate with 0 errors"
            );
            bar
        })
    }

    fn draw_bar(bar: &mut PinnedMessagesBar, cx: &mut Cx) {
        use makepad_widgets::makepad_draw::cx_draw::CxDraw;
        cx.redraw_all();
        let pass = DrawPass::new(cx);
        pass.set_size(cx, dvec2(400.0, 320.0));
        let mut list = DrawList2d::new(cx);
        let overlay = Overlay {
            draw_list: DrawList::new(cx),
        };
        let event = DrawEvent::default();
        let mut draw = CxDraw::new(cx, &event);
        let mut cx2d = Cx2d::new(&mut draw);
        cx2d.begin_pass(&pass, None);
        list.begin_always(&mut cx2d);
        overlay.begin(&mut cx2d);
        cx2d.begin_root_turtle(dvec2(400.0, 320.0), Layout::flow_down());
        bar.draw_walk_all(
            &mut cx2d,
            &mut Scope::empty(),
            Walk {
                width: Size::Fixed(400.0),
                height: Size::fit(),
                ..Walk::default()
            },
        );
        overlay.end(&mut cx2d);
        cx2d.end_pass_sized_turtle();
        list.end(&mut cx2d);
        cx2d.end_pass(&pass);
    }

    #[test]
    fn pinned_bar_instantiates_expands_jumps_and_unpins() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut bar = new_bar(&mut cx);
        let room_id = owned_room_id!("!pinned:example.org");
        let ev1 = owned_event_id!("$pin1");
        let ev2 = owned_event_id!("$pin2");

        assert_eq!(bar.pinned_count(), 0);
        assert!(!bar.view.visible());

        bar.set_items(
            &mut cx,
            room_id.clone(),
            vec![
                PinnedMessageSummary {
                    event_id: ev1.clone(),
                    sender_id: Some(owned_user_id!("@alice:example.org")),
                    sender_name: "alice".into(),
                    body: "First pinned announcement".into(),
                },
                PinnedMessageSummary {
                    event_id: ev2.clone(),
                    sender_id: Some(owned_user_id!("@bob:example.org")),
                    sender_name: "bob".into(),
                    body: "Latest release checklist".into(),
                },
            ],
            true,
        );
        draw_bar(&mut bar, &mut cx);
        assert!(bar.view.visible());
        assert_eq!(bar.pinned_count(), 2);
        assert_eq!(
            bar.view.label(&mut cx, ids!(count_label)).text(),
            "2 pinned messages"
        );
        assert_eq!(
            bar.view.label(&mut cx, ids!(latest_label)).text(),
            "bob: Latest release checklist"
        );
        assert!(!bar.is_expanded());

        bar.toggle_expanded(&mut cx);
        draw_bar(&mut bar, &mut cx);
        assert!(bar.is_expanded());
        assert!(bar.view.view(&mut cx, ids!(expanded_container)).visible());

        let jump_actions = cx.capture_actions(|cx| bar.emit_jump(cx, ev1.clone()));
        assert!(!bar.is_expanded());
        assert!(jump_actions.iter().any(|a| matches!(
            a.as_widget_action().cast::<PinnedMessagesBarAction>(),
            PinnedMessagesBarAction::JumpToEvent { event_id, .. } if event_id == ev1
        )));
        assert!(jump_actions.iter().any(|a| matches!(
            a.as_widget_action().cast::<MessageAction>(),
            MessageAction::JumpToEvent(id) if id == ev1
        )));

        let unpin_actions = cx.capture_actions(|cx| bar.request_unpin(cx, ev2.clone()));
        assert_eq!(bar.pinned_count(), 1);
        assert!(unpin_actions.iter().any(|a| matches!(
            a.as_widget_action().cast::<PinnedMessagesBarAction>(),
            PinnedMessagesBarAction::UnpinRequested { event_id, .. } if event_id == ev2
        )));

        // Non-privileged users cannot unpin.
        bar.can_unpin = false;
        let denied = cx.capture_actions(|cx| bar.request_unpin(cx, ev1.clone()));
        assert!(denied.is_empty());
        assert_eq!(bar.pinned_count(), 1);
        cx.with_vm(|vm| assert!(vm.take_errors().is_empty()));
    }

    #[test]
    fn extract_pinned_summary_handles_valid_and_malformed_json() {
        let ev = owned_event_id!("$ev");
        let parsed = extract_pinned_summary_from_json(
            ev.clone(),
            r#"{"sender":"@alice:s","content":{"body":"Line 1\n\nLine 2"}}"#,
        );
        assert_eq!(parsed.sender_name, "alice");
        assert_eq!(parsed.body, "Line 1 Line 2");

        let long_body = "a".repeat(200);
        let clipped = summarize_pinned_body(&long_body);
        assert!(clipped.ends_with('…'));
        assert_eq!(clipped.chars().count(), MAX_PIN_SNIPPET_CHARS + 1);

        let fallback = extract_pinned_summary_from_json(ev.clone(), "not-json");
        assert_eq!(fallback.body, "Pinned message");

        // MSC3381 unstable poll start extracts the poll question instead of "(Message)".
        let unstable_poll = extract_pinned_summary_from_json(
            ev.clone(),
            r#"{"sender":"@alice:s","type":"org.matrix.msc3381.poll.start","content":{"org.matrix.msc3381.poll.start":{"question":{"org.matrix.msc1767.text":"Where should we eat?"}},"org.matrix.msc1767.text":"Where should we eat?\n1. Ramen\n2. Tacos"}}"#,
        );
        assert_eq!(unstable_poll.sender_name, "alice");
        assert_eq!(unstable_poll.body, "Where should we eat?");

        // Stable m.poll.start extracts the poll question as well.
        let stable_poll = extract_pinned_summary_from_json(
            ev,
            r#"{"sender":"@bob:s","type":"m.poll.start","content":{"m.poll.start":{"question":{"m.text":"Next release date?"}}}}"#,
        );
        assert_eq!(stable_poll.sender_name, "bob");
        assert_eq!(stable_poll.body, "Next release date?");
    }
}
