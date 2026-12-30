//! Gains that move smoothly. Setting a gain directly makes a click, so each is a
//! control signal instead, smoothed and multiplied with the sound.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::json;

use crate::filter_chain::Chain;

/// How long to leave a crossfade before starting another: the fade itself, plus
/// the block of audio PipeWire may already be working on.
pub const FADE_MS: u64 = 150;
const FADE_SECS: f64 = 0.06;
/// The sample rates PipeWire may run at.
pub const RATES: [u32; 6] = [44100, 48000, 88200, 96000, 176400, 192000];

/// Impulse responses that turn a step into a smooth fade.
pub fn fade_files(dir: &Path) -> Result<Vec<PathBuf>> {
    window_files(dir, "fade", FADE_SECS)
}

/// Impulse responses that smooth a control signal over `secs`, for each sample
/// rate. PipeWire's own lowpass can't do this accurately: that slow, rounding
/// alone shifts the level by up to a decibel, differently at every sample rate.
pub fn window_files(dir: &Path, name: &str, secs: f64) -> Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    RATES
        .iter()
        .map(|&rate| {
            let file = dir.join(format!("{name}_{rate}.wav"));
            if !file.is_file() {
                let len = (rate as f64 * secs) as usize;
                let window = |n: usize| {
                    1.0 - (std::f64::consts::TAU * (n + 1) as f64 / (len + 1) as f64).cos()
                };
                let sum: f64 = (0..len).map(window).sum();
                let spec = hound::WavSpec {
                    channels: 1,
                    sample_rate: rate,
                    bits_per_sample: 32,
                    sample_format: hound::SampleFormat::Float,
                };
                let tmp = file.with_extension("tmp");
                let mut wav = hound::WavWriter::create(&tmp, spec)?;
                for n in 0..len {
                    wav.write_sample((window(n) / sum) as f32)?;
                }
                wav.finalize()?;
                std::fs::rename(&tmp, &file)?;
            }
            Ok(file)
        })
        .collect()
}

pub struct Gates {
    fades: Vec<PathBuf>,
}

impl Gates {
    /// `fades` are from [`fade_files`].
    pub fn new(chain: &mut Chain, fades: &[PathBuf]) -> Self {
        // A constant 1, which the gates turn into smooth gains.
        chain.node_with(
            "sine",
            "one",
            json!({ "control": { "Freq": 0.0, "Ampl": 0.0, "Offset": 1.0 } }),
        );
        Self {
            fades: fades.to_vec(),
        }
    }

    /// A gain that moves smoothly to whatever [`control`] is set to.
    pub fn add(&mut self, chain: &mut Chain, id: &str) {
        let (gate, fade) = (format!("gate_{id}"), format!("fade_{id}"));
        chain.node("mixer", &gate);
        chain.node_with(
            "convolver",
            &fade,
            json!({ "config": { "filename": self.fades, "channel": 0 } }),
        );
        chain.link("one:Out", &format!("{gate}:In 1"));
        chain.link(&format!("{gate}:Out"), &format!("{fade}:In"));
    }
}

/// The live value of a gate.
pub fn control(id: &str) -> String {
    format!("gate_{id}:Gain 1")
}

/// Add `name`: the sound of `from`, as loud as a gate says.
pub fn gated(chain: &mut Chain, name: &str, from: &str, gate: &str) {
    chain.node("mult", name);
    chain.link(&format!("{from}:Out"), &format!("{name}:In 1"));
    chain.link(&format!("fade_{gate}:Out"), &format!("{name}:In 2"));
}
