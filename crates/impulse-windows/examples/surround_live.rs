//! Listens to the surround device as Impulse does, but the headphones only get
//! silence. What they would have played goes to a file.
//!
//! `cargo run --release -p impulse-windows --example surround_live -- <part of the headphones' name> <head's id> <room or -> <amount> <voices> <seconds> <out>`

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use impulse_core::heads::Fit;
use impulse_core::surround::{Amount, Recording};
use impulse_windows::devices::list_render_devices;
use impulse_windows::surround::live::Live;
use impulse_windows::surround::{Listen, Processor, Sound, RATE};

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [to, head, room, amount, voices, seconds, out] = &args[..] else {
        bail!("see the top of this file");
    };
    let devices = list_render_devices()?;
    let find = |name: &str| {
        let found = devices.iter().find(|d| d.name.contains(name));
        found.with_context(|| format!("no device called {name}"))
    };
    let from = find("CABLE Input")?;
    let to = find(to)?;
    let file = Path::new(out).with_extension("head");
    std::fs::write(&file, Fit::find(head).context("no such head")?.recording())?;
    let head = Recording::read(&file)?;
    std::fs::remove_file(&file)?;
    let room = match room.as_str() {
        "-" => None,
        file => Some(Recording::read(Path::new(file))?),
    };
    let sound = Sound {
        amount: Amount {
            room: amount.parse()?,
            voices: voices.parse()?,
            bass: false,
        },
        listen: Listen::Space,
    };
    let processor = Processor::new(&head, room.as_ref(), sound)?;
    let heard = Arc::new(Mutex::new(Vec::with_capacity(60 * RATE as usize)));
    let ears = heard.clone();
    let instead = Box::new(move |sound: &[[f32; 2]]| ears.lock().unwrap().extend_from_slice(sound));
    let (changed, changes) = std::sync::mpsc::channel();
    let live = Live::start(
        from.id.clone(),
        to.id.clone(),
        processor,
        Some(instead),
        move || {
            let _ = changed.send(());
        },
    )?;
    println!("listening to {}, playing silence on {}", from.name, to.name);
    for second in 0..seconds.parse()? {
        std::thread::sleep(Duration::from_secs(1));
        while changes.try_recv().is_ok() {
            println!("{second} s: {:?}", live.playing());
        }
        if second % 5 == 4 {
            let (gaps, step) = live.health();
            println!("{second} s: {gaps} gaps, {step:.0} ppm");
        }
    }
    drop(live);
    let mut wav = hound::WavWriter::create(
        out,
        hound::WavSpec {
            channels: 2,
            sample_rate: RATE,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )?;
    for v in heard.lock().unwrap().iter().flatten() {
        wav.write_sample(*v)?;
    }
    Ok(wav.finalize()?)
}
