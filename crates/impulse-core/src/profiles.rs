//! Headphone profiles on disk: one folder per profile, holding its impulse
//! responses and AutoEq's curves.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

/// Marker source for user-supplied impulse responses.
pub const CUSTOM_SOURCE: &str = "custom";

/// The file a profile's measurement curves are stored as.
pub const CURVES_FILE: &str = "curves.csv";

/// Sample rates profiles come in, with the file each is stored as.
pub const IR_FILES: [(u32, &str); 2] =
    [(44100, "minphase_44100.wav"), (48000, "minphase_48000.wav")];

/// The stored impulse response recorded at exactly this rate, if there is one.
pub fn ir_file(rate: u32) -> Option<&'static str> {
    IR_FILES.iter().find(|(r, _)| *r == rate).map(|(_, f)| *f)
}

/// Whether a profile folder holds at least one impulse response.
pub fn has_ir(profile_dir: &Path) -> bool {
    IR_FILES.iter().any(|(_, f)| profile_dir.join(f).is_file())
}

/// Write a profile's files to its folder under `profiles_dir`.
/// Returns the directory the files were placed in.
pub fn install(
    profiles_dir: &Path,
    profile_key: &str,
    files: &[(String, Vec<u8>)],
) -> Result<PathBuf> {
    if files.is_empty() {
        bail!("no profile files to install");
    }
    let dir = profiles_dir.join(profile_key);
    fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    for (name, bytes) in files {
        let path = dir.join(name);
        fs::write(&path, bytes).with_context(|| format!("write {}", path.display()))?;
    }
    Ok(dir)
}

/// Filesystem-safe key for a profile.
pub fn sanitize_key(source: &str, name: &str) -> String {
    let raw = format!("{}__{}", source, name);
    raw.chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c => c,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir;

    #[test]
    fn only_exact_rates_have_an_ir() {
        assert_eq!(ir_file(44100), Some("minphase_44100.wav"));
        assert_eq!(ir_file(48000), Some("minphase_48000.wav"));
        assert_eq!(ir_file(96000), None);
    }

    #[test]
    fn keys_are_safe_folder_names() {
        assert_eq!(
            sanitize_key("crinacle", r#"A/B: "C" <1|2>*?\"#),
            "crinacle__A_B_ _C_ _1_2____"
        );
    }

    #[test]
    fn installs_and_finds_impulse_responses() {
        let dir = test_dir("install");
        assert!(install(&dir, "key", &[]).is_err());

        let folder = install(&dir, "key", &[(CURVES_FILE.into(), b"csv".to_vec())]).unwrap();
        assert_eq!(folder, dir.join("key"));
        assert!(!has_ir(&folder));

        install(
            &dir,
            "key",
            &[("minphase_48000.wav".into(), b"ir".to_vec())],
        )
        .unwrap();
        assert!(has_ir(&folder));
        assert_eq!(fs::read(folder.join(CURVES_FILE)).unwrap(), b"csv");
    }
}
