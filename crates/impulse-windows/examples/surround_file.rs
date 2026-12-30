//! Turns a 5.1 or 7.1 WAV file at 48 kHz into sound for headphones, and says how
//! much work it was. Plays nothing.
//!
//! `cargo run --release -p impulse-windows --example surround_file -- <film> <head or its id> <room or -> <amount> <voices> <out> [stereo]`

use std::path::Path;
use std::time::Instant;

use anyhow::{bail, Context, Result};
use impulse_core::heads::Fit;
use impulse_core::surround::{Amount, Recording};
use impulse_windows::surround::{Limiter, Listen, Processor, Sound, BLOCK, CHANNELS, RATE};

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let (args, listen) = match &args[..] {
        [args @ .., last] if last == "stereo" => (args, Listen::PlainStereo),
        args => (args, Listen::Space),
    };
    let [film, head, room, amount, voices, out] = args else {
        bail!("give a film, a head, a room or -, how much of it, how much for voices, and a file to write");
    };
    let mut wav = hound::WavReader::open(film)?;
    let spec = wav.spec();
    let channels = spec.channels as usize;
    if spec.sample_rate != RATE || !(channels == 6 || channels == CHANNELS) {
        bail!("the film has to be 5.1 or 7.1 at {RATE} Hz");
    }
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => wav.samples().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = 0.5f32.powi(spec.bits_per_sample as i32 - 1);
            let all = wav.samples::<i32>();
            all.map(|v| v.map(|v| v as f32 * scale))
                .collect::<Result<_, _>>()?
        }
    };

    let head = match Fit::find(head) {
        Some(fit) => {
            let file = Path::new(out).with_extension("head");
            std::fs::write(&file, fit.recording())?;
            let read = Recording::read(&file);
            std::fs::remove_file(&file)?;
            read
        }
        None => Recording::read(Path::new(head)),
    }
    .context("the head")?;
    let room = match room.as_str() {
        "-" => None,
        file => Some(Recording::read(Path::new(file)).context("the room")?),
    };
    let amount = Amount {
        room: amount.parse()?,
        voices: voices.parse()?,
        bass: false,
    };
    let start = Instant::now();
    let mut processor = Processor::new(&head, room.as_ref(), Sound { amount, listen })?;
    println!("getting ready: {:.0?}", start.elapsed());

    let mut limiter = Limiter::new(RATE);
    let mut writer = hound::WavWriter::create(
        out,
        hound::WavSpec {
            channels: 2,
            sample_rate: RATE,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )?;
    let (mut times, mut loudest, mut before) = (Vec::new(), 0f32, Vec::new());
    for block in samples.chunks(BLOCK * channels) {
        let mut film = [[0.0; CHANNELS]; BLOCK];
        for (to, from) in film.iter_mut().zip(block.chunks_exact(channels)) {
            // The surrounds of 5.1 are at the sides.
            for (n, v) in from.iter().enumerate() {
                to[if channels == 6 && n > 3 { n + 2 } else { n }] = *v;
            }
        }
        let mut ears = [[0.0; 2]; BLOCK];
        let start = Instant::now();
        processor.process(&film, &mut ears);
        let mut limited = ears;
        let loud = ears.map(|[left, right]| left.abs().max(right.abs()));
        limiter.process(&mut limited, &loud);
        times.push(start.elapsed().as_secs_f64() * 1000.0);
        before.push(ears.iter().flatten().fold(0f32, |m, v| m.max(v.abs())));
        for v in limited.iter().flatten() {
            loudest = loudest.max(v.abs());
            writer.write_sample(*v)?;
        }
    }
    writer.finalize()?;
    times.sort_by(f64::total_cmp);
    let block = BLOCK as f64 / RATE as f64 * 1000.0;
    println!(
        "a block of {block} ms takes {:.3} ms, at worst {:.3} ms: {:.1} % of one core",
        times[times.len() / 2],
        times[times.len() - 1],
        times.iter().sum::<f64>() / times.len() as f64 / block * 100.0
    );
    let over = before.iter().filter(|v| **v > 0.944).count();
    let peak = before.iter().fold(0f32, |m, v| m.max(*v));
    println!(
        "loudest: {:.2} dB, without the limiter {:.2} dB and over in {:.1} % of the blocks",
        20.0 * loudest.log10(),
        20.0 * peak.log10(),
        over as f64 / before.len() as f64 * 100.0
    );
    Ok(())
}
