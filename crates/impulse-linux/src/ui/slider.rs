//! A slider with its value beside it.

use std::cell::Cell;
use std::rc::Rc;

use relm4::adw::prelude::*;
use relm4::{adw, gtk};

pub struct Slider {
    pub row: adw::ActionRow,
    scale: gtk::Scale,
    /// Set while the app itself moves the slider.
    quiet: Rc<Cell<bool>>,
}

impl Slider {
    /// `changed` is called when the user moves it, not when the app does.
    pub fn new(
        title: &str,
        (min, max): (f32, f32),
        step: f64,
        show: fn(f64) -> String,
        changed: impl Fn(f64) + 'static,
    ) -> Self {
        let scale =
            gtk::Scale::with_range(gtk::Orientation::Horizontal, min as f64, max as f64, step);
        scale.set_hexpand(true);
        scale.set_width_request(180);
        scale.set_valign(gtk::Align::Center);
        scale.update_property(&[gtk::accessible::Property::Label(title)]);
        ignore_scrolling(&scale);
        let value = gtk::Label::builder()
            .width_chars(8)
            .xalign(1.0)
            .css_classes(["numeric", "dim-label"])
            .build();
        let row = adw::ActionRow::builder().title(title).build();
        row.add_suffix(&scale);
        row.add_suffix(&value);
        let quiet = Rc::new(Cell::new(false));
        value.set_label(&show(scale.value()));
        let q = quiet.clone();
        scale.connect_value_changed(move |s| {
            let v = (s.value() / step).round() * step;
            value.set_label(&show(v));
            if !q.get() {
                changed(v);
            }
        });
        Self { row, scale, quiet }
    }

    pub fn set(&self, v: f32) {
        self.quiet.set(true);
        self.scale.set_value(v as f64);
        self.quiet.set(false);
    }
}

/// Scrolling the page must never change the sound.
pub fn ignore_scrolling(scale: &gtk::Scale) {
    for c in scale.observe_controllers().into_iter().flatten() {
        if let Ok(c) = c.downcast::<gtk::EventControllerScroll>() {
            c.set_propagation_phase(gtk::PropagationPhase::None);
        }
    }
}

pub fn decibels(v: f64) -> String {
    if v.abs() < 0.05 {
        "0 dB".into()
    } else {
        format!("{v:+.1} dB").replace('-', "\u{2212}")
    }
}

pub fn hertz(v: f64) -> String {
    format!("{v:.0} Hz")
}

pub fn percent(v: f64) -> String {
    format!("{:.0} %", v * 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decibels_have_a_sign_except_for_zero() {
        assert_eq!(decibels(6.0), "+6.0 dB");
        assert_eq!(decibels(-3.5), "\u{2212}3.5 dB");
        assert_eq!(decibels(-0.0), "0 dB");
    }
}
