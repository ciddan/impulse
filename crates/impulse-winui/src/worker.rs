//! The work, away from the tray icon so that it always responds.

use std::collections::VecDeque;
use std::future::Future;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use impulse_windows::device_watch::DeviceWatch;
use impulse_windows::{autostart, eapo, Engine};

use crate::window_process::Outbox;
use crate::wire::{without_gaps, Ask, News, Request};

/// One change to a device gives several messages, so wait until they stop.
const SETTLED: Duration = Duration::from_millis(500);
/// A device that has just connected may not know its sample rate yet, so look
/// once more after this.
const CHECK_AGAIN: Duration = Duration::from_secs(3);
/// Equalizer APO loads everything again for each change, so wait until a
/// slider rests.
const RESTED: Duration = Duration::from_millis(250);

enum Job {
    SetEq(bool),
    Asked(Request),
    DevicesChanged,
    Quit,
}

pub struct Worker {
    jobs: Sender<Job>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    /// Start working. `failed` gets a message for the user when something they
    /// asked for in the tray menu didn't work.
    pub fn start(
        engine: Arc<Engine>,
        window: Outbox,
        failed: impl Fn(String) + Send + 'static,
    ) -> Self {
        let hands = Hands {
            engine,
            window,
            failed: Box::new(failed),
        };
        hands.repair();
        let (jobs, received) = mpsc::channel();
        let device_jobs = jobs.clone();
        let thread = thread::spawn(move || {
            let changed = move || {
                let _ = device_jobs.send(Job::DevicesChanged);
            };
            let _watch = DeviceWatch::new(changed)
                .inspect_err(|e| eprintln!("can't hear about device changes: {e:#}"));
            work(&received, &hands);
        });
        Self {
            jobs,
            thread: Some(thread),
        }
    }

    pub fn set_eq(&self, on: bool) {
        let _ = self.jobs.send(Job::SetEq(on));
    }

    /// Where the window's requests go.
    pub fn requests(&self) -> impl Fn(Request) + Send + 'static {
        let jobs = self.jobs.clone();
        move |request| {
            let _ = jobs.send(Job::Asked(request));
        }
    }

    /// Finish what was asked for, and stop.
    pub fn stop(&mut self) {
        let _ = self.jobs.send(Job::Quit);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// What `work` does when it's time.
trait Does {
    fn set_eq(&self, on: bool);
    fn answer(&self, request: Request);
    fn update_devices(&self);
}

fn work(jobs: &Receiver<Job>, does: &impl Does) {
    // When to look at the devices.
    let mut looks: VecDeque<Instant> = VecDeque::new();
    // The sliders' last positions, and when they count as resting.
    let mut sliders: Vec<Request> = Vec::new();
    let mut rested = Instant::now();
    loop {
        let next = looks
            .front()
            .copied()
            .into_iter()
            .chain((!sliders.is_empty()).then_some(rested))
            .min();
        let job = match next {
            Some(at) => jobs.recv_timeout(at.saturating_duration_since(Instant::now())),
            None => jobs.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let now = Instant::now();
        if let Ok(Job::Asked(request)) = &job {
            if request.ask.is_slider() {
                sliders.retain(|earlier| !request.ask.replaces(&earlier.ask));
                rested = now + RESTED;
            }
        }
        match job {
            Ok(Job::Asked(request)) if request.ask.is_slider() => {
                sliders.push(request);
                continue;
            }
            Ok(Job::DevicesChanged) => {
                looks = [now + SETTLED, now + SETTLED + CHECK_AGAIN].into();
                continue;
            }
            _ => {}
        }
        // Everything else comes after the sliders, as it did for the user.
        if !matches!(job, Err(RecvTimeoutError::Timeout)) || now >= rested {
            sliders.drain(..).for_each(|request| does.answer(request));
        }
        match job {
            Ok(Job::SetEq(on)) => does.set_eq(on),
            Ok(Job::Asked(request)) => does.answer(request),
            Ok(Job::DevicesChanged) => {}
            Err(RecvTimeoutError::Timeout) => {
                if looks.front().is_some_and(|at| now >= *at) {
                    looks.pop_front();
                    does.update_devices();
                }
            }
            Ok(Job::Quit) | Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

struct Hands {
    engine: Arc<Engine>,
    window: Outbox,
    failed: Box<dyn Fn(String) + Send>,
}

impl Does for Hands {
    fn set_eq(&self, on: bool) {
        if let Err(e) = self.engine.set_master(on) {
            let action = if on { "on" } else { "off" };
            (self.failed)(format!("Could not turn the EQ {action}. {e:#}"));
        }
        log(tell_status(&self.engine, &self.window));
    }

    fn update_devices(&self) {
        if let Err(e) = self.engine.regenerate() {
            eprintln!("update after a device change: {e:#}");
        }
        log(tell_status(&self.engine, &self.window));
    }

    fn answer(&self, request: Request) {
        let (engine, window) = (self.engine.clone(), self.window.clone());
        let Request { id, ask } = request;
        // These can take as long as a download, and nothing has to wait for it.
        if let Ask::Headphones { .. } | Ask::Curve { .. } | Ask::Apply { .. } = ask {
            thread::spawn(move || {
                finish(id, wait_for(slow(&engine, &window, ask)), &engine, &window)
            });
        } else {
            finish(id, quick(&engine, ask), &engine, &window);
        }
    }
}

impl Hands {
    /// Restore what's missing in Equalizer APO's folder. It may have to
    /// download profiles, so it doesn't hold up anything else.
    fn repair(&self) {
        let (engine, window) = (self.engine.clone(), self.window.clone());
        thread::spawn(move || {
            let repaired = wait_for(async {
                engine.self_heal().await;
                Ok(())
            });
            if let Err(e) = repaired {
                eprintln!("repair at start: {e:#}");
            }
            log(tell_status(&engine, &window));
            window.send(News::Repaired);
        });
    }
}

fn wait_for<T>(work: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(work)
}

fn finish(id: u64, result: Result<()>, engine: &Engine, window: &Outbox) {
    // Also when it failed: the window shows what it asked for, until it hears
    // how it is.
    let status = tell_status(engine, window);
    let error = result.and(status).err().map(|e| format!("{e:#}"));
    window.send(News::Answer { id, error });
}

fn log(status: Result<()>) {
    if let Err(e) = status {
        eprintln!("read the status: {e:#}");
    }
}

fn tell_status(engine: &Engine, window: &Outbox) -> Result<()> {
    /// One at a time, or an old status could arrive after a newer one.
    static TELLING: Mutex<()> = Mutex::new(());
    let _telling = TELLING.lock().unwrap();
    if window.is_open() {
        window.send(News::Status {
            status: Box::new(engine.status()?),
            starts_with_windows: autostart::is_enabled(),
        });
    }
    Ok(())
}

fn quick(engine: &Engine, ask: Ask) -> Result<()> {
    match ask {
        Ask::Status => {
            // It's also what's wrong when it doesn't work, so show the status
            // anyway.
            let _ = engine.regenerate();
        }
        Ask::SetEq(on) => drop(engine.set_master(on)?),
        Ask::ApplyFile { guid, device, file } => {
            engine.apply_custom_ir(guid, device, &file)?;
        }
        Ask::RemoveProfile { guid } => drop(engine.clear_profile(&guid)?),
        Ask::SetBass { guid, gain_db, fc } => drop(engine.set_bass_shelf(&guid, gain_db, fc)?),
        Ask::SetHeadroom(db) => drop(engine.set_headroom(db)?),
        Ask::PreventDistortion(on) => drop(engine.set_compensate_shelf(on)?),
        Ask::StartWithWindows(on) => autostart::set_enabled(on)?,
        Ask::SetUpInclude => drop(engine.setup_include()?),
        Ask::KeepOtherEq { lines } => drop(engine.keep_other_eq(lines)?),
        Ask::TurnOffOtherEq { lines } => drop(engine.turn_off_other_eq(&lines)?),
        Ask::TurnOnOtherEq => drop(engine.turn_on_other_eq()?),
        Ask::OpenDeviceSelector => eapo::open_device_selector()?,
        Ask::Headphones { .. } | Ask::Curve { .. } | Ask::Apply { .. } | Ask::Shown => {}
    }
    Ok(())
}

async fn slow(engine: &Engine, window: &Outbox, ask: Ask) -> Result<()> {
    match ask {
        Ask::Headphones { refresh } => {
            let headphones = engine.index(refresh).await;
            window.send(News::Headphones(
                headphones.context("Could not load the AutoEq database")?,
            ));
        }
        Ask::Curve { guid } => {
            // The window says so when there is none.
            let curve = engine.curve(&guid).await.ok();
            window.send(News::Curve {
                guid,
                curve: curve.map(|curve| without_gaps(curve).into()),
            });
        }
        Ask::Apply {
            guid,
            device,
            headphone: h,
        } => {
            engine
                .apply_profile(guid, device, h.source, h.form, h.name, h.has_ir)
                .await?;
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    #[derive(Default)]
    struct Diary(RefCell<Vec<String>>);

    impl Does for Diary {
        fn set_eq(&self, on: bool) {
            self.0.borrow_mut().push(format!("eq {on}"));
        }
        fn answer(&self, request: Request) {
            self.0
                .borrow_mut()
                .push(format!("{} {:?}", request.id, request.ask));
        }
        fn update_devices(&self) {
            self.0.borrow_mut().push("devices".into());
        }
    }

    /// What gets done for these jobs, followed by `then` after a while.
    fn done(jobs: Vec<Job>, after: Duration, then: Vec<Job>) -> Vec<String> {
        let (send, received) = mpsc::channel();
        for job in jobs {
            send.send(job).unwrap();
        }
        thread::spawn(move || {
            thread::sleep(after);
            for job in then {
                let _ = send.send(job);
            }
        });
        let diary = Diary::default();
        work(&received, &diary);
        diary.0.into_inner()
    }

    fn asked(id: u64, ask: Ask) -> Job {
        Job::Asked(Request { id, ask })
    }

    #[test]
    fn finishes_what_was_asked_in_order() {
        let jobs = vec![Job::SetEq(false), Job::SetEq(true), Job::Quit];
        assert_eq!(done(jobs, Duration::ZERO, vec![]), ["eq false", "eq true"]);
    }

    #[test]
    fn many_device_messages_give_two_updates() {
        let jobs = (0..20).map(|_| Job::DevicesChanged).collect();
        let after = SETTLED + CHECK_AGAIN + Duration::from_millis(700);
        assert_eq!(done(jobs, after, vec![Job::Quit]), ["devices", "devices"]);
    }

    #[test]
    fn a_moving_slider_counts_once_it_rests() {
        let jobs = (1..=9)
            .map(|i| asked(i, Ask::SetHeadroom(-(i as f32))))
            .collect();
        let after = RESTED + Duration::from_millis(300);
        let then = vec![Job::SetEq(true), Job::Quit];
        assert_eq!(done(jobs, after, then), ["9 SetHeadroom(-9.0)", "eq true"]);
    }

    #[test]
    fn a_slider_is_never_lost_and_keeps_its_turn() {
        let jobs = vec![
            asked(1, Ask::SetHeadroom(-1.0)),
            asked(2, Ask::SetEq(false)),
            asked(3, Ask::SetHeadroom(-2.0)),
            Job::Quit,
        ];
        assert_eq!(
            done(jobs, Duration::ZERO, vec![]),
            [
                "1 SetHeadroom(-1.0)",
                "2 SetEq(false)",
                "3 SetHeadroom(-2.0)"
            ]
        );
    }
}
