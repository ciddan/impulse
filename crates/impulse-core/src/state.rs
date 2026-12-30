//! Persisted application state (state.json in the app's data folder).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::gain::{
    self, BASS_FC_HZ, BASS_GAIN_DB, DEFAULT_BASS_FC_HZ, DEFAULT_HEADROOM_DB, HEADROOM_DB,
};

fn default_bass_fc() -> f32 {
    DEFAULT_BASS_FC_HZ
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssignedProfile {
    pub source: String,
    pub form: String,
    pub name: String,
    pub has_ir: bool,
    /// Low-shelf boost applied after the convolver (0 = off).
    #[serde(default)]
    pub bass_gain_db: f32,
    /// Low-shelf corner frequency in Hz.
    #[serde(default = "default_bass_fc")]
    pub bass_fc: f32,
}

impl AssignedProfile {
    /// A profile with its EQ files, and no bass shelf.
    pub fn new(source: &str, form: &str, name: &str) -> Self {
        Self {
            source: source.into(),
            form: form.into(),
            name: name.into(),
            has_ir: true,
            bass_gain_db: 0.0,
            bass_fc: DEFAULT_BASS_FC_HZ,
        }
    }
}

fn default_headroom() -> f32 {
    DEFAULT_HEADROOM_DB
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppState {
    pub master_enabled: bool,
    /// Negative dB applied before the EQ on every device, protecting against intersample peaks / hot masters.
    #[serde(default = "default_headroom")]
    pub headroom_db: f32,
    /// Automatically subtract each device's positive bass-shelf gain from its
    /// pre-gain, so the shelf can never introduce clipping.
    #[serde(default = "default_true")]
    pub compensate_shelf: bool,
    /// device ID -> assigned profile (on Windows, the endpoint GUID)
    pub assignments: HashMap<String, AssignedProfile>,
    /// Cached display names for devices we have assignments on, so the UI can
    /// label profiles even when the device is currently unplugged.
    #[serde(default)]
    pub device_names: HashMap<String, String>,
    /// Lines of EQ outside Impulse that the user chose to keep. Only used on
    /// Windows, where Equalizer APO can have some of its own.
    #[serde(default)]
    pub kept_other_eq: Vec<String>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            master_enabled: true,
            headroom_db: default_headroom(),
            compensate_shelf: true,
            assignments: HashMap::new(),
            device_names: HashMap::new(),
            kept_other_eq: Vec::new(),
        }
    }
}

impl AppState {
    /// The profile assigned to a device.
    pub fn profile(&self, device_id: &str) -> Option<&AssignedProfile> {
        self.assignments
            .iter()
            .find(|(id, _)| id.eq_ignore_ascii_case(device_id))
            .map(|(_, p)| p)
    }

    /// Assign a profile, keeping the device's bass shelf when swapping.
    pub fn assign(
        &mut self,
        device_id: String,
        device_name: String,
        source: String,
        form: String,
        name: String,
        has_ir: bool,
    ) {
        let (bass_gain_db, bass_fc) = self
            .assignments
            .get(&device_id)
            .map(|p| (p.bass_gain_db, p.bass_fc))
            .unwrap_or((0.0, default_bass_fc()));
        self.assignments.insert(
            device_id.clone(),
            AssignedProfile {
                source,
                form,
                name,
                has_ir,
                bass_gain_db,
                bass_fc,
            },
        );
        self.device_names.insert(device_id, device_name);
    }

    /// Remove a device's profile and its cached name.
    pub fn clear(&mut self, device_id: &str) {
        self.assignments
            .retain(|id, _| !id.eq_ignore_ascii_case(device_id));
        self.device_names
            .retain(|id, _| !id.eq_ignore_ascii_case(device_id));
    }

    /// Set a device's bass shelf, within limits. False when it has no profile.
    pub fn set_bass_shelf(&mut self, device_id: &str, gain_db: f32, fc: f32) -> bool {
        let Some(profile) = self
            .assignments
            .iter_mut()
            .find(|(id, _)| id.eq_ignore_ascii_case(device_id))
            .map(|(_, p)| p)
        else {
            return false;
        };
        profile.bass_gain_db = gain::clamp(gain_db, BASS_GAIN_DB);
        profile.bass_fc = gain::clamp(fc, BASS_FC_HZ);
        true
    }

    /// Set the headroom, within limits.
    pub fn set_headroom(&mut self, db: f32) {
        self.headroom_db = gain::clamp(db, HEADROOM_DB);
    }

    /// Gain to apply before this profile's EQ.
    pub fn pre_gain_db(&self, profile: &AssignedProfile) -> f32 {
        gain::pre_gain_db(
            self.headroom_db,
            self.compensate_shelf,
            profile.bass_gain_db,
        )
    }
}

pub fn state_file(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join("state.json")
}

pub fn load(app_data_dir: &Path) -> AppState {
    fs::read_to_string(state_file(app_data_dir))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

pub fn save(app_data_dir: &Path, state: &AppState) -> Result<()> {
    fs::create_dir_all(app_data_dir).context("create app data dir")?;
    let raw = serde_json::to_string_pretty(state)?;
    fs::write(state_file(app_data_dir), raw).context("write state.json")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir;

    fn assign(st: &mut AppState, id: &str, name: &str) {
        let s = String::from;
        st.assign(
            s(id),
            s("DAC"),
            s("oratory1990"),
            s("over-ear"),
            s(name),
            true,
        );
    }

    #[test]
    fn reads_state_files_written_before_newer_settings_existed() {
        let dir = test_dir("old-state");
        fs::write(
            state_file(&dir),
            r#"{"master_enabled": false, "assignments": {"{A}": {"source": "s", "form": "f", "name": "n", "has_ir": true}}}"#,
        )
        .unwrap();
        let st = load(&dir);
        assert!(!st.master_enabled);
        assert_eq!((st.headroom_db, st.compensate_shelf), (-3.0, true));
        assert!(st.kept_other_eq.is_empty());
        let p = st.profile("{a}").unwrap();
        assert_eq!((p.bass_gain_db, p.bass_fc), (0.0, 350.0));
    }

    #[test]
    fn saves_and_loads() {
        let dir = test_dir("save-state");
        assert!(load(&dir).master_enabled);
        let mut st = AppState::default();
        assign(&mut st, "{A}", "Ether CX");
        st.set_headroom(-6.0);
        save(&dir, &st).unwrap();
        let back = load(&dir);
        assert_eq!(back.headroom_db, -6.0);
        assert_eq!(back.profile("{A}").unwrap().name, "Ether CX");
        assert_eq!(back.device_names["{A}"], "DAC");
    }

    #[test]
    fn swapping_profiles_keeps_the_bass_shelf() {
        let mut st = AppState::default();
        assign(&mut st, "{A}", "Ether CX");
        assert!(st.set_bass_shelf("{a}", 4.0, 120.0));
        assign(&mut st, "{A}", "Edition XS");
        let p = st.profile("{A}").unwrap();
        assert_eq!(
            (p.name.as_str(), p.bass_gain_db, p.bass_fc),
            ("Edition XS", 4.0, 120.0)
        );
        assert_eq!(st.pre_gain_db(p), -7.0);
    }

    #[test]
    fn settings_stay_within_limits() {
        let mut st = AppState::default();
        assert!(!st.set_bass_shelf("{A}", 1.0, 100.0));
        assign(&mut st, "{A}", "Ether CX");
        st.set_bass_shelf("{A}", 99.0, 5.0);
        let p = st.profile("{A}").unwrap();
        assert_eq!((p.bass_gain_db, p.bass_fc), (12.0, 50.0));
        st.set_headroom(3.0);
        assert_eq!(st.headroom_db, 0.0);
        st.set_headroom(-99.0);
        assert_eq!(st.headroom_db, -24.0);
    }

    #[test]
    fn clearing_forgets_the_device() {
        let mut st = AppState::default();
        assign(&mut st, "{A}", "Ether CX");
        st.clear("{a}");
        assert!(st.assignments.is_empty() && st.device_names.is_empty());
    }
}
