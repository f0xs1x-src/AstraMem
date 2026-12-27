use std::fs::{self, OpenOptions};
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};

const PATH: &str = "/data/local/tmp/astramem.log";
const DEFAULT_LIMIT: usize = 256 * 1024;
static MAX_BYTES: AtomicUsize = AtomicUsize::new(DEFAULT_LIMIT);

pub fn set_limit_kb(kb: u64) {
    let bytes = kb.clamp(64, 8192).saturating_mul(1024) as usize;
    MAX_BYTES.store(bytes, Ordering::Relaxed);
}

pub fn log(msg: &str) {
    let up = fs::read_to_string("/proc/uptime").unwrap_or_default();
    let up = up.split('.').next().unwrap_or("?");
    let line = format!("[up {up}s] {msg}\n");
    let limit = MAX_BYTES.load(Ordering::Relaxed);
    let current = fs::metadata(PATH).map(|m| m.len() as usize).unwrap_or(0);

    if current.saturating_add(line.len()) > limit {
        let old = format!("{PATH}.old");
        let _ = fs::remove_file(&old);
        if current > 0 {
            let _ = fs::rename(PATH, old);
        }
    }

    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(PATH) {
        let _ = file.write_all(line.as_bytes());
    }
}
