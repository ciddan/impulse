//! What the window looks like, and showing the current state in it.

use std::cell::Cell;
use std::rc::Rc;

use impulse_core::curves::CurveData;
use impulse_core::gain;
use relm4::adw::prelude::*;
use relm4::{adw, gtk, Sender};

use impulse_linux::settings::{Removed, Settings, TRIM_DB};
use impulse_linux::status::{Row, Sound};

use super::app::Msg;
use super::chart::{legend, Chart};
use super::slider::{decibels, hertz, Slider};
use super::surround::SurroundPage;

pub struct Widgets {
    view: adw::ToolbarView,
    toasts: adw::ToastOverlay,
    spinner: adw::Spinner,
    now: adw::ActionRow,
    now_icon: gtk::Image,
    enabled: gtk::Switch,
    /// Set while the app itself flips a switch.
    quiet: Rc<Cell<bool>>,
    list: gtk::ListBox,
    /// What the list shows, so it is only rebuilt when that changes.
    listed: Vec<Row>,
    details: gtk::Box,
    chart: Chart,
    /// Headphones, bass and whether their curves were there, as charted.
    charted: Option<(String, f32, f32, bool)>,
    bass: Slider,
    bass_fc: Slider,
    compensate: adw::SwitchRow,
    at_login: adw::SwitchRow,
    close_to_tray: adw::SwitchRow,
    trim: Slider,
    headroom: Slider,
    limiter: adw::SwitchRow,
    surround: SurroundPage,
}

impl Widgets {
    pub fn new(root: &adw::ApplicationWindow, input: &Sender<Msg>) -> Self {
        let toasts = adw::ToastOverlay::new();
        let view = adw::ToolbarView::new();
        let header = adw::HeaderBar::new();
        let spinner = adw::Spinner::new();
        spinner.set_visible(false);
        header.pack_end(&spinner);
        let quit = gtk::Button::builder()
            .label("Quit")
            .tooltip_text("Turn everything off and leave")
            .build();
        let s = input.clone();
        quit.connect_clicked(move |_| s.emit(Msg::Quit));
        header.pack_start(&quit);
        view.add_top_bar(&header);

        let page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(24)
            .build();
        let surround = SurroundPage::new(input);
        let stack = adw::ViewStack::builder().vexpand(true).build();
        for (page, title, icon) in [
            (&page, "Headphones", "audio-headphones-symbolic"),
            (&surround.page, "Surround", "audio-speakers-symbolic"),
        ] {
            stack.add_titled_with_icon(&scrolling(page), None, title, icon);
        }
        let switcher = adw::ViewSwitcher::builder()
            .stack(&stack)
            .policy(adw::ViewSwitcherPolicy::Wide)
            .build();
        header.set_title_widget(Some(&switcher));
        let top = clamped(12, 12);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&top);
        content.append(&stack);
        view.set_content(Some(&content));
        toasts.set_child(Some(&view));
        root.set_content(Some(&toasts));

        // What is happening to the sound now
        let quiet = Rc::new(Cell::new(false));
        let now = adw::ActionRow::builder().use_markup(false).build();
        let now_icon = gtk::Image::new();
        now.add_prefix(&now_icon);
        let enabled = gtk::Switch::builder()
            .valign(gtk::Align::Center)
            .tooltip_text("EQ on or off, at the same loudness")
            .build();
        enabled.update_property(&[gtk::accessible::Property::Label("EQ")]);
        now.add_suffix(&enabled);
        now.set_activatable_widget(Some(&enabled));
        let (s, q) = (input.clone(), quiet.clone());
        enabled.connect_active_notify(move |w| {
            if !q.get() {
                s.emit(Msg::Enable(w.is_active()));
            }
        });
        let group = adw::PreferencesGroup::new();
        group.add(&now);
        top.set_child(Some(&group));

        // Headphones
        let group = adw::PreferencesGroup::builder()
            .title("Headphones")
            .description("Pick the pair you're wearing")
            .build();
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        let empty = gtk::Label::builder()
            .label("No headphones yet")
            .css_classes(["dim-label"])
            .margin_top(18)
            .margin_bottom(18)
            .build();
        list.set_placeholder(Some(&empty));
        group.add(&list);
        let add = gtk::Button::builder()
            .child(
                &adw::ButtonContent::builder()
                    .icon_name("list-add-symbolic")
                    .label("Add")
                    .build(),
            )
            .css_classes(["flat"])
            .valign(gtk::Align::Center)
            .build();
        let s = input.clone();
        add.connect_clicked(move |_| s.emit(Msg::FindHeadphones));
        group.set_header_suffix(Some(&add));
        page.append(&group);

        // Everything about the pair in use
        let details = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(24)
            .build();
        let chart = Chart::new();
        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["card"])
            .build();
        card.append(&chart.area);
        card.append(&legend());
        let group = adw::PreferencesGroup::builder().title("Response").build();
        group.add(&card);
        details.append(&group);

        let slider = |title, range, step, show, msg: fn(f64) -> Msg| {
            let s = input.clone();
            Slider::new(title, range, step, show, move |v| s.emit(msg(v)))
        };
        let bass = slider("Boost or cut", gain::BASS_GAIN_DB, 0.5, decibels, Msg::Bass);
        let bass_fc = slider("Below", gain::BASS_FC_HZ, 5.0, hertz, Msg::BassFc);
        let group = adw::PreferencesGroup::builder().title("Bass").build();
        group.add(&bass.row);
        group.add(&bass_fc.row);
        details.append(&group);

        let trim = slider("These headphones", TRIM_DB, 0.5, decibels, Msg::Trim);
        trim.row.set_subtitle("Evens out pairs on the same output");
        let headroom = slider("Headroom", gain::HEADROOM_DB, 0.5, decibels, Msg::Headroom);
        headroom
            .row
            .set_subtitle("Lowers everything. Not needed while the limiter is on");
        let switch = |title, subtitle, msg: fn(bool) -> Msg| {
            let row = adw::SwitchRow::builder()
                .title(title)
                .subtitle(subtitle)
                .build();
            let (s, q) = (input.clone(), quiet.clone());
            row.connect_active_notify(move |w| {
                if !q.get() {
                    s.emit(msg(w.is_active()));
                }
            });
            row
        };
        let compensate = switch(
            "Prevent distortion from bass boost",
            "Lowers the level by as much as the bass is boosted",
            Msg::Compensate,
        );
        let limiter = switch(
            "Limiter",
            "Turns down only the moments that are too loud to play without distortion",
            Msg::Limiter,
        );
        let at_login = switch("Start at login", "", Msg::AtLogin);
        let close_to_tray = switch("Close to tray", "", Msg::CloseToTray);
        let group = adw::PreferencesGroup::builder().title("Level").build();
        group.add(&trim.row);
        group.add(&headroom.row);
        group.add(&limiter);
        group.add(&compensate);
        details.append(&group);
        let group = adw::PreferencesGroup::new();
        group.add(&at_login);
        group.add(&close_to_tray);
        details.append(&group);
        page.append(&details);

        Self {
            view,
            toasts,
            spinner,
            now,
            now_icon,
            enabled,
            quiet,
            list,
            listed: Vec::new(),
            details,
            chart,
            charted: None,
            bass,
            bass_fc,
            compensate,
            at_login,
            close_to_tray,
            trim,
            headroom,
            limiter,
            surround,
        }
    }

    /// Bring everything in line with the current state. `curves` are for the
    /// headphones in use, once they are loaded. `tray` is whether the icon is in a
    /// tray, once that is known.
    pub fn show(
        &mut self,
        settings: &Settings,
        sound: &Sound,
        curves: Option<&CurveData>,
        tray: Option<bool>,
        input: &Sender<Msg>,
    ) {
        let current = sound.headphones(settings);
        let (title, subtitle) = sound.headline(settings);
        self.now.set_title(&title);
        self.now.set_subtitle(&subtitle);
        let (icon, classes): (_, &[&str]) = match (&sound.taken_by, current) {
            (Some(_), Some(_)) => ("dialog-warning-symbolic", &["warning"]),
            _ => ("audio-headphones-symbolic", &[]),
        };
        self.now_icon.set_icon_name(Some(icon));
        self.now_icon.set_css_classes(classes);
        self.quiet.set(true);
        self.enabled.set_active(settings.enabled);
        self.compensate.set_active(settings.compensate_shelf);
        self.limiter.set_active(settings.limiter);
        self.at_login.set_active(settings.at_login);
        // The guard keeps it silent until the EQ is there.
        self.at_login
            .set_subtitle(if settings.surround && !settings.at_login {
                "With Surround on, you won't hear anything after logging in until you open Impulse"
            } else {
                "Your headphones sound right as soon as you log in, without opening Impulse"
            });
        self.close_to_tray.set_active(settings.close_to_tray);
        self.close_to_tray
            .set_subtitle(if settings.close_to_tray && tray == Some(false) {
                "Your desktop doesn't show a tray right now, so the window closes as usual. On GNOME, the AppIndicator extension adds one"
            } else {
                "Closing the window leaves an icon in the top bar or panel. Your EQ stays on either way"
            });
        self.quiet.set(false);
        self.enabled.set_visible(current.is_some());

        self.surround.show(settings, current.is_some());

        let rows = sound.rows(settings);
        if rows != self.listed {
            self.list.remove_all();
            for (i, of) in rows.iter().enumerate() {
                self.list.append(&headphones_row(i, of, input));
            }
            self.listed = rows;
        }

        self.details.set_visible(current.is_some());
        self.headroom.set(settings.headroom_db);
        let Some(h) = current else { return };
        let p = &h.profile.0;
        self.bass.set(p.bass_gain_db);
        self.bass_fc.set(p.bass_fc);
        self.bass_fc.row.set_sensitive(p.bass_gain_db != 0.0);
        self.trim.set(h.trim_db);
        let wanted = (h.key(), p.bass_gain_db, p.bass_fc, curves.is_some());
        if self.charted.as_ref() != Some(&wanted) {
            let nothing = CurveData::default();
            self.chart.show(curves.unwrap_or(&nothing), h.shelf());
            self.charted = Some(wanted);
        }
    }

    /// Replace the whole page: carrying on isn't possible.
    pub fn show_broken_settings(&self, error: &anyhow::Error) {
        let text = format!(
            "{error:#}\n\nNothing has been changed. Fix or remove that file, then open Impulse again."
        );
        self.view.set_content(Some(
            &adw::StatusPage::builder()
                .icon_name("dialog-warning-symbolic")
                .title("Couldn't Read Your Settings")
                .description(gtk::glib::markup_escape_text(&text))
                .build(),
        ));
    }

    pub fn busy(&self, busy: bool) {
        self.spinner.set_visible(busy);
    }

    pub fn say(&self, text: &str) {
        let toast = adw::Toast::new(text);
        toast.set_use_markup(false);
        self.toasts.add_toast(toast);
    }

    pub fn offer_undo(&self, name: &str, removed: Removed, input: &Sender<Msg>) {
        let toast = adw::Toast::builder()
            .use_markup(false)
            .button_label("Undo")
            .build();
        toast.set_title(&format!("{name} removed"));
        let s = input.clone();
        toast.connect_button_clicked(move |_| s.emit(Msg::Undo(removed.clone())));
        self.toasts.add_toast(toast);
    }
}

/// Content no wider than is easy to read.
fn clamped(margin_top: i32, margin_bottom: i32) -> adw::Clamp {
    adw::Clamp::builder()
        .maximum_size(640)
        .margin_top(margin_top)
        .margin_bottom(margin_bottom)
        .margin_start(12)
        .margin_end(12)
        .build()
}

fn scrolling(page: &gtk::Box) -> gtk::ScrolledWindow {
    let clamp = clamped(12, 36);
    clamp.set_child(Some(page));
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&clamp)
        .build()
}

fn headphones_row(i: usize, of: &Row, input: &Sender<Msg>) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .use_markup(false)
        .activatable(of.connected)
        .build();
    // Only once markup is off: these may have an &.
    row.set_title(&of.name);
    row.set_subtitle(&of.output);
    let check = gtk::Image::from_icon_name("object-select-symbolic");
    check.set_opacity(if of.in_use { 1.0 } else { 0.0 });
    row.add_prefix(&check);
    if of.in_use {
        row.upcast_ref::<gtk::ListBoxRow>()
            .update_state(&[gtk::accessible::State::Selected(Some(true))]);
    }
    let remove = gtk::Button::builder()
        .icon_name("user-trash-symbolic")
        .tooltip_text("Remove")
        .css_classes(["flat"])
        .valign(gtk::Align::Center)
        .build();
    let s = input.clone();
    remove.connect_clicked(move |_| s.emit(Msg::Remove(i)));
    row.add_suffix(&remove);
    let s = input.clone();
    row.connect_activated(move |_| s.emit(Msg::Use(i)));
    row
}
