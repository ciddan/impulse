//! What happens to the sound when a filter crashes, in a private PipeWire.
#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::thread::sleep;
use std::time::Duration;

use impulse_linux::engine::{Engine, Runner};
use impulse_linux::pipewire::Snapshot;
use impulse_linux::settings::Settings;

mod common;
use common::*;

#[test]
fn a_crash_is_silent_while_surround_is_on() {
    if !tools_present() {
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-files/linux/guard");
    let mut running = private_pipewire(&dir);
    let dir = dir.canonicalize().unwrap();
    let data = dir.join("data");
    add_default_head(&data);
    let mut settings = Settings {
        surround: true,
        ..Settings::default()
    };
    add(&mut settings, &data, "fake_a", "first", 300.0);
    let mut engine = Engine::new(data.clone(), Runner::Children(HashMap::new()));
    engine.apply(&settings).unwrap();
    let silence = dir.join("silence.wav");
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut wav = hound::WavWriter::create(&silence, spec).unwrap();
    for _ in 0..48000 * 2 * 40 {
        wav.write_sample(0i16).unwrap();
    }
    wav.finalize().unwrap();
    let file = silence.to_str().unwrap();
    running.start("pw-cat", &["--playback", file], &dir.join("play.log"));
    let args = ["--playback", "--target", "fake_a", file];
    running.start("pw-cat", &args, &dir.join("direct.log"));
    sleep(Duration::from_millis(700));

    // With Surround on, losing the filter means silence, also for an app that
    // picked the output itself. It comes back with the filter.
    let links_to = |output: &str| {
        let out = Command::new("pw-link").arg("-l").output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let mut on_output = false;
        let mut from = Vec::new();
        for line in text.lines() {
            if !line.starts_with(' ') {
                on_output = line.starts_with(&format!("{output}:playback_FL"));
            } else if let (true, Some(source)) = (on_output, line.trim().strip_prefix("|<- ")) {
                from.push(source.split(':').next().unwrap().to_string());
            }
        }
        from
    };
    let snapshot = Snapshot::now().unwrap();
    assert!(snapshot.guard_loaded());
    assert_eq!(snapshot.guarded(), ["fake_a"]);
    let through = |s: &Snapshot| -> usize {
        let count = |f: &String| s.playing_through(f).len();
        s.filters().iter().map(count).sum()
    };
    assert_eq!(through(&snapshot), 2);
    let crash = || {
        for name in Snapshot::now().unwrap().filters() {
            let file = data.join("engine").join(format!("{name}.conf"));
            let args = ["-KILL", "-f", file.to_str().unwrap()];
            Command::new("pkill").args(args).status().unwrap();
        }
        sleep(Duration::from_millis(600));
        assert!(Snapshot::now().unwrap().filters().is_empty());
    };
    crash();
    assert!(links_to("fake_a").is_empty(), "sound went past the guard");
    engine.apply(&settings).unwrap();
    sleep(Duration::from_millis(500));
    assert_eq!(through(&Snapshot::now().unwrap()), 2);

    // With Surround off the output is never silenced.
    settings.surround = false;
    engine.apply(&settings).unwrap();
    assert!(Snapshot::now().unwrap().guarded().is_empty());
    crash();
    assert_eq!(links_to("fake_a").len(), 2, "sound should carry on");

    // Stopping Impulse with Surround on doesn't leave the output silent.
    settings.surround = true;
    engine.apply(&settings).unwrap();
    crash();
    assert!(links_to("fake_a").is_empty());
    engine.stop_all().unwrap();
    sleep(Duration::from_millis(500));
    assert_eq!(links_to("fake_a").len(), 2, "sound should be back");
    let _ = fs::remove_dir_all(std::env::var_os("XDG_RUNTIME_DIR").unwrap());
}
