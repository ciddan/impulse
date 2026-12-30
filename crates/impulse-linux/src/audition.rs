//! Playing the guide's sounds: switching between heads without clicks, and
//! knowing where the sound is right now, for the picture.

use std::io::Write;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use impulse_core::heads::{CIRCLE, HEADS, RATE};

/// Unlike the names of Impulse's filters, so this gets the EQ and the crash guard
/// like any other program.
pub const NODE_NAME: &str = "impulse-guide";

type Sound = Vec<[f32; 2]>;
type Sounds = [OnceLock<Sound>; HEADS.len()];

const BLOCK: usize = 480;
const FADE: usize = 480;
/// How far ahead of the sound to work.
const AHEAD: Duration = Duration::from_millis(60);
/// From writing a sound to hearing it, roughly: the above and the EQ.
const DELAY: Duration = Duration::from_millis(120);

/// Plays until dropped.
pub struct Audition {
    /// Which head to hear, or none.
    wanted: Option<Sender<Option<usize>>>,
    /// When the sound that plays now started in front.
    since: Arc<Mutex<Option<Instant>>>,
    player: Arc<Mutex<Child>>,
}

impl Audition {
    /// `failed` is called if the sound stops by itself.
    pub fn start(failed: impl FnOnce() + Send + 'static) -> Result<Self> {
        let props = format!(
            r#"{{ node.name = {NODE_NAME} application.name = Impulse media.name = "Head guide" }}"#
        );
        let rate = RATE.to_string();
        let mut player = Command::new("pw-cat")
            .args(["--playback", "--raw", "--format", "f32", "--channels", "2"])
            .args(["--rate", &rate, "--latency", "20ms", "-P", &props, "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("start pw-cat")?;
        let to = player.stdin.take().context("start pw-cat")?;

        let sounds: Arc<Sounds> = Arc::default();
        for head in 0..HEADS.len() {
            let sounds = sounds.clone();
            thread::spawn(move || make(&sounds, head));
        }
        let (wanted, orders) = mpsc::channel();
        let since = Arc::default();
        let now = Arc::clone(&since);
        thread::spawn(move || {
            if feed(to, orders, &sounds, &now).is_err() {
                *now.lock().unwrap() = None;
                failed();
            }
        });
        Ok(Self {
            wanted: Some(wanted),
            since,
            player: Arc::new(Mutex::new(player)),
        })
    }

    /// Hear a head, from the front, or nothing.
    pub fn play(&self, head: Option<usize>) {
        if let Some(wanted) = &self.wanted {
            let _ = wanted.send(head);
        }
    }

    /// Where the sound is, in degrees clockwise from the front.
    pub fn angle(&self) -> Option<f64> {
        let since = (*self.since.lock().unwrap())?;
        Some(angle(since.elapsed()))
    }
}

impl Drop for Audition {
    fn drop(&mut self) {
        self.wanted = None;
        let player = self.player.clone();
        thread::spawn(move || {
            // Time to fade out.
            thread::sleep(Duration::from_millis(300));
            let mut player = player.lock().unwrap();
            let _ = player.kill();
            let _ = player.wait();
        });
    }
}

fn angle(since: Duration) -> f64 {
    let circles = since.as_secs_f64() * RATE as f64 / CIRCLE as f64;
    circles.fract() * 360.0
}

fn make(sounds: &Sounds, head: usize) {
    sounds[head].get_or_init(|| HEADS[head].circle());
}

/// Write sound in small blocks, just ahead of time, so switching is quick. A head
/// whose sound isn't made yet has to wait, but what plays goes on: a pause would
/// bring the picture out of step. Ends without an error once nobody sends orders
/// any more.
fn feed(
    mut to: impl Write,
    orders: Receiver<Option<usize>>,
    sounds: &Sounds,
    since: &Mutex<Option<Instant>>,
) -> std::io::Result<()> {
    let mut mixer = Mixer::default();
    let mut due = Instant::now();
    let mut ending = false;
    let mut waiting = None;
    loop {
        match orders.try_recv() {
            Ok(Some(head)) => waiting = Some(head),
            Ok(None) => {
                waiting = None;
                mixer.play(None);
                *since.lock().unwrap() = None;
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) if ending => return Ok(()),
            Err(TryRecvError::Disconnected) => {
                mixer.play(None);
                ending = true;
            }
        }
        if let Some(sound) = waiting.and_then(|head: usize| sounds[head].get()) {
            waiting = None;
            mixer.play(Some(sound));
            *since.lock().unwrap() = Some(Instant::now() + DELAY);
        }
        let block: Vec<u8> = (0..BLOCK)
            .flat_map(|_| mixer.next())
            .flat_map(f32::to_le_bytes)
            .collect();
        if let Err(e) = to.write_all(&block) {
            // Writing may have waited for a while, and the end come meanwhile.
            orders.try_iter().for_each(drop);
            let ended = orders.try_recv() == Err(TryRecvError::Disconnected);
            return if ending || ended { Ok(()) } else { Err(e) };
        }
        due = due.max(Instant::now());
        due += Duration::from_secs_f64(BLOCK as f64 / RATE as f64);
        thread::sleep(due.saturating_duration_since(Instant::now() + AHEAD));
    }
}

/// Repeats a sound, and fades from one to the other when it changes.
#[derive(Default)]
struct Mixer<'a> {
    playing: Option<(&'a [[f32; 2]], usize)>,
    leaving: Option<(&'a [[f32; 2]], usize)>,
    /// How much of the fade is left.
    fade: usize,
}

impl<'a> Mixer<'a> {
    fn play(&mut self, sound: Option<&'a [[f32; 2]]>) {
        self.leaving = self.playing.take();
        self.playing = sound.map(|s| (s, 0));
        self.fade = FADE;
    }

    fn next(&mut self) -> [f32; 2] {
        let mut out = take(&mut self.playing);
        if self.fade > 0 {
            self.fade -= 1;
            let left = self.fade as f32 / FADE as f32;
            let old = take(&mut self.leaving);
            out = [0, 1].map(|ear| out[ear] * (1.0 - left) + old[ear] * left);
        }
        out
    }
}

fn take(from: &mut Option<(&[[f32; 2]], usize)>) -> [f32; 2] {
    match from {
        Some((sound, at)) => {
            let v = sound[*at];
            *at = (*at + 1) % sound.len();
            v
        }
        None => [0.0; 2],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_starts_in_front_and_never_jumps() {
        let (a, b) = (vec![[0.5, 0.5]; 700], vec![[0.0, 0.0]; 700]);
        let mut m = Mixer::default();
        assert_eq!(m.next(), [0.0; 2]);
        m.play(Some(&a));
        let mut last = 0.0;
        for _ in 0..FADE {
            let v = m.next()[0];
            assert!(v >= last && v - last < 0.01);
            last = v;
        }
        for _ in 0..1000 {
            assert_eq!(m.next(), [0.5; 2]);
        }
        for next in [Some(&b[..]), None] {
            m.play(Some(&a));
            for _ in 0..FADE {
                m.next();
            }
            m.play(next);
            let mut last = 0.5;
            for _ in 0..FADE {
                let v = m.next()[0];
                assert!(v <= last && last - v < 0.01);
                last = v;
            }
            assert_eq!(m.next(), [0.0; 2]);
        }
    }

    #[test]
    fn the_picture_goes_around_in_six_seconds() {
        let at = |ms| angle(Duration::from_millis(ms)).round();
        assert_eq!((at(0), at(100), at(1500)), (0.0, 6.0, 90.0));
        assert_eq!((at(3000), at(6000), at(7500)), (180.0, 0.0, 90.0));
    }

    #[test]
    fn it_ends_when_nobody_listens_and_fails_when_the_player_is_gone() {
        let sounds = Sounds::default();
        make(&sounds, 0);
        let since = Mutex::default();
        let (order, orders) = mpsc::channel();
        order.send(Some(0)).unwrap();
        drop(order);
        let mut written = Vec::new();
        feed(&mut written, orders, &sounds, &since).unwrap();
        assert!(written.len() >= 2 * BLOCK * 8 && since.lock().unwrap().is_some());

        struct Gone;
        impl Write for Gone {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let (_order, orders) = mpsc::channel();
        assert!(feed(Gone, orders, &sounds, &since).is_err());
    }
}
