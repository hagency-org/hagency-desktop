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
            border_radius: mod.widgets.RINX_RADIUS_XS

            color: mod.widgets.RINX_ACCENT
            color_hover: mod.widgets.RINX_ACCENT_HOVER
            color_down: mod.widgets.RINX_ACCENT_DOWN
            color_disabled: mod.widgets.RINX_FIELD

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
        icon_walk: Walk{width: mod.widgets.RINX_ICON_SM, height: mod.widgets.RINX_ICON_SM}

        draw_text +: {
            ink_centered: false
            color: mod.widgets.RINX_ON_ACCENT
            color_hover: mod.widgets.RINX_ON_ACCENT
            color_down: mod.widgets.RINX_ON_ACCENT
            color_disabled: mod.widgets.RINX_DISABLED
            text_style: mod.widgets.REGULAR_TEXT {font_size: mod.widgets.RINX_FONT_SM},
        }
        text: ""
    }

    // Green button for positive/accept actions: joining a room, confirming, accepting an invite.
    mod.widgets.RobrixPositiveIconButton = mod.widgets.RobrixIconButton {
        draw_bg +: {
            border_color: mod.widgets.RINX_SUCCESS_FG
            border_color_hover: mod.widgets.RINX_SUCCESS_FG
            border_color_down: mod.widgets.RINX_SUCCESS_FG
            color: mod.widgets.RINX_SUCCESS_BG
            color_hover: mod.widgets.RINX_SUCCESS_BG
            color_down: mod.widgets.RINX_SUCCESS_BG
        }
        draw_icon.color: mod.widgets.RINX_SUCCESS_FG
        draw_text +: {
            color: mod.widgets.RINX_SUCCESS_FG
            color_hover: mod.widgets.RINX_SUCCESS_FG
            color_down: mod.widgets.RINX_SUCCESS_FG
        }
    }

    // Red button for negative/dangerous actions: rejecting, leaving, deleting, blocking.
    mod.widgets.RobrixNegativeIconButton = mod.widgets.RobrixIconButton {
        draw_bg +: {
            border_color: mod.widgets.RINX_DANGER_FG
            border_color_hover: mod.widgets.RINX_DANGER_FG
            border_color_down: mod.widgets.RINX_DANGER_FG
            color: mod.widgets.RINX_DANGER_BG
            color_hover: mod.widgets.RINX_DANGER_BG
            color_down: mod.widgets.RINX_DANGER_BG
        }
        draw_icon.color: mod.widgets.RINX_DANGER_FG
        draw_text +: {
            color: mod.widgets.RINX_DANGER_FG
            color_hover: mod.widgets.RINX_DANGER_FG
            color_down: mod.widgets.RINX_DANGER_FG
        }
    }

    // Gray button for cancel/dismiss actions: canceling, closing, going back.
    mod.widgets.RobrixNeutralIconButton = mod.widgets.RobrixIconButton {
        draw_bg +: {
            border_color: mod.widgets.RINX_BORDER
            border_color_hover: mod.widgets.RINX_BORDER
            border_color_down: mod.widgets.RINX_BORDER
            color: mod.widgets.RINX_FIELD
            color_hover: mod.widgets.RINX_PRESSED
            color_down: mod.widgets.RINX_PRESSED
        }
        draw_icon.color: mod.widgets.RINX_INK
        draw_text +: {
            color: mod.widgets.RINX_INK
            color_hover: mod.widgets.RINX_INK
            color_down: mod.widgets.RINX_INK
        }
    }

    mod.widgets.RinxBackButton = mod.widgets.RobrixNeutralIconButton {
        text: ""
        width: mod.widgets.RINX_CTRL_MD
        height: mod.widgets.RINX_CTRL_MD
        padding: 0
        spacing: 0
        align: Align{x: 0.5 y: 0.5}
        icon_walk: Walk{width: mod.widgets.RINX_ICON_SM height: mod.widgets.RINX_ICON_SM margin: 0}
        draw_icon.svg: ICON_ARROW_BACK
    }

    mod.widgets.RinxChatInfoButton = mod.widgets.RobrixNeutralIconButton {
        width: 44 height: 44 padding: 0 spacing: 0
        align: Align{x: 0.5 y: 0.5}
        text: "···"
        draw_text +: {color: mod.widgets.RINX_INK text_style: theme.font_bold {font_size: mod.widgets.RINX_FONT_XL}}
        draw_bg +: {color: #0000 color_hover: mod.widgets.RINX_HOVER color_down: mod.widgets.RINX_PRESSED border_size: 0}
        icon_walk: Walk{width: 0 height: 0}
    }

    mod.widgets.RinxRoomInfoToggleButton = mod.widgets.NavigationBarButton {
        tooltip_below: true
        width: 36 height: 36 padding: 0 spacing: 0
        align: Align{x: 0.5 y: 0.5}
        tooltip_text: #(crate::i18n::tr("Show room information"))
        icon := Icon {icon_walk: Walk{width: mod.widgets.RINX_ICON_MD height: mod.widgets.RINX_ICON_MD} draw_icon +: {svg: ICON_PANEL_RIGHT color: mod.widgets.RINX_INK}}
        draw_bg +: {color_hover: mod.widgets.RINX_HOVER color_active: mod.widgets.RINX_SELECTED border_size: 0}
    }

    mod.widgets.RinxCaptionIconButton = mod.widgets.NavigationBarButton {
        tooltip_below: true
        width: 28 height: 28 padding: 0 spacing: 0
        align: Align{x: 0.5 y: 0.5}
        icon := Icon {icon_walk: Walk{width: 17 height: 17} draw_icon +: {svg: ICON_PANEL_LEFT_OPEN color: mod.widgets.RINX_INK}}
        draw_bg +: {color_hover: mod.widgets.RINX_HOVER color_active: mod.widgets.RINX_SELECTED border_size: 0 border_radius: mod.widgets.RINX_RADIUS_XS}
    }

    // Standard action buttons for modal footers (`ModalButtonsRow`).
    // Fixed scaled height with zero vertical padding keeps English, CJK, and
    // 16px icons vertically centered across `RINX_TEXT_SCALE` 1.0x..1.35x.
    mod.widgets.RinxModalButton = RinxFocusButton {
        width: Fit{min: FitBound.Abs(104.0)}
        height: mod.widgets.RINX_CTRL_MD
        flow: Flow.Right{wrap: false, row_align: RowAlign.Top}
        align: Align{x: 0.5, y: 0.5}
        padding: Inset{left: 16, right: 16, top: 0, bottom: 0}
        spacing: 8
        margin: 0
        grab_key_focus: false
        icon_walk: Walk{width: mod.widgets.RINX_ICON_SM, height: mod.widgets.RINX_ICON_SM, margin: 0}
        animator.hover.off.from.all.duration: mod.widgets.RINX_MOTION
        animator.hover.on.from.all.duration: mod.widgets.RINX_MOTION

        draw_bg +: {
            border_size: 1.0
            border_radius: mod.widgets.RINX_RADIUS_SM
            color_disabled: mod.widgets.RINX_FIELD
            border_color_disabled: mod.widgets.RINX_BORDER
            color_2: vec4(-1.0, -1.0, -1.0, -1.0)
            color_2_hover: vec4(-1.0, -1.0, -1.0, -1.0)
            color_2_down: vec4(-1.0, -1.0, -1.0, -1.0)
            color_2_focus: vec4(-1.0, -1.0, -1.0, -1.0)
            border_color_2: vec4(-1.0, -1.0, -1.0, -1.0)
        }

        draw_text +: {
            ink_centered: false
            color_disabled: mod.widgets.RINX_DISABLED
            text_style: theme.font_regular {font_size: mod.widgets.RINX_FONT_MD}
        }
        text: ""
    }

    mod.widgets.RinxModalNeutralButton = mod.widgets.RinxModalButton {
        draw_bg +: {
            color: mod.widgets.RINX_SURFACE
            color_focus: mod.widgets.RINX_SURFACE
            color_hover: mod.widgets.RINX_HOVER
            color_down: mod.widgets.RINX_PRESSED
            border_color: mod.widgets.RINX_BORDER_STRONG
            border_color_hover: mod.widgets.RINX_BORDER_STRONG
            border_color_down: mod.widgets.RINX_BORDER_STRONG
            border_color_focus: mod.widgets.RINX_BORDER_STRONG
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
