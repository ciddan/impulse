//! Impulse responses for any sample rate. Equalizer APO only uses one with
//! exactly the device's rate, and AutoEq has them for 44.1 and 48 kHz, so make
//! the others from those.

use std::fs;
use std::path::Path;
use std::sync::Mutex;

use anyhow::{bail, Context, Result};
use hound::{SampleFormat, WavReader, WavSpec, WavWriter};

/// Taps of the interpolation filter on each side, at the lower of the two
/// rates. This many keep the response flat to 20 kHz when it's 44.1 kHz.
const REACH: f64 = 64.0;

/// The name for an impulse response as it was downloaded or picked.
pub fn original_name(rate: u32) -> String {
    format!("minphase_{rate}.wav")
}

fn converted_name(rate: u32) -> String {
    format!("converted_{rate}.wav")
}

/// The rates of the impulse responses that a profile came with.
fn originals(profile_dir: &Path) -> Vec<u32> {
    let Ok(files) = fs::read_dir(profile_dir) else {
        return Vec::new();
    };
    files
        .filter_map(|file| {
            let name = file.ok()?.file_name().into_string().ok()?;
            let rate = name.strip_prefix("minphase_")?.strip_suffix(".wav")?;
            rate.parse().ok()
        })
        .filter(|rate| *rate > 0)
        .collect()
}

/// Whether a profile has an impulse response, so that it can have any.
pub fn has_any(profile_dir: &Path) -> bool {
    !originals(profile_dir).is_empty()
}

/// The name of a profile's impulse response for this rate, which is made if
/// needed. None if the profile has none at all.
pub fn for_rate(profile_dir: &Path, rate: u32) -> Result<Option<String>> {
    // One at a time, so that nobody uses a file that isn't finished.
    static CONVERTING: Mutex<()> = Mutex::new(());
    let _converting = CONVERTING.lock().unwrap();

    let originals = originals(profile_dir);
    if originals.contains(&rate) {
        return Ok(Some(original_name(rate)));
    }
    let Some(from) = best_source(&originals, rate) else {
        return Ok(None);
    };
    let name = converted_name(rate);
    let file = profile_dir.join(&name);
    if !file.is_file() {
        let unfinished = profile_dir.join("converting.tmp");
        convert(&profile_dir.join(original_name(from)), &unfinished, rate)
            .and_then(|()| Ok(fs::rename(&unfinished, &file)?))
            .with_context(|| format!("make {}", file.display()))?;
    }
    Ok(Some(name))
}

/// Remove what was made from a profile's earlier files.
pub fn forget_converted(profile_dir: &Path) -> Result<()> {
    let Ok(files) = fs::read_dir(profile_dir) else {
        return Ok(());
    };
    for file in files {
        let file = file?;
        let name = file.file_name();
        if name.to_string_lossy().starts_with("converted_") {
            fs::remove_file(file.path())
                .with_context(|| format!("remove {}", file.path().display()))?;
        }
    }
    Ok(())
}

/// Prefer 48 kHz for 96 and 192, and 44.1 for 88.2 and 176.4. Otherwise the
/// highest rate, which has the most of the sound.
fn best_source(originals: &[u32], rate: u32) -> Option<u32> {
    originals
        .iter()
        .copied()
        .max_by_key(|from| (rate.is_multiple_of(*from), *from))
}

/// A file's samples, with its channels taking turns.
fn read(file: &Path) -> Result<(WavSpec, Vec<f64>)> {
    let mut reader = WavReader::open(file)?;
    let spec = reader.spec();
    let samples: Vec<f64> = match spec.sample_format {
        SampleFormat::Float => reader
            .samples::<f32>()
            .map(|s| s.map(f64::from))
            .collect::<Result<_, _>>()?,
        SampleFormat::Int => {
            let full = (1i64 << (spec.bits_per_sample - 1)) as f64;
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| f64::from(v) / full))
                .collect::<Result<_, _>>()?
        }
    };
    if samples.is_empty() || spec.sample_rate == 0 {
        bail!("it has no samples");
    }
    Ok((spec, samples))
}

/// What an impulse response has for each ear.
pub fn ears(file: &Path) -> Result<[Vec<f64>; 2]> {
    let (spec, samples) = read(file).with_context(|| format!("read {}", file.display()))?;
    let channels = usize::from(spec.channels);
    // With only one channel, it's for both.
    Ok([0, 1].map(|ear| {
        let taps = samples.iter().skip(ear.min(channels - 1));
        taps.step_by(channels).copied().collect()
    }))
}

fn convert(from: &Path, to: &Path, rate: u32) -> Result<()> {
    let (spec, samples) = read(from)?;
    if rate == 0 {
        bail!("the device has no sample rate");
    }
    let channels = usize::from(spec.channels);
    let converted: Vec<Vec<f64>> = (0..channels)
        .map(|c| {
            let taps: Vec<f64> = samples.iter().skip(c).step_by(channels).copied().collect();
            resample(&taps, spec.sample_rate, rate)
        })
        .collect();

    // Floats, as these can go a little over full scale between two old taps.
    let spec = WavSpec {
        channels: spec.channels,
        sample_rate: rate,
        bits_per_sample: 32,
        sample_format: SampleFormat::Float,
    };
    let mut writer = WavWriter::create(to, spec)?;
    for i in 0..converted[0].len() {
        for channel in &converted {
            writer.write_sample(channel[i] as f32)?;
        }
    }
    Ok(writer.finalize()?)
}

/// The same filter at another rate, 1.5 ms later at most for 44.1 kHz and up:
/// interpolating starts a little before the first tap.
fn resample(taps: &[f64], from: u32, to: u32) -> Vec<f64> {
    let step = f64::from(from) / f64::from(to);
    // Going down, leave out what doesn't fit in the new rate.
    let cutoff = (1.0 / step).min(1.0);
    let reach = REACH / cutoff;
    let len = ((taps.len() as f64 + 2.0 * reach) / step).ceil() as usize;
    (0..len)
        .map(|i| {
            let at = i as f64 * step - reach;
            let first = (at - reach).ceil().max(0.0) as usize;
            let last = ((at + reach).floor() + 1.0).max(0.0) as usize;
            let nearby = first.min(taps.len())..last.min(taps.len());
            let sum: f64 = nearby
                .map(|n| {
                    let away = at - n as f64;
                    taps[n] * sinc(cutoff * away) * window(away / reach)
                })
                .sum();
            // There are more taps at a higher rate, so each does less.
            sum * cutoff * step
        })
        .collect()
}

fn sinc(x: f64) -> f64 {
    let x = x * std::f64::consts::PI;
    if x.abs() < 1e-9 {
        1.0
    } else {
        x.sin() / x
    }
}

/// Blackman-Harris window from -1 to 1: 92 dB down outside the passband.
fn window(x: f64) -> f64 {
    let x = x * std::f64::consts::PI;
    0.35875 + 0.48829 * x.cos() + 0.14128 * (2.0 * x).cos() + 0.01168 * (3.0 * x).cos()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::test_dir;

    /// A profile with the peaks and dips that a headphone correction has, in
    /// 16 bits like AutoEq's. The right channel is half as loud.
    fn profile(test: &str, rates: &[u32]) -> PathBuf {
        let dir = test_dir(test);
        for rate in rates {
            write_original(&dir, *rate, 0.4);
        }
        dir
    }

    fn write_original(dir: &Path, rate: u32, level: f64) {
        let spec = WavSpec {
            channels: 2,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let mut wav = WavWriter::create(dir.join(original_name(rate)), spec).unwrap();
        for i in 0..rate / 50 {
            let t = f64::from(i) / f64::from(rate);
            let ring = |f: f64, decay: f64, gain: f64| {
                gain * (std::f64::consts::TAU * f * t).sin() * (-t * decay).exp()
            };
            let first = if i == 0 { 1.0 } else { 0.0 };
            let tap = first + ring(3000.0, 2500.0, 0.2) - ring(9000.0, 4000.0, 0.2)
                + ring(60.0, 60.0, 0.003);
            for gain in [level, level / 2.0] {
                wav.write_sample((tap * gain * 32767.0).round() as i16)
                    .unwrap();
            }
        }
        wav.finalize().unwrap();
    }

    fn gain_db(file: &Path, channel: usize, f: f64) -> f64 {
        gains_db(file, channel, &[f])[0]
    }

    fn gains_db(file: &Path, channel: usize, at: &[f64]) -> Vec<f64> {
        let mut reader = WavReader::open(file).unwrap();
        let spec = reader.spec();
        let samples: Vec<f64> = match spec.sample_format {
            SampleFormat::Float => reader.samples::<f32>().map(|s| s.unwrap().into()).collect(),
            SampleFormat::Int => reader
                .samples::<i32>()
                .map(|s| f64::from(s.unwrap()) / 32768.0)
                .collect(),
        };
        at.iter()
            .map(|f| {
                let w = std::f64::consts::TAU * f / f64::from(spec.sample_rate);
                let (mut re, mut im) = (0.0, 0.0);
                for (n, tap) in samples.iter().skip(channel).step_by(2).enumerate() {
                    re += tap * (w * n as f64).cos();
                    im += tap * (w * n as f64).sin();
                }
                20.0 * f64::hypot(re, im).log10()
            })
            .collect()
    }

    #[test]
    fn a_made_one_does_the_same_as_the_original() {
        for (from, to, up_to) in [
            (48000, 96000, 20000.0),
            (48000, 192000, 20000.0),
            (44100, 88200, 20000.0),
            (44100, 176400, 20000.0),
            (44100, 48000, 20000.0),
            (96000, 44100, 20000.0),
            (48000, 16000, 7200.0),
        ] {
            let dir = profile(&format!("made-{from}-{to}"), &[from]);
            let made = for_rate(&dir, to).unwrap().unwrap();
            assert_eq!(made, converted_name(to));
            assert_eq!(
                WavReader::open(dir.join(&made)).unwrap().spec().sample_rate,
                to
            );
            let at: Vec<f64> = (0..=60)
                .map(|i| 20.0 * f64::powf(up_to / 20.0, f64::from(i) / 60.0))
                .collect();
            for channel in [0, 1] {
                let old = gains_db(&dir.join(original_name(from)), channel, &at);
                let new = gains_db(&dir.join(&made), channel, &at);
                for ((f, old), new) in at.iter().zip(old).zip(new) {
                    assert!(
                        (old - new).abs() < 0.02,
                        "{from} to {to}, {f:.0} Hz: {old:.3} dB became {new:.3} dB"
                    );
                }
            }
        }
    }

    #[test]
    fn nothing_is_added_above_what_the_original_had() {
        let dir = profile("made-above", &[48000]);
        let made = dir.join(for_rate(&dir, 192000).unwrap().unwrap());
        for f in [26000.0, 40000.0, 48000.0, 70000.0, 95000.0] {
            let db = gain_db(&made, 0, f);
            assert!(db < -80.0, "{f} Hz: {db} dB");
        }
    }

    #[test]
    fn an_original_is_used_as_it_is() {
        let dir = profile("originals", &[44100, 48000]);
        for rate in [44100, 48000] {
            assert_eq!(for_rate(&dir, rate).unwrap(), Some(original_name(rate)));
        }
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    }

    #[test]
    fn makes_each_from_the_rate_that_fits_best() {
        let best = |rate| best_source(&[44100, 48000], rate).unwrap();
        assert_eq!([88200, 176400].map(best), [44100, 44100]);
        assert_eq!([96000, 192000, 32000].map(best), [48000, 48000, 48000]);
        assert_eq!(best_source(&[], 48000), None);
    }

    #[test]
    fn a_new_original_replaces_what_was_made_from_the_old_one() {
        let dir = profile("replaced", &[48000]);
        let made = dir.join(for_rate(&dir, 96000).unwrap().unwrap());
        let before = gain_db(&made, 0, 1000.0);
        write_original(&dir, 48000, 0.2);
        forget_converted(&dir).unwrap();
        for_rate(&dir, 96000).unwrap();
        assert!((before - gain_db(&made, 0, 1000.0) - 6.02).abs() < 0.1);
    }

    #[test]
    fn without_a_usable_original_there_is_none() {
        let dir = test_dir("no-original");
        assert_eq!(for_rate(&dir.join("gone"), 96000).unwrap(), None);
        assert!(!has_any(&dir));
        fs::write(dir.join(original_name(48000)), b"not a wav").unwrap();
        assert!(has_any(&dir));
        assert!(for_rate(&dir, 96000).is_err());
        assert!(!dir.join(converted_name(96000)).exists());
    }
}
