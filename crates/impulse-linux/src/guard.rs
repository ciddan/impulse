//! The crash guard: while Surround is on, a missing filter means silence and not
//! sound at full level. It is a small script inside WirePlumber, which decides
//! where sound goes, so it works when Impulse itself isn't running.

use std::fs;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

use anyhow::{bail, Context, Result};

use crate::pipewire::{restart_wireplumber, Snapshot};
use crate::settings::{config_home, data_home, write_atomic};

const SCRIPT: &str = include_str!("guard.lua");
/// WirePlumber gives up, and all sound with it, when something required doesn't
/// load. So only an empty entry is required, and it merely wants the guard.
const CONFIG: &str = include_str!("guard.conf");

/// Where WirePlumber may find the guard. A package of Impulse brings it along, so
/// it goes away together with the app: a guard without Impulse would mean silence.
/// Otherwise it is put in the user's own folders.
pub struct Places {
    pub package: PathBuf,
    pub data: PathBuf,
    pub config: PathBuf,
}

impl Places {
    pub fn of_user() -> Self {
        Self {
            package: "/usr/share".into(),
            data: data_home(),
            config: config_home(),
        }
    }

    /// Whether the package of this very version is installed.
    fn packaged(&self) -> bool {
        files(&self.package, &self.package).iter().all(is_current)
    }

    fn users(&self) -> [(PathBuf, &'static str); 2] {
        files(&self.data, &self.config)
    }

    /// Whether this version of the guard is the one WirePlumber finds. The user's
    /// files go before those of the package.
    pub fn installed(&self) -> bool {
        let users = self.users();
        let nothing_else = || users.iter().all(|f| !f.0.exists());
        users.iter().all(is_current) || (self.packaged() && nothing_else())
    }

    /// Leave it to the package, if there is one, once it has the same.
    pub fn tidy(&self) -> Result<()> {
        if self.packaged() && self.users().iter().all(is_current) {
            self.remove_users()?;
        }
        Ok(())
    }

    fn remove_users(&self) -> Result<bool> {
        let mut changed = false;
        for (file, _) in self.users() {
            if file.exists() {
                fs::remove_file(&file).with_context(|| format!("remove {}", file.display()))?;
                changed = true;
            }
        }
        Ok(changed)
    }

    /// Put the guard where WirePlumber finds it. True if anything changed:
    /// WirePlumber then has to be restarted.
    pub fn install(&self) -> Result<bool> {
        if self.packaged() {
            return self.remove_users();
        }
        let mut changed = false;
        for file in self.users().iter().filter(|f| !is_current(f)) {
            let dir = file.0.parent().unwrap();
            fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
            write_atomic(&file.0, file.1)?;
            changed = true;
        }
        Ok(changed)
    }

    /// Install the guard, restart WirePlumber and wait until it is in place. Sound
    /// stops for a moment.
    pub fn set_up(&self) -> Result<()> {
        self.install()?;
        restart_wireplumber()?;
        for _ in 0..50 {
            sleep(Duration::from_millis(200));
            if Snapshot::now().is_ok_and(|s| s.guard_loaded() && !s.outputs().is_empty()) {
                return Ok(());
            }
        }
        bail!("WirePlumber didn't load Impulse's script")
    }
}

fn is_current((file, content): &(PathBuf, &str)) -> bool {
    fs::read_to_string(file).is_ok_and(|now| now == *content)
}

fn files(data: &Path, config: &Path) -> [(PathBuf, &'static str); 2] {
    let config = config.join(CONFIGS);
    let script = data.join("wireplumber/scripts/impulse-guard.lua");
    [
        (script, SCRIPT),
        (config.join("90-impulse-guard.conf"), CONFIG),
    ]
}

const CONFIGS: &str = "wireplumber/wireplumber.conf.d";

#[cfg(test)]
mod tests {
    use super::*;

    fn places(test: &str) -> Places {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-files/linux")
            .join(test);
        let _ = fs::remove_dir_all(&dir);
        Places {
            package: dir.join("usr"),
            data: dir.join("data"),
            config: dir.join("config"),
        }
    }

    fn install_package(p: &Places) {
        for (file, content) in files(&p.package, &p.package) {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, content).unwrap();
        }
    }

    #[test]
    fn without_a_package_it_goes_to_the_users_folders() {
        let p = places("guard-own");
        assert!(!p.installed());
        assert!(p.install().unwrap());
        assert!(p.installed());
        assert!(!p.install().unwrap());
        p.tidy().unwrap();
        assert!(p.installed(), "there is no package to leave it to");
        fs::write(&p.users()[0].0, "an old version").unwrap();
        assert!(!p.installed());
    }

    /// Or uninstalling the package would leave a guard behind, and silence.
    #[test]
    fn nothing_stays_in_the_users_folders_with_a_package() {
        let p = places("guard-package");
        p.install().unwrap();
        install_package(&p);
        assert!(p.installed());
        p.tidy().unwrap();
        assert!(p.installed());
        assert!(p.users().iter().all(|f| !f.0.exists()));
        assert!(!p.install().unwrap());

        // One from an older version is still the one that runs.
        fs::create_dir_all(p.users()[0].0.parent().unwrap()).unwrap();
        fs::write(&p.users()[0].0, "an old version").unwrap();
        p.tidy().unwrap();
        assert!(!p.installed());
        assert!(p.install().unwrap());
        assert!(p.installed());
    }
}
