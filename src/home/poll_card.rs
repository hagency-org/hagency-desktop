//! Native Matrix polls. Keep unsent multiple-choice selections local to this event.
use makepad_widgets::*;
use matrix_sdk::ruma::{OwnedEventId, OwnedRoomId, events::poll::start::PollKind};
use matrix_sdk_ui::timeline::{EventTimelineItem, PollState};
use crate::sliding_sync::{MatrixRequest, current_user_id, submit_async_request};

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    mod.widgets.PollAnswerButton = RobrixNeutralIconButton {
        width: Fill, height: Fit, padding: 10
        align: Align{x: 0, y: 0.5}
        icon_walk: Walk{width: 0, height: 0}
        draw_bg +: {color: mod.widgets.RINX_FIELD, border_radius: 6}
    }
    mod.widgets.PollCard = set_type_default() do #(PollCard::register_widget(vm)) {
        ..mod.widgets.RoundedView
        width: Fill{max: 520}, height: Fit, flow: Down, spacing: 8
        margin: 10, padding: 14
        draw_bg +: {
            color: mod.widgets.RINX_SURFACE, border_size: 1
            border_color: mod.widgets.RINX_BORDER, border_radius: 10
        }
        author := Label {width: Fill, height: Fit, draw_text.color: mod.widgets.RINX_MUTED}
        question := Label {
            width: Fill, height: Fit, flow: Flow.Right{wrap: true}
            draw_text +: {color: COLOR_TEXT, text_style: theme.font_bold {font_size: (13 * mod.widgets.RINX_TEXT_SCALE)}}
        }
        options := View {width: Fill, height: Fit, flow: Down, spacing: 5}
        status := Label {
            width: Fill, height: Fit, flow: Flow.Right{wrap: true}
            draw_text.color: mod.widgets.RINX_MUTED
        }
        submit := RinxPrimaryButton {
            width: Fill, height: 36
            text: #(crate::i18n::tr("Submit vote")) i18n_text: "Submit vote"
        }
        end_poll := RobrixNeutralIconButton {
            width: Fill, height: 36, icon_walk: Walk{width: 0, height: 0}
            text: #(crate::i18n::tr("End Poll")) i18n_text: "End Poll"
        }
    }
}

#[derive(Default)]
struct Ballot {
    limit: usize,
    choices: Vec<String>,
    selected: Vec<String>,
    dirty: bool,
    can_end: bool,
}

impl Ballot {
    fn choose(&mut self, index: usize) -> Option<Vec<String>> {
        let id = self.choices.get(index)?;
        if self.limit == 1 {
            return Some(vec![id.clone()]);
        }
        if let Some(i) = self.selected.iter().position(|s| s == id) {
            self.selected.remove(i);
        } else if self.selected.len() < self.limit {
            self.selected.push(id.clone());
        } else {
            return None;
        }
        self.dirty = true;
        None
    }

    fn can_submit(&self) -> bool {
        self.limit > 1
            && self.dirty
            && !self.selected.is_empty()
            && self.selected.len() <= self.limit
    }
}

fn show_results(kind: &PollKind, ended: bool) -> bool {
    ended || matches!(kind, PollKind::Disclosed)
}

#[derive(Script, ScriptHook, Widget)]
pub struct PollCard {
    #[deref]
    view: View,
    #[rust]
    target: Option<(OwnedRoomId, OwnedEventId)>,
    #[rust]
    ballot: Ballot,
}

impl PollCard {
    pub(super) fn populate(
        &mut self,
        cx: &mut Cx,
        room: &OwnedRoomId,
        event: &EventTimelineItem,
        poll: &PollState,
        moderator: bool,
    ) {
        let results = poll.results();
        let ended = results.end_time.is_some();
        let reveal = show_results(&results.kind, ended);
        let target = event.event_id().map(|id| (room.clone(), id.to_owned()));
        let choices: Vec<_> = results.answers.iter().map(|a| a.id.clone()).collect();
        let me = current_user_id();
        let limit = if ended || target.is_none() || me.is_none() {
            0
        } else {
            results.max_selections.min(choices.len() as u64) as usize
        };
        if self.target != target
            || self.ballot.choices != choices
            || self.ballot.limit != limit
            || !self.ballot.dirty
        {
            let selected = choices
                .iter()
                .filter(|id| {
                    results
                        .votes
                        .get(*id)
                        .is_some_and(|users| me.as_ref().is_some_and(|u| users.contains(u)))
                })
                .cloned()
                .collect();
            self.target = target;
            self.ballot = Ballot {
                limit,
                choices,
                selected,
                ..Default::default()
            };
        }
        self.ballot.can_end = limit > 0 && (event.is_own() || moderator);
        let mut author = event.sender().to_string();
        if results.has_been_edited {
            author.push_str(&format!(" · {}", crate::i18n::tr("edited")));
        }
        self.view.label(cx, ids!(author)).set_text(cx, &author);
        self.view
            .label(cx, ids!(question))
            .set_text(cx, &results.question);
        let total: usize = results.votes.values().map(Vec::len).sum();
        let mut status = if reveal {
            crate::i18n::format("{count} votes", &[("count", total.to_string())])
        } else {
            crate::i18n::tr("Results hidden until the poll ends").to_owned()
        };
        if ended {
            status = format!("{} · {status}", crate::i18n::tr("Poll ended"));
        } else if limit > 1 {
            status.push_str(" · ");
            status.push_str(&crate::i18n::format(
                "Choose up to {count}",
                &[("count", limit.to_string())],
            ));
        }
        self.view.label(cx, ids!(status)).set_text(cx, &status);
        let options = self.view.view(cx, ids!(options));
        if let Some(mut list) = options.borrow_mut() {
            list.children.truncate(results.answers.len());
            for (i, answer) in results.answers.iter().enumerate() {
                if i == list.children.len() {
                    let widget = cx.with_vm(|vm| {
                        let value = script_eval!(vm, {mod.widgets.PollAnswerButton {}});
                        WidgetRef::script_from_value(vm, value)
                    });
                    list.children.push((LiveId(i as u64 + 1), widget));
                }
                let button = list.children[i].1.as_button();
                let selected = self.ballot.selected.contains(&answer.id);
                let mut text = format!("{} {}", if selected { "✓" } else { "○" }, answer.text);
                if reveal {
                    let count = results.votes.get(&answer.id).map_or(0, Vec::len);
                    let share = (100 * count + total / 2) / total.max(1);
                    text.push_str(&format!("   {count} ({share}%)"));
                }
                button.set_text(cx, &text);
                button.set_enabled(
                    cx,
                    limit > 0 && (limit == 1 || selected || self.ballot.selected.len() < limit),
                );
            }
        }
        let submit = self.view.button(cx, ids!(submit));
        submit.set_visible(cx, limit > 1);
        submit.set_enabled(cx, self.ballot.can_submit());
        self.view
            .button(cx, ids!(end_poll))
            .set_visible(cx, self.ballot.can_end);
    }
}

impl Widget for PollCard {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.view.handle_event(cx, event, scope);
        let Event::Actions(actions) = event else {
            return;
        };
        let Some((room_id, poll_event_id)) = self.target.clone() else {
            return;
        };
        if self.ballot.limit == 0 {
            return;
        }
        if self.ballot.can_end && self.view.button(cx, ids!(end_poll)).clicked(actions) {
            submit_async_request(MatrixRequest::EndPoll {
                room_id,
                poll_event_id,
                text: crate::i18n::tr("Poll ended").to_owned(),
            });
            return;
        }
        let index = self.view.view(cx, ids!(options)).borrow().and_then(|list| {
            list.children
                .iter()
                .position(|(_, child)| child.as_button().clicked(actions))
        });
        let selections = if let Some(index) = index {
            self.ballot.choose(index)
        } else if self.ballot.can_submit() && self.view.button(cx, ids!(submit)).clicked(actions) {
            self.ballot.dirty = false;
            Some(self.ballot.selected.clone())
        } else {
            return;
        };
        if let Some(selections) = selections {
            submit_async_request(MatrixRequest::SendPollResponse {
                room_id,
                poll_event_id,
                selections,
            });
        }
        self.redraw(cx);
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        self.view.draw_walk(cx, scope, walk)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poll_selection_and_visibility() {
        let mut ballot = Ballot {
            choices: vec!["a".into(), "b".into(), "c".into()],
            ..Default::default()
        };
        assert!(ballot.choose(0).is_none() && ballot.selected.is_empty());
        ballot.limit = 1;
        assert_eq!(ballot.choose(1).unwrap(), ["b"]);
        assert_eq!(ballot.choose(0).unwrap(), ["a"]);
        ballot.limit = 2;
        for i in 0..3 {
            assert!(ballot.choose(i).is_none());
        }
        assert_eq!(ballot.selected, ["a", "b"]);
        assert!(ballot.can_submit());
        ballot.choose(1);
        ballot.choose(0);
        assert!(!ballot.can_submit());
        assert!(!show_results(&PollKind::Undisclosed, false));
        assert!(show_results(&PollKind::Undisclosed, true));
        assert!(show_results(&PollKind::Disclosed, false));
    }

    #[test]
    fn poll_card_and_choices_instantiate() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
            vm.bx.captured_errors = Some(Vec::new());
            let card = script_eval!(vm, {mod.widgets.PollCard {}});
            let _ = PollCard::script_from_value(vm, card);
            let answer = script_eval!(vm, {mod.widgets.PollAnswerButton {}});
            assert!(
                WidgetRef::script_from_value(vm, answer)
                    .as_button()
                    .borrow()
                    .is_some()
            );
            assert!(vm.take_errors().is_empty());
        });
    }
}
