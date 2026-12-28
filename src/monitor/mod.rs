pub mod apps;
pub mod psi;
pub mod scan;

use crate::util::logger::log;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::thread;
use std::time::Duration;

#[derive(Debug)]
pub enum Event {
    AppResumed(Option<String>),
    AppKilled(String),
    PsiPressure,
    Screen(bool),
}

const STACK_BYTES: usize = 128 * 1024;
const LINE_BYTES: usize = 1024;
const QUEUE: usize = 32;

const LOGCAT: &[&str] = &[
    "-b", "events", "-b", "system", "-b", "main", "-v", "brief", "-T", "1", "-s",
    "wm_set_resumed_activity", "am_set_resumed_activity", "power_screen_state", "screen_toggled",
    "ActivityManager:I", "lowmemorykiller:I",
];

pub fn spawn_small(task: impl FnOnce() + Send + 'static) {
    if thread::Builder::new()
        .stack_size(STACK_BYTES)
        .spawn(task)
        .is_err()
    {
        log("monitor thread failed to start");
    }
}

fn follow(tx: SyncSender<Event>) {
    spawn_small(move || loop {
        let child = Command::new("logcat")
            .args(LOGCAT)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(mut child) = child {
            if let Some(out) = child.stdout.take() {
                let mut reader = BufReader::with_capacity(LINE_BYTES, out);
                let mut line = Vec::with_capacity(LINE_BYTES);
                while reader.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
                    if let Some(event) = parse(&String::from_utf8_lossy(&line)) {
                        if tx.send(event).is_err() {
                            return;
                        }
                    }
                    line.clear();
                    line.shrink_to(LINE_BYTES);
                }
            }
            let _ = child.kill();
            let _ = child.wait();
        }
        thread::sleep(Duration::from_secs(10));
    });
}

fn parse(line: &str) -> Option<Event> {
    let tag = line.split('(').next()?;
    if tag.contains("_set_resumed") {
        return Some(Event::AppResumed(component_package(line)));
    }
    if tag.ends_with("/power_screen_state") || tag.ends_with("/screen_toggled") {
        return screen(line);
    }
    killed(line)
}

fn component_package(line: &str) -> Option<String> {
    let fields = line.split_once("): ")?.1;
    let (package, _) = fields.split(',').nth(1)?.split_once('/')?;
    Some(package.trim().to_string())
}

fn screen(line: &str) -> Option<Event> {
    let value = line.split_once("): ")?.1.trim_start_matches('[');
    match value.chars().next()? {
        '0' => Some(Event::Screen(false)),
        '1' => Some(Event::Screen(true)),
        _ => None,
    }
}

const NORMAL: &[&str] = &[
    "remove task",
    "kill background",
    "stop ",
    "force",
    "installPackage",
    "deletePackage",
    "pkg removed",
    "crash",
    "from pid",
];

fn victim(name: &str) -> Option<Event> {
    let package = name.split([':', '/']).next()?.trim();
    apps::valid(package).then(|| Event::AppKilled(package.to_string()))
}

fn killed(line: &str) -> Option<Event> {
    if line.contains("lowmemorykiller") {
        return victim(line.split_once("Kill '")?.1.split('\'').next()?);
    }
    let rest = line.split_once("Killing ")?.1;
    let reason = rest.split_once("): ")?.1;
    if NORMAL.iter().any(|n| reason.contains(n)) {
        return None;
    }
    victim(rest.split_once(':')?.1)
}

pub fn listen() -> Receiver<Event> {
    let (tx, rx) = sync_channel(QUEUE);
    psi::watch(tx.clone());
    follow(tx);
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_resumed_package() {
        let event = parse("I/wm_set_resumed_activity( 100): [0,com.a.b/.Main,resume]");
        assert!(matches!(event, Some(Event::AppResumed(Some(p))) if p == "com.a.b"));
    }

    #[test]
    fn reads_screen_state_events() {
        let off = parse("I/power_screen_state( 100): [0,3,0,0]");
        assert!(matches!(off, Some(Event::Screen(false))));
        let on = parse("I/screen_toggled( 100): 1");
        assert!(matches!(on, Some(Event::Screen(true))));
    }
}
