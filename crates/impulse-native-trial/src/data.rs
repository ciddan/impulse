//! What the trial shows, read from Impulse's own files and Equalizer APO's.
//! Everything in here only reads.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use impulse_core::autoeq::IndexCache;
use impulse_core::curves::{self, CurveData};
use impulse_core::profiles::{self, CURVES_FILE};
use impulse_core::state::{self, AppState, AssignedProfile};
use winreg::enums::HKEY_LOCAL_MACHINE;
use winreg::types::FromRegValue;
use winreg::RegKey;

use impulse_windows::devices::{self, AudioDevice};

pub struct Device {
    pub audio: AudioDevice,
    /// Equalizer APO is active on it.
    pub apo: bool,
    pub profile: Option<AssignedProfile>,
}

pub struct Loaded {
    pub devices: Vec<Device>,
    pub state: AppState,
    pub headphones: Vec<String>,
}

fn app_data() -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("com.ciddan.impulse")
}

fn profiles_dir() -> Option<PathBuf> {
    let key = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey("SOFTWARE\\EqualizerAPO")
        .ok()?;
    let config: String = key.get_value("ConfigPath").ok()?;
    Some(PathBuf::from(config).join("Impulse").join("profiles"))
}

/// The same test as Impulse's own, for the usual IDs of Equalizer APO.
fn apo_active(guid: &str) -> bool {
    let path = format!(
        "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\MMDevices\\Audio\\Render\\{}\\FxProperties",
        guid.to_lowercase()
    );
    let Ok(key) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(path) else {
        return false;
    };
    let active = key.enum_values().flatten().any(|(_, value)| {
        String::from_reg_value(&value).is_ok_and(|s| {
            let s = s.to_lowercase();
            s.contains("{eacd2258-fcac-4ff4-b36d-419e924a6d79}")
                || s.contains("{ec1cc9ce-faed-4822-828a-82a81a6f018f}")
        })
    });
    active
}

pub fn load() -> Loaded {
    let state = state::load(&app_data());
    let devices = devices::list_render_devices()
        .unwrap_or_default()
        .into_iter()
        .map(|audio| Device {
            apo: apo_active(&audio.guid),
            profile: state.profile(&audio.guid).cloned(),
            audio,
        })
        .collect();
    let headphones: BTreeSet<String> = fs::read_to_string(app_data().join("autoeq_index.json"))
        .ok()
        .and_then(|raw| serde_json::from_str::<IndexCache>(&raw).ok())
        .map(|index| index.entries.into_iter().map(|e| e.name).collect())
        .unwrap_or_default();
    Loaded {
        devices,
        state,
        headphones: headphones.into_iter().collect(),
    }
}

/// The curves of a profile, as Impulse shows them.
pub fn curve(profile: &AssignedProfile, rate: u32) -> Option<CurveData> {
    let dir = profiles_dir()?.join(profiles::sanitize_key(&profile.source, &profile.name));
    let mut data = fs::read_to_string(dir.join(CURVES_FILE))
        .map(|csv| curves::parse_curves_csv(&csv))
        .unwrap_or_default();
    let ideal = std::mem::take(&mut data.eq);
    if let Some(ir) = profiles::ir_file(rate).map(|name| dir.join(name)) {
        if let Ok((points, peak)) = curves::compute_ir_response(&ir, rate) {
            data.set_measured_eq(&ideal, points, peak);
        }
    }
    (!data.eq.is_empty() || !data.raw.is_empty()).then_some(data)
}

/// Best matches first: the start of the name, of a word, then anywhere.
pub fn search(names: &[String], query: &str) -> Vec<String> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(u8, &String)> = names
        .iter()
        .filter_map(|name| {
            let n = name.to_lowercase();
            let rank = if n.starts_with(&query) {
                0
            } else if n.split_whitespace().any(|w| w.starts_with(&query)) {
                1
            } else if query.split_whitespace().all(|w| n.contains(w)) {
                2
            } else {
                return None;
            };
            Some((rank, name))
        })
        .collect();
    found.sort();
    found.into_iter().take(30).map(|(_, n)| n.clone()).collect()
}
