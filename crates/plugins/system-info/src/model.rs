//! Pure part of the plugin: one raw reading ([`Reading`]), the state folded
//! from readings ([`Stats`]), the text parsers for Linux `/proc` and macOS
//! `pmset`, and the display formatting. No I/O here.

use std::collections::VecDeque;

/// Seconds between two samples.
pub const SAMPLE_INTERVAL: f64 = 2.0;
/// Samples kept for the graphs.
pub const HISTORY_LENGTH: usize = 60;
/// Two readings closer than this are too few CPU ticks apart to be a rate.
pub const MINIMUM_GAP: f64 = 1.0;

const GIB: f64 = 1_073_741_824.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Battery {
    /// 0.0-1.0
    pub level: f64,
    pub charging: bool,
    pub plugged_in: bool,
}

impl Battery {
    pub fn percent(&self) -> i64 {
        (self.level.clamp(0.0, 1.0) * 100.0).round() as i64
    }

    pub fn state_label(&self) -> &'static str {
        if self.charging {
            "Charging"
        } else if self.plugged_in {
            "Plugged in"
        } else {
            "On battery"
        }
    }
}

/// CPU tick counters summed over all cores.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ticks {
    pub busy: u64,
    pub total: u64,
}

/// One raw reading of every counter, taken on a poll thread.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    /// Seconds on a monotonic clock, for rates.
    pub at: f64,
    pub ticks: Option<Ticks>,
    pub memory_used: u64,
    pub memory_total: u64,
    pub disk_free: u64,
    pub disk_total: u64,
    pub load: f64,
    pub uptime: f64,
    pub net_in: u64,
    pub net_out: u64,
    pub battery: Option<Battery>,
}

/// What the panel and the status bar show, plus the graph history.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stats {
    pub cpu: f64,
    pub memory: f64,
    pub memory_used_gb: f64,
    pub memory_total_gb: f64,
    pub disk: f64,
    pub disk_free_gb: f64,
    pub load: f64,
    pub uptime: f64,
    pub battery: Option<Battery>,
    pub rate_in: u64,
    pub rate_out: u64,
    /// Oldest first, at most [`HISTORY_LENGTH`].
    pub cpu_history: VecDeque<f64>,
    pub memory_history: VecDeque<f64>,
    pub in_history: VecDeque<f64>,
    pub out_history: VecDeque<f64>,
    previous: Option<Reading>,
    samples: usize,
}

fn push(history: &mut VecDeque<f64>, value: f64) {
    history.push_back(value);
    while history.len() > HISTORY_LENGTH {
        history.pop_front();
    }
}

fn rate(old: u64, new: u64, elapsed: f64) -> u64 {
    if new < old || elapsed <= 0.0 {
        return 0;
    }
    let per_second = (new - old) as f64 / elapsed;
    if per_second.is_finite() && per_second < u64::MAX as f64 {
        per_second as u64
    } else {
        0
    }
}

impl Stats {
    /// Readings folded so far.
    pub fn samples(&self) -> usize {
        self.samples
    }

    /// Folds in `reading`. Returns false when it came too soon after the
    /// last one and was ignored.
    pub fn ingest(&mut self, reading: Reading) -> bool {
        let elapsed = self.previous.as_ref().map(|p| reading.at - p.at);
        if elapsed.is_some_and(|e| (0.0..MINIMUM_GAP).contains(&e)) {
            return false;
        }
        // A gap (panel or app hidden) would draw as a straight line: start over.
        if elapsed.is_some_and(|e| e > SAMPLE_INTERVAL * 3.0) {
            self.cpu_history.clear();
            self.memory_history.clear();
            self.in_history.clear();
            self.out_history.clear();
        }

        self.memory_total_gb = reading.memory_total as f64 / GIB;
        self.memory_used_gb = reading.memory_used as f64 / GIB;
        self.memory = if reading.memory_total > 0 {
            (reading.memory_used as f64 / reading.memory_total as f64).min(1.0)
        } else {
            0.0
        };
        if reading.disk_total > 0 {
            self.disk = 1.0 - reading.disk_free as f64 / reading.disk_total as f64;
            self.disk_free_gb = reading.disk_free as f64 / GIB;
        } else {
            (self.disk, self.disk_free_gb) = (0.0, 0.0);
        }
        self.load = reading.load;
        self.uptime = reading.uptime;
        self.battery = reading.battery;
        self.cpu = cpu_usage(self.previous.as_ref().and_then(|p| p.ticks), reading.ticks, self.cpu);
        match (&self.previous, elapsed) {
            (Some(p), Some(e)) if e > 0.0 => {
                self.rate_in = rate(p.net_in, reading.net_in, e);
                self.rate_out = rate(p.net_out, reading.net_out, e);
            }
            _ => (self.rate_in, self.rate_out) = (0, 0),
        }

        push(&mut self.cpu_history, self.cpu);
        push(&mut self.memory_history, self.memory);
        push(&mut self.in_history, self.rate_in as f64);
        push(&mut self.out_history, self.rate_out as f64);
        self.previous = Some(reading);
        self.samples += 1;
        true
    }
}

/// Usage between two tick readings. The first reading has no interval and
/// reports the average since boot; counters that wrapped or did not advance
/// keep `fallback`.
pub fn cpu_usage(previous: Option<Ticks>, current: Option<Ticks>, fallback: f64) -> f64 {
    let Some(now) = current else { return fallback };
    match previous {
        None if now.total > 0 => now.busy as f64 / now.total as f64,
        None => 0.0,
        Some(p) if now.total > p.total && now.busy >= p.busy => {
            ((now.busy - p.busy) as f64 / (now.total - p.total) as f64).min(1.0)
        }
        Some(_) => fallback,
    }
}

/// The `cpu` line of `/proc/stat`: busy = user + nice + system + irq +
/// softirq + steal, total = busy + idle + iowait.
pub fn parse_proc_stat(text: &str) -> Option<Ticks> {
    let line = text.lines().find(|l| l.starts_with("cpu "))?;
    let fields: Vec<u64> = line.split_whitespace().skip(1).filter_map(|f| f.parse().ok()).collect();
    if fields.len() < 4 {
        return None;
    }
    let get = |i: usize| fields.get(i).copied().unwrap_or(0);
    let idle = get(3) + get(4);
    let busy = get(0) + get(1) + get(2) + get(5) + get(6) + get(7);
    Some(Ticks { busy, total: busy + idle })
}

/// `(used, total)` bytes from `/proc/meminfo`: used = total - available.
pub fn parse_meminfo(text: &str) -> Option<(u64, u64)> {
    let field = |name: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix(':'))
            .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
            .map(|kb| kb * 1024)
    };
    let total = field("MemTotal")?;
    let available = field("MemAvailable").or_else(|| Some(field("MemFree")? + field("Cached").unwrap_or(0)))?;
    Some((total.saturating_sub(available), total))
}

/// The first number of `/proc/loadavg` or `/proc/uptime`.
pub fn first_number(text: &str) -> Option<f64> {
    text.split_whitespace().next()?.parse().ok()
}

/// Received and sent bytes over every interface of `/proc/net/dev` but `lo`.
pub fn parse_net_dev(text: &str) -> (u64, u64) {
    let mut totals = (0, 0);
    for line in text.lines() {
        let Some((name, data)) = line.split_once(':') else { continue };
        if name.trim() == "lo" {
            continue;
        }
        let fields: Vec<u64> = data.split_whitespace().filter_map(|f| f.parse().ok()).collect();
        if fields.len() >= 9 {
            totals.0 += fields[0];
            totals.1 += fields[8];
        }
    }
    totals
}

/// A battery from `/sys/class/power_supply/BAT*/capacity` and `status`.
pub fn linux_battery(capacity: &str, status: &str) -> Option<Battery> {
    let percent: f64 = capacity.trim().parse().ok()?;
    let status = status.trim();
    Some(Battery {
        level: percent / 100.0,
        charging: status == "Charging",
        plugged_in: matches!(status, "Charging" | "Full" | "Not charging"),
    })
}

/// The CPU counters of Windows' `GetSystemTimes`: its kernel time holds the
/// idle time too.
pub fn windows_ticks(idle: u64, kernel: u64, user: u64) -> Ticks {
    let total = kernel.wrapping_add(user);
    Ticks { busy: total.saturating_sub(idle), total }
}

/// A battery from the fields of Windows' `SYSTEM_POWER_STATUS`. A desktop
/// says 128 (no battery) or 255 (unknown); 255 percent is unknown too.
pub fn windows_battery(ac_line: u8, flag: u8, percent: u8) -> Option<Battery> {
    const CHARGING: u8 = 8;
    const NO_BATTERY: u8 = 128;
    if flag & NO_BATTERY != 0 || percent > 100 {
        return None;
    }
    Some(Battery { level: f64::from(percent) / 100.0, charging: flag & CHARGING != 0, plugged_in: ac_line == 1 })
}

/// `pmset -g batt`:
///
/// ```text
/// Now drawing from 'AC Power'
///  -InternalBattery-0 (id=1234)  85%; charging; 0:40 remaining present: true
/// ```
pub fn parse_pmset(text: &str) -> Option<Battery> {
    let line = text.lines().find(|l| l.contains("InternalBattery"))?;
    let percent: f64 = line.split_whitespace().find_map(|w| w.trim_end_matches(';').strip_suffix('%')?.parse().ok())?;
    let state = line.split(';').nth(1).map(str::trim).unwrap_or("");
    Some(Battery { level: percent / 100.0, charging: state == "charging", plugged_in: text.contains("'AC Power'") })
}

pub fn percent(ratio: f64) -> String {
    format!("{}%", (ratio.clamp(0.0, 1.0) * 100.0).round() as i64)
}

/// The status bar's whole percent (Swift truncates: `Int(x * 100)`).
pub fn whole_percent(ratio: f64) -> i64 {
    (ratio * 100.0) as i64
}

pub fn gigabytes(gb: f64, unit: bool) -> String {
    let number = if gb >= 100.0 { format!("{gb:.0}") } else { format!("{gb:.1}") };
    if unit {
        format!("{number} GB")
    } else {
        number
    }
}

pub fn rate_label(bytes_per_second: u64) -> String {
    if bytes_per_second < 1024 {
        return format!("{bytes_per_second} B/s");
    }
    let kb = bytes_per_second as f64 / 1024.0;
    if kb < 1024.0 {
        return if kb < 10.0 { format!("{kb:.1} KB/s") } else { format!("{kb:.0} KB/s") };
    }
    let mb = kb / 1024.0;
    if mb < 1024.0 {
        return format!("{mb:.1} MB/s");
    }
    format!("{:.1} GB/s", mb / 1024.0)
}

pub fn uptime_label(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    let (days, hours, mins) = (total / 86400, (total % 86400) / 3600, (total % 3600) / 60);
    if days > 0 {
        format!("{days}d {hours}h {mins}m")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{mins}m")
    }
}

/// How alarming a usage ratio is, for colors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Normal,
    Warning,
    Error,
}

pub fn usage_level(usage: f64) -> Level {
    if usage > 0.85 {
        Level::Error
    } else if usage > 0.7 {
        Level::Warning
    } else {
        Level::Normal
    }
}

/// Which status bar parts are on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StatusParts {
    pub cpu: bool,
    pub memory: bool,
    pub disk: bool,
    pub battery: bool,
}

impl StatusParts {
    pub fn any(&self) -> bool {
        self.cpu || self.memory || self.disk || self.battery
    }
}

/// The status bar parts in order, each with whether it warns.
pub fn status_parts(stats: &Stats, parts: StatusParts) -> Vec<(&'static str, String, Level)> {
    let mut out = Vec::new();
    if parts.cpu {
        let pct = whole_percent(stats.cpu);
        let level = if pct > 80 {
            Level::Error
        } else if pct > 60 {
            Level::Warning
        } else {
            Level::Normal
        };
        out.push(("cpu", format!("CPU {pct}%"), level));
    }
    if parts.memory {
        out.push(("memory", format!("Mem {}%", whole_percent(stats.memory)), usage_level(stats.memory)));
    }
    if parts.disk {
        out.push(("disk", format!("Disk {:.0}G", stats.disk_free_gb), Level::Normal));
    }
    if let (true, Some(battery)) = (parts.battery, stats.battery) {
        let pct = whole_percent(battery.level);
        let label = if battery.charging { format!("{pct}%+") } else { format!("{pct}%") };
        let level = if pct < 15 {
            Level::Error
        } else if pct < 30 {
            Level::Warning
        } else {
            Level::Normal
        };
        out.push(("battery", format!("Bat {label}"), level));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(at: f64, busy: u64, total: u64, net: u64) -> Reading {
        Reading {
            at,
            ticks: Some(Ticks { busy, total }),
            memory_used: 4 << 30,
            memory_total: 16 << 30,
            disk_free: 100 << 30,
            disk_total: 400 << 30,
            net_in: net,
            net_out: net / 2,
            ..Default::default()
        }
    }

    #[test]
    fn cpu_from_tick_deltas() {
        assert_eq!(cpu_usage(None, Some(Ticks { busy: 25, total: 100 }), 0.0), 0.25);
        let prev = Some(Ticks { busy: 25, total: 100 });
        assert_eq!(cpu_usage(prev, Some(Ticks { busy: 75, total: 200 }), 0.0), 0.5);
        // Nothing advanced, or wrapped: keep the last value.
        assert_eq!(cpu_usage(prev, Some(Ticks { busy: 25, total: 100 }), 0.3), 0.3);
        assert_eq!(cpu_usage(prev, Some(Ticks { busy: 10, total: 300 }), 0.3), 0.3);
        assert_eq!(cpu_usage(prev, None, 0.3), 0.3);
    }

    #[test]
    fn ingest_rates_gaps_and_history() {
        let mut stats = Stats::default();
        assert!(stats.ingest(reading(0.0, 0, 100, 0)));
        assert_eq!((stats.memory, stats.disk, stats.rate_in), (0.25, 0.75, 0));
        assert!(!stats.ingest(reading(0.5, 10, 110, 100)), "too soon");
        assert!(stats.ingest(reading(2.0, 50, 200, 4096)));
        assert_eq!((stats.cpu, stats.rate_in, stats.rate_out), (0.5, 2048, 1024));
        assert_eq!(stats.cpu_history.len(), 2);
        // A long gap starts the graphs over.
        assert!(stats.ingest(reading(20.0, 60, 300, 4096)));
        assert_eq!(stats.cpu_history.len(), 1);
        for i in 0..100 {
            stats.ingest(reading(22.0 + 2.0 * i as f64, 60, 300, 4096));
        }
        assert_eq!(stats.memory_history.len(), HISTORY_LENGTH);
        // Counters that went backwards give no rate.
        stats.ingest(reading(1000.0, 60, 300, 0));
        stats.ingest(reading(1002.0, 60, 300, 0));
        assert_eq!(stats.rate_in, 0);
    }

    #[test]
    fn linux_parsers() {
        let stat = "cpu  100 5 50 800 20 3 2 1 0 0\ncpu0 1 2 3 4\n";
        assert_eq!(parse_proc_stat(stat), Some(Ticks { busy: 161, total: 981 }));
        let mem = "MemTotal:       16000 kB\nMemFree:  1000 kB\nMemAvailable:   12000 kB\n";
        assert_eq!(parse_meminfo(mem), Some((4000 * 1024, 16000 * 1024)));
        assert_eq!(parse_meminfo("MemTotal: 10 kB\nMemFree: 2 kB\nCached: 3 kB\n"), Some((5 * 1024, 10 * 1024)));
        assert_eq!(first_number("0.52 0.40 0.30 1/200 1234\n"), Some(0.52));
        let dev = "Inter-|   Receive\n face |bytes\n    lo: 999 1 0 0 0 0 0 0 999 1 0 0 0 0 0 0\n  eth0: 1000 10 0 0 0 0 0 0 500 5 0 0 0 0 0 0\n";
        assert_eq!(parse_net_dev(dev), (1000, 500));
        assert_eq!(
            linux_battery("42\n", "Charging\n"),
            Some(Battery { level: 0.42, charging: true, plugged_in: true })
        );
        assert_eq!(linux_battery("x", "Full"), None);
    }

    #[test]
    fn pmset_parser() {
        let ac = "Now drawing from 'AC Power'\n -InternalBattery-0 (id=4653155)\t85%; charging; 0:40 remaining present: true\n";
        assert_eq!(parse_pmset(ac), Some(Battery { level: 0.85, charging: true, plugged_in: true }));
        let bat = "Now drawing from 'Battery Power'\n -InternalBattery-0 (id=1)\t12%; discharging; 1:02 remaining present: true\n";
        assert_eq!(parse_pmset(bat), Some(Battery { level: 0.12, charging: false, plugged_in: false }));
        assert_eq!(parse_pmset("Now drawing from 'AC Power'\n"), None);
    }

    #[test]
    fn formatting_matches_swift() {
        assert_eq!(percent(0.456), "46%");
        assert_eq!(percent(1.7), "100%");
        assert_eq!(gigabytes(123.4, true), "123 GB");
        assert_eq!(gigabytes(12.34, false), "12.3");
        assert_eq!(rate_label(512), "512 B/s");
        assert_eq!(rate_label(5 * 1024), "5.0 KB/s");
        assert_eq!(rate_label(50 * 1024), "50 KB/s");
        assert_eq!(rate_label(3 * 1024 * 1024), "3.0 MB/s");
        assert_eq!(rate_label(2 << 30), "2.0 GB/s");
        assert_eq!(uptime_label(59.0), "0m");
        assert_eq!(uptime_label(3.0 * 3600.0 + 120.0), "3h 2m");
        assert_eq!(uptime_label(2.0 * 86400.0 + 3600.0), "2d 1h 0m");
        assert_eq!(usage_level(0.9), Level::Error);
        assert_eq!(usage_level(0.75), Level::Warning);
        assert_eq!(usage_level(0.5), Level::Normal);
    }

    #[test]
    fn status_parts_follow_settings() {
        let mut stats = Stats { cpu: 0.65, memory: 0.9, disk_free_gb: 123.6, ..Default::default() };
        stats.battery = Some(Battery { level: 0.2, charging: true, plugged_in: true });
        assert!(status_parts(&stats, StatusParts::default()).is_empty());
        let all = StatusParts { cpu: true, memory: true, disk: true, battery: true };
        let parts = status_parts(&stats, all);
        let ids: Vec<&str> = parts.iter().map(|p| p.0).collect();
        assert_eq!(ids, ["cpu", "memory", "disk", "battery"]);
        let texts: Vec<&str> = parts.iter().map(|p| p.1.as_str()).collect();
        assert_eq!(texts, ["CPU 65%", "Mem 90%", "Disk 124G", "Bat 20%+"]);
        let levels: Vec<Level> = parts.iter().map(|p| p.2).collect();
        assert_eq!(levels, [Level::Warning, Level::Error, Level::Normal, Level::Warning]);
        stats.battery = None;
        assert_eq!(status_parts(&stats, all).len(), 3);
    }

    #[test]
    fn windows_counters_and_battery() {
        assert_eq!(windows_ticks(60, 80, 20), Ticks { busy: 40, total: 100 });
        let charging = windows_battery(1, 8 | 1, 72).unwrap();
        assert_eq!((charging.percent(), charging.charging, charging.plugged_in), (72, true, true));
        let idle = windows_battery(0, 0, 40).unwrap();
        assert_eq!(idle.state_label(), "On battery");
        assert_eq!(windows_battery(1, 128, 255), None);
        assert_eq!(windows_battery(255, 255, 255), None);
        assert_eq!(windows_battery(1, 0, 255), None);
    }
}
