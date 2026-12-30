//! Response curves: AutoEq's measurement CSV, and the correction an impulse
//! response really applies.

use std::path::Path;

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CurveData {
    /// The realized correction curve, measured from the actual IR wav.
    /// Empty when no IR matches the device's mix rate (no processing).
    pub eq: Vec<(f32, f32)>,
    /// "convolver" when eq was measured from the IR, else "none".
    pub eq_source: String,
    /// The IR's built-in preamp (its peak gain, dB) — the chart's eq curve is
    /// normalized by this so shapes are comparable against target.
    pub ir_preamp_db: f32,
    /// Measured raw response (dBr, AutoEq-normalized).
    pub raw: Vec<(f32, f32)>,
    /// Smoothed measured response.
    pub smoothed: Vec<(f32, f32)>,
    /// AutoEq's post-EQ response, raw / smoothed variants.
    pub equalized_raw: Vec<(f32, f32)>,
    pub equalized_smoothed: Vec<(f32, f32)>,
    /// The target the correction aims for.
    pub target: Vec<(f32, f32)>,
}

/// Parse AutoEq's per-profile CSV by header name (columns vary by vintage).
pub fn parse_curves_csv(content: &str) -> CurveData {
    let mut lines = content.lines();
    let Some(header) = lines.next() else {
        return CurveData::default();
    };
    let cols: Vec<&str> = header.split(',').map(|c| c.trim()).collect();
    let idx = |name: &str| cols.iter().position(|c| c.eq_ignore_ascii_case(name));
    let (Some(fi), Some(ri)) = (idx("frequency"), idx("raw")) else {
        return CurveData::default();
    };
    let ti = idx("target");
    let ei = idx("equalization");
    let si = idx("smoothed");
    let eri = idx("equalized_raw");
    let esi = idx("equalized_smoothed");
    let mut out = CurveData::default();
    let cell = |cells: &[&str], i: Option<usize>| -> Option<f32> {
        i.and_then(|i| cells.get(i).and_then(|v| v.trim().parse::<f32>().ok()))
    };
    for line in lines {
        let cells: Vec<&str> = line.split(',').collect();
        let Some(f) = cells.get(fi).and_then(|v| v.trim().parse::<f32>().ok()) else {
            continue;
        };
        if let Some(v) = cell(&cells, Some(ri)) {
            out.raw.push((f, v));
        }
        if let Some(v) = cell(&cells, ti) {
            out.target.push((f, v));
        }
        if let Some(v) = cell(&cells, ei) {
            out.eq.push((f, v));
        }
        if let Some(v) = cell(&cells, si) {
            out.smoothed.push((f, v));
        }
        if let Some(v) = cell(&cells, eri) {
            out.equalized_raw.push((f, v));
        }
        if let Some(v) = cell(&cells, esi) {
            out.equalized_smoothed.push((f, v));
        }
    }
    out
}

/// Linear interpolation in log-frequency space over ascending (hz, dB) points.
fn interp_log(pts: &[(f32, f32)], f: f32) -> Option<f32> {
    if pts.len() < 2 || f < pts[0].0 || f > pts[pts.len() - 1].0 {
        return None;
    }
    let i = pts.partition_point(|p| p.0 <= f).min(pts.len() - 1);
    let (f0, g0) = pts[i - 1];
    let (f1, g1) = pts[i];
    if f1 <= f0 {
        return Some(g0);
    }
    let t = (f.ln() - f0.ln()) / (f1.ln() - f0.ln());
    Some(g0 + t * (g1 - g0))
}

/// Measure an impulse response's magnitude at log-spaced frequencies by
/// direct DFT. Returns (points, peak_gain_db).
pub fn compute_ir_response(path: &Path, fs: u32) -> Result<(Vec<(f32, f32)>, f32)> {
    let mut reader = hound::WavReader::open(path)?;
    let spec = reader.spec();
    let channels = spec.channels.max(1) as usize;
    let taps: Vec<f64> = match spec.sample_format {
        hound::SampleFormat::Float => reader
            .samples::<f32>()
            .step_by(channels)
            .map(|s| s.map(|v| v as f64))
            .collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = (1i64 << (spec.bits_per_sample - 1)) as f64;
            reader
                .samples::<i32>()
                .step_by(channels)
                .map(|s| s.map(|v| v as f64 / scale))
                .collect::<Result<_, _>>()?
        }
    };
    if taps.is_empty() {
        bail!("IR has no samples");
    }

    const N: usize = 240;
    let fmin = 20.0f64;
    let fmax = (fs as f64 * 0.47).min(20000.0);
    let mut points = Vec::with_capacity(N + 1);
    let mut peak = f32::MIN;
    for i in 0..=N {
        let f = fmin * (fmax / fmin).powf(i as f64 / N as f64);
        let w = 2.0 * std::f64::consts::PI * f / fs as f64;
        let (mut re, mut im) = (0.0f64, 0.0f64);
        // Recurrence for cos/sin(w*n) avoids N*taps trig calls.
        let (cw, sw) = (w.cos(), w.sin());
        let (mut c, mut s) = (1.0f64, 0.0f64);
        for &h in &taps {
            re += h * c;
            im -= h * s;
            let c2 = c * cw - s * sw;
            s = c * sw + s * cw;
            c = c2;
        }
        let db = 20.0 * (re * re + im * im).sqrt().max(1e-12).log10();
        let db = db as f32;
        peak = peak.max(db);
        points.push((f as f32, db));
    }
    Ok((points, peak))
}

impl CurveData {
    /// Show a measured impulse response as the correction curve.
    ///
    /// The IR is peak-normalized (unity max gain), which shifts the whole curve
    /// down by its maximum boost. Level-align to the ideal equalization curve
    /// for shape comparison; fall back to peak-normalization without CSV data.
    pub fn set_measured_eq(&mut self, ideal: &[(f32, f32)], points: Vec<(f32, f32)>, peak: f32) {
        let mut diffs: Vec<f32> = points
            .iter()
            .filter_map(|&(f, g)| interp_log(ideal, f).map(|ideal| g - ideal))
            .collect();
        let offset = if diffs.is_empty() {
            peak
        } else {
            diffs.sort_by(|a, b| a.partial_cmp(b).unwrap());
            diffs[diffs.len() / 2]
        };
        self.eq = points.into_iter().map(|(f, g)| (f, g - offset)).collect();
        // The IR's overall insertion gain relative to the ideal curve —
        // effectively its built-in anti-clipping preamp.
        self.ir_preamp_db = offset;
        self.eq_source = "convolver".into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir;

    fn write_ir(name: &str, taps: &[f32]) -> std::path::PathBuf {
        let path = test_dir(name).join("ir.wav");
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 48000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut wav = hound::WavWriter::create(&path, spec).unwrap();
        for &tap in taps {
            wav.write_sample(tap).unwrap();
            // The right channel must be ignored.
            wav.write_sample(9.0f32).unwrap();
        }
        wav.finalize().unwrap();
        path
    }

    #[test]
    fn csv_columns_are_found_by_name() {
        let c = parse_curves_csv("Raw,frequency,target\n1.5,20,-1\nbad,30,2\n3,oops,4\n");
        assert_eq!(c.raw, [(20.0, 1.5)]);
        assert_eq!(c.target, [(20.0, -1.0), (30.0, 2.0)]);
        assert!(c.eq.is_empty());
        assert!(parse_curves_csv("a,b\n1,2\n").raw.is_empty());
    }

    #[test]
    fn a_single_tap_measures_flat_at_its_level() {
        let (points, peak) = compute_ir_response(&write_ir("flat", &[0.5, 0.0]), 48000).unwrap();
        assert_eq!(points.len(), 241);
        assert!((points[0].0 - 20.0).abs() < 0.01 && (points[240].0 - 20000.0).abs() < 1.0);
        assert!(points.iter().all(|(_, db)| (db + 6.0206).abs() < 0.001));
        assert!((peak + 6.0206).abs() < 0.001);
    }

    #[test]
    fn averaging_two_samples_rolls_off_the_treble() {
        let (points, _) = compute_ir_response(&write_ir("lowpass", &[0.5, 0.5]), 48000).unwrap();
        for (f, db) in points {
            let expected = 20.0 * (std::f32::consts::PI * f / 48000.0).cos().log10();
            assert!((db - expected).abs() < 0.01, "{f} Hz: {db} != {expected}");
        }
    }

    #[test]
    fn measured_curve_lines_up_with_the_ideal_one() {
        let points = vec![(100.0, -8.0), (1000.0, -5.0), (5000.0, -2.0)];
        let mut c = CurveData::default();
        c.set_measured_eq(&[(20.0, 0.0), (20000.0, 0.0)], points.clone(), -2.0);
        assert_eq!(c.ir_preamp_db, -5.0);
        assert_eq!(c.eq, [(100.0, -3.0), (1000.0, 0.0), (5000.0, 3.0)]);

        c.set_measured_eq(&[], points, -2.0);
        assert_eq!(c.ir_preamp_db, -2.0);
        assert_eq!(c.eq_source, "convolver");
    }
}
