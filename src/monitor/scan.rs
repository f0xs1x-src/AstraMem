use crate::platform::sys;
use std::fs;
use std::os::unix::fs::MetadataExt;

#[derive(Clone)]
pub struct Proc {
    pub pid: u32,
    pub uid: u32,
    pub adj: i32,
    pub rss_kb: u64,
    pub package: String,
    pub process_name: String,
}

fn inspect(pid: u32) -> Option<Proc> {
    let uid = fs::metadata(format!("/proc/{pid}")).ok()?.uid() % 100_000;
    if !(10_000..20_000).contains(&uid) {
        return None;
    }
    let read = |f: &str| fs::read_to_string(format!("/proc/{pid}/{f}")).ok();
    let adj: i32 = read("oom_score_adj")?.trim().parse().ok()?;
    let status = read("status")?;
    let rss_kb = sys::field(&status, "VmRSS")?;
    let cmdline = read("cmdline")?;
    let process_name = cmdline.split('\0').next()?.trim().to_string();
    let package = process_name.split(':').next()?.trim().to_string();
    (!package.is_empty()).then_some(Proc {
        pid,
        uid,
        adj,
        rss_kb,
        package,
        process_name,
    })
}

pub fn all() -> Vec<Proc> {
    let Ok(dir) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    dir.flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .filter_map(inspect)
        .collect()
}

pub fn is_top_app(pid: u32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/cpuset")).is_ok_and(|s| s.trim() == "/top-app")
}
