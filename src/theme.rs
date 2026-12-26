//! Rinx's adapter to the host-owned Makepad stylesheet (ADR 0009).
//! No renderer or copied OctoSense preset catalog lives here.
use makepad_widgets::{
    desktop_style::{self, DesktopStyle, StyleSheet},
    *,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
pub mod packages;
pub mod system;
pub mod host;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Appearance {
    #[default]
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Accent {
    #[default]
    Teal,
    Violet,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub appearance: Appearance,
    pub accent: Accent,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub revision: u64,
    pub page: Vec4f,
    pub surface: Vec4f,
    pub field: Vec4f,
    pub ink: Vec4f,
    pub muted: Vec4f,
    pub accent: Vec4f,
    pub on_accent: Vec4f,
    pub border: Vec4f,
    pub hover: Vec4f,
    pub pressed: Vec4f,
    pub selected: Vec4f,
    pub radius: f64,
    pub tokens: octosense_theme_contract::Tokens,
    pub text_scale: f64,
    pub spacing_scale: f64,
    pub control_height: f64,
    pub reading_width: f64,
    pub page_gutter: f64,
    pub motion_ms: f64,
}

#[derive(Default)]
struct Runtime {
    heaps: HashMap<usize, State>,
    snapshots: HashMap<usize, CachedSnapshot>,
}
struct CachedSnapshot {
    sheet: Option<StyleSheet>,
    resolved_key: [u64; 14],
    font_family: String,
    snapshot: Snapshot,
}
#[derive(Default)]
struct State {
    hosted: bool,
    selection: Selection,
    preferences: packages::Preferences,
    previous: Option<packages::Preferences>,
    preview: Option<packages::Preferences>,
    pending_apply: Option<u64>,
    pending_ack: bool,
    transaction: u64,
    known_good: packages::Preferences,
    host_revision: Option<String>,
}

fn rgb(value: u32) -> Vec4f {
    vec4(
        (value >> 16 & 255) as f32 / 255.,
        (value >> 8 & 255) as f32 / 255.,
        (value & 255) as f32 / 255.,
        1.,
    )
}
fn mix(a: Vec4f, b: Vec4f, amount: f32) -> Vec4f {
    a * (1. - amount) + b * amount
}
pub fn argb(c: Vec4f) -> u32 {
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u32;
    byte(c.w) << 24 | byte(c.x) << 16 | byte(c.y) << 8 | byte(c.z)
}

impl Selection {
    /// Keep the platform family. Only palette roles change between selections.
    pub fn stylesheet(self, family: DesktopStyle) -> StyleSheet {
        let dark = self.appearance == Appearance::Dark;
        let mut sheet = StyleSheet::load(family.sheet(dark));
        // Platform control geometry stays native. App surfaces need separate
        // roles: macOS's stock page and container both resolve to #ececec.
        let (page, panel, field, ink, border) = if dark {
            ("101722", "1b2636", "253348", "edf2fa", "45546b")
        } else {
            ("eef2f7", "ffffff", "e3eaf3", "202b3c", "c9d3e0")
        };
        for (role, value) in [
            ("bg_app", page), ("bg_container", panel), ("inset", field),
            ("text", ink), ("bevel_outset_2", border),
        ] {
            sheet.theme.push_str(&format!("\nmod.theme.color_{role} = #x{value}\n"));
        }
        let (accent, on_accent) = match (self.accent, dark) {
            (Accent::Teal, false) => ("09616f", "ffffff"),
            (Accent::Teal, true) => ("72d3df", "103239"),
            (Accent::Violet, false) => ("7045b8", "ffffff"),
            (Accent::Violet, true) => ("cbb1ff", "302044"),
        };
        for role in [
            "focus",
            "ctrl_selected",
            "ctrl_active",
            "outset_active",
            "cursor",
            "text_cursor",
            "bevel_inset_1_focus",
            "bevel_inset_2_focus",
            "bevel_outset_1_focus",
            "bevel_outset_2_focus",
        ] {
            sheet
                .theme
                .push_str(&format!("\nmod.theme.color_{role} = #x{accent}\n"));
        }
        sheet.theme.push_str(&format!(
            "mod.theme.color_text_on_accent = #x{on_accent}\ntrue\n"
        ));
        sheet
    }
}

fn platform_family(vm: &mut ScriptVm) -> DesktopStyle {
    #[cfg(target_env = "ohos")]
    {
        let _ = vm;
        return DesktopStyle::Android;
    }
    #[cfg(not(target_env = "ohos"))]
    match vm.cx().os_type() {
        // OpenHarmony is matched by `#[cfg(target_env = "ohos")]` above so both
        // host and ohos targets compile against the pinned makepad checkout.
        OsType::Android(_) => DesktopStyle::Android,
        OsType::Ios(_) => DesktopStyle::Ios,
        OsType::Windows => DesktopStyle::Windows,
        _ => DesktopStyle::Macos,
    }
}

/// Called before standalone widget registration. On reapply the installed sheet
/// wins, including a full stylesheet received from an external Makepad host.
pub fn init_standalone(vm: &mut ScriptVm) {
    let key = vm.bx.heap.heap_key();
    if vm.cx_mut().global::<Runtime>().heaps.contains_key(&key) {
        return;
    }
    let family = platform_family(vm);
    system::start();
    let stored = vm.with_cx_mut(|cx| packages::load(cx, &crate::app_data_dir(), family));
    let selection = stored.current.selection;
    if desktop_style::current(vm).is_none() {
        let sheet = vm.with_cx_mut(|cx| packages::stylesheet(cx, &stored.current, family))
            .unwrap_or_else(|_| selection.stylesheet(family));
        desktop_style::install(vm, sheet);
    }
    vm.cx_mut().global::<Runtime>().heaps.insert(
        key,
        State {
            hosted: false,
            selection,
            preferences: stored.current.clone(),
            known_good: stored.current,
            previous: stored.previous,
            preview: None,
            pending_apply: None,
            pending_ack: false,
            transaction: 0,
            host_revision: None,
        },
    );
}

/// Per isolate: a hosted module never consumes or overwrites standalone settings.
pub fn init_hosted(vm: &mut ScriptVm) {
    let key = vm.bx.heap.heap_key();
    vm.cx_mut()
        .global::<Runtime>()
        .heaps
        .entry(key)
        .or_default()
        .hosted = true;
}

pub fn selection(cx: &mut Cx) -> Option<Selection> {
    cx.with_vm(selection_for_vm)
}
pub(crate) fn selection_for_vm(vm: &mut ScriptVm) -> Option<Selection> {
    let key = vm.bx.heap.heap_key();
    let state = vm.cx_mut().global::<Runtime>().heaps.get(&key)?;
    (!state.hosted).then_some(state.selection)
}

/// Use the framework event so the normal app re-registration and ScriptReapply
/// path runs. The caller handles an error without changing its active selection.
pub fn select(cx: &mut Cx, selection: Selection) -> Result<(), String> {
    let mut preferences = packages::current(cx)?;
    preferences.selection = selection;
    preferences.follow_system = false;
    packages::apply(cx, preferences)
}

pub fn snapshot(cx: &mut Cx) -> Snapshot {
    cx.with_vm(snapshot_for_vm)
}

/// Cheaply returns the current theme snapshot revision without cloning the token map.
pub fn revision(cx: &mut Cx) -> u64 {
    cx.with_vm(|vm| snapshot_for_vm(vm).revision)
}

pub fn snapshot_for_vm(vm: &mut ScriptVm) -> Snapshot {
    let theme = vm.module(id!(theme));
    let color = |vm: &mut ScriptVm, name: &str, fallback| {
        vm.bx
            .heap
            .value(theme, LiveId::from_str(name).into(), NoTrap)
            .as_color()
            .map(|rgba| {
                vec4(
                    (rgba >> 24) as f32 / 255.,
                    (rgba >> 16 & 255) as f32 / 255.,
                    (rgba >> 8 & 255) as f32 / 255.,
                    (rgba & 255) as f32 / 255.,
                )
            })
            .unwrap_or_else(|| rgb(fallback))
    };
    let page = color(vm, "color_bg_app", 0xf7f9fc);
    let surface = color(vm, "color_bg_container", 0xffffff);
    let field = color(vm, "color_inset", 0xf0f2f5);
    let ink = color(vm, "color_text", 0x191919);
    // A readable secondary role. Disabled control opacity is not reused here.
    let muted = mix(ink, page, 0.25);
    let accent = color(vm, "color_focus", 0x0d7988);
    let on_accent = color(vm, "color_text_on_accent", 0xffffff);
    let border = color(vm, "color_bevel_outset_2", 0xc0c6cc);
    let radius = vm
        .bx
        .heap
        .value(theme, id!(corner_radius).into(), NoTrap)
        .as_number()
        .unwrap_or(6.);
    let number = |vm: &mut ScriptVm, name: &str, fallback: f64| {
        vm.bx
            .heap
            .value(theme, LiveId::from_str(name).into(), NoTrap)
            .as_number()
            .unwrap_or(fallback)
    };
    let text_scale = number(vm, "octo_typography_scale", 1.);
    let spacing_scale = number(vm, "octo_metrics_spacing", 1.);
    let control_height = number(vm, "octo_control_height", 44.);
    let reading_width = number(vm, "octo_reading_width", 760.);
    let page_gutter = number(vm, "octo_page_gutter", 16.);
    let motion_ms = number(vm, "octo_motion_ms", 150.);
    let font_value = vm
        .bx
        .heap
        .value(theme, id!(octo_typography_family).into(), NoTrap);
    let mut font_family = String::new();
    vm.bx.heap.cast_to_string(font_value, &mut font_family);
    let resolved_key = [
        argb(page) as u64,
        argb(surface) as u64,
        argb(field) as u64,
        argb(ink) as u64,
        argb(accent) as u64,
        argb(on_accent) as u64,
        argb(border) as u64,
        radius.to_bits(),
        text_scale.to_bits(),
        spacing_scale.to_bits(),
        control_height.to_bits(),
        reading_width.to_bits(),
        page_gutter.to_bits(),
        motion_ms.to_bits(),
    ];
    let current_sheet = desktop_style::current(vm);
    let heap_key = vm.bx.heap.heap_key();
    if let Some(cached) = vm.cx_mut().global::<Runtime>().snapshots.get(&heap_key)
        && cached.resolved_key == resolved_key
        && cached.font_family == font_family
        && cached.sheet == current_sheet
    {
        return cached.snapshot.clone();
    }
    // Installation precedes widget reapply. Include resolved values so a read
    // between those steps cannot make consumers cache the old palette as new.
    let material = format!(
        "{}{page:?}{surface:?}{field:?}{ink:?}{accent:?}{on_accent:?}{border:?}{radius}",
        current_sheet
            .as_ref()
            .map(|s| s.to_json())
            .unwrap_or_default()
    );
    let hash = blake3::hash(material.as_bytes());
    let revision = u64::from_le_bytes(hash.as_bytes()[..8].try_into().unwrap());
    let mut result = Snapshot {
        revision,
        page,
        surface,
        field,
        ink,
        muted,
        accent,
        on_accent,
        border,
        hover: mix(surface, ink, 0.06),
        pressed: mix(surface, ink, 0.12),
        selected: mix(surface, accent, 0.10),
        radius,
        tokens: Default::default(),
        text_scale: 1.,
        spacing_scale: 1.,
        control_height: 44.,
        reading_width: 760.,
        page_gutter: 16.,
        motion_ms: 150.,
    };
    let mut tokens = packages::base_tokens(&result);
    for role in octosense_theme_contract::COLORS {
        let name = format!("octo_{}", role.replace('.', "_"));
        let fallback = octosense_theme_contract::hex(&tokens[*role]).unwrap();
        let value = color(vm, &name, u32::from_str_radix(&fallback, 16).unwrap());
        tokens.insert(
            (*role).into(),
            octosense_theme_contract::color(&format!("{:06x}", argb(value) & 0xffffff)).unwrap(),
        );
    }
    result.text_scale = text_scale;
    result.spacing_scale = spacing_scale;
    result.control_height = control_height;
    result.reading_width = reading_width;
    result.page_gutter = page_gutter;
    result.motion_ms = motion_ms;
    for (key, n) in [
        ("shape.surface.radius", result.radius),
        ("metrics.control.height", result.control_height),
        ("metrics.reading.width", result.reading_width),
        ("metrics.page.gutter", result.page_gutter),
    ] {
        tokens.insert(key.into(), octosense_theme_contract::dimension(n));
    }
    tokens.insert(
        "typography.scale".into(),
        octosense_theme_contract::number(result.text_scale),
    );
    tokens.insert(
        "metrics.spacing".into(),
        octosense_theme_contract::number(result.spacing_scale),
    );
    tokens.get_mut("motion.duration").unwrap().value["value"] = serde_json::json!(result.motion_ms);
    if matches!(font_family.as_str(), "system" | "mono") {
        tokens.get_mut("typography.family").unwrap().value = serde_json::json!(font_family);
    }
    result.tokens = tokens;
    result.muted = result.role("color.content.secondary");
    result.hover = result.role("color.state.hover");
    result.pressed = result.role("color.state.pressed");
    result.selected = result.role("color.state.selected");
    vm.cx_mut().global::<Runtime>().snapshots.insert(
        heap_key,
        CachedSnapshot {
            sheet: current_sheet,
            resolved_key,
            font_family,
            snapshot: result.clone(),
        },
    );
    result
}

/// The colors of a list's selected row (the open chat).
pub struct RowSelected {
    pub bg: Vec4f,
    pub hover: Vec4f,
    pub muted: Vec4f,
    pub link: Vec4f,
}

impl Snapshot {
    /// The selected row must read at a glance against the page, so it takes a
    /// deeper accent wash than chips and badges (`selected`), and hovering
    /// deepens it rather than turning it gray. The page's muted ink and the
    /// accent link lose contrast on that wash, so the row has its own.
    pub fn row_selected(&self) -> RowSelected {
        let dark = luminance(self.page) < 0.5;
        let bg = mix(self.surface, self.accent, 0.26);
        let hover = mix(self.surface, self.accent, 0.32);
        RowSelected {
            bg,
            hover,
            muted: mix(self.ink, hover, 0.20),
            link: mix(self.accent, self.ink, if dark { 0.50 } else { 0.40 }),
        }
    }

    /// Foreground that reads on the navigation rail, which is navy in light
    /// themes and the page color in dark ones (see `nav_ink` in `script_mod`).
    pub fn nav_ink(&self) -> Vec4f {
        if luminance(self.page) < 0.5 { self.ink } else { self.surface }
    }

    pub fn role(&self, name: &str) -> Vec4f {
        self.tokens
            .get(name)
            .and_then(|t| octosense_theme_contract::rgb(t).ok())
            .map(|[r, g, b]| vec4(r as f32, g as f32, b as f32, 1.))
            .unwrap_or(self.ink)
    }
}

/// Registered in the parent and trusted Splash preludes. Resolves once per
/// registration/reapply; controls and app aliases all read the same values.
pub fn script_mod(vm: &mut ScriptVm) {
    let s = snapshot_for_vm(vm);
    // Splash reruns presentation source on reapply. Apps can guard startup
    // service calls and initial models without suppressing event handlers.
    let theme_api = vm.new_module(id!(rinx_theme));
    vm.add_method(
        theme_api,
        id_lut!(reloading),
        script_args_def!(),
        |vm, _| vm.is_reload().into(),
    );
    // Move away from the foreground so hover/pressed text keeps its contrast.
    let away = if luminance(s.on_accent) > 0.5 {
        rgb(0)
    } else {
        rgb(0xffffff)
    };
    let accent_hover = mix(s.accent, away, 0.08);
    let accent_down = mix(s.accent, away, 0.16);
    let dark = luminance(s.page) < 0.5;
    #[cfg(target_os = "ios")]
    crate::ios_scene::sync_user_interface_style(dark);
    // An anchoring navigation surface derived from the active theme, so
    // custom palettes and host-owned themes retain authority over its colors.
    let nav_bg = if dark { s.page } else { mix(s.ink, s.accent, 0.12) };
    let nav_ink = if dark { s.ink } else { s.surface };
    let nav_muted = mix(nav_ink, nav_bg, 0.18);
    let nav_hover = mix(nav_bg, nav_ink, 0.10);
    let nav_selected = mix(nav_bg, s.accent, 0.28);
    let nav_border = mix(nav_bg, nav_ink, 0.20);
    let row = s.row_selected();
    // Elevated surface: one step lighter than cards in dark mode so floating
    // menus, popovers and modals separate cleanly without heavy borders.
    let elevated = if dark { mix(s.surface, s.ink, 0.05) } else { s.surface };
    // Four-step foreground ink hierarchy: primary -> secondary (RINX_MUTED) ->
    // tertiary (timestamps, placeholders, still >= 4.5:1 AA) -> disabled.
    let ink_tertiary = ensure_contrast(
        mix(s.muted, s.page, 0.35),
        &[s.page, s.surface, elevated, s.field],
        s.ink,
        4.6,
    );
    // Four-step stroke hierarchy: subtle hairline -> default card border ->
    // overlay edge -> strong input/control stroke (>= 3.0:1 non-text AA).
    let border_subtle = mix(s.border, s.surface, 0.40);
    let border_overlay = mix(s.border, s.ink, 0.16);
    let border_strong = ensure_contrast(
        mix(s.border, s.ink, 0.32),
        &[s.page, s.surface],
        s.ink,
        3.05,
    );
    // Translucent interaction washes for Overlay hit-covers drawn over text.
    let wash_hover = vec4(s.ink.x, s.ink.y, s.ink.z, if dark { 0.08 } else { 0.06 });
    let wash_pressed = vec4(s.ink.x, s.ink.y, s.ink.z, if dark { 0.14 } else { 0.12 });
    // Six-hue semantic syntax palette, clamped >= 4.65:1 against both the code
    // block fill and card surface so custom .octotheme backgrounds stay legible.
    let code_bg = s.role("color.code.background");
    let code_fg = s.role("color.code.foreground");
    let syntax = |light_hex: u32, dark_hex: u32| {
        ensure_contrast(
            rgb(if dark { dark_hex } else { light_hex }),
            &[code_bg, s.surface],
            code_fg,
            4.65,
        )
    };
    let syn_keyword = syntax(0x6d28d9, 0xc4b5fd);
    let syn_string = syntax(0x0f653e, 0x6ee7b7);
    let syn_function = syntax(0x1d4ed8, 0x93c5fd);
    let syn_number = syntax(0x9a3412, 0xfdba74);
    let syn_type = syntax(0x095e6c, 0x67e8f9);
    let syn_comment = ensure_contrast(
        mix(code_fg, code_bg, 0.36),
        &[code_bg, s.surface],
        code_fg,
        4.65,
    );
    // TextFlow paints its selection rectangles over glyphs. Keep the highlight
    // translucent so selected text remains legible on both light and dark UI.
    let text_selection_bg = vec4(
        s.accent.x,
        s.accent.y,
        s.accent.z,
        if dark { 0.34 } else { 0.26 },
    );
    script_eval!(vm, {
        mod.widgets.RINX_PAGE = #(s.page)
        mod.widgets.RINX_SURFACE = #(s.surface)
        mod.widgets.RINX_ELEVATED = #(elevated)
        mod.widgets.RINX_FIELD = #(s.field)
        mod.widgets.RINX_INK = #(s.ink)
        mod.widgets.RINX_INK_SECONDARY = #(s.muted)
        mod.widgets.RINX_INK_TERTIARY = #(ink_tertiary)
        mod.widgets.RINX_NAV_BG = #(nav_bg)
        mod.widgets.RINX_NAV_INK = #(nav_ink)
        mod.widgets.RINX_NAV_MUTED = #(nav_muted)
        mod.widgets.RINX_NAV_HOVER = #(nav_hover)
        mod.widgets.RINX_NAV_SELECTED = #(nav_selected)
        mod.widgets.RINX_NAV_BORDER = #(nav_border)
        mod.widgets.RINX_MUTED = #(s.muted)
        mod.widgets.RINX_ACCENT = #(s.accent)
        mod.widgets.RINX_ON_ACCENT = #(s.on_accent)
        mod.widgets.RINX_BORDER_SUBTLE = #(border_subtle)
        mod.widgets.RINX_BORDER = #(s.border)
        mod.widgets.RINX_BORDER_OVERLAY = #(border_overlay)
        mod.widgets.RINX_BORDER_STRONG = #(border_strong)
        mod.widgets.RINX_HOVER = #(s.hover)
        mod.widgets.RINX_PRESSED = #(s.pressed)
        mod.widgets.RINX_WASH_HOVER = #(wash_hover)
        mod.widgets.RINX_WASH_PRESSED = #(wash_pressed)
        mod.widgets.RINX_SELECTED = #(s.selected)
        mod.widgets.RINX_ROW_SELECTED = #(row.bg)
        mod.widgets.RINX_ROW_SELECTED_HOVER = #(row.hover)
        mod.widgets.RINX_ROW_SELECTED_MUTED = #(row.muted)
        mod.widgets.RINX_ROW_SELECTED_LINK = #(row.link)
        mod.widgets.RINX_TEXT_SELECTION_BG = #(text_selection_bg)
        mod.widgets.RINX_ACCENT_HOVER = #(accent_hover)
        mod.widgets.RINX_ACCENT_DOWN = #(accent_down)
        mod.widgets.RINX_SYNTAX_KEYWORD = #(syn_keyword)
        mod.widgets.RINX_SYNTAX_STRING = #(syn_string)
        mod.widgets.RINX_SYNTAX_FUNCTION = #(syn_function)
        mod.widgets.RINX_SYNTAX_NUMBER = #(syn_number)
        mod.widgets.RINX_SYNTAX_TYPE = #(syn_type)
        mod.widgets.RINX_SYNTAX_COMMENT = #(syn_comment)
        mod.widgets.RINX_DARK = #(dark)
    });
    for (name, role) in [
        ("RINX_DISABLED", "color.content.disabled"),
        ("RINX_SUCCESS_FG", "color.status.success.foreground"),
        ("RINX_SUCCESS_BG", "color.status.success.background"),
        ("RINX_WARNING_FG", "color.status.warning.foreground"),
        ("RINX_WARNING_BG", "color.status.warning.background"),
        ("RINX_DANGER_FG", "color.status.danger.foreground"),
        ("RINX_DANGER_BG", "color.status.danger.background"),
        ("RINX_INFO_FG", "color.status.info.foreground"),
        ("RINX_INFO_BG", "color.status.info.background"),
        ("RINX_INCOMING", "color.chat.incoming"),
        ("RINX_OUTGOING", "color.chat.outgoing"),
        ("RINX_MENTION", "color.chat.mention"),
        ("RINX_CODE_BG", "color.code.background"),
        ("RINX_CODE_FG", "color.code.foreground"),
    ] {
        let widgets = vm.module(id!(widgets));
        let value = script_eval!(vm, { #(s.role(role)) });
        vm.bx
            .heap
            .set_value(widgets, LiveId::from_str(name).into(), value, NoTrap);
    }
    let ctrl_lg = s.control_height.max(24. * s.text_scale + 20.);
    let ctrl_md = (36. * s.text_scale).max(36.).min(ctrl_lg);
    let ctrl_sm = (28. * s.text_scale).max(28.).min(ctrl_md);
    let row_h = (40. * s.text_scale).max(40.);
    // Makepad's `Sdf2d.box` renders twice the supplied `border_radius` in
    // visual logical pixels. Scale the CSS/design radius into a balanced
    // modern desktop SDF ladder — structured and slightly crisp without
    // feeling sharp (default 6pt -> ~2.0 / 2.7 / 3.4 / 4.05 SDF, i.e.
    // ~4px / 5.4px / 6.8px / 8px visual corner radii).
    let r_sdf = (s.radius * 0.45).clamp(0., 5.2);
    script_eval!(vm, {
        mod.widgets.RINX_TEXT_SCALE = #(s.text_scale)
        mod.widgets.RINX_FONT_2XS = #(8.5 * s.text_scale)
        mod.widgets.RINX_FONT_XS = #(9.5 * s.text_scale)
        mod.widgets.RINX_FONT_SM = #(10.5 * s.text_scale)
        mod.widgets.RINX_FONT_MD = #(11. * s.text_scale)
        mod.widgets.RINX_FONT_LG = #(13.5 * s.text_scale)
        mod.widgets.RINX_FONT_XL = #(17. * s.text_scale)
        mod.widgets.RINX_FONT_2XL = #(22. * s.text_scale)
        mod.widgets.RINX_FONT_MONO = #(10.5 * s.text_scale)
        mod.widgets.RINX_BODY_SIZE = #(11. * s.text_scale)
        mod.widgets.RINX_META_SIZE = #(9.5 * s.text_scale)
        mod.widgets.RINX_TITLE_SIZE = #(17. * s.text_scale)
        mod.widgets.RINX_RADIUS_NONE = 0.0
        mod.widgets.RINX_RADIUS_XS = #(r_sdf * 0.75)
        mod.widgets.RINX_RADIUS_SM = #(r_sdf)
        mod.widgets.RINX_RADIUS_MD = #(r_sdf * 1.25)
        mod.widgets.RINX_RADIUS_LG = #(r_sdf * 1.5)
        mod.widgets.RINX_RADIUS_PILL = 999.0
        mod.widgets.RINX_SPACING = #(s.spacing_scale)
        mod.widgets.RINX_SPACE_1 = #(4. * s.spacing_scale)
        mod.widgets.RINX_SPACE_2 = #(8. * s.spacing_scale)
        mod.widgets.RINX_SPACE_3 = #(12. * s.spacing_scale)
        mod.widgets.RINX_SPACE_4 = #(16. * s.spacing_scale)
        mod.widgets.RINX_SPACE_5 = #(20. * s.spacing_scale)
        mod.widgets.RINX_SPACE_6 = #(24. * s.spacing_scale)
        mod.widgets.RINX_SPACE_8 = #(32. * s.spacing_scale)
        mod.widgets.RINX_CTRL_SM = #(ctrl_sm)
        mod.widgets.RINX_CTRL_MD = #(ctrl_md)
        mod.widgets.RINX_CTRL_LG = #(ctrl_lg)
        mod.widgets.RINX_CONTROL_HEIGHT = #(ctrl_lg)
        mod.widgets.RINX_ROW_H = #(row_h)
        mod.widgets.RINX_ICON_XS = 12.0
        mod.widgets.RINX_ICON_SM = 16.0
        mod.widgets.RINX_ICON_MD = 20.0
        mod.widgets.RINX_ICON_LG = 24.0
        mod.widgets.RINX_AVATAR_SM = 28.0
        mod.widgets.RINX_AVATAR_MD = 38.0
        mod.widgets.RINX_AVATAR_LG = 48.0
        mod.widgets.RINX_AVATAR_XL = 72.0
        mod.widgets.RINX_READING_WIDTH = #(s.reading_width)
        mod.widgets.RINX_GUTTER = #(s.page_gutter)
        mod.widgets.RINX_MOTION = #(s.motion_ms / 1000.)
    });
    controls::script_mod(vm);
}

#[cfg(test)]
pub(crate) fn reapply_controls(vm: &mut ScriptVm) {
    controls::script_mod(vm);
}

// The pinned Android HAL only forwards APP_BACKGROUND, not STATUS_BAR_DARK_ICONS.
// Use the Activity's UI-thread setter on standalone startup and theme reapply.
// Embedded widgets and mini app VMs must not change the host window's bars.
#[cfg(target_os = "android")]
pub(crate) fn sync_android_system_bars(vm: &mut ScriptVm) {
    let dark_icons = luminance(snapshot_for_vm(vm).page) >= 0.5;
    let result = robius_android_env::with_activity(|env, activity| {
        let call = env.call_method(
            activity,
            "setSystemBarAppearance",
            "(Z)V",
            &[jni::objects::JValue::Bool(dark_icons.into())],
        );
        if call.is_err() && env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
        call.map(|_| ())
    });
    if !matches!(result, Ok(Ok(()))) {
        makepad_widgets::warning!("Could not set Android system bar appearance: {result:?}");
    }
}

fn luminance(c: Vec4f) -> f32 {
    let linear = |v: f32| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(c.x) + 0.7152 * linear(c.y) + 0.0722 * linear(c.z)
}

fn contrast_ratio(a: Vec4f, b: Vec4f) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

fn ensure_contrast(fg: Vec4f, bgs: &[Vec4f], toward: Vec4f, min_ratio: f32) -> Vec4f {
    let mut out = fg;
    for step in 0..=40 {
        out = mix(fg, toward, step as f32 / 40.);
        if bgs.iter().all(|bg| contrast_ratio(out, *bg) >= min_ratio) {
            break;
        }
    }
    out
}

mod controls {
    use makepad_widgets::*;
    script_mod! {
        use mod.prelude.widgets.*
        use mod.widgets.*
        mod.widgets.RinxLabel = Label {draw_text +: {color: RINX_INK text_style: theme.font_regular{font_size: RINX_BODY_SIZE}}}
        mod.widgets.RinxPageTitle = mod.widgets.RinxLabel {draw_text.text_style: theme.font_bold{font_size: RINX_TITLE_SIZE}}
        mod.widgets.RinxHint = mod.widgets.RinxLabel {draw_text +: {color: RINX_MUTED text_style.font_size: RINX_META_SIZE}}
        let button_pixel = Button.draw_bg.pixel
        // Unified shared button layout:
        // - Use non-wrapping Flow.Right with RowAlign.Top so turtle align.y=0.5
        //   centers every icon and text walk once without double-shifting shorter items.
        // - Disable cap-height-only ink_centered shifting, which uses the primary
        //   font's cap-height band (860/1000 in PingFang SC) and pushes lowercase
        //   English and CJK fallback glyphs downward below center.
        // - Keep zero vertical padding on fixed-height buttons so scaled labels
        //   never overflow inner height and sink.
        // Keep these on the canonical prototypes here rather than re-wrapping in
        // another module so spreads like `RinxKeyButton` still copy `draw_bg`.
        mod.widgets.RinxFocusButton = Button {
            min_height: 0
            flow: Flow.Right{wrap: false, row_align: RowAlign.Top}
            align: Align{x: 0.5, y: 0.5}
            draw_bg +: {
                button_pixel: button_pixel
                focus_ring: instance(0.0)
                focus_ring_backdrop: uniform(RINX_PAGE)
                focus_ring_width: uniform(theme.size_focus_ring)
                pixel: fn() {
                    let face = self.button_pixel()
                    if self.focus_ring <= 0.0 { return face }
                    return self.draw_focus_ring(face, self.face_fill())
                }
                draw_focus_ring: fn(face: vec4, fill: vec4) -> vec4 {
                    let opacity = self.focus_ring * (1.0 - self.disabled) * (1.0 - self.loading)
                    if opacity <= 0.0 { return face }

                    // Overlay the ring after the face, even on borderless buttons.
                    let width = self.focus_ring_width
                    let inset = max(self.border_size, width * 0.5) + self.material_margin * step(0.5, self.material)
                    let sdf = Sdf2d.viewport(self.pos * self.rect_size)
                    sdf.box_all(
                        inset, inset, self.rect_size.x - 2.0 * inset, self.rect_size.y - 2.0 * inset,
                        mix(self.border_radius, self.border_radius_tl, step(0.0, self.border_radius_tl)),
                        mix(self.border_radius, self.border_radius_tr, step(0.0, self.border_radius_tr)),
                        mix(self.border_radius, self.border_radius_br, step(0.0, self.border_radius_br)),
                        mix(self.border_radius, self.border_radius_bl, step(0.0, self.border_radius_bl))
                    )
                    // Transparent controls sit on the page. Choose the ring ink
                    // against the visible fill, including hover and pressed fills.
                    let surface = self.focus_ring_backdrop.rgb.mix(fill.rgb, fill.a)
                    let linear = pow((surface + vec3(0.055)) / 1.055, vec3(2.4))
                    let luma = dot(linear, vec3(0.2126, 0.7152, 0.0722))
                    let ink = mix(#fff, #000, step(0.179, luma))
                    sdf.stroke(vec4(ink.rgb, opacity), width)
                    return sdf.result + face * (1.0 - sdf.result.a)
                }
            }
            draw_text +: {ink_centered: false}
            animator +: {focus: {
                default: @off
                off: AnimatorState {from: {all: Snap} apply: {draw_bg: {focus_ring: 0.0}}}
                on: AnimatorState {from: {all: Snap} apply: {draw_bg: {focus_ring: 1.0}}}
            }}
        }
        mod.widgets.RinxButton = mod.widgets.RinxFocusButton {
            flow: Flow.Right{wrap: false, row_align: RowAlign.Top}
            align: Align{x: 0.5, y: 0.5}
            height: RINX_CONTROL_HEIGHT padding: Inset{left: 14 * RINX_SPACING right: 14 * RINX_SPACING top: 0 bottom: 0}
            grab_key_focus: false
            animator.hover.off.from.all.duration: RINX_MOTION
            animator.hover.on.from.all.duration: RINX_MOTION
            draw_bg +: {
                color: RINX_SURFACE color_focus: RINX_SURFACE color_hover: RINX_HOVER color_down: RINX_PRESSED
                color_2: vec4(-1., -1., -1., -1.)
                border_color: RINX_BORDER border_color_hover: RINX_BORDER border_color_down: RINX_BORDER
                border_color_focus: RINX_BORDER border_size: 1 border_radius: RINX_RADIUS_SM
            }
            draw_text +: {color: RINX_INK color_hover: RINX_INK color_down: RINX_INK color_focus: RINX_INK ink_centered: false text_style: theme.font_regular{font_size: RINX_BODY_SIZE}}
            draw_icon +: {color: RINX_INK}
        }
        mod.widgets.RinxPrimaryButton = mod.widgets.RinxButton {
            draw_bg +: {color: RINX_ACCENT color_focus: RINX_ACCENT color_hover: RINX_ACCENT_HOVER color_down: RINX_ACCENT_DOWN
                border_size: 1 border_color: RINX_ACCENT border_color_hover: RINX_ACCENT_HOVER border_color_down: RINX_ACCENT_DOWN
                border_color_focus: RINX_ACCENT}
            draw_text +: {color: RINX_ON_ACCENT color_hover: RINX_ON_ACCENT color_down: RINX_ON_ACCENT color_focus: RINX_ON_ACCENT}
            draw_icon +: {color: RINX_ON_ACCENT}
        }
        mod.widgets.RinxInput = TextInput {
            height: RINX_CONTROL_HEIGHT padding: Inset{left: 12 * RINX_SPACING right: 12 * RINX_SPACING top: 10 bottom: 10}
            draw_bg +: {color: RINX_FIELD color_hover: RINX_FIELD color_focus: RINX_FIELD color_empty: RINX_FIELD
                border_color: RINX_BORDER border_color_focus: RINX_ACCENT border_radius: RINX_RADIUS_SM}
            draw_text +: {color: RINX_INK color_hover: RINX_INK color_focus: RINX_INK text_style: theme.font_regular{font_size: RINX_BODY_SIZE}}
            draw_cursor.color: RINX_ACCENT
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn install(vm: &mut ScriptVm, selection: Selection) {
        desktop_style::install(vm, selection.stylesheet(DesktopStyle::Macos));
        vm.bx.captured_errors = Some(Vec::new());
        makepad_widgets::script_mod(vm);
        script_mod(vm);
        let errors = vm.take_errors();
        assert!(errors.is_empty(), "Theme registration failed: {errors:?}");
    }

    #[test]
    fn shared_roles_resolve_with_readable_text_and_distinct_revisions() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        let mut revisions = Vec::new();
        for appearance in [Appearance::Light, Appearance::Dark] {
            for accent in [Accent::Teal, Accent::Violet] {
                cx.with_vm(|vm| {
                    if revisions.is_empty() {
                        install(vm, Selection { appearance, accent });
                    } else {
                        vm.with_reload(|vm| install(vm, Selection { appearance, accent }));
                    }
                    let s = snapshot_for_vm(vm);
                    assert_ne!(s.page, s.surface, "Page and panel must remain distinct");
                    assert_ne!(s.surface, s.field, "Panel and input must remain distinct");
                    assert_ne!(s.page, s.field, "Page and input must remain distinct");
                    let contrast = |a, b| {
                        let (a, b) = (luminance(a), luminance(b));
                        (a.max(b) + 0.05) / (a.min(b) + 0.05)
                    };
                    for (ink, bg) in [
                        (s.ink, s.page),
                        (s.ink, s.surface),
                        (s.ink, s.field),
                        (s.muted, s.page),
                        (s.muted, s.surface),
                        (s.on_accent, s.accent),
                        (s.role("color.status.success.foreground"), s.role("color.status.success.background")),
                        (s.role("color.status.danger.foreground"), s.role("color.status.danger.background")),
                    ] {
                        assert!(
                            contrast(ink, bg) >= 4.5,
                            "{appearance:?}/{accent:?}: {ink:?} on {bg:?}: {}",
                            contrast(ink, bg)
                        );
                    }
                    let away = if luminance(s.on_accent) > 0.5 {
                        rgb(0)
                    } else {
                        rgb(0xffffff)
                    };
                    for amount in [0.08, 0.16] {
                        assert!(contrast(s.on_accent, mix(s.accent, away, amount)) >= 4.5);
                    }
                    assert!(!revisions.contains(&s.revision));
                    revisions.push(s.revision);
                });
            }
        }
    }

    #[test]
    fn hosted_ownership_never_uses_the_standalone_selection() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        cx.with_vm(|vm| {
            install(
                vm,
                Selection {
                    appearance: Appearance::Dark,
                    accent: Accent::Violet,
                },
            );
            let before = desktop_style::current(vm);
            init_hosted(vm);
            init_standalone(vm);
            assert_eq!(desktop_style::current(vm), before);
            assert_eq!(selection_for_vm(vm), None);
        });
        assert!(select(&mut cx, Selection::default()).is_err());
    }

    #[test]
    fn stored_selection_rejects_unknown_and_malformed_values() {
        for json in [
            r#"{"appearance":"neon","accent":"teal"}"#,
            r#"{"appearance":"light","accent":"teal","source":"file"}"#,
            "invalid",
        ] {
            assert!(serde_json::from_str::<Selection>(json).is_err());
        }
        assert_eq!(
            serde_json::from_slice::<Selection>(
                &serde_json::to_vec(&Selection::default()).unwrap()
            )
            .unwrap(),
            Selection::default()
        );
    }

    #[test]
    fn mobile_android_family_used_on_ohos_resolves_light_and_dark_roles() {
        let mut cx = Cx::new(Box::new(|_, _| {}));
        for (index, appearance) in [Appearance::Light, Appearance::Dark].into_iter().enumerate() {
            cx.with_vm(|vm| {
                let selection = Selection {
                    appearance,
                    accent: Accent::Teal,
                };
                let apply_family = |vm: &mut ScriptVm| {
                    desktop_style::install(vm, selection.stylesheet(DesktopStyle::Android));
                    vm.bx.captured_errors = Some(Vec::new());
                    makepad_widgets::script_mod(vm);
                    script_mod(vm);
                    let errors = vm.take_errors();
                    assert!(errors.is_empty(), "Android/OHOS theme registration failed: {errors:?}");
                };
                if index == 0 {
                    apply_family(vm);
                } else {
                    vm.with_reload(apply_family);
                }
                let s = snapshot_for_vm(vm);
                assert_ne!(s.page, s.surface);
                assert_ne!(s.surface, s.field);
                let is_dark = luminance(s.page) < 0.5;
                assert_eq!(is_dark, appearance == Appearance::Dark);
            });
        }
    }

    #[test]
    fn control_height_ladder_preserves_canonical_large_target_and_monotonic_order() {
        for text_scale in [1.0_f64, 1.35, 1.5, 2.0] {
            let mut cx = Cx::new(Box::new(|_, _| {}));
            cx.with_vm(|vm| {
                install(vm, Selection::default());
                let theme = vm.module(id!(theme));
                vm.bx.heap.set_value(
                    theme,
                    LiveId::from_str("octo_typography_scale").into(),
                    text_scale.into(),
                    NoTrap,
                );
                vm.with_reload(script_mod);
                let widgets = vm.module(id!(widgets));
                let read = |name: &str| {
                    vm.bx
                        .heap
                        .value(widgets, LiveId::from_str(name).into(), NoTrap)
                        .as_number()
                        .unwrap_or_else(|| panic!("missing numeric token {name}"))
                };
                let sm = read("RINX_CTRL_SM");
                let md = read("RINX_CTRL_MD");
                let lg = read("RINX_CTRL_LG");
                let legacy = read("RINX_CONTROL_HEIGHT");
                let expected_lg = 44.0_f64.max(24.0 * text_scale + 20.0);
                assert!((lg - expected_lg).abs() < 1e-6, "scale={text_scale}: lg={lg} != {expected_lg}");
                assert!((legacy - lg).abs() < 1e-6, "scale={text_scale}: legacy={legacy} != lg={lg}");
                assert!(sm <= md && md <= lg, "scale={text_scale}: expected {sm} <= {md} <= {lg}");
            });
        }
    }
}
