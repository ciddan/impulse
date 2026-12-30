//! Convolves several inputs into several outputs, a block at a time.
//!
//! What was heard in the last block and this one is transformed together, and
//! every impulse response is cut into pieces as long as a block. So a block of
//! sound comes out right when it goes in: there is no delay but the block's own.

use std::sync::Arc;

use realfft::num_complex::Complex32;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};

/// Samples in a block: 10 ms, which is how Windows hands sound over.
pub const BLOCK: usize = 480;
const SIZE: usize = 2 * BLOCK;
const BINS: usize = BLOCK + 1;

/// How one input sounds at one output.
struct Filter {
    input: usize,
    /// The spectrum of each piece, one after the other.
    pieces: Vec<Complex32>,
}

pub struct Convolver {
    forward: Arc<dyn RealToComplex<f32>>,
    inverse: Arc<dyn ComplexToReal<f32>>,
    scratch: Vec<Complex32>,
    /// Two blocks of sound, and a copy to transform.
    recent: Vec<Vec<f32>>,
    samples: Vec<f32>,
    /// The spectra of the last blocks for each input, in a circle.
    heard: Vec<Vec<Complex32>>,
    /// How many of them, and which one is the latest.
    blocks: usize,
    latest: usize,
    outputs: Vec<Vec<Filter>>,
    sum: Vec<Complex32>,
}

impl Convolver {
    /// For each output, which inputs it gets, and through what.
    pub fn new(inputs: usize, outputs: &[Vec<(usize, &[f64])>]) -> Self {
        let mut planner = RealFftPlanner::new();
        let forward = planner.plan_fft_forward(SIZE);
        let inverse = planner.plan_fft_inverse(SIZE);
        let mut scratch = forward.make_scratch_vec();
        let mut spectrum = forward.make_output_vec();
        let mut samples = forward.make_input_vec();
        let mut blocks = 1;
        let mut pieces_of = |ir: &[f64]| {
            let mut pieces = Vec::new();
            for piece in ir.chunks(BLOCK) {
                samples.fill(0.0);
                for (to, from) in samples.iter_mut().zip(piece) {
                    // The transforms make everything this much louder.
                    *to = (from / SIZE as f64) as f32;
                }
                forward
                    .process_with_scratch(&mut samples, &mut spectrum, &mut scratch)
                    .expect("the sizes fit");
                pieces.extend_from_slice(&spectrum);
            }
            blocks = blocks.max(pieces.len() / BINS);
            pieces
        };
        let outputs = outputs
            .iter()
            .map(|filters| {
                let filter = |(input, ir): &(usize, &[f64])| Filter {
                    input: *input,
                    pieces: pieces_of(ir),
                };
                filters.iter().map(filter).collect()
            })
            .collect();
        scratch.resize(
            forward.get_scratch_len().max(inverse.get_scratch_len()),
            Complex32::default(),
        );
        Self {
            forward,
            inverse,
            scratch,
            recent: vec![vec![0.0; SIZE]; inputs],
            samples: vec![0.0; SIZE],
            heard: vec![vec![Complex32::default(); BINS * blocks]; inputs],
            blocks,
            latest: 0,
            outputs,
            sum: spectrum,
        }
    }

    /// Take in the next block. `sample` gives one of an input's samples.
    pub fn hear(&mut self, sample: impl Fn(usize, usize) -> f32) {
        self.latest = (self.latest + 1) % self.blocks;
        let place = self.latest * BINS..(self.latest + 1) * BINS;
        for (input, (recent, heard)) in self.recent.iter_mut().zip(&mut self.heard).enumerate() {
            recent.copy_within(BLOCK.., 0);
            for (n, v) in recent[BLOCK..].iter_mut().enumerate() {
                *v = sample(input, n);
            }
            self.samples.copy_from_slice(recent);
            self.forward
                .process_with_scratch(
                    &mut self.samples,
                    &mut heard[place.clone()],
                    &mut self.scratch,
                )
                .expect("the sizes fit");
        }
    }

    /// What an output makes of the block that was taken in last. An output that
    /// isn't asked for costs nothing, and can be asked again at any time.
    pub fn output(&mut self, output: usize, into: &mut [f32; BLOCK]) {
        self.sum.fill(Complex32::default());
        for filter in &self.outputs[output] {
            let heard = &self.heard[filter.input];
            for (age, piece) in filter.pieces.as_chunks::<BINS>().0.iter().enumerate() {
                let block = (self.latest + self.blocks - age) % self.blocks;
                let heard = &heard[block * BINS..][..BINS];
                for ((sum, a), b) in self.sum.iter_mut().zip(heard).zip(piece) {
                    sum.re += a.re * b.re - a.im * b.im;
                    sum.im += a.re * b.im + a.im * b.re;
                }
            }
        }
        // Rounding may leave a trace here, where real sound has none.
        self.sum[0].im = 0.0;
        self.sum[BINS - 1].im = 0.0;
        self.inverse
            .process_with_scratch(&mut self.sum, &mut self.samples, &mut self.scratch)
            .expect("the sizes fit");
        into.copy_from_slice(&self.samples[BLOCK..]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(seed: u32, length: usize) -> Vec<f64> {
        let mut x = seed;
        let next = |_| {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            x as f64 / u32::MAX as f64 - 0.5
        };
        (0..length).map(next).collect()
    }

    #[test]
    fn it_is_what_adding_up_every_echo_gives() {
        // Shorter than a block, as long as one, and longer than several.
        let irs = [noise(1, 7), noise(2, BLOCK), noise(3, 5 * BLOCK + 11)];
        let inputs = [noise(4, 9 * BLOCK), noise(5, 9 * BLOCK)];
        let filters: [Vec<(usize, &[f64])>; 2] =
            [vec![(0, &irs[0]), (1, &irs[2])], vec![(0, &irs[1])]];
        let mut convolver = Convolver::new(2, &filters);
        for block in 0..9 {
            convolver.hear(|input, n| inputs[input][block * BLOCK + n] as f32);
            for (output, filters) in filters.iter().enumerate() {
                // Leaving one out now and then changes nothing.
                if (block + output) % 3 == 1 {
                    continue;
                }
                let mut got = [0.0; BLOCK];
                convolver.output(output, &mut got);
                for (n, got) in got.iter().enumerate() {
                    let at = block * BLOCK + n;
                    let echoes = |(input, ir): &(usize, &[f64])| -> f64 {
                        let first = at.min(ir.len() - 1);
                        (0..=first).map(|k| ir[k] * inputs[*input][at - k]).sum()
                    };
                    let wanted: f64 = filters.iter().map(echoes).sum();
                    assert!((*got as f64 - wanted).abs() < 2e-5, "{output} at {at}");
                }
            }
        }
    }
}
