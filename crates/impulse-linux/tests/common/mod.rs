//! A private PipeWire with made-up outputs, shared by the tests that need one.
#![allow(dead_code)]

use std::f64::consts::TAU;
use std::fs;
use std::panic::{catch_unwind, panic_any, resume_unwind};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use impulse_core::state::AssignedProfile;
use impulse_core::surround::{write_ears, CHANNELS};
use impulse_linux::guard::Places;
use impulse_linux::pipewire::Snapshot;
use impulse_linux::settings::{profile_dir, Headphones, Profile, Settings, DEFAULT_HEAD};
use impulse_linux::spaces::recording_file;

/// The rate PipeWire runs at. Set IMPULSE_TEST_RATE to try another.
pub fn rate() -> u32 {
    std::env::var("IMPULSE_TEST_RATE").map_or(48000, |r| r.parse().unwrap())
}

/// PipeWire resamples a headphone's EQ file when there is none at its rate, which
/// AutoEq only has for 44.1 and 48 kHz. That costs a little accuracy.
pub fn tolerance_db() -> f64 {
    if [44100, 48000].contains(&rate()) {
        0.03
    } else {
        0.25
    }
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

/// What a test panics with when the sound it recorded has a gap.
struct Gap;

/// Run a test again when the sound had a gap, which happens when the computer is
/// too busy to keep up, as in CI. If every try has one, it's not the computer.
pub fn despite_gaps(test: fn()) {
    for tries_left in (0..3).rev() {
        match catch_unwind(test) {
            Ok(()) => return,
            Err(e) if e.is::<Gap>() && tries_left > 0 => {
                println!("The sound had a gap. Trying again.");
            }
            Err(e) if e.is::<Gap>() => panic!("the sound had a gap every time"),
            Err(e) => resume_unwind(e),
        }
    }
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

    let guard = Places {
        package: dir.join("no-package"),
        data: dir.join("share"),
        config: dir.join("config"),
    };
    assert!(guard.install().unwrap());
    assert!(!guard.install().unwrap());

    std::env::set_var("XDG_DATA_HOME", dir.join("share"));
    std::env::set_var("XDG_RUNTIME_DIR", &rt);
    std::env::set_var("PIPEWIRE_RUNTIME_DIR", &rt);
    std::env::set_var("PIPEWIRE_REMOTE", "pipewire-0");
    std::env::set_var("XDG_CONFIG_HOME", dir.join("config"));
    std::env::set_var("XDG_STATE_HOME", dir.join("state"));
    std::env::remove_var("DBUS_SESSION_BUS_ADDRESS");

    let mut running = Running(Vec::new());
    log_in(&mut running, dir);
    running
}

/// Start PipeWire and WirePlumber, as happens at login.
pub fn log_in(running: &mut Running, dir: &Path) {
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

/// A recording of a head or a room, as if it had been downloaded.
pub fn add_recording(data: &Path, name: &str, ears: &Vec<Vec<f64>>) {
    let file = recording_file(data, name);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    write_ears(&file, 48000, ears).unwrap();
}

/// The head everyone starts with: the same click at every ear.
pub fn add_default_head(data: &Path) {
    let click = (0..500).map(|n| if n == 60 { 1.0 } else { 0.0 }).collect();
    add_recording(data, DEFAULT_HEAD, &vec![click; CHANNELS]);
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

/// What `write_ir` does to a tone.
pub fn ir_db(corner: f64, f: f64) -> f64 {
    let a = (-TAU * corner / 48000.0).exp();
    let w = TAU * f / 48000.0;
    let mag = 0.5 * (1.0 - a) / (1.0 - a * w.cos()).hypot(a * w.sin());
    20.0 * mag.log10()
}

/// Loudest sound far above the tones: what a click leaves behind.
pub fn treble_peak(x: &[f64]) -> f64 {
    let mut y = x.to_vec();
    for _ in 0..10 {
        y = y.windows(2).map(|w| (w[1] - w[0]) / 2.0).collect();
    }
    y.iter().fold(0.0, |m, v| m.max(v.abs()))
}

/// How loud a tone is, over exactly a second.
pub fn tone(x: &[f64], f: u32) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (n, v) in x.iter().enumerate() {
        let w = TAU * f as f64 * n as f64 / x.len() as f64;
        re += v * w.cos();
        im += v * w.sin();
    }
    2.0 * re.hypot(im) / x.len() as f64
}

/// Records what reaches an output while a test changes things.
pub struct Tape {
    file: PathBuf,
    started: Instant,
    pid: u32,
    marks: Vec<f64>,
}

impl Tape {
    pub fn start(running: &mut Running, dir: &Path, output: &str) -> Self {
        let file = dir.join("out.wav");
        let rate = rate().to_string();
        let args = [
            "--record",
            "--target",
            "0",
            "--rate",
            &rate,
            "--channels",
            "2",
            "--format",
            "f32",
            "-P",
            "{ node.name = tape }",
            file.to_str().unwrap(),
        ];
        running.start("pw-cat", &args, &dir.join("record.log"));
        let pid = running.0.last().unwrap().id();
        sleep(Duration::from_millis(500));
        for ch in ["FL", "FR"] {
            let ok = Command::new("pw-link")
                .args([format!("{output}:monitor_{ch}"), format!("tape:input_{ch}")])
                .status()
                .unwrap();
            assert!(ok.success(), "couldn't listen to the fake output");
        }
        Self {
            file,
            started: Instant::now(),
            pid,
            marks: Vec::new(),
        }
    }

    pub fn now(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    /// Give the last change 1.7 s. Its last second is measured afterwards.
    pub fn mark(&mut self) {
        sleep(Duration::from_millis(1700));
        self.marks.push(self.now());
    }

    pub fn stop(self, running: &mut Running) -> Recorded {
        let total = self.now();
        let pid = self.pid.to_string();
        Command::new("kill").args(["-INT", &pid]).status().unwrap();
        let mut children = running.0.iter_mut();
        let child = children.find(|c| c.id() == self.pid).unwrap();
        child.wait().unwrap();
        let mut wav = hound::WavReader::open(&self.file).unwrap();
        let samples: Vec<f64> = wav.samples::<f32>().map(|s| s.unwrap() as f64).collect();
        Recorded {
            frames: samples.as_chunks::<2>().0.to_vec(),
            total,
            marks: self.marks,
        }
    }
}

pub struct Recorded {
    frames: Vec<[f64; 2]>,
    total: f64,
    marks: Vec<f64>,
}

impl Recorded {
    /// The recording's end lines up with the clock.
    fn at(&self, t: f64) -> usize {
        (self.frames.len() as f64 - (self.total - t) * rate() as f64) as usize
    }

    /// The last second before a mark. The tones in it have to be multiples of
    /// 10 Hz, so that they repeat every tenth of a second. After a gap they don't.
    pub fn second(&self, mark: usize) -> &[[f64; 2]] {
        let tenth = rate() as usize / 10;
        let end = self.at(self.marks[mark]) - tenth;
        let second = &self.frames[end - rate() as usize..end];
        let peak = second.iter().fold(0.0f64, |m, s| m.max(s[0].abs()));
        let repeats = |(a, b): (&[f64; 2], &[f64; 2])| (a[0] - b[0]).abs() <= peak * 1e-3;
        if !second.iter().zip(&second[tenth..]).all(repeats) {
            panic_any(Gap);
        }
        second
    }

    pub fn mark(&self, n: usize) -> f64 {
        self.marks[n]
    }

    fn left(&self, from: f64, to: f64) -> Vec<f64> {
        let part = &self.frames[self.at(from)..self.at(to)];
        part.iter().map(|s| s[0]).collect()
    }

    pub fn peak(&self, from: f64, to: f64) -> f64 {
        let left = self.left(from, to);
        left.iter().fold(0.0, |m, v| m.max(v.abs()))
    }

    /// What a click leaves behind, in a part that has sound all the time. A gap
    /// clicks too, and is completely silent.
    pub fn treble_peak(&self, from: f64, to: f64) -> f64 {
        let left = self.left(from, to);
        if left.windows(64).any(|w| w.iter().all(|v| *v == 0.0)) {
            panic_any(Gap);
        }
        treble_peak(&left)
    }
}

/// Something to play that nobody can hear.
pub fn write_silence(dir: &Path) -> PathBuf {
    let file = dir.join("silence.wav");
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut wav = hound::WavWriter::create(&file, spec).unwrap();
    for _ in 0..48000 * 2 * 40 {
        wav.write_sample(0i16).unwrap();
    }
    wav.finalize().unwrap();
    file
}

/// The nodes connected to an output.
pub fn playing_to(output: &str) -> Vec<String> {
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
}

/// The outputs that stay silent without their filter.
pub fn guarded() -> Vec<String> {
    let snapshot = Snapshot::now().unwrap();
    snapshot.guarded().into_iter().map(Into::into).collect()
}
