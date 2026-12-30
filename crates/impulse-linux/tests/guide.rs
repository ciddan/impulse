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
    if !tools_present() || rate() != RATE {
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
    let mut tape = Tape::start(&mut running, &dir, "fake_a");

    let failed = Arc::new(AtomicBool::new(false));
    let fits = [Fit::new(0), Fit::new(8), Fit::new(8).at_height(-30)];
    let start = |tape: &Tape| {
        let tell = failed.clone();
        let audition = Audition::start(move || tell.store(true, Ordering::Relaxed)).unwrap();
        audition.prepare(fits);
        sleep(Duration::from_millis(2500));
        assert_eq!(audition.angle(), None);
        tape.follow(NODE_NAME);
        audition
    };
    let mut audition = start(&tape);
    let circles = fits.map(Fit::circle);
    let mut seen = Vec::new();
    // When the player or the recorder skips, the sound no longer fits the picture,
    // and it stays late until there is another player. Then this head is heard again.
    let mut started = tape.recorded();
    let mut switches = 0;
    for which in 0..fits.len() {
        let mut tries = 0;
        seen.push(loop {
            let before = dot(&audition, &tape);
            audition.play(Some(fits[which]));
            switches += 1;
            let part = watch(&audition, &tape);
            // The last of it is still on its way to the tape.
            sleep(Duration::from_millis(100));
            tape.mark_now();
            let end = tape.now();
            let played = tape.played_since(started);
            let late = goes_on(&played, &circles, switches).and_then(|sound| {
                // When the first place that was seen should have been heard.
                let (time, angle) = part.first()?;
                let place = sound as f64 + angle / 360.0 * CIRCLE as f64;
                let ago = (played.len() as f64 - place) / RATE as f64;
                Some((end - ago - time + 3.0).rem_euclid(6.0) - 3.0)
            });
            println!("head {which}: played {late:?} s after the picture");
            // The EQ adds about 15 ms, and at the ear 60 ms either way is allowed.
            if late.is_some_and(|late| (late + 0.015).abs() < 0.05) {
                // Switching didn't bring the dot back to the front.
                let dots: Vec<_> = before.into_iter().chain(part.iter().copied()).collect();
                for d in dots.windows(2) {
                    let step = d[1].1 - d[0].1 - 60.0 * (d[1].0 - d[0].0);
                    let off = (step + 180.0).rem_euclid(360.0) - 180.0;
                    assert!(off.abs() < 10.0, "the dot jumped {off} degrees");
                }
                break part;
            }
            tries += 1;
            assert!(tries < 8, "head {which} never played in time and in one go");
            println!("The sound had a break. Playing head {which} again.");
            drop(audition);
            audition = start(&tape);
            (started, switches) = (tape.recorded(), 0);
            if which > 0 {
                audition.play(Some(fits[which - 1]));
                switches += 1;
                sleep(Duration::from_millis(500));
            }
        });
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
    tape.mark_now();
    let crashed = tape.now();
    sleep(Duration::from_millis(1200));
    assert!(playing_to("fake_a").iter().all(|n| n != NODE_NAME));
    drop(audition);
    let dropped = tape.now();
    loop {
        sleep(Duration::from_millis(600));
        let nodes = Command::new("pw-cli").args(["ls", "Node"]).output();
        if !String::from_utf8_lossy(&nodes.unwrap().stdout).contains(NODE_NAME) {
            break;
        }
        assert!(tape.now() - dropped < 3.0, "the guide is still playing");
    }
    assert!(!failed.load(Ordering::Relaxed));

    let recorded = tape.stop(&mut running);
    assert_eq!(recorded.peak(crashed, crashed + 1.0), 0.0);
    // What is heard fits what the dot's place should sound like.
    for (circle, seen) in circles.iter().zip(&seen) {
        assert!(seen.len() > 70, "{}", seen.len());
        let expected: Vec<f64> = seen
            .iter()
            .map(|(_, angle)| {
                let start = (angle / 360.0 * CIRCLE as f64) as usize;
                let part = circle.iter().cycle().skip(start);
                let part = part.take(RATE as usize / 200);
                // The tape is measured at the left ear.
                part.fold(0.0f32, |m, v| m.max(v[0].abs())) as f64
            })
            .collect();
        let fit = |ms: i32| {
            let heard = seen.iter().map(|(at, _)| {
                let from = at + ms as f64 / 1000.0;
                recorded.peak_from(from, 0.005)
            });
            likeness(&heard.collect::<Vec<_>>(), &expected)
        };
        let late = (-150..=150).max_by(|a, b| fit(*a).total_cmp(&fit(*b)));
        let late = late.unwrap();
        println!("the sound comes {late} ms after the picture: {}", fit(late));
        assert!(fit(late) > 0.9, "{}", fit(late));
        assert!(late.abs() <= 60, "{late} ms");
    }
    let _ = std::fs::remove_dir_all(std::env::var_os("XDG_RUNTIME_DIR").unwrap());
}

/// The time, and where the dot is.
fn dot(audition: &Audition, tape: &Tape) -> Option<(f64, f64)> {
    let time = tape.now();
    let angle = audition.angle()?;
    // Not if the computer was busy in between. At 0 the dot waits in front until the
    // sound gets there.
    (angle > 0.0 && tape.now() - time < 0.01).then_some((time, angle))
}

/// Follow the dot for two seconds after a switch.
fn watch(audition: &Audition, tape: &Tape) -> Vec<(f64, f64)> {
    let start = tape.now();
    // For a moment the last head is still heard.
    sleep(Duration::from_millis(200));
    let mut seen = Vec::new();
    while tape.now() < start + 2.0 {
        seen.extend(dot(audition, tape));
        sleep(Duration::from_millis(7));
    }
    seen
}

/// Where the sound of these heads starts, if it then goes on without a break. Only
/// the 10 ms in which one fades into the next may be something else.
fn goes_on(played: &[f64], circles: &[Vec<[f32; 2]>], switches: usize) -> Option<usize> {
    let start = played.iter().position(|v| *v != 0.0)?;
    let sound = played[start..].iter().enumerate();
    let other = sound.filter(|(n, v)| {
        let mut heads = circles.iter().map(|c| c[n % CIRCLE][0] as f64);
        !heads.any(|h| (h - **v).abs() < 1e-5)
    });
    (other.count() <= switches * RATE as usize / 100).then_some(start)
}

/// 1 if the two go up and down together, 0 if they have nothing to do with each other.
fn likeness(a: &[f64], b: &[f64]) -> f64 {
    let mean = |x: &[f64]| x.iter().sum::<f64>() / x.len() as f64;
    let (ma, mb) = (mean(a), mean(b));
    let both: f64 = a.iter().zip(b).map(|(a, b)| (a - ma) * (b - mb)).sum();
    let spread = |x: &[f64], m: f64| x.iter().map(|v| (v - m).powi(2)).sum::<f64>();
    both / (spread(a, ma) * spread(b, mb)).sqrt()
}
