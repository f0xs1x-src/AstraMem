use crate::monitor::scan::{self, Proc};
use crate::util::logger::log;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const PACKAGES: &str = "/data/system/packages.list";
const LAUNCHABLE_STALE: Duration = Duration::from_secs(60);

#[derive(Default)]
pub struct Session {
    pub recents: Vec<String>,
    pub ready: bool,
    uids: HashMap<String, u32>,
    pub locked: HashMap<String, Instant>,
    launchable: HashSet<String>,
    launchable_at: Option<Instant>,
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

fn lines(mut reader: impl BufRead, mut each: impl FnMut(&str)) -> bool {
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => return true,
            Ok(_) => each(&String::from_utf8_lossy(&line)),
            Err(_) => return false,
        }
    }
}

fn parse_recents(reader: impl BufRead) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    let complete = lines(reader, |line| {
        for part in line.split("realActivity=").skip(1) {
            let Some((pkg, _)) = part.trim_start_matches('{').split_once('/') else {
                continue;
            };
            let pkg = pkg.trim();
            if valid(pkg) && seen.insert(pkg.to_string()) {
                found.push(pkg.to_string());
            }
        }
    });
    if !complete {
        found.clear();
    }
    found
}

fn recents() -> Vec<String> {
    let child = Command::new("dumpsys")
        .args(["activity", "recents"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else {
        return Vec::new();
    };
    let list = child
        .stdout
        .take()
        .map(|out| parse_recents(BufReader::new(out)))
        .unwrap_or_default();
    if child.wait().is_ok_and(|s| s.success()) {
        list
    } else {
        Vec::new()
    }
}

fn parse_packages(reader: impl BufRead) -> Option<HashMap<String, u32>> {
    let mut uids = HashMap::new();
    let complete = lines(reader, |line| {
        let mut f = line.split_whitespace();
        if let (Some(name), Some(Ok(uid))) = (f.next(), f.next().map(str::parse::<u32>)) {
            uids.insert(name.to_string(), uid);
        }
    });
    complete.then_some(uids)
}

fn launchable() -> HashSet<String> {
    let out = Command::new("cmd")
        .args(["package", "query-activities", "--brief"])
        .args(["-a", "android.intent.action.MAIN"])
        .args(["-c", "android.intent.category.LAUNCHER"])
        .output();
    let Ok(out) = out else {
        return HashSet::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| line.trim().split_once('/'))
        .filter(|(pkg, _)| valid(pkg))
        .map(|(pkg, _)| pkg.to_string())
        .collect()
}

pub fn clear_locks() {
    let _ = fs::remove_file(LOCKS);
}

impl Session {
    pub fn refresh(&mut self) {
        if let Some(uids) = File::open(PACKAGES)
            .ok()
            .and_then(|file| parse_packages(BufReader::new(file)))
        {
            self.uids = uids;
        }
        let list = recents();
        if list.is_empty() {
            self.ready = false;
            log("recents unavailable; kill disabled, keep previous list");
        } else {
            self.recents = list;
            self.ready = true;
        }
    }

    /// Locks an app the user brought to the screen. Returns true if it is newly locked.
    pub fn opened(&mut self, package: &str) -> bool {
        let stale = self
            .launchable_at
            .map_or(true, |at| at.elapsed() >= LAUNCHABLE_STALE);
        if stale && !self.launchable.contains(package) {
            self.launchable = launchable();
            self.launchable_at = Some(Instant::now());
        }
        // Dialogs and pickers have no launcher icon. An empty list means the query failed.
        if !valid(package) || !(self.launchable.is_empty() || self.launchable.contains(package)) {
            return false;
        }
        let fresh = self
            .locked
            .insert(package.to_string(), Instant::now())
            .is_none();
        if fresh {
            self.save_locks();
        }
        fresh
    }

    /// Extends the locks of opened apps that are still active. Never adds a lock.
    pub fn observe(&mut self, procs: &[Proc], lock_secs: u64) {
        let now = Instant::now();
        for p in procs {
            if let Some(at) = self.locked.get_mut(&p.package) {
                if p.adj <= 250 || scan::is_top_app(p.pid) {
                    *at = now;
                }
            }
        }
        let before = self.locked.len();
        self.locked
            .retain(|_, at| at.elapsed().as_secs() < lock_secs);
        if self.locked.len() != before {
            self.save_locks();
        }
    }

    fn save_locks(&self) {
        let list: Vec<&str> = self.locked.keys().map(String::as_str).collect();
        let _ = fs::write(LOCKS, list.join("\n"));
    }

    pub fn uid_of(&self, package: &str) -> Option<u32> {
        self.uids.get(package).copied()
    }

    pub fn contains(&self, package: &str) -> bool {
        self.recents.iter().any(|p| p == package)
    }

    #[cfg(test)]
    pub fn fake(recents: &[&str], uids: &[(&str, u32)]) -> Self {
        Self {
            recents: recents.iter().map(|s| s.to_string()).collect(),
            ready: true,
            uids: uids.iter().map(|(p, u)| (p.to_string(), *u)).collect(),
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recents_keeps_order_without_duplicates() {
        let out = "realActivity={a.b/.Main}\n realActivity=c.d/c.d.X\n realActivity={a.b/.Other}";
        assert_eq!(parse_recents(out.as_bytes()), ["a.b", "c.d"]);
    }
}
