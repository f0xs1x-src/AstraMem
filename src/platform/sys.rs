use std::fs;
use std::io::Write;

pub const CGROOT: &str = "/sys/fs/cgroup";

pub fn field(text: &str, key: &str) -> Option<u64> {
    text.lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

pub struct Memory {
    pub total: u64,
    pub available: u64,
    pub swap_total: u64,
    pub swap_free: u64,
}

#[derive(Default)]
pub struct VmStat {
    pub workingset_refault_file: u64,
    pub pgscan_direct: u64,
    pub pgsteal_direct: u64,
    pub pswpin: u64,
    pub pswpout: u64,
}

pub fn memory() -> Option<Memory> {
    let t = fs::read_to_string("/proc/meminfo").ok()?;
    Some(Memory {
        total: field(&t, "MemTotal")?.max(1),
        available: field(&t, "MemAvailable")?,
        swap_total: field(&t, "SwapTotal").unwrap_or(0),
        swap_free: field(&t, "SwapFree").unwrap_or(0),
    })
}

pub fn vmstat() -> VmStat {
    let mut v = VmStat::default();
    let text = fs::read_to_string("/proc/vmstat").unwrap_or_default();
    for line in text.lines() {
        let mut p = line.split_whitespace();
        let (Some(k), Some(raw)) = (p.next(), p.next()) else {
            continue;
        };
        let n = raw.parse().unwrap_or(0);
        match k {
            "workingset_refault_file" => v.workingset_refault_file = n,
            "pgscan_direct" => v.pgscan_direct = n,
            "pgsteal_direct" => v.pgsteal_direct = n,
            "pswpin" => v.pswpin = n,
            "pswpout" => v.pswpout = n,
            _ => {}
        }
    }
    v
}

pub fn single_instance() -> Option<fs::File> {
    use std::os::fd::AsRawFd;
    extern "C" {
        fn flock(fd: i32, operation: i32) -> i32;
    }
    const LOCK_EX_NB: i32 = 2 | 4;
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(LOCK)
        .ok()?;
    if unsafe { flock(file.as_raw_fd(), LOCK_EX_NB) } != 0 {
        return None;
    }
    let _ = file.set_len(0);
    let _ = write!(file, "{}", std::process::id());
    Some(file)
}

const LOCK: &str = "/data/local/tmp/astramem.lock";

pub fn daemon_pid() -> Option<u32> {
    let pid: u32 = fs::read_to_string(LOCK).ok()?.trim().parse().ok()?;
    let cmdline = fs::read_to_string(format!("/proc/{pid}/cmdline")).ok()?;
    cmdline.contains("unitrd").then_some(pid)
}

pub fn relax_timers() {
    extern "C" {
        fn prctl(option: i32, ...) -> i32;
    }
    const PR_SET_TIMERSLACK: i32 = 29;
    const SLACK_NS: std::ffi::c_ulong = 50_000_000;

    unsafe {
        prctl(PR_SET_TIMERSLACK, SLACK_NS);
    }
}
