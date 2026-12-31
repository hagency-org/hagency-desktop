//! GestureView compatibility for Splash, adapted from OctoSense-org/makepad
//! f861b6949 (widgets/src/gesture_view.rs) for the JIT event and capture API.
//! Tap coordinates are local. Pan and pinch report begin/move/end as 0/1/2.
/*
MIT License

Copyright (c) 2023 Makepad B.V.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
*/
use makepad_widgets::*;
use makepad_widgets::makepad_script::ScriptFnRef;
use makepad_widgets::widget_async::CxWidgetToScriptCallExt;
use makepad_widgets::makepad_draw::makepad_platform::event::{TouchState, TouchUpdateEvent};

script_mod! {
    use mod.prelude.widgets_internal.*
    use mod.widgets.*
    mod.widgets.GestureView = set_type_default() do #(GestureView::register_widget(vm)){
        width: Fill
        height: Fit
    }
    mod.prelude.widgets.GestureView = mod.widgets.GestureView
}

/// Movement under this is still a tap: a finger is never perfectly still.
const TAP_SLOP: f64 = 10.0;
/// A second tap this soon after the first, this close to it, is a double tap.
const DOUBLE_TAP_SECONDS: f64 = 0.3;
const DOUBLE_TAP_DISTANCE: f64 = 24.0;
/// A release this fast after this much travel along one axis is a swipe.
const SWIPE_DISTANCE: f64 = 60.0;
const SWIPE_SECONDS: f64 = 0.45;
/// A pinch reports again once its scale has moved this much.
const PINCH_STEP: f64 = 0.02;

/// A swipe's direction, when the travel was one: the dominant axis carries
/// at least 1.5 times the other, and far enough, fast enough.
fn swipe(dx: f64, dy: f64, seconds: f64) -> Option<(f64, f64)> {
    if seconds > SWIPE_SECONDS {
        return None;
    }
    if dx.abs() >= SWIPE_DISTANCE && dx.abs() >= dy.abs() * 1.5 {
        return Some((dx, 0.0));
    }
    if dy.abs() >= SWIPE_DISTANCE && dy.abs() >= dx.abs() * 1.5 {
        return Some((0.0, dy));
    }
    None
}

#[derive(Clone, Copy, Debug)]
struct Contact {
    uid: u64,
    pos: Vec2d,
}

/// Two fingers down: the spread they started at.
#[derive(Clone, Copy, Debug)]
struct Spread {
    first: u64,
    second: u64,
    distance: f64,
}

/// What one touch update did to a pinch.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum PinchStep {
    #[default]
    Nothing,
    Began(Vec2d),
    Moved(f64, Vec2d),
    Ended,
}

/// Follows the fingers that started inside the view and reports a pinch.
#[derive(Clone, Debug, Default)]
struct PinchTracker {
    contacts: Vec<Contact>,
    spread: Option<Spread>,
}

impl PinchTracker {
    fn update(&mut self, event: &TouchUpdateEvent, bounds: Rect) -> PinchStep {
        for touch in &event.touches {
            match touch.state {
                TouchState::Start => {
                    if bounds.contains(touch.abs) && !self.contacts.iter().any(|c| c.uid == touch.uid) {
                        self.contacts.push(Contact { uid: touch.uid, pos: touch.abs });
                    }
                }
                TouchState::Stop | TouchState::Cancel => self.contacts.retain(|c| c.uid != touch.uid),
                TouchState::Move | TouchState::Stable => {
                    if let Some(contact) = self.contacts.iter_mut().find(|c| c.uid == touch.uid) {
                        contact.pos = touch.abs;
                    }
                }
            }
        }
        let contact = |uid: u64| self.contacts.iter().find(|c| c.uid == uid).copied();
        match self.spread {
            None if self.contacts.len() >= 2 => {
                let (first, second) = (self.contacts[0], self.contacts[1]);
                self.spread = Some(Spread {
                    first: first.uid,
                    second: second.uid,
                    // A zero spread would make every later ratio infinite.
                    distance: first.pos.distance(&second.pos).max(1.0),
                });
                PinchStep::Began((first.pos + second.pos) * 0.5)
            }
            Some(spread) => match (contact(spread.first), contact(spread.second)) {
                (Some(first), Some(second)) => PinchStep::Moved(
                    first.pos.distance(&second.pos) / spread.distance,
                    (first.pos + second.pos) * 0.5,
                ),
                _ => {
                    self.spread = None;
                    PinchStep::Ended
                }
            },
            None => PinchStep::Nothing,
        }
    }

    fn pinching(&self) -> bool {
        self.spread.is_some()
    }

    /// Whether any finger that started a pinch is still down: its release
    /// must not read as a tap.
    fn holding(&self) -> bool {
        !self.contacts.is_empty()
    }
}

/// One finger followed from the raw touch stream (see GestureView's
/// handle_event): where and when it went down, and what it has become.
#[derive(Clone, Copy, Debug)]
struct TouchPress {
    uid: u64,
    start: Vec2d,
    time: f64,
    panning: bool,
    /// Spent on a long press: its release is no tap.
    spent: bool,
    last_sent: Vec2d,
}

#[derive(Script, ScriptHook, Widget)]
pub struct GestureView {
    #[deref]
    view: View,
    #[live]
    on_tap: ScriptFnRef,
    #[live]
    on_double_tap: ScriptFnRef,
    #[live]
    on_long_press: ScriptFnRef,
    #[live]
    on_swipe: ScriptFnRef,
    #[live]
    on_pan: ScriptFnRef,
    #[live]
    on_pinch: ScriptFnRef,

    /// This press is ours: no child had already captured it.
    #[rust]
    live: bool,
    /// The press moved past the tap slop: a drag, not a tap.
    #[rust]
    panning: bool,
    /// Last drag deltas sent, so a still finger sends nothing.
    #[rust]
    pan_sent: Vec2d,
    #[rust]
    last_tap: Option<(f64, Vec2d)>,
    #[rust]
    pinch: PinchTracker,
    #[rust]
    touch: Option<TouchPress>,
    #[rust]
    pinch_sent: f64,
    /// A pinch happened during this press: the fingers' release is not a
    /// tap, a swipe or the end of a drag.
    #[rust]
    pinched: bool,
}

impl GestureView {
    fn call(&self, cx: &mut Cx, script_fn: &ScriptFnRef, args: &[ScriptValue]) {
        if script_fn.as_object() == ScriptObject::ZERO {
            return;
        }
        cx.widget_to_script_call(self.widget_uid(), NIL, self.view.source.clone(), script_fn.clone(), args);
    }

    fn local(&self, cx: &Cx, abs: Vec2d) -> Vec2d {
        abs - self.view.area().rect(cx).pos
    }

    fn handle_touches(&mut self, cx: &mut Cx, event: &TouchUpdateEvent) {
        let area = self.view.area();
        let bounds = area.clipped_rect(cx);
        for t in &event.touches {
            match t.state {
                TouchState::Start => {
                    if self.touch.is_some() || !bounds.contains(t.abs) {
                        continue;
                    }
                    let claimed = t.handled.get();
                    if !claimed.is_empty() && claimed != area && claimed.rect(cx).is_inside_of(area.rect(cx)) {
                        continue;
                    }
                    if !self.pinch.holding() || self.pinch.contacts.len() <= 1 {
                        self.pinched = false;
                    }
                    self.touch = Some(TouchPress { uid: t.uid, start: t.abs, time: t.time, panning: false, spent: false, last_sent: Vec2d::default() });
                }
                TouchState::Move | TouchState::Stable => {
                    let Some(mut press) = self.touch.filter(|p| p.uid == t.uid) else { continue };
                    if self.pinch.pinching() || self.pinched {
                        continue;
                    }
                    let delta = t.abs - press.start;
                    if !press.panning && delta.length() > TAP_SLOP {
                        press.panning = true;
                        self.call(cx, &self.on_pan, &[0.0.into(), 0.0.into(), 0.0.into()]);
                    }
                    if press.panning && (delta - press.last_sent).length() >= 1.0 {
                        press.last_sent = delta;
                        self.call(cx, &self.on_pan, &[delta.x.into(), delta.y.into(), 1.0.into()]);
                    }
                    self.touch = Some(press);
                }
                TouchState::Cancel => {
                    if self.touch.is_some_and(|press| press.uid == t.uid) {
                        self.touch = None;
                    }
                }
                TouchState::Stop => {
                    let Some(press) = self.touch.filter(|p| p.uid == t.uid) else { continue };
                    self.touch = None;
                    if self.pinched {
                        continue;
                    }
                    let delta = t.abs - press.start;
                    if press.panning {
                        self.call(cx, &self.on_pan, &[delta.x.into(), delta.y.into(), 2.0.into()]);
                        if let Some((dx, dy)) = swipe(delta.x, delta.y, t.time - press.time) {
                            self.call(cx, &self.on_swipe, &[dx.into(), dy.into()]);
                        }
                    } else if !press.spent && delta.length() <= TAP_SLOP && bounds.contains(t.abs) {
                        self.tap(cx, t.abs, t.time);
                    }
                }
            }
        }
    }

    fn tap(&mut self, cx: &mut Cx, abs: Vec2d, time: f64) {
        let at = self.local(cx, abs);
        self.call(cx, &self.on_tap, &[at.x.into(), at.y.into()]);
        let double = self
            .last_tap
            .is_some_and(|(t, pos)| time - t <= DOUBLE_TAP_SECONDS && pos.distance(&abs) <= DOUBLE_TAP_DISTANCE);
        if double {
            self.last_tap = None;
            self.call(cx, &self.on_double_tap, &[at.x.into(), at.y.into()]);
        } else {
            self.last_tap = Some((time, abs));
        }
    }
}

impl Widget for GestureView {
    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        self.view.draw_walk(cx, scope, walk)
    }

    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.view.handle_event(cx, event, scope);
        if !self.view.visible {
            return;
        }

        if let Event::TouchUpdate(touches) = event {
            let bounds = self.view.area().clipped_rect(cx);
            match self.pinch.update(touches, bounds) {
                PinchStep::Began(center) => {
                    self.pinched = true;
                    self.pinch_sent = 1.0;
                    if let Some(press) = self.touch.filter(|press| press.panning) {
                        let at = press.last_sent;
                        self.call(cx, &self.on_pan, &[at.x.into(), at.y.into(), 2.0.into()]);
                    }
                    let at = self.local(cx, center);
                    self.call(cx, &self.on_pinch, &[1.0.into(), at.x.into(), at.y.into(), 0.0.into()]);
                }
                PinchStep::Moved(scale, center) => {
                    if (scale / self.pinch_sent - 1.0).abs() >= PINCH_STEP {
                        self.pinch_sent = scale;
                        let at = self.local(cx, center);
                        self.call(cx, &self.on_pinch, &[scale.into(), at.x.into(), at.y.into(), 1.0.into()]);
                    }
                }
                PinchStep::Ended => {
                    let scale = self.pinch_sent;
                    self.call(cx, &self.on_pinch, &[scale.into(), 0.0.into(), 0.0.into(), 2.0.into()]);
                }
                PinchStep::Nothing => {}
            }
        }

        // Touch is read from the raw stream and never claimed. Claiming it,
        // even with a capture overload, marks the touch handled, and the
        // scroll view around this one then never starts its drag: a list of
        // GestureView rows would not scroll. A child that claimed the touch
        // (a Button inside) still keeps it.
        match event {
            Event::TouchUpdate(touches) => {
                self.handle_touches(cx, touches);
                return;
            }
            Event::LongPress(press) => {
                let fire = match self.touch.as_mut() {
                    Some(p) if p.uid == press.uid && !p.panning && !p.spent && !self.pinched => {
                        p.spent = true;
                        true
                    }
                    _ => false,
                };
                if fire {
                    let at = self.local(cx, press.abs);
                    self.call(cx, &self.on_long_press, &[at.x.into(), at.y.into()]);
                }
                return;
            }
            _ => {}
        }

        match event.hits_with_capture_overload(cx, self.view.area(), true) {
            Hit::FingerDown(e) => {
                // A child that already owns this press (a Button) keeps it. A
                // scroll view around us captures every press too; that one is
                // not a child, and the tap is still ours.
                self.live = !cx.fingers.is_digit_captured_elsewhere(e.digit_id, self.view.area());
                self.panning = false;
                self.pan_sent = Vec2d::default();
                if !self.pinch.holding() {
                    self.pinched = false;
                }
            }
            Hit::FingerMove(e) if self.live && !self.pinch.pinching() && !self.pinched => {
                let delta = e.abs - e.abs_start;
                if !self.panning && delta.length() > TAP_SLOP {
                    self.panning = true;
                    self.call(cx, &self.on_pan, &[0.0.into(), 0.0.into(), 0.0.into()]);
                }
                if self.panning && (delta - self.pan_sent).length() >= 1.0 {
                    self.pan_sent = delta;
                    self.call(cx, &self.on_pan, &[delta.x.into(), delta.y.into(), 1.0.into()]);
                }
            }
            Hit::FingerLongPress(e) if self.live && !self.panning && !self.pinched => {
                let at = self.local(cx, e.abs);
                // The press is spent on the long press: its release is no tap.
                self.live = false;
                self.call(cx, &self.on_long_press, &[at.x.into(), at.y.into()]);
            }
            Hit::FingerUp(e) if self.live => {
                self.live = false;
                if self.pinched || e.cancelled {
                    return;
                }
                let delta = e.abs - e.abs_start;
                if self.panning {
                    self.panning = false;
                    self.call(cx, &self.on_pan, &[delta.x.into(), delta.y.into(), 2.0.into()]);
                    if let Some((dx, dy)) = swipe(delta.x, delta.y, e.time - e.capture_time) {
                        self.call(cx, &self.on_swipe, &[dx.into(), dy.into()]);
                    }
                    return;
                }
                if e.is_over && delta.length() <= TAP_SLOP && !e.has_long_press_occurred {
                    self.tap(cx, e.abs, e.time);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use makepad_widgets::makepad_draw::cx_draw::CxDraw;

    fn isolate() -> (Cx, SplashVmId) {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        cx.with_vm(|vm| {
            makepad_widgets::script_mod(vm);
            crate::app::register_widgets(vm);
        });
        let id = cx.alloc_splash_vm_with_network(true);
        (cx, id)
    }

    #[test]
    fn isolate_http_requests_default_to_64_mib() {
        let (mut cx, id) = isolate();
        cx.with_script_vm_id(id, |vm| {
            vm.bx.captured_errors = Some(Vec::new());
            let limit = vm.eval(script! {
                use mod.prelude.widgets.*
                let net = mod.net
                let request = net.HttpRequest{url: "https://api.open-meteo.com/v1/forecast"}
                request.max_response_body_bytes
            });
            let errors = vm.take_errors();
            assert!(errors.is_empty(), "{errors:?}");
            assert_eq!(limit.as_f64(), Some(67_108_864.0));
        });
        cx.free_splash_vm(id);
    }

    #[test]
    fn isolate_render_mounts_gesture_and_tap_reports_local_coordinates() {
        let (mut cx, id) = isolate();
        let view = cx.with_script_vm_id(id, |vm| {
            vm.bx.captured_errors = Some(Vec::new());
            let value = vm.eval(script! {
                use mod.prelude.widgets.*
                mod.observed = 0.0
                View{width: Fill height: Fill padding: 12 on_render: || {
                    GestureView{width: Fill height: 48 on_tap: |x, y| { mod.observed = x * 100 + y }
                        RoundedView{Label{text: "London"}}
                    }
                }}
            });
            WidgetRef::script_from_value(vm, value)
        });
        set_ui_root(&mut cx, &view);
        cx.with_script_vm_id(id, |vm| {
            let args = vm.new_object();
            let result = view.script_call(vm, id!(render), args.into());
            assert!(matches!(result, ScriptAsyncResult::Return(_)), "{result:?}");
        });
        cx.handle_script_tasks();
        let size = dvec2(320.0, 600.0);
        let pass = DrawPass::new(&mut cx);
        pass.set_size(&mut cx, size);
        let mut list = DrawList2d::new(&mut cx);
        {
            let event = DrawEvent::default();
            let mut draw = CxDraw::new(&mut cx, &event);
            let mut cx2d = Cx2d::new(&mut draw);
            cx2d.begin_pass(&pass, None);
            list.begin_always(&mut cx2d);
            cx2d.begin_root_turtle(size, Layout::flow_overlay());
            view.draw_all(&mut cx2d, &mut Scope::empty());
            cx2d.end_pass_sized_turtle();
            list.end(&mut cx2d);
            cx2d.end_pass(&pass);
        }
        cx.with_script_vm_id(id, |vm| {
            let errors = vm.take_errors();
            assert!(errors.is_empty(), "{errors:?}");
        });
        let child = view.borrow::<View>().unwrap().children[0].1.clone();
        let rect = child.area().rect(&cx);
        assert_eq!(rect.size, dvec2(296., 48.));
        let abs = rect.pos + dvec2(21., 15.);
        let window_id = WindowId(0, 0);
        for event in [
            Event::MouseDown(MouseDownEvent {
                abs, window_id, button: MouseButton::PRIMARY,
                modifiers: KeyModifiers::default(), time: 1.0, handled: Default::default(),
            }),
            Event::MouseUp(MouseUpEvent {
                abs, window_id, button: MouseButton::PRIMARY,
                modifiers: KeyModifiers::default(), time: 1.1,
            }),
        ] {
            view.handle_event(&mut cx, &event, &mut Scope::empty());
            cx.handle_script_tasks();
        }
        cx.with_script_vm_id(id, |vm| {
            assert_eq!(vm.eval(script! {mod.observed}).as_f64(), Some(2115.));
        });
        cx.free_splash_vm(id);
    }
}
