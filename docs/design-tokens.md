# Hagency Desktop Design Token & UI Kit Specification

Extends [ADR 0009](adr/0009-shared-reloadable-themes.md) and the
[Customer Theme Guide](customer-themes.md).

This specification establishes the single visual token hierarchy and base
control rules across native Rinx pages, `crates/owner-dashboard`,
`apps/article-editor`, and bundled Splash mini apps (`apps/hagency`,
`apps/space-pulse`).

---

## 1. Two-Tier Token Architecture

Historically, five overlapping token namespaces coexisted (`octo_*`, `RINX_*`,
`RBX_*`, `COLOR_*/SPACE_*/RADIUS_*`, `OD_*`, plus local `HAGENCY_HINT_*` mixes).
All new UI and ongoing migrations converge onto **two strict tiers**:

1. **Tier 1 — Portable Theme Contract (`octosense-theme-contract` / `.octotheme`)**
   - 25 opaque sRGB color roles + 7 metric/typography/motion roles.
   - Validated once at load/preview/apply time (schema, bounds, reference
     cycles, and ≥ 4.5:1 WCAG AA contrast pairs).
2. **Tier 2 — Canonical Runtime Semantic Tokens (`mod.widgets.RINX_*` in `src/theme.rs`)**
   - Deterministically derived once per stylesheet registration or
     `ScriptReapply` in `src/theme.rs` (and exposed in Rust via
     `crate::theme::Snapshot`).
   - Legacy `COLOR_*`, `RBX_*`, `OD_*`, and bundle-local `HAGENCY_HINT_*`
     tokens are **frozen compatibility aliases** scheduled for retirement. Do
     not introduce new call sites using legacy prefixes or per-crate parallel
     re-derivations.

---

## 2. Semantic Color Gradients (Anti-Flattening Rules)

Every semantic tier below must remain visually distinct in both Light and Dark
appearances while preserving WCAG 2.2 AA contrast (≥ 4.5:1 for text, ≥ 3.0:1
for essential control boundaries and state indicators).

### 2.1 Surfaces & Elevation

| Runtime Token | Tier & Source | Teal/Violet Light | Teal/Violet Dark | Responsibility |
| :--- | :--- | :--- | :--- | :--- |
| `RINX_PAGE` | T1 `color.surface.page` | `#EEF2F7` | `#101722` | Window and page canvas backdrop |
| `RINX_SURFACE` | T1 `color.surface.panel` | `#FFFFFF` | `#1B2636` | Primary cards, grouped list containers, side panels |
| `RINX_ELEVATED` | T2 derived (`surface` → `ink`) | `#FFFFFF` (+ shadow) | `#233146` | Floating menus, popovers, modals, toasts (stays one step above `RINX_SURFACE` in Dark mode) |
| `RINX_FIELD` | T1 `color.surface.field` | `#E3EAF3` | `#253348` | Sunken wells, segmented control tracks, subtle secondary blocks |
| `RINX_NAV_BG` | T2 derived (`page`, `ink`, `accent`) | `#1D2D3A` / `#272742` | `#101722` | Desktop primary navigation rail |

### 2.2 Foreground Ink Hierarchy (4 Distinct Levels)

Secondary and tertiary text must not collapse to a single value, and sub-apps
must not invent local mixes such as `HAGENCY_HINT_INK`:

| Runtime Token | Tier & Source | Light | Dark | Contrast Gate | Responsibility |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `RINX_INK` | T1 `color.content.primary` | `#202B3C` | `#EDF2FA` | ≥ 12:1 | Body copy, titles, primary values |
| `RINX_INK_SECONDARY` *(alias `RINX_MUTED`)* | T1 `color.content.secondary` | `#415168` | `#B8C6DB` | ≥ 6.5:1 | Row subtitles, form field labels, secondary descriptions |
| `RINX_INK_TERTIARY` | T2 derived (`ink` → `page`, clamped ≥ 4.5:1) | `#5B6C84` | `#8D9EB7` | ≥ 4.5:1 AA | Timestamps, footnotes, input placeholders, helper captions |
| `RINX_DISABLED` | T1 `color.content.disabled` | `#8C9BB0` | `#5D6E86` | Disabled only | Non-interactive disabled control labels and glyphs |

### 2.3 Borders & Dividers (4 Distinct Levels)

All four border roles must remain distinct (replacing the flattened aliases in
`src/shared/design_tokens.rs`):

| Runtime Token | Tier & Source | Light | Dark | Responsibility |
| :--- | :--- | :--- | :--- | :--- |
| `RINX_BORDER_SUBTLE` | T2 `mix(border, surface, 0.40)` | `#DCE4EE` | `#2A394E` | Internal list dividers, table cell hairlines |
| `RINX_BORDER` | T1 `color.border.default` | `#C9D3E0` | `#45546B` | Card outlines, secondary button borders |
| `RINX_BORDER_STRONG` | T2 `ensure(border, surface, ≥ 3.0:1)` | `#8596AD` | `#6D809C` | Text input borders, unchecked switch/checkbox outlines |
| `RINX_BORDER_OVERLAY` | T2 `mix(border, ink, 0.15)` | `#B0BFD2` | `#556884` | Popover, dropdown menu, and toast edges |

### 2.4 Accent, Switches & Interaction States

- **Primary Accent**: `RINX_ACCENT` (`color.action.primary`), `RINX_ACCENT_HOVER`,
  `RINX_ACCENT_DOWN`, `RINX_ON_ACCENT` (`color.action.on_primary`).
- **Switch Active Track**: Unified switches (`RinxSwitch` / `OdSwitch`) use
  **`RINX_ACCENT`** when enabled/checked and **`RINX_BORDER_STRONG`** when
  unchecked, keeping brand consistency across Teal, Violet, and custom
  `.octotheme` packages.
- **Opaque vs. Translucent Hover/Press**:
  - `RINX_HOVER` / `RINX_PRESSED`: opaque surface states for normal widgets.
  - `RINX_WASH_HOVER` / `RINX_WASH_PRESSED`: low-alpha `RINX_INK` washes
    (`6%–8%` hover, `12%–14%` press) exclusively for `Overlay` hit-covers drawn
    on top of text rows so foreground content is never obscured.
- **Selection**:
  - `RINX_SELECTED`: subtle accent tint (`10%–14%`) for chips, tinted buttons,
    and active filter pills.
  - `RINX_ROW_SELECTED` / `RINX_ROW_SELECTED_HOVER`: deeper accent wash
    (`26%` / `32%`) so the active conversation row stands out at a glance.

### 2.5 Status Pairs, Count Badges & Syntax Palette

- **Status Pairs**: `RINX_{SUCCESS,WARNING,DANGER,INFO}_{FG,BG}` (all ≥ 4.5:1).
- **High-Attention Count Badges** (`UnreadBadge`, `HagencyCountBadge`): use the
  **inverted danger pair** — `RINX_DANGER_FG` as pill fill and `RINX_DANGER_BG`
  as digit text (guarantees ≥ 7:1 contrast in both Light `#991B1B / #FEF2F2`
  and Dark `#FCA5A5 / #401C22` without hardcoded `#FF3B30`).
- **Code & Syntax Highlighting (`RINX_SYNTAX_*`)**: `LightCodeView` and timeline
  code blocks restore a 6-hue semantic ramp (`KEYWORD`, `STRING`, `FUNCTION`,
  `NUMBER`, `TYPE`, `COMMENT`), each ≥ 4.5:1 against `RINX_CODE_BG`. Plain
  unhighlighted views (`PlainCodeView`) explicitly opt into monochrome
  `RINX_CODE_FG`.

---

## 3. Typography Scale (`RINX_FONT_*`)

Ad-hoc point sizes (previously 90 distinct expressions across `8pt..25pt`)
converge onto **7 UI steps + 1 monospace role**, all multiplied by
`RINX_TEXT_SCALE`:

| Token | Formula (Makepad logical `pt`) | Line Spacing | Weight | Canonical Usage |
| :--- | :--- | :--- | :--- | :--- |
| `RINX_FONT_2XS` | `8.5 * RINX_TEXT_SCALE` | `1.20` | Bold / Reg | Count badge digits, micro status tags, compact message timestamps |
| `RINX_FONT_XS` *(alias `RINX_META_SIZE`)* | `9.5 * RINX_TEXT_SCALE` | `1.30` | Regular | Metadata, footnotes, helper captions, tile short labels |
| `RINX_FONT_SM` | `10.5 * RINX_TEXT_SCALE` | `1.35` | Regular | Compact buttons/segments, row subtitles, settings field labels |
| `RINX_FONT_MD` *(alias `RINX_BODY_SIZE`)* | `11.0 * RINX_TEXT_SCALE` | `1.35` | Reg / Bold | **Default UI body**: chat messages, URL cards, list titles, standard inputs & buttons |
| `RINX_FONT_LG` | `13.5 * RINX_TEXT_SCALE` | `1.30` | Bold | Card headings, section titles, modal titles *(authored article body keeps its independent `14pt`/`16pt` reading scale)* |
| `RINX_FONT_XL` *(alias `RINX_TITLE_SIZE`)* | `17.0 * RINX_TEXT_SCALE` | `1.25` | Bold | Page header titles, dashboard KPI metric callouts |
| `RINX_FONT_2XL` | `22.0 * RINX_TEXT_SCALE` | `1.20` | Bold | Top-level workspace hero titles and primary stat callouts |
| `RINX_FONT_MONO` | `10.5 * RINX_TEXT_SCALE` | `1.45` | `font_code` | Code blocks, Matrix IDs, digests, command previews |

> **Compatibility note**: Keeping `RINX_FONT_MD` / `RINX_BODY_SIZE` at `11.0`
> preserves the ADR 0009 native typography regression contract (`[11, 11, 11]`
> at 100%, `[12.65, 12.65, 12.65]` at 115%) while eliminating `11.5pt` / `12pt`
> UI body drift in secondary panels.

---

## 4. Corner Radius, Spacing & Control Density

### 4.1 Corner Radius Ladder (`r = theme.corner_radius`, default `6.0pt`)

Makepad's `Sdf2d.box` draws twice the supplied `border_radius` in visual logical
pixels. All rounded containers and controls derive from `r_sdf = clamp(r * 0.45, 0.0, 5.2)`
(`2.7` SDF default) so desktop controls look structured yet approachable (`~4px–8px`
visual) rather than sharp rectangles or oversized pills, while customer `.octotheme`
files adjusting `shape.surface.radius` (`0..24px`) still restyle the interface proportionally:

- `RINX_RADIUS_NONE` = `0.0` — Hairlines, flush bars
- `RINX_RADIUS_XS` = `r_sdf * 0.75` (`2.025` SDF / `~4pt` visual default) — Inline code, small tags, filter chips, icon buttons
- `RINX_RADIUS_SM` = `r_sdf * 1.0` (`2.7` SDF / `~5.4pt` visual default) — Buttons, text inputs, dropdowns, segment items
- `RINX_RADIUS_MD` = `r_sdf * 1.25` (`3.375` SDF / `~6.8pt` visual default) — Standard cards, list row highlights, code blocks
- `RINX_RADIUS_LG` = `r_sdf * 1.5` (`4.05` SDF / `~8.1pt` visual default) — Grouped list containers, chat bubbles, modals, floating dialog windows
- `RINX_RADIUS_PILL` = `999.0` — Circular avatars, switches, and unread count dots

### 4.2 4pt Spacing Grid (`× RINX_SPACING`)

- `RINX_SPACE_1` = `4 * RINX_SPACING`
- `RINX_SPACE_2` = `8 * RINX_SPACING`
- `RINX_SPACE_3` = `12 * RINX_SPACING`
- `RINX_SPACE_4` = `16 * RINX_SPACING` *(default card padding & page gutter)*
- `RINX_SPACE_5` = `20 * RINX_SPACING` *(panel inset)*
- `RINX_SPACE_6` = `24 * RINX_SPACING` *(wide two-column gutter)*
- `RINX_SPACE_8` = `32 * RINX_SPACING`

### 4.3 Control Heights & Desktop Density

Desktop UI uses the **Desktop Compact (`36pt`)** ladder by default, reserving
`44pt` (`RINX_CTRL_LG` / `RINX_CONTROL_HEIGHT`) for primary hero CTAs, mobile
touch layouts, and explicit accessibility text-scale growth:

- `RINX_CTRL_SM` = `min(RINX_CTRL_MD, max(28.0, 28.0 * RINX_TEXT_SCALE))` — Segmented tabs, filter chips, compact card actions
- `RINX_CTRL_MD` = `min(RINX_CTRL_LG, max(36.0, 36.0 * RINX_TEXT_SCALE))` — **Desktop default** buttons, text inputs, settings dropdowns, modal actions
- `RINX_CTRL_LG` *(alias `RINX_CONTROL_HEIGHT`)* = `max(44.0, 24.0 * RINX_TEXT_SCALE + 20.0)` — Hero CTAs, touch-target forms
- `RINX_ROW_H` = `max(40.0, 40.0 * RINX_TEXT_SCALE)` — Standard desktop list/settings row height
- `RINX_ICON_{XS,SM,MD,LG}` = `12.0 / 16.0 / 20.0 / 24.0`
- `RINX_AVATAR_{SM,MD,LG,XL}` = `28.0 / 38.0 / 48.0 / 72.0`

---

## 5. Guardrails & Enforcement

- `tools/check_theme_literals.py` enforces zero unexplained `#hex` / `vec4(...)`
  interface color literals across `src/`, `crates/owner-dashboard/src`,
  `crates/article-makepad/src`, `apps/article-editor/native`, and
  `apps/*/*.splash` (skipping only scoped `#[cfg(test)]` items and dedicated
  test files).
- `theme-content:` exemptions are restricted to true content/brand identity
  (logos, deterministic user avatar hashes, authored document themes, and fixed
  dark scrims over arbitrary photo/video media). Never annotate ordinary UI
  chrome with `theme-content:`.
