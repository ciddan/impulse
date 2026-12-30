//! The heads and rooms on this computer, and the files PipeWire needs of them.
//!
//! ```text
//! surround/recordings/<name>.wav          as downloaded, or the user's own
//! surround/prepared/<head>__<room>/       head.wav, room.wav and info.json
//! ```

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use impulse_core::ash;
use impulse_core::heads::Fit;
use impulse_core::surround::{write_ears, Balance, Recording};
use serde::{Deserialize, Serialize};

/// Change this when files are prepared differently, so old ones are replaced.
const VERSION: u32 = 1;

/// What the filter for films is made of.
#[derive(Debug, Clone, PartialEq)]
pub struct Prepared {
    pub head: PathBuf,
    pub room: Option<PathBuf>,
    /// When the LFE channel arrives, as a sample number, and how loud.
    pub bass: (usize, f64),
    pub balance: Balance,
}

#[derive(Serialize, Deserialize)]
struct Info {
    version: u32,
    bass: (usize, f64),
    balance: Balance,
}

pub fn recording_file(data_dir: &Path, name: &str) -> PathBuf {
    data_dir
        .join("surround/recordings")
        .join(format!("{name}.wav"))
}

/// Get a recording, unless it is here already: some come with Impulse, others are
/// downloaded.
pub async fn fetch(data_dir: &Path, name: &str) -> Result<()> {
    let file = recording_file(data_dir, name);
    if !file.is_file() {
        let bytes = match Fit::find(name) {
            Some(fit) => fit.recording(),
            None => ash::download(name).await?,
        };
        store(&file, &bytes)?;
    }
    Ok(())
}

/// Keep a recording if it is usable, and never half of one.
fn store(file: &Path, bytes: &[u8]) -> Result<()> {
    let folder = file.parent().unwrap();
    fs::create_dir_all(folder).with_context(|| format!("create {}", folder.display()))?;
    let tmp = file.with_extension("tmp");
    fs::write(&tmp, bytes).with_context(|| format!("write {}", tmp.display()))?;
    if let Err(e) = Recording::read(&tmp) {
        let _ = fs::remove_file(&tmp);
        return Err(e.context("That recording can't be used"));
    }
    fs::rename(&tmp, file).with_context(|| format!("replace {}", file.display()))
}

/// Add a recording of the user's own, and return its name.
pub fn add_own(data_dir: &Path, file: &Path) -> Result<String> {
    let bytes = fs::read(file).with_context(|| format!("read {}", file.display()))?;
    let stem = file.file_stem().and_then(|s| s.to_str());
    let stem = stem.unwrap_or("My recording");
    for n in 1..100 {
        let name = match n {
            1 => stem.to_string(),
            n => format!("{stem} {n}"),
        };
        let stored = recording_file(data_dir, &name);
        if comes_with_impulse(&name) {
            continue;
        }
        match fs::read(&stored) {
            Ok(there) if there == bytes => return Ok(name),
            // Another file by the same name.
            Ok(_) => {}
            Err(_) => {
                store(&stored, &bytes)?;
                return Ok(name);
            }
        }
    }
    bail!("There are too many files called {stem}")
}

fn comes_with_impulse(name: &str) -> bool {
    ash::has(name) || Fit::find(name).is_some()
}

/// Names of the user's own recordings, each both a head and a room.
pub fn own(data_dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(data_dir.join("surround/recordings"))
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter_map(|f| Some(f.strip_suffix(".wav")?.to_string()))
        .filter(|name| !comes_with_impulse(name))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// The files for a head and maybe a room, made the first time they are needed.
pub fn prepare(data_dir: &Path, head: &str, room: Option<&str>) -> Result<Prepared> {
    let folder = data_dir
        .join("surround/prepared")
        .join(format!("{head}__{}", room.unwrap_or("")));
    let info = match read_info(&folder) {
        Some(info) => info,
        None => make(data_dir, head, room, &folder)?,
    };
    Ok(Prepared {
        head: folder.join("head.wav"),
        room: room.map(|_| folder.join("room.wav")),
        bass: info.bass,
        balance: info.balance,
    })
}

/// `info.json` is written last, so if it is there, so is the rest.
fn read_info(folder: &Path) -> Option<Info> {
    let raw = fs::read(folder.join("info.json")).ok()?;
    let info: Info = serde_json::from_slice(&raw).ok()?;
    (info.version == VERSION).then_some(info)
}

fn make(data_dir: &Path, head: &str, room: Option<&str>, folder: &Path) -> Result<Info> {
    let read = |name: &str| Recording::read(&recording_file(data_dir, name));
    let head = read(head)?;
    fs::create_dir_all(folder).with_context(|| format!("create {}", folder.display()))?;
    write_ears(&folder.join("head.wav"), head.rate, &head.head)?;
    let mut balance = Balance::default();
    if let Some(room) = room {
        let room = read(room)?;
        if room.rate != head.rate {
            bail!(
                "The head is recorded at {} Hz and the room at {} Hz. They need to be the same.",
                head.rate,
                room.rate
            );
        }
        write_ears(&folder.join("room.wav"), room.rate, &room.room)?;
        balance = Balance::new(&head, &room);
    }
    let info = Info {
        version: VERSION,
        bass: head.bass,
        balance,
    };
    let raw = serde_json::to_string(&info)?;
    crate::settings::write_atomic(&folder.join("info.json"), &raw)?;
    Ok(info)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use impulse_core::surround::CHANNELS;

    pub const HEAD: &str = "a head";
    pub const ROOM: &str = "a room";

    /// A folder with one recording without a room, and one with an echo.
    pub fn recordings(test: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-files/linux")
            .join(test);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("surround/recordings")).unwrap();
        for (name, echo) in [(HEAD, 0.0), (ROOM, 0.5)] {
            let mut ears = vec![vec![0.0; 4800]; CHANNELS];
            for ear in &mut ears {
                (ear[50], ear[4000]) = (1.0, echo);
            }
            write_ears(&recording_file(&dir, name), 48000, &ears).unwrap();
        }
        dir
    }

    #[test]
    fn files_are_made_once() {
        let dir = recordings("prepare");
        let made = prepare(&dir, HEAD, Some(ROOM)).unwrap();
        assert!(made.head.is_file() && made.room.as_ref().unwrap().is_file());
        // The recordings aren't needed any more.
        fs::remove_dir_all(dir.join("surround/recordings")).unwrap();
        let again = prepare(&dir, HEAD, Some(ROOM)).unwrap();
        assert_eq!((again.bass, &again.room), (made.bass, &made.room));
        let all = impulse_core::surround::Amount {
            room: 1.0,
            voices: 1.0,
            bass: true,
        };
        let gains = [&made, &again].map(|p| p.balance.gain_db(all));
        assert!(gains[0] < -0.5 && (gains[0] - gains[1]).abs() < 1e-9);
        assert!(prepare(&dir, HEAD, None).is_err());
    }

    #[test]
    fn own_files_are_checked_and_never_mixed_up() {
        let dir = recordings("own-recordings");
        let elsewhere = dir.join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        let file = elsewhere.join("Me.wav");
        fs::copy(recording_file(&dir, HEAD), &file).unwrap();
        assert_eq!(add_own(&dir, &file).unwrap(), "Me");
        assert_eq!(add_own(&dir, &file).unwrap(), "Me");
        fs::copy(recording_file(&dir, ROOM), &file).unwrap();
        assert_eq!(add_own(&dir, &file).unwrap(), "Me 2");
        assert_eq!(own(&dir), [HEAD, ROOM, "Me", "Me 2"]);
        fs::write(&file, "not audio").unwrap();
        assert!(add_own(&dir, &file).is_err());
        assert_eq!(own(&dir).len(), 4, "nothing is left of a bad file");
    }

    #[test]
    fn heads_from_the_guide_need_no_download() {
        let dir = recordings("guide-head");
        let head = &Fit::new(3).at_height(-20).id();
        let fetching = relm4::tokio::runtime::Runtime::new().unwrap();
        fetching.block_on(fetch(&dir, head)).unwrap();
        assert!(prepare(&dir, head, None).unwrap().head.is_file());
        assert_eq!(own(&dir), [HEAD, ROOM], "it isn't the user's own file");
    }

    #[test]
    fn half_finished_files_are_made_again() {
        let dir = recordings("prepare-again");
        let made = prepare(&dir, HEAD, None).unwrap();
        assert!(made.room.is_none());
        fs::write(made.head.with_file_name("info.json"), "{").unwrap();
        fs::write(&made.head, "").unwrap();
        prepare(&dir, HEAD, None).unwrap();
        assert!(made.head.metadata().unwrap().len() > 1000);
    }
}
