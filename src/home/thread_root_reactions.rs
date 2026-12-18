//! Live reactions on a thread's root message, for the thread's own timeline.
//!
//! The SDK routes a reaction into a thread timeline only when the reacted-to
//! event is *inside* the thread. A reaction to the root itself has no thread
//! relation, so a thread timeline shows the root's reactions as they were when
//! it opened and never again. This watcher follows the room's event cache and
//! sends the root's current reactions to the thread timeline whenever a
//! reaction or redaction arrives.

use std::time::Duration;

use eyeball_im::VectorDiff;
use matrix_sdk::{Client, event_cache::RoomEventCacheUpdate};
use matrix_sdk_ui::timeline::{ReactionInfo, ReactionsByKeyBySender};
use ruma::{
    OwnedEventId, OwnedRoomId,
    events::{
        AnySyncMessageLikeEvent, AnySyncTimelineEvent, SyncMessageLikeEvent,
        relation::RelationType,
    },
};
use tokio::sync::broadcast::error::RecvError;

use crate::{home::room_screen::TimelineUpdate, timeline_updates::Sender};

/// How often an idle watcher checks whether its thread timeline still exists.
const LIVENESS_CHECK: Duration = Duration::from_secs(30);

/// Starts following the root's reactions until the thread timeline goes away.
pub(crate) fn watch(room_id: OwnedRoomId, root: OwnedEventId, sender: Sender) {
    let Some(client) = crate::sliding_sync::get_client() else { return };
    crate::account_session::spawn(follow(client, room_id, root, sender));
}

async fn follow(client: Client, room_id: OwnedRoomId, root: OwnedEventId, sender: Sender) {
    let Ok((cache, _drop_handles)) = crate::sliding_sync::event_cache(&client).room(&room_id).await else { return };
    let Ok((_, mut updates)) = cache.subscribe().await else { return };
    let mut liveness = tokio::time::interval(LIVENESS_CHECK);
    liveness.tick().await;
    loop {
        let changed = tokio::select! {
            update = updates.recv() => match update {
                Ok(RoomEventCacheUpdate::UpdateTimelineEvents(diffs)) => diffs.diffs.iter().any(diff_may_change_reactions),
                Ok(_) => false,
                // Missed updates may have held a reaction.
                Err(RecvError::Lagged(_)) => true,
                Err(RecvError::Closed) => return,
            },
            _ = liveness.tick() => {
                if sender.is_closed() { return }
                false
            }
        };
        if !changed { continue }
        let Ok(Some((_, related))) = cache.find_event_with_relations(&root, Some(vec![RelationType::Annotation])).await else { continue };
        let reactions = reactions_from(related.iter().map(|event| event.raw().deserialize().ok()));
        if sender.send(TimelineUpdate::ThreadRootReactions(reactions)).is_err() { return }
        makepad_widgets::SignalToUI::set_ui_signal();
    }
}

/// Whether `diff` brings in an event that can add or remove a reaction.
fn diff_may_change_reactions(diff: &VectorDiff<matrix_sdk::deserialized_responses::TimelineEvent>) -> bool {
    match diff {
        VectorDiff::Append { values } | VectorDiff::Reset { values } => values.iter().any(may_change_reactions),
        VectorDiff::PushFront { value } | VectorDiff::PushBack { value }
        | VectorDiff::Insert { value, .. } | VectorDiff::Set { value, .. } => may_change_reactions(value),
        // A removal can only hide reactions, and a timeline reset arrives as `Reset`.
        _ => false,
    }
}

/// Whether `event` can add or remove a reaction.
fn may_change_reactions(event: &matrix_sdk::deserialized_responses::TimelineEvent) -> bool {
    matches!(
        event.raw().get_field::<String>("type").ok().flatten().as_deref(),
        Some("m.reaction" | "m.room.redaction")
    )
}

/// Groups the live (unredacted) reactions among `events` by key, then sender.
fn reactions_from(events: impl Iterator<Item = Option<AnySyncTimelineEvent>>) -> ReactionsByKeyBySender {
    let mut reactions = ReactionsByKeyBySender::default();
    for event in events.flatten() {
        let AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::Reaction(SyncMessageLikeEvent::Original(reaction))) = event else { continue };
        reactions
            .entry(reaction.content.relates_to.key)
            .or_default()
            .insert(reaction.sender, ReactionInfo { timestamp: reaction.origin_server_ts, send_state: None });
    }
    reactions
}

/// The root's reactions to show: the live ones, plus this device's own reactions
/// that are still being sent, which the event cache does not hold yet.
pub(crate) fn merged(live: &ReactionsByKeyBySender, shown: &ReactionsByKeyBySender) -> ReactionsByKeyBySender {
    let mut reactions = live.clone();
    for (key, senders) in shown.iter() {
        for (sender, info) in senders.iter().filter(|(_, info)| info.send_state.is_some()) {
            reactions.entry(key.clone()).or_default().entry(sender.clone()).or_insert_with(|| info.clone());
        }
    }
    reactions
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruma::serde::Raw;
    use serde_json::json;

    fn event(value: serde_json::Value) -> Option<AnySyncTimelineEvent> {
        Raw::<AnySyncTimelineEvent>::from_json_string(value.to_string()).unwrap().deserialize().ok()
    }

    fn reaction(id: &str, sender: &str, key: &str) -> Option<AnySyncTimelineEvent> {
        event(json!({
            "type": "m.reaction", "event_id": id, "sender": sender, "origin_server_ts": 1,
            "content": {"m.relates_to": {"rel_type": "m.annotation", "event_id": "$root", "key": key}},
        }))
    }

    #[test]
    fn live_reactions_group_by_key_and_skip_redacted_ones() {
        let redacted = event(json!({
            "type": "m.reaction", "event_id": "$gone", "sender": "@c:x", "origin_server_ts": 1,
            "content": {}, "unsigned": {"redacted_because": {
                "type": "m.room.redaction", "event_id": "$r", "sender": "@c:x", "origin_server_ts": 2,
                "redacts": "$gone", "content": {"redacts": "$gone"},
            }},
        }));
        let reactions = reactions_from(
            [reaction("$1", "@a:x", "🎉"), reaction("$2", "@b:x", "👍"), reaction("$3", "@a:x", "👍"), redacted].into_iter(),
        );
        assert_eq!(reactions.keys().collect::<Vec<_>>(), ["🎉", "👍"]);
        assert_eq!(reactions["👍"].len(), 2);
        assert_eq!(reactions["🎉"].len(), 1);
    }

    #[test]
    fn own_reactions_still_sending_stay_visible() {
        let live = reactions_from([reaction("$1", "@a:x", "🎉")].into_iter());
        let mut shown = ReactionsByKeyBySender::default();
        let user: ruma::OwnedUserId = "@me:x".try_into().unwrap();
        shown.entry("👍".into()).or_default().insert(user.clone(), ReactionInfo {
            timestamp: ruma::MilliSecondsSinceUnixEpoch(1u32.into()),
            send_state: Some(matrix_sdk_ui::timeline::EventSendState::NotSentYet { progress: None }),
        });
        shown.entry("🎉".into()).or_default().insert("@old:x".try_into().unwrap(), ReactionInfo {
            timestamp: ruma::MilliSecondsSinceUnixEpoch(1u32.into()),
            send_state: None,
        });
        let merged = merged(&live, &shown);
        assert!(merged["👍"].contains_key(&user), "a reaction still being sent is kept");
        assert_eq!(merged["🎉"].len(), 1, "a sent reaction comes from the live set only");
    }
}
