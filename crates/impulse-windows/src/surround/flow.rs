//! The way of the sound from one device to the other, without the devices.

use super::stretch::Stretch;
use super::{After, Limiter, Processor, Sound, BLOCK, CHANNELS, FADE_BLOCKS, RATE};

/// How much sound to keep ready, in samples. Less would be a shorter delay, but
/// both devices handle 10 ms at a time, and never at the same moment.
const READY: f64 = 1200.0;
const READY_MORE: f64 = 240.0;
const READY_MOST: f64 = 4800.0;
/// How much more there may be before some is left out.
const TOO_MUCH: f64 = 2400.0;
/// A program that plays stereo leaves the other channels silent. A film may do
/// that for a moment too, so wait this long.
const STEREO_BLOCKS: usize = 1000;
/// Below the smallest step of 16-bit sound.
const SILENT: f32 = 1e-5;
/// How fast to go after the other device: a tenth of a second too much gives a
/// step of 1 %, but never more than this. No one hears that.
const PULL: f64 = 2e-6;
/// The same, for each second that it lasts: the clocks go on differing.
const LEARN: f64 = 2e-8;
const MOST_PULL: f64 = 0.002;
/// How long Equalizer APO may need to use another EQ, with time to spare: it
/// takes about a second.
const EQ_BLOCKS: usize = 300;

pub struct Flow {
    processor: Box<Processor>,
    /// What replaces it, and how many blocks ago that began.
    next: Option<(Box<Processor>, usize)>,
    limiter: Limiter,
    /// What may happen to the sound afterwards. The last is what will, and the
    /// ones before it may still, for so many blocks.
    after: Vec<(Box<After>, usize)>,
    stereo: bool,
    /// Blocks since there was more than stereo.
    only_stereo: usize,
    film: [[f32; CHANNELS]; BLOCK],
    filled: usize,
    stretch: Stretch,
    ready: f64,
    /// How much more there is than there should be, on average.
    extra: f64,
    /// How much faster the other device's clock turned out to be.
    drift: f64,
    /// There wasn't enough the last time.
    short: bool,
    /// How often sound came too late.
    pub gaps: usize,
}

impl Flow {
    pub fn new(mut processor: Box<Processor>) -> Self {
        processor.set_stereo(true);
        Self {
            processor,
            next: None,
            limiter: Limiter::new(RATE),
            after: vec![(Box::new(After::nothing()), EQ_BLOCKS)],
            stereo: true,
            only_stereo: 0,
            film: [[0.0; CHANNELS]; BLOCK],
            filled: 0,
            stretch: Stretch::new(),
            ready: READY,
            extra: 0.0,
            drift: 0.0,
            short: false,
            gaps: 0,
        }
    }

    pub fn is_stereo(&self) -> bool {
        self.stereo
    }

    /// How much faster the sound is taken than it's given. 1 is the same.
    pub fn step(&self) -> f64 {
        1.0 + (self.drift + self.extra * PULL).clamp(-MOST_PULL, MOST_PULL)
    }

    pub fn set(&mut self, sound: Sound) {
        self.processor.set(sound);
        if let Some((next, _)) = &mut self.next {
            next.set(sound);
        }
    }

    /// Use another head or room.
    pub fn replace(&mut self, mut processor: Box<Processor>) {
        processor.set_stereo(self.stereo);
        if let Some((next, _)) = self.next.take() {
            self.processor = next;
        }
        self.next = Some((processor, 0));
    }

    /// Something else happens to the sound afterwards, now or soon. Until that's
    /// certain, the sound has to fit both ways.
    pub fn set_after(&mut self, after: Box<After>) {
        self.after.push((after, EQ_BLOCKS));
    }

    /// Take in what a program plays.
    pub fn put(&mut self, samples: impl Iterator<Item = [f32; CHANNELS]>) {
        for sample in samples {
            // Whatever a program sends, never let it stay in the echo.
            self.film[self.filled] = sample.map(|v| if v.is_finite() { v } else { 0.0 });
            self.filled += 1;
            if self.filled == BLOCK {
                self.filled = 0;
                self.block();
            }
        }
    }

    fn set_stereo(&mut self, stereo: bool) {
        self.stereo = stereo;
        self.processor.set_stereo(stereo);
        if let Some((next, _)) = &mut self.next {
            next.set_stereo(stereo);
        }
        // Stereo can't get louder than it was.
        self.limiter.on = !stereo;
    }

    fn block(&mut self) {
        let loud = |v: &[f32]| v.iter().any(|v| v.abs() > SILENT);
        if self.film.iter().any(|sample| loud(&sample[2..])) {
            self.only_stereo = 0;
            if self.stereo {
                self.set_stereo(false);
            }
        } else if self.film.iter().any(|sample| loud(&sample[..2])) {
            self.only_stereo += 1;
            if self.only_stereo == STEREO_BLOCKS && !self.stereo {
                self.set_stereo(true);
            }
        }
        let mut ears = [[0.0; 2]; BLOCK];
        self.processor.process(&self.film, &mut ears);
        if let Some((next, blocks)) = &mut self.next {
            // How far along it is, from 0 to 1, starting at a block.
            let part = |from: usize, n: usize| {
                let samples = (*blocks * BLOCK + n).saturating_sub(from * BLOCK);
                let part = samples as f32 / (FADE_BLOCKS * BLOCK) as f32;
                0.5 - 0.5 * (std::f32::consts::PI * part.min(1.0)).cos()
            };
            // It gets the film slowly. All at once would be a click, and the new
            // room's echo would keep it for longer than the change takes.
            let mut film = self.film;
            for (n, sample) in film.iter_mut().enumerate() {
                let part = part(0, n);
                sample.iter_mut().for_each(|v| *v *= part);
            }
            let mut other = [[0.0; 2]; BLOCK];
            next.process(&film, &mut other);
            for (n, (ears, other)) in ears.iter_mut().zip(&other).enumerate() {
                let part = part(FADE_BLOCKS, n);
                for (a, b) in ears.iter_mut().zip(other) {
                    *a += (b - *a) * part;
                }
            }
            *blocks += 1;
            if *blocks == 2 * FADE_BLOCKS {
                self.processor = self.next.take().unwrap().0;
            }
        }
        let mut loud = [0.0; BLOCK];
        let last = self.after.len() - 1;
        for (n, (after, blocks)) in self.after.iter_mut().enumerate() {
            after.hear(&ears);
            if self.limiter.on {
                after.louder(&mut loud);
            }
            if n < last {
                *blocks -= 1;
            }
        }
        self.after.retain(|(_, blocks)| *blocks > 0);
        self.limiter.process(&mut ears, &loud);
        self.stretch.put(&ears);
    }

    /// Samples that wait, of which `since` have only just been played and will
    /// come with the next ones.
    fn waiting(&self, since: f64) -> f64 {
        (self.stretch.left() + self.filled) as f64 + since
    }

    pub fn is_ready(&self) -> bool {
        self.waiting(0.0) >= self.ready
    }

    /// Leave out what's more than needed, before the first of it is heard.
    pub fn begin(&mut self) {
        let extra = self.waiting(0.0) - self.ready;
        if extra > 0.0 {
            self.stretch.skip(extra as usize);
        }
    }

    /// Begin again, after a silence.
    pub fn clear(&mut self) {
        self.stretch.clear();
        self.filled = 0;
        self.extra = 0.0;
        self.only_stereo = 0;
        if !self.stereo {
            self.set_stereo(true);
        }
    }

    /// There is more sound. `at_once` is false when a program had stopped: then
    /// it was no wonder that there wasn't enough.
    pub fn goes_on(&mut self, at_once: bool) {
        if std::mem::take(&mut self.short) && at_once {
            self.gaps += 1;
            self.ready = (self.ready + READY_MORE).min(READY_MOST);
        }
    }

    /// Fill `out`. `since` is how long ago the last sound came in, in samples.
    /// False when there wasn't enough.
    pub fn take(&mut self, out: &mut [[f32; 2]], since: f64) -> bool {
        let extra = self.waiting(since) - self.ready;
        if extra > TOO_MUCH {
            self.stretch.skip(extra as usize);
            self.extra = 0.0;
        } else {
            // Averaged over a second or so.
            let seconds = out.len() as f64 / RATE as f64;
            self.extra += (extra - self.extra) * seconds.min(1.0);
            self.drift += self.extra * LEARN * seconds;
            self.drift = self.drift.clamp(-MOST_PULL, MOST_PULL);
        }
        let step = self.step();
        for n in 0..out.len() {
            let Some(sample) = self.stretch.take(step) else {
                out[n..].fill([0.0; 2]);
                self.short = true;
                self.fill_up();
                return false;
            };
            out[n] = sample;
        }
        true
    }

    /// Add silence until there's as much as there should be.
    pub fn fill_up(&mut self) {
        let missing = self.ready - self.waiting(0.0);
        if missing > 0.0 {
            self.put(std::iter::repeat_n([0.0; CHANNELS], missing as usize));
        }
        self.extra = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use impulse_core::surround::Amount;

    use super::super::limiter::CEILING_DB;
    use super::super::tests::recording;
    use super::super::Listen;
    use super::*;

    fn processor() -> Box<Processor> {
        let amount = Amount {
            room: 1.0,
            voices: 0.3,
            bass: false,
        };
        let listen = Listen::Space;
        let sound = Sound { amount, listen };
        Box::new(Processor::new(&recording(1, 1), Some(&recording(3000, 2)), sound).unwrap())
    }

    /// Two devices that hand over 10 ms at a time, and what's heard. One has a
    /// clock that's `off` by so much.
    fn play(
        flow: &mut Flow,
        seconds: f64,
        off: f64,
        film: impl Fn(usize) -> [f32; CHANNELS],
    ) -> Vec<[f32; 2]> {
        let mut heard = Vec::new();
        let (mut given, mut taken) = (0usize, 0usize);
        let period = 480.0 / RATE as f64;
        let mut started = false;
        loop {
            let gives = (given + 1) as f64 * period * (1.0 + off);
            let takes = taken as f64 * period + 0.0037;
            if gives.min(takes) > seconds {
                return heard;
            }
            if gives < takes {
                flow.goes_on(true);
                flow.put((given * 480..(given + 1) * 480).map(&film));
                given += 1;
            } else {
                taken += 1;
                started |= flow.is_ready();
                if started {
                    let since = (takes - given as f64 * period * (1.0 + off)) * RATE as f64;
                    let mut out = [[0.0; 2]; 480];
                    flow.take(&mut out, since);
                    heard.extend(out);
                }
            }
        }
    }

    fn tone(n: usize, turn: f64) -> f32 {
        (n as f64 * turn).sin() as f32
    }

    fn stereo(n: usize) -> [f32; CHANNELS] {
        let mut film = [0.0; CHANNELS];
        film[0] = 0.5 * tone(n, 0.05);
        film[1] = 0.25;
        film
    }

    #[test]
    fn clocks_that_differ_leave_no_gaps() {
        for off in [-3e-4, 0.0, 3e-4] {
            let mut flow = Flow::new(processor());
            play(&mut flow, 150.0, off, stereo);
            assert_eq!(flow.gaps, 0, "{off}");
            // It has found out how much, and doesn't let sound pile up.
            assert!(
                (flow.step() - 1.0 + off).abs() < 5e-5,
                "{off}: {}",
                flow.step()
            );
            assert!(flow.waiting(0.0) < 1500.0, "{off}: {}", flow.waiting(0.0));
        }
    }

    #[test]
    fn stereo_stays_as_it_is() {
        let mut flow = Flow::new(processor());
        let heard = play(&mut flow, 2.0, 0.0, stereo);
        assert!(flow.is_stereo());
        let mut worst = 0f32;
        for ears in heard[4800..].windows(3) {
            assert!((ears[0][1] - 0.25).abs() < 1e-4);
            // It is a sine of the same height still.
            let bend = ears[0][0] - 2.0 * ears[1][0] + ears[2][0];
            worst = worst.max((bend + ears[1][0] * 0.0025).abs());
        }
        assert!(worst < 1e-4, "{worst}");
        let peak = heard[4800..].iter().fold(0f32, |m, v| m.max(v[0]));
        assert!((peak - 0.5).abs() < 1e-3, "{peak}");
    }

    #[test]
    fn a_film_is_placed_at_once_and_stereo_after_a_while() {
        let mut flow = Flow::new(processor());
        let film = |n: usize| [tone(n, 0.05) * 0.1; CHANNELS];
        play(&mut flow, 0.5, 0.0, film);
        assert!(!flow.is_stereo());
        play(&mut flow, 9.0, 0.0, stereo);
        assert!(!flow.is_stereo());
        play(&mut flow, 2.0, 0.0, stereo);
        assert!(flow.is_stereo());
        play(&mut flow, 0.1, 0.0, film);
        flow.clear();
        assert!(flow.is_stereo());
    }

    #[test]
    fn another_room_makes_no_click_and_a_gap_is_made_up_for() {
        let mut flow = Flow::new(processor());
        let film = |n: usize| [tone(n, 0.01) * 0.05; CHANNELS];
        let bend = |heard: &[[f32; 2]]| {
            let bend = |w: &[[f32; 2]]| (w[0][0] - 2.0 * w[1][0] + w[2][0]).abs();
            heard.windows(3).map(bend).fold(0.0, f32::max)
        };
        let mut out = vec![[0.0; 2]; 480];
        let mut all = Vec::new();
        for block in 0..140 {
            flow.put((block * 480..(block + 1) * 480).map(film));
            if block == 60 {
                flow.replace(processor());
            }
            flow.take(&mut out, 0.0);
            all.extend_from_slice(&out);
        }
        assert!(flow.next.is_none());
        let peak = all.iter().fold(0f32, |m, v| m.max(v[0].abs()));
        assert!(bend(&all[14400..]) < 3.0 * peak * 1e-4 + 1e-5);

        let mut long = vec![[0.0; 2]; 9600];
        assert!(!flow.take(&mut long, 0.0));
        // Only a gap when the sound goes on.
        let (gaps, ready) = (flow.gaps, flow.ready);
        flow.goes_on(false);
        assert_eq!((flow.gaps, flow.ready), (gaps, ready));
        assert!(!flow.take(&mut long, 0.0));
        flow.goes_on(true);
        assert_eq!((flow.gaps, flow.ready), (gaps + 1, ready + READY_MORE));
        flow.fill_up();
        assert!(flow.is_ready());
        assert!(flow.take(&mut out, 0.0));
    }

    /// How loud a film gets that is far too loud, with this done to it.
    fn loudest(flow: &mut Flow, seconds: f64, gain: f32) -> f32 {
        let heard = play(flow, seconds, 0.0, |n| [tone(n, 0.05); CHANNELS]);
        // From when the limiter knows about it.
        let heard = &heard[heard.len() / 2..];
        heard.iter().flatten().fold(0f32, |m, v| m.max(v.abs())) * gain
    }

    #[test]
    fn loud_films_use_all_the_room_that_the_eq_leaves() {
        let quieter = |gain: f64| Box::new(After::new([vec![gain], vec![gain]]));
        let mut flow = Flow::new(processor());
        let ceiling = 10f32.powf(CEILING_DB as f32 / 20.0);
        let is_full = |peak: f32| (peak / ceiling - 1.0).abs() < 0.02;
        assert!(is_full(loudest(&mut flow, 1.0, 1.0)));
        flow.set_after(quieter(0.7));
        // Not yet, as Equalizer APO may still do nothing.
        assert!(is_full(loudest(&mut flow, 1.0, 1.0)));
        loudest(&mut flow, 3.0, 0.7);
        assert!(is_full(loudest(&mut flow, 1.0, 0.7)));
        assert_eq!(flow.after.len(), 1);
        // The other way at once.
        flow.set_after(Box::new(After::nothing()));
        assert!(is_full(loudest(&mut flow, 1.0, 1.0)));
    }

    #[test]
    fn nonsense_from_a_program_does_no_harm() {
        let mut flow = Flow::new(processor());
        play(&mut flow, 0.2, 0.0, |_| [f32::NAN; CHANNELS]);
        let heard = play(&mut flow, 0.5, 0.0, |n| [(n as f32).sin() * 50.0; CHANNELS]);
        assert!(heard.iter().flatten().all(|v| v.abs() < 1.01));
    }
}
