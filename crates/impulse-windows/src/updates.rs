//! Finding, checking and running a newer installer. It's the file and the
//! signature that Impulse 1.x uses too, so both can come from either.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{bail, ensure, Context, Result};
use base64::prelude::{Engine as _, BASE64_STANDARD};
use minisign_verify::{PublicKey, Signature};
use semver::Version;
use serde::Deserialize;

/// The first one that's in the file is used, in this order.
const PLATFORMS: [&str; 2] = ["windows-x86_64-nsis", "windows-x86_64"];
/// Far more than an installer should ever be.
const MOST_BYTES: usize = 300 << 20;

/// Where updates come from, and the key that signs them.
#[derive(Clone)]
pub struct Source {
    pub address: String,
    pub key: String,
}

impl Default for Source {
    /// The release's own, unless it was built to rehearse an update.
    fn default() -> Self {
        let address = option_env!("IMPULSE_UPDATE_ADDRESS")
            .unwrap_or("https://github.com/ciddan/impulse/releases/latest/download/latest.json");
        let key = option_env!("IMPULSE_UPDATE_KEY").unwrap_or(
            "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDc5OTJBQUNDRUU5RTgwQkQKUldTOW\
             dKN3V6S3FTZVRuL1pEK0ZjbEpNKzVwcW9uNmhvVmhoMjRIQnZ1Tzlqa1JUWFNUM2Z5dGoK",
        );
        Self {
            address: address.into(),
            key: key.into(),
        }
    }
}

/// A newer version. Nothing in it is trusted until the signature is checked.
#[derive(Debug, Clone, PartialEq)]
pub struct Update {
    pub version: Version,
    url: String,
    signature: String,
}

#[derive(Deserialize)]
struct Latest {
    version: String,
    platforms: HashMap<String, Installer>,
}

#[derive(Deserialize)]
struct Installer {
    url: String,
    signature: String,
}

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent(concat!("Impulse/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(60))
        .build()?)
}

/// The newest version, if it's newer than `current`.
pub async fn check(source: &Source, current: &str) -> Result<Option<Update>> {
    let answer = client()?.get(&source.address).send().await?;
    let latest = answer.error_for_status()?.text().await?;
    newer(&latest, current, &source.address)
}

fn newer(latest: &str, current: &str, address: &str) -> Result<Option<Update>> {
    let mut latest: Latest = serde_json::from_str(latest).context("read latest.json")?;
    let version = Version::parse(latest.version.trim_start_matches('v'))?;
    if version.cmp_precedence(&Version::parse(current)?) != Ordering::Greater {
        return Ok(None);
    }
    let installer = PLATFORMS
        .iter()
        .find_map(|name| latest.platforms.remove(*name))
        .context("the new version has no Windows installer")?;
    ensure!(
        installer.url.starts_with("https://") || !address.starts_with("https://"),
        "the installer's address isn't secure"
    );
    Ok(Some(Update {
        version,
        url: installer.url,
        signature: installer.signature,
    }))
}

/// Download the installer to `folder`, if it's really ours.
pub async fn download(source: &Source, update: &Update, folder: &Path) -> Result<PathBuf> {
    let mut answer = client()?.get(&update.url).send().await?;
    answer.error_for_status_ref()?;
    let mut installer = Vec::new();
    while let Some(part) = answer.chunk().await? {
        installer.extend_from_slice(&part);
        ensure!(installer.len() <= MOST_BYTES, "the installer is too large");
    }
    verify(&installer, update, &source.key)?;
    std::fs::create_dir_all(folder)?;
    let file = folder.join(format!("Impulse_{}_x64-setup.exe", update.version));
    std::fs::write(&file, installer).context("save the installer")?;
    Ok(file)
}

fn verify(installer: &[u8], update: &Update, key: &str) -> Result<()> {
    let text = |encoded: &str| -> Result<String> {
        Ok(String::from_utf8(BASE64_STANDARD.decode(encoded.trim())?)?)
    };
    let key = PublicKey::decode(&text(key)?).context("read the update key")?;
    let signature = Signature::decode(&text(&update.signature)?).context("read the signature")?;
    key.verify(installer, &signature, true)
        .context("the installer isn't signed by Impulse's key")?;
    // The signature covers this too. Without it, an older installer could be
    // passed off as a new version.
    let signed = signature
        .trusted_comment()
        .split('\t')
        .find_map(|part| part.strip_prefix("version:"));
    match signed {
        Some(version) if version == update.version.to_string() => Ok(()),
        _ => bail!("the installer is signed as another version"),
    }
}

/// Run the installer, which ends Impulse, replaces it and starts it again. It
/// shows its progress, but asks nothing.
pub fn install(installer: &Path) -> Result<()> {
    Command::new(installer)
        .args(["/P", "/UPDATE", "/R"])
        .spawn()
        .context("start the installer")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `latest.json` as it was for 1.1.0.
    const LATEST: &str = include_str!("../tests/latest-1.1.0.json");
    const HTTPS: &str = "https://example.com/latest.json";

    #[test]
    fn finds_only_newer_versions() {
        let version = |current: &str| {
            newer(LATEST, current, HTTPS)
                .unwrap()
                .map(|u| u.version.to_string())
        };
        assert_eq!(version("1.0.0").as_deref(), Some("1.1.0"));
        assert_eq!(version("1.1.0-beta.1").as_deref(), Some("1.1.0"));
        assert_eq!(version("1.1.0"), None);
        assert_eq!(version("2.0.0-beta.1"), None);
    }

    #[test]
    fn wants_a_secure_address() {
        let latest = LATEST.replace("https://", "http://");
        assert!(newer(&latest, "1.0.0", HTTPS).is_err());
        assert!(newer(&latest, "1.0.0", "http://127.0.0.1/latest.json").is_ok());
    }

    #[test]
    fn a_file_without_a_windows_installer_is_an_error() {
        let latest = r#"{"version":"3.0.0","platforms":{}}"#;
        assert!(newer(latest, "1.0.0", HTTPS).is_err());
        assert!(newer("<html>", "1.0.0", HTTPS).is_err());
    }

    /// Made with `tauri signer`, for a key that's not used for anything else.
    fn signed() -> (Vec<u8>, Update, String) {
        let update = Update {
            version: Version::new(9, 8, 7),
            url: String::new(),
            signature: include_str!("../tests/update/installer.sig").into(),
        };
        let installer = include_bytes!("../tests/update/installer").to_vec();
        let key = include_str!("../tests/update/key.pub").into();
        (installer, update, key)
    }

    #[test]
    fn accepts_what_the_key_signed() {
        let (installer, update, key) = signed();
        verify(&installer, &update, &key).unwrap();
    }

    #[test]
    fn refuses_everything_else() {
        let (mut installer, mut update, key) = signed();
        assert!(verify(&installer, &update, &Source::default().key).is_err());
        installer[0] ^= 1;
        assert!(verify(&installer, &update, &key).is_err());
        installer[0] ^= 1;
        update.version = Version::new(9, 8, 8);
        let error = verify(&installer, &update, &key).unwrap_err();
        assert!(error.to_string().contains("another version"), "{error}");
    }
}
