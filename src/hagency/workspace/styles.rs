//! Reusable Makepad DSL design-system components for the native Hagency workspace.
//!
//! Styled to match Hagency's Apple-Settings-inspired grouped-inset visual language
//! using Rinx's semantic `RINX_*` theme roles (zero raw palette hex literals)
//! and `mod.rinx_icons.*` icons so both Light and Dark themes render cleanly.
use makepad_widgets::*;

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    mod.widgets.HAGENCY_HINT_INK = RINX_INK * 0.6 + RINX_MUTED * 0.4
    mod.widgets.HAGENCY_HINT_SIZE = 10.5 * RINX_TEXT_SCALE
    mod.widgets.HAGENCY_TITLE_SIZE = 24.0 * RINX_TEXT_SCALE
    mod.widgets.HAGENCY_STAT_SIZE = 21.0 * RINX_TEXT_SCALE

    // Centered 720px reading column on RINX_PAGE.
    mod.widgets.HagencyColumn = View {
        width: Fill{max: 720}
        height: Fit
        flow: Down
        spacing: 8
    }

    // Grouped inset white card (borderless 12pt rounded surface matching main.splash).
    mod.widgets.HagencyList = RoundedView {
        width: Fill
        height: Fit
        flow: Down
        show_bg: true
        draw_bg +: {
            color: RINX_SURFACE
            border_radius: 12.0
            border_size: 0.0
        }
    }

    // Accent gradient hero banner (Overview / Home).
    mod.widgets.HagencyHero = RoundedView {
        width: Fill
        height: Fit
        flow: Down
        padding: Inset{left: 24 right: 24 top: 22 bottom: 22}
        spacing: 12
        show_bg: true
        draw_bg +: {
            color: RINX_ACCENT
            color_2: RINX_ACCENT_DOWN
            gradient_fill_horizontal: 1.0
            border_radius: 12.0
            border_size: 0.0
        }
    }

    mod.widgets.HagencyLargeTitle = RinxLabel {
        width: Fill
        padding: Inset{left: 4 top: 4 bottom: 2}
        flow: Flow.Right{wrap: true}
        draw_text +: {
            color: RINX_INK
            text_style: theme.font_bold{font_size: mod.widgets.HAGENCY_TITLE_SIZE}
        }
    }

    mod.widgets.HagencyHeroTitle = RinxLabel {
        width: Fill
        padding: 0
        flow: Flow.Right{wrap: true}
        draw_text +: {
            color: RINX_ON_ACCENT
            text_style: theme.font_bold{font_size: (21.0 * RINX_TEXT_SCALE)}
        }
    }

    mod.widgets.HagencyHeroCopy = RinxLabel {
        width: Fill
        padding: 0
        flow: Flow.Right{wrap: true}
        draw_text +: {
            color: RINX_ON_ACCENT
            text_style: theme.font_regular{font_size: RINX_BODY_SIZE}
        }
    }

    mod.widgets.HagencyBarTitle = RinxLabel {
        width: Fill
        padding: 0
        align: Align{x: 0.5}
        max_lines: 1
        text_overflow: TextOverflow.Ellipsis
        draw_text +: {
            color: RINX_INK
            text_style: theme.font_bold{font_size: RINX_BODY_SIZE}
        }
    }

    mod.widgets.HagencyStatValue = RinxLabel {
        width: Fit
        padding: 0
        draw_text +: {
            color: RINX_INK
            text_style: theme.font_bold{font_size: mod.widgets.HAGENCY_STAT_SIZE}
        }
    }

    mod.widgets.HagencySecondary = RinxHint {
        width: Fit
        padding: 0
        draw_text +: {
            color: mod.widgets.HAGENCY_HINT_INK
            text_style.font_size: mod.widgets.HAGENCY_HINT_SIZE
        }
    }

    mod.widgets.HagencyHint = mod.widgets.HagencySecondary {
        width: Fill
        flow: Flow.Right{wrap: true}
    }

    // Uppercase muted section label above a grouped inset card.
    mod.widgets.HagencyListLabel = mod.widgets.HagencySecondary {
        width: Fit
        padding: Inset{left: 6 right: 6 top: 10 bottom: 2}
        draw_text +: {
            color: mod.widgets.HAGENCY_HINT_INK
            text_style: theme.font_regular{font_size: RINX_META_SIZE}
        }
    }

    mod.widgets.HagencyListNote = mod.widgets.HagencyHint {
        padding: Inset{left: 6 right: 6 top: 2 bottom: 2}
    }

    mod.widgets.HagencyDivider = SolidView {
        width: Fill
        height: 1
        draw_bg.color: RINX_BORDER
    }

    mod.widgets.HagencyInsetDivider = SolidView {
        width: Fill
        height: 1
        margin: Inset{left: 58 right: 0}
        draw_bg.color: RINX_BORDER
    }

    mod.widgets.HagencyCardDivider = SolidView {
        width: Fill
        height: 1
        margin: Inset{left: 16 right: 16}
        draw_bg.color: RINX_BORDER
    }

    // Single-row top pill navigation tab (white rounded rect inactive, solid accent active).
    mod.widgets.HagencyNavTab = NavigationBarButton {
        visible: false
        width: Fill
        height: 44
        flow: Overlay
        padding: Inset{left: 8 right: 8}
        draw_bg +: {
            color_base: uniform(RINX_SURFACE)
            color_hover: instance(RINX_HOVER)
            color_active: instance(RINX_ACCENT)
            border_color: instance(RINX_BORDER)
            border_size: uniform(0.5)
            border_radius: uniform(5.0)
            get_color: fn() -> vec4 {
                let hovered = self.color_base.mix(self.color_hover, max(self.hover, self.focus))
                return hovered.mix(self.color_active, self.active)
            }
            pixel: fn() {
                let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                sdf.box(
                    self.border_size,
                    self.border_size,
                    self.rect_size.x - self.border_size * 2.0,
                    self.rect_size.y - self.border_size * 2.0,
                    self.border_radius
                )
                sdf.fill_keep(self.get_color())
                if self.border_size > 0.0 && self.active < 0.5 {
                    sdf.stroke(self.border_color, self.border_size)
                }
                return sdf.result
            }
        }
        center := View {
            width: Fill height: Fill align: Align{x: 0.5 y: 0.5}
            label_idle := RinxLabel {
                width: Fit
                max_lines: 1
                text_overflow: TextOverflow.Ellipsis
                draw_text +: {
                    color: RINX_INK
                    text_style: theme.font_regular{font_size: RINX_META_SIZE}
                }
            }
            label_active := RinxLabel {
                visible: false
                width: Fit
                max_lines: 1
                text_overflow: TextOverflow.Ellipsis
                draw_text +: {
                    color: RINX_ON_ACCENT
                    text_style: theme.font_bold{font_size: RINX_META_SIZE}
                }
            }
        }
        badge_wrap := View {
            visible: false
            width: Fill height: Fill
            align: Align{x: 1.0 y: 0.5}
            padding: Inset{right: 6}
            badge := RoundedView {
                width: Fit{min: 20} height: 20
                padding: Inset{left: 6 right: 6}
                align: Align{x: 0.5 y: 0.5}
                show_bg: true
                draw_bg +: {color: RINX_DANGER_FG border_radius: 10.0}
                badge_text := RinxLabel {
                    width: Fit padding: 0
                    draw_text +: {
                        color: RINX_ON_ACCENT
                        text_style: theme.font_bold{font_size: (8.5 * RINX_TEXT_SCALE)}
                    }
                }
            }
        }
    }

    // Segmented pill track (equal-width single row for 3-4 tabs; wrapping 3x2 on narrow for 5-6 tabs).
    mod.widgets.HagencySegments = RoundedView {
        width: Fill
        height: Fit
        flow: Right
        padding: 3
        spacing: 2
        show_bg: true
        draw_bg +: {
            color: RINX_FIELD
            border_radius: 9.0
            border_size: 0.0
        }
    }

    mod.widgets.HagencyWrapSegments = mod.widgets.HagencySegments {
        flow: Flow.Right{wrap: true}
        wrap_spacing: 2
    }

    mod.widgets.HagencySegTab = NavigationBarButton {
        visible: false
        width: Fill
        height: 38
        padding: Inset{left: 6 right: 6}
        align: Align{x: 0.5 y: 0.5}
        draw_bg +: {
            color_base: uniform(#0000)
            color_hover: instance(RINX_HOVER)
            color_active: instance(RINX_SURFACE)
            border_color: instance(RINX_BORDER)
            border_size: uniform(1.0)
            border_radius: uniform(6.5)
            get_color: fn() -> vec4 {
                let hovered = self.color_base.mix(self.color_hover, max(self.hover, self.focus))
                return hovered.mix(self.color_active, self.active)
            }
            pixel: fn() {
                let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                sdf.box(
                    0.5,
                    0.5,
                    self.rect_size.x - 1.0,
                    self.rect_size.y - 1.0,
                    self.border_radius
                )
                sdf.fill_keep(self.get_color())
                if self.active > 0.5 {
                    sdf.stroke(self.border_color, 1.0)
                }
                return sdf.result
            }
        }
        label_idle := RinxLabel {
            width: Fit
            max_lines: 1
            text_overflow: TextOverflow.Ellipsis
            draw_text +: {
                color: RINX_INK
                text_style: theme.font_regular{font_size: (10.25 * RINX_TEXT_SCALE)}
            }
        }
        label_active := RinxLabel {
            visible: false
            width: Fit
            max_lines: 1
            text_overflow: TextOverflow.Ellipsis
            draw_text +: {
                color: RINX_INK
                text_style: theme.font_bold{font_size: (10.25 * RINX_TEXT_SCALE)}
            }
        }
    }

    mod.widgets.HagencySegTabSix = mod.widgets.HagencySegTab {
        width: "clamp(16.666% - 2px, (576px - 100%) * 999, 33.333% - 2px)"
    }

    mod.widgets.HagencySegTabFive = mod.widgets.HagencySegTab {
        width: "clamp(20% - 2px, (480px - 100%) * 999, 33.333% - 2px)"
    }

    // Role switcher button on top nav row.
    mod.widgets.HagencyRoleBtn = RinxButton {
        width: Fit
        height: 44
        padding: Inset{left: 10 right: 10}
        draw_bg +: {
            color: RINX_SURFACE
            color_focus: RINX_SURFACE
            color_hover: RINX_HOVER
            color_down: RINX_PRESSED
            border_color: RINX_BORDER
            border_size: 0.5
            border_radius: 5.0
        }
        draw_text +: {
            color: RINX_INK
            text_style: theme.font_regular{font_size: RINX_META_SIZE}
        }
    }

    // Rounded square icon button (refresh, info tip).
    mod.widgets.HagencyIconPill = RinxButton {
        width: 44
        height: 44
        padding: 0
        text: ""
        icon_walk: Walk{width: 18 height: 18}
        draw_bg +: {
            color: RINX_FIELD
            color_focus: RINX_FIELD
            color_hover: RINX_HOVER
            color_down: RINX_PRESSED
            border_size: 0.0
            border_radius: 5.0
        }
        draw_icon +: {color: RINX_INK}
    }

    mod.widgets.HagencyTipIconBtn = mod.widgets.HagencyIconPill {
        draw_bg +: {border_radius: 8.0}
        draw_icon +: {svg: mod.rinx_icons.info color: RINX_MUTED}
    }

    // Borderless iOS back link and teal header text links.
    mod.widgets.HagencyBackLink = RinxButton {
        width: Fit
        height: 40
        padding: Inset{left: 2 right: 8}
        spacing: 6
        icon_walk: Walk{width: 8 height: 14}
        draw_icon +: {svg: mod.rinx_icons.chevron_back color: RINX_ACCENT}
        draw_text +: {
            color: RINX_ACCENT
            color_hover: RINX_ACCENT_HOVER
            color_down: RINX_ACCENT_DOWN
            color_focus: RINX_ACCENT
        }
        draw_bg +: {
            border_size: 0.0
            color: #0000 color_focus: #0000 color_hover: #0000 color_down: #0000
        }
    }

    mod.widgets.HagencyLinkBtn = RinxButton {
        width: Fit
        height: 36
        padding: Inset{left: 6 right: 6}
        spacing: 5
        icon_walk: Walk{width: 16 height: 16}
        draw_icon +: {color: RINX_ACCENT}
        draw_text +: {
            color: RINX_ACCENT
            color_hover: RINX_ACCENT_HOVER
            color_down: RINX_ACCENT_DOWN
            color_focus: RINX_ACCENT
        }
        draw_bg +: {
            border_size: 0.0
            color: #0000 color_focus: #0000 color_hover: #0000 color_down: #0000
        }
    }

    // Soft teal capsule button ("Request", "Add", "Open Chat").
    mod.widgets.HagencySoftPill = RinxButton {
        width: Fit
        height: 36
        padding: Inset{left: 16 right: 16}
        draw_bg +: {
            color: RINX_SELECTED
            color_focus: RINX_SELECTED
            color_hover: RINX_HOVER
            color_down: RINX_PRESSED
            border_size: 0.0
            border_radius: 18.0
        }
        draw_text +: {
            color: RINX_ACCENT
            color_hover: RINX_ACCENT
            color_down: RINX_ACCENT
            color_focus: RINX_ACCENT
            text_style: theme.font_bold{font_size: RINX_BODY_SIZE}
        }
    }

    // Solid teal capsule CTA ("Approve", "Create Resource Pool", "Submit Request").
    mod.widgets.HagencyCapsuleBtn = RinxPrimaryButton {
        width: Fill
        height: 46
        padding: Inset{left: 18 right: 18}
        spacing: 6
        icon_walk: Walk{width: 18 height: 18}
        draw_bg +: {
            border_size: 0.0
            border_radius: 23.0
        }
        draw_text +: {
            text_style: theme.font_bold{font_size: RINX_BODY_SIZE}
        }
    }

    // Rose-outlined danger capsule ("Decline" side-by-side with "Approve").
    mod.widgets.HagencyDangerOutlinePill = RinxButton {
        width: Fill
        height: 46
        padding: Inset{left: 18 right: 18}
        draw_bg +: {
            color: RINX_DANGER_BG
            color_focus: RINX_DANGER_BG
            color_hover: RINX_HOVER
            color_down: RINX_PRESSED
            border_size: 1.0
            border_color: RINX_DANGER_FG
            border_color_hover: RINX_DANGER_FG
            border_color_down: RINX_DANGER_FG
            border_color_focus: RINX_DANGER_FG
            border_radius: 23.0
        }
        draw_text +: {
            color: RINX_DANGER_FG
            color_hover: RINX_DANGER_FG
            color_down: RINX_DANGER_FG
            color_focus: RINX_DANGER_FG
            text_style: theme.font_bold{font_size: RINX_BODY_SIZE}
        }
    }

    // Subtle tinted button for secondary actions ("Cancel", "Search", "Clear").
    mod.widgets.HagencyMutedPill = RinxButton {
        width: Fit
        height: 44
        padding: Inset{left: 14 right: 14}
        draw_bg +: {
            color: RINX_FIELD
            color_focus: RINX_FIELD
            color_hover: RINX_HOVER
            color_down: RINX_PRESSED
            border_size: 0.5
            border_color: RINX_BORDER
            border_radius: 5.0
        }
        draw_text +: {
            color: RINX_INK
            color_hover: RINX_INK
            color_down: RINX_INK
            color_focus: RINX_INK
        }
    }

    // Full-width subtle pill ("Cancel" under Delete Pool, etc.).
    mod.widgets.HagencyWideSecondaryPill = mod.widgets.HagencyMutedPill {
        width: Fill
        height: 46
        draw_bg +: {border_radius: 23.0}
    }

    // Full-width danger pill ("Delete Pool", "Remove N Ended Agents").
    mod.widgets.HagencyDangerWidePill = RinxButton {
        width: Fill
        height: 46
        padding: Inset{left: 18 right: 18}
        draw_bg +: {
            color: RINX_DANGER_BG
            color_focus: RINX_DANGER_BG
            color_hover: RINX_HOVER
            color_down: RINX_PRESSED
            border_size: 0.0
            border_radius: 23.0
        }
        draw_text +: {
            color: RINX_DANGER_FG
            color_hover: RINX_DANGER_FG
            color_down: RINX_DANGER_FG
            color_focus: RINX_DANGER_FG
            text_style: theme.font_bold{font_size: RINX_BODY_SIZE}
        }
    }

    // Round preset amount chips ("0.5 M", "1 M", "2 M", "5 M") with active teal highlight.
    mod.widgets.HagencyPresetChip = NavigationBarButton {
        width: Fit
        height: 38
        padding: Inset{left: 16 right: 16}
        align: Align{x: 0.5 y: 0.5}
        draw_bg +: {
            color_base: uniform(RINX_FIELD)
            color_hover: instance(RINX_HOVER)
            color_active: instance(RINX_SELECTED)
            border_radius: uniform(12.0)
            border_size: uniform(0.0)
            get_color: fn() -> vec4 {
                return self.color_base.mix(self.color_hover, max(self.hover, self.focus)).mix(self.color_active, self.active)
            }
        }
        label_idle := RinxLabel {
            width: Fit
            draw_text +: {color: RINX_INK text_style: theme.font_regular{font_size: RINX_BODY_SIZE}}
        }
        label_active := RinxLabel {
            visible: false
            width: Fit
            draw_text +: {color: RINX_ACCENT text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
        }
    }

    // White pill CTA on accent hero cards.
    mod.widgets.HagencyHeroBtn = RinxButton {
        width: Fit
        height: 40
        padding: Inset{left: 18 right: 18}
        draw_bg +: {
            color: RINX_ON_ACCENT
            color_focus: RINX_ON_ACCENT
            color_hover: RINX_SURFACE
            color_down: RINX_FIELD
            border_size: 0.0
            border_radius: 20.0
        }
        draw_text +: {
            color: RINX_ACCENT
            color_hover: RINX_ACCENT
            color_down: RINX_ACCENT
            color_focus: RINX_ACCENT
            text_style: theme.font_bold{font_size: RINX_BODY_SIZE}
        }
    }

    // Search field matching main.splash: filled soft track, borderless in rest/focus, accent only on hover.
    mod.widgets.HagencySearchInput = RinxInput {
        width: Fill
        height: 44
        empty_text: ""
        draw_bg +: {
            color: RINX_FIELD
            color_hover: RINX_FIELD
            color_focus: RINX_FIELD
            color_down: RINX_FIELD
            color_empty: RINX_FIELD
            color_2: RINX_FIELD
            color_2_hover: RINX_FIELD
            color_2_focus: RINX_FIELD
            color_2_down: RINX_FIELD
            color_2_empty: RINX_FIELD
            border_size: 1.5
            border_radius: 5.5
            border_color: RINX_FIELD
            border_color_empty: RINX_FIELD
            border_color_focus: RINX_FIELD
            border_color_hover: RINX_ACCENT
            border_color_down: RINX_ACCENT
            border_color_2: RINX_FIELD
            border_color_2_empty: RINX_FIELD
            border_color_2_focus: RINX_FIELD
            border_color_2_hover: RINX_ACCENT
            border_color_2_down: RINX_ACCENT
        }
        draw_text +: {
            color_empty: mod.widgets.HAGENCY_HINT_INK
            color_empty_hover: mod.widgets.HAGENCY_HINT_INK
        }
    }

    // Standard form text input inside white cards (1.5px muted border -> accent on focus).
    mod.widgets.HagencyFieldInput = RinxInput {
        width: Fill
        height: 44
        empty_text: ""
        draw_bg +: {
            color: RINX_SURFACE
            color_hover: RINX_SURFACE
            color_focus: RINX_SURFACE
            color_down: RINX_SURFACE
            color_empty: RINX_SURFACE
            color_2: RINX_SURFACE
            color_2_hover: RINX_SURFACE
            color_2_focus: RINX_SURFACE
            color_2_down: RINX_SURFACE
            color_2_empty: RINX_SURFACE
            border_size: 1.5
            border_radius: 5.5
            border_color: RINX_MUTED
            border_color_empty: RINX_MUTED
            border_color_hover: RINX_ACCENT
            border_color_focus: RINX_ACCENT
            border_color_down: RINX_ACCENT
            border_color_2: RINX_MUTED
            border_color_2_empty: RINX_MUTED
            border_color_2_hover: RINX_ACCENT
            border_color_2_focus: RINX_ACCENT
            border_color_2_down: RINX_ACCENT
        }
        draw_text +: {
            color_empty: mod.widgets.HAGENCY_HINT_INK
            color_empty_hover: mod.widgets.HAGENCY_HINT_INK
        }
    }

    // Monthly maximum slider + M input box.
    mod.widgets.HagencyAmountEditor = RinxNumberInput {
        millions: true
        slider_mode: true
        width: Fill
        empty_text: "e.g. 1.5"
        input +: {
            width: 88
            height: 44
            draw_bg +: {
                color: RINX_SURFACE
                color_hover: RINX_SURFACE
                color_focus: RINX_SURFACE
                color_down: RINX_SURFACE
                color_empty: RINX_SURFACE
                color_2: RINX_SURFACE
                color_2_hover: RINX_SURFACE
                color_2_focus: RINX_SURFACE
                color_2_down: RINX_SURFACE
                color_2_empty: RINX_SURFACE
                border_size: 1.5
                border_radius: 5.5
                border_color: RINX_MUTED
                border_color_empty: RINX_MUTED
                border_color_hover: RINX_ACCENT
                border_color_focus: RINX_ACCENT
                border_color_down: RINX_ACCENT
                border_color_2: RINX_MUTED
                border_color_2_empty: RINX_MUTED
                border_color_2_hover: RINX_ACCENT
                border_color_2_focus: RINX_ACCENT
                border_color_2_down: RINX_ACCENT
            }
            draw_text +: {
                color_empty: mod.widgets.HAGENCY_HINT_INK
                color_empty_hover: mod.widgets.HAGENCY_HINT_INK
            }
        }
        unit +: {
            draw_text +: {
                color: mod.widgets.HAGENCY_HINT_INK
                text_style.font_size: mod.widgets.HAGENCY_HINT_SIZE
            }
        }
    }

    // Styled pill DropDown for Coding Agent / Model / Reasoning selection with crisp chevron arrow.
    mod.widgets.HagencyDropDown = DropDown {
        width: Fit{min: 112}
        height: 34
        margin: Inset{}
        padding: Inset{left: 12 right: 28}
        align: Align{y: 0.5}
        popup_menu_position: PopupMenuPosition.BelowInput
        popup_menu: PopupMenu {
            draw_bg +: {
                color: RINX_SURFACE
                border_color: RINX_BORDER
                border_size: 1.0
                border_radius: 10.0
            }
            menu_item: PopupMenuItem {
                draw_bg +: {
                    color: RINX_SURFACE
                    color_hover: RINX_HOVER
                    color_active: RINX_SELECTED
                }
                draw_text +: {
                    color: RINX_INK
                    color_hover: RINX_INK
                    color_active: RINX_ACCENT
                    text_style: theme.font_regular{font_size: RINX_BODY_SIZE}
                }
            }
        }
        draw_text +: {
            color: RINX_INK
            color_hover: RINX_INK
            color_focus: RINX_INK
            color_down: RINX_INK
            text_style: theme.font_regular{font_size: RINX_BODY_SIZE}
        }
        draw_bg +: {
            color: RINX_FIELD
            color_hover: RINX_HOVER
            border_color: RINX_ACCENT
            arrow_color: RINX_MUTED
            pixel: fn() {
                let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                sdf.box(0.5, 0.5, self.rect_size.x - 1.0, self.rect_size.y - 1.0, 9.0)
                sdf.fill_keep(self.color.mix(self.color_hover, self.hover))
                sdf.stroke(self.border_color, self.focus)
                let x = self.rect_size.x - 15.0
                let y = self.rect_size.y * 0.5 - 2.0
                sdf.move_to(x - 3.5, y)
                sdf.line_to(x, y + 3.5)
                sdf.line_to(x + 3.5, y)
                sdf.stroke(self.arrow_color, 1.5)
                return sdf.result
            }
        }
    }

    // Sleek 6px rounded capacity progress bar.
    mod.widgets.HagencyCapacityBar = View {
        width: Fill
        height: 6
        show_bg: true
        draw_bg +: {
            progress: instance(0.0)
            track_color: uniform(RINX_BORDER)
            fill_color: uniform(RINX_ACCENT)
            pixel: fn() {
                let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                sdf.box(0.0, 0.0, self.rect_size.x, self.rect_size.y, 3.0)
                sdf.fill(self.track_color)
                let fill_w = max(0.0, min(self.rect_size.x, self.rect_size.x * self.progress))
                if fill_w > 0.5 {
                    sdf.box(0.0, 0.0, fill_w, self.rect_size.y, 3.0)
                    sdf.fill(self.fill_color)
                }
                return sdf.result
            }
        }
    }

    // Native Button-backed iOS toggle switch (semantic colors, `.button().clicked()` compatible).
    mod.widgets.HagencySwitchBtn = RinxButton {
        width: 51
        height: 36
        padding: 0
        text: ""
        draw_bg +: {
            selected: instance(0.0)
            on_color: uniform(RINX_SUCCESS_FG)
            off_color: uniform(RINX_MUTED)
            knob: uniform(RINX_ON_ACCENT)
            pixel: fn() {
                let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                let h = min(30.0, self.rect_size.y)
                let y0 = (self.rect_size.y - h) * 0.5
                sdf.box(0.0, y0, self.rect_size.x, h, h * 0.5)
                sdf.fill(self.off_color.mix(self.on_color, self.selected))
                let r = h * 0.5 - 2.5
                sdf.circle(2.5 + r + (self.rect_size.x - 5.0 - 2.0 * r) * self.selected, y0 + h * 0.5, r)
                sdf.fill(self.knob)
                return sdf.result
            }
        }
    }

    // Circular colored icon badge with multi-glyph & semantic tone switcher.
    // tone: 0=accent(teal), 1=warn(amber), 2=ok(green), 3=danger(red), 4=muted(gray), 5=info(blue)
    mod.widgets.HagencyCircleIcon = View {
        width: 32
        height: 32
        align: Align{x: 0.5 y: 0.5}
        show_bg: true
        draw_bg +: {
            tone: instance(0.0)
            c_accent: uniform(RINX_ACCENT)
            c_warn: uniform(RINX_WARNING_FG)
            c_ok: uniform(RINX_SUCCESS_FG)
            c_danger: uniform(RINX_DANGER_FG)
            c_muted: uniform(RINX_MUTED)
            c_info: uniform(RINX_INFO_FG)
            pixel: fn() {
                let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                sdf.circle(
                    self.rect_size.x * 0.5,
                    self.rect_size.y * 0.5,
                    min(self.rect_size.x, self.rect_size.y) * 0.5
                )
                let mut col = self.c_accent
                if self.tone > 0.5 && self.tone < 1.5 { col = self.c_warn }
                else if self.tone >= 1.5 && self.tone < 2.5 { col = self.c_ok }
                else if self.tone >= 2.5 && self.tone < 3.5 { col = self.c_danger }
                else if self.tone >= 3.5 && self.tone < 4.5 { col = self.c_muted }
                else if self.tone >= 4.5 { col = self.c_info }
                sdf.fill(col)
                return sdf.result
            }
        }

        ic_folder := Icon {visible: false width: 16 height: 16 icon_walk: Walk{width: 16 height: 16} draw_icon +: {svg: mod.rinx_icons.folder color: RINX_ON_ACCENT}}
        ic_robot := Icon {visible: false width: 16 height: 16 icon_walk: Walk{width: 16 height: 16} draw_icon +: {svg: mod.rinx_icons.robot color: RINX_ON_ACCENT}}
        ic_shield := Icon {visible: false width: 16 height: 16 icon_walk: Walk{width: 16 height: 16} draw_icon +: {svg: mod.rinx_icons.shield color: RINX_ON_ACCENT}}
        ic_device := Icon {visible: false width: 16 height: 16 icon_walk: Walk{width: 16 height: 16} draw_icon +: {svg: mod.rinx_icons.device color: RINX_ON_ACCENT}}
        ic_link := Icon {visible: false width: 16 height: 16 icon_walk: Walk{width: 16 height: 16} draw_icon +: {svg: mod.rinx_icons.connection color: RINX_ON_ACCENT}}
        ic_plus := Icon {visible: false width: 16 height: 16 icon_walk: Walk{width: 16 height: 16} draw_icon +: {svg: mod.rinx_icons.add color: RINX_ON_ACCENT}}
        ic_check := Icon {visible: false width: 16 height: 16 icon_walk: Walk{width: 16 height: 16} draw_icon +: {svg: mod.rinx_icons.check color: RINX_ON_ACCENT}}
        ic_pause := Icon {visible: false width: 16 height: 16 icon_walk: Walk{width: 16 height: 16} draw_icon +: {svg: mod.rinx_icons.pause color: RINX_ON_ACCENT}}
        ic_grid := Icon {visible: false width: 16 height: 16 icon_walk: Walk{width: 16 height: 16} draw_icon +: {svg: mod.rinx_icons.resources color: RINX_ON_ACCENT}}
        ic_cpu := Icon {visible: false width: 16 height: 16 icon_walk: Walk{width: 16 height: 16} draw_icon +: {svg: mod.rinx_icons.cpu color: RINX_ON_ACCENT}}
        ic_trash := Icon {visible: false width: 16 height: 16 icon_walk: Walk{width: 16 height: 16} draw_icon +: {svg: mod.rinx_icons.trash color: RINX_ON_ACCENT}}
        ic_usage := Icon {visible: false width: 16 height: 16 icon_walk: Walk{width: 16 height: 16} draw_icon +: {svg: mod.rinx_icons.usage color: RINX_ON_ACCENT}}
        ic_file := Icon {visible: false width: 16 height: 16 icon_walk: Walk{width: 16 height: 16} draw_icon +: {svg: mod.rinx_icons.file color: RINX_ON_ACCENT}}
    }

    mod.widgets.HagencyCountBadge = RoundedView {
        width: Fit{min: 20}
        height: 20
        padding: Inset{left: 6 right: 6}
        align: Align{x: 0.5 y: 0.5}
        show_bg: true
        draw_bg +: {color: RINX_DANGER_FG border_radius: 10.0}
        text := RinxLabel {
            width: Fit padding: 0
            draw_text +: {
                color: RINX_ON_ACCENT
                text_style: theme.font_bold{font_size: (8.5 * RINX_TEXT_SCALE)}
            }
        }
    }

    mod.widgets.HagencyStatusPill = RoundedView {
        width: Fit
        height: Fit
        padding: Inset{left: 10 right: 10 top: 4 bottom: 4}
        show_bg: true
        draw_bg +: {color: RINX_FIELD border_radius: 10.0}
        text := mod.widgets.HagencySecondary {
            draw_text +: {text_style.font_size: RINX_META_SIZE}
        }
    }

    mod.widgets.HagencyTagPill = RoundedView {
        visible: false
        width: Fit
        height: Fit
        padding: Inset{left: 8 right: 8 top: 2 bottom: 2}
        show_bg: true
        draw_bg +: {color: RINX_FIELD border_radius: 8.0}
        text := mod.widgets.HagencySecondary {
            draw_text +: {text_style.font_size: (9.2 * RINX_TEXT_SCALE)}
        }
    }

    mod.widgets.HagencyWarnPill = RoundedView {
        visible: false
        width: Fit
        height: Fit
        padding: Inset{left: 9 right: 9 top: 2 bottom: 2}
        show_bg: true
        draw_bg +: {color: RINX_WARNING_BG border_radius: 8.0}
        text := RinxHint {
            width: Fit padding: 0
            draw_text +: {
                color: RINX_WARNING_FG
                text_style: theme.font_bold{font_size: (9.2 * RINX_TEXT_SCALE)}
            }
        }
    }

    // Large centered circular robot avatar for Agent Detail header.
    mod.widgets.HagencyAvatar = RoundedView {
        width: 64
        height: 64
        align: Align{x: 0.5 y: 0.5}
        show_bg: true
        draw_bg +: {color: RINX_SELECTED border_radius: 32.0}
        glyph := Icon {
            width: 32 height: 32
            icon_walk: Walk{width: 32 height: 32}
            draw_icon +: {svg: mod.rinx_icons.robot color: RINX_ACCENT}
        }
    }

    // Equal-width white quick-action tile on Pool Detail ("Requests", "Health & Recovery", "Sharing").
    mod.widgets.HagencyQuickTile = NavigationBarButton {
        width: Fill
        height: 68
        flow: Overlay
        draw_bg +: {
            color_base: uniform(RINX_SURFACE)
            color_hover: instance(RINX_HOVER)
            color_active: instance(RINX_SELECTED)
            border_radius: uniform(14.0)
            border_size: uniform(0.0)
            get_color: fn() -> vec4 {
                return self.color_base.mix(self.color_hover, max(self.hover, self.focus)).mix(self.color_active, self.active)
            }
        }
        body := View {
            width: Fill height: Fill flow: Down spacing: 5
            padding: Inset{left: 14 right: 10 top: 12 bottom: 10}
            align: Align{x: 0.0 y: 0.5}
            glyph := Icon {
                width: 20 height: 20
                icon_walk: Walk{width: 20 height: 20}
                draw_icon +: {svg: mod.rinx_icons.shield color: RINX_ACCENT}
            }
            label := RinxLabel {
                width: Fill padding: 0
                max_lines: 1
                text_overflow: TextOverflow.Ellipsis
                draw_text +: {
                    color: RINX_ACCENT
                    text_style: theme.font_regular{font_size: (9.75 * RINX_TEXT_SCALE)}
                }
            }
        }
        badge_wrap := View {
            visible: false
            width: Fill height: Fill
            align: Align{x: 0.0 y: 0.0}
            padding: Inset{top: 6 left: 26}
            badge := mod.widgets.HagencyCountBadge {}
        }
    }

    // Clean iOS Settings clickable row inside HagencyList.
    mod.widgets.HagencySettingsRow = NavigationBarButton {
        width: Fill
        height: Fit
        flow: Right
        spacing: 12
        padding: Inset{left: 14 right: 14 top: 12 bottom: 12}
        align: Align{y: 0.5}
        draw_bg +: {
            color_hover: instance(RINX_HOVER)
            color_active: instance(RINX_SELECTED)
            border_radius: uniform(12.0)
        }
        icon := mod.widgets.HagencyCircleIcon {}
        text_col := View {
            width: Fill height: Fit flow: Down spacing: 2
            title := RinxLabel {
                width: Fill padding: 0
                flow: Flow.Right{wrap: true}
                draw_text +: {color: RINX_INK text_style: theme.font_regular{font_size: RINX_BODY_SIZE}}
            }
            subtitle := mod.widgets.HagencyHint {visible: false}
        }
        value := mod.widgets.HagencySecondary {visible: false}
        badge := mod.widgets.HagencyCountBadge {visible: false}
        chev := RinxChevron {}
    }

    // Unified grouped-inset list row (supports Pools, My Agents, Requests, Approvals, Admission, Connections).
    mod.widgets.HagencyListRow = View {
        visible: false
        width: Fill
        height: Fit
        flow: Down

        divider := mod.widgets.HagencyInsetDivider {visible: false}

        main_row := View {
            width: Fill height: Fit flow: Right spacing: 8 align: Align{y: 0.5}
            padding: Inset{left: 4 right: 12 top: 2 bottom: 2}

            row_tap := NavigationBarButton {
                width: Fill height: Fit flow: Down spacing: 6
                padding: Inset{left: 10 right: 6 top: 10 bottom: 10}
                align: Align{x: 0.0 y: 0.5}
                draw_bg +: {
                    color_hover: instance(RINX_HOVER)
                    color_active: instance(RINX_SELECTED)
                    border_radius: uniform(12.0)
                }

                top_line := View {
                    width: Fill height: Fit flow: Right spacing: 12 align: Align{y: 0.5}
                    icon := mod.widgets.HagencyCircleIcon {}
                    text_col := View {
                        width: Fill height: Fit flow: Down spacing: 2
                        title := RinxLabel {
                            width: Fill padding: 0
                            flow: Flow.Right{wrap: true}
                            draw_text +: {
                                color: RINX_INK
                                text_style: theme.font_bold{font_size: RINX_BODY_SIZE}
                            }
                        }
                        subtitle := mod.widgets.HagencyHint {visible: false}
                        meta := mod.widgets.HagencyHint {visible: false}
                    }
                    right_val := mod.widgets.HagencySecondary {visible: false}
                    status_pill := mod.widgets.HagencyStatusPill {visible: false}
                    count_badge := mod.widgets.HagencyCountBadge {visible: false}
                    chev := RinxChevron {visible: false}
                }

                cap_wrap := View {
                    visible: false
                    width: Fill height: Fit flow: Down spacing: 4
                    padding: Inset{left: 2 right: 4 top: 4 bottom: 0}
                    bar := mod.widgets.HagencyCapacityBar {}
                    cap_text := mod.widgets.HagencyHint {}
                }

                warn_wrap := View {
                    visible: false
                    width: Fill height: Fit flow: Right spacing: 6
                    padding: Inset{left: 2 right: 4 top: 2 bottom: 0}
                    warn_pill := mod.widgets.HagencyWarnPill {}
                }

                tags_row := View {
                    visible: false
                    width: Fill height: Fit flow: Flow.Right{wrap: true} spacing: 6
                    padding: Inset{left: 44 right: 4 top: 2 bottom: 0}
                    tag_a := mod.widgets.HagencyTagPill {}
                    tag_b := mod.widgets.HagencyTagPill {}
                }
            }

            trailing_btn := mod.widgets.HagencySoftPill {visible: false text: ""}
        }

        decision_row := View {
            visible: false
            width: Fill height: Fit flow: Right spacing: 10
            padding: Inset{left: 56 right: 14 top: 2 bottom: 14}
            decline_btn := mod.widgets.HagencyDangerOutlinePill {text: ""}
            approve_btn := mod.widgets.HagencyCapsuleBtn {text: ""}
        }
    }

    // Filter tip row inside the white (i) tip card.
    mod.widgets.HagencyTipRow = View {
        visible: false
        width: Fill height: Fit flow: Down
        divider := mod.widgets.HagencyInsetDivider {visible: false}
        body := View {
            width: Fill height: Fit flow: Right spacing: 12 align: Align{y: 0.5}
            padding: Inset{left: 14 right: 14 top: 11 bottom: 11}
            icon := mod.widgets.HagencyCircleIcon {}
            text_col := View {
                width: Fill height: Fit flow: Down spacing: 2
                title := RinxLabel {
                    width: Fill padding: 0
                    draw_text +: {color: RINX_INK text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
                }
                desc := mod.widgets.HagencyHint {}
            }
        }
    }

    // Guided pool deletion step row inside the white "WHAT DELETING TAKES" card.
    mod.widgets.HagencyDeleteStepRow = View {
        visible: false
        width: Fill height: Fit flow: Down
        divider := mod.widgets.HagencyInsetDivider {visible: false}
        body := View {
            width: Fill height: Fit flow: Right spacing: 12 align: Align{y: 0.5}
            padding: Inset{left: 14 right: 14 top: 12 bottom: 12}
            icon := mod.widgets.HagencyCircleIcon {}
            text_col := View {
                width: Fill height: Fit flow: Down spacing: 2
                title := RinxLabel {
                    width: Fill padding: 0
                    flow: Flow.Right{wrap: true}
                    draw_text +: {color: RINX_INK text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
                }
                detail := mod.widgets.HagencyHint {}
            }
            status_lbl := mod.widgets.HagencySecondary {
                visible: false
                draw_text +: {text_style: theme.font_bold{font_size: RINX_META_SIZE}}
            }
        }
    }

    // Compact grouped detail sub-row (alerts, workspaces, stopped tasks, top-ups, work, history).
    mod.widgets.HagencySubRow = View {
        visible: false
        width: Fill height: Fit flow: Down
        divider := mod.widgets.HagencyCardDivider {visible: false}
        body := View {
            width: Fill height: Fit flow: Down spacing: 6
            padding: Inset{left: 16 right: 16 top: 11 bottom: 11}
            title := RinxLabel {
                width: Fill padding: 0
                flow: Flow.Right{wrap: true}
                draw_text +: {color: RINX_INK text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
            }
            meta := mod.widgets.HagencyHint {visible: false}
            actions := View {
                visible: false width: Fill height: Fit flow: Flow.Right{wrap: true} spacing: 8
                padding: Inset{top: 2}
                act_a := mod.widgets.HagencySoftPill {visible: false height: 32 text: ""}
                act_b := mod.widgets.HagencyMutedPill {visible: false height: 32 text: ""}
            }
        }
    }

    // Expandable glossary row ("WHAT THESE WORDS MEAN").
    mod.widgets.HagencyGlossaryRow = View {
        width: Fill height: Fit flow: Down
        divider := mod.widgets.HagencyCardDivider {visible: false}
        tap := NavigationBarButton {
            width: Fill height: Fit flow: Right spacing: 10 align: Align{y: 0.5}
            padding: Inset{left: 16 right: 16 top: 13 bottom: 13}
            draw_bg +: {color_hover: instance(RINX_HOVER) color_active: instance(RINX_SELECTED) border_radius: uniform(12.0)}
            text_col := View {
                width: Fill height: Fit flow: Down spacing: 2
                term := RinxLabel {
                    width: Fill padding: 0
                    draw_text +: {color: RINX_INK text_style: theme.font_bold{font_size: RINX_BODY_SIZE}}
                }
                gist := mod.widgets.HagencyHint {}
            }
            chev_down := Icon {width: 14 height: 14 icon_walk: Walk{width: 14 height: 14} draw_icon +: {svg: mod.rinx_icons.expand color: RINX_MUTED}}
            chev_up := Icon {visible: false width: 14 height: 14 icon_walk: Walk{width: 14 height: 14} draw_icon +: {svg: mod.rinx_icons.collapse color: RINX_ACCENT}}
        }
        body_wrap := View {
            visible: false width: Fill height: Fit
            padding: Inset{left: 16 right: 16 top: 0 bottom: 13}
            body := RinxLabel {
                width: Fill padding: 0 flow: Flow.Right{wrap: true}
                draw_text +: {color: RINX_INK text_style: theme.font_regular{font_size: mod.widgets.HAGENCY_HINT_SIZE}}
            }
        }
    }
}
