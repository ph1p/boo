# Boo Styleguide

How Boo's chrome looks and which control to reach for. Boo themes its whole UI
from the terminal theme, so no view should hard-code a colour, a size or use a
stock egui widget that paints with egui's own visuals.

Code lives in `boo-plugin`, so the host and every plugin share it:

| What | Where |
| --- | --- |
| Colour tokens | `Theme` (`crates/boo-plugin/src/theme.rs`), read with `Theme::of(ctx)` |
| Metrics (type, spacing, sizes, radii, motion, icons) | `boo_plugin::style` (`crates/boo-plugin/src/style.rs`) |
| Controls | `style::{Button, Segmented, Switch, Select, Slider}` (`crates/boo-plugin/src/style/`) |
| Panel widgets and dialogs | `boo_plugin::ui` (`crates/boo-plugin/src/ui.rs`, `ui/`) |
| Settings forms | `crates/plugins/windows/src/form.rs` |

## Colour

Read colours from `Theme::of(ui.ctx())` each frame. Never cache a `Theme`
across frames: it does not update when the theme changes.

Base colours are generated from the terminal palette: `text`, `muted`,
`accent`, `background`, `foreground`, `surface`, `backdrop`, `raised`,
`border`, plus the ANSI colours.

Derived tokens. Use these instead of `muted.gamma_multiply(…)`, so the alphas
stay the same across the app:

| Token | Value | Use |
| --- | --- | --- |
| `text_secondary` | muted 70 % | Secondary text |
| `text_tertiary` | muted 50 % | Placeholders, disabled-looking text |
| `separator` | muted 20 % | Hairlines, field borders. Only for draws that cannot overlap themselves |
| `subtle_fill` | muted 6 % | Text-field fill, hovered segment |
| `hover_fill` | muted 10 % | Row hover, idle control fill, segment track |
| `control_fill` | muted 15 % | Hovered control fill |
| `raised` | one OKLab step from the chrome surface (opaque) | Cards, raised segment thumb |
| `accent_selection_fill` | accent 15 % | Selected row |
| `accent_emphasis` | accent 85 % | Pressed/active accent fills |
| `focus_ring` | accent 70 % | Focused field border |
| `success` `warning` `error` `info` | theme | Status only, never decoration |

Muted versus secondary:

- `muted` is a palette colour, not a text colour. Use it for non-text: icon
  tints, glyphs drawn from an icon font, strokes, dots, chevrons and fills.
- Secondary text uses `text_secondary`: labels, captions, detail text, hints
  and dim paths.
- Tertiary or disabled-looking text keeps `text_tertiary`.
- A colour passed to `RichText`, `Type::*.rich`, `painter.text` or a text galley
  is a text colour. Never pass `muted` there.

Rules:

- Do not put a translucent stroke over a translucent fill. The two alphas stack
  into a dark ring. Controls use fill only. Fields are the exception: they draw
  a hairline over the very light `subtle_fill`.
- Text on `accent` is white (`style::on_color` picks it). Everything else uses
  `text`, `text_secondary` or `text_tertiary`.
- Use `warning` for "needs you" states, such as an agent waiting for input.

## Metrics

Pick the nearest step instead of a one-off number. Every value scales with
the interface size (Settings → Appearance), so never multiply by a zoom
yourself.

- **Space** (`style::Space`): 2 · 4 · 6 · 8 · 12 · 16 · 24 (`XXS` to `XXL`).
  Named roles: `ICON_GAP` 6 (icon to label), `CONTENT_INSET` 8 (inside an
  island), `GAP` 8 (between islands), `BAR_GAP` 4 (bar to panes).
- **Radius** (`style::Radius`):
  - `SM` 4: badges, checkboxes, inline code.
  - `CONTROL` 7: buttons, inputs, pills, hover fills, selected rows.
  - `INNER` 8: nested islands and cards.
  - `ISLAND` 10: islands, groups, dialogs.
- **Size** (`style::Size`):
  - `CONTROL_SM` 24, `CONTROL` 28, `CONTROL_LG` 32: control heights, so one
    row lines up. `ICON_BUTTON` 28, `CLOSE` 18.
  - `ROW` 28, `TREE_ROW` 26, `ROW_TWO_LINE` 40: list rows.
  - `TAB` 32, `TOOLBAR` 40.
  - Sidebar: `SIDEBAR_DEFAULT` 260, `SIDEBAR_MIN` 200, `SIDEBAR_MAX` 480,
    snaps shut under `SIDEBAR_SNAP` 160. `RESIZE_HANDLE` 6.
  - Lines: `HAIRLINE` 1, `FOCUS_RING` 1.5, `ACTIVE_RING` 2, `DROP_LINE` 2.
- **Type** (`style::Type`):
  - `Caption` 11 and `CaptionStrong` 11 semibold: help and detail text.
  - `Section` 11 semibold: section titles.
  - `Body` 13 and `BodyStrong` 13 semibold: content text.
  - `Control` 13 and `ControlStrong` 13 semibold: button and field labels.
  - `Headline` 15 semibold, `Title` 17 semibold, `Display` 26 bold.
  - `MonoCaption` 11 and `MonoBody` 13: paths, branches, code.
- **Motion** (`style::Motion`): durations in seconds, such as `SIDEBAR` 0.18
  and `CHEVRON` 0.12. Reduce Motion makes every change jump.
- **Icons**: `style::Icon` with `IconSize`, painted by `paint_icon`. Never
  draw a glyph from a font by hand.
- Sidebar content follows the user's sidebar font, and the editor the code
  font. Both come in through the `Type` roles; do not pick a family yourself.

## Controls

| Need | Use | Notes |
| --- | --- | --- |
| Action | `Button::primary / secondary / plain / destructive(label)` | `Primary` is accent, one per view. `Plain` has no fill until hovered. `.size(ButtonSize::Sm / Md / Lg)` gives 24 / 28 / 32. `.shortcut(…)` shows a key hint; `submit_hint` is ⌘↵ or Ctrl+↵ |
| Icon-only action | `Button::icon_only(icon)` or `ui.icon_button(…)` (`UiExt`) | Always pass a `.tooltip(…)` |
| Text input | `ui::text_field` (one line), `ui::text_area` | `subtle_fill` fill, separator hairline, `focus_ring` when focused |
| Search a list | `ui::search` | |
| 2–4 short exclusive options | `Segmented::new(&mut value)` | The selected option sits on a `raised` thumb. Do not use it for options that can grow |
| Longer or dynamic list | `Select::new(id, &mut value)` | A pop-up button with a menu. Pass a placeholder for values outside the options |
| On/off setting | `Switch::new(&mut on)` | Takes effect immediately |
| Bounded number | `Slider::new(&mut value, range)` | `.step(…)` snaps it |

Do not use egui's `Button`, `ComboBox`, `Checkbox` or `Slider` in Boo chrome:
they paint with egui's visuals, not the theme.

## Sidebar patterns

- **Panel header** (`ui::Header`): every sidebar panel opens with one,
  `Size::ROW` high. The title names the panel ("Files", "Git"), an optional
  context line says what it shows now, and up to four icon actions sit on the
  right (more go behind a "More" menu). Draw it in `Plugin::sidebar_header`,
  so it stays pinned while the body scrolls. Its doc comment holds the rules.
- **Section title** (`ui::section`): `Section` type in `text_secondary`.
- **List header** (like the Agents crew header):
  - A muted `Caption` summary sits on the left. Example: "3 running · 1 needs
    you", with the attention part in `warning`.
  - An icon button with the primary action sits on the right.
  - Show it only when the list has items.
- **Empty state** (`ui::EmptyState`): a centred icon, a title and one
  sentence of help, then a large primary button. The large button appears
  only here. Once items exist, the action moves to the list header's "+".
  Use `EmptyState::loading` while waiting and `.error()` for failures, so
  loading, empty and failed screens share one layout. Use `.inline()` inside
  one section of a longer panel. A one-line note inside a list stays
  `ui::empty`.
- **Stable order**: never reorder a list because focus or the active workspace
  changed. Group by a stable key, such as workspace-bar order, and mark the
  active group instead of moving it.

## Workspace strip

The title bar's workspace switcher in the Rust app
(`crates/boo-gui/src/chrome/workspace_row.rs`). The status glyphs live
in `chrome/agent_status.rs` and are shared with the sidebar, the rail and
the quick switcher.

- **Anatomy**, left to right:
  1. Pinned pills.
  2. The top level, in the list's order: loose workspaces and group trays
     interleave freely (workspace, group, group, workspace). Only the four
     most recent loose workspaces (`RECENTS`) show, each at its own place.
  4. "N more", which opens the overflow popover.
  5. On the right end: the jump button (search icon plus a `⌘P` chip) and "+".
- **Pill**: 28 (`control`) high with a 6 left and 10 right pad. A 16 status
  glyph sits 6 before the name. Names stop at 160 and pills sit 4 apart.
  - The active pill has a `control`-radius fill and `BodyStrong` text. It
    also carries its branch as a 20 high `MonoCaption` chip in `text_faint`,
    capped at 140.
  - Inactive pills show plain text and get the fill only on hover.
- **Groups**: a 32 high tray with a 2 pad holds the group's members. Its
  head has a 14 chevron, the name, and a 16 high count when collapsed. The
  tray is tinted with the group colour. A 1×16 separator divides the loose
  pills from the trays.
- **Agent status**: five states, ordered by urgency. A group, or the hidden
  set behind "N more", shows its most urgent member.

  | State | Glyph | Colour | Light |
  | --- | --- | --- | --- |
  | Needs input | dot; its halo pulses twice when the state starts | `warning` | #a8640a |
  | Error | cross | `error` | #b8382c |
  | Running | spinning quarter ring on a 25% track | `info` | #2b5fb8 |
  | Done | check | `success` | #1c7656 |
  | Idle | small ring, in the workspace colour or muted at 50% | `text_muted` | — |

  Only Needs input and Error ask for the user. Needs input, Error and Done
  put a 10 badge on "N more" and on rail tiles; Running and Idle never
  badge. Reduce Motion stops the spin and the halo.
- **Overflow**: when space runs short, `fit` gives way in a fixed order:
  1. Recents drop, oldest first. The active workspace never drops.
  2. Groups collapse.
  3. Collapsed groups without the active workspace move into "N more".
  4. The jump button drops its shortcut chip.

  Pinned pills always show.
- **Overflow popover**: 320 wide on a `floating` card, with a search field
  on top. The list is sectioned and caps at 440 high, with a 32 footer. It
  drops in by 4 over 180 ms.
- **Motion**: switching to a workspace that is not in the strip runs two
  waves, both eased out:
  1. The oldest recent collapses over 150 ms. It fades and drifts 12 to the
     right, clipped so it never covers "N more".
  2. The new workspace deals in from −8 over 180 ms. Recents that stay slide
     from their old x at the same time.

  Each newcomer starts `90 + 30·i` ms after the switch. The active fill fades
  over 100 ms and a group chevron turns over 120 ms. With Reduce Motion,
  every change jumps.
- **Drag**: pills and group heads drag; a head carries its whole group. A
  ghost follows the pointer and the origin keeps a hollow slot.
  - A 20 high accent drop line marks an insertion between items.
  - A drop on a group head, or between two of its members, joins the group:
    its tray gets a 15% accent wash with a `focus_border` ring. A drop at a
    tray's outer edge stays outside the group.
  - A drop on the middle half of a pill stacks onto it, shown as a ring.
  - A dragged group lands only between top-level items.
- **Rename**: a double click on a pill, or Rename… in a group head's
  menu, swaps the name for a text field. A click on a group head folds or
  unfolds it at once: it waits for no second click. Return or a click outside commits, Escape cancels, and a
  blank or unchanged name changes nothing. The sidebar and the rail do the
  same; the rail's field floats beside it on a `floating` card.
- **Shortcuts**: ⌘1–⌘9 follow the strip's visible order (`strip_target`,
  `strip_digit`), so the digit always matches what is on screen.
- **Quick switcher** (⌘P), in search mode, puts workspaces into sections in
  this order:
  1. Needs Attention: everything that asks for the user, except the active
     workspace.
  2. Recent: up to five, in most-recently-used order.
  3. One section per group.
  4. Other Workspaces.

  The order is kept in memory only. Cycle mode is a flat MRU list.
- **Sidebar and rail**: the sidebar row draws the same status glyph, with
  its branch in `MonoCaption` / `text_faint`. A rail tile shows a corner
  badge dot ringed in `window` when its status badges.
- **Rail groups**: the rail keeps the same top-level order. A group is a
  tray, tinted with the group colour at 15% (or `hover`), behind a folder
  tile and its members. A collapsed group shows only its active member, and
  its folder badges for the members it hides. Drag and drop follow the
  strip, with a horizontal drop line.

## Settings patterns

- Pages are data: `settings_model` lists each page's `Group`s (a title and
  its fields), and `settings_window` draws them with `form.rs`.
- A group is a rounded island (`Radius::ISLAND`) with hairline separators
  between rows. A row has its label on the left and the control on the right,
  with a reset button and a modified dot when the value differs from the
  default. Fields that need a restart show a "Restart" pill.
- Put help under the row with `.help(…)`: `Caption` in `text_secondary`. Keep
  it to one or two sentences.
- To check pages visually, run
  `BOO_SNAPSHOT_DIR=/some/dir cargo test -p boo-gui settings_snapshots -- --ignored`.
  It writes one PNG per shot and needs a GPU.

## Dialog patterns

A small modal that edits one thing: Rename, New Group, Save as Recipe. In
the Rust app it is `boo_plugin::ui::Dialog`
(`crates/boo-plugin/src/ui/dialog.rs`); its doc comment holds the same
rules. Confirmations with no input (close workspace, discard changes) use
`Dialog::alert` with an icon and a message. A modal without the title head
and button footer (the keyboard shortcut sheet) uses `boo_plugin::ui::sheet`,
the same card and scrim. `clippy.toml` bans a raw `egui::Modal::new`, so no
modal falls back to egui's default look.

- **Card**: `raised` fill on a dimmed backdrop, `card` radius (10), a
  `separator` hairline and a soft shadow. Content is inset 16 (`xl`) on every
  side, 300 wide.
- **Title**: title type (17 semibold), naming the verb or the thing edited
  ("Edit Workspace"). An optional `caption` subtitle in `textSecondary` says
  what it applies to.
- **Fields**: each field has a `caption` label in `textSecondary`, 4 (`xs`)
  above it. Fields are 12 (`lg`) apart.
  - Text input is `ui::text_field`: a `control` (28) high field with the
    current value as its placeholder.
  - Colours are a row of `ui::swatches`, 24 each and 4 apart. "No colour" is a
    hollow dot with a slash, not a dark fill. The selection is a 2 pt `text`
    ring and hover a `separator` ring.
- **Footer**: 16 (`xl`) under the last field, right-aligned. Cancel
  (secondary) comes first. The primary action sits rightmost, both large.
  - The primary label is a verb: "Save", or "Create" for something new.
  - The primary action is disabled while the input is invalid. Enter confirms
    it; Escape and a click outside cancel.

## Shared panel widgets

Plugins build panels from `boo_plugin::ui`; none draws its own copy of these.

- **`loading`**: a small spinner and a muted `body` line, for a load in
  flight.
- **`card`**: a full-width block, `surface` fill, `border` hairline, `control`
  radius (7), 8 (`md`) inner margin. **`notice`** is a card with a title
  (`body` semibold), a muted body and an optional secondary button.
- **`error_card`**: error colour at 12% fill and 40% hairline, `inner` radius
  (8), a circle-alert icon, wrapped text and an optional dismiss button. For a
  failure that stays on screen; a one-line failure is `error`.
- **`row_with_trailing`**: a `tree_row` with a 28 wide right slot for a
  widget such as a run button. **`two_line_row`**: 40 high, name over a muted
  mono `caption` line.
- **`fill_remaining`**: the rest of the visible height under a list, so a
  click on empty space can deselect. Never allocate `available_size` there.
- Tokens: `Size::SPARKLINE` 28, `Size::BAR` 6, `Size::CHART_STROKE` 1.5,
  `Size::HAIRLINE` 1, `Size::ROW_TWO_LINE` 40.
