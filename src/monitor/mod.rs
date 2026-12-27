pub mod apps;
pub mod psi;
pub mod scan;

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread;
use std::time::Duration;

#[derive(Debug)]
pub enum Event {
    AppResumed,
    AppKilled(String),
    PsiPressure,
}

fn follow(args: &'static [&'static str], tx: Sender<Event>, parse: fn(&str) -> Option<Event>) {
    thread::spawn(move || loop {
        let child = Command::new("logcat")
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(mut child) = child {
            if let Some(out) = child.stdout.take() {
                for line in BufReader::new(out).split(b'\n').map_while(Result::ok) {
                    if let Some(event) = parse(&String::from_utf8_lossy(&line)) {
                        if tx.send(event).is_err() {
                            return;
                        }
                    }
                }
            }
            let _ = child.kill();
            let _ = child.wait();
        }
        thread::sleep(Duration::from_secs(10));
    });
}

fn resumed(line: &str) -> Option<Event> {
    line.contains("_set_resumed").then_some(Event::AppResumed)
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
    let (tx, rx) = channel();
    psi::watch(tx.clone());
    follow(
        &["-b", "events", "-v", "brief", "-T", "1", "-s", "wm_set_resumed_activity", "am_set_resumed_activity"],
        tx.clone(),
        resumed,
    );
    follow(
        &["-b", "system", "-b", "main", "-v", "brief", "-T", "1", "-s", "ActivityManager:I", "lowmemorykiller:I"],
        tx,
        killed,
    );
    rx
}
