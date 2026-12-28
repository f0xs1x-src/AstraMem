mod cli;
mod config;
mod monitor;
mod platform;
mod policy;
mod reclaim;
mod util;

use monitor::{apps::Session, Event};
use platform::{lmkd, oem, sys, tune};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::thread::sleep;
use std::time::{Duration, Instant};
use util::{logger, storage};

static STOP: AtomicBool = AtomicBool::new(false);

const KEEPALIVE_REAPPLY: Duration = Duration::from_secs(600);
const TUNE_REAPPLY: Duration = Duration::from_secs(60);
const RECENTS_STALE: Duration = Duration::from_secs(30);
const SCREEN_OFF_WAIT: Duration = Duration::from_secs(60);
const SIGNAL_POLL: Duration = Duration::from_secs(5);
const MAX_BACKOFF_SECS: u64 = 300;

extern "C" fn on_signal(_: i32) {
    STOP.store(true, Ordering::SeqCst);
}

extern "C" {
    fn signal(signum: i32, handler: extern "C" fn(i32)) -> usize;
}

fn next_event(events: &Receiver<Event>, wait: Duration) -> Option<Event> {
    let start = Instant::now();
    while !STOP.load(Ordering::SeqCst) {
        let left = wait.saturating_sub(start.elapsed());
        if left.is_zero() {
            break;
        }
        match events.recv_timeout(left.min(SIGNAL_POLL)) {
            Ok(event) => return Some(event),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => sleep(left.min(SIGNAL_POLL)),
        }
    }
    None
}

fn main() {
    let args = cli::parse(std::env::args().skip(1));
    match args.command {
        cli::Command::Status => return cli::status(&args.dir),
        cli::Command::DryRun => return cli::dry_run(&args.dir),
        cli::Command::Service(ms) => return cli::service(&args.dir, ms),
        cli::Command::Kill { target, force } => return cli::kill(&args.dir, &target, force),
        cli::Command::Info => return cli::info(&args.dir),
        cli::Command::Write(assignment) => return cli::write_config(&args.dir, &assignment),
        cli::Command::Help => return cli::help(),
        cli::Command::Run => {}
    }
    let dir = args.dir;
    let Some(_lock) = sys::single_instance() else {
        return;
    };
    unsafe {
        signal(15, on_signal);
        signal(2, on_signal);
    }

    logger::log(concat!("starting ", env!("CARGO_PKG_VERSION")));
    tune::restore(&dir);
    lmkd::restore(&dir);
    lmkd::restore_keepalive();
    platform::report();
    storage::report();

    let auto_protect = oem::auto_protect();
    sys::relax_timers();
    monitor::apps::clear_locks();
    let events = monitor::listen();
    let mut session = Session::default();
    let mut guard = reclaim::guard::Guard::default();
    let mut state = policy::PolicyState::default();
    let mut last_clean: Option<Instant> = None;
    let mut recents_at: Option<Instant> = None;
    let mut screen_on = true;
    let mut backoff_secs = 0u64;
    let mut tuned_at: Option<Instant> = None;
    let mut pressure_event = false;
    let mut lmk_active = false;
    let mut tuning_active = false;
    let mut keepalive: Option<(String, Instant)> = None;
    while !STOP.load(Ordering::SeqCst)
        && !dir.join("disable").exists()
        && !dir.join("remove").exists()
    {
        let mut cfg = config::Config::load(&dir);
        logger::set_limit_kb(cfg.log_max_kb);
        guard.adjust(&mut cfg);
        cfg.protect.extend(auto_protect.iter().cloned());

        if cfg.lmk_fix && !lmk_active {
            lmkd::apply(&cfg, &dir);
            lmk_active = true;
        } else if !cfg.lmk_fix && lmk_active {
            lmkd::restore(&dir);
            lmk_active = false;
        }

        if cfg.tune {
            if tuned_at.map_or(true, |t| t.elapsed() >= TUNE_REAPPLY) {
                tune::apply(&cfg, &dir);
                tuned_at = Some(Instant::now());
                tuning_active = true;
            }
        } else if tuning_active {
            tune::restore(&dir);
            tuning_active = false;
            tuned_at = None;
        }

        let signature = lmkd::keepalive_signature(&cfg);
        let due = keepalive
            .as_ref()
            .map_or(true, |(old, at)| *old != signature || at.elapsed() >= KEEPALIVE_REAPPLY);
        if due {
            if keepalive.as_ref().is_some_and(|(old, _)| *old != signature) {
                lmkd::restore_keepalive();
            }
            lmkd::apply_keepalive(&cfg);
            keepalive = Some((signature, Instant::now()));
        }

        if recents_at.is_none() {
            session.refresh();
            recents_at = Some(Instant::now());
        }

        if screen_on {
            session.observe(&monitor::scan::all(), cfg.lock_secs);
        }

        let high_usage = screen_on
            && sys::memory().is_some_and(|m| policy::used_pct(&m) >= cfg.start_pct);
        let pressure = pressure_event
            || monitor::psi::some_avg10().is_some_and(|v| v >= cfg.psi_trigger)
            || monitor::psi::full_avg10().is_some_and(|v| v >= 1.0);
        let gap = if pressure {
            cfg.gap_secs
        } else {
            cfg.gap_secs.max(backoff_secs)
        };
        let rested = last_clean.map_or(true, |t| t.elapsed().as_secs() >= gap);
        if (high_usage || pressure) && rested {
            session.refresh();
            recents_at = Some(Instant::now());
            backoff_secs = if policy::clean(&cfg, &session, &mut state, pressure) {
                0
            } else {
                (backoff_secs.max(cfg.gap_secs) * 2).min(MAX_BACKOFF_SECS)
            };
            last_clean = Some(Instant::now());
            pressure_event = false;
        }

        let wait = if screen_on {
            Duration::from_secs(cfg.check_secs)
        } else {
            SCREEN_OFF_WAIT
        };

        let mut next = next_event(&events, wait);
        let mut resumed = false;
        while let Some(event) = next {
            match event {
                Event::AppResumed(pkg) => {
                    screen_on = true;
                    resumed = true;
                    if let Some(pkg) = pkg {
                        if session.opened(&pkg) && cfg.bypass_standby {
                            lmkd::keep_active(&pkg);
                        }
                    }
                }
                Event::Screen(on) => screen_on = on,
                Event::PsiPressure => pressure_event = true,
                Event::AppKilled(pkg) => {
                    if recents_at.map_or(true, |t| t.elapsed() >= RECENTS_STALE) {
                        session.refresh();
                        recents_at = Some(Instant::now());
                    }
                    if session.contains(&pkg) {
                        guard.victim(&pkg);
                    }
                }
            }
            next = events.try_recv().ok();
        }
        if resumed {
            sleep(Duration::from_millis(350));
        }
    }

    tune::restore(&dir);
    lmkd::restore(&dir);
    lmkd::restore_keepalive();
    logger::log("stopped");
}
