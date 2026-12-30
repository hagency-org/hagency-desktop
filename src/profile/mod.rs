use makepad_widgets::{Cx, Event, ScriptVm, Timer};

pub mod hover_card;
pub mod hover_card_route;
pub mod member_summary;
pub mod profile_moderation;
pub mod profile_route;
pub mod profile_side_panel;
pub mod profile_view_fill;
pub mod own_profile_watch;
pub mod rooms_in_common;
pub mod user_profile;
pub mod user_profile_cache;
pub mod user_rooms;
#[cfg(test)]
pub(crate) mod search_test_server;

// Share one fixed deadline across all consumers, including caches drained
// by individual widgets. New arrivals never push the trailing frame back.
#[derive(Default)]
struct CacheRedraw { timer: Timer }

pub(crate) fn schedule_cache_redraw(cx: &mut Cx) {
    invalidate_display_cache();
    if cx.global::<CacheRedraw>().timer.0 == 0 {
        let timer = cx.start_timeout(0.064);
        cx.global::<CacheRedraw>().timer = timer;
    }
}

pub(crate) fn flush_cache_redraw(cx: &mut Cx, event: &Event) {
    if !cx.has_global::<CacheRedraw>() {
        return;
    }
    let timer = cx.get_global::<CacheRedraw>().timer;
    if timer.0 == 0 {
        return;
    }
    let is_foreground = matches!(event, Event::Foreground);
    if timer.is_event(event).is_some() || is_foreground {
        cx.get_global::<CacheRedraw>().timer = Timer::empty();
        if is_foreground {
            cx.stop_timer(timer);
        }
        cx.redraw_all();
    }
}

#[cfg(test)]
pub(crate) fn fire_cache_timer(cx: &mut Cx) {
    let timer_id = cx.global::<CacheRedraw>().timer.0;
    assert_ne!(timer_id, 0);
    flush_cache_redraw(cx, &Event::Timer(makepad_widgets::TimerEvent { time: None, timer_id }));
}

#[test]
fn cache_bursts_share_a_deadline_and_late_arrivals_get_a_new_frame() {
    let mut cx = Cx::new(Box::new(|_, _| {}));
    cx.new_draw_event = Default::default();
    schedule_cache_redraw(&mut cx);
    let first = cx.global::<CacheRedraw>().timer;
    for _ in 0..100 { schedule_cache_redraw(&mut cx); }
    assert_eq!(first.0, cx.global::<CacheRedraw>().timer.0);
    assert!(!cx.new_draw_event.redraw_all);
    fire_cache_timer(&mut cx);
    assert!(cx.new_draw_event.redraw_all);
    cx.new_draw_event = Default::default();
    schedule_cache_redraw(&mut cx);
    assert_ne!(first.0, cx.global::<CacheRedraw>().timer.0);
    flush_cache_redraw(&mut cx, &Event::Timer(makepad_widgets::TimerEvent { time: None, timer_id: first.0 }));
    assert!(!cx.new_draw_event.redraw_all);
    fire_cache_timer(&mut cx);
    assert!(cx.new_draw_event.redraw_all);
    assert_eq!(cx.global::<CacheRedraw>().timer.0, 0);
}

// User names, room previews and avatars can arrive while a link pill is off screen.
thread_local! {
    static DISPLAY_CACHE_REVISION: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

pub(crate) fn display_cache_revision() -> u64 {
    DISPLAY_CACHE_REVISION.with(std::cell::Cell::get)
}

pub(crate) fn invalidate_display_cache() {
    DISPLAY_CACHE_REVISION.with(|revision| revision.set(revision.get().wrapping_add(1)));
}

pub fn script_mod(vm: &mut ScriptVm) {
    // The profile view embeds the rooms-in-common list: register it first.
    user_rooms::script_mod(vm);
    // The side panel embeds the pane's `UserProfileView`: register it first.
    user_profile::script_mod(vm);
    profile_side_panel::script_mod(vm);
    hover_card::script_mod(vm);
}

pub mod user_verification_cache;
