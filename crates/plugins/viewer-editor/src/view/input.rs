use super::*;

/// The text a Copy or Cut event puts on the clipboard.
pub(super) fn copied(doc: &Document, events: &[Event]) -> Option<String> {
    events.iter().any(|e| matches!(e, Event::Copy)).then(|| doc.copy_text())
}

/// Applies a batch of input events to `doc`. Returns what else they asked.
pub(super) fn handle_events(doc: &mut Document, events: &[Event], page: usize, now: Instant) -> Requests {
    let mut requests = Requests::default();
    for event in events {
        match event {
            Event::Text(text) if !text.chars().all(char::is_control) => doc.type_text(text, now),
            Event::Ime(egui::ImeEvent::Commit(text)) => doc.type_text(text, now),
            Event::Paste(text) => doc.paste(text, now),
            Event::Cut => {
                let _ = doc.cut(now);
            }
            Event::Key { key, pressed: true, modifiers, .. } => {
                handle_key(doc, *key, *modifiers, page, now, &mut requests)
            }
            _ => {}
        }
    }
    requests
}

pub(super) fn handle_key(
    doc: &mut Document,
    key: Key,
    m: Modifiers,
    page: usize,
    now: Instant,
    requests: &mut Requests,
) {
    let mac = cfg!(target_os = "macos");
    // Alt on mac, Ctrl elsewhere.
    let word = if mac { m.alt && !m.mac_cmd } else { m.ctrl };
    let line = if mac { m.mac_cmd } else { false };
    let command = m.command;
    match key {
        Key::ArrowLeft | Key::ArrowRight => {
            let right = key == Key::ArrowRight;
            let movement = match (line, word, right) {
                (true, _, false) => Move::LineStart,
                (true, _, true) => Move::LineEnd,
                (_, true, false) => Move::WordLeft,
                (_, true, true) => Move::WordRight,
                (_, _, false) => Move::Left,
                (_, _, true) => Move::Right,
            };
            doc.move_cursors(movement, m.shift);
        }
        Key::ArrowUp | Key::ArrowDown => {
            let down = key == Key::ArrowDown;
            if command && m.alt {
                doc.add_cursor_vertical(down);
            } else if m.alt && m.shift {
                doc.duplicate_lines(down, now);
            } else if m.alt {
                doc.move_lines(down, now);
            } else if line {
                doc.move_cursors(if down { Move::DocEnd } else { Move::DocStart }, m.shift);
            } else {
                doc.move_cursors(Move::Lines(if down { 1 } else { -1 }), m.shift);
            }
        }
        Key::Home => doc.move_cursors(if command { Move::DocStart } else { Move::LineStart }, m.shift),
        Key::End => doc.move_cursors(if command { Move::DocEnd } else { Move::LineEnd }, m.shift),
        Key::PageUp => doc.move_cursors(Move::Lines(-(page as isize)), m.shift),
        Key::PageDown => doc.move_cursors(Move::Lines(page as isize), m.shift),
        Key::Backspace => {
            if line {
                doc.delete_to_line_start(now);
            } else if word {
                doc.delete_word(true, now);
            } else {
                doc.backspace(now);
            }
        }
        Key::Delete => {
            if word {
                doc.delete_word(false, now);
            } else {
                doc.delete_forward(now);
            }
        }
        Key::Enter => doc.newline(now),
        Key::Tab => {
            if m.shift {
                doc.outdent(now);
            } else {
                doc.indent(now);
            }
        }
        Key::Escape => {
            if doc.sels().len() > 1 {
                doc.collapse();
            } else {
                requests.escape = true;
            }
        }
        Key::A if command => doc.select_all(),
        Key::K if command && m.shift => doc.delete_lines(now),
        // Shift is how some layouts (QWERTZ: Shift+7) type the slash.
        Key::Slash if command => requests.comment = true,
        Key::D if command => doc.select_next_occurrence(),
        Key::L if command && m.shift => doc.select_all_occurrences(),
        Key::Z if command && m.shift => {
            doc.redo();
        }
        Key::Z if command => {
            doc.undo();
        }
        Key::Y if command && !mac => {
            doc.redo();
        }
        Key::S if command => requests.save = true,
        Key::F if command && m.alt => requests.replace = true,
        Key::F if command => requests.find = true,
        Key::H if command => requests.replace = true,
        _ => {}
    }
}
