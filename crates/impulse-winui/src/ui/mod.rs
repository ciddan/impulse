//! The window. It only shows things: everything it changes, it asks from the
//! tray process.

mod chart;
mod parts;
mod search;
mod surround;
mod system;

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;

use impulse_core::curves::CurveData;
use impulse_core::gain::{BASS_FC_HZ, BASS_GAIN_DB, DEFAULT_BASS_FC_HZ, HEADROOM_DB};
use impulse_core::profiles::CUSTOM_SOURCE;
use impulse_core::state::AssignedProfile;
use impulse_windows::config_txt::OtherEq;
use impulse_windows::engine::{DeviceView, Status};
use impulse_windows::surround::View as SurroundView;
use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
use windows_canvas::{canvas_invalidated, Invalidator};
use windows_reactor::*;

use crate::updater::Offer;
use crate::wire::{Ask, News, Request};
use chart::{Chart, Colors, Shown};
use parts::*;
use search::Headphones;

/// The size of the window, without its frame.
const SIZE: (f64, f64) = (800.0, 860.0);
const EQUALIZER_APO: &str = "https://sourceforge.net/projects/equalizerapo/";
const AUTOEQ: &str = "https://github.com/jaakkopasanen/AutoEq";
/// The lowest headroom that the slider has, unless the setting is lower.
const LOWEST_HEADROOM_DB: f32 = -12.0;

pub fn run() {
    if let Err(e) = App::run_component::<Main>(()) {
        eprintln!("the window: {e}");
        std::process::exit(1);
    }
}

/// End the window at once. It has nothing of its own to save.
fn end() -> ! {
    unsafe {
        let _ = TerminateProcess(GetCurrentProcess(), 0);
    }
    std::process::exit(0)
}

pub struct Main {
    next_id: u64,
    window: isize,
    /// None until the tray process has told.
    status: Option<Box<Status>>,
    surround: Option<Box<SurroundView>>,
    /// Which page is shown.
    on_surround: bool,
    starts_with_windows: bool,
    update: Option<Offer>,
    /// The user's choice of device. The default one until then.
    guid: Option<String>,

    headphones: Vec<Headphones>,
    fetched_at: Option<u64>,
    /// The request for the list of headphones.
    fetching: Option<u64>,
    query: String,
    suggestions: Vec<String>,
    /// Which of the measurements of the headphones that were found.
    measured: usize,

    /// The request that everything else has to wait for.
    busy: Option<u64>,
    /// Whether that one gets a new profile.
    applying: bool,
    picking: bool,
    /// The last request from a slider. What the window shows is newer than any
    /// status until it's answered.
    slider: Option<u64>,
    /// A second click is needed to turn other EQ off or on.
    confirming: bool,
    error: Option<String>,

    curve: Option<Arc<CurveData>>,
    /// What the curve is of: the device and its profile.
    curve_of: Option<(String, String, String)>,
    curve_pending: bool,
    shown: Shown,
    dark: bool,
    redraw: Invalidator,
}

#[derive(Clone, Copy)]
pub enum Line {
    Raw,
    Target,
    Shelf,
    Corrected,
    Smoothed,
}

pub enum Message {
    /// Show the Surround page, or the one for headphones.
    SurroundPage(bool),
    Surround(surround::Change),
    News(News),
    Window(isize),
    Dark(bool),
    Select(Option<usize>),
    Query(String),
    Measured(Option<usize>),
    Apply,
    PickFile,
    Picked(std::result::Result<Option<PathBuf>, String>),
    Refresh,
    Eq(bool),
    BassGain(f64),
    BassCorner(f64),
    Headroom(f64),
    PreventDistortion(bool),
    StartWithWindows(bool),
    Remove(String),
    SetUp,
    Keep,
    Confirm(bool),
    TurnOff,
    TurnOn,
    DeviceSelector,
    Update,
    Open(&'static str),
    Show(Line, bool),
    CloseError,
}

impl Main {
    fn device(&self) -> Option<&DeviceView> {
        let devices = &self.status.as_ref()?.devices;
        let chosen = |d: &&DeviceView| Some(&d.device.guid) == self.guid.as_ref();
        devices
            .iter()
            .find(chosen)
            .or_else(|| devices.iter().find(|d| d.device.is_default))
            .or_else(|| devices.first())
    }

    fn profile(&self) -> Option<&AssignedProfile> {
        self.device()?.assignment.as_ref()
    }

    /// Change what is shown of the device's profile, before it's really so.
    fn profile_mut(&mut self) -> Option<&mut AssignedProfile> {
        let guid = self.device()?.device.guid.clone();
        let devices = &mut self.status.as_mut()?.devices;
        let device = devices.iter_mut().find(|d| d.device.guid == guid)?;
        device.assignment.as_mut()
    }

    fn installed(&self) -> bool {
        self.status.as_ref().is_some_and(|s| s.eapo.installed)
    }

    /// Send a request to the tray process, and return its number.
    fn ask(&mut self, ask: Ask) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        let sent = serde_json::to_string(&Request { id, ask })
            .map_err(std::io::Error::from)
            .and_then(|line| {
                let mut out = std::io::stdout().lock();
                writeln!(out, "{line}")?;
                out.flush()
            });
        if sent.is_err() {
            // The tray process is gone, and nothing works without it.
            end();
        }
        id
    }

    /// Ask for something that the rest has to wait for.
    fn ask_alone(&mut self, ask: Ask) {
        if self.busy.is_none() {
            self.error = None;
            self.applying = matches!(ask, Ask::Apply { .. } | Ask::ApplyFile { .. });
            self.busy = Some(self.ask(ask));
        }
    }

    fn fetch_headphones(&mut self, refresh: bool) {
        if self.fetching.is_none() {
            self.fetching = Some(self.ask(Ask::Headphones { refresh }));
        }
    }

    fn set_query(&mut self, query: String) {
        self.suggestions = search::search(&self.headphones, &query)
            .into_iter()
            .map(|h| h.name.clone())
            .collect();
        self.query = query;
        self.measured = 0;
    }

    /// Get the curve of the selected device's profile, if it's another one.
    fn update_curve(&mut self) {
        let wanted = self.device().and_then(|d| {
            let profile = d.assignment.as_ref()?;
            Some((
                d.device.guid.clone(),
                profile.source.clone(),
                profile.name.clone(),
            ))
        });
        if wanted == self.curve_of {
            return;
        }
        self.curve = None;
        self.curve_pending = wanted.is_some();
        if let Some((guid, ..)) = &wanted {
            self.ask(Ask::Curve { guid: guid.clone() });
        }
        self.curve_of = wanted;
    }

    fn set_status(&mut self, mut status: Box<Status>) {
        if self.slider.is_some() {
            if let Some(old) = &self.status {
                status.headroom_db = old.headroom_db;
                for device in &mut status.devices {
                    let same = |d: &&DeviceView| d.device.guid == device.device.guid;
                    let shown = old.devices.iter().find(same);
                    if let (Some(new), Some(old)) = (
                        &mut device.assignment,
                        shown.and_then(|d| d.assignment.as_ref()),
                    ) {
                        new.bass_gain_db = old.bass_gain_db;
                        new.bass_fc = old.bass_fc;
                    }
                }
            }
        }
        self.status = Some(status);
        if self.guid.is_none() {
            // Stay with it, also when another one becomes the default. With
            // surround on, what programs play on isn't where they are heard.
            let headphones = self.surround.as_ref().and_then(|surround| {
                let guid = surround.settings.headphones.clone();
                guid.filter(|_| surround.cable_is_default)
            });
            self.guid = headphones.or_else(|| self.device().map(|d| d.device.guid.clone()));
        }
        self.update_curve();
    }

    fn hear(&mut self, news: News) {
        match news {
            News::Status {
                status,
                surround,
                starts_with_windows,
                update,
            } => {
                self.starts_with_windows = starts_with_windows;
                self.update = update;
                self.set_surround(surround);
                self.set_status(status);
            }
            News::Headphones(index) => {
                self.fetched_at = Some(index.fetched_at);
                self.headphones = search::group(index.entries);
                self.set_query(self.query.clone());
            }
            News::Curve { guid, curve } => {
                if self.curve_of.as_ref().is_some_and(|of| of.0 == guid) {
                    self.curve = curve.map(|curve| Arc::new(*curve));
                    self.curve_pending = false;
                }
            }
            News::Answer { id, error } => {
                if self.fetching == Some(id) {
                    self.fetching = None;
                }
                if self.busy == Some(id) {
                    self.busy = None;
                    if error.is_none() {
                        self.confirming = false;
                        if std::mem::take(&mut self.applying) {
                            self.set_query(String::new());
                            // It can be the same profile, with its files back.
                            self.curve_of = None;
                            self.update_curve();
                        }
                    }
                }
                if self.slider == Some(id) {
                    self.slider = None;
                    if error.is_some() {
                        // Show the setting as it really is.
                        self.ask(Ask::Status);
                    }
                }
                if error.is_some() {
                    self.error = error;
                }
            }
            News::Repaired => {
                self.curve_of = None;
                self.update_curve();
            }
            News::Show => {
                system::bring_to_front(self.window);
                self.ask(Ask::Shown);
            }
        }
    }

    fn set_bass(&mut self, change: impl FnOnce(&mut AssignedProfile) -> bool) {
        let Some(guid) = self.device().map(|d| d.device.guid.clone()) else {
            return;
        };
        let Some(profile) = self.profile_mut() else {
            return;
        };
        // The slider also says so when it wasn't the user.
        if !change(profile) {
            return;
        }
        let (gain_db, fc) = (profile.bass_gain_db, profile.bass_fc);
        self.slider = Some(self.ask(Ask::SetBass { guid, gain_db, fc }));
    }
}

/// Set a value, and return whether it was another one.
fn replace<T: PartialEq>(place: &mut T, value: T) -> bool {
    let is_new = *place != value;
    *place = value;
    is_new
}

impl Component for Main {
    type Input = ();
    type Message = Message;

    fn create(_: &(), context: &ComponentContext<Self>) -> Self {
        let _ = context.run_window(|window| {
            let window = window.as_raw() as isize;
            system::set_icon(window);
            Message::Window(window)
        });
        let sender = context.completion();
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                match serde_json::from_str(&line) {
                    Ok(news) => {
                        let _ = sender.clone().complete(Message::News(news));
                    }
                    Err(e) => eprintln!("from the tray process: {e}"),
                }
            }
            // The tray process has closed the connection: Impulse quits.
            end();
        });
        let mut main = Self {
            next_id: 0,
            window: 0,
            status: None,
            surround: None,
            on_surround: false,
            starts_with_windows: false,
            update: None,
            guid: None,
            headphones: Vec::new(),
            fetched_at: None,
            fetching: None,
            query: String::new(),
            suggestions: Vec::new(),
            measured: 0,
            busy: None,
            applying: false,
            picking: false,
            slider: None,
            confirming: false,
            error: None,
            curve: None,
            curve_of: None,
            curve_pending: false,
            shown: Shown {
                raw: true,
                target: true,
                shelf: true,
                corrected: true,
                smoothed: true,
            },
            dark: true,
            redraw: Invalidator::new(),
        };
        main.ask(Ask::Status);
        main.fetch_headphones(false);
        main
    }

    fn update(&mut self, message: Message, context: &ComponentContext<Self>) {
        match message {
            Message::News(news) => self.hear(news),
            Message::Window(window) => {
                self.window = window;
                system::bring_to_front(window);
            }
            Message::Dark(dark) => self.dark = dark,
            Message::SurroundPage(on) => self.on_surround = on,
            Message::Surround(change) => self.change_surround(change, context),
            Message::Select(index) => {
                let chosen = index.and_then(|i| self.status.as_ref()?.devices.get(i));
                if let Some(device) = chosen {
                    self.guid = Some(device.device.guid.clone());
                    self.update_curve();
                }
            }
            Message::Query(query) => {
                if query != self.query {
                    self.set_query(query);
                }
            }
            Message::Measured(index) => self.measured = index.unwrap_or(0),
            Message::Apply => {
                let found = search::named(&self.headphones, &self.query)
                    .and_then(|h| h.measured.get(self.measured))
                    .cloned();
                if let (Some(headphone), Some(device)) = (found, self.device()) {
                    let device = &device.device;
                    self.ask_alone(Ask::Apply {
                        guid: device.guid.clone(),
                        device: device.name.clone(),
                        headphone,
                    });
                }
            }
            Message::PickFile => {
                if !self.picking {
                    self.picking = true;
                    let window = self.window;
                    context.spawn_background(move |_| {
                        Message::Picked(system::pick_wav(window).map_err(|e| format!("{e:#}")))
                    });
                }
            }
            Message::Picked(picked) => {
                self.picking = false;
                match picked {
                    Ok(Some(file)) => {
                        if let Some(device) = self.device().map(|d| d.device.clone()) {
                            self.ask_alone(Ask::ApplyFile {
                                guid: device.guid,
                                device: device.name,
                                file,
                            });
                        }
                    }
                    Ok(None) => {}
                    Err(e) => self.error = Some(e),
                }
            }
            Message::Refresh => {
                self.error = None;
                self.fetch_headphones(true);
            }
            Message::Eq(on) => {
                if let Some(status) = &mut self.status {
                    if replace(&mut status.master_enabled, on) {
                        self.ask_alone(Ask::SetEq(on));
                    }
                }
            }
            Message::BassGain(db) => {
                self.set_bass(|profile| replace(&mut profile.bass_gain_db, db as f32));
            }
            Message::BassCorner(hz) => {
                self.set_bass(|profile| replace(&mut profile.bass_fc, hz as f32));
            }
            Message::Headroom(db) => {
                let db = db as f32;
                if let Some(status) = &mut self.status {
                    if replace(&mut status.headroom_db, db) {
                        self.slider = Some(self.ask(Ask::SetHeadroom(db)));
                    }
                }
            }
            Message::PreventDistortion(on) => {
                if let Some(status) = &mut self.status {
                    if replace(&mut status.compensate_shelf, on) {
                        self.ask(Ask::PreventDistortion(on));
                    }
                }
            }
            Message::StartWithWindows(on) => {
                if replace(&mut self.starts_with_windows, on) {
                    self.ask(Ask::StartWithWindows(on));
                }
            }
            Message::Remove(guid) => self.ask_alone(Ask::RemoveProfile { guid }),
            Message::SetUp => self.ask_alone(Ask::SetUpInclude),
            Message::Keep => {
                if let Some(lines) = self.other_eq().map(|eq| eq.lines.clone()) {
                    self.ask_alone(Ask::KeepOtherEq { lines });
                }
            }
            Message::Confirm(confirming) => self.confirming = confirming,
            Message::TurnOff => {
                // Only what the user was shown.
                if let Some(lines) = self.other_eq().map(|eq| eq.lines.clone()) {
                    self.ask_alone(Ask::TurnOffOtherEq { lines });
                }
            }
            Message::TurnOn => self.ask_alone(Ask::TurnOnOtherEq),
            Message::DeviceSelector => {
                self.error = None;
                self.ask(Ask::OpenDeviceSelector);
            }
            Message::Update => {
                self.error = None;
                self.ask(Ask::InstallUpdate);
            }
            Message::Open(address) => system::open_page(address),
            Message::Show(line, on) => match line {
                Line::Raw => self.shown.raw = on,
                Line::Target => self.shown.target = on,
                Line::Shelf => self.shown.shelf = on,
                Line::Corrected => self.shown.corrected = on,
                Line::Smoothed => self.shown.smoothed = on,
            },
            Message::CloseError => self.error = None,
        }
        self.redraw.invalidate();
    }

    fn view(&self, _: &(), context: &mut ViewContext<Self>) -> View {
        context.on_color_scheme(context.callback(|s| Message::Dark(s == ColorScheme::Dark)));
        context.window_title("Impulse");
        let ((x, y), (width, height)) = system::centered(SIZE);
        context.window_visuals(
            WindowVisuals::new()
                .client_size(width, height)
                .initial_position(ScreenPoint { x, y })
                .constraints(WindowConstraints {
                    min_width: Some(480.0),
                    min_height: Some(400.0),
                    ..Default::default()
                })
                .theme(match crate::test_setting("IMPULSE_TEST_THEME").as_deref() {
                    Some("light") => WindowTheme::Light,
                    Some("dark") => WindowTheme::Dark,
                    _ => WindowTheme::System,
                })
                .backdrop(SystemBackdrop::Mica),
        );

        let mut cards: Vec<View> = Vec::new();
        if self.status.is_some() {
            cards.extend(self.update_banner(context));
        }
        if self.on_surround && self.surround.is_some() {
            cards.extend(self.surround_cards(context));
        } else if let Some(status) = &self.status {
            cards.extend(self.setup_banner(status, context));
            cards.push(self.eq_card(status, context));
            cards.push(self.device_card(status, context));
            if let Some(profile) = self.profile() {
                cards.push(self.response_card(status, profile, context));
            }
            cards.push(self.headroom_card(status, context));
            cards.extend(self.other_profiles_card(status, context));
            if status.eapo.other_eq_off {
                cards.push(self.turned_off_card(context));
            }
            cards.push(self.start_card(context));
            cards.push(self.footer(context));
        } else if self.error.is_none() {
            cards.push(dim("Loading…"));
        }

        let mut content = vec![
            TitleBar::new()
                .title("Impulse")
                .icon(Icon::image_data(EncodedImage::from_static(include_bytes!(
                    "../../../../src-tauri/icons/32x32.png"
                ))))
                .into(),
            self.pages(context),
            ScrollView::new()
                .grid_row(3)
                .content(
                    StackPanel::new()
                        .spacing(4.0)
                        .max_width(1000.0)
                        .margin(Thickness::new(24.0, 8.0, 24.0, 24.0))
                        .children(cards),
                )
                .into(),
        ];
        if let Some(error) = &self.error {
            // Outside what scrolls, so that it's always seen.
            let bar = InfoBar::new()
                .title("That didn't work")
                .message(error)
                .severity(InfoBarSeverity::Error)
                .is_open(true)
                .on_closed(context.callback(|()| Message::CloseError));
            let margin = Thickness::new(24.0, 8.0, 24.0, 0.0);
            content.push(Border::new().grid_row(2).margin(margin).content(bar).into());
        }
        let grid = Grid::new().rows([
            GridLength::Auto,
            GridLength::Auto,
            GridLength::Auto,
            GridLength::STAR,
        ]);
        let grid = match system::has_mica() {
            true => grid,
            false => grid.background(ThemeBrush::SolidBackground),
        };
        grid.children(content).into()
    }
}

/// The parts of the window, from top to bottom.
impl Main {
    /// EQ in Equalizer APO that isn't Impulse's, if the user should hear of it.
    fn other_eq(&self) -> Option<&OtherEq> {
        let status = self.status.as_ref()?;
        status
            .eapo
            .other_eq
            .as_ref()
            .filter(|_| !status.other_eq_kept)
    }

    fn update_banner(&self, context: &ViewContext<Self>) -> Option<View> {
        let Offer {
            version,
            installing,
        } = self.update.as_ref()?;
        let install = Button::new()
            .style(ButtonStyle::Accent)
            .content(match installing {
                true => "Installing…",
                false => "Install and restart",
            })
            .is_enabled(!installing)
            .on_click(context.callback(|()| Message::Update));
        Some(banner(
            InfoBarSeverity::Informational,
            &format!("Impulse {version} is available"),
            "",
            [install.into()],
        ))
    }

    fn setup_banner(&self, status: &Status, context: &ViewContext<Self>) -> Option<View> {
        let free = self.busy.is_none();
        if !status.eapo.installed {
            return Some(banner(
                InfoBarSeverity::Warning,
                "Equalizer APO is not installed",
                "Impulse needs Equalizer APO to process sound. Install it, turn it on for your \
                 playback device, and restart. Impulse takes over from there.",
                [Button::new()
                    .content("Download Equalizer APO")
                    .on_click(context.callback(|()| Message::Open(EQUALIZER_APO)))
                    .into()],
            ));
        }
        if !status.eapo.include_installed {
            return Some(banner(
                InfoBarSeverity::Warning,
                "One step left",
                "Impulse has to be added to Equalizer APO's config.",
                [Button::new()
                    .content("Set up now")
                    .is_enabled(free)
                    .on_click(context.callback(|()| Message::SetUp))
                    .into()],
            ));
        }
        let eq = self.other_eq()?;
        let button = |text: &str| Button::new().content(text).is_enabled(free);
        if self.confirming {
            return Some(banner(
                InfoBarSeverity::Warning,
                if eq.is_example {
                    "This can make the sound up to 6 dB louder"
                } else {
                    "This can make the sound louder"
                },
                "Pause your music or turn the volume down first. You can turn it back on later.",
                [
                    button("Turn it off now")
                        .on_click(context.callback(|()| Message::TurnOff))
                        .into(),
                    button("Cancel")
                        .on_click(context.callback(|()| Message::Confirm(false)))
                        .into(),
                ],
            ));
        }
        let keep = button("Keep").on_click(context.callback(|()| Message::Keep));
        let turn_off = button("Turn off…").on_click(context.callback(|()| Message::Confirm(true)));
        Some(if eq.is_example {
            banner(
                InfoBarSeverity::Warning,
                "Equalizer APO's example EQ is also active",
                "It came with Equalizer APO. It lowers the volume by 6 dB and boosts the bass, \
                 on top of your headphone profile.",
                [turn_off.into(), keep.into()],
            )
        } else {
            let text = format!(
                "It changes the sound on top of your headphone profile. Keep it if you set it up \
                 yourself.\n\n{}",
                eq.lines.join("\n")
            );
            banner(
                InfoBarSeverity::Informational,
                "Another Equalizer APO setup is also active",
                &text,
                [keep.into(), turn_off.into()],
            )
        })
    }

    fn eq_card(&self, status: &Status, context: &ViewContext<Self>) -> View {
        let on = status.master_enabled;
        let switch = switch("Equalization", on, context.callback(Message::Eq))
            .is_enabled(self.busy.is_none() && status.eapo.installed);
        card(setting("Equalization", "", switch))
    }

    fn device_card(&self, status: &Status, context: &ViewContext<Self>) -> View {
        let device = self.device();
        let is_it = |d: &DeviceView| device.is_some_and(|it| it.device.guid == d.device.guid);
        let names = status.devices.iter().map(|d| {
            let default = if d.device.is_default {
                " (default)"
            } else {
                ""
            };
            format!("{}{default}", d.device.name)
        });
        let mut rows: Vec<View> = vec![
            heading("Output device"),
            ComboBox::new()
                .automation_name("Output device")
                .items_source(names.collect::<Vec<_>>())
                .selected_index(status.devices.iter().position(is_it))
                .on_selection_changed(context.callback(Message::Select))
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .into(),
        ];
        let Some(device) = device else {
            rows.push(dim("No output device found"));
            return card(StackPanel::new().spacing(8.0).children(rows));
        };
        let mut facts = vec![format!(
            "{:.1} kHz",
            f64::from(device.device.sample_rate) / 1000.0
        )];
        if status.eapo.installed {
            facts.push(match device.apo_enabled {
                true => "Equalizer APO is active".into(),
                false => "Equalizer APO is not active".into(),
            });
        }
        facts.push(match &device.assignment {
            Some(p) => format!("{} ({})", p.name, p.source),
            None => "No profile".into(),
        });
        rows.push(dim(facts.join("  ·  ")));
        if status.eapo.installed && !device.apo_enabled {
            rows.push(banner(
                InfoBarSeverity::Warning,
                "Equalizer APO isn't enabled on this device",
                "Enable it in its Device Selector. That's needed once, and restarts the sound. \
                 Then the profiles you apply here will work.",
                [Button::new()
                    .content("Open Device Selector")
                    .on_click(context.callback(|()| Message::DeviceSelector))
                    .into()],
            ));
        }
        rows.push(heading("Headphone profile"));
        rows.extend(self.search_rows(device, context));
        card(StackPanel::new().spacing(8.0).children(rows))
    }

    fn search_rows(&self, device: &DeviceView, context: &ViewContext<Self>) -> Vec<View> {
        let free = self.busy.is_none() && self.installed();
        let hint = match self.fetching {
            Some(_) if self.headphones.is_empty() => "Loading the AutoEq database…".into(),
            _ => format!("Search {} headphones", self.headphones.len()),
        };
        let mut rows: Vec<View> = vec![AutoSuggestBox::new()
            .automation_name("Search headphones")
            .placeholder_text(hint)
            .query_icon(Symbol::Find)
            .is_enabled(self.installed() && !self.headphones.is_empty())
            .text(&self.query)
            .items_source(self.suggestions.clone())
            .on_text_changed(
                context.callback(|text: std::rc::Rc<str>| Message::Query(text.to_string())),
            )
            .into()];

        if let Some(found) = search::named(&self.headphones, &self.query) {
            let measured = found.measured.iter().map(|m| {
                let without = if m.has_ir {
                    ""
                } else {
                    " (no impulse response)"
                };
                format!("{} · {}{without}", m.source, m.form)
            });
            let apply = Button::new()
                .style(ButtonStyle::Accent)
                .content(if self.busy.is_some() && self.applying {
                    "Applying…"
                } else {
                    "Apply"
                })
                .is_enabled(free)
                .on_click(context.callback(|()| Message::Apply));
            rows.push(
                Grid::new()
                    .columns([GridLength::STAR, GridLength::Auto])
                    .column_spacing(8.0)
                    .children((
                        ComboBox::new()
                            .automation_name("Measured by")
                            .items_source(measured.collect::<Vec<_>>())
                            .selected_index(self.measured)
                            .on_selection_changed(context.callback(Message::Measured))
                            .horizontal_alignment(HorizontalAlignment::Stretch),
                        Border::new().grid_column(1).content(apply),
                    ))
                    .into(),
            );
        } else if !self.query.trim().is_empty() && self.suggestions.is_empty() {
            rows.push(dim("No matches. Try fewer words."));
        }

        if self.query.is_empty() {
            let own = device
                .assignment
                .as_ref()
                .filter(|p| p.source == CUSTOM_SOURCE)
                .map_or(String::new(), |p| format!("Loaded: {}.wav", p.name));
            rows.push(row([
                Button::new()
                    .content("Load custom impulse response…")
                    .is_enabled(free && !self.picking)
                    .on_click(context.callback(|()| Message::PickFile))
                    .into(),
                dim(own),
            ]));
        }
        rows
    }

    fn response_card(
        &self,
        status: &Status,
        profile: &AssignedProfile,
        context: &ViewContext<Self>,
    ) -> View {
        let guid = self.device().map(|d| d.device.guid.clone());
        let own = match profile.source == CUSTOM_SOURCE {
            true => " (custom impulse response)",
            false => "",
        };
        let remove = Button::new()
            .content("Remove profile")
            .automation_name(format!("Remove {}", profile.name))
            .is_enabled(self.busy.is_none())
            .on_click(
                context.callback(move |()| Message::Remove(guid.clone().unwrap_or_default())),
            );
        let mut rows: Vec<View> = vec![beside(
            heading(format!("Response of {}{own}", profile.name)),
            remove,
        )];
        let (gain, corner) = (profile.bass_gain_db, profile.bass_fc);
        rows.extend(self.graph_rows(gain, corner, context));

        let volume = match status.compensate_shelf && gain > 0.0 {
            true => format!(" Volume: {:.1} dB.", status.headroom_db - gain),
            false => String::new(),
        };
        rows.push(slider_row(
            "Bass gain",
            signed_db(gain),
            BASS_GAIN_DB,
            0.5,
            gain,
            context.callback(Message::BassGain),
        ));
        rows.push(slider_row(
            "Corner",
            format!("{corner:.0} Hz"),
            BASS_FC_HZ,
            5.0,
            if corner.is_finite() {
                corner
            } else {
                DEFAULT_BASS_FC_HZ
            },
            context.callback(Message::BassCorner),
        ));
        const PREVENT: &str = "Prevent distortion from bass boost";
        rows.push(setting(
            PREVENT,
            &format!("Lowers the volume by as much as the bass is raised.{volume}"),
            switch(
                PREVENT,
                status.compensate_shelf,
                context.callback(Message::PreventDistortion),
            ),
        ));
        if gain > 0.0 && !status.compensate_shelf {
            rows.push(dim(format!(
                "This boost of {gain:.1} dB can distort loud music. Lower the headroom to make \
                 room for it."
            )));
        }
        card(StackPanel::new().spacing(8.0).children(rows))
    }

    fn graph_rows(&self, gain: f32, corner: f32, context: &ViewContext<Self>) -> Vec<View> {
        const MISSING: &str = "This profile's impulse response is missing or can't be read. \
                               Apply the profile again to restore it.";
        let missing = || banner(InfoBarSeverity::Warning, "No EQ is active", MISSING, []);
        let Some(data) = &self.curve else {
            return match self.curve_pending {
                true => vec![Border::new()
                    .height(GRAPH_HEIGHT)
                    .content(dim("Loading…"))
                    .into()],
                false => vec![missing()],
            };
        };
        let colors = Colors::new(self.dark, system::contrast_theme());
        let chart = Chart {
            data: data.clone(),
            bass_gain: gain,
            bass_fc: corner,
            shown: self.shown,
            colors,
            text_scale: system::text_scale() as f32,
        };
        let graph = canvas_invalidated(&self.redraw, move |c| chart.draw(c));
        let main = match data.raw.is_empty() {
            true => "Correction",
            false => "Corrected",
        };
        let shown = &self.shown;
        let lines = [
            (
                !data.raw.is_empty(),
                "Raw",
                Line::Raw,
                shown.raw,
                Some(colors.raw),
            ),
            (
                !data.target.is_empty(),
                "Target",
                Line::Target,
                shown.target,
                Some(colors.target),
            ),
            (
                gain != 0.0,
                "Bass shelf",
                Line::Shelf,
                shown.shelf,
                Some(colors.shelf),
            ),
            (
                !data.eq.is_empty(),
                main,
                Line::Corrected,
                shown.corrected,
                Some(colors.corrected),
            ),
            (
                !data.smoothed.is_empty(),
                "Smoothed",
                Line::Smoothed,
                shown.smoothed,
                None,
            ),
        ];
        let boxes: Vec<View> = lines
            .into_iter()
            .filter(|line| line.0)
            .map(|(_, name, line, on, color)| {
                CheckBox::new()
                    .automation_name(name)
                    .content(key(name, color.map(|c| c.0)))
                    .min_width(0.0)
                    .is_checked(on)
                    .on_is_checked_changed(
                        context.callback(move |on| Message::Show(line, on == Some(true))),
                    )
                    .into()
            })
            .collect();
        vec![
            Border::new()
                .height(GRAPH_HEIGHT)
                .automation_name("Frequency response")
                .content(graph)
                .into(),
            wrapped(boxes, 128.0),
            match data.eq.is_empty() {
                true => missing(),
                false => dim(format!(
                    "Measured from the impulse response in use. It has {:.1} dB of gain built \
                     in, which the graph leaves out.",
                    data.ir_preamp_db
                )),
            },
        ]
    }

    fn headroom_card(&self, status: &Status, context: &ViewContext<Self>) -> View {
        let db = status.headroom_db;
        let lowest = match db < LOWEST_HEADROOM_DB {
            true => HEADROOM_DB.0,
            false => LOWEST_HEADROOM_DB,
        };
        card(StackPanel::new().spacing(4.0).children((
            slider_row(
                "Headroom",
                format!("{db:.1} dB"),
                (lowest, HEADROOM_DB.1),
                0.5,
                db,
                context.callback(Message::Headroom),
            ),
            dim("Extra margin for loud masters and peaks between samples. −3 dB is a comfortable default."),
        )))
    }

    fn other_profiles_card(&self, status: &Status, context: &ViewContext<Self>) -> Option<View> {
        let selected = self.device().map(|d| &d.device.guid);
        let connected = status.devices.iter().filter_map(|d| {
            let profile = d.assignment.as_ref()?;
            let is_other = Some(&d.device.guid) != selected;
            is_other.then(|| (&d.device.guid, profile, format!("On {}", d.device.name)))
        });
        let offline = status.offline_assignments.iter().map(|o| {
            let place = format!("On {} (disconnected)", o.device_name);
            (&o.device_guid, &o.assignment, place)
        });
        let others: Vec<View> = connected
            .chain(offline)
            .map(|(guid, profile, place)| {
                let guid = guid.clone();
                let remove = Button::new()
                    .content("Remove")
                    .automation_name(format!("Remove {}. {place}", profile.name))
                    .is_enabled(self.busy.is_none())
                    .on_click(context.callback(move |()| Message::Remove(guid.clone())));
                setting(&profile.name, &place, remove)
            })
            .collect();
        if others.is_empty() {
            return None;
        }
        let mut rows = vec![heading("Other active profiles")];
        rows.extend(others);
        Some(card(StackPanel::new().spacing(8.0).children(rows)))
    }

    fn turned_off_card(&self, context: &ViewContext<Self>) -> View {
        let button = |text: &str| Button::new().content(text).is_enabled(self.busy.is_none());
        // Other EQ that is active now has the question at the top.
        if self.confirming && self.other_eq().is_none() {
            return banner(
                InfoBarSeverity::Warning,
                "This changes the volume",
                "Pause your music or turn the volume down first.",
                [
                    button("Turn it on now")
                        .on_click(context.callback(|()| Message::TurnOn))
                        .into(),
                    button("Cancel")
                        .on_click(context.callback(|()| Message::Confirm(false)))
                        .into(),
                ],
            );
        }
        card(setting(
            "You turned off the other EQ in Equalizer APO",
            "",
            button("Turn it back on…").on_click(context.callback(|()| Message::Confirm(true))),
        ))
    }

    fn start_card(&self, context: &ViewContext<Self>) -> View {
        const START: &str = "Start with Windows";
        let changed = context.callback(Message::StartWithWindows);
        card(setting(
            START,
            "Impulse then starts in the notification area, without this window.",
            switch(START, self.starts_with_windows, changed),
        ))
    }

    fn footer(&self, context: &ViewContext<Self>) -> View {
        let database = self
            .fetched_at
            .and_then(system::date)
            .map_or(String::new(), |date| format!("Database: {date}"));
        let refresh = match self.fetching {
            Some(_) => "Refreshing…",
            None => "Refresh",
        };
        row([
            dim(database),
            HyperlinkButton::new()
                .content(refresh)
                .automation_name("Refresh the headphone database")
                .is_enabled(self.fetching.is_none())
                .on_click(context.callback(|()| Message::Refresh))
                .into(),
            HyperlinkButton::new()
                .content("AutoEq")
                .automation_name("AutoEq's web page")
                .on_click(context.callback(|()| Message::Open(AUTOEQ)))
                .into(),
            dim(format!("v{}", crate::VERSION)),
        ])
    }
}
