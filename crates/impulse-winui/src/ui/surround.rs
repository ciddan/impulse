//! The Surround page.

use std::path::PathBuf;

use impulse_core::{ash, heads};
use impulse_windows::surround::live::Playing;
use impulse_windows::surround::{Cable, Listen, Space, View as SurroundView};
use windows_reactor::*;

use super::parts::*;
use super::{replace, system, Main, Message};
use crate::wire::Ask;

pub const PAGE: &str = "Surround";
const HEADPHONES: &str = "Headphones";
const VB_CABLE: &str = "https://vb-audio.com/Cable/";
/// Windows' list of devices, where their speakers are chosen.
const DEVICES: &str = "mmsys.cpl";
const SOUND: &str = "ms-settings:sound";

const COMPARE: [(Listen, &str); 3] = [
    (Listen::Space, "Your settings"),
    (Listen::NoRoom, "No room"),
    (Listen::PlainStereo, "Plain stereo"),
];

/// Something the user does on this page.
pub enum Change {
    On(bool),
    Headphones(Option<usize>),
    AllSound(bool),
    Listen(Option<usize>),
    Room(Option<usize>),
    Head(Option<usize>),
    Amount(f64),
    Voices(f64),
    Bass(bool),
    PickFile { as_room: bool },
    Picked { as_room: bool, file: Picked },
}

type Picked = std::result::Result<Option<PathBuf>, String>;

/// Something to pick from the list of rooms or heads.
struct Item {
    /// None is no room.
    id: Option<String>,
    name: String,
}

fn item(id: &str, name: impl Into<String>) -> Item {
    Item {
        id: Some(id.into()),
        name: name.into(),
    }
}

fn own_items(own: &[String]) -> impl Iterator<Item = Item> + '_ {
    own.iter()
        .map(|name| item(name, format!("{name} (your own file)")))
}

fn rooms(own: &[String]) -> Vec<Item> {
    let none = Item {
        id: None,
        name: "No room".into(),
    };
    let all = ash::ROOMS.iter().map(|r| {
        let seconds = r.echo_ms as f32 / 1000.0;
        item(r.id, format!("{} · {seconds:.2} s · {}", r.name, r.kind))
    });
    [none]
        .into_iter()
        .chain(own_items(own))
        .chain(all)
        .collect()
}

fn all_heads(own: &[String], space: &Space) -> Vec<Item> {
    let mine = space.my_head.iter().map(|id| item(id, "My head"));
    let all = ash::HEADS
        .iter()
        .map(|h| item(h.id, format!("{} · {}", h.name, h.kind)));
    let mut items: Vec<Item> = mine.chain(all).chain(own_items(own)).collect();
    if !items.iter().any(|i| i.id.as_ref() == Some(&space.head)) {
        // One that isn't offered, but it's what is used.
        items.insert(0, item(&space.head, space.head.clone()));
    }
    items
}

fn percent(part: f32) -> String {
    format!("{:.0} %", part * 100.0)
}

impl Main {
    pub(super) fn set_surround(&mut self, mut view: Box<SurroundView>) {
        // It isn't part of what's saved.
        view.settings.listen = view.listen;
        if let (Some(_), Some(old)) = (self.slider, &self.surround) {
            // The user is ahead of what the tray process knew.
            view.settings.space.amount = old.settings.space.amount;
            view.settings.space.voices = old.settings.space.voices;
        }
        self.surround = Some(view);
    }

    pub(super) fn change_surround(&mut self, change: Change, context: &ComponentContext<Self>) {
        let Some(view) = &mut self.surround else {
            return;
        };
        let settings = &mut view.settings;
        match change {
            Change::On(on) => {
                if replace(&mut settings.enabled, on) {
                    self.ask_alone(Ask::Surround(on));
                }
            }
            Change::Headphones(index) => {
                let chosen = index.and_then(|i| view.devices.get(i)).cloned();
                if let Some((guid, _)) = chosen {
                    if replace(&mut settings.headphones, Some(guid.clone())) {
                        self.ask_alone(Ask::SurroundHeadphones { guid });
                    }
                }
            }
            Change::AllSound(on) => {
                if replace(&mut settings.all_sound, on) {
                    self.ask_alone(Ask::AllSound(on));
                }
            }
            Change::Listen(index) => {
                if let Some((listen, _)) = index.and_then(|i| COMPARE.get(i)) {
                    if replace(&mut settings.listen, *listen) {
                        self.ask(Ask::Listen(*listen));
                    }
                }
            }
            Change::Room(index) => {
                let chosen = index.and_then(|i| rooms(&view.own).into_iter().nth(i));
                if let Some(room) = chosen {
                    if replace(&mut settings.space.room, room.id.clone()) {
                        self.ask_alone(Ask::Room(room.id));
                    }
                }
            }
            Change::Head(index) => {
                let mut heads = all_heads(&view.own, &settings.space).into_iter();
                if let Some(head) = index.and_then(|i| heads.nth(i)?.id) {
                    if replace(&mut settings.space.head, head.clone()) {
                        self.ask_alone(Ask::Head(head));
                    }
                }
            }
            Change::Amount(amount) => {
                if replace(&mut settings.space.amount, amount as f32) {
                    self.slider = Some(self.ask(Ask::RoomAmount(amount as f32)));
                }
            }
            Change::Voices(voices) => {
                if replace(&mut settings.space.voices, voices as f32) {
                    self.slider = Some(self.ask(Ask::RoomVoices(voices as f32)));
                }
            }
            Change::Bass(on) => {
                if replace(&mut settings.space.room_bass, on) {
                    self.ask(Ask::RoomBass(on));
                }
            }
            Change::PickFile { as_room } => {
                if !self.picking {
                    self.picking = true;
                    let window = self.window;
                    context.spawn_background(move |_| {
                        let file = system::pick_wav(window).map_err(|e| format!("{e:#}"));
                        Message::Surround(Change::Picked { as_room, file })
                    });
                }
            }
            Change::Picked { as_room, file } => {
                self.picking = false;
                match file {
                    Ok(Some(file)) => self.ask_alone(Ask::OwnRecording { file, as_room }),
                    Ok(None) => {}
                    Err(e) => self.error = Some(e),
                }
            }
        }
    }

    /// The names of the pages, to go to them.
    pub(super) fn pages(&self, context: &ViewContext<Self>) -> View {
        let on = self.on_surround;
        let page = |name: &str, is_it: bool| SelectorBarItem::new().text(name).is_selected(is_it);
        SelectorBar::new()
            .grid_row(1)
            .margin(Thickness::new(16.0, 0.0, 16.0, 0.0))
            .items((page(HEADPHONES, !on), page(PAGE, on)))
            .on_selected_text_changed(context.callback(
                // Nothing is chosen for a moment when it changes.
                move |name: Option<std::rc::Rc<str>>| {
                    Message::SurroundPage(name.map_or(on, |name| &*name == PAGE))
                },
            ))
            .into()
    }

    pub(super) fn surround_cards(&self, context: &ViewContext<Self>) -> Vec<View> {
        let Some(view) = &self.surround else {
            return Vec::new();
        };
        let mut cards: Vec<View> = surround_banner(view, context).into_iter().collect();
        cards.push(self.surround_card(view, context));
        if view.settings.enabled {
            cards.push(compare_card(view, context));
        }
        cards.push(self.room_card(view, context));
        cards.push(self.head_card(view, context));
        cards.push(dim(format!("{}\n{}", ash::CREDIT, heads::CREDIT)));
        cards
    }

    fn surround_card(&self, view: &SurroundView, context: &ViewContext<Self>) -> View {
        let settings = &view.settings;
        let on = switch(
            PAGE,
            settings.enabled,
            context.callback(|on| Message::Surround(Change::On(on))),
        )
        .is_enabled(self.busy.is_none() && (settings.enabled || view.cable == Cable::Ready));
        let about = match (settings.enabled, &view.playing) {
            (false, _) => "Hear films with 5.1 or 7.1 sound all around you",
            (true, Playing::Surround) => "Playing in surround",
            (true, Playing::Stereo) => "Playing stereo, which stays as it is",
            (true, _) => "Films with 5.1 or 7.1 sound play all around you",
        };
        let mut rows = vec![setting(PAGE, about, on)];
        if settings.enabled {
            let guid = settings.headphones.as_ref();
            let is_it = |d: &(String, String)| Some(&d.0) == guid;
            rows.push(heading("Your headphones"));
            rows.push(
                ComboBox::new()
                    .automation_name("Your headphones")
                    .items_source(view.devices.iter().map(|d| d.1.clone()).collect::<Vec<_>>())
                    .selected_index(view.devices.iter().position(is_it))
                    .on_selection_changed(
                        context.callback(|i| Message::Surround(Change::Headphones(i))),
                    )
                    .is_enabled(self.busy.is_none())
                    .horizontal_alignment(HorizontalAlignment::Stretch)
                    .into(),
            );
            const ALL_SOUND: &str = "Use for all sound";
            rows.push(setting(
                ALL_SOUND,
                "Makes CABLE Input the output in Windows while Surround is on, so that games and \
                 players use it by themselves. Everything is then heard about 0.14 seconds late, \
                 which you may notice in games.",
                switch(
                    ALL_SOUND,
                    settings.all_sound,
                    context.callback(|on| Message::Surround(Change::AllSound(on))),
                )
                .is_enabled(self.busy.is_none()),
            ));
            if !settings.all_sound && !view.cable_is_default {
                rows.push(dim(
                    "Now only what plays on CABLE Input comes through Surround. Choose it in your \
                     player, or for a program in Windows' volume mixer.",
                ));
            }
        }
        card(StackPanel::new().spacing(8.0).children(rows))
    }

    fn room_card(&self, view: &SurroundView, context: &ViewContext<Self>) -> View {
        let space = &view.settings.space;
        let mut rows = vec![
            heading("Room"),
            dim("Adds the echo of a real room, so films sound less like headphones."),
            self.picker("Room", rooms(&view.own), &space.room, context, Change::Room),
        ];
        if space.room.is_some() {
            rows.push(slider_row_after(
                110.0,
                "Amount of echo",
                percent(space.amount),
                (0.0, 1.0),
                0.05,
                space.amount,
                context.callback(|v| Message::Surround(Change::Amount(v))),
            ));
            rows.push(slider_row_after(
                110.0,
                "Echo on voices",
                percent(space.voices),
                (0.0, 1.0),
                0.05,
                space.voices,
                context.callback(|v| Message::Surround(Change::Voices(v))),
            ));
            rows.push(dim("Less echo on voices makes speech clearer."));
            rows.push(setting(
                "Room bass",
                "Deeper sound, but loud scenes can boom.",
                switch(
                    "Room bass",
                    space.room_bass,
                    context.callback(|on| Message::Surround(Change::Bass(on))),
                ),
            ));
        }
        rows.push(self.own_file("room", true, context));
        card(StackPanel::new().spacing(8.0).children(rows))
    }

    fn head_card(&self, view: &SurroundView, context: &ViewContext<Self>) -> View {
        let space = &view.settings.space;
        let head = Some(space.head.clone());
        card(StackPanel::new().spacing(8.0).children(vec![
            heading("Head"),
            dim(
                "Your head and ears shape how you hear direction. With a head like yours, sounds \
                 seem to come from the right place.",
            ),
            self.picker(
                "Head",
                all_heads(&view.own, space),
                &head,
                context,
                Change::Head,
            ),
            self.own_file("head", false, context),
        ]))
    }

    fn picker(
        &self,
        name: &str,
        items: Vec<Item>,
        current: &Option<String>,
        context: &ViewContext<Self>,
        change: fn(Option<usize>) -> Change,
    ) -> View {
        ComboBox::new()
            .automation_name(name)
            .selected_index(items.iter().position(|i| i.id == *current))
            .items_source(items.into_iter().map(|i| i.name).collect::<Vec<_>>())
            .on_selection_changed(context.callback(move |i| Message::Surround(change(i))))
            .is_enabled(self.busy.is_none())
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .into()
    }

    fn own_file(&self, what: &str, as_room: bool, context: &ViewContext<Self>) -> View {
        row([
            Button::new()
                .content("Use a file of your own…")
                .automation_name(format!("Use a file of your own as a {what}"))
                .is_enabled(self.busy.is_none() && !self.picking)
                .on_click(
                    context.callback(move |()| Message::Surround(Change::PickFile { as_room })),
                )
                .into(),
            dim("A WAV file made for HeSuVi, with 14 channels"),
        ])
    }
}

fn compare_card(view: &SurroundView, context: &ViewContext<Main>) -> View {
    let now = view.settings.listen;
    card(
        StackPanel::new().spacing(8.0).children((
            heading("Compare"),
            dim("Switch while a film plays to hear the difference."),
            RadioButtons::new()
                .automation_name("Compare")
                .max_columns(3)
                .items_source(COMPARE.map(|c| c.1))
                .selected_index(COMPARE.iter().position(|c| c.0 == now))
                .on_selection_changed(context.callback(|i| Message::Surround(Change::Listen(i)))),
        )),
    )
}

/// What the user still has to do, or what went wrong.
fn surround_banner(view: &SurroundView, context: &ViewContext<Main>) -> Option<View> {
    let open = |text: &str, address: &'static str| {
        Button::new()
            .content(text)
            .on_click(context.callback(move |()| Message::Open(address)))
            .into()
    };
    let on = view.settings.enabled;
    match (view.cable, &view.playing) {
        (Cable::Missing, _) => Some(banner(
            InfoBarSeverity::Informational,
            "Surround needs VB-CABLE",
            "Headphones have two channels, and films have six or eight. VB-CABLE is a virtual \
             device that takes them all, so that Impulse can place them around you. It's \
             donationware by VB-Audio. Install it, restart, and come back here.",
            [open("Get VB-CABLE", VB_CABLE)],
        )),
        (Cable::Stereo, _) => Some(banner(
            InfoBarSeverity::Warning,
            "Set CABLE Input to 7.1",
            "Open the sound devices, click CABLE Input, then Configure, and choose \
             7.1 Surround.",
            [open("Open the sound devices", DEVICES)],
        )),
        (_, Playing::Failed(why)) if on => Some(banner(
            InfoBarSeverity::Error,
            "Surround doesn't play",
            why,
            [],
        )),
        (Cable::Ready, _) if on && view.settings.all_sound && !view.cable_is_default => {
            Some(banner(
                InfoBarSeverity::Informational,
                "Windows plays on another output",
                "To hear all sound through Surround, click the speaker in the taskbar and choose \
                 CABLE Input, or turn Surround off and on again.",
                [open("Open sound settings", SOUND)],
            ))
        }
        (Cable::Ready, _) if !on && view.cable_is_default => Some(banner(
            InfoBarSeverity::Warning,
            "Nothing can be heard now",
            "Windows plays on CABLE Input, which only leads to your headphones while Surround \
             is on. Turn it on, or choose your headphones as the output in Windows.",
            [open("Open sound settings", SOUND)],
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_used_is_always_in_the_list() {
        let own = ["Mine".to_string()];
        let rooms = rooms(&own);
        assert_eq!((rooms[0].name.as_str(), &rooms[0].id), ("No room", &None));
        assert_eq!(rooms[1].id.as_deref(), Some("Mine"));
        assert_eq!(rooms.len(), 2 + ash::ROOMS.len());
        let mut space = Space::default();
        assert_eq!(all_heads(&own, &space).len(), 5);
        space.head = "hutubs_pp32_-10".into();
        assert_eq!(all_heads(&own, &space)[0].name, "hutubs_pp32_-10");
        space.my_head = Some(space.head.clone());
        let heads = all_heads(&own, &space);
        assert_eq!((heads.len(), heads[0].name.as_str()), (6, "My head"));
    }
}
