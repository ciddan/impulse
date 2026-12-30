//! Keeps the sound below the maximum by turning down only the moments that would
//! go over it, both ears alike so nothing moves. Works like the Linux app's.
//!
//! Linux has it after the headphones' EQ. Here Equalizer APO does the EQ, after
//! Impulse, so the limiter is told how loud the sound will be by then.
//!
//! The sound is a little behind the gain, so the gain is down before a peak
//! arrives: while a peak passes, every value the smoothing averages has already
//! seen it.

use std::collections::VecDeque;

/// The loudest the sound gets. A little below the maximum, because a DAC can go
/// slightly above the samples it is given. Also because the EQ comes after the
/// limiter: while the gain changes, it can raise a peak by about 0.4 dB.
pub const CEILING_DB: f64 = -0.5;
const LOOK_AHEAD_SECS: f64 = 0.005;
/// Longer than half a wave of the deepest bass, or the gain would follow the
/// wave itself and distort it.
const HOLD_SECS: f64 = 0.02;
const RELEASE_DB_PER_SEC: f64 = 40.0;

pub struct Limiter {
    pub on: bool,
    ceiling: f64,
    release: f64,
    /// How much each of the last gains counts. They add up to 1.
    window: Vec<f64>,
    /// The last gains, as many as the window, in a circle.
    gains: Vec<f64>,
    /// How many of the last gains were all 1.
    idle: usize,
    /// The sound that isn't out yet, in the same places as the gains.
    late: Vec<[f32; 2]>,
    /// The loudest samples of the last while, each louder than the ones after it,
    /// and when they came.
    peaks: VecDeque<(u64, f64)>,
    hold: u64,
    level: f64,
    now: u64,
}

impl Limiter {
    pub fn new(rate: u32) -> Self {
        let samples = |secs: f64| (rate as f64 * secs) as usize;
        let length = samples(LOOK_AHEAD_SECS);
        let bump = |n: usize| {
            let turn = std::f64::consts::TAU * (n + 1) as f64 / (length + 1) as f64;
            1.0 - turn.cos()
        };
        let sum: f64 = (0..length).map(bump).sum();
        Self {
            on: true,
            ceiling: 10f64.powf(CEILING_DB / 20.0),
            release: 10f64.powf(-RELEASE_DB_PER_SEC / 20.0 / rate as f64),
            window: (0..length).map(|n| bump(n) / sum).collect(),
            gains: vec![1.0; length],
            idle: length,
            late: vec![[0.0; 2]; length],
            peaks: VecDeque::new(),
            hold: (samples(HOLD_SECS) + length) as u64,
            level: 0.0,
            now: 0,
        }
    }

    /// How many samples the sound comes later, on or off.
    pub fn delay(&self) -> usize {
        self.window.len() - 1
    }

    /// `loud` is how loud each sample will be, at the ear where it's loudest.
    pub fn process(&mut self, sound: &mut [[f32; 2]], loud: &[f32]) {
        let length = self.window.len();
        for (sample, loud) in sound.iter_mut().zip(loud) {
            // Off, no peak looks too loud, and the gain goes back smoothly.
            let loud = f64::from(*loud);
            let loud = if self.on && loud.is_finite() {
                loud
            } else {
                0.0
            };
            while self.peaks.back().is_some_and(|(_, p)| *p <= loud) {
                self.peaks.pop_back();
            }
            self.peaks.push_back((self.now, loud));
            if self.peaks[0].0 + self.hold < self.now {
                self.peaks.pop_front();
            }
            self.level = (self.level * self.release).max(self.peaks[0].1);
            if !self.on {
                self.level = 0.0;
            }

            let at = (self.now % length as u64) as usize;
            let gain = (self.ceiling / self.level).min(1.0);
            self.gains[at] = gain;
            self.idle = if gain == 1.0 { self.idle + 1 } else { 0 };
            self.late[at] = *sample;
            // The oldest is in the place that is filled next.
            let oldest = (at + 1) % length;
            let [left, right] = self.late[oldest];
            *sample = if self.idle >= length {
                [left, right]
            } else {
                let (new, old) = self.gains.split_at(oldest);
                let in_order = old.iter().chain(new);
                let gain: f64 = in_order.zip(&self.window).map(|(g, w)| g * w).sum();
                [left, right].map(|v| (v as f64 * gain) as f32)
            };
            self.now += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48000;

    fn limited(sound: &[[f32; 2]]) -> Vec<[f32; 2]> {
        let mut limiter = Limiter::new(RATE);
        let mut out = sound.to_vec();
        // The size of the pieces doesn't matter.
        for piece in out.chunks_mut(977) {
            let loud = own(piece);
            limiter.process(piece, &loud);
        }
        out
    }

    /// How loud the sound is when nothing changes it afterwards.
    fn own(sound: &[[f32; 2]]) -> Vec<f32> {
        sound.iter().map(|s| s[0].abs().max(s[1].abs())).collect()
    }

    #[test]
    fn nothing_gets_over_the_ceiling() {
        let ceiling = 10f32.powf(CEILING_DB as f32 / 20.0) + 1e-6;
        let mut seed = 1u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed as f32 / u32::MAX as f32 * 2.0 - 1.0
        };
        // Quiet, with single samples far too loud, and stretches of noise.
        let sound: Vec<[f32; 2]> = (0..RATE as usize)
            .map(|n| {
                let loud = match n {
                    _ if n % 4801 == 0 => 9.0,
                    20000..=26000 => 3.0,
                    _ => 0.3,
                };
                [noise() * loud, noise() * loud * 0.5]
            })
            .collect();
        for (n, ears) in limited(&sound).iter().enumerate() {
            assert!(ears.iter().all(|v| v.abs() <= ceiling), "{n}: {ears:?}");
        }
    }

    #[test]
    fn what_fits_only_comes_later() {
        let sound: Vec<_> = (0..5000)
            .map(|n| [(n as f32 * 0.1).sin() * 0.94, (n as f32 * 0.03).cos() * 0.9])
            .collect();
        let delay = Limiter::new(RATE).delay();
        assert_eq!(limited(&sound)[delay..], sound[..5000 - delay]);
    }

    #[test]
    fn both_ears_are_turned_down_alike_and_come_back() {
        let sound: Vec<_> = (0..RATE as usize)
            .map(|n| [if n == 9600 { 4.0 } else { 0.2 }, 0.1])
            .collect();
        let out = limited(&sound);
        let at = 9600 + Limiter::new(RATE).delay();
        // By the peak it is down for both.
        assert!((out[at][1] - 0.1 * out[at][0] / 4.0).abs() < 1e-6);
        for [left, right] in out[at + 1..].iter().chain(&out[300..at]) {
            assert!((left - 2.0 * right).abs() < 1e-6);
        }
        // 12.3 dB over, at 40 dB a second, after the hold.
        assert!(out[at + 9600][1] < 0.07);
        assert_eq!(out[at + 18000][1], 0.1);
    }

    #[test]
    fn off_it_only_delays() {
        let mut limiter = Limiter::new(RATE);
        limiter.on = false;
        let mut sound: Vec<_> = (0..2000).map(|n| [n as f32, -3.0]).collect();
        let loud = own(&sound);
        limiter.process(&mut sound, &loud);
        assert_eq!(sound[1239], [1000.0, -3.0]);
        assert_eq!(limiter.delay(), 239);
    }
}
