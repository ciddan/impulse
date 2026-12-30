//! The window: the same controls as Impulse's, but WinUI's own.

use std::rc::Rc;
use std::sync::Arc;

use impulse_core::curves::CurveData;
use impulse_core::gain::{BASS_FC_HZ, BASS_GAIN_DB, HEADROOM_DB};
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETWORKAREA};
use windows_canvas::{canvas_invalidated, Invalidator};
use windows_reactor::*;

use crate::chart::{Chart, Shown};
use crate::data::{self, Device, Loaded};
use crate::tray::ICON;

/// The size of the window, without its frame.
const SIZE: (f64, f64) = (760.0, 760.0);

/// Where to open the window, so that it is in the middle of the main screen and
/// never behind the taskbar.
fn centered() -> ScreenPoint {
    let mut free = RECT::default();
    let scale = unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&raw mut free).cast()),
            Default::default(),
        );
        GetDpiForSystem() as f64 / 96.0
    };
    let start =
        |from: i32, to: i32, size: f64| from + ((to - from - (size * scale) as i32) / 2).max(0);
    ScreenPoint {
        x: start(free.left, free.right, SIZE.0),
        y: start(free.top, free.bottom, SIZE.1),
    }
}

pub struct Main {
    loaded: Option<Loaded>,
    selected: usize,
    curve: Option<Arc<CurveData>>,
    shown: Shown,
    query: String,
    chosen: Option<String>,
    enabled: bool,
    prevent_distortion: bool,
    bass_gain: f64,
    bass_fc: f64,
    headroom: f64,
    dark: bool,
    redraw: Invalidator,
}

#[derive(Clone, Copy)]
pub enum Line {
    Raw,
    Target,
    Corrected,
    Smoothed,
}

pub enum Message {
    Loaded(Box<Loaded>),
    Curve(usize, Option<Arc<CurveData>>),
    Select(Option<usize>),
    Query(String),
    Choose(String),
    Enable(bool),
    PreventDistortion(bool),
    BassGain(f64),
    BassCorner(f64),
    Headroom(f64),
    Show(Line, bool),
    Dark(bool),
}

impl Main {
    fn device(&self) -> Option<&Device> {
        self.loaded.as_ref()?.devices.get(self.selected)
    }

    /// Show a device's own settings, and work out its curves.
    fn select(&mut self, index: usize, context: &ComponentContext<Self>) {
        self.selected = index;
        self.curve = None;
        let Some(device) = self.device() else { return };
        let rate = device.audio.sample_rate;
        let Some(profile) = device.profile.clone() else {
            return;
        };
        self.bass_gain = profile.bass_gain_db.into();
        self.bass_fc = profile.bass_fc.into();
        context.spawn_background(move |_| {
            Message::Curve(index, data::curve(&profile, rate).map(Arc::new))
        });
    }
}

impl Component for Main {
    type Input = ();
    type Message = Message;

    fn create(_: &(), context: &ComponentContext<Self>) -> Self {
        context.spawn_background(|_| Message::Loaded(Box::new(data::load())));
        Self {
            loaded: None,
            selected: 0,
            curve: None,
            shown: Shown {
                raw: true,
                target: true,
                corrected: true,
                smoothed: true,
            },
            query: String::new(),
            chosen: None,
            enabled: true,
            prevent_distortion: true,
            bass_gain: 0.0,
            bass_fc: BASS_FC_HZ.1.into(),
            headroom: 0.0,
            dark: true,
            redraw: Invalidator::new(),
        }
    }

    fn update(&mut self, message: Message, context: &ComponentContext<Self>) {
        match message {
            Message::Loaded(loaded) => {
                self.enabled = loaded.state.master_enabled;
                self.prevent_distortion = loaded.state.compensate_shelf;
                self.headroom = loaded.state.headroom_db.into();
                self.loaded = Some(*loaded);
                self.select(0, context);
            }
            Message::Curve(index, curve) if index == self.selected => self.curve = curve,
            Message::Curve(..) => {}
            Message::Select(Some(index)) if index != self.selected => self.select(index, context),
            Message::Select(_) => {}
            Message::Query(query) => self.query = query,
            Message::Choose(name) => {
                self.query = name.clone();
                self.chosen = Some(name);
            }
            Message::Enable(on) => self.enabled = on,
            Message::PreventDistortion(on) => self.prevent_distortion = on,
            Message::BassGain(db) => self.bass_gain = db,
            Message::BassCorner(hz) => self.bass_fc = hz,
            Message::Headroom(db) => self.headroom = db,
            Message::Show(line, on) => match line {
                Line::Raw => self.shown.raw = on,
                Line::Target => self.shown.target = on,
                Line::Corrected => self.shown.corrected = on,
                Line::Smoothed => self.shown.smoothed = on,
            },
            Message::Dark(dark) => self.dark = dark,
        }
        self.redraw.invalidate();
    }

    fn view(&self, _: &(), context: &mut ViewContext<Self>) -> View {
        context.on_color_scheme(context.callback(|s| Message::Dark(s == ColorScheme::Dark)));
        context.window_title("Impulse (native trial)");
        context.window_visuals(
            WindowVisuals::new()
                .client_size(SIZE.0, SIZE.1)
                .initial_position(centered())
                .constraints(WindowConstraints {
                    min_width: Some(480.0),
                    min_height: Some(400.0),
                    ..Default::default()
                })
                .icon(ICON)
                .theme(if std::env::args().any(|a| a == "--light") {
                    WindowTheme::Light
                } else {
                    WindowTheme::System
                })
                .backdrop(SystemBackdrop::Mica),
        );

        let mut cards: Vec<View> = vec![InfoBar::new()
            .title("Trial")
            .message("This only shows your settings. Nothing you change here affects the sound.")
            .severity(InfoBarSeverity::Informational)
            .is_closable(false)
            .is_open(true)
            .into()];
        cards.push(card(setting(
            "Equalization",
            "",
            switch(
                "Equalization",
                self.enabled,
                context.callback(Message::Enable),
            ),
        )));
        if let Some(loaded) = &self.loaded {
            cards.push(self.device_card(loaded, context));
        }
        if let Some(device) = self.device().filter(|d| d.profile.is_some()) {
            cards.push(self.response_card(device, context));
        }
        cards.push(card(slider_row(
            "Headroom",
            format!("{:.1} dB", self.headroom),
            HEADROOM_DB,
            0.5,
            self.headroom,
            context.callback(Message::Headroom),
        )));

        Grid::new()
            .rows([GridLength::Auto, GridLength::STAR])
            .children((
                TitleBar::new()
                    .title("Impulse")
                    .subtitle("Native trial")
                    .icon(Icon::image_file(ICON).unwrap()),
                ScrollView::new().grid_row(1).content(
                    StackPanel::new()
                        .spacing(4.0)
                        .max_width(1000.0)
                        .margin(Thickness::new(24.0, 8.0, 24.0, 24.0))
                        .children(cards),
                ),
            ))
            .into()
    }
}

impl Main {
    fn device_card(&self, loaded: &Loaded, context: &ViewContext<Self>) -> View {
        let names = loaded.devices.iter().map(|d| d.audio.name.clone());
        let status = self.device().map_or("No output found".into(), |d| {
            let profile = d.profile.as_ref();
            format!(
                "{} kHz  ·  Equalizer APO {}  ·  {}",
                d.audio.sample_rate as f32 / 1000.0,
                if d.apo { "active" } else { "not active" },
                profile.map_or("No profile".into(), |p| format!(
                    "{} ({})",
                    p.name, p.source
                )),
            )
        });
        let search = AutoSuggestBox::new()
            .automation_name("Headphone profile")
            .placeholder_text(format!("Search {} headphones", loaded.headphones.len()))
            .query_icon(Symbol::Find)
            .text(&self.query)
            .items_source(data::search(&loaded.headphones, &self.query))
            .on_text_changed(context.callback(|s: Rc<str>| Message::Query(s.to_string())))
            .on_suggestion_chosen(context.callback(|s: Rc<str>| Message::Choose(s.to_string())));
        let mut rows: Vec<View> = vec![
            heading("Output device"),
            ComboBox::new()
                .automation_name("Output device")
                .items_source(names.collect::<Vec<_>>())
                .selected_index(self.selected)
                .on_selection_changed(context.callback(Message::Select))
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .into(),
            dim(status),
            heading("Headphone profile"),
            search.into(),
        ];
        if let Some(name) = &self.chosen {
            rows.push(dim(format!("Impulse would now get and apply {name}.")));
        }
        card(StackPanel::new().spacing(8.0).children(rows))
    }

    fn response_card(&self, device: &Device, context: &ViewContext<Self>) -> View {
        let name = device.profile.as_ref().map_or("", |p| p.name.as_str());
        let mut rows: Vec<View> = vec![heading(format!("Response of {name}"))];
        if let Some(data) = &self.curve {
            let chart = Chart {
                data: data.clone(),
                bass_gain: self.bass_gain as f32,
                bass_fc: self.bass_fc as f32,
                shown: self.shown,
                dark: self.dark,
            };
            let graph = canvas_invalidated(&self.redraw, move |c| chart.draw(c));
            rows.push(Border::new().height(260.0).content(graph).into());
            let (raw, green) = match self.dark {
                true => (0x8b90a0, 0x7ee0a3),
                false => (0x6d7382, 0x159a5c),
            };
            let lines = [
                ("Raw", Line::Raw, self.shown.raw, Some(raw)),
                ("Target", Line::Target, self.shown.target, Some(0x58a6e8)),
                (
                    "Corrected",
                    Line::Corrected,
                    self.shown.corrected,
                    Some(green),
                ),
                ("Smoothed", Line::Smoothed, self.shown.smoothed, None),
            ];
            let boxes = lines.map(|(name, line, on, color)| {
                CheckBox::new()
                    .automation_name(name)
                    .content(key(name, color))
                    .min_width(0.0)
                    .is_checked(on)
                    .on_is_checked_changed(
                        context.callback(move |on| Message::Show(line, on == Some(true))),
                    )
                    .into()
            });
            rows.push(
                StackPanel::new()
                    .orientation(Orientation::Horizontal)
                    .spacing(20.0)
                    .children(boxes.into_iter().collect::<Vec<View>>())
                    .into(),
            );
        }
        rows.push(slider_row(
            "Bass gain",
            match self.bass_gain {
                0.0 => "0.0 dB".into(),
                db => format!("{db:+.1} dB"),
            },
            BASS_GAIN_DB,
            0.5,
            self.bass_gain,
            context.callback(Message::BassGain),
        ));
        rows.push(slider_row(
            "Corner",
            format!("{:.0} Hz", self.bass_fc),
            BASS_FC_HZ,
            5.0,
            self.bass_fc,
            context.callback(Message::BassCorner),
        ));
        rows.push(setting(
            "Prevent distortion from bass boost",
            "Lowers the volume by as much as the bass is raised",
            switch(
                "Prevent distortion from bass boost",
                self.prevent_distortion,
                context.callback(Message::PreventDistortion),
            ),
        ));
        card(StackPanel::new().spacing(8.0).children(rows))
    }
}

fn card(content: impl Into<View>) -> View {
    Border::new()
        .background(ThemeBrush::CardBackground)
        .border_brush(ThemeBrush::CardStroke)
        .border_thickness(1.0)
        .corner_radius(4.0)
        .padding(16.0)
        .content(content)
        .into()
}

fn heading(text: impl AsRef<str>) -> View {
    TextBlock::new()
        .text(text)
        .font_weight(FontWeight::SEMI_BOLD)
        .text_trimming(TextTrimming::CharacterEllipsis)
        .into()
}

fn dim(text: impl AsRef<str>) -> View {
    TextBlock::new()
        .text(text)
        .font_size(12.0)
        .opacity(0.7)
        .text_wrapping(TextWrapping::Wrap)
        .into()
}

/// The name of a line in the graph, after a sample of its colour.
fn key(name: &str, color: Option<u32>) -> View {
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

/// A name with an optional explanation, and its control at the far end.
fn setting(name: &str, explanation: &str, control: impl Into<View>) -> View {
    let mut text: Vec<View> = vec![TextBlock::new().text(name).into()];
    if !explanation.is_empty() {
        text.push(dim(explanation));
    }
    Grid::new()
        .columns([GridLength::STAR, GridLength::Auto])
        .children((
            StackPanel::new()
                .vertical_alignment(VerticalAlignment::Center)
                .children(text),
            Border::new().grid_column(1).content(control),
        ))
        .into()
}

fn switch(name: &str, on: bool, changed: Callback<bool>) -> ToggleSwitch {
    ToggleSwitch::new()
        .automation_name(name)
        .min_width(0.0)
        .is_on(on)
        .on_content("On")
        .off_content("Off")
        .on_toggled(changed)
}

fn slider_row(
    name: &str,
    shown: String,
    (min, max): (f32, f32),
    step: f64,
    value: f64,
    changed: Callback<f64>,
) -> View {
    let center = VerticalAlignment::Center;
    Grid::new()
        .columns([
            GridLength::Pixel(110.0),
            GridLength::Pixel(70.0),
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
                .value(value)
                .on_value_changed(changed),
        ))
        .into()
}
