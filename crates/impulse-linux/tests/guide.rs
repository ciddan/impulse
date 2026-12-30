//! The guide's sounds, in a private PipeWire: they get the EQ, match the picture,
//! and are never played without the EQ while Surround counts on it.
#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use impulse_linux::audition::{Audition, NODE_NAME};
use impulse_linux::engine::{Engine, Runner};
use impulse_linux::pipewire::Snapshot;
use impulse_linux::settings::Settings;

mod common;
use common::*;

#[test]
fn the_sound_gets_the_eq_and_fits_the_picture() {
    if !tools_present() {
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-files/linux/guide");
    let mut running = private_pipewire(&dir);
    let dir = dir.canonicalize().unwrap();
    let data = dir.join("data");
    add_default_head(&data);
    let mut settings = Settings {
        surround: true,
        ..Settings::default()
    };
    add(&mut settings, &data, "fake_a", "first", 8000.0);
    let mut engine = Engine::new(data.clone(), Runner::Children(HashMap::new()));
    engine.apply(&settings).unwrap();
    let tape = Tape::start(&mut running, &dir, "fake_a");

    let failed = Arc::new(AtomicBool::new(false));
    let tell = failed.clone();
    let audition = Audition::start(move || tell.store(true, Ordering::Relaxed)).unwrap();
    sleep(Duration::from_millis(2500));
    assert_eq!(audition.angle(), None);
    let mut turns = Vec::new();
    for head in [0, 8] {
        audition.play(Some(head));
        let end = tape.now() + 2.0;
        let mut last = None;
        while tape.now() < end {
            let angle = audition.angle();
            // The dot waits in front for the first burst.
            if angle > last && angle > Some(0.0) {
                turns.push(tape.now());
            }
            last = angle;
            sleep(Duration::from_millis(1));
        }
    }
    let snapshot = Snapshot::now().unwrap();
    let filters = snapshot.filters();
    let through: Vec<_> = filters
        .iter()
        .flat_map(|f| snapshot.playing_through(f))
        .map(|s| (s.app, s.channels, s.surround))
        .collect();
    assert_eq!(through, [("Impulse".into(), 2, false)]);

    // Without the EQ there is silence, not a louder sound.
    for name in filters {
        let file = data.join("engine").join(format!("{name}.conf"));
        let args = ["-KILL", "-f", file.to_str().unwrap()];
        Command::new("pkill").args(args).status().unwrap();
    }
    sleep(Duration::from_millis(300));
    let crashed = tape.now();
    sleep(Duration::from_millis(1200));
    assert!(playing_to("fake_a").iter().all(|n| n != NODE_NAME));
    drop(audition);
    sleep(Duration::from_millis(600));
    assert!(!failed.load(Ordering::Relaxed));
    let playing = Command::new("pw-cli")
        .args(["ls", "Node"])
        .output()
        .unwrap();
    assert!(!String::from_utf8_lossy(&playing.stdout).contains(NODE_NAME));

    let recorded = tape.stop(&mut running);
    assert_eq!(recorded.peak(crashed, crashed + 1.0), 0.0);
    assert!(turns.len() > 20, "{}", turns.len());
    // Every burst is heard when the dot gets to its place.
    let mut late: Vec<f64> = Vec::new();
    for turn in turns {
        let window = |ms: i32| {
            let from = turn + ms as f64 / 1000.0;
            recorded.peak(from, from + 0.005)
        };
        let loudest = (-80..80).step_by(5).map(window).fold(0.0, f64::max);
        let start = (-80..80).step_by(5).find(|ms| window(*ms) > 0.3 * loudest);
        assert!(loudest > 0.005, "silent at {turn}");
        late.push(start.unwrap() as f64);
    }
    late.sort_by(f64::total_cmp);
    let middle = late[late.len() / 2];
    eprintln!("the sound comes {middle} ms after the picture");
    assert!(middle.abs() <= 60.0, "{late:?}");
    let _ = std::fs::remove_dir_all(std::env::var_os("XDG_RUNTIME_DIR").unwrap());
}
