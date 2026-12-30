//! Real people's heads to find one's own among, and the sound to do it with.
//! Where they come from is in `heads/README.md`.

use std::f64::consts::{PI, TAU};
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

/// How far below and above ear level a head was measured, in degrees.
const HIGHEST: i32 = 30;
pub const HEIGHT_STEP: i32 = 10;
/// In the order the files have them.
pub const HEIGHTS: usize = (2 * HIGHEST / HEIGHT_STEP) as usize + 1;

/// One of the heads, raised or lowered to suit the user: someone who hears sounds
/// too high gets what this head hears from below.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fit {
    /// Which of [`HEADS`].
    pub head: usize,
    /// Which of the heights, from the lowest.
    height: usize,
}

impl Fit {
    pub fn new(head: usize) -> Self {
        let height = HEIGHTS / 2;
        Self { head, height }
    }

    /// The other way around from [`Fit::id`].
    pub fn find(id: &str) -> Option<Self> {
        (0..HEADS.len())
            .flat_map(|head| Self::new(head).all_heights())
            .find(|fit| fit.id() == id)
    }

    pub fn all_heights(self) -> impl Iterator<Item = Self> {
        (0..HEIGHTS).map(move |height| Self { height, ..self })
    }

    /// Degrees up from ear level.
    pub fn height(self) -> i32 {
        self.height as i32 * HEIGHT_STEP - HIGHEST
    }

    /// The closest there is to so many degrees.
    pub fn at_height(self, degrees: i32) -> Self {
        let off = |fit: &Self| (fit.height() - degrees).abs();
        self.all_heights().min_by_key(off).unwrap()
    }

    /// For the settings, and the name of its files.
    pub fn id(self) -> String {
        let head = HEADS[self.head].id;
        match self.height() {
            0 => head.into(),
            degrees => format!("{head}_{degrees:+}"),
        }
    }

    /// How many of [`HEADS`] and heights come before this one.
    pub fn index(self) -> usize {
        self.head * HEIGHTS + self.height
    }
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

impl Fit {
    /// The left and the right ear for each direction, one after the other.
    fn ears(self) -> Vec<Vec<f64>> {
        let wav = HEADS[self.head].wav;
        let (rate, ears) = read_wav(wav).expect("a head that comes with Impulse");
        assert_eq!((rate, ears.len()), (RATE, 2 * DIRECTIONS));
        let of_height = |ear: &Vec<f64>| {
            let length = ear.len() / HEIGHTS;
            ear[self.height * length..][..length].to_vec()
        };
        ears.iter().map(of_height).collect()
    }

    /// As a file like the ones [`crate::surround::Recording`] reads.
    pub fn recording(self) -> Vec<u8> {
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
    pub fn circle(self) -> Vec<[f32; 2]> {
        let ears = self.ears();
        let mut noise = noise();
        let mut sound = vec![[0.0; 2]; CIRCLE];
        let mut power = 0.0;
        for step in 0..DIRECTIONS {
            // Each direction fades into the next one, and is alone at its own place.
            let start = (step + DIRECTIONS - 1) * STEP;
            let piece: Vec<f64> = noise()
                .into_iter()
                .take(2 * STEP)
                .enumerate()
                .map(|(n, v)| v * (PI * n as f64 / (2 * STEP) as f64).sin() * swell(start + n))
                .collect();
            let piece = spectrum(&piece, SIZE);
            let direction = (DIRECTIONS - step) % DIRECTIONS;
            for ear in 0..2 {
                let heard = spectrum(&ears[2 * direction + ear], SIZE);
                let heard: Vec<_> = heard.iter().zip(&piece).map(|(a, b)| *a * *b).collect();
                power += loudness(&heard);
                for (n, v) in samples(&heard).into_iter().enumerate() {
                    sound[(start + n) % CIRCLE][ear] += v;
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

/// Samples between two directions.
const STEP: usize = 8000;
/// Samples for the whole circle: six seconds.
pub const CIRCLE: usize = DIRECTIONS * STEP;
/// Room for a piece of noise and what the head adds to its end.
const SIZE: usize = 16384;
/// About as loud as speech in a film.
const LEVEL_DB: f64 = -30.0;
/// The sound has every frequency that tells direction, and no bass.
const BAND: (f64, f64) = (150.0, 16000.0);

/// Pieces of soft noise, a bit like the sea. Always the same ones.
fn noise() -> impl FnMut() -> Vec<f64> {
    let mut seed = 1u32;
    move || {
        let mut noise = vec![Complex::default(); SIZE / 2 + 1];
        for (k, v) in noise.iter_mut().enumerate() {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let f = k as f64 * RATE as f64 / SIZE as f64;
            if f > BAND.0 && f < BAND.1 {
                // A little less in every octave, so it doesn't hiss.
                let angle = TAU * seed as f64 / u32::MAX as f64;
                *v = Complex::turn(angle).times(f.powf(-0.75));
            }
        }
        samples(&noise)
    }
}

/// The sound comes and goes once a second, which makes it easier to follow.
fn swell(sample: usize) -> f64 {
    let wave = 0.5 - 0.5 * (TAU * sample as f64 / RATE as f64).cos();
    0.3 + 0.7 * wave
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

    /// Every head at ear level, and one as low and as high as it gets.
    fn fits() -> impl Iterator<Item = Fit> {
        let level = (0..HEADS.len()).map(Fit::new);
        level.chain([-HIGHEST, HIGHEST].map(|h| Fit::new(0).at_height(h)))
    }

    #[test]
    fn a_fit_can_be_found_by_its_id() {
        let mut all: Vec<Fit> = (0..HEADS.len())
            .flat_map(|head| Fit::new(head).all_heights())
            .collect();
        for (i, fit) in all.iter().enumerate() {
            assert_eq!(Fit::find(&fit.id()), Some(*fit));
            assert_eq!(fit.index(), i);
        }
        assert_eq!(all.remove(0).id(), "hutubs_pp32_-30");
        // What the settings had before there were heights.
        assert_eq!(Fit::new(0).id(), "hutubs_pp32");
        for id in ["_Studio_C_KU100", "hutubs_pp32_+5", "hutubs_pp1", ""] {
            assert_eq!(Fit::find(id), None);
        }
        let high = Fit::new(4).at_height(20);
        assert_eq!((high.head, high.height()), (4, 20));
        assert_eq!(high.at_height(-99).height(), -30);
    }

    #[test]
    fn every_height_is_different() {
        let heights: Vec<_> = Fit::new(0).all_heights().map(Fit::ears).collect();
        for (i, a) in heights.iter().enumerate() {
            assert!(heights[..i].iter().all(|b| a[0] != b[0]));
        }
    }

    #[test]
    fn every_head_works_as_a_recording() {
        let dir = crate::test_dir("heads");
        for h in fits() {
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
                assert!(near > 2.0 * far, "{} {p:?}: {near} {far}", h.id());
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
        for h in fits() {
            let sound = h.circle();
            assert_eq!(sound.len(), 6 * RATE as usize);
            let louder_right = |degrees: usize| {
                let start = degrees / 10 * STEP + CIRCLE - STEP / 2;
                let ear = |e: usize| -> f32 {
                    let around = sound.iter().cycle().skip(start).take(STEP);
                    around.map(|v| v[e] * v[e]).sum()
                };
                10.0 * (ear(1) / ear(0)).log10()
            };
            for (degrees, right) in [(0, 0.0), (180, 0.0), (90, 1.0), (270, -1.0)] {
                let db = louder_right(degrees);
                let fits = if right == 0.0 {
                    db.abs() < 2.0
                } else {
                    db * right > 4.0
                };
                assert!(fits, "{} at {degrees}: {db}", h.id());
            }
        }
    }

    #[test]
    fn no_head_is_louder_than_another_or_too_loud() {
        for h in fits() {
            let sound = h.circle();
            let peak = sound.iter().flatten().fold(0.0f32, |m, v| m.max(v.abs()));
            let power: f32 = sound.iter().flatten().map(|v| v * v).sum();
            let db = 10.0 * (power / sound.len() as f32).log10();
            assert!((-34.0..=-30.0).contains(&db), "{}: {db}", h.id());
            assert!(peak < 0.5, "{}: {peak}", h.id());
        }
    }

    #[test]
    fn nothing_clicks_not_even_when_it_starts_over() {
        for h in fits() {
            let sound = h.circle();
            let level = |part: &[[f32; 2]]| part.iter().flatten().map(|v| v * v).sum::<f32>();
            let levels: Vec<f32> = sound.chunks(RATE as usize / 200).map(level).collect();
            let next = levels.iter().cycle().skip(1);
            let rise = levels.iter().zip(next).map(|(a, b)| b / a);
            let rise = 10.0 * rise.fold(0.0, f32::max).log10();
            assert!(rise < 9.0, "{}: {rise} dB in 5 ms", h.id());
        }
    }

    #[test]
    fn rounds_have_everyone_once() {
        let mut all = ROUNDS.concat();
        all.sort();
        assert_eq!(all, Vec::from_iter(0..HEADS.len()));
    }
}
