use super::*;
use makepad_widgets::makepad_draw::cx_draw::CxDraw;

fn resize(cx: &mut Cx, id: WindowId, size: Vec2d) -> Event {
    let old_geom = cx.windows[id].window_geom.clone();
    let new_geom = WindowGeom {
        inner_size: size,
        dpi_factor: 1.0,
        safe_area_insets: SafeAreaInsets { top: 12.0, ..Default::default() },
        ..old_geom.clone()
    };
    cx.windows[id].window_geom = new_geom.clone();
    Event::WindowGeomChange(WindowGeomChangeEvent {window_id: id, old_geom, new_geom})
}

/// Draw just the detached window. A main window draw in the same frame
/// would mask the leak by writing its own pass size back to the context.
pub(crate) fn resize_and_draw(cx: &mut Cx, host: &WidgetRef, state: &mut crate::app::AppState, size: Vec2d) -> ActionsBuf {
    let mut window = None;
    host.children(&mut |_, child| window = Some(child));
    let id = window.unwrap().as_window().window_id().unwrap();
    let event = resize(cx, id, size);
    let scope = &mut Scope::with_data(state);
    let saved = cx.display_context.clone();
    let check = |cx: &mut Cx| {
        assert_eq!(cx.display_context.screen_size, saved.screen_size);
        assert_eq!(cx.display_context.safe_area_insets, saved.safe_area_insets);
        assert_eq!(cx.display_context.updated_on_event_id, saved.updated_on_event_id);
        let top = cx.with_vm(|vm| script_eval!(vm, {mod.widgets.SAFE_INSET_PAD_TOP}).as_f64());
        assert_eq!(top, Some(saved.safe_area_insets.top));
    };
    let emitted = cx.capture_actions(|cx| host.handle_event(cx, &event, scope));
    assert!(!emitted.iter().any(|a| matches!(a.as_widget_action().cast(), WindowAction::WindowGeomChange(_))));
    check(cx);
    cx.redraw_all();
    let event = std::mem::take(&mut cx.new_draw_event);
    {
        let mut draw = CxDraw::new(cx, &event);
        host.draw_all(&mut Cx2d::new(&mut draw), scope);
    }
    check(cx);
    emitted
}

#[test]
fn secondary_windows_restore_geometry_on_events_and_draws() {
    use crate::article_app::{ArticleAction, window::ArticleWindowHostWidgetRefExt};
    use crate::home::{
        space_management::SpaceManagementAction,
        space_management_window::SpaceManagementWindowHostWidgetRefExt,
    };
    use crate::moments::{ui::MomentsAction, window::MomentsWindowHostWidgetRefExt};
    use crate::settings::window::SettingsWindowHostWidgetRefExt;
    use crate::shared::{web_browser::WebBrowserAction, web_browser_window::WebBrowserWindowHostWidgetRefExt};
    let mut cx = Cx::new(Box::new(|_, _| {}));
    let [moments, article, reader, space_mgmt, settings] = cx.with_vm(|vm| {
        makepad_widgets::script_mod(vm);
        crate::app::register_widgets(vm);
        [
            script_eval!(vm, {mod.widgets.MomentsWindowHost {}}),
            script_eval!(vm, {mod.widgets.ArticleWindowHost {}}),
            script_eval!(vm, {mod.widgets.WebBrowserWindowHost {}}),
            script_eval!(vm, {mod.widgets.SpaceManagementWindowHost {}}),
            script_eval!(vm, {mod.widgets.SettingsWindowHost {}}),
        ].map(|value| WidgetRef::script_from_value(vm, value))
    });
    let mut state = crate::app::AppState::default();
    moments.as_moments_window_host().action(&mut cx, &MomentsAction::Open { author: None });
    article.as_article_window_host().action(&mut cx, &ArticleAction::Open);
    reader.as_web_browser_window_host().action(&mut cx, &WebBrowserAction::OpenMarkdown {
        title: "Local preview".into(), source: "# Preview".into(), account: None, attachment: None, save: None,
    });
    space_mgmt.as_space_management_window_host().action(&mut cx, &SpaceManagementAction::Open { parent: None });
    settings.as_settings_window_host().open(&mut cx, &state, false);
    cx.display_context.screen_size = dvec2(1280.0, 800.0);
    cx.display_context.safe_area_insets.top = 4.0;
    cx.display_context.updated_on_event_id = 42;
    for host in [moments, article, reader, space_mgmt, settings] {
        resize_and_draw(&mut cx, &host, &mut state, dvec2(520.0, 700.0));
    }
}

#[test]
fn only_local_geometry_reaches_the_secondary_selector() {
    let mut cx = Cx::new(Box::new(|_, _| {}));
    let main = WindowHandle::new(&mut cx);
    main.cancel_initial_create(&mut cx);
    let window = cx.with_vm(|vm| {
        makepad_widgets::script_mod(vm);
        let value = script_eval!(vm, {use mod.prelude.widgets.* Window {
            body +: { probe := AdaptiveView { Desktop := View {} Mobile := View {} } }
        }});
        WidgetRef::script_from_value(vm, value)
    });
    let id = window.as_window().window_id().unwrap();
    let seen = std::rc::Rc::new(std::cell::Cell::new(None));
    let selected = seen.clone();
    window.adaptive_view(&mut cx, ids!(probe)).set_variant_selector(move |cx, _| {
        selected.set(Some(cx.display_context.screen_size));
        if cx.display_context.is_desktop() { id!(Desktop) } else { id!(Mobile) }
    });
    let size = dvec2(520.0, 700.0);
    let event = resize(&mut cx, id, size);
    handle_event(&mut cx, &window, &event, &mut Scope::empty(), Some(id));
    assert_eq!(seen.take(), Some(size), "local selector must see its own resize");
    let Event::WindowGeomChange(change) = resize(&mut cx, main.window_id(), dvec2(1280.0, 800.0)) else { unreachable!() };
    let foreign = cx.capture_actions(|cx| cx.widget_action(window.widget_uid(), WindowAction::WindowGeomChange(change)));
    handle_event(&mut cx, &window, &Event::Actions(foreign), &mut Scope::empty(), Some(id));
    assert_eq!(seen.get(), None, "a main window action must not reach the secondary selector");
}
