use crate::config::Config;
use crate::monitor::{
    apps::{self, Session},
    psi, scan,
};
use crate::platform::{oem, sys};
use crate::policy;
use crate::reclaim::guard::{self, Verdict};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command as Cmd;
use std::thread::sleep;
use std::time::Duration;

pub enum Command {
    Run,
    Status,
    DryRun,
    Service(u64),
    Kill { target: String, force: bool },
    Info,
    Write(String),
    Help,
}

pub struct Args {
    pub command: Command,
    pub dir: PathBuf,
}

const MODDIR: &str = "/data/adb/modules/astramem";

pub const HELP: &str = concat!(
    "usage: unitrd <moddir> | <cmd> [args] | [flags]\n",
    "\n",
    "  <moddir>               start daemon for module dir\n",
    "  status                 show daemon status\n",
    "  dry-run [moddir]       run dry-run check\n",
    "  --service [ms]         live process monitor\n",
    "  --info                 daemon status summary\n",
    "  --kill <pkg|pid> [-f]  kill package or pid (-f: force)\n",
    "  -W config=KEY=VAL      set config key\n",
    "\n",
    "config keys (empty value = default):\n",
);

pub fn parse(args: impl Iterator<Item = String>) -> Args {
    let args: Vec<String> = args.collect();
    let second = args.get(1).cloned();
    let mut dir = MODDIR.to_string();
    let command = match args.first().map(String::as_str) {
        Some("--service") => {
            let ms = second.and_then(|v| v.parse().ok()).unwrap_or(1000u64);
            Command::Service(ms.clamp(200, 60_000))
        }
        Some("--kill") => match second {
            Some(target) => Command::Kill {
                target,
                force: args.iter().any(|a| a == "-force"),
            },
            None => Command::Help,
        },
        Some("--info") => Command::Info,
        Some("-W") => match second.as_deref().and_then(|v| v.strip_prefix("config=")) {
            Some(assignment) => Command::Write(assignment.to_string()),
            None => Command::Help,
        },
        Some("status") => {
            dir = second.unwrap_or(dir);
            Command::Status
        }
        Some("dry-run") => {
            dir = second.unwrap_or(dir);
            Command::DryRun
        }
        Some(path) if !path.starts_with('-') => {
            dir = path.to_string();
            Command::Run
        }
        _ => Command::Help,
    };
    Args {
        command,
        dir: PathBuf::from(dir),
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Flag,
    Int(u64, u64),
    IntOrRom(u64, u64),
    Decimal,
    Ratio,
    Packages,
}

const KEYS: &[(&str, Kind)] = &[
    ("START_PCT", Kind::Int(45, 95)),
    ("STOP_PCT", Kind::Int(40, 90)),
    ("CHECK_SECS", Kind::Int(5, 120)),
    ("GAP_SECS", Kind::Int(5, 600)),
    ("LOG_MAX_KB", Kind::Int(64, 8192)),
    ("PSI_TRIGGER", Kind::Decimal),
    ("MAX_PSI", Kind::Decimal),
    ("MAX_PSI_FULL", Kind::Decimal),
    ("PROTECT", Kind::Packages),
    ("KEEP_RECENT", Kind::Int(0, 16)),
    ("LOCK_SECS", Kind::Int(60, 86_400)),
    ("KEEPALIVE", Kind::Flag),
    ("MAX_CACHED_PROCESSES", Kind::Int(16, 256)),
    ("BYPASS_STANDBY", Kind::Flag),
    ("PHANTOM_FIX", Kind::Flag),
    ("PROCESS_PAGEOUT", Kind::Flag),
    ("MIN_ADJ_PAGEOUT", Kind::Int(700, 1000)),
    ("MAX_PAGEOUT", Kind::Int(1, 64)),
    ("MIN_RSS_MB", Kind::Int(8, 2048)),
    ("PAGEOUT_INTERVAL_SECS", Kind::Int(30, 3600)),
    ("MIN_SWAP_FREE_PCT", Kind::Int(0, 90)),
    ("GLOBAL_RECLAIM", Kind::Flag),
    ("MAX_CHUNKS", Kind::Int(1, 16)),
    ("KILL_CACHED", Kind::Flag),
    ("MAX_KILL", Kind::Int(0, 32)),
    ("CLEAN_CACHE", Kind::Flag),
    ("TUNE", Kind::Flag),
    ("SWAPPINESS", Kind::IntOrRom(0, 200)),
    ("PAGE_CLUSTER", Kind::IntOrRom(0, 7)),
    ("WATERMARK_SCALE_FACTOR", Kind::IntOrRom(10, 200)),
    ("VFS_CACHE_PRESSURE", Kind::IntOrRom(50, 200)),
    ("MGLRU", Kind::Flag),
    ("MGLRU_MIN_TTL_MS", Kind::Int(0, 5000)),
    ("DAMON", Kind::Flag),
    ("LMK_FIX", Kind::Flag),
    ("LMK_SWAP_COMPRESSION_RATIO", Kind::Ratio),
];

fn hint(kind: Kind) -> String {
    match kind {
        Kind::Flag => "0|1".into(),
        Kind::Int(lo, hi) => format!("{lo}-{hi}"),
        Kind::IntOrRom(lo, hi) => format!("{lo}-{hi}|rom"),
        Kind::Decimal => "0.1-100".into(),
        Kind::Ratio => "number".into(),
        Kind::Packages => "package list".into(),
    }
}

pub fn help() {
    print!("{HELP}");
    for (key, kind) in KEYS {
        println!("  {key:<28} {}", hint(*kind));
    }
}

fn state_name(adj: i32) -> &'static str {
    match adj {
        i32::MIN..=0 => "FOREGROUND",
        1..=250 => "ACTIVE",
        251..=699 => "SERVICE",
        700..=899 => "PREVIOUS",
        _ => "CACHED",
    }
}

pub fn service(dir: &Path, ms: u64) {
    let mut protect = Config::load(dir).protect;
    protect.extend(oem::auto_protect());
    loop {
        let locked = apps::read_locks();
        let mut procs = scan::all();
        procs.sort_by(|a, b| a.adj.cmp(&b.adj).then(b.rss_kb.cmp(&a.rss_kb)));
        print!("\x1b[2J\x1b[H");
        if let Some(m) = sys::memory() {
            println!(
                "RAM {}% | free {}MB | swap free {}MB | refresh {ms}ms",
                policy::used_pct(&m),
                m.available / 1024,
                m.swap_free / 1024
            );
        }
        println!("{:>6} {:<10} {:>5} {:<4} APP", "PID", "STATE", "MB", "LOCK");
        for p in procs.iter().take(30) {
            let lock = if protect.contains(&p.package) {
                "PROT"
            } else if locked.contains(&p.package) {
                "YES"
            } else {
                "-"
            };
            println!(
                "{:>6} {:<10} {:>5} {:<4} {}",
                p.pid,
                state_name(p.adj),
                p.rss_kb / 1024,
                lock,
                p.package
            );
        }
        println!("Press Ctrl+C to exit");
        sleep(Duration::from_millis(ms));
    }
}

pub fn kill(dir: &Path, target: &str, force: bool) {
    let procs = scan::all();
    let pid: Option<u32> = target.parse().ok();
    let Some(package) = procs
        .iter()
        .find(|p| pid.map_or(p.package == target, |n| p.pid == n))
        .map(|p| p.package.clone())
    else {
        println!("{target}: not a running app process");
        return;
    };
    if !apps::valid(&package) {
        println!("{package}: invalid package name");
        return;
    }
    let mut protect = Config::load(dir).protect;
    protect.extend(oem::auto_protect());
    let active = procs
        .iter()
        .any(|p| p.package == package && p.adj <= 250);
    let guarded = protect.contains(&package) || active || apps::read_locks().contains(&package);
    if guarded && !force {
        println!("{package} is locked or active. Add -force if you are sure.");
        return;
    }
    let ok = if force {
        Cmd::new("am").args(["force-stop", &package]).status()
    } else {
        Cmd::new("cmd").args(["activity", "kill", &package]).status()
    };
    sleep(Duration::from_millis(700));
    let alive = scan::all().iter().any(|p| p.package == package);
    println!(
        "{package}: command={} still_running={alive}",
        if ok.is_ok_and(|s| s.success()) { "ok" } else { "failed" }
    );
}

pub fn info(dir: &Path) {
    println!("AstraMem {}", env!("CARGO_PKG_VERSION"));
    match sys::daemon_pid() {
        Some(pid) => {
            let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
            println!(
                "daemon: running pid={pid} rss={}KB",
                sys::field(&status, "VmRSS").unwrap_or(0)
            );
        }
        None => println!("daemon: STOPPED (or not root)"),
    }
    println!("module: {}", dir.display());
    println!("locked apps: {}", apps::read_locks().join(" "));
    status(dir);
    let log = fs::read_to_string("/data/local/tmp/astramem.log").unwrap_or_default();
    let lines: Vec<&str> = log.lines().collect();
    for line in &lines[lines.len().saturating_sub(5)..] {
        println!("{line}");
    }
}

pub fn status(dir: &Path) {
    let cfg = Config::load(dir);
    let Some(m) = sys::memory() else {
        println!("cannot read meminfo");
        return;
    };
    println!(
        "used={}% start={}% stop={}%",
        policy::used_pct(&m),
        cfg.start_pct,
        cfg.stop_pct
    );
    println!(
        "available={}MB swap_free={}/{}MB",
        m.available / 1024,
        m.swap_free / 1024,
        m.swap_total / 1024
    );
    println!("psi some={:?} full={:?}", psi::some_avg10(), psi::full_avg10());
}

pub fn dry_run(dir: &Path) {
    let mut cfg = Config::load(dir);
    cfg.protect.extend(oem::auto_protect());
    let mut session = Session::default();
    session.refresh();
    println!("recents_ok={} protect={}", session.ready, cfg.protect.join(","));
    let procs = scan::all();
    for (p, verdict) in guard::classify(&procs, &session, &cfg) {
        let label = match verdict {
            Verdict::Keep(why) => format!("KEEP ({why})"),
            Verdict::CompactOnly => "COMPACT ONLY".into(),
            Verdict::Pageout => "COMPACT/PAGEOUT".into(),
            Verdict::Killable => "COMPACT/PAGEOUT/KILL (OPT-IN)".into(),
        };
        println!(
            "{:>6} adj={:>4} rss={:>5}MB {} -> {}",
            p.pid,
            p.adj,
            p.rss_kb / 1024,
            p.package,
            label
        );
    }
}

fn validate(assignment: &str) -> Result<(&str, String), String> {
    let (key, value) = assignment
        .split_once('=')
        .ok_or("expected KEY=VALUE")?;
    let (key, value) = (key.trim(), value.trim());
    let Some(&(_, kind)) = KEYS.iter().find(|(name, _)| *name == key) else {
        return Err(format!("{key} is not an editable key"));
    };
    if let Kind::Packages = kind {
        let names: Vec<&str> = value.split_whitespace().collect();
        return match names.iter().find(|n| !apps::valid(n)) {
            Some(bad) => Err(format!("invalid package name: {bad}")),
            None => Ok((key, names.join(" "))),
        };
    }
    if value.is_empty() {
        return Ok((key, String::new()));
    }
    let decimal = value
        .parse::<f32>()
        .ok()
        .filter(|_| value.chars().all(|c| c.is_ascii_digit() || c == '.'));
    let ok = match kind {
        Kind::Flag => value == "0" || value == "1",
        Kind::Int(lo, hi) => value.parse::<u64>().is_ok_and(|n| (lo..=hi).contains(&n)),
        Kind::IntOrRom(lo, hi) => {
            value == "rom" || value.parse::<u64>().is_ok_and(|n| (lo..=hi).contains(&n))
        }
        Kind::Decimal => decimal.is_some_and(|n| (0.1..=100.0).contains(&n)),
        Kind::Ratio => decimal.is_some(),
        Kind::Packages => false,
    };
    if ok {
        Ok((key, value.to_string()))
    } else {
        Err(format!("{key} must be {}", hint(kind)))
    }
}

fn set_key(text: &str, key: &str, value: &str) -> String {
    let line = if value.is_empty() && key != "PROTECT" {
        format!("# {key}=")
    } else {
        format!("{key}={value}")
    };
    let mut found = false;
    let mut out = String::new();
    for old in text.lines() {
        let bare = old.trim_start().trim_start_matches('#').trim_start();
        if bare.split_once('=').is_some_and(|(k, _)| k.trim() == key) {
            if !found {
                out.push_str(&line);
                out.push('\n');
            }
            found = true;
        } else {
            out.push_str(old);
            out.push('\n');
        }
    }
    if !found {
        out.push_str(&line);
        out.push('\n');
    }
    out
}

pub fn write_config(dir: &Path, assignment: &str) {
    let (key, value) = match validate(assignment) {
        Ok(pair) => pair,
        Err(e) => return println!("rejected: {e}"),
    };
    let path = dir.join("config.conf");
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) => return println!("cannot read {}: {e} (run as root)", path.display()),
    };
    let temp = dir.join("config.conf.tmp");
    let saved = fs::write(&temp, set_key(&text, key, &value))
        .and_then(|()| fs::rename(&temp, &path));
    if let Err(e) = saved {
        return println!("cannot write {}: {e}", path.display());
    }
    let cfg = Config::load(dir);
    println!(
        "saved {key}={value} (effective start={}% stop={}%)",
        cfg.start_pct, cfg.stop_pct
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_documented_keys_are_accepted() {
        assert!(validate("GAP_SECS=30").is_ok());
        assert!(validate("UNKNOWN_KEY=1").is_err());
        assert!(validate("LMK_FIX=1").is_ok());
        assert!(validate("WATERMARK_SCALE_FACTOR=rom").is_ok());
        assert!(validate("SWAPPINESS=500").is_err());
        assert!(validate("STOP_PCT=5").is_err());
        assert!(validate("PROTECT=com.a.b\nTUNE=9").is_err());
    }

    #[test]
    fn replaces_commented_line_once() {
        let out = set_key("# STOP_PCT=\nGAP_SECS=15\n", "STOP_PCT", "60");
        assert_eq!(out, "STOP_PCT=60\nGAP_SECS=15\n");
    }
}
