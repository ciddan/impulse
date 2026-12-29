//! What is happening to the sound now, in the words the window shows.

use crate::pipewire::{Output, Snapshot, Stream};
use crate::settings::{Headphones, Settings};

/// The parts of PipeWire the window cares about.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sound {
    pub outputs: Vec<Output>,
    /// Name of the output in use.
    pub default: Option<String>,
    /// What plays through Impulse.
    pub playing: Vec<Stream>,
}

/// A line in the list of headphones.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub name: String,
    pub output: String,
    pub in_use: bool,
    pub connected: bool,
}

impl Sound {
    pub fn from(s: &Snapshot) -> Self {
        let mut playing: Vec<Stream> = Vec::new();
        for filter in s.filters() {
            for stream in s.playing_through(&filter) {
                if !playing.contains(&stream) {
                    playing.push(stream);
                }
            }
        }
        Self {
            outputs: s.outputs(),
            default: s.default_output().map(Into::into),
            playing,
        }
    }

    pub fn output(&self, name: &str) -> Option<&Output> {
        self.outputs.iter().find(|o| o.name == name)
    }

    /// The headphones being listened to.
    pub fn headphones<'a>(&self, settings: &'a Settings) -> Option<&'a Headphones> {
        settings.active_on(self.default.as_deref()?)
    }

    /// Title and subtitle for the top of the window.
    pub fn headline(&self, settings: &Settings) -> (String, String) {
        let Some(h) = self.headphones(settings) else {
            let output = self.default.as_deref().and_then(|d| self.output(d));
            let why = match output {
                Some(o) => format!("{} has no headphones added", o.description),
                None => "No output".into(),
            };
            return ("No EQ".into(), why);
        };
        let playing: Vec<_> = self
            .playing
            .iter()
            .map(|s| format!("{}, {}", s.app, layout(s.channels)))
            .collect();
        let playing = if playing.is_empty() {
            "Nothing playing".into()
        } else {
            playing.join(" · ")
        };
        (h.profile.0.name.clone(), playing)
    }

    /// The list of headphones, in the order of the settings.
    pub fn rows(&self, settings: &Settings) -> Vec<Row> {
        let current = self.headphones(settings);
        settings
            .headphones
            .iter()
            .map(|h| {
                let connected = self.output(&h.device).is_some();
                Row {
                    name: h.profile.0.name.clone(),
                    output: if connected {
                        h.device_name.clone()
                    } else {
                        format!("{}, not connected", h.device_name)
                    },
                    in_use: current == Some(h),
                    connected,
                }
            })
            .collect()
    }
}

fn layout(channels: u32) -> String {
    match channels {
        1 => "mono".into(),
        2 => "stereo".into(),
        6 => "5.1".into(),
        8 => "7.1".into(),
        n => format!("{n} channels"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::tests::headphones;

    fn sound() -> Sound {
        Sound {
            outputs: vec![Output {
                id: 1,
                name: "dac".into(),
                description: "My DAC".into(),
            }],
            default: Some("dac".into()),
            playing: Vec::new(),
        }
    }

    #[test]
    fn headline_says_what_the_sound_goes_through() {
        let (mut sound, mut settings) = (sound(), Settings::default());
        let line = |s: &Sound, settings: &Settings| {
            let (title, subtitle) = s.headline(settings);
            format!("{title} / {subtitle}")
        };
        assert_eq!(
            line(&sound, &settings),
            "No EQ / My DAC has no headphones added"
        );
        settings.add(headphones("dac", "HD 600"));
        assert_eq!(line(&sound, &settings), "HD 600 / Nothing playing");
        for (app, channels) in [("Zen", 2), ("mpv", 6)] {
            let app = app.into();
            sound.playing.push(Stream { app, channels });
        }
        assert_eq!(line(&sound, &settings), "HD 600 / Zen, stereo · mpv, 5.1");
        assert_eq!(line(&Sound::default(), &settings), "No EQ / No output");
    }

    #[test]
    fn only_the_pair_on_the_output_in_use_is_marked() {
        let mut settings = Settings::default();
        settings.add(headphones("dac", "one"));
        settings.add(headphones("dac", "two"));
        settings.add(headphones("dongle", "three"));
        let rows = sound().rows(&settings);
        let shown: Vec<_> = rows
            .iter()
            .map(|r| (r.name.as_str(), r.in_use, r.connected, r.output.as_str()))
            .collect();
        assert_eq!(
            shown,
            [
                ("one", false, true, "DAC"),
                ("two", true, true, "DAC"),
                ("three", false, false, "DAC, not connected"),
            ]
        );
    }
}
