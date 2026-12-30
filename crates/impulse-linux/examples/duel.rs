//! A blind test in the terminal: which of two heads makes the sound seem lower?
//!
//!     cargo run --release --example duel -- hutubs_pp62 hutubs_pp32
//!
//! A and B swap at random every round. The answers are also written to
//! `target/head-guide/duel.txt`.

use std::io::{Read, Write};
use std::path::Path;
use std::process::Command;

use anyhow::{bail, Context, Result};
use impulse_core::heads::HEADS;
use impulse_linux::audition::Audition;
use relm4::gtk::glib::random_int_range;

const ROUNDS: usize = 8;

fn main() -> Result<()> {
    let names: Vec<String> = std::env::args().skip(1).collect();
    let [one, two] = &names[..] else {
        bail!("Give two heads, such as hutubs_pp62 hutubs_pp32");
    };
    let find = |id: &String| {
        let at = HEADS.iter().position(|h| h.id == id);
        at.with_context(|| format!("There is no head called {id}"))
    };
    let heads = [find(one)?, find(two)?];

    println!("Which one sounds LOWER, closer to the height of your ears?\n");
    println!("  A or B   listen, and switch as often as you like");
    println!("  Enter    the one you hear now is the lower one");
    println!("  Q        stop\n");
    // Keys work right away, without Enter.
    stty(&["-icanon", "-echo", "-isig", "min", "0", "time", "1"])?;
    let result = play(heads);
    stty(&["sane"])?;
    let lower = result?;

    let count = |i: usize| lower.iter().filter(|n| **n == i).count();
    let text = format!(
        "{} rounds. Lower: {one} {} times, {two} {} times.",
        lower.len(),
        count(0),
        count(1)
    );
    println!("\n\n{text}");
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/head-guide");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("duel.txt"), format!("{text}\n{lower:?}\n"))?;
    Ok(())
}

/// Which head was the lower one in each round: the first (0) or the second (1).
fn play(heads: [usize; 2]) -> Result<Vec<usize>> {
    let audition = Audition::start(|| eprintln!("\r\nThe sound stopped."))?;
    let mut lower = Vec::new();
    while lower.len() < ROUNDS {
        let a = random_int_range(0, 2) as usize;
        let mut hearing: Option<usize> = None;
        loop {
            let letter = match hearing {
                Some(0) => "A",
                Some(_) => "B",
                None => "-",
            };
            let place = match audition.angle().filter(|_| hearing.is_some()) {
                Some(d) if !(45.0..315.0).contains(&d) => "in front",
                Some(d) if d < 135.0 => "right",
                Some(d) if d < 225.0 => "behind",
                Some(_) => "left",
                None if hearing.is_some() => "waiting for sound",
                None => "press A or B",
            };
            let round = lower.len() + 1;
            print!("\rRound {round} of {ROUNDS}   {letter}   {place:<18}");
            std::io::stdout().flush()?;

            let mut key = [0];
            if std::io::stdin().read(&mut key)? == 0 {
                continue;
            }
            match (key[0].to_ascii_lowercase(), hearing) {
                (k @ (b'a' | b'b'), _) => {
                    let side = usize::from(k == b'b');
                    hearing = Some(side);
                    audition.play(Some(heads[a ^ side]));
                }
                (b'\n' | b'\r', Some(side)) => {
                    lower.push(a ^ side);
                    audition.play(None);
                    break;
                }
                // Also Ctrl+C.
                (b'q' | 3, _) => return Ok(lower),
                _ => {}
            }
        }
    }
    Ok(lower)
}

fn stty(args: &[&str]) -> Result<()> {
    let ok = Command::new("stty").args(args).status()?.success();
    if !ok {
        bail!("This needs to run in a terminal");
    }
    Ok(())
}
