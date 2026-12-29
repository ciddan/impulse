//! A private PipeWire with made-up outputs, shared by the tests that need one.
#![allow(dead_code)]

use std::f64::consts::TAU;
use std::fs;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::Duration;

use impulse_core::state::AssignedProfile;
use impulse_linux::guard;
use impulse_linux::pipewire::Snapshot;
use impulse_linux::settings::{profile_dir, Headphones, Profile, Settings};

/// The rate PipeWire runs at. Set IMPULSE_TEST_RATE to try another.
pub fn rate() -> u32 {
    std::env::var("IMPULSE_TEST_RATE").map_or(48000, |r| r.parse().unwrap())
}

pub fn tools_present() -> bool {
    for tool in [
        "pipewire",
        "wireplumber",
        "pw-dump",
        "pw-cli",
        "pw-cat",
        "wpctl",
    ] {
        if Command::new(tool)
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_err()
        {
            eprintln!("skipped: {tool} isn't installed");
            return false;
        }
    }
    true
}

/// Processes that end with the test.
pub struct Running(pub Vec<Child>);

impl Running {
    pub fn start(&mut self, program: &str, args: &[&str], log: &Path) {
        let log = fs::File::create(log).unwrap();
        self.0.push(
            Command::new(program)
                .args(args)
                .stdout(log.try_clone().unwrap())
                .stderr(log)
                .spawn()
                .unwrap(),
        );
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        for c in self.0.iter_mut().rev() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

pub fn private_pipewire(dir: &Path) -> Running {
    let _ = fs::remove_dir_all(dir);
    for d in [
        "config/pipewire/pipewire.conf.d",
        "config/wireplumber/wireplumber.conf.d",
        "state",
    ] {
        fs::create_dir_all(dir.join(d)).unwrap();
    }
    // Sockets need a short path that only the user can open.
    let rt = std::env::temp_dir().join(format!("impulse-test-{}", std::process::id()));
    fs::create_dir_all(&rt).unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&rt, fs::Permissions::from_mode(0o700)).unwrap();

    let sink = |name: &str, priority: u32| {
        format!(
            "{{ factory = adapter args = {{ factory.name = support.null-audio-sink node.name = {name} \
             media.class = Audio/Sink object.linger = true audio.position = [ FL FR ] \
             priority.session = {priority} }} }}"
        )
    };
    fs::write(
        dir.join("config/pipewire/pipewire.conf.d/fake.conf"),
        format!(
            "context.properties = {{ default.clock.rate = {} }}\ncontext.objects = [ {} {} ]",
            rate(),
            sink("fake_a", 1000),
            sink("fake_b", 500)
        ),
    )
    .unwrap();
    fs::write(
        dir.join("config/wireplumber/wireplumber.conf.d/no-hardware.conf"),
        "wireplumber.profiles = { main = { monitor.alsa = disabled monitor.alsa-midi = disabled \
         monitor.bluez = disabled monitor.bluez-midi = disabled monitor.v4l2 = disabled \
         monitor.libcamera = disabled support.reserve-device = disabled } }",
    )
    .unwrap();

    assert!(guard::install(&dir.join("share"), &dir.join("config")).unwrap());
    assert!(!guard::install(&dir.join("share"), &dir.join("config")).unwrap());

    std::env::set_var("XDG_DATA_HOME", dir.join("share"));
    std::env::set_var("XDG_RUNTIME_DIR", &rt);
    std::env::set_var("PIPEWIRE_RUNTIME_DIR", &rt);
    std::env::set_var("PIPEWIRE_REMOTE", "pipewire-0");
    std::env::set_var("XDG_CONFIG_HOME", dir.join("config"));
    std::env::set_var("XDG_STATE_HOME", dir.join("state"));
    std::env::remove_var("DBUS_SESSION_BUS_ADDRESS");

    let mut running = Running(Vec::new());
    running.start("pipewire", &[], &dir.join("pipewire.log"));
    sleep(Duration::from_millis(700));
    running.start("wireplumber", &[], &dir.join("wireplumber.log"));
    sleep(Duration::from_millis(1500));
    let outputs: Vec<_> = Snapshot::now()
        .unwrap()
        .outputs()
        .into_iter()
        .map(|o| o.name)
        .collect();
    assert_eq!(
        outputs,
        ["fake_a", "fake_b"],
        "a real output is visible: stopping"
    );
    running
}

/// One-pole lowpass at `corner` Hz, halved: a stand-in for a headphone's EQ.
pub fn write_ir(file: &Path, rate: u32, corner: f64) {
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut wav = hound::WavWriter::create(file, spec).unwrap();
    let a = (-TAU * corner / rate as f64).exp();
    for n in 0..4096 {
        let v = (0.5 * (1.0 - a) * a.powi(n)) as f32;
        wav.write_sample(v).unwrap();
        // The right ear gets half as much, to catch swapped or merged sides.
        wav.write_sample(v * 0.5).unwrap();
    }
    wav.finalize().unwrap();
}

pub fn add(settings: &mut Settings, data: &Path, device: &str, name: &str, corner: f64) {
    let mut profile = AssignedProfile::new("test", "over-ear", name);
    profile.bass_fc = 100.0;
    let h = Headphones {
        profile: Profile(profile),
        device: device.into(),
        device_name: device.into(),
        trim_db: 0.0,
    };
    let dir = profile_dir(data, &h);
    fs::create_dir_all(&dir).unwrap();
    for rate in [44100, 48000] {
        write_ir(&dir.join(format!("minphase_{rate}.wav")), rate, corner);
    }
    settings.add(h);
}
