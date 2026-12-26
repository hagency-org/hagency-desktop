//! Shared settings dropdown face and popup styles.
use makepad_widgets::*;

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    // A single item within a Rinx-styled settings DropDown popup menu.
    mod.widgets.RobrixSettingsPopupMenuItem = PopupMenuItem {
        width: Fill, height: Fit
        flow: Flow.Right{wrap: false, row_align: RowAlign.Top}
        align: Align{x: 0.0, y: 0.5}
        padding: Inset{top: 8, bottom: 8, left: 28, right: 14}

        draw_text +: {
            ink_centered: false
            color: mod.widgets.RINX_INK,
            color_hover: mod.widgets.RINX_INK,
            color_active: mod.widgets.RINX_ACCENT_HOVER,
            text_style: SETTINGS_REGULAR_TEXT_STYLE {},
        }

        draw_bg +: {
            color: mod.widgets.RINX_ELEVATED,
            color_hover: mod.widgets.RINX_SELECTED,
            color_active: mod.widgets.RINX_SELECTED,
            border_color: vec4(0.0, 0.0, 0.0, 0.0),
            border_color_hover: vec4(0.0, 0.0, 0.0, 0.0),
            border_color_active: vec4(0.0, 0.0, 0.0, 0.0),
            border_size: 0.0,
            border_radius: mod.widgets.RINX_RADIUS_XS,
            mark_color: vec4(0.0, 0.0, 0.0, 0.0),
            mark_color_active: mod.widgets.RINX_ACCENT_HOVER,
        }
    }

    // The popup list shown when a RobrixSettingsDropDown is opened.
    mod.widgets.RobrixSettingsPopupMenu = PopupMenu {
        width: 260, height: Fit
        padding: 4,

        menu_item: mod.widgets.RobrixSettingsPopupMenuItem{}

        draw_bg +: {
            color: mod.widgets.RINX_ELEVATED,
            border_color: mod.widgets.RINX_BORDER_OVERLAY,
            border_size: 1.0,
            border_radius: mod.widgets.RINX_RADIUS_SM,
        }
    }

    // A wrapping variant of RobrixSettingsPopupMenuItem for long dynamic labels
    // (such as account device and session descriptions).
    mod.widgets.RobrixWrappingSettingsPopupMenuItem = mod.widgets.RobrixSettingsPopupMenuItem {
        height: Fit
        flow: Flow.Right{wrap: true, row_align: RowAlign.Top}
        padding: Inset{top: 8, bottom: 8, left: 28, right: 14}
    }

    // A DropDown styled to match other Rinx settings controls.
    mod.widgets.RobrixSettingsDropDown = DropDownFlat {
        width: 218, height: mod.widgets.RINX_CTRL_MD,
        flow: Flow.Right{wrap: false, row_align: RowAlign.Top}
        padding: Inset{top: 0, bottom: 0, left: 12, right: 30}
        margin: Inset{left: 5, top: 5, bottom: 5}
        align: Align{x: 0.0, y: 0.5}

        popup_menu: mod.widgets.RobrixSettingsPopupMenu {}

        draw_text +: {
            ink_centered: false
            color: mod.widgets.RINX_INK,
            color_hover: mod.widgets.RINX_INK,
            color_focus: mod.widgets.RINX_INK,
            color_down: mod.widgets.RINX_INK,
            text_style: SETTINGS_REGULAR_TEXT_STYLE {},
        }

        draw_bg +: {
            color: mod.widgets.RINX_SURFACE,
            color_hover: mod.widgets.RINX_SURFACE,
            color_down: mod.widgets.RINX_SURFACE,
            color_focus: mod.widgets.RINX_SURFACE,
            border_color: mod.widgets.RINX_BORDER_STRONG,
            border_color_hover: mod.widgets.RINX_ACCENT,
            border_color_focus: mod.widgets.RINX_ACCENT_HOVER,
            border_color_down: mod.widgets.RINX_ACCENT_HOVER,
            border_size: 1.0,
            border_radius: mod.widgets.RINX_RADIUS_XS,
            arrow_color: mod.widgets.RINX_INK,
            arrow_color_hover: (COLOR_ACTIVE_PRIMARY_DARKER),
            arrow_color_focus: (COLOR_ACTIVE_PRIMARY_DARKER),
            arrow_color_down: (COLOR_ACTIVE_PRIMARY_DARKER),

            // The base DropDownFlat shader draws the arrow BEFORE the box,
            // so the box fill paints over it. Override to draw the rounded
            // rect first and then the arrow on top.
            pixel: fn() {
                let sdf = Sdf2d.viewport(self.pos * self.rect_size)

                sdf.box(
                    self.border_size
                    self.border_size
                    self.rect_size.x - self.border_size * 2.
                    self.rect_size.y - self.border_size * 2.
                    self.border_radius
                )

                let fill = self.color
                    .mix(self.color_focus, self.focus)
                    .mix(self.color_hover, self.hover)
                    .mix(self.color_down, self.down * self.hover)
                    .mix(self.color_disabled, self.disabled)

                let stroke = self.border_color
                    .mix(self.border_color_hover, self.hover)
                    .mix(self.border_color_down, self.down * self.hover)
                    .mix(self.border_color_focus, self.focus)
                    .mix(self.border_color_disabled, self.disabled)

                sdf.fill_keep(fill)
                sdf.stroke(stroke, max(self.border_size, self.focus * (1.0 - self.disabled) * 2.0))

                // Draw the down-arrow triangle centered vertically on the face.
                let c = vec2(self.rect_size.x - 14.0, self.rect_size.y * 0.5)
                let sz = 3.5
                let half_h = sz * 0.625
                sdf.move_to(c.x - sz, c.y - half_h)
                sdf.line_to(c.x + sz, c.y - half_h)
                sdf.line_to(c.x, c.y + half_h)
                sdf.close_path()

                let arrow = self.arrow_color
                    .mix(self.arrow_color_focus, self.focus)
                    .mix(self.arrow_color_hover, self.hover)
                    .mix(self.arrow_color_down, self.down * self.hover)
                    .mix(self.arrow_color_disabled, self.disabled)

                sdf.fill(arrow)

                return sdf.result
            }
        }
    }
}

/// Popup menus draw in the window overlay, where Fill cannot see the field's parent.
pub(crate) fn fit_agent_menu(cx: &mut Cx, mut picker: DropDownRef, last_width: &mut f64) {
    let width = picker.area().rect(cx).size.x;
    if width <= 0.0 || width == *last_width {
        return;
    }
    script_apply_eval!(cx, picker, {
        popup_menu: mod.widgets.RobrixSettingsPopupMenu {
            width: #(width)
            menu_item: mod.widgets.RobrixSettingsPopupMenuItem {
                height: 36
                padding: Inset{top: 0, bottom: 0, left: 28, right: 14}
            }
        }
    });
    *last_width = width;
}

/// Syncs a full-width settings dropdown's overlay popup width to the control's
/// rendered width while allowing long labels (such as device display names) to
/// wrap onto multiple lines instead of clipping horizontally.
pub(crate) fn fit_wrapping_dropdown_menu(
    cx: &mut Cx,
    mut picker: DropDownRef,
    last_width: &mut f64,
) {
    let width = picker.area().rect(cx).size.x;
    if width <= 0.0 || width == *last_width {
        return;
    }
    script_apply_eval!(cx, picker, {
        popup_menu: mod.widgets.RobrixSettingsPopupMenu {
            width: #(width)
            menu_item: mod.widgets.RobrixWrappingSettingsPopupMenuItem {}
        }
    });
    *last_width = width;
}
