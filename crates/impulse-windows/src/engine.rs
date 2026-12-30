//! Everything Impulse can do, for whatever shows it: a window or a tray menu.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use anyhow::{bail, Context, Result};
use serde::Serialize;

use impulse_core::autoeq;
use impulse_core::curves::{self, CurveData};
use impulse_core::profiles::{self, CURVES_FILE, CUSTOM_SOURCE};
use impulse_core::state::{self, AppState, AssignedProfile};

use crate::{devices, eapo, managed_config};

#[derive(Debug, Clone, Serialize)]
pub struct DeviceView {
    #[serde(flatten)]
    pub device: devices::AudioDevice,
    pub apo_enabled: bool,
    pub assignment: Option<AssignedProfile>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OfflineAssignment {
    pub device_guid: String,
    pub device_name: String,
    pub assignment: AssignedProfile,
}

#[derive(Debug, Clone, Serialize)]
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
    state: Mutex<AppState>,
}

/// Equalizer APO's config folder, or an error saying it isn't there.
fn config_dir() -> Result<String> {
    eapo::detect()
        .config_dir
        .context("Equalizer APO is not installed")
}

fn device_rate(guid: &str) -> Result<Option<u32>> {
    Ok(devices::list_render_devices()?
        .into_iter()
        .find(|d| d.guid.eq_ignore_ascii_case(guid))
        .map(|d| d.sample_rate))
}

impl Engine {
    /// Load the settings. This changes nothing yet: see `self_heal`.
    pub fn open(data_dir: PathBuf) -> Self {
        let state = Mutex::new(state::load(&data_dir));
        Self { data_dir, state }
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
    pub fn regenerate(&self) -> Result<()> {
        let Some(config_dir) = eapo::detect().config_dir else {
            return Ok(()); // Nothing to write without an EAPO install.
        };
        let st = self.state().clone();
        let devices = devices::list_render_devices().unwrap_or_default();
        let sections = managed_config::sections(&st, &devices, &eapo::profiles_dir(&config_dir));
        eapo::write_managed_config(&config_dir, st.master_enabled, &sections)
    }

    pub fn status(&self) -> Result<Status> {
        let eapo_status = eapo::detect();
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
        let config_dir = config_dir()?;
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
        config_dir()?;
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
        let config_dir = config_dir()?;
        let device_rate = device_rate(&device_guid)?.context("Output device not found")?;

        let ir_rate = hound::WavReader::open(file)
            .map_err(|e| anyhow::anyhow!("Could not read WAV: {}", e))?
            .spec()
            .sample_rate;
        check_rates(ir_rate, device_rate, &device_name)?;

        let stem = file
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("impulse")
            .to_string();
        let bytes = fs::read(file)?;
        let key = profiles::sanitize_key(CUSTOM_SOURCE, &stem);
        let ir_name = format!("minphase_{}.wav", ir_rate);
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
        let config_dir = config_dir()?;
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
        let ir = rate.and_then(|r| profiles::ir_file(r).map(|name| (profile_dir.join(name), r)));
        if let Some((file, rate)) = ir.filter(|(file, _)| file.is_file()) {
            let measured =
                tokio::task::spawn_blocking(move || curves::compute_ir_response(&file, rate))
                    .await?;
            match measured {
                Ok((points, peak)) => data.set_measured_eq(&csv_eq, points, peak),
                Err(e) => eprintln!("IR analysis failed: {}", e),
            }
        }
        // eq may legitimately be empty (no IR at this device's mix rate); the
        // chart still shows the measurement curves from the CSV.
        if data.eq.is_empty() && data.raw.is_empty() {
            bail!("No curve data found for this profile");
        }
        Ok(data)
    }

    /// Add Impulse's line to Equalizer APO's config.txt.
    pub fn setup_include(&self) -> Result<Status> {
        eapo::ensure_include(&config_dir()?)?;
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
        let eapo_status = eapo::detect();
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
        eapo::turn_on_other_eq(&config_dir()?)?;
        // Turning it on is a choice to keep it.
        let lines = eapo::detect().other_eq.map(|eq| eq.lines);
        self.save_kept_other_eq(lines.unwrap_or_default())?;
        self.status()
    }

    /// Restore what's missing if Equalizer APO's config was wiped (updates,
    /// manual resets): profile files, the Include line and the managed config.
    pub async fn self_heal(&self) {
        let Some(config_dir) = eapo::detect().config_dir else {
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
            if profiles::has_ir(&eapo::profiles_dir(&config_dir).join(&key)) {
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

/// Equalizer APO's convolver needs an impulse response at the device's rate.
fn check_rates(ir_rate: u32, device_rate: u32, device_name: &str) -> Result<()> {
    if ir_rate != 44100 && ir_rate != 48000 {
        bail!(
            "This IR is {} Hz — Equalizer APO's convolver needs 44100 or 48000 Hz",
            ir_rate
        );
    }
    if ir_rate != device_rate {
        bail!(
            "This IR is {} Hz but \"{}\" mixes at {} Hz. Set the device to {} Hz in Windows \
             sound settings, or use an IR at the device's rate.",
            ir_rate,
            device_name,
            device_rate,
            ir_rate
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir;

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

    #[test]
    fn an_impulse_response_must_fit_the_device() {
        assert!(check_rates(44100, 44100, "DAC").is_ok());
        assert!(check_rates(48000, 48000, "DAC").is_ok());
        let error = |ir, device| check_rates(ir, device, "DAC").unwrap_err().to_string();
        assert!(error(96000, 96000).contains("needs 44100 or 48000 Hz"));
        assert!(error(44100, 48000).contains("\"DAC\" mixes at 48000 Hz"));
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
                device: devices::AudioDevice {
                    id: String::new(),
                    guid: String::new(),
                    name: String::new(),
                    sample_rate: 48000,
                    is_default: true,
                },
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
