use super::*;

/// The foreground process worth a segment: not a shell at its prompt, not
/// the connection of a remote session.
pub(super) fn shown_process(process: &str) -> Option<&str> {
    let name = process.trim();
    let base = name.rsplit('/').next().unwrap_or(name).trim_start_matches('-');
    (!base.is_empty() && !QUIET.contains(&base)).then_some(base)
}

/// `cwd` with the home folder written `~`.
pub(super) fn display_path(cwd: &str, home: &str) -> String {
    let home = home.trim_end_matches('/');
    if home.is_empty() {
        return cwd.to_string();
    }
    if cwd == home {
        return "~".into();
    }
    match cwd.strip_prefix(home) {
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => cwd.to_string(),
    }
}

/// The Status Bar settings the bar's own segments follow.
pub(super) struct Look {
    /// Order and visibility of every segment.
    pub(super) layout: Layout,
    pub(super) path_style: StatusBarPathStyle,
    pub(super) clock: StatusBarClockFormat,
    pub(super) separators: bool,
}

impl Look {
    pub(super) fn from_settings<S: boo_core::settings::SettingsStore>(s: &boo_core::settings::AppSettings<S>) -> Self {
        Self {
            layout: s.status_bar_layout(),
            path_style: s.status_bar_path_style(),
            clock: s.status_bar_clock_format(),
            separators: s.status_bar_separators(),
        }
    }
}

/// The folder as Settings › Status Bar › Path shows it: whole, its last
/// component, or fish-style with every component but the last cut to one
/// character (two after a dot, so `.config` stays readable).
pub(super) fn styled_path(path: &str, style: StatusBarPathStyle) -> String {
    match style {
        StatusBarPathStyle::Abbreviated => path.to_string(),
        StatusBarPathStyle::LastComponent => {
            if path == "~" || path == "/" || path.is_empty() {
                return path.to_string();
            }
            path.trim_end_matches('/').rsplit('/').next().unwrap_or(path).to_string()
        }
        StatusBarPathStyle::Compact => {
            let mut parts: Vec<String> = path.split('/').map(str::to_string).collect();
            let last = parts.len().saturating_sub(1);
            for part in parts.iter_mut().take(last) {
                if part.is_empty() || part == "~" {
                    continue;
                }
                let keep = if part.starts_with('.') { 2 } else { 1 };
                *part = part.chars().take(keep).collect();
            }
            parts.join("/")
        }
    }
}

/// The clock at `local` (seconds since the epoch, in local time), in the
/// chosen format: `14:05`, `14:05:09`, `2:05 PM` or `Fri 30 14:05`.
pub(super) fn clock_text(format: StatusBarClockFormat, local: i64) -> String {
    let days = local.div_euclid(86_400);
    let secs = local.rem_euclid(86_400);
    let (hour, minute, second) = (secs / 3600, secs % 3600 / 60, secs % 60);
    match format {
        StatusBarClockFormat::HoursMinutes => format!("{hour:02}:{minute:02}"),
        StatusBarClockFormat::HoursMinutesSeconds => format!("{hour:02}:{minute:02}:{second:02}"),
        StatusBarClockFormat::TwelveHour => {
            let half = if hour < 12 { "AM" } else { "PM" };
            let twelve = if hour % 12 == 0 { 12 } else { hour % 12 };
            format!("{twelve}:{minute:02} {half}")
        }
        StatusBarClockFormat::DateTime => {
            // 1970-01-01 was a Thursday.
            const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
            let weekday = WEEKDAYS[days.rem_euclid(7) as usize];
            format!("{weekday} {} {hour:02}:{minute:02}", day_of_month(days))
        }
    }
}

/// The day of the month of `days` since 1970-01-01 (Howard Hinnant's
/// civil_from_days).
fn day_of_month(days: i64) -> i64 {
    let z = days + 719_468;
    let doe = z - z.div_euclid(146_097) * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    doy - (153 * mp + 2) / 5 + 1
}

/// How long until the clock shows something new: the next second, or the
/// next minute when it shows no seconds.
pub(super) fn until_tick(format: StatusBarClockFormat, millis: u32, local: i64) -> Duration {
    let ms = if format.shows_seconds() {
        1000 - u64::from(millis)
    } else {
        (60 - local.rem_euclid(60) as u64) * 1000 - u64::from(millis)
    };
    Duration::from_millis(ms.max(1))
}

/// `2 panes • 3 tabs`, as Swift writes it; the tabs only past one.
pub(super) fn pane_info_text(panes: usize, tabs: usize) -> String {
    let mut text = format!("{panes} pane{}", if panes == 1 { "" } else { "s" });
    if tabs > 1 {
        text.push_str(&format!(" \u{2022} {tabs} tabs"));
    }
    text
}

/// `text` cut to `keep` characters with `…` in the middle, keeping more of
/// the end (the folder you are in) than of the start.
pub(super) fn truncate_middle(text: &str, keep: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= keep {
        return text.to_string();
    }
    if keep <= 1 {
        return "…".into();
    }
    let room = keep - 1;
    let head = room / 3;
    let tail = room - head;
    let mut out: String = chars[..head].iter().collect();
    out.push('…');
    out.extend(&chars[chars.len() - tail..]);
    out
}

/// How wide each left chip's text may be in `room` points, from its
/// `natural` width: the chips other than the folder (`path`) shrink first,
/// evenly from the widest, to [`MIN_OTHER`]; then the folder, to
/// [`MIN_PATH`]. What still does not fit drops off the end.
pub(super) fn fit_left(natural: &[f32], path: Option<usize>, room: f32) -> Vec<f32> {
    let mut texts = natural.to_vec();
    let excess = |texts: &[f32]| texts.iter().sum::<f32>() - room;
    if excess(&texts) <= 0.0 {
        return texts;
    }
    let others: Vec<usize> = (0..texts.len()).filter(|&at| Some(at) != path).collect();
    let widths: Vec<f32> = others.iter().map(|&at| texts[at]).collect();
    let target = (widths.iter().sum::<f32>() - excess(&texts)).max(0.0);
    let cap = crate::chrome::tab_bar::shared_cap(&widths, target).max(MIN_OTHER);
    for &at in &others {
        texts[at] = texts[at].min(cap);
    }
    if let Some(at) = path {
        let over = excess(&texts);
        if over > 0.0 {
            texts[at] = (texts[at] - over).max(MIN_PATH.min(natural[at]));
        }
    }
    texts
}

/// The longest prefix of `text`, ending in an ellipsis, that fits `width`.
pub(super) fn fit_end(painter: &egui::Painter, text: &str, font: &egui::FontId, width: f32) -> String {
    let measure = |s: &str| painter.layout_no_wrap(s.to_string(), font.clone(), Color32::WHITE).size().x;
    let chars: Vec<char> = text.chars().collect();
    let cut = |keep: usize| -> String {
        let mut out: String = chars[..keep].iter().collect::<String>().trim_end().to_string();
        out.push('…');
        out
    };
    let (mut low, mut high) = (0, chars.len());
    while low < high {
        let mid = (low + high).div_ceil(2);
        if measure(&cut(mid)) <= width {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    if low == chars.len() {
        text.to_string()
    } else {
        cut(low)
    }
}

/// The longest middle-truncation of `text` that fits `width`.
pub(super) fn fit_middle(painter: &egui::Painter, text: &str, font: &egui::FontId, width: f32) -> String {
    let measure = |s: &str| painter.layout_no_wrap(s.to_string(), font.clone(), Color32::WHITE).size().x;
    let (mut low, mut high) = (1, text.chars().count());
    while low < high {
        let mid = (low + high).div_ceil(2);
        if measure(&truncate_middle(text, mid)) <= width {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    truncate_middle(text, low)
}
