//! Questions before something that the user should know about first.

use relm4::adw::prelude::*;
use relm4::{adw, gtk, Sender};

use impulse_linux::settings::Settings;

use super::app::Msg;

/// Quitting takes the EQ away, and with it what keeps the level down.
pub fn quit(parent: &impl IsA<gtk::Widget>, settings: &Settings, input: &Sender<Msg>) {
    let off = if settings.surround {
        "Your EQ and Surround"
    } else {
        "Your EQ"
    };
    let until = if settings.at_login {
        "you open Impulse or log in again"
    } else {
        "you open Impulse again"
    };
    let text = format!(
        "{off} will be off until {until}. Sound can get much louder, so turn your volume down \
         first.\n\nTo keep everything on, close the window instead."
    );
    let title = "Quit Impulse?";
    ask(parent, title, &text, "Quit", input, || Msg::QuitNow);
}

/// Ask before an output loses its EQ, and with it the headroom.
pub fn remove_last(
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

pub fn set_up(parent: &impl IsA<gtk::Widget>, input: &Sender<Msg>) {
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
pub fn update(parent: &impl IsA<gtk::Widget>, input: &Sender<Msg>) {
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
