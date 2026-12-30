//! Impulse for Windows. This process always runs: it has the tray icon, and
//! does all the work. It stays small, as it has no window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod tray;
mod worker;

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result};
use impulse_windows::Engine;
use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Shell::{FOLDERID_RoamingAppData, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};

/// Names the settings folder and the running copy. Impulse 1.x uses the same.
const ID: &str = "com.ciddan.impulse";

fn main() {
    if let Err(error) = run() {
        let text = HSTRING::from(format!("Impulse could not start.\n\n{error:#}"));
        unsafe { MessageBoxW(None, &text, w!("Impulse"), MB_OK | MB_ICONERROR) };
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let id = test_setting("IMPULSE_TEST_ID").unwrap_or_else(|| ID.into());
    let Some(_only_copy) = only_copy(&id)? else {
        return Ok(());
    };
    let data_dir = roaming_app_data()?.join(id);
    let engine = match test_setting("IMPULSE_TEST_CONFIG_DIR") {
        Some(config_dir) => Engine::open_with_config_dir(data_dir, config_dir),
        None => Engine::open(data_dir),
    };
    tray::run(Arc::new(engine))
}

/// Debug builds can run next to the real Impulse, without changing the sound.
fn test_setting(name: &str) -> Option<String> {
    cfg!(debug_assertions)
        .then(|| std::env::var(name).ok())
        .flatten()
}

/// Keep this for as long as the app runs. None when another copy already does,
/// also when that is Impulse 1.x: two would undo each other's changes.
fn only_copy(id: &str) -> Result<Option<HANDLE>> {
    unsafe {
        let mutex = CreateMutexW(None, true, &HSTRING::from(format!("{id}-sim")))?;
        Ok((GetLastError() != ERROR_ALREADY_EXISTS).then_some(mutex))
    }
}

fn roaming_app_data() -> Result<PathBuf> {
    unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_RoamingAppData, KF_FLAG_DEFAULT, None)
            .context("find the folder for settings")?;
        let folder = path.to_hstring();
        CoTaskMemFree(Some(path.as_ptr() as *const _));
        Ok(PathBuf::from(folder.to_os_string()))
    }
}
