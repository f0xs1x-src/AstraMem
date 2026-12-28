use super::{spawn_small, Event};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::sync::mpsc::SyncSender;
use std::thread::sleep;
use std::time::Duration;

const PATH: &str = "/proc/pressure/memory";
const POLLPRI: i16 = 0x2;
const POLLERR: i16 = 0x8;
const TRIGGER: &[u8] = b"some 70000 1000000\0";

#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

extern "C" {
    fn poll(fds: *mut PollFd, count: usize, timeout_ms: i32) -> i32;
}

fn avg10(kind: &str) -> Option<f32> {
    let text = fs::read_to_string(PATH).ok()?;
    text.lines()
        .find(|l| l.starts_with(kind))?
        .split_whitespace()
        .find_map(|v| v.strip_prefix("avg10=")?.parse().ok())
}

pub fn some_avg10() -> Option<f32> {
    avg10("some ")
}

pub fn full_avg10() -> Option<f32> {
    avg10("full ")
}

pub fn watch(tx: SyncSender<Event>) {
    spawn_small(move || {
        let Ok(mut file) = OpenOptions::new().read(true).write(true).open(PATH) else {
            return;
        };
        if file.write_all(TRIGGER).is_err() {
            return;
        }
        let mut fds = PollFd {
            fd: file.as_raw_fd(),
            events: POLLPRI,
            revents: 0,
        };
        loop {
            fds.revents = 0;
            let n = unsafe { poll(&mut fds, 1, -1) };
            if n < 0 || fds.revents & POLLERR != 0 {
                return;
            }
            if n > 0 && fds.revents & POLLPRI != 0 {
                if tx.send(Event::PsiPressure).is_err() {
                    return;
                }

                sleep(Duration::from_secs(3));
            }
        }
    });
}
