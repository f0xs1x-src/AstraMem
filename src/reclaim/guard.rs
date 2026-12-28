use crate::config::Config;
use crate::monitor::{apps::Session, psi, scan::Proc};
use crate::platform::sys;
use crate::util::logger::log;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::time::Instant;

const ADJ_ACTIVE_MAX: i32 = 250;
pub const ADJ_COMPACT_MIN: i32 = 600;
const ADJ_CACHED: i32 = 900;

#[derive(Debug, PartialEq)]
pub enum Verdict {
    Keep(&'static str),
    CompactOnly,
    Pageout,
    Killable,
}

pub fn classify<'a>(
    procs: &'a [Proc],
    session: &Session,
    cfg: &Config,
) -> Vec<(&'a Proc, Verdict)> {
    let listed = |name: &str| cfg.protect.iter().any(|p| p == name);
    let protected: HashSet<u32> = cfg
        .protect
        .iter()
        .filter_map(|p| session.uid_of(p))
        .chain(procs.iter().filter(|p| listed(&p.package)).map(|p| p.uid))
        .collect();
    let hot: HashSet<u32> = session
        .recents
        .iter()
        .filter(|p| !listed(p))
        .take(cfg.keep_recent)
        .filter_map(|p| session.uid_of(p))
        .collect();
    let in_recents: HashSet<u32> = session
        .recents
        .iter()
        .filter_map(|p| session.uid_of(p))
        .collect();
    let mut lowest = HashMap::<u32, i32>::new();
    for p in procs {
        let adj = lowest.entry(p.uid).or_insert(p.adj);
        *adj = (*adj).min(p.adj);
    }

    let mut plan: Vec<(&Proc, Verdict)> = procs
        .iter()
        .map(|p| {
            let uid_adj = lowest.get(&p.uid).copied().unwrap_or(p.adj);
            let locked = session.locked.contains_key(&p.package);
            let hot_recent = hot.contains(&p.uid);
            let in_recent_list = in_recents.contains(&p.uid) || session.contains(&p.package);
            let verdict = if protected.contains(&p.uid) {
                Verdict::Keep("PROTECT")
            } else if uid_adj <= ADJ_ACTIVE_MAX {
                Verdict::Keep("active")
            } else if locked {
                Verdict::Keep("recently active")
            } else if uid_adj < ADJ_COMPACT_MIN {
                Verdict::Keep("important")
            } else if hot_recent {
                Verdict::Keep("recent")
            } else if in_recent_list {
                Verdict::CompactOnly
            } else if uid_adj < cfg.min_adj_pageout {
                Verdict::CompactOnly
            } else if p.rss_kb < cfg.min_rss_kb {
                Verdict::Keep("small")
            } else if cfg.kill_cached && session.ready && uid_adj >= ADJ_CACHED && !in_recent_list {
                Verdict::Killable
            } else {
                Verdict::Pageout
            };
            (p, verdict)
        })
        .collect();
    plan.sort_by(|(a, _), (b, _)| b.adj.cmp(&a.adj).then(b.rss_kb.cmp(&a.rss_kb)));
    plan
}

pub fn still_compactable(pid: u32, min_adj: i32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/oom_score_adj"))
        .ok()
        .and_then(|v| v.trim().parse::<i32>().ok())
        .is_some_and(|adj| adj >= min_adj)
        && fs::read_to_string(format!("/proc/{pid}/cpuset"))
            .map(|v| {
                let group = v.trim();
                !group.starts_with("/top-app") && !group.starts_with("/foreground")
            })
            .unwrap_or(false)
}

pub fn swap_has_room(cfg: &Config, m: &sys::Memory) -> bool {
    m.swap_total > 0 && m.swap_free.saturating_mul(100) / m.swap_total >= cfg.min_swap_free_pct
}

pub fn psi_allows_pageout(cfg: &Config) -> bool {
    psi::some_avg10().map_or(true, |p| p <= cfg.max_psi)
        && psi::full_avg10().map_or(true, |p| p <= cfg.max_psi_full)
}

const STEP: u64 = 3;
const MAX: u64 = 9;
const CALM_SECS: u64 = 600;

#[derive(Default)]
pub struct Guard {
    boost: u64,
    since: Option<Instant>,
}

impl Guard {
    pub fn victim(&mut self, pkg: &str) {
        self.boost = (self.boost + STEP).min(MAX);
        self.since = Some(Instant::now());
        log(&format!("victim kill={pkg}; headroom boost={}pp", self.boost));
    }

    pub fn adjust(&mut self, cfg: &mut Config) {
        if self.since.is_some_and(|t| t.elapsed().as_secs() >= CALM_SECS) {
            self.boost = self.boost.saturating_sub(STEP);
            self.since = (self.boost > 0).then(Instant::now);
        }
        cfg.stop_pct = cfg.stop_pct.saturating_sub(self.boost).clamp(35, 90);
        cfg.start_pct = cfg
            .start_pct
            .saturating_sub(self.boost)
            .clamp(cfg.stop_pct + 3, 95);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(pid: u32, uid: u32, adj: i32, name: &str) -> Proc {
        Proc {
            pid,
            uid,
            adj,
            rss_kb: 200 * 1024,
            package: name.into(),
            process_name: name.into(),
        }
    }

    #[test]
    fn protects_whole_uid_and_recents() {
        let cfg = Config::parse("PROTECT=com.chat\nKEEP_RECENT=1", 8 * 1024 * 1024);
        let session = Session::fake(
            &["com.game", "com.old"],
            &[("com.chat", 10001), ("com.game", 10002), ("com.old", 10003)],
        );
        let procs = [
            proc(1, 10001, 950, "custom.process.name"),
            proc(2, 10002, 900, "com.game"),
            proc(3, 10003, 900, "com.old"),
            proc(4, 10004, 900, "com.gone"),
            proc(5, 10005, 200, "com.music"),
        ];
        let plan = classify(&procs, &session, &cfg);
        let of = |pid| &plan.iter().find(|(p, _)| p.pid == pid).unwrap().1;
        assert_eq!(of(1), &Verdict::Keep("PROTECT"));
        assert_eq!(of(2), &Verdict::Keep("recent"));
        assert_eq!(of(3), &Verdict::CompactOnly);
        assert_eq!(of(4), &Verdict::Pageout);
        assert_eq!(of(5), &Verdict::Keep("active"));
    }
    #[test]
    fn cached_kill_requires_explicit_opt_in() {
        let base = "PROTECT=\nMIN_ADJ_PAGEOUT=900";
        let session = Session::fake(&[], &[]);
        let procs = [proc(9, 10009, 950, "com.cached")];
        let safe = Config::parse(base, 8 * 1024 * 1024);
        let safe_plan = classify(&procs, &session, &safe);
        assert_eq!(safe_plan[0].1, Verdict::Pageout);

        let opted_in = Config::parse(
            "PROTECT=\nMIN_ADJ_PAGEOUT=900\nKILL_CACHED=1",
            8 * 1024 * 1024,
        );
        let kill_plan = classify(&procs, &session, &opted_in);
        assert_eq!(kill_plan[0].1, Verdict::Killable);
    }

    #[test]
    fn recently_active_session_is_never_compacted_or_killed() {
        let cfg = Config::parse("PROTECT=\nMIN_ADJ_PAGEOUT=900", 8 * 1024 * 1024);
        let mut session = Session::fake(&[], &[]);
        session.locked.insert("com.music".into(), Instant::now());
        let procs = [proc(10, 10010, 950, "com.music")];
        let plan = classify(&procs, &session, &cfg);
        assert_eq!(plan[0].1, Verdict::Keep("recently active"));
    }

}
