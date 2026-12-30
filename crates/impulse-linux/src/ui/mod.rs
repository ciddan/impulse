mod add;
mod app;
mod ask;
mod chart;
mod guide;
mod picker;
mod slider;
mod surround;
mod view;

use relm4::RelmApp;

pub fn run() {
    let app = RelmApp::new("com.ciddan.impulse");
    app.run::<app::App>(());
}
