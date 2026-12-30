//! The settings for surround sound, and what follows from them.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result};
use impulse_core::ash;
use impulse_core::surround::Amount;
use serde::{Deserialize, Serialize};

use super::live::{self, Live, Playing};
use super::output::{self, Outputs, Situation, Switch};
use super::{recordings, After, Listen, Processor, Sound};
use crate::devices::{self, AudioDevice};
use crate::managed_config::DeviceEq;

/// What films sound like: a head, and maybe a room.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Space {
    pub head: String,
    /// The one that suits the user, to go back to after trying others.
    pub my_head: Option<String>,
    pub room: Option<String>,
    /// How much of the room, from 0 to 1.
    pub amount: f32,
    /// How much of that voices get, or more exactly the centre channel.
    pub voices: f32,
    /// Off by default: a room's bass makes films boom and differ in loudness.
    pub room_bass: bool,
}

impl Default for Space {
    fn default() -> Self {
        Self {
            head: ash::HEADS[0].id.into(),
            my_head: None,
            room: None,
            amount: 1.0,
            voices: 0.3,
            room_bass: false,
        }
    }
}

/// In a file of their own: Impulse 1.1 shares state.json, and would lose them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    /// The GUID of the headphones' device.
    pub headphones: Option<String>,
    /// All sound comes through Impulse while Surround is on, and not only from
    /// programs that play on the surround device by themselves.
    pub all_sound: bool,
    /// What Windows played on before Impulse changed it.
    pub output_before: Option<Outputs>,
    pub space: Space,
    /// Not kept, so that comparing can't be left on by accident.
    #[serde(skip)]
    pub listen: Listen,
}

impl Settings {
    fn file(data_dir: &Path) -> PathBuf {
        data_dir.join("surround.json")
    }

    fn load(data_dir: &Path) -> Self {
        let raw = fs::read_to_string(Self::file(data_dir)).ok();
        raw.and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    fn save(&self, data_dir: &Path) -> Result<()> {
        fs::create_dir_all(data_dir)?;
        let file = Self::file(data_dir);
        // Never half of it.
        let tmp = file.with_extension("tmp");
        fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        fs::rename(&tmp, &file).with_context(|| format!("write {}", file.display()))
    }

    fn sound(&self) -> Sound {
        let part = |v: f32| match v.is_finite() {
            true => f64::from(v.clamp(0.0, 1.0)),
            false => 0.0,
        };
        Sound {
            amount: Amount {
                room: part(self.space.amount),
                voices: part(self.space.voices),
                bass: self.space.room_bass,
            },
            listen: self.listen,
        }
    }
}

/// The virtual device that programs play surround on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cable {
    Missing,
    /// It's there, but takes fewer channels than films have.
    Stereo,
    Ready,
}

/// What a window shows.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct View {
    pub settings: Settings,
    /// Not in the settings when they are saved.
    pub listen: Listen,
    /// The user's own recordings.
    pub own: Vec<String>,
    pub cable: Cable,
    /// Whether programs play on it, unless they are told otherwise.
    pub cable_is_default: bool,
    /// The devices that can be the headphones: their GUIDs and names.
    pub devices: Vec<(String, String)>,
    pub playing: Playing,
}

/// What is still on its way to the headphones was made for the EQ before, so
/// let it be heard before the EQ changes.
const ON_ITS_WAY: Duration = Duration::from_millis(150);

struct Running {
    from: String,
    to: String,
    /// The headphones' GUID, and what Equalizer APO does to them.
    guid: String,
    eq: Option<DeviceEq>,
    head: String,
    room: Option<String>,
    live: Live,
}

impl Running {
    /// Returns whether that's different from before.
    fn follow(&mut self, eqs: &HashMap<String, DeviceEq>) -> bool {
        let eq = eqs.get(&self.guid.to_lowercase());
        if eq == self.eq.as_ref() {
            return false;
        }
        let after = eq.map_or_else(|| Ok(After::nothing()), After::eq);
        self.live.set_after(after.unwrap_or_else(|e| {
            eprintln!("can't know how loud films will be: {e:#}");
            After::nothing()
        }));
        self.eq = eq.cloned();
        true
    }
}

pub struct Surround {
    data_dir: PathBuf,
    settings: Mutex<Settings>,
    running: Mutex<Option<Running>>,
    /// Only used while `running` is locked. None once Impulse quits.
    switch: Mutex<Option<Switch>>,
    /// What Equalizer APO does to each device, by GUID.
    eqs: Mutex<HashMap<String, DeviceEq>>,
    /// Why nothing plays, when it should.
    problem: Mutex<Option<String>>,
    changed: Arc<dyn Fn() + Send + Sync>,
}

/// Whether films can be played on this device.
fn is_cable(name: &str) -> bool {
    name.contains("VB-Audio Virtual Cable")
}

/// It has a second name with 16 channels, which programs don't choose.
fn find_cable(devices: &[AudioDevice]) -> Option<&AudioDevice> {
    let mut cables = devices.iter().filter(|d| is_cable(&d.name));
    cables.find(|d| !d.name.contains("16"))
}

/// Which device has the headphones, until the user says so: the one that plays
/// now, or else one with a headphone profile. Never a cable, which would hear
/// itself.
fn guess_headphones(devices: &[AudioDevice], has_profile: impl Fn(&str) -> bool) -> Option<String> {
    let mut real = devices.iter().filter(|d| !is_cable(&d.name));
    real.clone()
        .find(|d| d.is_default)
        .or_else(|| real.find(|d| has_profile(&d.guid)))
        .map(|d| d.guid.clone())
}

impl Surround {
    /// `changed` is called whenever something else plays. It mustn't take long.
    pub fn open(data_dir: PathBuf, changed: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            settings: Mutex::new(Settings::load(&data_dir)),
            data_dir,
            running: Mutex::default(),
            switch: Mutex::new(Some(Switch::default())),
            eqs: Mutex::default(),
            problem: Mutex::default(),
            changed: Arc::new(changed),
        }
    }

    fn settings(&self) -> MutexGuard<'_, Settings> {
        self.settings.lock().unwrap()
    }

    fn change(&self, change: impl FnOnce(&mut Settings)) -> Result<()> {
        {
            let mut settings = self.settings();
            let mut new = settings.clone();
            change(&mut new);
            new.save(&self.data_dir)?;
            *settings = new;
        }
        self.update();
        Ok(())
    }

    /// Get the recordings that the settings need.
    pub async fn fetch(&self) -> Result<()> {
        let Settings { enabled, space, .. } = self.settings().clone();
        if enabled {
            for name in [Some(space.head), space.room].into_iter().flatten() {
                recordings::fetch(&self.data_dir, &name).await?;
            }
            self.update();
        }
        Ok(())
    }

    pub async fn set_enabled(
        &self,
        enabled: bool,
        has_profile: impl Fn(&str) -> bool,
    ) -> Result<()> {
        if enabled {
            let space = self.settings().space.clone();
            for name in [Some(space.head), space.room].into_iter().flatten() {
                recordings::fetch(&self.data_dir, &name).await?;
            }
        }
        let devices = devices::list_render_devices()?;
        self.change(|settings| {
            settings.enabled = enabled;
            if settings.headphones.is_none() {
                settings.headphones = guess_headphones(&devices, has_profile);
            }
        })
    }

    pub async fn set_head(&self, head: String) -> Result<()> {
        recordings::fetch(&self.data_dir, &head).await?;
        self.change(|settings| settings.space.head = head)
    }

    pub async fn set_room(&self, room: Option<String>) -> Result<()> {
        if let Some(room) = &room {
            recordings::fetch(&self.data_dir, room).await?;
        }
        self.change(|settings| settings.space.room = room)
    }

    /// Add a file of the user's own, and use it as a room or a head.
    pub fn use_own(&self, file: &Path, as_room: bool) -> Result<()> {
        let name = recordings::add_own(&self.data_dir, file)?;
        self.change(|settings| match as_room {
            true => settings.space.room = Some(name),
            false => settings.space.head = name,
        })
    }

    pub fn set_amount(&self, amount: f32) -> Result<()> {
        self.change(|settings| settings.space.amount = amount.clamp(0.0, 1.0))
    }

    pub fn set_voices(&self, voices: f32) -> Result<()> {
        self.change(|settings| settings.space.voices = voices.clamp(0.0, 1.0))
    }

    pub fn set_room_bass(&self, on: bool) -> Result<()> {
        self.change(|settings| settings.space.room_bass = on)
    }

    pub fn set_headphones(&self, guid: String) -> Result<()> {
        self.change(|settings| settings.headphones = Some(guid))
    }

    pub fn set_all_sound(&self, on: bool) -> Result<()> {
        self.change(|settings| settings.all_sound = on)
    }

    pub fn set_listen(&self, listen: Listen) {
        self.settings().listen = listen;
        self.update();
    }

    /// Equalizer APO will do this to the devices, as soon as this returns.
    pub fn set_eqs(&self, eqs: &HashMap<String, DeviceEq>) {
        *self.eqs.lock().unwrap() = eqs.clone();
        let mut running = self.running.lock().unwrap();
        let changed = running.as_mut().is_some_and(|now| now.follow(eqs));
        drop(running);
        if changed {
            thread::sleep(ON_ITS_WAY);
        }
    }

    /// Play as the settings and the devices are now.
    pub fn update(&self) {
        let mut running = self.running.lock().unwrap();
        let mut switch = self.switch.lock().unwrap();
        let Some(switch) = &mut *switch else { return };
        let settings = self.settings().clone();
        let on = settings.enabled && settings.all_sound;
        let was_running = running.is_some();
        // Where the sound goes, if it goes on.
        let result = match settings.enabled {
            true => self.play(&mut running, &settings),
            false => Ok(None),
        };
        let plays_on = result.as_ref().ok().cloned().flatten();
        if on && plays_on.is_some() && !was_running {
            // Let it begin, or the first moment would be lost.
            thread::sleep(ON_ITS_WAY);
        }
        if let Err(e) = self.switch_output(switch, on, plays_on.as_deref(), &running) {
            eprintln!("change Windows' output: {e:#}");
        }
        if plays_on.is_none() {
            *running = None;
        }
        *self.problem.lock().unwrap() = result.err().map(|e| format!("{e:#}"));
    }

    /// Put Windows' output back and stop playing, for good.
    pub fn quit(&self) {
        let mut running = self.running.lock().unwrap();
        if let Some(mut switch) = self.switch.lock().unwrap().take() {
            if let Err(e) = self.switch_output(&mut switch, false, None, &running) {
                eprintln!("put Windows' output back: {e:#}");
            }
        }
        *running = None;
    }

    /// Change Windows' output if it's time to. `running` still plays, so that
    /// there's no moment without sound.
    fn switch_output(
        &self,
        switch: &mut Switch,
        on: bool,
        plays_on: Option<&str>,
        running: &Option<Running>,
    ) -> Result<()> {
        let mut settings = self.settings().clone();
        if !on && settings.output_before.is_none() {
            // Most of the time. But the switch has to know that it's off.
            *switch = Switch::default();
            return Ok(());
        }
        let devices = devices::list_render_devices()?;
        let cable = find_cable(&devices).map(|d| d.id.as_str());
        let others = devices.iter().filter(|d| !is_cable(&d.name));
        let others: Vec<_> = others.map(|d| d.id.as_str()).collect();
        let now = Outputs::now();
        let next = switch.next(
            &mut settings.output_before,
            &Situation {
                on,
                plays_on,
                now: &now,
                cable,
                others: &others,
            },
        );
        // Before it's changed, so that a crash can be repaired.
        let save = |before| {
            let mut now = self.settings();
            if now.output_before != before {
                now.output_before = before;
                now.save(&self.data_dir)?;
            }
            Ok::<_, anyhow::Error>(())
        };
        let (Some(next), Some(cable)) = (next, cable) else {
            return save(settings.output_before);
        };
        if next.main() == cable {
            save(settings.output_before)?;
            let is_silent = |now: &Running| now.live.playing() == Playing::Nothing;
            if running.as_ref().is_none_or(is_silent) {
                if let Err(e) = output::full_volume(cable) {
                    eprintln!("turn the surround device up: {e:#}");
                }
            }
            return next.choose().inspect_err(|_| {
                switch.failed();
                // It may have been changed for only one of them.
                if now.choose().is_ok() {
                    let _ = save(None);
                }
            });
        }
        let headphones = devices
            .iter()
            .find(|d| Some(&d.guid) == settings.headphones.as_ref());
        if headphones.is_some_and(|d| d.id == next.main()) {
            // It's no reason to leave the user without sound.
            if let Err(e) = output::carry_volume(cable, next.main()) {
                eprintln!("carry the volume over: {e:#}");
            }
        }
        next.choose()?;
        save(settings.output_before)?;
        if running.is_some() {
            thread::sleep(ON_ITS_WAY);
        }
        Ok(())
    }

    /// Returns the ID of the device it plays on. None if it can't, and the window
    /// says why.
    fn play(&self, running: &mut Option<Running>, settings: &Settings) -> Result<Option<String>> {
        let devices = devices::list_render_devices()?;
        let Some(cable) = find_cable(&devices) else {
            return Ok(None);
        };
        let headphones = devices
            .iter()
            .filter(|d| !is_cable(&d.name))
            .find(|d| Some(&d.guid) == settings.headphones.as_ref())
            .context("The headphones' output isn't connected")?;
        if live::channel_count(&cable.id)? < 6 {
            return Ok(None);
        }
        let Space { head, room, .. } = &settings.space;
        let sound = settings.sound();
        let processor = || {
            let room = room
                .as_ref()
                .map(|room| recordings::read(&self.data_dir, room));
            let head = recordings::read(&self.data_dir, head)?;
            Processor::new(&head, room.transpose()?.as_ref(), sound)
        };
        match running {
            Some(now) if (&now.from, &now.to) == (&cable.id, &headphones.id) => {
                if (&now.head, &now.room) == (head, room) {
                    now.live.set(sound);
                } else {
                    now.live.replace(processor()?);
                    (now.head, now.room) = (head.clone(), room.clone());
                }
            }
            _ => {
                let processor = processor()?;
                // One at a time, or both would be heard.
                *running = None;
                let changed = self.changed.clone();
                let (from, to) = (cable.id.clone(), headphones.id.clone());
                let new = running.insert(Running {
                    live: Live::start(from.clone(), to.clone(), processor, None, move || {
                        changed()
                    })?,
                    from,
                    to,
                    guid: headphones.guid.clone(),
                    eq: None,
                    head: head.clone(),
                    room: room.clone(),
                });
                new.follow(&self.eqs.lock().unwrap());
            }
        }
        Ok(Some(headphones.id.clone()))
    }

    pub fn view(&self) -> Result<View> {
        let devices = devices::list_render_devices()?;
        let cable = find_cable(&devices);
        let settings = self.settings().clone();
        let running = self.running.lock().unwrap();
        let playing = match (&*running, self.problem.lock().unwrap().clone()) {
            (_, Some(problem)) => Playing::Failed(problem),
            (Some(running), None) => running.live.playing(),
            (None, None) => Playing::Nothing,
        };
        Ok(View {
            listen: settings.listen,
            settings,
            own: recordings::own(&self.data_dir),
            cable: match cable {
                None => Cable::Missing,
                Some(cable) if live::channel_count(&cable.id).is_ok_and(|n| n < 6) => Cable::Stereo,
                Some(_) => Cable::Ready,
            },
            cable_is_default: cable.is_some_and(|cable| cable.is_default),
            devices: devices
                .iter()
                .filter(|d| !is_cable(&d.name))
                .map(|d| (d.guid.clone(), d.name.clone()))
                .collect(),
            playing,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn devices(default: &str) -> Vec<AudioDevice> {
        [
            "CABLE In 16ch (VB-Audio Virtual Cable)",
            "CABLE Input (VB-Audio Virtual Cable)",
            "Speakers",
            "DAC",
        ]
        .map(|name| AudioDevice {
            id: name.into(),
            guid: name.into(),
            name: name.into(),
            sample_rate: 48000,
            is_default: name == default,
        })
        .into()
    }

    #[test]
    fn the_cable_is_never_the_headphones() {
        let all = devices("CABLE Input (VB-Audio Virtual Cable)");
        assert!(find_cable(&all).unwrap().is_default);
        let has_profile = |guid: &str| guid == "DAC" || guid.starts_with("CABLE");
        assert_eq!(guess_headphones(&all, has_profile).unwrap(), "DAC");
        assert_eq!(guess_headphones(&all, |_| false), None);
        let all = devices("Speakers");
        assert_eq!(guess_headphones(&all, has_profile).unwrap(), "Speakers");
        assert!(find_cable(&all[2..]).is_none());
    }

    #[test]
    fn settings_are_kept_but_not_the_comparison() {
        let dir = crate::test_dir("surround-settings");
        assert_eq!(Settings::load(&dir), Settings::default());
        let mut settings = Settings {
            enabled: true,
            listen: Listen::NoRoom,
            ..Default::default()
        };
        settings.space.room = Some("_Office".into());
        settings.save(&dir).unwrap();
        settings.listen = Listen::Space;
        assert_eq!(Settings::load(&dir), settings);
        // As on Linux, and with something left out.
        fs::write(
            Settings::file(&dir),
            r#"{"space": {"head": "hutubs_pp32_-10", "amount": 0.65}}"#,
        )
        .unwrap();
        let read = Settings::load(&dir);
        assert_eq!((read.space.amount, read.space.voices), (0.65, 0.3));
        assert!(!read.enabled && !read.all_sound);
    }
}
