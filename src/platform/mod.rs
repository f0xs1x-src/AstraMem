pub mod lmkd;
pub mod oem;
pub mod sys;
pub mod tune;

use crate::util::logger::log;
use std::fs;
use std::path::Path;

pub fn report() {
    let kernel = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    log(&format!(
        "device sdk={} abi={} kernel={} ram={}MB",
        oem::getprop("ro.build.version.sdk"),
        oem::getprop("ro.product.cpu.abi"),
        kernel.trim(),
        sys::memory().map_or(0, |m| m.total / 1024)
    ));
    let has = |p: &str| Path::new(p).exists();
    log(&format!(
        "capability psi={} cgroup_reclaim={} mglru={} damon={} zram={}",
        has("/proc/pressure/memory"),
        has("/sys/fs/cgroup/memory.reclaim"),
        has("/sys/kernel/mm/lru_gen/enabled"),
        has("/sys/module/damon_reclaim/parameters/enabled"),
        has("/sys/block/zram0/mm_stat")
    ));
}
