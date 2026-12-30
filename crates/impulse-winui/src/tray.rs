//! The tray icon and its menu.

use std::path::PathBuf;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use anyhow::{Context, Result};
use impulse_windows::Engine;
use windows::core::{s, w, HSTRING, PCSTR, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LoadLibraryExA, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_WARNING,
    NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_SELECT, NOTIFYICONDATAW,
    NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::updater::{Offer, Updater};
use crate::window_process::{Outbox, WindowProcess};
use crate::worker::Worker;

/// From the shell, about the icon.
const ICON_EVENT: u32 = WM_APP;
/// Open the window, or bring it to the front.
const OPEN: u32 = WM_APP + 1;
/// The window has gone. Not zero if it should be opened again.
const CLOSED: u32 = WM_APP + 2;
/// NIN_SELECT, but with the keyboard.
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
const MENU_OPEN: usize = 1;
const MENU_EQ: usize = 2;
const MENU_UPDATE: usize = 3;
const MENU_QUIT: usize = 4;

struct Tray {
    engine: Arc<Engine>,
    updater: Arc<Updater>,
    worker: Worker,
    window: WindowProcess,
    icon: HICON,
    /// Sent when the taskbar has (re)started, and needs the icon again.
    taskbar_created: u32,
}

/// The names of the tray's hidden window. They are Impulse 1.x's own, so that
/// starting either version while the other runs works as usual.
fn names(id: &str) -> [HSTRING; 2] {
    ["sic", "siw"].map(|end| HSTRING::from(format!("{id}-{end}")))
}

/// Ask the copy that already runs to show its window.
pub fn open_in_running_copy(id: &str) {
    /// What Impulse 1.x expects: this number, with the folder and arguments.
    const STARTED_AGAIN: usize = 1543;
    let [class, title] = names(id);
    unsafe {
        // It may have started only just now.
        for _ in 0..40 {
            let Ok(running) = FindWindowW(&class, &title) else {
                sleep(Duration::from_millis(25));
                continue;
            };
            // It may only take the foreground if this process lets it.
            let mut process = 0;
            GetWindowThreadProcessId(running, Some(&mut process));
            let _ = AllowSetForegroundWindow(process);
            let text = b"\0impulse";
            let data = COPYDATASTRUCT {
                dwData: STARTED_AGAIN,
                cbData: text.len() as u32,
                lpData: text.as_ptr() as *mut _,
            };
            let data = LPARAM(&raw const data as isize);
            SendMessageTimeoutW(
                running,
                WM_COPYDATA,
                WPARAM(0),
                data,
                SMTO_NORMAL,
                5000,
                None,
            );
            return;
        }
    }
}

/// Show the icon until the user quits. `open` opens the window too.
pub fn run(
    id: &str,
    engine: Arc<Engine>,
    updater: Updater,
    data_dir: PathBuf,
    open: bool,
) -> Result<()> {
    unsafe {
        // For a sharp icon and menu. It's only refused when it's already so.
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        follow_dark_mode();

        let [class, title] = names(id);
        let instance = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: instance,
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        });
        // An ordinary hidden window: others don't hear about a new taskbar.
        let hwnd = CreateWindowExW(
            Default::default(),
            &class,
            &title,
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )
        .context("create the tray's window")?;
        let size = GetSystemMetrics(SM_CXSMICON);
        // The program's own icon, which build.rs added as number 1.
        let icon = LoadImageW(
            Some(instance),
            PCWSTR(1 as _),
            IMAGE_ICON,
            size,
            size,
            LR_DEFAULTCOLOR,
        )
        .context("load the icon")?;

        let window = hwnd.0 as isize;
        let failed = move |text: String| notify(HWND(window as _), &text);
        let quit = move || {
            let _ = PostMessageW(Some(HWND(window as _)), WM_CLOSE, WPARAM(0), LPARAM(0));
        };
        let outbox = Outbox::default();
        let updater = Arc::new(updater);
        let tray = Box::new(Tray {
            worker: Worker::start(
                engine.clone(),
                outbox.clone(),
                updater.clone(),
                data_dir,
                failed,
                quit,
            ),
            window: WindowProcess::new(outbox),
            engine,
            updater,
            icon: HICON(icon.0),
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
        });
        // At sign-in the taskbar may not be there yet. It says when it is.
        tray.add_icon(hwnd);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(tray) as isize);

        if open {
            PostMessageW(Some(hwnd), OPEN, WPARAM(0), LPARAM(0))?;
        }

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

/// Use the tray's state. Never keep it over something that handles messages,
/// like a menu: those come back to `on_message`.
fn with_tray<T>(hwnd: HWND, use_it: impl FnOnce(&mut Tray) -> T) -> Option<T> {
    unsafe { (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Tray).as_mut() }.map(use_it)
}

extern "system" fn on_message(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        OPEN => open_window(hwnd),
        CLOSED => {
            with_tray(hwnd, |tray| tray.window.forget());
            if w.0 != 0 {
                open_window(hwnd);
            }
        }
        // Impulse was started again, and that one asks this one to show.
        WM_COPYDATA => {
            open_window(hwnd);
            return LRESULT(1);
        }
        ICON_EVENT => {
            if let NIN_SELECT | NIN_KEYSELECT | WM_CONTEXTMENU = l.0 as u32 & 0xffff {
                let at = |shift: usize| (w.0 >> shift) as i16 as i32;
                show_menu(hwnd, at(0), at(16));
            }
        }
        // Windows shuts down, or the installer replaces this version.
        WM_ENDSESSION if w.0 != 0 => {
            let _ = unsafe { DestroyWindow(hwnd) };
        }
        WM_DESTROY => unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(hwnd));
            let tray = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *mut Tray;
            if !tray.is_null() {
                let mut tray = Box::from_raw(tray);
                tray.window.close();
                tray.worker.stop();
            }
            PostQuitMessage(0);
        },
        _ if Some(message) == with_tray(hwnd, |tray| tray.taskbar_created) => {
            with_tray(hwnd, |tray| tray.add_icon(hwnd));
        }
        _ => return unsafe { DefWindowProcW(hwnd, message, w, l) },
    }
    LRESULT(0)
}

fn open_window(hwnd: HWND) {
    let window = hwnd.0 as isize;
    let closed = move |again: bool| {
        let again = WPARAM(usize::from(again));
        let _ = unsafe { PostMessageW(Some(HWND(window as _)), CLOSED, again, LPARAM(0)) };
    };
    let opened = with_tray(hwnd, |tray| {
        tray.window.open(tray.worker.requests(), closed)
    });
    if let Some(Err(e)) = opened {
        notify(hwnd, &format!("Could not open the window. {e:#}"));
    }
}

fn show_menu(hwnd: HWND, x: i32, y: i32) {
    let state = with_tray(hwnd, |tray| {
        (tray.engine.master_enabled(), tray.updater.offer())
    });
    let Some((eq_on, update)) = state else {
        return;
    };
    match ask(hwnd, x, y, eq_on, update) {
        MENU_OPEN => open_window(hwnd),
        MENU_EQ => {
            // The opposite of what the menu showed.
            with_tray(hwnd, |tray| tray.worker.set_eq(!eq_on));
        }
        MENU_UPDATE => {
            with_tray(hwnd, |tray| tray.worker.install_update());
        }
        MENU_QUIT => {
            let _ = unsafe { DestroyWindow(hwnd) };
        }
        _ => {}
    }
}

/// Show the icon's menu, and return what was chosen.
fn ask(hwnd: HWND, x: i32, y: i32, eq_on: bool, update: Option<Offer>) -> usize {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return 0;
        };
        let _ = AppendMenuW(menu, MF_STRING, MENU_OPEN, w!("Open Impulse"));
        let checked = if eq_on { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, MF_STRING | checked, MENU_EQ, w!("EQ enabled"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        if let Some(Offer {
            version,
            installing,
        }) = update
        {
            let (text, state) = match installing {
                true => (format!("Installing version {version}…"), MF_GRAYED),
                false => (format!("Install version {version}"), MF_ENABLED),
            };
            let _ = AppendMenuW(menu, MF_STRING | state, MENU_UPDATE, &HSTRING::from(text));
        }
        let _ = AppendMenuW(menu, MF_STRING, MENU_QUIT, w!("Quit"));
        // Otherwise the menu stays when the user clicks somewhere else.
        let _ = SetForegroundWindow(hwnd);
        let how = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
        let chosen = TrackPopupMenu(menu, how, x, y, None, hwnd, None);
        let _ = DestroyMenu(menu);
        chosen.0 as usize
    }
}

fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    }
}

/// Fill one of Windows' fixed text fields, leaving room for the closing zero.
fn put(text: &str, field: &mut [u16]) {
    let room = field.len() - 1;
    let text = HSTRING::from(text);
    field[..room]
        .iter_mut()
        .zip(text.iter())
        .for_each(|(to, c)| *to = *c);
}

/// Show a Windows notification.
fn notify(hwnd: HWND, text: &str) {
    let mut data = icon_data(hwnd);
    data.uFlags = NIF_INFO;
    data.dwInfoFlags = NIIF_WARNING;
    put("Impulse", &mut data.szInfoTitle);
    put(text, &mut data.szInfo);
    let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
}

impl Tray {
    fn add_icon(&self, hwnd: HWND) {
        let mut data = icon_data(hwnd);
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = ICON_EVENT;
        data.hIcon = self.icon;
        put("Impulse", &mut data.szTip);
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        unsafe {
            if Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
                let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
            }
        }
    }
}

/// Let menus be dark when Windows is. There is no official way, but this is
/// what other apps use, and without it the menu is just light.
fn follow_dark_mode() {
    const SET_PREFERRED_APP_MODE: usize = 135;
    const ALLOW_DARK: i32 = 1;
    unsafe {
        let Ok(uxtheme) = LoadLibraryExA(s!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
        else {
            return;
        };
        if let Some(function) = GetProcAddress(uxtheme, PCSTR(SET_PREFERRED_APP_MODE as _)) {
            let set_mode: extern "system" fn(i32) -> i32 = std::mem::transmute(function);
            set_mode(ALLOW_DARK);
        }
    }
}
