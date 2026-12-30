//! The icon in the tray, on a private message bus with a made-up tray that comes
//! and goes, as GNOME's does.
#![cfg(target_os = "linux")]

use std::cell::RefCell;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use impulse_linux::tray::{Event, TrayIcon};
use relm4::gtk::gio::prelude::*;
use relm4::gtk::glib::{MainContext, Variant};
use relm4::gtk::{gio, glib};

const TRAY: &str = "org.kde.StatusNotifierWatcher";
const ICON: &str = "org.kde.StatusNotifierItem";
const XML: &str = r#"<node><interface name="org.kde.StatusNotifierWatcher">
    <method name="RegisterStatusNotifierItem"><arg type="s" direction="in"/></method>
</interface></node>"#;

struct Bus(Child);

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn private_bus() -> Option<Bus> {
    let mut daemon = Command::new("dbus-daemon")
        .args(["--session", "--nofork", "--print-address"])
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    let mut address = String::new();
    let mut out = BufReader::new(daemon.stdout.take().unwrap());
    out.read_line(&mut address).unwrap();
    std::env::set_var("DBUS_SESSION_BUS_ADDRESS", address.trim());
    Some(Bus(daemon))
}

/// Let the made-up tray work until something happens to the icon.
fn next(events: &Receiver<Event>) -> Event {
    let end = Instant::now() + Duration::from_secs(5);
    while Instant::now() < end {
        MainContext::default().iteration(false);
        if let Ok(event) = events.recv_timeout(Duration::from_millis(5)) {
            return event;
        }
    }
    panic!("nothing happened to the icon");
}

#[test]
fn the_icon_follows_the_tray_and_opens_and_quits() {
    let Some(_bus) = private_bus() else {
        eprintln!("skipped: dbus-daemon isn't installed");
        return;
    };
    let (tell, events) = mpsc::channel();
    let icon = TrayIcon::start(move |event| tell.send(event).unwrap());
    // Without a tray the window mustn't be hidden.
    while next(&events) != Event::Shown(false) {}
    while let Ok(event) = events.recv_timeout(Duration::from_millis(200)) {
        assert_eq!(event, Event::Shown(false));
    }

    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).unwrap();
    let registered = Rc::new(RefCell::new(Vec::<String>::new()));
    let names = registered.clone();
    let interface = gio::DBusNodeInfo::for_xml(XML)
        .unwrap()
        .lookup_interface(TRAY)
        .unwrap();
    bus.register_object("/StatusNotifierWatcher", &interface)
        .method_call(move |_, _, _, _, _, args, reply| {
            names.borrow_mut().push(args.child_value(0).get().unwrap());
            reply.return_value(None);
        })
        .build()
        .unwrap();
    let flags = gio::BusNameOwnerFlags::NONE;
    let tray = gio::bus_own_name_on_connection(&bus, TRAY, flags, |_, _| {}, |_, _| {});
    assert_eq!(next(&events), Event::Shown(true));
    while registered.borrow().is_empty() {
        MainContext::default().iteration(true);
    }
    let name = registered.borrow()[0].clone();
    assert!(name.starts_with(ICON), "{name}");

    let call = |path: &str, interface: &str, method: &str, args: Variant| {
        let none = gio::Cancellable::NONE;
        let flags = gio::DBusCallFlags::NONE;
        let (name, args) = (Some(name.as_str()), Some(&args));
        bus.call_sync(name, path, interface, method, args, None, flags, 5000, none)
            .unwrap()
    };
    let item = "/StatusNotifierItem";
    call(item, ICON, "Activate", (0i32, 0i32).to_variant());
    assert_eq!(next(&events), Event::Open(None));
    call(
        item,
        ICON,
        "ProvideXdgActivationToken",
        ("a token",).to_variant(),
    );
    call(item, ICON, "Activate", (0i32, 0i32).to_variant());
    assert_eq!(next(&events), Event::Open(Some("a token".into())));

    // The menu has an entry to open it, a line, and one to quit.
    let menu = "com.canonical.dbusmenu";
    for (entry, wanted) in [(1i32, Event::Open(None)), (3, Event::Quit(None))] {
        let args = (entry, "clicked", 0i32.to_variant(), 0u32).to_variant();
        call("/MenuBar", menu, "Event", args);
        assert_eq!(next(&events), wanted);
    }

    // The extension goes away, for instance while the screen is locked.
    gio::bus_unown_name(tray);
    assert_eq!(next(&events), Event::Shown(false));

    // Not wanted any more.
    drop(icon);
    let end = Instant::now() + Duration::from_secs(5);
    let there = || {
        let args = (name.as_str(),).to_variant();
        let bus_name = "org.freedesktop.DBus";
        let reply = bus.call_sync(
            Some(bus_name),
            "/org/freedesktop/DBus",
            bus_name,
            "NameHasOwner",
            Some(&args),
            Some(glib::VariantTy::new("(b)").unwrap()),
            gio::DBusCallFlags::NONE,
            5000,
            gio::Cancellable::NONE,
        );
        reply.unwrap().child_value(0).get::<bool>().unwrap()
    };
    while there() {
        assert!(Instant::now() < end, "the icon is still there");
        std::thread::sleep(Duration::from_millis(20));
    }
}
