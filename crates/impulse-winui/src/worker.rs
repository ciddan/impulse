//! The work, away from the tray icon so that it always responds.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use impulse_windows::device_watch::DeviceWatch;
use impulse_windows::Engine;

/// One change to a device gives several messages, so wait until they stop.
const SETTLED: Duration = Duration::from_millis(500);
/// A device that has just connected may not know its sample rate yet, so look
/// once more after this.
const CHECK_AGAIN: Duration = Duration::from_secs(3);

enum Job {
    SetEq(bool),
    DevicesChanged,
    Quit,
}

pub struct Worker {
    jobs: Sender<Job>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    /// Start working. `failed` gets a message for the user when something they
    /// asked for didn't work.
    pub fn start(engine: Arc<Engine>, failed: impl Fn(String) + Send + 'static) -> Self {
        repair(engine.clone());
        let (jobs, received) = mpsc::channel();
        let device_jobs = jobs.clone();
        let thread = thread::spawn(move || {
            let changed = move || {
                let _ = device_jobs.send(Job::DevicesChanged);
            };
            let _watch = DeviceWatch::new(changed)
                .inspect_err(|e| eprintln!("can't hear about device changes: {e:#}"));
            work(
                &received,
                |on| {
                    if let Err(e) = engine.set_master(on) {
                        let action = if on { "on" } else { "off" };
                        failed(format!("Could not turn the EQ {action}. {e:#}"));
                    }
                },
                || {
                    if let Err(e) = engine.regenerate() {
                        eprintln!("update after a device change: {e:#}");
                    }
                },
            );
        });
        Self {
            jobs,
            thread: Some(thread),
        }
    }

    pub fn set_eq(&self, on: bool) {
        let _ = self.jobs.send(Job::SetEq(on));
    }

    /// Finish what was asked for, and stop.
    pub fn stop(&mut self) {
        let _ = self.jobs.send(Job::Quit);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Restore what's missing in Equalizer APO's folder. It may have to download
/// profiles, so it doesn't hold up anything else.
fn repair(engine: Arc<Engine>) {
    thread::spawn(move || {
        match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime.block_on(engine.self_heal()),
            Err(e) => eprintln!("repair at start: {e}"),
        }
    });
}

fn work(jobs: &Receiver<Job>, set_eq: impl Fn(bool), update: impl Fn()) {
    // How long until each remaining look at the devices.
    let mut looks: &[Duration] = &[];
    loop {
        let job = match looks.first() {
            Some(wait) => jobs.recv_timeout(*wait),
            None => jobs.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match job {
            Ok(Job::SetEq(on)) => set_eq(on),
            Ok(Job::DevicesChanged) => looks = &[SETTLED, CHECK_AGAIN],
            Err(RecvTimeoutError::Timeout) => {
                update();
                looks = &looks[1..];
            }
            Ok(Job::Quit) | Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    #[test]
    fn finishes_what_was_asked_in_order() {
        let (send, jobs) = mpsc::channel();
        for job in [Job::SetEq(false), Job::SetEq(true), Job::Quit] {
            send.send(job).unwrap();
        }
        let asked = RefCell::new(Vec::new());
        work(&jobs, |on| asked.borrow_mut().push(on), || panic!());
        assert_eq!(*asked.borrow(), [false, true]);
    }

    #[test]
    fn many_device_messages_give_two_updates() {
        let (send, jobs) = mpsc::channel();
        let updates = Cell::new(0);
        for _ in 0..20 {
            send.send(Job::DevicesChanged).unwrap();
        }
        thread::spawn(move || {
            thread::sleep(SETTLED + CHECK_AGAIN + Duration::from_millis(700));
            send.send(Job::Quit).unwrap();
        });
        work(&jobs, |_| panic!(), || updates.set(updates.get() + 1));
        assert_eq!(updates.get(), 2);
    }
}
