//! Taking recordings of loudspeakers in a room, made at someone's ears, apart
//! into the head and the room.
//!
//! The first milliseconds of such a recording are the sound straight from the
//! loudspeaker: they tell where it is, and are used on their own. What follows
//! is the room, a separate layer to add as much of as you like. The two may come
//! from different recordings.

use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, Write};
use std::path::Path;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::fft::{samples, spectrum, Complex};

/// Where a sound can come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    FrontLeft,
    FrontRight,
    Centre,
    RearLeft,
    RearRight,
    SideLeft,
    SideRight,
}

impl Place {
    pub const ALL: [Self; 7] = [
        Self::FrontLeft,
        Self::FrontRight,
        Self::Centre,
        Self::RearLeft,
        Self::RearRight,
        Self::SideLeft,
        Self::SideRight,
    ];

    /// The channels for the left and the right ear, in the order HeSuVi has
    /// made customary for these files. Impulse's own files keep it.
    pub fn channels(self) -> [usize; 2] {
        match self {
            Self::FrontLeft => [0, 1],
            Self::FrontRight => [8, 7],
            Self::Centre => [6, 13],
            Self::RearLeft => [4, 5],
            Self::RearRight => [12, 11],
            Self::SideLeft => [2, 3],
            Self::SideRight => [10, 9],
        }
    }
}

/// Channels in a recording: seven places, two ears.
pub const CHANNELS: usize = 14;
/// How long the sound straight from the loudspeaker lasts, and its fade.
const DIRECT_MS: (f64, f64) = (2.5, 4.0);
/// Length of a prepared head, of which the last quarter fades out.
const HEAD_MS: f64 = 32.0 / 3.0;
/// A recording's level is judged by these frequencies.
const LEVEL_BAND: (f64, f64) = (200.0, 8000.0);
/// When the first sound arrives in what `Recording` returns.
const START_MS: f64 = 0.7;
/// Room for the longest rooms at 48 kHz, 1.4 seconds.
const SIZE: usize = 65536;

/// One sound at each ear for each place.
pub type Ears = Vec<Vec<f64>>;

/// A recording, taken apart. Both parts are as loud as if the straight sound had
/// an average level of 0 dB, so parts of different recordings fit together.
#[derive(Debug, Clone)]
pub struct Recording {
    pub rate: u32,
    /// Where each place is heard, and nothing else.
    pub head: Ears,
    /// What the room adds.
    pub room: Ears,
    /// Bass without a place, for the LFE channel: when it arrives in `head`, as a
    /// sample number, and how loud it is.
    pub bass: (usize, f64),
}

impl Recording {
    pub fn read(file: &Path) -> Result<Self> {
        let wav = File::open(file).map_err(anyhow::Error::from);
        let (rate, channels) = wav
            .and_then(|f| read_wav(BufReader::new(f)))
            .with_context(|| format!("read {}", file.display()))?;
        if channels.len() != CHANNELS {
            bail!(
                "This file has {} channels. Impulse needs the {CHANNELS} of a HeSuVi file.",
                channels.len()
            );
        }
        Self::take_apart(rate, &channels)
    }

    fn take_apart(rate: u32, channels: &[Vec<f64>]) -> Result<Self> {
        let at = |ms: f64| (ms * rate as f64 / 1000.0).round() as usize;
        let hz = |bin: usize| bin as f64 * rate as f64 / SIZE as f64;
        let within = |f: f64, band: (f64, f64)| f > band.0 && f < band.1;

        let mut starts = Vec::new();
        for c in channels {
            match start(c) {
                Some(n) => starts.push(n),
                None => bail!("One of the channels is silent"),
            }
        }
        let first = *starts.iter().min().unwrap();

        let mut direct = Vec::new();
        let mut room = Vec::new();
        for (c, start) in channels.iter().zip(&starts) {
            // Keep what comes before the start: it is part of the same sound.
            let (full, gone) = (start + at(DIRECT_MS.0), start + at(DIRECT_MS.1));
            let straight = |n: usize| match n {
                n if n < full => 1.0,
                n if n >= gone => 0.0,
                n => 0.5 + 0.5 * cos_ramp(n - full, gone - full),
            };
            let cut: Vec<f64> = c
                .iter()
                .take(SIZE)
                .enumerate()
                .map(|(n, v)| v * straight(n))
                .collect();
            room.push(
                c.iter()
                    .take(SIZE)
                    .zip(&cut)
                    .map(|(v, d)| v - d)
                    .collect::<Vec<_>>(),
            );
            direct.push(spectrum(&cut, SIZE));
        }

        let mean_power = |band| {
            let powers: Vec<f64> = direct
                .iter()
                .flat_map(|d| {
                    let bins = d.iter().enumerate();
                    bins.filter(|(k, _)| within(hz(*k), band))
                        .map(|(_, v)| v.power())
                })
                .collect();
            powers.iter().sum::<f64>() / powers.len() as f64
        };
        let level = 1.0 / mean_power(LEVEL_BAND).sqrt();
        // A few milliseconds are too short to hold any bass, so it is made: the
        // same at both ears but for the time of arrival, as it is in reality.
        let bass = mean_power((400.0, 800.0)).sqrt();

        let shift = at(START_MS) as isize - first as isize;
        let delay = |f: f64, seconds: f64| Complex::turn(-std::f64::consts::TAU * f * seconds);
        let length = at(HEAD_MS);
        let mut head = Vec::new();
        let mut centre = 0.0;
        for (ch, d) in direct.iter().enumerate() {
            let arrival = arrival(d, hz);
            if Place::Centre.channels().contains(&ch) {
                centre += arrival / 2.0;
            }
            let shifted: Vec<_> = d
                .iter()
                .enumerate()
                .map(|(k, v)| {
                    let f = hz(k);
                    let made = delay(f, arrival).times(bass);
                    let x = ((f - 200.0) / 200.0).clamp(0.0, 1.0);
                    let x = x * x * (3.0 - 2.0 * x);
                    (v.times(x) + made.times(1.0 - x)) * delay(f, shift as f64 / rate as f64)
                })
                .collect();
            let fade = length / 4;
            head.push(
                samples(&shifted)
                    .into_iter()
                    .take(length)
                    .enumerate()
                    .map(|(n, v)| {
                        let left = (length - 1 - n) as f64 / (fade - 1) as f64;
                        v * level * left.min(1.0)
                    })
                    .collect(),
            );
        }
        let room = room
            .iter()
            .map(|r| moved(r, shift).iter().map(|v| v * level).collect())
            .collect();
        let centre = (centre * rate as f64).round() as isize + shift;
        Ok(Self {
            rate,
            head,
            room,
            bass: (centre.max(0) as usize, bass * level),
        })
    }
}

/// From 1 to -1 over `length`.
fn cos_ramp(n: usize, length: usize) -> f64 {
    (std::f64::consts::PI * n as f64 / length as f64).cos()
}

/// When a sound starts, or None if it never does.
fn start(x: &[f64]) -> Option<usize> {
    let peak = x.iter().fold(0.0f64, |m, v| m.max(v.abs()));
    x.iter().position(|v| peak > 0.0 && v.abs() > 0.15 * peak)
}

/// When a sound arrives, in seconds: how fast its phase turns in the midrange.
fn arrival(spectrum: &[Complex], hz: impl Fn(usize) -> f64) -> f64 {
    let mut points = Vec::new();
    let mut turned = 0.0;
    let mut last: Option<f64> = None;
    for (k, v) in spectrum.iter().enumerate() {
        let f = hz(k);
        if f <= 400.0 || f >= 1200.0 {
            continue;
        }
        let angle = v.angle();
        if let Some(last) = last {
            let step = angle - last;
            turned += step - (step / std::f64::consts::TAU).round() * std::f64::consts::TAU;
        }
        last = Some(angle);
        points.push((std::f64::consts::TAU * f, turned));
    }
    let n = points.len() as f64;
    let (mx, my) = points
        .iter()
        .fold((0.0, 0.0), |(x, y), p| (x + p.0 / n, y + p.1 / n));
    let (top, bottom) = points.iter().fold((0.0, 0.0), |(t, b), p| {
        (t + (p.0 - mx) * (p.1 - my), b + (p.0 - mx).powi(2))
    });
    -top / bottom
}

/// Later by `shift` samples, or earlier if negative.
fn moved(x: &[f64], shift: isize) -> Vec<f64> {
    if shift < 0 {
        x.get(-shift as usize..).unwrap_or(&[]).to_vec()
    } else {
        let silence = std::iter::repeat_n(0.0, shift as usize);
        silence.chain(x.iter().copied()).collect()
    }
}

/// How much of a room to add.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Amount {
    pub room: f64,
    /// How much of that the centre channel gets, which is where voices are.
    pub voices: f64,
    /// Without it, the room stops at [`ROOM_BASS_HZ`].
    pub bass: bool,
}

/// Where the room's bass starts.
pub const ROOM_BASS_HZ: f64 = 150.0;
/// A steep highpass is two gentler ones after each other, with these Qs.
pub const ROOM_BASS_QS: [f64; 2] = [0.541_196_1, 1.306_563];

/// How a second-order highpass changes a frequency.
fn highpass(f: f64, corner: f64, q: f64, rate: f64) -> Complex {
    let w = std::f64::consts::TAU * corner / rate;
    let alpha = w.sin() / (2.0 * q);
    let b = (1.0 + w.cos()) / 2.0;
    let z = Complex::turn(-std::f64::consts::TAU * f / rate);
    let poly = |p: [f64; 3]| Complex::new(p[0], 0.0) + z.times(p[1]) + (z * z).times(p[2]);
    let top = poly([b, -2.0 * b, b]);
    let bottom = poly([1.0 + alpha, -2.0 * w.cos(), 1.0 - alpha]);
    (top * bottom.conj()).times(1.0 / bottom.power())
}

/// How the head, the room and the room for voices add up in every combination.
type Sums = [[f64; 3]; 3];

/// Knows how much louder a room makes a head, for any amount of it, so films
/// stay as loud as without.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Balance {
    /// Something else in every channel, as films mostly have: decides how loud
    /// they are.
    different: Sums,
    /// The same in all channels, and in the front two, at each ear. That is
    /// unusual but the loudest a film gets. It matters for a room's bass, which
    /// adds up enough to clip.
    same: [[Sums; 2]; 2],
}

impl Balance {
    pub fn new(head: &Recording, room: &Recording) -> Self {
        let rate = head.rate as f64;
        let bins: Vec<Bin> = (0..=SIZE / 2)
            .map(|k| (k, k as f64 * rate / SIZE as f64))
            .filter(|(_, f)| *f > 25.0 && *f < 12000.0)
            .map(|(k, f)| {
                let [a, b] = ROOM_BASS_QS.map(|q| highpass(f, ROOM_BASS_HZ, q, rate));
                Bin {
                    k,
                    // Films have about as much in every octave.
                    weight: 1.0 / f,
                    cut: a * b,
                }
            })
            .collect();
        let mut out = Self::default();
        let front = [Place::FrontLeft, Place::FrontRight];
        for ear in 0..2 {
            for place in Place::ALL {
                add_up(&mut out.different, &bins, head, room, &[place], ear, false);
            }
            for (sums, places) in out.same.iter_mut().zip([&Place::ALL[..], &front]) {
                add_up(&mut sums[ear], &bins, head, room, places, ear, true);
            }
        }
        out
    }

    /// How much to turn everything down, in dB. Never above 0.
    pub fn gain_db(&self, amount: Amount) -> f64 {
        if amount.room == 0.0 {
            return 0.0;
        }
        let parts = [1.0, amount.room, amount.room * amount.voices];
        let dry = [1.0, 0.0, 0.0];
        let power = |m: &Sums, x: [f64; 3]| -> f64 {
            let row = |i: usize| (0..3).map(|j| m[i][j] * x[i] * x[j]).sum::<f64>();
            (0..3).map(row).sum()
        };
        let louder = if amount.bass {
            // The ear that hears a sound loudest counts.
            let loudest = |ears: &[Sums; 2], x| power(&ears[0], x).max(power(&ears[1], x));
            self.same
                .iter()
                .map(|ears| loudest(ears, parts) / loudest(ears, dry))
                .fold(1.0, f64::max)
        } else {
            (power(&self.different, parts) / power(&self.different, dry)).max(1.0)
        };
        -10.0 * louder.log10()
    }
}

/// One frequency.
struct Bin {
    k: usize,
    weight: f64,
    /// What removing the room's bass does here.
    cut: Complex,
}

/// Add what `places` together give one ear.
fn add_up(
    sums: &mut Sums,
    bins: &[Bin],
    head: &Recording,
    room: &Recording,
    places: &[Place],
    ear: usize,
    bass: bool,
) {
    let together = |ears: &Ears, centre: Option<bool>| {
        let mut total = vec![0.0; SIZE];
        for p in places {
            if centre.is_none_or(|centre| centre == (*p == Place::Centre)) {
                for (t, v) in total.iter_mut().zip(&ears[p.channels()[ear]]) {
                    *t += v;
                }
            }
        }
        spectrum(&total, SIZE)
    };
    let parts = [
        together(&head.head, None),
        together(&room.room, Some(false)),
        together(&room.room, Some(true)),
    ];
    for bin in bins {
        let mut v = [0, 1, 2].map(|i: usize| parts[i][bin.k]);
        if !bass {
            v[1] = v[1] * bin.cut;
            v[2] = v[2] * bin.cut;
        }
        for (i, row) in sums.iter_mut().enumerate() {
            for (j, sum) in row.iter_mut().enumerate() {
                *sum += (v[i] * v[j].conj()).re * bin.weight;
            }
        }
    }
}

/// Every channel of a WAV file, between -1 and 1.
pub(crate) fn read_wav(from: impl Read) -> Result<(u32, Vec<Vec<f64>>)> {
    let mut wav = hound::WavReader::new(from)?;
    let spec = wav.spec();
    let all: Vec<f64> = match spec.sample_format {
        hound::SampleFormat::Float => wav
            .samples::<f32>()
            .map(|s| s.map(f64::from))
            .collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let full = (1i64 << (spec.bits_per_sample - 1)) as f64;
            wav.samples::<i32>()
                .map(|s| s.map(|v| v as f64 / full))
                .collect::<Result<_, _>>()?
        }
    };
    let count = spec.channels as usize;
    let channel = |c: usize| all.iter().skip(c).step_by(count).copied().collect();
    Ok((spec.sample_rate, (0..count).map(channel).collect()))
}

/// Write one sound per ear and place, as [`Place::channels`] says.
pub fn write_ears(file: &Path, rate: u32, ears: &Ears) -> Result<()> {
    write_wav(BufWriter::new(File::create(file)?), rate, ears)
}

pub(crate) fn write_wav(to: impl Write + Seek, rate: u32, ears: &Ears) -> Result<()> {
    let spec = hound::WavSpec {
        channels: ears.len() as u16,
        sample_rate: rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut wav = hound::WavWriter::new(to, spec)?;
    let length = ears.iter().map(Vec::len).max().unwrap_or(0);
    for n in 0..length {
        for ear in ears {
            wav.write_sample(ear.get(n).copied().unwrap_or(0.0) as f32)?;
        }
    }
    wav.finalize()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48000;

    /// A click at each ear, later and softer at the far one, and an echo.
    fn recording(echo: f64, loud: f64) -> Vec<Vec<f64>> {
        let mut channels = vec![vec![0.0; 9600]; CHANNELS];
        for p in Place::ALL {
            let far = match p {
                Place::Centre => [0, 0],
                Place::FrontLeft | Place::SideLeft | Place::RearLeft => [0, 1],
                _ => [1, 0],
            };
            for (ch, far) in p.channels().into_iter().zip(far) {
                channels[ch][100 + 24 * far] = loud * if far == 1 { 0.5 } else { 1.0 };
                channels[ch][4900] = loud * echo;
            }
        }
        channels
    }

    fn take_apart(echo: f64, loud: f64) -> Recording {
        Recording::take_apart(RATE, &recording(echo, loud)).unwrap()
    }

    fn energy(x: &[f64]) -> f64 {
        x.iter().map(|v| v * v).sum()
    }

    fn peak_at(x: &[f64]) -> usize {
        (0..x.len())
            .max_by(|a, b| x[*a].abs().total_cmp(&x[*b].abs()))
            .unwrap()
    }

    #[test]
    fn the_head_has_no_echo_and_the_room_nothing_else() {
        let r = take_apart(0.8, 1.0);
        assert_eq!(r.head[0].len(), 512);
        for room in &r.room {
            // The echo comes 100 ms after the first sound, which is at 0.7 ms.
            assert_eq!(peak_at(room), 34 + 4800);
            assert!((energy(room) - room[4834].powi(2)).abs() < 1e-9);
        }
        let dry = take_apart(0.0, 1.0);
        for (a, b) in r.head.iter().flatten().zip(dry.head.iter().flatten()) {
            assert!((a - b).abs() < 1e-9);
        }
    }

    #[test]
    fn sides_arrive_when_and_as_loud_as_recorded() {
        let r = take_apart(0.0, 1.0);
        for p in [Place::FrontLeft, Place::SideLeft, Place::RearLeft] {
            let [left, right] = p.channels().map(|ch| &r.head[ch]);
            assert_eq!((peak_at(left), peak_at(right)), (34, 58), "{p:?}");
            assert!(energy(left) > 3.0 * energy(right));
        }
        let [left, right] = Place::SideRight.channels().map(|ch| &r.head[ch]);
        assert!(energy(right) > 3.0 * energy(left));
        // The bass channel arrives with the centre.
        assert_eq!(r.bass.0, 34);
    }

    #[test]
    fn recordings_of_any_level_fit_together() {
        let (a, b) = (take_apart(0.5, 1.0), take_apart(0.5, 0.01));
        for (a, b) in [(&a.head, &b.head), (&a.room, &b.room)] {
            for (a, b) in a.iter().flatten().zip(b.iter().flatten()) {
                assert!((a - b).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn unusable_files_are_refused() {
        let mut silent = recording(0.0, 1.0);
        silent[3] = vec![0.0; 9600];
        assert!(Recording::take_apart(RATE, &silent).is_err());
        let file = crate::test_dir("surround-refused").join("stereo.wav");
        write_ears(&file, RATE, &vec![vec![1.0; 10]; 2]).unwrap();
        let error = format!("{:#}", Recording::read(&file).unwrap_err());
        assert!(error.contains("2 channels"), "{error}");
        write_ears(&file, RATE, &recording(0.5, 1.0)).unwrap();
        assert!(Recording::read(&file).is_ok());
    }

    #[test]
    fn a_room_is_turned_down_by_what_it_adds() {
        let head = take_apart(0.0, 1.0);
        let balance = Balance::new(&head, &take_apart(1.0, 1.0));
        let gain = |room, voices, bass| balance.gain_db(Amount { room, voices, bass });
        assert_eq!(gain(0.0, 1.0, true), 0.0);
        assert_eq!(gain(0.0, 1.0, false), 0.0);
        assert!(gain(1.0, 1.0, false) < gain(1.0, 0.0, false));
        assert!(gain(0.5, 0.3, true) < -0.5);
        assert!(gain(1.0, 0.3, true) < gain(0.5, 0.3, true));
        assert!(gain(1.0, 1.0, true) <= gain(1.0, 0.0, true));
        assert!(gain(1.0, 0.3, true) < gain(1.0, 0.3, false));
        // Nothing to add, nothing to turn down.
        let nothing = Balance::new(&head, &head);
        let all = Amount {
            room: 1.0,
            voices: 1.0,
            bass: true,
        };
        assert!(nothing.gain_db(all).abs() < 0.01);
    }

    #[test]
    fn the_highpass_only_removes_bass() {
        let db = |f: f64| {
            let [a, b] = ROOM_BASS_QS.map(|q| highpass(f, ROOM_BASS_HZ, q, 48000.0));
            10.0 * (a * b).power().log10()
        };
        assert!((db(ROOM_BASS_HZ) + 3.01).abs() < 0.01);
        assert!(db(37.5) < -47.0);
        assert!(db(600.0).abs() < 0.01);
    }
}
