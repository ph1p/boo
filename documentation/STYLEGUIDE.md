# Boo Styleguide

How Boo's chrome looks and which control to reach for. Boo themes its whole UI
from the terminal theme, so no view should hard-code a colour or use a stock
AppKit/SwiftUI control that paints with the system accent.

Code lives in three places:

| What | Where |
| --- | --- |
| Colour tokens | `TerminalTheme` (`Boo/Models/Theme.swift`), mirrored for SwiftUI by `Tokens` (`Boo/Views/Settings/SettingsTokens.swift`) |
| Metrics (spacing, radii, heights, type) | `BooStyle` (`Boo/Views/BooStyle.swift`) |
| Controls | `Boo/Views/ThemedControls.swift`, `Boo/Views/ThemedPickers.swift` |

## Colour

Read colours from `@Environment(\.tokens) private var t`. Never read
`Tokens.current` from a leaf view's `body`, because it does not update when the
theme changes. In AppKit, use the `TerminalTheme` property with the same name.

Base colours are generated from the terminal palette: `text` (textPrimary),
`muted` (textMuted), `accent`, `bg` (surfaceChrome), `backdrop`
(surfaceBackdrop), `raised` (surfaceRaised), `border` (borderChrome), `termBg`
and `fg`.

Derived tokens. Use these instead of `muted.opacity(…)`, so the alphas stay the
same across the app:

| Token | Value | Use |
| --- | --- | --- |
| `textSecondary` | muted 70 % | Secondary text, glyphs |
| `textTertiary` | muted 50 % | Placeholders, idle icons |
| `separator` | muted 20 % | Hairlines, field borders. Only for draws that cannot overlap themselves |
| `subtleFill` | muted 6 % | Text-field fill, hovered segment |
| `hoverFill` | muted 10 % | Row hover, idle control fill, segment track |
| `controlFill` | muted 15 % | Hovered control fill |
| `raised` | surfaceRaised: one OKLab step from `bg` (opaque) | Cards, raised segment thumb |
| `accentSelectionFill` | accent 15 % | Selected row |
| `accentEmphasis` | accent 85 % | Pressed/active accent fills |
| `focusRing` | accent 70 % | Focused field border |
| `success` `warning` `error` `info` | theme | Status only, never decoration |

Muted versus secondary (also in the Rust port, `Theme` in `boo-plugin`):

- `muted` is a palette colour, not a text colour. Use it for non-text: icon
  tints, glyphs drawn from an icon font, strokes, dots, chevrons and fills.
- Secondary text uses `textSecondary` (`theme.text_secondary`): labels,
  captions, detail text, hints and dim paths.
- Tertiary or disabled-looking text keeps `textTertiary`.
- A colour passed to `RichText`, `Type::*.rich`, `painter.text` or a text galley
  is a text colour. Never pass `muted` there.

Rules:

- Do not put a translucent stroke over a translucent fill. The two alphas stack
  into a dark ring. Controls use fill only. Fields are the exception: they draw
  a hairline over the very light `subtleFill`.
- Text on `accent` is white. Everything else uses `text`, `textSecondary` or
  `textTertiary`.
- Use `warning` for "needs you" states, such as an agent waiting for input.

## Metrics

Pick the nearest step instead of a one-off number.

- **Space** (`BooStyle.Space`): 2 · 4 · 6 · 8 · 12 · 16 · 24 (`xxs` to `xxl`).
- **Radius** (`BooStyle.Radius`, always `.continuous`):
  - `tiny` 3.5: checkboxes and badges.
  - `control` 6: buttons, fields and pickers.
  - `large` 8: large calls to action.
  - `card` 10: cards and inline forms.
- **Height** (`BooStyle.Height`):
  - `control` 24 for buttons, fields and pickers, so one row lines up.
  - `large` 32 for full-width calls to action.
- **Type** (`BooStyle.Font`):
  - `body` 12: field text.
  - `control` 11 medium: button and picker labels.
  - `caption` 11: help text.
  - `sectionTitle` 11 semibold.
- Sidebar content follows the user's sidebar font. In the sidebar, use
  `fontScale.font(.xs / .sm / .base)` instead of `BooStyle.Font`.

## Controls

| Need | Use | Notes |
| --- | --- | --- |
| Action | `.buttonStyle(.themed(variant, size:))` | Variants: `.primary` (accent, one per view), `.secondary` (default), `.subtle` (toolbar-like), `.destructive`. Sizes: `.small` (24pt) and `.large` (32pt, full width) |
| Icon-only action | `SidebarIconButton` (sidebar) / `IconButton` (settings) | Always pass `help:` |
| Text input | `SettingTextField` / `.themedFieldChrome(focused:)` | `subtleFill` fill, separator hairline, `focusRing` and an accent halo when focused |
| 2–4 short exclusive options | `ThemedSegmentedPicker` | The selected option sits on a `raised` thumb. Do not use it for options that can grow |
| Longer or dynamic list | `ThemedMenuPicker` | Opens a native `NSMenu`. Use `itemFont:` to show font faces and `width:` for a fixed width |
| Font family / size | `FontChooser` / `FontSizePicker` | Built on `ThemedMenuPicker` |
| On/off setting | `.toggleStyle(.themedSwitch)` (via `ToggleRow`) | Takes effect immediately |
| Option inside a sentence or form | `.toggleStyle(.themedCheckbox)` | For example "Shorten pauses" next to a value |
| Bounded number | `ThemedStepper(value:in:step:format:)` | `format` renders the unit ("30 days", "Forever") |

Do not use `.pickerStyle(.segmented/.menu)`, `NSPopUpButton`, `Stepper` or
`.toggleStyle(.switch)` in Boo chrome. System alerts are fine as they are,
for example the `TextField` inside an `.alert`.

## Sidebar patterns

- **Section header** (`SidebarSectionHeaderView`, AppKit): an uppercase title
  with a count, collapsible.
- **Section separator**: `SidebarLayout.separatorHeight` (9pt) is a band with a
  centred 1pt `separator` hairline. This gives both headers room to breathe. The
  drag handle centres on the same line.
- **List header** (like `FileTreeNavigationBar` or the Agents crew header):
  - A muted `.xs` summary sits on the left. Example: "3 running · 1 needs you",
    with the attention part in `warning`.
  - A `SidebarIconButton` with the primary action sits on the right.
  - Show it only when the list has items.
- **Empty state**: a centred icon, a title and one sentence of help, then a
  `.themed(.primary, size: .large)` button. The large button appears only here.
  Once items exist, the action moves to the list header's "+".
- **Stable order**: never reorder a list because focus or the active workspace
  changed. Group by a stable key, such as workspace-bar order, and mark the
  active group instead of moving it.

## Workspace strip

The title bar's workspace switcher in the Rust app
(`rust/crates/boo-gui/src/chrome/workspace_row.rs`). The status glyphs live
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

- Build a page as `SettingsPage`, then `Section(title:footer:)` cards, then a
  `SettingRow` (label left, control trailing) or a `SettingStack` (control
  below the label, for wide controls).
- `Tokens.labelWidth` is 112, `rowSpacing` is 10 and `sectionPadding` is 12.
- Put help under the row as `caption` in `textSecondary`. Keep it to one or
  two sentences.
- To check pages visually, run
  `BOO_SNAPSHOT_DIR=/some/dir swift test --filter SettingsSnapshotTests`. It
  writes one PNG per page.

## Dialog patterns

A small modal that edits one thing: Rename, New Group, Save as Recipe. In
the Rust app it is `boo_plugin::ui::Dialog`
(`rust/crates/boo-plugin/src/ui/dialog.rs`); its doc comment holds the same
rules. Confirmations with no input (close workspace, discard changes) stay
native alerts.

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
