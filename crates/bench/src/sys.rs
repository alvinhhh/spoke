//! Process and host measurements. A value the platform cannot supply is
//! `None` and is reported as not measured. It is never zero.
use serde::{Deserialize, Serialize};
use std::{path::Path, process::Command};

#[cfg_attr(target_os = "macos", path = "sys/macos.rs")]
#[cfg_attr(all(unix, not(target_os = "macos")), path = "sys/linux.rs")]
#[cfg_attr(windows, path = "sys/windows.rs")]
mod platform;
pub use platform::{MEMORY, conditions, host, memory, prioritize, usage};

/// Memory of this process in bytes. `MEMORY` names what is counted.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct Memory {
    pub now: Option<u64>,
    pub peak: Option<u64>,
}

/// Counters of this process since it started. Take two and subtract.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct Usage {
    pub user_ns: Option<u64>,
    pub system_ns: Option<u64>,
    /// Time its threads were ready to run but had no CPU.
    pub waiting_ns: Option<u64>,
    pub instructions: Option<u64>,
    pub cycles: Option<u64>,
    pub read_bytes: Option<u64>,
    pub written_bytes: Option<u64>,
}
impl Usage {
    pub fn since(self, start: Self) -> Self {
        let less = |end: Option<u64>, start: Option<u64>| Some(end?.saturating_sub(start?));
        Self {
            user_ns: less(self.user_ns, start.user_ns),
            system_ns: less(self.system_ns, start.system_ns),
            waiting_ns: less(self.waiting_ns, start.waiting_ns),
            instructions: less(self.instructions, start.instructions),
            cycles: less(self.cycles, start.cycles),
            read_bytes: less(self.read_bytes, start.read_bytes),
            written_bytes: less(self.written_bytes, start.written_bytes),
        }
    }
    pub fn cpu_ns(&self) -> Option<u64> {
        Some(self.user_ns? + self.system_ns?)
    }
}

/// State of the host that can spoil a timing.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct Conditions {
    /// One-minute load average.
    pub load: Option<f64>,
    pub on_battery: Option<bool>,
    pub low_power: Option<bool>,
    /// Thermal pressure level. Zero is none.
    pub thermal: Option<u32>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Host {
    pub model: String,
    pub processor: String,
    pub cores: String,
    pub memory: Option<u64>,
    pub system: String,
    /// File system that holds the mail stores.
    pub file_system: String,
}

/// Scheduling class of a thread, as the Apple app assigns it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    /// Reads and edits a person waits for.
    Person,
    /// Sync.
    Background,
}

/// CPU time the calling thread has used, in nanoseconds.
#[cfg(unix)]
pub fn thread_cpu() -> Option<u64> {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: a valid out pointer and a clock of every supported Unix.
    let code = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
    (code == 0).then(|| time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64)
}
/// Windows counts thread time in scheduler ticks, too coarse for one request.
#[cfg(not(unix))]
pub fn thread_cpu() -> Option<u64> {
    None
}

/// Drops a closed file from the file cache. Returns the share of its pages
/// that stayed, or `None` where a program cannot do this.
#[cfg(unix)]
pub fn evict(path: &Path) -> Option<f64> {
    use std::{fs::File, os::fd::AsRawFd, ptr};
    let file = File::open(path).ok()?;
    let length = usize::try_from(file.metadata().ok()?.len()).ok()?;
    if length == 0 {
        return Some(0.0);
    }
    // Only pages that are already on disk can be dropped.
    file.sync_all().ok()?;
    let fd = file.as_raw_fd();
    #[cfg(not(target_os = "macos"))]
    // SAFETY: advice on an open descriptor.
    if unsafe { libc::posix_fadvise(fd, 0, 0, libc::POSIX_FADV_DONTNEED) } != 0 {
        return None;
    }
    // SAFETY: a new read-only mapping of the whole file, unmapped below.
    let map = unsafe {
        libc::mmap(
            ptr::null_mut(),
            length,
            libc::PROT_READ,
            libc::MAP_SHARED,
            fd,
            0,
        )
    };
    if map == libc::MAP_FAILED {
        return None;
    }
    #[cfg(target_os = "macos")]
    // SAFETY: exactly the mapping above, which nothing has written to.
    let dropped = unsafe { libc::msync(map, length, libc::MS_INVALIDATE) } == 0;
    #[cfg(not(target_os = "macos"))]
    let dropped = true;
    // SAFETY: sysconf has no preconditions.
    let page = usize::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).unwrap_or(4096);
    let mut pages = vec![0u8; length.div_ceil(page)];
    // SAFETY: the mapping above and one byte for each of its pages.
    let counted = unsafe { libc::mincore(map, length, pages.as_mut_ptr().cast()) } == 0;
    // SAFETY: the same address and length as the mapping.
    unsafe { libc::munmap(map, length) };
    let held = pages.iter().filter(|page| **page & 1 != 0).count();
    (dropped && counted).then_some(held as f64 / pages.len() as f64)
}
#[cfg(not(unix))]
pub fn evict(_: &Path) -> Option<f64> {
    None
}

/// Trimmed standard output of a system tool, if it worked and said anything.
fn output(program: &str, arguments: &[&str]) -> Option<String> {
    let output = Command::new(program).args(arguments).output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (output.status.success() && !text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_time_is_in_nanoseconds() {
        let start = usage();
        let Some(first) = thread_cpu() else { return };
        let mut used = 0;
        while used < 30_000_000 {
            used = thread_cpu().unwrap() - first;
        }
        let process = usage().since(start).cpu_ns().unwrap();
        assert!(process >= used / 2, "{process} for {used} on one thread");
    }

    #[test]
    fn memory_is_in_bytes() {
        let memory = memory();
        if let (Some(now), Some(peak)) = (memory.now, memory.peak) {
            assert!(now > 1 << 20 && now < 1 << 36, "{memory:?}");
            assert!(peak >= now / 2 && peak < 1 << 36, "{memory:?}");
        }
    }

    #[test]
    fn missing_counters_stay_missing() {
        let one = Usage {
            user_ns: Some(5),
            ..Default::default()
        };
        let two = Usage {
            user_ns: Some(9),
            system_ns: Some(1),
            ..Default::default()
        };
        assert_eq!(two.since(one).user_ns, Some(4));
        assert_eq!(two.since(one).system_ns, None);
        assert_eq!(two.since(one).cpu_ns(), None);
    }

    #[test]
    fn eviction_keeps_the_contents() {
        let name = format!("spoke-evict-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let bytes: Vec<u8> = (0..1u32 << 20).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        let share = evict(&path);
        let after = std::fs::read(&path);
        std::fs::remove_file(&path).unwrap();
        assert!(after.unwrap() == bytes);
        assert!(share.is_none_or(|share| (0.0..=1.0).contains(&share)));
        assert_eq!(evict(&path), None);
    }
}
