//! The Surround page, and its dialogs.

use std::cell::Cell;
use std::rc::Rc;

use impulse_core::{ash, heads as people};
use relm4::adw::prelude::*;
use relm4::{adw, gtk, Sender};

use impulse_linux::settings::{Listen, Settings, Space};

use super::app::Msg;
use super::picker::{self, matches, Closer, Line};
use super::slider::{percent, Slider};

pub struct SurroundPage {
    pub page: gtk::Box,
    enabled: adw::SwitchRow,
    room: adw::ActionRow,
    amount: Slider,
    voices: Slider,
    bass: adw::SwitchRow,
    head: adw::ActionRow,
    height: adw::ActionRow,
    compare: adw::ToggleGroup,
    compare_group: adw::PreferencesGroup,
    /// Set while the app itself flips a switch.
    quiet: Rc<Cell<bool>>,
}

const COMPARE: [(Listen, &str, &str); 3] = [
    (Listen::Space, "settings", "Your Settings"),
    (Listen::NoRoom, "noroom", "No Room"),
    (Listen::PlainStereo, "stereo", "Plain Stereo"),
];

impl SurroundPage {
    pub fn new(input: &Sender<Msg>) -> Self {
        let quiet = Rc::new(Cell::new(false));
        let page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(24)
            .build();
        let switch = |row: &adw::SwitchRow, msg: fn(bool) -> Msg| {
            let (s, q) = (input.clone(), quiet.clone());
            row.connect_active_notify(move |w| {
                if !q.get() {
                    s.emit(msg(w.is_active()));
                }
            });
        };
        let open = |row: &adw::ActionRow, msg: fn() -> Msg| {
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            row.set_activatable(true);
            let s = input.clone();
            row.connect_activated(move |_| s.emit(msg()));
        };
        let slider = |title, msg: fn(f64) -> Msg| {
            let s = input.clone();
            Slider::new(title, (0.0, 1.0), 0.05, percent, move |v| s.emit(msg(v)))
        };

        let enabled = adw::SwitchRow::builder().title("Surround").build();
        switch(&enabled, Msg::Surround);
        let group = adw::PreferencesGroup::new();
        group.add(&enabled);
        page.append(&group);

        let compare = adw::ToggleGroup::builder().homogeneous(true).build();
        for (_, name, label) in COMPARE {
            compare.add(adw::Toggle::builder().name(name).label(label).build());
        }
        let (s, q) = (input.clone(), quiet.clone());
        compare.connect_active_name_notify(move |w| {
            let name = w.active_name();
            let picked = COMPARE.iter().find(|c| Some(c.1) == name.as_deref());
            if let (Some((listen, ..)), false) = (picked, q.get()) {
                s.emit(Msg::Listen(*listen));
            }
        });
        let compare_group = adw::PreferencesGroup::builder()
            .title("Compare")
            .description("Switch while a film plays to hear the difference")
            .build();
        compare_group.add(&compare);
        page.append(&compare_group);

        let room = adw::ActionRow::builder()
            .title("Room")
            .use_markup(false)
            .build();
        open(&room, || Msg::ChooseRoom);
        let amount = slider("Amount of echo", Msg::RoomAmount);
        let voices = slider("Echo on voices", Msg::RoomVoices);
        voices.row.set_subtitle("Lower makes speech clearer");
        let bass = adw::SwitchRow::builder()
            .title("Room bass")
            .subtitle("Deeper sound, but loud scenes can boom")
            .build();
        switch(&bass, Msg::RoomBass);
        let group = adw::PreferencesGroup::builder()
            .title("Room")
            .description("Adds the echo of a real room, so films sound less like headphones")
            .build();
        group.add(&room);
        group.add(&amount.row);
        group.add(&voices.row);
        group.add(&bass);
        page.append(&group);

        let head = adw::ActionRow::builder()
            .title("Head")
            .use_markup(false)
            .build();
        open(&head, || Msg::ChooseHead);
        let group = adw::PreferencesGroup::builder()
            .title("Head")
            .description("Your head and ears shape how you hear direction. With a head like yours, sounds seem to come from the right place.")
            .build();
        group.add(&head);
        let guide = adw::ActionRow::builder()
            .title("Find the head that suits you")
            .subtitle("Listen to a few sounds and pick the best ones")
            .build();
        open(&guide, || Msg::FindMyHead);
        group.add(&guide);
        let height = adw::ActionRow::builder()
            .title("Adjust the height")
            .subtitle("If sounds seem to come from above or below you with My Head")
            .build();
        open(&height, || Msg::AdjustHeight);
        group.add(&height);
        page.append(&group);

        Self {
            page,
            enabled,
            room,
            amount,
            voices,
            bass,
            head,
            height,
            compare,
            compare_group,
            quiet,
        }
    }

    /// `possible` is whether the output in use has headphones.
    pub fn show(&self, settings: &Settings, possible: bool) {
        let space = &settings.space;
        self.quiet.set(true);
        self.enabled.set_active(settings.surround);
        self.bass.set_active(space.room_bass);
        let listen = COMPARE.iter().find(|c| c.0 == settings.listen);
        self.compare.set_active_name(listen.map(|c| c.1));
        self.quiet.set(false);

        self.enabled
            .set_subtitle(if settings.surround && !settings.limiter {
                "Loud film scenes may distort. The limiter on the Headphones tab prevents that."
            } else if settings.surround {
                "Films with 5.1 or 7.1 sound play all around you"
            } else if possible {
                "Hear films with 5.1 or 7.1 sound all around you"
            } else {
                "Add your headphones in the Headphones tab first"
            });
        self.enabled.set_sensitive(possible || settings.surround);
        self.compare_group.set_visible(settings.surround);

        self.room.set_subtitle(&room_name(space));
        self.head.set_subtitle(&head_name(&space.head));
        self.height.set_visible(space.my_head.is_some());
        self.amount.set(space.amount);
        self.voices.set(space.voices);
        for row in [
            self.amount.row.upcast_ref::<gtk::Widget>(),
            self.voices.row.upcast_ref(),
            self.bass.upcast_ref(),
        ] {
            row.set_sensitive(space.room.is_some());
        }
    }
}

fn room_name(space: &Space) -> String {
    let Some(id) = &space.room else {
        return NO_ROOM.into();
    };
    match ash::ROOMS.iter().find(|r| r.id == id) {
        Some(r) => r.name.into(),
        None => id.clone(),
    }
}

fn head_name(id: &str) -> String {
    if people::Fit::find(id).is_some() {
        return MY_HEAD.into();
    }
    match ash::HEADS.iter().find(|h| h.id == id) {
        Some(h) => h.name.into(),
        None => id.into(),
    }
}

const NO_ROOM: &str = "No Room";
const MY_HEAD: &str = "My Head";
const OWN: &str = "Your own file";

/// Something to pick from the list of rooms or heads.
#[derive(Clone)]
struct Item {
    /// None is no room.
    id: Option<String>,
    name: String,
    about: String,
}

fn own_items(own: Vec<String>) -> impl Iterator<Item = Item> {
    own.into_iter().map(|name| Item {
        id: Some(name.clone()),
        name,
        about: OWN.into(),
    })
}

fn rooms(own: Vec<String>) -> Vec<Item> {
    let none = Item {
        id: None,
        name: NO_ROOM.into(),
        about: "No added echo".into(),
    };
    let all = ash::ROOMS.iter().map(|r| Item {
        id: Some(r.id.into()),
        name: r.name.into(),
        about: format!("Echo lasts {:.2} s · {}", r.echo_ms as f32 / 1000.0, r.kind),
    });
    [none]
        .into_iter()
        .chain(own_items(own))
        .chain(all)
        .collect()
}

fn heads(own: Vec<String>, my_head: Option<&String>) -> Vec<Item> {
    let mine = my_head.map(|id| Item {
        id: Some(id.clone()),
        name: MY_HEAD.into(),
        about: "The one you picked in the guide".into(),
    });
    let all = ash::HEADS.iter().map(|h| Item {
        id: Some(h.id.into()),
        name: h.name.into(),
        about: h.kind.into(),
    });
    mine.into_iter().chain(all).chain(own_items(own)).collect()
}

/// `own` are the user's own recordings.
pub fn choose_room(
    parent: &impl IsA<gtk::Widget>,
    own: Vec<String>,
    space: &Space,
    input: &Sender<Msg>,
) {
    choose(
        parent,
        "Room",
        rooms(own),
        space.room.clone(),
        input,
        Msg::Room,
    );
}

pub fn choose_head(
    parent: &impl IsA<gtk::Widget>,
    own: Vec<String>,
    space: &Space,
    input: &Sender<Msg>,
) {
    let current = Some(space.head.clone());
    let items = heads(own, space.my_head.as_ref());
    choose(parent, "Head", items, current, input, |id| {
        Msg::Head(id.unwrap_or_default())
    });
}

fn choose(
    parent: &impl IsA<gtk::Widget>,
    title: &str,
    items: Vec<Item>,
    current: Option<String>,
    input: &Sender<Msg>,
    msg: fn(Option<String>) -> Msg,
) {
    let closer = Closer::default();
    let file = adw::ButtonRow::builder()
        .title("Use a File of Your Own…")
        .build();
    let (s, c) = (input.clone(), closer.clone());
    file.connect_activated(move |_| {
        c.close();
        s.emit(Msg::ChooseRecording(msg));
    });
    let group = adw::PreferencesGroup::builder()
        .description("A WAV file made for HeSuVi, with 14 channels")
        .build();
    group.add(&file);
    let (s, c) = (input.clone(), closer.clone());
    let (entry, list) = picker::search_list(
        move |query| {
            let found = |i: &&Item| matches(&format!("{} {}", i.name, i.about), query);
            items.iter().filter(found).cloned().collect()
        },
        move |i| Line {
            title: i.name.clone(),
            subtitle: i.about.clone(),
            icon: if i.id == current {
                "object-select-symbolic"
            } else {
                ""
            },
        },
        |_| "Nothing by that name. Try fewer words.".into(),
        move |i| {
            c.close();
            s.emit(msg(i.id));
        },
    );
    let credit = gtk::Label::builder()
        .label(format!("{}\n{}", ash::CREDIT, people::CREDIT))
        .wrap(true)
        .justify(gtk::Justification::Center)
        .css_classes(["dim-label", "caption"])
        .build();
    let parts: [&gtk::Widget; 3] = [list.upcast_ref(), group.upcast_ref(), credit.upcast_ref()];
    let dialog = picker::dialog(title, &parts);
    closer.set(&dialog);
    dialog.set_focus(Some(&entry));
    dialog.present(Some(parent));
}

/// Ask before an output loses its EQ, and with it the headroom.
pub fn ask_remove_last(
    parent: &impl IsA<gtk::Widget>,
    input: &Sender<Msg>,
    then: impl Fn() -> Msg + 'static,
) {
    ask(
        parent,
        "Turn Your Volume Down First",
        "These are the last headphones on this output. Without them it has no EQ, and everything \
         gets much louder.",
        "It's Turned Down",
        input,
        then,
    );
}

pub fn ask_set_up(parent: &impl IsA<gtk::Widget>, input: &Sender<Msg>) {
    ask(
        parent,
        "Set Up Surround?",
        "Impulse adds a small script to WirePlumber, the part of your system that decides where \
         sound goes. It sends films through Surround, and keeps sound silent instead of too loud \
         if the EQ ever stops. From now on, it also works as soon as you log in.\n\nSound stops for a \
         moment.",
        "Set Up",
        input,
        || Msg::SetUp,
    );
}

/// The script WirePlumber has is from another version of the app.
pub fn ask_update(parent: &impl IsA<gtk::Widget>, input: &Sender<Msg>) {
    ask(
        parent,
        "Update Surround?",
        "Impulse needs to update the small script that sends films through Surround. From now on, \
         it also works as soon as you log in.\n\nSound stops for a moment.",
        "Update",
        input,
        || Msg::SetUp,
    );
}

fn ask(
    parent: &impl IsA<gtk::Widget>,
    title: &str,
    text: &str,
    yes: &str,
    input: &Sender<Msg>,
    then: impl Fn() -> Msg + 'static,
) {
    let dialog = adw::AlertDialog::new(Some(title), Some(text));
    dialog.add_responses(&[("cancel", "Cancel"), ("yes", yes)]);
    dialog.set_response_appearance("yes", adw::ResponseAppearance::Suggested);
    // Enter mustn't be enough to make it loud.
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let s = input.clone();
    dialog.connect_response(Some("yes"), move |_, _| s.emit(then()));
    dialog.present(Some(parent));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_room_is_first_and_own_files_are_easy_to_find() {
        let rooms = rooms(vec!["Mine".into()]);
        assert_eq!((rooms[0].name.as_str(), &rooms[0].id), (NO_ROOM, &None));
        assert_eq!(rooms[1].name, "Mine");
        assert_eq!(rooms.len(), 2 + ash::ROOMS.len());
        let own = || vec!["Mine".to_string()];
        let without = heads(own(), None);
        assert_eq!(without.last().unwrap().name, "Mine");
        assert_eq!(without[0].name, "KEMAR");
        let with = heads(own(), Some(&"hutubs_pp32".into()));
        assert_eq!(
            (with[0].name.as_str(), with.len()),
            (MY_HEAD, without.len() + 1)
        );
    }

    #[test]
    fn names_are_shown_instead_of_files() {
        let mut space = Space::default();
        assert_eq!(room_name(&space), NO_ROOM);
        space.room = Some("_Room_Calypso".into());
        assert_eq!(room_name(&space), "Room Calypso");
        space.room = Some("Mine".into());
        assert_eq!(room_name(&space), "Mine");
        assert_eq!(head_name(&space.head), "KEMAR");
        let lowered = people::Fit::new(4).at_height(-10);
        assert_eq!(head_name(&lowered.id()), MY_HEAD);
    }
}
