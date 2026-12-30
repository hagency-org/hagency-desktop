use makepad_widgets::*;

script_mod! {

    use mod.prelude.widgets.*
    use mod.widgets.*

    mod.widgets.ICON_ADD              = crate_resource("self://resources/icons/add.svg")
    mod.widgets.ICON_ADD_REACTION     = crate_resource("self://resources/icons/add_reaction.svg")
    mod.widgets.ICON_ADD_PHOTO        = crate_resource("self://resources/icons/add_photo.svg")
    mod.widgets.ICON_ADD_USER         = crate_resource("self://resources/icons/add_user.svg")
    mod.widgets.ICON_ADD_WALLET       = crate_resource("self://resources/icons/add_wallet.svg")
    mod.widgets.ICON_FLAG = crate_resource("self://resources/icons/flag.svg")
    mod.widgets.ICON_MUTE = crate_resource("self://resources/icons/microphone_off.svg")
    mod.widgets.ICON_FORBIDDEN        = crate_resource("self://resources/icons/forbidden.svg")
    mod.widgets.ICON_CHECKMARK        = crate_resource("self://resources/icons/checkmark.svg")
    mod.widgets.ICON_CLOSE            = crate_resource("self://resources/icons/close.svg")
    mod.widgets.ICON_CLOUD_CHECKMARK  = crate_resource("self://resources/icons/cloud_checkmark.svg")
    mod.widgets.ICON_CLOUD_OFFLINE    = crate_resource("self://resources/icons/cloud_offline.svg")
    mod.widgets.ICON_ROTATE_CW        = crate_resource("self://resources/icons/rotate_right.svg")
    mod.widgets.ICON_COPY             = crate_resource("self://resources/icons/copy.svg")
    mod.widgets.ICON_ANSWER_FORWARD   = crate_resource("self://resources/icons/answer_forward.svg")
    mod.widgets.ICON_MARKDOWN_FILE    = crate_resource("self://resources/icons/markdown_file.svg")
    mod.widgets.ICON_PDF_FILE         = crate_resource("self://resources/icons/pdf_file.svg")
    mod.widgets.ICON_APPEARANCE       = crate_resource("self://resources/icons/article_palette.svg")
    mod.widgets.ICON_DOWNLOAD         = crate_resource("self://resources/icons/download.svg")
    mod.widgets.ICON_EDIT             = crate_resource("self://resources/icons/edit.svg")
    mod.widgets.ICON_EXTERNAL_LINK    = crate_resource("self://resources/icons/external_link.svg")
    mod.widgets.ICON_IMPORT           = crate_resource("self://resources/icons/import.svg")
    mod.widgets.ICON_HIERARCHY        = crate_resource("self://resources/icons/hierarchy.svg")
    mod.widgets.ICON_HOME             = crate_resource("self://resources/icons/home.svg")
    mod.widgets.ICON_HTML_FILE        = crate_resource("self://resources/icons/html_file.svg")
    mod.widgets.ICON_INFO             = crate_resource("self://resources/icons/info.svg")
    mod.widgets.ICON_BELL             = crate_resource("self://resources/icons/bell.svg")
    mod.widgets.ICON_USAGE            = crate_resource("self://resources/icons/usage_chart.svg")
    mod.widgets.ICON_INVITE           = crate_resource("self://resources/icons/invite.svg")
    mod.widgets.ICON_JOIN_ROOM        = crate_resource("self://resources/icons/join_room.svg")
    mod.widgets.ICON_JUMP             = crate_resource("self://resources/icons/go_back.svg")
    mod.widgets.ICON_LOCATION_PIN     = crate_resource("self://resources/icons/location-pin.svg")
    mod.widgets.ICON_PEOPLE = crate_resource("self://resources/icons/people.svg")
    mod.widgets.ICON_LOGOUT           = crate_resource("self://resources/icons/logout.svg")
    mod.widgets.ICON_LINK             = crate_resource("self://resources/icons/link.svg")
    mod.widgets.ICON_PIN              = crate_resource("self://resources/icons/pin.svg")
    mod.widgets.ICON_PLUS             = crate_resource("self://resources/icons/plus.svg")
    mod.widgets.ICON_REPLY            = crate_resource("self://resources/icons/reply.svg")
    mod.widgets.ICON_REPLY_IN_THREAD  = crate_resource("self://resources/icons/double_chat.svg")
    mod.widgets.ICON_SEARCH           = crate_resource("self://resources/icons/search.svg")
    mod.widgets.ICON_SEND             = crate_resource("self://resources/icons/send.svg")
    mod.widgets.ICON_SEND_ENCRYPTED   = crate_resource("self://resources/icons/send_encrypted.svg")
    mod.widgets.ICON_SEND_UNENCRYPTED = crate_resource("self://resources/icons/send_unencrypted.svg")
    mod.widgets.ICON_SETTINGS         = crate_resource("self://resources/icons/settings.svg")
    mod.widgets.ICON_SHARE            = crate_resource("self://resources/icons/share.svg")
    mod.widgets.ICON_SQUARES          = crate_resource("self://resources/icons/squares_filled.svg")
    mod.widgets.ICON_TOMBSTONE        = crate_resource("self://resources/icons/tombstone.svg")
    mod.widgets.ICON_TRASH            = crate_resource("self://resources/icons/trash.svg")
    mod.widgets.ICON_TRIANGLE_DOWN    = crate_resource("self://resources/icons/triangle_down_fill.svg")
    mod.widgets.ICON_TRIANGLE_UP      = crate_resource("self://resources/icons/triangle_up_fill.svg")
    mod.widgets.ICON_UPLOAD           = crate_resource("self://resources/icons/upload.svg")
    mod.widgets.ICON_VIEW_SOURCE      = crate_resource("self://resources/icons/view_source.svg")
    mod.widgets.ICON_WARNING          = crate_resource("self://resources/icons/warning.svg")
    mod.widgets.ICON_ZOOM_IN          = crate_resource("self://resources/icons/zoom_in.svg")
    mod.widgets.ICON_ZOOM_OUT         = crate_resource("self://resources/icons/zoom_out.svg")
    mod.widgets.ICON_ZOOM_TO_FIT      = crate_resource("self://resources/icons/zoom_to_fit.svg")
    mod.widgets.ICON_ROTATE_CCW       = crate_resource("self://resources/icons/rotate_left_fa.svg")
    mod.widgets.ICON_GLOBE            = crate_resource("self://resources/icons/globe.svg")
    mod.widgets.ICON_LOCK             = crate_resource("self://resources/icons/lock.svg")
    mod.widgets.ICON_LOCK_FILLED      = crate_resource("self://resources/icons/lock_filled.svg")
    mod.widgets.ICON_LOCK_OPEN        = crate_resource("self://resources/icons/lock_open.svg")
    mod.widgets.ICON_THREADS          = crate_resource("self://resources/icons/double_chat.svg")
    mod.widgets.ICON_ARROW_BACK       = crate_resource("self://resources/icons/arrow_back.svg")
    mod.widgets.ICON_SHIELD           = crate_resource("self://resources/icons/shield.svg")
    mod.widgets.ICON_MORE_VERT        = crate_resource("self://resources/icons/more_vert.svg")
    mod.widgets.ICON_CHEVRON_RIGHT    = crate_resource("self://resources/icons/chevron_right.svg")
    mod.widgets.ICON_CHEVRON_LEFT     = crate_resource("self://resources/icons/chevron_left.svg")
    mod.widgets.ICON_CHEVRON_DOWN     = crate_resource("self://resources/icons/chevron_down.svg")
    mod.widgets.ICON_CHEVRON_UP       = crate_resource("self://resources/icons/chevron_up.svg")
    mod.widgets.ICON_STAR             = crate_resource("self://resources/icons/star.svg")
    mod.widgets.ICON_STAR_FILLED      = crate_resource("self://resources/icons/star_filled.svg")
    mod.widgets.ICON_ROBOT            = crate_resource("self://resources/icons/robot.svg")
    mod.widgets.ICON_DEVICE           = crate_resource("self://resources/icons/device.svg")
    mod.widgets.ICON_SERVICE_PLAY = crate_resource("self://resources/icons/service_play.svg")
    mod.widgets.ICON_SERVICE_STOP = crate_resource("self://resources/icons/service_stop.svg")
    mod.widgets.ICON_SERVICE_PAUSE = crate_resource("self://resources/icons/service_pause.svg")
    mod.widgets.ICON_PANEL_LEFT       = crate_resource("self://resources/icons/panel_left.svg")
    mod.widgets.ICON_PANEL_LEFT_OPEN  = crate_resource("self://resources/icons/panel_left_open.svg")
    mod.widgets.ICON_PANEL_RIGHT      = crate_resource("self://resources/icons/panel_right.svg")
    mod.widgets.ICON_PANEL_RIGHT_OPEN = crate_resource("self://resources/icons/panel_right_open.svg")
    mod.widgets.ICON_HAMBURGER_MENU   = crate_resource("self://resources/icons/hamburger_menu.svg")
    mod.widgets.ICON_PERSON           = crate_resource("self://resources/icons/person.svg")
    mod.widgets.ICON_ADD_ATTACHMENT   = crate_resource("self://resources/icons/add_attachment.svg")
    mod.widgets.ICON_FILE             = crate_resource("self://resources/icons/file.svg")
    mod.widgets.ICON_MINIAPP_MORE     = crate_resource("self://resources/icons/miniapp_more.svg")
    mod.widgets.ICON_MINIAPP_CLOSE    = crate_resource("self://resources/icons/miniapp_close.svg")

    mod.widgets.TITLE_TEXT = theme.font_regular {
        font_size: (13 * mod.widgets.RINX_TEXT_SCALE),
    }

    mod.widgets.REGULAR_TEXT = theme.font_regular {
        font_size: (10 * mod.widgets.RINX_TEXT_SCALE),
    }

    mod.widgets.BOLD_TEXT = theme.font_bold {
        font_size: (13 * mod.widgets.RINX_TEXT_SCALE),
    }

    mod.widgets.TEXT_SUB = theme.font_regular {
        font_size: (10 * mod.widgets.RINX_TEXT_SCALE),
    }

    mod.widgets.USERNAME_FONT_SIZE = 11 * mod.widgets.RINX_TEXT_SCALE

    mod.widgets.USERNAME_TEXT_COLOR = mod.widgets.RINX_INK
    mod.widgets.USERNAME_TEXT_STYLE = theme.font_bold {
        font_size: (mod.widgets.USERNAME_FONT_SIZE),
    }

    mod.widgets.COLOR_ROBRIX_PURPLE = #572DCC; // the purple color from the Rinx logo // theme-content: stable brand or avatar identity.

    mod.widgets.COLOR_ROBRIX_CYAN = #05CDC7; // the cyan color from the Rinx logo // theme-content: stable brand or avatar identity.

    mod.widgets.TYPING_NOTICE_TEXT_COLOR = mod.widgets.RINX_INK


    mod.widgets.MESSAGE_FONT_SIZE = mod.widgets.RINX_BODY_SIZE
    mod.widgets.MOBILE_MESSAGE_FONT_SIZE = 12.5 * mod.widgets.RINX_TEXT_SCALE
    mod.widgets.REDACTED_MESSAGE_FONT_SIZE = 10 * mod.widgets.RINX_TEXT_SCALE

    mod.widgets.MESSAGE_TEXT_COLOR = mod.widgets.RINX_INK
    // notices (automated messages from bots) use a lighter color
    mod.widgets.COLOR_MESSAGE_NOTICE_TEXT = mod.widgets.RINX_MUTED
    mod.widgets.MESSAGE_TEXT_LINE_SPACING = 1.3
    // This font should only be used for plaintext labels. Don't use this for Html content,
    // as the Html widget sets different fonts for different text styles (e.g., bold, italic).
    mod.widgets.MESSAGE_TEXT_STYLE = theme.font_regular {
        font_size: (mod.widgets.MESSAGE_FONT_SIZE),
        line_spacing: (mod.widgets.MESSAGE_TEXT_LINE_SPACING),
    }

    mod.widgets.MESSAGE_REPLY_PREVIEW_FONT_SIZE = mod.widgets.RINX_META_SIZE



    mod.widgets.SMALL_STATE_FONT_SIZE = 9.0 * mod.widgets.RINX_TEXT_SCALE


    mod.widgets.SMALL_STATE_TEXT_COLOR = mod.widgets.RINX_MUTED
    mod.widgets.SMALL_STATE_TEXT_STYLE = theme.font_regular {
        font_size: (mod.widgets.SMALL_STATE_FONT_SIZE),
    }

    mod.widgets.TIMESTAMP_FONT_SIZE = 8.5 * mod.widgets.RINX_TEXT_SCALE

    mod.widgets.TIMESTAMP_TEXT_COLOR = mod.widgets.RINX_MUTED
    mod.widgets.TIMESTAMP_TEXT_STYLE = theme.font_regular {
        font_size: (mod.widgets.TIMESTAMP_FONT_SIZE),
    }

    mod.widgets.ROOM_NAME_TEXT_COLOR = mod.widgets.RINX_INK

    mod.widgets.COLOR_META = mod.widgets.RINX_MUTED

    mod.widgets.COLOR_DIVIDER = mod.widgets.RINX_BORDER

    mod.widgets.COLOR_DIVIDER_DARK = mod.widgets.RINX_BORDER

    mod.widgets.COLOR_FG_ACCEPT_GREEN = mod.widgets.RINX_SUCCESS_FG
    mod.widgets.COLOR_BG_ACCEPT_GREEN = mod.widgets.RINX_SUCCESS_BG
    mod.widgets.COLOR_FG_DANGER_RED = mod.widgets.RINX_DANGER_FG
    mod.widgets.COLOR_BG_DANGER_RED = mod.widgets.RINX_DANGER_BG
    mod.widgets.COLOR_FG_DISABLED = mod.widgets.RINX_DISABLED
    mod.widgets.COLOR_BG_DISABLED = mod.widgets.RINX_FIELD
    // Informational accent (mirrors RBX_INFO_FG; RBX_* is registered after this file).
    mod.widgets.COLOR_INFO_BLUE = mod.widgets.RINX_INFO_FG
    mod.widgets.COLOR_WARNING_YELLOW = mod.widgets.RINX_WARNING_FG
    mod.widgets.COLOR_TEXT_WARNING_NOT_FOUND = mod.widgets.RINX_WARNING_FG

    mod.widgets.COLOR_SELECT_TEXT = mod.widgets.RINX_TEXT_SELECTION_BG

    mod.widgets.COLOR_PRIMARY = mod.widgets.RINX_SURFACE

    mod.widgets.COLOR_PRIMARY_DARKER = mod.widgets.RINX_SURFACE
    mod.widgets.COLOR_SECONDARY = mod.widgets.RINX_FIELD
    mod.widgets.COLOR_SECONDARY_DARKER = mod.widgets.RINX_BORDER

    // What a rooms list entry or timeline message darkens to on hover or press.
    mod.widgets.COLOR_LIST_ITEM_BG_HOVER = mod.widgets.RINX_HOVER

    // Legacy aliases resolve from the same host roles as the newer RBX names.
    mod.widgets.COLOR_ACTIVE_PRIMARY = mod.widgets.RINX_ACCENT

    mod.widgets.COLOR_ACTIVE_PRIMARY_DARKER = mod.widgets.RINX_ACCENT_HOVER

    mod.widgets.COLOR_BG_PREVIEW = mod.widgets.RINX_SELECTED

    mod.widgets.COLOR_BG_PREVIEW_HOVER = mod.widgets.RINX_HOVER

    mod.widgets.COLOR_AVATAR_BG = mod.widgets.RINX_ACCENT

    mod.widgets.COLOR_AVATAR_BG_IDLE = mod.widgets.RINX_FIELD


    // Unread badge fills, mirroring RBX_DANGER_FG / RBX_ACCENT / RBX_FG_TERTIARY
    // (RBX_* is registered after this file, so literals are used here).
    mod.widgets.COLOR_UNREAD_BADGE_MENTIONS = mod.widgets.RINX_DANGER_FG;
    mod.widgets.COLOR_UNREAD_BADGE_MARKED = mod.widgets.RINX_ACCENT;
    mod.widgets.COLOR_UNREAD_BADGE_MESSAGES = mod.widgets.RINX_MUTED


    mod.widgets.COLOR_TEXT_IDLE = mod.widgets.RINX_MUTED


    mod.widgets.COLOR_TEXT = mod.widgets.RINX_INK
    mod.widgets.COLOR_TEXT_INPUT_IDLE = mod.widgets.RINX_MUTED

    mod.widgets.COLOR_TRANSPARENT = #00000000

    mod.widgets.COLOR_WARNING = mod.widgets.RINX_WARNING_FG

    mod.widgets.COLOR_LINK_HOVER = mod.widgets.RINX_ACCENT_HOVER


    // Use an even value for this, not odd, such that it can be divided in half,
    // which is needed when calculating the value of other widgets that scale with this.
    // This is chosen to nicely fit the 3 window chrome buttons on macOS
    mod.widgets.NAVIGATION_TAB_BAR_SIZE = 76
    mod.widgets.NAVIGATION_TAB_BAR_AVATAR_SIZE = (mod.widgets.NAVIGATION_TAB_BAR_SIZE * 0.65)
    mod.widgets.NAVIGATION_TAB_BAR_AVATAR_FONT_SIZE = (mod.widgets.NAVIGATION_TAB_BAR_AVATAR_SIZE * 0.4)


    mod.widgets.COLOR_NAVIGATION_TAB_FG = (mod.widgets.COLOR_TEXT)
    mod.widgets.COLOR_NAVIGATION_TAB_FG_HOVER = (mod.widgets.COLOR_TEXT)
    mod.widgets.COLOR_NAVIGATION_TAB_FG_ACTIVE = (mod.widgets.COLOR_TEXT)
    mod.widgets.COLOR_NAVIGATION_TAB_BG = (mod.widgets.COLOR_SECONDARY)
    mod.widgets.COLOR_NAVIGATION_TAB_BG_HOVER = mod.widgets.RINX_HOVER
    mod.widgets.COLOR_NAVIGATION_TAB_BG_ACTIVE = mod.widgets.RINX_SELECTED

    mod.widgets.COLOR_IMAGE_VIEWER_BACKGROUND = #333333CC // 80% Opacity // theme-content: fixed overlay over arbitrary media.

    mod.widgets.COLOR_IMAGE_VIEWER_META_BACKGROUND = mod.widgets.RINX_FIELD

    // Layout spacing constants (4px grid)
    mod.widgets.SPACE_XS  = mod.widgets.RINX_SPACE_1
    mod.widgets.SPACE_SM  = mod.widgets.RINX_SPACE_2
    mod.widgets.SPACE_MD  = mod.widgets.RINX_SPACE_3
    mod.widgets.SPACE_LG  = mod.widgets.RINX_SPACE_4
    mod.widgets.SPACE_XL  = mod.widgets.RINX_SPACE_5
    mod.widgets.SPACE_XXL = mod.widgets.RINX_SPACE_6

    // Border radius constants
    mod.widgets.RADIUS_SM = mod.widgets.RINX_RADIUS_XS
    mod.widgets.RADIUS_MD = mod.widgets.RINX_RADIUS_SM
    mod.widgets.RADIUS_LG = mod.widgets.RINX_RADIUS_MD

    // Settings screen colors
    mod.widgets.COLOR_DROPDOWN_TEXT = mod.widgets.RINX_INK
    mod.widgets.COLOR_DROPDOWN_BORDER = mod.widgets.RINX_BORDER
    mod.widgets.COLOR_DROPDOWN_POPUP_BORDER = mod.widgets.RINX_BORDER_OVERLAY
    mod.widgets.COLOR_DROPDOWN_ARROW = mod.widgets.RINX_INK_SECONDARY
    mod.widgets.COLOR_INACTIVE_BORDER = mod.widgets.RINX_BORDER
    mod.widgets.COLOR_DESCRIPTION_TEXT = mod.widgets.RINX_INK_SECONDARY
    mod.widgets.COLOR_FIELD_LABEL = mod.widgets.RINX_INK_SECONDARY
    mod.widgets.COLOR_DISABLED_TEXT = mod.widgets.RINX_DISABLED

    // Settings screen layout
    mod.widgets.SETTINGS_CONTENT_PADDING = mod.widgets.RINX_SPACE_4
    // Ensure all settings buttons have a consistent height
    mod.widgets.SETTINGS_BUTTON_HEIGHT = mod.widgets.RINX_CTRL_MD

    // Text alignment compensation for non-Label widgets (LinkLabel, IconButton)
    // whose internal rendering origin differs from plain Label.
    mod.widgets.LINK_LABEL_LEFT_PAD = 6
    mod.widgets.ICON_BUTTON_LEFT_PAD = 4

    // The font size used for regular (non-title, non-subsection) text
    // within any settings screen (e.g., dropdown labels, radio/toggle
    // labels, inline helper text inside a control).
    mod.widgets.SETTINGS_REGULAR_FONT_SIZE = mod.widgets.RINX_FONT_MD
    mod.widgets.SETTINGS_REGULAR_TEXT_STYLE = theme.font_regular {
        font_size: (mod.widgets.SETTINGS_REGULAR_FONT_SIZE),
    }


    // Chat scrollbars use a neutral rounded thumb, without a track or bevel.
    // Keep the native proportional thumb and hit area for scrolling/dragging.
    mod.widgets.ChatScrollBar = mod.widgets.ScrollBar {
        bar_side_margin: 2.0
        draw_bg +: {
            size: uniform(5.0)
            border_size: uniform(0.0)
            border_radius: uniform(2.5)
            color: uniform(mix(mod.widgets.RINX_SURFACE, mod.widgets.RINX_INK, 0.28))
            color_hover: uniform(mix(mod.widgets.RINX_SURFACE, mod.widgets.RINX_INK, 0.45))
            color_drag: uniform(mix(mod.widgets.RINX_SURFACE, mod.widgets.RINX_INK, 0.60))
        }
    }
    // The conversation list uses wheel/touch scrolling, like SpacesList. The
    // pane boundary owns the single resize grip; no parallel scrollbar target.
    mod.widgets.ChatListScrollBar = mod.widgets.ChatScrollBar {
        bar_size: 0.0
        min_handle_size: 0.0
        draw_bg +: {size: uniform(0.0)}
    }

    // A text input widget styled for Rinx.
    mod.widgets.RobrixTextInput = TextInput {
        width: Fill, height: Fit
        min_height: 0
        flow: Flow.Right{wrap: true},
        align: Align{y: 0.5}
        margin: 0,
        padding: 10,

        // For multiline text inputs, we want to show a light-colored scroll bar.
        scroll_bar +: {
            draw_bg +: {
                color: #00000040
                color_hover: #00000060
                color_drag: #00000080
            }
        }

        draw_bg +: {
            border_radius: mod.widgets.RINX_RADIUS_XS
            border_size: 1.0

            color: mod.widgets.RINX_SURFACE
            color_hover: mod.widgets.RINX_SURFACE
            color_focus: mod.widgets.RINX_SURFACE
            color_down: mod.widgets.RINX_SURFACE
            color_empty: mod.widgets.RINX_SURFACE
            color_disabled: mod.widgets.RINX_FIELD

            border_color: mod.widgets.RINX_BORDER_STRONG
            border_color_hover: mod.widgets.RINX_ACCENT
            border_color_focus: mod.widgets.RINX_ACCENT_HOVER
            border_color_down: mod.widgets.RINX_ACCENT_HOVER
            border_color_empty: mod.widgets.RINX_BORDER
            border_color_disabled: mod.widgets.RINX_BORDER_SUBTLE

            color_2: vec4(-1.0, -1.0, -1.0, -1.0) // don't use color_2*
            border_color_2: vec4(-1.0, -1.0, -1.0, -1.0) // don't use border_color_2*
        }

        draw_selection +: {
            color: mod.widgets.RINX_TEXT_SELECTION_BG
            color_hover: mod.widgets.RINX_TEXT_SELECTION_BG
            color_focus: mod.widgets.RINX_TEXT_SELECTION_BG
            color_down: mod.widgets.RINX_TEXT_SELECTION_BG
            color_empty: mod.widgets.RINX_TEXT_SELECTION_BG
            color_disabled: mod.widgets.RINX_TEXT_SELECTION_BG
        }

        draw_cursor +: {
            color: mod.widgets.RINX_ACCENT
        }

        draw_text +: {
            color: mod.widgets.RINX_INK,
            color_hover: mod.widgets.RINX_INK,
            color_focus: mod.widgets.RINX_INK,
            color_down: mod.widgets.RINX_INK,
            color_disabled: mod.widgets.RINX_DISABLED,
            color_empty: mod.widgets.RINX_INK_TERTIARY,
            color_empty_hover: mod.widgets.RINX_INK_TERTIARY,
            color_empty_focus: mod.widgets.RINX_INK_TERTIARY,

            text_style: mod.widgets.MESSAGE_TEXT_STYLE {},
        }
    }

    // A read-only CodeView with our light-theme syntax highlighting colors.
    mod.widgets.LightCodeView = mod.widgets.CodeView {
        editor +: {
            word_wrap: true
            scroll_bars +: {
                show_scroll_x: false
                scroll_bar_y.drag_scrolling: true
            }
            draw_bg +: { color: (mod.widgets.COLOR_TRANSPARENT) }

            // Semantic 6-hue syntax highlighting (WCAG AA >= 4.5:1 in Light & Dark).
            token_colors +: {
                whitespace: mod.widgets.RINX_SYNTAX_COMMENT,
                delimiter: mod.widgets.RINX_CODE_FG,
                delimiter_highlight: mod.widgets.RINX_ACCENT,
                error_decoration: mod.widgets.RINX_DANGER_FG,
                warning_decoration: mod.widgets.RINX_WARNING_FG,

                unknown: mod.widgets.RINX_CODE_FG,
                branch_keyword: mod.widgets.RINX_SYNTAX_KEYWORD,
                constant: mod.widgets.RINX_SYNTAX_NUMBER,
                identifier: mod.widgets.RINX_CODE_FG,
                loop_keyword: mod.widgets.RINX_SYNTAX_KEYWORD,
                number: mod.widgets.RINX_SYNTAX_NUMBER,
                other_keyword: mod.widgets.RINX_SYNTAX_KEYWORD,
                punctuator: mod.widgets.RINX_CODE_FG,
                string: mod.widgets.RINX_SYNTAX_STRING,
                function: mod.widgets.RINX_SYNTAX_FUNCTION,
                typename: mod.widgets.RINX_SYNTAX_TYPE,
                comment: mod.widgets.RINX_SYNTAX_COMMENT,
            }
        }
    }

    // A read-only CodeView with light-theme color without any syntax highlighting.
    mod.widgets.PlainCodeView = mod.widgets.LightCodeView {
        editor +: {
            token_colors +: {
                whitespace: mod.widgets.RINX_CODE_FG,
                delimiter_highlight: mod.widgets.RINX_CODE_FG,
                error_decoration: mod.widgets.RINX_CODE_FG,
                warning_decoration: mod.widgets.RINX_CODE_FG,
                branch_keyword: mod.widgets.RINX_CODE_FG,
                constant: mod.widgets.RINX_CODE_FG,
                loop_keyword: mod.widgets.RINX_CODE_FG,
                number: mod.widgets.RINX_CODE_FG,
                other_keyword: mod.widgets.RINX_CODE_FG,
                string: mod.widgets.RINX_CODE_FG,
                function: mod.widgets.RINX_CODE_FG,
                typename: mod.widgets.RINX_CODE_FG,
                comment: mod.widgets.RINX_CODE_FG,
            }
        }
    }

    // WeChat-style top-right miniapp capsule: left "More" (•••) and right "Close" (⊚).
    mod.widgets.MiniAppCapsuleButton = mod.widgets.RinxButton {
        width: 43 height: 32 margin: 0 padding: 0 spacing: 0
        text: ""
        align: Align{x: 0.5 y: 0.5}
        icon_walk: Walk{width: 18 height: 18 margin: 0}
        draw_bg +: {
            color: #0000 color_focus: #0000
            color_hover: mod.widgets.RINX_HOVER color_down: mod.widgets.RINX_PRESSED
            border_size: 0 border_radius: 16.0
        }
        draw_icon +: {color: mod.widgets.RINX_INK}
    }

    mod.widgets.MiniAppCapsule = RoundedView {
        width: 87 height: 32 flow: Right spacing: 0 padding: 0 align: Align{y: 0.5}
        show_bg: true
        draw_bg +: {
            color: mod.widgets.RINX_SURFACE
            border_color: mod.widgets.RINX_BORDER
            border_size: 0.8
            border_radius: 16.0
        }
        more := mod.widgets.MiniAppCapsuleButton {
            icon_walk: Walk{width: 19 height: 19 margin: 0}
            draw_icon +: {svg: mod.widgets.ICON_MINIAPP_MORE}
        }
        SolidView {
            width: 1 height: 16
            draw_bg +: {color: instance(mod.widgets.RINX_BORDER)}
        }
        close := mod.widgets.MiniAppCapsuleButton {
            icon_walk: Walk{width: 17 height: 17 margin: 0}
            draw_icon +: {svg: mod.widgets.ICON_MINIAPP_CLOSE}
        }
    }

    // Rounded-square icon tile used inside the WeChat-style miniapp "More" action sheet.
    mod.widgets.MiniAppSheetTileButton = mod.widgets.RinxButton {
        width: 56 height: 56 margin: 0 padding: 0 spacing: 0
        text: ""
        align: Align{x: 0.5 y: 0.5}
        icon_walk: Walk{width: 22 height: 22 margin: 0}
        draw_bg +: {
            color: mod.widgets.RINX_SURFACE color_focus: mod.widgets.RINX_SURFACE
            color_hover: mod.widgets.RINX_HOVER color_down: mod.widgets.RINX_PRESSED
            border_size: 0 border_radius: 14.0
        }
        draw_icon +: {color: mod.widgets.RINX_INK}
    }
}

// Stable brand/avatar content colors; interface colors live in theme::Snapshot.
pub const COLOR_ROBRIX_PURPLE: Vec4 = vec4(0.341, 0.176, 0.8, 1.0); // theme-content: stable brand or avatar identity.
pub const COLOR_ROBRIX_CYAN: Vec4 = vec4(0.031, 0.804, 0.78, 1.0); // theme-content: stable brand or avatar identity.
pub const COLOR_UNKNOWN_ROOM_AVATAR: Vec4 = vec4(1.0, 0.431, 0.0, 1.0); // theme-content: stable brand or avatar identity.

/// Applies positive (green) button styling to the given button.
pub fn apply_positive_button_style(cx: &mut Cx, button: &mut ButtonRef) {
    script_apply_eval!(cx, button, {
        draw_bg +: {
            color: mod.widgets.RINX_SUCCESS_BG,
            color_focus: mod.widgets.RINX_SUCCESS_BG,
            color_hover: mix(mod.widgets.RINX_SUCCESS_BG, mod.widgets.RINX_SUCCESS_FG, 0.12),
            color_down: mix(mod.widgets.RINX_SUCCESS_BG, mod.widgets.RINX_SUCCESS_FG, 0.22),
            border_color: mod.widgets.RINX_SUCCESS_FG,
            border_color_hover: mod.widgets.RINX_SUCCESS_FG,
            border_color_down: mod.widgets.RINX_SUCCESS_FG,
            border_color_focus: mod.widgets.RINX_SUCCESS_FG,
        }
        draw_text +: {
            color: mod.widgets.RINX_SUCCESS_FG,
            color_hover: mod.widgets.RINX_SUCCESS_FG,
            color_down: mod.widgets.RINX_SUCCESS_FG,
            color_focus: mod.widgets.RINX_SUCCESS_FG,
        }
        draw_icon +: {
            color: mod.widgets.RINX_SUCCESS_FG,
        }
    });
}

/// Applies negative (red) button styling to the given button.
pub fn apply_negative_button_style(cx: &mut Cx, button: &mut ButtonRef) {
    script_apply_eval!(cx, button, {
        draw_bg +: {
            color: mod.widgets.RINX_DANGER_BG,
            color_focus: mod.widgets.RINX_DANGER_BG,
            color_hover: mix(mod.widgets.RINX_DANGER_BG, mod.widgets.RINX_DANGER_FG, 0.12),
            color_down: mix(mod.widgets.RINX_DANGER_BG, mod.widgets.RINX_DANGER_FG, 0.22),
            border_color: mod.widgets.RINX_DANGER_FG,
            border_color_hover: mod.widgets.RINX_DANGER_FG,
            border_color_down: mod.widgets.RINX_DANGER_FG,
            border_color_focus: mod.widgets.RINX_DANGER_FG,
        }
        draw_text +: {
            color: mod.widgets.RINX_DANGER_FG,
            color_hover: mod.widgets.RINX_DANGER_FG,
            color_down: mod.widgets.RINX_DANGER_FG,
            color_focus: mod.widgets.RINX_DANGER_FG,
        }
        draw_icon +: {
            color: mod.widgets.RINX_DANGER_FG,
        }
    });
}

/// Applies neutral (gray) button styling to the given button.
pub fn apply_neutral_button_style(cx: &mut Cx, button: &mut ButtonRef) {
    script_apply_eval!(cx, button, {
        draw_bg +: {
            color: mod.widgets.RINX_SURFACE,
            color_focus: mod.widgets.RINX_SURFACE,
            color_hover: mod.widgets.RINX_HOVER,
            color_down: mod.widgets.RINX_PRESSED,
            border_color: mod.widgets.RBX_STROKE_STRONG,
            border_color_hover: mod.widgets.RBX_STROKE_STRONG,
            border_color_down: mod.widgets.RBX_STROKE_STRONG,
            border_color_focus: mod.widgets.RBX_STROKE_STRONG,
        }
        draw_text +: {
            color: mod.widgets.RINX_INK,
            color_hover: mod.widgets.RINX_INK,
            color_down: mod.widgets.RINX_INK,
            color_focus: mod.widgets.RINX_INK,
        }
        draw_icon +: {
            color: mod.widgets.RINX_INK,
        }
    });
}

/// Applies the primary (blue) button styling to the given button.
pub fn apply_primary_button_style(cx: &mut Cx, button: &mut ButtonRef) {
    script_apply_eval!(cx, button, {
        draw_bg +: {
            color: mod.widgets.RINX_ACCENT,
            color_focus: mod.widgets.RINX_ACCENT,
            color_hover: mod.widgets.RINX_ACCENT_HOVER,
            color_down: mod.widgets.RINX_ACCENT_DOWN,
            border_color: mod.widgets.RINX_ACCENT,
            border_color_hover: mod.widgets.RINX_ACCENT_HOVER,
            border_color_down: mod.widgets.RINX_ACCENT_DOWN,
            border_color_focus: mod.widgets.RINX_ACCENT,
        }
        draw_text +: {
            color: mod.widgets.RINX_ON_ACCENT,
            color_hover: mod.widgets.RINX_ON_ACCENT,
            color_down: mod.widgets.RINX_ON_ACCENT,
            color_focus: mod.widgets.RINX_ON_ACCENT,
        }
        draw_icon +: {
            color: mod.widgets.RINX_ON_ACCENT,
        }
    });
}

#[cfg(test)]
mod button_alignment_tests {
    use makepad_widgets::{
        *,
        makepad_draw::cx_2d::TextRun,
        popup_menu::PopupMenuItem,
        ui_checks::UiCheckTarget,
    };

    const PANE: DVec2 = DVec2 { x: 800.0, y: 600.0 };

    fn register_with_text_scale(vm: &mut ScriptVm, text_scale: f32) {
        let selection = crate::theme::Selection::default();
        desktop_style::install(vm, selection.stylesheet(desktop_style::DesktopStyle::Macos));
        makepad_widgets::theme_mod(vm);
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        crate::apple_fonts::install_over_theme_builds(vm);
        makepad_widgets::widgets_mod(vm);
        desktop_style::apply_widgets(vm);
        vm.bx.captured_errors = Some(Vec::new());
        crate::app::register_widgets(vm);
        if (text_scale - 1.0).abs() > 1e-3 {
            let ctrl_lg = 44.0_f32.max(24.0 * text_scale + 20.0);
            let ctrl_md = 36.0_f32.max(36.0 * text_scale).min(ctrl_lg);
            let ctrl_sm = 28.0_f32.max(28.0 * text_scale).min(ctrl_md);
            script_eval!(vm, {
                mod.widgets.RINX_TEXT_SCALE = #(text_scale)
                mod.widgets.RINX_FONT_2XS = #(8.5 * text_scale)
                mod.widgets.RINX_FONT_XS = #(9.5 * text_scale)
                mod.widgets.RINX_FONT_SM = #(10.5 * text_scale)
                mod.widgets.RINX_FONT_MD = #(11.0 * text_scale)
                mod.widgets.RINX_FONT_LG = #(13.5 * text_scale)
                mod.widgets.RINX_FONT_XL = #(17.0 * text_scale)
                mod.widgets.RINX_FONT_2XL = #(22.0 * text_scale)
                mod.widgets.RINX_BODY_SIZE = #(14.0 * text_scale)
                mod.widgets.RINX_META_SIZE = #(12.0 * text_scale)
                mod.widgets.RINX_CTRL_SM = #(ctrl_sm)
                mod.widgets.RINX_CTRL_MD = #(ctrl_md)
                mod.widgets.RINX_CTRL_LG = #(ctrl_lg)
                mod.widgets.RINX_CONTROL_HEIGHT = #(ctrl_lg)
            });
            crate::theme::reapply_controls(vm);
            crate::shared::styles::script_mod(vm);
            crate::shared::dropdown::script_mod(vm);
            crate::shared::icon_button::script_mod(vm);
            crate::shared::context_menu::script_mod(vm);
            crate::shared::room_input_popup_menu::script_mod(vm);
        }
        let errors = vm.take_errors();
        assert!(errors.is_empty(), "shared widget registration errors: {errors:?}");
    }

    fn draw_tree(cx: &mut Cx, root: &WidgetRef) -> Vec<TextRun> {
        let mut target = UiCheckTarget::new(cx);
        let _ = target.draw(cx, root, PANE);
        target.draw(cx, root, PANE)
    }

    fn run_for_widget(cx: &Cx, runs: &[TextRun], widget: &WidgetRef) -> TextRun {
        let uid = widget.widget_uid().0;
        *runs
            .iter()
            .find(|r| r.owner == uid && r.area.is_valid(cx))
            .or_else(|| runs.iter().find(|r| r.owner == uid))
            .unwrap_or_else(|| panic!("expected a drawn TextRun for widget {uid}"))
    }

    fn rect_center_y(r: Rect) -> f64 {
        r.pos.y + r.size.y * 0.5
    }

    fn assert_text_vertically_centered(
        cx: &Cx,
        container: Rect,
        run: TextRun,
        context: &str,
        tolerance: f64,
    ) {
        assert!(
            container.size.x > 0.0 && container.size.y > 0.0,
            "{context}: container was not drawn ({container:?})"
        );
        assert!(
            run.area.is_valid(cx),
            "{context}: text run area is not valid"
        );
        let glyph_union = run.area.rect_union(cx);
        assert!(
            glyph_union.size.x > 0.0 && glyph_union.size.y > 0.0,
            "{context}: empty glyph union {glyph_union:?}"
        );
        assert!(
            glyph_union.pos.y >= container.pos.y - 1.5
                && glyph_union.pos.y + glyph_union.size.y
                    <= container.pos.y + container.size.y + 1.5,
            "{context}: glyph union {glyph_union:?} escapes container {container:?}"
        );
        let delta = (rect_center_y(glyph_union) - rect_center_y(container)).abs();
        assert!(
            delta <= tolerance,
            "{context}: text vertical offset {delta:.2}px exceeds {tolerance:.2}px \
             (glyph_center={:.2}, container_center={:.2}, glyph={glyph_union:?}, container={container:?})",
            rect_center_y(glyph_union),
            rect_center_y(container)
        );
    }

    #[test]
    fn shared_buttons_center_english_and_cjk_labels_across_heights_and_scales() {
        let labels = [
            ("en_mixed", "Save"),
            ("en_lower", "my tasks"),
            ("cjk_save", "\u{4FDD}\u{5B58}"),
            ("cjk_tasks", "\u{6211}\u{7684}\u{4EFB}\u{52A1}"),
            ("mixed", "Save \u{4FDD}\u{5B58}"),
        ];
        for text_scale in [1.0_f32, 1.35_f32] {
            let mut cx = Cx::new(Box::new(|_, _| {}));
            cx.init_cx_os();
            let root = cx.with_vm(|vm| {
                register_with_text_scale(vm, text_scale);
                // Verify rounded-corner design is preserved across shared button
                // and dropdown templates.
                let widgets_mod = vm.module(id!(widgets));
                for name in [
                    "RinxButton",
                    "RinxPrimaryButton",
                    "RobrixIconButton",
                    "RobrixNeutralIconButton",
                    "RobrixSettingsDropDown",
                ] {
                    let proto = vm
                        .value(widgets_mod, LiveId::from_str(name))
                        .as_object()
                        .unwrap_or_else(|| panic!("missing widget {name}"));
                    let draw_bg = vm
                        .value(proto, id!(draw_bg))
                        .as_object()
                        .unwrap_or_else(|| panic!("missing draw_bg on {name}"));
                    let radius = vm.value(draw_bg, id!(border_radius)).as_f64().unwrap_or(0.0);
                    assert!(
                        radius >= 2.0,
                        "{name} must keep rounded corners, got border_radius={radius}"
                    );
                }

                let value = script_eval!(vm, {
                    use mod.prelude.widgets.*
                    use mod.widgets.*
                    View {
                        width: Fill height: Fill flow: Down spacing: 6
                        rinx_sm := RinxButton { width: 180 height: (32 * mod.widgets.RINX_TEXT_SCALE) text: "Save" }
                        rinx_md := RinxButton { width: 180 height: (36 * mod.widgets.RINX_TEXT_SCALE) text: "Save" }
                        rinx_lg := RinxButton { width: 180 height: mod.widgets.RINX_CONTROL_HEIGHT text: "Save" }
                        primary_md := RinxPrimaryButton { width: 180 height: (36 * mod.widgets.RINX_TEXT_SCALE) text: "Save" }
                        neutral_fit := RobrixNeutralIconButton { width: Fit height: Fit text: "Save" }
                        neutral_36 := RobrixNeutralIconButton { width: 180 height: 36 text: "Save" }
                    }
                });
                WidgetRef::script_from_value(vm, value)
            });

            let widgets = [
                ("RinxButton@sm", ids!(rinx_sm)),
                ("RinxButton@md", ids!(rinx_md)),
                ("RinxButton@lg", ids!(rinx_lg)),
                ("RinxPrimaryButton@md", ids!(primary_md)),
                ("RobrixNeutralIconButton@Fit", ids!(neutral_fit)),
                ("RobrixNeutralIconButton@36", ids!(neutral_36)),
            ];

            for (label_name, text) in labels {
                for (_, path) in widgets {
                    root.button(&cx, path).set_text(&mut cx, text);
                }
                let runs = draw_tree(&mut cx, &root);
                let base_tol = if label_name == "en_lower" { 2.0 } else { 1.6 };
                let tol = base_tol * text_scale as f64;
                for (widget_name, path) in widgets {
                    let widget = root.widget(&cx, path);
                    let container = widget.area().rect(&cx);
                    let run = run_for_widget(&cx, &runs, &widget);
                    let ctx = format!("{widget_name} scale={text_scale} label={label_name}");
                    assert_text_vertically_centered(&cx, container, run, &ctx, tol);
                }
            }
        }
    }

    #[test]
    fn shared_icon_buttons_center_icon_and_label_together() {
        for text_scale in [1.0_f32, 1.35_f32] {
            let mut cx = Cx::new(Box::new(|_, _| {}));
            cx.init_cx_os();
            let root = cx.with_vm(|vm| {
                register_with_text_scale(vm, text_scale);
                let value = script_eval!(vm, {
                    use mod.prelude.widgets.*
                    use mod.widgets.*
                    View {
                        width: Fill height: Fill flow: Down spacing: 6
                        back_btn := RinxBackButton {}
                        ctx_btn := ContextMenuButton {
                            width: 220
                            draw_icon.svg: ICON_SETTINGS
                            text: "Settings"
                        }
                        input_btn := RoomInputPopupMenuButton {
                            width: 220
                            draw_icon.svg: ICON_FILE
                            text: "\u{4E0A}\u{4F20}\u{6587}\u{4EF6}"
                        }
                        icon_36 := RobrixIconButton {
                            width: 180 height: 36
                            draw_icon.svg: ICON_ADD
                            text: "Create"
                        }
                    }
                });
                WidgetRef::script_from_value(vm, value)
            });

            let runs = draw_tree(&mut cx, &root);
            assert!(
                root.button(&cx, ids!(back_btn)).text().is_empty(),
                "RinxBackButton must be icon-only without a Back text label"
            );
            let back_widget = root.widget(&cx, ids!(back_btn));
            let back_container = back_widget.area().rect(&cx);
            assert!(
                (back_container.size.x - back_container.size.y).abs() <= 0.5,
                "RinxBackButton scale={text_scale}: expected square icon-only box, got {back_container:?}"
            );
            let back_icon_rect = back_widget
                .borrow::<Button>()
                .expect("Button")
                .draw_icon
                .draw_vars
                .area
                .rect(&cx);
            assert!(
                back_icon_rect.size.x > 0.0 && back_icon_rect.size.y > 0.0,
                "RinxBackButton scale={text_scale}: icon was not drawn ({back_icon_rect:?})"
            );
            let back_dx = ((back_icon_rect.pos.x + back_icon_rect.size.x * 0.5)
                - (back_container.pos.x + back_container.size.x * 0.5))
                .abs();
            let back_dy = (rect_center_y(back_icon_rect) - rect_center_y(back_container)).abs();
            assert!(
                back_dx <= 0.5 && back_dy <= 0.5,
                "RinxBackButton scale={text_scale}: icon offset ({back_dx:.2}, {back_dy:.2}) exceeds 0.5px \
                 (icon={back_icon_rect:?}, container={back_container:?})"
            );

            for (name, path) in [
                ("ContextMenuButton", ids!(ctx_btn)),
                ("RoomInputPopupMenuButton", ids!(input_btn)),
                ("RobrixIconButton@36", ids!(icon_36)),
            ] {
                let widget = root.widget(&cx, path);
                let container = widget.area().rect(&cx);
                let run = run_for_widget(&cx, &runs, &widget);
                let ctx = format!("{name} scale={text_scale}");
                assert_text_vertically_centered(&cx, container, run, &ctx, 2.5);

                let icon_rect = widget
                    .borrow::<Button>()
                    .expect("Button")
                    .draw_icon
                    .draw_vars
                    .area
                    .rect(&cx);
                assert!(
                    icon_rect.size.x > 0.0 && icon_rect.size.y > 0.0,
                    "{ctx}: icon was not drawn ({icon_rect:?})"
                );
                let icon_delta = (rect_center_y(icon_rect) - rect_center_y(container)).abs();
                assert!(
                    icon_delta <= 0.5,
                    "{ctx}: icon vertical offset {icon_delta:.2}px exceeds 0.5px \
                     (icon={icon_rect:?}, container={container:?})"
                );
            }
        }
    }

    #[test]
    fn shared_dropdown_and_popup_items_center_english_and_cjk_labels() {
        for text_scale in [1.0_f32, 1.35_f32] {
            let mut cx = Cx::new(Box::new(|_, _| {}));
            cx.init_cx_os();
            let root = cx.with_vm(|vm| {
                register_with_text_scale(vm, text_scale);
                let value = script_eval!(vm, {
                    use mod.prelude.widgets.*
                    use mod.widgets.*
                    View {
                        width: Fill height: Fill flow: Down spacing: 6
                        dd_36 := RobrixSettingsDropDown {
                            width: 220 height: 36
                            labels: ["English", "\u{7B80}\u{4F53}\u{4E2D}\u{6587}"]
                        }
                        dd_40 := RobrixSettingsDropDown {
                            width: 220 height: 40
                            labels: ["my tasks", "\u{6211}\u{7684}\u{4EFB}\u{52A1}"]
                        }
                        item_fit := RobrixSettingsPopupMenuItem {
                            width: 220 height: Fit
                        }
                        item_36 := RobrixSettingsPopupMenuItem {
                            width: 220 height: 36
                            padding: Inset{top: 0, bottom: 0, left: 28, right: 14}
                        }
                    }
                });
                WidgetRef::script_from_value(vm, value)
            });

            root.widget(&cx, ids!(item_fit))
                .borrow_mut::<PopupMenuItem>()
                .expect("PopupMenuItem")
                .label = "Settings".to_owned();
            root.widget(&cx, ids!(item_36))
                .borrow_mut::<PopupMenuItem>()
                .expect("PopupMenuItem")
                .label = "\u{6211}\u{7684}\u{4EFB}\u{52A1}".to_owned();

            for selected_idx in [0usize, 1usize] {
                root.drop_down(&cx, ids!(dd_36))
                    .set_selected_item(&mut cx, selected_idx);
                root.drop_down(&cx, ids!(dd_40))
                    .set_selected_item(&mut cx, selected_idx);
                let runs = draw_tree(&mut cx, &root);
                for (name, path) in [
                    ("RobrixSettingsDropDown@36", ids!(dd_36)),
                    ("RobrixSettingsDropDown@40", ids!(dd_40)),
                    ("RobrixSettingsPopupMenuItem@Fit", ids!(item_fit)),
                    ("RobrixSettingsPopupMenuItem@36", ids!(item_36)),
                ] {
                    let widget = root.widget(&cx, path);
                    let container = widget.area().rect(&cx);
                    let run = run_for_widget(&cx, &runs, &widget);
                    let ctx = format!("{name} scale={text_scale} idx={selected_idx}");
                    assert_text_vertically_centered(&cx, container, run, &ctx, 2.5);
                }
            }
        }
    }

    #[test]
    fn modal_buttons_keep_comfortable_height_and_center_icon_and_label() {
        let labels = [
            ("en_cancel", "Cancel"),
            ("en_action", "Log out now"),
            ("cjk_cancel", "\u{53D6}\u{6D88}"),
            ("cjk_action", "\u{7ACB}\u{5373}\u{9000}\u{51FA}"),
        ];
        for text_scale in [1.0_f32, 1.35_f32] {
            let mut cx = Cx::new(Box::new(|_, _| {}));
            cx.init_cx_os();
            let root = cx.with_vm(|vm| {
                register_with_text_scale(vm, text_scale);
                let widgets_mod = vm.module(id!(widgets));
                for name in [
                    "RinxModalNeutralButton",
                    "RinxModalPrimaryButton",
                    "RinxModalPositiveButton",
                    "RinxModalNegativeButton",
                ] {
                    let proto = vm
                        .value(widgets_mod, LiveId::from_str(name))
                        .as_object()
                        .unwrap_or_else(|| panic!("missing widget {name}"));
                    let draw_bg = vm
                        .value(proto, id!(draw_bg))
                        .as_object()
                        .unwrap_or_else(|| panic!("missing draw_bg on {name}"));
                    let radius = vm.value(draw_bg, id!(border_radius)).as_f64().unwrap_or(0.0);
                    let border = vm.value(draw_bg, id!(border_size)).as_f64().unwrap_or(0.0);
                    assert!(radius >= 2.0, "{name} border_radius={radius}");
                    assert!(border >= 1.0, "{name} border_size={border}");
                }

                let value = script_eval!(vm, {
                    use mod.prelude.widgets.*
                    use mod.widgets.*
                    View {
                        width: Fill height: Fill flow: Down spacing: 8
                        neutral_icon := RinxModalNeutralButton {
                            draw_icon.svg: ICON_FORBIDDEN
                            text: "Cancel"
                        }
                        negative_icon := RinxModalNegativeButton {
                            draw_icon.svg: ICON_LOGOUT
                            text: "Log out now"
                        }
                        positive_icon := RinxModalPositiveButton {
                            draw_icon.svg: ICON_CHECKMARK
                            text: "Confirm"
                        }
                        primary_plain := RinxModalPrimaryButton {
                            spacing: 0
                            icon_walk: Walk{width: 0, height: 0, margin: 0}
                            text: "Okay"
                        }
                        neutral_plain := RinxModalNeutralButton {
                            spacing: 0
                            icon_walk: Walk{width: 0, height: 0, margin: 0}
                            text: "Can't confirm"
                        }
                    }
                });
                WidgetRef::script_from_value(vm, value)
            });

            let buttons = [
                ("RinxModalNeutralButton+icon", ids!(neutral_icon), true),
                ("RinxModalNegativeButton+icon", ids!(negative_icon), true),
                ("RinxModalPositiveButton+icon", ids!(positive_icon), true),
                ("RinxModalPrimaryButton-plain", ids!(primary_plain), false),
                ("RinxModalNeutralButton-plain", ids!(neutral_plain), false),
            ];
            let min_height = 36.0 * text_scale as f64;

            for (label_name, text) in labels {
                for (_, path, _) in buttons {
                    root.button(&cx, path).set_text(&mut cx, text);
                }
                let runs = draw_tree(&mut cx, &root);
                let tol = 2.0 * text_scale as f64;
                for (name, path, has_icon) in buttons {
                    let widget = root.widget(&cx, path);
                    let container = widget.area().rect(&cx);
                    let ctx = format!("{name} scale={text_scale} label={label_name}");
                    assert!(
                        container.size.y >= min_height,
                        "{ctx}: collapsed height {:.1}px < {min_height:.1}px ({container:?})",
                        container.size.y
                    );
                    let run = run_for_widget(&cx, &runs, &widget);
                    assert_text_vertically_centered(&cx, container, run, &ctx, tol);
                    if has_icon {
                        let icon_rect = widget
                            .borrow::<Button>()
                            .expect("Button")
                            .draw_icon
                            .draw_vars
                            .area
                            .rect(&cx);
                        assert!(
                            icon_rect.size.x > 0.0 && icon_rect.size.y > 0.0,
                            "{ctx}: icon was not drawn ({icon_rect:?})"
                        );
                        let icon_delta = (rect_center_y(icon_rect) - rect_center_y(container)).abs();
                        assert!(
                            icon_delta <= 0.5,
                            "{ctx}: icon vertical offset {icon_delta:.2}px exceeds 0.5px \
                             (icon={icon_rect:?}, container={container:?})"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn all_lucide_ui_icons_parse_and_have_positive_bounds_in_makepad_svg() {
        use makepad_widgets::makepad_draw::svg::{Transform2d, parse_svg, viewbox_transform};
        use std::path::Path;

        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let icons_dir = manifest_dir.join("resources/icons");
        let mut svg_paths: Vec<_> = std::fs::read_dir(&icons_dir)
            .expect("resources/icons directory")
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("svg"))
            .collect();
        svg_paths.push(manifest_dir.join("resources/icon_jump_to_bottom.svg"));
        svg_paths.sort();

        assert!(
            svg_paths.len() >= 140,
            "expected >=140 UI icon SVGs, found {}",
            svg_paths.len()
        );

        for path in svg_paths {
            let raw = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("failed reading {}: {e}", path.display()));
            let doc = parse_svg(&raw);
            assert!(
                !doc.root.is_empty(),
                "SVG parsed to empty root nodes: {}",
                path.display()
            );
            let (lw, lh) = doc.logical_size();
            let base_xf = if let Some(ref vb) = doc.viewbox {
                let (sx, sy, tx, ty) = viewbox_transform(vb, lw, lh);
                Transform2d { a: sx, c: 0.0, e: tx, b: 0.0, d: sy, f: ty }
            } else {
                Transform2d::identity()
            };
            let (min_x, min_y, max_x, max_y) = doc
                .compute_bounds_with_transform(&base_xf)
                .unwrap_or_else(|| panic!("no SVG bounds for {}", path.display()));
            let bw = max_x - min_x;
            let bh = max_y - min_y;
            assert!(
                bw > 8.0 && bh > 8.0,
                "SVG bounds must be positive and non-degenerate for {}: ({min_x}, {min_y})..({max_x}, {max_y})",
                path.display()
            );
        }
    }
}
