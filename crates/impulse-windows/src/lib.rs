//! What Impulse does on Windows, without a user interface: finding devices,
//! writing Equalizer APO's config, and keeping the settings.

pub mod autostart;
pub mod config_txt;
pub mod device_watch;
pub mod devices;
pub mod eapo;
pub mod engine;
pub mod irs;
pub mod managed_config;
pub mod surround;
pub mod updates;

pub use engine::Engine;

/// An empty folder for one test's files.
#[cfg(test)]
fn test_dir(name: &str) -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/test-files/windows")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
