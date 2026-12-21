//! Reads the raw counters for one [`Reading`]. Runs on a poll thread: the
//! battery reading starts `pmset` on macOS.

use std::sync::OnceLock;
use std::time::Instant;

use crate::model::Reading;

/// Seconds since the first call, on a monotonic clock.
fn now() -> f64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

fn home() -> String {
    let (key, root) = if cfg!(windows) { ("USERPROFILE", "C:\\") } else { ("HOME", "/") };
    std::env::var(key).unwrap_or_else(|_| root.into())
}

/// `(free, total)` bytes of the volume holding `path`.
#[cfg(unix)]
fn disk(path: &str) -> (u64, u64) {
    let Ok(c_path) = std::ffi::CString::new(path) else { return (0, 0) };
    // SAFETY: statvfs fills the zeroed struct; the path is NUL-terminated.
    unsafe {
        let mut stat: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c_path.as_ptr(), &mut stat) != 0 {
            return (0, 0);
        }
        let frag = stat.f_frsize as u64;
        (stat.f_bavail as u64 * frag, stat.f_blocks as u64 * frag)
    }
}

#[cfg(unix)]
fn load_average() -> f64 {
    let mut loads = [0f64; 3];
    // SAFETY: the buffer holds three doubles.
    if unsafe { libc::getloadavg(loads.as_mut_ptr(), 3) } < 1 {
        return 0.0;
    }
    loads[0]
}

/// Every counter but the battery, which [`battery`] reads less often.
pub fn read() -> Reading {
    platform::read()
}

pub fn battery() -> Option<crate::model::Battery> {
    platform::battery()
}

#[cfg(target_os = "macos")]
mod platform {
    use std::time::Duration;

    use super::*;
    use crate::model::{self, Ticks};

    const PMSET_TIMEOUT: Duration = Duration::from_secs(3);

    fn sysctl_u64(name: &str) -> Option<u64> {
        let c_name = std::ffi::CString::new(name).ok()?;
        let mut value: u64 = 0;
        let mut size = std::mem::size_of::<u64>();
        // SAFETY: value is a u64 and size says so.
        let result = unsafe {
            libc::sysctlbyname(c_name.as_ptr(), (&mut value as *mut u64).cast(), &mut size, std::ptr::null_mut(), 0)
        };
        (result == 0).then_some(value)
    }

    /// Ticks summed over all cores; per-core counters are u32, widened first.
    #[allow(deprecated)]
    fn ticks() -> Option<Ticks> {
        let mut info: libc::processor_info_array_t = std::ptr::null_mut();
        let mut info_count: libc::mach_msg_type_number_t = 0;
        let mut cpus: libc::natural_t = 0;
        // SAFETY: the kernel allocates `info` with `info_count` integers; it is
        // read within that length and deallocated below.
        unsafe {
            let result = libc::host_processor_info(
                libc::mach_host_self(),
                libc::PROCESSOR_CPU_LOAD_INFO,
                &mut cpus,
                &mut info,
                &mut info_count,
            );
            if result != libc::KERN_SUCCESS || info.is_null() {
                return None;
            }
            let data = std::slice::from_raw_parts(info, info_count as usize);
            let (mut busy, mut idle) = (0u64, 0u64);
            let max = libc::CPU_STATE_MAX as usize;
            for cpu in 0..cpus as usize {
                let tick = |state: libc::c_int| data.get(cpu * max + state as usize).map_or(0, |v| *v as u32 as u64);
                busy += tick(libc::CPU_STATE_USER) + tick(libc::CPU_STATE_NICE) + tick(libc::CPU_STATE_SYSTEM);
                idle += tick(libc::CPU_STATE_IDLE);
            }
            libc::vm_deallocate(
                libc::mach_task_self(),
                info as libc::vm_address_t,
                info_count as libc::vm_size_t * std::mem::size_of::<libc::integer_t>(),
            );
            Some(Ticks { busy, total: busy + idle })
        }
    }

    /// Active + wired + compressed pages, as Activity Monitor's "Memory Used".
    #[allow(deprecated)]
    fn memory() -> (u64, u64) {
        let total = sysctl_u64("hw.memsize").unwrap_or(0);
        // SAFETY: the count is the struct's size in integers, as the call wants.
        unsafe {
            let mut stats: libc::vm_statistics64 = std::mem::zeroed();
            let mut count = libc::HOST_VM_INFO64_COUNT;
            let result = libc::host_statistics64(
                libc::mach_host_self(),
                libc::HOST_VM_INFO64,
                (&mut stats as *mut libc::vm_statistics64).cast(),
                &mut count,
            );
            if result != libc::KERN_SUCCESS {
                return (0, total);
            }
            let page = libc::sysconf(libc::_SC_PAGESIZE).max(0) as u64;
            let pages = stats.active_count as u64 + stats.wire_count as u64 + stats.compressor_page_count as u64;
            (pages * page, total)
        }
    }

    /// Bytes in and out over the link-layer addresses (as Swift: 32-bit
    /// `if_data` counters).
    fn network() -> (u64, u64) {
        let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
        // SAFETY: getifaddrs allocates the list, freed below; ifa_data of an
        // AF_LINK entry points at an if_data.
        unsafe {
            if libc::getifaddrs(&mut list) != 0 {
                return (0, 0);
            }
            let (mut rx, mut tx) = (0u64, 0u64);
            let mut entry = list;
            while !entry.is_null() {
                let ifa = &*entry;
                if !ifa.ifa_addr.is_null()
                    && (*ifa.ifa_addr).sa_family as libc::c_int == libc::AF_LINK
                    && !ifa.ifa_data.is_null()
                {
                    let data = &*(ifa.ifa_data as *const libc::if_data);
                    rx += data.ifi_ibytes as u64;
                    tx += data.ifi_obytes as u64;
                }
                entry = ifa.ifa_next;
            }
            libc::freeifaddrs(list);
            (rx, tx)
        }
    }

    /// Seconds since boot, not counting sleep (as `ProcessInfo.systemUptime`).
    fn uptime() -> f64 {
        // SAFETY: plain clock read into a zeroed timespec.
        unsafe {
            let mut ts: libc::timespec = std::mem::zeroed();
            if libc::clock_gettime(libc::CLOCK_UPTIME_RAW, &mut ts) != 0 {
                return 0.0;
            }
            ts.tv_sec as f64 + ts.tv_nsec as f64 / 1e9
        }
    }

    pub fn battery() -> Option<model::Battery> {
        let out = boo_plugin::process::run("pmset", &["-g", "batt"], None, PMSET_TIMEOUT).ok()?;
        model::parse_pmset(&out.stdout)
    }

    pub fn read() -> Reading {
        let (memory_used, memory_total) = memory();
        let (disk_free, disk_total) = disk(&home());
        let (net_in, net_out) = network();
        Reading {
            at: now(),
            ticks: ticks(),
            memory_used,
            memory_total,
            disk_free,
            disk_total,
            load: load_average(),
            uptime: uptime(),
            net_in,
            net_out,
            battery: None,
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod platform {
    use super::*;
    use crate::model;

    fn file(path: &str) -> String {
        std::fs::read_to_string(path).unwrap_or_default()
    }

    pub fn battery() -> Option<model::Battery> {
        let entries = std::fs::read_dir("/sys/class/power_supply").ok()?;
        entries.flatten().find_map(|entry| {
            let dir = entry.path();
            if !entry.file_name().to_string_lossy().starts_with("BAT") {
                return None;
            }
            let capacity = std::fs::read_to_string(dir.join("capacity")).ok()?;
            let status = std::fs::read_to_string(dir.join("status")).unwrap_or_default();
            model::linux_battery(&capacity, &status)
        })
    }

    pub fn read() -> Reading {
        let (memory_used, memory_total) = model::parse_meminfo(&file("/proc/meminfo")).unwrap_or((0, 0));
        let (disk_free, disk_total) = disk(&home());
        let (net_in, net_out) = model::parse_net_dev(&file("/proc/net/dev"));
        Reading {
            at: now(),
            ticks: model::parse_proc_stat(&file("/proc/stat")),
            memory_used,
            memory_total,
            disk_free,
            disk_total,
            load: load_average(),
            uptime: model::first_number(&file("/proc/uptime")).unwrap_or(0.0),
            net_in,
            net_out,
            battery: None,
        }
    }
}

#[cfg(windows)]
mod platform {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    use windows_sys::Win32::System::SystemInformation::{GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows_sys::Win32::System::Threading::GetSystemTimes;

    use super::*;
    use crate::model::{self, Ticks};

    /// Bit 0 of an interface's flags, `HardwareInterface`. The table also
    /// lists filters and virtual adapters, which count the same bytes again.
    const HARDWARE: u8 = 1;

    /// Ticks summed over all cores.
    fn ticks() -> Option<Ticks> {
        let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
        // SAFETY: three live out-structs.
        if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
            return None;
        }
        let ticks = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
        Some(model::windows_ticks(ticks(idle), ticks(kernel), ticks(user)))
    }

    /// `(used, total)` bytes, as the Task Manager counts "In use".
    fn memory() -> (u64, u64) {
        let mut status =
            MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        // SAFETY: a live struct with its length set, as the call wants.
        if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
            return (0, 0);
        }
        (status.ullTotalPhys.saturating_sub(status.ullAvailPhys), status.ullTotalPhys)
    }

    /// `(free, total)` bytes of the volume holding `path`.
    fn disk(path: &str) -> (u64, u64) {
        let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
        let (mut free, mut total) = (0u64, 0u64);
        // SAFETY: the path is NUL-terminated; the last out-pointer may be null.
        if unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) } == 0 {
            return (0, 0);
        }
        (free, total)
    }

    /// Bytes in and out over the hardware interfaces.
    fn network() -> (u64, u64) {
        let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        // SAFETY: on success the call allocates `NumEntries` rows that start at
        // `Table`; they are read within that count and freed once.
        unsafe {
            if GetIfTable2(&mut table) != 0 || table.is_null() {
                return (0, 0);
            }
            let first = std::ptr::addr_of!((*table).Table).cast();
            let rows: &[windows_sys::Win32::NetworkManagement::IpHelper::MIB_IF_ROW2] =
                std::slice::from_raw_parts(first, (*table).NumEntries as usize);
            let sum = rows
                .iter()
                .filter(|row| row.InterfaceAndOperStatusFlags._bitfield & HARDWARE != 0)
                .fold((0u64, 0u64), |(rx, tx), row| (rx.wrapping_add(row.InOctets), tx.wrapping_add(row.OutOctets)));
            FreeMibTable(table.cast());
            sum
        }
    }

    pub fn battery() -> Option<model::Battery> {
        let mut status = SYSTEM_POWER_STATUS::default();
        // SAFETY: a live out-struct.
        if unsafe { GetSystemPowerStatus(&mut status) } == 0 {
            return None;
        }
        model::windows_battery(status.ACLineStatus, status.BatteryFlag, status.BatteryLifePercent)
    }

    pub fn read() -> Reading {
        let (memory_used, memory_total) = memory();
        let (disk_free, disk_total) = disk(&home());
        let (net_in, net_out) = network();
        Reading {
            at: now(),
            ticks: ticks(),
            memory_used,
            memory_total,
            disk_free,
            disk_total,
            // Windows keeps no load average; the panel leaves it out.
            load: 0.0,
            // SAFETY: plain call.
            uptime: unsafe { GetTickCount64() } as f64 / 1000.0,
            net_in,
            net_out,
            battery: None,
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_this_machine() {
        let reading = super::read();
        assert!(reading.memory_total > 0);
        assert!(reading.disk_total > 0);
        assert!(reading.ticks.is_some_and(|t| t.total > 0));
        assert!(reading.uptime > 0.0);
    }
}
