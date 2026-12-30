//! The `RoomsList` widget displays a filterable list of rooms
//! that can be clicked on to open the room timeline (`RoomScreen`).
//!
//! It is responsible for receiving room-related updates from the background task
//! that runs the room list service.
//! It also receives space-related updates from the background task that runs
//! the space sync service(s).
//!
//! Generally, it maintains several key states:
//! * The set of all joined rooms, which is displayed separately as "direct" rooms
//!   and non-direct regular rooms.
//! * The set of invited rooms, which have not yet been joined.
//! * The map of spaces and their child rooms and nested subspaces.
//!
//! This widget is a global singleton and is thus accessible via `Cx::get_global()`,
//! so you can use it from other widgets or functions on the main UI thread
//! that need to query basic info about a particular room or space.

use crate::persistence::space_graph::{SavedSpace, SavedSpaceGraph};
use super::room_filter_bubbles::{BubbleSelection, BubbleFilters, RoomFilterBubblesAction};
use crate::sliding_sync::UserPowerLevels;
use std::{
    cell::RefCell,
    collections::{VecDeque, hash_map::Entry},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use crossbeam_queue::SegQueue;
use makepad_widgets::*;
use matrix_sdk_ui::spaces::room_list::SpaceRoomListPaginationState;
use ruma::events::tag::TagName;
use tokio::sync::mpsc::UnboundedSender;
use matrix_sdk::{RoomState, ruma::{events::tag::Tags, MilliSecondsSinceUnixEpoch, OwnedMxcUri, OwnedRoomAliasId, OwnedRoomId, OwnedUserId}};
use crate::{
    app::{AppState, AppStateAction, SelectedRoom},
    home::{
        invite_screen::{InviteScreenAction, JoinRoomResultAction, LeaveRoomResultAction}, navigation_tab_bar::{NavigationBarAction, SelectedTab}, room_context_menu::RoomContextMenuDetails, room_screen::invalidate_entire_room_timeline_states, rooms_list_entry::RoomsListEntryAction, space_lobby::{SpaceLobbyAction, SpaceLobbyEntryWidgetExt}, spaces_bar::{SpacesListUpdate, enqueue_spaces_list_update}
    },
    logout::logout_confirm_modal::LogoutAction,
    room::{
        FetchedRoomAvatar,
        room_display_filter::{RoomDisplayFilter, RoomDisplayFilterBuilder, RoomFilterCriteria, SnapshotJoinedRoom, SortFn},
    },
    sliding_sync::BlockedUsersUpdated,
    shared::{
        collapsible_header::{CollapsibleHeaderAction, CollapsibleHeaderWidgetRefExt, HeaderCategory},
        jump_to_bottom_button::UnreadMessageCount,
        popup_list::{PopupKind, enqueue_popup_notification},
        room_filter_input_bar::MainFilterAction,
    },
    sliding_sync::{MatrixLinkAction, MatrixRequest, PaginationDirection, RoomDiagnosticsReady, TimelineKind, submit_async_request},
    space_service_sync::{ParentChain, SpaceRequest, SpaceRoomListAction}, utils::{RoomNameId, VecDiff},
};

/// Whether to pre-paginate visible rooms at least once in order to
/// be able to display the latest message in a room's RoomsListEntry,
/// and to have something to immediately show when a user first opens a room.
const PREPAGINATE_VISIBLE_ROOMS: bool = true;

/// Lets an already-open room menu follow server-confirmed notification changes.
#[derive(Clone, Debug)]
pub struct RoomNotificationModeUpdated {
    pub room_id: OwnedRoomId,
    pub mode: Option<matrix_sdk::notification_settings::RoomNotificationMode>,
}

thread_local! {
    /// The list of all invited rooms, which is only tracked here
    /// because the backend doesn't need to track any info about them.
    ///
    /// This must only be accessed by the main UI thread.
    static ALL_INVITED_ROOMS: Rc<RefCell<HashMap<OwnedRoomId, InvitedRoomInfo>>> = Rc::new(RefCell::new(HashMap::default()));
}

/// Returns a reference to the list of all invited rooms.
///
/// This function requires passing in a reference to `Cx`,
/// which isn't used, but acts as a guarantee that this function
/// must only be called by the main UI thread.
pub fn get_invited_rooms(_cx: &mut Cx) -> Rc<RefCell<HashMap<OwnedRoomId, InvitedRoomInfo>>> {
    ALL_INVITED_ROOMS.with(Rc::clone)
}

/// Clears all invited rooms known to the global rooms list.
///
/// This function requires passing in a reference to `Cx`,
/// which isn't used, but acts as a guarantee that this function
/// must only be called by the main UI thread.
pub fn clear_all_invited_rooms(_cx: &mut Cx) {
    ROOM_UPDATES_SIGNALED.swap(false, Ordering::SeqCst);
    while PENDING_ROOM_UPDATES.pop().is_some() {}
    ALL_INVITED_ROOMS.with(|rooms| {
       rooms.borrow_mut().clear();
    });
}

/// Updates the state of an invited room.
///
/// This function requires passing in a reference to `Cx`,
/// which isn't used, but acts as a guarantee that this function
/// must only be called by the main UI thread.
pub fn set_invite_state(_cx: &mut Cx, room_id: &OwnedRoomId, new_state: InviteState) {
    ALL_INVITED_ROOMS.with(|rooms| {
        if let Some(invite) = rooms.borrow_mut().get_mut(room_id) {
            invite.invite_state = new_state;
        }
    });
}


script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*


    mod.widgets.RoomsListStatusLabel = View {
        width: Fill, height: Fit,
        flow: Right,
        align: Align{ x: 0.5, y: 0.5 }
        padding: 15.0,

        loading_spinner := PacedLoadingSpinner {
            visible: false,
            width: 20,
            height: 20,
            draw_bg +: {
                color: (RBX_ACCENT)
                stroke_width: 3.0
            }
        }

        label := Label {
            padding: 0
            width: Fill,
            flow: Flow.Right{wrap: true},
            align: Align{ x: 0.5, y: 0.5 }
            draw_text +: {
                color: (RBX_FG_SECONDARY),
                text_style: REGULAR_TEXT {}
            }
            text: #(crate::i18n::tr("Loading rooms...")) i18n_text: "Loading rooms..."
        }
    }

    mod.widgets.RoomsList = #(RoomsList::register_widget(vm)) {
        new_batch: true
        width: Fill, height: Fill
        flow: Down
        cursor: MouseCursor.Default,

        space_lobby_entry := SpaceLobbyEntry {}

        list := PortalList {
            scroll_bar: mod.widgets.ChatListScrollBar {}
            keep_invisible: false,
            reuse_items: true,
            // Nothing here listens for scroll position changes.
            emit_scroll_actions: false,
            auto_tail: false,
            width: Fill, height: Fill
            flow: Down,
            padding: Inset{top: 5}
            spacing: 0.0

            collapsible_header := CollapsibleHeader {}
            rooms_list_entry := RoomsListEntry {}
            mobile_rooms_list_entry := MobileRoomsListEntry {}
            empty := View {}
            status_label := mod.widgets.RoomsListStatusLabel {}
        }
    }
}


/// The possible updates that should be displayed by the single list of all rooms.
///
/// These updates are enqueued by the `enqueue_rooms_list_update` function
/// (which is called from background async tasks that receive updates from the matrix server),
/// and then dequeued by the `RoomsList` widget's `handle_event` function.
pub enum RoomsListUpdate {
    /// No rooms have been loaded yet.
    NotLoaded,
    /// Some rooms were loaded, and the server optionally told us
    /// the max number of rooms that will ever be loaded.
    LoadedRooms{ max_rooms: Option<u32> },
    /// Add a new room to the list of rooms the user has been invited to.
    /// This will be maintained and displayed separately from joined rooms.
    AddInvitedRoom(InvitedRoomInfo),
    /// Add a new room to the list of all rooms that the user has joined.
    AddJoinedRoom(JoinedRoomInfo),
    /// Clear all rooms in the list of all rooms.
    ClearRooms,
    UpdatePowerLevels { room_id: OwnedRoomId, power_levels: UserPowerLevels },
    /// Update the preview of the latest event for the given room.
    UpdateLatestEvent {
        room_id: OwnedRoomId,
        latest: LatestEventPreview,
    },
    /// Update the number of unread messages and mentions for the given room.
    UpdateNumUnreadMessages {
        room_id: OwnedRoomId,
        /// Whether to mark it as unread (`true`) or read (`false`).
        /// Set to `None` to preserve the current flag.
        is_marked_unread: Option<bool>,
        unread_messages: UnreadMessageCount,
        unread_mentions: u64,
    },
    /// Update only the mark-as-unread flag without affecting unread counts.
    UpdateMarkedUnread {
        room_id: OwnedRoomId,
        is_marked_unread: bool,
    },
    /// Update the displayable name for the given room.
    UpdateRoomName {
        new_room_name: RoomNameId,
    },
    /// Update the canonical and alternative aliases for the given room.
    UpdateAliases {
        room_id: OwnedRoomId,
        canonical_alias: Option<OwnedRoomAliasId>,
        alt_aliases: Vec<OwnedRoomAliasId>,
    },
    /// Update the avatar for the given room.
    UpdateRoomAvatar {
        room_id: OwnedRoomId,
        room_avatar: FetchedRoomAvatar,
    },
    UpdateNotificationMode {
        room_id: OwnedRoomId,
        mode: Option<matrix_sdk::notification_settings::RoomNotificationMode>,
    },
    /// Update info about who invited us to the given room.
    UpdateInviterInfo {
        room_id: OwnedRoomId,
        inviter_info: InviterInfo,
    },
    /// Update whether the given room is a direct room.
    UpdateIsDirect {
        room_id: OwnedRoomId,
        is_direct: bool,
    },
    /// Update whether the given invited room is a space.
    UpdateIsSpace {
        room_id: OwnedRoomId,
        is_space: bool,
    },
    /// Remove the given room from the rooms list
    RemoveRoom {
        room_id: OwnedRoomId,
        /// Whether the removed room is a space, read live at removal time.
        is_space: bool,
        /// The new state of the room (which caused its removal).
        new_state: RoomState,
    },
    /// Update the tags for the given room.
    Tags {
        room_id: OwnedRoomId,
        new_tags: Tags,
    },
    /// Update the status label at the bottom of the list of all rooms.
    Status {
        status: String,
    },
    /// Mark the given room as tombstoned.
    TombstonedRoom {
        room_id: OwnedRoomId
    },
    /// Hide the given room from being displayed.
    ///
    /// This is useful for temporarily preventing a room from being shown,
    /// e.g., after a room has been left but before the homeserver has registered
    /// that we left it and removed it via the RoomListService.
    HideRoom {
        room_id: OwnedRoomId,
    },
    /// Scroll to the given room.
    ScrollToRoom(OwnedRoomId),
    /// The background space service is now listening for requests,
    /// and the sender-side channel endpoint is included.
    SpaceRequestSender(UnboundedSender<SpaceRequest>),
    /// Record or update the display name of a known joined space or subspace.
    UpsertSpaceName {
        space_id: OwnedRoomId,
        name: String,
    },
    /// Remove a left/banned space's cached display name.
    RemoveSpaceName {
        space_id: OwnedRoomId,
    },
    /// Clear cached space display names before repopulating for a session.
    ClearSpaceNames,
    RestoreSpaceGraph { user_id: OwnedUserId, epoch: u64, graph: SavedSpaceGraph },
    /// Update the ordering of rooms based on the given diff.
    RoomOrderUpdate(VecDiff<OwnedRoomId>),
}

static PENDING_ROOM_UPDATES: SegQueue<RoomsListUpdate> = SegQueue::new();
/// Edge-triggered coalescing flag for `PENDING_ROOM_UPDATES`: collapses bursts
/// of background pushes into a single `SignalToUI::set_ui_signal()` wakeup.
static ROOM_UPDATES_SIGNALED: AtomicBool = AtomicBool::new(false);

/// Room-list batches in progress hold this for reading; the UI drains the queue only
/// when it can take it for writing. One SDK batch moves a room as a Remove and then
/// an Insert, with store reads between them: drained apart, the room vanished for a
/// frame and the list was rebuilt twice.
static ROOM_LIST_BATCHES: std::sync::LazyLock<Arc<tokio::sync::RwLock<()>>> =
    std::sync::LazyLock::new(Arc::default);

/// One room-list batch: its updates reach the UI together, once it ends.
pub struct RoomsListBatch(Option<tokio::sync::OwnedRwLockReadGuard<()>>);
impl Drop for RoomsListBatch {
    fn drop(&mut self) {
        // Released first: the UI woken here must be able to drain.
        drop(self.0.take());
        if !PENDING_ROOM_UPDATES.is_empty() {
            // A signal fired while this batch held the lock may have returned early
            // without clearing `ROOM_UPDATES_SIGNALED`; always raise a fresh signal.
            ROOM_UPDATES_SIGNALED.store(true, Ordering::SeqCst);
            SignalToUI::set_ui_signal();
        }
    }
}
/// Holds the UI's draining of room-list updates until the returned batch ends.
pub async fn hold_rooms_list_updates() -> RoomsListBatch {
    RoomsListBatch(Some(ROOM_LIST_BATCHES.clone().read_owned().await))
}

/// Enqueue a new room update for the list of all rooms
/// and signals the UI on the empty -> non-empty edge.
pub fn enqueue_rooms_list_update(update: RoomsListUpdate) {
    PENDING_ROOM_UPDATES.push(update);
    if !ROOM_UPDATES_SIGNALED.swap(true, Ordering::SeqCst) {
        SignalToUI::set_ui_signal();
    }
}

/// What an accepted invite turned into, which decides which screen replaces
/// its `InviteScreen` and which dock that screen belongs in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AcceptedInviteKind {
    /// A regular room, which becomes a `RoomScreen` in the current dock.
    Room,
    Space {
        /// Where we should show the SpaceLobbyScreen for this newly-joined space.
        ///
        /// * If `Some`, it should be shown in the given space's dock.
        /// * If `None`, it should be shown in the current dock (usually the main home dock).
        dock_space: Option<RoomNameId>,
    },
}
impl AcceptedInviteKind {
    pub fn is_space(&self) -> bool {
        matches!(self, Self::Space { .. })
    }
}

/// Actions related to a single room in the RoomsList widget.
#[derive(Debug, Clone, Default)]
pub enum RoomsListAction {
    /// A new room or space was selected.
    Selected(SelectedRoom),
    /// A new room/space was joined by accepting an invite, so we should stop showing
    /// its `InviteScreen` and replace it with the joined room/space screen.
    InviteAccepted {
        room_name_id: RoomNameId,
        kind: AcceptedInviteKind,
    },
    /// Instructs the top-level app to show the context menu for the given room.
    ///
    /// Emitted by the RoomsList when the user right-clicks or long-presses
    /// on a room in the rooms list.
    OpenRoomContextMenu {
        details: RoomContextMenuDetails,
        pos: DVec2,
    },
    #[default]
    None,
}

impl ActionDefaultRef for RoomsListAction {
    fn default_ref() -> &'static Self {
        static DEFAULT: RoomsListAction = RoomsListAction::None;
        &DEFAULT
    }
}


/// A preview of a room's latest event, as shown in its entry in the rooms list.
#[derive(Debug)]
pub struct LatestEventPreview {
    /// The Html-formatted preview text, which includes the sender's display name.
    pub text: String,
    /// Same escaped message body without the redundant DM sender prefix.
    pub direct_text: Option<String>,
    pub sender: Option<OwnedUserId>,
    pub timestamp: MilliSecondsSinceUnixEpoch,
}
impl LatestEventPreview {
    /// Returns whether this preview was sent by any of the given users.
    pub fn was_sent_by_any(&self, users: &[OwnedUserId]) -> bool {
        self.sender.as_ref().is_some_and(|s| users.contains(s))
    }
}

/// UI-related info about a joined room.
///
/// This includes info needed display a preview of that room in the RoomsList
/// and to filter the list of rooms based on the current search filter.
#[derive(Debug)]
pub struct JoinedRoomInfo {
    pub user_power_levels: Option<UserPowerLevels>,
    pub notification_mode: Option<matrix_sdk::notification_settings::RoomNotificationMode>,
    /// The displayable name of this room (includes room ID for fallback).
    pub room_name_id: RoomNameId,
    /// The number of unread messages in this room.
    pub num_unread_messages: u64,
    /// The number of unread mentions in this room.
    pub num_unread_mentions: u64,
    /// Whether the room is manually marked as unread.
    pub is_marked_unread: bool,
    /// The canonical alias for this room, if any.
    pub canonical_alias: Option<OwnedRoomAliasId>,
    /// The alternative aliases for this room, if any.
    pub alt_aliases: Vec<OwnedRoomAliasId>,
    /// The tags associated with this room, if any.
    /// This includes things like is_favourite, is_low_priority,
    /// whether the room is a server notice room, etc.
    pub tags: Tags,
    /// A preview of the latest message in this room.
    pub latest: Option<LatestEventPreview>,
    pub(crate) times: super::rooms_list_entry::RowTimes,
    /// The avatar for this room: either an array of bytes holding the avatar image
    /// or a string holding the first Unicode character of the room name.
    pub room_avatar: FetchedRoomAvatar,
    /// Whether this room has been shown in the rooms list yet.
    /// Determines whether we do first-time actions like pagination and fetching its avatar.
    pub has_been_shown: bool,
    /// Whether this room is currently selected in the UI.
    pub is_selected: bool,
    /// Whether this a direct room.
    pub is_direct: bool,
    /// Whether this room is tombstoned (shut down and replaced with a successor room).
    pub is_tombstoned: bool,
    /// Display names of known joined Spaces directly containing this room,
    /// ordered by relevance (closest subspace first when viewing a parent Space).
    pub parent_space_names: Vec<String>,
}

/// UI-related info about a room that the user has been invited to.
///
/// This includes info needed display a preview of that room in the RoomsList
/// and to filter the list of rooms based on the current search filter.
pub struct InvitedRoomInfo {
    /// The displayable name of this room (includes room ID for fallback).
    pub room_name_id: RoomNameId,
    /// The canonical alias for this room, if any.
    pub canonical_alias: Option<OwnedRoomAliasId>,
    /// The alternative aliases for this room, if any.
    pub alt_aliases: Vec<OwnedRoomAliasId>,
    /// The avatar for this room: either an array of bytes holding the avatar image
    /// or a string holding the first Unicode character of the room name.
    pub room_avatar: FetchedRoomAvatar,
    /// Info about the user who invited us to this room, if available.
    pub inviter_info: Option<InviterInfo>,
    /// The state of how this invite is being handled by the client backend
    /// and what should be shown in the UI.
    ///
    /// We maintain this state here instead of in the `InviteScreen`
    /// because we need the state to persist even if the `InviteScreen` is closed.
    pub invite_state: InviteState,
    /// Whether this room is currently selected in the UI.
    pub is_selected: bool,
    /// Whether this is an invite to a direct room.
    pub is_direct: bool,
    /// Whether this is an invite to a space rather than a regular room.
    pub is_space: bool,
    /// Display names of known joined Spaces directly containing this invited room.
    pub parent_space_names: Vec<String>,
}

/// Info about the user who invited us to a room.
///
/// A homeserver might omit inviter info, only the user ID is guaranteed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InviterInfo {
    pub user_id: OwnedUserId,
    pub display_name: Option<String>,
    /// The URI of their avatar; we use the avatar cache for the image itself.
    pub avatar_url: Option<OwnedMxcUri>,
}

/// The state of a pending invite.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InviteState {
    /// Waiting for the user to accept or decline the invite.
    #[default]
    WaitingOnUserInput,
    /// Waiting for the server to respond to the user's "join room" action.
    WaitingForJoinResult,
    /// Waiting for the server to respond to the user's "leave room" action.
    WaitingForLeaveResult,
    /// The invite was accepted and the room was successfully joined.
    /// We're now waiting for our client to receive the joined room from the homeserver.
    WaitingForJoinedRoom,
    /// The invite was declined and the room was successfully left.
    /// This should result in the InviteScreen being closed.
    RoomLeft,
}

/// The value in the RoomsList's `space_map` that contains info about a space.
#[derive(Default)]
struct SpaceMapValue {
    /// Whether this space is fully paginated, meaning that our client has obtained
    /// the full list of direct children within this space.
    ///
    /// Note that it *does not* mean that all nested/subspaces within this space
    /// have been fully paginated themselves.
    is_fully_paginated: bool,
    /// True only when these children were read after the final pagination update.
    has_all_children: bool,
    /// Retain the complete saved graph until a fresh complete graph replaces it.
    cached_children: Option<SavedSpace>,
    /// The set of rooms that are direct children of this space, excluding subspaces.
    direct_child_rooms: Arc<HashSet<OwnedRoomId>>,
    /// The nested subspaces (only spaces) that are direct children of this space.
    direct_subspaces: Arc<HashSet<OwnedRoomId>>,
    /// The chain of parents that this space has, ordered from highest to lowest level.
    ///
    /// That is, the first element is this space's top-level ancestor space,
    /// while the last element is this space's immediate parent.
    parent_chain: ParentChain,
}

/// The room lists and unread-count totals produced by a full display-filter pass.
struct GeneratedDisplayedRooms {
    invited: Vec<OwnedRoomId>,
    regular: Vec<OwnedRoomId>,
    direct: Vec<OwnedRoomId>,
    joined_room_ids: HashSet<OwnedRoomId>,
    regular_unread_mentions: u64,
    regular_unread_messages: u64,
    direct_unread_mentions: u64,
    direct_unread_messages: u64,
}

// Resolve UI strings when drawn so switching languages also updates an idle list.
#[derive(Default)]
enum RoomListStatus {
    #[default]
    Loading,
    Waiting,
    Message(String),
    Count { filtered: bool, in_space: bool, count: usize },
}

impl RoomListStatus {
    fn text(&self) -> std::borrow::Cow<'_, str> {
        use crate::i18n::tr;
        let (in_space, filtered, count) = match self {
            Self::Loading => return tr("Loading rooms...").into(),
            Self::Waiting => return tr("Loading rooms (waiting for homeserver)...").into(),
            Self::Message(message) => return message.as_str().into(),
            Self::Count { in_space, filtered, count } => (*in_space, *filtered, *count),
        };
        let template = match (in_space, filtered, count) {
            (false, false, 0) => "No joined or invited rooms found.",
            (false, false, 1) => "Loaded 1 room.",
            (false, false, _) => "Loaded {n} rooms.",
            (false, true, 0) => "No matching rooms found.",
            (false, true, 1) => "Found 1 matching room.",
            (false, true, _) => "Found {n} matching rooms.",
            (true, false, 0) => "No joined or invited rooms found in this space.",
            (true, false, 1) => "Loaded 1 room in this space.",
            (true, false, _) => "Loaded {n} rooms in this space.",
            (true, true, 0) => "No matching rooms found in this space.",
            (true, true, 1) => "Found 1 matching room in this space.",
            (true, true, _) => "Found {n} matching rooms in this space.",
        };
        if count < 2 {
            tr(template).into()
        } else {
            crate::i18n::format(template, &[("n", count.to_string())]).into()
        }
    }
}

#[cfg(test)]
#[test]
fn room_list_status_follows_language_changes() {
    use crate::i18n::{Language, set_language};
    let mut cx = Cx::new(Box::new(|_, _| {}));
    let empty = RoomListStatus::Count { filtered: false, in_space: false, count: 0 };
    let single = RoomListStatus::Count { filtered: true, in_space: true, count: 1 };
    let many = RoomListStatus::Count { filtered: true, in_space: false, count: 3 };
    let message = RoomListStatus::Message("Server {n}".into());
    let original = crate::i18n::language();
    set_language(&mut cx, Language::Chinese).unwrap();
    assert_eq!(empty.text(), "暂无已加入或受邀加入的聊天室。");
    assert_eq!(single.text(), "当前空间内找到 1 个匹配的聊天室。");
    assert_eq!(many.text(), "找到 3 个匹配的聊天室。");
    assert_eq!(message.text(), "Server {n}");
    set_language(&mut cx, Language::English).unwrap();
    assert_eq!(empty.text(), "No joined or invited rooms found.");
    assert_eq!(single.text(), "Found 1 matching room in this space.");
    assert_eq!(many.text(), "Found 3 matching rooms.");
    set_language(&mut cx, original).unwrap();
}

#[derive(Script, Widget)]
pub struct RoomsList {
    #[rust] time_refresh: Timer,
    #[rust] time_language: Option<crate::i18n::Language>,
    #[deref] view: View,

    /// The list of all rooms that the user has been invited to.
    ///
    /// This is a shared reference to the thread-local [`ALL_INVITED_ROOMS`] variable.
    #[rust] invited_rooms: Rc<RefCell<HashMap<OwnedRoomId, InvitedRoomInfo>>>,

    /// The set of all joined rooms and their cached info.
    /// This includes both direct rooms and regular rooms, but not invited rooms.
    #[rust] all_joined_rooms: HashMap<OwnedRoomId, JoinedRoomInfo>,

    /// The list of all room IDs in display order, matching the order from the room list service.
    #[rust] all_known_rooms_order: VecDeque<OwnedRoomId>,

    /// The space that is currently selected as a display filter for the rooms list, if any.
    /// * If `None` (default), no space is selected, and all rooms can be shown.
    /// * If `Some`, the rooms list is in "space" mode. A special "Space Lobby" entry
    ///   is shown at the top, and only child rooms within this space will be displayed.
    #[rust] selected_space: Option<RoomNameId>,

    /// The sender used to send Space-related requests to the background service.
    #[rust] space_request_sender: Option<UnboundedSender<SpaceRequest>>,

    /// A flattened map of all spaces known to the client.
    ///
    /// The key is a Space ID, and the value contains a list of all regular rooms
    /// and nested subspaces *directly* within that space.
    ///
    /// This can include both joined and non-joined spaces.
    #[rust] space_map: HashMap<OwnedRoomId, SpaceMapValue>,
    #[rust] saved_space_graph: SavedSpaceGraph,
    #[rust] space_graph_owner: Option<(OwnedUserId, u64)>,
    /// Live display names for known joined top-level spaces and subspaces.
    #[rust] space_names: HashMap<OwnedRoomId, String>,

    /// Rooms that are explicitly hidden and should never be shown in the rooms list.
    #[rust] hidden_rooms: HashSet<OwnedRoomId>,

    /// The currently-active filter function for the list of rooms.
    ///
    /// ## Important Notes
    /// 1. Do not use this directly. Instead, use the `should_display_room!()` macro.
    /// 2. This does *not* get auto-applied when it changes, for performance reasons.
    #[rust] display_filter: RoomDisplayFilter,
    #[rust] bubble_selection: BubbleSelection,
    #[rust(true)] show_invites_in_unread_filters: bool,

    /// The currently-active sort function for the list of rooms.
    #[rust] sort_fn: Option<Box<SortFn>>,

    /// The list of invited rooms currently displayed in the UI.
    #[rust] displayed_invited_rooms: Vec<OwnedRoomId>,
    #[rust(false)] is_invited_rooms_header_expanded: bool,
    #[rust] invited_rooms_indexes: RoomCategoryIndexes,

    /// The list of direct rooms currently displayed in the UI.
    #[rust] displayed_direct_rooms: Vec<OwnedRoomId>,
    /// The total number of unread mentions in the displayed direct rooms.
    #[rust] displayed_direct_rooms_unread_mentions: u64,
    /// The total number of unread messages in the displayed direct rooms.
    #[rust] displayed_direct_rooms_unread_messages: u64,
    #[rust(false)] is_direct_rooms_header_expanded: bool,
    #[rust] direct_rooms_indexes: RoomCategoryIndexes,

    /// The list of regular (non-direct) joined rooms currently displayed in the UI.
    ///
    /// **Direct rooms are excluded** from this; they are in `displayed_direct_rooms`.
    #[rust] displayed_regular_rooms: Vec<OwnedRoomId>,
    /// The total number of unread mentions in the displayed regular rooms.
    #[rust] displayed_regular_rooms_unread_mentions: u64,
    /// The total number of unread messages in the displayed regular rooms.
    #[rust] displayed_regular_rooms_unread_messages: u64,
    #[rust(true)] is_regular_rooms_header_expanded: bool,
    #[rust] regular_rooms_indexes: RoomCategoryIndexes,

    /// A membership cache for applying unread-count deltas without scanning either displayed list.
    #[rust] displayed_joined_room_ids: HashSet<OwnedRoomId>,
    #[rust] mobile_order: Vec<OwnedRoomId>,

    /// The latest status message that should be displayed in the bottom status label.
    #[rust] status: RoomListStatus,

    /// The currently-selected room.
    #[rust] current_active_room: Option<SelectedRoom>,

    /// The maximum number of rooms that will ever be loaded.
    ///
    /// This should not be used to determine whether all requested rooms have been loaded,
    /// because we will likely never receive this many rooms due to the room list service
    /// excluding rooms that we have filtered out (e.g., left or tombstoned rooms, spaces, etc).
    #[rust] max_known_rooms: Option<u32>,
    // /// Whether the room list service has loaded all requested rooms from the homeserver.
    // #[rust] all_rooms_loaded: bool,
}

impl ScriptHook for RoomsList {
    fn on_after_new(&mut self, _vm: &mut ScriptVm) {
        self.invited_rooms = ALL_INVITED_ROOMS.with(Rc::clone);
        // Updates queued before this list existed missed their signal, so we raise another one.
        if !PENDING_ROOM_UPDATES.is_empty() {
            ROOM_UPDATES_SIGNALED.store(true, Ordering::SeqCst);
            SignalToUI::set_ui_signal();
        }
    }
}

/// A macro that returns whether a given Room should be displayed in the RoomsList.
/// This is only intended for usage within RoomsList methods.
///
/// ## Arguments
/// 1. `self: &RoomsList`: an immutable reference to the `RoomsList` widget struct.
/// 2. `hidden`: the current account’s hidden rooms for this batch.
/// 3. `room_id: &OwnedRoomId`: an immutable reference to the room's ID.
/// 4. `room: &dyn impl FilterableRoom`: an immutable reference to the room info,
///     which must implement the [`FilterableRoom`] trait.
macro_rules! should_display_room {
    ($self:expr, $hidden:expr, $room_id:expr, $room:expr) => {
        should_display_room!($self, $hidden, $room_id, $room, $self.selected_space.as_ref()
            .is_none_or(|space| $self.is_room_indirectly_in_space(space.room_id(), $room_id)))
    };
    // 5. `in_space: bool`: whether the room is in the selected space, if any.
    ($self:expr, $hidden:expr, $room_id:expr, $room:expr, $in_space:expr) => {
        !$self.hidden_rooms.contains($room_id)
            && (!$self.display_filter.is_none() || !$hidden.contains($room_id))
            && ($self.display_filter)($room)
            && $self.bubble_selection.matches($room, $self.show_invites_in_unread_filters)
            && $in_space
    };
}


fn flat_room_order(invited: &[OwnedRoomId], order: &VecDeque<OwnedRoomId>, joined: &HashSet<OwnedRoomId>) -> Vec<OwnedRoomId> {
    invited.iter().chain(order.iter().filter(|id| joined.contains(*id))).cloned().collect()
}

#[cfg(test)]
#[test]
fn flat_order_keeps_invites_first_and_tracks_filtered_moves() {
    let invite = ruma::room_id!("!invite:test").to_owned();
    let a = ruma::room_id!("!a:test").to_owned();
    let b = ruma::room_id!("!b:test").to_owned();
    let mut order = VecDeque::from([b.clone(), invite.clone(), a.clone()]);
    let joined: HashSet<_> = [a.clone(), b.clone()].into_iter().collect();
    assert_eq!(flat_room_order(std::slice::from_ref(&invite), &order, &joined), [invite, b.clone(), a.clone()]);
    order.rotate_right(1);
    assert_eq!(flat_room_order(&[], &order, &joined), [a.clone(), b]);
    let only_a: HashSet<_> = [a.clone()].into_iter().collect();
    assert_eq!(flat_room_order(&[], &order, &only_a), [a]);
}

impl RoomsList {
    /// Returns whether the homeserver has finished syncing all of the rooms
    /// that should be synced to our client based on the currently-specified room list filter. 
    pub fn all_rooms_loaded(&self) -> bool {
        // TODO: fix this: figure out a way to determine if
        //       all requested rooms have been received from the homeserver.
        false
        // self.all_rooms_loaded
    }

    /// Returns the state of the room if it is loaded and known to our client.
    pub fn get_room_state(&self, room_id: &OwnedRoomId) -> Option<RoomState> {
        if self.all_joined_rooms.contains_key(room_id) {
            return Some(RoomState::Joined);
        }
        if self.invited_rooms.borrow().contains_key(room_id) {
            return Some(RoomState::Invited);
        }
        None
    }

    fn set_current_active_room(&mut self, cx: &mut Cx, selected_room: Option<SelectedRoom>) {
        if self.current_active_room == selected_room { return; }
        self.current_active_room = selected_room;
        self.redraw(cx);
    }

    /// Adds a joined room to its displayed category and updates the cached unread totals.
    fn add_displayed_joined_room(
        &mut self,
        room_id: OwnedRoomId,
        is_direct: bool,
        num_unread_mentions: u64,
        num_unread_messages: u64,
    ) {
        if !self.displayed_joined_room_ids.insert(room_id.clone()) {
            return;
        }

        // If the sort fn is active, the list's order is different, so we just append it
        // and let the next regenerate call fix it and put it in the right spot.
        let order = &self.all_known_rooms_order;
        let rank = self.sort_fn.is_none()
            .then(|| order.iter().position(|r| r == &room_id))
            .flatten();

        let (displayed_rooms, unread_mentions, unread_messages) = if is_direct {
            (
                &mut self.displayed_direct_rooms,
                &mut self.displayed_direct_rooms_unread_mentions,
                &mut self.displayed_direct_rooms_unread_messages,
            )
        } else {
            (
                &mut self.displayed_regular_rooms,
                &mut self.displayed_regular_rooms_unread_mentions,
                &mut self.displayed_regular_rooms_unread_messages,
            )
        };
        // Find the right place to insert this new room in the already-ordered list.
        let index = match rank {
            Some(rank) => order.iter()
                .take(rank)
                .filter(|id| displayed_rooms.contains(id))
                .count(),
            None => displayed_rooms.len(),
        };
        displayed_rooms.insert(index, room_id);
        *unread_mentions = unread_mentions.saturating_add(num_unread_mentions);
        *unread_messages = unread_messages.saturating_add(num_unread_messages);
    }

    /// Removes a joined room from its displayed category and updates the cached unread totals.
    fn remove_displayed_joined_room(
        &mut self,
        room_id: &OwnedRoomId,
        is_direct: bool,
        num_unread_mentions: u64,
        num_unread_messages: u64,
    ) {
        if !self.displayed_joined_room_ids.remove(room_id) {
            return;
        }

        let (displayed_rooms, unread_mentions, unread_messages) = if is_direct {
            (
                &mut self.displayed_direct_rooms,
                &mut self.displayed_direct_rooms_unread_mentions,
                &mut self.displayed_direct_rooms_unread_messages,
            )
        } else {
            (
                &mut self.displayed_regular_rooms,
                &mut self.displayed_regular_rooms_unread_mentions,
                &mut self.displayed_regular_rooms_unread_messages,
            )
        };
        if let Some(index) = displayed_rooms.iter().position(|r| r == room_id) {
            displayed_rooms.remove(index);
        }
        *unread_mentions = unread_mentions.saturating_sub(num_unread_mentions);
        *unread_messages = unread_messages.saturating_sub(num_unread_messages);
    }

    /// Applies one room's unread-count deltas to its displayed category.
    fn update_displayed_unread_counts(
        &mut self,
        is_direct: bool,
        old_mentions: u64,
        new_mentions: u64,
        old_messages: u64,
        new_messages: u64,
    ) {
        let (unread_mentions, unread_messages) = if is_direct {
            (
                &mut self.displayed_direct_rooms_unread_mentions,
                &mut self.displayed_direct_rooms_unread_messages,
            )
        } else {
            (
                &mut self.displayed_regular_rooms_unread_mentions,
                &mut self.displayed_regular_rooms_unread_messages,
            )
        };
        *unread_mentions = unread_mentions
            .saturating_sub(old_mentions)
            .saturating_add(new_mentions);
        *unread_messages = unread_messages
            .saturating_sub(old_messages)
            .saturating_add(new_messages);
    }

    /// Handle all pending updates to the list of all rooms.
    fn handle_rooms_list_updates(&mut self, cx: &mut Cx) {
        // A batch in progress signals again when it ends.
        let Ok(drain) = ROOM_LIST_BATCHES.try_write() else { return };
        if !ROOM_UPDATES_SIGNALED.load(Ordering::Acquire) && PENDING_ROOM_UPDATES.is_empty() {
            return;
        }
        ROOM_UPDATES_SIGNALED.swap(false, Ordering::SeqCst);
        let mut num_updates: usize = 0;
        if PENDING_ROOM_UPDATES.is_empty() { return; }
        let mut hidden = super::chat_actions::hidden_rooms();
        let mut order_changed = false;
        let mut needs_sort = false;
        let mut searchable_metadata_changed = false;
        let mut did_invited_rooms_change = false;
        while let Some(update) = PENDING_ROOM_UPDATES.pop() {
            num_updates += 1;
            order_changed |= matches!(&update,
                RoomsListUpdate::AddInvitedRoom(_) | RoomsListUpdate::AddJoinedRoom(_)
                | RoomsListUpdate::RemoveRoom { .. } | RoomsListUpdate::ClearRooms
                | RoomsListUpdate::UpdateIsDirect { .. } | RoomsListUpdate::UpdateIsSpace { .. }
                | RoomsListUpdate::Tags { .. } | RoomsListUpdate::TombstonedRoom { .. }
                | RoomsListUpdate::HideRoom { .. } | RoomsListUpdate::UpdateAliases { .. }
                | RoomsListUpdate::UpdateRoomName { .. });
            match update {
                RoomsListUpdate::UpdatePowerLevels {room_id, power_levels} => {
                    if let Some(room) = self.all_joined_rooms.get_mut(&room_id) {
                        room.user_power_levels = Some(power_levels);
                    }
                }
                RoomsListUpdate::UpdateNotificationMode {room_id, mode} => {
                    if let Some(room) = self.all_joined_rooms.get_mut(&room_id) {
                        if room.notification_mode != mode {
                            room.notification_mode = mode;
                            cx.action(RoomNotificationModeUpdated {room_id, mode});
                        }
                    }
                }
                RoomsListUpdate::AddInvitedRoom(mut invited_room) => {
                    let room_id = invited_room.room_name_id.room_id().clone();
                    if !invited_room.is_space {
                        invited_room.parent_space_names = self.compute_space_names_for_room(&room_id);
                    }
                    let should_display = should_display_room!(self, hidden, &room_id, &invited_room);
                    let _replaced = self.invited_rooms.borrow_mut().insert(room_id.clone(), invited_room);
                    did_invited_rooms_change = true;
                    if should_display && !self.displayed_invited_rooms.contains(&room_id) {
                        self.displayed_invited_rooms.push(room_id);
                    }
                    self.update_status();
                    SignalToUI::set_ui_signal(); // signal the InviteScreen to update itself
                }
                RoomsListUpdate::AddJoinedRoom(mut joined_room) => {
                    if self.bubble_selection.active().contains(BubbleFilters::ModAdmin) && joined_room.user_power_levels.is_none() {
                        submit_async_request(MatrixRequest::GetRoomPowerLevels {room_id: joined_room.room_name_id.room_id().clone()});
                    }
                    if let Some(latest) = &joined_room.latest {
                        joined_room.times = super::rooms_list_entry::RowTimes::new(latest.timestamp);
                        let id = joined_room.room_name_id.room_id();
                        if hidden.contains(id) && super::chat_actions::observe(id, latest.timestamp.0.into()) {
                            hidden.remove(id);
                        }
                    }
                    let room_id = joined_room.room_name_id.room_id().clone();
                    joined_room.parent_space_names = self.compute_space_names_for_room(&room_id);
                    let is_direct = joined_room.is_direct;
                    let num_unread_mentions = joined_room.num_unread_mentions;
                    let num_unread_messages = joined_room.num_unread_messages;
                    let should_display = should_display_room!(self, hidden, &room_id, &joined_room);
                    let replaced = self.all_joined_rooms.insert(room_id.clone(), joined_room);
                    if let Some(replaced) = replaced {
                        self.remove_displayed_joined_room(
                            &room_id,
                            replaced.is_direct,
                            replaced.num_unread_mentions,
                            replaced.num_unread_messages,
                        );
                    }
                    if should_display {
                        self.add_displayed_joined_room(
                            room_id.clone(),
                            is_direct,
                            num_unread_mentions,
                            num_unread_messages,
                        );
                    }

                    // If this room was added as a result of accepting an invite, we must:
                    // 1. Remove the room from the list of invited rooms.
                    // 2. Update the displayed invited rooms list to remove this room.
                    // 3. Emit an action to inform other widgets that the InviteScreen
                    //    displaying the invite to this room should be converted to a
                    //    RoomScreen displaying the now-joined room.
                    if let Some(_accepted_invite) = self.invited_rooms.borrow_mut().remove(&room_id) {
                        did_invited_rooms_change = true;
                        log!("Removed room {room_id} from the list of invited rooms");
                        self.displayed_invited_rooms.iter()
                            .position(|r| r == &room_id)
                            .map(|index| self.displayed_invited_rooms.remove(index));
                        if let Some(room) = self.all_joined_rooms.get(&room_id) {
                            cx.widget_action(
                                self.widget_uid(), 
                                RoomsListAction::InviteAccepted {
                                    room_name_id: room.room_name_id.clone(),
                                    kind: AcceptedInviteKind::Room,
                                }
                            );
                        }
                    }
                    self.update_status();
                    SignalToUI::set_ui_signal(); // signal the RoomScreen to update itself
                }
                RoomsListUpdate::UpdateAliases { room_id, canonical_alias, alt_aliases } => {
                    searchable_metadata_changed = true;
                    // Aliases affect how room display filters work, so update them.
                    if let Some(room) = self.all_joined_rooms.get_mut(&room_id) {
                        room.canonical_alias = canonical_alias;
                        room.alt_aliases = alt_aliases;
                        let is_direct = room.is_direct;
                        let num_unread_mentions = room.num_unread_mentions;
                        let num_unread_messages = room.num_unread_messages;
                        if should_display_room!(self, hidden, &room_id, room) {
                            self.add_displayed_joined_room(
                                room_id,
                                is_direct,
                                num_unread_mentions,
                                num_unread_messages,
                            );
                        } else {
                            self.remove_displayed_joined_room(
                                &room_id,
                                is_direct,
                                num_unread_mentions,
                                num_unread_messages,
                            );
                        }
                    }
                    else {
                        let mut invited_rooms = self.invited_rooms.borrow_mut();
                        if let Some(invited_room) = invited_rooms.get_mut(&room_id) {
                            invited_room.canonical_alias = canonical_alias;
                            invited_room.alt_aliases = alt_aliases;
                            did_invited_rooms_change = true;
                            let should_display = should_display_room!(self, hidden, &room_id, invited_room);
                            let pos_in_list = self.displayed_invited_rooms.iter()
                                .position(|r| r == &room_id);
                            if should_display {
                                if pos_in_list.is_none() {
                                    self.displayed_invited_rooms.push(room_id);
                                }
                            } else {
                                pos_in_list.map(|i| self.displayed_invited_rooms.remove(i));
                            }
                        } else {
                            warning!("Warning: couldn't find room {room_id} to update its aliases.");
                        }
                    }
                    self.update_status();
                }
                RoomsListUpdate::UpdateRoomAvatar { room_id, room_avatar } => {
                    if let Some(room) = self.all_joined_rooms.get_mut(&room_id) {
                        room.room_avatar = room_avatar;
                    } else if let Some(room) = self.invited_rooms.borrow_mut().get_mut(&room_id) {
                        room.room_avatar = room_avatar;
                        did_invited_rooms_change = true;
                    } else {
                        error!("Error: couldn't find room {room_id} to update avatar");
                    }
                }
                RoomsListUpdate::UpdateInviterInfo { room_id, inviter_info } => {
                    if let Some(room) = self.invited_rooms.borrow_mut().get_mut(&room_id) {
                        room.inviter_info = Some(inviter_info.clone());
                    } else {
                        warning!("Warning: couldn't find invited room {room_id} to update its inviter info");
                        continue;
                    }
                    // Broadcast this to an already-open InviteScreen that might be showing this room.
                    cx.action(InviteScreenAction::InviterInfoUpdated { room_id, inviter_info });
                }
                RoomsListUpdate::UpdateLatestEvent { room_id, latest } => {
                    let restored = hidden.contains(&room_id) && super::chat_actions::observe(&room_id, latest.timestamp.0.into());
                    if restored { hidden.remove(&room_id); }
                    if let Some(room) = self.all_joined_rooms.get_mut(&room_id) {
                        if room.latest.as_ref().map(|e| e.timestamp) != Some(latest.timestamp) {
                            room.times = super::rooms_list_entry::RowTimes::new(latest.timestamp);
                        }
                        room.latest = Some(latest);
                    } else {
                        error!("Error: couldn't find room {room_id} to update latest event");
                    }
                    if restored { self.update_with_hidden(cx, false, &hidden); }
                }
                RoomsListUpdate::UpdateNumUnreadMessages { room_id, is_marked_unread, unread_messages, unread_mentions } => {
                    let is_displayed = self.displayed_joined_room_ids.contains(&room_id);
                    if let Some(room) = self.all_joined_rooms.get_mut(&room_id) {
                        let old_unread_mentions = room.num_unread_mentions;
                        let old_unread_messages = room.num_unread_messages;
                        let is_direct = room.is_direct;
                        let num_unread_messages = match unread_messages {
                            // Keep the last known count rather than zeroing the badge.
                            UnreadMessageCount::Unknown => old_unread_messages,
                            UnreadMessageCount::Known(count) => count,
                        };
                        room.num_unread_messages = num_unread_messages;
                        room.num_unread_mentions = unread_mentions;
                        if let Some(marked) = is_marked_unread {
                            room.is_marked_unread = marked;
                        }
                        if is_displayed {
                            self.update_displayed_unread_counts(
                                is_direct,
                                old_unread_mentions,
                                unread_mentions,
                                old_unread_messages,
                                num_unread_messages,
                            );
                        }
                    } else {
                        warning!("Warning: couldn't find room {} to update unread messages count", room_id);
                    }
                }
                RoomsListUpdate::UpdateMarkedUnread { room_id, is_marked_unread } => {
                    if let Some(room) = self.all_joined_rooms.get_mut(&room_id) {
                        room.is_marked_unread = is_marked_unread;
                    } else {
                        warning!("Warning: couldn't find room {} to update marked-unread flag", room_id);
                    }
                }
                RoomsListUpdate::UpdateRoomName { new_room_name } => {
                    searchable_metadata_changed = true;
                    // Broadcast this room name change to the rest of Rinx's UI elements.
                    cx.action(AppStateAction::RoomNameUpdated(new_room_name.clone()));

                    let room_id = new_room_name.room_id().clone();
                    if self.space_names.contains_key(&room_id) || self.space_map.contains_key(&room_id) {
                        let name = new_room_name.display().trim().to_owned();
                        if !name.is_empty() && self.space_names.get(&room_id) != Some(&name) {
                            self.space_names.insert(room_id.clone(), name);
                            self.refresh_room_space_names();
                        }
                    }
                    // Try to update joined room first
                    if let Some(room) = self.all_joined_rooms.get_mut(&room_id) {
                        room.room_name_id = new_room_name;
                        let is_direct = room.is_direct;
                        let num_unread_mentions = room.num_unread_mentions;
                        let num_unread_messages = room.num_unread_messages;
                        let should_display = should_display_room!(self, hidden, &room_id, room);
                        if should_display {
                            self.add_displayed_joined_room(
                                room_id,
                                is_direct,
                                num_unread_mentions,
                                num_unread_messages,
                            );
                        } else {
                            self.remove_displayed_joined_room(
                                &room_id,
                                is_direct,
                                num_unread_mentions,
                                num_unread_messages,
                            );
                        }
                    }
                    // If not a joined room, try to update invited room
                    else {
                        let mut invited_rooms = self.invited_rooms.borrow_mut();
                        if let Some(invited_room) = invited_rooms.get_mut(&room_id) {
                            invited_room.room_name_id = new_room_name;
                            did_invited_rooms_change = true;
                            let should_display = should_display_room!(self, hidden, &room_id, invited_room);
                            let pos_in_list = self.displayed_invited_rooms.iter()
                                .position(|r| r == &room_id);
                            if should_display {
                                if pos_in_list.is_none() {
                                    self.displayed_invited_rooms.push(room_id);
                                }
                            } else {
                                pos_in_list.map(|i| self.displayed_invited_rooms.remove(i));
                            }
                        } else {
                            warning!("Warning: couldn't find room {new_room_name} to update its name.");
                        }
                    }
                    self.update_status();
                }
                RoomsListUpdate::UpdateIsDirect { room_id, is_direct } => {
                    if let Some(room) = self.all_joined_rooms.get_mut(&room_id) {
                        let was_direct = room.is_direct;
                        if was_direct == is_direct {
                            continue;
                        }

                        // Update the room. If it should be displayed, add it to the proper list.
                        room.is_direct = is_direct;
                        let num_unread_mentions = room.num_unread_mentions;
                        let num_unread_messages = room.num_unread_messages;
                        let should_display = should_display_room!(self, hidden, &room_id, room);
                        self.remove_displayed_joined_room(
                            &room_id,
                            was_direct,
                            num_unread_mentions,
                            num_unread_messages,
                        );
                        if should_display {
                            self.add_displayed_joined_room(
                                room_id,
                                is_direct,
                                num_unread_mentions,
                                num_unread_messages,
                            );
                        }
                    } else {
                        error!("Error: couldn't find room {room_id} to update is_direct");
                    }
                }
                RoomsListUpdate::UpdateIsSpace { room_id, is_space } => {
                    // Joined spaces are filtered out of the rooms list service,
                    // so if a space is here, it must be an invite to a space.
                    if let Some(room) = self.invited_rooms.borrow_mut().get_mut(&room_id) {
                        room.is_space = is_space;
                        did_invited_rooms_change = true;
                        // Broadcast this update to an already-open InviteScreen that might be showing this room.
                        cx.action(InviteScreenAction::IsSpace { room_id, is_space });
                    }
                }
                RoomsListUpdate::RemoveRoom { room_id, new_state, is_space } => {
                    // TODO: once we have a dedicated LoadingScreen widget, we should emit an action
                    // to replace this room (if it's currently open) with the LoadingScreen widget,
                    // which should show whether it has been left, kicked, or banned,
                    // and then options/buttons for the user to re-join it if desired.

                    if let Some(removed) = self.all_joined_rooms.remove(&room_id) {
                        log!("Removed room {room_id} from the list of all joined rooms, now has state {new_state:?}");
                        self.remove_displayed_joined_room(
                            &room_id,
                            removed.is_direct,
                            removed.num_unread_mentions,
                            removed.num_unread_messages,
                        );
                    }
                    else if let Some(removed) = self.invited_rooms.borrow_mut().remove(&room_id) {
                        did_invited_rooms_change = true;
                        log!("Removed room {room_id} from the list of all invited rooms");
                        self.displayed_invited_rooms.iter()
                            .position(|r| r == &room_id)
                            .map(|index| self.displayed_invited_rooms.remove(index));

                        // A joined space never comes back as a joined room, so this is our only
                        // chance to ask where its SpaceLobbyScreen should be shown.
                        if (removed.is_space || is_space) && matches!(
                            removed.invite_state,
                            InviteState::WaitingForJoinResult | InviteState::WaitingForJoinedRoom,
                        ) {
                            let was_sent = self.space_request_sender.as_ref().is_some_and(|sender|
                                sender.send(SpaceRequest::ResolveJoinedSpaceAncestor {
                                    space_name_id: removed.room_name_id.clone(),
                                }).is_ok()
                            );
                            if !was_sent {
                                error!("Couldn't determine where joined space {room_id} should be shown; opening it here.");
                                cx.widget_action(
                                    self.widget_uid(),
                                    RoomsListAction::InviteAccepted {
                                        room_name_id: removed.room_name_id.clone(),
                                        kind: AcceptedInviteKind::Space { dock_space: None },
                                    },
                                );
                            }
                            // if we DID send the request, we wait for the `JoinedSpaceAncestor` response.
                        }
                    }

                    self.hidden_rooms.remove(&room_id);

                    // If the removed room is no longer joined (left/kicked/banned),
                    // drop all of its saved UI state, including its thread timelines.
                    if matches!(new_state, RoomState::Left | RoomState::Banned) {
                        invalidate_entire_room_timeline_states(cx, &room_id);
                    }

                    self.update_status();
                }
                RoomsListUpdate::ClearRooms => {
                    self.all_joined_rooms.clear();
                    self.displayed_direct_rooms.clear();
                    self.displayed_direct_rooms_unread_mentions = 0;
                    self.displayed_direct_rooms_unread_messages = 0;
                    self.displayed_regular_rooms.clear();
                    self.displayed_regular_rooms_unread_mentions = 0;
                    self.displayed_regular_rooms_unread_messages = 0;
                    self.displayed_joined_room_ids.clear();
                    self.mobile_order.clear();
                    self.invited_rooms.borrow_mut().clear();
                    self.displayed_invited_rooms.clear();
                    did_invited_rooms_change = true;
                    self.update_status();
                }
                RoomsListUpdate::NotLoaded => {
                    self.status = RoomListStatus::Waiting;
                }
                RoomsListUpdate::LoadedRooms { max_rooms } => {
                    self.max_known_rooms = max_rooms;
                },
                RoomsListUpdate::Tags { room_id, new_tags } => {
                    if let Some(room) = self.all_joined_rooms.get_mut(&room_id) {
                        room.tags = new_tags;
                        let is_direct = room.is_direct;
                        let num_unread_mentions = room.num_unread_mentions;
                        let num_unread_messages = room.num_unread_messages;
                        let should_display = should_display_room!(self, hidden, &room_id, room);
                        if should_display {
                            self.add_displayed_joined_room(
                                room_id,
                                is_direct,
                                num_unread_mentions,
                                num_unread_messages,
                            );
                        } else {
                            self.remove_displayed_joined_room(
                                &room_id,
                                is_direct,
                                num_unread_mentions,
                                num_unread_messages,
                            );
                        }
                    } else if let Some(_room) = self.invited_rooms.borrow().get(&room_id) {
                        log!("Ignoring updated tags update for invited room {room_id}");
                    } else {
                        warning!("Warning: skipping updated Tags for unknown room {room_id}.");
                    }
                }
                RoomsListUpdate::Status { status } => {
                    self.status = RoomListStatus::Message(status);
                }
                RoomsListUpdate::TombstonedRoom { room_id } => {
                    if let Some(room) = self.all_joined_rooms.get_mut(&room_id) {
                        room.is_tombstoned = true;
                        let is_direct = room.is_direct;
                        let num_unread_mentions = room.num_unread_mentions;
                        let num_unread_messages = room.num_unread_messages;
                        let should_display = should_display_room!(self, hidden, &room_id, room);
                        if should_display {
                            self.add_displayed_joined_room(
                                room_id,
                                is_direct,
                                num_unread_mentions,
                                num_unread_messages,
                            );
                        } else {
                            self.remove_displayed_joined_room(
                                &room_id,
                                is_direct,
                                num_unread_mentions,
                                num_unread_messages,
                            );
                        }
                    } else {
                        warning!("Warning: couldn't find room {room_id} to update the tombstone status");
                    }
                }
                RoomsListUpdate::HideRoom { room_id } => {
                    self.hidden_rooms.insert(room_id.clone());
                    if let Some(room) = self.all_joined_rooms.get(&room_id) {
                        let is_direct = room.is_direct;
                        let num_unread_mentions = room.num_unread_mentions;
                        let num_unread_messages = room.num_unread_messages;
                        self.remove_displayed_joined_room(
                            &room_id,
                            is_direct,
                            num_unread_mentions,
                            num_unread_messages,
                        );
                    } else if let Some(i) = self.displayed_invited_rooms.iter().position(|r| r == &room_id) {
                        self.displayed_invited_rooms.remove(i);
                    }
                }
                RoomsListUpdate::ScrollToRoom(room_id) => {
                    if !super::home_screen::effective_is_desktop(cx) {
                        if let Some(index) = self.mobile_room_order().iter().position(|id| id == &room_id) {
                            self.view.portal_list(cx, ids!(list)).smooth_scroll_to(cx, index, 50.0, Some(15), 10.0);
                        }
                        continue;
                    }
                    // Ensure indexes are fresh in case rooms were added/removed in this batch of updates.
                    self.recalculate_indexes();
                    let portal_list = self.view.portal_list(cx, ids!(list));
                    let speed = 50.0;
                    let portal_list_index = if let Some(regular_index) = self.displayed_regular_rooms.iter().position(|r| r == &room_id) {
                        self.regular_rooms_indexes.first_room_index + regular_index
                    }
                    else if let Some(direct_index) = self.displayed_direct_rooms.iter().position(|r| r == &room_id) {
                        self.direct_rooms_indexes.first_room_index + direct_index
                    }
                    else if let Some(invited_index) = self.displayed_invited_rooms.iter().position(|r| r == &room_id) {
                        self.invited_rooms_indexes.first_room_index + invited_index
                    }
                    else { continue };
                    portal_list.smooth_scroll_to(cx, portal_list_index, speed, Some(15), 10.0);
                }
                RoomsListUpdate::RestoreSpaceGraph { user_id, epoch, graph } => {
                    if epoch != crate::account_session::epoch()
                        || crate::sliding_sync::current_user_id().as_ref() != Some(&user_id)
                    { continue }
                    for (id, saved) in &graph {
                        let value = self.space_map.entry(id.clone()).or_default();
                        if !value.has_all_children {
                            value.cached_children = Some(saved.clone());
                            if value.parent_chain.is_empty() {
                                value.parent_chain = saved.parent_chain.iter().cloned().collect();
                            }
                        }
                    }
                    self.saved_space_graph = graph;
                    self.space_graph_owner = Some((user_id, epoch));
                    self.refresh_room_space_names();
                    self.update_with_hidden(cx, false, &hidden);
                }
                RoomsListUpdate::UpsertSpaceName { space_id, name } => {
                    let trimmed = name.trim().to_owned();
                    if !trimmed.is_empty() && self.space_names.get(&space_id) != Some(&trimmed) {
                        self.space_names.insert(space_id, trimmed);
                        if self.refresh_room_space_names() {
                            searchable_metadata_changed = true;
                        }
                    } else {
                        num_updates -= 1;
                    }
                }
                RoomsListUpdate::RemoveSpaceName { space_id } => {
                    let removed_name = self.space_names.remove(&space_id).is_some();
                    let removed_map = self.space_map.remove(&space_id).is_some();
                    if removed_name || removed_map {
                        if self.refresh_room_space_names() {
                            searchable_metadata_changed = true;
                        }
                    } else {
                        num_updates -= 1;
                    }
                }
                RoomsListUpdate::ClearSpaceNames => {
                    if !self.space_names.is_empty() {
                        self.space_names.clear();
                        if self.refresh_room_space_names() {
                            searchable_metadata_changed = true;
                        }
                    } else {
                        num_updates -= 1;
                    }
                }
                RoomsListUpdate::SpaceRequestSender(sender) => {
                    self.space_request_sender = Some(sender);
                    num_updates -= 1;  // this does not require a redraw.
                }
                RoomsListUpdate::RoomOrderUpdate(diff) => {
                    match diff {
                        VecDiff::Append { values } => {
                            self.all_known_rooms_order.extend(values);
                            needs_sort = true;
                        }
                        VecDiff::Clear => {
                            self.all_known_rooms_order.clear();
                            needs_sort = true;
                        }
                        VecDiff::PushFront { value } => {
                            self.all_known_rooms_order.push_front(value);
                            needs_sort = true;
                        }
                        VecDiff::PushBack { value } => {
                            self.all_known_rooms_order.push_back(value);
                            needs_sort = true;
                        }
                        VecDiff::PopFront => {
                            self.all_known_rooms_order.pop_front();
                            needs_sort = true;
                        }
                        VecDiff::PopBack => {
                            self.all_known_rooms_order.pop_back();
                            needs_sort = true;
                        }
                        VecDiff::Insert { index, value } => {
                            if index <= self.all_known_rooms_order.len() {
                                self.all_known_rooms_order.insert(index, value);
                                needs_sort = true;
                            }
                        }
                        VecDiff::Set { index, value } => {
                            if let Some(existing) = self.all_known_rooms_order.get_mut(index) {
                                if *existing != value {
                                    *existing = value;
                                    needs_sort = true;
                                }
                            }
                        }
                        VecDiff::Remove { index } => {
                            if index < self.all_known_rooms_order.len() {
                                self.all_known_rooms_order.remove(index);
                                needs_sort = true;
                            }
                        }
                        VecDiff::Truncate { length } => {
                            self.all_known_rooms_order.truncate(length);
                            needs_sort = true;
                        }
                        VecDiff::Reset { values } => {
                            self.all_known_rooms_order = values.into();
                            needs_sort = true;
                        }
                    }
                }
            }
        }
        if !PENDING_ROOM_UPDATES.is_empty() && !ROOM_UPDATES_SIGNALED.swap(true, Ordering::SeqCst) {
            SignalToUI::set_ui_signal();
        }
        drop(drain);
        if (needs_sort && self.sort_fn.is_none())
            || (searchable_metadata_changed && self.display_filter.is_some())
            || (num_updates > 0 && !self.bubble_selection.is_empty())
        {
            self.update_with_hidden(cx, false, &hidden);
        } else if needs_sort || order_changed || (num_updates > 0 && self.sort_fn.is_some()) {
            self.mobile_order = self.mobile_room_order();
        }
        if did_invited_rooms_change {
            enqueue_spaces_list_update(SpacesListUpdate::InvitedSpacesChanged);
        }
        if num_updates > 0 {
            self.redraw(cx);
        }
    }

    /// Updates the status message to show how many rooms have been loaded
    /// or how many rooms match the current room filter keywords.
    ///
    /// Note: this *does not* actually redraw the status message or rooms list;
    ///       that must be done separately.
    fn update_status(&mut self) {
        let num_rooms = self.displayed_invited_rooms.len()
            + self.displayed_direct_rooms.len()
            + self.displayed_regular_rooms.len();

        self.status = RoomListStatus::Count {
            filtered: self.display_filter.is_some() || !self.bubble_selection.is_empty(),
            in_space: self.selected_space.is_some(),
            count: num_rooms,
        };
    }

    /// Updates the display filter and sort function based on the
    /// current filter keywords and the currently-selected space (if any).
    fn regenerate_display_filter_and_sort_fn(&mut self, filter_keywords: &str) {
        // Determine and set the filter function and sort function.
        let (display_fn, sort_fn) = if filter_keywords.is_empty() {
            (RoomDisplayFilter::default(), None)
        } else {
            // Create a new filter function based on the given keywords.
            RoomDisplayFilterBuilder::new()
                .set_keywords(filter_keywords.into())
                .set_filter_criteria(RoomFilterCriteria::All)
                .build()
        };
        self.display_filter = display_fn;
        self.sort_fn = sort_fn;
    }

    /// Updates and redraws the lists of displayed rooms in the RoomsList.
    ///
    /// If `reset_scroll` is true, the portal list will scroll to the top.
    /// If `false`, the scroll position is preserved, unless it exceeds the new list length,
    /// in which case the logic in `draw_walk()` will limit it to the max valid index.
    fn update_displayed_rooms(&mut self, cx: &mut Cx, reset_scroll: bool) {
        self.update_with_hidden(cx, reset_scroll, &super::chat_actions::hidden_rooms());
    }

    fn update_with_hidden(&mut self, cx: &mut Cx, reset_scroll: bool, hidden: &std::collections::HashSet<OwnedRoomId>) {
        let generated = self.generate_displayed_rooms(hidden);
        self.displayed_invited_rooms = generated.invited;
        self.displayed_regular_rooms = generated.regular;
        self.displayed_direct_rooms = generated.direct;
        self.displayed_joined_room_ids = generated.joined_room_ids;
        self.mobile_order = self.mobile_room_order();
        self.displayed_regular_rooms_unread_mentions = generated.regular_unread_mentions;
        self.displayed_regular_rooms_unread_messages = generated.regular_unread_messages;
        self.displayed_direct_rooms_unread_mentions = generated.direct_unread_mentions;
        self.displayed_direct_rooms_unread_messages = generated.direct_unread_messages;

        self.update_status();

        let portal_list = self.view.portal_list(cx, ids!(list));
        if reset_scroll {
            portal_list.set_first_id_and_scroll(0, 0.0);
        }
        self.redraw(cx);
    }


    /// Generates the three kinds of displayed rooms (accounting for the current `display_filter`),
    /// along with joined-room membership and unread-count totals.
    ///
    /// If `self.sort_fn` is `Some`, the rooms are ordered based on that function.
    /// Otherwise, the rooms are ordered based on `self.all_known_rooms_order` (the default).
    fn generate_displayed_rooms(&self, hidden: &std::collections::HashSet<OwnedRoomId>) -> GeneratedDisplayedRooms {
        let mut new_displayed_invited_rooms = Vec::new();
        let mut new_displayed_regular_rooms = Vec::new();
        let mut new_displayed_direct_rooms = Vec::new();
        let mut new_displayed_joined_room_ids = HashSet::default();
        let mut regular_unread_mentions = 0_u64;
        let mut regular_unread_messages = 0_u64;
        let mut direct_unread_mentions = 0_u64;
        let mut direct_unread_messages = 0_u64;

        let mut push_joined_room = |room_id: &OwnedRoomId, jr: &JoinedRoomInfo| {
            let room_id = room_id.clone();
            if !new_displayed_joined_room_ids.insert(room_id.clone()) {
                return;
            }
            if jr.is_direct {
                new_displayed_direct_rooms.push(room_id);
                direct_unread_mentions = direct_unread_mentions
                    .saturating_add(jr.num_unread_mentions);
                direct_unread_messages = direct_unread_messages
                    .saturating_add(jr.num_unread_messages);
            } else {
                new_displayed_regular_rooms.push(room_id);
                regular_unread_mentions = regular_unread_mentions
                    .saturating_add(jr.num_unread_mentions);
                regular_unread_messages = regular_unread_messages
                    .saturating_add(jr.num_unread_messages);
            }
        };

        let invited_rooms_ref = self.invited_rooms.borrow();
        // The selected space's rooms, gathered once for the whole list.
        let space_rooms = self.selected_space.as_ref()
            .map(|space| rooms_in_space_graph(&self.space_map, space.room_id()));
        let in_space = |room_id: &OwnedRoomId| space_rooms.as_ref().is_none_or(|rooms| rooms.contains(room_id));

        // If a sort function was provided, use it.
        if let Some(sort_fn) = self.sort_fn.as_deref() {
            let approval_counts = crate::hagency::pending_approvals::room_counts_snapshot();
            let mut filtered_joined_rooms = self.all_joined_rooms.iter()
                .filter(|&(room_id, room)| should_display_room!(self, hidden, room_id, room, in_space(room_id)))
                .collect::<Vec<_>>();
            filtered_joined_rooms.sort_by(|(_, room_a), (_, room_b)| {
                let a = SnapshotJoinedRoom { room: *room_a, pending_approvals: &approval_counts };
                let b = SnapshotJoinedRoom { room: *room_b, pending_approvals: &approval_counts };
                sort_fn(&a, &b)
            });
            for (room_id, jr) in filtered_joined_rooms.into_iter() {
                push_joined_room(room_id, jr)
            }

            let mut filtered_invited_rooms = invited_rooms_ref.iter()
                .filter(|&(room_id, room)| should_display_room!(self, hidden, room_id, room, in_space(room_id)))
                .collect::<Vec<_>>();
            filtered_invited_rooms.sort_by(|(_, room_a), (_, room_b)| sort_fn(*room_a, *room_b));
            for (room_id, _ir) in filtered_invited_rooms.into_iter() {
                new_displayed_invited_rooms.push(room_id.clone());
            }
        }
        // Otherwise, if no sort function was provided (default), use the `all_known_rooms_order`.
        else {
            for room_id in &self.all_known_rooms_order {
                if let Some(jr) = self.all_joined_rooms.get(room_id) {
                    if should_display_room!(self, hidden, room_id, jr, in_space(room_id)) {
                        push_joined_room(room_id, jr);
                    }
                } else if let Some(ir) = invited_rooms_ref.get(room_id) {
                    if should_display_room!(self, hidden, room_id, ir, in_space(room_id))
                        && !new_displayed_invited_rooms.contains(room_id)
                    {
                        new_displayed_invited_rooms.push(room_id.clone());
                    }
                }
            }
        }

        GeneratedDisplayedRooms {
            invited: new_displayed_invited_rooms,
            regular: new_displayed_regular_rooms,
            direct: new_displayed_direct_rooms,
            joined_room_ids: new_displayed_joined_room_ids,
            regular_unread_mentions,
            regular_unread_messages,
            direct_unread_mentions,
            direct_unread_messages,
        }
    }

    /// The mobile Chats root combines people and groups, preserving the SDK's
    /// recency/favorite order and the current room filter. Desktop collapse state
    /// must never hide a conversation on mobile.
    fn mobile_room_order(&self) -> Vec<OwnedRoomId> {
        let mut rooms = flat_room_order(&self.displayed_invited_rooms, &self.all_known_rooms_order, &self.displayed_joined_room_ids);
        if let Some(sort) = self.sort_fn.as_ref() {
            let approval_counts = crate::hagency::pending_approvals::room_counts_snapshot();
            rooms[self.displayed_invited_rooms.len()..].sort_by(|a, b| {
                let ra = SnapshotJoinedRoom { room: &self.all_joined_rooms[a], pending_approvals: &approval_counts };
                let rb = SnapshotJoinedRoom { room: &self.all_joined_rooms[b], pending_approvals: &approval_counts };
                sort(&ra, &rb)
            });
        }
        rooms
    }

    fn draw_mobile(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        let rooms = self.mobile_order.as_slice();
        let show_status = rooms.is_empty();
        let total = rooms.len() + usize::from(show_status);
        while let Some(item) = self.view.draw_walk(cx, scope, walk).step() {
            let Some(mut list) = item.borrow_mut::<PortalList>() else { continue };
            if list.first_id() >= total {
                list.set_first_id_and_scroll(0, 0.0);
            }
            list.set_item_range(cx, 0, total);
            while let Some(index) = list.next_visible_item(cx) {
                let Some(id) = rooms.get(index) else {
                    // Past the last row nothing is drawn, which ends the list there.
                    if show_status && index == rooms.len() {
                        let item = list.item(cx, index, id!(status_label));
                        item.label(cx, ids!(label)).set_text(cx, &self.status.text());
                        item.draw_all(cx, &mut Scope::empty());
                    }
                    continue;
                };
                let desktop = super::home_screen::effective_is_desktop(cx);
                let item = list.item(cx, index, if desktop {id!(rooms_list_entry)} else {id!(mobile_rooms_list_entry)});
                if let Some(room) = self.all_joined_rooms.get_mut(id) {
                    room.is_selected = desktop && self.current_active_room.as_ref().is_some_and(|r| r.room_id() == id);
                    if !room.has_been_shown {
                        room.has_been_shown = true;
                        if PREPAGINATE_VISIBLE_ROOMS {
                            submit_async_request(MatrixRequest::PaginateTimeline {
                                timeline_kind: TimelineKind::MainRoom {room_id: id.clone()},
                                num_events: 50, direction: PaginationDirection::Backwards,
                            });
                        }
                        submit_async_request(MatrixRequest::FetchRoomAvatar {room_name_id: room.room_name_id.clone()});
                    }
                    item.draw_all(cx, &mut Scope::with_props(&*room));
                } else if let Some(room) = self.invited_rooms.borrow_mut().get_mut(id) {
                    room.is_selected = false;
                    item.draw_all(cx, &mut Scope::with_props(&*room));
                }
            }
        }
        DrawStep::done()
    }

    /// Calculates the indexes in the PortalList where the headers and rooms should be drawn.
    ///
    /// Updates the following three fields:
    /// 1. `invited_rooms_indexes`: the indexes for the invited rooms,
    /// 2. `direct_rooms_indexes`: the indexes for the direct rooms (DMs / People),
    /// 3. `regular_rooms_indexes`: the indexes for the regular non-direct joined rooms.
    fn recalculate_indexes(&mut self) {
        // Based on the various displayed room lists and is_expanded state of each room header,
        // calculate the indexes in the PortalList where the headers and rooms should be drawn.
        let should_show_invited_rooms_header = !self.displayed_invited_rooms.is_empty();
        let should_show_direct_rooms_header  = !self.displayed_direct_rooms.is_empty();
        let should_show_regular_rooms_header = !self.displayed_regular_rooms.is_empty();

        let index_of_invited_rooms_header = should_show_invited_rooms_header.then_some(0);
        let index_of_first_invited_room = should_show_invited_rooms_header as usize;
        let index_after_invited_rooms = index_of_first_invited_room +
            if self.is_invited_rooms_header_expanded {
                self.displayed_invited_rooms.len()
            } else {
                0
            };

        let index_of_direct_rooms_header = should_show_direct_rooms_header
            .then_some(index_after_invited_rooms);
        let index_of_first_direct_room = index_after_invited_rooms +
            should_show_direct_rooms_header as usize;
        let index_after_direct_rooms = index_of_first_direct_room +
            if self.is_direct_rooms_header_expanded {
                self.displayed_direct_rooms.len()
            } else {
                0
            };

        let index_of_regular_rooms_header = should_show_regular_rooms_header
            .then_some(index_after_direct_rooms);
        let index_of_first_regular_room = index_after_direct_rooms +
            should_show_regular_rooms_header as usize;
        let index_after_regular_rooms = index_of_first_regular_room +
            if self.is_regular_rooms_header_expanded {
                self.displayed_regular_rooms.len()
            } else {
                0
            };

        self.invited_rooms_indexes = RoomCategoryIndexes {
            header_index: index_of_invited_rooms_header,
            first_room_index: index_of_first_invited_room,
            after_rooms_index: index_after_invited_rooms,
        };
        self.direct_rooms_indexes = RoomCategoryIndexes {
            header_index: index_of_direct_rooms_header,
            first_room_index: index_of_first_direct_room,
            after_rooms_index: index_after_direct_rooms,
        };
        self.regular_rooms_indexes = RoomCategoryIndexes {
            header_index: index_of_regular_rooms_header,
            first_room_index: index_of_first_regular_room,
            after_rooms_index: index_after_regular_rooms,
        };
    }

    /// Handle any incoming updates to spaces' room lists and pagination state.
    fn handle_space_room_list_action(&mut self, cx: &mut Cx, action: &SpaceRoomListAction) {
        match action {
            SpaceRoomListAction::UpdatedChildren { space_id, parent_chain, direct_child_rooms, direct_subspaces, is_complete, epoch } => {
                if *epoch != crate::account_session::epoch() { return }
                match self.space_map.entry(space_id.clone()) {
                    Entry::Occupied(mut occ) => {
                        let occ_mut = occ.get_mut();
                        // The same sets again (the list was asked for): nothing to rebuild.
                        if occ_mut.has_children(direct_child_rooms, direct_subspaces, *is_complete)
                            && occ_mut.parent_chain == *parent_chain
                        {
                            return;
                        }
                        occ_mut.parent_chain = parent_chain.clone();
                        occ_mut.set_children(direct_child_rooms, direct_subspaces, *is_complete);
                    }
                    Entry::Vacant(vac) => {
                        vac.insert_entry(SpaceMapValue {
                            is_fully_paginated: false,
                            has_all_children: *is_complete,
                            cached_children: None,
                            parent_chain: parent_chain.clone(),
                            direct_child_rooms: Arc::clone(direct_child_rooms),
                            direct_subspaces:   Arc::clone(direct_subspaces),
                        });
                    }
                }
                // A subspace can have multiple parents; its discovery chain is
                // not enough to decide whether the selected space changed.
                let space_tags_changed = self.refresh_room_space_names();
                if self.selected_space.is_some() || (space_tags_changed && self.display_filter.is_some()) {
                    self.update_displayed_rooms(cx, false);
                } else if space_tags_changed {
                    self.redraw(cx);
                }
            }
            SpaceRoomListAction::PaginationState { space_id, parent_chain, state } => {
                let is_fully_paginated = matches!(state, SpaceRoomListPaginationState::Idle { end_reached: true });
                // Only re-fetch the list of rooms in this space if it was not already fully paginated.
                let should_fetch_rooms: bool;
                match self.space_map.entry(space_id.clone()) {
                    Entry::Occupied(mut occ) => {
                        let value_mut = occ.get_mut();
                        should_fetch_rooms = !value_mut.is_fully_paginated;
                        value_mut.is_fully_paginated = is_fully_paginated;
                    }
                    Entry::Vacant(vac) => {
                        vac.insert_entry(SpaceMapValue {
                            is_fully_paginated,
                            parent_chain: parent_chain.clone(),
                            ..Default::default()
                        });
                        should_fetch_rooms = true;
                    }
                }
                let Some(sender) = self.space_request_sender.as_ref() else {
                    error!("BUG: RoomsList: no space request sender was available after pagination state update.");
                    return;
                };
                if should_fetch_rooms {
                    if sender.send(SpaceRequest::GetChildren {
                        space_id: space_id.clone(),
                        parent_chain: parent_chain.clone(),
                    }).is_err() {
                        error!("BUG: RoomsList: failed to send GetRooms request for space {space_id}.");
                    }
                }

                // In order to determine which rooms are in a given top-level space,
                // we also must know all of the rooms within that space's subspaces.
                // Thus, we must continue paginating this space until we fully fetch
                // all of its children, such that we can see if any of them are subspaces,
                // and then we'll paginate those as well.
                if !is_fully_paginated {
                    if sender.send(SpaceRequest::PaginateSpaceRoomList {
                        space_id: space_id.clone(),
                        parent_chain: parent_chain.clone(),
                    }).is_err() {
                        error!("BUG: RoomsList: failed to send pagination request for space {space_id}.");
                    }
                }
            }
            SpaceRoomListAction::PaginationError { space_id, error } => {
                error!("RoomsList: failed to paginate rooms in space {space_id}: {error:?}");
                enqueue_popup_notification(
                    "Failed to fetch more rooms in this space. Try again later.",
                    PopupKind::Error,
                    None,
                );
            }
            SpaceRoomListAction::LeaveSpaceResult { space_name_id, result } => match result {
                Ok(()) => {
                    enqueue_popup_notification(
                        crate::i18n::format("Successfully left space \"{0}\".", &[("0", (space_name_id).to_string())]),
                        PopupKind::Success,
                        Some(4.0),
                    );
                    // If the space we left was the currently-selected one, go back to the main Home view.
                    if self.selected_space.as_ref().is_some_and(|s| s.room_id() == space_name_id.room_id()) {
                        cx.action(NavigationBarAction::GoToHome);
                    }
                }
                Err(e) => {
                    error!("Failed to leave space {space_name_id:?}: {e:?}");
                    enqueue_popup_notification(
                        crate::i18n::format("Failed to leave space \"{space_name_id}\".\n\nError: {e}", &[("space_name_id", (space_name_id).to_string()), ("e", (e).to_string())]),
                        PopupKind::Error,
                        None,
                    );
                }
            },
            // we now know the ancestor space (`dock_space`) of a newly-joined space.
            SpaceRoomListAction::JoinedSpaceAncestor { space_name_id, dock_space } => {
                cx.widget_action(
                    self.widget_uid(),
                    RoomsListAction::InviteAccepted {
                        room_name_id: space_name_id.clone(),
                        kind: AcceptedInviteKind::Space { dock_space: dock_space.clone() },
                    },
                );
            }
            // Details-related space actions are handled by SpaceLobbyScreen, not RoomsList.
            SpaceRoomListAction::DetailedChildren { .. }
            | SpaceRoomListAction::ChildDetailsChanged { .. }
            | SpaceRoomListAction::SpaceDetails(_) => { }
        }
    }

    /// Returns whether the given target room or space is indirectly within the given parent space.
    ///
    /// This will recursively search all nested spaces within the given `parent_space`.
    fn is_room_indirectly_in_space(&self, parent_space: &OwnedRoomId, target: &OwnedRoomId) -> bool {
        room_in_space_graph(&self.space_map, parent_space, target)
    }
}

impl Widget for RoomsList {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, _scope: &mut Scope) {
        let language = crate::i18n::language();
        if self.time_language != Some(language) || self.time_refresh.is_event(event).is_some() {
            self.time_language = Some(language);
            cx.stop_timer(self.time_refresh);
            let now = chrono::Local::now().timestamp_millis();
            self.time_refresh = cx.start_timeout((60_000 - now.rem_euclid(60_000)) as f64 / 1000.0);
            for room in self.all_joined_rooms.values_mut() {
                if let Some(latest) = &room.latest {
                    room.times = super::rooms_list_entry::RowTimes::new(latest.timestamp);
                }
            }
            self.redraw(cx);
        }
        // Process all pending updates to the list of all rooms, and then redraw it.
        if matches!(event, Event::Signal) {
            self.handle_rooms_list_updates(cx);
        }

        // First, we handle any actions that came from widgets within the room list,
        // e.g., the user clicking on a RoomsListEntry to select a room.
        let rooms_list_actions = cx.capture_actions(
            |cx| self.view.handle_event(cx, event, &mut Scope::empty())
        );
        for action in rooms_list_actions {
            // Handle a regular room (joined or invited) being clicked.
            if let RoomsListEntryAction::PrimaryClicked(room_id) = action.as_widget_action().cast() {
                let new_selected_room = if let Some(jr) = self.all_joined_rooms.get(&room_id) {
                    SelectedRoom::JoinedRoom {
                        room_name_id: jr.room_name_id.clone(),
                    }
                } else if let Some(ir) = self.invited_rooms.borrow().get(&room_id) {
                    SelectedRoom::InvitedRoom {
                        room_name_id: ir.room_name_id.clone(),
                    }
                } else {
                    error!("BUG: couldn't find clicked room details for room {room_id}");
                    continue;
                };

                self.set_current_active_room(cx, Some(new_selected_room.clone()));
                cx.widget_action(
                    self.widget_uid(), 
                    RoomsListAction::Selected(new_selected_room),
                );
            }
            // Handle a room being right-clicked or long-pressed by opening the room context menu.
            else if let RoomsListEntryAction::SecondaryClicked(room_id, pos) = action.as_widget_action().cast() {
                // Determine details for the context menu
                let Some(jr) = self.all_joined_rooms.get(&room_id) else {
                    error!("BUG: couldn't find right-clicked room details for room {room_id}");
                    continue;
                };
                let room_version = crate::sliding_sync::get_client()
                    .and_then(|c| c.get_room(jr.room_name_id.room_id()))
                    .and_then(|r| r.create_content())
                    .map(|c| c.room_version);
                let details = RoomContextMenuDetails {
                    notification_mode: jr.notification_mode,
                    can_invite: jr.user_power_levels.is_some_and(UserPowerLevels::can_invite),
                    can_upgrade: jr
                        .user_power_levels
                        .is_some_and(UserPowerLevels::can_upgrade_room),
                    room_version,
                    room_name_id: jr.room_name_id.clone(),
                    is_favorite: jr.tags.contains_key(&TagName::Favorite),
                    is_low_priority: jr.tags.contains_key(&TagName::LowPriority),
                    has_unreads: jr.is_marked_unread
                        || jr.num_unread_mentions > 0
                        || jr.num_unread_messages > 0,
                };
                cx.widget_action(
                    self.widget_uid(), 
                    RoomsListAction::OpenRoomContextMenu { details, pos },
                );
            }
            // Handle the space lobby being clicked.
            else if let Some(SpaceLobbyAction::SpaceLobbyEntryClicked) = action.downcast_ref() {
                let Some(space_name_id) = self.selected_space.clone() else { continue };
                let new_selected_space = SelectedRoom::Space { space_name_id };
                self.set_current_active_room(cx, Some(new_selected_space.clone()));
                cx.widget_action(
                    self.widget_uid(), 
                    RoomsListAction::Selected(new_selected_space),
                );
            }
            // Handle a collapsible header being clicked.
            else if let CollapsibleHeaderAction::Toggled { category } = action.as_widget_action().cast() {
                match category {
                    HeaderCategory::Invites => {
                        self.is_invited_rooms_header_expanded = !self.is_invited_rooms_header_expanded;
                    }
                    HeaderCategory::RegularRooms => {
                        self.is_regular_rooms_header_expanded = !self.is_regular_rooms_header_expanded;
                    }
                    HeaderCategory::DirectRooms => {
                        self.is_direct_rooms_header_expanded =
                            !self.is_direct_rooms_header_expanded;
                    }
                    HeaderCategory::Favorites
                    | HeaderCategory::LowPriority
                    | HeaderCategory::LeftRooms
                    | HeaderCategory::None => {}
                }
                self.redraw(cx);
            }
            else if action.downcast_ref::<super::chat_actions::ChatSwipeOpened>().is_some()
                || action.downcast_ref::<super::chat_actions::ChatVisibilityChanged>().is_some()
                || action.downcast_ref::<crate::app::ConfirmDeleteAction>().is_some()
            {
                cx.extend_actions(vec![action]);
            }
        }

        // Second, handle any other actions that came from other widgets/components.
        if let Event::Actions(actions) = event {
            for action in actions {
                if action.downcast_ref::<super::chat_actions::ChatVisibilityChanged>().is_some() {
                    self.update_displayed_rooms(cx, false);
                }
                if let Some(AppStateAction::RoomFocused(selected_room)) = action.downcast_ref() {
                    self.set_current_active_room(cx, Some(selected_room.clone()));
                    continue;
                }

                if let Some(AppStateAction::FocusNone) = action.downcast_ref() {
                    self.set_current_active_room(cx, None);
                    continue;
                }

                // If we just blocked a user, we don't want to show any message previews from them.
                if let Some(BlockedUsersUpdated(blocked_users)) = action.downcast_ref() {
                    for room in self.all_joined_rooms.values_mut() {
                        if room.latest.as_ref().is_some_and(|l| l.was_sent_by_any(blocked_users)) {
                            room.latest = None;
                        }
                    }
                    self.redraw(cx);
                    continue;
                }

                // Watch for updates to join or leave room requests, since an invite screen
                // might've been closed before we got the result
                // (and we still want to track the state of that invite here in the rooms list).
                match action.downcast_ref() {
                    Some(JoinRoomResultAction::Joined { room_id }) => {
                        set_invite_state(cx, room_id, InviteState::WaitingForJoinedRoom);
                        continue;
                    }
                    Some(JoinRoomResultAction::Failed { room_id, .. }) => {
                        set_invite_state(cx, room_id, InviteState::WaitingOnUserInput);
                        continue;
                    }
                    _ => {}
                }
                match action.downcast_ref() {
                    Some(LeaveRoomResultAction::Left { room_id }) => {
                        set_invite_state(cx, room_id, InviteState::RoomLeft);
                        continue;
                    }
                    Some(LeaveRoomResultAction::Failed { room_id, .. }) => {
                        set_invite_state(cx, room_id, InviteState::WaitingOnUserInput);
                        continue;
                    }
                    _ => {}
                }

                // Clear widget state upon logout.
                if let Some(LogoutAction::ClearAppState { .. }) = action.downcast_ref() {
                    self.invited_rooms.borrow_mut().clear();
                    self.all_joined_rooms.clear();
                    self.all_known_rooms_order.clear();
                    self.selected_space = None;
                    self.space_request_sender = None;
                    self.space_map.clear();
                    self.saved_space_graph.clear();
                    self.space_graph_owner = None;
                    self.space_names.clear();
                    self.hidden_rooms.clear();
                    self.bubble_selection = BubbleSelection::default();
                    self.displayed_invited_rooms.clear();
                    self.invited_rooms_indexes = Default::default();
                    self.displayed_direct_rooms.clear();
                    self.displayed_direct_rooms_unread_mentions = 0;
                    self.displayed_direct_rooms_unread_messages = 0;
                    self.direct_rooms_indexes = Default::default();
                    self.displayed_regular_rooms.clear();
                    self.displayed_regular_rooms_unread_mentions = 0;
                    self.displayed_regular_rooms_unread_messages = 0;
                    self.regular_rooms_indexes = Default::default();
                    self.displayed_joined_room_ids.clear();
                    self.mobile_order.clear();
                    self.current_active_room = None;
                    self.max_known_rooms = None;
                    self.update_status();
                    self.redraw(cx);
                    continue;
                }

                if let Some(filter_action) = action.downcast_ref::<RoomFilterBubblesAction>() {
                    match *filter_action {
                        RoomFilterBubblesAction::Changed(selection) => {
                            self.bubble_selection = selection;
                            if selection.active().contains(BubbleFilters::ModAdmin) {
                                for (room_id, room) in &self.all_joined_rooms {
                                    if room.user_power_levels.is_none() {
                                        submit_async_request(MatrixRequest::GetRoomPowerLevels {room_id: room_id.clone()});
                                    }
                                }
                            }
                        }
                        RoomFilterBubblesAction::InvitesInUnread(value) => self.show_invites_in_unread_filters = value,
                    }
                    self.refresh_room_space_names();
                    self.update_displayed_rooms(cx, true);
                    continue;
                }
                if action.downcast_ref::<crate::hagency::pending_approvals::PendingApprovalsChanged>().is_some()
                    || action.downcast_ref::<crate::hagency::pending_approvals::PendingApprovalDecided>().is_some() {
                    if !self.bubble_selection.is_empty() { self.update_displayed_rooms(cx, false); }
                    self.redraw(cx);
                    continue;
                }
                // Only handle filter changes from the home screen's filter bar,
                // not from any other RoomFilterInputBar instance (e.g., SpaceLobbyScreen's).
                if let Some(MainFilterAction::Changed(keywords)) = action.downcast_ref() {
                    self.regenerate_display_filter_and_sort_fn(keywords);
                    self.refresh_room_space_names();
                    self.update_displayed_rooms(cx, true);
                    continue;
                }

                // Update the selected space name and cached space display names if renamed.
                if let Some(AppStateAction::RoomNameUpdated(new_room_name)) = action.downcast_ref() {
                    let room_id = new_room_name.room_id();
                    let mut space_updated = false;
                    if let Some(selected_space) = self.selected_space.as_mut()
                        && selected_space.room_id() == room_id
                    {
                        *selected_space = new_room_name.clone();
                        space_updated = true;
                    }
                    if self.space_names.contains_key(room_id) || self.space_map.contains_key(room_id) {
                        let name = new_room_name.display().trim().to_owned();
                        if !name.is_empty() && self.space_names.get(room_id) != Some(&name) {
                            self.space_names.insert(room_id.clone(), name);
                            space_updated = true;
                        }
                    }
                    if space_updated {
                        if self.refresh_room_space_names() && self.display_filter.is_some() {
                            self.update_displayed_rooms(cx, false);
                        } else {
                            self.redraw(cx);
                        }
                        continue;
                    }
                }

                // Refresh a space's child list promptly when a room is created or linked into it.
                if let Some(changed) = action.downcast_ref::<super::space_management::SpaceManagementChanged>()
                    && crate::sliding_sync::current_user_id().as_ref() == Some(&changed.owner)
                    && let Some(space_id) = &changed.parent
                {
                    let parent_chain = self.space_map
                        .get(space_id)
                        .map(|smv| smv.parent_chain.clone())
                        .unwrap_or_default();
                    if let Some(smv) = self.space_map.get_mut(space_id) {
                        smv.is_fully_paginated = false;
                    }
                    if let Some(sender) = self.space_request_sender.as_ref() {
                        let _ = sender.send(SpaceRequest::RefreshChildren {
                            space_id: space_id.clone(),
                            parent_chain,
                        });
                    }
                    continue;
                }

                // Handle a space navigation tab being selected or de-selected.
                if let Some(NavigationBarAction::TabSelected(tab)) = action.downcast_ref() {
                    match tab {
                        SelectedTab::Space { space_name_id } => {
                            if self.selected_space.as_ref().is_some_and(|s| s.room_id() == space_name_id.room_id()) {
                                continue;
                            }

                            self.selected_space = Some(space_name_id.clone());
                            self.view.space_lobby_entry(cx, ids!(space_lobby_entry)).set_visible(cx, true);

                            // If we don't have the full list of children in this newly-selected space, then fetch it.
                            let is_fully_paginated = self.space_map
                                .get(space_name_id.room_id())
                                .map(|smv| smv.is_fully_paginated)
                                .unwrap_or_default();
                            let parent_chain = ParentChain::new();
                            if !is_fully_paginated {
                                if let Some(sender) = self.space_request_sender.as_ref() {
                                    if sender.send(SpaceRequest::SubscribeToSpaceRoomList {
                                        space_id: space_name_id.room_id().clone(),
                                        parent_chain: parent_chain.clone(),
                                    }).is_err() {
                                        error!("BUG: RoomsList: failed to send SubscribeToSpaceRoomList request for space {space_name_id}.");
                                    }
                                    if sender.send(SpaceRequest::PaginateSpaceRoomList {
                                        space_id: space_name_id.room_id().clone(),
                                        parent_chain: parent_chain.clone(),
                                    }).is_err() {
                                        error!("BUG: RoomsList: failed to send PaginateSpaceRoomList request for space {space_name_id}.");
                                    }
                                    if sender.send(SpaceRequest::GetChildren {
                                        space_id: space_name_id.room_id().clone(),
                                        parent_chain,
                                    }).is_err() {
                                        error!("BUG: RoomsList: failed to send GetRooms request for space {space_name_id}.");
                                    }
                                } else {
                                    error!("BUG: RoomsList: no space request sender was available.");
                                }
                            }
                        }
                        _ => {
                            self.selected_space = None;
                            self.view.space_lobby_entry(cx, ids!(space_lobby_entry)).set_visible(cx, false);
                        }
                    }

                    self.refresh_room_space_names();
                    self.update_displayed_rooms(cx, true);
                    continue;
                }

                // Handle a matrix link being generated.
                fn on_link_generated(cx: &mut Cx, link: &str) {
                    cx.copy_to_clipboard(link);
                    enqueue_popup_notification(
                        "Link copied to clipboard.",
                        PopupKind::Success,
                        Some(3.0),
                    );
                }
                if let Some(RoomDiagnosticsReady { text }) = action.downcast_ref() {
                    cx.copy_to_clipboard(text);
                    enqueue_popup_notification(
                        "Room diagnostics copied to the clipboard.",
                        PopupKind::Success,
                        Some(4.0),
                    );
                    continue;
                }
                match action.downcast_ref() {
                    Some(MatrixLinkAction::MatrixToUri(link)) => {
                        on_link_generated(cx, &link.to_string());
                        continue;
                    }
                    Some(MatrixLinkAction::MatrixUri(link)) => {
                        on_link_generated(cx, &link.to_string());
                        continue;
                    }
                    Some(MatrixLinkAction::Error(err)) => {
                        enqueue_popup_notification(
                            crate::i18n::format("Failed to generate link: {0}", &[("0", (err).to_string())]),
                            PopupKind::Error,
                            Some(5.0),
                        );
                        continue;
                    }
                    _ => {}
                }

                if let Some(space_room_list_action) = action.downcast_ref() {
                    self.handle_space_room_list_action(cx, space_room_list_action);
                    continue;
                }
            }
        }
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        // Cached/adaptive lists can be instantiated after the signal announcing
        // a sync update. Consume queued data before the first visible frame too.
        self.handle_rooms_list_updates(cx);
        let app_state = scope.data.get_mut::<AppState>().unwrap();
        // Update the currently-selected room from the AppState data.
        if self.current_active_room != app_state.selected_room {
            self.set_current_active_room(cx, app_state.selected_room.clone());
        }

        if self.selected_space.is_none() || !super::home_screen::effective_is_desktop(cx) {
            return self.draw_mobile(cx, scope, walk);
        }

        // Based on the various displayed room lists and is_expanded state of each room header,
        // calculate the indexes in the PortalList where the headers and rooms should be drawn.
        self.recalculate_indexes();

        let status_label_id = self.regular_rooms_indexes.after_rooms_index;
        // Add one for the status label
        let total_count = status_label_id + 1;

        let get_invited_room_id = |portal_list_index: usize| {
            portal_list_index.checked_sub(self.invited_rooms_indexes.first_room_index)
                .and_then(|index| self.is_invited_rooms_header_expanded
                    .then(|| self.displayed_invited_rooms.get(index))
                )
                .flatten()
        };

        let get_direct_room_id = |portal_list_index: usize| {
            portal_list_index.checked_sub(self.direct_rooms_indexes.first_room_index)
                .and_then(|index| self.is_direct_rooms_header_expanded
                    .then(|| self.displayed_direct_rooms.get(index))
                )
                .flatten()
        };
        let get_regular_room_id = |portal_list_index: usize| {
            portal_list_index.checked_sub(self.regular_rooms_indexes.first_room_index)
                .and_then(|index| self.is_regular_rooms_header_expanded
                    .then(|| self.displayed_regular_rooms.get(index))
                )
                .flatten()
        };

        // Start the actual drawing procedure.
        while let Some(widget_to_draw) = self.view.draw_walk(cx, scope, walk).step() {
            // Ensure that the portal list is not scrolled past the end of the list.
            let portal_list_ref = widget_to_draw.as_portal_list();
            if portal_list_ref.first_id() > status_label_id {
                portal_list_ref.set_first_id_and_scroll(status_label_id, 0.0);
            }
            // We only care about drawing the portal list.
            let Some(mut list) = portal_list_ref.borrow_mut() else { continue };

            list.set_item_range(cx, 0, total_count);

            while let Some(portal_list_index) = list.next_visible_item(cx) {
                let mut scope = Scope::empty();

                if self.invited_rooms_indexes.header_index == Some(portal_list_index) {
                    let item = list.item(cx, portal_list_index, id!(collapsible_header));
                    item.as_collapsible_header().set_details(
                        cx,
                        self.is_invited_rooms_header_expanded,
                        HeaderCategory::Invites,
                        self.displayed_invited_rooms.len() as u64,
                        0,
                    );
                    item.draw_all(cx, &mut scope);
                }
                else if let Some(invited_room_id) = get_invited_room_id(portal_list_index) {
                    let mut invited_rooms_mut = self.invited_rooms.borrow_mut();
                    if let Some(invited_room) = invited_rooms_mut.get_mut(invited_room_id) {
                        let item = list.item(cx, portal_list_index, id!(rooms_list_entry));
                        invited_room.is_selected = self.current_active_room.as_ref()
                            .is_some_and(|sel_room| sel_room.room_id() == invited_room_id);
                        // Pass the room info down to the RoomsListEntry widget via Scope.
                        scope = Scope::with_props(&*invited_room);
                        item.draw_all(cx, &mut scope);
                    } else {
                        list.item(cx, portal_list_index, id!(empty))
                            .draw_all(cx, &mut scope);
                    }
                }
                else if self.direct_rooms_indexes.header_index == Some(portal_list_index) {
                    let item = list.item(cx, portal_list_index, id!(collapsible_header));
                    item.as_collapsible_header().set_details(
                        cx,
                        self.is_direct_rooms_header_expanded,
                        HeaderCategory::DirectRooms,
                        self.displayed_direct_rooms_unread_mentions,
                        self.displayed_direct_rooms_unread_messages,
                    );
                    item.draw_all(cx, &mut scope);
                }
                else if let Some(direct_room_id) = get_direct_room_id(portal_list_index) {
                    if let Some(direct_room) = self.all_joined_rooms.get_mut(direct_room_id) {
                        let item = list.item(cx, portal_list_index, id!(rooms_list_entry));
                        direct_room.is_selected = self.current_active_room.as_ref()
                            .is_some_and(|sel_room| sel_room.room_id() == direct_room_id);

                        if !direct_room.has_been_shown {
                            direct_room.has_been_shown = true;
                            if PREPAGINATE_VISIBLE_ROOMS {
                                submit_async_request(MatrixRequest::PaginateTimeline {
                                    timeline_kind: TimelineKind::MainRoom {
                                        room_id: direct_room.room_name_id.room_id().clone(),
                                    },
                                    num_events: 50,
                                    direction: PaginationDirection::Backwards,
                                });
                            }
                            submit_async_request(MatrixRequest::FetchRoomAvatar {
                                room_name_id: direct_room.room_name_id.clone(),
                            });
                        }
                        // Pass the room info down to the RoomsListEntry widget via Scope.
                        scope = Scope::with_props(&*direct_room);
                        item.draw_all(cx, &mut scope);
                    } else {
                        list.item(cx, portal_list_index, id!(empty)).draw_all(cx, &mut scope);
                    }
                }
                else if self.regular_rooms_indexes.header_index == Some(portal_list_index) {
                    let item = list.item(cx, portal_list_index, id!(collapsible_header));
                    item.as_collapsible_header().set_details(
                        cx,
                        self.is_regular_rooms_header_expanded,
                        HeaderCategory::RegularRooms,
                        self.displayed_regular_rooms_unread_mentions,
                        self.displayed_regular_rooms_unread_messages,
                    );
                    item.draw_all(cx, &mut scope);
                }
                else if let Some(regular_room_id) = get_regular_room_id(portal_list_index) {
                    if let Some(regular_room) = self.all_joined_rooms.get_mut(regular_room_id) {
                        let item = list.item(cx, portal_list_index, id!(rooms_list_entry));
                        regular_room.is_selected = self.current_active_room.as_ref()
                            .is_some_and(|sel_room| sel_room.room_id() == regular_room_id);

                        if !regular_room.has_been_shown {
                            regular_room.has_been_shown = true;
                            if PREPAGINATE_VISIBLE_ROOMS {
                                submit_async_request(MatrixRequest::PaginateTimeline {
                                    timeline_kind: TimelineKind::MainRoom {
                                        room_id: regular_room.room_name_id.room_id().clone(),
                                    },
                                    num_events: 50,
                                    direction: PaginationDirection::Backwards,
                                });
                            }
                            submit_async_request(MatrixRequest::FetchRoomAvatar {
                                room_name_id: regular_room.room_name_id.clone(),
                            });
                        }
                        // Pass the room info down to the RoomsListEntry widget via Scope.
                        scope = Scope::with_props(&*regular_room);
                        item.draw_all(cx, &mut scope);
                    } else {
                        list.item(cx, portal_list_index, id!(empty)).draw_all(cx, &mut scope);
                    }
                }
                // Draw the status label as the bottom entry.
                else if portal_list_index == status_label_id {
                    let item = list.item(cx, portal_list_index, id!(status_label));
                    item.label(cx, ids!(label)).set_text(cx, &self.status.text());
                    item.draw_all(cx, &mut scope);
                }
                // Past the status label there is nothing: drawing nothing ends the
                // list there, where a blank filler row would read as an empty room
                // to assistive technology.
            }
        }

        DrawStep::done()
    }
}

impl RoomsListRef {
    /// Persist only complete snapshots, preserving cached spaces not opened this session.
    pub fn save_space_graph(&self, user_id: &ruma::UserId) {
        let Some(mut inner) = self.borrow_mut() else { return };
        if inner.space_graph_owner.as_ref().is_none_or(|(owner, epoch)|
            owner.as_str() != user_id.as_str() || *epoch != crate::account_session::epoch()
        ) { return }
        let mut graph = inner.saved_space_graph.clone();
        for (id, space) in &inner.space_map {
            if space.has_all_children {
                graph.insert(id.clone(), SavedSpace {
                    parent_chain: space.parent_chain.iter().cloned().collect(),
                    rooms: (*space.direct_child_rooms).clone(),
                    subspaces: (*space.direct_subspaces).clone(),
                });
            }
        }
        if graph == inner.saved_space_graph { return }
        match crate::persistence::space_graph::save_space_graph(&graph, user_id) {
            Ok(()) => inner.saved_space_graph = graph,
            Err(e) => error!("Failed to save space graph: {e}"),
        }
    }

    /// The Project tree consumes the same SDK update queue even while the
    /// flat list is hidden. Neither a Space child edge nor a Project grant
    /// substitutes for current joined Matrix membership.
    pub(crate) fn project_tree_rooms(&self, cx: &mut Cx) -> Vec<super::project_tree::TreeRoom> {
        let Some(mut inner) = self.borrow_mut() else { return Vec::new(); };
        inner.handle_rooms_list_updates(cx);
        let Some(client) = crate::sliding_sync::get_client() else { return Vec::new(); };
        let mut ordered = inner.all_known_rooms_order.iter()
            .filter(|id| inner.all_joined_rooms.contains_key(*id)).collect::<Vec<_>>();
        if let Some(sort_fn) = inner.sort_fn.as_deref() {
            let approval_counts = crate::hagency::pending_approvals::room_counts_snapshot();
            ordered.sort_by(|a, b| {
                let ra = SnapshotJoinedRoom { room: &inner.all_joined_rooms[*a], pending_approvals: &approval_counts };
                let rb = SnapshotJoinedRoom { room: &inner.all_joined_rooms[*b], pending_approvals: &approval_counts };
                sort_fn(&ra, &rb)
            });
        }
        let hidden = super::chat_actions::hidden_rooms();
        let mut rooms:Vec<_> = ordered.into_iter().filter_map(|id| {
            let info = inner.all_joined_rooms.get(id)?;
            let room = client.get_room(id)?;
            if room.state() != matrix_sdk::RoomState::Joined || room.is_space()
                || info.is_tombstoned || crate::moments::is_moments(&room)
                || hidden.contains(id) { return None; }
            Some(super::project_tree::TreeRoom {
                name: info.room_name_id.clone(),
                unread: info.num_unread_messages.max(info.num_unread_mentions),
                marked: info.is_marked_unread,
                invited: false,
                is_direct: info.is_direct,
                is_favorite: info.tags.contains_key(&TagName::Favorite),
            })
        }).collect();
        rooms.extend(inner.invited_rooms.borrow().values().filter_map(|info| {
            let room=client.get_room(info.room_name_id.room_id())?;
            if room.state()!=matrix_sdk::RoomState::Invited || crate::moments::is_moments(&room) || hidden.contains(room.room_id()) {return None;}
            Some(super::project_tree::TreeRoom{name:info.room_name_id.clone(),unread:0,marked:false,invited:true,is_direct:info.is_direct,is_favorite:false})
        }));
        rooms
    }

    /// Use the same joined-room metadata for both flat-list and Project-tree menus.
    pub(crate) fn room_context_details(&self, room_id: &OwnedRoomId) -> Option<RoomContextMenuDetails> {
        let inner = self.borrow()?;
        let room = inner.all_joined_rooms.get(room_id)?;
        let room_version = crate::sliding_sync::get_client()
            .and_then(|c| c.get_room(room.room_name_id.room_id()))
            .and_then(|r| r.create_content())
            .map(|c| c.room_version);
        Some(RoomContextMenuDetails {
            notification_mode: room.notification_mode,
            can_invite: room.user_power_levels.is_some_and(UserPowerLevels::can_invite),
            can_upgrade: room
                .user_power_levels
                .is_some_and(UserPowerLevels::can_upgrade_room),
            room_version,
            room_name_id: room.room_name_id.clone(),
            is_favorite: room.tags.contains_key(&TagName::Favorite),
            is_low_priority: room.tags.contains_key(&TagName::LowPriority),
            has_unreads: room.is_marked_unread || room.num_unread_mentions > 0 || room.num_unread_messages > 0,
        })
    }

    pub fn latest_timestamp(&self, room: &OwnedRoomId) -> u64 {
        self.borrow().and_then(|s| s.all_joined_rooms.get(room).and_then(|r| r.latest.as_ref()).map(|e| e.timestamp.0.into())).unwrap_or(0)
    }
    /// Joined, loaded conversations available to the mini-app share picker.
    pub fn mini_app_share_rooms(&self) -> Vec<RoomNameId> {
        let Some(inner) = self.borrow() else { return Vec::new(); };
        let mut rooms: Vec<_> = inner.all_joined_rooms.values()
            .filter(|room| !room.is_tombstoned)
            .filter(|room| crate::sliding_sync::get_client().and_then(|c|c.get_room(room.room_name_id.room_id())).is_none_or(|r|!crate::moments::is_moments(&r)))
            .map(|room| room.room_name_id.clone()).collect();
        rooms.sort_by_key(|room| (room.display().to_lowercase(), room.room_id().clone()));
        rooms
    }

    /// See [`RoomsList::all_rooms_loaded()`].
    pub fn all_rooms_loaded(&self) -> bool {
        let Some(inner) = self.borrow() else { return false; };
        inner.all_rooms_loaded()
    }

    /// Returns `true` if this room is loaded and known to our client.
    pub fn is_room_loaded(&self, room_id: &OwnedRoomId) -> bool {
        self.get_room_state(room_id).is_some()
    }

    /// See [`RoomsList::get_room_state()`].
    pub fn get_room_state(&self, room_id: &OwnedRoomId) -> Option<RoomState> {
        self.borrow()?.get_room_state(room_id)
    }

    /// Whether a loaded joined room is marked as a direct conversation.
    pub fn is_direct_room(&self, room_id: &OwnedRoomId) -> Option<bool> {
        self.borrow()?.all_joined_rooms.get(room_id).map(|room| room.is_direct)
    }

    /// Returns the avatar for the given room, if it is known and fetched.
    pub fn get_room_avatar(&self, room_id: &OwnedRoomId) -> Option<FetchedRoomAvatar> {
        let inner = self.borrow()?;
        inner.all_joined_rooms
            .get(room_id)
            .map(|jr| jr.room_avatar.clone())
            .or_else(||
                inner.invited_rooms.borrow()
                    .get(room_id)
                    .map(|ir| ir.room_avatar.clone())
            )
    }

    /// Returns the name of the given room, if it is known and loaded.
    pub fn get_room_name(&self, room_id: &OwnedRoomId) -> Option<RoomNameId> {
        let inner = self.borrow()?;
        inner.all_joined_rooms
            .get(room_id)
            .map(|jr| jr.room_name_id.clone())
            .or_else(||
                inner.invited_rooms.borrow()
                    .get(room_id)
                    .map(|ir| ir.room_name_id.clone())
            )
    }

    /// Returns the currently-selected space (the one selected in the SpacesBar).
    pub fn get_selected_space(&self) -> Option<RoomNameId> {
        self.borrow()?.selected_space.clone()
    }

    /// Same as [`Self::get_selected_space()`], but only returns the space ID.
    pub fn get_selected_space_id(&self) -> Option<OwnedRoomId> {
        self.borrow()?.selected_space.as_ref().map(|ss| ss.room_id().clone())
    }

    /// Returns a clone of the space request sender channel, if available.
    ///
    /// This allows other widgets to submit space-related requests directly
    /// to the background space service.
    pub fn get_space_request_sender(&self) -> Option<UnboundedSender<SpaceRequest>> {
        self.borrow()?.space_request_sender.clone()
    }

    /// Returns the parent chain of the given space, if known.
    pub fn get_space_parent_chain(&self, space_id: &OwnedRoomId) -> Option<ParentChain> {
        self.borrow()?
            .space_map
            .get(space_id)
            .map(|smv| smv.parent_chain.clone())
    }

    /// Returns a snapshot of joined rooms ordered by recent activity for the
    /// caption bar quick-open ("Open in a new tab...") popover.
    pub fn joined_rooms_for_quick_open(&self) -> Vec<QuickOpenRoomEntry> {
        let Some(inner) = self.borrow() else { return Vec::new(); };
        let client = crate::sliding_sync::get_client();
        let hidden = super::chat_actions::hidden_rooms();
        let mut seen = HashSet::default();
        let mut result = Vec::with_capacity(inner.all_joined_rooms.len());
        let ordered_ids = inner
            .all_known_rooms_order
            .iter()
            .chain(inner.all_joined_rooms.keys());
        for room_id in ordered_ids {
            if !seen.insert(room_id) {
                continue;
            }
            if inner.hidden_rooms.contains(room_id) || hidden.contains(room_id) {
                continue;
            }
            let Some(info) = inner.all_joined_rooms.get(room_id) else {
                continue;
            };
            if info.is_tombstoned {
                continue;
            }
            if let Some(room) = client.as_ref().and_then(|c| c.get_room(room_id)) {
                if room.state() != RoomState::Joined
                    || room.is_space()
                    || crate::moments::is_moments(&room)
                {
                    continue;
                }
            }
            result.push(inner.build_quick_open_entry(info, client.as_ref()));
        }
        result
    }

    /// Looks up quick-open metadata for a single joined room.
    pub fn quick_open_room_entry(&self, room_id: &OwnedRoomId) -> Option<QuickOpenRoomEntry> {
        let inner = self.borrow()?;
        let info = inner.all_joined_rooms.get(room_id)?;
        if info.is_tombstoned || inner.hidden_rooms.contains(room_id) {
            return None;
        }
        let client = crate::sliding_sync::get_client();
        if let Some(room) = client.as_ref().and_then(|c| c.get_room(room_id)) {
            if room.state() != RoomState::Joined
                || room.is_space()
                || crate::moments::is_moments(&room)
            {
                return None;
            }
        }
        Some(inner.build_quick_open_entry(info, client.as_ref()))
    }

    #[cfg(test)]
    pub(crate) fn insert_test_joined_room(
        &self,
        room_name_id: RoomNameId,
        is_direct: bool,
        parent_space: Option<(OwnedRoomId, &str)>,
        canonical_alias: Option<OwnedRoomAliasId>,
    ) {
        let Some(mut inner) = self.borrow_mut() else { return };
        let room_id = room_name_id.room_id().clone();
        let initial = room_name_id.to_string();
        inner.all_joined_rooms.insert(
            room_id.clone(),
            JoinedRoomInfo {
                user_power_levels: None,
                notification_mode: None,
                room_name_id,
                num_unread_messages: 0,
                num_unread_mentions: 0,
                is_marked_unread: false,
                canonical_alias,
                alt_aliases: Vec::new(),
                tags: Tags::new(),
                latest: None,
                times: Default::default(),
                room_avatar: FetchedRoomAvatar::Text(initial),
                has_been_shown: true,
                is_selected: false,
                is_direct,
                is_tombstoned: false,
                parent_space_names: Vec::new(),
            },
        );
        inner.all_known_rooms_order.retain(|id| id != &room_id);
        inner.all_known_rooms_order.push_back(room_id.clone());
        if let Some((space_id, space_name)) = parent_space {
            inner.space_names.insert(space_id.clone(), space_name.to_string());
            let entry = inner.space_map.entry(space_id).or_default();
            let mut rooms = (*entry.direct_child_rooms).clone();
            rooms.insert(room_id);
            entry.direct_child_rooms = Arc::new(rooms);
        }
        inner.refresh_room_space_names();
    }
}

/// Read-only room metadata exposed by [`RoomsListRef`] for the caption bar
/// tabs and the `"Open in a new tab..."` quick-open popover.
#[derive(Clone, Debug)]
pub struct QuickOpenRoomEntry {
    pub room_name_id: RoomNameId,
    pub room_avatar: FetchedRoomAvatar,
    pub is_direct: bool,
    pub parent_space_name: Option<String>,
    pub canonical_alias: Option<OwnedRoomAliasId>,
    pub alt_aliases: Vec<OwnedRoomAliasId>,
}

impl RoomsList {
    fn resolve_space_name(
        &self,
        space_id: &OwnedRoomId,
        client: Option<&matrix_sdk::Client>,
    ) -> Option<String> {
        if let Some(name) = self.space_names.get(space_id) {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
        if let Some(selected) = self.selected_space.as_ref()
            && selected.room_id() == space_id
        {
            let name = selected.to_string();
            if !name.trim().is_empty() {
                return Some(name);
            }
        }
        client
            .and_then(|c| c.get_room(space_id))
            .and_then(|r| r.name())
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty())
    }

    fn compute_space_names_for_room(&self, room_id: &OwnedRoomId) -> Vec<String> {
        let client = crate::sliding_sync::get_client();
        let selected = self.selected_space.as_ref().map(|s| s.room_id());
        resolve_room_space_names(room_id, &self.space_map, selected, |space_id| {
            self.resolve_space_name(space_id, client.as_ref())
        })
    }

    fn refresh_room_space_names(&mut self) -> bool {
        let client = crate::sliding_sync::get_client();
        let selected = self.selected_space.as_ref().map(|s| s.room_id().clone());
        let mut changed = false;
        let room_ids: Vec<OwnedRoomId> = self.all_joined_rooms.keys().cloned().collect();
        for room_id in room_ids {
            let names = resolve_room_space_names(&room_id, &self.space_map, selected.as_ref(), |space_id| {
                self.resolve_space_name(space_id, client.as_ref())
            });
            if let Some(room) = self.all_joined_rooms.get_mut(&room_id)
                && room.parent_space_names != names
            {
                room.parent_space_names = names;
                changed = true;
            }
        }
        let invited_ids: Vec<OwnedRoomId> = {
            let invited = self.invited_rooms.borrow();
            invited.iter().filter(|(_, ir)| !ir.is_space).map(|(id, _)| id.clone()).collect()
        };
        if !invited_ids.is_empty() {
            let mut updated_invited = Vec::with_capacity(invited_ids.len());
            for room_id in invited_ids {
                let names = resolve_room_space_names(&room_id, &self.space_map, selected.as_ref(), |space_id| {
                    self.resolve_space_name(space_id, client.as_ref())
                });
                updated_invited.push((room_id, names));
            }
            let mut invited = self.invited_rooms.borrow_mut();
            for (room_id, names) in updated_invited {
                if let Some(ir) = invited.get_mut(&room_id)
                    && ir.parent_space_names != names
                {
                    ir.parent_space_names = names;
                    changed = true;
                }
            }
        }
        changed
    }

    fn parent_space_label_for_room(
        &self,
        room_id: &OwnedRoomId,
        client: Option<&matrix_sdk::Client>,
    ) -> Option<String> {
        let mut best: Option<(usize, String)> = None;
        for (space_id, space) in &self.space_map {
            let contains = space.direct_child_rooms.contains(room_id)
                || space
                    .cached_children
                    .as_ref()
                    .is_some_and(|saved| saved.rooms.contains(room_id));
            if !contains {
                continue;
            }
            let mut parts: Vec<String> = Vec::new();
            for ancestor_id in space.parent_chain.iter() {
                if let Some(name) = self.resolve_space_name(ancestor_id, client) {
                    if !parts.contains(&name) {
                        parts.push(name);
                    }
                }
            }
            if let Some(name) = self.resolve_space_name(space_id, client) {
                if !parts.contains(&name) {
                    parts.push(name);
                }
            }
            if parts.is_empty() {
                continue;
            }
            let depth = parts.len();
            let label = parts.join(" · ");
            if best
                .as_ref()
                .is_none_or(|(best_depth, best_label)| {
                    depth > *best_depth || (depth == *best_depth && label < *best_label)
                })
            {
                best = Some((depth, label));
            }
        }
        best.map(|(_, label)| label)
    }

    fn build_quick_open_entry(
        &self,
        info: &JoinedRoomInfo,
        client: Option<&matrix_sdk::Client>,
    ) -> QuickOpenRoomEntry {
        let parent_space_name = if info.is_direct {
            None
        } else {
            self.parent_space_label_for_room(info.room_name_id.room_id(), client)
        };
        QuickOpenRoomEntry {
            room_name_id: info.room_name_id.clone(),
            room_avatar: info.room_avatar.clone(),
            is_direct: info.is_direct,
            parent_space_name,
            canonical_alias: info.canonical_alias.clone(),
            alt_aliases: info.alt_aliases.clone(),
        }
    }
}


/// The set of indexes for each room category in the the RoomsList's PortalList.
///
/// Each category's room count should be `after_rooms_index - first_room_index`.
#[derive(Clone, Copy, Debug, Default)]
struct RoomCategoryIndexes {
    /// The index of this room category's header, at which a `<CollapsibleHeader>` widget is displayed.
    ///
    /// This is an `Option` because the header is only shown if there are some rooms in this category.
    /// This is `Some` if the header should be shown (meaning there *are* rooms in this category),
    /// and `None` if the header should *not* be shown (meaning there are no rooms in this category).
    header_index: Option<usize>,
    /// The index of the first room in this category that appears immediately after the header.
    first_room_index: usize,
    /// The index after the last room in this category, which is where the next category should start.
    after_rooms_index: usize,
}

impl SpaceMapValue {
    /// Whether these are the sets it holds: a list sent again is the same `Arc`s.
    fn has_children(&self, rooms: &Arc<HashSet<OwnedRoomId>>, subspaces: &Arc<HashSet<OwnedRoomId>>, complete: bool) -> bool {
        self.has_all_children == complete
            && Arc::ptr_eq(&self.direct_child_rooms, rooms)
            && Arc::ptr_eq(&self.direct_subspaces, subspaces)
    }

    fn set_children(&mut self, rooms: &Arc<HashSet<OwnedRoomId>>, subspaces: &Arc<HashSet<OwnedRoomId>>, complete: bool) {
        self.has_all_children = complete;
        if complete { self.cached_children = None; }
        self.direct_child_rooms = Arc::clone(rooms);
        self.direct_subspaces = Arc::clone(subspaces);
    }
}

/// Every room in `parent` and in the spaces within it: a room is in it exactly
/// when `room_in_space_graph` says so. Walked once for a whole list, not per room.
fn rooms_in_space_graph<'a>(graph: &'a HashMap<OwnedRoomId, SpaceMapValue>, parent: &'a OwnedRoomId) -> HashSet<&'a OwnedRoomId> {
    let mut rooms = HashSet::default();
    let mut visited = HashSet::default();
    let mut pending = vec![parent];
    while let Some(id) = pending.pop() {
        if !visited.insert(id) {continue;}
        let Some(space) = graph.get(id) else {continue};
        rooms.extend(space.direct_child_rooms.iter());
        pending.extend(space.direct_subspaces.iter());
        if let Some(saved) = &space.cached_children {
            rooms.extend(saved.rooms.iter());
            pending.extend(saved.subspaces.iter());
        }
    }
    rooms
}

fn room_in_space_graph(graph: &HashMap<OwnedRoomId, SpaceMapValue>, parent: &OwnedRoomId, target: &OwnedRoomId) -> bool {
    let mut visited = HashSet::default();
    let mut pending = vec![parent];
    while let Some(id) = pending.pop() {
        if !visited.insert(id) {continue;}
        let Some(space) = graph.get(id) else {continue};
        if space.direct_child_rooms.contains(target) || space.cached_children.as_ref().is_some_and(|saved| saved.rooms.contains(target)) {return true;}
        pending.extend(space.direct_subspaces.iter());
        if let Some(saved) = &space.cached_children {pending.extend(saved.subspaces.iter());}
    }
    false
}

/// Returns whether `candidate` is a nested subspace reachable under `ancestor`.
fn is_subspace_in_graph(
    graph: &HashMap<OwnedRoomId, SpaceMapValue>,
    ancestor: &OwnedRoomId,
    candidate: &OwnedRoomId,
) -> bool {
    if ancestor == candidate {
        return false;
    }
    let mut visited = HashSet::default();
    let mut pending = vec![ancestor];
    while let Some(id) = pending.pop() {
        if !visited.insert(id) {
            continue;
        }
        let Some(space) = graph.get(id) else {
            continue;
        };
        if space.direct_subspaces.contains(candidate)
            || space
                .cached_children
                .as_ref()
                .is_some_and(|saved| saved.subspaces.contains(candidate))
        {
            return true;
        }
        pending.extend(space.direct_subspaces.iter());
        if let Some(saved) = &space.cached_children {
            pending.extend(saved.subspaces.iter());
        }
    }
    false
}

/// Resolves the ordered, deduplicated list of parent Space display names to show
/// as tags for `room_id`.
///
/// When `selected_space` is `Some(parent)`, `parent` itself is omitted because the
/// active Space header already names it; if `room_id` also lives inside one of its
/// nested subspaces, the closest subspace name is prioritized first, followed by
/// any other Spaces containing `room_id`.
fn resolve_room_space_names(
    room_id: &OwnedRoomId,
    graph: &HashMap<OwnedRoomId, SpaceMapValue>,
    selected_space: Option<&OwnedRoomId>,
    resolve_name: impl Fn(&OwnedRoomId) -> Option<String>,
) -> Vec<String> {
    let mut ranked: Vec<(u8, std::cmp::Reverse<usize>, String, String)> = Vec::new();
    for (space_id, space) in graph {
        if selected_space == Some(space_id) {
            continue;
        }
        let contains = space.direct_child_rooms.contains(room_id)
            || space
                .cached_children
                .as_ref()
                .is_some_and(|saved| saved.rooms.contains(room_id));
        if !contains {
            continue;
        }
        let Some(name) = resolve_name(space_id) else {
            continue;
        };
        let name = name.trim().to_owned();
        if name.is_empty() {
            continue;
        }
        let priority = match selected_space {
            Some(sel) if space.parent_chain.contains(sel) || is_subspace_in_graph(graph, sel, space_id) => 0,
            Some(_) => 1,
            None => 0,
        };
        let lower = name.to_lowercase();
        ranked.push((priority, std::cmp::Reverse(space.parent_chain.len()), lower, name));
    }
    ranked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)).then_with(|| a.2.cmp(&b.2)).then_with(|| a.3.cmp(&b.3)));
    let mut names = Vec::with_capacity(ranked.len());
    for (_, _, _, name) in ranked {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

#[cfg(test)]
mod cached_space_tests {
    use super::*;
    #[test]
    fn partial_refresh_retains_cached_paths_until_complete_and_cycles_terminate() {
        let a = ruma::room_id!("!a:test").to_owned(); let b = ruma::room_id!("!b:test").to_owned();
        let old = ruma::room_id!("!old:test").to_owned(); let fresh = ruma::room_id!("!fresh:test").to_owned();
        let mut graph: HashMap<_, _> = [
            (a.clone(), SpaceMapValue {cached_children: Some(SavedSpace {subspaces: [b.clone()].into_iter().collect(), ..Default::default()}), ..Default::default()}),
            (b.clone(), SpaceMapValue {cached_children: Some(SavedSpace {rooms: [old.clone()].into_iter().collect(), subspaces: [a.clone()].into_iter().collect(), ..Default::default()}), ..Default::default()}),
        ].into_iter().collect();
        let fresh_rooms = Arc::new([fresh.clone()].into_iter().collect::<HashSet<_>>());
        let no_subspaces = Arc::new(HashSet::default());
        graph.get_mut(&b).unwrap().set_children(&fresh_rooms, &no_subspaces, false);
        assert!(room_in_space_graph(&graph, &a, &old));
        assert!(room_in_space_graph(&graph, &a, &fresh));
        assert!(!room_in_space_graph(&graph, &a, &ruma::room_id!("!missing:test").to_owned()));
        graph.get_mut(&b).unwrap().set_children(&fresh_rooms, &no_subspaces, true);
        assert!(!room_in_space_graph(&graph, &a, &old));
        assert!(room_in_space_graph(&graph, &a, &fresh));
        assert!(graph[&b].has_all_children && graph[&b].cached_children.is_none());
    }

    #[test]
    fn a_space_flattened_once_holds_exactly_the_rooms_found_one_by_one() {
        let id = |id: &str| OwnedRoomId::try_from(id).unwrap();
        let (a, b, c) = (id("!a:test"), id("!b:test"), id("!c:test"));
        let rooms = ["!r1:test", "!r2:test", "!r3:test", "!r4:test", "!outside:test"].map(id);
        let sets = |ids: &[&OwnedRoomId]| Arc::new(ids.iter().map(|id| (*id).clone()).collect::<HashSet<_>>());
        // a holds r1 and b; b holds r2, c and (saved) r3 and a again; c holds r4; nothing holds outside.
        let graph: HashMap<_, _> = [
            (a.clone(), SpaceMapValue {direct_child_rooms: sets(&[&rooms[0]]), direct_subspaces: sets(&[&b]), ..Default::default()}),
            (b.clone(), SpaceMapValue {direct_child_rooms: sets(&[&rooms[1]]), direct_subspaces: sets(&[&c]),
                cached_children: Some(SavedSpace {rooms: [rooms[2].clone()].into_iter().collect(), subspaces: [a.clone()].into_iter().collect(), ..Default::default()}), ..Default::default()}),
            (c.clone(), SpaceMapValue {direct_child_rooms: sets(&[&rooms[3]]), ..Default::default()}),
        ].into_iter().collect();
        for parent in [&a, &b, &c, &id("!unknown:test")] {
            let flat = rooms_in_space_graph(&graph, parent);
            for room in &rooms {
                assert_eq!(flat.contains(room), room_in_space_graph(&graph, parent, room), "{parent} {room}");
            }
        }
    }

    #[test]
    fn the_same_children_sent_again_are_known_by_their_pointers() {
        let rooms = Arc::new([OwnedRoomId::try_from("!r:test").unwrap()].into_iter().collect::<HashSet<_>>());
        let subspaces = Arc::new(HashSet::default());
        let mut space = SpaceMapValue::default();
        space.set_children(&rooms, &subspaces, false);
        assert!(space.has_children(&rooms, &subspaces, false));
        assert!(!space.has_children(&rooms, &subspaces, true));
        assert!(!space.has_children(&Arc::new((*rooms).clone()), &subspaces, false), "equal sets rebuilt are a new list");
    }

    #[test]
    fn space_tags_resolve_startup_cache_multi_space_and_prioritize_active_subspace() {
        let id = |s: &str| OwnedRoomId::try_from(s).unwrap();
        let (parent, sub, other) = (id("!parent:test"), id("!sub:test"), id("!other:test"));
        let room_general = id("!general:test");
        let room_sub = id("!subroom:test");
        let room_multi = id("!multi:test");

        let names: HashMap<OwnedRoomId, String> = [
            (parent.clone(), "Hagency Community".into()),
            (sub.clone(), "Design Team".into()),
            (other.clone(), "Alpha Org".into()),
        ]
        .into_iter()
        .collect();

        let mut graph: HashMap<OwnedRoomId, SpaceMapValue> = HashMap::default();
        // Parent loaded from startup cache (`cached_children`) before live `UpdatedChildren`.
        graph.insert(
            parent.clone(),
            SpaceMapValue {
                cached_children: Some(SavedSpace {
                    parent_chain: vec![],
                    rooms: [room_general.clone(), room_multi.clone()].into_iter().collect(),
                    subspaces: [sub.clone()].into_iter().collect(),
                }),
                ..Default::default()
            },
        );
        // Subspace under parent containing `room_sub` (and also `room_multi`).
        let mut sub_chain = ParentChain::new();
        sub_chain.push(parent.clone());
        graph.insert(
            sub.clone(),
            SpaceMapValue {
                parent_chain: sub_chain,
                direct_child_rooms: Arc::new([room_sub.clone(), room_multi.clone()].into_iter().collect()),
                ..Default::default()
            },
        );
        // Unrelated space also containing `room_multi`.
        graph.insert(
            other.clone(),
            SpaceMapValue {
                direct_child_rooms: Arc::new([room_multi.clone()].into_iter().collect()),
                ..Default::default()
            },
        );

        let resolve = |space_id: &OwnedRoomId| names.get(space_id).cloned();

        // Global view (`selected_space = None`): startup cache resolves immediately.
        assert_eq!(
            resolve_room_space_names(&room_general, &graph, None, resolve),
            vec!["Hagency Community".to_string()]
        );
        // Multi-space room in global view: deeper direct subspace first, then alphabetical.
        assert_eq!(
            resolve_room_space_names(&room_multi, &graph, None, resolve),
            vec![
                "Design Team".to_string(),
                "Alpha Org".to_string(),
                "Hagency Community".to_string(),
            ]
        );
        // Viewing `parent`: direct child rooms omit the redundant `parent` tag.
        assert_eq!(
            resolve_room_space_names(&room_general, &graph, Some(&parent), resolve),
            Vec::<String>::new()
        );
        // Viewing `parent`: a room inside `sub` (and `parent`, `other`) omits redundant
        // `parent`, prioritizing nested subspace `sub` first, then unrelated `other`.
        assert_eq!(
            resolve_room_space_names(&room_multi, &graph, Some(&parent), resolve),
            vec![
                "Design Team".to_string(),
                "Alpha Org".to_string(),
            ]
        );
        // Viewing `parent`: a room inside subspace `sub` keeps its distinguishing subspace tag.
        assert_eq!(
            resolve_room_space_names(&room_sub, &graph, Some(&parent), resolve),
            vec!["Design Team".to_string()]
        );
        // Viewing `sub` directly: `sub` itself is omitted so the room has no redundant tag.
        assert_eq!(
            resolve_room_space_names(&room_sub, &graph, Some(&sub), resolve),
            Vec::<String>::new()
        );
    }

    #[test]
    fn selecting_space_hides_redundant_current_space_tag_and_returning_to_all_chats_restores_it() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut list = cx.with_vm(|vm| {
            crate::theme::tests::install(vm, crate::theme::Selection::default());
            crate::app::register_widgets(vm);
            let value = script_eval!(vm, { mod.widgets.RoomsList {} });
            RoomsList::script_from_value(vm, value)
        });

        let id = |s: &str| OwnedRoomId::try_from(s).unwrap();
        let parent_id = id("!parent:test");
        let sub_id = id("!sub:test");
        let room_general = id("!general:test");
        let room_sub = id("!design:test");

        let make_joined = |room_id: &OwnedRoomId, name: &str| JoinedRoomInfo {
            user_power_levels: None,
            notification_mode: None,
            room_name_id: RoomNameId::new(
                matrix_sdk::RoomDisplayName::Named(name.into()),
                room_id.clone(),
            ),
            num_unread_messages: 0,
            num_unread_mentions: 0,
            is_marked_unread: false,
            canonical_alias: None,
            alt_aliases: Vec::new(),
            tags: Tags::new(),
            latest: None,
            times: Default::default(),
            room_avatar: FetchedRoomAvatar::Text(name.into()),
            has_been_shown: true,
            is_selected: false,
            is_direct: false,
            is_tombstoned: false,
            parent_space_names: Vec::new(),
        };

        list.all_joined_rooms.insert(room_general.clone(), make_joined(&room_general, "general"));
        list.all_joined_rooms.insert(room_sub.clone(), make_joined(&room_sub, "design"));
        list.all_known_rooms_order.push_back(room_general.clone());
        list.all_known_rooms_order.push_back(room_sub.clone());
        list.space_names.insert(parent_id.clone(), "Hagency Community".into());
        list.space_names.insert(sub_id.clone(), "Design Team".into());

        let mut sub_chain = ParentChain::new();
        sub_chain.push(parent_id.clone());
        list.space_map.insert(
            parent_id.clone(),
            SpaceMapValue {
                is_fully_paginated: true,
                has_all_children: true,
                direct_child_rooms: Arc::new([room_general.clone()].into_iter().collect()),
                direct_subspaces: Arc::new([sub_id.clone()].into_iter().collect()),
                ..Default::default()
            },
        );
        list.space_map.insert(
            sub_id.clone(),
            SpaceMapValue {
                is_fully_paginated: true,
                has_all_children: true,
                parent_chain: sub_chain,
                direct_child_rooms: Arc::new([room_sub.clone()].into_iter().collect()),
                ..Default::default()
            },
        );
        list.refresh_room_space_names();

        // Global All Chats view shows parent Space tags on both rooms.
        assert_eq!(
            list.all_joined_rooms[&room_general].parent_space_names,
            vec!["Hagency Community".to_string()]
        );
        assert_eq!(
            list.all_joined_rooms[&room_sub].parent_space_names,
            vec!["Design Team".to_string()]
        );

        // Selecting "Hagency Community" hides the redundant tag on direct child `general`
        // while keeping the distinguishing subspace tag on `design`.
        let parent_name_id = RoomNameId::new(
            matrix_sdk::RoomDisplayName::Named("Hagency Community".into()),
            parent_id.clone(),
        );
        let select_space = cx.capture_actions(|cx| {
            cx.action(NavigationBarAction::TabSelected(SelectedTab::Space {
                space_name_id: parent_name_id.clone(),
            }));
        });
        list.handle_event(&mut cx, &Event::Actions(select_space), &mut Scope::empty());
        assert_eq!(
            list.selected_space.as_ref().map(|s| s.room_id()),
            Some(&parent_id)
        );
        assert!(
            list.all_joined_rooms[&room_general].parent_space_names.is_empty(),
            "direct child room inside selected Space must not show redundant Space tag"
        );
        assert_eq!(
            list.all_joined_rooms[&room_sub].parent_space_names,
            vec!["Design Team".to_string()]
        );

        // Returning to All Chats restores the Space tag on `general`.
        let back_to_home = cx.capture_actions(|cx| {
            cx.action(NavigationBarAction::TabSelected(SelectedTab::Home));
        });
        list.handle_event(&mut cx, &Event::Actions(back_to_home), &mut Scope::empty());
        assert!(list.selected_space.is_none());
        assert_eq!(
            list.all_joined_rooms[&room_general].parent_space_names,
            vec!["Hagency Community".to_string()]
        );
    }

    #[test]
    fn room_search_matches_parent_space_names() {
        let (filter, _) = RoomDisplayFilterBuilder::new()
            .set_keywords("community".into())
            .set_filter_criteria(RoomFilterCriteria::All)
            .build();
        let in_space = JoinedRoomInfo {
            user_power_levels: None,
            notification_mode: None,
            room_name_id: RoomNameId::new(
                matrix_sdk::RoomDisplayName::Named("general".into()),
                ruma::room_id!("!gen:test").to_owned(),
            ),
            num_unread_messages: 0,
            num_unread_mentions: 0,
            is_marked_unread: false,
            canonical_alias: None,
            alt_aliases: Vec::new(),
            tags: Tags::new(),
            latest: None,
            times: Default::default(),
            room_avatar: FetchedRoomAvatar::Text("g".into()),
            has_been_shown: true,
            is_selected: false,
            is_direct: false,
            is_tombstoned: false,
            parent_space_names: vec!["Hagency Community".into()],
        };
        let standalone = JoinedRoomInfo {
            room_name_id: RoomNameId::new(
                matrix_sdk::RoomDisplayName::Named("general".into()),
                ruma::room_id!("!solo:test").to_owned(),
            ),
            parent_space_names: Vec::new(),
            ..in_space
        };
        let in_space_again = JoinedRoomInfo {
            user_power_levels: None,
            notification_mode: None,
            room_name_id: RoomNameId::new(
                matrix_sdk::RoomDisplayName::Named("general".into()),
                ruma::room_id!("!gen:test").to_owned(),
            ),
            num_unread_messages: 0,
            num_unread_mentions: 0,
            is_marked_unread: false,
            canonical_alias: None,
            alt_aliases: Vec::new(),
            tags: Tags::new(),
            latest: None,
            times: Default::default(),
            room_avatar: FetchedRoomAvatar::Text("g".into()),
            has_been_shown: true,
            is_selected: false,
            is_direct: false,
            is_tombstoned: false,
            parent_space_names: vec!["Hagency Community".into()],
        };
        assert!(filter(&in_space_again), "searching by Space name matches rooms in that Space");
        assert!(!filter(&standalone), "standalone rooms without matching name or Space do not match");
    }

    #[test]
    fn toggling_unimplemented_header_categories_does_not_panic() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut list = cx.with_vm(|vm| {
            crate::theme::tests::install(vm, crate::theme::Selection::default());
            crate::app::register_widgets(vm);
            let value = script_eval!(vm, { mod.widgets.RoomsList {} });
            RoomsList::script_from_value(vm, value)
        });
        for category in [
            HeaderCategory::Favorites,
            HeaderCategory::LowPriority,
            HeaderCategory::LeftRooms,
            HeaderCategory::None,
        ] {
            let actions = cx.capture_actions(|cx| {
                cx.widget_action(WidgetUid(99), CollapsibleHeaderAction::Toggled { category });
            });
            list.handle_event(&mut cx, &Event::Actions(actions), &mut Scope::empty());
        }
    }
}

#[cfg(test)]
mod batch_tests {
    use super::*;
    use crate::utils::VecDiff;

    #[tokio::test]
    async fn a_moved_room_reaches_the_ui_as_one_batch() {
        while PENDING_ROOM_UPDATES.pop().is_some() {}
        let room: OwnedRoomId = "!moved:example.org".try_into().unwrap();
        let batch = hold_rooms_list_updates().await;
        enqueue_rooms_list_update(RoomsListUpdate::RoomOrderUpdate(VecDiff::Remove { index: 3 }));
        assert!(ROOM_LIST_BATCHES.try_write().is_err(), "the UI must not see the Remove alone");
        enqueue_rooms_list_update(RoomsListUpdate::RoomOrderUpdate(VecDiff::Insert { index: 0, value: room.clone() }));
        drop(batch);
        let _drain = ROOM_LIST_BATCHES.try_write().expect("an ended batch lets the UI drain");
        assert!(matches!(PENDING_ROOM_UPDATES.pop(), Some(RoomsListUpdate::RoomOrderUpdate(VecDiff::Remove { index: 3 }))));
        assert!(matches!(PENDING_ROOM_UPDATES.pop(), Some(RoomsListUpdate::RoomOrderUpdate(VecDiff::Insert { index: 0, value })) if value == room));
        assert!(PENDING_ROOM_UPDATES.pop().is_none());
    }

    #[tokio::test]
    async fn a_batch_waits_while_the_ui_drains() {
        let drain = ROOM_LIST_BATCHES.try_write().unwrap();
        let mut next = Box::pin(hold_rooms_list_updates());
        assert!(futures::FutureExt::now_or_never(&mut next).is_none(), "no batch opens mid-drain");
        drop(drain);
        let _batch = next.await;
    }
}
