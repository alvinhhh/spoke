use super::{Conditions, Host, Memory, Priority, Usage, output};
use std::{ffi::c_void, path::Path};

pub const MEMORY: &str = "working set";

#[repr(C)]
#[derive(Default)]
struct FileTime {
    low: u32,
    high: u32,
}
impl FileTime {
    /// A duration in units of 100 nanoseconds.
    fn nanoseconds(&self) -> u64 {
        (u64::from(self.high) << 32 | u64::from(self.low)) * 100
    }
}

/// `PROCESS_MEMORY_COUNTERS`
#[repr(C)]
#[derive(Default)]
struct Counters {
    size: u32,
    faults: u32,
    peak_working_set: usize,
    working_set: usize,
    pool: [usize; 4],
    pagefile: usize,
    peak_pagefile: usize,
}

/// `SYSTEM_POWER_STATUS`
#[repr(C)]
#[derive(Default)]
struct Power {
    line: u8,
    battery: u8,
    percent: u8,
    saver: u8,
    seconds: u32,
    full_seconds: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> *mut c_void;
    fn GetProcessTimes(
        process: *mut c_void,
        created: *mut FileTime,
        exited: *mut FileTime,
        kernel: *mut FileTime,
        user: *mut FileTime,
    ) -> i32;
    fn K32GetProcessMemoryInfo(process: *mut c_void, counters: *mut Counters, size: u32) -> i32;
    fn GetSystemPowerStatus(power: *mut Power) -> i32;
}

pub fn memory() -> Memory {
    let size = size_of::<Counters>() as u32;
    let mut counters = Counters {
        size,
        ..Default::default()
    };
    // SAFETY: the pseudo handle of this process and a buffer of `size` bytes.
    let filled = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) } != 0;
    Memory {
        now: filled.then_some(counters.working_set as u64),
        peak: filled.then_some(counters.peak_working_set as u64),
    }
}

pub fn usage() -> Usage {
    let [mut created, mut exited, mut kernel, mut user] = <[FileTime; 4]>::default();
    // SAFETY: the pseudo handle of this process and four valid out pointers.
    let filled = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    } != 0;
    Usage {
        user_ns: filled.then(|| user.nanoseconds()),
        system_ns: filled.then(|| kernel.nanoseconds()),
        ..Default::default()
    }
}

/// The app does not change thread priorities, so neither does the runner.
pub fn prioritize(_: Priority) -> bool {
    false
}

pub fn conditions() -> Conditions {
    let mut power = Power::default();
    // SAFETY: a valid out pointer.
    let filled = unsafe { GetSystemPowerStatus(&mut power) } != 0;
    Conditions {
        load: None,
        on_battery: (filled && power.line <= 1).then_some(power.line == 0),
        low_power: filled.then_some(power.saver == 1),
        thermal: None,
    }
}

pub fn host(directory: &Path) -> Host {
    let ask =
        |query: &str| output("powershell", &["-NoProfile", "-Command", query]).unwrap_or_default();
    let drive = directory
        .to_str()
        .and_then(|path| path.chars().next())
        .filter(char::is_ascii_alphabetic);
    Host {
        model: ask("(Get-CimInstance Win32_ComputerSystem).Model"),
        processor: ask("(Get-CimInstance Win32_Processor).Name"),
        cores: std::thread::available_parallelism()
            .map(|n| n.to_string())
            .unwrap_or_default(),
        memory: ask("(Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory")
            .parse()
            .ok(),
        system: ask("$s = Get-CimInstance Win32_OperatingSystem; $s.Caption + ' ' + $s.Version"),
        file_system: drive
            .map(|letter| {
                ask(&format!(
                    "(Get-Volume -DriveLetter {letter}).FileSystemType"
                ))
            })
            .unwrap_or_default(),
    }
}
