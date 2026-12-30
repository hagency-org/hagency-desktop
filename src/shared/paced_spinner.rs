//! A loading spinner that updates a retained draw call at a bounded rate.
use makepad_widgets::*;

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    mod.widgets.PacedLoadingSpinner = #(PacedLoadingSpinner::register_widget(vm)) {
        ..mod.widgets.LoadingSpinner
        // Each spinner must have its own draw call for its clock uniform.
        new_batch: true
        draw_bg +: {
            clock: uniform(0.0)
            // Match Makepad's LoadingSpinner arc while driving it with a paced clock.
            pixel: fn() {
                let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                let radius = min(self.rect_size.x * 0.5, self.rect_size.y * 0.5) - self.stroke_width * 0.5
                let center = self.rect_size * 0.5
                let rotation = self.clock * self.rotation_speed * 2.0 * PI
                let rotation_cycles = rotation / (2.0 * PI)
                let arc_phase = modf(rotation_cycles * 0.5, 1.0)
                let expand_phase = clamp(arc_phase / 0.55, 0.0, 1.0)
                let contract_phase = clamp((arc_phase - 0.55) / 0.45, 0.0, 1.0)
                let cycle = expand_phase * (1.0 - contract_phase)
                let gap_ratio = mix(self.min_gap_ratio, self.max_gap_ratio, cycle)
                let gap_radians = gap_ratio * 2.0 * PI
                sdf.arc_round_caps(
                    center.x, center.y, radius, rotation,
                    rotation + 2.0 * PI - gap_radians, self.stroke_width
                )
                return sdf.fill(self.color)
            }
        }
    }
}

const UPDATE_SECONDS: f64 = 1.0 / 30.0;
const VISIBILITY_CHECK_SECONDS: f64 = 0.25;

#[derive(Script, ScriptHook, Widget)]
pub struct PacedLoadingSpinner {
    #[source] source: ScriptObjectRef,
    #[deref] view: View,
    #[rust] timer: Timer,
    #[rust] started_at: Option<f64>,
    #[rust] timer_due_at: f64,
    #[rust] next_visibility_check: f64,
}

impl PacedLoadingSpinner {
    fn schedule(&mut self, cx: &mut Cx, now: f64) {
        self.timer = cx.start_timeout(UPDATE_SECONDS);
        self.timer_due_at = now + UPDATE_SECONDS;
    }

    fn stop(&mut self, cx: &mut Cx) {
        if !self.timer.is_empty() {
            cx.stop_timer(self.timer);
            self.timer = Timer::empty();
        }
        self.started_at = None;
        self.timer_due_at = 0.0;
        self.next_visibility_check = 0.0;
    }

    fn is_attached(&self, cx: &Cx) -> bool {
        let Some(area) = self.view.draw_bg.draw_vars.area.valid_instance(cx) else { return false };
        let Some(pass_id) = cx.draw_lists[area.draw_list_id].draw_pass_id else { return false };
        cx.attached_draw_lists(pass_id).contains(&area.draw_list_id)
    }
}

impl Widget for PacedLoadingSpinner {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        if !self.view.visible {
            if !self.timer.is_empty() || self.started_at.is_some() {
                self.stop(cx);
            }
            self.view.handle_event(cx, event, scope);
            return;
        }
        if !self.timer.is_empty() && self.timer.is_event(event).is_some() {
            self.timer = Timer::empty();
            if let Some(started_at) = self.started_at {
                let now = Cx::monotonic_now();
                // Hidden dock pages can retain valid draw calls that are no
                // longer attached to the window's draw tree.
                let attached = if now >= self.next_visibility_check {
                    self.next_visibility_check = now + VISIBILITY_CHECK_SECONDS;
                    self.is_attached(cx)
                } else {
                    true
                };
                if attached {
                    let elapsed = (now - started_at).max(0.0) as f32;
                    self.view.draw_bg.draw_vars.set_uniform_on_area(cx, id!(clock), &[elapsed]);
                    // A one-shot timer expires naturally if this widget is removed.
                    self.schedule(cx, now);
                } else {
                    // Detached from the active draw tree (e.g. hidden parent view
                    // or background dock tab): stop and clear `started_at` so
                    // unrelated Event::Actions cannot repeatedly wake a 30Hz timer.
                    self.stop(cx);
                }
            }
        }
        // A Dock can reattach a cached draw list without calling draw_walk on
        // its children. Only resume when the spinner is actually attached to
        // the active draw tree; otherwise clear `started_at` so hidden parents
        // do not repeatedly arm a 30Hz timer on unrelated actions.
        if self.started_at.is_some() && self.view.visible
            && matches!(event, Event::Actions(_) | Event::Custom(_))
        {
            let now = Cx::monotonic_now();
            if self.timer.is_empty() || now > self.timer_due_at + 0.1 {
                if self.is_attached(cx) {
                    cx.stop_timer(self.timer);
                    self.next_visibility_check = now + VISIBILITY_CHECK_SECONDS;
                    self.schedule(cx, now);
                } else {
                    self.stop(cx);
                }
            }
        }
        self.view.handle_event(cx, event, scope);
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        if self.view.visible {
            let now = Cx::monotonic_now();
            if self.started_at.is_none() {
                self.started_at = Some(now);
            }
            if self.timer.is_empty() || now > self.timer_due_at + 0.1 {
                // A covered panel may not have forwarded the timeout.
                cx.stop_timer(self.timer);
                self.next_visibility_check = 0.0;
                self.schedule(cx, now);
            }
        } else {
            self.stop(cx);
        }
        self.view.draw_walk(cx, scope, walk)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_spinner(cx: &mut Cx) -> PacedLoadingSpinner {
        cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::shared::paced_spinner::script_mod(vm);
            let value = script_eval!(vm, { mod.widgets.PacedLoadingSpinner {} });
            PacedLoadingSpinner::script_from_value(vm, value)
        })
    }

    #[test]
    fn hidden_or_detached_spinner_stops_timer_and_resets_started_at() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut spinner = new_spinner(&mut cx);
        let now = Cx::monotonic_now();
        spinner.started_at = Some(now);
        spinner.schedule(&mut cx, now);
        assert!(!spinner.timer.is_empty());

        // Hiding the spinner resets `started_at` and stops the timer on the next event.
        spinner.view.set_visible(&mut cx, false);
        spinner.handle_event(&mut cx, &Event::Actions(Vec::new()), &mut Scope::empty());
        assert!(spinner.timer.is_empty());
        assert!(spinner.started_at.is_none());

        // Visible spinner whose parent is not attached to any draw tree must not
        // restart a 30Hz timer when unrelated Actions arrive.
        spinner.view.set_visible(&mut cx, true);
        spinner.started_at = Some(now);
        spinner.timer = Timer::empty();
        spinner.handle_event(&mut cx, &Event::Actions(Vec::new()), &mut Scope::empty());
        assert!(spinner.timer.is_empty());
        assert!(spinner.started_at.is_none());
    }
}
