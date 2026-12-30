//! The tray icon and its menu.

use std::sync::Arc;

use anyhow::{Context, Result};
use impulse_windows::Engine;
use windows::core::{s, w, HSTRING, PCSTR, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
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

use crate::worker::Worker;

const CLASS: PCWSTR = w!("ImpulseTray");
/// From the shell, about the icon.
const ICON_EVENT: u32 = WM_APP;
/// NIN_SELECT, but with the keyboard.
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
const MENU_EQ: usize = 1;
const MENU_QUIT: usize = 2;

struct Tray {
    engine: Arc<Engine>,
    worker: Worker,
    icon: HICON,
    /// Sent when the taskbar has (re)started, and needs the icon again.
    taskbar_created: u32,
}

/// Show the icon until the user quits.
pub fn run(engine: Arc<Engine>) -> Result<()> {
    unsafe {
        // For a sharp icon and menu. It's only refused when it's already so.
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        follow_dark_mode();

        let instance = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: instance,
            lpszClassName: CLASS,
            ..Default::default()
        });
        // An ordinary hidden window: others don't hear about a new taskbar.
        let hwnd = CreateWindowExW(
            Default::default(),
            CLASS,
            w!("Impulse"),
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
        let tray = Box::new(Tray {
            worker: Worker::start(engine.clone(), failed),
            engine,
            icon: HICON(icon.0),
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
        });
        // At sign-in the taskbar may not be there yet. It says when it is.
        tray.add_icon(hwnd);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(tray) as isize);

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
                Box::from_raw(tray).worker.stop();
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

fn show_menu(hwnd: HWND, x: i32, y: i32) {
    let Some(eq_on) = with_tray(hwnd, |tray| tray.engine.master_enabled()) else {
        return;
    };
    match ask(hwnd, x, y, eq_on) {
        MENU_EQ => {
            // The opposite of what the menu showed.
            with_tray(hwnd, |tray| tray.worker.set_eq(!eq_on));
        }
        MENU_QUIT => {
            let _ = unsafe { DestroyWindow(hwnd) };
        }
        _ => {}
    }
}

/// Show the icon's menu, and return what was chosen.
fn ask(hwnd: HWND, x: i32, y: i32, eq_on: bool) -> usize {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return 0;
        };
        let checked = if eq_on { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, MF_STRING | checked, MENU_EQ, w!("EQ enabled"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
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
