//! The heads and rooms on this computer.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use impulse_core::ash;
use impulse_core::heads::Fit;
use impulse_core::surround::Recording;

/// As downloaded, or the user's own.
fn folder(data_dir: &Path) -> PathBuf {
    data_dir.join("surround").join("recordings")
}

fn file(data_dir: &Path, name: &str) -> PathBuf {
    folder(data_dir).join(format!("{name}.wav"))
}

pub fn read(data_dir: &Path, name: &str) -> Result<Recording> {
    Recording::read(&file(data_dir, name))
}

/// Get a recording, unless it is here already: some come with Impulse, others are
/// downloaded.
pub async fn fetch(data_dir: &Path, name: &str) -> Result<()> {
    let file = file(data_dir, name);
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
    let usable = Recording::read(&tmp).and_then(|recording| match recording.rate {
        super::RATE => Ok(()),
        rate => bail!(
            "It is made at {rate} Hz, and Impulse needs {} Hz",
            super::RATE
        ),
    });
    if let Err(e) = usable {
        let _ = fs::remove_file(&tmp);
        return Err(e.context("That recording can't be used"));
    }
    fs::rename(&tmp, file).with_context(|| format!("replace {}", file.display()))
}

/// Add a recording of the user's own, and return its name.
pub fn add_own(data_dir: &Path, from: &Path) -> Result<String> {
    let bytes = fs::read(from).with_context(|| format!("read {}", from.display()))?;
    let stem = from.file_stem().and_then(|s| s.to_str());
    let stem = stem.unwrap_or("My recording");
    for n in 1..100 {
        let name = match n {
            1 => stem.to_string(),
            n => format!("{stem} {n}"),
        };
        if comes_with_impulse(&name) {
            continue;
        }
        let stored = file(data_dir, &name);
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
    let mut names: Vec<String> = fs::read_dir(folder(data_dir))
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter_map(|f| Some(f.strip_suffix(".wav")?.to_string()))
        .filter(|name| !comes_with_impulse(name))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_files_are_kept_once_and_only_if_they_work() {
        let dir = crate::test_dir("recordings");
        let mine = dir.join("Mine.wav");
        fs::write(&mine, Fit::new(0).recording()).unwrap();
        assert_eq!(add_own(&dir, &mine).unwrap(), "Mine");
        assert_eq!(add_own(&dir, &mine).unwrap(), "Mine");
        fs::write(&mine, Fit::new(1).recording()).unwrap();
        assert_eq!(add_own(&dir, &mine).unwrap(), "Mine 2");
        let bad = dir.join("Bad.wav");
        fs::write(&bad, "nothing").unwrap();
        assert!(add_own(&dir, &bad).is_err());
        assert_eq!(own(&dir), ["Mine", "Mine 2"]);
        assert!(read(&dir, "Mine 2").is_ok());
    }

    #[test]
    fn a_head_that_comes_with_impulse_needs_no_network() {
        let dir = crate::test_dir("recordings-head");
        let id = Fit::new(0).at_height(-10).id();
        let runtime = tokio::runtime::Builder::new_current_thread().build();
        runtime.unwrap().block_on(fetch(&dir, &id)).unwrap();
        assert!(read(&dir, &id).is_ok());
        assert!(own(&dir).is_empty());
    }
}
