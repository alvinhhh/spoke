use super::{Conditions, Host, Memory, Priority, Usage, output};
use std::{
    ffi::{CStr, CString},
    mem::MaybeUninit,
    os::unix::ffi::OsStrExt,
    path::Path,
};

pub const MEMORY: &str = "physical footprint";

#[repr(C)]
struct Timebase {
    numer: u32,
    denom: u32,
}
unsafe extern "C" {
    fn mach_timebase_info(info: *mut Timebase) -> i32;
}

fn info() -> Option<libc::rusage_info_v4> {
    let mut info = MaybeUninit::<libc::rusage_info_v4>::zeroed();
    // SAFETY: the buffer has the layout of the requested version.
    let code = unsafe {
        libc::proc_pid_rusage(
            libc::getpid(),
            libc::RUSAGE_INFO_V4,
            info.as_mut_ptr().cast(),
        )
    };
    // SAFETY: only integers, zeroed above and filled by the kernel.
    (code == 0).then(|| unsafe { info.assume_init() })
}

/// The kernel counts these times in clock ticks.
fn nanoseconds(ticks: u64) -> Option<u64> {
    let mut base = Timebase { numer: 0, denom: 0 };
    // SAFETY: a valid out pointer.
    let code = unsafe { mach_timebase_info(&mut base) };
    if code != 0 || base.denom == 0 {
        return None;
    }
    u64::try_from(u128::from(ticks) * u128::from(base.numer) / u128::from(base.denom)).ok()
}

pub fn memory() -> Memory {
    let info = info();
    Memory {
        now: info.map(|i| i.ri_phys_footprint),
        peak: info.map(|i| i.ri_lifetime_max_phys_footprint),
    }
}

pub fn usage() -> Usage {
    let Some(info) = info() else {
        return Usage::default();
    };
    Usage {
        user_ns: nanoseconds(info.ri_user_time),
        system_ns: nanoseconds(info.ri_system_time),
        waiting_ns: nanoseconds(info.ri_runnable_time),
        instructions: Some(info.ri_instructions),
        cycles: Some(info.ri_cycles),
        read_bytes: Some(info.ri_diskio_bytesread),
        written_bytes: Some(info.ri_diskio_byteswritten),
    }
}

/// Sets the quality of service of the calling thread.
pub fn prioritize(priority: Priority) -> bool {
    let class = match priority {
        Priority::Person => libc::qos_class_t::QOS_CLASS_USER_INITIATED,
        Priority::Background => libc::qos_class_t::QOS_CLASS_UTILITY,
    };
    // SAFETY: changes the calling thread only.
    unsafe { libc::pthread_set_qos_class_self_np(class, 0) == 0 }
}

pub fn conditions() -> Conditions {
    let mut load = [0.0; 1];
    // SAFETY: one value requested for a buffer of one.
    let loads = unsafe { libc::getloadavg(load.as_mut_ptr(), 1) };
    let setting = |settings: &str, name: &str| -> Option<u32> {
        settings
            .lines()
            .filter_map(|line| line.trim().split_once(char::is_whitespace))
            .find(|(key, _)| *key == name)
            .and_then(|(_, value)| value.trim().parse().ok())
    };
    Conditions {
        load: (loads == 1).then_some(load[0]),
        on_battery: output("pmset", &["-g", "batt"]).map(|text| text.contains("'Battery Power'")),
        low_power: output("pmset", &["-g"]).and_then(|text| {
            setting(&text, "lowpowermode")
                .or_else(|| setting(&text, "powermode"))
                .map(|mode| mode == 1)
        }),
        // `pmset -g therm` stays empty on Apple silicon.
        thermal: output(
            "notifyutil",
            &["-g", "com.apple.system.thermalpressurelevel"],
        )
        .and_then(|text| text.split_whitespace().next_back()?.parse().ok()),
    }
}

pub fn host(directory: &Path) -> Host {
    let read = |name: &str| output("sysctl", &["-n", name]).unwrap_or_default();
    let version = |name: &str| output("sw_vers", &[name]).unwrap_or_default();
    Host {
        model: read("hw.model"),
        processor: read("machdep.cpu.brand_string"),
        cores: format!(
            "{} ({} performance, {} efficiency)",
            read("hw.ncpu"),
            read("hw.perflevel0.physicalcpu"),
            read("hw.perflevel1.physicalcpu")
        ),
        memory: read("hw.memsize").parse().ok(),
        system: format!(
            "macOS {} ({})",
            version("-productVersion"),
            version("-buildVersion")
        ),
        file_system: file_system(directory).unwrap_or_default(),
    }
}

fn file_system(directory: &Path) -> Option<String> {
    let path = CString::new(directory.as_os_str().as_bytes()).ok()?;
    let mut info = MaybeUninit::<libc::statfs>::zeroed();
    // SAFETY: a NUL-terminated path and a buffer of the right type.
    if unsafe { libc::statfs(path.as_ptr(), info.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: zeroed above and filled by the kernel.
    let info = unsafe { info.assume_init() };
    // SAFETY: the kernel terminates the name inside its fixed array.
    let name = unsafe { CStr::from_ptr(info.f_fstypename.as_ptr()) };
    Some(name.to_string_lossy().into_owned())
}
