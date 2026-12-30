//! Pieces that the window is made of.

use windows_reactor::*;

use super::system::text_scale;

pub const GRAPH_HEIGHT: f64 = 260.0;

pub fn card(content: impl Into<View>) -> View {
    Border::new()
        .background(ThemeBrush::CardBackground)
        .border_brush(ThemeBrush::CardStroke)
        .border_thickness(1.0)
        .corner_radius(4.0)
        .padding(16.0)
        .content(content)
        .into()
}

pub fn heading(text: impl AsRef<str>) -> View {
    TextBlock::new()
        .text(text)
        .font_weight(FontWeight::SEMI_BOLD)
        .text_wrapping(TextWrapping::Wrap)
        .automation_heading_level(AutomationHeadingLevel::Level2)
        .into()
}

pub fn dim(text: impl AsRef<str>) -> View {
    TextBlock::new()
        .text(text)
        .font_size(12.0)
        .opacity(0.75)
        .text_wrapping(TextWrapping::Wrap)
        .vertical_alignment(VerticalAlignment::Center)
        .into()
}

/// Something the user should know, with what they can do about it.
pub fn banner<const N: usize>(
    severity: InfoBarSeverity,
    title: &str,
    message: &str,
    buttons: [View; N],
) -> View {
    let bar = InfoBar::new()
        .title(title)
        .message(message)
        .severity(severity)
        .is_closable(false)
        .is_open(true);
    if N == 0 {
        return bar.into();
    }
    StackPanel::new()
        .spacing(8.0)
        .margin(Thickness::new(0.0, 0.0, 0.0, 8.0))
        .children((bar, row(buttons)))
        .into()
}

pub fn row(items: impl IntoIterator<Item = View>) -> View {
    StackPanel::new()
        .orientation(Orientation::Horizontal)
        .spacing(12.0)
        .children(items.into_iter().collect::<Vec<View>>())
        .into()
}

/// Small items in columns, on as many rows as they need.
pub fn wrapped(items: Vec<View>, width: f64) -> View {
    VariableSizedWrapGrid::new()
        .orientation(Orientation::Horizontal)
        .item_width(width * text_scale())
        .children(items)
        .into()
}

/// Something that takes the room there is, and something at the far end.
pub fn beside(start: impl Into<View>, end: impl Into<View>) -> View {
    Grid::new()
        .columns([GridLength::STAR, GridLength::Auto])
        .column_spacing(12.0)
        .children((
            Border::new()
                .vertical_alignment(VerticalAlignment::Center)
                .content(start),
            Border::new()
                .grid_column(1)
                .vertical_alignment(VerticalAlignment::Center)
                .content(end),
        ))
        .into()
}

/// A name with an optional explanation, and its control at the far end.
pub fn setting(name: &str, explanation: &str, control: impl Into<View>) -> View {
    let mut text: Vec<View> = vec![TextBlock::new()
        .text(name)
        .text_wrapping(TextWrapping::Wrap)
        .into()];
    if !explanation.is_empty() {
        text.push(dim(explanation));
    }
    beside(StackPanel::new().children(text), control)
}

pub fn switch(name: &str, on: bool, changed: Callback<bool>) -> ToggleSwitch {
    ToggleSwitch::new()
        .automation_name(name)
        .min_width(0.0)
        .is_on(on)
        .on_content("On")
        .off_content("Off")
        .on_toggled(changed)
}

/// The name of a line in the graph, after a sample of its colour.
pub fn key(name: &str, color: Option<u32>) -> View {
    let Some(rgb) = color else { return name.into() };
    let part = |shift: u32| (rgb >> shift) as u8;
    StackPanel::new()
        .orientation(Orientation::Horizontal)
        .spacing(8.0)
        .children((
            Border::new()
                .width(16.0)
                .height(3.0)
                .corner_radius(1.5)
                .vertical_alignment(VerticalAlignment::Center)
                .background(Color::rgb(part(16), part(8), part(0))),
            name,
        ))
        .into()
}

pub fn signed_db(db: f32) -> String {
    match db == 0.0 {
        true => "0.0 dB".into(),
        false => format!("{db:+.1} dB"),
    }
}

pub fn slider_row(
    name: &str,
    shown: String,
    range: (f32, f32),
    step: f64,
    value: f32,
    changed: Callback<f64>,
) -> View {
    slider_row_after(80.0, name, shown, range, step, value, changed)
}

/// The same with more room for the name.
pub fn slider_row_after(
    width: f64,
    name: &str,
    shown: String,
    (min, max): (f32, f32),
    step: f64,
    value: f32,
    changed: Callback<f64>,
) -> View {
    let center = VerticalAlignment::Center;
    // A value that the slider refuses would close the window.
    let value = if value.is_finite() {
        value.clamp(min, max)
    } else {
        max
    };
    Grid::new()
        .columns([
            GridLength::Pixel(width * text_scale()),
            GridLength::Pixel(64.0 * text_scale()),
            GridLength::STAR,
        ])
        .column_spacing(12.0)
        .children((
            TextBlock::new().text(name).vertical_alignment(center),
            TextBlock::new()
                .grid_column(1)
                .text(shown)
                .text_alignment(TextAlignment::Right)
                .vertical_alignment(center),
            Slider::new()
                .grid_column(2)
                .automation_name(name)
                .minimum(min.into())
                .maximum(max.into())
                .step_frequency(step)
                .value(value.into())
                .on_value_changed(changed),
        ))
        .into()
}
