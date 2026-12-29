//! Talking to PipeWire through its own command line tools.

use std::collections::BTreeMap;
use std::io::BufReader;
use std::process::{Child, Command, Stdio};

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

use crate::filter_chain::{Controls, OUT_SUFFIX};
use crate::{films, graph};

/// Everything Impulse adds to PipeWire is called something starting with this.
const OWN_PREFIX: &str = "impulse_";
/// Roles of clicks and notifications, as PipeWire and PulseAudio programs say it.
const SYSTEM_SOUNDS: [&str; 2] = ["Notification", "event"];

/// Where guard.lua looks for the guarded outputs.
const GUARD: &str = "impulse.guard";

/// An output to plug headphones into.
#[derive(Debug, Clone, PartialEq)]
pub struct Output {
    pub id: u32,
    /// Stable name.
    pub name: String,
    pub description: String,
}

/// Something that is playing.
#[derive(Debug, Clone, PartialEq)]
pub struct Stream {
    pub app: String,
    pub channels: u32,
    /// Whether it goes through Surround.
    pub surround: bool,
}

/// Everything PipeWire has, kept up to date from `pw-dump`.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    objects: BTreeMap<u32, Value>,
}

impl Snapshot {
    pub fn now() -> Result<Self> {
        let out = Command::new("pw-dump")
            .arg("--no-colors")
            .output()
            .context("run pw-dump")?;
        if !out.status.success() {
            bail!("PipeWire isn't running");
        }
        let mut s = Self::default();
        s.update(serde_json::from_slice(&out.stdout).context("read pw-dump")?);
        Ok(s)
    }

    /// Apply one batch of changes. Removed objects arrive without details.
    pub fn update(&mut self, changes: Vec<Value>) {
        for mut o in changes {
            let Some(id) = o["id"].as_u64().map(|id| id as u32) else {
                continue;
            };
            if o["info"].is_null() && o["metadata"].is_null() {
                self.objects.remove(&id);
                continue;
            }
            // Only the entries of metadata that changed arrive, unlike for
            // everything else.
            if let (Some(new), Some(before)) = (o["metadata"].as_array(), self.objects.get(&id)) {
                let same =
                    |a: &Value, b: &Value| a["subject"] == b["subject"] && a["key"] == b["key"];
                let mut all: Vec<Value> =
                    before["metadata"].as_array().cloned().unwrap_or_default();
                all.retain(|old| !new.iter().any(|n| same(n, old)));
                all.extend(new.iter().cloned());
                o["metadata"] = json!(all);
            }
            self.objects.insert(id, o);
        }
    }

    fn nodes(&self) -> impl Iterator<Item = (u32, &Value)> {
        self.objects
            .iter()
            .filter(|(_, o)| o["type"] == "PipeWire:Interface:Node")
            .map(|(id, o)| (*id, &o["info"]))
    }

    fn node(&self, name: &str) -> Option<(u32, &Value)> {
        self.nodes()
            .find(|(_, info)| info["props"]["node.name"] == name)
    }

    /// Real outputs: not filters such as Impulse's own.
    pub fn outputs(&self) -> Vec<Output> {
        let mut found: Vec<_> = self
            .nodes()
            .filter(|(_, info)| {
                let p = &info["props"];
                p["media.class"] == "Audio/Sink"
                    // Filters of other programs, such as EasyEffects.
                    && p["node.link-group"].is_null()
                    && (!p["device.id"].is_null() || p["factory.name"] == "support.null-audio-sink")
            })
            .filter_map(|(id, info)| {
                let p = &info["props"];
                let name = p["node.name"].as_str()?;
                Some(Output {
                    id,
                    name: name.into(),
                    description: ["node.description", "node.nick"]
                        .iter()
                        .find_map(|k| p[*k].as_str())
                        .unwrap_or(name)
                        .into(),
                })
            })
            .collect();
        found.sort_by(|a, b| a.description.cmp(&b.description));
        found
    }

    fn metadata(&self, key: &str) -> Option<&Value> {
        self.objects
            .values()
            .filter(|o| o["props"]["metadata.name"] == "default")
            .flat_map(|o| o["metadata"].as_array().into_iter().flatten())
            .find(|m| m["key"] == key)
            .map(|m| &m["value"])
    }

    /// Name of the output in use.
    pub fn default_output(&self) -> Option<&str> {
        self.metadata("default.audio.sink")?["name"].as_str()
    }

    /// Whether WirePlumber has loaded the crash guard.
    pub fn guard_loaded(&self) -> bool {
        self.metadata("impulse.guard.version").is_some()
    }

    /// Outputs that stay silent when their filter is missing.
    pub fn guarded(&self) -> Vec<&str> {
        let list = self.metadata(GUARD).and_then(Value::as_array);
        list.into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect()
    }

    /// The programs that play something right now. Short system sounds don't
    /// count, nor do Impulse's own nodes.
    fn programs(&self) -> impl Iterator<Item = (u32, &Value)> {
        self.nodes().filter(|(_, info)| {
            let p = &info["props"];
            info["state"] == "running"
                && p["media.class"] == "Stream/Output/Audio"
                && !is_own(info)
                && !SYSTEM_SOUNDS.iter().any(|role| p["media.role"] == *role)
        })
    }

    /// Another program, such as EasyEffects, that takes what is playing and
    /// brings it to the output in use without going through Impulse.
    pub fn taken_by(&self) -> Option<String> {
        let (output, _) = self.node(self.default_output()?)?;
        let taker = self
            .programs()
            .flat_map(|(id, _)| self.next(id))
            .find(|&id| id != output && self.reaches(id, output))?;
        let (_, info) = self.nodes().find(|(id, _)| *id == taker)?;
        let p = &info["props"];
        let name = ["node.description", "node.name"]
            .iter()
            .find_map(|k| p[*k].as_str())
            .unwrap_or("Another program");
        Some(name.strip_suffix(" Sink").unwrap_or(name).into())
    }

    /// Whether sound gets from one node to another past Impulse.
    fn reaches(&self, from: u32, to: u32) -> bool {
        let mut seen = vec![from];
        let mut i = 0;
        while let Some(&id) = seen.get(i) {
            if id == to {
                return true;
            }
            for next in self.next(id) {
                if !seen.contains(&next) {
                    seen.push(next);
                }
            }
            i += 1;
        }
        false
    }

    /// Where sound goes from a node: along its links, and to the other nodes of
    /// the same filter. Impulse's own are left out.
    fn next(&self, id: u32) -> Vec<u32> {
        let group = |info: &Value| info["props"]["node.link-group"].as_str().map(String::from);
        let own_group = self
            .nodes()
            .find(|(n, _)| *n == id)
            .and_then(|n| group(n.1));
        self.nodes()
            .filter(|(n, info)| {
                *n != id
                    && !is_own(info)
                    && (self.linked(id, Some(*n))
                        || own_group.is_some() && group(info) == own_group)
            })
            .map(|(n, _)| n)
            .collect()
    }

    /// The programs that play through a filter right now.
    pub fn playing_through(&self, filter: &str) -> Vec<Stream> {
        let Some((sink, _)) = self.node(filter) else {
            return Vec::new();
        };
        let mut found = Vec::new();
        for (id, info) in self.programs() {
            if !self.linked(id, Some(sink)) {
                continue;
            }
            let p = &info["props"];
            let app = ["application.name", "node.name"]
                .iter()
                .find_map(|k| p[*k].as_str());
            let format = &info["params"]["Format"][0]["channels"];
            found.push(Stream {
                surround: filter.starts_with(films::NAME_PREFIX),
                app: app.unwrap_or("An app").into(),
                channels: format
                    .as_u64()
                    .or_else(|| info["n-output-ports"].as_u64())
                    .unwrap_or(0) as u32,
            });
        }
        found
    }

    fn linked(&self, from: u32, to: Option<u32>) -> bool {
        self.objects.values().any(|o| {
            o["type"] == "PipeWire:Interface:Link"
                && o["info"]["output-node-id"] == from
                && to.is_none_or(|to| o["info"]["input-node-id"] == to)
        })
    }

    /// The headphone EQs, by name.
    pub fn filters(&self) -> Vec<String> {
        self.starting_with(graph::NAME_PREFIX)
    }

    /// Surround, by name. More than one only while it is being replaced.
    pub fn film_filters(&self) -> Vec<String> {
        self.starting_with(films::NAME_PREFIX)
    }

    fn starting_with(&self, prefix: &str) -> Vec<String> {
        self.nodes()
            .filter_map(|(_, info)| info["props"]["node.name"].as_str())
            .filter(|n| n.starts_with(prefix) && !n.ends_with(OUT_SUFFIX))
            .map(Into::into)
            .collect()
    }

    /// Whether a filter is there and connected to its output.
    pub fn filter_connected(&self, name: &str) -> bool {
        self.node(name).is_some()
            && self
                .node(&format!("{name}{OUT_SUFFIX}"))
                .is_some_and(|(id, _)| self.linked(id, None))
    }

    /// A running filter's live values.
    pub fn filter_controls(&self, name: &str) -> Option<Controls> {
        let (_, info) = self.node(name)?;
        let mut out = Controls::new();
        for props in info["params"]["Props"].as_array()? {
            let list = props["params"].as_array().map(Vec::as_slice).unwrap_or(&[]);
            for pair in list.as_chunks::<2>().0 {
                if let (Some(k), Some(v)) = (pair[0].as_str(), pair[1].as_f64()) {
                    out.insert(k.into(), v as f32);
                }
            }
        }
        Some(out)
    }

    /// Change a running filter's live values, all in one step.
    pub fn set_filter_controls(&self, name: &str, controls: &Controls) -> Result<()> {
        let (id, _) = self.node(name).context("The EQ isn't running")?;
        let list: Vec<Value> = controls
            .iter()
            .flat_map(|(k, v)| [json!(k), json!(v)])
            .collect();
        run(
            "pw-cli",
            &[
                "set-param",
                &id.to_string(),
                "Props",
                &json!({ "params": list }).to_string(),
            ],
        )
    }
}

fn is_own(node: &Value) -> bool {
    let name = node["props"]["node.name"].as_str();
    name.is_some_and(|n| n.starts_with(OWN_PREFIX))
}

/// Make an output the one everything plays to.
pub fn set_default_output(output: &Output) -> Result<()> {
    run("wpctl", &["set-default", &output.id.to_string()])
}

/// Set which outputs stay silent when their filter is missing.
pub fn set_guarded(outputs: &[&str]) -> Result<()> {
    let list = json!(outputs).to_string();
    run("pw-metadata", &["0", GUARD, &list, "Spa:String:JSON"])
}

/// Sound stops for a moment.
pub fn restart_wireplumber() -> Result<()> {
    run("systemctl", &["--user", "restart", "wireplumber.service"])
}

fn run(program: &str, args: &[&str]) -> Result<()> {
    let out = Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("run {program}"))?;
    let err = String::from_utf8_lossy(&out.stderr);
    // pw-cli reports some failures without a failing exit code.
    if !out.status.success() || err.to_lowercase().contains("error") {
        bail!("{program} failed: {}", err.trim());
    }
    Ok(())
}

/// Follows changes in PipeWire until dropped.
pub struct Monitor {
    child: Child,
}

impl Monitor {
    /// Calls `changed` with the full picture after each batch of changes, on
    /// another thread, and `ended` once if PipeWire goes away.
    pub fn start(
        mut changed: impl FnMut(&Snapshot) + Send + 'static,
        ended: impl FnOnce() + Send + 'static,
    ) -> Result<Self> {
        let mut child = Command::new("pw-dump")
            .args(["--monitor", "--no-colors"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("run pw-dump")?;
        let out = child.stdout.take().context("read pw-dump")?;
        std::thread::spawn(move || {
            let mut snapshot = Snapshot::default();
            let batches = serde_json::Deserializer::from_reader(BufReader::new(out));
            for batch in batches.into_iter::<Vec<Value>>() {
                let Ok(batch) = batch else { break };
                snapshot.update(batch);
                changed(&snapshot);
            }
            ended();
        });
        Ok(Self { child })
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: u32, props: Value) -> Value {
        json!({ "id": id, "type": "PipeWire:Interface:Node",
                "info": { "state": "running", "props": props } })
    }

    fn link(id: u32, from: u32, to: u32) -> Value {
        json!({ "id": id, "type": "PipeWire:Interface:Link",
                "info": { "output-node-id": from, "input-node-id": to } })
    }

    /// A DAC with Impulse in front, a program playing, and another filter.
    fn snapshot() -> Snapshot {
        let mut s = Snapshot::default();
        let mut app = node(
            4,
            json!({ "media.class": "Stream/Output/Audio", "node.name": "pw-cat",
                    "application.name": "Zen" }),
        );
        app["info"]["params"]["Format"] = json!([{ "channels": 2 }]);
        let mut filter = node(
            2,
            json!({ "media.class": "Audio/Sink", "node.name": "impulse_eq_1" }),
        );
        filter["info"]["params"]["Props"] =
            json!([{ "volume": 1.0 }, { "params": ["gate_off:Gain 1", 0.5, "x:Freq", 100] }]);
        s.update(vec![
            node(
                1,
                json!({ "media.class": "Audio/Sink", "node.name": "dac", "device.id": 9,
                        "node.description": "My DAC" }),
            ),
            filter,
            node(3, json!({ "node.name": "impulse_eq_1_out" })),
            app,
            node(
                5,
                json!({ "media.class": "Audio/Sink", "node.name": "easyeffects_sink" }),
            ),
            link(6, 4, 2),
            link(7, 3, 1),
            json!({ "id": 8, "type": "PipeWire:Interface:Metadata",
                    "props": { "metadata.name": "default" },
                    "metadata": [
                        { "key": "default.audio.sink", "value": { "name": "dac" } },
                        { "key": "impulse.guard", "value": ["dac"] },
                    ] }),
        ]);
        s
    }

    #[test]
    fn tells_outputs_from_filters() {
        let s = snapshot();
        let names: Vec<_> = s.outputs().into_iter().map(|o| o.description).collect();
        assert_eq!(names, ["My DAC"]);
        assert_eq!(s.default_output(), Some("dac"));
        assert_eq!(s.filters(), ["impulse_eq_1"]);
        assert_eq!(s.guarded(), ["dac"]);
        assert!(!s.guard_loaded());
    }

    #[test]
    fn knows_what_plays_through_a_filter_and_its_values() {
        let s = snapshot();
        let zen = Stream {
            app: "Zen".into(),
            channels: 2,
            surround: false,
        };
        assert_eq!(s.playing_through("impulse_eq_1"), [zen]);
        assert!(s.playing_through("unknown").is_empty());
        let controls = s.filter_controls("impulse_eq_1").unwrap();
        assert_eq!(controls["gate_off:Gain 1"], 0.5);
        assert_eq!(controls["x:Freq"], 100.0);
    }

    #[test]
    fn notices_another_program_taking_the_sound() {
        let mut s = snapshot();
        assert_eq!(s.taken_by(), None);
        // As EasyEffects does it: a sink, effects behind it, and the output.
        let part = |id, more: Value| {
            let mut props = json!({ "node.link-group": "ee" });
            props
                .as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            node(id, props)
        };
        s.update(vec![
            part(
                5,
                json!({ "media.class": "Audio/Sink", "node.name": "easyeffects_sink",
                        "factory.name": "support.null-audio-sink",
                        "node.description": "Easy Effects Sink" }),
            ),
            part(30, json!({ "node.name": "ee_level" })),
            link(31, 30, 1),
        ]);
        assert_eq!(s.outputs().len(), 1, "it isn't an output");
        assert_eq!(s.taken_by(), None, "nothing plays to it");
        s.update(vec![link(6, 4, 5)]);
        assert_eq!(s.taken_by().as_deref(), Some("Easy Effects"));
        // Going through Impulse afterwards is fine.
        s.update(vec![link(31, 30, 2)]);
        assert_eq!(s.taken_by(), None);
    }

    #[test]
    fn metadata_arrives_in_pieces() {
        let piece = |entries: Value| {
            json!({ "id": 40, "type": "PipeWire:Interface:Metadata",
                    "props": { "metadata.name": "default" }, "metadata": entries })
        };
        let entry = |key: &str, value: Value| json!({ "subject": 0, "key": key, "value": value });
        let mut s = Snapshot::default();
        s.update(vec![piece(json!([entry(
            "default.audio.sink",
            json!({ "name": "dac" })
        )]))]);
        s.update(vec![piece(json!([entry(GUARD, json!(["dac"]))]))]);
        assert_eq!(s.default_output(), Some("dac"));
        assert_eq!(s.guarded(), ["dac"]);
        s.update(vec![piece(json!([entry(
            "default.audio.sink",
            json!({ "name": "tv" })
        )]))]);
        s.update(vec![piece(json!([entry(GUARD, Value::Null)]))]);
        assert_eq!(s.default_output(), Some("tv"));
        assert!(s.guarded().is_empty());
        // WirePlumber restarting starts afresh.
        s.update(vec![json!({ "id": 40, "info": null })]);
        s.update(vec![piece(json!([]))]);
        assert_eq!(s.default_output(), None);
    }

    #[test]
    fn system_sounds_and_own_nodes_are_not_listed_as_playing() {
        let mut s = snapshot();
        let stream = |id, name: &str, role: &str| {
            node(
                id,
                json!({ "media.class": "Stream/Output/Audio", "node.name": name,
                        "media.role": role }),
            )
        };
        s.update(vec![
            stream(10, "shutter", "Notification"),
            stream(11, "impulse_surround_out", "Movie"),
            stream(12, "film", "Movie"),
            link(20, 10, 2),
            link(21, 11, 2),
            link(22, 12, 2),
        ]);
        let playing = s.playing_through("impulse_eq_1");
        let names: Vec<_> = playing.iter().map(|p| p.app.as_str()).collect();
        assert_eq!(names, ["Zen", "film"]);
    }

    #[test]
    fn follows_things_disappearing() {
        let mut s = snapshot();
        assert!(s.filter_connected("impulse_eq_1"));
        s.update(vec![json!({ "id": 7, "info": null })]);
        assert!(!s.filter_connected("impulse_eq_1"));
        s.update(vec![json!({ "id": 2, "info": null })]);
        assert!(s.filters().is_empty());
    }
}
