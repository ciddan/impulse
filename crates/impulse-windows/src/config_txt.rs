//! Equalizer APO's own `config.txt`. It belongs to the user: Impulse adds one
//! line to it, and turns other lines off only when asked to.
//!
//! The file is handled as bytes, because Equalizer APO takes any mix of UTF-8
//! and the system's own encoding. Whatever Impulse doesn't change stays exactly
//! as it was, line endings included.

use std::path::{Path, PathBuf};
use std::{fs, io};

use serde::{Deserialize, Serialize};

const INCLUDE_LINE: &str = "Include: Impulse\\Impulse.txt";
/// From when the app was briefly called WinAutoConv.
const LEGACY_INCLUDE_LINE: &str = "Include: WinAutoConv\\WinAutoConv.txt";
/// Put before each line Impulse turns off, which makes it a comment.
const OFF_MARKER: &[u8] = b"# [Impulse] ";
const BOM: &[u8] = b"\xEF\xBB\xBF";

/// The filters in the `example.txt` that comes with Equalizer APO.
const EXAMPLE_FILTERS: [&str; 2] = [
    "ON PK Fc 20.0 Hz Gain 4.0 dB Q 1.00",
    "ON PK Fc 45.0 Hz Gain 2.0 dB Q 1.00",
];

/// EQ in `config.txt` that isn't Impulse's, and works on top of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OtherEq {
    pub lines: Vec<String>,
    /// It is the example a new Equalizer APO comes with, untouched.
    pub is_example: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConfigTxt {
    has_bom: bool,
    body: Vec<u8>,
}

impl ConfigTxt {
    /// Read the file. A missing one counts as empty, but one that can't be read
    /// is an error, so that it never gets replaced.
    pub fn read(file: &Path) -> io::Result<Self> {
        match fs::read(file) {
            Ok(bytes) => Ok(Self::from_bytes(&bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    pub fn write(&self, file: &Path) -> io::Result<()> {
        fs::write(file, self.to_bytes())
    }

    /// Save a copy in `dir`, next to any earlier copies that differ.
    pub fn back_up(&self, dir: &Path) -> io::Result<PathBuf> {
        fs::create_dir_all(dir)?;
        let mut number = 1;
        loop {
            let file = dir.join(match number {
                1 => "config-backup.txt".to_string(),
                n => format!("config-backup-{n}.txt"),
            });
            match fs::read(&file) {
                Ok(bytes) if bytes == self.to_bytes() => return Ok(file),
                Ok(_) => number += 1,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    self.write(&file)?;
                    return Ok(file);
                }
                Err(e) => return Err(e),
            }
        }
    }

    fn from_bytes(bytes: &[u8]) -> Self {
        let body = bytes.strip_prefix(BOM);
        Self {
            has_bom: body.is_some(),
            body: body.unwrap_or(bytes).to_vec(),
        }
    }

    fn to_bytes(&self) -> Vec<u8> {
        let bom = if self.has_bom { BOM } else { b"" };
        [bom, &self.body].concat()
    }

    /// Every line, with its line ending.
    fn lines(&self) -> impl Iterator<Item = &[u8]> {
        self.body.split_inclusive(|&b| b == b'\n')
    }

    pub fn has_include(&self) -> bool {
        self.lines().any(|l| is(l, INCLUDE_LINE))
    }

    /// Make sure Impulse's own file is included, and its old one isn't.
    pub fn add_include(&mut self) {
        self.body = self
            .lines()
            .filter(|l| !is(l, LEGACY_INCLUDE_LINE))
            .collect::<Vec<_>>()
            .concat();
        if self.has_include() {
            return;
        }
        let newline: &[u8] = if self.body.windows(2).any(|w| w == b"\r\n") {
            b"\r\n"
        } else {
            b"\n"
        };
        if !self.body.is_empty() && !self.body.ends_with(b"\n") {
            self.body.extend(newline);
        }
        self.body.extend(INCLUDE_LINE.as_bytes());
        self.body.extend(newline);
    }

    /// The EQ that works on top of Impulse's. `example_txt` is the content of
    /// the file by that name, which the default `config.txt` includes.
    pub fn other_eq(&self, example_txt: &[u8]) -> Option<OtherEq> {
        let lines: Vec<String> = self.lines().filter(|l| is_other(l)).map(text).collect();
        (!lines.is_empty()).then(|| OtherEq {
            is_example: is_default(&lines) && is_default_example(example_txt),
            lines,
        })
    }

    pub fn turn_off_other_eq(&mut self) {
        self.body = self
            .lines()
            .flat_map(|l| [if is_other(l) { OFF_MARKER } else { b"" }, l])
            .collect::<Vec<_>>()
            .concat();
    }

    pub fn is_other_eq_off(&self) -> bool {
        self.lines().any(|l| l.starts_with(OFF_MARKER))
    }

    pub fn turn_on_other_eq(&mut self) {
        self.body = self
            .lines()
            .map(|l| l.strip_prefix(OFF_MARKER).unwrap_or(l))
            .collect::<Vec<_>>()
            .concat();
    }
}

fn is(line: &[u8], other: &str) -> bool {
    line.trim_ascii().eq_ignore_ascii_case(other.as_bytes())
}

/// Whether a line does something, and isn't Impulse's. Equalizer APO skips
/// lines without a colon.
fn is_other(line: &[u8]) -> bool {
    let line = line.trim_ascii();
    line.contains(&b':')
        && !line.starts_with(b"#")
        && !is(line, INCLUDE_LINE)
        && !is(line, LEGACY_INCLUDE_LINE)
}

/// A line to show to the user. What isn't UTF-8 is read as Latin-1, which is
/// close enough to the usual system encodings.
fn text(line: &[u8]) -> String {
    let line = line.trim_ascii();
    match std::str::from_utf8(line) {
        Ok(s) => s.to_string(),
        Err(_) => line.iter().map(|&b| b as char).collect(),
    }
}

/// Whether these are the lines a new Equalizer APO comes with: a preamp, the
/// example, and a graphic EQ with every band at zero.
fn is_default(lines: &[String]) -> bool {
    let [preamp, include, graphic_eq] = lines else {
        return false;
    };
    let flat = |bands: &str| {
        bands
            .split(';')
            .all(|band| matches!(band.split_whitespace().collect::<Vec<_>>()[..], [_, "0"]))
    };
    preamp == "Preamp: -6 dB"
        && include == "Include: example.txt"
        && graphic_eq.strip_prefix("GraphicEQ:").is_some_and(flat)
}

fn is_default_example(example_txt: &[u8]) -> bool {
    let content = text(example_txt).replace(',', ".");
    content
        .lines()
        .filter_map(|l| l.split_once(':'))
        .map(|(_, filter)| filter.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|filter| filter.starts_with("ON "))
        .eq(EXAMPLE_FILTERS)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEFAULT: &str =
        "Preamp: -6 dB\r\nInclude: example.txt\r\nGraphicEQ: 25 0; 40 0; 63 0\r\n";
    const EXAMPLE: &str = "Filter Settings file\r\n\r\nNotes:Simple bass boost\r\n\
        Filter  1: ON  PK       Fc    20,0 Hz  Gain   4,0 dB  Q  1,00\r\n\
        Filter  2: ON  PK       Fc    45,0 Hz  Gain   2,0 dB  Q  1,00\r\n\
        Filter  3: OFF None\r\n";
    /// "Högtalare" in Windows' own encoding, which isn't valid UTF-8.
    const ANSI: &[u8] = b"Device: H\xF6gtalare\r\nPreamp: -3 dB\r\n";

    fn config(content: &str) -> ConfigTxt {
        ConfigTxt::from_bytes(content.as_bytes())
    }

    fn other(content: &str) -> Option<OtherEq> {
        config(content).other_eq(EXAMPLE.as_bytes())
    }

    fn with_include(mut config: ConfigTxt) -> Vec<u8> {
        config.add_include();
        config.to_bytes()
    }

    fn test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("impulse-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn recognises_the_example_of_a_new_equalizer_apo() {
        let eq = other(&format!("{DEFAULT}{INCLUDE_LINE}\r\n")).unwrap();
        assert!(eq.is_example);
        assert_eq!(eq.lines.len(), 3);
    }

    #[test]
    fn a_changed_example_is_the_users_own() {
        for changed in [
            DEFAULT.replace("-6", "-4"),
            DEFAULT.replace("40 0", "40 2"),
            format!("{DEFAULT}Filter: ON PK Fc 50 Hz Gain -3 dB Q 1\r\n"),
        ] {
            assert!(!other(&changed).unwrap().is_example, "{changed}");
        }
        let example = EXAMPLE.replace("4,0", "9,0");
        let eq = config(DEFAULT).other_eq(example.as_bytes()).unwrap();
        assert!(!eq.is_example);
        assert!(!config(DEFAULT).other_eq(b"").unwrap().is_example);
    }

    #[test]
    fn finds_a_setup_like_peace() {
        let eq = other(&format!("Include: peace.txt\n{INCLUDE_LINE}\n")).unwrap();
        assert_eq!(eq.lines, ["Include: peace.txt"]);
        assert!(!eq.is_example);
    }

    #[test]
    fn comments_blanks_and_our_own_lines_are_not_eq() {
        for content in [
            "",
            "# Preamp: -6 dB\n\n   \n  # Include: peace.txt\nno colon here\n",
            "Include: Impulse\\Impulse.txt\r\n",
            "include: impulse\\impulse.txt\nInclude: WinAutoConv\\WinAutoConv.txt\n",
        ] {
            assert_eq!(other(content), None, "{content}");
        }
    }

    #[test]
    fn turning_off_leaves_nothing_active_but_impulse() {
        let mut c = config(&format!(
            "# Mine\r\n{DEFAULT}\r\n{INCLUDE_LINE}\r\n  Preamp: -1 dB"
        ));
        assert!(!c.is_other_eq_off());
        c.turn_off_other_eq();
        assert!(c.is_other_eq_off() && c.has_include());
        assert_eq!(c.other_eq(EXAMPLE.as_bytes()), None);
        assert_eq!(
            String::from_utf8(c.to_bytes()).unwrap(),
            "# Mine\r\n\
             # [Impulse] Preamp: -6 dB\r\n\
             # [Impulse] Include: example.txt\r\n\
             # [Impulse] GraphicEQ: 25 0; 40 0; 63 0\r\n\
             \r\n\
             Include: Impulse\\Impulse.txt\r\n\
             # [Impulse]   Preamp: -1 dB"
        );

        let once = c.clone();
        c.turn_off_other_eq();
        assert_eq!(c, once);
    }

    #[test]
    fn turning_it_back_on_restores_every_byte() {
        for content in [
            DEFAULT.as_bytes(),
            ANSI,
            b"\xEF\xBB\xBFPreamp: -6 dB\nInclude: peace.txt",
            b"# mine\n\n  Preamp: -1 dB\r\nmixed: endings\n",
        ] {
            let before = ConfigTxt::from_bytes(content);
            let mut c = before.clone();
            c.turn_off_other_eq();
            assert_ne!(c, before);
            assert_eq!(c.other_eq(b""), None);
            c.turn_on_other_eq();
            assert_eq!(c.to_bytes(), content);
        }
    }

    #[test]
    fn including_impulse_keeps_everything_else() {
        let ours = |newline: &str| format!("{INCLUDE_LINE}{newline}").into_bytes();
        assert_eq!(with_include(config("")), ours("\n"));
        assert_eq!(
            with_include(config("Preamp: -6 dB")),
            [b"Preamp: -6 dB\n".to_vec(), ours("\n")].concat()
        );
        assert_eq!(
            with_include(ConfigTxt::from_bytes(ANSI)),
            [ANSI.to_vec(), ours("\r\n")].concat()
        );

        let done = format!("a: b\r\n{INCLUDE_LINE}\r\nc: d");
        assert_eq!(with_include(config(&done)), done.as_bytes());

        let legacy = format!("a: b\r\n{LEGACY_INCLUDE_LINE}\r\nc: d\r\n");
        assert_eq!(
            with_include(config(&legacy)),
            [b"a: b\r\nc: d\r\n".to_vec(), ours("\r\n")].concat()
        );
    }

    #[test]
    fn lines_in_the_systems_encoding_are_readable() {
        let eq = ConfigTxt::from_bytes(ANSI).other_eq(b"").unwrap();
        assert_eq!(eq.lines, ["Device: Högtalare", "Preamp: -3 dB"]);
    }

    #[test]
    fn a_missing_file_is_empty_but_an_unreadable_one_is_an_error() {
        let dir = test_dir("read-config");
        assert_eq!(
            ConfigTxt::read(&dir.join("config.txt")).unwrap(),
            ConfigTxt::default()
        );
        // A folder can't be read as a file.
        assert!(ConfigTxt::read(&dir).is_err());
    }

    #[test]
    fn backups_never_replace_each_other() {
        let dir = test_dir("back-up-config").join("Impulse");
        let (first, second) = (config("a: 1\n"), config("a: 2\n"));
        let file = first.back_up(&dir).unwrap();
        assert_eq!(first.back_up(&dir).unwrap(), file);
        let other_file = second.back_up(&dir).unwrap();
        assert_ne!(other_file, file);
        assert_eq!(ConfigTxt::read(&file).unwrap(), first);
        assert_eq!(ConfigTxt::read(&other_file).unwrap(), second);
    }
}
