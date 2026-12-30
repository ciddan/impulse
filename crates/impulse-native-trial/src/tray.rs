//! The part that always runs: a tray icon, which starts the window when it's
//! needed. It doesn't use WinUI, so it stays small, and the window is a process
//! of its own, so closing it gives back everything WinUI used.

use std::process::{Child, Command};
use std::ptr::null_mut;

use anyhow::{Context, Result};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE,
    NIM_SETVERSION, NIN_SELECT, NOTIFYICONDATAW, NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const ICON: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "\\..\\..\\src-tauri\\icons\\icon.ico"
);
const CLASS: PCWSTR = w!("ImpulseTrialTray");
/// From the shell, about the icon.
const ICON_EVENT: u32 = WM_APP;
/// From another start of the program: show the window.
const OPEN: u32 = WM_APP + 1;
/// NIN_SELECT, but with the keyboard.
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
const MENU_OPEN: usize = 1;
const MENU_QUIT: usize = 2;

struct Tray {
    icon: HICON,
    /// Sent when the taskbar has (re)started, and needs the icon again.
    taskbar_created: u32,
    window: Option<Child>,
}

/// Run until the user quits. When it already runs, that one shows the window.
pub fn run(open: bool) -> Result<()> {
    unsafe {
        // Kept until the process ends.
        let _only_one = CreateMutexW(None, false, w!("Local\\ImpulseTrialTray"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if open {
                let running = FindWindowW(CLASS, None).context("the running Impulse is busy")?;
                // It may only take the foreground if this process lets it.
                let mut id = 0;
                GetWindowThreadProcessId(running, Some(&mut id));
                let _ = AllowSetForegroundWindow(id);
                PostMessageW(Some(running), OPEN, WPARAM(0), LPARAM(0))?;
            }
            return Ok(());
        }

        let instance = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: instance,
            lpszClassName: CLASS,
            ..Default::default()
        });
        let path: Vec<u16> = ICON.encode_utf16().chain([0]).collect();
        let size = GetSystemMetrics(SM_CXSMICON);
        let icon = LoadImageW(
            None,
            PCWSTR(path.as_ptr()),
            IMAGE_ICON,
            size,
            size,
            LR_LOADFROMFILE,
        )?;
        let tray = Box::new(Tray {
            icon: HICON(icon.0),
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
            window: None,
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
        )?;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(tray) as isize);
        // At sign-in the taskbar may not be there yet. It says when it is.
        with_tray(hwnd, |tray| tray.add_icon(hwnd));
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
        OPEN => {
            with_tray(hwnd, Tray::open);
        }
        ICON_EVENT => match l.0 as u32 & 0xffff {
            NIN_SELECT | NIN_KEYSELECT => {
                with_tray(hwnd, Tray::open);
            }
            WM_CONTEXTMENU => {
                let at = |shift: usize| (w.0 >> shift) as i16 as i32;
                match ask(hwnd, at(0), at(16)) {
                    MENU_OPEN => {
                        with_tray(hwnd, Tray::open);
                    }
                    MENU_QUIT => {
                        let _ = unsafe { DestroyWindow(hwnd) };
                    }
                    _ => {}
                }
            }
            _ => {}
        },
        WM_DESTROY => unsafe {
            with_tray(hwnd, |tray| {
                let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(hwnd));
                tray.close();
            });
            let tray = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *mut Tray;
            if !tray.is_null() {
                drop(Box::from_raw(tray));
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

fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    }
}

/// Show the icon's menu, and return what was chosen.
fn ask(hwnd: HWND, x: i32, y: i32) -> usize {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return 0;
        };
        let _ = AppendMenuW(menu, MF_STRING, MENU_OPEN, w!("Open Impulse (trial)"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, MENU_QUIT, w!("Quit"));
        let _ = SetMenuDefaultItem(menu, MENU_OPEN as u32, 0);
        // Otherwise the menu stays when the user clicks somewhere else.
        let _ = SetForegroundWindow(hwnd);
        let how = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
        let chosen = TrackPopupMenu(menu, how, x, y, None, hwnd, None);
        let _ = DestroyMenu(menu);
        chosen.0 as usize
    }
}

impl Tray {
    fn add_icon(&mut self, hwnd: HWND) {
        let mut data = icon_data(hwnd);
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = ICON_EVENT;
        data.hIcon = self.icon;
        let tip = "Impulse (native trial)".encode_utf16();
        data.szTip.iter_mut().zip(tip).for_each(|(to, c)| *to = c);
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        unsafe {
            if Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
                let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
            }
        }
    }

    /// The window's process, if it still runs.
    fn running(&mut self) -> Option<&mut Child> {
        let child = self.window.as_mut()?;
        matches!(child.try_wait(), Ok(None)).then_some(child)
    }

    /// Bring the window to the front, or start it.
    fn open(&mut self) {
        if let Some(child) = self.running() {
            if let Some(window) = window_of(child.id()) {
                unsafe {
                    if IsIconic(window).as_bool() {
                        let _ = ShowWindow(window, SW_RESTORE);
                    }
                    let _ = SetForegroundWindow(window);
                }
            }
            // Without a window yet, it is still starting.
            return;
        }
        let started = std::env::current_exe().and_then(|program| {
            Command::new(program)
                .arg("--window")
                .args(std::env::args().filter(|a| a == "--light"))
                .spawn()
        });
        self.window = started.ok();
    }

    /// Ask the window to close, as its close button does. While it is still
    /// starting there is nothing to ask, so stop its process.
    fn close(&mut self) {
        let Some(child) = self.running() else {
            return;
        };
        match window_of(child.id()) {
            Some(window) => unsafe {
                let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
            None => {
                let _ = child.kill();
            }
        }
    }
}

/// The main window of a process: visible, and with a title.
fn window_of(process: u32) -> Option<HWND> {
    struct Search {
        process: u32,
        found: HWND,
    }
    extern "system" fn look(window: HWND, search: LPARAM) -> windows::core::BOOL {
        let search = unsafe { &mut *(search.0 as *mut Search) };
        let mut process = 0;
        unsafe {
            GetWindowThreadProcessId(window, Some(&mut process));
            if process == search.process
                && IsWindowVisible(window).as_bool()
                && GetWindowTextLengthW(window) > 0
            {
                search.found = window;
                return false.into();
            }
        }
        true.into()
    }
    let mut search = Search {
        process,
        found: HWND(null_mut()),
    };
    // It fails when the search stops early, which is when it found the window.
    let _ = unsafe { EnumWindows(Some(look), LPARAM(&raw mut search as isize)) };
    (!search.found.is_invalid()).then_some(search.found)
}
