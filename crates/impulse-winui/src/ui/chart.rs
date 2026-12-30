//! The response graph, drawn with Direct2D.

use std::sync::Arc;

use impulse_core::curves::CurveData;
use impulse_core::gain::LowShelf;
use windows_canvas::{ColorF, DrawContext, PathBuilder, Rect, Result, Vector2};
use windows_text::{ParagraphAlignment, TextAlignment, TextFormat, WordWrapping};

use super::system::Contrast;

const F_MIN: f32 = 20.0;
const F_MAX: f32 = 20000.0;
const POINTS: usize = 240;

/// Which lines are shown.
#[derive(Clone, Copy)]
pub struct Shown {
    pub raw: bool,
    pub target: bool,
    pub shelf: bool,
    pub corrected: bool,
    pub smoothed: bool,
}

pub struct Chart {
    pub data: Arc<CurveData>,
    pub bass_gain: f32,
    pub bass_fc: f32,
    pub shown: Shown,
    pub colors: Colors,
    /// How much larger the user wants text.
    pub text_scale: f32,
}

/// The colours of the graph, as 0xRRGGBB and how opaque they are.
#[derive(Clone, Copy, PartialEq)]
pub struct Colors {
    background: (u32, f32),
    grid: (u32, f32),
    zero: (u32, f32),
    label: (u32, f32),
    pub raw: (u32, f32),
    pub target: (u32, f32),
    pub shelf: (u32, f32),
    pub corrected: (u32, f32),
}

impl Colors {
    pub fn new(dark: bool, contrast: Option<Contrast>) -> Self {
        if let Some(c) = contrast {
            return Self {
                background: (c.background, 1.0),
                grid: (c.dim, 0.5),
                zero: (c.text, 1.0),
                label: (c.text, 1.0),
                raw: (c.dim, 1.0),
                target: (c.second, 1.0),
                shelf: (c.first, 1.0),
                corrected: (c.text, 1.0),
            };
        }
        let ink = if dark { 0xffffff } else { 0 };
        let pick = |dark_one, light_one| if dark { dark_one } else { light_one };
        Self {
            // The graph hides the card behind it, so give it the same colour.
            background: (0xffffff, if dark { 0.05 } else { 0.7 }),
            grid: (ink, if dark { 0.07 } else { 0.08 }),
            zero: (ink, 0.3),
            label: (ink, 0.6),
            raw: (pick(0x8b90a0, 0x6d7382), 0.9),
            target: (0x58a6e8, 0.4),
            shelf: (pick(0xe0a15e, 0xb8651b), 0.9),
            corrected: (pick(0x7ee0a3, 0x159a5c), 1.0),
        }
    }
}

/// A value between the points, on a logarithmic frequency scale.
fn at(points: &[(f32, f32)], f: f32) -> Option<f32> {
    let next = points.partition_point(|p| p.0 < f);
    let (&(f1, v1), &(f0, v0)) = (points.get(next)?, points.get(next.saturating_sub(1))?);
    if f1 <= f0 {
        return Some(v1);
    }
    Some(v0 + (v1 - v0) * (f / f0).ln() / (f1 / f0).ln())
}

fn color((rgb, alpha): (u32, f32)) -> ColorF {
    let part = |shift: u32| ((rgb >> shift) & 0xff) as f32 / 255.0;
    ColorF::new(part(16), part(8), part(0), alpha)
}

impl Chart {
    pub fn draw(&self, ctx: &DrawContext<'_>) -> Result<()> {
        let colors = &self.colors;
        ctx.clear(color(colors.background));
        let line_height = 16.0 * self.text_scale;
        let (left, top) = (32.0 * self.text_scale + 8.0, 8.0);
        let (right, bottom) = (
            ctx.width - 12.0 * self.text_scale,
            ctx.height - 8.0 - line_height,
        );
        if right <= left || bottom <= top {
            return Ok(());
        }

        let shelf = LowShelf::like_eapo(self.bass_gain, self.bass_fc);
        let raw = match self.shown.smoothed && !self.data.smoothed.is_empty() {
            true => &self.data.smoothed,
            false => &self.data.raw,
        };
        let freqs = (0..=POINTS).map(|i| F_MIN * (F_MAX / F_MIN).powf(i as f32 / POINTS as f32));
        let line = |value: &dyn Fn(f32) -> Option<f32>| -> Vec<(f32, f32)> {
            let point = |f| value(f).filter(|v| v.is_finite()).map(|v| (f, v));
            freqs.clone().filter_map(point).collect()
        };
        let corrected = |f: f32| {
            let measured = if raw.is_empty() { 0.0 } else { at(raw, f)? };
            Some(measured + at(&self.data.eq, f)? + shelf.response_db(f))
        };
        let lines = [
            (
                self.shown.target,
                line(&|f| at(&self.data.target, f)),
                colors.target,
                5.0,
            ),
            (self.shown.raw, line(&|f| at(raw, f)), colors.raw, 1.5),
            (
                self.shown.shelf && self.bass_gain != 0.0,
                line(&|f| Some(shelf.response_db(f))),
                colors.shelf,
                1.5,
            ),
            (
                self.shown.corrected,
                line(&corrected),
                colors.corrected,
                2.5,
            ),
        ];

        let loudest = lines
            .iter()
            .filter(|l| l.0)
            .flat_map(|l| l.1.iter().map(|p| p.1.abs()))
            .fold(3.0, f32::max);
        let step = if loudest > 12.0 { 6.0 } else { 3.0 };
        let steps = ((loudest + 0.5) / step).ceil();
        let x = |f: f32| left + (f / F_MIN).ln() / (F_MAX / F_MIN).ln() * (right - left);
        let y = |db: f32| top + (1.0 - db / (steps * step)) / 2.0 * (bottom - top);

        let grid = ctx.create_solid_brush(color(colors.grid))?;
        let zero = ctx.create_solid_brush(color(colors.zero))?;
        let label = ctx.create_solid_brush(color(colors.label))?;
        let text = |align| {
            TextFormat::new("Segoe UI Variable Text", 11.0 * self.text_scale)
                .with_alignment(align)
                .with_paragraph_alignment(ParagraphAlignment::Center)
                .with_word_wrapping(WordWrapping::NoWrap)
        };
        let (beside, below) = (text(TextAlignment::Trailing), text(TextAlignment::Center));
        for f in [50.0, 100.0, 200.0, 500.0, 1e3, 2e3, 5e3, 1e4] {
            ctx.draw_line(
                Vector2::new(x(f), top),
                Vector2::new(x(f), bottom),
                &grid,
                1.0,
            );
        }
        for n in -(steps as i32)..=steps as i32 {
            let db = n as f32 * step;
            let brush = if n == 0 { &zero } else { &grid };
            ctx.draw_line(
                Vector2::new(left, y(db)),
                Vector2::new(right, y(db)),
                brush,
                1.0,
            );
            let name = if n == 0 {
                "0".into()
            } else {
                format!("{db:+}")
            };
            let place = Rect::new(
                0.0,
                y(db) - line_height / 2.0,
                left - 8.0,
                y(db) + line_height / 2.0,
            );
            ctx.draw_text(&name, &beside, &place, &label);
        }
        for (f, name) in [
            (20.0, "20"),
            (100.0, "100"),
            (1e3, "1k"),
            (1e4, "10k"),
            (2e4, "20k"),
        ] {
            let place = Rect::new(
                x(f) - 40.0,
                bottom + 4.0,
                x(f) + 40.0,
                bottom + 4.0 + line_height,
            );
            ctx.draw_text(name, &below, &place, &label);
        }

        for (_, points, ink, width) in lines.iter().filter(|l| l.0) {
            let mut points = points.iter().map(|&(f, db)| Vector2::new(x(f), y(db)));
            let Some(first) = points.next() else { continue };
            let start = PathBuilder::new(ctx.device())?.begin_hollow(first);
            let path = points.fold(start, |path, p| path.line_to(p)).end_open();
            ctx.draw_path(
                &path.build()?,
                &ctx.create_solid_brush(color(*ink))?,
                *width,
            );
        }
        Ok(())
    }
}
