#[cfg(target_os = "linux")]
mod ui;

#[cfg(target_os = "linux")]
fn main() {
    ui::run();
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("This is the Linux version of Impulse.");
}
