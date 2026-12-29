//! The response chart: what the headphones do, what they should do, and what
//! they do with the EQ.

use std::cell::RefCell;
use std::f64::consts::TAU;
use std::rc::Rc;

use impulse_core::curves::CurveData;
use impulse_core::gain::LowShelf;
use relm4::adw::prelude::*;
use relm4::{adw, gtk};

const F_MIN: f64 = 20.0;
const F_MAX: f64 = 20_000.0;
const MARGIN: (f64, f64, f64, f64) = (12.0, 14.0, 24.0, 38.0); // top right bottom left

type Points = Vec<(f64, f64)>;

#[derive(Default)]
struct Lines {
    raw: Points,
    target: Points,
    result: Points,
}

impl Lines {
    fn new(curves: &CurveData, shelf: LowShelf) -> Self {
        let raw = if curves.smoothed.is_empty() {
            &curves.raw
        } else {
            &curves.smoothed
        };
        let mut lines = Lines::default();
        for i in 0..=240 {
            let f = F_MIN * (F_MAX / F_MIN).powf(i as f64 / 240.0);
            let measured = interpolate(raw, f);
            if let Some(v) = measured {
                lines.raw.push((f, v));
            }
            if let Some(v) = interpolate(&curves.target, f) {
                lines.target.push((f, v));
            }
            // Without a measurement, show the correction itself.
            let base = if raw.is_empty() { Some(0.0) } else { measured };
            if let (Some(base), Some(eq)) = (base, interpolate(&curves.eq, f)) {
                lines
                    .result
                    .push((f, base + eq + shelf.response_db(f as f32) as f64));
            }
        }
        lines
    }
}

pub struct Chart {
    pub area: gtk::DrawingArea,
    lines: Rc<RefCell<Lines>>,
}

fn interpolate(points: &[(f32, f32)], f: f64) -> Option<f64> {
    let i = points.partition_point(|p| (p.0 as f64) <= f);
    let (a, b) = (points.get(i.checked_sub(1)?)?, points.get(i)?);
    let t = (f / a.0 as f64).ln() / (b.0 as f64 / a.0 as f64).ln();
    Some(a.1 as f64 + t * (b.1 - a.1) as f64)
}

impl Chart {
    pub fn new() -> Self {
        let lines = Rc::new(RefCell::new(Lines::default()));
        let area = gtk::DrawingArea::builder()
            .content_height(240)
            .hexpand(true)
            .accessible_role(gtk::AccessibleRole::Img)
            .build();
        area.update_property(&[gtk::accessible::Property::Label("Frequency response")]);
        let data = lines.clone();
        area.set_draw_func(move |area, cr, w, h| {
            let _ = draw(area, cr, w as f64, h as f64, &data.borrow());
        });
        let style = adw::StyleManager::default();
        for change in ["dark", "accent-color"] {
            let area = area.downgrade();
            style.connect_notify_local(Some(change), move |_, _| {
                if let Some(area) = area.upgrade() {
                    area.queue_draw();
                }
            });
        }
        Self { area, lines }
    }

    pub fn show(&self, curves: &CurveData, shelf: LowShelf) {
        *self.lines.borrow_mut() = Lines::new(curves, shelf);
        self.area.queue_draw();
    }
}

fn draw(
    area: &gtk::DrawingArea,
    cr: &gtk::cairo::Context,
    w: f64,
    h: f64,
    lines: &Lines,
) -> Result<(), gtk::cairo::Error> {
    let (top, right, bottom, left) = MARGIN;
    let all = [&lines.raw, &lines.target, &lines.result];
    let largest = all
        .iter()
        .flat_map(|l| l.iter())
        .fold(5.0f64, |m, p| m.max(p.1.abs()));
    let range = ((largest + 1.0) / 6.0).ceil() * 6.0;
    let x = |f: f64| left + (f / F_MIN).ln() / (F_MAX / F_MIN).ln() * (w - left - right);
    let y = |db: f64| top + (range - db) / (2.0 * range) * (h - top - bottom);

    let text = area.color();
    let set = |c: gtk::gdk::RGBA, alpha: f64| {
        cr.set_source_rgba(
            c.red() as f64,
            c.green() as f64,
            c.blue() as f64,
            c.alpha() as f64 * alpha,
        )
    };
    let label = |s: &str, px: f64, py: f64, align: f64| {
        let layout = area.create_pango_layout(Some(s));
        let mut font = area.pango_context().font_description().unwrap_or_default();
        font.set_size(9 * gtk::pango::SCALE);
        layout.set_font_description(Some(&font));
        let (tw, th) = layout.pixel_size();
        cr.move_to(px - tw as f64 * align, py - th as f64 / 2.0);
        pangocairo::functions::show_layout(cr, &layout);
    };

    cr.set_line_width(1.0);
    let step = if range > 18.0 { 12.0 } else { 6.0 };
    let mut db = -range;
    while db <= range {
        if db % step == 0.0 {
            set(text, if db == 0.0 { 0.3 } else { 0.1 });
            cr.move_to(left, y(db).round() + 0.5);
            cr.line_to(w - right, y(db).round() + 0.5);
            cr.stroke()?;
            set(text, 0.6);
            label(
                &format!("{db:+.0}").replace("+0", "0"),
                left - 6.0,
                y(db),
                1.0,
            );
        }
        db += 6.0;
    }
    for (f, name) in [
        (20.0, "20"),
        (50.0, ""),
        (100.0, "100"),
        (200.0, ""),
        (500.0, ""),
        (1000.0, "1k"),
        (2000.0, ""),
        (5000.0, ""),
        (10000.0, "10k"),
        (20000.0, "20k"),
    ] {
        set(text, 0.1);
        cr.move_to(x(f).round() + 0.5, top);
        cr.line_to(x(f).round() + 0.5, h - bottom);
        cr.stroke()?;
        set(text, 0.6);
        label(
            name,
            x(f),
            h - bottom / 2.0 + 2.0,
            if f > 15000.0 { 0.8 } else { 0.5 },
        );
    }

    let accent = adw::StyleManager::default().accent_color_rgba();
    let line = |points: &Points, color, alpha, width| {
        cr.set_line_width(width);
        cr.set_line_join(gtk::cairo::LineJoin::Round);
        set(color, alpha);
        // Labels leave a starting point behind.
        cr.new_path();
        for &(f, db) in points {
            cr.line_to(x(f), y(db));
        }
        cr.stroke()
    };
    line(&lines.target, text, 0.22, 6.0)?;
    line(&lines.raw, text, 0.55, 1.5)?;
    line(&lines.result, accent, 1.0, 2.5)?;
    Ok(())
}

/// What the lines mean, drawn the same way.
pub fn legend() -> gtk::Box {
    let row = gtk::Box::builder()
        .spacing(18)
        .margin_start(MARGIN.3 as i32)
        .margin_bottom(12)
        .build();
    for (i, name) in ["Without EQ", "Target", "With EQ"].into_iter().enumerate() {
        let item = gtk::Box::builder().spacing(6).build();
        let mark = gtk::DrawingArea::builder()
            .content_width(16)
            .content_height(8)
            .valign(gtk::Align::Center)
            .build();
        mark.set_draw_func(move |area, cr, w, h| {
            let c = if i == 2 {
                adw::StyleManager::default().accent_color_rgba()
            } else {
                area.color()
            };
            let (alpha, r) = [(0.55, 1.0), (0.22, 3.0), (1.0, 1.5)][i];
            cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, alpha);
            let (w, h) = (w as f64, h as f64);
            cr.arc(r, h / 2.0, r, TAU / 4.0, TAU * 0.75);
            cr.arc(w - r, h / 2.0, r, -TAU / 4.0, TAU / 4.0);
            let _ = cr.fill();
        });
        let label = gtk::Label::new(Some(name));
        label.add_css_class("caption");
        label.add_css_class("dim-label");
        item.append(&mark);
        item.append(&label);
        row.append(&item);
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolates_on_a_log_scale_and_never_beyond_the_ends() {
        let points = [(100.0, 0.0), (10_000.0, 10.0)];
        assert!((interpolate(&points, 1000.0).unwrap() - 5.0).abs() < 1e-6);
        assert_eq!(interpolate(&points, 50.0), None);
        assert_eq!(interpolate(&points, 20_000.0), None);
        assert_eq!(interpolate(&[], 1000.0), None);
    }

    #[test]
    fn result_is_the_measurement_with_eq_and_bass() {
        let flat = |db| vec![(10.0, db), (30_000.0, db)];
        let mut curves = CurveData {
            raw: flat(3.0),
            eq: flat(-2.0),
            ..CurveData::default()
        };
        let shelf = LowShelf::like_eapo(6.0, 100.0);
        let ends = |c: &CurveData| {
            let r = Lines::new(c, shelf).result;
            (r[0].1, r.last().unwrap().1)
        };
        let (bass, treble) = ends(&curves);
        assert!((bass - 7.0).abs() < 0.2 && (treble - 1.0).abs() < 0.05);
        // A file of the user's own has no measurement: the correction alone.
        curves.raw.clear();
        let (bass, treble) = ends(&curves);
        assert!((bass - 4.0).abs() < 0.2 && (treble + 2.0).abs() < 0.05);
    }
}
