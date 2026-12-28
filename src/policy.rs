use crate::config::Config;
use crate::monitor::{apps::Session, psi, scan};
use crate::platform::sys;
use crate::reclaim::{engine, guard};
use crate::util::logger::log;
use std::collections::HashMap;
use std::thread::sleep;
use std::time::{Duration, Instant};

const CHUNK_KB: u64 = 128 * 1024;

#[derive(Default)]
pub struct PolicyState {
    compact_done: HashMap<u32, (Instant, bool)>,
    trim_done: HashMap<String, Instant>,
}

pub fn used_pct(m: &sys::Memory) -> u64 {
    100u64.saturating_sub((m.available.saturating_mul(100) / m.total.max(1)).min(100))
}

fn target_available(cfg: &Config, m: &sys::Memory, pressure: bool) -> u64 {
    let by_pct = m.total.saturating_mul(100u64.saturating_sub(cfg.stop_pct)) / 100;
    if pressure {
        by_pct.max(m.available.saturating_add(m.total / 20))
    } else {
        by_pct
    }
}

fn below(target: u64) -> Option<u64> {
    let now = sys::memory()?;
    Some(target.saturating_sub(now.available)).filter(|need| *need > 0)
}

pub fn clean(cfg: &Config, session: &Session, state: &mut PolicyState, pressure: bool) -> bool {
    let Some(before) = sys::memory() else {
        return false;
    };
    let target = target_available(cfg, &before, pressure);
    if before.available >= target {
        return true;
    }

    let vm_before = sys::vmstat();
    let psi_some = psi::some_avg10();
    let procs = scan::all();
    let plan = guard::classify(&procs, session, cfg);
    let now = Instant::now();
    state.compact_done.retain(|_, (at, was_full)| {
        let keep = if *was_full {
            cfg.pageout_interval_secs.max(60)
        } else {
            60
        };
        at.elapsed().as_secs() < keep
    });
    state.trim_done.retain(|_, at| at.elapsed().as_secs() < 300);

    let can_pageout = cfg.process_pageout
        && guard::swap_has_room(cfg, &before)
        && guard::psi_allows_pageout(cfg);
    let mut compacted = 0usize;
    let mut full_compacted = 0usize;
    let mut trim_requests = 0usize;
    let mut advised_kb = 0u64;
    let mut seen = std::collections::HashSet::new();

    for (app, verdict) in &plan {
        if compacted >= 128 || !seen.insert((app.process_name.clone(), app.uid)) {
            continue;
        }
        let eligible = matches!(
            verdict,
            guard::Verdict::CompactOnly | guard::Verdict::Pageout | guard::Verdict::Killable
        );
        if !eligible {
            continue;
        }

        let wants_full = matches!(verdict, guard::Verdict::Pageout | guard::Verdict::Killable);
        let full = wants_full && can_pageout && full_compacted < cfg.max_pageout;
        let min_adj = if full {
            cfg.min_adj_pageout
        } else {
            guard::ADJ_COMPACT_MIN
        };
        if !guard::still_compactable(app.pid, min_adj) {
            continue;
        }
        let interval = if full {
            cfg.pageout_interval_secs.max(60)
        } else {
            60
        };
        let done = state.compact_done.get(&app.pid);
        if done.is_some_and(|(at, _)| at.elapsed().as_secs() < interval) {
            continue;
        }

        match engine::compact_app(app.pid, full, min_adj) {
            Ok(bytes) => {
                state.compact_done.insert(app.pid, (now, full));
                compacted += 1;
                advised_kb = advised_kb.saturating_add(bytes / 1024);
                if full {
                    full_compacted += 1;
                    if !state.trim_done.contains_key(&app.process_name)
                        && engine::trim_app(&app.process_name).is_ok()
                    {
                        state.trim_done.insert(app.process_name.clone(), now);
                        trim_requests += 1;
                    }
                }
            }
            Err(e) => log(&format!(
                "native compact {} pid={} skipped: {e}",
                app.process_name, app.pid
            )),
        }

        if below(target).is_none() {
            break;
        }
    }

    let killed = engine::kill_cached(cfg, &plan);
    let mut chunks = 0u64;
    if cfg.global_reclaim && engine::global_available() {
        while chunks < cfg.max_chunks {
            let Some(need) = below(target) else {
                break;
            };
            match engine::global(need.min(CHUNK_KB)) {
                Ok(complete) => {
                    chunks += 1;
                    sleep(Duration::from_millis(250));
                    if !complete {
                        break;
                    }
                }
                Err(e) => {
                    log(&format!("memory.reclaim rejected: {e}"));
                    break;
                }
            }
        }
    }

    if cfg.clean_cache {
        engine::trim_caches();
    }

    let Some(after) = sys::memory() else {
        return false;
    };
    let vm = sys::vmstat();
    log(&format!(
        "cycle used={}%->{}% avail={}MB->{}MB psi_some={psi_some:?} compact={compacted} full={full_compacted} trim={trim_requests} kills={killed} advised={}MB chunks={chunks} refault={} pswpin={} pswpout={}",
        used_pct(&before),
        used_pct(&after),
        before.available / 1024,
        after.available / 1024,
        advised_kb / 1024,
        vm.workingset_refault_file
            .saturating_sub(vm_before.workingset_refault_file),
        vm.pswpin.saturating_sub(vm_before.pswpin),
        vm.pswpout.saturating_sub(vm_before.pswpout),
    ));

    let gained = after.available.saturating_sub(before.available);
    after.available >= target || gained >= before.total / 32
}
