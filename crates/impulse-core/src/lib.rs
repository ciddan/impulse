//! The parts of Impulse that don't depend on an operating system, an audio
//! system or a UI toolkit. Each app supplies those itself.

pub mod ash;
pub mod autoeq;
pub mod curves;
pub mod fft;
pub mod gain;
pub mod head_guide;
pub mod heads;
pub mod knockout;
pub mod profiles;
pub mod state;
pub mod surround;

/// An empty folder for one test's files.
#[cfg(test)]
fn test_dir(name: &str) -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/test-files")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
