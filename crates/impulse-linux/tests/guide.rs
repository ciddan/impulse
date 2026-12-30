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

use impulse_core::heads::{Fit, CIRCLE, RATE};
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
    let fits = [Fit::new(0), Fit::new(8), Fit::new(8).at_height(-30)];
    audition.prepare(fits);
    sleep(Duration::from_millis(2500));
    assert_eq!(audition.angle(), None);
    let mut seen = Vec::new();
    for (which, fit) in fits.into_iter().enumerate() {
        audition.play(Some(fit));
        let end = tape.now() + 2.0;
        let heard = tape.now() + 0.2;
        while tape.now() < end {
            // The dot waits in front until the sound gets there, and after a switch
            // the last one is heard for a moment.
            let angle = audition.angle().filter(|a| *a > 0.0);
            if let Some(angle) = angle.filter(|_| tape.now() > heard) {
                seen.push((tape.now(), which, angle));
            }
            sleep(Duration::from_millis(7));
        }
    }
    // Switching didn't bring the dot back to the front.
    let steps = seen.windows(2).map(|s| s[1].2 - s[0].2);
    assert!(steps.map(|by| by.rem_euclid(360.0)).all(|by| by < 30.0));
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
    assert!(seen.len() > 200, "{}", seen.len());
    // What is heard fits what the dot's place should sound like.
    let circles = fits.map(Fit::circle);
    let expected: Vec<f64> = seen
        .iter()
        .map(|(_, which, angle)| {
            let start = (angle / 360.0 * CIRCLE as f64) as usize;
            let part = circles[*which].iter().cycle().skip(start);
            let part = part.take(RATE as usize / 200);
            // The tape is measured at the left ear.
            part.fold(0.0f32, |m, v| m.max(v[0].abs())) as f64
        })
        .collect();
    let fit = |ms: i32| {
        let heard = seen.iter().map(|(at, ..)| {
            let from = at + ms as f64 / 1000.0;
            recorded.peak(from, from + 0.005)
        });
        likeness(&heard.collect::<Vec<_>>(), &expected)
    };
    let late = (-150..=150).max_by(|a, b| fit(*a).total_cmp(&fit(*b)));
    let late = late.unwrap();
    eprintln!("the sound comes {late} ms after the picture: {}", fit(late));
    assert!(fit(late) > 0.9, "{}", fit(late));
    assert!(late.abs() <= 60, "{late} ms");
    let _ = std::fs::remove_dir_all(std::env::var_os("XDG_RUNTIME_DIR").unwrap());
}

/// 1 if the two go up and down together, 0 if they have nothing to do with each other.
fn likeness(a: &[f64], b: &[f64]) -> f64 {
    let mean = |x: &[f64]| x.iter().sum::<f64>() / x.len() as f64;
    let (ma, mb) = (mean(a), mean(b));
    let both: f64 = a.iter().zip(b).map(|(a, b)| (a - ma) * (b - mb)).sum();
    let spread = |x: &[f64], m: f64| x.iter().map(|v| (v - m).powi(2)).sum::<f64>();
    both / (spread(a, ma) * spread(b, mb)).sqrt()
}
