//! What happens to the sound between logging in and Impulse having set it up, in
//! a private PipeWire.
#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::thread::sleep;
use std::time::Duration;

use impulse_linux::engine::{Engine, Runner};
use impulse_linux::login::set_up_sound;
use impulse_linux::settings::Settings;

mod common;
use common::*;

#[test]
fn nothing_is_loud_after_logging_in() {
    if !tools_present() {
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-files/linux/login");
    let mut running = private_pipewire(&dir);
    let dir = dir.canonicalize().unwrap();
    let data = dir.join("data");
    add_default_head(&data);
    let mut settings = Settings {
        surround: true,
        ..Settings::default()
    };
    add(&mut settings, &data, "fake_a", "first", 300.0);
    settings.save(&data).unwrap();
    let engine = || Engine::new(data.clone(), Runner::Children(HashMap::new()));
    let silence = write_silence(&dir);
    let patience = Duration::from_secs(5);

    let mut first = engine();
    set_up_sound(&data, &mut first, patience).unwrap();
    assert_eq!(guarded(), ["fake_a"]);

    // Everything stops, and only PipeWire comes back by itself.
    drop(first);
    drop(running);
    running = Running(Vec::new());
    log_in(&mut running, &dir);
    assert_eq!(guarded(), ["fake_a"]);
    let play = ["--playback", silence.to_str().unwrap()];
    running.start("pw-cat", &play, &dir.join("play.log"));
    sleep(Duration::from_millis(700));
    assert!(playing_to("fake_a").is_empty(), "sound went past the guard");

    let mut second = engine();
    set_up_sound(&data, &mut second, patience).unwrap();
    sleep(Duration::from_millis(500));
    let from = playing_to("fake_a");
    assert!(
        from.len() == 1 && from[0].starts_with("impulse_eq_"),
        "{from:?}"
    );

    // With Surround off there is nothing to protect from after logging in.
    settings.surround = false;
    settings.save(&data).unwrap();
    set_up_sound(&data, &mut second, patience).unwrap();
    // Killing WirePlumber while it writes this down would be unfair.
    sleep(Duration::from_millis(500));
    drop(second);
    drop(running);
    running = Running(Vec::new());
    log_in(&mut running, &dir);
    running.start("pw-cat", &play, &dir.join("play.log"));
    sleep(Duration::from_millis(700));
    assert!(guarded().is_empty());
    assert_eq!(playing_to("fake_a"), ["pw-cat"]);
    let _ = fs::remove_dir_all(std::env::var_os("XDG_RUNTIME_DIR").unwrap());
}
