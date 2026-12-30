//! Real people's heads to find one's own among, and the sound to do it with.
//! Where they come from is in `heads/README.md`.

use std::f64::consts::TAU;
use std::io::Cursor;

use crate::fft::{samples, spectrum, Complex};
use crate::knockout::Three;
use crate::surround::{read_wav, write_wav, Place, CHANNELS};

pub const CREDIT: &str = "Heads in the guide: HUTUBS by TU Berlin, CC BY 4.0, adapted";

pub const RATE: u32 = 48000;
/// Directions around a head, 10° apart.
pub const DIRECTIONS: usize = 36;

pub struct Head {
    pub id: &'static str,
    wav: &'static [u8],
}

macro_rules! head {
    ($id:literal) => {
        Head {
            id: concat!("hutubs_", $id),
            wav: include_bytes!(concat!("../heads/", $id, ".wav")),
        }
    };
}

/// From the most typical one to the most unusual. `heads/pack.py` chose them.
pub static HEADS: [Head; 9] = [
    head!("pp32"),
    head!("pp29"),
    head!("pp76"),
    head!("pp13"),
    head!("pp62"),
    head!("pp43"),
    head!("pp33"),
    head!("pp64"),
    head!("pp46"),
];

/// Which to compare, so the three are easy to tell apart.
pub const ROUNDS: [Three; 3] = [[0, 3, 5], [1, 6, 7], [2, 4, 8]];

pub fn find(id: &str) -> Option<&'static Head> {
    HEADS.iter().find(|h| h.id == id)
}

/// Where a loudspeaker for films stands, as a direction: from the front around by
/// the left.
fn direction(place: Place) -> usize {
    match place {
        Place::Centre => 0,
        Place::FrontLeft => 3,
        Place::SideLeft => 9,
        Place::RearLeft => 14,
        Place::RearRight => DIRECTIONS - 14,
        Place::SideRight => DIRECTIONS - 9,
        Place::FrontRight => DIRECTIONS - 3,
    }
}

impl Head {
    /// The left and the right ear for each direction, one after the other.
    fn ears(&self) -> Vec<Vec<f64>> {
        let (rate, ears) = read_wav(self.wav).expect("a head that comes with Impulse");
        assert_eq!((rate, ears.len()), (RATE, 2 * DIRECTIONS));
        ears
    }

    /// As a file like the ones [`crate::surround::Recording`] reads.
    pub fn recording(&self) -> Vec<u8> {
        let ears = self.ears();
        let mut channels = vec![Vec::new(); CHANNELS];
        for place in Place::ALL {
            for (ear, ch) in place.channels().into_iter().enumerate() {
                channels[ch] = ears[2 * direction(place) + ear].clone();
            }
        }
        let mut file = Cursor::new(Vec::new());
        write_wav(&mut file, RATE, &channels).expect("write to memory");
        file.into_inner()
    }

    /// A sound going around this head once, clockwise from the front. It can be
    /// repeated without a break.
    pub fn circle(&self) -> Vec<[f32; 2]> {
        let ears = self.ears();
        let burst = spectrum(&burst(), SIZE);
        let mut sound = vec![[0.0; 2]; DIRECTIONS * STEP];
        let mut power = 0.0;
        for step in 0..DIRECTIONS {
            let direction = (DIRECTIONS - step) % DIRECTIONS;
            for ear in 0..2 {
                let heard = spectrum(&ears[2 * direction + ear], SIZE);
                let heard: Vec<_> = heard.iter().zip(&burst).map(|(a, b)| *a * *b).collect();
                power += loudness(&heard);
                // It has died away long before the next one starts.
                for (n, v) in samples(&heard).into_iter().take(STEP).enumerate() {
                    sound[step * STEP + n][ear] = v;
                }
            }
        }
        // All heads equally loud, or the loudest would win.
        let gain = 10f64.powf(LEVEL_DB / 20.0) / (power / sound.len() as f64).sqrt();
        sound
            .into_iter()
            .map(|ears| ears.map(|v| (v * gain) as f32))
            .collect()
    }
}

/// Samples between two directions: six seconds for the whole circle.
pub const STEP: usize = 8000;
const SIZE: usize = 16384;
/// About as loud as speech in a film.
const LEVEL_DB: f64 = -30.0;
/// The sound has every frequency that tells direction, and no bass.
const BAND: (f64, f64) = (250.0, 16000.0);

/// A short burst of noise, a bit like a shaker. Always the same one.
fn burst() -> Vec<f64> {
    let mut seed = 1u32;
    let mut noise = vec![Complex::default(); SIZE / 2 + 1];
    for (k, v) in noise.iter_mut().enumerate() {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let f = k as f64 * RATE as f64 / SIZE as f64;
        if f > BAND.0 && f < BAND.1 {
            // As much in every octave.
            let angle = TAU * seed as f64 / u32::MAX as f64;
            *v = Complex::turn(angle).times(f.powf(-0.5));
        }
    }
    let ms = |n: usize| n as f64 * 1000.0 / RATE as f64;
    let shape = |n: usize| (ms(n) / 4.0).min(1.0) * (-ms(n) / 25.0).exp();
    let fade = |n: usize| ((130.0 - ms(n)) / 20.0).clamp(0.0, 1.0);
    let noise = samples(&noise).into_iter().enumerate();
    noise
        .map(|(n, v)| v * shape(n) * fade(n))
        .take(STEP - 400)
        .collect()
}

/// The power of a sound, with treble counting more, as loudness meters do.
fn loudness(spectrum: &[Complex]) -> f64 {
    let half = spectrum.iter().enumerate().skip(1);
    let power = half.map(|(k, v)| {
        let octaves = (k as f64 * RATE as f64 / SIZE as f64 / 1000.0).log2();
        v.power() * 10f64.powf(0.4 * octaves.clamp(0.0, 1.0))
    });
    2.0 * power.sum::<f64>() / SIZE as f64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::surround::Recording;

    fn energy<'a>(x: impl IntoIterator<Item = &'a f64>) -> f64 {
        x.into_iter().map(|v| v * v).sum()
    }

    #[test]
    fn every_head_works_as_a_recording() {
        let dir = crate::test_dir("heads");
        for h in &HEADS {
            let file = dir.join("head.wav");
            std::fs::write(&file, h.recording()).unwrap();
            let r = Recording::read(&file).unwrap();
            for p in Place::ALL {
                let [left, right] = p.channels().map(|ch| energy(&r.head[ch]));
                let (near, far) = match p {
                    Place::Centre => continue,
                    Place::FrontLeft | Place::SideLeft | Place::RearLeft => (left, right),
                    _ => (right, left),
                };
                assert!(near > 2.0 * far, "{} {p:?}: {near} {far}", h.id);
            }
            let room: f64 = r.room.iter().map(energy).sum();
            assert!(
                room < 0.02 * r.head.iter().map(energy).sum::<f64>(),
                "{room}"
            );
        }
    }

    #[test]
    fn the_sound_goes_around_clockwise() {
        for h in &HEADS {
            let sound = h.circle();
            assert_eq!(sound.len(), 6 * RATE as usize);
            let louder_right = |degrees: usize| {
                let start = degrees / 10 * STEP;
                let ear = |e: usize| -> f32 {
                    let step = &sound[start..start + STEP];
                    step.iter().map(|v| v[e] * v[e]).sum()
                };
                10.0 * (ear(1) / ear(0)).log10()
            };
            for (degrees, right) in [(0, 0.0), (180, 0.0), (90, 10.0), (270, -10.0)] {
                let db = louder_right(degrees);
                let fits = if right == 0.0 {
                    db.abs() < 4.0
                } else {
                    db * right > 50.0
                };
                assert!(fits, "{} at {degrees}: {db}", h.id);
            }
        }
    }

    #[test]
    fn no_head_is_louder_than_another_or_too_loud() {
        for h in &HEADS {
            let sound = h.circle();
            let peak = sound.iter().flatten().fold(0.0f32, |m, v| m.max(v.abs()));
            let power: f32 = sound.iter().flatten().map(|v| v * v).sum();
            let db = 10.0 * (power / sound.len() as f32).log10();
            assert!((-34.0..=-30.0).contains(&db), "{}: {db}", h.id);
            assert!(peak < 0.5, "{}: {peak}", h.id);
            // Silence at the seams, so there are no clicks.
            for step in sound.chunks(STEP) {
                assert!(step[STEP - 1].iter().all(|v| v.abs() < 1e-4));
            }
        }
    }

    #[test]
    fn rounds_have_everyone_once() {
        let mut all = ROUNDS.concat();
        all.sort();
        assert_eq!(all, Vec::from_iter(0..HEADS.len()));
        assert!(HEADS.iter().all(|h| find(h.id).is_some()));
        assert!(find("_Studio_C_KU100").is_none());
    }
}
