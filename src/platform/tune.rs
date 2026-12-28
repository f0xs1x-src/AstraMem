use crate::config::Config;
use crate::util::logger::log;
use crate::util::storage::write_atomic;
use std::fs;
use std::path::Path;

const BACKUP: &str = ".astramem-tune.orig";

fn read(path: &str) -> Option<String> {
    fs::read_to_string(path).ok().map(|v| v.trim().to_string())
}

fn remember(path: &str, value: &str, backup: &Path) {
    let mut old = fs::read_to_string(backup).unwrap_or_default();
    if old.lines().any(|l| l.split_once('=').is_some_and(|(p, _)| p == path)) {
        return;
    }
    old.push_str(&format!("{path}={value}\n"));
    let _ = write_atomic(backup, &old);
}

fn write_checked(path: &str, value: &str, backup: &Path) {
    let Some(current) = read(path) else { return };
    if current == value {
        return;
    }
    remember(path, &current, backup);
    match fs::write(path, value) {
        Ok(()) => {
            let actual = read(path).unwrap_or_default();
            log(&format!("tune {path}: {current} -> {actual} (req {value})"));
        }
        Err(e) => log(&format!("tune rejected {path}: {e}")),
    }
}

pub fn apply(cfg: &Config, dir: &Path) {
    let backup = dir.join(BACKUP);
    let vm = [
        ("/proc/sys/vm/swappiness", cfg.swappiness),
        ("/proc/sys/vm/page-cluster", cfg.page_cluster),
        ("/proc/sys/vm/watermark_scale_factor", cfg.watermark_scale),
        ("/proc/sys/vm/vfs_cache_pressure", cfg.vfs_cache_pressure),
    ];
    for (path, value) in vm {
        if let Some(v) = value {
            write_checked(path, &v.to_string(), &backup);
        }
    }
    if cfg.mglru {
        let path = "/sys/kernel/mm/lru_gen/enabled";
        let bits = read(path)
            .and_then(|r| u32::from_str_radix(r.trim_start_matches("0x"), 16).ok());
        if let Some(bits) = bits {
            write_checked(path, &format!("0x{:04x}", bits | 1), &backup);
            write_checked(
                "/sys/kernel/mm/lru_gen/min_ttl_ms",
                &cfg.mglru_min_ttl_ms.to_string(),
                &backup,
            );
        }
    }
    if cfg.damon {
        write_checked("/sys/module/damon_reclaim/parameters/enabled", "Y", &backup);
    }
}

pub fn restore(dir: &Path) {
    let backup = dir.join(BACKUP);
    let Ok(text) = fs::read_to_string(&backup) else {
        return;
    };
    for (path, value) in text.lines().filter_map(|l| l.split_once('=')) {
        if let Err(e) = fs::write(path, value) {
            log(&format!("restore failed {path}: {e}"));
        }
    }
    let _ = fs::remove_file(backup);
}
