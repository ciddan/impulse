//! What the app does when something happens.

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::Result;
use impulse_core::autoeq::{self, HeadphoneEntry};
use impulse_core::curves::CurveData;
use impulse_core::heads::Fit;
use relm4::adw::prelude::*;
use relm4::{adw, gtk, Component, ComponentParts, ComponentSender};

use impulse_linux::engine::{Engine, Runner};
use impulse_linux::guard::Places;
use impulse_linux::pipewire::{self, Monitor, Output};
use impulse_linux::settings::{config_home, data_dir, Headphones, Listen, Removed, Settings};
use impulse_linux::status::{Guard, Sound};
use impulse_linux::tray::{self, TrayIcon};
use impulse_linux::{login, profiles, spaces, worker};

use super::add::{self, Choice};
use super::view::Widgets;
use super::{ask, guide, surround};

#[derive(Debug)]
pub enum Msg {
    Sound(Sound),
    PipeWireGone,
    /// The sound now is as these settings had it.
    Applied(Listen, Result<()>),
    /// The sound now is as if there were no Impulse.
    Stopped(Result<()>),
    Enable(bool),
    Use(usize),
    Remove(usize),
    Undo(Removed),
    Bass(f64),
    BassFc(f64),
    Compensate(bool),
    Headroom(f64),
    Limiter(bool),
    Trim(f64),
    FindHeadphones,
    ChooseFile(Output),
    AddAutoEq(HeadphoneEntry, Output),
    AddFile(PathBuf, Output),
    /// Turn Surround on or off, asking first where needed.
    Surround(bool),
    SetUp,
    SurroundOn,
    /// The volume is down, so the EQ of an output may go.
    RemoveNow(usize),
    ChooseRoom,
    ChooseHead,
    Room(Option<String>),
    Head(String),
    FindMyHead,
    /// Raise or lower the one from the guide.
    AdjustHeight,
    /// The guide found this one.
    MyHead(String),
    RoomAmount(f64),
    RoomVoices(f64),
    RoomBass(bool),
    Listen(Listen),
    /// Pick a recording of one's own. It gets used as the message says.
    ChooseRecording(fn(Option<String>) -> Msg),
    AddRecording(PathBuf, fn(Option<String>) -> Msg),
    /// Set up the sound at login, or not.
    AtLogin(bool),
    CloseToTray(bool),
    Tray(tray::Event),
    Say(&'static str),
    /// Show the window, wherever it is.
    Open,
    Close,
    /// Turn everything off and leave, after asking.
    Quit,
    QuitNow,
}

pub enum Done {
    Index(Result<Vec<HeadphoneEntry>>),
    Added(Result<Headphones>),
    Curves(String, Result<CurveData>),
    StartMonitor,
    SetUp(Result<()>),
    /// A recording is here, so this can happen.
    Fetched(Result<()>, Msg),
    OwnRecording(Result<Msg>),
    AtLogin(bool, Result<()>),
}

impl std::fmt::Debug for Done {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Done")
    }
}

pub struct App {
    settings: Settings,
    data_dir: PathBuf,
    /// Settings sent here are put into effect in the background. None stops
    /// everything.
    engine: mpsc::Sender<Option<Settings>>,
    monitor: Option<Monitor>,
    sound: Sound,
    /// Which headphones the chart is for, and its data once loaded.
    curves: Option<(String, Option<CurveData>)>,
    /// The window goes away once the sound is back to the settings.
    closing: bool,
    /// Nothing may start the sound again.
    quitting: bool,
    tray: Option<TrayIcon>,
    /// Whether the icon can be seen, once that is known.
    in_tray: Option<bool>,
}

impl App {
    fn change_current(&mut self, change: impl FnOnce(&mut Headphones)) {
        let device = self.sound.default.clone();
        if let Some(h) = device.and_then(|d| self.settings.active_on_mut(&d)) {
            change(h);
        }
    }

    fn apply(&self) {
        if !self.quitting {
            let _ = self.engine.send(Some(self.settings.clone()));
        }
    }

    /// Keep and use the settings as they are now.
    fn commit(&self, widgets: &Widgets) {
        if let Err(e) = self.settings.save(&self.data_dir) {
            widgets.say(&format!("Couldn't save: {e:#}"));
        }
        self.apply();
    }

    fn watch(&mut self, sender: &ComponentSender<Self>) {
        let (changed, ended) = (sender.input_sender().clone(), sender.input_sender().clone());
        let mut last = None;
        self.monitor = Monitor::start(
            move |snapshot| {
                let sound = Sound::from(snapshot);
                if last.as_ref() != Some(&sound) {
                    last = Some(sound.clone());
                    let _ = changed.send(Msg::Sound(sound));
                }
            },
            move || {
                let _ = ended.send(Msg::PipeWireGone);
            },
        )
        .ok();
    }

    fn have(&self, recording: &str) -> bool {
        spaces::recording_file(&self.data_dir, recording).is_file()
    }

    /// Get a recording if it isn't here yet, `then` go on.
    fn fetch(&self, widgets: &Widgets, sender: &ComponentSender<Self>, name: String, then: Msg) {
        widgets.busy(true);
        let dir = self.data_dir.clone();
        sender
            .oneshot_command(async move { Done::Fetched(spaces::fetch(&dir, &name).await, then) });
    }

    fn set_at_login(&self, sender: &ComponentSender<Self>, on: bool) {
        sender.spawn_oneshot_command(move || {
            let program = std::env::current_exe().map_err(Into::into);
            let result = program.and_then(|p| login::set(&config_home(), &p, on));
            Done::AtLogin(on, result)
        });
    }

    /// Have an icon in the tray, or not, as the settings say.
    fn update_tray(&mut self, sender: &ComponentSender<Self>) {
        self.in_tray = None;
        self.tray = self.settings.close_to_tray.then(|| {
            let s = sender.input_sender().clone();
            TrayIcon::start(move |event| {
                let _ = s.send(Msg::Tray(event));
            })
        });
    }

    fn load_curves(&mut self, sender: &ComponentSender<Self>) {
        let Some(h) = self.sound.headphones(&self.settings).cloned() else {
            return;
        };
        let key = h.key();
        if self.curves.as_ref().is_some_and(|(k, _)| *k == key) {
            return;
        }
        self.curves = Some((key.clone(), None));
        let dir = self.data_dir.clone();
        sender.spawn_oneshot_command(move || Done::Curves(key, profiles::curves(&dir, &h)));
    }
}

impl Component for App {
    type Init = ();
    type Input = Msg;
    type Output = ();
    type CommandOutput = Done;
    type Root = adw::ApplicationWindow;
    type Widgets = Widgets;

    fn init_root() -> Self::Root {
        adw::ApplicationWindow::builder()
            .title("Impulse")
            .default_width(680)
            .default_height(900)
            .width_request(360)
            .height_request(300)
            .build()
    }

    fn init(_: (), root: Self::Root, sender: ComponentSender<Self>) -> ComponentParts<Self> {
        let mut widgets = Widgets::new(&root, sender.input_sender());
        let data_dir = data_dir();
        let loaded = Settings::load(&data_dir);
        let mut engine = Engine::new(data_dir.clone(), Runner::from_env());
        let results = sender.input_sender().clone();
        let mut model = App {
            settings: Settings::default(),
            data_dir,
            engine: worker::latest(
                move |settings: Option<Settings>| match settings {
                    Some(settings) => Msg::Applied(settings.listen, engine.apply(&settings)),
                    None => Msg::Stopped(engine.stop_all()),
                },
                move |done| results.send(done).is_ok(),
            ),
            monitor: None,
            sound: Sound::default(),
            curves: None,
            closing: false,
            quitting: false,
            tray: None,
            in_tray: None,
        };
        match loaded {
            Ok(settings) => {
                model.settings = settings;
                model.apply();
                model.watch(&sender);
                model.update_tray(&sender);
                if model.settings.at_login {
                    // The app may have moved.
                    model.set_at_login(&sender, true);
                }
                let guard = Places::of_user();
                if let Err(e) = guard.tidy() {
                    widgets.say(&format!("{e:#}"));
                }
                if model.settings.surround && !guard.installed() {
                    ask::update(&root, sender.input_sender());
                }
            }
            // Carrying on would replace the file, so stop here instead.
            Err(e) => widgets.show_broken_settings(&e),
        }
        let s = sender.input_sender().clone();
        root.connect_close_request(move |_| {
            s.emit(Msg::Close);
            gtk::glib::Propagation::Stop
        });
        let s = sender.input_sender().clone();
        let quit = gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string("<Control>q"),
            Some(gtk::CallbackAction::new(move |_, _| {
                s.emit(Msg::Quit);
                gtk::glib::Propagation::Stop
            })),
        );
        let shortcuts = gtk::ShortcutController::new();
        shortcuts.add_shortcut(quit);
        root.add_controller(shortcuts);
        // Starting Impulse again while its window is hidden.
        let s = sender.input_sender().clone();
        relm4::main_application().connect_activate(move |_| s.emit(Msg::Open));
        model.update_view(&mut widgets, sender);
        ComponentParts { model, widgets }
    }

    fn update_with_view(
        &mut self,
        widgets: &mut Self::Widgets,
        msg: Msg,
        sender: ComponentSender<Self>,
        root: &Self::Root,
    ) {
        match msg {
            Msg::Sound(sound) => {
                // After setting up, WirePlumber doesn't know yet what to guard.
                let forgotten = sound.guard == Guard::Idle && self.sound.guard != Guard::Idle;
                self.sound = sound;
                if self.settings.surround && forgotten {
                    self.apply();
                }
            }
            Msg::PipeWireGone => {
                self.monitor = None;
                self.sound = Sound::default();
                sender.oneshot_command(async {
                    relm4::tokio::time::sleep(Duration::from_secs(1)).await;
                    Done::StartMonitor
                });
            }
            Msg::Applied(listen, result) => {
                if self.closing && listen == Listen::Space {
                    root.destroy();
                } else if let Err(e) = result {
                    widgets.say(&format!("{e:#}"));
                }
            }
            Msg::Stopped(result) => {
                if let Err(e) = result {
                    eprintln!("Couldn't stop the sound: {e:#}");
                }
                root.destroy();
            }
            Msg::Open => root.present(),
            Msg::Close => {
                let hide = self.tray.is_some() && self.in_tray == Some(true);
                // Nobody could switch back with the window gone.
                let comparing = self.settings.listen != Listen::Space;
                if comparing {
                    self.settings.listen = Listen::Space;
                    self.closing = !hide;
                    self.apply();
                }
                if hide {
                    if let Some(dialog) = root.visible_dialog() {
                        // It may be playing something.
                        dialog.force_close();
                    }
                    root.set_visible(false);
                } else if !comparing {
                    root.destroy();
                }
            }
            Msg::Quit => {
                root.present();
                let asking = |d: adw::Dialog| d.is::<adw::AlertDialog>();
                // Without the monitor nobody knows what is going on, so ask.
                let nothing_on = self.monitor.is_some() && self.settings.headphones.is_empty();
                if nothing_on {
                    sender.input(Msg::QuitNow);
                } else if !root.visible_dialog().is_some_and(asking) {
                    ask::quit(root, &self.settings, sender.input_sender());
                }
            }
            Msg::QuitNow => {
                self.quitting = true;
                let _ = self.engine.send(None);
            }
            Msg::Tray(event) => {
                let (token, then) = match event {
                    tray::Event::Shown(shown) => {
                        self.in_tray = Some(shown);
                        self.update_view(widgets, sender);
                        return;
                    }
                    tray::Event::Open(token) => (token, Msg::Open),
                    tray::Event::Quit(token) => (token, Msg::Quit),
                };
                if let Some(token) = token {
                    root.set_startup_id(&token);
                }
                sender.input(then);
            }
            Msg::CloseToTray(on) => {
                self.settings.close_to_tray = on;
                self.commit(widgets);
                self.update_tray(&sender);
            }
            Msg::Enable(on) => {
                self.settings.enabled = on;
                self.commit(widgets);
            }
            Msg::Use(i) => {
                let Some(h) = self.settings.headphones.get(i).cloned() else {
                    return;
                };
                self.settings.active.insert(h.device.clone(), h.key());
                self.commit(widgets);
                if self.sound.default.as_ref() != Some(&h.device) {
                    if let Some(Err(e)) = self
                        .sound
                        .output(&h.device)
                        .map(pipewire::set_default_output)
                    {
                        widgets.say(&format!("{e:#}"));
                    }
                }
            }
            Msg::Remove(i) => {
                let last = |h| self.settings.is_last_on_device(h);
                if self.settings.surround && self.settings.headphones.get(i).is_some_and(last) {
                    let input = sender.input_sender();
                    ask::remove_last(root, input, move || Msg::RemoveNow(i));
                } else {
                    sender.input(Msg::RemoveNow(i));
                }
            }
            Msg::RemoveNow(i) => {
                let Some(h) = self.settings.headphones.get(i).cloned() else {
                    return;
                };
                if let Some(removed) = self.settings.remove(&h.device, &h.key()) {
                    self.commit(widgets);
                    widgets.offer_undo(&h.profile.0.name, removed, sender.input_sender());
                }
            }
            Msg::Undo(removed) => {
                self.settings.restore(removed);
                self.commit(widgets);
            }
            Msg::Bass(v) => {
                self.change_current(|h| h.profile.0.bass_gain_db = v as f32);
                self.commit(widgets);
            }
            Msg::BassFc(v) => {
                self.change_current(|h| h.profile.0.bass_fc = v as f32);
                self.commit(widgets);
            }
            Msg::Trim(v) => {
                self.change_current(|h| h.trim_db = v as f32);
                self.commit(widgets);
            }
            Msg::Headroom(v) => {
                self.settings.headroom_db = v as f32;
                self.commit(widgets);
            }
            Msg::Limiter(on) => {
                self.settings.limiter = on;
                self.commit(widgets);
            }
            Msg::Compensate(on) => {
                self.settings.compensate_shelf = on;
                self.commit(widgets);
            }
            Msg::FindHeadphones => {
                widgets.busy(true);
                let dir = self.data_dir.clone();
                sender.oneshot_command(async move {
                    Done::Index(autoeq::get_index(&dir, false).await.map(|c| c.entries))
                });
            }
            Msg::ChooseFile(output) => {
                let title = "Choose an Impulse Response";
                choose_file(root, title, &["wav", "irs"], &sender, move |path| {
                    Msg::AddFile(path, output.clone())
                });
            }
            Msg::AddAutoEq(entry, output) => {
                widgets.busy(true);
                let dir = self.data_dir.clone();
                sender.oneshot_command(async move {
                    Done::Added(profiles::from_autoeq(&dir, &entry, &output).await)
                });
            }
            Msg::Surround(true) => {
                let ready = self.sound.guard != Guard::Missing && Places::of_user().installed();
                if ready {
                    let head = self.settings.space.head.clone();
                    self.fetch(widgets, &sender, head, Msg::SurroundOn);
                } else {
                    ask::set_up(root, sender.input_sender());
                }
            }
            Msg::SurroundOn => {
                self.settings.surround = true;
                self.commit(widgets);
                // Otherwise there would be no sound after logging in, until
                // Impulse is opened.
                sender.input(Msg::AtLogin(true));
            }
            Msg::SetUp => {
                widgets.busy(true);
                sender.spawn_oneshot_command(|| Done::SetUp(Places::of_user().set_up()));
            }
            Msg::Surround(false) => {
                self.settings.surround = false;
                self.settings.listen = Listen::Space;
                self.commit(widgets);
            }
            Msg::AtLogin(on) => {
                self.settings.at_login = on;
                self.commit(widgets);
                self.set_at_login(&sender, on);
            }
            Msg::ChooseRoom => {
                let own = spaces::own(&self.data_dir);
                surround::choose_room(root, own, &self.settings.space, sender.input_sender());
            }
            Msg::ChooseHead => {
                let own = spaces::own(&self.data_dir);
                surround::choose_head(root, own, &self.settings.space, sender.input_sender());
            }
            Msg::Room(room) => {
                if room.as_ref().is_some_and(|r| !self.have(r)) {
                    let id = room.clone().unwrap_or_default();
                    self.fetch(widgets, &sender, id, Msg::Room(room));
                } else {
                    self.settings.space.room = room;
                    self.settings.listen = Listen::Space;
                    self.commit(widgets);
                }
            }
            Msg::Head(head) => {
                if self.have(&head) {
                    self.settings.space.head = head;
                    self.commit(widgets);
                } else {
                    self.fetch(widgets, &sender, head.clone(), Msg::Head(head));
                }
            }
            Msg::FindMyHead => {
                guide::open(root, None, self.settings.surround, sender.input_sender());
            }
            Msg::AdjustHeight => {
                let mine = self.settings.space.my_head.as_deref();
                if let Some(fit) = mine.and_then(Fit::find) {
                    guide::open(
                        root,
                        Some(fit),
                        self.settings.surround,
                        sender.input_sender(),
                    );
                }
            }
            Msg::MyHead(head) => {
                self.settings.space.my_head = Some(head.clone());
                sender.input(Msg::Head(head));
            }
            Msg::Say(text) => widgets.say(text),
            Msg::RoomAmount(v) => {
                self.settings.space.amount = v as f32;
                self.commit(widgets);
            }
            Msg::RoomVoices(v) => {
                self.settings.space.voices = v as f32;
                self.commit(widgets);
            }
            Msg::RoomBass(on) => {
                self.settings.space.room_bass = on;
                self.commit(widgets);
            }
            Msg::Listen(listen) => {
                self.settings.listen = listen;
                self.apply();
            }
            Msg::ChooseRecording(then) => {
                let title = "Choose a HeSuVi Recording";
                choose_file(root, title, &["wav"], &sender, move |path| {
                    Msg::AddRecording(path, then)
                });
            }
            Msg::AddRecording(path, then) => {
                let dir = self.data_dir.clone();
                sender.spawn_oneshot_command(move || {
                    Done::OwnRecording(spaces::add_own(&dir, &path).map(|name| then(Some(name))))
                });
            }
            Msg::AddFile(path, output) => {
                let dir = self.data_dir.clone();
                sender.spawn_oneshot_command(move || {
                    Done::Added(profiles::from_file(&dir, &path, &output))
                });
            }
        }
        self.load_curves(&sender);
        self.update_view(widgets, sender);
    }

    fn update_cmd_with_view(
        &mut self,
        widgets: &mut Self::Widgets,
        done: Done,
        sender: ComponentSender<Self>,
        root: &Self::Root,
    ) {
        match done {
            Done::Index(result) => {
                widgets.busy(false);
                let index = result.unwrap_or_else(|e| {
                    widgets.say(&format!("Couldn't reach AutoEq: {e:#}"));
                    Vec::new()
                });
                let s = sender.input_sender().clone();
                add::open(
                    root,
                    index,
                    self.sound.outputs.clone(),
                    self.sound.default.as_deref(),
                    move |choice| {
                        s.emit(match choice {
                            Choice::AutoEq(e, o) => Msg::AddAutoEq(e, o),
                            Choice::File(o) => Msg::ChooseFile(o),
                        })
                    },
                );
            }
            Done::Added(Ok(h)) => {
                widgets.busy(false);
                self.settings.add(h);
                self.curves = None;
                self.commit(widgets);
            }
            Done::Added(Err(e)) => {
                widgets.busy(false);
                widgets.say(&format!("Couldn't add those: {e:#}"));
            }
            Done::Curves(key, result) => {
                if self.curves.as_ref().is_some_and(|(k, _)| *k == key) {
                    self.curves = Some((key, Some(result.unwrap_or_default())));
                }
            }
            Done::SetUp(result) => {
                widgets.busy(false);
                match result {
                    Ok(()) => {
                        // The window may not have seen the script yet.
                        self.sound.guard = Guard::Idle;
                        sender.input(Msg::Surround(true));
                    }
                    Err(e) => widgets.say(&format!("Couldn't set up Surround: {e:#}")),
                }
            }
            Done::Fetched(result, then) => {
                widgets.busy(false);
                match result {
                    Ok(()) => sender.input(then),
                    Err(e) => widgets.say(&format!("{e:#}")),
                }
            }
            Done::OwnRecording(Ok(then)) => sender.input(then),
            Done::OwnRecording(Err(e)) => widgets.say(&format!("{e:#}")),
            Done::AtLogin(_, Ok(())) => {}
            Done::AtLogin(on, Err(e)) => {
                self.settings.at_login = !on;
                self.commit(widgets);
                widgets.say(&format!("Couldn't change what happens at login: {e:#}"));
            }
            Done::StartMonitor => {
                self.watch(&sender);
                self.apply();
            }
        }
        self.load_curves(&sender);
        self.update_view(widgets, sender);
    }

    fn update_view(&self, widgets: &mut Self::Widgets, sender: ComponentSender<Self>) {
        let curves = self.curves.as_ref().and_then(|(_, data)| data.as_ref());
        let input = sender.input_sender();
        widgets.show(&self.settings, &self.sound, curves, self.in_tray, input);
    }

    fn shutdown(&mut self, _: &mut Self::Widgets, _: relm4::Sender<()>) {
        self.monitor = None;
    }
}

/// Let the user pick a file, and send what `then` makes of it.
fn choose_file(
    root: &adw::ApplicationWindow,
    title: &str,
    kinds: &[&str],
    sender: &ComponentSender<App>,
    then: impl Fn(PathBuf) -> Msg + 'static,
) {
    let filter = gtk::FileFilter::new();
    filter.set_name(Some("Impulse responses"));
    for kind in kinds {
        filter.add_suffix(kind);
    }
    let s = sender.input_sender().clone();
    gtk::FileDialog::builder()
        .title(title)
        .default_filter(&filter)
        .build()
        .open(Some(root), gtk::gio::Cancellable::NONE, move |file| {
            if let Some(path) = file.ok().and_then(|f| f.path()) {
                s.emit(then(path));
            }
        });
}
