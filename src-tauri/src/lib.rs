mod config_txt;
mod devices;
mod eapo;

use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::Serialize;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, WindowEvent};
use tauri_plugin_autostart::ManagerExt as _;

use impulse_core::autoeq;
use impulse_core::curves::{self, CurveData};
use impulse_core::profiles::{self, CURVES_FILE, CUSTOM_SOURCE};
use impulse_core::state::{self, AppState, AssignedProfile};

struct Shared {
    state: Mutex<AppState>,
}

struct TrayHandles {
    toggle: CheckMenuItem<tauri::Wry>,
}

/// Whether the Mica backdrop rendered (false = frontend paints solid).
struct BackdropState(bool);

#[derive(Serialize)]
struct DeviceView {
    #[serde(flatten)]
    device: devices::AudioDevice,
    apo_enabled: bool,
    assignment: Option<AssignedProfile>,
}

#[derive(Serialize)]
struct AppStatus {
    eapo: eapo::EapoStatus,
    /// The user chose to keep the other EQ in Equalizer APO as it is now.
    other_eq_kept: bool,
    devices: Vec<DeviceView>,
    /// Assignments for devices that are not currently connected.
    offline_assignments: Vec<OfflineAssignment>,
    master_enabled: bool,
    headroom_db: f32,
    compensate_shelf: bool,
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

#[derive(Serialize)]
struct OfflineAssignment {
    device_guid: String,
    device_name: String,
    assignment: AssignedProfile,
}

type CmdResult<T> = Result<T, String>;

fn err_str(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn app_data_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().app_data_dir().map_err(err_str)
}

/// Rebuild the managed EAPO config from current state + live device rates.
fn regenerate(app: &AppHandle) -> Result<(), String> {
    let eapo_status = eapo::detect();
    let Some(config_dir) = eapo_status.config_dir.as_deref() else {
        return Ok(()); // Nothing to write without an EAPO install.
    };

    let shared = app.state::<Shared>();
    let st = shared.state.lock().unwrap().clone();
    let devices = devices::list_render_devices().unwrap_or_default();

    let mut sections = Vec::new();
    for (guid, profile) in &st.assignments {
        let live = devices.iter().find(|d| d.guid.eq_ignore_ascii_case(guid));
        let key = profiles::sanitize_key(&profile.source, &profile.name);
        let profile_dir = eapo::profiles_dir(config_dir).join(&key);

        let ir_file = live.and_then(|d| profiles::ir_file(d.sample_rate));

        // Convolution or nothing: without an IR matching the device's mix
        // rate, the device gets no processing (the UI explains why).
        let Some(ir_file) = ir_file else {
            continue;
        };
        if !profile_dir.join(ir_file).is_file() {
            continue;
        }

        let mut lines = Vec::new();
        let preamp = st.pre_gain_db(profile);
        if preamp < 0.0 {
            lines.push(format!("Preamp: {:.1} dB", preamp));
        }
        lines.push(format!("Convolution: profiles\\{}\\{}", key, ir_file));
        // Bass shelf goes after the convolver — EAPO applies filters in
        // config order.
        if profile.bass_gain_db.abs() >= 0.05 {
            lines.push(format!(
                "Filter 1: ON LS Fc {:.0} Hz Gain {:.1} dB",
                profile.bass_fc, profile.bass_gain_db
            ));
        }

        let device_label = live
            .map(|d| d.name.clone())
            .or_else(|| st.device_names.get(guid).cloned())
            .unwrap_or_else(|| guid.clone());
        // Two alternatives (EAPO ORs on ';'): the endpoint GUID, plus the
        // device name reduced to bare words ("Speakers (Schiit USB Multibit)"
        // -> "speakers schiit usb multibit") since EAPO's device string has
        // no punctuation and patterns match per-word as substrings.
        let bare_guid = guid.trim_matches(|c| c == '{' || c == '}').to_lowercase();
        let name_words: String = device_label
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { ' ' })
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        let device_pattern = if name_words.is_empty() {
            bare_guid
        } else {
            format!("{}; {}", bare_guid, name_words)
        };
        sections.push(eapo::DeviceSection {
            device_pattern,
            comment: format!("{} -> {} ({})", device_label, profile.name, profile.source),
            lines,
        });
    }

    eapo::write_managed_config(config_dir, st.master_enabled, &sections).map_err(err_str)?;
    Ok(())
}

fn build_status(app: &AppHandle) -> Result<AppStatus, String> {
    let eapo_status = eapo::detect();
    let shared = app.state::<Shared>();
    let st = shared.state.lock().unwrap().clone();
    let devs = devices::list_render_devices().map_err(err_str)?;

    let device_views: Vec<DeviceView> = devs
        .iter()
        .map(|d| DeviceView {
            apo_enabled: eapo_status.installed && eapo::device_enabled(&d.guid),
            assignment: st.profile(&d.guid).cloned(),
            device: d.clone(),
        })
        .collect();

    let offline_assignments = st
        .assignments
        .iter()
        .filter(|(g, _)| !devs.iter().any(|d| d.guid.eq_ignore_ascii_case(g)))
        .map(|(g, p)| OfflineAssignment {
            device_guid: g.clone(),
            device_name: st.device_names.get(g).cloned().unwrap_or_else(|| g.clone()),
            assignment: p.clone(),
        })
        .collect();

    let autostart = app.autolaunch().is_enabled().unwrap_or(false);
    let (accent, accent_light, accent_dark) = system_accent();

    Ok(AppStatus {
        other_eq_kept: eapo_status
            .other_eq
            .as_ref()
            .is_some_and(|eq| eq.lines == st.kept_other_eq),
        eapo: eapo_status,
        devices: device_views,
        offline_assignments,
        master_enabled: st.master_enabled,
        headroom_db: st.headroom_db,
        compensate_shelf: st.compensate_shelf,
        autostart,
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
fn get_status(app: AppHandle) -> CmdResult<AppStatus> {
    // Opportunistically resync the managed config (device rates change, etc.).
    let _ = regenerate(&app);
    build_status(&app)
}

#[tauri::command]
async fn get_index(app: AppHandle, force: bool) -> CmdResult<autoeq::IndexCache> {
    let dir = app_data_dir(&app)?;
    autoeq::get_index(&dir, force).await.map_err(err_str)
}

#[tauri::command]
async fn apply_profile(
    app: AppHandle,
    device_guid: String,
    device_name: String,
    source: String,
    form: String,
    name: String,
    has_ir: bool,
) -> CmdResult<AppStatus> {
    let eapo_status = eapo::detect();
    let config_dir = eapo_status
        .config_dir
        .clone()
        .ok_or("Equalizer APO is not installed")?;

    // Download outside any lock.
    let files = autoeq::download_profile(&source, &form, &name)
        .await
        .map_err(err_str)?;

    let key = profiles::sanitize_key(&source, &name);
    let mut to_write: Vec<(String, Vec<u8>)> = files.irs.iter().cloned().collect();
    to_write.extend(files.extras.iter().cloned());
    eapo::install_profile_files(&config_dir, &key, &to_write).map_err(err_str)?;
    eapo::ensure_include(&config_dir).map_err(err_str)?;

    {
        let shared = app.state::<Shared>();
        let mut st = shared.state.lock().unwrap();
        st.assign(
            device_guid,
            device_name,
            source,
            form,
            name,
            // Kept for state-file compatibility; download_profile fails
            // without IRs, so an assignment always has them.
            has_ir || !files.irs.is_empty(),
        );
        state::save(&app_data_dir(&app)?, &st).map_err(err_str)?;
    }

    regenerate(&app)?;
    build_status(&app)
}

/// Pick a WAV impulse response and assign it to a device. Returns None when
/// the user cancels the picker.
#[tauri::command]
async fn apply_custom_ir(
    app: AppHandle,
    device_guid: String,
    device_name: String,
) -> CmdResult<Option<AppStatus>> {
    use tauri_plugin_dialog::DialogExt;

    let eapo_status = eapo::detect();
    let config_dir = eapo_status
        .config_dir
        .ok_or("Equalizer APO is not installed")?;
    let device_rate = devices::list_render_devices()
        .map_err(err_str)?
        .into_iter()
        .find(|d| d.guid.eq_ignore_ascii_case(&device_guid))
        .map(|d| d.sample_rate)
        .ok_or("Output device not found")?;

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

    let ir_rate = hound::WavReader::open(&path)
        .map_err(|e| format!("Could not read WAV: {}", e))?
        .spec()
        .sample_rate;
    if ir_rate != 44100 && ir_rate != 48000 {
        return Err(format!(
            "This IR is {} Hz — Equalizer APO's convolver needs 44100 or 48000 Hz",
            ir_rate
        ));
    }
    if ir_rate != device_rate {
        return Err(format!(
            "This IR is {} Hz but \"{}\" mixes at {} Hz. Set the device to {} Hz in Windows \
             sound settings, or use an IR at the device's rate.",
            ir_rate, device_name, device_rate, ir_rate
        ));
    }

    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("impulse")
        .to_string();
    let bytes = fs::read(&path).map_err(err_str)?;
    let key = profiles::sanitize_key(CUSTOM_SOURCE, &stem);
    let ir_name = format!("minphase_{}.wav", ir_rate);
    eapo::install_profile_files(&config_dir, &key, &[(ir_name, bytes)]).map_err(err_str)?;
    eapo::ensure_include(&config_dir).map_err(err_str)?;

    {
        let shared = app.state::<Shared>();
        let mut st = shared.state.lock().unwrap();
        st.assign(
            device_guid,
            device_name,
            CUSTOM_SOURCE.into(),
            CUSTOM_SOURCE.into(),
            stem,
            true,
        );
        state::save(&app_data_dir(&app)?, &st).map_err(err_str)?;
    }

    regenerate(&app)?;
    build_status(&app).map(Some)
}

#[tauri::command]
fn clear_profile(app: AppHandle, device_guid: String) -> CmdResult<AppStatus> {
    {
        let shared = app.state::<Shared>();
        let mut st = shared.state.lock().unwrap();
        st.clear(&device_guid);
        state::save(&app_data_dir(&app)?, &st).map_err(err_str)?;
    }
    regenerate(&app)?;
    build_status(&app)
}

#[tauri::command]
fn set_master(app: AppHandle, enabled: bool) -> CmdResult<AppStatus> {
    {
        let shared = app.state::<Shared>();
        let mut st = shared.state.lock().unwrap();
        st.master_enabled = enabled;
        state::save(&app_data_dir(&app)?, &st).map_err(err_str)?;
    }
    regenerate(&app)?;
    sync_tray(&app, enabled);
    build_status(&app)
}

/// Curves for the assigned profile: the realized correction (measured from
/// the actual convolver IR when in convolution mode), plus raw/smoothed
/// measurement and target from AutoEq's CSV (downloaded on demand).
#[tauri::command]
async fn get_curve(app: AppHandle, device_guid: String) -> CmdResult<CurveData> {
    let eapo_status = eapo::detect();
    let config_dir = eapo_status
        .config_dir
        .ok_or("Equalizer APO is not installed")?;
    let (key, source, form, name) = {
        let shared = app.state::<Shared>();
        let st = shared.state.lock().unwrap();
        let profile = st
            .profile(&device_guid)
            .ok_or("No profile assigned to this device")?;
        (
            profiles::sanitize_key(&profile.source, &profile.name),
            profile.source.clone(),
            profile.form.clone(),
            profile.name.clone(),
        )
    };
    let profile_dir = eapo::profiles_dir(&config_dir).join(&key);

    let csv_path = profile_dir.join(CURVES_FILE);
    if !csv_path.is_file() && source != CUSTOM_SOURCE {
        // Profile predates CSV support (or download failed at apply time).
        if let Ok(bytes) = autoeq::download_curves_csv(&source, &form, &name).await {
            let _ = fs::write(&csv_path, bytes);
        }
    }

    let mut data = fs::read_to_string(&csv_path)
        .map(|c| curves::parse_curves_csv(&c))
        .unwrap_or_default();

    // Realized correction: measured from the actual convolver IR. The CSV's
    // idealized equalization column is only used to level-align the measured
    // curve, never displayed itself.
    let csv_eq = std::mem::take(&mut data.eq);
    data.eq_source = "none".into();
    let rate = devices::list_render_devices()
        .ok()
        .and_then(|ds| {
            ds.into_iter()
                .find(|d| d.guid.eq_ignore_ascii_case(&device_guid))
        })
        .map(|d| d.sample_rate);
    let ir = rate.and_then(|r| profiles::ir_file(r).map(|name| (name, r)));
    if let Some((name, fs_rate)) = ir {
        let p = profile_dir.join(name);
        if p.is_file() {
            let measured = tauri::async_runtime::spawn_blocking(move || {
                curves::compute_ir_response(&p, fs_rate)
            })
            .await
            .map_err(err_str)?;
            match measured {
                Ok((points, peak)) => data.set_measured_eq(&csv_eq, points, peak),
                Err(e) => eprintln!("IR analysis failed: {}", e),
            }
        }
    }
    // eq may legitimately be empty (no IR at this device's mix rate); the
    // chart still shows the measurement curves from the CSV.
    if data.eq.is_empty() && data.raw.is_empty() {
        return Err("No curve data found for this profile".into());
    }
    Ok(data)
}

#[tauri::command]
fn set_bass_shelf(
    app: AppHandle,
    device_guid: String,
    gain_db: f32,
    fc: f32,
) -> CmdResult<AppStatus> {
    {
        let shared = app.state::<Shared>();
        let mut st = shared.state.lock().unwrap();
        if !st.set_bass_shelf(&device_guid, gain_db, fc) {
            return Err("No profile assigned to this device".into());
        }
        state::save(&app_data_dir(&app)?, &st).map_err(err_str)?;
    }
    regenerate(&app)?;
    build_status(&app)
}

#[tauri::command]
fn set_headroom(app: AppHandle, db: f32) -> CmdResult<AppStatus> {
    {
        let shared = app.state::<Shared>();
        let mut st = shared.state.lock().unwrap();
        st.set_headroom(db);
        state::save(&app_data_dir(&app)?, &st).map_err(err_str)?;
    }
    regenerate(&app)?;
    build_status(&app)
}

#[tauri::command]
fn set_compensate_shelf(app: AppHandle, enabled: bool) -> CmdResult<AppStatus> {
    {
        let shared = app.state::<Shared>();
        let mut st = shared.state.lock().unwrap();
        st.compensate_shelf = enabled;
        state::save(&app_data_dir(&app)?, &st).map_err(err_str)?;
    }
    regenerate(&app)?;
    build_status(&app)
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
fn setup_eapo_include(app: AppHandle) -> CmdResult<AppStatus> {
    let eapo_status = eapo::detect();
    let config_dir = eapo_status
        .config_dir
        .ok_or("Equalizer APO is not installed")?;
    eapo::ensure_include(&config_dir).map_err(err_str)?;
    regenerate(&app)?;
    build_status(&app)
}

/// Remember that the user wants to keep the other EQ with these lines.
fn save_kept_other_eq(app: &AppHandle, lines: Vec<String>) -> Result<(), String> {
    let shared = app.state::<Shared>();
    let mut st = shared.state.lock().unwrap();
    st.kept_other_eq = lines;
    state::save(&app_data_dir(app)?, &st).map_err(err_str)
}

#[tauri::command]
fn keep_other_eq(app: AppHandle, lines: Vec<String>) -> CmdResult<AppStatus> {
    save_kept_other_eq(&app, lines)?;
    build_status(&app)
}

/// Turn off the other EQ in Equalizer APO. `lines` is what the user was shown,
/// so that nothing else gets turned off.
#[tauri::command]
fn turn_off_other_eq(app: AppHandle, lines: Vec<String>) -> CmdResult<AppStatus> {
    let eapo_status = eapo::detect();
    let config_dir = eapo_status
        .config_dir
        .ok_or("Equalizer APO is not installed")?;
    if eapo_status.other_eq.is_none_or(|eq| eq.lines != lines) {
        return Err("Equalizer APO's setup has just changed, so nothing was turned off".into());
    }
    eapo::turn_off_other_eq(&config_dir).map_err(err_str)?;
    save_kept_other_eq(&app, Vec::new())?;
    build_status(&app)
}

#[tauri::command]
fn turn_on_other_eq(app: AppHandle) -> CmdResult<AppStatus> {
    let config_dir = eapo::detect()
        .config_dir
        .ok_or("Equalizer APO is not installed")?;
    eapo::turn_on_other_eq(&config_dir).map_err(err_str)?;
    // Turning it on is a choice to keep it.
    let lines = eapo::detect().other_eq.map(|eq| eq.lines);
    save_kept_other_eq(&app, lines.unwrap_or_default())?;
    build_status(&app)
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
    let status = eapo::detect();
    let install = PathBuf::from(status.install_dir.ok_or("Equalizer APO is not installed")?);
    // EAPO 1.4+ ships "DeviceSelector.exe"; older versions "Configurator.exe".
    let exe = ["DeviceSelector.exe", "Configurator.exe"]
        .iter()
        .map(|n| install.join(n))
        .find(|p| p.is_file())
        .ok_or_else(|| format!("Device Selector not found in {}", install.display()))?;
    std::process::Command::new(exe).spawn().map_err(err_str)?;
    Ok(())
}

async fn self_heal(app: AppHandle) {
    let eapo_status = eapo::detect();
    let Some(config_dir) = eapo_status.config_dir else {
        return;
    };
    let assignments: Vec<AssignedProfile> = {
        let shared = app.state::<Shared>();
        let st = shared.state.lock().unwrap();
        st.assignments.values().cloned().collect()
    };
    if assignments.is_empty() {
        // Nothing to restore; don't touch the user's EAPO config.
        let _ = regenerate(&app);
        return;
    }
    for profile in assignments {
        let key = profiles::sanitize_key(&profile.source, &profile.name);
        let dir = eapo::profiles_dir(&config_dir).join(&key);
        if profiles::has_ir(&dir) {
            continue;
        }
        if profile.source == CUSTOM_SOURCE {
            // User-supplied IRs cannot be re-downloaded.
            eprintln!(
                "self-heal: custom IR files for '{}' are missing and cannot be restored",
                profile.name
            );
            continue;
        }
        match autoeq::download_profile(&profile.source, &profile.form, &profile.name).await {
            Ok(files) => {
                let mut to_write: Vec<(String, Vec<u8>)> = files.irs;
                to_write.extend(files.extras);
                if let Err(e) = eapo::install_profile_files(&config_dir, &key, &to_write) {
                    eprintln!("self-heal: reinstall of {} failed: {}", key, e);
                }
            }
            Err(e) => eprintln!("self-heal: redownload of {} failed: {}", key, e),
        }
    }
    if let Err(e) = eapo::ensure_include(&config_dir) {
        eprintln!("self-heal: ensure_include failed: {}", e);
    }
    let _ = regenerate(&app);
    let _ = app.emit("status-changed", ());
}

fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn toggle_master_from_tray(app: &AppHandle) {
    let enabled = {
        let shared = app.state::<Shared>();
        let st = shared.state.lock().unwrap();
        st.master_enabled
    };
    let _ = set_master(app.clone(), !enabled);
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

            let data_dir = app.path().app_data_dir()?;
            let initial = state::load(&data_dir);
            let master_enabled = initial.master_enabled;
            app.manage(Shared {
                state: Mutex::new(initial),
            });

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
                self_heal(handle).await;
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
