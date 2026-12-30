//! A trial of Impulse with a native WinUI interface, to compare with the Tauri
//! one. It shows the real devices, profiles and settings, but only reads them:
//! nothing here can change the sound or save anything.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod chart;
#[cfg(windows)]
mod data;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod window;

#[cfg(windows)]
fn main() {
    let asked = |option: &str| std::env::args().any(|a| a == option);
    if asked("--window") {
        windows_reactor::App::run_component::<window::Main>(()).unwrap();
    } else {
        tray::run(!asked("--minimized")).unwrap();
    }
}

#[cfg(not(windows))]
fn main() {}
