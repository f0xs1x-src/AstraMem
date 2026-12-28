use crate::util::logger::log;
use std::fs;
use std::path::{Path, PathBuf};

fn read(path: &str) -> String {
    fs::read_to_string(path).map(|v| v.trim().to_string()).unwrap_or_else(|_| "n/a".into())
}

pub fn report() {
    let Ok(entries) = fs::read_dir("/sys/block") else {
        return;
    };
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if ["loop", "ram", "zram", "dm-"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
        {
            continue;
        }
        let base = format!("/sys/block/{name}");
        if !Path::new(&base).exists() {
            continue;
        }
        let class = if name.starts_with("mmcblk") {
            "mmc/eMMC candidate"
        } else if name.starts_with('s') {
            "SCSI/UFS-or-SD candidate"
        } else {
            "block device"
        };
        let vendor = read(&format!("{base}/device/vendor"));
        let model = read(&format!("{base}/device/model"));
        let rev = read(&format!("{base}/device/rev"));
        let read_ahead = read(&format!("{base}/queue/read_ahead_kb"));
        let logical = read(&format!("{base}/queue/logical_block_size"));
        let rotational = read(&format!("{base}/queue/rotational"));
        let scheduler = read(&format!("{base}/queue/scheduler"));
        log(&format!(
            "storage dev={name} class={class} vendor={vendor} model={model} rev={rev} \
             read_ahead_kb={read_ahead} logical_block={logical} rotational={rotational} \
             scheduler={scheduler}"
        ));
    }
    if Path::new("/sys/block/zram0/mm_stat").exists() {
        log(&format!(
            "zram0 mm_stat={} io_stat={} bd_stat={}",
            read("/sys/block/zram0/mm_stat"),
            read("/sys/block/zram0/io_stat"),
            read("/sys/block/zram0/bd_stat")
        ));
    }
}

const STATE_DIR: &str = "/data/adb/astramem";

pub fn state_file(name: &str) -> PathBuf {
    let _ = fs::create_dir_all(STATE_DIR);
    Path::new(STATE_DIR).join(name)
}

pub fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, text)?;
    fs::rename(tmp, path)
}
