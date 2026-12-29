//! What the app does when something happens.

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::Result;
use impulse_core::autoeq::{self, HeadphoneEntry};
use impulse_core::curves::CurveData;
use relm4::adw::prelude::*;
use relm4::{adw, gtk, Component, ComponentParts, ComponentSender};

use impulse_linux::engine::{Engine, Runner};
use impulse_linux::pipewire::{self, Monitor, Output};
use impulse_linux::settings::{data_dir, Headphones, Removed, Settings};
use impulse_linux::status::Sound;
use impulse_linux::{profiles, worker};

use super::add::{self, Choice};
use super::view::Widgets;

#[derive(Debug)]
pub enum Msg {
    Sound(Sound),
    PipeWireGone,
    Applied(Result<()>),
    Enable(bool),
    Use(usize),
    Remove(usize),
    Undo(Removed),
    Bass(f64),
    BassFc(f64),
    Compensate(bool),
    Headroom(f64),
    Trim(f64),
    FindHeadphones,
    ChooseFile(Output),
    AddAutoEq(HeadphoneEntry, Output),
    AddFile(PathBuf, Output),
}

pub enum Done {
    Index(Result<Vec<HeadphoneEntry>>),
    Added(Result<Headphones>),
    Curves(String, Result<CurveData>),
    StartMonitor,
}

impl std::fmt::Debug for Done {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Done")
    }
}

pub struct App {
    settings: Settings,
    data_dir: PathBuf,
    /// Settings sent here are put into effect in the background.
    engine: mpsc::Sender<Settings>,
    monitor: Option<Monitor>,
    sound: Sound,
    /// Which headphones the chart is for, and its data once loaded.
    curves: Option<(String, Option<CurveData>)>,
}

impl App {
    fn change_current(&mut self, change: impl FnOnce(&mut Headphones)) {
        let device = self.sound.default.clone();
        if let Some(h) = device.and_then(|d| self.settings.active_on_mut(&d)) {
            change(h);
        }
    }

    fn apply(&self) {
        let _ = self.engine.send(self.settings.clone());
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
                move |settings| engine.apply(&settings),
                move |result| results.send(Msg::Applied(result)).is_ok(),
            ),
            monitor: None,
            sound: Sound::default(),
            curves: None,
        };
        match loaded {
            Ok(settings) => {
                model.settings = settings;
                model.apply();
                model.watch(&sender);
            }
            // Carrying on would replace the file, so stop here instead.
            Err(e) => widgets.show_broken_settings(&e),
        }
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
            Msg::Sound(sound) => self.sound = sound,
            Msg::PipeWireGone => {
                self.monitor = None;
                self.sound = Sound::default();
                sender.oneshot_command(async {
                    relm4::tokio::time::sleep(Duration::from_secs(1)).await;
                    Done::StartMonitor
                });
            }
            Msg::Applied(Ok(())) => {}
            Msg::Applied(Err(e)) => widgets.say(&format!("{e:#}")),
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
                let filter = gtk::FileFilter::new();
                filter.set_name(Some("Impulse responses"));
                filter.add_suffix("wav");
                filter.add_suffix("irs");
                let s = sender.input_sender().clone();
                gtk::FileDialog::builder()
                    .title("Choose an Impulse Response")
                    .default_filter(&filter)
                    .build()
                    .open(Some(root), gtk::gio::Cancellable::NONE, move |file| {
                        if let Some(path) = file.ok().and_then(|f| f.path()) {
                            s.emit(Msg::AddFile(path, output.clone()));
                        }
                    });
            }
            Msg::AddAutoEq(entry, output) => {
                widgets.busy(true);
                let dir = self.data_dir.clone();
                sender.oneshot_command(async move {
                    Done::Added(profiles::from_autoeq(&dir, &entry, &output).await)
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
        widgets.show(&self.settings, &self.sound, curves, sender.input_sender());
    }

    fn shutdown(&mut self, _: &mut Self::Widgets, _: relm4::Sender<()>) {
        self.monitor = None;
    }
}
