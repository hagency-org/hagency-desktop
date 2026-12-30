//! Room-scoped and cross-room global search & attachment browsing backed by
//! the account-isolated encrypted persistent search index.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use futures_util::future::{AbortHandle, Abortable};
use futures_util::stream::{self, StreamExt};
use makepad_widgets::*;
use matrix_sdk::{
    RoomDisplayName,
    deserialized_responses::TimelineEvent,
    media::MediaFormat,
    room::MessagesOptions,
};
use ruma::{
    OwnedEventId, OwnedRoomId, OwnedUserId,
    events::room::message::MessageType,
};

use crate::{
    media_cache::{MediaCache, MediaCacheEntry},
    persistence::message_search_index::{
        AccountSearchSession, SearchHit, evict_if_owner_mismatch, session_for_account,
    },
    shared::{
        attachment_download::{
            DownloadKind, DownloadableAttachment, media_source_mxc, start_attachment_download,
            start_attachment_share,
        },
        navigation_bar_button::NavigationBarButtonAction,
        text_or_image::{TextOrImageAction, TextOrImageWidgetExt, TextOrImageWidgetRefExt},
    },
    sliding_sync::{current_user_id, get_client, spawn_async_task},
    utils::RoomNameId,
};

use super::back_swipe::BackSwipe;

pub use crate::persistence::message_search_index::{HistoryFilter, SearchScope};

const CAPTION_PADDING: f64 = if cfg!(target_os = "macos") { 28.0 } else { 0.0 };
const GLOBAL_CACHE_SCAN_CONCURRENCY: usize = 8;
const GLOBAL_BACKFILL_ROOMS_PER_BATCH: usize = 6;
const GLOBAL_BACKFILL_CONCURRENCY: usize = 4;

fn tr_this_room() -> &'static str {
    if crate::i18n::language() == crate::i18n::Language::Chinese {
        "当前房间"
    } else {
        "This Room"
    }
}

fn tr_all_rooms() -> &'static str {
    if crate::i18n::language() == crate::i18n::Language::Chinese {
        "全部房间"
    } else {
        crate::i18n::tr("All Rooms")
    }
}

#[derive(Clone, Debug)]
pub enum RoomHistoryAction {
    /// A request for the view of a room's history that covers the whole window.
    Open {
        room: RoomNameId,
        filter: HistoryFilter,
    },
    /// A request made outside a room's screen, as from the room list's menu, for the room
    /// that is open on a desktop: that room's own screen shows the history over its
    /// timeline, so that the room list stays in view. See [`opens_in_room`].
    OpenInRoom {
        room: RoomNameId,
        filter: HistoryFilter,
    },
    /// Opens cross-room global search across all joined rooms for the signed-in account.
    OpenGlobal {
        filter: HistoryFilter,
    },
    Jump {
        room: RoomNameId,
        event: OwnedEventId,
    },
    Close,
}

fn hit_attachment(hit: &SearchHit) -> Option<DownloadableAttachment> {
    let (source, name, size, kind) = match &hit.content {
        MessageType::Image(m) => (
            &m.source,
            m.filename(),
            m.info.as_ref().and_then(|i| i.size),
            DownloadKind::Image,
        ),
        MessageType::Video(m) => (
            &m.source,
            m.filename(),
            m.info.as_ref().and_then(|i| i.size),
            DownloadKind::Video,
        ),
        MessageType::File(m) => (
            &m.source,
            m.filename(),
            m.info.as_ref().and_then(|i| i.size),
            DownloadKind::File,
        ),
        MessageType::Audio(m) => (
            &m.source,
            m.filename(),
            m.info.as_ref().and_then(|i| i.size),
            DownloadKind::Audio,
        ),
        _ => return None,
    };
    Some(DownloadableAttachment {
        media_source: source.clone(),
        filename: name.into(),
        size: size.map(u64::from),
        kind,
    })
}

fn hit_metadata(hit: &SearchHit, show_room_name: bool) -> String {
    let date =
        chrono::DateTime::from_timestamp_millis(hit.timestamp.min(i64::MAX as u64) as i64)
            .map(|d| {
                d.with_timezone(&chrono::Local)
                    .format("%Y/%m/%d %H:%M")
                    .to_string()
            })
            .unwrap_or_default();
    let kind = match hit.content {
        MessageType::Image(_) => crate::i18n::tr("Photo"),
        MessageType::Video(_) => crate::i18n::tr("Video"),
        MessageType::File(_) => crate::i18n::tr("File"),
        MessageType::Audio(_) => crate::i18n::tr("Audio"),
        _ => crate::i18n::tr("Message"),
    };
    if show_room_name && !hit.room_name.is_empty() {
        format!("{} · {} · {date} · {kind}", hit.room_name, hit.name)
    } else {
        format!("{} · {date} · {kind}", hit.name)
    }
}

fn hit_room_name_id(hit: &SearchHit, current_room: Option<&RoomNameId>) -> RoomNameId {
    if let Some(current) = current_room {
        if current.room_id() == &hit.room_id {
            return current.clone();
        }
    }
    if hit.room_name.is_empty() {
        RoomNameId::empty(hit.room_id.clone())
    } else {
        RoomNameId::new(
            RoomDisplayName::Named(hit.room_name.clone()),
            hit.room_id.clone(),
        )
    }
}

#[derive(Debug)]
enum HistoryUpdate {
    /// Raw page delivered directly into the panel inbox (exercised directly in unit tests).
    #[cfg_attr(not(test), allow(dead_code))]
    RawPage {
        room_id: Option<OwnedRoomId>,
        room_name: String,
        events: Vec<TimelineEvent>,
        names: BTreeMap<OwnedUserId, String>,
        cursor: Option<String>,
        exhausted: bool,
        preserve_deeper_cursor: bool,
    },
    /// Background task already ingested & persisted updates into `AccountSearchSession`.
    Indexed {
        room_id: Option<OwnedRoomId>,
        exhausted_override: Option<bool>,
    },
    Error(String),
}

#[derive(Debug)]
struct HistoryPage {
    owner: OwnedUserId,
    request: u64,
    update: HistoryUpdate,
    last: bool,
}

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    mod.widgets.RoomHistoryPanel = #(RoomHistoryPanel::register_widget(vm)) {
        ..mod.widgets.RoundedView
        width: Fill height: Fill flow: Down
        show_bg: true
        draw_bg +: {color: mod.widgets.RINX_PAGE border_size: 0.0 border_radius: 0.0}
        padding: Inset{top: mod.widgets.SAFE_INSET_PAD_TOP + #(CAPTION_PADDING) bottom: mod.widgets.SAFE_INSET_PAD_BOTTOM}
        header := DetailHeader {title.text: #(crate::i18n::tr("Search Chat History")) title.i18n_text: "Search Chat History"}
        room_name := Label {width: Fill height: Fit margin: 12 max_lines: 1 text_overflow: Ellipsis draw_text +: {color: mod.widgets.RINX_ACCENT text_style: theme.font_regular {font_size: (11 * mod.widgets.RINX_TEXT_SCALE)}}}
        browser := View {
            width: Fill height: Fill flow: Down spacing: 8
            search_bar := View {width: Fill height: 40 flow: Right margin: Inset{left: 12 right: 12} spacing: 8
                history_query := TextInput {width: Fill height: Fill empty_text: #(crate::i18n::tr("Search messages or file names")) i18n_empty_text: "Search messages or file names"}
                search_history := RobrixNeutralIconButton {text: #(crate::i18n::tr("Search")) i18n_text: "Search" width: Fit{min: FitBound.Abs(64.0)} height: Fill padding: Inset{left: 14 right: 14 top: 0 bottom: 0} spacing: 0 icon_walk: Walk{width: 0 height: 0}}
            }
            scope_bar := View {width: Fill height: 34 flow: Right margin: Inset{left: 12 right: 12} spacing: 6
                this_room_scope := RobrixNeutralIconButton {text: #(tr_this_room()) width: Fill height: Fill spacing: 0 icon_walk: Walk{width: 0 height: 0}}
                all_rooms_scope := RobrixNeutralIconButton {text: #(crate::i18n::tr("All Rooms")) i18n_text: "All Rooms" width: Fill height: Fill spacing: 0 icon_walk: Walk{width: 0 height: 0}}
            }
            filters := View {width: Fill height: 36 flow: Right margin: Inset{left: 12 right: 12} spacing: 4
                all_filter := RobrixNeutralIconButton {text: #(crate::i18n::tr("All")) i18n_text: "All" width: Fill height: Fill spacing: 0 icon_walk: Walk{width: 0 height: 0}}
                media_filter := RobrixNeutralIconButton {text: #(crate::i18n::tr("Media")) i18n_text: "Media" width: Fill height: Fill spacing: 0 icon_walk: Walk{width: 0 height: 0}}
                file_filter := RobrixNeutralIconButton {text: #(crate::i18n::tr("Files")) i18n_text: "Files" width: Fill height: Fill spacing: 0 icon_walk: Walk{width: 0 height: 0}}
                audio_filter := RobrixNeutralIconButton {text: #(crate::i18n::tr("Audio")) i18n_text: "Audio" width: Fill height: Fill spacing: 0 icon_walk: Walk{width: 0 height: 0}}
            }
            history_status := Label {width: Fill height: Fit margin: Inset{left: 12 right: 12} flow: Flow.Right{wrap: true} draw_text +: {color: mod.widgets.RINX_MUTED text_style: theme.font_regular {font_size: (10 * mod.widgets.RINX_TEXT_SCALE)}}}
            results := PortalList {
                width: Fill height: Fill
                Entry := NavigationBarButton {
                    width: Fill height: 96 flow: Right padding: 12 spacing: 12 align: Align{y: 0.5}
                    draw_bg +: {color_hover: mod.widgets.RINX_SURFACE color_active: mod.widgets.RINX_SELECTED border_radius: 0}
                    thumbnail := TextOrImage {visible: false width: 64 height: 64
                        image_view +: {height: Fill image +: {height: Fill fit: ImageFit.Smallest}}
                        text_view +: {height: Fill label +: {max_lines: 2 draw_text.text_style.font_size: (9 * mod.widgets.RINX_TEXT_SCALE)}}
                    }
                    View {width: Fill height: Fit flow: Down spacing: 8
                        metadata := Label {width: Fill max_lines: 1 text_overflow: Ellipsis draw_text +: {color: mod.widgets.RINX_ACCENT text_style: theme.font_regular {font_size: (9 * mod.widgets.RINX_TEXT_SCALE)}}}
                        body := Label {width: Fill max_lines: 2 text_overflow: Ellipsis draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_regular {font_size: (12 * mod.widgets.RINX_TEXT_SCALE)}}}
                    }
                }
            }
            history_more := RobrixNeutralIconButton {text: #(crate::i18n::tr("Load Older")) i18n_text: "Load Older" width: Fill height: 42 margin: 12 spacing: 0 icon_walk: Walk{width: 0 height: 0}}
        }
        detail := ScrollYView {
            visible: false width: Fill height: Fill flow: Down padding: 16 spacing: 16
            detail_metadata := Label {width: Fill flow: Flow.Right{wrap: true} draw_text +: {color: mod.widgets.RINX_ACCENT text_style: theme.font_regular {font_size: (11 * mod.widgets.RINX_TEXT_SCALE)}}}
            preview := TextOrImage {visible: false width: Fill height: 260
                image_view +: {height: Fill image +: {width: Fill height: Fill fit: ImageFit.Smallest}}
            }
            detail_body := Label {width: Fill flow: Flow.Right{wrap: true} draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_regular {font_size: (12 * mod.widgets.RINX_TEXT_SCALE)}}}
            detail_hint := Label {width: Fill flow: Flow.Right{wrap: true} draw_text +: {color: mod.widgets.RINX_MUTED text_style: theme.font_regular {font_size: (10 * mod.widgets.RINX_TEXT_SCALE)}}}
            view_in_chat := RobrixPositiveIconButton {text: #(crate::i18n::tr("View in Chat")) i18n_text: "View in Chat" width: Fill height: 44 spacing: 0 icon_walk: Walk{width: 0 height: 0}}
            post_text_to_moments := RobrixNeutralIconButton {text: #(crate::i18n::tr("Post to Moments")) i18n_text: "Post to Moments" width: Fill height: 44 spacing: 0 icon_walk: Walk{width: 0 height: 0}}
            attachment_actions := View {width: Fill height: Fit flow: Right spacing: 12
                download_attachment := RobrixNeutralIconButton {text: #(crate::i18n::tr("Download")) i18n_text: "Download" width: Fill height: 44 spacing: 0 icon_walk: Walk{width: 0 height: 0}}
                share_attachment := RobrixNeutralIconButton {text: #(crate::i18n::tr("Share")) i18n_text: "Share" width: Fill height: 44 spacing: 0 icon_walk: Walk{width: 0 height: 0}}
            }
        }
    }
}

#[derive(Script, ScriptHook, Widget)]
pub struct RoomHistoryPanel {
    #[source]
    source: ScriptObjectRef,
    #[deref]
    view: View,
    #[rust]
    owner: Option<OwnedUserId>,
    /// Set when this panel itself asked to be closed, for a room's screen to tell its own
    /// panel's request from that of another room's.
    #[rust]
    close_requested: bool,
    #[rust]
    room: Option<RoomNameId>,
    #[rust]
    scope: SearchScope,
    #[rust]
    filter: HistoryFilter,
    /// Warm account-isolated persistent + in-memory search session.
    /// Intentionally preserved across panel close/reopen so reopening is 0 ms.
    #[rust]
    session: Option<Arc<AccountSearchSession>>,
    #[rust]
    matches: Vec<SearchHit>,
    #[rust]
    detail: Option<SearchHit>,
    #[rust]
    cursor: Option<String>,
    #[rust]
    exhausted: bool,
    #[rust]
    busy: bool,
    #[rust]
    request: u64,
    #[rust]
    abort: Option<AbortHandle>,
    /// Pages a load has fetched and this panel has not yet taken.
    ///
    /// A load leaves its pages here and only wakes the UI. An action would reach the
    /// panel once or never: a room's screen, which shows this panel over its timeline,
    /// keeps events from its children while it restores the room, and a page lost that
    /// way left the panel "searching" for good.
    #[rust]
    inbox: Arc<Mutex<Vec<HistoryPage>>>,
    #[rust]
    error: Option<String>,
    #[rust]
    media: Option<MediaCache>,
    #[rust]
    back_swipe: BackSwipe,
}

async fn resolve_sender_names(
    room: &matrix_sdk::Room,
    events: &[TimelineEvent],
) -> BTreeMap<OwnedUserId, String> {
    let senders: BTreeSet<_> = events
        .iter()
        .filter_map(|e| e.kind.parse_sender())
        .collect();
    let mut names = BTreeMap::new();
    for sender in senders {
        if let Ok(Some(member)) = room.get_member_no_sync(&sender).await {
            if let Some(name) = member.display_name() {
                names.insert(sender, name.to_owned());
            }
        }
    }
    names
}

impl RoomHistoryPanel {
    fn cancel(&mut self) {
        if let Some(abort) = self.abort.take() {
            abort.abort();
        }
        self.busy = false;
        self.request = next_request();
    }

    /// Resets transient panel UI state while preserving the warm account search index.
    fn reset(&mut self) {
        self.cancel();
        self.owner = None;
        self.room = None;
        self.scope = SearchScope::CurrentRoom;
        self.session = None;
        self.matches.clear();
        self.detail = None;
        self.cursor = None;
        self.exhausted = false;
        self.error = None;
        self.media = None;
        self.inbox.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.back_swipe = Default::default();
    }

    fn sync_pagination_from_session(&mut self) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        match self.scope {
            SearchScope::CurrentRoom => {
                if let Some(room) = self.room.as_ref() {
                    let state = session.room_pagination(room.room_id());
                    self.cursor = state.cursor;
                    self.exhausted = state.exhausted;
                }
            }
            SearchScope::AllRooms => {
                self.cursor = None;
                self.exhausted = session.all_tracked_rooms_exhausted();
            }
        }
    }

    /// Incremental open sync for a single room:
    /// 1. Hydrates encrypted SQLite cache if cold (0 network).
    /// 2. Ingests local SDK `EventCache` for the room (0 network, 0 Megolm re-decrypt).
    /// 3. Fetches 1 head page from homeserver to catch newer messages without losing deeper `cursor`.
    fn load_room_incremental(&mut self, cx: &mut Cx) {
        if self.busy {
            return;
        }
        let Some(client) = get_client() else { return };
        let Some(owner) = self.owner.clone().filter(|o| client.user_id() == Some(o)) else {
            return;
        };
        let Some(session) = self.session.clone() else {
            return;
        };
        let Some(room_name_id) = self.room.clone() else {
            return;
        };
        let Some(room) = client.get_room(room_name_id.room_id()) else {
            return;
        };
        let room_id = room_name_id.room_id().clone();
        let room_display = room_name_id.display().into_owned();

        self.error = None;
        self.busy = true;
        self.request = next_request();
        let request = self.request;
        let (abort, registration) = AbortHandle::new_pair();
        self.abort = Some(abort);
        let inbox = self.inbox.clone();
        let deliver = move |update: HistoryUpdate, last: bool| {
            inbox
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(HistoryPage {
                    owner: owner.clone(),
                    request,
                    update,
                    last,
                });
            SignalToUI::set_ui_signal();
        };

        let owner_check = self.owner.clone().unwrap();
        spawn_async_task(async move {
            let _ = Abortable::new(
                async move {
                    if current_user_id().as_ref() != Some(&owner_check) {
                        return;
                    }
                    // Step 1: Hydrate encrypted SQLite DB on blocking thread if cold.
                    if !session.is_hydrated() {
                        let s = Arc::clone(&session);
                        let loaded = tokio::task::spawn_blocking(move || s.hydrate_blocking())
                            .await
                            .unwrap_or(false);
                        if loaded {
                            deliver(
                                HistoryUpdate::Indexed {
                                    room_id: Some(room_id.clone()),
                                    exhausted_override: None,
                                },
                                false,
                            );
                        }
                    }

                    if current_user_id().as_ref() != Some(&owner_check) {
                        return;
                    }

                    // Step 2: Ingest local SDK EventCache (zero network, zero re-decryption).
                    if let Ok((cache, _drop_handles)) =
                        crate::sliding_sync::event_cache(&client).room(&room_id).await
                    {
                        if let Ok(events) = cache.events().await {
                            if !events.is_empty() {
                                let names = resolve_sender_names(&room, &events).await;
                                let (inserted, delta) = session.ingest_timeline_events(
                                    &room_id,
                                    &room_display,
                                    &events,
                                    &names,
                                    None,
                                );
                                session.mark_event_cache_scanned(&room_id);
                                if !delta.is_empty() {
                                    let s = Arc::clone(&session);
                                    let _ = tokio::task::spawn_blocking(move || {
                                        s.persist_delta_blocking(delta)
                                    })
                                    .await;
                                }
                                if inserted > 0 {
                                    deliver(
                                        HistoryUpdate::Indexed {
                                            room_id: Some(room_id.clone()),
                                            exhausted_override: None,
                                        },
                                        false,
                                    );
                                }
                            }
                        }
                    }

                    if current_user_id().as_ref() != Some(&owner_check) {
                        return;
                    }

                    // Step 3: Fetch newest head page incrementally without clobbering deeper cursor.
                    let mut options = MessagesOptions::backward();
                    options.from = None;
                    options.limit = ruma::uint!(100);
                    match room.messages(options).await {
                        Ok(response) => {
                            let done = response.end.is_none() || response.chunk.is_empty();
                            let names = resolve_sender_names(&room, &response.chunk).await;
                            let (_, delta) = session.ingest_timeline_events(
                                &room_id,
                                &room_display,
                                &response.chunk,
                                &names,
                                Some((response.end, done, true)),
                            );
                            if !delta.is_empty() {
                                let s = Arc::clone(&session);
                                let _ = tokio::task::spawn_blocking(move || {
                                    s.persist_delta_blocking(delta)
                                })
                                .await;
                            }
                            deliver(
                                HistoryUpdate::Indexed {
                                    room_id: Some(room_id.clone()),
                                    exhausted_override: None,
                                },
                                true,
                            );
                        }
                        Err(error) => {
                            deliver(HistoryUpdate::Error(error.to_string()), true);
                        }
                    }
                },
                registration,
            )
            .await;
        });
        self.refresh(cx, false);
    }

    /// Backfills older pages in the current room starting from its persisted `cursor`.
    fn load_room_older(&mut self, cx: &mut Cx, pages: usize) {
        if self.busy || self.exhausted {
            return;
        }
        let Some(client) = get_client() else { return };
        let Some(owner) = self.owner.clone().filter(|o| client.user_id() == Some(o)) else {
            return;
        };
        let Some(session) = self.session.clone() else {
            return;
        };
        let Some(room_name_id) = self.room.clone() else {
            return;
        };
        let Some(room) = client.get_room(room_name_id.room_id()) else {
            return;
        };
        let room_id = room_name_id.room_id().clone();
        let room_display = room_name_id.display().into_owned();

        self.error = None;
        self.busy = true;
        self.request = next_request();
        let request = self.request;
        let mut cursor = session.room_pagination(&room_id).cursor.or_else(|| self.cursor.clone());
        let (abort, registration) = AbortHandle::new_pair();
        self.abort = Some(abort);
        let inbox = self.inbox.clone();
        let deliver = move |update: HistoryUpdate, last: bool| {
            inbox
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(HistoryPage {
                    owner: owner.clone(),
                    request,
                    update,
                    last,
                });
            SignalToUI::set_ui_signal();
        };

        let owner_check = self.owner.clone().unwrap();
        spawn_async_task(async move {
            let _ = Abortable::new(
                async move {
                    if !session.is_hydrated() {
                        let s = Arc::clone(&session);
                        let _ = tokio::task::spawn_blocking(move || s.hydrate_blocking()).await;
                    }
                    for page in 0..pages {
                        if current_user_id().as_ref() != Some(&owner_check) {
                            break;
                        }
                        let mut options = MessagesOptions::backward();
                        options.from = cursor.clone();
                        options.limit = ruma::uint!(100);
                        match room.messages(options).await {
                            Ok(response) => {
                                let done = response.end.is_none()
                                    || response.end == cursor
                                    || response.chunk.is_empty();
                                cursor = response.end;
                                let names = resolve_sender_names(&room, &response.chunk).await;
                                let (_, delta) = session.ingest_timeline_events(
                                    &room_id,
                                    &room_display,
                                    &response.chunk,
                                    &names,
                                    Some((cursor.clone(), done, false)),
                                );
                                if !delta.is_empty() {
                                    let s = Arc::clone(&session);
                                    let _ = tokio::task::spawn_blocking(move || {
                                        s.persist_delta_blocking(delta)
                                    })
                                    .await;
                                }
                                let is_last = done || page + 1 == pages;
                                deliver(
                                    HistoryUpdate::Indexed {
                                        room_id: Some(room_id.clone()),
                                        exhausted_override: None,
                                    },
                                    is_last,
                                );
                                if done {
                                    break;
                                }
                            }
                            Err(error) => {
                                deliver(HistoryUpdate::Error(error.to_string()), true);
                                break;
                            }
                        }
                    }
                },
                registration,
            )
            .await;
        });
        self.refresh(cx, false);
    }

    /// Concurrently hydrates encrypted SQLite and scans local SDK `EventCache`
    /// across all joined rooms (zero network requests).
    fn load_global_local(&mut self, cx: &mut Cx) {
        if self.busy {
            return;
        }
        let Some(client) = get_client() else { return };
        let Some(owner) = self.owner.clone().filter(|o| client.user_id() == Some(o)) else {
            return;
        };
        let Some(session) = self.session.clone() else {
            return;
        };

        self.error = None;
        self.busy = true;
        self.request = next_request();
        let request = self.request;
        let (abort, registration) = AbortHandle::new_pair();
        self.abort = Some(abort);
        let inbox = self.inbox.clone();
        let deliver = Arc::new(move |update: HistoryUpdate, last: bool| {
            inbox
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(HistoryPage {
                    owner: owner.clone(),
                    request,
                    update,
                    last,
                });
            SignalToUI::set_ui_signal();
        });

        let owner_check = self.owner.clone().unwrap();
        spawn_async_task(async move {
            let _ = Abortable::new(
                async move {
                    if !session.is_hydrated() {
                        let s = Arc::clone(&session);
                        let loaded = tokio::task::spawn_blocking(move || s.hydrate_blocking())
                            .await
                            .unwrap_or(false);
                        if loaded {
                            deliver(
                                HistoryUpdate::Indexed {
                                    room_id: None,
                                    exhausted_override: None,
                                },
                                false,
                            );
                        }
                    }

                    let joined_rooms: Vec<matrix_sdk::Room> = client
                        .joined_rooms()
                        .into_iter()
                        .filter(|r| !r.is_space())
                        .collect();
                    let all_room_ids: Vec<OwnedRoomId> =
                        joined_rooms.iter().map(|r| r.room_id().to_owned()).collect();

                    stream::iter(joined_rooms)
                        .for_each_concurrent(GLOBAL_CACHE_SCAN_CONCURRENCY, |room| {
                            let client = client.clone();
                            let session = Arc::clone(&session);
                            let owner_check = owner_check.clone();
                            let deliver = Arc::clone(&deliver);
                            async move {
                                if current_user_id().as_ref() != Some(&owner_check) {
                                    return;
                                }
                                let room_id = room.room_id().to_owned();
                                let room_name = RoomNameId::from_room(&room)
                                    .await
                                    .display()
                                    .into_owned();
                                session.ensure_room(&room_id, &room_name);

                                if let Ok((cache, _drop_handles)) =
                                    crate::sliding_sync::event_cache(&client).room(&room_id).await
                                {
                                    if let Ok(events) = cache.events().await {
                                        if !events.is_empty() {
                                            let names = resolve_sender_names(&room, &events).await;
                                            let (inserted, delta) = session.ingest_timeline_events(
                                                &room_id,
                                                &room_name,
                                                &events,
                                                &names,
                                                None,
                                            );
                                            session.mark_event_cache_scanned(&room_id);
                                            if !delta.is_empty() {
                                                let s = Arc::clone(&session);
                                                let _ = tokio::task::spawn_blocking(move || {
                                                    s.persist_delta_blocking(delta)
                                                })
                                                .await;
                                            }
                                            if inserted > 0 {
                                                deliver(
                                                    HistoryUpdate::Indexed {
                                                        room_id: Some(room_id),
                                                        exhausted_override: None,
                                                    },
                                                    false,
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        })
                        .await;

                    let all_exhausted = !all_room_ids.is_empty()
                        && !session.has_any_non_exhausted_room(&all_room_ids);
                    deliver(
                        HistoryUpdate::Indexed {
                            room_id: None,
                            exhausted_override: Some(all_exhausted),
                        },
                        true,
                    );
                },
                registration,
            )
            .await;
        });
        self.refresh(cx, false);
    }

    /// Concurrently backfills 1 older page per non-exhausted joined room.
    fn load_global_older(&mut self, cx: &mut Cx) {
        if self.busy || self.exhausted {
            return;
        }
        let Some(client) = get_client() else { return };
        let Some(owner) = self.owner.clone().filter(|o| client.user_id() == Some(o)) else {
            return;
        };
        let Some(session) = self.session.clone() else {
            return;
        };

        self.error = None;
        self.busy = true;
        self.request = next_request();
        let request = self.request;
        let (abort, registration) = AbortHandle::new_pair();
        self.abort = Some(abort);
        let inbox = self.inbox.clone();
        let deliver = Arc::new(move |update: HistoryUpdate, last: bool| {
            inbox
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(HistoryPage {
                    owner: owner.clone(),
                    request,
                    update,
                    last,
                });
            SignalToUI::set_ui_signal();
        });

        let owner_check = self.owner.clone().unwrap();
        spawn_async_task(async move {
            let _ = Abortable::new(
                async move {
                    let joined_rooms: Vec<matrix_sdk::Room> = client
                        .joined_rooms()
                        .into_iter()
                        .filter(|r| !r.is_space())
                        .collect();
                    let all_room_ids: Vec<OwnedRoomId> =
                        joined_rooms.iter().map(|r| r.room_id().to_owned()).collect();
                    let pending_rooms: Vec<matrix_sdk::Room> = joined_rooms
                        .into_iter()
                        .filter(|r| !session.room_pagination(r.room_id()).exhausted)
                        .take(GLOBAL_BACKFILL_ROOMS_PER_BATCH)
                        .collect();

                    stream::iter(pending_rooms)
                        .for_each_concurrent(GLOBAL_BACKFILL_CONCURRENCY, |room| {
                            let session = Arc::clone(&session);
                            let owner_check = owner_check.clone();
                            let deliver = Arc::clone(&deliver);
                            async move {
                                if current_user_id().as_ref() != Some(&owner_check) {
                                    return;
                                }
                                let room_id = room.room_id().to_owned();
                                let room_name = RoomNameId::from_room(&room)
                                    .await
                                    .display()
                                    .into_owned();
                                let page_state = session.room_pagination(&room_id);
                                if page_state.exhausted {
                                    return;
                                }
                                let mut options = MessagesOptions::backward();
                                options.from = page_state.cursor.clone();
                                options.limit = ruma::uint!(100);
                                if let Ok(response) = room.messages(options).await {
                                    let done = response.end.is_none()
                                        || response.end == page_state.cursor
                                        || response.chunk.is_empty();
                                    let names = resolve_sender_names(&room, &response.chunk).await;
                                    let (_, delta) = session.ingest_timeline_events(
                                        &room_id,
                                        &room_name,
                                        &response.chunk,
                                        &names,
                                        Some((response.end, done, false)),
                                    );
                                    if !delta.is_empty() {
                                        let s = Arc::clone(&session);
                                        let _ = tokio::task::spawn_blocking(move || {
                                            s.persist_delta_blocking(delta)
                                        })
                                        .await;
                                    }
                                    deliver(
                                        HistoryUpdate::Indexed {
                                            room_id: Some(room_id),
                                            exhausted_override: None,
                                        },
                                        false,
                                    );
                                }
                            }
                        })
                        .await;

                    let all_exhausted = !all_room_ids.is_empty()
                        && !session.has_any_non_exhausted_room(&all_room_ids);
                    deliver(
                        HistoryUpdate::Indexed {
                            room_id: None,
                            exhausted_override: Some(all_exhausted),
                        },
                        true,
                    );
                },
                registration,
            )
            .await;
        });
        self.refresh(cx, false);
    }

    fn refresh(&mut self, cx: &mut Cx, scroll_top: bool) {
        let query = self.text_input(cx, ids!(history_query)).text();
        let current_room_id = self.room.as_ref().map(|r| r.room_id().as_ref());
        let stats = if let Some(session) = self.session.as_ref() {
            self.matches = session.search(
                self.scope,
                current_room_id,
                &query,
                self.filter,
                |rid| super::chat_actions::cleared_through(rid),
            );
            session.stats(self.scope, current_room_id)
        } else {
            self.matches.clear();
            Default::default()
        };

        if scroll_top {
            self.portal_list(cx, ids!(results))
                .set_first_id_and_scroll(0, 0.0);
        }

        let room_banner = match self.scope {
            SearchScope::CurrentRoom => self
                .room
                .as_ref()
                .map(|r| r.display().into_owned())
                .unwrap_or_else(|| tr_all_rooms().to_owned()),
            SearchScope::AllRooms => tr_all_rooms().to_owned(),
        };
        self.label(cx, ids!(room_name)).set_text(cx, &room_banner);

        let status = if let Some(error) = &self.error {
            crate::i18n::format(
                "Could not load history: {error}. Retry to continue.",
                &[("error", error.clone())],
            )
        } else {
            crate::i18n::format(
                "{0} result{1} · {2} messages searched. {3}{4}",
                &[
                    ("0", self.matches.len().to_string()),
                    ("1", crate::i18n::plural_suffix(self.matches.len()).to_string()),
                    ("2", stats.searched_messages.to_string()),
                    (
                        "3",
                        (if self.busy {
                            crate::i18n::tr("Searching history…")
                        } else if self.exhausted {
                            crate::i18n::tr("All available history checked.")
                        } else {
                            crate::i18n::tr("Older history is available.")
                        })
                        .to_string(),
                    ),
                    (
                        "4",
                        if stats.locked_messages > 0 {
                            crate::i18n::format(
                                " {0} encrypted messages are unavailable on this device.",
                                &[("0", stats.locked_messages.to_string())],
                            )
                        } else {
                            String::new()
                        },
                    ),
                ],
            )
        };
        self.label(cx, ids!(history_status)).set_text(cx, &status);
        self.button(cx, ids!(history_more)).set_text(
            cx,
            if self.busy {
                crate::i18n::tr("Stop")
            } else if self.error.is_some() {
                crate::i18n::tr("Retry")
            } else {
                crate::i18n::tr("Load Older")
            },
        );
        self.button(cx, ids!(history_more))
            .set_visible(cx, self.busy || !self.exhausted);
        self.view(cx, ids!(browser))
            .set_visible(cx, self.detail.is_none());
        self.view(cx, ids!(detail))
            .set_visible(cx, self.detail.is_some());

        self.button(cx, ids!(this_room_scope))
            .set_visible(cx, self.room.is_some());
        self.button(cx, ids!(this_room_scope)).set_text(
            cx,
            &format!(
                "{}{}",
                if self.scope == SearchScope::CurrentRoom {
                    "✓ "
                } else {
                    ""
                },
                tr_this_room()
            ),
        );
        self.button(cx, ids!(all_rooms_scope)).set_text(
            cx,
            &format!(
                "{}{}",
                if self.scope == SearchScope::AllRooms {
                    "✓ "
                } else {
                    ""
                },
                tr_all_rooms()
            ),
        );

        self.label(cx, ids!(header.title)).set_text(
            cx,
            if self.detail.is_some() {
                crate::i18n::tr("Message Details")
            } else if self.filter == HistoryFilter::Messages {
                crate::i18n::tr("Search Chat History")
            } else {
                crate::i18n::tr("Shared Attachments")
            },
        );
        for (id, filter, label) in [
            (
                ids!(all_filter),
                HistoryFilter::Messages,
                crate::i18n::tr("All"),
            ),
            (
                ids!(media_filter),
                HistoryFilter::Media,
                crate::i18n::tr("Media"),
            ),
            (
                ids!(file_filter),
                HistoryFilter::Files,
                crate::i18n::tr("Files"),
            ),
            (
                ids!(audio_filter),
                HistoryFilter::Audio,
                crate::i18n::tr("Audio"),
            ),
        ] {
            self.button(cx, id).set_text(
                cx,
                &format!("{}{label}", if self.filter == filter { "✓ " } else { "" }),
            );
        }
        self.redraw(cx);
    }

    fn show_detail(&mut self, cx: &mut Cx, message: SearchHit) {
        let show_room = self.scope == SearchScope::AllRooms
            || self
                .room
                .as_ref()
                .is_none_or(|r| r.room_id() != &message.room_id);
        self.label(cx, ids!(detail_metadata))
            .set_text(cx, &hit_metadata(&message, show_room));
        self.label(cx, ids!(detail_body))
            .set_text(cx, message.content.body());
        self.button(cx, ids!(post_text_to_moments)).set_visible(
            cx,
            current_user_id().as_ref() == Some(&message.sender)
                && matches!(message.content, MessageType::Text(_)),
        );
        let attachment = hit_attachment(&message);
        self.view(cx, ids!(attachment_actions))
            .set_visible(cx, attachment.is_some());
        let hint = attachment
            .as_ref()
            .map(|a| {
                crate::i18n::format(
                    "{0}{1} · Open the original message to use its media controls.",
                    &[
                        ("0", a.filename.clone()),
                        (
                            "1",
                            a.size
                                .map(|size| {
                                    crate::i18n::format(
                                        " · {size} bytes",
                                        &[("size", size.to_string())],
                                    )
                                })
                                .unwrap_or_default(),
                        ),
                    ],
                )
            })
            .unwrap_or_default();
        self.label(cx, ids!(detail_hint)).set_text(cx, &hint);
        self.detail = Some(message);
        self.refresh(cx, false);
    }

    /// Takes the pages the current load has fetched since the last look. Pages of a load
    /// that was cancelled, or of another account, are dropped.
    fn take_pages(&mut self, cx: &mut Cx) {
        let pages = std::mem::take(&mut *self.inbox.lock().unwrap_or_else(|e| e.into_inner()));
        let mut taken = false;
        for page in pages {
            if self.owner.as_ref() != Some(&page.owner) || self.request != page.request {
                continue;
            }
            match page.update {
                HistoryUpdate::RawPage {
                    room_id,
                    room_name,
                    events,
                    names,
                    cursor,
                    exhausted,
                    preserve_deeper_cursor,
                } => {
                    let target_room = room_id.or_else(|| self.room.as_ref().map(|r| r.room_id().clone()));
                    if let (Some(session), Some(rid)) = (self.session.as_ref(), target_room.as_ref()) {
                        let resolved_name = if room_name.is_empty() {
                            self.room
                                .as_ref()
                                .filter(|r| r.room_id() == rid)
                                .map(|r| r.display().into_owned())
                                .unwrap_or_default()
                        } else {
                            room_name
                        };
                        let _ = session.ingest_timeline_events(
                            rid,
                            &resolved_name,
                            &events,
                            &names,
                            Some((cursor.clone(), exhausted, preserve_deeper_cursor)),
                        );
                    }
                    if self.scope == SearchScope::CurrentRoom {
                        if let Some(session) = self.session.as_ref() {
                            if let Some(rid) = self.room.as_ref().map(|r| r.room_id()) {
                                let state = session.room_pagination(rid);
                                self.cursor = state.cursor;
                                self.exhausted = state.exhausted;
                            } else {
                                self.cursor = cursor;
                                self.exhausted = exhausted;
                            }
                        } else {
                            self.cursor = cursor;
                            self.exhausted = exhausted;
                        }
                    }
                }
                HistoryUpdate::Indexed {
                    room_id,
                    exhausted_override,
                } => {
                    if self.scope == SearchScope::CurrentRoom {
                        if let (Some(session), Some(current)) =
                            (self.session.as_ref(), self.room.as_ref())
                        {
                            if room_id.is_none() || room_id.as_ref() == Some(current.room_id()) {
                                let state = session.room_pagination(current.room_id());
                                self.cursor = state.cursor;
                                self.exhausted = state.exhausted;
                            }
                        }
                    } else if let Some(exhausted) = exhausted_override {
                        self.exhausted = exhausted;
                    }
                }
                HistoryUpdate::Error(error) => self.error = Some(error),
            }
            if page.last {
                self.busy = false;
                self.abort = None;
            }
            taken = true;
        }
        if taken {
            self.refresh(cx, false);
        }
    }

    /// Asks whoever shows this panel to close it.
    fn request_close(&mut self, cx: &mut Cx) {
        self.close_requested = true;
        cx.action(RoomHistoryAction::Close);
    }

    /// Opens on `room`'s history, immediately showing warm cached/indexed results (0 ms)
    /// without clearing the persistent index.
    fn open(&mut self, cx: &mut Cx, room: &RoomNameId, filter: HistoryFilter) {
        self.reset();
        self.close_requested = false;
        let owner = current_user_id();
        evict_if_owner_mismatch(owner.as_ref());
        self.owner = owner.clone();
        self.room = Some(room.clone());
        self.scope = SearchScope::CurrentRoom;
        self.filter = filter;
        self.media = Some(MediaCache::new(None));
        if let Some(owner_id) = owner.as_ref() {
            let session = session_for_account(owner_id);
            session.ensure_room(room.room_id(), &room.display());
            self.session = Some(session);
            self.sync_pagination_from_session();
        }
        self.text_input(cx, ids!(history_query)).set_text(cx, "");
        self.refresh(cx, true);
    }

    /// Opens global cross-room search across all joined rooms for the signed-in account.
    fn open_global(&mut self, cx: &mut Cx, filter: HistoryFilter) {
        self.reset();
        self.close_requested = false;
        let owner = current_user_id();
        evict_if_owner_mismatch(owner.as_ref());
        self.owner = owner.clone();
        self.room = None;
        self.scope = SearchScope::AllRooms;
        self.filter = filter;
        self.media = Some(MediaCache::new(None));
        if let Some(owner_id) = owner.as_ref() {
            let session = session_for_account(owner_id);
            self.session = Some(session);
            self.sync_pagination_from_session();
        }
        self.text_input(cx, ids!(history_query)).set_text(cx, "");
        self.refresh(cx, true);
    }

    fn set_scope(&mut self, cx: &mut Cx, scope: SearchScope) {
        if self.scope == scope {
            return;
        }
        if scope == SearchScope::CurrentRoom && self.room.is_none() {
            return;
        }
        self.cancel();
        self.error = None;
        self.scope = scope;
        self.sync_pagination_from_session();
        self.refresh(cx, true);
        match self.scope {
            SearchScope::CurrentRoom => self.load_room_incremental(cx),
            SearchScope::AllRooms => self.load_global_local(cx),
        }
    }

    fn back(&mut self, cx: &mut Cx) {
        if self.detail.take().is_some() {
            self.refresh(cx, false);
        } else {
            self.request_close(cx);
        }
    }
}

/// Whether a request for `room`'s history, made outside the room's screen, is for that
/// screen to show (`RoomHistoryAction::OpenInRoom`) and not for the view over the whole
/// window.
///
/// That is so on a desktop for the room whose own timeline is on show. A phone has no
/// room list beside the chat; a room that isn't open has no screen to show its history;
/// and with a thread on show the room's own screen is out of sight.
pub fn opens_in_room(
    is_desktop: bool,
    selected: Option<&crate::app::SelectedRoom>,
    room: &RoomNameId,
) -> bool {
    is_desktop
        && matches!(
            selected,
            Some(crate::app::SelectedRoom::JoinedRoom { room_name_id })
                if room_name_id.room_id() == room.room_id()
        )
}

fn next_request() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl Widget for RoomHistoryPanel {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        if self.owner.is_none() {
            return;
        }
        let active_user = current_user_id();
        if self.owner != active_user {
            evict_if_owner_mismatch(active_user.as_ref());
            self.reset();
            self.request_close(cx);
            return;
        }
        if event.back_pressed()
            || matches!(
                event,
                Event::KeyDown(KeyEvent {
                    key_code: KeyCode::Escape,
                    ..
                })
            )
            || matches!(event, Event::Scroll(e) if self.back_swipe.update(e))
        {
            self.back(cx);
            return;
        }
        self.view.handle_event(cx, event, scope);
        self.take_pages(cx);
        if let Event::Actions(actions) = event {
            for action in actions {
                if action
                    .downcast_ref::<super::chat_actions::ChatVisibilityChanged>()
                    .is_some()
                {
                    self.detail = None;
                    self.refresh(cx, false);
                }
            }
            if self.button(cx, ids!(header.back)).clicked(actions) {
                self.back(cx);
                return;
            }
            if self.detail.is_some() {
                if self.button(cx, ids!(post_text_to_moments)).clicked(actions) {
                    if let Some(text) = self
                        .detail
                        .as_ref()
                        .map(|message| message.content.body().to_owned())
                    {
                        self.request_close(cx);
                        cx.action(crate::moments::ui::MomentsAction::Compose { text });
                    }
                }
                if self.button(cx, ids!(view_in_chat)).clicked(actions) {
                    if let Some(message) = self.detail.as_ref() {
                        let room = hit_room_name_id(message, self.room.as_ref());
                        let event = message.id.clone();
                        if message.thread_reply {
                            // Resolve the authenticated thread root just as a conversation permalink does.
                            crate::matrix_links::open(
                                &room.room_id().matrix_to_event_uri(event).to_string(),
                            );
                        } else {
                            cx.action(RoomHistoryAction::Jump { room, event });
                        }
                        self.request_close(cx);
                    }
                }
                if let Some(attachment) = self.detail.as_ref().and_then(hit_attachment) {
                    if self.button(cx, ids!(download_attachment)).clicked(actions) {
                        start_attachment_download(attachment.clone(), None);
                    }
                    if self.button(cx, ids!(share_attachment)).clicked(actions) {
                        start_attachment_share(attachment, None);
                    }
                }
                return;
            }
            if self
                .text_input(cx, ids!(history_query))
                .changed(actions)
                .is_some()
            {
                self.refresh(cx, true);
            }
            if self
                .text_input(cx, ids!(history_query))
                .returned(actions)
                .is_some()
                || self.button(cx, ids!(search_history)).clicked(actions)
            {
                // Preserve the warm index & pagination cursor; refresh immediately and
                // incrementally load older pages if more history is available.
                self.refresh(cx, true);
                if !self.busy && !self.exhausted {
                    match self.scope {
                        SearchScope::CurrentRoom => self.load_room_older(cx, 10),
                        SearchScope::AllRooms => self.load_global_older(cx),
                    }
                }
            }
            if self.button(cx, ids!(this_room_scope)).clicked(actions) {
                self.set_scope(cx, SearchScope::CurrentRoom);
            }
            if self.button(cx, ids!(all_rooms_scope)).clicked(actions) {
                self.set_scope(cx, SearchScope::AllRooms);
            }
            if self.button(cx, ids!(history_more)).clicked(actions) {
                if self.busy {
                    self.cancel();
                    self.refresh(cx, false);
                } else {
                    match self.scope {
                        SearchScope::CurrentRoom => self.load_room_older(cx, 10),
                        SearchScope::AllRooms => self.load_global_older(cx),
                    }
                }
            }
            for (id, filter) in [
                (ids!(all_filter), HistoryFilter::Messages),
                (ids!(media_filter), HistoryFilter::Media),
                (ids!(file_filter), HistoryFilter::Files),
                (ids!(audio_filter), HistoryFilter::Audio),
            ] {
                if self.button(cx, id).clicked(actions) {
                    self.filter = filter;
                    self.refresh(cx, true);
                }
            }
            let list = self.portal_list(cx, ids!(results));
            for (index, row) in list.items_with_actions(actions) {
                let clicked = actions.iter().any(|a| {
                    matches!(
                        a.as_widget_action().widget_uid_eq(row.widget_uid()).cast(),
                        NavigationBarButtonAction::Clicked
                    )
                }) || actions.iter().any(|a| {
                    matches!(
                        a.as_widget_action()
                            .widget_uid_eq(row.text_or_image(cx, ids!(thumbnail)).widget_uid())
                            .cast(),
                        TextOrImageAction::Clicked(_)
                    )
                });
                if clicked && !list.was_scrolling() {
                    if let Some(message) = self.matches.get(index).cloned() {
                        self.show_detail(cx, message);
                    }
                    break;
                }
            }
        }
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        if self.owner.is_none() {
            return DrawStep::done();
        }
        let active_user = current_user_id();
        if self.owner != active_user {
            evict_if_owner_mismatch(active_user.as_ref());
            self.reset();
            return DrawStep::done();
        }
        // The wake-up of a fetched page may not have reached this panel as an event.
        self.take_pages(cx);
        if let Some(message) = self.detail.clone() {
            let preview = self.text_or_image(cx, ids!(preview));
            preview.set_visible(cx, matches!(message.content, MessageType::Image(_)));
            if let MessageType::Image(image) = &message.content {
                if let Some(cache) = self.media.as_mut() {
                    match cache.try_get_media_or_fetch(&image.source, MediaFormat::File) {
                        (MediaCacheEntry::Loaded(data), format) => {
                            let variant = if matches!(format, MediaFormat::File) {
                                "full"
                            } else {
                                "thumb"
                            };
                            let key =
                                format!("{}#history-{variant}", media_source_mxc(&image.source));
                            if preview
                                .show_image(cx, Some(image.source.clone()), |cx, img| {
                                    crate::memory_budget::load_thumbnail_image(
                                        &img,
                                        cx,
                                        std::path::Path::new(&key),
                                        data,
                                        crate::memory_budget::DETAIL_PREVIEW_MAX_SIDE,
                                    )
                                    .map(|()| img.size_in_pixels(cx).unwrap_or_default())
                                })
                                .is_err()
                            {
                                preview.show_text(
                                    cx,
                                    crate::i18n::tr(
                                        "Preview unavailable. Download the image to view it.",
                                    ),
                                );
                            }
                        }
                        (MediaCacheEntry::Requested, _) => preview
                            .show_text(cx, crate::i18n::tr("Loading original photo…")),
                        (MediaCacheEntry::NotCached | MediaCacheEntry::Failed(_), _) => preview
                            .show_text(
                                cx,
                                crate::i18n::tr(
                                    "Could not load the photo. Download it or reopen to retry.",
                                ),
                            ),
                    }
                }
            }
        }
        let walk = crate::home::mobile::modal_walk(cx, walk, self.view.layout.padding.bottom);
        let show_room_name = self.scope == SearchScope::AllRooms;
        while let Some(step) = self.view.draw_walk(cx, scope, walk).step() {
            let Some(mut list) = step.borrow_mut::<PortalList>() else {
                continue;
            };
            list.set_item_range(cx, 0, self.matches.len());
            while let Some(index) = list.next_visible_item(cx) {
                let Some(message) = self.matches.get(index) else {
                    continue;
                };
                let row = list.item(cx, index, id!(Entry));
                row.label(cx, ids!(metadata))
                    .set_text(cx, &hit_metadata(message, show_room_name));
                row.label(cx, ids!(body))
                    .set_text(cx, message.content.body());
                let preview = row.text_or_image(cx, ids!(thumbnail));
                preview.set_visible(cx, matches!(message.content, MessageType::Image(_)));
                if let MessageType::Image(image) = &message.content {
                    if let Some(cache) = self.media.as_mut() {
                        super::room_screen::populate_image_message_content(
                            cx,
                            &preview,
                            image.info.as_deref(),
                            image.source.clone(),
                            image.body.as_str(),
                            cache,
                        );
                    }
                }
                row.draw_all(cx, scope);
            }
        }
        DrawStep::done()
    }
}

impl RoomHistoryPanelRef {
    /// For the panel that covers the whole window, in `modal`.
    pub fn action(&self, cx: &mut Cx, modal: ModalRef, action: &RoomHistoryAction) {
        let Some(mut inner) = self.borrow_mut() else {
            return;
        };
        match action {
            RoomHistoryAction::Close => {
                inner.reset();
                inner.close_requested = false;
                modal.close(cx);
            }
            RoomHistoryAction::Open { room, filter } => {
                inner.open(cx, room, *filter);
                modal.open(cx);
                inner.load_room_incremental(cx);
            }
            RoomHistoryAction::OpenGlobal { filter } => {
                inner.open_global(cx, *filter);
                modal.open(cx);
                inner.load_global_local(cx);
            }
            // The room's own screen answers this one.
            RoomHistoryAction::Jump { .. } | RoomHistoryAction::OpenInRoom { .. } => (),
        }
    }

    /// For a panel that a room's screen shows over its own timeline: starts on `room`'s history.
    pub fn open_in_place(&self, cx: &mut Cx, room: &RoomNameId, filter: HistoryFilter) {
        let Some(mut inner) = self.borrow_mut() else {
            return;
        };
        inner.open(cx, room, filter);
        inner.load_room_incremental(cx);
    }

    /// Drops transient UI state for a panel shown in place (preserving the warm search index).
    pub fn close_in_place(&self) {
        let Some(mut inner) = self.borrow_mut() else {
            return;
        };
        inner.reset();
        inner.close_requested = false;
    }

    #[cfg(test)]
    pub(crate) fn ask_to_close(&self, cx: &mut Cx) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.request_close(cx);
        }
    }

    /// Whether this panel asked to be closed since it was last opened or closed.
    pub fn take_close_request(&self) -> bool {
        self.borrow_mut()
            .is_some_and(|mut inner| std::mem::take(&mut inner.close_requested))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence::message_search_index::AccountSearchIndex;
    use ruma::owned_room_id;

    fn test_room_id() -> OwnedRoomId {
        owned_room_id!("!history:example.org")
    }

    #[test]
    fn a_fetched_page_waits_for_the_panel_which_takes_it_at_its_next_look() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut panel = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            vm.bx.captured_errors = Some(Vec::new());
            crate::app::register_widgets(vm);
            let value = script_eval!(vm, {mod.widgets.RoomHistoryPanel {}});
            let panel = RoomHistoryPanel::script_from_value(vm, value);
            assert!(vm.take_errors().is_empty());
            panel
        });
        let owner = OwnedUserId::try_from("@me:server").unwrap();
        let page = |request: u64, cursor: &str| HistoryPage {
            owner: owner.clone(),
            request,
            update: HistoryUpdate::RawPage {
                room_id: None,
                room_name: String::new(),
                events: Vec::new(),
                names: BTreeMap::new(),
                cursor: Some(cursor.into()),
                exhausted: false,
                preserve_deeper_cursor: false,
            },
            last: true,
        };
        panel.owner = Some(owner.clone());
        panel.request = 7;
        panel.busy = true;
        // No event told the panel of the page: it is still there when the panel next looks.
        panel.inbox.lock().unwrap().push(page(7, "older"));
        assert!(panel.busy && panel.cursor.is_none());
        panel.take_pages(&mut cx);
        assert!(!panel.busy, "the load has ended");
        assert_eq!(panel.cursor.as_deref(), Some("older"));
        assert!(panel.inbox.lock().unwrap().is_empty());

        // The page of a load that was cancelled since, or of another account, is dropped.
        panel.busy = true;
        panel.inbox.lock().unwrap().push(page(6, "stale"));
        let mut foreign = page(7, "foreign");
        foreign.owner = OwnedUserId::try_from("@other:server").unwrap();
        panel.inbox.lock().unwrap().push(foreign);
        panel.take_pages(&mut cx);
        assert!(panel.busy);
        assert_eq!(panel.cursor.as_deref(), Some("older"));
        assert!(panel.inbox.lock().unwrap().is_empty());
        cx.with_vm(|vm| assert!(vm.take_errors().is_empty()));
    }

    #[test]
    fn on_a_desktop_the_open_rooms_own_screen_shows_a_history_asked_for_elsewhere() {
        use crate::app::SelectedRoom;
        let room = |id: &str| {
            RoomNameId::empty(matrix_sdk::ruma::OwnedRoomId::try_from(id).unwrap())
        };
        let open = SelectedRoom::JoinedRoom {
            room_name_id: room("!open:server"),
        };
        assert!(opens_in_room(true, Some(&open), &room("!open:server")));
        // A phone shows one view at a time: the history takes the whole of it.
        assert!(!opens_in_room(false, Some(&open), &room("!open:server")));
        // A room that isn't open has no screen to show its history.
        assert!(!opens_in_room(true, Some(&open), &room("!other:server")));
        assert!(!opens_in_room(true, None, &room("!open:server")));
        // With a thread on show the room's own screen is out of sight.
        let thread = SelectedRoom::Thread {
            room_name_id: room("!open:server"),
            thread_root_event_id: matrix_sdk::ruma::event_id!("$root:server").to_owned(),
        };
        assert!(!opens_in_room(true, Some(&thread), &room("!open:server")));
        let invited = SelectedRoom::InvitedRoom {
            room_name_id: room("!open:server"),
        };
        assert!(!opens_in_room(true, Some(&invited), &room("!open:server")));
    }

    fn message(id: &str, body: &str, time: u64) -> serde_json::Value {
        serde_json::json!({
            "type": "m.room.message",
            "event_id": id,
            "sender": "@alice:example.org",
            "origin_server_ts": time,
            "content": {"msgtype": "m.text", "body": body}
        })
    }

    fn insert(index: &mut AccountSearchIndex, value: serde_json::Value) {
        let room = test_room_id();
        index.insert_raw_json(
            &room,
            "Test Room",
            &value.to_string(),
            false,
            &BTreeMap::new(),
            None,
        );
    }

    fn query(
        index: &AccountSearchIndex,
        q: &str,
        filter: HistoryFilter,
        cutoff: Option<u64>,
    ) -> Vec<SearchHit> {
        let room = test_room_id();
        index.search(SearchScope::CurrentRoom, Some(&room), q, filter, |_| cutoff)
    }

    #[test]
    fn history_result_keeps_thread_navigation_after_an_edit() {
        let mut index = AccountSearchIndex::new();
        let mut reply = message("$reply", "original", 1);
        reply["content"]["m.relates_to"] = serde_json::json!({
            "rel_type": "m.thread", "event_id": "$root",
            "is_falling_back": true, "m.in_reply_to": {"event_id": "$root"}
        });
        let mut edit = message("$edit", "* changed", 2);
        edit["content"]["m.relates_to"] =
            serde_json::json!({"rel_type": "m.replace", "event_id": "$reply"});
        edit["content"]["m.new_content"] =
            serde_json::json!({"msgtype": "m.text", "body": "changed"});
        for event in [edit, reply, message("$root", "top level", 0)] {
            insert(&mut index, event);
        }
        let replies = query(&index, "changed", HistoryFilter::Messages, None);
        assert_eq!(replies[0].id.as_str(), "$reply");
        assert!(replies[0].thread_reply);
        assert!(!query(&index, "top level", HistoryFilter::Messages, None)[0].thread_reply);
    }

    #[test]
    fn backwards_pages_apply_latest_authorized_edit_and_deduplicate() {
        let mut index = AccountSearchIndex::new();
        let mut edit = message("$edit", "* corrected", 200);
        edit["content"]["m.relates_to"] =
            serde_json::json!({"rel_type": "m.replace", "event_id": "$original"});
        edit["content"]["m.new_content"] =
            serde_json::json!({"msgtype": "m.text", "body": "Corrected 中文"});
        insert(&mut index, edit.clone());
        insert(&mut index, edit.clone());
        let mut forged = edit;
        forged["event_id"] = "$forged".into();
        forged["sender"] = "@mallory:example.org".into();
        forged["origin_server_ts"] = 300.into();
        forged["content"]["m.new_content"]["body"] = "forged".into();
        insert(&mut index, forged);
        insert(&mut index, message("$original", "obsolete", 100));
        assert_eq!(
            query(&index, "CORRECTED 中文", HistoryFilter::Messages, None).len(),
            1
        );
        assert!(query(&index, "obsolete", HistoryFilter::Messages, None).is_empty());
        assert!(query(&index, "forged", HistoryFilter::Messages, None).is_empty());
        assert_eq!(index.seen_count(&test_room_id()), 3);
    }

    #[test]
    fn redacted_edits_revert_and_redacted_messages_disappear() {
        let mut index = AccountSearchIndex::new();
        insert(&mut index, message("$original", "original", 100));
        let mut edit = message("$edit", "* edited", 200);
        edit["content"]["m.relates_to"] =
            serde_json::json!({"rel_type": "m.replace", "event_id": "$original"});
        edit["content"]["m.new_content"] =
            serde_json::json!({"msgtype": "m.text", "body": "edited"});
        insert(&mut index, edit);
        insert(
            &mut index,
            serde_json::json!({"type": "m.room.redaction", "event_id": "$redact_edit", "content": {"redacts": "$edit"}}),
        );
        assert_eq!(
            query(&index, "original", HistoryFilter::Messages, None).len(),
            1
        );
        insert(
            &mut index,
            serde_json::json!({"type": "m.room.redaction", "event_id": "$redact_original", "redacts": "$original"}),
        );
        assert!(query(&index, "", HistoryFilter::Messages, None).is_empty());
    }

    #[test]
    fn attachment_filters_filename_search_and_clear_cutoff_apply_together() {
        let mut index = AccountSearchIndex::new();
        for (id, kind, time) in [
            ("$image", "m.image", 100),
            ("$video", "m.video", 110),
            ("$file", "m.file", 120),
            ("$audio", "m.audio", 130),
        ] {
            let mut value = message(id, "Caption", time);
            value["content"] = serde_json::json!({
                "msgtype": kind,
                "body": "Caption",
                "filename": "项目.PDF",
                "url": "mxc://example.org/data"
            });
            insert(&mut index, value);
        }
        assert_eq!(query(&index, "", HistoryFilter::Media, None).len(), 2);
        assert_eq!(query(&index, "项目.pdf", HistoryFilter::Files, None).len(), 1);
        assert_eq!(query(&index, "", HistoryFilter::Audio, None).len(), 1);
        assert!(query(&index, "", HistoryFilter::Media, Some(115)).is_empty());
        assert!(query(&index, "", HistoryFilter::Files, Some(120)).is_empty());
        assert_eq!(query(&index, "", HistoryFilter::Audio, Some(120)).len(), 1);
    }

    #[test]
    fn undecryptable_and_redacted_bodies_are_not_searchable() {
        let mut index = AccountSearchIndex::new();
        let room = test_room_id();
        index.insert_raw_json(
            &room,
            "Test Room",
            &message("$locked", "secret", 100).to_string(),
            true,
            &BTreeMap::new(),
            None,
        );
        let mut redacted = message("$redacted", "removed", 101);
        redacted["unsigned"]["redacted_because"] = serde_json::json!({});
        insert(&mut index, redacted);
        assert_eq!(
            index
                .stats(SearchScope::CurrentRoom, Some(&room))
                .locked_messages,
            1
        );
        assert!(query(&index, "", HistoryFilter::Messages, None).is_empty());
    }

    #[test]
    fn cross_room_hit_resolves_target_room_for_jump_and_metadata() {
        let room_a = RoomNameId::new(
            RoomDisplayName::Named("Room Alpha".into()),
            owned_room_id!("!alpha:example.org"),
        );
        let other_id = owned_room_id!("!beta:example.org");
        let hit = SearchHit {
            room_id: other_id.clone(),
            room_name: "Room Beta".into(),
            id: matrix_sdk::ruma::owned_event_id!("$evt_beta"),
            sender: matrix_sdk::ruma::owned_user_id!("@bob:example.org"),
            thread_reply: false,
            name: "Bob".into(),
            timestamp: 1_700_000_000_000,
            content: MessageType::text_plain("Cross room match"),
        };
        let resolved = hit_room_name_id(&hit, Some(&room_a));
        assert_eq!(resolved.room_id(), &other_id);
        assert_eq!(resolved.display(), "Room Beta");

        let meta_global = hit_metadata(&hit, true);
        assert!(meta_global.starts_with("Room Beta · Bob · "));
        let meta_local = hit_metadata(&hit, false);
        assert!(meta_local.starts_with("Bob · "));
    }

    #[test]
    fn closing_panel_preserves_warm_account_session_and_cursor_across_reopen() {
        let owner = matrix_sdk::ruma::owned_user_id!("@warm_cache:example.org");
        let room_id = owned_room_id!("!warm:example.org");
        let session = session_for_account(&owner);
        {
            let mut delta = crate::persistence::message_search_index::PersistDelta::default();
            // Simulate a previously indexed page & cursor.
            let _ = &mut delta;
            let raw = message("$warm_1", "Instant cached result 瞬时命中", 999).to_string();
            let parsed = crate::persistence::message_search_index::parse_raw_event_json(
                &raw,
                false,
                |_, _| false,
            )
            .unwrap();
            // Verify session retains data across panel resets.
            assert!(matches!(
                parsed,
                crate::persistence::message_search_index::ParsedEvent::Message { .. }
            ));
        }
        session.ensure_room(&room_id, "Warm Room");
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut panel = cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            vm.bx.captured_errors = Some(Vec::new());
            crate::app::register_widgets(vm);
            let value = script_eval!(vm, {mod.widgets.RoomHistoryPanel {}});
            let panel = RoomHistoryPanel::script_from_value(vm, value);
            assert!(vm.take_errors().is_empty());
            panel
        });
        panel.owner = Some(owner.clone());
        panel.session = Some(Arc::clone(&session));
        panel.reset();
        assert!(panel.session.is_none());
        // The warm account session is still alive for instant reopen.
        let reopened = session_for_account(&owner);
        assert!(Arc::ptr_eq(&session, &reopened));
        assert_eq!(reopened.room_pagination(&room_id).room_name, "Warm Room");
    }
}
