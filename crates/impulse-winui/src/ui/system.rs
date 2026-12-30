//! What the window needs from Windows itself.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{
    ERROR_CANCELLED, FILETIME, HWND, LPARAM, RECT, SYSTEMTIME, WPARAM,
};
use windows::Win32::Globalization::{GetDateFormatEx, DATE_SHORTDATE};
use windows::Win32::Graphics::Gdi::{
    GetSysColor, COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HOTLIGHT, COLOR_WINDOW, COLOR_WINDOWTEXT,
    SYS_COLOR_INDEX,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, ShellExecuteW, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use winreg::RegKey;

/// How much larger the user wants text, from 1 to 2.25.
pub fn text_scale() -> f64 {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey("SOFTWARE\\Microsoft\\Accessibility")
        .and_then(|k| k.get_value::<u32, _>("TextScaleFactor"))
        .map_or(1.0, |percent| f64::from(percent.clamp(100, 225)) / 100.0)
}

/// Mica needs Windows 11, and "Transparency effects" on.
pub fn has_mica() -> bool {
    let build = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion")
        .and_then(|k| k.get_value::<String, _>("CurrentBuildNumber"));
    // Windows leaves it out when it's on, as it is at first.
    let transparent = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize")
        .and_then(|k| k.get_value::<u32, _>("EnableTransparency"));
    build.is_ok_and(|b| b.parse::<u32>().is_ok_and(|b| b >= 22000))
        && transparent.map_or(true, |on| on != 0)
}

/// The colours of the user's contrast theme, as 0xRRGGBB.
#[derive(Clone, Copy, PartialEq)]
pub struct Contrast {
    pub background: u32,
    pub text: u32,
    pub dim: u32,
    pub first: u32,
    pub second: u32,
}

/// None if no contrast theme is on.
pub fn contrast_theme() -> Option<Contrast> {
    let mut theme = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    let found = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            theme.cbSize,
            Some((&raw mut theme).cast()),
            Default::default(),
        )
    };
    if found.is_err() || !theme.dwFlags.contains(HCF_HIGHCONTRASTON) {
        return None;
    }
    let color = |index: SYS_COLOR_INDEX| {
        let bgr = unsafe { GetSysColor(index) };
        (bgr & 0xff) << 16 | bgr & 0xff00 | (bgr >> 16) & 0xff
    };
    Some(Contrast {
        background: color(COLOR_WINDOW),
        text: color(COLOR_WINDOWTEXT),
        dim: color(COLOR_GRAYTEXT),
        first: color(COLOR_HIGHLIGHT),
        second: color(COLOR_HOTLIGHT),
    })
}

/// Where to open a window of this size, so that it is in the middle of the main
/// screen, and never behind the taskbar. The size may have to be smaller.
pub fn centered((width, height): (f64, f64)) -> ((i32, i32), (f64, f64)) {
    /// Room for the frame and the title bar.
    const FRAME: f64 = 16.0;
    let mut free = RECT::default();
    let scale = unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&raw mut free).cast()),
            Default::default(),
        );
        f64::from(GetDpiForSystem()) / 96.0
    };
    let place = |from: i32, to: i32, size: f64| {
        let room = f64::from(to - from) / scale - FRAME;
        let size = size.min(room.max(300.0));
        let start = from + ((f64::from(to - from) - (size + FRAME) * scale) / 2.0) as i32;
        (start.max(from), size)
    };
    let (x, width) = place(free.left, free.right, width);
    let (y, height) = place(free.top, free.bottom, height);
    ((x, y), (width, height))
}

/// Give the window the program's own icon.
pub fn set_icon(window: isize) {
    let window = HWND(window as _);
    unsafe {
        let Ok(program) = GetModuleHandleW(None) else {
            return;
        };
        let dpi = GetDpiForWindow(window);
        for (which, metric) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
            let size = GetSystemMetricsForDpi(metric, dpi);
            // Number 1, from build.rs.
            let icon = LoadImageW(
                Some(program.into()),
                PCWSTR(1 as _),
                IMAGE_ICON,
                size,
                size,
                LR_DEFAULTCOLOR,
            );
            if let Ok(icon) = icon {
                let (which, icon) = (WPARAM(which as usize), LPARAM(icon.0 as isize));
                SendMessageW(window, WM_SETICON, Some(which), Some(icon));
            }
        }
    }
}

pub fn bring_to_front(window: isize) {
    let window = HWND(window as _);
    unsafe {
        if IsIconic(window).as_bool() {
            let _ = ShowWindow(window, SW_RESTORE);
        }
        let _ = SetForegroundWindow(window);
        if GetForegroundWindow() != window {
            keep_above(window);
        }
    }
}

/// Windows doesn't let a program take the keyboard from another one without a
/// click, as after an update, nor put an ordinary window above the active one.
/// But it may be seen: this keeps the window above all others until the user
/// clicks or goes to another window.
fn keep_above(window: HWND) {
    let window = window.0 as isize;
    std::thread::spawn(move || {
        // Down now, or pressed since the last time.
        let clicked = || {
            [VK_LBUTTON, VK_RBUTTON]
                .map(|button| unsafe { GetAsyncKeyState(button.0.into()) } != 0)
                .contains(&true)
        };
        let _ = clicked();
        let active = || unsafe { GetForegroundWindow() };
        keep_above_until(HWND(window as _), SETTLING, active, clicked);
    });
}

/// After an update the installer's window closes about when this one opens, and
/// then Windows activates another. That isn't the user's choice.
const SETTLING: Duration = Duration::from_secs(3);

fn keep_above_until(
    window: HWND,
    settling: Duration,
    active: impl Fn() -> HWND,
    clicked: impl Fn() -> bool,
) {
    let place = |place| unsafe {
        let how = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        let _ = SetWindowPos(window, Some(place), 0, 0, 0, 0, how);
    };
    let settled = Instant::now() + settling;
    let mut before = active();
    place(HWND_TOPMOST);
    loop {
        std::thread::sleep(Duration::from_millis(50));
        let now = active();
        if now == window {
            break;
        }
        if clicked() {
            // It may have been in this window, which is active in a moment.
            std::thread::sleep(Duration::from_millis(200));
            break;
        }
        // There is none for a moment while it changes.
        if !now.is_invalid() && now != before {
            if Instant::now() > settled {
                break;
            }
            before = now;
        }
    }
    place(HWND_NOTOPMOST);
}

/// Open a web page in the user's browser, or a page of Windows' settings.
pub fn open_page(address: &str) {
    let text = HSTRING::from(address);
    unsafe {
        // The old Control Panel's pages can't be opened by themselves.
        match address.ends_with(".cpl") {
            true => ShellExecuteW(
                None,
                w!("open"),
                w!("control.exe"),
                &text,
                None,
                SW_SHOWNORMAL,
            ),
            false => ShellExecuteW(None, w!("open"), &text, None, None, SW_SHOWNORMAL),
        }
    };
}

/// Let the user pick a WAV file. None if they changed their mind. This waits
/// for them, so don't do it on the window's own thread.
pub fn pick_wav(owner: isize) -> Result<Option<PathBuf>> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
            .context("open the file picker")?;
        dialog.SetTitle(w!("Choose a convolver impulse response"))?;
        dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
            pszName: w!("Impulse response"),
            pszSpec: w!("*.wav"),
        }])?;
        match dialog.Show(Some(HWND(owner as _))) {
            Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => return Ok(None),
            shown => shown?,
        }
        let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let file = PathBuf::from(path.to_hstring().to_os_string());
        CoTaskMemFree(Some(path.as_ptr() as *const _));
        Ok(Some(file))
    }
}

/// A date the way the user has them, from seconds since 1970.
pub fn date(unix: u64) -> Option<String> {
    /// From 1601, where Windows starts, to 1970.
    const SECONDS: u64 = 11_644_473_600;
    let ticks = unix.checked_add(SECONDS)?.checked_mul(10_000_000)?;
    let time = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    let mut text = [0; 80];
    let length = unsafe {
        FileTimeToSystemTime(&time, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
        GetDateFormatEx(
            None,
            DATE_SHORTDATE,
            Some(&local),
            None,
            Some(&mut text),
            None,
        )
    };
    let length = usize::try_from(length).ok()?.checked_sub(1)?;
    Some(String::from_utf16_lossy(&text[..length]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_date_has_its_year() {
        let text = date(1_798_600_000).unwrap();
        assert!(text.contains("26"), "{text}");
        assert_eq!(date(u64::MAX), None);
    }

    #[test]
    fn a_window_fits_on_the_screen() {
        let (_, size) = centered((700.0, 1e6));
        assert!(size.0 <= 700.0 && size.1 < 1e5);
    }

    const OTHER: HWND = HWND(1 as _);
    const THIRD: HWND = HWND(2 as _);

    fn is_above(window: HWND) -> bool {
        unsafe { GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 }
    }

    /// How often it looked before it let go, when these are active in turn and
    /// the user clicks at the last. The first is what was active before.
    fn looks(window: HWND, settling: Duration, turns: &[HWND]) -> usize {
        let look = std::cell::Cell::new(0);
        let active = || {
            let now = look.get();
            assert_eq!(is_above(window), now > 0);
            look.set(now + 1);
            turns[now]
        };
        keep_above_until(window, settling, active, || look.get() == turns.len());
        assert!(!is_above(window), "it stays above for good");
        look.get()
    }

    #[test]
    fn the_window_is_above_until_the_user_does_something() {
        // It is never shown.
        let (class, style) = (w!("STATIC"), WS_OVERLAPPEDWINDOW);
        let window = unsafe {
            #[rustfmt::skip]
            let window = CreateWindowExW(
                WINDOW_EX_STYLE(0), class, None, style, 0, 0, 9, 9, None, None, None, None,
            );
            window.unwrap()
        };
        let (long, none) = (Duration::from_secs(60), Duration::ZERO);
        let nothing = HWND::default();
        // A click.
        assert_eq!(looks(window, none, &[OTHER, OTHER, OTHER]), 3);
        // It becomes the active one.
        assert_eq!(looks(window, long, &[OTHER, OTHER, window, OTHER]), 3);
        // The user goes to another window.
        assert_eq!(looks(window, none, &[OTHER, OTHER, THIRD, OTHER]), 3);
        // The installer closes, and Windows activates another window.
        assert_eq!(looks(window, long, &[OTHER, nothing, THIRD, THIRD]), 4);
        // None is active for a moment.
        assert_eq!(looks(window, none, &[OTHER, nothing, OTHER, OTHER]), 4);
        unsafe { DestroyWindow(window) }.unwrap();
    }
}
