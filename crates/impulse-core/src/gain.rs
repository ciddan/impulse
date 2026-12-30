//! Levels: limits for the user's settings, and the gain that keeps them from
//! clipping.

pub const HEADROOM_DB: (f32, f32) = (-24.0, 0.0);
pub const DEFAULT_HEADROOM_DB: f32 = -3.0;
pub const BASS_GAIN_DB: (f32, f32) = (-12.0, 12.0);
pub const BASS_FC_HZ: (f32, f32) = (50.0, 350.0);
pub const DEFAULT_BASS_FC_HZ: f32 = 350.0;

pub(crate) fn clamp(value: f32, (min, max): (f32, f32)) -> f32 {
    value.clamp(min, max)
}

/// Gain applied before everything else: the user's headroom, plus automatic
/// compensation for the bass shelf's positive gain so the shelf can never
/// introduce clipping.
pub fn pre_gain_db(headroom_db: f32, compensate_shelf: bool, bass_gain_db: f32) -> f32 {
    if compensate_shelf {
        headroom_db - bass_gain_db.max(0.0)
    } else {
        headroom_db
    }
}

/// The bass shelf as standard (RBJ) biquad parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LowShelf {
    pub gain_db: f32,
    /// Frequency where the shelf reaches half its gain.
    pub freq: f32,
    pub q: f32,
}

impl LowShelf {
    /// The curve Equalizer APO's `LS` filter gives for the same settings: it
    /// takes the frequency as the shelf's corner, with a slope of 0.9.
    pub fn like_eapo(gain_db: f32, fc: f32) -> Self {
        let a = 10f32.powf(gain_db / 40.0);
        Self {
            gain_db,
            freq: fc * 10f32.powf(gain_db.abs() / 72.0),
            q: 1.0 / ((a + 1.0 / a) / 9.0 + 2.0).sqrt(),
        }
    }

    /// What a filter at the sample rate `fs` multiplies its last inputs and its
    /// last outputs with, the latest first.
    pub fn coefficients(&self, fs: f64) -> ([f64; 3], [f64; 3]) {
        let a = 10f64.powf(self.gain_db as f64 / 40.0);
        let (sw, cw) = (std::f64::consts::TAU * self.freq as f64 / fs).sin_cos();
        let k = a.sqrt() * sw / self.q as f64;
        let b = [
            a * (a + 1.0 - (a - 1.0) * cw + k),
            2.0 * a * (a - 1.0 - (a + 1.0) * cw),
            a * (a + 1.0 - (a - 1.0) * cw - k),
        ];
        let d = [
            a + 1.0 + (a - 1.0) * cw + k,
            -2.0 * (a - 1.0 + (a + 1.0) * cw),
            a + 1.0 + (a - 1.0) * cw - k,
        ];
        (b, d)
    }

    /// Gain in dB at a frequency.
    pub fn response_db(&self, f: f32) -> f32 {
        if self.gain_db == 0.0 {
            return 0.0;
        }
        let fs = 48000.0f64;
        let (b, d) = self.coefficients(fs);
        let w = std::f64::consts::TAU * f as f64 / fs;
        let mag = |c: [f64; 3]| {
            let re = c[0] + c[1] * w.cos() + c[2] * (2.0 * w).cos();
            let im = c[1] * w.sin() + c[2] * (2.0 * w).sin();
            re.hypot(im)
        };
        (20.0 * (mag(b) / mag(d)).log10()) as f32
    }
}

/// How much louder or quieter a response makes ordinary music, in dB.
/// `points` are (Hz, dB), evenly spaced on a log scale. Equal energy per octave
/// stands in for music, weighted roughly like BS.1770 loudness.
pub fn loudness_change_db(points: &[(f32, f32)]) -> f32 {
    let (mut before, mut after) = (0.0f64, 0.0f64);
    for &(f, db) in points {
        let f = f as f64;
        let low_cut = (f * f / (f * f + 38.0 * 38.0)).powi(2);
        let r = (f / 1500.0).powi(2);
        let treble = 10f64.powf(0.4 * r / (1.0 + r));
        let weight = low_cut * treble;
        before += weight;
        after += weight * 10f64.powf(db as f64 / 10.0);
    }
    if before == 0.0 {
        return 0.0;
    }
    (10.0 * (after / before).log10()) as f32
}

/// A gain in dB as a factor.
pub fn linear(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shelf_has_full_gain_in_the_bass_and_none_in_the_treble() {
        for gain in [-12.0, -3.0, 6.0, 12.0] {
            let shelf = LowShelf::like_eapo(gain, 100.0);
            assert!((shelf.response_db(5.0) - gain).abs() < 0.1);
            assert!((shelf.response_db(shelf.freq) - gain / 2.0).abs() < 0.01);
            assert!(shelf.response_db(5000.0).abs() < 0.05);
        }
        assert_eq!(LowShelf::like_eapo(0.0, 100.0).response_db(20.0), 0.0);
    }

    #[test]
    fn loudness_follows_a_flat_change_exactly() {
        let points: Vec<_> = (0..=100)
            .map(|i| (20.0 * 1000f32.powf(i as f32 / 100.0), -5.0))
            .collect();
        assert!((loudness_change_db(&points) + 5.0).abs() < 1e-4);
        assert_eq!(loudness_change_db(&[]), 0.0);
    }

    #[test]
    fn bass_boost_is_taken_off_the_level_but_a_cut_is_not_given_back() {
        assert_eq!(pre_gain_db(-3.0, true, 6.0), -9.0);
        assert_eq!(pre_gain_db(-3.0, true, -6.0), -3.0);
        assert_eq!(pre_gain_db(-3.0, false, 6.0), -3.0);
    }
}
