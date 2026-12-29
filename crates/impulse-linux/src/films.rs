//! The PipeWire filter for films: each channel is placed around the head, with
//! as much of a room as wanted, and the result goes to the headphone EQ.
//!
//! ```text
//! 7 channels ─┬─ head ───────────────────── × head ──┬─ out
//! LFE ────────┤                                      │
//!             ├─ room (all but centre) ─ × room ─┐   │
//!             ├─ room (centre) ─────── × voices ─┴─┬─┼─ × bass
//!             │                                    └─ highpass ─ × no bass
//!             └─ plain stereo ───────────── × plain ─┘
//! ```
//!
//! Everything you can change by ear is a gate, so comparing is instant and
//! without clicks. Only another head or room needs a new filter.

use std::path::{Path, PathBuf};

use anyhow::Result;
use impulse_core::gain::linear;
use impulse_core::surround::{Amount, Place, ROOM_BASS_HZ, ROOM_BASS_QS};
use serde_json::json;

use crate::filter_chain::{Chain, Controls, Filter, Name, OUT_SUFFIX};
use crate::gate::{self, gated, Gates};
use crate::settings::{Listen, Settings};
use crate::spaces::{self, Prepared};

pub const NAME_PREFIX: &str = "impulse_films_";

/// A film's channels, in PipeWire's words.
const INPUTS: [(&str, &str); 8] = [
    ("in_fl", "FL"),
    ("in_fr", "FR"),
    ("in_c", "FC"),
    ("in_lfe", "LFE"),
    ("in_rl", "RL"),
    ("in_rr", "RR"),
    ("in_sl", "SL"),
    ("in_sr", "SR"),
];
const LFE: &str = "in_lfe";
const EARS: [&str; 2] = ["l", "r"];

/// Makes films about as loud as music, before the EQ turns both down by
/// [`crate::settings::SURROUND_MATCH_DB`]. Measured with five films.
const HEAD_GAIN: f32 = 0.659;
/// The same for a film's channels simply added together.
const PLAIN_GAIN: f32 = 0.8685;
/// Films are mixed for an LFE channel that plays 10 dB louder than the others.
const LFE_GAIN: f64 = 3.162_278;
/// How much of the centre and the surrounds each ear gets in plain stereo.
const HALF: f64 = std::f64::consts::FRAC_1_SQRT_2;

fn input(place: Place) -> &'static str {
    match place {
        Place::FrontLeft => "in_fl",
        Place::FrontRight => "in_fr",
        Place::Centre => "in_c",
        Place::RearLeft => "in_rl",
        Place::RearRight => "in_rr",
        Place::SideLeft => "in_sl",
        Place::SideRight => "in_sr",
    }
}

/// How much of a channel each ear gets in plain stereo.
fn plain(place: Place) -> [f64; 2] {
    match place {
        Place::FrontLeft => [1.0, 0.0],
        Place::FrontRight => [0.0, 1.0],
        Place::Centre => [HALF, HALF],
        Place::SideLeft | Place::RearLeft => [HALF, 0.0],
        Place::SideRight | Place::RearRight => [0.0, HALF],
    }
}

pub struct Films {
    prepared: Prepared,
    fades: Vec<PathBuf>,
    amount: Amount,
    listen: Listen,
}

impl Films {
    pub fn new(settings: &Settings, data_dir: &Path) -> Result<Self> {
        let space = &settings.space;
        Ok(Self {
            prepared: spaces::prepare(data_dir, &space.head, space.room.as_deref())?,
            fades: gate::fade_files(&data_dir.join("engine"))?,
            amount: Amount {
                room: space.amount as f64,
                voices: space.voices as f64,
                bass: space.room_bass,
            },
            listen: settings.listen,
        })
    }

    fn add_plain(&self, chain: &mut Chain, ear: usize) -> String {
        let side = EARS[ear];
        let mut parts = Vec::new();
        for place in Place::ALL {
            let gain = plain(place)[ear];
            if gain > 0.0 {
                let from = input(place);
                let part = format!("plain_{from}_{side}");
                chain.node_with(
                    "linear",
                    &part,
                    json!({ "control": { "Mult": gain, "Add": 0.0 } }),
                );
                chain.link(&format!("{from}:Out"), &format!("{part}:In"));
                parts.push(part);
            }
        }
        // The same bass as with positions, whatever the two gains are.
        let bass = self.prepared.bass.1 * LFE_GAIN * (HEAD_GAIN / PLAIN_GAIN) as f64;
        let part = format!("plain_lfe_{side}");
        chain.node_with(
            "linear",
            &part,
            json!({ "control": { "Mult": bass, "Add": 0.0 } }),
        );
        chain.link(&format!("{LFE}:Out"), &format!("{part}:In"));
        parts.push(part);
        let sum = format!("plain_{side}");
        chain.sum(parts, &sum);
        sum
    }

    /// `places` as a recording has them at one ear, added together.
    fn add_ears(
        &self,
        chain: &mut Chain,
        name: &str,
        file: &Path,
        places: &[Place],
        ear: usize,
        also: Option<String>,
    ) -> String {
        let side = EARS[ear];
        let mut parts: Vec<_> = places
            .iter()
            .map(|place| {
                let from = input(*place);
                let part = format!("{name}_{from}_{side}");
                chain.node_with(
                    "convolver",
                    &part,
                    json!({ "config": { "filename": file, "channel": place.channels()[ear] } }),
                );
                chain.link(&format!("{from}:Out"), &format!("{part}:In"));
                part
            })
            .collect();
        parts.extend(also);
        let sum = format!("{name}_{side}");
        chain.sum(parts, &sum);
        sum
    }

    fn add_head(&self, chain: &mut Chain, ear: usize) -> String {
        let lfe = format!("head_lfe_{}", EARS[ear]);
        let (delay, gain) = self.prepared.bass;
        chain.node_with(
            "convolver",
            &lfe,
            json!({ "config": { "filename": "/dirac", "delay": delay, "gain": gain * LFE_GAIN } }),
        );
        chain.link(&format!("{LFE}:Out"), &format!("{lfe}:In"));
        self.add_ears(
            chain,
            "head",
            &self.prepared.head,
            &Place::ALL,
            ear,
            Some(lfe),
        )
    }

    /// The room twice, with and without its bass. Only one is heard.
    fn add_room(&self, chain: &mut Chain, room: &Path, ear: usize) -> [String; 2] {
        let side = EARS[ear];
        let others: Vec<_> = Place::ALL
            .into_iter()
            .filter(|p| *p != Place::Centre)
            .collect();
        let mut parts = Vec::new();
        for (gate, places) in [("room", &others[..]), ("voices", &[Place::Centre])] {
            let from = self.add_ears(chain, gate, room, places, ear, None);
            let part = format!("{gate}_level_{side}");
            gated(chain, &part, &from, gate);
            parts.push(part);
        }
        let mut last = format!("wet_{side}");
        chain.sum(parts, &last);
        let full = format!("wet_bass_{side}");
        gated(chain, &full, &last, "bass");
        for (n, q) in ROOM_BASS_QS.iter().enumerate() {
            let highpass = format!("wet_highpass{n}_{side}");
            chain.node_with(
                "bq_highpass",
                &highpass,
                json!({ "control": { "Freq": ROOM_BASS_HZ, "Q": q, "Gain": 0.0 } }),
            );
            chain.link(&format!("{last}:Out"), &format!("{highpass}:In"));
            last = highpass;
        }
        let cut = format!("wet_nobass_{side}");
        gated(chain, &cut, &last, "nobass");
        [full, cut]
    }
}

impl Filter for Films {
    fn description(&self) -> &'static str {
        "Impulse Surround"
    }

    fn name(&self) -> String {
        let mut name = Name::new(NAME_PREFIX);
        name.add("1"); // graph version
        name.add_file(&self.prepared.head);
        if let Some(room) = &self.prepared.room {
            name.add_file(room);
        }
        name.finish()
    }

    fn controls(&self, _now: &Controls) -> Controls {
        let one_if = |yes: bool| if yes { 1.0 } else { 0.0 };
        let mut out = Controls::new();
        let mut set = |gate: &str, gain: f32| out.insert(gate::control(gate), gain);
        let positions = self.listen != Listen::PlainStereo;
        let room = self.listen == Listen::Space && self.prepared.room.is_some();
        let amount = Amount {
            room: if room { self.amount.room } else { 0.0 },
            ..self.amount
        };
        let head = HEAD_GAIN * linear(self.prepared.balance.gain_db(amount) as f32);
        set("head", one_if(positions) * head);
        set("plain", one_if(!positions) * PLAIN_GAIN);
        if self.prepared.room.is_some() {
            set("room", head * amount.room as f32);
            set("voices", head * (amount.room * amount.voices) as f32);
            set("bass", one_if(amount.bass));
            set("nobass", one_if(!amount.bass));
        }
        out
    }

    fn config(&self, controls: &Controls) -> String {
        let description = self.description();
        let mut chain = Chain::new(controls);
        let mut gates = Gates::new(&mut chain, &self.fades);
        for gate in ["head", "plain"] {
            gates.add(&mut chain, gate);
        }
        if self.prepared.room.is_some() {
            for gate in ["room", "voices", "bass", "nobass"] {
                gates.add(&mut chain, gate);
            }
        }
        for (name, _) in INPUTS {
            chain.node("copy", name);
        }
        for (ear, side) in EARS.into_iter().enumerate() {
            let mut parts = Vec::new();
            for (gate, from) in [
                ("head", self.add_head(&mut chain, ear)),
                ("plain", self.add_plain(&mut chain, ear)),
            ] {
                let part = format!("{gate}_level_{side}");
                gated(&mut chain, &part, &from, gate);
                parts.push(part);
            }
            if let Some(room) = &self.prepared.room {
                parts.extend(self.add_room(&mut chain, room, ear));
            }
            chain.sum(parts, &format!("out_{side}"));
        }
        let name = self.name();
        chain.config(
            description,
            &INPUTS,
            json!({
                "node.name": name,
                "node.description": description,
                "media.class": "Audio/Sink",
                "priority.session": 0,
                // Every channel stays where the film has it.
                "channelmix.upmix": false,
            }),
            // It follows the output in use, but only plays through a headphone
            // EQ: guard.lua sees to that.
            json!({
                "node.name": format!("{name}{OUT_SUFFIX}"),
                "node.passive": true,
                "node.linger": true,
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spaces::tests::{recordings, HEAD, ROOM};

    fn films(test: &str, change: impl Fn(&mut Settings)) -> Films {
        let dir = recordings(test);
        let mut s = Settings::default();
        s.space.head = HEAD.into();
        s.space.room = Some(ROOM.into());
        change(&mut s);
        Films::new(&s, &dir).unwrap()
    }

    fn gate(films: &Films, name: &str) -> f32 {
        films.controls(&Controls::new())[&gate::control(name)]
    }

    #[test]
    fn the_room_follows_its_sliders() {
        let f = films("films-sliders", |s| {
            (s.space.amount, s.space.voices) = (0.5, 0.2);
        });
        let head = gate(&f, "head");
        assert!(head > 0.0 && head <= HEAD_GAIN);
        assert!((gate(&f, "room") - 0.5 * head).abs() < 1e-6);
        assert!((gate(&f, "voices") - 0.1 * head).abs() < 1e-6);
        assert_eq!((gate(&f, "bass"), gate(&f, "nobass")), (0.0, 1.0));
        assert_eq!(gate(&f, "plain"), 0.0);
    }

    #[test]
    fn comparing_leaves_things_out() {
        let f = films("films-no-room", |s| s.listen = Listen::NoRoom);
        assert_eq!(gate(&f, "head"), HEAD_GAIN);
        assert_eq!((gate(&f, "room"), gate(&f, "voices")), (0.0, 0.0));
        let f = films("films-plain", |s| s.listen = Listen::PlainStereo);
        assert_eq!(gate(&f, "plain"), PLAIN_GAIN);
        assert_eq!((gate(&f, "head"), gate(&f, "room")), (0.0, 0.0));
    }

    #[test]
    fn only_another_head_or_room_needs_a_new_filter() {
        let name = films("films-name", |_| {}).name();
        let live = |s: &mut Settings| {
            (s.space.amount, s.space.voices, s.space.room_bass) = (0.1, 0.9, true);
            s.listen = Listen::PlainStereo;
        };
        // The files are made again for each, so compare within one folder.
        let dir = recordings("films-name");
        let mut s = Settings::default();
        s.space.head = HEAD.into();
        s.space.room = Some(ROOM.into());
        let first = Films::new(&s, &dir).unwrap().name();
        live(&mut s);
        assert_eq!(Films::new(&s, &dir).unwrap().name(), first);
        s.space.room = None;
        assert_ne!(Films::new(&s, &dir).unwrap().name(), first);
        assert!(name.starts_with(NAME_PREFIX));
    }
}
