use std::{borrow::Cow, collections::VecDeque};
use crate::theme::Snapshot as ThemeSnapshot;
use crossbeam_queue::SegQueue;
use makepad_widgets::*;
use crate::{LivePtr, view_from_live_ptr};

static PENDING_POPUP_NOTIFICATIONS: SegQueue<(Option<u64>, PopupItem)> = SegQueue::new();
const PROGRESS_UPDATE_SECONDS: f64 = 1.0 / 30.0;

/// Displays a new popup notification with a popup item.
///
/// This function can be used when there is no Makepad widget context in its arguments.
/// Popup notifications will be shown in the order they were enqueued,
/// and can be removed when manually closed by the user or automatically.
/// Maximum auto dismissal duration is 3 minutes.
pub fn enqueue_popup_notification(
    message: impl Into<Cow<'static, str>>,
    kind: PopupKind,
    auto_dismissal_duration: Option<f64>,
) {
    let popup_item = PopupItem {
        message: message.into(),
        kind,
        auto_dismissal_duration,
    };
    PENDING_POPUP_NOTIFICATIONS.push((None, popup_item));
    SignalToUI::set_ui_signal();
}

pub(crate) fn enqueue_scoped_popup_notification(
    epoch: u64,
    message: String,
    kind: PopupKind,
    duration: Option<f64>,
) {
    PENDING_POPUP_NOTIFICATIONS.push((
        Some(epoch),
        PopupItem {
            message: message.into(),
            kind,
            auto_dismissal_duration: duration,
        },
    ));
    SignalToUI::set_ui_signal();
}

/// Retrieves a mutable reference to the global `RobrixPopupNotificationRef`.
///
/// This function accesses the global context to obtain a reference to the
/// `RobrixPopupNotificationRef`, which is used for managing and displaying
/// popup notifications within the application. It enables interaction with
/// the popup notification system from various parts of the application.
pub fn get_global_popup_list(cx: &mut Cx) -> &mut RobrixPopupNotificationRef {
    cx.get_global::<RobrixPopupNotificationRef>()
}

/// Sets the global popup list notification widget reference.
///
/// This function sets the global context to point to the provided
/// `WidgetRef`, which is expected to be a `RobrixPopupNotificationRef`.
/// It is used to display popup notifications anywhere in the application.
pub fn set_global_popup_list(cx: &mut Cx, parent_ref: &WidgetRef) {
    Cx::set_global(
        cx,
        parent_ref.robrix_popup_notification(cx, ids!(popup_notification)),
    );
}

/// Kind of a popup notification.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PopupKind {
    /// Shows no icon at all.
    #[default]
    Blank,
    Error,
    Info,
    Success,
    Warning,
}

/// Popup notification item.
#[derive(Default, Debug, Clone)]
pub struct PopupItem {
    /// Text to be displayed in the popup.
    pub message: Cow<'static, str>,
    /// Duration in seconds after which the popup will be automatically closed.
    /// Maximum duration is 3 minutes.
    /// If none, the popup will not automatically close.
    pub auto_dismissal_duration: Option<f64>,
    /// Kind of the popup defined by [`PopupKind`].
    pub kind: PopupKind,
}

const TOAST_MAX_CHARS: usize = 48;

fn needs_card(message: &str) -> bool {
    message.contains(['\n', '\r']) || message.chars().nth(TOAST_MAX_CHARS).is_some()
}

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    mod.widgets.PopupCloseButton = ButtonFlat {
        grab_key_focus: false
        width: 28 height: 28
        margin: 0 padding: 0 spacing: 0
        text: ""
        a11y_name: #(crate::i18n::tr("Close")) i18n_a11y_name: "Close"
        align: Align{x: 0.5 y: 0.5}
        label_walk: Walk{width: 0 height: 0}
        icon_walk: Walk{width: 13 height: 13 margin: 0}
        draw_bg +: {
            border_radius: 7.0 border_size: 0.0
            color: (COLOR_TRANSPARENT)
            color_hover: mod.widgets.RINX_HOVER
            color_down: mod.widgets.RINX_PRESSED
        }
        draw_icon +: {svg: (ICON_CLOSE) color: mod.widgets.RINX_MUTED}
    }

    mod.widgets.PopupBadge = RoundedView {
        width: 28 height: 28 align: Align{x: 0.5 y: 0.5}
        draw_bg +: {border_radius: 14.0 color: mod.widgets.RINX_INFO_BG}
        popup_icon := Icon {
            width: Fit height: Fit
            icon_walk: Walk{width: 16 height: 16}
            draw_icon +: {svg: (ICON_INFO) color: mod.widgets.RINX_INFO_FG}
        }
    }

    mod.widgets.PopupText = Label {
        width: Fill height: Fit padding: 0
        flow: Flow.Right{wrap: true}
        draw_text +: {
            color: mod.widgets.RINX_INK
            text_style: mod.widgets.MESSAGE_TEXT_STYLE {font_size: (10.5 * mod.widgets.RINX_TEXT_SCALE)}
        }
    }

    // Each timed item updates only its own retained draw call.
    mod.widgets.PopupCountdown = View {
        width: Fill height: 2 new_batch: true show_bg: true
        margin: Inset{left: 21 right: 21 bottom: 3}
        draw_bg +: {
            color: instance(mod.widgets.RINX_ACCENT)
            anim_time: uniform(0.0)
            pixel: fn() {
                let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                sdf.box(0.0, 0.0, self.rect_size.x * (1.0 - self.anim_time), self.rect_size.y, 1.0)
                sdf.fill(self.color)
                return sdf.result
            }
        }
    }

    mod.widgets.PopupSurface = RoundedShadowView {
        width: Fit height: Fit flow: Down
        draw_bg +: {
            color: mod.widgets.RINX_ELEVATED
            border_color: mod.widgets.RINX_BORDER_OVERLAY
            border_size: 1.0 border_radius: mod.widgets.RINX_RADIUS_MD
            shadow_color: theme.color_elevation_4
            shadow_radius: 10.0 shadow_offset: vec2(0.0, 4.0)
        }
    }
    mod.widgets.PopupRow = View {
        width: Fill height: Fit clip_x: false clip_y: false
        popup_content := mod.widgets.PopupSurface {
            inner := View {
                width: Fit height: Fit flow: Right spacing: 10
                align: Align{y: 0.5}
                padding: Inset{top: 10 bottom: 10 left: 14 right: 10}
                badge := mod.widgets.PopupBadge {}
                popup_label := mod.widgets.PopupText {width: Fit{max: FitBound.Abs(360.0)}}
                close_button := mod.widgets.PopupCloseButton {}
            }
            progress_bar := mod.widgets.PopupCountdown {}
        }
    }
    mod.widgets.PopupCardRow = View {
        width: Fill height: Fit clip_x: false clip_y: false
        popup_content := mod.widgets.PopupSurface {
            width: Fill{max: 364}
            inner := View {
                width: Fill height: Fit spacing: 10 flow: Right
                padding: Inset{top: 14 bottom: 14 left: 14 right: 10}
                badge := mod.widgets.PopupBadge {
                    width: 34 height: 34 draw_bg.border_radius: 17.0
                    popup_icon +: {icon_walk: Walk{width: 19 height: 19}}
                }
                copy := View {
                    width: Fill height: Fit flow: Down spacing: 5
                    padding: Inset{top: 3}
                    popup_title := Label {
                        width: Fill height: Fit padding: 0
                        draw_text +: {
                            color: mod.widgets.RINX_INK
                            text_style: theme.font_bold{font_size: mod.widgets.RINX_FONT_MD}
                        }
                    }
                    details := ScrollYView {
                        width: Fill height: Fit{max: FitBound.Abs(160.0)}
                        popup_label := mod.widgets.PopupText {}
                    }
                }
                close_button := mod.widgets.PopupCloseButton {}
            }
            progress_bar := mod.widgets.PopupCountdown {}
        }
    }

    mod.widgets.RobrixPopupNotificationRightToLeftProgress = set_type_default() do #(RobrixPopupNotification::register_widget(vm)) {
        ..mod.widgets.SolidView
        width: Fill height: Fit flow: Down spacing: 10
        // The window body already clears the caption and the top safe area.
        padding: Inset{left: 16 right: 16 top: 16 bottom: 18}
        draw_bg +: {color: (COLOR_TRANSPARENT)}
        content: mod.widgets.PopupCardRow {}
        toast: mod.widgets.PopupRow {}
    }
    mod.widgets.RobrixPopupNotificationTopToBottomProgress = mod.widgets.RobrixPopupNotificationRightToLeftProgress {}
    mod.widgets.PopupList = View {
        width: Fill height: Fill
        margin: Inset{left: (mod.widgets.SAFE_INSET_PAD_LEFT) right: (mod.widgets.SAFE_INSET_PAD_RIGHT)}
        popup_notification := mod.widgets.RobrixPopupNotificationRightToLeftProgress {}
    }
    mod.widgets.PopupListTopToBottomProgress = mod.widgets.PopupList {
        popup_notification := mod.widgets.RobrixPopupNotificationTopToBottomProgress {}
    }
}

/// One visible notification, with its own dismissal and countdown.
struct PopupEntry {
    kind: PopupKind,
    card: bool,
    epoch: Option<u64>,
    view: View,
    close_timer: Timer,
    progress: Option<PopupProgress>,
    manages_progress: bool,
}

struct PopupProgress {
    started_at: f64,
    duration: f64,
}

// A compact desktop window still uses desktop notification placement.
fn notification_alignment(os: &OsType) -> f64 {
    match os {
        OsType::Ios(_) | OsType::Android(_) => 0.5,
        OsType::Web(params) if params.is_phone => 0.5,
        _ => 1.0,
    }
}

/// A widget that displays a vertical list of popups.
#[derive(Script, Widget)]
pub struct RobrixPopupNotification {
    #[rust]
    appearance: ThemeSnapshot,
    #[rust]
    row_alignment: f64,
    #[rust]
    restyle: bool,
    #[uid]
    uid: WidgetUid,
    #[source]
    source: ScriptObjectRef,
    #[live]
    pub content: Option<LivePtr>,
    #[live]
    toast: Option<LivePtr>,
    #[rust]
    pending: VecDeque<(Option<u64>, PopupItem)>,

    #[rust]
    draw_list: Option<DrawList2d>,
    #[redraw]
    #[live]
    draw_bg: DrawQuad,
    #[layout]
    layout: Layout,
    #[walk]
    walk: Walk,
    // Individual popup widgets and their timers, in display order.
    #[rust]
    popups: Vec<PopupEntry>,
    #[rust]
    progress_timer: Timer,
}

impl ScriptHook for RobrixPopupNotification {
    fn on_after_new(&mut self, vm: &mut ScriptVm) {
        self.row_alignment = notification_alignment(vm.cx().os_type());
        self.draw_list = Some(DrawList2d::script_new(vm));
    }

    fn on_after_apply(
        &mut self,
        vm: &mut ScriptVm,
        apply: &Apply,
        scope: &mut Scope,
        _value: ScriptValue,
    ) {
        self.appearance = crate::theme::snapshot_for_vm(vm);
        if apply.is_script_reapply() {
            for popup in &mut self.popups {
                let template = if popup.card { self.content } else { self.toast };
                if let Some(template) = template.filter(|_| popup.manages_progress) {
                    let label = popup.view.label(vm.cx_mut(), ids!(popup_label));
                    let text = label.text();
                    popup.view.script_apply(vm, apply, scope, template);
                    popup
                        .view
                        .label(vm.cx_mut(), ids!(popup_label))
                        .set_text(vm.cx_mut(), &text);
                }
            }
            self.restyle = true;
        }
        vm.with_cx_mut(|cx| {
            if let Some(draw_list) = &self.draw_list {
                draw_list.redraw(cx);
            }
        });
    }
}

impl Widget for RobrixPopupNotification {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        let current = crate::account_session::epoch();
        let count = self.popups.len();
        self.popups.retain(|popup| {
            if popup.epoch.is_some_and(|epoch| epoch != current) {
                cx.stop_timer(popup.close_timer);
                return false;
            }
            true
        });
        if self.popups.len() != count {
            self.refill(cx);
        }
        if std::mem::take(&mut self.restyle) {
            for popup in &mut self.popups {
                if popup.manages_progress {
                    style_popup(cx, popup, &self.appearance);
                }
            }
        }
        if matches!(event, Event::Signal) {
            while let Some(item) = PENDING_POPUP_NOTIFICATIONS.pop() {
                self.pending.push_back(item);
            }
            if !self.pending.is_empty() {
                self.refill(cx);
            }
        }
        if !self.progress_timer.is_empty() && self.progress_timer.is_event(event).is_some() {
            self.progress_timer = Timer::empty();
            let now = Cx::monotonic_now();
            for popup in &mut self.popups {
                if let Some(progress) = &popup.progress {
                    let fraction = if progress.duration > 0.0 {
                        ((now - progress.started_at) / progress.duration).clamp(0.0, 1.0) as f32
                    } else {
                        1.0
                    };
                    let bar = popup.view.view(cx, ids!(popup_content.progress_bar));
                    if let Some(mut bar) = bar.borrow_mut() {
                        // Keep the overlay's layout and text; repaint only the
                        // retained draw call with the new progress value.
                        bar.draw_bg
                            .draw_vars
                            .set_uniform_on_area(cx, id!(anim_time), &[fraction]);
                    }
                }
            }
            self.sync_progress_timer(cx);
        }
        if self.popups.is_empty() && !matches!(event, Event::Actions(_)) {
            return;
        }

        let mut remove_index = None;

        for (index, popup) in self.popups.iter_mut().enumerate() {
            popup.view.handle_event(cx, event, scope);

            if remove_index.is_none() && popup.close_timer.is_event(event).is_some() {
                remove_index = Some(index);
            }
        }

        if let Some(index) = remove_index {
            self.popups.remove(index);
            self.refill(cx);
        }

        self.widget_match_event(cx, event, scope);
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        let draw_list = self.draw_list.as_mut().unwrap();
        draw_list.begin_overlay_reuse(cx);
        if !self.popups.is_empty() {
            let width = cx.turtle().width() - self.layout.padding.left - self.layout.padding.right;
            self.draw_bg.begin(cx, walk, self.layout);
            for popup in &mut self.popups {
                popup.view.layout.align.x = self.row_alignment;
                if popup.manages_progress && !popup.card {
                    // Badge, close button, two gaps and surface padding.
                    if let Some(mut label) = popup.view.label(cx, ids!(popup_label)).borrow_mut() {
                        label.walk.width = Size::Fit {
                            min: None,
                            max: Some(FitBound::Abs((width - 100.).clamp(40., 360.))),
                        };
                    }
                }
                popup.view.draw_all(cx, scope);
            }
            self.draw_bg.end(cx);
        }
        draw_list.end(cx);
        DrawStep::done()
    }
}

impl RobrixPopupNotification {
    fn sync_progress_timer(&mut self, cx: &mut Cx) {
        if self.popups.iter().any(|popup| popup.progress.is_some()) {
            if self.progress_timer.is_empty() {
                self.progress_timer = cx.start_timeout(PROGRESS_UPDATE_SECONDS);
            }
        } else {
            cx.stop_timer(self.progress_timer);
            self.progress_timer = Timer::empty();
        }
    }

    fn redraw_overlay(&self, cx: &mut Cx) {
        if let Some(draw_list) = &self.draw_list {
            draw_list.redraw(cx);
        }
        self.draw_bg.redraw(cx);
    }

    /// Stacks toasts and cards in arrival order, within the same safe area.
    ///
    /// The popup's content is a string given by the `PopupItem` parameter.
    /// New popup will be displayed below the previous ones.
    pub fn push(&mut self, cx: &mut Cx, popup_item: PopupItem) {
        self.pending.push_back((None, popup_item));
        self.refill(cx);
    }

    // Keep every notification accessible. Only start its lifetime when it
    // reaches the screen, and check its original account again at that point.
    fn refill(&mut self, cx: &mut Cx) {
        let height = cx.display_context.screen_size.y;
        let capacity = if height > 0. && height < 540. {
            1
        } else if height < 840. {
            2
        } else {
            3
        };
        while self.popups.len() < capacity {
            let Some((epoch, item)) = self.pending.pop_front() else {
                break;
            };
            if epoch.is_some_and(|value| value != crate::account_session::epoch()) {
                continue;
            }
            let card = needs_card(&item.message);
            let view = view_from_live_ptr(cx, if card { self.content } else { self.toast });
            view.label(cx, ids!(popup_label))
                .set_text(cx, &item.message);
            let progress = item
                .auto_dismissal_duration
                .filter(|secs| secs.is_finite())
                .map(|secs| PopupProgress {
                    started_at: Cx::monotonic_now(),
                    duration: secs.clamp(0.001, 180.),
                });
            let close_timer = progress
                .as_ref()
                .map_or_else(Timer::empty, |p| cx.start_timeout(p.duration));
            let mut entry = PopupEntry {
                kind: item.kind,
                card,
                epoch,
                view,
                close_timer,
                progress,
                manages_progress: true,
            };
            style_popup(cx, &mut entry, &self.appearance);
            self.popups.push(entry);
        }
        self.sync_progress_timer(cx);
        self.redraw_overlay(cx);
    }

    /// Adds a new popup with a custom view.
    ///
    /// This allows arbitrary content to be displayed via RobrixPopupNotification's content live dsl.
    ///
    /// The `view` parameter should be constructed using `RobrixPopupNotification::content()`.
    /// The view should have a view with the id `popup_content` which should contain
    /// a `progress_bar` view with the id `progress_bar` and a `popup_label` view with the id `popup_label`.
    /// The `popup_label` view should have a `draw_text` field that will be used to display the popup's message.
    /// The custom view should also have a close button with the id `close_button` which should have a `draw_icon` field that will be used to display the close button's icon.
    ///
    /// The `auto_dismissal_duration` field of the `PopupItem` parameter will be used to automatically dismiss the popup after the given duration.
    /// If `auto_dismissal_duration` is `None`, the popup will not be automatically dismissed and the user will have to manually close it.
    pub fn push_with_custom_view(&mut self, popup_item: PopupItem, view: View, close_timer: Timer) {
        self.popups.push(PopupEntry {
            kind: popup_item.kind,
            epoch: None,
            card: true,
            view,
            close_timer,
            progress: None,
            manages_progress: false,
        });
    }

    /// Returns a clone of the template for each  popup in the list.
    ///
    /// This is used to construct the View for the popup notification.
    pub fn content(&self) -> Option<LivePtr> {
        self.content
    }
}

impl WidgetMatchEvent for RobrixPopupNotification {
    fn handle_actions(&mut self, cx: &mut Cx, actions: &Actions, _scope: &mut Scope) {
        if actions.iter().any(|a| {
            matches!(
                a.downcast_ref(),
                Some(crate::logout::logout_confirm_modal::LogoutAction::ClearAppState { .. })
            )
        }) {
            self.pending.clear();
            while PENDING_POPUP_NOTIFICATIONS.pop().is_some() {}
            for popup in self.popups.drain(..) {
                cx.stop_timer(popup.close_timer);
            }
            self.sync_progress_timer(cx);
            self.redraw_overlay(cx);
            return;
        }
        for (i, popup) in self.popups.iter_mut().enumerate() {
            if popup.view.button(cx, ids!(close_button)).clicked(actions) {
                cx.stop_timer(popup.close_timer);
                self.popups.remove(i);
                self.refill(cx);
                break;
            }
        }
    }
}
impl RobrixPopupNotificationRef {
    /// See [`RobrixPopupNotification::push()`].
    pub fn push(&self, cx: &mut Cx, popup_item: PopupItem) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.push(cx, popup_item);
        } else {
            log!("RobrixPopupNotificationRef is not initialized.");
        }
    }

    /// See [`RobrixPopupNotification::content()`].
    pub fn content(&self) -> Option<LivePtr> {
        if let Some(inner) = self.borrow() {
            inner.content()
        } else {
            None
        }
    }

    /// See [`RobrixPopupNotification::push_with_custom_view()`].
    pub fn push_with_custom_view(&self, popup_item: PopupItem, view: View, close_timer: Timer) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.push_with_custom_view(popup_item, view, close_timer);
        } else {
            log!("RobrixPopupNotificationRef is not initialized.");
        }
    }
}

/// Recolors an existing popup without restarting its dismissal timer.
fn style_popup(cx: &mut Cx, popup: &mut PopupEntry, theme: &ThemeSnapshot) {
    let kind = popup.kind;
    let view = &mut popup.view;
    if popup.card {
        let title = match kind {
            PopupKind::Error => crate::i18n::tr("Error"),
            PopupKind::Warning => crate::i18n::tr("Warning"),
            PopupKind::Info => crate::i18n::tr("Information"),
            PopupKind::Success => crate::i18n::tr("Success"),
            PopupKind::Blank => crate::i18n::tr("Notification"),
        };
        view.label(cx, ids!(popup_title)).set_text(cx, title);
    }
    let (fg, bg) = match kind {
        PopupKind::Error => (
            theme.role("color.status.danger.foreground"),
            theme.role("color.status.danger.background"),
        ),
        PopupKind::Warning => (
            theme.role("color.status.warning.foreground"),
            theme.role("color.status.warning.background"),
        ),
        PopupKind::Success => (
            theme.role("color.status.success.foreground"),
            theme.role("color.status.success.background"),
        ),
        PopupKind::Info => (
            theme.role("color.status.info.foreground"),
            theme.role("color.status.info.background"),
        ),
        PopupKind::Blank => (theme.ink, theme.surface),
    };
    let mut badge = view.view(cx, ids!(badge));
    badge.set_visible(cx, kind != PopupKind::Blank);
    script_apply_eval!(cx, badge, {draw_bg.color: #(bg)});
    let mut icon = view.widget(cx, ids!(popup_icon));
    match kind {
        PopupKind::Error => {
            script_apply_eval!(cx,icon,{draw_icon.svg:mod.widgets.ICON_FORBIDDEN});
        }
        PopupKind::Info => {
            script_apply_eval!(cx,icon,{draw_icon.svg:mod.widgets.ICON_INFO});
        }
        PopupKind::Success => {
            script_apply_eval!(cx,icon,{draw_icon.svg:mod.widgets.ICON_CHECKMARK});
        }
        PopupKind::Warning => {
            script_apply_eval!(cx,icon,{draw_icon.svg:mod.widgets.ICON_WARNING});
        }
        PopupKind::Blank => {}
    }
    script_apply_eval!(cx,icon,{draw_icon.color:#(fg)});
    let mut bar = view.view(cx, ids!(popup_content.progress_bar));
    bar.set_visible(cx, popup.progress.is_some());
    script_apply_eval!(cx, bar, {draw_bg.color: #(fg)});
}

#[cfg(test)]
mod tests;
