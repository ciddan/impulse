//! The crash guard: while Surround is on, a missing filter means silence and not
//! sound at full level. It is a small script inside WirePlumber, which decides
//! where sound goes, so it works when Impulse itself isn't running.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result};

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

/// Put the guard where WirePlumber finds it, given the user's data and config
/// folders. True if anything changed: WirePlumber then has to be restarted.
pub fn install(data: &Path, config: &Path) -> Result<bool> {
    let mut changed = false;
    for (file, content) in [
        (data.join("wireplumber/scripts/impulse-guard.lua"), SCRIPT),
        (
            config.join("wireplumber/wireplumber.conf.d/90-impulse-guard.conf"),
            CONFIG,
        ),
    ] {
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
