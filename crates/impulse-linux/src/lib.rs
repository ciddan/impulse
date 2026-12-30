//! Impulse on Linux. The EQ runs in PipeWire, in its own background service per
//! output device, so it carries on when the window is closed.
#![cfg(target_os = "linux")]

pub mod audition;
pub mod engine;
pub mod films;
pub mod filter_chain;
pub mod gate;
pub mod graph;
pub mod guard;
pub mod limiter;
pub mod login;
pub mod pipewire;
pub mod profiles;
pub mod settings;
pub mod spaces;
pub mod status;
pub mod tray;
pub mod worker;
