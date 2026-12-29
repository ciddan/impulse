mod add;
mod app;
mod chart;
mod slider;
mod view;

use relm4::RelmApp;

pub fn run() {
    let app = RelmApp::new("com.ciddan.impulse");
    app.run::<app::App>(());
}
