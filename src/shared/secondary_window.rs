//! Makepad shares one display context and action queue across native windows.
use makepad_widgets::*;

fn restore(cx: &mut Cx, saved: DisplayContext) {
    if cx.display_context.safe_area_insets != saved.safe_area_insets {
        cx.update_safe_inset_script_values(saved.safe_area_insets);
    }
    cx.display_context.safe_area_insets = saved.safe_area_insets;
    cx.display_context.screen_size = saved.screen_size;
    cx.display_context.updated_on_event_id = saved.updated_on_event_id;
}

fn geometry(action: &Action) -> Option<WindowId> {
    match action.as_widget_action()?.action.downcast_ref::<WindowAction>()? {
        WindowAction::WindowGeomChange(change) => Some(change.window_id),
        _ => None,
    }
}

/// Route the geometry notification before it can be batched with unrelated
/// (and potentially non-cloneable) application actions at Root.
pub(crate) fn handle_geometry(cx: &mut Cx, window: &WidgetRef, event: &Event, scope: &mut Scope, id: WindowId) {
    let emitted = cx.capture_actions(|cx| window.handle_event(cx, event, scope));
    let (local, other): (ActionsBuf, ActionsBuf) = emitted.into_iter()
        .partition(|action| geometry(action) == Some(id));
    cx.extend_actions(other);
    if !local.is_empty() {
        window.handle_event(cx, &Event::Actions(local), scope);
    }
}

pub(crate) fn handle_event(cx: &mut Cx, window: &WidgetRef, event: &Event, scope: &mut Scope, id: Option<WindowId>) {
    let saved = cx.display_context.clone();
    match event {
        Event::WindowGeomChange(change) => {
            if Some(change.window_id) == id {
                handle_geometry(cx, window, event, scope, change.window_id);
            }
        }
        Event::Actions(actions) if actions.iter().filter_map(geometry).any(|source| Some(source) != id) => {
            // A host embedding this widget can also send a batch of window
            // actions directly. Keep clicks and this window's notifications.
            let local: ActionsBuf = actions.iter()
                .filter(|action| geometry(action).is_none_or(|source| Some(source) == id))
                .filter_map(|action| action.as_widget_action().cloned())
                .map(|action| Box::new(action) as Action)
                .collect();
            if !local.is_empty() {
                window.handle_event(cx, &Event::Actions(local), scope);
            }
        }
        _ => window.handle_event(cx, event, scope),
    }
    restore(cx, saved);
}

pub(crate) fn draw(cx: &mut Cx2d, window: &WidgetRef, scope: &mut Scope) -> DrawStep {
    let saved = cx.display_context.clone();
    let walk = window.walk(cx);
    let step = window.draw_walk(cx, scope, walk);
    // A child can yield a DrawStep before Window::end.
    restore(cx, saved);
    step
}

#[cfg(test)]
pub(crate) mod tests;
