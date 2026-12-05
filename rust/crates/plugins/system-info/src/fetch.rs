//! Reads the raw counters for one [`Reading`]. Runs on a poll thread: the
//! battery reading starts `pmset` on macOS.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::model::Reading;

const PMSET_TIMEOUT: Duration = Duration::from_secs(3);

/// Seconds since the first call, on a monotonic clock.
fn now() -> f64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

fn home() -> String {
    std::env::var("HOME").unwrap_or_else(|_| "/".into())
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
    use super::*;
    use crate::model::{self, Ticks};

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
        let _ = PMSET_TIMEOUT;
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

/// No counters off unix: the panel says so.
#[cfg(not(unix))]
mod platform {
    use super::*;

    pub fn read() -> Reading {
        let _ = (PMSET_TIMEOUT, home());
        Reading { at: now(), ..Default::default() }
    }

    pub fn battery() -> Option<crate::model::Battery> {
        None
    }
}

#[cfg(test)]
mod tests {
    #[test]
    #[cfg(unix)]
    fn reads_this_machine() {
        let reading = super::read();
        assert!(reading.memory_total > 0);
        assert!(reading.disk_total > 0);
        assert!(reading.ticks.is_some_and(|t| t.total > 0));
        assert!(reading.uptime > 0.0);
    }
}
