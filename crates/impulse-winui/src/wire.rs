//! What the tray process and the window tell each other: one JSON message per
//! line, over the window's input and output.

use std::path::PathBuf;

use impulse_core::autoeq::{HeadphoneEntry, IndexCache};
use impulse_core::curves::CurveData;
use impulse_windows::engine::Status;
use impulse_windows::surround::{self, Listen};
use serde::{Deserialize, Serialize};

use crate::updater::Offer;

/// From the window: something the user wants.
#[derive(Debug, Serialize, Deserialize)]
pub struct Request {
    /// Comes back in `News::Answer`.
    pub id: u64,
    pub ask: Ask,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Ask {
    /// The current status.
    Status,
    /// The list of headphones, fetched again if `refresh` is set.
    Headphones {
        refresh: bool,
    },
    /// The curves of a device's profile.
    Curve {
        guid: String,
    },
    SetEq(bool),
    Apply {
        guid: String,
        device: String,
        headphone: HeadphoneEntry,
    },
    /// Use the user's own impulse response.
    ApplyFile {
        guid: String,
        device: String,
        file: PathBuf,
    },
    RemoveProfile {
        guid: String,
    },
    SetBass {
        guid: String,
        gain_db: f32,
        fc: f32,
    },
    SetHeadroom(f32),
    PreventDistortion(bool),
    StartWithWindows(bool),
    SetUpInclude,
    KeepOtherEq {
        lines: Vec<String>,
    },
    TurnOffOtherEq {
        lines: Vec<String>,
    },
    TurnOnOtherEq,
    OpenDeviceSelector,
    Surround(bool),
    /// Which device has the headphones.
    SurroundHeadphones {
        guid: String,
    },
    /// Send all of Windows' sound through Surround.
    AllSound(bool),
    Listen(Listen),
    Head(String),
    Room(Option<String>),
    /// Use a recording of the user's own, as a room or as a head.
    OwnRecording {
        file: PathBuf,
        as_room: bool,
    },
    RoomAmount(f32),
    RoomVoices(f32),
    RoomBass(bool),
    InstallUpdate,
    /// The window has come to the front, after `News::Show`.
    Shown,
}

impl Ask {
    /// Whether this replaces an earlier one, as when a slider moves on.
    pub fn replaces(&self, earlier: &Ask) -> bool {
        match (self, earlier) {
            (Ask::SetHeadroom(_), Ask::SetHeadroom(_))
            | (Ask::RoomAmount(_), Ask::RoomAmount(_))
            | (Ask::RoomVoices(_), Ask::RoomVoices(_)) => true,
            (Ask::SetBass { guid: a, .. }, Ask::SetBass { guid: b, .. }) => a == b,
            _ => false,
        }
    }

    pub fn is_slider(&self) -> bool {
        matches!(
            self,
            Ask::SetHeadroom(_) | Ask::SetBass { .. } | Ask::RoomAmount(_) | Ask::RoomVoices(_)
        )
    }
}

/// From the tray process.
#[derive(Debug, Serialize, Deserialize)]
pub enum News {
    /// Sent whenever something changed, and before each answer.
    Status {
        status: Box<Status>,
        surround: Box<surround::View>,
        starts_with_windows: bool,
        update: Option<Offer>,
    },
    Headphones(IndexCache),
    Curve {
        guid: String,
        curve: Option<Box<CurveData>>,
    },
    /// A request is finished, or wasn't possible.
    Answer {
        id: u64,
        error: Option<String>,
    },
    /// Missing files are back, so a curve can be another one now.
    Repaired,
    /// Come to the front.
    Show,
}

/// JSON has no infinity, and "not a number" would come out as nothing.
pub fn without_gaps(mut curve: CurveData) -> CurveData {
    for line in [
        &mut curve.eq,
        &mut curve.raw,
        &mut curve.smoothed,
        &mut curve.equalized_raw,
        &mut curve.equalized_smoothed,
        &mut curve.target,
    ] {
        line.retain(|(f, db)| f.is_finite() && db.is_finite());
    }
    if !curve.ir_preamp_db.is_finite() {
        curve.ir_preamp_db = 0.0;
    }
    curve
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_curve_with_gaps_arrives() {
        let curve = without_gaps(CurveData {
            raw: vec![(20.0, 1.0), (30.0, f32::NAN), (40.0, f32::INFINITY)],
            ir_preamp_db: f32::NEG_INFINITY,
            ..Default::default()
        });
        let line = serde_json::to_string(&News::Curve {
            guid: "{a}".into(),
            curve: Some(curve.into()),
        })
        .unwrap();
        assert!(!line.contains('\n'));
        let Ok(News::Curve {
            curve: Some(curve), ..
        }) = serde_json::from_str(&line)
        else {
            panic!("{line}");
        };
        assert_eq!(curve.raw, [(20.0, 1.0)]);
    }

    #[test]
    fn a_status_arrives_as_it_was() {
        let status = r#"{"eapo":{"installed":true,"config_dir":"C:\\x","install_dir":null,
            "include_installed":true,"other_eq":{"lines":["Preamp: -6 dB"],"is_example":false},
            "other_eq_off":false},"other_eq_kept":false,"devices":[{"id":"i","guid":"{a}",
            "name":"Högtalare","sample_rate":96000,"is_default":true,"apo_enabled":true,
            "assignment":{"source":"s","form":"f","name":"n","has_ir":true,"bass_gain_db":1.5,
            "bass_fc":100.0}}],"offline_assignments":[],"master_enabled":true,"headroom_db":-3.0,
            "compensate_shelf":true}"#;
        let before: serde_json::Value = serde_json::from_str(status).unwrap();
        let read: Status = serde_json::from_str(status).unwrap();
        assert_eq!(serde_json::to_value(&read).unwrap(), before);
    }

    #[test]
    fn only_the_same_slider_replaces() {
        let bass = |guid: &str| Ask::SetBass {
            guid: guid.into(),
            gain_db: 1.0,
            fc: 100.0,
        };
        assert!(Ask::SetHeadroom(-1.0).replaces(&Ask::SetHeadroom(-2.0)));
        assert!(bass("a").replaces(&bass("a")));
        assert!(!bass("a").replaces(&bass("b")));
        assert!(!bass("a").replaces(&Ask::SetHeadroom(-2.0)));
        assert!(!Ask::RoomAmount(0.5).replaces(&Ask::RoomVoices(0.5)));
        assert!(!Ask::SetEq(true).replaces(&Ask::SetEq(false)));
    }
}
