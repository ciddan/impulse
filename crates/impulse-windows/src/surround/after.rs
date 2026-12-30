//! What happens to the sound after Impulse: Equalizer APO's EQ. The sound isn't
//! changed here. This only finds out how loud it will be, for the limiter.

use anyhow::{Context, Result};
use impulse_core::gain::{linear, LowShelf};

use super::convolver::Convolver;
use super::{BLOCK, RATE};
use crate::irs;
use crate::managed_config::DeviceEq;

/// How long the bass shelf goes on after the impulse response.
const SHELF_TAIL: usize = RATE as usize / 10;

pub struct After {
    /// None when nothing happens.
    convolver: Option<Convolver>,
    ears: [[f32; 2]; BLOCK],
}

impl After {
    pub fn nothing() -> Self {
        Self {
            convolver: None,
            ears: [[0.0; 2]; BLOCK],
        }
    }

    /// Each ear goes through an impulse response of its own.
    pub fn new([left, right]: [Vec<f64>; 2]) -> Self {
        Self {
            convolver: Some(Convolver::new(2, &[vec![(0, &left)], vec![(1, &right)]])),
            ..Self::nothing()
        }
    }

    /// Takes a moment, so don't call it where sound is waiting.
    pub fn eq(eq: &DeviceEq) -> Result<Self> {
        // The device can have another rate, but the sound doesn't here.
        let file = irs::for_rate(&eq.profile_dir, RATE)?.context("It has no impulse response")?;
        let ears = irs::ears(&eq.profile_dir.join(file))?;
        let gain = f64::from(linear(eq.pre_gain_db));
        Ok(Self::new(ears.map(|mut taps| {
            taps.iter_mut().for_each(|v| *v *= gain);
            match eq.shelf {
                Some(shelf) => with_shelf(taps, shelf),
                None => taps,
            }
        })))
    }

    /// Take in the next block. All have to come here, also when nobody asks how
    /// loud they are, because they have echoes.
    pub fn hear(&mut self, ears: &[[f32; 2]; BLOCK]) {
        match &mut self.convolver {
            Some(convolver) => convolver.hear(|ear, n| ears[n][ear]),
            None => self.ears = *ears,
        }
    }

    /// Raise `loud` to how loud each sample of the last block will be, where
    /// that's louder.
    pub fn louder(&mut self, loud: &mut [f32; BLOCK]) {
        if let Some(convolver) = &mut self.convolver {
            let mut out = [0.0; BLOCK];
            for ear in 0..2 {
                convolver.output(ear, &mut out);
                for (sample, v) in self.ears.iter_mut().zip(&out) {
                    sample[ear] = *v;
                }
            }
        }
        for (loud, [left, right]) in loud.iter_mut().zip(&self.ears) {
            *loud = loud.max(left.abs()).max(right.abs());
        }
    }
}

fn with_shelf(mut taps: Vec<f64>, shelf: LowShelf) -> Vec<f64> {
    let (b, a) = shelf.coefficients(RATE.into());
    taps.resize(taps.len() + SHELF_TAIL, 0.0);
    let mut state = [0.0; 2];
    for v in &mut taps {
        let x = *v;
        let y = (b[0] * x + state[0]) / a[0];
        state = [b[1] * x - a[1] * y + state[1], b[2] * x - a[2] * y];
        *v = y;
    }
    taps
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir;

    /// How loud a tone at full level gets, in dB.
    fn loudest(after: &mut After, hz: f64, ear: usize) -> f64 {
        let mut loudest = 0f32;
        for block in 0..60 {
            let mut ears = [[0.0; 2]; BLOCK];
            for (n, sample) in ears.iter_mut().enumerate() {
                let turn = std::f64::consts::TAU * hz / f64::from(RATE);
                sample[ear] = ((block * BLOCK + n) as f64 * turn).sin() as f32;
            }
            after.hear(&ears);
            let mut loud = [0.0; BLOCK];
            after.louder(&mut loud);
            if block > 30 {
                loudest = loud.iter().fold(loudest, |m, v| m.max(*v));
            }
        }
        20.0 * f64::from(loudest).log10()
    }

    #[test]
    fn it_is_as_loud_as_equalizer_apo_makes_it() {
        let dir = test_dir("after");
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: RATE,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut wav = hound::WavWriter::create(dir.join("minphase_48000.wav"), spec).unwrap();
        // The right ear gets half of the left's.
        for v in [16384i16, 8192, 0, 0] {
            wav.write_sample(v).unwrap();
        }
        wav.finalize().unwrap();
        let mut eq = DeviceEq {
            pre_gain_db: -3.0,
            shelf: None,
            profile_dir: dir,
            written: None,
        };
        let is = |eq: &DeviceEq, hz: f64, ear: usize, wanted: f64| {
            let got = loudest(&mut After::eq(eq).unwrap(), hz, ear);
            assert!((got - wanted).abs() < 0.05, "{hz} Hz: {got}, not {wanted}");
        };
        is(&eq, 1000.0, 0, -9.02);
        is(&eq, 1000.0, 1, -15.04);
        let shelf = LowShelf::like_eapo(6.0, 150.0);
        eq.shelf = Some(shelf);
        for hz in [50.0, 200.0, 1000.0] {
            is(&eq, hz, 0, -9.02 + f64::from(shelf.response_db(hz as f32)));
        }
        assert!((loudest(&mut After::nothing(), 1000.0, 0)).abs() < 0.05);
    }
}
