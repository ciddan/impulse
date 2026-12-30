use serde::Serialize;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tauri_plugin_autostart::ManagerExt as _;

use impulse_core::autoeq;
use impulse_core::curves::CurveData;
use impulse_windows::{eapo, engine, Engine};

struct TrayHandles {
    toggle: CheckMenuItem<tauri::Wry>,
}

/// Whether the Mica backdrop rendered (false = frontend paints solid).
struct BackdropState(bool);

/// What the page shows.
#[derive(Serialize)]
struct AppStatus {
    #[serde(flatten)]
    status: engine::Status,
    autostart: bool,
    mica: bool,
    /// System accent colors as "#RRGGBB": (base, light variant, dark variant).
    accent: Option<String>,
    accent_light: Option<String>,
    accent_dark: Option<String>,
}

/// Read the Windows accent color and its light/dark variants.
fn system_accent() -> (Option<String>, Option<String>, Option<String>) {
    use windows::UI::ViewManagement::{UIColorType, UISettings};
    let Ok(ui) = UISettings::new() else {
        return (None, None, None);
    };
    let get = |t: UIColorType| {
        ui.GetColorValue(t)
            .ok()
            .map(|c| format!("#{:02X}{:02X}{:02X}", c.R, c.G, c.B))
    };
    (
        get(UIColorType::Accent),
        get(UIColorType::AccentLight2),
        get(UIColorType::AccentDark1),
    )
}

type CmdResult<T> = Result<T, String>;

fn err_str(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Add what only the window needs to a status from the engine.
fn view(app: &AppHandle, status: anyhow::Result<engine::Status>) -> CmdResult<AppStatus> {
    let status = status.map_err(err_str)?;
    let (accent, accent_light, accent_dark) = system_accent();
    Ok(AppStatus {
        status,
        autostart: app.autolaunch().is_enabled().unwrap_or(false),
        mica: app
            .try_state::<BackdropState>()
            .map(|s| s.0)
            .unwrap_or(false),
        accent,
        accent_light,
        accent_dark,
    })
}

fn sync_tray(app: &AppHandle, enabled: bool) {
    if let Some(handles) = app.try_state::<TrayHandles>() {
        let _ = handles.toggle.set_checked(enabled);
    }
}

#[tauri::command]
fn get_status(app: AppHandle, engine: State<Engine>) -> CmdResult<AppStatus> {
    // Opportunistically resync the managed config (device rates change, etc.).
    let _ = engine.regenerate();
    view(&app, engine.status())
}

#[tauri::command]
async fn get_index(engine: State<'_, Engine>, force: bool) -> CmdResult<autoeq::IndexCache> {
    engine.index(force).await.map_err(err_str)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // They are what the page sends.
async fn apply_profile(
    app: AppHandle,
    engine: State<'_, Engine>,
    device_guid: String,
    device_name: String,
    source: String,
    form: String,
    name: String,
    has_ir: bool,
) -> CmdResult<AppStatus> {
    let status = engine
        .apply_profile(device_guid, device_name, source, form, name, has_ir)
        .await;
    view(&app, status)
}

/// Pick a WAV impulse response and assign it to a device. Returns None when
/// the user cancels the picker.
#[tauri::command]
async fn apply_custom_ir(
    app: AppHandle,
    engine: State<'_, Engine>,
    device_guid: String,
    device_name: String,
) -> CmdResult<Option<AppStatus>> {
    use tauri_plugin_dialog::DialogExt;

    engine.check_custom_ir(&device_guid).map_err(err_str)?;
    let dialog = app
        .dialog()
        .file()
        .add_filter("Impulse response", &["wav"])
        .set_title("Choose a convolver impulse response");
    let picked = tauri::async_runtime::spawn_blocking(move || dialog.blocking_pick_file())
        .await
        .map_err(err_str)?;
    let Some(file) = picked else {
        return Ok(None);
    };
    let path = file.into_path().map_err(err_str)?;
    view(
        &app,
        engine.apply_custom_ir(device_guid, device_name, &path),
    )
    .map(Some)
}

#[tauri::command]
fn clear_profile(
    app: AppHandle,
    engine: State<Engine>,
    device_guid: String,
) -> CmdResult<AppStatus> {
    view(&app, engine.clear_profile(&device_guid))
}

#[tauri::command]
fn set_master(app: AppHandle, engine: State<Engine>, enabled: bool) -> CmdResult<AppStatus> {
    let status = engine.set_master(enabled);
    sync_tray(&app, engine.master_enabled());
    view(&app, status)
}

#[tauri::command]
async fn get_curve(engine: State<'_, Engine>, device_guid: String) -> CmdResult<CurveData> {
    engine.curve(&device_guid).await.map_err(err_str)
}

#[tauri::command]
fn set_bass_shelf(
    app: AppHandle,
    engine: State<Engine>,
    device_guid: String,
    gain_db: f32,
    fc: f32,
) -> CmdResult<AppStatus> {
    view(&app, engine.set_bass_shelf(&device_guid, gain_db, fc))
}

#[tauri::command]
fn set_headroom(app: AppHandle, engine: State<Engine>, db: f32) -> CmdResult<AppStatus> {
    view(&app, engine.set_headroom(db))
}

#[tauri::command]
fn set_compensate_shelf(
    app: AppHandle,
    engine: State<Engine>,
    enabled: bool,
) -> CmdResult<AppStatus> {
    view(&app, engine.set_compensate_shelf(enabled))
}

#[tauri::command]
fn set_autostart(app: AppHandle, enabled: bool) -> CmdResult<bool> {
    let launcher = app.autolaunch();
    if enabled {
        launcher.enable().map_err(err_str)?;
    } else {
        launcher.disable().map_err(err_str)?;
    }
    Ok(launcher.is_enabled().unwrap_or(enabled))
}

#[tauri::command]
fn setup_eapo_include(app: AppHandle, engine: State<Engine>) -> CmdResult<AppStatus> {
    view(&app, engine.setup_include())
}

#[tauri::command]
fn keep_other_eq(
    app: AppHandle,
    engine: State<Engine>,
    lines: Vec<String>,
) -> CmdResult<AppStatus> {
    view(&app, engine.keep_other_eq(lines))
}

#[tauri::command]
fn turn_off_other_eq(
    app: AppHandle,
    engine: State<Engine>,
    lines: Vec<String>,
) -> CmdResult<AppStatus> {
    view(&app, engine.turn_off_other_eq(&lines))
}

#[tauri::command]
fn turn_on_other_eq(app: AppHandle, engine: State<Engine>) -> CmdResult<AppStatus> {
    view(&app, engine.turn_on_other_eq())
}

/// Whether Mica can actually render: needs Windows 11 (build 22000+) and the
/// user's "Transparency effects" setting enabled.
fn mica_available() -> bool {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    let build_ok = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion")
        .and_then(|k| k.get_value::<String, _>("CurrentBuildNumber"))
        .ok()
        .and_then(|b| b.parse::<u32>().ok())
        .map(|b| b >= 22000)
        .unwrap_or(false);
    if !build_ok {
        return false;
    }
    // Missing value means transparency is enabled (the default).
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize")
        .and_then(|k| k.get_value::<u32, _>("EnableTransparency"))
        .map(|v| v != 0)
        .unwrap_or(true)
}

/// Apply Mica when available; report whether it took effect. The frontend
/// paints an opaque background when it didn't.
fn apply_backdrop(app: &AppHandle) -> bool {
    use tauri::window::{Effect, EffectsBuilder};
    let Some(window) = app.get_webview_window("main") else {
        return false;
    };
    if !mica_available() {
        return false;
    }
    window
        .set_effects(EffectsBuilder::new().effect(Effect::Mica).build())
        .is_ok()
}

#[tauri::command]
fn open_configurator() -> CmdResult<()> {
    eapo::open_device_selector().map_err(err_str)
}

fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn toggle_master_from_tray(app: &AppHandle) {
    let engine = app.state::<Engine>();
    let enabled = !engine.master_enabled();
    let _ = set_master(app.clone(), engine, enabled);
    let _ = app.emit("status-changed", ());
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main_window(app);
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--minimized"]),
        ))
        .setup(|app| {
            let mica = apply_backdrop(app.handle());
            app.manage(BackdropState(mica));

            let engine = Engine::open(app.path().app_data_dir()?);
            let master_enabled = engine.master_enabled();
            app.manage(engine);

            // Tray
            let open_item = MenuItem::with_id(app, "open", "Open Impulse", true, None::<&str>)?;
            let toggle_item = CheckMenuItem::with_id(
                app,
                "toggle",
                "EQ enabled",
                true,
                master_enabled,
                None::<&str>,
            )?;
            let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let separator = PredefinedMenuItem::separator(app)?;
            let menu = Menu::with_items(app, &[&open_item, &toggle_item, &separator, &quit_item])?;

            let mut tray = TrayIconBuilder::with_id("main")
                .menu(&menu)
                .show_menu_on_left_click(true)
                .tooltip("Impulse")
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "open" => show_main_window(app),
                    "toggle" => toggle_master_from_tray(app),
                    "quit" => app.exit(0),
                    _ => {}
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;
            app.manage(TrayHandles {
                toggle: toggle_item,
            });

            // Start hidden when launched with --minimized (autostart).
            if std::env::args().any(|a| a == "--minimized") {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.hide();
                }
            }

            // Self-heal on startup: if the EAPO config was wiped (updates,
            // manual resets), restore profile files, the Include line, and
            // the managed config from persisted state.
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                handle.state::<Engine>().self_heal().await;
                let _ = handle.emit("status-changed", ());
            });

            Ok(())
        })
        .on_window_event(|window, event| {
            // Close button minimizes to tray instead of quitting.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_status,
            get_index,
            apply_profile,
            apply_custom_ir,
            clear_profile,
            set_master,
            set_headroom,
            set_bass_shelf,
            set_compensate_shelf,
            get_curve,
            set_autostart,
            setup_eapo_include,
            keep_other_eq,
            turn_off_other_eq,
            turn_on_other_eq,
            open_configurator,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
