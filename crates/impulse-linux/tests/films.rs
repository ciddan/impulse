//! Plays a different tone in every channel of a made-up film through Surround, in
//! a private PipeWire, and measures what reaches each ear.
#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::thread::sleep;
use std::time::Duration;

use impulse_core::fft::Complex;
use impulse_core::surround::{Place, CHANNELS};
use impulse_linux::engine::{Engine, Runner};
use impulse_linux::pipewire::Snapshot;
use impulse_linux::settings::{Listen, Settings};
use impulse_linux::spaces::prepare;

mod common;
use common::*;

/// A tone for each place, in the order of `Place::ALL`, and one for the LFE.
const TONES: [u32; 7] = [500, 700, 900, 1100, 1300, 1700, 1900];
const LFE_TONE: u32 = 50;
/// Also in front left, to hear what happens to the room's bass.
const BASS_TONE: u32 = 60;
const LEVEL: f64 = 0.02;
const EQ_CORNER: f64 = 3000.0;

/// Different at every ear and place, so nothing can be swapped unnoticed.
fn recording(head: bool) -> Vec<Vec<f64>> {
    let mut ears = vec![vec![0.0; 6000]; CHANNELS];
    for (n, place) in Place::ALL.into_iter().enumerate() {
        for (ear, ch) in place.channels().into_iter().enumerate() {
            let loud = 0.3 + 0.09 * n as f64 + 0.05 * ear as f64;
            ears[ch][60] = if head { loud } else { 0.5 };
            if !head {
                ears[ch][3000 + 7 * n + 3 * ear] = 0.7 * loud;
            }
        }
    }
    ears
}

/// How a prepared file changes a tone, per channel.
fn response(file: &Path, f: u32) -> Vec<Complex> {
    let mut wav = hound::WavReader::open(file).unwrap();
    let mut out = vec![Complex::default(); CHANNELS];
    for (n, v) in wav.samples::<f32>().enumerate() {
        let turn = Complex::turn(-std::f64::consts::TAU * f as f64 * (n / CHANNELS) as f64 / 48e3);
        out[n % CHANNELS] = out[n % CHANNELS] + turn.times(v.unwrap() as f64);
    }
    out
}

fn film(file: &Path, positions: &[Option<Place>]) {
    let spec = hound::WavSpec {
        channels: positions.len() as u16,
        sample_rate: 48000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut wav = hound::WavWriter::create(file, spec).unwrap();
    for n in 0..48000 * 40 {
        for p in positions {
            let tone = |f: u32| LEVEL * (std::f64::consts::TAU * f as f64 * n as f64 / 48e3).sin();
            let mut v = match p {
                Some(p) => tone(TONES[Place::ALL.iter().position(|q| q == p).unwrap()]),
                None => tone(LFE_TONE),
            };
            if *p == Some(Place::FrontLeft) {
                v += tone(BASS_TONE);
            }
            wav.write_sample(v as f32).unwrap();
        }
    }
    wav.finalize().unwrap();
}

#[test]
fn every_channel_is_heard_where_it_belongs() {
    if !tools_present() || rate() != 48000 {
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-files/linux/films");
    let mut running = private_pipewire(&dir);
    let dir = dir.canonicalize().unwrap();
    let data = dir.join("data");
    for (name, head) in [("head", true), ("room", false)] {
        add_recording(&data, name, &recording(head));
    }
    let mut settings = Settings {
        headroom_db: -3.0,
        surround: true,
        ..Settings::default()
    };
    settings.space.head = "head".into();
    settings.space.room = Some("room".into());
    settings.space.room_bass = true;
    (settings.space.amount, settings.space.voices) = (0.8, 0.25);
    add(&mut settings, &data, "fake_a", "first", EQ_CORNER);
    let mut engine = Engine::new(data.clone(), Runner::Children(HashMap::new()));
    engine.apply(&settings).unwrap();

    use Place::*;
    let seven = [
        Some(FrontLeft),
        Some(FrontRight),
        Some(Centre),
        None,
        Some(RearLeft),
        Some(RearRight),
        Some(SideLeft),
        Some(SideRight),
    ];
    film(&dir.join("71.wav"), &seven);
    film(&dir.join("51.wav"), &seven[..6]);
    let play = |running: &mut Running, name: &str, map: &str| {
        let file = dir.join(format!("{name}.wav"));
        let args = ["--playback", "--channel-map", map, file.to_str().unwrap()];
        running.start("pw-cat", &args, &dir.join(format!("{name}.log")));
        sleep(Duration::from_millis(900));
    };
    play(&mut running, "71", "FL,FR,FC,LFE,RL,RR,SL,SR");
    let mut tape = Tape::start(&mut running, &dir, "fake_a");
    tape.follow_player();

    tape.measure();
    let change = |engine: &mut Engine, tape: &mut Tape, s: &Settings| {
        engine.apply(s).unwrap();
        tape.measure();
    };
    settings.space.room_bass = false;
    change(&mut engine, &mut tape, &settings);
    settings.listen = Listen::NoRoom;
    change(&mut engine, &mut tape, &settings);
    settings.listen = Listen::PlainStereo;
    change(&mut engine, &mut tape, &settings);
    settings.listen = Listen::Space;
    change(&mut engine, &mut tape, &settings);
    let live_until = tape.now();
    let filters = Snapshot::now().unwrap().film_filters();
    assert_eq!(filters.len(), 1, "live changes must not restart the filter");
    // Another room is another filter.
    settings.space.room = None;
    change(&mut engine, &mut tape, &settings);
    assert_ne!(Snapshot::now().unwrap().film_filters(), filters);
    let film = running.0.remove(running.0.len() - 2);
    drop(Running(vec![film]));
    play(&mut running, "51", "FL,FR,FC,LFE,RL,RR");
    tape.follow_player();
    tape.measure();
    // Most 5.1 films call their surround channels side, not rear.
    let film = running.0.pop().unwrap();
    drop(Running(vec![film]));
    play(&mut running, "51", "FL,FR,FC,LFE,SL,SR");
    tape.follow_player();
    tape.measure();
    // Surround off: the film is mixed down by PipeWire and goes to the EQ.
    settings.surround = false;
    change(&mut engine, &mut tape, &settings);
    assert!(Snapshot::now().unwrap().film_filters().is_empty());
    let tape = tape.stop(&mut running);

    let made = prepare(&data, "head", Some("room")).unwrap();
    let after = |f: u32, ear: usize| {
        // The EQ's right side is half as loud.
        ir_db(EQ_CORNER, f as f64) - [0.0, 20.0 * 2f64.log10()][ear] - 3.0
    };
    let heard = |second: usize, f: u32, ear: usize| {
        let x: Vec<f64> = tape.second(second).iter().map(|s| s[ear]).collect();
        20.0 * (tone(&x, f) / LEVEL).log10() - after(f, ear)
    };
    let db = |v: f64| 20.0 * v.log10();
    // The level of the head on its own is the reference for everything else.
    let head_gain = 0.659;
    let gain = |room: f64, voices: f64, bass: bool| {
        let amount = impulse_core::surround::Amount { room, voices, bass };
        head_gain * 10f64.powf(made.balance.gain_db(amount) / 20.0)
    };
    let wrong = std::cell::RefCell::new(Vec::new());
    let check = |what: &str, got: f64, wanted: f64, within: f64| {
        println!("{what}: {got:+.2} dB, wanted {wanted:+.2}");
        if (got - wanted).abs() >= within {
            wrong.borrow_mut().push(what.to_string());
        }
    };
    for (n, place) in Place::ALL.into_iter().enumerate() {
        let f = TONES[n];
        let (head, room) = (
            response(&made.head, f),
            response(made.room.as_ref().unwrap(), f),
        );
        for (ear, ch) in place.channels().into_iter().enumerate() {
            let share = if place == Centre { 0.8 * 0.25 } else { 0.8 };
            let both = head[ch] + room[ch].times(share);
            let g = gain(0.8, 0.25, true);
            let name = format!("{place:?} ear {ear}");
            check(&name, heard(0, f, ear), db(g * both.power().sqrt()), 0.05);
            let dry = db(head_gain * head[ch].power().sqrt());
            check(&format!("{name}, no room"), heard(2, f, ear), dry, 0.05);
            if place != SideLeft && place != SideRight {
                check(&format!("{name}, 5.1"), heard(6, f, ear), dry, 0.05);
            }
        }
    }
    // A 5.1 film stays 5.1: nothing is made up for the channels it doesn't have.
    for (from, to) in [(RearLeft, SideLeft), (RearRight, SideRight)] {
        let f = TONES[Place::ALL.iter().position(|p| *p == from).unwrap()];
        let head = response(&made.head, f);
        for (ear, ch) in to.channels().into_iter().enumerate() {
            let alone = db(head_gain * head[ch].power().sqrt());
            check(
                &format!("{to:?} ear {ear}, 5.1 with sides"),
                heard(7, f, ear),
                alone,
                0.05,
            );
        }
    }

    // The LFE channel is 10 dB louder, the same at both ears, positions or not.
    let lfe = db(head_gain * made.bass.1) + 10.0;
    for ear in 0..2 {
        check("LFE", heard(2, LFE_TONE, ear), lfe, 0.05);
        check("LFE in plain stereo", heard(3, LFE_TONE, ear), lfe, 0.05);
    }
    // Without the room's bass, only the head's is left.
    let head = response(&made.head, BASS_TONE)[0];
    let room = response(made.room.as_ref().unwrap(), BASS_TONE)[0].times(0.8);
    let on = db(gain(0.8, 0.25, true) * (head + room).power().sqrt());
    let off = db(gain(0.8, 0.25, false) * head.power().sqrt());
    check("room bass on", heard(0, BASS_TONE, 0), on, 0.05);
    check("room bass off", heard(1, BASS_TONE, 0), off, 0.1);

    check(
        "plain stereo, front",
        heard(3, TONES[0], 0),
        db(0.8685),
        0.05,
    );
    check(
        "plain stereo, centre",
        heard(3, TONES[2], 1),
        db(0.8685) - 3.01,
        0.05,
    );
    assert!(heard(3, TONES[0], 1) < -60.0, "plain stereo leaks");
    // Turning Surround off doesn't make normal sound louder or quieter: the film
    // is now mixed down by PipeWire, which keeps the front as it is.
    check("front with Surround off", heard(8, TONES[0], 0), 0.0, 0.05);

    // Changing the room may be a moment of silence, but never a louder one.
    let (before, after) = (4, 5);
    let swap = tape.steady_peak(live_until, tape.mark(after) - 1.1);
    let loudest = [before, after].map(|n| tape.peak(tape.mark(n) - 1.1, tape.mark(n) - 0.1));
    let loudest = loudest[0].max(loudest[1]);
    println!("changing the room: peak {swap:.4}, otherwise {loudest:.4}");
    assert!(swap <= loudest * 1.05, "changing the room was louder");

    let wrong = wrong.into_inner();
    assert!(wrong.is_empty(), "wrong: {wrong:?}");

    let clicks = tape.treble_peak(0.2, live_until);
    println!("clicks while comparing: {:.1} dBFS", db(clicks));
    assert!(clicks < 2e-5, "comparing clicks");

    engine.stop_all().unwrap();
    let left = Snapshot::now().unwrap();
    assert!(left.filters().is_empty() && left.film_filters().is_empty());
    let _ = fs::remove_dir_all(std::env::var_os("XDG_RUNTIME_DIR").unwrap());
}
