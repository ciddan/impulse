//! Equalizer APO backend: detection, per-device enablement status, and
//! generation of the managed config file that EAPO hot-reloads (~1s).

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use impulse_core::profiles;
use serde::Serialize;
use winreg::enums::HKEY_LOCAL_MACHINE;
use winreg::RegKey;

use crate::config_txt::{ConfigTxt, OtherEq};

const MANAGED_DIR: &str = "Impulse";
const MANAGED_FILE: &str = "Impulse.txt";
/// Left over from when the app was briefly called WinAutoConv.
const LEGACY_DIR: &str = "WinAutoConv";

#[derive(Debug, Clone, Serialize)]
pub struct EapoStatus {
    pub installed: bool,
    pub config_dir: Option<String>,
    pub install_dir: Option<String>,
    /// True once our Include line is present in config.txt
    pub include_installed: bool,
    /// EQ in config.txt that works on top of Impulse's.
    pub other_eq: Option<OtherEq>,
    /// Whether Impulse has turned such EQ off, and can turn it back on.
    pub other_eq_off: bool,
}

pub fn detect() -> EapoStatus {
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let key = match hklm
        .open_subkey("SOFTWARE\\EqualizerAPO")
        .or_else(|_| hklm.open_subkey("SOFTWARE\\WOW6432Node\\EqualizerAPO"))
    {
        Ok(k) => k,
        Err(_) => {
            return EapoStatus {
                installed: false,
                config_dir: None,
                install_dir: None,
                include_installed: false,
                other_eq: None,
                other_eq_off: false,
            }
        }
    };

    let install_dir: Option<String> = key.get_value::<String, _>("InstallPath").ok();
    let config_dir: Option<String> = key.get_value::<String, _>("ConfigPath").ok().or_else(|| {
        install_dir
            .as_ref()
            .map(|p| format!("{}\\config", p.trim_end_matches('\\')))
    });

    let config_dir = config_dir.filter(|p| Path::new(p).is_dir());
    let config = config_dir
        .as_deref()
        .and_then(|dir| ConfigTxt::read(&config_txt(dir)).ok())
        .unwrap_or_default();
    let example = config_dir
        .as_deref()
        .and_then(|dir| fs::read(Path::new(dir).join("example.txt")).ok())
        .unwrap_or_default();

    EapoStatus {
        installed: config_dir.is_some(),
        config_dir,
        install_dir,
        include_installed: config.has_include(),
        other_eq: config.other_eq(&example),
        other_eq_off: config.is_other_eq_off(),
    }
}

/// CLSIDs of EqualizerAPO's registered audio processing objects, resolved
/// from the system APO registry (falls back to the known stable GUIDs).
fn eapo_apo_clsids() -> Vec<String> {
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let mut ids = Vec::new();
    if let Ok(key) = hklm.open_subkey("SOFTWARE\\Classes\\AudioEngine\\AudioProcessingObjects") {
        for name in key.enum_keys().flatten() {
            if let Ok(sub) = key.open_subkey(&name) {
                let friendly: String = sub.get_value("FriendlyName").unwrap_or_default();
                if friendly.eq_ignore_ascii_case("EqualizerAPO") {
                    ids.push(name.to_lowercase());
                }
            }
        }
    }
    if ids.is_empty() {
        ids.push("{eacd2258-fcac-4ff4-b36d-419e924a6d79}".to_string());
        ids.push("{ec1cc9ce-faed-4822-828a-82a81a6f018f}".to_string());
    }
    ids
}

/// Is EAPO's APO *actually* active on this endpoint? The authoritative record
/// is the endpoint's FxProperties key referencing an EAPO CLSID — EAPO's own
/// "Child APOs" bookkeeping survives Windows updates that wipe FxProperties,
/// so it can claim devices that are no longer processed at all.
pub fn device_enabled(endpoint_guid: &str) -> bool {
    use winreg::types::FromRegValue;

    let clsids = eapo_apo_clsids();
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    // NB: endpoint registry lives under SOFTWARE, not SYSTEM\CurrentControlSet
    // (verified against EqualizerAPO's DeviceAPOInfo.cpp and a live system).
    let path = format!(
        "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\MMDevices\\Audio\\Render\\{}\\FxProperties",
        endpoint_guid.to_lowercase()
    );
    let Ok(key) = hklm.open_subkey(path) else {
        return false;
    };
    for (_, value) in key.enum_values().flatten() {
        if let Ok(s) = String::from_reg_value(&value) {
            let s = s.to_lowercase();
            if clsids.iter().any(|c| s.contains(c)) {
                return true;
            }
        }
    }
    false
}

fn config_txt(config_dir: &str) -> PathBuf {
    Path::new(config_dir).join("config.txt")
}

pub fn managed_dir(config_dir: &str) -> PathBuf {
    Path::new(config_dir).join(MANAGED_DIR)
}

pub fn profiles_dir(config_dir: &str) -> PathBuf {
    managed_dir(config_dir).join("profiles")
}

/// Change config.txt, but only write it if that made a difference.
fn change_config_txt(config_dir: &str, change: impl FnOnce(&mut ConfigTxt)) -> Result<()> {
    let file = config_txt(config_dir);
    let before = ConfigTxt::read(&file).with_context(|| format!("read {}", file.display()))?;
    let mut after = before.clone();
    change(&mut after);
    if after == before {
        return Ok(());
    }
    after.write(&file).with_context(|| {
        format!(
            "Could not write {}. Equalizer APO's config directory is normally writable \
             without elevation; check permissions.",
            file.display()
        )
    })
}

/// Make sure config.txt pulls in our managed file. Idempotent; also migrates
/// away any pre-rename include line and directory.
pub fn ensure_include(config_dir: &str) -> Result<()> {
    change_config_txt(config_dir, ConfigTxt::add_include)?;
    let legacy_dir = Path::new(config_dir).join(LEGACY_DIR);
    if legacy_dir.is_dir() {
        fs::remove_dir_all(&legacy_dir).ok();
    }
    Ok(())
}

/// Turn off the EQ in config.txt that isn't Impulse's, after saving a copy of
/// the file in Impulse's folder.
pub fn turn_off_other_eq(config_dir: &str) -> Result<()> {
    ConfigTxt::read(&config_txt(config_dir))
        .and_then(|config| config.back_up(&managed_dir(config_dir)))
        .context("Could not back up config.txt, so nothing was changed")?;
    change_config_txt(config_dir, ConfigTxt::turn_off_other_eq)
}

/// Undo `turn_off_other_eq`.
pub fn turn_on_other_eq(config_dir: &str) -> Result<()> {
    change_config_txt(config_dir, ConfigTxt::turn_on_other_eq)
}

/// One device's rendered section of the managed config.
pub struct DeviceSection {
    /// EAPO Device: pattern — we use the endpoint GUID, which is unique.
    pub device_pattern: String,
    /// Human-readable comment (device + profile names).
    pub comment: String,
    /// Filter lines, e.g. "Convolution: profiles\\X\\minphase_48000.wav"
    pub lines: Vec<String>,
}

/// Regenerate the managed file. With `enabled == false` an empty (comment-only)
/// file is written, which EAPO hot-reloads to bypass all our filters.
pub fn write_managed_config(
    config_dir: &str,
    enabled: bool,
    sections: &[DeviceSection],
) -> Result<()> {
    let dir = managed_dir(config_dir);
    fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;

    let mut out = String::new();
    // ASCII only: Equalizer APO reads config files in the ANSI codepage.
    out.push_str("# Generated by Impulse. Do not edit - changes will be overwritten.\n");
    if !enabled {
        out.push_str("# EQ is currently disabled from Impulse.\n");
    } else {
        for s in sections {
            out.push('\n');
            out.push_str(&format!("# {}\n", s.comment));
            out.push_str(&format!("Device: {}\n", s.device_pattern));
            for line in &s.lines {
                out.push_str(line);
                out.push('\n');
            }
        }
        // Close the last Device scope so nothing leaks onto other devices.
        if !sections.is_empty() {
            out.push_str("\nDevice: 00000000-none-ffff-ffff-000000000000\n");
        }
    }

    let file = dir.join(MANAGED_FILE);
    fs::write(&file, out).with_context(|| format!("write {}", file.display()))?;
    Ok(())
}

/// Copy a profile's files into the EAPO config dir so audiodg can read them.
/// Returns the directory the files were placed in.
pub fn install_profile_files(
    config_dir: &str,
    profile_key: &str,
    files: &[(String, Vec<u8>)],
) -> Result<PathBuf> {
    profiles::install(&profiles_dir(config_dir), profile_key, files)
}
