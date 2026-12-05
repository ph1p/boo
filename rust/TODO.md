# Boo Rust — open work

## Not yet tested in the running app

- [ ] Click through round 4 in a running dev build: titlebar workspaces, several windows, profiles and rules, agent jump, quick terminal hotkey.
- [ ] Click through round 5: Undo Close revives processes, profile font/size/padding/colour/badge, rule action editor, quit prompt across windows, Ask agent menu in the quick terminal, status bar ports/connection/order, workspace drag between row and stack.

## Gaps left after round 4

- [x] Undo Close: bring back the processes of a closed tab.
- [x] Profiles set font family and size, tab colour, badge and padding per tab.
- [x] Settings page to edit rule actions.
- [x] Agent tasks use profiles.
- [x] Ask about unsaved editors when quitting from the last window.
- [x] Unsaved-editor dialog switches to the editor's workspace.
- [x] "Ask agent" pill in the quick terminal.
- [x] Menu on the "Ask agent" pill to pick an agent.
- [x] Status bar: ports and connection items.
- [x] Status bar: reorder items.
- [x] Drag a workspace between the titlebar row and the stack.

## Gaps left after round 5

- [x] Mouse hit-testing (`chrome/input.rs`) uses each pane's own cell size.
- [x] Profile fonts resolve any installed family by name (looked up off the UI thread; the font shows a frame after the lookup ends).
- [x] A revived terminal's `BOO_PANE_ID` follows its tab to the new pane.
- [x] Settings UI for the agents plugin's `taskProfile`.
- [x] Status bar order settings list live plugin items (taken from the previous frame).
- [x] Reorder workspaces inside the titlebar stack (Move Up / Move Down menu, not drag).
- [x] Lists and panels no longer bounce: egui's kinetic coasting and rubber band are off.

## Left open

- [ ] No global font-family setting; only profiles pick a family.
- [ ] Drag to reorder inside the titlebar stack (the stack menu is native).
- [ ] Click through round 6: per-pane mouse hits, named profile fonts, pane ID after revive, task profile select, live status items, stack reorder, scroll feel.
