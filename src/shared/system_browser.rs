//! JIT PORT: the fork's `cx.system_browser(id)` API, rebuilt on upstream
//! makepad native layers (`NativeContent::Web`).
//!
//! The fork drove one OS web view per `SystemBrowserId` through platform ops
//! and reported navigation as `NativeSystemBrowserNavigation` actions. Upstream
//! makepad has no such ops; its web view is a native layer that is placed by
//! drawing it into a draw list every frame. This module keeps the app's call
//! sites unchanged:
//! - `spawn` / `spawn_navigable` create the layer;
//! - `update(area, visible)` (called from `draw_walk`) draws it over `area`;
//! - `detach` hides it by skipping the draw, keeping page and history;
//! - native layer events become `NativeSystemBrowserNavigation` actions,
//!   emitted by [`handle_event`], which the app calls first in its event loop.
//!
//! Gaps against the fork: no navigation policy (`spawn` cannot pin a card to
//! one document), no JS bridge, no WebView2 data directory.

use std::{collections::HashMap, rc::Rc};

use makepad_widgets::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SystemBrowserId(pub LiveId);

impl From<LiveId> for SystemBrowserId {
    fn from(value: LiveId) -> Self {
        Self(value)
    }
}

/// A system-browser document navigated. Carries the browser it came from.
#[derive(Clone, Debug, Default)]
pub struct NativeSystemBrowserNavigation {
    pub browser_id: u64,
    pub revision: u64,
    pub mode: NativeLayerMode,
    pub requested_url: String,
    /// Only the native URL event can confirm the current document.
    pub url: String,
    pub can_back: bool,
    pub can_forward: bool,
    pub focused: bool,
    pub title: String,
    pub loading: bool,
    pub error: Option<String>,
}

struct Browser {
    layer: Rc<NativeLayer>,
    state: NativeSystemBrowserNavigation,
    area: Area,
}

#[derive(Default)]
struct Browsers {
    map: HashMap<LiveId, Browser>,
    ids: HashMap<NativeLayerId, LiveId>,
    revision: u64,
}

fn browsers(cx: &mut Cx) -> &mut Browsers {
    if !cx.has_global::<Browsers>() {
        cx.set_global(Browsers::default());
    }
    cx.get_global::<Browsers>()
}

pub trait SystemBrowserCx {
    fn system_browser(&mut self, id: impl Into<SystemBrowserId>) -> CxSystemBrowser<'_>;
}

impl SystemBrowserCx for Cx {
    fn system_browser(&mut self, id: impl Into<SystemBrowserId>) -> CxSystemBrowser<'_> {
        CxSystemBrowser { cx: self, id: id.into() }
    }
}

pub struct CxSystemBrowser<'a> {
    cx: &'a mut Cx,
    id: SystemBrowserId,
}

impl CxSystemBrowser<'_> {
    pub fn id(&self) -> SystemBrowserId {
        self.id
    }

    /// The fork pinned this browser to one document. Native layers have no
    /// navigation policy yet, so it navigates like `spawn_navigable`.
    pub fn spawn(&mut self, url: &str) {
        self.spawn_navigable(url);
    }

    pub fn spawn_navigable(&mut self, url: &str) {
        self.close();
        let layer = self.cx.native_layer_new(NativeContent::Web { url: url.to_string() });
        let registry = browsers(self.cx);
        registry.ids.insert(layer.id(), self.id.0);
        registry.revision += 1;
        registry.map.insert(self.id.0, Browser {
            layer: Rc::new(layer),
            state: NativeSystemBrowserNavigation {
                browser_id: self.id.0.0,
                revision: registry.revision,
                requested_url: url.into(),
                loading: true,
                ..Default::default()
            },
            // The owning widget schedules the first draw.
            area: Area::Empty,
        });
    }

    pub fn snapshot(&mut self) -> Option<NativeSystemBrowserNavigation> {
        browsers(self.cx).map.get(&self.id.0).map(|b| b.state.clone())
    }

    pub fn reload(&mut self) {
        if let Some(layer) = self.layer_id() { self.cx.native_layer(layer).reload(); }
    }

    pub fn stop(&mut self) {
        if let Some(layer) = self.layer_id() { self.cx.native_layer(layer).stop(); }
    }

    pub fn blur(&mut self) {
        let Some(browser) = browsers(self.cx).map.get_mut(&self.id.0) else { return };
        if std::mem::take(&mut browser.state.focused) {
            let layer = browser.layer.id();
            self.cx.native_layer(layer).blur();
        }
    }

    /// WebView2 profile selection (Windows); native layers pick their own.
    #[allow(unused)]
    pub fn set_data_directory(&mut self, _path: std::path::PathBuf) {}

    /// Hide the browser until the next visible `update`, keeping its page.
    pub fn detach(&mut self) {
        self.blur();
        if let Some(browser) = browsers(self.cx).map.get_mut(&self.id.0) {
            let area = std::mem::take(&mut browser.area);
            self.cx.redraw_area(area);
        }
    }

    pub fn set_url(&mut self, url: &str, replace: bool) {
        if let Some(browser) = browsers(self.cx).map.get_mut(&self.id.0) {
            browser.state.requested_url = url.into();
            let layer = browser.layer.id();
            self.cx.native_layer(layer).navigate(url, replace);
        }
    }

    pub fn history_go(&mut self, delta: i32) {
        if let Some(layer) = self.layer_id() {
            self.cx.native_layer(layer).history(delta);
        }
    }

    pub fn close(&mut self) {
        if let Some(browser) = browsers(self.cx).map.remove(&self.id.0) {
            browsers(self.cx).ids.remove(&browser.layer.id());
            self.cx.native_layer(browser.layer.id()).close();
            self.cx.redraw_area(browser.area);
        }
    }

    /// Place the browser over `area`. Only a draw context can place a native
    /// layer, so this is a no-op outside `draw_walk` (see [`update`]).
    pub fn update(&mut self, area: Area, visible: bool) {
        let _ = (area, visible);
    }

    pub(super) fn layer_id(&mut self) -> Option<NativeLayerId> {
        browsers(self.cx).map.get(&self.id.0).map(|browser| browser.layer.id())
    }
}

/// Draw-time placement: what the fork's `update(area, visible)` did. Call
/// sites in `draw_walk` resolve here through [`SystemBrowserCx2d`].
pub struct Cx2dSystemBrowser<'a, 'b, 'c> {
    cx: &'a mut Cx2d<'b, 'c>,
    id: SystemBrowserId,
}

pub trait SystemBrowserCx2d<'b, 'c> {
    fn system_browser(&mut self, id: impl Into<SystemBrowserId>) -> Cx2dSystemBrowser<'_, 'b, 'c>;
}

impl<'b, 'c> SystemBrowserCx2d<'b, 'c> for Cx2d<'b, 'c> {
    fn system_browser(&mut self, id: impl Into<SystemBrowserId>) -> Cx2dSystemBrowser<'_, 'b, 'c> {
        Cx2dSystemBrowser { cx: self, id: id.into() }
    }
}

impl Cx2dSystemBrowser<'_, '_, '_> {
    pub fn update(&mut self, area: Area, visible: bool) {
        if !visible || !area.is_valid(self.cx) || self.cx.get_window_id_of(&area).is_none() {
            return;
        }
        let mut rect = area.clipped_rect(self.cx);
        if rect.size.x <= 0.0 || rect.size.y <= 0.0 {
            // Makepad finalizes instance draw_clip only at the end of the
            // root turtle. Mid-draw, intersect the live layout clips instead.
            let parent = self.cx.turtle().rect_unscrolled();
            rect = area.rect(self.cx).clip(self.cx.turtle_ancestor_clip())
                .clip((parent.pos, parent.pos + parent.size));
        }
        if !(rect.size.x > 0.0 && rect.size.y > 0.0) { return; }
        let Some(browser) = browsers(self.cx).map.get_mut(&self.id.0) else { return };
        browser.area = area;
        let layer = Rc::clone(&browser.layer);
        layer.draw(self.cx, rect, NativeLayerStyle::default());
    }
}

/// Turn native layer events into the fork's navigation actions. Call this at
/// the top of the app's `handle_event`.
pub fn handle_event(cx: &mut Cx, event: &Event) {
    let Event::NativeLayer(event) = event else { return };
    let registry = browsers(cx);
    let Some(&id) = registry.ids.get(&event.layer) else { return };
    let Some(browser) = registry.map.get_mut(&id) else { return };
    let state = &mut browser.state;
    match &event.kind {
        NativeLayerEventKind::Url(url) => {
            if state.url != *url {
                state.title.clear();
                state.url.clone_from(url);
            }
        }
        NativeLayerEventKind::Title(title) => state.title.clone_from(title),
        NativeLayerEventKind::Loading(loading) => state.loading = *loading,
        NativeLayerEventKind::Nav { can_back, can_forward } => {
            state.can_back = *can_back;
            state.can_forward = *can_forward;
        }
        NativeLayerEventKind::FocusIn => state.focused = true,
        NativeLayerEventKind::FocusOut => state.focused = false,
        NativeLayerEventKind::Realized(mode) => {
            state.mode = mode.clone();
            if *mode == NativeLayerMode::Unsupported {
                state.error = Some("Unsupported browser".into());
            }
        }
        NativeLayerEventKind::Crashed(message) => state.error = Some(message.clone()),
        NativeLayerEventKind::Closed => state.error = Some("Browser closed".into()),
        NativeLayerEventKind::Cursor(_) => return,
    }
    if state.error.is_some() {
        state.loading = false;
        state.focused = false;
        state.can_back = false;
        state.can_forward = false;
    }
    registry.revision += 1;
    state.revision = registry.revision;
    let navigation = state.clone();
    if matches!(event.kind, NativeLayerEventKind::Closed) {
        registry.ids.remove(&event.layer);
        registry.map.remove(&id);
    }
    cx.action(navigation);
}
