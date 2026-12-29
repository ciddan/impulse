//! A small Fourier transform. It only prepares files now and then, so being
//! simple matters more than being the fastest.

use std::f64::consts::TAU;
use std::ops::{Add, Mul, Sub};

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Complex {
    pub re: f64,
    pub im: f64,
}

impl Complex {
    pub fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }

    /// Length 1, pointing `angle` radians round.
    pub fn turn(angle: f64) -> Self {
        Self::new(angle.cos(), angle.sin())
    }

    pub fn power(self) -> f64 {
        self.re * self.re + self.im * self.im
    }

    pub fn angle(self) -> f64 {
        self.im.atan2(self.re)
    }

    pub fn conj(self) -> Self {
        Self::new(self.re, -self.im)
    }

    pub fn times(self, by: f64) -> Self {
        Self::new(self.re * by, self.im * by)
    }
}

impl Add for Complex {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        Self::new(self.re + o.re, self.im + o.im)
    }
}

impl Sub for Complex {
    type Output = Self;
    fn sub(self, o: Self) -> Self {
        Self::new(self.re - o.re, self.im - o.im)
    }
}

impl Mul for Complex {
    type Output = Self;
    fn mul(self, o: Self) -> Self {
        Self::new(
            self.re * o.re - self.im * o.im,
            self.re * o.im + self.im * o.re,
        )
    }
}

/// The lower half of the spectrum (`size / 2 + 1` values), padded with silence.
/// `size` is a power of two.
pub fn spectrum(samples: &[f64], size: usize) -> Vec<Complex> {
    let mut x = vec![Complex::default(); size];
    for (x, s) in x.iter_mut().zip(samples) {
        x.re = *s;
    }
    transform(&mut x);
    x.truncate(size / 2 + 1);
    x
}

/// Back from half a spectrum to samples.
pub fn samples(spectrum: &[Complex]) -> Vec<f64> {
    let size = (spectrum.len() - 1) * 2;
    // Transforming the mirrored spectrum gives the samples, scaled.
    let mut x: Vec<Complex> = (0..size)
        .map(|k| match spectrum.get(k) {
            Some(v) => v.conj(),
            None => spectrum[size - k],
        })
        .collect();
    transform(&mut x);
    x.iter().map(|v| v.re / size as f64).collect()
}

fn transform(x: &mut [Complex]) {
    let size = x.len();
    assert!(size.is_power_of_two());
    let bits = size.trailing_zeros();
    for i in 1..size {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if i < j {
            x.swap(i, j);
        }
    }
    let turns: Vec<_> = (0..size / 2)
        .map(|k| Complex::turn(-TAU * k as f64 / size as f64))
        .collect();
    let mut half = 1;
    while half < size {
        for block in x.chunks_exact_mut(half * 2) {
            let (low, high) = block.split_at_mut(half);
            for (k, (a, b)) in low.iter_mut().zip(high).enumerate() {
                let turned = *b * turns[k * (size / 2 / half)];
                (*a, *b) = (*a + turned, *a - turned);
            }
        }
        half *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tone_is_one_line_in_the_spectrum() {
        let tone: Vec<f64> = (0..64)
            .map(|n| (TAU * 5.0 * n as f64 / 64.0).cos())
            .collect();
        for (k, v) in spectrum(&tone, 64).iter().enumerate() {
            let wanted = if k == 5 { 32.0 } else { 0.0 };
            assert!((v.re - wanted).abs() < 1e-9 && v.im.abs() < 1e-9, "{k}");
        }
    }

    #[test]
    fn there_and_back_changes_nothing() {
        let x: Vec<f64> = (0..256).map(|n| ((n * n) % 17) as f64 - 8.0).collect();
        let back = samples(&spectrum(&x, 256));
        assert!(x.iter().zip(&back).all(|(a, b)| (a - b).abs() < 1e-9));
    }
}
