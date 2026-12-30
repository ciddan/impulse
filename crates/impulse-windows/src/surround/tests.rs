use super::*;

const WANTED: Amount = Amount {
    room: 0.8,
    voices: 0.25,
    bass: true,
};

/// Different at every ear and place, so nothing can be swapped unnoticed.
pub(super) fn recording(length: usize, seed: u32) -> Recording {
    let mut x = seed;
    let mut noise = || {
        x = x.wrapping_mul(1664525).wrapping_add(1013904223);
        x as f64 / u32::MAX as f64 - 0.5
    };
    let mut ears = |length: usize| -> Ears {
        let fading = |n: usize| 0.2 * (1.0 - n as f64 / length as f64);
        (0..14)
            .map(|_| (0..length).map(|n| noise() * fading(n)).collect())
            .collect()
    };
    Recording {
        rate: RATE,
        head: ears(512),
        room: ears(length),
        bass: (34, 0.4),
    }
}

fn run(processor: &mut Processor, film: &[[f32; CHANNELS]]) -> Vec<[f32; 2]> {
    let mut all = Vec::new();
    for block in film.as_chunks::<BLOCK>().0 {
        let mut out = [[0.0; 2]; BLOCK];
        processor.process(block, &mut out);
        all.extend(out);
    }
    all
}

fn sound(amount: Amount, listen: Listen) -> Sound {
    Sound { amount, listen }
}

fn tone(f: f64, level: f32, channel: usize, blocks: usize) -> Vec<[f32; CHANNELS]> {
    (0..blocks * BLOCK)
        .map(|n| {
            let mut channels = [0.0; CHANNELS];
            let turn = std::f64::consts::TAU * f * n as f64 / RATE as f64;
            channels[channel] = level * turn.sin() as f32;
            channels
        })
        .collect()
}

/// How loud the last `blocks` are at an ear.
fn level(out: &[[f32; 2]], ear: usize, blocks: usize) -> f64 {
    let last = &out[out.len() - blocks * BLOCK..];
    let power: f64 = last.iter().map(|v| (v[ear] as f64).powi(2)).sum();
    (2.0 * power / last.len() as f64).sqrt()
}

/// Every channel through every impulse response, added up one sample at a time.
#[test]
fn it_is_what_the_slow_way_gives() {
    let (head, room) = (recording(1, 1), recording(3000, 2));
    let mut seed = 7u32;
    let film: Vec<[f32; CHANNELS]> = (0..8 * BLOCK)
        .map(|_| {
            [0; CHANNELS].map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                seed as f32 / u32::MAX as f32 - 0.5
            })
        })
        .collect();
    // Windows' order: the fronts, centre, LFE, rears and sides.
    use Place::*;
    let order = [
        Some(FrontLeft),
        Some(FrontRight),
        Some(Centre),
        None,
        Some(RearLeft),
        Some(RearRight),
        Some(SideLeft),
        Some(SideRight),
    ];
    let balance = Balance::new(&head, &room);
    for (listen, amount) in [
        (Listen::Space, WANTED.room),
        (Listen::NoRoom, 0.0),
        (Listen::PlainStereo, 0.0),
    ] {
        let mut processor = Processor::new(&head, Some(&room), sound(WANTED, listen)).unwrap();
        let out = run(&mut processor, &film);
        let gain = 10f64.powf(
            balance.gain_db(Amount {
                room: amount,
                ..WANTED
            }) / 20.0,
        ) * 0.659;
        for at in [0, 33, 34, 479, 480, 700, 2999, 3839] {
            for (ear, got) in out[at].iter().enumerate() {
                let heard = |ir: &[f64], channel: usize| -> f64 {
                    let first = at.min(ir.len() - 1);
                    (0..=first)
                        .map(|k| ir[k] * film[at - k][channel] as f64)
                        .sum()
                };
                let mut wanted = 0.0;
                for (channel, place) in order.iter().enumerate() {
                    let now = film[at][channel] as f64;
                    let half = 0.5f64.sqrt();
                    wanted += match (listen, place) {
                        (Listen::PlainStereo, None) => now * 0.4 * 10f64.sqrt() * 0.659,
                        (Listen::PlainStereo, Some(p)) => {
                            let gain = match (p, ear) {
                                (FrontLeft, 0) | (FrontRight, 1) => 1.0,
                                (Centre, _) => half,
                                (SideLeft | RearLeft, 0) | (SideRight | RearRight, 1) => half,
                                _ => 0.0,
                            };
                            now * gain * 0.8685
                        }
                        (_, None) if at < 34 => 0.0,
                        (_, None) => film[at - 34][channel] as f64 * 0.4 * 10f64.sqrt() * gain,
                        (_, Some(p)) => {
                            let ch = p.channels()[ear];
                            let share = if *p == Centre { WANTED.voices } else { 1.0 };
                            let room = heard(&room.room[ch], channel) * amount * share;
                            (heard(&head.head[ch], channel) + room) * gain
                        }
                    };
                }
                let got = *got as f64;
                assert!(
                    (got - wanted).abs() < 3e-5,
                    "{listen:?} at {at}: {got} {wanted}"
                );
            }
        }
    }
}

#[test]
fn without_its_bass_a_room_keeps_the_rest() {
    // A head that is silent leaves only the room.
    let mut head = recording(1, 1);
    let mut room = recording(1, 2);
    head.head.iter_mut().flatten().for_each(|v| *v *= 1e-9);
    room.room = vec![vec![0.5]; 14];
    let measure = |f: f64, bass: bool| {
        let amount = Amount { bass, ..WANTED };
        let mut processor =
            Processor::new(&head, Some(&room), sound(amount, Listen::Space)).unwrap();
        let film = tone(f, 0.1, 0, 60);
        let gain = processor.to.room as f64;
        level(&run(&mut processor, &film), 0, 30) / gain
    };
    for f in [50.0, 150.0, 1000.0] {
        let passes = measure(f, false) / measure(f, true);
        let wanted = 1.0 / (1.0 + (150.0f64 / f).powi(8)).sqrt();
        assert!((passes - wanted).abs() < 0.01, "{f} Hz: {passes} {wanted}");
    }
}

#[test]
fn a_change_makes_no_click() {
    let (head, room) = (recording(1, 1), recording(3000, 2));
    let mut processor = Processor::new(&head, Some(&room), sound(WANTED, Listen::Space)).unwrap();
    let film = tone(100.0, 0.5, 0, 200);
    let mut out = Vec::new();
    let steps = [
        sound(WANTED, Listen::PlainStereo),
        sound(WANTED, Listen::Space),
        sound(
            Amount {
                bass: false,
                ..WANTED
            },
            Listen::Space,
        ),
        sound(WANTED, Listen::NoRoom),
    ];
    for (n, film) in film.chunks(20 * BLOCK).enumerate() {
        // The second change of each pair comes in the middle of a fade.
        processor.set(steps[n % 4]);
        let (first, rest) = film.split_at(3 * BLOCK);
        out.extend(run(&mut processor, first));
        processor.set(steps[(n + 1) % 4]);
        out.extend(run(&mut processor, rest));
    }
    // A click would bend the wave far more sharply than the tone itself does.
    let bend = |w: &[[f32; 2]]| (w[0][0] - 2.0 * w[1][0] + w[2][0]).abs();
    let settled = 10 * BLOCK;
    let peak = out[settled..].iter().fold(0.0f32, |m, v| m.max(v[0].abs()));
    let sharpest = out[settled..].windows(3).map(bend).fold(0.0, f32::max);
    let of_tone = (std::f32::consts::TAU * 100.0 / RATE as f32).powi(2) * peak;
    assert!(sharpest < 2.0 * of_tone, "{sharpest} {of_tone}");
}

#[test]
fn a_recording_at_another_rate_is_refused() {
    let mut head = recording(1, 1);
    head.rate = 44100;
    assert!(Processor::new(&head, None, sound(WANTED, Listen::Space)).is_err());
}
