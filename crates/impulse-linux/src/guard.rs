//! The crash guard: while Surround is on, a missing filter means silence and not
//! sound at full level. It is a small script inside WirePlumber, which decides
//! where sound goes, so it works when Impulse itself isn't running.

use std::fs;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

use anyhow::{bail, Context, Result};

use crate::pipewire::{restart_wireplumber, Snapshot};
use crate::settings::write_atomic;

const SCRIPT: &str = include_str!("guard.lua");
/// WirePlumber gives up, and all sound with it, when something required doesn't
/// load. So only an empty entry is required, and it merely wants the guard.
const CONFIG: &str = r#"# Loads Impulse's crash guard. Installed by Impulse.
wireplumber.components = [
    { name = impulse-guard.lua, type = script/lua, provides = custom.impulse-guard }
    { type = virtual, provides = custom.impulse, wants = [ custom.impulse-guard ] }
]
wireplumber.profiles = { main = { custom.impulse = required } }
"#;

fn files(data: &Path, config: &Path) -> [(PathBuf, &'static str); 2] {
    [
        (data.join("wireplumber/scripts/impulse-guard.lua"), SCRIPT),
        (
            config.join("wireplumber/wireplumber.conf.d/90-impulse-guard.conf"),
            CONFIG,
        ),
    ]
}

/// Whether this version of the guard is where WirePlumber finds it.
pub fn installed(data: &Path, config: &Path) -> bool {
    let current = |(file, content): &(PathBuf, &str)| {
        fs::read_to_string(file).is_ok_and(|now| now == *content)
    };
    files(data, config).iter().all(current)
}

/// Install the guard, restart WirePlumber and wait until it is in place. Sound
/// stops for a moment.
pub fn set_up(data: &Path, config: &Path) -> Result<()> {
    install(data, config)?;
    restart_wireplumber()?;
    for _ in 0..50 {
        sleep(Duration::from_millis(200));
        if Snapshot::now().is_ok_and(|s| s.guard_loaded() && !s.outputs().is_empty()) {
            return Ok(());
        }
    }
    bail!("WirePlumber didn't load Impulse's script")
}

/// Put the guard where WirePlumber finds it, given the user's data and config
/// folders. True if anything changed: WirePlumber then has to be restarted.
pub fn install(data: &Path, config: &Path) -> Result<bool> {
    let mut changed = false;
    for (file, content) in files(data, config) {
        if fs::read_to_string(&file).is_ok_and(|now| now == content) {
            continue;
        }
        let dir = file.parent().unwrap();
        fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
        write_atomic(&file, content)?;
        changed = true;
    }
    Ok(changed)
}
