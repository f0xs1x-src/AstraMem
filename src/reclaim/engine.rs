use super::guard::Verdict;
use crate::config::Config;
use crate::monitor::scan::Proc;
use crate::platform::sys::CGROOT;
use crate::util::logger::log;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader};
use std::os::raw::{c_int, c_long};
use std::path::Path;
use std::process::Command;

const SYS_PIDFD_OPEN: c_long = 434;
const SYS_PROCESS_MADVISE: c_long = 440;
const MADV_COLD: c_int = 20;
const MADV_PAGEOUT: c_int = 21;
const BATCH: usize = 1024;
const MAX_VA: u64 = 8 * 1024 * 1024 * 1024;
const ENOSYS: i32 = 38;
const EINVAL: i32 = 22;
const EAGAIN: i32 = 11;

#[repr(C)]
#[derive(Clone, Copy)]
struct IoVec {
    base: usize,
    len: usize,
}

extern "C" {
    fn syscall(number: c_long, ...) -> c_long;
    fn close(fd: c_int) -> c_int;
    fn getpagesize() -> c_int;
}

fn page_size() -> usize {
    unsafe { getpagesize() }.max(4096) as usize
}

fn max_rw_count(page: usize) -> usize {
    (i32::MAX as usize) & !(page - 1)
}

fn parse_map(line: &str, full: bool) -> Option<(IoVec, c_int)> {
    let mut fields = line.split_whitespace();
    let (start, end) = fields.next()?.split_once('-')?;
    let perms = fields.next()?;
    let _offset = fields.next()?;
    let _device = fields.next()?;
    let inode = fields.next()?.parse::<u64>().ok()?;
    let flags = perms.as_bytes();
    if flags.len() != 4 {
        return None;
    }
    let shared = flags[3] == b's';
    let advice = if full {
        if inode == 0 && !shared { MADV_PAGEOUT } else { MADV_COLD }
    } else if inode > 0 && !shared {
        MADV_COLD
    } else {
        return None;
    };
    let base = usize::from_str_radix(start, 16).ok()?;
    let finish = usize::from_str_radix(end, 16).ok()?;
    let len = finish.checked_sub(base)?;
    (len > 0).then_some((IoVec { base, len }, advice))
}

fn legacy(pid: u32, full: bool) -> io::Result<()> {
    let file = format!("/proc/{pid}/reclaim");
    let mode = if full { "all" } else { "file" };
    if Path::new(&file).exists() && fs::write(&file, mode).is_ok() {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "process_madvise unavailable and procfs reclaim rejected",
    ))
}

fn consume(batch: &mut [IoVec], mut bytes: usize) -> usize {
    let mut index = 0;
    let mut consumed = 0;
    while index < batch.len() && bytes > 0 {
        if bytes >= batch[index].len {
            bytes -= batch[index].len;
            consumed += batch[index].len;
            batch[index].len = 0;
            index += 1;
        } else {
            batch[index].base += bytes;
            batch[index].len -= bytes;
            consumed += bytes;
            bytes = 0;
        }
    }
    consumed
}

fn advise_ranges(
    fd: c_int,
    pid: u32,
    min_adj: i32,
    ranges: &mut [IoVec],
    advice: c_int,
) -> io::Result<u64> {
    let mut total_done = 0u64;
    let page = page_size();
    let max_bytes = max_rw_count(page);
    let mut offset = 0usize;
    while offset < ranges.len() {
        let mut end = offset;
        let mut batch_bytes = 0usize;
        while end < ranges.len() && end - offset < BATCH {
            let len = ranges[end].len;
            if end > offset && batch_bytes.saturating_add(len) > max_bytes {
                break;
            }
            batch_bytes = batch_bytes.saturating_add(len);
            end += 1;
        }
        let batch = &mut ranges[offset..end];
        offset = end;
        let mut first = 0usize;
        while first < batch.len() {
            if !super::guard::still_compactable(pid, min_adj) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "process became active during compaction",
                ));
            }
            while first < batch.len() && batch[first].len == 0 {
                first += 1;
            }
            if first == batch.len() {
                break;
            }
            let bytes: usize = batch[first..].iter().map(|v| v.len).sum();
            let result = unsafe {
                syscall(
                    SYS_PROCESS_MADVISE,
                    fd,
                    batch[first..].as_ptr(),
                    (batch.len() - first) as c_int,
                    advice,
                    0 as c_int,
                )
            };
            if result < 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() == Some(EINVAL) {
                    batch[first].len = 0;
                    first += 1;
                    continue;
                }
                return Err(error);
            }
            if result == 0 {
                batch[first].len = 0;
                first += 1;
                continue;
            }
            let done = (result as usize).min(bytes);
            let advance = if done < bytes {
                done.saturating_add(page).min(bytes)
            } else {
                done
            };
            let used = consume(&mut batch[first..], advance);
            if used == 0 {
                break;
            }
            total_done = total_done.saturating_add(used as u64);
        }
    }
    Ok(total_done)
}

fn compact_native(pid: u32, full: bool, min_adj: i32) -> io::Result<u64> {
    let mut maps = BufReader::new(File::open(format!("/proc/{pid}/maps"))?);
    let mut line = String::new();
    let mut pageout = Vec::new();
    let mut cold = Vec::new();
    let mut total = 0u64;
    let max_range = max_rw_count(page_size());
    loop {
        line.clear();
        if maps.read_line(&mut line)? == 0 {
            break;
        }
        let Some((mut range, advice)) = parse_map(&line, full) else {
            continue;
        };
        while range.len > 0 && total < MAX_VA {
            let remaining = MAX_VA.saturating_sub(total).min(usize::MAX as u64) as usize;
            let len = range.len.min(max_range).min(remaining);
            let part = IoVec { base: range.base, len };
            if advice == MADV_PAGEOUT {
                pageout.push(part)
            } else {
                cold.push(part)
            }
            range.base += len;
            range.len -= len;
            total += len as u64;
        }
        if total >= MAX_VA {
            break;
        }
    }
    if !super::guard::still_compactable(pid, min_adj) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "process is no longer eligible for compaction",
        ));
    }
    let fd = unsafe { syscall(SYS_PIDFD_OPEN, pid as c_int, 0 as c_int) };
    if fd < 0 {
        let error = io::Error::last_os_error();
        return if error.raw_os_error() == Some(ENOSYS)
            && super::guard::still_compactable(pid, min_adj)
        {
            legacy(pid, full).map(|_| 0)
        } else {
            Err(error)
        };
    }
    let result: io::Result<u64> = (|| {
        let mut advised = advise_ranges(fd as c_int, pid, min_adj, &mut pageout, MADV_PAGEOUT)?;
        let done = advise_ranges(fd as c_int, pid, min_adj, &mut cold, MADV_COLD)?;
        advised = advised.saturating_add(done);
        Ok(advised)
    })();
    unsafe { close(fd as c_int) };
    match result {
        Err(e) if e.raw_os_error() == Some(ENOSYS)
            && super::guard::still_compactable(pid, min_adj) => legacy(pid, full).map(|_| 0),
        other => other,
    }
}

pub fn compact_app(pid: u32, full: bool, min_adj: i32) -> io::Result<u64> {
    compact_native(pid, full, min_adj)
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

pub fn trim_app(process_name: &str) -> io::Result<()> {
    let status = Command::new("cmd")
        .args(["activity", "send-trim-memory", process_name, "MODERATE"])
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::new(io::ErrorKind::Unsupported, "ActivityManager trim request rejected"))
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
    fn some_only_cools_private_file_mappings() {
        let file = parse_map("1000-3000 rw-p 00000000 08:01 42 /system/lib.so", false).unwrap();
        assert_eq!(file.1, MADV_COLD);
        assert!(parse_map("1000-3000 rw-p 00000000 00:00 0 [anon:libc_malloc]", false).is_none());
        assert!(parse_map("1000-3000 rw-s 00000000 08:01 42 /data/file", false).is_none());
    }

    #[test]
    fn full_pages_out_private_anon_and_cools_other_maps() {
        let anon = parse_map("1000-3000 rw-p 00000000 00:00 0 [anon:libc_malloc]", true).unwrap();
        let file = parse_map("3000-5000 rw-p 00000000 08:01 42 /data/app/base.apk", true).unwrap();
        let shared = parse_map("5000-7000 rw-s 00000000 08:01 42 /dev/ashmem", true).unwrap();
        assert_eq!(anon.1, MADV_PAGEOUT);
        assert_eq!(file.1, MADV_COLD);
        assert_eq!(shared.1, MADV_COLD);
    }

    #[test]
    fn partial_iovec_consumption_advances_without_losing_tail() {
        let mut ranges = [
            IoVec { base: 0x1000, len: 0x2000 },
            IoVec { base: 0x4000, len: 0x1000 },
        ];
        assert_eq!(consume(&mut ranges, 0x2800), 0x2800);
        assert_eq!(ranges[0].len, 0);
        assert_eq!(ranges[1].base, 0x4800);
        assert_eq!(ranges[1].len, 0x800);
    }
}
