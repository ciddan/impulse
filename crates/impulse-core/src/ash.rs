//! The heads and rooms Impulse offers, from the ASH Listening Set by Shanon
//! Pearce (CC BY-NC-SA 4.0). They are downloaded one at a time when picked.

use anyhow::{bail, Context, Result};

use crate::autoeq::client;

pub const CREDIT: &str = "Recordings: ASH Listening Set by Shanon Pearce, CC BY-NC-SA 4.0";
const BASE: &str =
    "https://raw.githubusercontent.com/ShanonPearce/ASH-Listening-Set/main/HeSuVi/hrir";

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Room {
    /// The recording's file name, without `.wav`.
    pub id: &'static str,
    pub name: &'static str,
    pub kind: &'static str,
    /// How long a sound takes to die away, in milliseconds.
    pub echo_ms: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Head {
    pub id: &'static str,
    pub name: &'static str,
    pub kind: &'static str,
}

const fn room(id: &'static str, name: &'static str, kind: &'static str, echo_ms: u32) -> Room {
    Room {
        id,
        name,
        kind,
        echo_ms,
    }
}

const fn head(id: &'static str, name: &'static str, kind: &'static str) -> Head {
    Head { id, name, kind }
}

/// All made in the same room, so only the head differs.
pub const HEADS: [Head; 4] = [
    head("_Studio_C_KEMAR-N", "KEMAR", "Measuring dummy, normal ears"),
    head("_Studio_C_KEMAR-L", "KEMAR, Large Ears", "Measuring dummy"),
    head("_Studio_C_KU100", "Neumann KU 100", "Recording head"),
    head("_Studio_C_TYPE4128", "Brüel & Kjær 4128", "Measuring dummy"),
];

/// From the shortest echo to the longest. Rooms recorded with several heads are
/// here once: Impulse doesn't use the head in them.
#[rustfmt::skip]
pub const ROOMS: [Room; 47] = [
    room("_Control_Room_1", "Control Room 1", "Broadcast control room, Cologne", 235),
    room("_Listening_Room_Salford", "Salford Listening Room", "Listening room, University of Salford", 256),
    room("_Control_Room_7", "Control Room 7", "Broadcast control room, Cologne", 266),
    room("_Room_Calypso", "Room Calypso", "Listening room, TU Berlin", 306),
    room("_Small_Room_D", "Small Room D", "Small virtual room", 332),
    room("_ASH_Listening_Room_KEMAR-N", "ASH Listening Room", "Virtual listening room", 350),
    room("_Office", "Office", "Medium-sized office, University of Surrey", 351),
    room("_Small_Room_H", "Small Room H", "Small virtual room", 353),
    room("_Classroom", "Classroom", "Classroom, University of Surrey", 363),
    room("_Room_Spirit_Less_Reverb", "Room Spirit, Less Echo", "Small meeting room, TU Berlin", 367),
    room("_Small_Room_A", "Small Room A", "Small virtual room", 368),
    room("_Small_Room_E", "Small Room E", "Small virtual room", 368),
    room("_Small_Room_C", "Small Room C", "Small virtual room", 370),
    room("_Small_Room_B", "Small Room B", "Small virtual room", 376),
    room("_Coupled_Rooms", "Coupled Rooms", "Laboratory next to an echo chamber, RWTH Aachen", 379),
    room("_Room_HU201_Less_Reverb", "Room HU201, Less Echo", "Seminar room, TU Ilmenau", 383),
    room("_Laboratory_Pos_1", "Laboratory, Position 1", "Virtual laboratory", 384),
    room("_Laboratory_Pos_2", "Laboratory, Position 2", "Virtual laboratory", 384),
    room("_Small_Broadcast_Studio_Less_Reverb", "Small Broadcast Studio, Less Echo", "Broadcast studio, Cologne", 388),
    room("_Studio_B", "Studio B", "Virtual studio", 393),
    room("_Small_Room_I", "Small Room I", "Small virtual room", 397),
    room("_Seminar_Room_Surrey_Less_Reverb", "Surrey Seminar Room, Less Echo", "Seminar room, University of Surrey", 399),
    room("_Rehab_Room", "Rehabilitation Room", "Hearing clinic room, TU Ilmenau", 399),
    room("_Small_Room_K_KEMAR-N_Pos_1", "Small Room K, Position 1", "Small virtual room", 402),
    room("_Small_Room_K_KEMAR-N_Pos_2", "Small Room K, Position 2", "Small virtual room", 402),
    room("_Conference_Room_Pos_1", "Conference Room, Position 1", "Small conference room, TU Ilmenau", 403),
    room("_Conference_Room_Pos_2", "Conference Room, Position 2", "Small conference room, TU Ilmenau", 403),
    room("_Conference_Room_Pos_3", "Conference Room, Position 3", "Small conference room, TU Ilmenau", 403),
    room("_Studio_A", "Studio A", "Virtual studio", 408),
    room("_Adream_Lab_Less_Reverb", "Adream Laboratory, Less Echo", "Apartment-like laboratory, Toulouse", 414),
    room("_TV_Studio_Less_Reverb", "TV Studio, Less Echo", "TV studio, TU Ilmenau", 421),
    room("_Room_Auditorium_3_Less_Reverb", "Auditorium 3, Less Echo", "Lecture room, TU Berlin", 422),
    room("_Small_Room_J_KU100", "Small Room J", "Small virtual room", 427),
    room("_Small_Room_G_KU100", "Small Room G", "Small virtual room", 428),
    room("_Small_Room_F", "Small Room F", "Small virtual room", 433),
    room("_Seminar_Room_TUI", "Ilmenau Seminar Room", "Seminar room, TU Ilmenau", 438),
    room("_Studio_C_KEMAR-N", "Studio C", "Virtual studio", 440),
    room("_Audio_Lab_Absorbers", "Audio Lab, With Absorbers", "Audio laboratory, University of Rostock", 442),
    room("_Audio_Lab_No_Absorbers", "Audio Lab, Without Absorbers", "Audio laboratory, University of Rostock", 442),
    room("_Lecture_Room", "Lecture Room", "Virtual lecture room", 458),
    room("_Room_Spirit_More_Reverb", "Room Spirit, More Echo", "Small meeting room, TU Berlin", 543),
    room("_TV_Studio_More_Reverb", "TV Studio, More Echo", "TV studio, TU Ilmenau", 585),
    room("_Seminar_Room_Surrey_More_Reverb", "Surrey Seminar Room, More Echo", "Seminar room, University of Surrey", 654),
    room("_Room_HU201_More_Reverb", "Room HU201, More Echo", "Seminar room, TU Ilmenau", 688),
    room("_Small_Broadcast_Studio_More_Reverb", "Small Broadcast Studio, More Echo", "Broadcast studio, Cologne", 697),
    room("_Adream_Lab_More_Reverb", "Adream Laboratory, More Echo", "Apartment-like laboratory, Toulouse", 702),
    room("_Room_Auditorium_3_More_Reverb", "Auditorium 3, More Echo", "Lecture room, TU Berlin", 738),
];

/// Whether a recording is one of these, so it can be downloaded.
pub fn has(id: &str) -> bool {
    HEADS.iter().any(|h| h.id == id) || ROOMS.iter().any(|r| r.id == id)
}

/// Download one recording, about 2 MB.
pub async fn download(id: &str) -> Result<Vec<u8>> {
    if !has(id) {
        bail!("There is no recording called {id}");
    }
    let reply = client()?
        .get(format!("{BASE}/{id}.wav"))
        .send()
        .await
        .context("download the recording")?;
    if !reply.status().is_success() {
        bail!("Downloading the recording failed: {}", reply.status());
    }
    Ok(reply
        .bytes()
        .await
        .context("download the recording")?
        .to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rooms_are_sorted_and_only_there_once() {
        assert!(ROOMS.is_sorted_by_key(|r| r.echo_ms));
        for (n, r) in ROOMS.iter().enumerate() {
            let same = |other: &Room| other.id == r.id || other.name == r.name;
            assert!(!ROOMS[n + 1..].iter().any(same), "{}", r.name);
            // They go into addresses and file names as they are.
            let plain = |c: char| c.is_ascii_alphanumeric() || "_-".contains(c);
            assert!(r.id.chars().all(plain), "{}", r.id);
        }
    }
}
