//! The PipeWire filter for one output device.
//!
//! Every pair of headphones on the output is loaded at once, so switching
//! between them is a crossfade rather than a restart:
//!
//! ```text
//! in ─┬─ convolver ─┬─ shelf a ─ × gate a ─┐
//!     │  (per pair) └─ shelf b ─ × gate b ─┼─ sum ─ limiter ─ out
//!     └────────────────────────── × gate off ─┘
//! ```
//!
//! The limiter comes last, so nothing before it can make the output clip.
//!
//! Setting a gain or a shelf directly makes a click. So each gate is a smoothed
//! control signal, and a shelf is only ever changed while its gate is closed:
//! the new value goes to the copy that is silent, then the two crossfade.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use impulse_core::curves;
use impulse_core::gain::{linear, loudness_change_db, LowShelf};
use impulse_core::profiles::IR_FILES;
use serde_json::json;

use crate::engine::close;
use crate::filter_chain::{Chain, Controls, Filter, Name, OUT_SUFFIX};
use crate::gate::{self, gated, Gates};
use crate::limiter;
use crate::settings::{profile_dir, Settings};

struct Pair {
    key: String,
    /// The same impulse response at different rates. PipeWire takes the best match.
    irs: Vec<PathBuf>,
    stereo_ir: bool,
}

/// One output's filter.
pub struct Graph {
    device: String,
    fades: Vec<PathBuf>,
    smoothing: Vec<PathBuf>,
    limit: bool,
    pairs: Vec<Pair>,
    /// Loudness-matched level for when the EQ is off.
    off_gain: f32,
    active: Option<usize>,
    shelves: Vec<LowShelf>,
    pre_gains: Vec<f32>,
}

impl Graph {
    /// The filter an output needs, or None when it has no headphones.
    pub fn new(settings: &Settings, device: &str, data_dir: &Path) -> Result<Option<Self>> {
        let on_device: Vec<_> = settings.on_device(device).collect();
        let Some(current) = settings.active_on(device).or(on_device.first().copied()) else {
            return Ok(None);
        };
        let mut pairs = Vec::new();
        for h in &on_device {
            let dir = profile_dir(data_dir, h);
            let irs: Vec<_> = IR_FILES
                .iter()
                .map(|(_, f)| dir.join(f))
                .filter(|f| f.is_file())
                .collect();
            let first = irs
                .first()
                .with_context(|| format!("The EQ files for {} are missing", h.profile.0.name))?;
            let channels = hound::WavReader::open(first)
                .with_context(|| format!("read {}", first.display()))?
                .spec()
                .channels;
            pairs.push(Pair {
                key: h.key(),
                irs,
                stereo_ir: channels >= 2,
            });
        }

        // Off is as loud as on, so comparing them is fair and never a jump.
        let current_key = current.key();
        let active = pairs.iter().position(|p| p.key == current_key);
        let ir = &pairs[active.unwrap_or(0)].irs[0];
        let rate = hound::WavReader::open(ir)?.spec().sample_rate;
        let (mut response, _) = curves::compute_ir_response(ir, rate)?;
        let shelf = current.shelf();
        for (f, db) in &mut response {
            *db += shelf.response_db(*f);
        }
        let off_db = settings.pre_gain_db(current) + loudness_change_db(&response);

        Ok(Some(Self {
            device: device.into(),
            fades: gate::fade_files(&data_dir.join("engine"))?,
            smoothing: limiter::smoothing_files(&data_dir.join("engine"))?,
            limit: settings.limiter,
            off_gain: linear(off_db.min(0.0)),
            active: active.filter(|_| settings.enabled),
            shelves: on_device.iter().map(|h| h.shelf()).collect(),
            pre_gains: on_device
                .iter()
                .map(|h| linear(settings.pre_gain_db(h)))
                .collect(),
            pairs,
        }))
    }
}

impl Filter for Graph {
    fn description(&self) -> &'static str {
        "Impulse EQ"
    }

    fn name(&self) -> String {
        let mut name = Name::new(NAME_PREFIX);
        name.add("2"); // graph version
        name.add(&self.device);
        for p in &self.pairs {
            name.add(&p.key);
            for ir in &p.irs {
                name.add_file(ir);
            }
        }
        name.finish()
    }

    /// `now` decides which copy of each shelf is silent and safe to change.
    fn controls(&self, now: &Controls) -> Controls {
        let mut out = Controls::new();
        for i in 0..self.pairs.len() {
            let gate = |s: &str| now.get(&gate_control(i, s)).copied().unwrap_or(0.0);
            let (live, silent) = if gate("b") > gate("a") {
                ("b", "a")
            } else {
                ("a", "b")
            };
            let shelf = self.shelves[i];
            let is_set = shelf_controls(i, live, shelf)
                .iter()
                .all(|(k, v)| now.get(k).is_some_and(|n| close(*n, *v)));
            // A pair nobody hears can be changed in place.
            let heard = gate(live) > 0.0;
            let (on, off) = if is_set || !heard {
                (live, silent)
            } else {
                (silent, live)
            };
            out.extend(shelf_controls(i, on, shelf));
            let level = if self.active == Some(i) {
                self.pre_gains[i]
            } else {
                0.0
            };
            out.insert(gate_control(i, on), level);
            out.insert(gate_control(i, off), 0.0);
        }
        let off = if self.active.is_none() {
            self.off_gain
        } else {
            0.0
        };
        out.insert(gate::control("off"), off);
        out.extend([limiter::control(self.limit)]);
        out
    }

    fn config(&self, controls: &Controls) -> String {
        let description = self.description();
        let mut chain = Chain::new(controls);
        let mut gates = Gates::new(&mut chain, &self.fades);
        gates.add(&mut chain, "off");
        for i in 0..self.pairs.len() {
            for copy in COPIES {
                gates.add(&mut chain, &format!("{i}{copy}"));
            }
        }
        for (channel, side) in SIDES.into_iter().enumerate() {
            let input = format!("in_{side}");
            chain.node("copy", &input);
            let off = format!("off_{side}");
            gated(&mut chain, &off, &input, "off");
            let mut parts = vec![off];
            for (i, pair) in self.pairs.iter().enumerate() {
                let eq = format!("ir_{i}_{side}");
                let channel = if pair.stereo_ir { channel } else { 0 };
                chain.node_with(
                    "convolver",
                    &eq,
                    json!({ "config": { "filename": pair.irs, "channel": channel } }),
                );
                chain.link(&format!("{input}:Out"), &format!("{eq}:In"));
                for copy in COPIES {
                    let shelf = shelf_node(i, copy, side);
                    let part = format!("pair_{i}{copy}_{side}");
                    chain.node("bq_lowshelf", &shelf);
                    chain.link(&format!("{eq}:Out"), &format!("{shelf}:In"));
                    gated(&mut chain, &part, &shelf, &format!("{i}{copy}"));
                    parts.push(part);
                }
            }
            chain.sum(parts, &format!("mix_{side}"));
        }
        limiter::add(
            &mut chain,
            &self.smoothing,
            ["mix_l", "mix_r"],
            ["out_l", "out_r"],
        );
        let name = self.name();
        let output = &self.device;
        chain.config(
            description,
            &[("in_l", "FL"), ("in_r", "FR")],
            json!({
                "node.name": name,
                "node.description": description,
                "media.class": "Audio/Sink",
                "priority.session": 0,
                "filter.smart": true,
                "filter.smart.name": name,
                "filter.smart.target": { "node.name": output },
            }),
            json!({
                "node.name": format!("{name}{OUT_SUFFIX}"),
                "node.passive": true,
                "node.dont-fallback": true,
                // Wait for the output to come back when it is unplugged.
                "node.linger": true,
                "node.dont-move": true,
                "target.object": output,
            }),
        )
    }
}

pub const NAME_PREFIX: &str = "impulse_eq_";
const SIDES: [&str; 2] = ["l", "r"];
/// Each pair has two shelves, so one can change while the other is heard.
const COPIES: [&str; 2] = ["a", "b"];

fn gate_control(pair: usize, copy: &str) -> String {
    gate::control(&format!("{pair}{copy}"))
}

/// Both ears share a gate but need their own shelf: a control name belongs to
/// one node.
fn shelf_node(pair: usize, copy: &str, side: &str) -> String {
    format!("shelf_{pair}{copy}_{side}")
}

fn shelf_controls(pair: usize, copy: &str, shelf: LowShelf) -> Vec<(String, f32)> {
    SIDES
        .iter()
        .flat_map(|side| {
            let node = shelf_node(pair, copy, side);
            [
                (format!("{node}:Freq"), shelf.freq),
                (format!("{node}:Q"), shelf.q),
                (format!("{node}:Gain"), shelf.gain_db),
            ]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::tests::headphones;

    fn setup(test: &str) -> (Settings, PathBuf) {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-files/linux")
            .join(test);
        let mut s = Settings {
            headroom_db: -3.0,
            ..Settings::default()
        };
        for name in ["one", "two"] {
            let h = headphones("dac", name);
            let folder = profile_dir(&dir, &h);
            std::fs::create_dir_all(&folder).unwrap();
            let spec = hound::WavSpec {
                channels: 1,
                sample_rate: 48000,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            };
            let mut wav =
                hound::WavWriter::create(folder.join("minphase_48000.wav"), spec).unwrap();
            wav.write_sample(0.5f32).unwrap();
            wav.finalize().unwrap();
            s.add(h);
        }
        (s, dir)
    }

    fn graph(s: &Settings, dir: &Path) -> Graph {
        Graph::new(s, "dac", dir).unwrap().unwrap()
    }

    #[test]
    fn only_the_headphones_in_use_are_heard() {
        let (s, dir) = setup("heard");
        let c = graph(&s, &dir).controls(&Controls::new());
        assert_eq!(c["gate_0a:Gain 1"], 0.0);
        assert!((c["gate_1a:Gain 1"] - linear(-3.0)).abs() < 1e-6);
        assert_eq!(c["gate_1b:Gain 1"], 0.0);
        assert_eq!(c["gate_off:Gain 1"], 0.0);
    }

    #[test]
    fn off_is_as_loud_as_on() {
        let (mut s, dir) = setup("off");
        s.enabled = false;
        let c = graph(&s, &dir).controls(&Controls::new());
        // The impulse response halves the level, on top of the headroom.
        assert!((c["gate_off:Gain 1"] - 0.5 * linear(-3.0)).abs() < 1e-4);
        assert_eq!(c["gate_1a:Gain 1"], 0.0);
    }

    #[test]
    fn a_shelf_is_only_changed_while_it_is_silent() {
        let (mut s, dir) = setup("shelf");
        let mut now = graph(&s, &dir).controls(&Controls::new());
        for gain in [3.0, 6.0, -4.0] {
            s.active_on_mut("dac").unwrap().profile.0.bass_gain_db = gain;
            let next = graph(&s, &dir).controls(&now);
            for (k, v) in &next {
                if let Some(gate) = k.strip_prefix("shelf_").and_then(|r| r.split('_').next()) {
                    if now.get(k) != Some(v) && now.contains_key(k) {
                        assert_eq!(now[&format!("gate_{gate}:Gain 1")], 0.0, "{k}");
                    }
                }
            }
            now.extend(next);
            // Applying the same settings again changes nothing.
            let again = graph(&s, &dir).controls(&now);
            assert!(again.iter().all(|(k, v)| now[k] == *v));
        }
    }

    #[test]
    fn rebuilt_only_when_the_headphones_on_the_output_change() {
        let (mut s, dir) = setup("name");
        let name = graph(&s, &dir).name();
        s.headroom_db = -9.0;
        s.enabled = false;
        s.limiter = false;
        s.active_on_mut("dac").unwrap().profile.0.bass_gain_db = 5.0;
        assert_eq!(graph(&s, &dir).name(), name);
        let key = s.active["dac"].clone();
        s.remove("dac", &key);
        assert_ne!(graph(&s, &dir).name(), name);
    }

    #[test]
    fn missing_files_are_reported() {
        let (mut s, dir) = setup("missing");
        s.add(headphones("dac", "never downloaded"));
        assert!(Graph::new(&s, "dac", &dir).is_err());
        assert!(Graph::new(&s, "other", &dir).unwrap().is_none());
    }
}
