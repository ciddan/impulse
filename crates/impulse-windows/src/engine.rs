//! Everything Impulse can do, for whatever shows it: a window or a tray menu.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use impulse_core::autoeq;
use impulse_core::curves::{self, CurveData};
use impulse_core::profiles::{self, CURVES_FILE, CUSTOM_SOURCE};
use impulse_core::state::{self, AppState, AssignedProfile};

use crate::devices::{self, AudioDevice};
use crate::managed_config::{self, DeviceEq};
use crate::{eapo, irs};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceView {
    #[serde(flatten)]
    pub device: AudioDevice,
    pub apo_enabled: bool,
    pub assignment: Option<AssignedProfile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfflineAssignment {
    pub device_guid: String,
    pub device_name: String,
    pub assignment: AssignedProfile,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Status {
    pub eapo: eapo::EapoStatus,
    /// The user chose to keep the other EQ in Equalizer APO as it is now.
    pub other_eq_kept: bool,
    pub devices: Vec<DeviceView>,
    /// Assignments for devices that are not currently connected.
    pub offline_assignments: Vec<OfflineAssignment>,
    pub master_enabled: bool,
    pub headroom_db: f32,
    pub compensate_shelf: bool,
}

/// The settings, and what they do to Equalizer APO.
pub struct Engine {
    /// Where state.json and the headphone list are.
    data_dir: PathBuf,
    /// Use this config folder, instead of the installed Equalizer APO's.
    config_dir: Option<String>,
    state: Mutex<AppState>,
    /// Every device seen so far, as it was last. Held while the managed config
    /// is written, so that an older version never replaces a newer one.
    seen: Mutex<Vec<AudioDevice>>,
    /// Who hears what Equalizer APO does, and what they heard last.
    listener: OnceLock<Listener>,
    told: Mutex<HashMap<String, DeviceEq>>,
}

type Listener = Box<dyn Fn(&HashMap<String, DeviceEq>) + Send + Sync>;

fn device_rate(guid: &str) -> Result<Option<u32>> {
    Ok(devices::list_render_devices()?
        .into_iter()
        .find(|d| d.guid.eq_ignore_ascii_case(guid))
        .map(|d| d.sample_rate))
}

impl Engine {
    /// Load the settings. This changes nothing yet: see `self_heal`.
    pub fn open(data_dir: PathBuf) -> Self {
        Self {
            state: Mutex::new(state::load(&data_dir)),
            data_dir,
            config_dir: None,
            seen: Mutex::default(),
            listener: OnceLock::new(),
            told: Mutex::default(),
        }
    }

    /// `listener` gets what Equalizer APO does to each device, by GUID. It's
    /// called before every change, which waits until it returns. Only one can
    /// listen.
    pub fn before_eq_changes(
        &self,
        listener: impl Fn(&HashMap<String, DeviceEq>) + Send + Sync + 'static,
    ) {
        let _ = self.listener.set(Box::new(listener));
    }

    /// Returns what was told before.
    fn tell(&self, eqs: HashMap<String, DeviceEq>) -> HashMap<String, DeviceEq> {
        if let Some(listener) = self.listener.get() {
            listener(&eqs);
        }
        std::mem::replace(&mut self.told.lock().unwrap(), eqs)
    }

    /// Like `open`, but with a folder that stands in for Equalizer APO's own.
    /// For tests, which mustn't change what the user hears.
    pub fn open_with_config_dir(data_dir: PathBuf, config_dir: String) -> Self {
        Self {
            config_dir: Some(config_dir),
            ..Self::open(data_dir)
        }
    }

    fn eapo(&self) -> eapo::EapoStatus {
        match &self.config_dir {
            Some(dir) => eapo::status_of(None, Some(dir.clone())),
            None => eapo::detect(),
        }
    }

    /// Equalizer APO's config folder, or an error saying it isn't there.
    fn config_dir(&self) -> Result<String> {
        self.eapo()
            .config_dir
            .context("Equalizer APO is not installed")
    }

    fn state(&self) -> MutexGuard<'_, AppState> {
        self.state.lock().unwrap()
    }

    /// Change the settings and save them, unless `change` refuses.
    fn change(&self, change: impl FnOnce(&mut AppState) -> Result<()>) -> Result<()> {
        let mut st = self.state();
        change(&mut st)?;
        state::save(&self.data_dir, &st)
    }

    /// Change the settings, and Equalizer APO's config with them.
    fn change_eq(&self, change: impl FnOnce(&mut AppState) -> Result<()>) -> Result<Status> {
        self.change(change)?;
        self.regenerate()?;
        self.status()
    }

    pub fn master_enabled(&self) -> bool {
        self.state().master_enabled
    }

    /// Rebuild the managed EAPO config from current state + live device rates.
    ///
    /// A device that was unplugged keeps its section. Without it, plugging it
    /// back in would play without EQ and headroom, and so maybe louder, until
    /// Equalizer APO has read the new config.
    pub fn regenerate(&self) -> Result<()> {
        let eapo_status = self.eapo();
        let mut seen = self.seen.lock().unwrap();
        let Some(config_dir) = eapo_status.config_dir else {
            self.tell(HashMap::new());
            return Ok(()); // Nothing to write without an EAPO install.
        };
        let st = self.state().clone();
        match devices::list_render_devices() {
            Ok(now) => remember(&mut seen, now),
            // Without them there would be nothing to process, so when Windows
            // can't list them, leave the config as it is.
            Err(e) if st.master_enabled => return Err(e),
            Err(_) => {}
        }
        let sections = managed_config::sections(&st, &seen, &eapo::profiles_dir(&config_dir));
        let enabled = st.master_enabled && eapo_status.include_installed;
        let before = self.tell(managed_config::eqs(
            enabled,
            &sections,
            eapo::device_enabled,
        ));
        eapo::write_managed_config(&config_dir, st.master_enabled, &sections)
            .inspect_err(|_| drop(self.tell(before)))
    }

    pub fn status(&self) -> Result<Status> {
        let eapo_status = self.eapo();
        let st = self.state().clone();
        let devs = devices::list_render_devices()?;

        let offline_assignments = st
            .assignments
            .iter()
            .filter(|(g, _)| !devs.iter().any(|d| d.guid.eq_ignore_ascii_case(g)))
            .map(|(g, p)| OfflineAssignment {
                device_guid: g.clone(),
                device_name: st.device_names.get(g).cloned().unwrap_or_else(|| g.clone()),
                assignment: p.clone(),
            })
            .collect();
        let devices = devs
            .into_iter()
            .map(|device| DeviceView {
                apo_enabled: eapo_status.installed && eapo::device_enabled(&device.guid),
                assignment: st.profile(&device.guid).cloned(),
                device,
            })
            .collect();

        Ok(Status {
            other_eq_kept: eapo_status
                .other_eq
                .as_ref()
                .is_some_and(|eq| eq.lines == st.kept_other_eq),
            eapo: eapo_status,
            devices,
            offline_assignments,
            master_enabled: st.master_enabled,
            headroom_db: st.headroom_db,
            compensate_shelf: st.compensate_shelf,
        })
    }

    /// The list of headphones, from the cache unless it's old or `force` is set.
    pub async fn index(&self, force: bool) -> Result<autoeq::IndexCache> {
        autoeq::get_index(&self.data_dir, force).await
    }

    /// Download a headphone profile and use it on a device.
    pub async fn apply_profile(
        &self,
        device_guid: String,
        device_name: String,
        source: String,
        form: String,
        name: String,
        has_ir: bool,
    ) -> Result<Status> {
        let config_dir = self.config_dir()?;
        // Download outside any lock.
        let files = autoeq::download_profile(&source, &form, &name).await?;
        // Kept for state-file compatibility; download_profile fails
        // without IRs, so an assignment always has them.
        let has_ir = has_ir || !files.irs.is_empty();

        let key = profiles::sanitize_key(&source, &name);
        let to_write: Vec<_> = files.irs.into_iter().chain(files.extras).collect();
        eapo::install_profile_files(&config_dir, &key, &to_write)?;
        eapo::ensure_include(&config_dir)?;

        self.change_eq(|st| {
            st.assign(device_guid, device_name, source, form, name, has_ir);
            Ok(())
        })
    }

    /// Whether a device can get the user's own impulse response. Ask this
    /// before letting the user pick a file.
    pub fn check_custom_ir(&self, device_guid: &str) -> Result<()> {
        self.config_dir()?;
        device_rate(device_guid)?.context("Output device not found")?;
        Ok(())
    }

    /// Use the user's own impulse response on a device.
    pub fn apply_custom_ir(
        &self,
        device_guid: String,
        device_name: String,
        file: &Path,
    ) -> Result<Status> {
        let config_dir = self.config_dir()?;
        let ir_rate = hound::WavReader::open(file)
            .map_err(|e| anyhow::anyhow!("Could not read WAV: {}", e))?
            .spec()
            .sample_rate;

        let stem = file
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("impulse")
            .to_string();
        let bytes = fs::read(file)?;
        let key = profiles::sanitize_key(CUSTOM_SOURCE, &stem);
        let ir_name = irs::original_name(ir_rate);
        eapo::install_profile_files(&config_dir, &key, &[(ir_name, bytes)])?;
        eapo::ensure_include(&config_dir)?;

        self.change_eq(|st| {
            let custom = || CUSTOM_SOURCE.to_string();
            st.assign(device_guid, device_name, custom(), custom(), stem, true);
            Ok(())
        })
    }

    pub fn clear_profile(&self, device_guid: &str) -> Result<Status> {
        self.change_eq(|st| {
            st.clear(device_guid);
            Ok(())
        })
    }

    pub fn set_master(&self, enabled: bool) -> Result<Status> {
        self.change_eq(|st| {
            st.master_enabled = enabled;
            Ok(())
        })
    }

    pub fn set_bass_shelf(&self, device_guid: &str, gain_db: f32, fc: f32) -> Result<Status> {
        self.change_eq(|st| {
            if !st.set_bass_shelf(device_guid, gain_db, fc) {
                bail!("No profile assigned to this device");
            }
            Ok(())
        })
    }

    pub fn set_headroom(&self, db: f32) -> Result<Status> {
        self.change_eq(|st| {
            st.set_headroom(db);
            Ok(())
        })
    }

    pub fn set_compensate_shelf(&self, enabled: bool) -> Result<Status> {
        self.change_eq(|st| {
            st.compensate_shelf = enabled;
            Ok(())
        })
    }

    /// Curves for the assigned profile: the realized correction (measured from
    /// the actual convolver IR when in convolution mode), plus raw/smoothed
    /// measurement and target from AutoEq's CSV (downloaded on demand).
    pub async fn curve(&self, device_guid: &str) -> Result<CurveData> {
        let config_dir = self.config_dir()?;
        let profile = self
            .state()
            .profile(device_guid)
            .cloned()
            .context("No profile assigned to this device")?;
        let key = profiles::sanitize_key(&profile.source, &profile.name);
        let profile_dir = eapo::profiles_dir(&config_dir).join(&key);

        let csv_path = profile_dir.join(CURVES_FILE);
        if !csv_path.is_file() && profile.source != CUSTOM_SOURCE {
            // Profile predates CSV support (or download failed at apply time).
            if let Ok(bytes) =
                autoeq::download_curves_csv(&profile.source, &profile.form, &profile.name).await
            {
                let _ = fs::write(&csv_path, bytes);
            }
        }

        let mut data = fs::read_to_string(&csv_path)
            .map(|c| curves::parse_curves_csv(&c))
            .unwrap_or_default();

        // Realized correction: measured from the actual convolver IR. The CSV's
        // idealized equalization column is only used to level-align the measured
        // curve, never displayed itself.
        let csv_eq = std::mem::take(&mut data.eq);
        data.eq_source = "none".into();
        let rate = device_rate(device_guid).ok().flatten();
        if let Some(rate) = rate {
            let measured = tokio::task::spawn_blocking(move || {
                irs::for_rate(&profile_dir, rate)?
                    .map(|name| curves::compute_ir_response(&profile_dir.join(name), rate))
                    .transpose()
            })
            .await?;
            match measured {
                Ok(Some((points, peak))) => data.set_measured_eq(&csv_eq, points, peak),
                Ok(None) => {}
                Err(e) => eprintln!("IR analysis failed: {e:#}"),
            }
        }
        // eq may legitimately be empty (the IRs are missing); the
        // chart still shows the measurement curves from the CSV.
        if data.eq.is_empty() && data.raw.is_empty() {
            bail!("No curve data found for this profile");
        }
        Ok(data)
    }

    /// Add Impulse's line to Equalizer APO's config.txt.
    pub fn setup_include(&self) -> Result<Status> {
        eapo::ensure_include(&self.config_dir()?)?;
        self.regenerate()?;
        self.status()
    }

    /// Remember that the user wants to keep the other EQ with these lines.
    fn save_kept_other_eq(&self, lines: Vec<String>) -> Result<()> {
        self.change(|st| {
            st.kept_other_eq = lines;
            Ok(())
        })
    }

    pub fn keep_other_eq(&self, lines: Vec<String>) -> Result<Status> {
        self.save_kept_other_eq(lines)?;
        self.status()
    }

    /// Turn off the other EQ in Equalizer APO. `lines` is what the user was
    /// shown, so that nothing else gets turned off.
    pub fn turn_off_other_eq(&self, lines: &[String]) -> Result<Status> {
        let eapo_status = self.eapo();
        let config_dir = eapo_status
            .config_dir
            .context("Equalizer APO is not installed")?;
        if eapo_status.other_eq.is_none_or(|eq| eq.lines != lines) {
            bail!("Equalizer APO's setup has just changed, so nothing was turned off");
        }
        eapo::turn_off_other_eq(&config_dir)?;
        self.save_kept_other_eq(Vec::new())?;
        self.status()
    }

    pub fn turn_on_other_eq(&self) -> Result<Status> {
        eapo::turn_on_other_eq(&self.config_dir()?)?;
        // Turning it on is a choice to keep it.
        let lines = self.eapo().other_eq.map(|eq| eq.lines);
        self.save_kept_other_eq(lines.unwrap_or_default())?;
        self.status()
    }

    /// Restore what's missing if Equalizer APO's config was wiped (updates,
    /// manual resets): profile files, the Include line and the managed config.
    pub async fn self_heal(&self) {
        let Some(config_dir) = self.eapo().config_dir else {
            return;
        };
        let assignments: Vec<AssignedProfile> =
            self.state().assignments.values().cloned().collect();
        if assignments.is_empty() {
            // Nothing to restore; don't touch the user's EAPO config.
            let _ = self.regenerate();
            return;
        }
        for profile in assignments {
            let key = profiles::sanitize_key(&profile.source, &profile.name);
            if irs::has_any(&eapo::profiles_dir(&config_dir).join(&key)) {
                continue;
            }
            if profile.source == CUSTOM_SOURCE {
                // User-supplied IRs cannot be re-downloaded.
                eprintln!(
                    "self-heal: custom IR files for '{}' are missing and cannot be restored",
                    profile.name
                );
                continue;
            }
            match autoeq::download_profile(&profile.source, &profile.form, &profile.name).await {
                Ok(files) => {
                    let to_write: Vec<_> = files.irs.into_iter().chain(files.extras).collect();
                    if let Err(e) = eapo::install_profile_files(&config_dir, &key, &to_write) {
                        eprintln!("self-heal: reinstall of {} failed: {}", key, e);
                    }
                }
                Err(e) => eprintln!("self-heal: redownload of {} failed: {}", key, e),
            }
        }
        if let Err(e) = eapo::ensure_include(&config_dir) {
            eprintln!("self-heal: ensure_include failed: {}", e);
        }
        let _ = self.regenerate();
    }
}

/// Update the devices seen so far with the ones that are connected now.
fn remember(seen: &mut Vec<AudioDevice>, now: Vec<AudioDevice>) {
    seen.retain(|old| !now.iter().any(|d| d.guid.eq_ignore_ascii_case(&old.guid)));
    seen.extend(now);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir;

    fn device(guid: &str, sample_rate: u32) -> AudioDevice {
        AudioDevice {
            id: String::new(),
            guid: guid.into(),
            name: String::new(),
            sample_rate,
            is_default: true,
        }
    }

    #[test]
    fn an_unplugged_device_is_remembered_as_it_was_last() {
        let mut seen = Vec::new();
        remember(&mut seen, vec![device("{a}", 48000), device("{b}", 48000)]);
        remember(&mut seen, vec![device("{B}", 44100)]);
        let mut rates: Vec<_> = seen
            .iter()
            .map(|d| (d.guid.to_lowercase(), d.sample_rate))
            .collect();
        rates.sort();
        assert_eq!(rates, [("{a}".into(), 48000), ("{b}".into(), 44100)]);
    }

    #[test]
    fn turning_eq_off_takes_effect_and_an_unchanged_config_is_left_alone() {
        let dir = test_dir("engine-off");
        let config_dir = dir.join("config");
        fs::create_dir_all(&config_dir).unwrap();
        let engine = Engine::open_with_config_dir(dir.clone(), config_dir.to_str().unwrap().into());
        // The status needs Windows' list of devices, which isn't there in CI.
        let _ = engine.set_master(false);
        assert!(!state::load(&dir).master_enabled);
        let file = config_dir.join("Impulse").join("Impulse.txt");
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            managed_config::render(false, &[])
        );

        let long_ago = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1 << 30);
        let written = || fs::metadata(&file).unwrap().modified().unwrap();
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(long_ago)
            .unwrap();
        engine.regenerate().unwrap();
        assert_eq!(written(), long_ago);
    }

    #[test]
    fn the_listener_hears_of_a_change_before_it_is_made() {
        let dir = test_dir("engine-listener");
        let config_dir = dir.join("config");
        fs::create_dir_all(&config_dir).unwrap();
        let engine = Engine::open_with_config_dir(dir, config_dir.to_str().unwrap().into());
        let file = config_dir.join("Impulse").join("Impulse.txt");
        let (heard, hears) = std::sync::mpsc::channel();
        engine.before_eq_changes(move |eqs| {
            heard.send((eqs.len(), file.exists())).unwrap();
        });
        let _ = engine.set_master(false);
        assert_eq!(hears.try_recv(), Ok((0, false)));
        engine.regenerate().unwrap();
        assert_eq!(hears.try_recv(), Ok((0, true)));
    }

    #[test]
    fn changes_are_saved_unless_refused() {
        let dir = test_dir("engine-change");
        let engine = Engine::open(dir.clone());
        engine
            .change(|st| {
                st.set_headroom(-6.0);
                Ok(())
            })
            .unwrap();
        assert_eq!(state::load(&dir).headroom_db, -6.0);

        fs::remove_file(state::state_file(&dir)).unwrap();
        assert!(engine.change(|_| bail!("no")).is_err());
        assert!(!state::state_file(&dir).exists());
    }

    #[test]
    fn opening_writes_nothing() {
        let dir = test_dir("engine-open");
        assert!(Engine::open(dir.clone()).master_enabled());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    }

    /// The page and the engine have to agree on these names.
    #[test]
    fn a_status_has_the_names_the_page_expects() {
        let status = Status {
            eapo: eapo::EapoStatus {
                installed: true,
                config_dir: None,
                install_dir: None,
                include_installed: true,
                other_eq: None,
                other_eq_off: false,
            },
            other_eq_kept: false,
            devices: vec![DeviceView {
                device: device("", 48000),
                apo_enabled: true,
                assignment: None,
            }],
            offline_assignments: Vec::new(),
            master_enabled: true,
            headroom_db: -3.0,
            compensate_shelf: true,
        };
        let json = serde_json::to_value(&status).unwrap();
        let names = |value: &serde_json::Value| {
            let mut names: Vec<_> = value.as_object().unwrap().keys().cloned().collect();
            names.sort();
            names.join(" ")
        };
        assert_eq!(
            names(&json),
            "compensate_shelf devices eapo headroom_db master_enabled offline_assignments \
             other_eq_kept"
        );
        assert_eq!(
            names(&json["devices"][0]),
            "apo_enabled assignment guid id is_default name sample_rate"
        );
    }
}
