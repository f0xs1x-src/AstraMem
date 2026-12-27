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
    pageout_done: HashMap<u32, Instant>,
    pageout_cooldown_until: Option<Instant>,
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

pub fn clean(cfg: &Config, session: &Session, state: &mut PolicyState, pressure: bool) {
    let Some(before) = sys::memory() else {
        return;
    };
    let target = target_available(cfg, &before, pressure);
    if before.available >= target {
        return;
    }
    let vm_before = sys::vmstat();
    let psi_some = psi::some_avg10();
    let procs = scan::all();
    let plan = guard::classify(&procs, session, cfg);

    let killed = engine::kill_cached(cfg, &plan);
    if killed > 0 {
        sleep(Duration::from_millis(700));
    }

    let interval = Duration::from_secs(cfg.pageout_interval_secs);
    state.pageout_done.retain(|_, at| at.elapsed() < interval);
    let cooling = state
        .pageout_cooldown_until
        .is_some_and(|until| Instant::now() < until);

    let mut count = 0usize;
    let mut freed_kb = 0u64;
    if cfg.process_pageout
        && !cooling
        && guard::swap_has_room(cfg, &before)
        && guard::psi_allows_pageout(cfg)
    {
        for (app, verdict) in &plan {
            if count >= cfg.max_pageout || below(target).is_none() {
                break;
            }
            if matches!(verdict, guard::Verdict::Keep(_))
                || state.pageout_done.contains_key(&app.pid)
                || !guard::still_background(cfg, app.pid)
            {
                continue;
            }
            match engine::pageout(app.pid) {
                Ok(freed) => {
                    state.pageout_done.insert(app.pid, Instant::now());
                    freed_kb += freed;
                    count += 1;
                }
                Err(e) => log(&format!("pageout pid={} skipped: {e}", app.pid)),
            }
        }
    }

    let mut chunks = 0u64;
    if cfg.global_reclaim && engine::global_available() {
        while chunks < cfg.max_chunks {
            let Some(need) = below(target) else { break };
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
        return;
    };
    let vm = sys::vmstat();
    let scanned = vm.pgscan_direct.saturating_sub(vm_before.pgscan_direct);
    let stolen = vm.pgsteal_direct.saturating_sub(vm_before.pgsteal_direct);
    if scanned > 4096 && stolen.saturating_mul(100) / scanned < 20 {
        state.pageout_cooldown_until = Instant::now().checked_add(Duration::from_secs(30));
        log("pageout cooldown 30s: inefficient direct reclaim");
    }
    log(&format!(
        "cycle used={}%->{}% avail={}MB->{}MB psi_some={psi_some:?} kills={killed} pageout={count} rss_freed={}MB chunks={chunks} refault={} pswpin={} pswpout={}",
        used_pct(&before),
        used_pct(&after),
        before.available / 1024,
        after.available / 1024,
        freed_kb / 1024,
        vm.workingset_refault_file.saturating_sub(vm_before.workingset_refault_file),
        vm.pswpin.saturating_sub(vm_before.pswpin),
        vm.pswpout.saturating_sub(vm_before.pswpout),
    ));
}
