use makepad_widgets::*;

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*


    mod.widgets.TitleLabel = Label {
        width: Fill, height: Fit
        margin: Inset{top: 5},
        align: Align{x: 0.0, y: 0.5}
        flow: Flow.Right{wrap: true},
        draw_text +: {
            text_style: TITLE_TEXT {font_size: mod.widgets.RINX_FONT_XL},
            color: mod.widgets.RINX_INK
        }
    }

    mod.widgets.SubsectionLabel = Label {
        width: Fill, height: Fit
        margin: Inset{top: 5},
        align: Align{x: 0.0, y: 0.5}
        flow: Flow.Right { wrap: true },
        draw_text +: {
            color: mod.widgets.RINX_INK,
            text_style: theme.font_bold { font_size: mod.widgets.RINX_FONT_LG },
        }
    }

    mod.widgets.LineH = RoundedView {
        width: Fill,
        height: 2.0,
        margin: 0.0,
        padding: 0.0, spacing: 0.0
        show_bg: true
        draw_bg +: {color: instance(mod.widgets.RINX_BORDER_SUBTLE)}
    }

    mod.widgets.Filler = View { width: Fill, height: Fill }

    mod.widgets.FillerX = View { width: Fill, height: Fit }
    mod.widgets.FillerY = View { width: Fit,  height: Fill }


    // The base widget definition used for all "small" modals in Rinx.
    mod.widgets.SmallModal = RoundedView {
        width: Fill { max: 420 }
        height: Fit { max: FitBound.Rel{base: Base.Full, factor: 1.0} }
        margin: 20
        padding: Inset{top: 26, right: 24, bottom: 20, left: 24}
        flow: Down

        // Make the modal scrollable for cases when it's too tall for the app window.
        scroll_bars: ScrollBars {
            show_scroll_x: false
            show_scroll_y: true
            scroll_bar_y.drag_scrolling: true
        }

        show_bg: true
        draw_bg +: {
            color: mod.widgets.RINX_ELEVATED
            border_color: mod.widgets.RINX_BORDER_OVERLAY
            border_size: 1.0
            border_radius: mod.widgets.RINX_RADIUS_LG
        }
    }

    mod.widgets.ModalTitle = Label {
        width: Fill, height: Fit
        flow: Flow.Right{wrap: true}
        align: Align{x: 0.5}
        margin: Inset{bottom: 18}
        draw_text +: {
            text_style: TITLE_TEXT {font_size: mod.widgets.RINX_FONT_LG},
            color: mod.widgets.RINX_INK
        }
    }

    // A modal body or description label, which fills the width and wraps.
    mod.widgets.ModalBody = Label {
        width: Fill, height: Fit
        flow: Flow.Right{wrap: true}
        draw_text +: {
            text_style: REGULAR_TEXT {font_size: mod.widgets.RINX_FONT_MD},
            color: mod.widgets.RINX_INK
        }
    }

    // A modal buttons row that fills the width, is right-aligned,
    // and wraps to the next line.
    mod.widgets.ModalButtonsRow = View {
        width: Fill, height: Fit
        flow: Flow.Right{wrap: true}
        align: Align{x: 1.0, y: 0.5}
        spacing: 12
        wrap_spacing: 10
        padding: Inset{top: 20, bottom: 4}
    }
}
