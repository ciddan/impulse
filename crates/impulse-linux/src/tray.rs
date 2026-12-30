//! An icon in the desktop's tray, to get the window back or quit.
//!
//! Not every desktop has a tray, and GNOME's comes and goes with an extension, so
//! the app has to know whether the icon can be seen before it hides its window.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use ksni::menu::StandardItem;
use ksni::{MenuItem, OfflineReason, Tray, TrayMethods};
use relm4::tokio::sync::oneshot;

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Whether there is a tray with the icon in it.
    Shown(bool),
    /// With what a Wayland desktop wants to see before it brings a window to the
    /// front, if it gave that to the icon.
    Open(Option<String>),
    Quit(Option<String>),
}

/// The icon is there until this is dropped.
pub struct TrayIcon {
    _keep: oneshot::Sender<()>,
}

impl TrayIcon {
    /// Waits for a tray if there is none yet.
    pub fn start(tell: impl Fn(Event) + Send + Sync + 'static) -> Self {
        let (keep, dropped) = oneshot::channel();
        let tell: Arc<dyn Fn(Event) + Send + Sync> = Arc::new(tell);
        let has_tray = Arc::new(AtomicBool::new(true));
        let icon = Icon {
            tell: tell.clone(),
            has_tray: has_tray.clone(),
        };
        relm4::spawn(async move {
            match icon.assume_sni_available(true).spawn().await {
                Ok(handle) => {
                    tell(Event::Shown(has_tray.load(Ordering::Relaxed)));
                    let _ = dropped.await;
                    handle.shutdown().await;
                }
                Err(e) => {
                    eprintln!("Couldn't show an icon in the tray: {e}");
                    tell(Event::Shown(false));
                }
            }
        });
        Self { _keep: keep }
    }
}

struct Icon {
    tell: Arc<dyn Fn(Event) + Send + Sync>,
    has_tray: Arc<AtomicBool>,
}

impl Icon {
    fn shown(&self, shown: bool) {
        self.has_tray.store(shown, Ordering::Relaxed);
        (self.tell)(Event::Shown(shown));
    }

    fn open(&mut self) {
        (self.tell)(Event::Open(ksni::current_xdg_activation_token()));
    }

    fn quit(&mut self) {
        (self.tell)(Event::Quit(ksni::current_xdg_activation_token()));
    }
}

impl Tray for Icon {
    fn id(&self) -> String {
        "impulse".into()
    }

    fn title(&self) -> String {
        "Impulse".into()
    }

    fn icon_name(&self) -> String {
        "audio-headphones-symbolic".into()
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.open();
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let item = |label: &str, activate: fn(&mut Self)| {
            MenuItem::from(StandardItem {
                label: label.into(),
                activate: Box::new(activate),
                ..Default::default()
            })
        };
        vec![
            item("Open Impulse", Self::open),
            MenuItem::Separator,
            item("Quit", Self::quit),
        ]
    }

    fn watcher_online(&self) {
        self.shown(true);
    }

    fn watcher_offline(&self, _: OfflineReason) -> bool {
        self.shown(false);
        // It may come back.
        true
    }
}
