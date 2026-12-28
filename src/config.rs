use std::collections::HashMap;
use std::fs;
use std::path::Path;

const GB: u64 = 1024 * 1024;

pub struct Config {
    pub start_pct: u64,
    pub stop_pct: u64,
    pub check_secs: u64,
    pub log_max_kb: u64,
    pub gap_secs: u64,
    pub max_chunks: u64,
    pub max_pageout: usize,
    pub pageout_interval_secs: u64,
    pub min_swap_free_pct: u64,
    pub max_psi: f32,
    pub max_psi_full: f32,
    pub psi_trigger: f32,
    pub min_rss_kb: u64,
    pub min_adj_pageout: i32,
    pub keep_recent: usize,
    pub max_kill: usize,
    pub clean_cache: bool,
    pub kill_cached: bool,
    pub process_pageout: bool,
    pub global_reclaim: bool,
    pub keepalive: bool,
    pub lock_secs: u64,
    pub bypass_standby: bool,
    pub phantom_fix: bool,
    pub max_cached_processes: Option<u64>,
    pub tune: bool,
    pub mglru: bool,
    pub mglru_min_ttl_ms: u64,
    pub damon: bool,
    pub swappiness: Option<u64>,
    pub page_cluster: Option<u64>,
    pub watermark_scale: Option<u64>,
    pub vfs_cache_pressure: Option<u64>,
    pub lmk_fix: bool,
    pub lmk_swap_ratio: Option<String>,
    pub protect: Vec<String>,
}

impl Config {
    pub fn load(dir: &Path) -> Self {
        let text = fs::read_to_string(dir.join("config.conf")).unwrap_or_default();
        let total = crate::platform::sys::memory().map_or(8 * GB, |m| m.total);
        Self::parse(&text, total)
    }

    pub fn parse(text: &str, total_kb: u64) -> Self {
        let mut map = HashMap::<&str, &str>::new();
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("");
            if let Some((k, v)) = line.split_once('=') {
                map.insert(k.trim(), v.trim());
            }
        }
        let num = |k: &str, d: u64| map.get(k).and_then(|v| v.parse().ok()).unwrap_or(d);
        let opt = |k: &str, lo: u64, hi: u64| {
            map.get(k)
                .and_then(|v| v.parse::<u64>().ok())
                .filter(|v| (lo..=hi).contains(v))
        };
        let float = |k: &str, d: f32| {
            map.get(k)
                .and_then(|v| v.parse::<f32>().ok())
                .unwrap_or(d)
                .clamp(0.1, 100.0)
        };
        let flag = |k: &str, d: bool| {
            map.get(k)
                .and_then(|v| v.parse::<u8>().ok())
                .map_or(d, |v| v != 0)
        };

        let (start, stop, pageout, chunks, rss, recent) = match total_kb {
            t if t <= 4 * GB => (75, 62, 24, 4, 16, 2),
            t if t <= 6 * GB => (70, 57, 32, 6, 24, 3),
            t if t <= 8 * GB => (65, 52, 48, 8, 24, 3),
            _ => (62, 50, 64, 8, 32, 4),
        };
        let stop_pct = num("STOP_PCT", stop).clamp(40, 90);
        let start_pct = num("START_PCT", start).clamp(stop_pct + 5, 95);

        let (swappiness, watermark, ttl) = match total_kb {
            t if t <= 4 * GB => (100, 30, 0),
            t if t <= 6 * GB => (100, 25, 0),
            t if t <= 8 * GB => (90, 20, 500),
            _ => (70, 15, 1000),
        };
        let tune = flag("TUNE", false);
        let auto = |k: &str, d: u64, lo: u64, hi: u64| match map.get(k) {
            Some(v) if !v.is_empty() => opt(k, lo, hi),
            _ => tune.then_some(d),
        };
        Self {
            start_pct,
            stop_pct,
            check_secs: num("CHECK_SECS", 5).clamp(5, 120),
            log_max_kb: num("LOG_MAX_KB", 256).clamp(64, 8192),
            gap_secs: num("GAP_SECS", 15).clamp(5, 600),
            max_chunks: num("MAX_CHUNKS", chunks).clamp(1, 16),
            max_pageout: num("MAX_PAGEOUT", pageout).clamp(1, 64) as usize,
            pageout_interval_secs: num("PAGEOUT_INTERVAL_SECS", 120).clamp(30, 3600),
            min_swap_free_pct: num("MIN_SWAP_FREE_PCT", 20).min(90),
            max_psi: float("MAX_PSI", 25.0),
            max_psi_full: float("MAX_PSI_FULL", 8.0),
            psi_trigger: float("PSI_TRIGGER", 10.0),
            min_rss_kb: num("MIN_RSS_MB", rss).clamp(8, 2048) * 1024,
            min_adj_pageout: num("MIN_ADJ_PAGEOUT", 900).clamp(700, 1000) as i32,
            keep_recent: num("KEEP_RECENT", recent).min(16) as usize,
            max_kill: num("MAX_KILL", 12).min(32) as usize,
            clean_cache: flag("CLEAN_CACHE", false),
            kill_cached: flag("KILL_CACHED", false),
            process_pageout: flag("PROCESS_PAGEOUT", true),
            global_reclaim: flag("GLOBAL_RECLAIM", true),
            keepalive: flag("KEEPALIVE", false),
            lock_secs: num("LOCK_SECS", 900).clamp(60, 86_400),
            bypass_standby: flag("BYPASS_STANDBY", true),
            phantom_fix: flag("PHANTOM_FIX", false),
            max_cached_processes: opt("MAX_CACHED_PROCESSES", 16, 256),
            tune,
            mglru: flag("MGLRU", false),
            mglru_min_ttl_ms: num("MGLRU_MIN_TTL_MS", ttl).min(5000),
            damon: flag("DAMON", false),
            swappiness: auto("SWAPPINESS", swappiness, 0, 200),
            page_cluster: auto("PAGE_CLUSTER", 0, 0, 7),
            watermark_scale: auto("WATERMARK_SCALE_FACTOR", watermark, 10, 200),
            vfs_cache_pressure: opt("VFS_CACHE_PRESSURE", 50, 200),
            lmk_fix: flag("LMK_FIX", false),
            lmk_swap_ratio: map
                .get("LMK_SWAP_COMPRESSION_RATIO")
                .filter(|v| !v.is_empty())
                .map(|v| v.to_string()),
            protect: map
                .get("PROTECT")
                .map(|v| v.split_whitespace().map(str::to_string).collect())
                .unwrap_or_default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_comments_and_clamps() {
        let c = Config::parse("STOP_PCT=60 # x\nSTART_PCT=10\nPROTECT=a.b c.d", 8 * GB);
        assert_eq!((c.start_pct, c.stop_pct), (65, 60));
        assert_eq!(c.protect, ["a.b", "c.d"]);
        assert!(c.swappiness.is_none());
    }

    #[test]
    fn tuning_follows_ram_size_and_respects_overrides() {
        let small = Config::parse("TUNE=1", 4 * GB);
        assert_eq!((small.swappiness, small.mglru_min_ttl_ms), (Some(100), 0));
        let large = Config::parse("TUNE=1\nSWAPPINESS=rom\nWATERMARK_SCALE_FACTOR=40", 12 * GB);
        assert_eq!((large.swappiness, large.watermark_scale), (None, Some(40)));
        assert_eq!(large.mglru_min_ttl_ms, 1000);
    }
}
