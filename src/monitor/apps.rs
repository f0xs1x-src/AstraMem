use crate::config::Config;
use crate::monitor::scan::{self, Proc};
use crate::util::logger::log;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::process::Command;
use std::time::Instant;

const PACKAGES: &str = "/data/system/packages.list";

#[derive(Default)]
pub struct Session {
    pub recents: Vec<String>,
    pub ready: bool,
    uids: HashMap<String, u32>,
    pub locked: HashMap<String, Instant>,
}

const LOCKS: &str = "/data/local/tmp/astramem.locks";

pub fn read_locks() -> Vec<String> {
    fs::read_to_string(LOCKS)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

pub fn valid(pkg: &str) -> bool {
    pkg.contains('.')
        && !pkg.starts_with('.')
        && !pkg.contains("..")
        && pkg.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
}

fn parse_recents(text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    text.split("realActivity=")
        .skip(1)
        .filter_map(|part| part.trim_start_matches('{').split_once('/'))
        .map(|(pkg, _)| pkg.trim().to_string())
        .filter(|pkg| valid(pkg) && seen.insert(pkg.clone()))
        .collect()
}

fn parse_packages(text: &str) -> HashMap<String, u32> {
    text.lines()
        .filter_map(|line| {
            let mut f = line.split_whitespace();
            Some((f.next()?.to_string(), f.next()?.parse().ok()?))
        })
        .collect()
}

impl Session {
    pub fn refresh(&mut self) {
        if let Ok(text) = fs::read_to_string(PACKAGES) {
            self.uids = parse_packages(&text);
        }
        let list = Command::new("dumpsys")
            .args(["activity", "recents"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| parse_recents(&String::from_utf8_lossy(&o.stdout)))
            .unwrap_or_default();
        if list.is_empty() {
            self.ready = false;
            log("recents unavailable; kill disabled, keep previous list");
        } else {
            self.recents = list;
            self.ready = true;
        }
    }

    pub fn observe(&mut self, procs: &[Proc], lock_secs: u64) -> Vec<String> {
        let now = Instant::now();
        let before = self.locked.len();
        self.locked.retain(|_, at| at.elapsed().as_secs() < lock_secs);
        let mut changed = self.locked.len() != before;
        let mut fresh = Vec::new();
        for p in procs {
            if valid(&p.package)
                && (p.adj <= 250 || scan::is_top_app(p.pid))
                && self.locked.insert(p.package.clone(), now).is_none()
            {
                fresh.push(p.package.clone());
                changed = true;
            }
        }
        if changed {
            let list: Vec<&str> = self.locked.keys().map(String::as_str).collect();
            let _ = fs::write(LOCKS, list.join("\n"));
        }
        fresh
    }

    pub fn uid_of(&self, package: &str) -> Option<u32> {
        self.uids.get(package).copied()
    }

    pub fn contains(&self, package: &str) -> bool {
        self.recents.iter().any(|p| p == package)
    }

    pub fn recents_has(&self, package: &str, cfg: &Config) -> bool {
        self.recents
            .iter()
            .filter(|p| !cfg.protect.contains(p))
            .take(cfg.keep_recent)
            .any(|p| p == package)
    }

    #[cfg(test)]
    pub fn fake(recents: &[&str], uids: &[(&str, u32)]) -> Self {
        Self {
            recents: recents.iter().map(|s| s.to_string()).collect(),
            ready: true,
            uids: uids.iter().map(|(p, u)| (p.to_string(), *u)).collect(),
            locked: HashMap::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recents_keeps_order_without_duplicates() {
        let out = "realActivity={a.b/.Main}\n realActivity=c.d/c.d.X\n realActivity={a.b/.Other}";
        assert_eq!(parse_recents(out), ["a.b", "c.d"]);
    }
}
