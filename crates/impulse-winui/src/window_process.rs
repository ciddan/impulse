//! The window as the tray process sees it: a process of its own, which gives
//! back all its memory when it closes.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

use crate::wire::{Ask, News, Request};

/// How long the window may take to close when the app quits.
const CLOSING: Duration = Duration::from_secs(2);

/// Tells the window things, if there is one. Never waits for it, so that a
/// window that hangs doesn't hold up anything else.
#[derive(Clone, Default)]
pub struct Outbox(Arc<Mutex<Option<Sender<News>>>>);

impl Outbox {
    pub fn is_open(&self) -> bool {
        self.0.lock().unwrap().is_some()
    }

    pub fn send(&self, news: News) {
        if let Some(window) = &*self.0.lock().unwrap() {
            let _ = window.send(news);
        }
    }

    fn set(&self, window: Option<Sender<News>>) {
        *self.0.lock().unwrap() = window;
    }
}

pub struct WindowProcess {
    outbox: Outbox,
    child: Option<Child>,
    /// The window was asked to come to the front, and hasn't said it did.
    waiting_for: Arc<Mutex<bool>>,
}

impl WindowProcess {
    pub fn new(outbox: Outbox) -> Self {
        Self {
            outbox,
            child: None,
            waiting_for: Arc::default(),
        }
    }

    /// Open the window, or bring it to the front. `asked` gets its requests,
    /// and `closed` is called when it has gone: with true if it should be
    /// opened again, because it was closing just when the user asked for it.
    pub fn open(
        &mut self,
        asked: impl Fn(Request) + Send + 'static,
        closed: impl FnOnce(bool) + Send + 'static,
    ) -> Result<()> {
        if let Some(child) = &self.child {
            // It may only take the foreground if this process lets it.
            let _ = unsafe { AllowSetForegroundWindow(child.id()) };
            *self.waiting_for.lock().unwrap() = true;
            self.outbox.send(News::Show);
            return Ok(());
        }
        let mut child = Command::new(std::env::current_exe()?)
            .arg("--window")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("start the window")?;
        let _ = unsafe { AllowSetForegroundWindow(child.id()) };
        let mut input = child.stdin.take().context("the window's input")?;
        let output = child.stdout.take().context("the window's output")?;
        self.child = Some(child);

        let (sender, news) = mpsc::channel::<News>();
        self.outbox.set(Some(sender));
        // Ends when the outbox is closed, and that tells the window to end too.
        thread::spawn(move || {
            for item in news {
                let Ok(mut line) = serde_json::to_vec(&item) else {
                    continue;
                };
                line.push(b'\n');
                if input.write_all(&line).is_err() {
                    break;
                }
            }
        });
        let waiting_for = self.waiting_for.clone();
        thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let Ok(line) = line else { break };
                match serde_json::from_str::<Request>(&line) {
                    Ok(Request {
                        ask: Ask::Shown, ..
                    }) => *waiting_for.lock().unwrap() = false,
                    Ok(request) => asked(request),
                    Err(e) => eprintln!("from the window: {e}"),
                }
            }
            let again = std::mem::take(&mut *waiting_for.lock().unwrap());
            closed(again);
        });
        Ok(())
    }

    /// The window has gone.
    pub fn forget(&mut self) {
        self.outbox.set(None);
        if let Some(mut child) = self.child.take() {
            // Its output is closed, so it's as good as over.
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Close the window, and wait until its files are free.
    pub fn close(&mut self) {
        self.outbox.set(None);
        let end = Instant::now() + CLOSING;
        while let Some(child) = &mut self.child {
            if !matches!(child.try_wait(), Ok(None)) || Instant::now() > end {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        self.forget();
    }
}
