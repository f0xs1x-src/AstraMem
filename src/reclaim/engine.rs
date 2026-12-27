use super::guard::Verdict;
use crate::config::Config;
use crate::monitor::scan::Proc;
use crate::platform::sys::{self, CGROOT};
use crate::util::logger::log;
use std::collections::HashSet;
use std::fs;
use std::io;
use std::os::raw::{c_int, c_long};
use std::path::Path;
use std::process::Command;

const SYS_PIDFD_OPEN: c_long = 434;
const SYS_PROCESS_MADVISE: c_long = 440;
const MADV_PAGEOUT: c_int = 21;
const BATCH: usize = 64;
const PIECE: usize = 16 * 1024 * 1024;
const MAX_VA: u64 = 8 * 1024 * 1024 * 1024;
const ENOSYS: i32 = 38;
const EAGAIN: i32 = 11;

#[repr(C)]
struct IoVec {
    base: usize,
    len: usize,
}

extern "C" {
    fn syscall(number: c_long, ...) -> c_long;
    fn close(fd: c_int) -> c_int;
}

fn parse_map(line: &str) -> Option<(usize, usize)> {
    let mut f = line.split_whitespace();
    let (start, end) = f.next()?.split_once('-')?;
    let perms = f.next()?;
    let _offset = f.next()?;
    let _dev = f.next()?;
    let inode = f.next()?;
    let name = f.next().unwrap_or("");
    if perms != "rw-p" || inode != "0" || name.starts_with("[stack") {
        return None;
    }
    let base = usize::from_str_radix(start, 16).ok()?;
    let end = usize::from_str_radix(end, 16).ok()?;
    let len = end.checked_sub(base)?;
    (len > 0).then_some((base, len))
}

fn rss_kb(pid: u32) -> Option<u64> {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    sys::field(&status, "VmRSS")
}

fn legacy(pid: u32) -> io::Result<()> {
    let file = format!("/proc/{pid}/reclaim");
    if Path::new(&file).exists() && fs::write(&file, "anon").is_ok() {
        return Ok(());
    }
    let status = Command::new("cmd")
        .args(["activity", "compact", "native", "full", &pid.to_string()])
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "kernel/Android does not support compression",
        ))
    }
}

fn madvise(pid: u32) -> io::Result<()> {
    let fd = unsafe { syscall(SYS_PIDFD_OPEN, pid as c_int, 0 as c_int) };
    if fd < 0 {
        let e = io::Error::last_os_error();
        return if e.raw_os_error() == Some(ENOSYS) {
            legacy(pid)
        } else {
            Err(e)
        };
    }
    let result = advise_all(fd as c_int, pid);
    unsafe { close(fd as c_int) };
    match result {
        Err(e) if e.raw_os_error() == Some(ENOSYS) => legacy(pid),
        other => other,
    }
}

fn advise_all(fd: c_int, pid: u32) -> io::Result<()> {
    let maps = fs::read_to_string(format!("/proc/{pid}/maps"))?;
    let mut ranges = Vec::new();
    let mut total = 0u64;
    for (base, len) in maps.lines().filter_map(parse_map) {
        let mut offset = 0usize;
        while offset < len && total < MAX_VA {
            let piece = (len - offset).min(PIECE);
            ranges.push(IoVec {
                base: base + offset,
                len: piece,
            });
            offset += piece;
            total += piece as u64;
        }
    }
    let mut ok = false;
    let mut last_error = None;
    for batch in ranges.chunks(BATCH) {
        let done = unsafe {
            syscall(
                SYS_PROCESS_MADVISE,
                fd,
                batch.as_ptr(),
                batch.len(),
                MADV_PAGEOUT,
                0 as c_int,
            )
        };
        if done < 0 {
            last_error = Some(io::Error::last_os_error());
        } else {
            ok = true;
        }
    }
    match last_error {
        Some(e) if !ok => Err(e),
        _ => Ok(()),
    }
}

pub fn pageout(pid: u32) -> io::Result<u64> {
    let before = rss_kb(pid);
    madvise(pid)?;
    Ok(match (before, rss_kb(pid)) {
        (Some(a), Some(b)) => a.saturating_sub(b),
        _ => 0,
    })
}

fn reclaim_file() -> String {
    format!("{CGROOT}/memory.reclaim")
}

pub fn global_available() -> bool {
    Path::new(&reclaim_file()).exists()
}

pub fn global(kb: u64) -> io::Result<bool> {
    match fs::write(reclaim_file(), format!("{}K", kb.max(1))) {
        Ok(()) => Ok(true),
        Err(e) if e.raw_os_error() == Some(EAGAIN) => Ok(false),
        Err(e) => Err(e),
    }
}

pub fn kill_cached(cfg: &Config, plan: &[(&Proc, Verdict)]) -> usize {
    if !cfg.kill_cached {
        return 0;
    }
    let keep: HashSet<u32> = plan
        .iter()
        .filter(|(_, v)| matches!(v, Verdict::Keep(why) if *why != "small"))
        .map(|(p, _)| p.uid)
        .collect();
    let mut seen = HashSet::new();
    let mut killed = 0;
    for (p, verdict) in plan {
        if killed >= cfg.max_kill {
            break;
        }
        if *verdict != Verdict::Killable || keep.contains(&p.uid) || !seen.insert(&p.package) {
            continue;
        }
        match Command::new("cmd")
            .args(["activity", "kill", &p.package])
            .status()
        {
            Ok(s) if s.success() => killed += 1,
            Ok(s) => log(&format!("am kill {} exit={:?}", p.package, s.code())),
            Err(e) => log(&format!("am kill {} failed: {e}", p.package)),
        }
    }
    killed
}

pub fn trim_caches() {
    match Command::new("pm")
        .args(["trim-caches", "512M", "internal"])
        .status()
    {
        Ok(s) => log(&format!("cache trim exit={:?}", s.code())),
        Err(e) => log(&format!("cache trim failed: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_private_anonymous() {
        assert_eq!(
            parse_map("1000-3000 rw-p 00000000 00:00 0 [anon:libc_malloc]"),
            Some((0x1000, 0x2000))
        );
        assert!(parse_map("1000-3000 rw-p 00000000 00:00 0 [stack]").is_none());
        assert!(parse_map("1000-3000 r-xp 00000000 08:01 42 /system/lib.so").is_none());
    }
}
