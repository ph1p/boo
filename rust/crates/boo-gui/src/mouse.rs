//! Mouse reporting (xterm modes 1000/1002/1003 with SGR 1006, UTF-8 1005 or
//! X10 encoding) and click counting for word and line selection. Pure.

use alacritty_terminal::term::TermMode;

/// A mouse button as the terminal protocol numbers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
    /// Motion with no button held (mode 1003 only).
    None,
}

impl Button {
    fn code(self) -> u8 {
        match self {
            Button::Left => 0,
            Button::Middle => 1,
            Button::Right => 2,
            Button::None => 3,
            Button::WheelUp => 64,
            Button::WheelDown => 65,
        }
    }

    fn is_wheel(self) -> bool {
        matches!(self, Button::WheelUp | Button::WheelDown)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    Release,
    Motion,
}

/// Modifiers the protocol can carry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MouseMods {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

/// One mouse event at a 0-based viewport cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MouseReport {
    pub button: Button,
    pub action: MouseAction,
    pub col: usize,
    pub row: usize,
    pub mods: MouseMods,
}

/// What the program asked to receive, and how to encode it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MouseProtocol {
    /// 1000: presses, releases and the wheel.
    pub click: bool,
    /// 1002: also motion while a button is held.
    pub drag: bool,
    /// 1003: all motion.
    pub motion: bool,
    /// 1006: `ESC [ < b ; x ; y M/m`.
    pub sgr: bool,
    /// 1005: coordinates as UTF-8 characters.
    pub utf8: bool,
}

impl MouseProtocol {
    pub fn from_mode(mode: TermMode) -> Self {
        MouseProtocol {
            click: mode.contains(TermMode::MOUSE_REPORT_CLICK),
            drag: mode.contains(TermMode::MOUSE_DRAG),
            motion: mode.contains(TermMode::MOUSE_MOTION),
            sgr: mode.contains(TermMode::SGR_MOUSE),
            utf8: mode.contains(TermMode::UTF8_MOUSE),
        }
    }

    /// The program wants mouse events at all.
    pub fn active(&self) -> bool {
        self.click || self.drag || self.motion
    }

    /// Whether `action` is reported; `held` says a button is down during motion.
    pub fn reports(&self, action: MouseAction, held: bool) -> bool {
        match action {
            MouseAction::Press | MouseAction::Release => self.active(),
            MouseAction::Motion => self.motion || (self.drag && held),
        }
    }
}

/// Encodes `report`, or `None` when the encoding cannot express it (X10
/// coordinates past 222, wheel releases).
pub fn encode_mouse(report: MouseReport, protocol: MouseProtocol) -> Option<Vec<u8>> {
    if report.button.is_wheel() && report.action == MouseAction::Release {
        return None;
    }
    let mut code = report.button.code();
    if report.mods.shift {
        code += 4;
    }
    if report.mods.alt {
        code += 8;
    }
    if report.mods.ctrl {
        code += 16;
    }
    if report.action == MouseAction::Motion {
        code += 32;
    }
    let (x, y) = (report.col + 1, report.row + 1);
    if protocol.sgr {
        let end = if report.action == MouseAction::Release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{code};{x};{y}{end}").into_bytes());
    }
    // X10/normal: a release does not say which button was let go.
    if report.action == MouseAction::Release {
        code = (code & !0b11) | 3;
    }
    let mut out = b"\x1b[M".to_vec();
    out.push(32 + code);
    for v in [x, y] {
        if protocol.utf8 {
            let c = char::from_u32(32 + v as u32).filter(|_| v <= 2015)?;
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        } else {
            out.push(u8::try_from(32 + v).ok().filter(|_| v <= 223)?);
        }
    }
    Some(out)
}

/// Counts consecutive presses on one cell: 1 (cell), 2 (word), 3 (line), then 1 again.
#[derive(Clone, Copy, Debug, Default)]
pub struct ClickCounter {
    last: Option<(f64, (usize, usize))>,
    count: u8,
}

/// Longest gap between presses that still counts as a multi-click, in seconds.
pub const MULTI_CLICK: f64 = 0.4;

impl ClickCounter {
    pub fn press(&mut self, time: f64, cell: (usize, usize)) -> u8 {
        let repeat = self.last.is_some_and(|(t, c)| c == cell && time - t <= MULTI_CLICK);
        self.count = if repeat && self.count < 3 { self.count + 1 } else { 1 };
        self.last = Some((time, cell));
        self.count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SGR: MouseProtocol = MouseProtocol { click: true, drag: false, motion: false, sgr: true, utf8: false };
    const X10: MouseProtocol = MouseProtocol { sgr: false, ..SGR };

    fn report(button: Button, action: MouseAction, col: usize, row: usize) -> MouseReport {
        MouseReport { button, action, col, row, mods: MouseMods::default() }
    }

    #[test]
    fn sgr_press_release_and_wheel() {
        let press = report(Button::Left, MouseAction::Press, 0, 0);
        assert_eq!(encode_mouse(press, SGR).unwrap(), b"\x1b[<0;1;1M");
        let release = report(Button::Right, MouseAction::Release, 9, 4);
        assert_eq!(encode_mouse(release, SGR).unwrap(), b"\x1b[<2;10;5m");
        let wheel = report(Button::WheelDown, MouseAction::Press, 2, 3);
        assert_eq!(encode_mouse(wheel, SGR).unwrap(), b"\x1b[<65;3;4M");
        assert_eq!(encode_mouse(report(Button::WheelUp, MouseAction::Release, 0, 0), SGR), None);
        // Large coordinates are fine in SGR.
        assert_eq!(encode_mouse(report(Button::Left, MouseAction::Press, 299, 0), SGR).unwrap(), b"\x1b[<0;300;1M");
    }

    #[test]
    fn sgr_modifiers_and_motion() {
        let mods = MouseMods { shift: true, alt: true, ctrl: true };
        let drag = MouseReport { mods, ..report(Button::Left, MouseAction::Motion, 1, 1) };
        assert_eq!(encode_mouse(drag, SGR).unwrap(), b"\x1b[<60;2;2M");
        let hover = report(Button::None, MouseAction::Motion, 0, 0);
        assert_eq!(encode_mouse(hover, SGR).unwrap(), b"\x1b[<35;1;1M");
    }

    #[test]
    fn x10_encoding() {
        assert_eq!(encode_mouse(report(Button::Left, MouseAction::Press, 0, 0), X10).unwrap(), b"\x1b[M !!");
        assert_eq!(encode_mouse(report(Button::Middle, MouseAction::Release, 1, 2), X10).unwrap(), b"\x1b[M#\"#");
        assert_eq!(encode_mouse(report(Button::WheelUp, MouseAction::Press, 0, 0), X10).unwrap(), b"\x1b[M`!!");
        // 223 is the last column X10 can carry.
        assert!(encode_mouse(report(Button::Left, MouseAction::Press, 222, 0), X10).is_some());
        assert_eq!(encode_mouse(report(Button::Left, MouseAction::Press, 223, 0), X10), None);
        let utf8 = MouseProtocol { utf8: true, ..X10 };
        let wide = encode_mouse(report(Button::Left, MouseAction::Press, 299, 0), utf8).unwrap();
        assert_eq!(wide, [b"\x1b[M ".as_slice(), "\u{14c}".as_bytes(), b"!"].concat());
    }

    #[test]
    fn modes_decide_what_is_reported() {
        let mode = TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE;
        let p = MouseProtocol::from_mode(mode);
        assert!(p.active() && p.sgr && !p.utf8);
        assert!(p.reports(MouseAction::Press, false));
        assert!(!p.reports(MouseAction::Motion, true));
        let drag = MouseProtocol::from_mode(TermMode::MOUSE_DRAG);
        assert!(drag.reports(MouseAction::Motion, true));
        assert!(!drag.reports(MouseAction::Motion, false));
        let any = MouseProtocol::from_mode(TermMode::MOUSE_MOTION);
        assert!(any.reports(MouseAction::Motion, false));
        assert!(!MouseProtocol::from_mode(TermMode::SGR_MOUSE).active());
    }

    #[test]
    fn clicks_count_up_to_three_on_one_cell() {
        let mut c = ClickCounter::default();
        assert_eq!(c.press(0.0, (1, 1)), 1);
        assert_eq!(c.press(0.2, (1, 1)), 2);
        assert_eq!(c.press(0.4, (1, 1)), 3);
        assert_eq!(c.press(0.5, (1, 1)), 1);
        // Too slow, or another cell, starts over.
        assert_eq!(c.press(2.0, (1, 1)), 1);
        assert_eq!(c.press(2.1, (1, 2)), 1);
    }
}
