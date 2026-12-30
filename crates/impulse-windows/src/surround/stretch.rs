//! Makes sound last a tiny bit longer or shorter.
//!
//! Two devices never agree on how long a second is. Without this, the sound
//! from one would slowly run out at the other, or pile up.

use std::collections::VecDeque;

/// How many samples around it make up a new one, and between how many places
/// it can be.
const TAPS: usize = 32;
const PHASES: usize = 256;

pub struct Stretch {
    /// A filter for each place between two samples, and one more for the end.
    filters: Vec<[f32; TAPS]>,
    waiting: VecDeque<[f32; 2]>,
    /// Where the next sample is, after the first one that's waiting.
    at: f64,
}

impl Stretch {
    pub fn new() -> Self {
        // Everything above this is lost, and it's higher than anyone hears.
        const CUTOFF: f64 = 0.93;
        let filter = |phase: usize| {
            let mut taps = [0.0; TAPS];
            let middle = (TAPS / 2 - 1) as f64 + phase as f64 / PHASES as f64;
            for (n, tap) in taps.iter_mut().enumerate() {
                let x = n as f64 - middle;
                let angle = std::f64::consts::PI * x * CUTOFF;
                let sinc = if x == 0.0 { 1.0 } else { angle.sin() / angle };
                *tap = CUTOFF * sinc * kaiser(x / (TAPS / 2) as f64);
            }
            // So that silence and the deepest bass come out exactly.
            let sum: f64 = taps.iter().sum();
            taps.map(|v| (v / sum) as f32)
        };
        Self {
            filters: (0..=PHASES).map(filter).collect(),
            waiting: VecDeque::with_capacity(48000),
            at: 0.0,
        }
    }

    pub fn clear(&mut self) {
        self.waiting.clear();
        self.at = 0.0;
    }

    pub fn put(&mut self, sound: &[[f32; 2]]) {
        self.waiting.extend(sound);
    }

    /// How many samples can still be taken.
    pub fn left(&self) -> usize {
        self.waiting.len().saturating_sub(TAPS)
    }

    /// Lose the oldest ones.
    pub fn skip(&mut self, samples: usize) {
        self.waiting.drain(..samples.min(self.waiting.len()));
    }

    /// The next sample. `step` is how far it moves on: 1 changes nothing.
    pub fn take(&mut self, step: f64) -> Option<[f32; 2]> {
        if self.waiting.len() <= TAPS {
            return None;
        }
        let place = self.at * PHASES as f64;
        let part = place.fract() as f32;
        let (a, b) = (
            &self.filters[place as usize],
            &self.filters[place as usize + 1],
        );
        let mut sum = [0.0; 2];
        for ((sample, a), b) in self.waiting.iter().zip(a).zip(b) {
            let tap = a + (b - a) * part;
            sum[0] += sample[0] * tap;
            sum[1] += sample[1] * tap;
        }
        self.at += step;
        while self.at >= 1.0 {
            self.waiting.pop_front();
            self.at -= 1.0;
        }
        Some(sum)
    }
}

/// Lets a filter end gently. `x` goes from -1 to 1.
fn kaiser(x: f64) -> f64 {
    const BETA: f64 = 9.0;
    let bessel = |x: f64| {
        let (mut sum, mut term) = (1.0, 1.0);
        for k in 1..40 {
            term *= (x / 2.0 / k as f64).powi(2);
            sum += term;
        }
        sum
    };
    bessel(BETA * (1.0 - x * x).max(0.0).sqrt()) / bessel(BETA)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a tone becomes, next to what it should be, in dB.
    fn error(hz: f64, step: f64) -> f64 {
        let tone = |at: f64| (std::f64::consts::TAU * hz * at / 48000.0).sin();
        let mut stretch = Stretch::new();
        let sound: Vec<_> = (0..20000).map(|n| [tone(n as f64) as f32, 0.0]).collect();
        stretch.put(&sound);
        let (mut wrong, mut all) = (0.0, 0.0);
        for n in 0..15000 {
            let wanted = tone((TAPS / 2 - 1) as f64 + n as f64 * step);
            let [left, right] = stretch.take(step).unwrap();
            assert_eq!(right, 0.0);
            wrong += (left as f64 - wanted).powi(2);
            all += wanted.powi(2);
        }
        10.0 * (wrong / all).log10()
    }

    #[test]
    fn a_tone_stays_a_tone() {
        for step in [1.0, 1.0001, 0.998, 1.002] {
            for hz in [40.0, 1000.0, 10000.0, 16000.0] {
                let error = error(hz, step);
                assert!(error < -85.0, "{hz} Hz, {step}: {error} dB");
            }
        }
    }

    #[test]
    fn it_gives_as_many_samples_as_the_step_says() {
        let mut stretch = Stretch::new();
        assert!(stretch.take(1.0).is_none());
        stretch.put(&vec![[0.5; 2]; 48000]);
        let mut count = 0;
        while let Some(sample) = stretch.take(1.001) {
            assert!((sample[0] - 0.5).abs() < 1e-5);
            count += 1;
        }
        assert!((47915..=47925).contains(&count), "{count}");
        assert_eq!(stretch.left(), 0);
    }
}
