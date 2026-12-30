//! Looks for a new version every day, and installs it when the user says so.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result};
use impulse_windows::updates::{self, Source, Update};
use serde::{Deserialize, Serialize};

/// How often to look, once it has worked.
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// How often to see whether a day has passed. A laptop's sleep doesn't count
/// when waiting, and this is also when to try again.
const PAUSE: Duration = Duration::from_secs(30 * 60);
/// Leave the network to others just after signing in.
const FIRST: Duration = Duration::from_secs(5);

/// What the user is told about an update.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Offer {
    pub version: String,
    pub installing: bool,
}

#[derive(Default)]
struct State {
    found: Option<Update>,
    installing: bool,
}

pub struct Updater {
    source: Source,
    /// Where the installer goes. Emptied at each start.
    folder: PathBuf,
    state: Mutex<State>,
}

impl Updater {
    pub fn new(source: Source, folder: PathBuf) -> Self {
        Self {
            source,
            folder,
            state: Mutex::default(),
        }
    }

    pub fn offer(&self) -> Option<Offer> {
        let state = self.state.lock().unwrap();
        state.found.as_ref().map(|update| Offer {
            version: update.version.to_string(),
            installing: state.installing,
        })
    }

    /// Keep looking for updates, and call `found` for each new one.
    pub fn watch(self: Arc<Self>, found: impl Fn() + Send + 'static) {
        thread::spawn(move || {
            let mut looked: Option<SystemTime> = None;
            thread::sleep(FIRST);
            loop {
                // A clock that was set back counts as a day too.
                let is_time = looked.is_none_or(|at| at.elapsed().map_or(true, |t| t >= DAY));
                if is_time {
                    match crate::worker::wait_for(updates::check(&self.source, crate::VERSION)) {
                        Ok(update) => {
                            looked = Some(SystemTime::now());
                            if self.set_found(update) {
                                found();
                            }
                        }
                        Err(e) => eprintln!("look for updates: {e:#}"),
                    }
                }
                thread::sleep(PAUSE);
            }
        });
    }

    /// Whether that's something new.
    fn set_found(&self, update: Option<Update>) -> bool {
        let mut state = self.state.lock().unwrap();
        // Don't change what is being installed.
        if state.installing || state.found == update {
            return false;
        }
        state.found = update;
        true
    }

    /// Mark the update as being installed, so that it isn't done twice.
    pub fn begin(&self) -> Option<Update> {
        let mut state = self.state.lock().unwrap();
        if state.installing {
            return None;
        }
        let update = state.found.clone()?;
        state.installing = true;
        Some(update)
    }

    /// Download the update and start its installer. After that, Impulse has to
    /// quit.
    pub async fn install(&self, update: &Update) -> Result<()> {
        let done = async {
            let installer = updates::download(&self.source, update, &self.folder)
                .await
                .context("Could not get the update")?;
            updates::install(&installer).context("Could not install the update")
        }
        .await;
        if done.is_err() {
            self.state.lock().unwrap().installing = false;
        }
        done
    }
}
