use makepad_widgets::*;

/// Keep Makepad's input gate and disabled animation in sync.
pub fn set_button_enabled(cx: &mut Cx, button: &ButtonRef, enabled: bool) {
    button.set_enabled(cx, enabled);
    if let Some(mut button) = button.borrow_mut() {
        if button.disabled(cx) == enabled {
            button.set_disabled(cx, !enabled);
        }
    }
}

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    mod.widgets.RobrixIconButton = RinxFocusButton {
        width: Fit,
        height: Fit,
        min_height: 0,
        flow: Flow.Right{wrap: false, row_align: RowAlign.Top}
        spacing: 10,
        padding: Inset{left: 10, right: 10, top: 6, bottom: 6},
        margin: 0,
        align: Align{x: 0.5, y: 0.5}
        grab_key_focus: false

        draw_bg +: {
            border_size: 0.0
            border_radius: 4.0

            color: (COLOR_ACTIVE_PRIMARY)
            color_hover: (COLOR_ACTIVE_PRIMARY_DARKER)
            color_down: mod.widgets.RINX_ACCENT_DOWN
            color_disabled: (COLOR_BG_DISABLED)

            border_color: #0000
            border_color_hover: #0000
            border_color_down: #0000
            border_color_disabled: #0000

            // Disable gradient (color_2) by default
            color_2_hover: vec4(-1.0, -1.0, -1.0, -1.0)
            color_2_down: vec4(-1.0, -1.0, -1.0, -1.0)
            color_2_focus: vec4(-1.0, -1.0, -1.0, -1.0)
            color_2: vec4(-1.0, -1.0, -1.0, -1.0)
            border_color_2: vec4(-1.0, -1.0, -1.0, -1.0)
        }

        draw_icon.color: mod.widgets.RINX_ON_ACCENT
        icon_walk: Walk{width: 16, height: 16}

        draw_text +: {
            ink_centered: false
            color: mod.widgets.RINX_ON_ACCENT
            color_hover: mod.widgets.RINX_ON_ACCENT
            color_down: mod.widgets.RINX_ON_ACCENT
            color_disabled: (COLOR_FG_DISABLED)
            text_style: mod.widgets.REGULAR_TEXT {font_size: (10 * mod.widgets.RINX_TEXT_SCALE)},
        }
        text: ""
    }

    // Green button for positive/accept actions: joining a room, confirming, accepting an invite.
    mod.widgets.RobrixPositiveIconButton = mod.widgets.RobrixIconButton {
        draw_bg +: {
            border_color: (COLOR_FG_ACCEPT_GREEN)
            border_color_hover: (COLOR_FG_ACCEPT_GREEN)
            border_color_down: (COLOR_FG_ACCEPT_GREEN)
            color: (COLOR_BG_ACCEPT_GREEN)
            color_hover: mod.widgets.RINX_SUCCESS_BG
            color_down: mod.widgets.RINX_SUCCESS_BG
        }
        draw_icon.color: (COLOR_FG_ACCEPT_GREEN)
        draw_text +: {
            color: (COLOR_FG_ACCEPT_GREEN)
            color_hover: (COLOR_FG_ACCEPT_GREEN)
            color_down: (COLOR_FG_ACCEPT_GREEN)
        }
    }

    // Red button for negative/dangerous actions: rejecting, leaving, deleting, blocking.
    mod.widgets.RobrixNegativeIconButton = mod.widgets.RobrixIconButton {
        draw_bg +: {
            border_color: (COLOR_FG_DANGER_RED)
            border_color_hover: (COLOR_FG_DANGER_RED)
            border_color_down: (COLOR_FG_DANGER_RED)
            color: (COLOR_BG_DANGER_RED)
            color_hover: mod.widgets.RINX_DANGER_BG
            color_down: mod.widgets.RINX_DANGER_BG
        }
        draw_icon.color: (COLOR_FG_DANGER_RED)
        draw_text +: {
            color: (COLOR_FG_DANGER_RED)
            color_hover: (COLOR_FG_DANGER_RED)
            color_down: (COLOR_FG_DANGER_RED)
        }
    }

    // Gray button for cancel/dismiss actions: canceling, closing, going back.
    mod.widgets.RobrixNeutralIconButton = mod.widgets.RobrixIconButton {
        draw_bg +: {
            border_color: (COLOR_BG_DISABLED)
            border_color_hover: (COLOR_BG_DISABLED)
            border_color_down: (COLOR_BG_DISABLED)
            color: (COLOR_SECONDARY)
            color_hover: mod.widgets.RINX_PRESSED
            color_down: mod.widgets.RINX_PRESSED
        }
        draw_icon.color: (COLOR_TEXT)
        draw_text +: {
            color: (COLOR_TEXT)
            color_hover: (COLOR_TEXT)
            color_down: (COLOR_TEXT)
        }
    }

    mod.widgets.RinxBackButton = mod.widgets.RobrixNeutralIconButton {
        text: #(crate::i18n::tr("Back")) i18n_text: "Back"
        height: 40 padding: Inset{left: 12 right: 12 top: 0 bottom: 0} spacing: 6
        icon_walk: Walk{width: 16 height: 16} draw_icon.svg: ICON_ARROW_BACK
    }

    mod.widgets.RinxChatInfoButton = mod.widgets.RobrixNeutralIconButton {
        width: 44 height: 44 padding: 0 spacing: 0
        align: Align{x: 0.5 y: 0.5}
        text: "···"
        draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_bold {font_size: (18 * mod.widgets.RINX_TEXT_SCALE)}}
        draw_bg +: {color: #0000 color_hover: mod.widgets.RINX_HOVER color_down: mod.widgets.RINX_PRESSED border_size: 0}
        icon_walk: Walk{width: 0 height: 0}
    }

    mod.widgets.RinxRoomInfoToggleButton = mod.widgets.NavigationBarButton {
        tooltip_below: true
        width: 36 height: 36 padding: 0 spacing: 0
        align: Align{x: 0.5 y: 0.5}
        tooltip_text: #(crate::i18n::tr("Show room information"))
        icon := Icon {icon_walk: Walk{width: 20 height: 20} draw_icon +: {svg: ICON_PANEL_RIGHT color: mod.widgets.RINX_INK}}
        draw_bg +: {color_hover: mod.widgets.RINX_HOVER color_active: mod.widgets.RINX_SELECTED border_size: 0}
    }

    mod.widgets.RinxCaptionIconButton = mod.widgets.NavigationBarButton {
        tooltip_below: true
        width: 28 height: 28 padding: 0 spacing: 0
        align: Align{x: 0.5 y: 0.5}
        icon := Icon {icon_walk: Walk{width: 17 height: 17} draw_icon +: {svg: ICON_PANEL_LEFT_OPEN color: mod.widgets.RINX_INK}}
        draw_bg +: {color_hover: mod.widgets.RINX_HOVER color_active: mod.widgets.RINX_SELECTED border_size: 0 border_radius: 4.0}
    }

    // Standard action buttons for modal footers (`ModalButtonsRow`).
    // Fixed scaled height with zero vertical padding keeps English, CJK, and
    // 16px icons vertically centered across `RINX_TEXT_SCALE` 1.0x..1.35x.
    mod.widgets.RinxModalButton = RinxFocusButton {
        width: Fit{min: FitBound.Abs(104.0)}
        height: (38.0 * mod.widgets.RINX_TEXT_SCALE)
        flow: Flow.Right{wrap: false, row_align: RowAlign.Top}
        align: Align{x: 0.5, y: 0.5}
        padding: Inset{left: 16, right: 16, top: 0, bottom: 0}
        spacing: 8
        margin: 0
        grab_key_focus: false
        icon_walk: Walk{width: 16, height: 16, margin: 0}
        animator.hover.off.from.all.duration: mod.widgets.RINX_MOTION
        animator.hover.on.from.all.duration: mod.widgets.RINX_MOTION

        draw_bg +: {
            border_size: 1.0
            border_radius: 5.0
            color_disabled: (mod.widgets.RBX_BG_DISABLED)
            border_color_disabled: mod.widgets.RINX_BORDER
            color_2: vec4(-1.0, -1.0, -1.0, -1.0)
            color_2_hover: vec4(-1.0, -1.0, -1.0, -1.0)
            color_2_down: vec4(-1.0, -1.0, -1.0, -1.0)
            color_2_focus: vec4(-1.0, -1.0, -1.0, -1.0)
            border_color_2: vec4(-1.0, -1.0, -1.0, -1.0)
        }

        draw_text +: {
            ink_centered: false
            color_disabled: (mod.widgets.RBX_FG_DISABLED)
            text_style: theme.font_regular {font_size: (11.5 * mod.widgets.RINX_TEXT_SCALE)}
        }
        text: ""
    }

    mod.widgets.RinxModalNeutralButton = mod.widgets.RinxModalButton {
        draw_bg +: {
            color: mod.widgets.RINX_SURFACE
            color_focus: mod.widgets.RINX_SURFACE
            color_hover: mod.widgets.RINX_HOVER
            color_down: mod.widgets.RINX_PRESSED
            border_color: mod.widgets.RBX_STROKE_STRONG
            border_color_hover: mod.widgets.RBX_STROKE_STRONG
            border_color_down: mod.widgets.RBX_STROKE_STRONG
            border_color_focus: mod.widgets.RBX_STROKE_STRONG
        }
        draw_icon.color: mod.widgets.RINX_INK
        draw_text +: {
            color: mod.widgets.RINX_INK
            color_hover: mod.widgets.RINX_INK
            color_down: mod.widgets.RINX_INK
            color_focus: mod.widgets.RINX_INK
        }
    }

    mod.widgets.RinxModalPrimaryButton = mod.widgets.RinxModalButton {
        draw_bg +: {
            color: mod.widgets.RINX_ACCENT
            color_focus: mod.widgets.RINX_ACCENT
            color_hover: mod.widgets.RINX_ACCENT_HOVER
            color_down: mod.widgets.RINX_ACCENT_DOWN
            border_color: mod.widgets.RINX_ACCENT
            border_color_hover: mod.widgets.RINX_ACCENT_HOVER
            border_color_down: mod.widgets.RINX_ACCENT_DOWN
            border_color_focus: mod.widgets.RINX_ACCENT
        }
        draw_icon.color: mod.widgets.RINX_ON_ACCENT
        draw_text +: {
            color: mod.widgets.RINX_ON_ACCENT
            color_hover: mod.widgets.RINX_ON_ACCENT
            color_down: mod.widgets.RINX_ON_ACCENT
            color_focus: mod.widgets.RINX_ON_ACCENT
        }
    }

    mod.widgets.RinxModalPositiveButton = mod.widgets.RinxModalButton {
        draw_bg +: {
            color: mod.widgets.RINX_SUCCESS_BG
            color_focus: mod.widgets.RINX_SUCCESS_BG
            color_hover: mix(mod.widgets.RINX_SUCCESS_BG, mod.widgets.RINX_SUCCESS_FG, 0.12)
            color_down: mix(mod.widgets.RINX_SUCCESS_BG, mod.widgets.RINX_SUCCESS_FG, 0.22)
            border_color: mod.widgets.RINX_SUCCESS_FG
            border_color_hover: mod.widgets.RINX_SUCCESS_FG
            border_color_down: mod.widgets.RINX_SUCCESS_FG
            border_color_focus: mod.widgets.RINX_SUCCESS_FG
        }
        draw_icon.color: mod.widgets.RINX_SUCCESS_FG
        draw_text +: {
            color: mod.widgets.RINX_SUCCESS_FG
            color_hover: mod.widgets.RINX_SUCCESS_FG
            color_down: mod.widgets.RINX_SUCCESS_FG
            color_focus: mod.widgets.RINX_SUCCESS_FG
        }
    }

    mod.widgets.RinxModalNegativeButton = mod.widgets.RinxModalButton {
        draw_bg +: {
            color: mod.widgets.RINX_DANGER_BG
            color_focus: mod.widgets.RINX_DANGER_BG
            color_hover: mix(mod.widgets.RINX_DANGER_BG, mod.widgets.RINX_DANGER_FG, 0.12)
            color_down: mix(mod.widgets.RINX_DANGER_BG, mod.widgets.RINX_DANGER_FG, 0.22)
            border_color: mod.widgets.RINX_DANGER_FG
            border_color_hover: mod.widgets.RINX_DANGER_FG
            border_color_down: mod.widgets.RINX_DANGER_FG
            border_color_focus: mod.widgets.RINX_DANGER_FG
        }
        draw_icon.color: mod.widgets.RINX_DANGER_FG
        draw_text +: {
            color: mod.widgets.RINX_DANGER_FG
            color_hover: mod.widgets.RINX_DANGER_FG
            color_down: mod.widgets.RINX_DANGER_FG
            color_focus: mod.widgets.RINX_DANGER_FG
        }
    }
}
