//! One ephemeral typing view per visible timeline. Matrix leases, local
//! submissions and authoritative executions have independent lifetimes.
use crate::sliding_sync::TimelineKind;
use makepad_widgets::WidgetUid;
use matrix_sdk_ui::timeline::{EventSendState, EventTimelineItem, MsgLikeKind, TimelineItemContent};
use std::{
    collections::{HashSet, HashMap},
    time::{Duration, Instant},
};
use uuid::Uuid;

type Person = (String, String);
type Key = (String, String); // trigger event and Agent MXID

#[derive(Clone, Debug)]
pub(crate) struct Sent {
    pub id: Uuid,
    pub screen: WidgetUid,
    pub epoch: u64,
    pub kind: TimelineKind,
    pub agents: Vec<Person>,
}

#[derive(Clone, Debug)]
pub(crate) struct Queued {
    pub id: Uuid,
    pub transaction: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Run {
    pub event: String,
    pub agent: String,
    pub name: String,
    pub active: bool,
}

pub(crate) fn in_scope(room: &str, thread: &str, root: &str, event: &str) -> bool {
    if thread.is_empty() {
        root.is_empty() || root == room || root == event
    } else {
        thread == root
    }
}

struct Waiting {
    id: Uuid,
    agents: Vec<Person>,
    transaction: Option<String>,
    trigger: Option<String>,
    local_item: Option<String>,
    expires: Instant,
}

#[derive(Default)]
pub(crate) struct State {
    waiting: Vec<Waiting>,
    remote: Vec<Person>,
    remote_until: Option<Instant>,
    active: HashSet<Key>,
    replied: HashSet<Key>,
    recent: HashSet<String>,
    initialized: bool,
    newest_ms: u64,
    shown: Vec<String>,
    next: Option<Instant>,
}

impl State {
    pub fn renew(&mut self) {
        self.next = Some(Instant::now());
    }

    pub fn sent(&mut self, sent: &Sent, now: Instant) {
        self.waiting.push(Waiting {
            id: sent.id,
            agents: sent.agents.clone(),
            transaction: None,
            trigger: None,
            local_item: None,
            expires: now + Duration::from_secs(20),
        });
    }

    pub fn queued(&mut self, q: &Queued) -> bool {
        let Some(i) = self.waiting.iter().position(|w| w.id == q.id) else {
            return false;
        };
        if q.transaction.is_none() {
            self.waiting.remove(i);
        } else {
            self.waiting[i].transaction = q.transaction.clone();
        }
        true
    }

    pub fn remote(&mut self, users: Vec<Person>, now: Instant) {
        self.remote_until = (!users.is_empty())
            .then(|| now + Duration::from_secs_f64(crate::room::typing_notice::STALE_TYPING_SECS));
        self.remote = users;
    }

    fn echo(&mut self, transaction: &str, event: Option<&str>, failed: bool) {
        self.waiting.retain_mut(|w| {
            if w.transaction.as_deref() != Some(transaction) {
                return true;
            }
            if let Some(id) = event {
                w.trigger = Some(id.into());
            }
            !failed
        });
    }

    fn reply(&mut self, agent: &str, trigger: Option<&str>) {
        self.remote.retain(|(id, _)| id != agent);
        for w in &mut self.waiting {
            if trigger.is_none() || w.trigger.is_none() || w.trigger.as_deref() == trigger {
                w.agents.retain(|(id, _)| id != agent);
                if let Some(event) = &w.trigger {
                    self.replied.insert((event.clone(), agent.into()));
                }
            }
        }
        self.waiting.retain(|w| !w.agents.is_empty());
        self.replied.extend(
            self.active
                .iter()
                .filter(|(event, id)| id == agent && trigger.is_none_or(|t| t == event))
                .cloned(),
        );
        if let Some(event) = trigger {
            self.replied.insert((event.into(), agent.into()));
        }
    }

    // Newest first. Ignore history loads and redraws of the same response.
    pub fn observe<'a>(
        &mut self,
        events: impl Iterator<Item = (&'a str, &'a EventTimelineItem)>,
        thread: Option<&str>,
    ) {
        let mut recent = HashSet::new();
        let mut replies = Vec::new();
        let mut newest = self.newest_ms;
        for (item, event) in events.take(128) {
            let id = event.event_id().map(|id| id.as_str());
            let at = u64::from(event.timestamp().get());
            if id.is_some() {
                newest = newest.max(at);
            }
            if event.is_own() && !self.waiting.is_empty() {
                if let Some(tx) = event.transaction_id() {
                    // The SDK can replace a local item by its remote echo
                    // without emitting a separate Sent state.
                    if let Some(wait) = self
                        .waiting
                        .iter_mut()
                        .find(|w| w.transaction.as_deref() == Some(tx.as_str()))
                    {
                        wait.local_item = Some(item.to_owned());
                    }
                    self.echo(
                        tx.as_str(),
                        id,
                        matches!(
                            event.send_state(),
                            Some(EventSendState::SendingFailed { .. })
                        ),
                    );
                } else if let Some(wait) = self
                    .waiting
                    .iter_mut()
                    .find(|w| w.local_item.as_deref() == Some(item))
                {
                    wait.trigger = id.map(str::to_owned);
                } else if let Some(unsigned) = event.original_json().and_then(|raw| {
                    raw.get_field::<serde_json::Value>("unsigned")
                        .ok()
                        .flatten()
                }) && let Some(tx) = unsigned["transaction_id"].as_str()
                {
                    self.echo(tx, id, false);
                }
            }
            let Some(id) = id else { continue };
            let TimelineItemContent::MsgLike(msg) = event.content() else {
                continue;
            };
            let root = msg.thread_root.as_ref().map(|r| r.as_str());
            // A group request sent in the main room typically receives the
            // Agent's answer in a new thread rooted at the triggering event.
            if thread.is_some() && root != thread {
                continue;
            }
            let MsgLikeKind::Message(message) = &msg.kind else {
                continue;
            };
            if message.msgtype().msgtype() != "m.text"
                || !::hagency::agent_questions::is_agent(event.sender().as_str())
            {
                continue;
            }
            #[cfg(feature = "agent_chat")]
            if crate::agent_chat::reply::event_is_live(event) {
                continue;
            }
            recent.insert(id.to_owned());
            if self.initialized && !self.recent.contains(id) {
                let parent = msg.in_reply_to.as_ref().map(|r| r.event_id.as_str());
                let trigger = if thread.is_none() {
                    root.or(parent)
                } else {
                    parent.filter(|p| Some(*p) != thread)
                };
                replies.push((event.sender().as_str(), trigger, root, at));
            }
        }
        // Resolve outgoing transaction IDs first, including requests and
        // answers delivered together by the same sync.
        for (agent, trigger, root, at) in replies {
            let matched = trigger.is_some()
                && (self
                    .active
                    .iter()
                    .any(|(e, id)| id == agent && Some(e.as_str()) == trigger)
                    || self.waiting.iter().any(|w| w.trigger.as_deref() == trigger));
            if !matched && ((thread.is_none() && root.is_some()) || at < self.newest_ms) {
                continue;
            }
            self.reply(agent, trigger);
        }
        self.newest_ms = newest;
        self.recent = recent;
        self.initialized = true;
    }

    pub fn update(
        &mut self,
        runs: Vec<Run>,
        now: Instant,
    ) -> Option<(&[String], Option<Duration>)> {
        if self.remote_until.is_some_and(|t| now >= t) {
            self.remote.clear();
            self.remote_until = None;
        }
        self.waiting.retain(|w| w.expires > now);
        let mut active = HashMap::new();
        let mut ended = HashSet::new();
        for r in runs {
            let key = (r.event, r.agent);
            if r.active {
                active.insert(key, r.name);
            } else {
                ended.insert(key);
            }
        }
        self.replied.retain(|k| active.contains_key(k));
        active.retain(|k, _| !ended.contains(k) && !self.replied.contains(k));
        for w in &mut self.waiting {
            if let Some(event) = &w.trigger {
                w.agents.retain(|(id, _)| {
                    let done = ended.contains(&(event.clone(), id.clone()));
                    if done {
                        self.remote.retain(|(other, _)| other != id);
                    }
                    !done
                });
            }
        }
        self.waiting.retain(|w| !w.agents.is_empty());
        for key in self.active.intersection(&ended) {
            self.remote.retain(|(id, _)| id != &key.1);
        }
        self.active = active.keys().cloned().collect();
        let mut ids = HashSet::new();
        let mut names = Vec::new();
        let mut add = |id: &str, name: &str| {
            let name = if name.trim().is_empty() {
                id
            } else {
                name.trim()
            };
            if ids.insert(id.to_owned())
                && !names.iter().any(|n: &String| n.eq_ignore_ascii_case(name))
            {
                names.push(name.to_owned());
            }
        };
        for (id, name) in self
            .remote
            .iter()
            .chain(self.waiting.iter().flat_map(|w| &w.agents))
        {
            add(id, name);
        }
        let mut agents = active.into_iter().collect::<Vec<_>>();
        agents.sort_by(|a, b| a.0.cmp(&b.0));
        for ((_, id), name) in agents {
            add(&id, &name);
        }
        let deadline = self
            .waiting
            .iter()
            .map(|w| w.expires)
            .chain(self.remote_until)
            .min();
        let due = self.next.is_some_and(|n| n <= now);
        if names.is_empty() {
            self.remote_until = None;
        }
        if self.shown == names && !due && deadline.is_none_or(|d| self.next.is_some_and(|n| n <= d))
        {
            return None;
        }
        self.shown = names;
        let renew = now + Duration::from_secs(10);
        self.next = (!self.shown.is_empty()).then(|| deadline.unwrap_or(renew).min(renew));
        Some((
            &self.shown,
            self.next.map(|n| n.saturating_duration_since(now)),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: &str = "@_hagency_agt_alpha:test";
    fn waiting(state: &mut State, now: Instant, tx: &str) -> Uuid {
        let id = Uuid::new_v4();
        state.sent(
            &Sent {
                id,
                epoch: 2,
                screen: WidgetUid(1),
                kind: TimelineKind::MainRoom {
                    room_id: "!r:test".try_into().unwrap(),
                },
                agents: vec![(A.into(), "Anna".into())],
            },
            now,
        );
        assert!(state.queued(&Queued {
            id,
            transaction: Some(tx.into())
        }));
        id
    }
    fn run(active: bool) -> Run {
        Run {
            event: "$trigger".into(),
            agent: A.into(),
            name: "Anna".into(),
            active,
        }
    }

    #[test]
    fn instant_then_expired_or_failed_and_independent_concurrent_sends() {
        let now = Instant::now();
        let mut state = State::default();
        let id = waiting(&mut state, now, "a");
        assert_eq!(state.update(vec![], now).unwrap().0, ["Anna"]);
        waiting(&mut state, now, "b");
        state.echo("b", None, true);
        assert_eq!(state.waiting.len(), 1);
        assert_eq!(state.waiting[0].id, id);
        assert!(state.queued(&Queued {
            id,
            transaction: None
        }));
        assert!(state.update(vec![], now).unwrap().0.is_empty());
        waiting(&mut state, now, "c");
        assert_eq!(state.update(vec![], now).unwrap().0, ["Anna"]);
        assert!(
            state
                .update(vec![], now + Duration::from_secs(20))
                .unwrap()
                .0
                .is_empty()
        );
    }
    #[test]
    fn matrix_and_agent_names_merge_independent_leases_and_terminal_wins() {
        let now = Instant::now();
        let mut state = State::default();
        waiting(&mut state, now, "abc");
        state.echo("abc", Some("$trigger"), false);
        state.remote(
            vec![
                (A.into(), "Anna".into()),
                ("@b:s".into(), "Bob".into()),
                ("@alias:s".into(), "anna".into()),
            ],
            now,
        );
        let mut same = run(true);
        same.name = "Another name".into();
        assert_eq!(
            state.update(vec![same, run(true)], now).unwrap().0,
            ["Anna", "Bob"]
        );
        for seconds in [10, 20, 30, 40] {
            let (names, delay) = state
                .update(vec![run(true)], now + Duration::from_secs(seconds))
                .unwrap();
            assert_eq!(names.len(), if seconds < 30 { 2 } else { 1 });
            assert_eq!(delay, Some(Duration::from_secs(10)));
        }
        assert!(
            state
                .update(vec![run(false), run(true)], now + Duration::from_secs(41))
                .unwrap()
                .0
                .is_empty()
        );
    }

    #[test]
    fn matching_block_or_reply_clears_optimism_without_stale_busy_resurrection() {
        let now = Instant::now();
        for reply in [false, true] {
            let mut state = State::default();
            waiting(&mut state, now, "tx");
            state.echo("tx", Some("$trigger"), false);
            state.remote(vec![(A.into(), "Anna".into())], now);
            let mut old = run(false);
            old.event = "$old".into();
            assert_eq!(state.update(vec![old], now).unwrap().0, ["Anna"]);
            if reply {
                state.reply(A, Some("$trigger"));
                assert!(state.update(vec![run(true)], now).unwrap().0.is_empty());
                assert!(state.update(vec![run(true)], now).is_none());
            } else {
                assert!(state.update(vec![run(false)], now).unwrap().0.is_empty());
            }
        }
    }
    #[test]
    fn thread_status_is_scoped_and_direct_chat_uses_room_as_root() {
        assert!(in_scope("!r:s", "", "!r:s", "$a"));
        assert!(in_scope("!r:s", "", "$a", "$a"));
        assert!(!in_scope("!r:s", "", "$other", "$a"));
        assert!(in_scope("!r:s", "$root", "$root", "$a"));
        assert!(!in_scope("!r:s", "$root", "$other", "$a"));
    }
}
