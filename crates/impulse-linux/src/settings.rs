//! What the user has set up: their headphones, which ones are on, and levels.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{fs, io};

use anyhow::{Context, Result};
use impulse_core::ash;
use impulse_core::gain::{self, LowShelf};
use impulse_core::profiles;
use impulse_core::state::AssignedProfile;
use serde::{Deserialize, Serialize};

pub const TRIM_DB: (f32, f32) = (-24.0, 0.0);

/// The headroom that keeps the loudest film scenes from clipping. All channels
/// at once are louder than stereo gets. Measured with the explosions in Blade
/// Runner 2049 and Oppenheimer: they peak at -4 and 0 dBFS with this.
pub const FILM_HEADROOM_DB: f32 = -8.0;

/// A pair of headphones and the output they are plugged into.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Headphones {
    #[serde(flatten)]
    pub profile: Profile,
    /// PipeWire's name for the output, which stays the same between restarts.
    pub device: String,
    /// The output's readable name, for when it is unplugged.
    pub device_name: String,
    /// Extra volume reduction, to even out headphones on the same output.
    #[serde(default)]
    pub trim_db: f32,
}

/// The shared profile type, comparable.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Profile(pub AssignedProfile);

impl PartialEq for Profile {
    fn eq(&self, other: &Self) -> bool {
        let key = |p: &AssignedProfile| {
            (
                p.source.clone(),
                p.form.clone(),
                p.name.clone(),
                p.bass_gain_db,
                p.bass_fc,
            )
        };
        key(&self.0) == key(&other.0)
    }
}

impl Headphones {
    /// Identifies the profile, and names its folder. Unlike on Windows this
    /// includes the measurement rig, so two measurements never share a folder.
    pub fn key(&self) -> String {
        let p = &self.profile.0;
        profiles::sanitize_key(&format!("{}__{}", p.source, p.form), &p.name)
    }

    pub fn shelf(&self) -> LowShelf {
        LowShelf::like_eapo(self.profile.0.bass_gain_db, self.profile.0.bass_fc)
    }
}

/// Where films are heard: around which head, in which room.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Space {
    pub head: String,
    pub room: Option<String>,
    /// How much of the room, from 0 to 1.
    pub amount: f32,
    /// How much of that voices get, or more exactly the centre channel.
    pub voices: f32,
    /// Off by default: a room's bass makes films boom and differ in loudness.
    pub room_bass: bool,
}

/// The head everyone starts with, a common measuring dummy.
pub const DEFAULT_HEAD: &str = ash::HEADS[0].id;

impl Default for Space {
    fn default() -> Self {
        Self {
            head: DEFAULT_HEAD.into(),
            room: None,
            amount: 1.0,
            voices: 0.3,
            room_bass: false,
        }
    }
}

/// What films sound like for now, to compare.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Listen {
    #[default]
    Space,
    NoRoom,
    PlainStereo,
}

/// What it takes to undo removing headphones.
#[derive(Debug, Clone)]
pub struct Removed {
    index: usize,
    headphones: Headphones,
    /// If the pair was in use, what took its place.
    replaced_by: Option<Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub enabled: bool,
    #[serde(default)]
    pub surround: bool,
    #[serde(default)]
    pub space: Space,
    /// Whether the sound is set up at login: see [`crate::login`].
    #[serde(default)]
    pub at_login: bool,
    /// Never saved, so comparing can't be left on by accident.
    #[serde(skip)]
    pub listen: Listen,
    pub headroom_db: f32,
    pub compensate_shelf: bool,
    pub headphones: Vec<Headphones>,
    /// Output -> key of the headphones in use there.
    pub active: BTreeMap<String, String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: true,
            surround: false,
            space: Space::default(),
            at_login: false,
            listen: Listen::default(),
            headroom_db: gain::DEFAULT_HEADROOM_DB,
            compensate_shelf: true,
            headphones: Vec::new(),
            active: BTreeMap::new(),
        }
    }
}

impl Settings {
    fn file(dir: &Path) -> PathBuf {
        dir.join("settings.json")
    }

    /// Defaults when there are no settings yet. Settings that exist but can't be
    /// read are an error, so they are never overwritten by accident.
    pub fn load(dir: &Path) -> Result<Self> {
        let file = Self::file(dir);
        let raw = match fs::read_to_string(&file) {
            Ok(raw) => raw,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e).with_context(|| format!("read {}", file.display())),
        };
        serde_json::from_str(&raw).with_context(|| format!("understand {}", file.display()))
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
        write_atomic(&Self::file(dir), &serde_json::to_string_pretty(self)?)
    }

    /// Headphones on an output, in the order they were added.
    pub fn on_device<'a>(&'a self, device: &str) -> impl Iterator<Item = &'a Headphones> + use<'a> {
        let device = device.to_string();
        self.headphones.iter().filter(move |h| h.device == device)
    }

    /// The headphones in use on an output.
    pub fn active_on(&self, device: &str) -> Option<&Headphones> {
        let key = self.active.get(device)?;
        self.on_device(device).find(|h| h.key() == *key)
    }

    pub fn active_on_mut(&mut self, device: &str) -> Option<&mut Headphones> {
        let key = self.active.get(device)?;
        self.headphones
            .iter_mut()
            .find(|h| h.device == device && h.key() == *key)
    }

    /// Add headphones and start using them. Adding a pair again changes nothing
    /// but which pair is in use.
    pub fn add(&mut self, headphones: Headphones) {
        let key = headphones.key();
        if !self.on_device(&headphones.device).any(|h| h.key() == key) {
            self.headphones.push(headphones.clone());
        }
        self.active.insert(headphones.device, key);
    }

    /// Remove headphones. If they were in use, the next pair on that output is.
    pub fn remove(&mut self, device: &str, key: &str) -> Option<Removed> {
        let index = self
            .headphones
            .iter()
            .position(|h| h.device == device && h.key() == key)?;
        let headphones = self.headphones.remove(index);
        let was_in_use = self.active.get(device).is_some_and(|k| k == key);
        let next = self.on_device(device).next().map(Headphones::key);
        if was_in_use {
            match &next {
                Some(next) => self.active.insert(device.into(), next.clone()),
                None => self.active.remove(device),
            };
        }
        Some(Removed {
            index,
            headphones,
            replaced_by: was_in_use.then_some(next),
        })
    }

    /// Undo a removal, and nothing the user has changed since.
    pub fn restore(&mut self, removed: Removed) {
        let (device, key) = (removed.headphones.device.clone(), removed.headphones.key());
        if self.on_device(&device).any(|h| h.key() == key) {
            return;
        }
        let index = removed.index.min(self.headphones.len());
        self.headphones.insert(index, removed.headphones);
        if removed.replaced_by.as_ref().map(Option::as_ref) == Some(self.active.get(&device)) {
            self.active.insert(device, key);
        }
    }

    /// Whether removing headphones leaves their output without any EQ, and so at
    /// full level.
    pub fn is_last_on_device(&self, h: &Headphones) -> bool {
        self.on_device(&h.device).count() == 1
    }

    /// Gain applied before the EQ. Never above 0 dB.
    pub fn pre_gain_db(&self, h: &Headphones) -> f32 {
        let headroom = gain::pre_gain_db(
            self.headroom_db,
            self.compensate_shelf,
            h.profile.0.bass_gain_db,
        );
        (headroom + h.trim_db).min(0.0)
    }

    /// Turn Surround on, with enough headroom for films. True if that had to be
    /// lowered.
    pub fn turn_surround_on(&mut self) -> bool {
        let lower = self.headroom_db > FILM_HEADROOM_DB;
        if lower {
            self.headroom_db = FILM_HEADROOM_DB;
        }
        self.surround = true;
        lower
    }
}

/// Replace a file in one step, so a crash never leaves half of it.
pub fn write_atomic(file: &Path, content: &str) -> Result<()> {
    let tmp = file.with_extension("tmp");
    fs::write(&tmp, content).with_context(|| format!("write {}", tmp.display()))?;
    fs::rename(&tmp, file).with_context(|| format!("replace {}", file.display()))
}

fn home(variable: &str, otherwise: &str) -> PathBuf {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(otherwise)
        })
}

/// Where programs keep the user's data.
pub fn data_home() -> PathBuf {
    home("XDG_DATA_HOME", ".local/share")
}

/// Where programs keep the user's configuration.
pub fn config_home() -> PathBuf {
    home("XDG_CONFIG_HOME", ".config")
}

/// Where Impulse keeps settings and profiles.
pub fn data_dir() -> PathBuf {
    data_home().join("impulse")
}

pub fn profile_dir(data_dir: &Path, h: &Headphones) -> PathBuf {
    data_dir.join("profiles").join(h.key())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn headphones(device: &str, name: &str) -> Headphones {
        Headphones {
            profile: Profile(AssignedProfile::new("oratory1990", "over-ear", name)),
            device: device.into(),
            device_name: "DAC".into(),
            trim_db: 0.0,
        }
    }

    fn dir(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-files/linux")
            .join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn saves_and_loads() {
        let dir = dir("settings");
        assert_eq!(Settings::load(&dir).unwrap(), Settings::default());
        let mut s = Settings::default();
        s.add(headphones("dac", "Ether CX"));
        s.active_on_mut("dac").unwrap().trim_db = -2.0;
        s.save(&dir).unwrap();
        assert_eq!(Settings::load(&dir).unwrap(), s);
    }

    #[test]
    fn unreadable_settings_are_an_error_not_a_fresh_start() {
        let dir = dir("broken");
        fs::write(dir.join("settings.json"), "{ oops").unwrap();
        assert!(Settings::load(&dir).is_err());
    }

    #[test]
    fn each_output_remembers_its_own_headphones() {
        let mut s = Settings::default();
        s.add(headphones("jot", "Ether CX"));
        s.add(headphones("jot", "Edition XS"));
        s.add(headphones("dongle", "Maxwell"));
        s.add(headphones("jot", "Edition XS"));
        assert_eq!(s.headphones.len(), 3);
        assert_eq!(s.active_on("jot").unwrap().profile.0.name, "Edition XS");
        assert_eq!(s.active_on("dongle").unwrap().profile.0.name, "Maxwell");

        let key = s.active["jot"].clone();
        s.remove("jot", &key);
        assert_eq!(s.active_on("jot").unwrap().profile.0.name, "Ether CX");
        let key = s.active["jot"].clone();
        s.remove("jot", &key);
        assert!(s.active_on("jot").is_none());
        assert_eq!(s.headphones.len(), 1);
    }

    #[test]
    fn undoing_a_removal_keeps_later_changes() {
        let mut s = Settings::default();
        for name in ["one", "two", "three"] {
            s.add(headphones("dac", name));
        }
        let names = |s: &Settings| {
            let name = |h: &Headphones| h.profile.0.name.clone();
            s.headphones.iter().map(name).collect::<Vec<_>>()
        };
        let in_use = |s: &Settings| s.active_on("dac").unwrap().profile.0.name.clone();
        let three = headphones("dac", "three").key();

        let removed = s.remove("dac", &three).unwrap();
        assert_eq!((names(&s).len(), in_use(&s)), (2, "one".into()));
        s.headroom_db = -9.0;
        s.active_on_mut("dac").unwrap().trim_db = -4.0;
        s.restore(removed.clone());
        assert_eq!(names(&s), ["one", "two", "three"]);
        assert_eq!(in_use(&s), "three");
        assert_eq!((s.headroom_db, s.headphones[0].trim_db), (-9.0, -4.0));
        // Pressing it twice, or adding the pair again first, changes nothing.
        s.restore(removed);
        assert_eq!(names(&s).len(), 3);

        // Another pair picked meanwhile stays in use.
        let removed = s.remove("dac", &three).unwrap();
        s.add(headphones("dac", "two"));
        s.restore(removed);
        assert_eq!(in_use(&s), "two");

        // The only pair on an output comes back in use.
        s.add(headphones("other", "single"));
        let key = s.active["other"].clone();
        let removed = s.remove("other", &key).unwrap();
        assert!(s.active_on("other").is_none());
        s.restore(removed);
        assert!(s.active_on("other").is_some());
        assert!(s.remove("other", "unknown").is_none());
    }

    #[test]
    fn measurements_from_different_rigs_do_not_share_a_folder() {
        let a = headphones("dac", "HD 600");
        let mut b = a.clone();
        b.profile.0.form = "other rig".into();
        assert_ne!(a.key(), b.key());
    }

    #[test]
    fn level_is_only_ever_lowered() {
        let mut s = Settings::default();
        let mut h = headphones("dac", "x");
        h.profile.0.bass_gain_db = 6.0;
        h.trim_db = -1.0;
        assert_eq!(s.pre_gain_db(&h), -10.0);
        s.surround = true;
        assert_eq!(s.pre_gain_db(&h), -10.0, "Surround has no cut of its own");
        s.headroom_db = 5.0;
        h.profile.0.bass_gain_db = 0.0;
        assert_eq!(s.pre_gain_db(&h), 0.0);
    }

    #[test]
    fn surround_makes_room_for_films_where_the_user_sees_it() {
        let mut s = Settings::default();
        assert!(s.turn_surround_on());
        assert_eq!((s.surround, s.headroom_db), (true, FILM_HEADROOM_DB));
        s.headroom_db = -12.0;
        assert!(!s.turn_surround_on(), "more is fine");
        assert_eq!(s.headroom_db, -12.0);
    }
}
