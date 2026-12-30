//! What earlier versions left behind, and what the first start of a new
//! version does.

use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// The files that came with this version, one per line, from the installer.
const FILES: &str = "files.txt";
/// The same list of the version before, which the installer keeps.
const OLD_FILES: &str = "files.old.txt";

/// Whether this version runs for the first time. Settings can't say so: their
/// file is shared with Impulse 1.x, which would lose it.
pub fn is_new_version(data_dir: &Path, version: &str) -> bool {
    let file = data_dir.join("last-version.txt");
    if fs::read_to_string(&file).is_ok_and(|last| last.trim() == version) {
        return false;
    }
    let saved = fs::create_dir_all(data_dir).and_then(|()| fs::write(&file, version));
    if let Err(e) = saved {
        // Then every start would look like the first.
        eprintln!("remember the version: {e}");
        return false;
    }
    true
}

/// Remove what isn't used any more. `program_dir` has the program, and
/// `cache_dir` is where Impulse keeps what it can do without.
pub fn remove(program_dir: &Path, cache_dir: &Path) {
    // Impulse 1.x showed a web page, and this was its browser's.
    for folder in ["EBWebView", "update"] {
        // Not there is how it should be, and in use can wait for the next start.
        let _ = fs::remove_dir_all(cache_dir.join(folder));
    }
    let _ = fs::remove_dir(cache_dir);
    remove_old_files(program_dir);
}

/// The installer replaces files and adds new ones, but never removes any.
fn remove_old_files(dir: &Path) {
    let read = |name: &str| fs::read_to_string(dir.join(name)).ok();
    let (Some(now), Some(before)) = (read(FILES), read(OLD_FILES)) else {
        return;
    };
    // Windows doesn't care about upper and lower case.
    let now: HashSet<String> = now.lines().map(|l| l.trim().to_lowercase()).collect();
    let mut kept = false;
    for line in before.lines().map(str::trim) {
        if now.contains(&line.to_lowercase()) {
            continue;
        }
        let Some(file) = inside(dir, line) else {
            continue;
        };
        if fs::remove_file(&file).is_err() && file.exists() {
            kept = true;
            continue;
        }
        // Its folder too, if it was the last one in there.
        if let Some(parent) = file.parent().filter(|parent| *parent != dir) {
            let _ = fs::remove_dir(parent);
        }
    }
    if !kept {
        let _ = fs::remove_file(dir.join(OLD_FILES));
    }
}

/// The file with this name, if it can't be anywhere else than in `dir`.
fn inside(dir: &Path, name: &str) -> Option<PathBuf> {
    let mut parts = Path::new(name).components().peekable();
    parts.peek()?;
    parts
        .all(|part| matches!(part, Component::Normal(_)))
        .then(|| dir.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-files/winui")
            .join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn put(dir: &Path, name: &str, text: &str) {
        let file = dir.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    #[test]
    fn a_version_is_new_once() {
        let dir = test_dir("version").join("not there yet");
        assert!(is_new_version(&dir, "2.0.0"));
        assert!(!is_new_version(&dir, "2.0.0"));
        assert!(is_new_version(&dir, "2.0.1"));
    }

    #[test]
    fn removes_only_what_the_old_version_brought() {
        let all = test_dir("files");
        let dir = all.join("Impulse");
        for name in [
            "impulse.exe",
            "New.dll",
            "old.dll",
            "xx-XX/old.mui",
            "mine.txt",
        ] {
            put(&dir, name, "x");
        }
        put(&all, "outside.txt", "x");
        put(&dir, FILES, "new.dll\r\n");
        let outside = all.join("outside.txt");
        put(
            &dir,
            OLD_FILES,
            &format!(
                "NEW.dll\r\nold.dll\nxx-XX/old.mui\n../outside.txt\n{}\n\n",
                outside.display()
            ),
        );
        remove_old_files(&dir);
        let left = |name: &str| dir.join(name).exists();
        assert!(left("impulse.exe") && left("New.dll") && left("mine.txt") && left(FILES));
        assert!(!left("old.dll") && !left("xx-XX") && !left(OLD_FILES));
        assert!(outside.exists());
    }

    #[test]
    fn an_interrupted_installation_removes_nothing() {
        let dir = test_dir("interrupted");
        put(&dir, "a.dll", "x");
        put(&dir, OLD_FILES, "a.dll\n");
        remove_old_files(&dir);
        assert!(dir.join("a.dll").exists() && dir.join(OLD_FILES).exists());
    }

    #[test]
    fn removes_the_old_browser_data() {
        let dir = test_dir("cache");
        put(&dir, "EBWebView/Default/data", "x");
        put(&dir, "update/setup.exe", "x");
        remove(&test_dir("cache-program"), &dir);
        assert!(!dir.exists());
    }
}
