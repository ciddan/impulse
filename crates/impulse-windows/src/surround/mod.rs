//! Turns the eight channels of a film into sound for headphones: each is placed
//! around the head, with as much of a room as wanted.
//!
//! ```text
//! 7 channels ─┬─ head ───────────────────── × head ──┬─ out
//! LFE ────────┤                                      │
//!             ├─ room (all but centre) ─ × room ─┐   │
//!             ├─ room (centre) ─────── × voices ─┴─┬─┼─ × bass
//!             │                                    └─ highpass ─ × no bass
//!             └─ plain stereo ───────────── × plain ─┘
//! ```
//!
//! The Linux app has PipeWire do the same: see its `films.rs`. The levels are the
//! same too, so films are equally loud in both.

mod after;
mod control;
mod convolver;
mod flow;
mod limiter;
pub mod live;
mod output;
mod recordings;
mod stretch;

use anyhow::{bail, Result};
use impulse_core::gain::linear;
use impulse_core::surround::{Amount, Balance, Ears, Place, Recording, ROOM_BASS_HZ, ROOM_BASS_QS};

use serde::{Deserialize, Serialize};

pub use after::After;
pub use control::{Cable, Settings, Space, Surround, View};
use convolver::Convolver;
pub use convolver::BLOCK;
pub use limiter::Limiter;

/// The heads and rooms are recorded at this rate. Windows converts what isn't.
pub const RATE: u32 = 48000;
/// Channels of a film, in the order Windows has them for 7.1.
pub const CHANNELS: usize = 8;
const LFE: usize = 3;

/// Makes films about as loud as their stereo version, so nothing jumps between
/// films and other sounds. Measured with five films.
const HEAD_GAIN: f32 = 0.659;
/// The same for a film's channels simply added together.
const PLAIN_GAIN: f32 = 0.8685;
/// Films are mixed for an LFE channel that plays 10 dB louder than the others.
const LFE_GAIN: f64 = 3.162_278;
/// How much of the centre and the surrounds each ear gets in plain stereo.
const HALF: f32 = std::f32::consts::FRAC_1_SQRT_2;
/// How long a change takes.
const FADE_SECS: f32 = 0.06;
/// Blocks for each half of a change of head or room.
const FADE_BLOCKS: usize = 6;

fn input(place: Place) -> usize {
    match place {
        Place::FrontLeft => 0,
        Place::FrontRight => 1,
        Place::Centre => 2,
        Place::RearLeft => 4,
        Place::RearRight => 5,
        Place::SideLeft => 6,
        Place::SideRight => 7,
    }
}

/// How much of a channel each ear gets in plain stereo.
fn plain(place: Place) -> [f32; 2] {
    match place {
        Place::FrontLeft => [1.0, 0.0],
        Place::FrontRight => [0.0, 1.0],
        Place::Centre => [HALF, HALF],
        Place::SideLeft | Place::RearLeft => [HALF, 0.0],
        Place::SideRight | Place::RearRight => [0.0, HALF],
    }
}

/// What films sound like, to compare.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Listen {
    #[default]
    Space,
    NoRoom,
    PlainStereo,
}

/// Everything that can change while a film plays.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sound {
    pub amount: Amount,
    pub listen: Listen,
}

/// The gains in the picture above.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Gains {
    head: f32,
    plain: f32,
    room: f32,
    voices: f32,
    bass: f32,
    no_bass: f32,
}

impl Gains {
    fn all(&mut self) -> [&mut f32; 6] {
        [
            &mut self.head,
            &mut self.plain,
            &mut self.room,
            &mut self.voices,
            &mut self.bass,
            &mut self.no_bass,
        ]
    }

    fn between(mut self, mut other: Self, part: f32) -> Self {
        for (a, b) in self.all().into_iter().zip(other.all()) {
            *a += (*b - *a) * part;
        }
        self
    }
}

/// The outputs of the convolver, each for the left and the right ear.
const HEAD: usize = 0;
const ROOM: usize = 2;
const VOICES: usize = 4;

/// One head and maybe a room. Another of either needs a new one.
pub struct Processor {
    convolver: Convolver,
    has_room: bool,
    balance: Balance,
    /// What each ear gets of each channel in plain stereo.
    plain: [[f32; CHANNELS]; 2],
    highpass: [[Highpass; 2]; 2],
    sound: Sound,
    /// Stereo sound has no surround to place, and stays as it is.
    stereo: bool,
    from: Gains,
    to: Gains,
    /// Samples since the last change.
    since: usize,
    parts: [[[f32; BLOCK]; 2]; 3],
}

impl Processor {
    /// Takes a moment, so don't call it where sound is waiting.
    pub fn new(head: &Recording, room: Option<&Recording>, sound: Sound) -> Result<Self> {
        for recording in [Some(head), room].into_iter().flatten() {
            if recording.rate != RATE {
                bail!(
                    "The recording is made at {} Hz. Impulse needs {RATE} Hz.",
                    recording.rate
                );
            }
        }
        let (delay, bass) = head.bass;
        let mut spike = vec![0.0; delay + 1];
        spike[delay] = bass * LFE_GAIN;
        let others = Place::ALL.into_iter().filter(|p| *p != Place::Centre);
        let others: Vec<_> = others.collect();
        let mut outputs = Vec::new();
        for ear in 0..2 {
            let mut filters = filters(&head.head, &Place::ALL, ear);
            filters.push((LFE, &spike[..]));
            outputs.push(filters);
        }
        for places in [&others[..], &[Place::Centre]] {
            for ear in 0..2 {
                outputs.extend(room.map(|room| filters(&room.room, places, ear)));
            }
        }

        let mut plain_gains = [[0.0; CHANNELS]; 2];
        for (ear, gains) in plain_gains.iter_mut().enumerate() {
            for place in Place::ALL {
                gains[input(place)] = plain(place)[ear];
            }
            // The same bass as with positions, whatever the two gains are.
            gains[LFE] = (bass * LFE_GAIN) as f32 * HEAD_GAIN / PLAIN_GAIN;
        }
        let mut new = Self {
            convolver: Convolver::new(CHANNELS, &outputs),
            has_room: room.is_some(),
            balance: room.map_or_else(Balance::default, |room| Balance::new(head, room)),
            plain: plain_gains,
            highpass: [ROOM_BASS_QS.map(Highpass::new); 2],
            sound,
            stereo: false,
            from: Gains::default(),
            to: Gains::default(),
            since: 0,
            parts: [[[0.0; BLOCK]; 2]; 3],
        };
        new.to = new.gains();
        new.from = new.to;
        Ok(new)
    }

    fn gains(&self) -> Gains {
        if self.stereo {
            return Gains {
                plain: 1.0,
                ..Gains::default()
            };
        }
        let sound = self.sound;
        let one_if = |yes: bool| if yes { 1.0 } else { 0.0 };
        let positions = sound.listen != Listen::PlainStereo;
        let room = sound.listen == Listen::Space && self.has_room;
        let amount = Amount {
            room: if room { sound.amount.room } else { 0.0 },
            ..sound.amount
        };
        let head = HEAD_GAIN * linear(self.balance.gain_db(amount) as f32);
        Gains {
            head: one_if(positions) * head,
            plain: one_if(!positions) * PLAIN_GAIN,
            room: head * amount.room as f32,
            voices: head * (amount.room * amount.voices) as f32,
            bass: one_if(amount.bass),
            no_bass: one_if(!amount.bass),
        }
    }

    /// Change the sound. It fades over, so there is no click.
    pub fn set(&mut self, sound: Sound) {
        self.sound = sound;
        self.fade();
    }

    /// Whether it's only stereo that plays, which isn't changed at all.
    pub fn set_stereo(&mut self, stereo: bool) {
        self.stereo = stereo;
        self.fade();
    }

    fn fade(&mut self) {
        let to = self.gains();
        if to != self.to {
            self.from = self.gains_at(self.since);
            self.to = to;
            self.since = 0;
        }
    }

    fn gains_at(&self, since: usize) -> Gains {
        let part = since as f32 / (FADE_SECS * RATE as f32);
        if part >= 1.0 {
            return self.to;
        }
        let smooth = 0.5 - 0.5 * (std::f32::consts::PI * part).cos();
        self.from.between(self.to, smooth)
    }

    /// The next block of a film, and what it sounds like.
    pub fn process(&mut self, film: &[[f32; CHANNELS]; BLOCK], out: &mut [[f32; 2]; BLOCK]) {
        self.convolver.hear(|channel, n| film[n][channel]);
        let is_heard = |gain: fn(&Gains) -> f32| gain(&self.from) != 0.0 || gain(&self.to) != 0.0;
        let heard = [
            (HEAD, is_heard(|g| g.head)),
            (ROOM, is_heard(|g| g.room)),
            (VOICES, is_heard(|g| g.voices)),
        ];
        for ((output, heard), ears) in heard.into_iter().zip(&mut self.parts) {
            for (ear, part) in ears.iter_mut().enumerate() {
                if heard {
                    self.convolver.output(output + ear, part);
                } else {
                    part.fill(0.0);
                }
            }
        }
        for (n, (film, out)) in film.iter().zip(out).enumerate() {
            self.since += 1;
            let g = self.gains_at(self.since);
            for (ear, out) in out.iter_mut().enumerate() {
                let [head, room, voices] = [0, 1, 2].map(|part| self.parts[part][ear][n]);
                let wet = room * g.room + voices * g.voices;
                let [first, second] = &mut self.highpass[ear];
                let cut = second.next(first.next(wet as f64)) as f32;
                let channels = film.iter().zip(&self.plain[ear]);
                let plain: f32 = channels.map(|(v, gain)| v * gain).sum();
                *out = head * g.head + plain * g.plain + wet * g.bass + cut * g.no_bass;
            }
        }
        if self.since as f32 >= FADE_SECS * RATE as f32 {
            self.from = self.to;
        }
    }
}

/// What one ear hears of `places`.
fn filters<'a>(ears: &'a Ears, places: &[Place], ear: usize) -> Vec<(usize, &'a [f64])> {
    let filter = |p: &Place| (input(*p), &ears[p.channels()[ear]][..]);
    places.iter().map(filter).collect()
}

/// Removes a room's bass.
#[derive(Debug, Clone, Copy)]
struct Highpass {
    b: f64,
    a: [f64; 2],
    state: [f64; 2],
}

impl Highpass {
    fn new(q: f64) -> Self {
        let w = std::f64::consts::TAU * ROOM_BASS_HZ / RATE as f64;
        let alpha = w.sin() / (2.0 * q);
        let whole = 1.0 + alpha;
        Self {
            b: (1.0 + w.cos()) / 2.0 / whole,
            a: [-2.0 * w.cos() / whole, (1.0 - alpha) / whole],
            state: [0.0; 2],
        }
    }

    fn next(&mut self, x: f64) -> f64 {
        let y = self.b * x + self.state[0];
        self.state[0] = -2.0 * self.b * x - self.a[0] * y + self.state[1];
        self.state[1] = self.b * x - self.a[1] * y;
        // Below anything audible, and very small numbers are slow.
        self.state = self.state.map(|v| if v.abs() < 1e-20 { 0.0 } else { v });
        y
    }
}

#[cfg(test)]
mod tests;
