#[cfg(target_os = "linux")]
mod ui;

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    use impulse_linux::engine::{Engine, Runner};
    use impulse_linux::{login, settings};

    if std::env::args().nth(1).as_deref() == Some(login::ARGUMENT) {
        let data = settings::data_dir();
        let mut engine = Engine::new(data.clone(), Runner::from_env());
        let patience = std::time::Duration::from_secs(60);
        if let Err(e) = login::set_up_sound(&data, &mut engine, patience) {
            eprintln!("Couldn't set up the sound: {e:#}");
            return std::process::ExitCode::FAILURE;
        }
    } else {
        ui::run();
    }
    std::process::ExitCode::SUCCESS
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("This is the Linux version of Impulse.");
}
