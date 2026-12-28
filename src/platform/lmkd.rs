use crate::config::Config;
use crate::platform::oem::{getprop, output};
use crate::util::logger::log;
use crate::util::storage::{state_file, write_atomic};
use std::fs;
use std::path::Path;
use std::process::Command;

const KEY: &str = "ro.lmk.swap_compression_ratio";
const PHANTOM: &str = "settings_enable_monitor_phantom_procs";
const NS: &str = "activity_manager";
const CACHED_KEY: &str = "max_cached_processes";

fn run(cmd: &str, args: &[&str]) -> bool {
    Command::new(cmd)
        .args(args)
        .status()
        .is_ok_and(|s| s.success())
}

pub fn apply(cfg: &Config, dir: &Path) {
    if !cfg.lmk_fix || !getprop("ro.product.manufacturer").eq_ignore_ascii_case("samsung") {
        return;
    }
    let Some(value) = cfg.lmk_swap_ratio.as_deref() else {
        log("LMK_FIX on but LMK_SWAP_COMPRESSION_RATIO empty; nothing changed");
        return;
    };
    if !value.chars().all(|c| c.is_ascii_digit() || c == '.') {
        log("LMK swap compression ratio rejected: not numeric");
        return;
    }
    let backup = dir.join(".astramem-lmkd.orig");
    if !backup.exists() {
        let old = getprop(KEY);
        let old = if old.is_empty() { "__UNSET__" } else { &old };
        let _ = write_atomic(&backup, old);
    }
    if run("resetprop", &[KEY, value]) {
        run("resetprop", &["lmkd.reinit", "1"]);
        log(&format!("lmkd {KEY}={value}"));
    } else {
        log("resetprop unavailable or rejected");
    }
}

pub fn restore(dir: &Path) {
    let backup = dir.join(".astramem-lmkd.orig");
    let Ok(old) = fs::read_to_string(&backup) else {
        return;
    };
    let old = old.trim();
    let ok = if old == "__UNSET__" {
        run("resetprop", &["-d", KEY])
    } else {
        run("resetprop", &[KEY, old])
    };
    if ok {
        run("resetprop", &["lmkd.reinit", "1"]);
    }
    let _ = fs::remove_file(backup);
}

pub fn keepalive_signature(cfg: &Config) -> String {
    format!(
        "{}|{}|{:?}|{}",
        cfg.phantom_fix,
        cfg.keepalive,
        cfg.max_cached_processes,
        cfg.protect.join(" ")
    )
}

pub fn apply_keepalive(cfg: &Config) {
    if cfg.phantom_fix {
        let backup = state_file("phantom.orig");
        let current = output("settings", &["get", "global", PHANTOM]);
        if !current.is_empty() && current != "false" {
            if !backup.exists() {
                let _ = write_atomic(&backup, &current);
            }
            run("settings", &["put", "global", PHANTOM, "false"]);
        }
    }
    if !cfg.keepalive {
        return;
    }
    if let Some(wanted) = cfg.max_cached_processes {
        let wanted = wanted.to_string();
        let current = output("device_config", &["get", NS, CACHED_KEY]);
        let backup = state_file("cached.orig");
        if !current.is_empty() && current != wanted {
            if !backup.exists() {
                let _ = write_atomic(&backup, &current);
            }
            if run("device_config", &["put", NS, CACHED_KEY, &wanted]) {
                log(&format!("{CACHED_KEY}: {current} -> {wanted}"));
            }
        }
    }

    let backup = state_file("whitelist.added");
    let mut added = fs::read_to_string(&backup).unwrap_or_default();
    let listed = output("cmd", &["deviceidle", "whitelist"]);
    for pkg in &cfg.protect {
        let present = listed.lines().any(|l| l.split(',').nth(1) == Some(pkg.as_str()));
        if !present
            && crate::monitor::apps::valid(pkg)
            && run("cmd", &["deviceidle", "whitelist", &format!("+{pkg}")])
            && !added.lines().any(|l| l == pkg)
        {
            added.push_str(pkg);
            added.push('\n');
        }
    }
    let _ = write_atomic(&backup, &added);
}

pub fn keep_active(pkg: &str) {
    run("cmd", &["activity", "set-standby-bucket", pkg, "active"]);
}

pub fn restore_keepalive() {
    let phantom = state_file("phantom.orig");
    if let Ok(old) = fs::read_to_string(&phantom) {
        let old = old.trim();
        let ok = if old == "null" {
            run("settings", &["delete", "global", PHANTOM])
        } else {
            run("settings", &["put", "global", PHANTOM, old])
        };
        if ok {
            let _ = fs::remove_file(phantom);
        }
    }
    let cached = state_file("cached.orig");
    if let Ok(old) = fs::read_to_string(&cached) {
        let old = old.trim();
        let ok = if old == "null" {
            run("device_config", &["delete", NS, CACHED_KEY])
        } else {
            run("device_config", &["put", NS, CACHED_KEY, old])
        };
        if ok {
            let _ = fs::remove_file(cached);
        }
    }
    let added = state_file("whitelist.added");
    if let Ok(list) = fs::read_to_string(&added) {
        for pkg in list.lines() {
            run("cmd", &["deviceidle", "whitelist", &format!("-{pkg}")]);
        }
        let _ = fs::remove_file(added);
    }
}
