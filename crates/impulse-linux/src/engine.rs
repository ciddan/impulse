//! Makes PipeWire match the settings.
//!
//! Each output with headphones has one filter process, and Surround has one that
//! plays to them. They are named after their contents. So what should be running
//! and what is running can be compared by name, with nothing to remember between
//! starts of the app.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};

use crate::films::Films;
use crate::filter_chain::{Controls, Filter};
use crate::gate::FADE_MS;
use crate::graph::Graph;
use crate::pipewire::{set_guarded, Snapshot};
use crate::settings::{write_atomic, Settings};

/// How filter processes are run.
pub enum Runner {
    /// As services of the user's systemd, which outlive the app and are
    /// restarted if they fail.
    Systemd,
    /// As children of this process, for tests.
    Children(HashMap<String, Child>),
}

impl Runner {
    /// Services, unless IMPULSE_RUNNER=children: that is for trying the app
    /// against a private PipeWire, which the user's systemd knows nothing about.
    pub fn from_env() -> Self {
        if std::env::var_os("IMPULSE_RUNNER").is_some_and(|v| v == "children") {
            Runner::Children(HashMap::new())
        } else {
            Runner::Systemd
        }
    }

    fn start(&mut self, name: &str, config: &Path) -> Result<()> {
        match self {
            Runner::Systemd => {
                let out = Command::new("systemd-run")
                    .args(["--user", "--collect", "--quiet"])
                    .arg(format!("--unit={name}"))
                    .arg("--description=Impulse headphone EQ")
                    .args([
                        "--property=Restart=always",
                        "--property=RestartSec=200ms",
                        // A filter doesn't notice PipeWire restarting by itself.
                        "--property=PartOf=pipewire.service",
                        "--property=After=pipewire.service",
                    ])
                    .args(["--", "pipewire", "-c"])
                    .arg(config)
                    .output()
                    .context("run systemd-run")?;
                if !out.status.success() {
                    bail!(
                        "The EQ service didn't start: {}",
                        String::from_utf8_lossy(&out.stderr).trim()
                    );
                }
            }
            Runner::Children(children) => {
                let child = Command::new("pipewire")
                    .arg("-c")
                    .arg(config)
                    .stdout(Stdio::null())
                    .spawn()
                    .context("run pipewire")?;
                children.insert(name.into(), child);
            }
        }
        Ok(())
    }

    fn stop(&mut self, name: &str) {
        match self {
            Runner::Systemd => {
                let _ = Command::new("systemctl")
                    .args(["--user", "--quiet", "stop", name])
                    .stderr(Stdio::null())
                    .status();
            }
            Runner::Children(children) => {
                if let Some(mut child) = children.remove(name) {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        if let Runner::Children(children) = self {
            for child in children.values_mut() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

pub struct Engine {
    data_dir: PathBuf,
    runner: Runner,
    /// When live values last changed. Changing them again before that fade is
    /// over would be heard.
    last_change: Option<Instant>,
}

impl Engine {
    pub fn new(data_dir: PathBuf, runner: Runner) -> Self {
        Self {
            data_dir,
            runner,
            last_change: None,
        }
    }

    fn config_file(&self, name: &str) -> PathBuf {
        self.data_dir.join("engine").join(format!("{name}.conf"))
    }

    /// Make every output sound as the settings say. Blocks for a moment, so
    /// call it away from the UI. One output failing doesn't hold up the others.
    pub fn apply(&mut self, settings: &Settings) -> Result<()> {
        let mut snapshot = Snapshot::now()?;
        // Films count on the EQ being turned down for them, so Surround is the
        // first to go and the last to come.
        if !settings.surround {
            self.stop_except(&snapshot.film_filters(), None);
        }
        let mut devices: Vec<&str> = settings
            .headphones
            .iter()
            .map(|h| h.device.as_str())
            .collect();
        devices.sort();
        devices.dedup();

        let connected: Vec<_> = snapshot.outputs().into_iter().map(|o| o.name).collect();
        let mut wanted = Vec::new();
        let mut filtered = Vec::new();
        let mut problem = None;
        for device in devices {
            let result = Graph::new(settings, device, &self.data_dir).and_then(|graph| {
                let Some(graph) = graph else { return Ok(()) };
                let present = connected.iter().any(|n| n == device);
                self.apply_one(&graph, present, &mut snapshot)?;
                wanted.push(graph.name());
                filtered.push(device);
                Ok(())
            });
            if let Err(e) = result {
                problem.get_or_insert(e);
            }
        }
        // Old filters go last: until then the sound passes through both, which
        // is quieter. The other way round, it would briefly be unfiltered and
        // louder. If something failed, keep what was working.
        if let Some(e) = problem {
            return Err(e);
        }
        // Only with Surround: otherwise a missing filter isn't dangerous, and
        // hearing nothing would be worse. Set while every filter is there.
        let guarded = if settings.surround {
            filtered
        } else {
            Vec::new()
        };
        if snapshot.guarded() != guarded {
            set_guarded(&guarded)?;
        }
        for old in snapshot.filters() {
            if !wanted.contains(&old) {
                self.stop(&old);
            }
        }
        if settings.surround && !guarded.is_empty() {
            self.apply_films(settings, &mut snapshot)?;
        }
        Ok(())
    }

    fn apply_films(&mut self, settings: &Settings, snapshot: &mut Snapshot) -> Result<()> {
        // The guard is also what keeps films from going past the EQ.
        if !snapshot.guard_loaded() {
            bail!("Surround isn't set up yet");
        }
        let films = Films::new(settings, &self.data_dir)?;
        // It only connects while the output in use has headphones.
        self.apply_one(&films, false, snapshot)?;
        self.stop_except(&snapshot.film_filters(), Some(&films.name()));
        Ok(())
    }

    fn stop_except(&mut self, names: &[String], keep: Option<&str>) {
        for name in names {
            if Some(name.as_str()) != keep {
                self.stop(name);
            }
        }
    }

    fn stop(&mut self, name: &str) {
        self.runner.stop(name);
        let _ = std::fs::remove_file(self.config_file(name));
    }

    fn apply_one(
        &mut self,
        graph: &dyn Filter,
        present: bool,
        snapshot: &mut Snapshot,
    ) -> Result<()> {
        let name = graph.name();
        let running = snapshot.filter_controls(&name);
        let now = running.clone().unwrap_or_default();
        let controls = graph.controls(&now);

        // Kept current, so a restarted service sounds the same.
        let file = self.config_file(&name);
        std::fs::create_dir_all(file.parent().unwrap())?;
        write_atomic(&file, &graph.config(&controls))?;

        if running.is_some() {
            if !same(&controls, &now) {
                if let Some(t) = self.last_change {
                    sleep(Duration::from_millis(FADE_MS).saturating_sub(t.elapsed()));
                }
                snapshot.set_filter_controls(&name, &controls)?;
                self.last_change = Some(Instant::now());
            }
            return Ok(());
        }

        self.runner.start(&name, &file)?;
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            sleep(Duration::from_millis(50));
            *snapshot = Snapshot::now()?;
            let ready = if present {
                snapshot.filter_connected(&name)
            } else {
                snapshot.filter_controls(&name).is_some()
            };
            if ready {
                self.last_change = Some(Instant::now());
                return Ok(());
            }
            if Instant::now() > deadline {
                self.runner.stop(&name);
                bail!("{} didn't start", graph.description());
            }
        }
    }

    /// Stop every filter, leaving sound untouched by Impulse.
    pub fn stop_all(&mut self) -> Result<()> {
        let snapshot = Snapshot::now()?;
        self.stop_except(&snapshot.film_filters(), None);
        if !snapshot.guarded().is_empty() {
            set_guarded(&[])?;
        }
        for name in snapshot.filters() {
            self.runner.stop(&name);
        }
        Ok(())
    }
}

fn same(wanted: &Controls, now: &Controls) -> bool {
    wanted
        .iter()
        .all(|(k, v)| now.get(k).is_some_and(|n| close(*n, *v)))
}

/// Equal, allowing for PipeWire printing six decimals.
pub(crate) fn close(a: f32, b: f32) -> bool {
    (a - b).abs() <= (b.abs() * 1e-5).max(1e-6)
}
