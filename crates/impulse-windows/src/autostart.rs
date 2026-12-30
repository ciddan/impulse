//! Starting with Windows: the same entry in the registry as Impulse 1.x used.

use std::io;

use anyhow::{Context, Result};
use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_SET_VALUE, REG_BINARY};
use winreg::{RegKey, RegValue};

const RUN: &str = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Run";
/// Where Task Manager and Settings keep what the user turned off there.
const APPROVED: &str =
    "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run";
const NAME: &str = "Impulse";

/// Whether this app starts with Windows.
pub fn is_enabled() -> bool {
    // An Impulse 1.x that ran as administrator set it for all users.
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .any(|root| is_enabled_in(&RegKey::predef(root), RUN, APPROVED))
}

/// Start this program with Windows, in the tray, or stop doing that.
pub fn set_enabled(enabled: bool) -> Result<()> {
    let user = RegKey::predef(HKEY_CURRENT_USER);
    if enabled {
        let program = std::env::current_exe().context("find this program")?;
        let command = format!("\"{}\" --minimized", program.display());
        enable_in(&user, RUN, APPROVED, &command)
    } else {
        disable_in(&user, RUN)?;
        disable_in(&RegKey::predef(HKEY_LOCAL_MACHINE), RUN)
    }
    .context("Could not change what starts with Windows")
}

fn is_enabled_in(root: &RegKey, run: &str, approved: &str) -> bool {
    let is_registered = root
        .open_subkey(run)
        .and_then(|key| key.get_value::<String, _>(NAME))
        .is_ok();
    // The last eight bytes are the time it was turned off.
    let is_off = root
        .open_subkey(approved)
        .and_then(|key| key.get_raw_value(NAME))
        .is_ok_and(|value| {
            value.bytes.len() >= 8 && value.bytes.iter().rev().take(8).any(|b| *b != 0)
        });
    is_registered && !is_off
}

fn enable_in(root: &RegKey, run: &str, approved: &str, command: &str) -> io::Result<()> {
    root.create_subkey(run)?.0.set_value(NAME, &command)?;
    let on = RegValue {
        vtype: REG_BINARY,
        bytes: vec![2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0].into(),
    };
    match root.open_subkey_with_flags(approved, KEY_SET_VALUE) {
        Ok(key) => key.set_raw_value(NAME, &on),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn disable_in(root: &RegKey, run: &str) -> io::Result<()> {
    // Look first: only an administrator can open the one for all users to write.
    let is_registered = root
        .open_subkey(run)
        .is_ok_and(|key| key.get_raw_value(NAME).is_ok());
    if !is_registered {
        return Ok(());
    }
    root.open_subkey_with_flags(run, KEY_SET_VALUE)?
        .delete_value(NAME)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Goes through everything with a registry key of its own.
    #[test]
    fn follows_the_user_and_task_manager() {
        let path = format!("Software\\ImpulseTest-{}", std::process::id());
        let user = RegKey::predef(HKEY_CURRENT_USER);
        let (root, _) = user.create_subkey(&path).unwrap();
        let is_enabled = || is_enabled_in(&root, "Run", "Approved");
        let command = "\"C:\\Impulse\\impulse.exe\" --minimized";

        assert!(!is_enabled());
        disable_in(&root, "Run").unwrap();
        enable_in(&root, "Run", "Approved", command).unwrap();
        assert!(is_enabled());

        // Task Manager turns it off, and Impulse back on.
        let (approved, _) = root.create_subkey("Approved").unwrap();
        let mut off = RegValue {
            vtype: REG_BINARY,
            bytes: vec![3, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8].into(),
        };
        approved.set_raw_value(NAME, &off).unwrap();
        assert!(!is_enabled());
        enable_in(&root, "Run", "Approved", command).unwrap();
        assert!(is_enabled());
        off.bytes = vec![2].into();
        approved.set_raw_value(NAME, &off).unwrap();
        assert!(is_enabled(), "too short to say anything");

        let (run, _) = root.create_subkey("Run").unwrap();
        assert_eq!(run.get_value::<String, _>(NAME).unwrap(), command);
        disable_in(&root, "Run").unwrap();
        assert!(!is_enabled());
        user.delete_subkey_all(&path).unwrap();
    }
}
