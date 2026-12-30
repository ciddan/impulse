//! Keeps the sound below the maximum by turning down only the moments that would
//! go over it, both ears alike so nothing moves.
//!
//! ```text
//! l, r ─┬─ delay ─────────────────────────────────── × ─ out
//!       └─ loudest ear ─ hold ─ release ─ 1 / peak ─ smooth ─┘
//! ```
//!
//! The sound is a little behind the gain, so the gain is down before a peak
//! arrives. That works because the hold and the smoothing both span the delay:
//! while a peak passes, every value the smoothing averages has already seen it.

use std::path::{Path, PathBuf};

use anyhow::Result;
use impulse_core::gain::linear;
use serde_json::json;

use crate::filter_chain::Chain;
use crate::gate::{window_files, RATES};

/// The loudest the sound gets. A little below the maximum, because a DAC can go
/// slightly above the samples it is given.
pub const CEILING_DB: f32 = -0.3;
const LOOK_AHEAD_SECS: f64 = 0.005;
/// Longer than half a wave of the deepest bass, or the gain would follow the
/// wave itself and distort it.
const HOLD_SECS: f64 = 0.02;
const RELEASE_DB_PER_SEC: f64 = 40.0;
/// Each doubles how long the release can last: 1.28 s, or 51 dB.
const RELEASE_STAGES: i32 = 6;
const ON: &str = "limit_on:Mult";

/// The smoothing, as impulse responses for each sample rate.
pub fn smoothing_files(dir: &Path) -> Result<Vec<PathBuf>> {
    window_files(dir, "limiter", LOOK_AHEAD_SECS)
}

/// The live value that turns the limiter on or off. Off still delays the sound,
/// so switching is smooth.
pub fn control(on: bool) -> (String, f32) {
    // Off, no peak ever looks too loud.
    (ON.into(), if on { 1.0 / linear(CEILING_DB) } else { 0.0 })
}

/// Limit the nodes `from`, left and right, into two new ones called `into`.
/// `smoothing` is from [`smoothing_files`].
pub fn add(chain: &mut Chain, smoothing: &[PathBuf], from: [&str; 2], into: [&str; 2]) {
    let ears = ["limit_abs_l", "limit_abs_r"];
    for (ear, from) in ears.iter().zip(from) {
        chain.node("abs", ear);
        chain.link(&format!("{from}:Out"), &format!("{ear}:In"));
    }
    let mut peak = max(chain, "limit_peak", ears);
    for (n, secs) in hold_delays().into_iter().enumerate() {
        let late = delay(chain, &format!("limit_hold_delay{n}"), &peak, secs);
        peak = max(chain, &format!("limit_hold{n}"), [&peak, &late]);
    }
    for n in 0..RELEASE_STAGES {
        let secs = HOLD_SECS * 2f64.powi(n);
        let late = delay(chain, &format!("limit_release_delay{n}"), &peak, secs);
        let lower = format!("limit_release_lower{n}");
        let gain = 10f64.powf(-RELEASE_DB_PER_SEC * secs / 20.0);
        chain.node_with(
            "linear",
            &lower,
            json!({ "control": { "Mult": gain, "Add": 0.0 } }),
        );
        chain.link(&format!("{late}:Out"), &format!("{lower}:In"));
        peak = max(chain, &format!("limit_release{n}"), [&peak, &lower]);
    }
    chain.node("linear", "limit_on");
    chain.link(&format!("{peak}:Out"), "limit_on:In");
    let over = max(chain, "limit_over", ["limit_on", "one"]);
    chain.node("recip", "limit_gain");
    chain.link(&format!("{over}:Out"), "limit_gain:In");
    chain.node_with(
        "convolver",
        "limit_smooth",
        json!({ "config": { "filename": smoothing, "channel": 0 } }),
    );
    chain.link("limit_gain:Out", "limit_smooth:In");
    for (from, into) in from.into_iter().zip(into) {
        let late = delay(chain, &format!("{into}_delay"), from, LOOK_AHEAD_SECS);
        chain.node("mult", into);
        chain.link(&format!("{late}:Out"), &format!("{into}:In 1"));
        chain.link("limit_smooth:Out", &format!("{into}:In 2"));
    }
}

fn max(chain: &mut Chain, name: &str, of: [&str; 2]) -> String {
    chain.node("max", name);
    for (n, from) in of.iter().enumerate() {
        chain.link(&format!("{from}:Out"), &format!("{name}:In {}", n + 1));
    }
    name.into()
}

fn delay(chain: &mut Chain, name: &str, from: &str, secs: f64) -> String {
    chain.node_with(
        "delay",
        name,
        json!({ "config": { "max-delay": 2.0 * secs }, "control": { "Delay (s)": secs } }),
    );
    chain.link(&format!("{from}:Out"), &format!("{name}:In"));
    name.into()
}

/// Delays that, one after the other, hold the loudest sample for [`HOLD_SECS`].
/// Each adds at most what the ones before it already hold: any more, and a peak
/// would be missed in between. PipeWire rounds a delay down to whole samples, so
/// that has to be true at every rate.
fn hold_delays() -> Vec<f64> {
    let mut held = RATES.map(|_| 1);
    let mut delays = Vec::new();
    while RATES
        .iter()
        .zip(held)
        .any(|(r, h)| (h as f64) < *r as f64 * HOLD_SECS)
    {
        // Half a sample short of the next one, so rounding can't add it.
        let longest = RATES
            .iter()
            .zip(held)
            .map(|(r, h)| (h as f64 + 0.5) / *r as f64);
        let secs = longest.fold(HOLD_SECS, f64::min);
        for (r, h) in RATES.iter().zip(&mut held) {
            *h += samples(secs, *r);
        }
        delays.push(secs);
    }
    delays
}

/// How long a delay is for PipeWire.
fn samples(secs: f64, rate: u32) -> usize {
    (secs as f32 * rate as f32) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_peak_is_missed_at_any_rate() {
        let delays = hold_delays();
        assert!(delays.len() < 24, "{} stages", delays.len());
        for rate in RATES {
            let mut held = 1;
            for secs in &delays {
                let more = samples(*secs, rate);
                assert!(more <= held, "a gap at {rate} Hz");
                held += more;
            }
            let look_ahead = samples(LOOK_AHEAD_SECS, rate);
            assert!(held > look_ahead);
            assert!(held as f64 >= rate as f64 * HOLD_SECS);
            // The first release stage starts before the hold ends.
            assert!(samples(HOLD_SECS, rate) <= held);
        }
    }

    #[test]
    fn off_never_turns_anything_down() {
        assert_eq!(control(false).1, 0.0);
        assert!((control(true).1 - 1.0351).abs() < 1e-3);
    }
}
