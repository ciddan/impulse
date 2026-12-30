//! Plays sound that is far too loud to a made-up output, and checks that it
//! never clips and is otherwise left alone.

use std::collections::HashMap;
use std::f64::consts::TAU;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

use impulse_linux::engine::{Engine, Runner};
use impulse_linux::limiter::CEILING_DB;
use impulse_linux::pipewire::Snapshot;
use impulse_linux::settings::Settings;

mod common;
use common::*;

const EQ_CORNER: f64 = 3000.0;
const DEEP: u32 = 40;
const QUIET: u32 = 1000;
const QUIET_LEVEL: f64 = 0.02;

fn write(dir: &Path, name: &str, secs: u32, sound: impl Fn(u32, f64) -> f64) -> PathBuf {
    let file = dir.join(name);
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: rate(),
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut wav = hound::WavWriter::create(&file, spec).unwrap();
    for n in 0..rate() * secs {
        let v = sound(n, n as f64 / rate() as f64) as f32;
        wav.write_sample(v).unwrap();
        wav.write_sample(v).unwrap();
    }
    wav.finalize().unwrap();
    file
}

fn sine(f: u32, t: f64) -> f64 {
    (TAU * f as f64 * t).sin()
}

/// Noise that is the same every time.
fn noise(n: u32) -> f64 {
    let x = (n as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let x = (x ^ (x >> 31)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    (x >> 40) as f64 / (1u64 << 23) as f64 - 1.0
}

fn db(gain: f64) -> f64 {
    20.0 * gain.log10()
}

#[test]
fn nothing_clips_and_the_rest_is_left_alone() {
    if !tools_present() {
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../target/test-files/linux/limiter-{}", rate()));
    let mut running = private_pipewire(&dir);
    let dir = dir.canonicalize().unwrap();
    let data = dir.join("data");
    let deep = write(&dir, "deep.wav", 20, |_, t| 6.0 * sine(DEEP, t));
    // Explosions of 0.3 s out of nowhere, and then only the quiet tone.
    let bursts = write(&dir, "bursts.wav", 20, |n, t| {
        let loud = t < 3.0 && t % 0.7 < 0.3;
        let explosion = if loud {
            4.0 * sine(31, t) + 6.0 * noise(n)
        } else {
            0.0
        };
        explosion + QUIET_LEVEL * sine(QUIET, t)
    });

    let mut settings = Settings::default();
    assert!(settings.limiter && settings.headroom_db == 0.0);
    add(&mut settings, &data, "fake_a", "first", EQ_CORNER);
    let mut engine = Engine::new(data, Runner::Children(HashMap::new()));
    engine.apply(&settings).unwrap();
    let filters = Snapshot::now().unwrap().filters();

    let play = |running: &mut Running, file: &Path| {
        let args = ["--playback", file.to_str().unwrap()];
        running.start("pw-cat", &args, &dir.join("play.log"));
        let player = running.0.len() - 1;
        sleep(Duration::from_millis(600));
        player
    };
    let player = play(&mut running, &deep);
    let mut tape = Tape::start(&mut running, &dir, "fake_a");
    tape.follow_player();
    for limiter in [true, false, true] {
        settings.limiter = limiter;
        engine.apply(&settings).unwrap();
        tape.measure();
    }
    let live_until = tape.now();
    running.0[player].kill().unwrap();
    sleep(Duration::from_millis(1000));
    let bursts_from = tape.now();
    play(&mut running, &bursts);
    tape.follow_player();
    for _ in 0..3 {
        tape.mark();
    }
    tape.measure();
    let same = Snapshot::now().unwrap().filters();
    assert_eq!(filters, same, "the switch must not restart the filter");
    let tape = tape.stop(&mut running);

    let ceiling = CEILING_DB as f64;
    let heard = |second: usize, f: u32, ear: usize| {
        let x: Vec<f64> = tape.second(second).iter().map(|s| s[ear]).collect();
        db(tone(&x, f))
    };
    let unlimited = db(6.0) + ir_db(EQ_CORNER, DEEP as f64);
    let ears = -db(2.0);
    let steps = [
        (0, ceiling, 0.01),
        (1, unlimited, tolerance_db()),
        (2, ceiling, 0.01),
    ];
    for (n, wanted, tolerance) in steps {
        let level = heard(n, DEEP, 0);
        println!("deep tone, step {n}: {level:+.2} dBFS, wanted {wanted:+.2}");
        assert!((level - wanted).abs() < tolerance);
        assert!((heard(n, DEEP, 1) - level - ears).abs() < 0.01, "it moved");
        let distortion = heard(n, 3 * DEEP, 0) - level;
        println!("  distortion {distortion:.0} dB");
        assert!(distortion < -70.0);
    }
    let clicks = db(tape.treble_peak(0.2, live_until - 0.1));
    println!("clicks while switching: {clicks:.1} dBFS");
    assert!(clicks < -90.0);

    let peak = db(tape.peak(bursts_from, tape.mark(6)));
    println!("explosions: peak {peak:+.3} dBFS, limit {ceiling:+.3}");
    assert!(peak < ceiling + 0.01, "it went over");
    assert!(peak > ceiling - 1.0, "it was turned down too much");
    let quiet = heard(6, QUIET, 0);
    let wanted = db(QUIET_LEVEL) + ir_db(EQ_CORNER, QUIET as f64);
    println!("quiet tone afterwards: {quiet:.2} dBFS, wanted {wanted:.2}");
    assert!((quiet - wanted).abs() < tolerance_db());
}
