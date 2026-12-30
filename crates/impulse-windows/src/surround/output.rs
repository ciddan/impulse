//! Makes the surround device Windows' output while Surround is on, and puts the
//! old one back.
//!
//! Until it's put back, nothing can be heard without Impulse. So the old output
//! is saved before it's changed, and after a crash the next start repairs it.

use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use windows::core::{interface, IUnknown, GUID, HRESULT, HSTRING, PCWSTR};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eConsole, eMultimedia, ERole};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

use super::live::{self, gain};
use crate::devices::{default_output, ensure_com};

/// What Windows has an output for, apart from calls: those stay where they are.
const ROLES: [ERole; 2] = [eConsole, eMultimedia];

/// The IDs of the devices that Windows plays on, for each of `ROLES`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outputs([String; 2]);

impl Outputs {
    pub fn all(id: &str) -> Self {
        Self([id.into(), id.into()])
    }

    pub fn now() -> Self {
        Self(ROLES.map(|role| default_output(role).unwrap_or_default()))
    }

    /// The one for films and music.
    pub fn main(&self) -> &str {
        &self.0[1]
    }

    fn map(&self, change: impl Fn(&String) -> String) -> Self {
        Self([change(&self.0[0]), change(&self.0[1])])
    }

    /// Windows has no official way to do this. It's what its own settings use,
    /// and other programs that switch the output.
    pub fn choose(&self) -> Result<()> {
        ensure_com();
        unsafe {
            let policy: IPolicyConfig = CoCreateInstance(&POLICY_CONFIG_CLIENT, None, CLSCTX_ALL)?;
            for (id, role) in self.0.iter().zip(ROLES) {
                let id = HSTRING::from(id);
                policy
                    .set_default_endpoint(PCWSTR(id.as_ptr()), role)
                    .ok()?;
            }
        }
        ensure!(Self::now() == *self, "Windows kept its output");
        Ok(())
    }
}

const POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

/// Only the last function is used. The others are here to give it its place, and
/// must never be called: what they take isn't filled in.
#[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    fn get_mix_format(&self) -> HRESULT;
    fn get_device_format(&self) -> HRESULT;
    fn reset_device_format(&self) -> HRESULT;
    fn set_device_format(&self) -> HRESULT;
    fn get_processing_period(&self) -> HRESULT;
    fn set_processing_period(&self) -> HRESULT;
    fn get_share_mode(&self) -> HRESULT;
    fn set_share_mode(&self) -> HRESULT;
    fn get_property_value(&self) -> HRESULT;
    fn set_property_value(&self) -> HRESULT;
    fn set_default_endpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
}

/// How things are, for `Switch`.
pub struct Situation<'a> {
    /// The user wants all sound to come through Impulse.
    pub on: bool,
    /// Impulse carries the sound on now, to this device.
    pub plays_on: Option<&'a str>,
    pub now: &'a Outputs,
    /// The surround device, if it's there.
    pub cable: Option<&'a str>,
    /// The other devices that are connected.
    pub others: &'a [&'a str],
}

/// What has been done so far.
#[derive(Debug, Default)]
pub struct Switch {
    /// Windows plays on the surround device, by Impulse's doing.
    switched: bool,
    /// The user chose another output since then, which is left alone.
    left: bool,
    /// The headphones are gone for now, and so is what `before` says.
    away: bool,
}

impl Switch {
    /// What to change the output to, if anything. `before` is what it was, and
    /// has to be saved first.
    pub fn next(&mut self, before: &mut Option<Outputs>, is: &Situation) -> Option<Outputs> {
        let on_cable = Some(is.now.main()) == is.cable;
        if let (true, Some(cable), Some(headphones)) = (is.on, is.cable, is.plays_on) {
            if self.switched && !on_cable {
                self.left = true;
                self.switched = false;
                *before = None;
            }
            if self.left || self.switched {
                return None;
            }
            if !self.away && !(on_cable && before.is_some()) {
                // Never back to where nothing can be heard.
                let or_headphones = |id: &String| match id == cable || id.is_empty() {
                    true => headphones.into(),
                    false => id.clone(),
                };
                *before = Some(is.now.map(or_headphones));
            }
            self.switched = true;
            self.away = false;
            let wanted = Outputs::all(cable);
            return (wanted != *is.now).then_some(wanted);
        }

        self.switched = false;
        if !is.on {
            // The next time is a new one.
            self.left = false;
            self.away = false;
        }
        let old = before.clone()?;
        if !on_cable {
            if !self.away {
                *before = None;
            }
            return None;
        }
        let is_here = |id: &str| is.others.contains(&id);
        // With nothing else to play on, wait until there is.
        let fallback = is.others.first()?;
        let back = old.map(|id| if is_here(id) { id } else { *fallback }.to_string());
        if is.on && back != old {
            self.away = true;
        } else {
            *before = None;
        }
        Some(back)
    }

    /// It couldn't be changed. Don't go on trying: the window tells the user how
    /// to do it.
    pub fn failed(&mut self) {
        self.switched = false;
        self.left = true;
    }
}

fn volume(id: &str) -> Result<IAudioEndpointVolume> {
    ensure_com();
    Ok(unsafe { live::device(id)?.Activate(CLSCTX_ALL, None) }?)
}

/// The surround device's volume counts on top of the headphones' own, so give it
/// all: then sound is as loud there as on the headphones.
pub fn full_volume(cable: &str) -> Result<()> {
    let cable = volume(cable).context("the surround device's volume")?;
    unsafe {
        cable.SetMasterVolumeLevelScalar(1.0, std::ptr::null())?;
        Ok(cable.SetMute(false, std::ptr::null())?)
    }
}

/// The user may have turned the surround device down. Turn the headphones down
/// by as much, so that they don't suddenly get louder without it.
pub fn carry_volume(cable_id: &str, headphones: &str) -> Result<()> {
    let cable = volume(cable_id)?;
    let headphones = volume(headphones).context("the headphones' volume")?;
    unsafe {
        let slider = cable.GetMasterVolumeLevelScalar()?;
        if cable.GetMute()?.as_bool() {
            headphones.SetMute(true, std::ptr::null())?;
        } else if slider < 0.995 {
            let (mut least, mut most, mut step) = (0.0, 0.0, 0.0);
            headphones.GetVolumeRange(&mut least, &mut most, &mut step)?;
            let now = headphones.GetMasterVolumeLevel()?;
            headphones.SetMasterVolumeLevel(lowered(now, slider, least), std::ptr::null())?;
        }
    }
    full_volume(cable_id)
}

/// A volume in dB, after a slider at this place took its part.
fn lowered(db: f32, slider: f32, least: f32) -> f32 {
    (db + 20.0 * gain(false, slider).max(1e-6).log10()).max(least)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CABLE: &str = "cable";

    /// Windows, as far as it matters here.
    struct Pc {
        now: Outputs,
        connected: Vec<&'static str>,
        switch: Switch,
        before: Option<Outputs>,
        on: bool,
    }

    impl Pc {
        fn new(output: &str) -> Self {
            Self {
                now: Outputs::all(output),
                connected: vec!["dac", "tv"],
                switch: Switch::default(),
                before: None,
                on: true,
            }
        }

        /// What Impulse does now. The headphones are on the DAC.
        fn update(&mut self) -> &str {
            let is_here = self.on && self.connected.contains(&"dac");
            let next = self.switch.next(
                &mut self.before,
                &Situation {
                    on: self.on,
                    plays_on: is_here.then_some("dac"),
                    now: &self.now,
                    cable: Some(CABLE),
                    others: &self.connected,
                },
            );
            if let Some(next) = next {
                assert_ne!(next, self.now);
                self.now = next;
            }
            // Changing it makes Windows call again, which mustn't do more.
            let is = Situation {
                on: self.on,
                plays_on: is_here.then_some("dac"),
                now: &self.now,
                cable: Some(CABLE),
                others: &self.connected,
            };
            assert_eq!(self.switch.next(&mut self.before, &is), None);
            self.now.main()
        }

        fn turn(&mut self, on: bool) -> &str {
            self.on = on;
            self.update()
        }

        /// Impulse is gone without a word, and starts again.
        fn crash(&mut self) {
            self.switch = Switch::default();
        }
    }

    #[test]
    fn the_old_output_comes_back() {
        for old in ["dac", "tv"] {
            let mut pc = Pc::new(old);
            assert_eq!(pc.update(), CABLE);
            assert_eq!(pc.before, Some(Outputs::all(old)));
            assert_eq!(pc.turn(false), old);
            assert_eq!(pc.before, None);
            assert_eq!(pc.turn(true), CABLE);
        }
        // Also when games and films had different ones.
        let mut pc = Pc::new("dac");
        pc.now.0[0] = "tv".into();
        let old = pc.now.clone();
        assert_eq!(pc.update(), CABLE);
        pc.turn(false);
        assert_eq!(pc.now, old);
    }

    #[test]
    fn when_the_user_had_chosen_the_cable_the_headphones_come_back() {
        let mut pc = Pc::new(CABLE);
        assert_eq!(pc.update(), CABLE);
        assert_eq!(pc.turn(false), "dac");
    }

    #[test]
    fn another_choice_of_the_user_is_left_alone() {
        let mut pc = Pc::new("dac");
        pc.update();
        pc.now = Outputs::all("tv");
        assert_eq!(pc.update(), "tv");
        assert_eq!(pc.turn(false), "tv");
        // Until they turn it on again.
        assert_eq!(pc.turn(true), CABLE);
        assert_eq!(pc.turn(false), "tv");
    }

    #[test]
    fn a_crash_is_repaired() {
        let mut pc = Pc::new("tv");
        pc.update();
        pc.crash();
        assert_eq!(pc.update(), CABLE);
        assert_eq!(pc.turn(false), "tv");

        pc.turn(true);
        pc.crash();
        assert_eq!(pc.turn(false), "tv");

        // The user helped themself in the meantime.
        pc.turn(true);
        pc.crash();
        pc.now = Outputs::all("dac");
        assert_eq!(pc.update(), CABLE);
        assert_eq!(pc.turn(false), "dac");
    }

    #[test]
    fn unplugged_headphones_leave_something_to_hear_and_may_come_back() {
        let mut pc = Pc::new("dac");
        pc.update();
        pc.connected = vec!["tv"];
        assert_eq!(pc.update(), "tv");
        pc.connected = vec!["dac", "tv"];
        assert_eq!(pc.update(), CABLE);
        assert_eq!(pc.turn(false), "dac");

        // Turned off while they are gone, that's how it stays.
        pc.turn(true);
        pc.connected = vec!["tv"];
        pc.update();
        assert_eq!(pc.turn(false), "tv");
        pc.connected = vec!["dac", "tv"];
        assert_eq!(pc.update(), "tv");
        assert_eq!(pc.before, None);

        // Nothing else to play on, until there is.
        let mut pc = Pc::new("dac");
        pc.update();
        pc.connected = vec![];
        assert_eq!(pc.turn(false), CABLE);
        pc.connected = vec!["dac"];
        assert_eq!(pc.update(), "dac");
    }

    #[test]
    fn it_does_not_go_on_trying() {
        let mut pc = Pc::new("dac");
        pc.update();
        pc.now = Outputs::all("dac");
        pc.switch.failed();
        assert_eq!(pc.update(), "dac");
    }

    #[test]
    #[ignore = "needs a sound device"]
    fn windows_takes_a_choice() {
        let now = Outputs::now();
        println!("{now:?}");
        now.choose().unwrap();
    }

    #[test]
    fn a_volume_is_carried_over() {
        assert_eq!(lowered(-6.0, 1.0, -96.0), -6.0);
        assert!((lowered(-6.0, 0.5, -96.0) + 16.54).abs() < 0.01);
        assert_eq!(lowered(-6.0, 0.0, -96.0), -96.0);
    }
}
