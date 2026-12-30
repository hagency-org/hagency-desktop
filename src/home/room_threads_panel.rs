//! Room threads panel displaying all active Matrix threads (`m.thread`) in a room,
//! with All / Participated filters, reply counts, latest reply timestamps, and
//! one-click navigation into `SelectedRoom::Thread`.

use chrono::{DateTime, Local, TimeZone};
use makepad_widgets::*;
use matrix_sdk::{
    room::ListThreadsOptions,
    ruma::{
        OwnedEventId, OwnedRoomId, OwnedUserId, UInt,
        api::client::threads::get_threads::v1::IncludeThreads,
    },
};
use std::time::Duration;

use crate::{
    app::SelectedRoom,
    home::rooms_list::RoomsListAction,
    matrix_context::SessionPin,
    shared::navigation_bar_button::NavigationBarButtonWidgetRefExt,
    sliding_sync::{get_client, spawn_async_task},
    utils::RoomNameId,
};

const THREADS_TIMEOUT: Duration = Duration::from_secs(20);
const THREADS_PAGE_LIMIT: u32 = 30;
const MAX_THREAD_SNIPPET_CHARS: usize = 120;
const MAX_CONCURRENT_LATEST_DECRYPTS: usize = 6;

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

    mod.widgets.RoomThreadsPanel = #(RoomThreadsPanel::register_widget(vm)) {
        ..mod.widgets.SolidView
        width: Fill height: Fill flow: Down
        draw_bg.color: mod.widgets.MOBILE_BG

        header := View {
            width: Fill height: Fit flow: Down spacing: 8
            padding: Inset{left: 16 right: 16 top: 12 bottom: 8}

            title_row := View {
                width: Fill height: Fit flow: Right spacing: 8 align: Align{y: 0.5}
                Icon {
                    icon_walk: Walk{width: 16 height: 16}
                    draw_icon +: {svg: ICON_THREADS color: mod.widgets.RINX_ACCENT}
                }
                title := Label {
                    width: Fill height: Fit
                    text: #(crate::i18n::tr("Threads"))
                    draw_text +: {
                        color: mod.widgets.RINX_INK
                        text_style: theme.font_bold {font_size: (13 * mod.widgets.RINX_TEXT_SCALE)}
                    }
                }
                refresh_btn := RobrixNeutralIconButton {
                    width: Fit height: 28
                    padding: Inset{left: 10 right: 10 top: 0 bottom: 0}
                    icon_walk: Walk{width: 0 height: 0}
                    text: #(crate::i18n::tr("Refresh"))
                }
            }

            filter_row := View {
                width: Fill height: 32 flow: Right spacing: 6
                filter_all := RobrixNeutralIconButton {
                    width: Fill height: 30
                    padding: Inset{left: 8 right: 8 top: 0 bottom: 0}
                    icon_walk: Walk{width: 0 height: 0}
                    text: "All Threads"
                }
                filter_participated := RobrixNeutralIconButton {
                    width: Fill height: 30
                    padding: Inset{left: 8 right: 8 top: 0 bottom: 0}
                    icon_walk: Walk{width: 0 height: 0}
                    text: "My Threads"
                }
            }
        }

        status_label := Label {
            visible: false
            width: Fill height: Fit
            margin: Inset{left: 16 right: 16 top: 4 bottom: 8}
            flow: Flow.Right {wrap: true}
            draw_text +: {
                color: mod.widgets.RINX_MUTED
                text_style: theme.font_regular {font_size: (11 * mod.widgets.RINX_TEXT_SCALE)}
            }
        }

        threads_list := PortalList {
            width: Fill height: Fill flow: Down
            ThreadCard := mod.widgets.MobileSection {
                flow: Down
                card_btn := NavigationBarButton {
                    width: Fill height: Fit flow: Down spacing: 4
                    padding: Inset{left: 16 right: 16 top: 10 bottom: 10}
                    draw_bg +: {
                        color_hover: mod.widgets.RINX_HOVER
                        color_active: mod.widgets.RINX_HOVER
                        border_radius: 0.0
                    }
                    top_line := View {
                        width: Fill height: Fit flow: Right spacing: 6 align: Align{y: 0.5}
                        root_sender := Label {
                            width: Fill height: Fit max_lines: 1 text_overflow: Ellipsis
                            draw_text +: {
                                color: mod.widgets.RINX_INK
                                text_style: theme.font_bold {font_size: (11 * mod.widgets.RINX_TEXT_SCALE)}
                            }
                        }
                        timestamp := Label {
                            width: Fit height: Fit
                            draw_text +: {
                                color: mod.widgets.RINX_MUTED
                                text_style: theme.font_regular {font_size: (9.5 * mod.widgets.RINX_TEXT_SCALE)}
                            }
                        }
                    }
                    root_body := Label {
                        width: Fill height: Fit max_lines: 2 text_overflow: Ellipsis
                        draw_text +: {
                            color: mod.widgets.RINX_INK
                            text_style: theme.font_regular {font_size: (11 * mod.widgets.RINX_TEXT_SCALE)}
                        }
                    }
                    meta_line := View {
                        width: Fill height: Fit flow: Right spacing: 8 align: Align{y: 0.5}
                        reply_badge := Label {
                            width: Fit height: Fit
                            draw_text +: {
                                color: mod.widgets.RINX_ACCENT
                                text_style: theme.font_bold {font_size: (10 * mod.widgets.RINX_TEXT_SCALE)}
                            }
                        }
                        latest_preview := Label {
                            width: Fill height: Fit max_lines: 1 text_overflow: Ellipsis
                            draw_text +: {
                                color: mod.widgets.RINX_MUTED
                                text_style: theme.font_regular {font_size: (10 * mod.widgets.RINX_TEXT_SCALE)}
                            }
                        }
                    }
                }
                mod.widgets.MobileDivider {margin: Inset{left: 16}}
            }
            LoadMoreRow := View {
                width: Fill height: Fit padding: Inset{left: 16 right: 16 top: 8 bottom: 8}
                load_more_btn := RobrixNeutralIconButton {
                    width: Fill height: 34
                    icon_walk: Walk{width: 0 height: 0}
                    text: "Load more"
                }
            }
            Filler := View {width: Fill height: 32}
        }
    }
}

/// Filter mode for [`RoomThreadsPanel`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThreadFilter {
    #[default]
    All,
    Participated,
}

impl ThreadFilter {
    pub fn to_include_threads(self) -> IncludeThreads {
        match self {
            Self::All => IncludeThreads::All,
            Self::Participated => IncludeThreads::Participated,
        }
    }
}

/// Summary of one thread root and its aggregated reply metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomThreadSummary {
    pub root_event_id: OwnedEventId,
    pub root_sender_id: Option<OwnedUserId>,
    pub root_sender_name: String,
    pub root_body: String,
    pub reply_count: u64,
    pub latest_reply_sender: Option<String>,
    pub latest_reply_body: Option<String>,
    pub latest_ts_ms: i64,
    /// Server-reported `current_user_participated` flag (`None` when omitted by the homeserver).
    pub participated: Option<bool>,
}

impl RoomThreadSummary {
    pub fn formatted_reply_count(&self) -> String {
        if crate::i18n::language() == crate::i18n::Language::Chinese {
            if self.reply_count == 0 {
                "话题".to_owned()
            } else {
                format!("{} 条回复", self.reply_count)
            }
        } else if self.reply_count == 0 {
            "Thread".to_owned()
        } else if self.reply_count == 1 {
            "1 reply".to_owned()
        } else {
            format!("{} replies", self.reply_count)
        }
    }

    pub fn formatted_timestamp(&self) -> String {
        if self.latest_ts_ms <= 0 {
            return String::new();
        }
        let Some(dt) = Local.timestamp_millis_opt(self.latest_ts_ms).single() else {
            return String::new();
        };
        format_thread_timestamp(dt, Local::now())
    }

    pub fn latest_reply_line(&self) -> String {
        match (&self.latest_reply_sender, &self.latest_reply_body) {
            (Some(sender), Some(body)) if !sender.is_empty() && !body.is_empty() => {
                format!("{sender}: {body}")
            }
            (_, Some(body)) => body.clone(),
            _ => String::new(),
        }
    }
}

fn format_thread_timestamp(dt: DateTime<Local>, now: DateTime<Local>) -> String {
    if dt.date_naive() == now.date_naive() {
        dt.format("%H:%M").to_string()
    } else if dt.format("%Y").to_string() == now.format("%Y").to_string() {
        dt.format("%m-%d %H:%M").to_string()
    } else {
        dt.format("%Y-%m-%d").to_string()
    }
}

fn clip_thread_text(raw: &str) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return bilingual("(Message)", "（消息）").to_owned();
    }
    let mut chars = collapsed.chars();
    let snippet: String = chars.by_ref().take(MAX_THREAD_SNIPPET_CHARS).collect();
    if chars.next().is_some() {
        format!("{snippet}…")
    } else {
        snippet
    }
}

/// Parses a [`RoomThreadSummary`] from a raw Matrix thread root event JSON payload
/// (including server-bundled `unsigned.m.relations.m.thread` aggregations).
pub fn parse_thread_summary_from_json(raw_json: &str) -> Option<RoomThreadSummary> {
    parse_thread_summary_and_encrypted_latest(raw_json).map(|(summary, _)| summary)
}

fn extract_reply_preview_from_event_json(raw_json: &str) -> (Option<String>, Option<String>) {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(raw_json) else {
        return (None, None);
    };
    let sender = value["sender"]
        .as_str()
        .and_then(|s| OwnedUserId::try_from(s).ok())
        .map(|id| id.localpart().to_owned());
    let content = &value["content"];
    let body = content["org.matrix.msc3381.poll.start"]["question"]["org.matrix.msc1767.text"]
        .as_str()
        .or_else(|| content["m.poll.start"]["question"]["m.text"].as_str())
        .or_else(|| content["body"].as_str())
        .or_else(|| content["org.matrix.msc1767.text"].as_str())
        .or_else(|| content["m.text"].as_str())
        .map(clip_thread_text);
    (sender, body)
}

fn parse_thread_summary_and_encrypted_latest(
    raw_json: &str,
) -> Option<(RoomThreadSummary, Option<OwnedEventId>)> {
    let value: serde_json::Value = serde_json::from_str(raw_json).ok()?;
    let root_event_id = OwnedEventId::try_from(value["event_id"].as_str()?).ok()?;
    let sender_str = value["sender"].as_str().unwrap_or("");
    let root_sender_id = OwnedUserId::try_from(sender_str).ok();
    let root_sender_name = root_sender_id
        .as_ref()
        .map(|id| id.localpart().to_owned())
        .unwrap_or_default();
    let root_body = value["content"]["body"]
        .as_str()
        .map(clip_thread_text)
        .unwrap_or_else(|| bilingual("(Message)", "（消息）").to_owned());
    let root_ts = value["origin_server_ts"].as_i64().unwrap_or(0);

    let thread_meta = &value["unsigned"]["m.relations"]["m.thread"];
    let reply_count = thread_meta["count"].as_u64().unwrap_or(0);
    let participated = thread_meta["current_user_participated"].as_bool();
    let latest_ev = &thread_meta["latest_event"];
    let latest_ts_ms = latest_ev["origin_server_ts"]
        .as_i64()
        .unwrap_or(root_ts);
    let latest_reply_sender = latest_ev["sender"]
        .as_str()
        .and_then(|s| OwnedUserId::try_from(s).ok())
        .map(|id| id.localpart().to_owned());
    let latest_reply_body = latest_ev["content"]["body"]
        .as_str()
        .map(clip_thread_text);
    let encrypted_latest_event_id = if latest_reply_body.is_none()
        && latest_ev["type"].as_str() == Some("m.room.encrypted")
    {
        latest_ev["event_id"]
            .as_str()
            .and_then(|s| OwnedEventId::try_from(s).ok())
    } else {
        None
    };

    Some((
        RoomThreadSummary {
            root_event_id,
            root_sender_id,
            root_sender_name,
            root_body,
            reply_count,
            latest_reply_sender,
            latest_reply_body,
            latest_ts_ms,
            participated,
        },
        encrypted_latest_event_id,
    ))
}

/// Actions emitted by [`RoomThreadsPanel`].
#[derive(Clone, Debug, Default)]
pub enum RoomThreadsPanelAction {
    OpenThread(SelectedRoom),
    #[default]
    None,
}

#[derive(Debug)]
struct ThreadsLoaded {
    pin: SessionPin,
    room_id: OwnedRoomId,
    request: u64,
    append: bool,
    filter: ThreadFilter,
    result: Result<(Vec<RoomThreadSummary>, Option<String>), String>,
}

#[derive(Script, ScriptHook, Widget)]
pub struct RoomThreadsPanel {
    #[source]
    source: ScriptObjectRef,
    #[deref]
    view: View,
    #[rust]
    room: Option<RoomNameId>,
    #[rust]
    pin: Option<SessionPin>,
    #[rust]
    request: u64,
    #[rust]
    filter: ThreadFilter,
    /// Server filter that produced the currently cached `threads` list, if fetched online.
    #[rust]
    fetched_filter: Option<ThreadFilter>,
    #[rust]
    threads: Vec<RoomThreadSummary>,
    #[rust]
    prev_batch_token: Option<String>,
    #[rust]
    loading: bool,
    #[rust]
    status: String,
}

impl RoomThreadsPanel {
    pub fn filter(&self) -> ThreadFilter {
        self.filter
    }

    pub fn visible_threads(&self) -> Vec<&RoomThreadSummary> {
        match self.filter {
            ThreadFilter::All => self.threads.iter().collect(),
            ThreadFilter::Participated => match self.fetched_filter {
                // Threads were fetched with `IncludeThreads::All` (new `Participated` page still
                // loading): only show explicitly confirmed participated threads until it arrives.
                Some(ThreadFilter::All) => self
                    .threads
                    .iter()
                    .filter(|t| t.participated == Some(true))
                    .collect(),
                // Threads were fetched with `IncludeThreads::Participated` (or set directly):
                // keep threads whose `current_user_participated` field was omitted (`None`).
                Some(ThreadFilter::Participated) | None => self
                    .threads
                    .iter()
                    .filter(|t| t.participated != Some(false))
                    .collect(),
            },
        }
    }

    pub fn set_threads(
        &mut self,
        cx: &mut Cx,
        room: RoomNameId,
        threads: Vec<RoomThreadSummary>,
        prev_batch_token: Option<String>,
    ) {
        self.room = Some(room);
        self.threads = threads;
        self.fetched_filter = None;
        self.prev_batch_token = prev_batch_token;
        self.loading = false;
        self.status.clear();
        self.view.redraw(cx);
    }

    pub fn clear(&mut self, cx: &mut Cx) {
        self.room = None;
        self.pin = None;
        self.request = 0;
        self.fetched_filter = None;
        self.threads.clear();
        self.prev_batch_token = None;
        self.loading = false;
        self.status.clear();
        self.view.redraw(cx);
    }

    /// Loads threads for `room` from the Matrix homeserver.
    pub fn show(&mut self, cx: &mut Cx, room: RoomNameId) {
        let same_room = self
            .room
            .as_ref()
            .is_some_and(|r| r.room_id() == room.room_id());
        self.room = Some(room);
        if !same_room {
            self.threads.clear();
            self.fetched_filter = None;
            self.prev_batch_token = None;
        }
        self.fetch_page(cx, None, false);
    }

    pub fn set_filter(&mut self, cx: &mut Cx, filter: ThreadFilter) {
        if self.filter == filter {
            return;
        }
        self.filter = filter;
        self.prev_batch_token = None;
        if get_client().is_some() && self.room.is_some() {
            self.fetch_page(cx, None, false);
        } else {
            self.view.redraw(cx);
        }
    }

    fn fetch_page(&mut self, cx: &mut Cx, from: Option<String>, append: bool) {
        let Some(room_name_id) = self.room.clone() else {
            return;
        };
        let Some(client) = get_client() else {
            self.loading = false;
            self.status = bilingual(
                "Sign in to view room threads.",
                "请先登录以查看房间话题线程。",
            )
            .to_owned();
            self.view.redraw(cx);
            return;
        };
        let Some(pin) = SessionPin::capture(&client) else {
            return;
        };
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let request = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.pin = Some(pin.clone());
        self.request = request;
        self.loading = true;
        if !append {
            self.status = bilingual("Loading threads…", "正在加载话题线程…").to_owned();
        }
        let room_id = room_name_id.room_id().clone();
        let filter = self.filter;
        let include_threads = filter.to_include_threads();

        spawn_async_task(async move {
            let result = tokio::time::timeout(THREADS_TIMEOUT, async {
                let room = client
                    .get_room(&room_id)
                    .ok_or_else(|| bilingual("Room is not available.", "房间不可用。").to_owned())?;
                let mut opts = ListThreadsOptions::default();
                opts.include_threads = include_threads;
                opts.from = from;
                opts.limit = Some(UInt::from(THREADS_PAGE_LIMIT));
                let roots = room.list_threads(opts).await.map_err(|e| e.to_string())?;
                let mut parsed = roots
                    .chunk
                    .iter()
                    .filter_map(|ev| parse_thread_summary_and_encrypted_latest(ev.raw().json().get()))
                    .collect::<Vec<_>>();

                let encrypted_latest: Vec<(usize, OwnedEventId)> = parsed
                    .iter()
                    .enumerate()
                    .filter_map(|(idx, (summary, enc_id))| {
                        if summary.latest_reply_body.is_none() {
                            enc_id.clone().map(|id| (idx, id))
                        } else {
                            None
                        }
                    })
                    .collect();
                if !encrypted_latest.is_empty() {
                    use futures_util::stream::{self, StreamExt};
                    let room_ref = &room;
                    let decrypted: Vec<(usize, Option<String>, Option<String>)> =
                        stream::iter(encrypted_latest)
                            .map(|(idx, event_id)| async move {
                                let preview = match room_ref.load_or_fetch_event(&event_id, None).await {
                                    Ok(ev) => extract_reply_preview_from_event_json(ev.raw().json().get()),
                                    Err(_) => (None, None),
                                };
                                (idx, preview.0, preview.1)
                            })
                            .buffer_unordered(MAX_CONCURRENT_LATEST_DECRYPTS)
                            .collect()
                            .await;
                    for (idx, sender, body) in decrypted {
                        if let Some((summary, _)) = parsed.get_mut(idx) {
                            if summary.latest_reply_sender.is_none() {
                                summary.latest_reply_sender = sender;
                            }
                            if summary.latest_reply_body.is_none() {
                                summary.latest_reply_body = body;
                            }
                        }
                    }
                }

                let summaries = parsed.into_iter().map(|(s, _)| s).collect::<Vec<_>>();
                Ok((summaries, roots.prev_batch_token))
            })
            .await
            .unwrap_or_else(|_| {
                Err(bilingual("Loading threads timed out.", "加载话题线程超时。").to_owned())
            });

            Cx::post_action(ThreadsLoaded {
                pin,
                room_id,
                request,
                append,
                filter,
                result,
            });
        });
        self.view.redraw(cx);
    }

    pub fn open_thread(&mut self, cx: &mut Cx, root_event_id: OwnedEventId) {
        let Some(room_name_id) = self.room.clone() else {
            return;
        };
        let selected = SelectedRoom::Thread {
            room_name_id,
            thread_root_event_id: root_event_id,
        };
        cx.widget_action(
            self.widget_uid(),
            RoomThreadsPanelAction::OpenThread(selected.clone()),
        );
        cx.widget_action(self.widget_uid(), RoomsListAction::Selected(selected));
    }
}

impl Widget for RoomThreadsPanel {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.view.handle_event(cx, event, scope);
        if let Event::Actions(actions) = event {
            for action in actions {
                if let Some(loaded) = action.downcast_ref::<ThreadsLoaded>()
                    && loaded.pin.is_current()
                    && self.pin.as_ref() == Some(&loaded.pin)
                    && self.request == loaded.request
                    && self
                        .room
                        .as_ref()
                        .is_some_and(|r| r.room_id() == &loaded.room_id)
                {
                    self.loading = false;
                    match &loaded.result {
                        Ok((items, next_token)) => {
                            if loaded.append {
                                for item in items {
                                    if !self
                                        .threads
                                        .iter()
                                        .any(|e| e.root_event_id == item.root_event_id)
                                    {
                                        self.threads.push(item.clone());
                                    }
                                }
                            } else {
                                self.threads = items.clone();
                            }
                            self.fetched_filter = Some(loaded.filter);
                            self.prev_batch_token = next_token.clone();
                            self.status.clear();
                        }
                        Err(err) => {
                            self.status = format!(
                                "{}: {err}",
                                bilingual("Could not load threads", "加载话题线程失败")
                            );
                        }
                    }
                    self.view.redraw(cx);
                }
            }

            if self.view.button(cx, ids!(refresh_btn)).clicked(actions) {
                self.fetch_page(cx, None, false);
                return;
            }
            if self.view.button(cx, ids!(filter_all)).clicked(actions) {
                self.set_filter(cx, ThreadFilter::All);
                return;
            }
            if self
                .view
                .button(cx, ids!(filter_participated))
                .clicked(actions)
            {
                self.set_filter(cx, ThreadFilter::Participated);
                return;
            }

            let list = self.view.portal_list(cx, ids!(threads_list));
            let visible_ids: Vec<OwnedEventId> = self
                .visible_threads()
                .into_iter()
                .map(|t| t.root_event_id.clone())
                .collect();
            for (index, widget) in list.items_with_actions(actions) {
                if list.was_scrolling() {
                    continue;
                }
                if index < visible_ids.len() {
                    if widget.navigation_bar_button(cx, ids!(card_btn)).clicked(actions) {
                        self.open_thread(cx, visible_ids[index].clone());
                        break;
                    }
                } else if index == visible_ids.len()
                    && self.prev_batch_token.is_some()
                    && widget.button(cx, ids!(load_more_btn)).clicked(actions)
                {
                    let token = self.prev_batch_token.clone();
                    self.fetch_page(cx, token, true);
                    break;
                }
            }
        }
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        self.view
            .label(cx, ids!(title))
            .set_text(cx, bilingual("Threads", "全部话题线程"));
        self.view
            .button(cx, ids!(refresh_btn))
            .set_enabled(cx, !self.loading);
        self.view
            .button(cx, ids!(refresh_btn))
            .set_text(cx, bilingual("Refresh", "刷新"));

        let all_label = if self.filter == ThreadFilter::All {
            format!("• {}", bilingual("All Threads", "全部线程"))
        } else {
            bilingual("All Threads", "全部线程").to_owned()
        };
        let mine_label = if self.filter == ThreadFilter::Participated {
            format!("• {}", bilingual("My Threads", "我参与的线程"))
        } else {
            bilingual("My Threads", "我参与的线程").to_owned()
        };
        self.view
            .button(cx, ids!(filter_all))
            .set_text(cx, &all_label);
        self.view
            .button(cx, ids!(filter_participated))
            .set_text(cx, &mine_label);

        let visible: Vec<RoomThreadSummary> = self.visible_threads().into_iter().cloned().collect();
        let status_text = if !self.status.is_empty() {
            self.status.clone()
        } else if !self.loading && visible.is_empty() {
            match self.filter {
                ThreadFilter::All => bilingual(
                    "No active threads in this room yet.",
                    "当前房间暂无活跃话题线程。",
                )
                .to_owned(),
                ThreadFilter::Participated => bilingual(
                    "You have not participated in any threads in this room yet.",
                    "你尚未参与当前房间的任何话题线程。",
                )
                .to_owned(),
            }
        } else {
            String::new()
        };
        let status_lbl = self.view.label(cx, ids!(status_label));
        status_lbl.set_visible(cx, !status_text.is_empty());
        status_lbl.set_text(cx, &status_text);

        let has_more = self.prev_batch_token.is_some();
        let total_rows = visible.len() + usize::from(has_more);
        while let Some(step) = self.view.draw_walk(cx, scope, walk).step() {
            if let Some(mut list) = step.borrow_mut::<PortalList>() {
                list.set_item_range(cx, 0, total_rows);
                while let Some(index) = list.next_visible_item(cx) {
                    if let Some(thread) = visible.get(index) {
                        let card = list.item(cx, index, id!(ThreadCard));
                        card.label(cx, ids!(root_sender)).set_text(
                            cx,
                            if thread.root_sender_name.is_empty() {
                                bilingual("Member", "成员")
                            } else {
                                thread.root_sender_name.as_str()
                            },
                        );
                        card.label(cx, ids!(timestamp))
                            .set_text(cx, &thread.formatted_timestamp());
                        card.label(cx, ids!(root_body))
                            .set_text(cx, &thread.root_body);
                        card.label(cx, ids!(reply_badge))
                            .set_text(cx, &thread.formatted_reply_count());
                        card.label(cx, ids!(latest_preview))
                            .set_text(cx, &thread.latest_reply_line());
                        card.draw_all(cx, scope);
                    } else if index == visible.len() && has_more {
                        let more = list.item(cx, index, id!(LoadMoreRow));
                        let btn = more.button(cx, ids!(load_more_btn));
                        btn.set_enabled(cx, !self.loading);
                        btn.set_text(
                            cx,
                            if self.loading {
                                bilingual("Loading…", "加载中…")
                            } else {
                                bilingual("Load more threads", "加载更多线程")
                            },
                        );
                        more.draw_all(cx, scope);
                    } else {
                        list.item(cx, index, id!(Filler)).draw_all(cx, scope);
                    }
                }
            }
        }
        DrawStep::done()
    }
}

impl RoomThreadsPanelRef {
    pub fn show(&self, cx: &mut Cx, room: RoomNameId) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.show(cx, room);
        }
    }

    pub fn set_threads(
        &self,
        cx: &mut Cx,
        room: RoomNameId,
        threads: Vec<RoomThreadSummary>,
        prev_batch_token: Option<String>,
    ) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.set_threads(cx, room, threads, prev_batch_token);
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
    use matrix_sdk::ruma::{owned_event_id, owned_room_id};

    fn new_panel(cx: &mut Cx) -> RoomThreadsPanel {
        cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            vm.bx.captured_errors = Some(Vec::new());
            crate::app::register_widgets(vm);
            let value = script_eval!(vm, { mod.widgets.RoomThreadsPanel {} });
            let panel = RoomThreadsPanel::script_from_value(vm, value);
            assert!(
                vm.take_errors().is_empty(),
                "RoomThreadsPanel script_mod must instantiate with 0 errors"
            );
            panel
        })
    }

    fn draw_panel(panel: &mut RoomThreadsPanel, cx: &mut Cx) {
        use makepad_widgets::makepad_draw::cx_draw::CxDraw;
        cx.redraw_all();
        let pass = DrawPass::new(cx);
        pass.set_size(cx, dvec2(320.0, 640.0));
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
        cx2d.begin_root_turtle(dvec2(320.0, 640.0), Layout::flow_down());
        panel.draw_walk_all(
            &mut cx2d,
            &mut Scope::empty(),
            Walk {
                width: Size::Fixed(320.0),
                height: Size::Fixed(640.0),
                ..Walk::default()
            },
        );
        overlay.end(&mut cx2d);
        cx2d.end_pass_sized_turtle();
        list.end(&mut cx2d);
        cx2d.end_pass(&pass);
    }

    #[test]
    fn parses_bundled_matrix_thread_aggregation_json() {
        let json = r#"{
            "event_id": "$root1:example.org",
            "sender": "@alice:example.org",
            "origin_server_ts": 1700000000000,
            "content": { "msgtype": "m.text", "body": "Let's discuss Q4 roadmap" },
            "unsigned": {
                "m.relations": {
                    "m.thread": {
                        "count": 4,
                        "current_user_participated": true,
                        "latest_event": {
                            "sender": "@bob:example.org",
                            "origin_server_ts": 1700000500000,
                            "content": { "body": "Sounds good to me!" }
                        }
                    }
                }
            }
        }"#;
        let summary = parse_thread_summary_from_json(json).expect("valid thread summary");
        assert_eq!(summary.root_event_id.as_str(), "$root1:example.org");
        assert_eq!(summary.root_sender_name, "alice");
        assert_eq!(summary.root_body, "Let's discuss Q4 roadmap");
        assert_eq!(summary.reply_count, 4);
        assert_eq!(summary.participated, Some(true));
        assert_eq!(summary.latest_ts_ms, 1700000500000);
        assert_eq!(summary.latest_reply_line(), "bob: Sounds good to me!");
        assert_eq!(summary.formatted_reply_count(), "4 replies");

        // Encrypted bundled latest_event carries its event_id for decryption and preserves None when current_user_participated is omitted.
        let encrypted_json = r#"{
            "event_id": "$root_enc:example.org",
            "sender": "@alice:example.org",
            "origin_server_ts": 1700000000000,
            "content": { "msgtype": "m.text", "body": "Encrypted thread root" },
            "unsigned": {
                "m.relations": {
                    "m.thread": {
                        "count": 2,
                        "latest_event": {
                            "type": "m.room.encrypted",
                            "event_id": "$enc_reply:example.org",
                            "sender": "@bob:example.org",
                            "origin_server_ts": 1700000600000,
                            "content": { "algorithm": "m.megolm.v1.aes-sha2", "ciphertext": "..." }
                        }
                    }
                }
            }
        }"#;
        let (enc_summary, enc_id) =
            parse_thread_summary_and_encrypted_latest(encrypted_json).expect("valid e2ee summary");
        assert_eq!(enc_summary.participated, None);
        assert_eq!(enc_summary.latest_reply_body, None);
        assert_eq!(
            enc_id.as_deref().map(|id| id.as_str()),
            Some("$enc_reply:example.org")
        );
        let (sender, body) = extract_reply_preview_from_event_json(
            r#"{"sender":"@bob:example.org","content":{"body":"Decrypted reply text"}}"#,
        );
        assert_eq!(sender.as_deref(), Some("bob"));
        assert_eq!(body.as_deref(), Some("Decrypted reply text"));
    }

    #[test]
    fn threads_panel_filters_and_emits_selected_thread_action() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut panel = new_panel(&mut cx);
        let room = RoomNameId::new(
            matrix_sdk::RoomDisplayName::Named("Design".into()),
            owned_room_id!("!design:example.org"),
        );
        let root_a = owned_event_id!("$threadA");
        let root_b = owned_event_id!("$threadB");
        let root_c = owned_event_id!("$threadC");
        panel.set_threads(
            &mut cx,
            room.clone(),
            vec![
                RoomThreadSummary {
                    root_event_id: root_a.clone(),
                    root_sender_id: None,
                    root_sender_name: "alice".into(),
                    root_body: "API design".into(),
                    reply_count: 3,
                    latest_reply_sender: Some("bob".into()),
                    latest_reply_body: Some("LGTM".into()),
                    latest_ts_ms: 1700000500000,
                    participated: Some(true),
                },
                RoomThreadSummary {
                    root_event_id: root_b.clone(),
                    root_sender_id: None,
                    root_sender_name: "carol".into(),
                    root_body: "Release notes".into(),
                    reply_count: 1,
                    latest_reply_sender: None,
                    latest_reply_body: None,
                    latest_ts_ms: 1700000100000,
                    participated: Some(false),
                },
                RoomThreadSummary {
                    root_event_id: root_c.clone(),
                    root_sender_id: None,
                    root_sender_name: "dave".into(),
                    root_body: "Server omitted flag".into(),
                    reply_count: 2,
                    latest_reply_sender: None,
                    latest_reply_body: None,
                    latest_ts_ms: 1700000200000,
                    participated: None,
                },
            ],
            Some("tok-next".into()),
        );
        assert_eq!(panel.visible_threads().len(), 3);
        draw_panel(&mut panel, &mut cx);

        panel.fetched_filter = Some(ThreadFilter::Participated);
        panel.set_filter(&mut cx, ThreadFilter::Participated);
        assert_eq!(panel.filter(), ThreadFilter::Participated);
        let visible_ids: Vec<_> = panel
            .visible_threads()
            .into_iter()
            .map(|t| t.root_event_id.clone())
            .collect();
        assert_eq!(visible_ids, vec![root_a.clone(), root_c]);
        draw_panel(&mut panel, &mut cx);

        let emitted = cx.capture_actions(|cx| panel.open_thread(cx, root_a.clone()));
        assert!(emitted.iter().any(|a| matches!(
            a.as_widget_action().cast::<RoomThreadsPanelAction>(),
            RoomThreadsPanelAction::OpenThread(SelectedRoom::Thread {
                room_name_id,
                thread_root_event_id,
            }) if room_name_id.room_id() == room.room_id() && thread_root_event_id == root_a
        )));
        assert!(emitted.iter().any(|a| matches!(
            a.as_widget_action().cast::<RoomsListAction>(),
            RoomsListAction::Selected(SelectedRoom::Thread {
                room_name_id,
                thread_root_event_id,
            }) if room_name_id.room_id() == room.room_id() && thread_root_event_id == root_a
        )));
        cx.with_vm(|vm| assert!(vm.take_errors().is_empty()));
    }
}
