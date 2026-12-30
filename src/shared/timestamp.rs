//! A simple text label that shows a brief timestamp by default
//! and can show additional information (like a complete date) upon hover.

use chrono::{DateTime, Local};
use makepad_widgets::*;


script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*


    mod.widgets.Timestamp = #(Timestamp::register_widget(vm)) {
        width: Fit, height: Fit
        flow: Flow.Right { wrap: false },

        ts_label := Label {
            width: Fit, height: Fit
            flow: Flow.Right { wrap: false },
            padding: 0,
            draw_text +: {
                text_style: TIMESTAMP_TEXT_STYLE {},
                color: (TIMESTAMP_TEXT_COLOR)
            }
        }
    }
}

/// A text input (with a search icon and cancel button) used to filter the rooms list.
///
/// See the module-level docs for more detail.
#[derive(Script, ScriptHook, Widget)]
pub struct Timestamp {
    #[deref] view: View,

    #[rust] dt: DateTime<Local>,
    #[rust] applied_dt: Option<(DateTime<Local>, &'static str)>,
}

impl Widget for Timestamp {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.view.handle_event(cx, event, scope);

        let area = self.view.area();
        let should_hover_in = match event.hits(cx, area) {
            Hit::FingerLongPress(_)
            | Hit::FingerHoverIn(..) => true,
            Hit::FingerUp(fue) if fue.is_over && fue.is_primary_hit() => true,
            Hit::FingerHoverOut(_) => {
                cx.widget_action(self.widget_uid(),  TooltipAction::HoverOut);
                false
            }
            _ => false,
        };
        if should_hover_in {
            // Format UI timestamps using the selected interface language.
            let locale_extended_fmt_en_us = crate::i18n::full_date_format();
            cx.widget_action(
                self.widget_uid(), 
                TooltipAction::HoverIn {
                    text: self.dt.format(locale_extended_fmt_en_us).to_string(),
                    widget_rect: area.rect(cx),
                    options: CalloutTooltipOptions {
                        position: TooltipPosition::Right,
                        ..Default::default()
                    },
                },
            );
        }
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        self.set_date_time(cx, self.dt);
        self.view.draw_walk(cx, scope, walk)
    }
}

impl Timestamp {
    pub fn set_date_time(&mut self, cx: &mut Cx, dt: DateTime<Local>) {
        // Format UI timestamps using the selected interface language,
        // skipping redundant Chrono formatting on repeated draws of the same timestamp.
        let locale_fmt_en_us = crate::i18n::time_format();
        if self.applied_dt == Some((dt, locale_fmt_en_us)) {
            return;
        }
        self.label(cx, ids!(ts_label)).set_text(
            cx,
            &dt.format(locale_fmt_en_us).to_string()
        );
        self.dt = dt;
        self.applied_dt = Some((dt, locale_fmt_en_us));
    }
}

impl TimestampRef {
    pub fn set_date_time(&self, cx: &mut Cx, dt: DateTime<Local>) {
        if let Some(mut inner) = self.borrow_mut() {
            inner.set_date_time(cx, dt);
        }
    }
}
