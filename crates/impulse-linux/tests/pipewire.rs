//! Runs the real filter in a private PipeWire with made-up outputs, and measures
//! what comes out. Nothing is audible and the user's own audio isn't involved.
#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::f64::consts::TAU;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use impulse_linux::engine::{Engine, Runner};
use impulse_linux::pipewire::{set_default_output, Snapshot};
use impulse_linux::settings::{Settings, SURROUND_MATCH_DB};

mod common;
use common::*;

const TONES: [u32; 8] = [30, 60, 110, 200, 370, 700, 1300, 1900];
const TONE_LEVEL: f64 = 0.02;
/// How much lower normal audio is while Surround is on.
const MATCH_DB: f64 = SURROUND_MATCH_DB as f64;

fn ir_db(corner: f64, f: f64) -> f64 {
    let a = (-TAU * corner / 48000.0).exp();
    let w = TAU * f / 48000.0;
    let mag = 0.5 * (1.0 - a) / (1.0 - a * w.cos()).hypot(a * w.sin());
    20.0 * mag.log10()
}

/// Level of a tone in dB relative to how it was played, over exactly a second.
fn tone_db(x: &[f64], f: u32) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (n, v) in x.iter().enumerate() {
        let w = TAU * f as f64 * n as f64 / x.len() as f64;
        re += v * w.cos();
        im += v * w.sin();
    }
    20.0 * (2.0 * re.hypot(im) / x.len() as f64 / TONE_LEVEL).log10()
}

/// Loudest sound far above the tones: what a click leaves behind.
fn treble_peak(x: &[f64]) -> f64 {
    let mut y = x.to_vec();
    for _ in 0..10 {
        y = y.windows(2).map(|w| (w[1] - w[0]) / 2.0).collect();
    }
    y.iter().fold(0.0, |m, v| m.max(v.abs()))
}

/// PipeWire resamples a headphone's EQ file when there is none at its rate, which
/// AutoEq only has for 44.1 and 48 kHz. That costs a little accuracy.
fn tolerance_db() -> f64 {
    if [44100, 48000].contains(&rate()) {
        0.03
    } else {
        0.25
    }
}

fn expect(what: &str, second: &[[f64; 2]], wanted: impl Fn(f64) -> f64, right_db: f64) {
    let mut errors = Vec::new();
    for (ch, extra) in [(0, 0.0), (1, right_db)] {
        let x: Vec<f64> = second.iter().map(|s| s[ch]).collect();
        errors.extend(TONES.map(|f| tone_db(&x, f) - wanted(f as f64) - extra));
    }
    let shown: Vec<_> = errors.iter().map(|e| format!("{e:+.2}")).collect();
    println!("{what}: off by {} dB", shown.join(" "));
    assert!(
        errors.iter().all(|e| e.abs() < tolerance_db()),
        "{what} is wrong"
    );
}

#[test]
fn headphone_eq_on_a_private_pipewire() {
    if !tools_present() {
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../target/test-files/linux/pipewire-{}", rate()));
    let mut running = private_pipewire(&dir);
    let dir: PathBuf = dir.canonicalize().unwrap();
    let data = dir.join("data");
    let right = -20.0 * 2f64.log10();

    let tone = dir.join("tone.wav");
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: rate(),
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut wav = hound::WavWriter::create(&tone, spec).unwrap();
    for n in 0..rate() * 40 {
        let v: f64 = TONES
            .iter()
            .map(|f| TONE_LEVEL * (TAU * *f as f64 * n as f64 / rate() as f64).sin())
            .sum();
        for _ in 0..2 {
            wav.write_sample(v as f32).unwrap();
        }
    }
    wav.finalize().unwrap();

    let mut settings = Settings::default();
    add(&mut settings, &data, "fake_a", "first", 300.0);
    add(&mut settings, &data, "fake_a", "second", 3000.0);
    // Unplugged headphones mustn't get in the way.
    add(&mut settings, &data, "not_connected", "third", 1000.0);
    let mut engine = Engine::new(data.clone(), Runner::Children(HashMap::new()));
    engine.apply(&settings).unwrap();

    let recording = dir.join("out.wav");
    running.start(
        "pw-cat",
        &["--playback", tone.to_str().unwrap()],
        &dir.join("play.log"),
    );
    sleep(Duration::from_millis(600));
    let rate_arg = rate().to_string();
    let record = |name: &str| {
        vec![
            "--record",
            "--target",
            "0",
            "--rate",
            &rate_arg,
            "--channels",
            "2",
            "--format",
            "f32",
        ]
        .into_iter()
        .map(String::from)
        .chain([dir.join(name).to_str().unwrap().to_string()])
        .collect::<Vec<_>>()
    };
    let args = record("out.wav");
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    running.start("pw-cat", &args, &dir.join("record.log"));
    sleep(Duration::from_millis(500));
    for ch in ["FL", "FR"] {
        let ok = Command::new("pw-link")
            .args([format!("fake_a:monitor_{ch}"), format!("pw-cat:input_{ch}")])
            .status()
            .unwrap();
        assert!(ok.success(), "couldn't listen to the fake output");
    }

    // The recording runs on; each step gets 1.7 s and is measured in its last second.
    let started = Instant::now();
    let mut marks = Vec::new();
    let mut step = |engine: &mut Engine, s: &Settings| {
        engine.apply(s).unwrap();
        sleep(Duration::from_millis(1700));
        marks.push(started.elapsed().as_secs_f64());
    };
    step(&mut engine, &settings);
    let filters = Snapshot::now().unwrap().filters();
    assert_eq!(filters.len(), 2);
    let playing: Vec<_> = filters
        .iter()
        .flat_map(|f| Snapshot::now().unwrap().playing_through(f))
        .collect();
    assert_eq!(playing.len(), 1, "{playing:?}");
    assert_eq!(playing[0].channels, 2);

    let first = settings.on_device("fake_a").next().unwrap().key();
    settings.active.insert("fake_a".into(), first);
    step(&mut engine, &settings);
    settings
        .active_on_mut("fake_a")
        .unwrap()
        .profile
        .0
        .bass_gain_db = 6.0;
    step(&mut engine, &settings);
    // A slider being dragged.
    for gain in [5.0, 3.0, 0.0, -4.0, -8.0] {
        settings
            .active_on_mut("fake_a")
            .unwrap()
            .profile
            .0
            .bass_gain_db = gain;
        engine.apply(&settings).unwrap();
    }
    step(&mut engine, &settings);
    settings.enabled = false;
    step(&mut engine, &settings);
    settings.enabled = true;
    settings.headroom_db = -10.0;
    step(&mut engine, &settings);
    settings.surround = true;
    step(&mut engine, &settings);
    // Also with the EQ off.
    settings.enabled = false;
    step(&mut engine, &settings);
    settings.enabled = true;
    step(&mut engine, &settings);
    let same = Snapshot::now().unwrap().filters();
    assert_eq!(filters, same, "live changes must not restart the filter");
    let live_until = started.elapsed().as_secs_f64();
    // Adding headphones needs a new filter.
    add(&mut settings, &data, "fake_a", "fourth", 800.0);
    step(&mut engine, &settings);
    assert_eq!(Snapshot::now().unwrap().filters().len(), 2);
    let total = started.elapsed().as_secs_f64();
    let pid = running.0.last().unwrap().id().to_string();
    Command::new("kill").args(["-INT", &pid]).status().unwrap();
    running.0.last_mut().unwrap().wait().unwrap();

    let mut wav = hound::WavReader::open(&recording).unwrap();
    let samples: Vec<f64> = wav.samples::<f32>().map(|s| s.unwrap() as f64).collect();
    let frames: Vec<[f64; 2]> = samples.chunks(2).map(|c| [c[0], c[1]]).collect();
    // Line the recording's end up with the clock.
    let at = |t: f64| (frames.len() as f64 - (total - t) * rate() as f64) as usize;
    let second = |i: usize| {
        let end = at(marks[i]) - rate() as usize / 10;
        &frames[end - rate() as usize..end]
    };

    let shelf = |gain: f32, f: f64| {
        impulse_core::gain::LowShelf::like_eapo(gain, 100.0).response_db(f as f32) as f64
    };
    expect(
        "second headphones",
        second(0),
        |f| ir_db(3000.0, f) - 3.0,
        right,
    );
    expect(
        "first headphones",
        second(1),
        |f| ir_db(300.0, f) - 3.0,
        right,
    );
    expect(
        "bass up",
        second(2),
        |f| ir_db(300.0, f) - 9.0 + shelf(6.0, f),
        right,
    );
    expect(
        "bass down",
        second(3),
        |f| ir_db(300.0, f) - 3.0 + shelf(-8.0, f),
        right,
    );
    let off: Vec<f64> = second(4).iter().map(|s| s[0]).collect();
    let level = tone_db(&off, 1300);
    expect("off", second(4), |_| level, 0.0);
    assert!(level < -3.0, "off must not be louder than headroom allows");
    expect(
        "more headroom",
        second(5),
        |f| ir_db(300.0, f) - 10.0 + shelf(-8.0, f),
        right,
    );
    expect(
        "surround on",
        second(6),
        |f| ir_db(300.0, f) - 10.0 + shelf(-8.0, f) + MATCH_DB,
        right,
    );
    let quiet: Vec<f64> = second(7).iter().map(|s| s[0]).collect();
    let quiet = tone_db(&quiet, 1300);
    expect("surround on, EQ off", second(7), |_| quiet, 0.0);
    // Headroom went from 3 to 10 dB since the EQ was last off.
    assert!((quiet - (level - 7.0 + MATCH_DB)).abs() < tolerance_db());
    expect(
        "added headphones",
        second(9),
        |f| ir_db(800.0, f) - 10.0 + MATCH_DB,
        right,
    );

    let left: Vec<f64> = frames.iter().map(|s| s[0]).collect();
    let steady = second(1).iter().map(|s| s[0]).collect::<Vec<_>>();
    let steady = treble_peak(&steady);
    let live = treble_peak(&left[at(0.2)..at(live_until)]);
    println!(
        "clicks: {:.1} dBFS while changing, {:.1} dBFS while not",
        20.0 * live.log10(),
        20.0 * steady.log10()
    );
    assert!(live < 1e-5, "live changes click");
    // While the filter is replaced, sound may drop out but never get louder.
    let loudest = |x: &[f64]| x.iter().fold(0.0f64, |m, v| m.max(v.abs()));
    let swap = loudest(&left[at(live_until)..at(marks[9])]);
    let after = loudest(&second(9).iter().map(|s| s[0]).collect::<Vec<_>>());
    let before = loudest(&second(8).iter().map(|s| s[0]).collect::<Vec<_>>());
    println!("replacing the filter: peak {swap:.4}, before {before:.4}, after {after:.4}");
    assert!(
        swap <= before.max(after) * 1.05,
        "replacing the filter was louder"
    );

    // An app that picks the output itself goes through the filter all the same.
    running.start(
        "pw-cat",
        &["--playback", "--target", "fake_a", tone.to_str().unwrap()],
        &dir.join("direct.log"),
    );
    sleep(Duration::from_millis(700));
    let snapshot = Snapshot::now().unwrap();
    let playing: usize = snapshot
        .filters()
        .iter()
        .map(|f| snapshot.playing_through(f).len())
        .sum();
    assert_eq!(playing, 2, "sound went past the filter");

    // Plugging an output in connects the filter that was waiting for it.
    let connected = |s: &Snapshot| s.filters().iter().filter(|f| s.filter_connected(f)).count();
    assert_eq!(connected(&snapshot), 1);
    let made = Command::new("pw-cli")
        .args([
            "create-node",
            "adapter",
            "{ factory.name = support.null-audio-sink node.name = not_connected \
             media.class = Audio/Sink object.linger = true audio.position = [ FL FR ] }",
        ])
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(made.success());
    sleep(Duration::from_millis(700));
    assert_eq!(connected(&Snapshot::now().unwrap()), 2);

    // An output without headphones is left alone, and can be switched to.
    let b = Snapshot::now()
        .unwrap()
        .outputs()
        .into_iter()
        .find(|o| o.name == "fake_b")
        .unwrap();
    set_default_output(&b).unwrap();
    sleep(Duration::from_millis(500));
    let snapshot = Snapshot::now().unwrap();
    assert_eq!(snapshot.default_output(), Some("fake_b"));
    // Only the app that picked the first output itself stays there.
    let playing: usize = snapshot
        .filters()
        .iter()
        .map(|f| snapshot.playing_through(f).len())
        .sum();
    assert_eq!(playing, 1);

    engine.stop_all().unwrap();
    sleep(Duration::from_millis(300));
    assert!(Snapshot::now().unwrap().filters().is_empty());
    let _ = fs::remove_dir_all(std::env::var_os("XDG_RUNTIME_DIR").unwrap());
}
