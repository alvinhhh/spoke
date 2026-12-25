use super::{Conditions, Host, Memory, Priority, Usage, output};
use std::{fs, mem::MaybeUninit, path::Path};

pub const MEMORY: &str = "resident set";

fn read(path: impl AsRef<Path>) -> Option<String> {
    Some(fs::read_to_string(path).ok()?.trim().to_owned())
}
/// The number after `name:` in a file with one value to a line.
fn field(text: &str, name: &str) -> Option<u64> {
    text.lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

pub fn memory() -> Memory {
    // `getrusage` keeps the peak of the parent across fork and exec.
    let status = read("/proc/self/status").unwrap_or_default();
    let bytes = |name| field(&status, name).map(|kibibytes| kibibytes * 1024);
    Memory {
        now: bytes("VmRSS"),
        peak: bytes("VmHWM"),
    }
}

pub fn usage() -> Usage {
    let mut times = MaybeUninit::<libc::rusage>::zeroed();
    // SAFETY: a valid out pointer.
    let code = unsafe { libc::getrusage(libc::RUSAGE_SELF, times.as_mut_ptr()) };
    // SAFETY: only integers, zeroed above and filled by the kernel.
    let times = (code == 0).then(|| unsafe { times.assume_init() });
    let nanoseconds = |t: libc::timeval| t.tv_sec as u64 * 1_000_000_000 + t.tv_usec as u64 * 1_000;
    let disk = read("/proc/self/io").unwrap_or_default();
    Usage {
        user_ns: times.map(|t| nanoseconds(t.ru_utime)),
        system_ns: times.map(|t| nanoseconds(t.ru_stime)),
        waiting_ns: waiting(),
        instructions: None,
        cycles: None,
        read_bytes: field(&disk, "read_bytes"),
        written_bytes: field(&disk, "write_bytes"),
    }
}

/// Run queue delay of the threads that are still alive.
fn waiting() -> Option<u64> {
    fs::read_dir("/proc/self/task")
        .ok()?
        .flatten()
        .map(|task| {
            read(task.path().join("schedstat"))?
                .split_whitespace()
                .nth(1)?
                .parse::<u64>()
                .ok()
        })
        .sum()
}

/// There is no Linux app whose priorities could be copied, so every thread
/// runs at the default.
pub fn prioritize(_: Priority) -> bool {
    false
}

pub fn conditions() -> Conditions {
    Conditions {
        load: read("/proc/loadavg").and_then(|text| text.split_whitespace().next()?.parse().ok()),
        on_battery: fs::read_dir("/sys/class/power_supply").ok().map(|all| {
            all.flatten().map(|supply| supply.path()).any(|supply| {
                let is = |name, value| read(supply.join(name)).as_deref() == Some(value);
                // A battery with a scope belongs to a mouse or a headset.
                is("type", "Battery") && is("status", "Discharging") && !is("scope", "Device")
            })
        }),
        low_power: read("/sys/firmware/acpi/platform_profile").map(|mode| mode == "low-power"),
        thermal: None,
    }
}

pub fn host(directory: &Path) -> Host {
    let processor = read("/proc/cpuinfo").unwrap_or_default();
    let release = read("/etc/os-release").unwrap_or_default();
    let name = release
        .lines()
        .find_map(|line| line.strip_prefix("PRETTY_NAME="))
        .unwrap_or("Linux");
    let kernel = read("/proc/sys/kernel/osrelease").unwrap_or_default();
    Host {
        model: read("/sys/class/dmi/id/product_name").unwrap_or_default(),
        processor: processor
            .lines()
            .find_map(|line| line.strip_prefix("model name")?.split_once(':'))
            .map(|(_, name)| name.trim().to_owned())
            .unwrap_or_default(),
        cores: std::thread::available_parallelism()
            .map(|n| n.to_string())
            .unwrap_or_default(),
        memory: field(&read("/proc/meminfo").unwrap_or_default(), "MemTotal")
            .map(|kibibytes| kibibytes * 1024),
        system: format!("{} ({kernel})", name.trim_matches('"')),
        file_system: directory
            .to_str()
            .and_then(|path| output("stat", &["-f", "-c", "%T", path]))
            .unwrap_or_default(),
    }
}
