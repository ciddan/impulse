//! Getting headphone profiles onto disk, and reading their curves.

use std::fs;
use std::path::Path;

use anyhow::{bail, Context, Result};
use impulse_core::curves::{self, CurveData};
use impulse_core::profiles::{self, CURVES_FILE, CUSTOM_SOURCE, IR_FILES};
use impulse_core::state::AssignedProfile;
use impulse_core::{autoeq, autoeq::HeadphoneEntry};

use crate::pipewire::Output;
use crate::settings::{profile_dir, Headphones, Profile};

fn headphones(source: &str, form: &str, name: &str, output: &Output) -> Headphones {
    Headphones {
        profile: Profile(AssignedProfile::new(source, form, name)),
        device: output.name.clone(),
        device_name: output.description.clone(),
        trim_db: 0.0,
    }
}

/// Download a profile from AutoEq, unless it is here already.
pub async fn from_autoeq(
    data_dir: &Path,
    entry: &HeadphoneEntry,
    output: &Output,
) -> Result<Headphones> {
    let h = headphones(&entry.source, &entry.form, &entry.name, output);
    if !profiles::has_ir(&profile_dir(data_dir, &h)) {
        let mut files = autoeq::download_profile(&entry.source, &entry.form, &entry.name).await?;
        files.irs.append(&mut files.extras);
        profiles::install(&data_dir.join("profiles"), &h.key(), &files.irs)?;
    }
    Ok(h)
}

/// Use an impulse response of the user's own.
pub fn from_file(data_dir: &Path, file: &Path, output: &Output) -> Result<Headphones> {
    let spec = hound::WavReader::open(file)
        .context("That file isn't a WAV impulse response")?
        .spec();
    let Some(stored_as) = profiles::ir_file(spec.sample_rate) else {
        let rates = IR_FILES.map(|(r, _)| r.to_string()).join(" or ");
        bail!(
            "That file is {} Hz. Impulse needs {rates} Hz.",
            spec.sample_rate
        );
    };
    let name = file.file_stem().and_then(|s| s.to_str());
    let h = headphones(
        CUSTOM_SOURCE,
        CUSTOM_SOURCE,
        name.unwrap_or("My headphones"),
        output,
    );
    let bytes = fs::read(file).with_context(|| format!("read {}", file.display()))?;
    profiles::install(
        &data_dir.join("profiles"),
        &h.key(),
        &[(stored_as.into(), bytes)],
    )?;
    Ok(h)
}

/// The measurement and the correction, for the chart.
pub fn curves(data_dir: &Path, h: &Headphones) -> Result<CurveData> {
    let dir = profile_dir(data_dir, h);
    let mut data = fs::read_to_string(dir.join(CURVES_FILE))
        .map(|c| curves::parse_curves_csv(&c))
        .unwrap_or_default();
    let ideal = std::mem::take(&mut data.eq);
    for (rate, file) in IR_FILES.iter().rev() {
        let file = dir.join(file);
        if file.is_file() {
            let (points, peak) = curves::compute_ir_response(&file, *rate)?;
            data.set_measured_eq(&ideal, points, peak);
            break;
        }
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(file: &Path, sample_rate: u32) {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut wav = hound::WavWriter::create(file, spec).unwrap();
        for n in 0..1024 {
            wav.write_sample(if n == 0 { 0.5f32 } else { 0.0 }).unwrap();
        }
        wav.finalize().unwrap();
    }

    #[test]
    fn a_file_of_your_own_becomes_a_profile() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-files/linux/own");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let output = Output {
            id: 1,
            name: "dac".into(),
            description: "My DAC".into(),
        };
        let file = dir.join("My EQ.irs");

        wav(&file, 48000);
        let h = from_file(&dir, &file, &output).unwrap();
        assert_eq!(h.profile.0.name, "My EQ");
        assert_eq!(
            (h.device.as_str(), h.device_name.as_str()),
            ("dac", "My DAC")
        );
        assert!(profiles::has_ir(&profile_dir(&dir, &h)));
        // It halves everything, so its shape is flat.
        let curves = curves(&dir, &h).unwrap();
        assert!(!curves.eq.is_empty());
        assert!(curves.eq.iter().all(|(_, db)| db.abs() < 0.01));
        assert!((curves.ir_preamp_db + 6.02).abs() < 0.01);

        wav(&file, 96000);
        let error = from_file(&dir, &file, &output).unwrap_err().to_string();
        assert!(error.contains("96000 Hz") && error.contains("44100 or 48000"));
        fs::write(&file, "not audio").unwrap();
        assert!(from_file(&dir, &file, &output).is_err());
    }
}
