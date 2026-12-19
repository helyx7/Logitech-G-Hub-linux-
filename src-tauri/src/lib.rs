//! OpenGHub — an open source, Linux-native reimplementation of Logitech G HUB.

pub mod animation;
pub mod apps;
pub mod artwork;
pub mod autostart;
pub mod commands;
pub mod community;
pub mod daemon;
pub mod demo;
pub mod depot;
pub mod firmware;
pub mod gamemode;
pub mod games;
pub mod ghub_settings;
pub mod keymap;
pub mod lightsync;
pub mod permissions;
pub mod remap;
pub mod sandbox;
pub mod scripting;
pub mod hidpp;
pub mod profiles;
pub mod state;
pub mod recorder;
pub mod text;
pub mod uinput;
pub mod wheel;

use std::time::Duration;

use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{Emitter, Manager, WindowEvent};

use commands::{BatteryEvent, EVENT_BATTERY};
use profiles::Store;
use state::DeviceManager;

/// Lower bound on the battery poll interval. HID++ round trips wake sleeping
/// wireless devices, so polling faster than this measurably costs battery.
const MIN_POLL_SECONDS: u64 = 15;

/// Set once the startup device scan (and the first profile apply) is done.
#[derive(Default)]
pub struct InitialScan(tokio::sync::Notify, std::sync::atomic::AtomicBool);

impl InitialScan {
    fn finish(&self) {
        self.1.store(true, std::sync::atomic::Ordering::Release);
        self.0.notify_waiters();
    }

    /// Returns once `finish` has run (at once if it already has).
    pub async fn wait(&self) {
        loop {
            let notified = self.0.notified();
            if self.1.load(std::sync::atomic::Ordering::Acquire) {
                return;
            }
            notified.await;
        }
    }
}

/// Calls `InitialScan::finish` when dropped.
struct InitialScanDone(tauri::AppHandle);

impl Drop for InitialScanDone {
    fn drop(&mut self) {
        self.0.state::<InitialScan>().finish();
    }
}

/// `openghub --daemon`: the device layer alone, until SIGTERM.
pub fn run_daemon() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    if let Err(e) = daemon::run() {
        log::error!("{e}");
        std::process::exit(1);
    }
}

/// Stops everything that drives the devices and hands them over: to the
/// daemon when one runs, otherwise back to their own onboard profile. Runs
/// once, whichever of the tray, the event loop or a signal gets here first.
fn shut_down(app: &tauri::AppHandle) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        app.state::<std::sync::Arc<scripting::Scripting>>().stop();
        app.state::<std::sync::Arc<lightsync::LightSync>>().stop_all();
        app.state::<gamemode::GameMode>().disable_all();
        let manager = app.state::<DeviceManager>();
        flush_onboard(&manager, &app.state::<Store>().get());
        // The daemon waits for this process to end before it opens anything.
        if daemon::request("RESUME") {
            manager.close_handles();
        } else {
            manager.release_devices();
        }
        app.state::<std::sync::Arc<remap::Injector>>().release_all();
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    appimage_webkit_workarounds();
    // Held until the process ends; keeps the daemon off the devices.
    let _lock = daemon::lock_app();

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(DeviceManager::new())
        .manage(InitialScan::default())
        .manage(Store::load())
        .manage(std::sync::Arc::new(apps::AppDatabase::new()))
        .manage(games::Library::default())
        .manage(std::sync::Arc::new(remap::Injector::new()))
        .manage(recorder::Recorder::default())
        .manage(animation::Animator::default())
        .manage(gamemode::GameMode::default())
        .manage(std::sync::Arc::new(lightsync::LightSync::new()))
        .manage(std::sync::Arc::new(scripting::Scripting::new()))
        .setup(|app| {
            let handle = app.handle().clone();
            let on_signal = handle.clone();
            daemon::on_termination(move || {
                shut_down(&on_signal);
                on_signal.exit(0);
            });
            app.manage(ScriptHost(spawn_script_host(handle.clone())));

            build_tray(app)?;
            // "Start minimised to tray", and always when launched by the
            // autostart entry: the window exists but stays hidden. Said out
            // loud in the log, because an invisible window looks like a crash.
            let by_autostart = autostart::started_minimized();
            if by_autostart || app.state::<Store>().get().settings.start_minimised {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.hide();
                }
                log::info!(
                    "starting minimised to the tray ({}); click the tray icon to open the window",
                    if by_autostart { "--minimized" } else { "Settings → Start minimised to tray" }
                );
            }
            // Initial scan so the dashboard has data before the first IPC call.
            // It runs off the main thread so the window (or the tray) shows
            // without waiting on HID I/O; `get_connected_devices(false)` waits
            // for it. The background loops start after the profiles are
            // applied, in the same order as before.
            tauri::async_runtime::spawn_blocking(move || {
                // Opens the gate even if the scan panics, so the UI never hangs on it.
                let done = InitialScanDone(handle.clone());
                daemon::pause();
                let payload = commands::rescan_blocking(&handle);
                log::info!("found {} device(s) (demo: {})", payload.devices.len(), payload.demo);
                spawn_artwork_fetch(handle.clone(), payload.devices);
                drop(done);
                lightsync::spawn(handle.clone());
                spawn_button_pump(handle.clone());
                spawn_device_watch(handle.clone());
                spawn_wheel_telemetry(handle.clone());
                spawn_battery_poller(handle.clone());
                spawn_application_watcher(handle);
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing the window hides to tray; quitting happens from the tray menu.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::frontend_log,
            commands::set_per_key_lighting,
            commands::set_game_mode,
            commands::set_profile_lock,
            commands::reapply_lighting,
            commands::get_onboard_slots,
            commands::set_onboard_slot_enabled,
            commands::write_profile_to_slot,
            commands::get_connected_devices,
            commands::get_cached_devices,
            commands::get_reprog_controls,
            commands::get_device_hosts,
            commands::switch_device_host,
            commands::sync_device_onboard,
            commands::get_daemon_status,
            commands::set_daemon_service,
            commands::get_udev_rule_status,
            commands::install_udev_rule,
            commands::get_autostart,
            commands::set_autostart,
            commands::check_firmware,
            commands::refresh_firmware_catalog,
            commands::update_firmware,
            commands::get_device_state,
            commands::get_device_features,
            commands::set_device_dpi,
            commands::set_polling_rate,
            commands::set_device_lighting,
            commands::get_lighting_zones,
            commands::get_applications,
            commands::get_application_commands,
            commands::get_application_database_info,
            commands::refresh_application_database,
            commands::get_active_application,
            commands::bind_profile_application,
            commands::set_profile_disabled,
            commands::get_community_index,
            commands::preview_community_profile,
            commands::import_community_profile,
            commands::export_profile,
            commands::apply_assignments,
            commands::set_profile_script,
            commands::get_script_log,
            commands::clear_script_log,
            commands::get_script_status,
            commands::import_ghub_settings,
            commands::get_device_settings,
            commands::set_device_settings,
            commands::set_onboard_mode,
            commands::set_zone_software_effect,
            commands::get_lightsync_status,
            commands::get_wheel_state,
            commands::get_wheel_settings,
            commands::set_wheel_settings,
            commands::set_wheel_leds,
            commands::calibrate_wheel_center,
            commands::reset_wheel_center,
            commands::set_wheel_driver,
            commands::get_games,
            commands::launch_game,
            commands::add_manual_game,
            commands::remove_manual_game,
            commands::write_text_file,
            commands::read_text_file,
            commands::backup_onboard_memory,
            commands::get_onboard_profiles,
            commands::apply_onboard_macros,
            commands::restore_onboard_memory,
            commands::import_ghub_program_data,
            commands::fetch_device_artwork,
            commands::get_ghub_cache_info,
            commands::get_artwork_layout,
            commands::get_artwork,
            commands::get_artwork_dir,
            commands::read_batteries,
            commands::set_demo_mode,
            commands::get_config,
            commands::save_config,
            commands::set_active_profile,
            commands::create_profile,
            commands::delete_profile,
            commands::rename_profile,
            commands::duplicate_profile,
            commands::save_device_profile,
            commands::get_device_profile,
            commands::save_settings,
            commands::get_config_path,
            commands::window_minimize,
            commands::window_toggle_maximize,
            commands::window_close,
        ])
        .build(tauri::generate_context!())
        .expect("error while building OpenGHub")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                shut_down(app);
            }
        });
}

/// The AppImage carries its own WebKitGTK built on an older distribution,
/// which does not always agree with the host's Mesa: its DMA-BUF renderer
/// then fails and the window stays black. Disable it for AppImage runs.
/// (The bundled `libwayland-*`, the other half of that mismatch, is stripped
/// from the image at build time — see `.github/workflows/release.yml`.)
fn appimage_webkit_workarounds() {
    if std::env::var_os("APPIMAGE").is_none() {
        return;
    }
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
}

/// Emitted with a route when a tray menu entry is chosen; the layout navigates.
pub const EVENT_NAVIGATE: &str = "navigate";

/// The tray icon with G HUB's menu: a block per connected device (name, then
/// connection and battery), the four sections, and Close.
fn build_tray(app: &tauri::App) -> tauri::Result<()> {
    let menu = tray_menu(app.handle())?;
    // A light variant of the logo: the app icon's black disc would vanish
    // on the dark panels most desktops use.
    let tray_icon = tauri::image::Image::from_bytes(include_bytes!("../icons/tray/app.png"))
        .ok()
        .or_else(|| app.default_window_icon().cloned())
        .ok_or_else(|| tauri::Error::AssetNotFound("tray icon".into()))?;
    TrayIconBuilder::with_id("main")
        .icon(tray_icon)
        .tooltip("OpenGHub")
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| {
            let id = event.id.as_ref();
            if let Some(route) = id.strip_prefix("nav:") {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.show();
                    let _ = w.unminimize();
                    let _ = w.set_focus();
                }
                let _ = app.emit(EVENT_NAVIGATE, route.to_string());
            } else if id == "quit" {
                // Give the devices back before going: identity remapping,
                // spy off, onboard mode, released keys.
                shut_down(app);
                app.exit(0)
            }
        })
        .build(app)?;
    Ok(())
}

/// Rebuilds the tray menu from the current device snapshots — after a rescan
/// and after every battery reading, so the header stays truthful.
pub fn refresh_tray_menu(app: &tauri::AppHandle) {
    if let Some(tray) = app.tray_by_id("main") {
        match tray_menu(app) {
            Ok(menu) => {
                if let Err(e) = tray.set_menu(Some(menu)) {
                    log::debug!("tray menu not updated: {e}");
                }
            }
            Err(e) => log::debug!("tray menu not built: {e}"),
        }
    }
}

fn tray_menu(app: &tauri::AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    use tauri::image::Image;
    use tauri::menu::{IconMenuItem, PredefinedMenuItem};

    let icon = |png: &'static [u8]| Image::from_bytes(png).ok();
    let menu = Menu::new(app)?;

    // One block per device, as G HUB lists them: the name in its own row,
    // then the connection and the battery. Both rows are inert.
    let manager = app.state::<DeviceManager>();
    let mut any = false;
    for snap in manager.snapshots() {
        if snap.demo || !snap.online || matches!(snap.kind, hidpp::registry::DeviceKind::Receiver) {
            continue;
        }
        any = true;
        menu.append(&MenuItem::with_id(app, format!("dev:{}", snap.id), &snap.name, false, None::<&str>)?)?;
        let (conn_icon, conn_label) = match snap.connection {
            state::Connection::Wired => (icon(include_bytes!("../icons/tray/usb.png")), "WIRED"),
            state::Connection::Bluetooth => (icon(include_bytes!("../icons/tray/bluetooth.png")), "BLUETOOTH"),
            state::Connection::Wireless | state::Connection::Receiver => (icon(include_bytes!("../icons/tray/wireless.png")), "LIGHTSPEED"),
        };
        let mut line = conn_label.to_string();
        if let Some(b) = &snap.battery {
            let charging = matches!(
                b.status,
                hidpp::features::ChargeStatus::Charging | hidpp::features::ChargeStatus::SlowCharging | hidpp::features::ChargeStatus::ChargingFull
            );
            line = format!("{line}     {}{}%", if charging { "⚡ " } else { "" }, b.percentage);
        }
        menu.append(&IconMenuItem::with_id(app, format!("status:{}", snap.id), &line, false, conn_icon, None::<&str>)?)?;
        menu.append(&PredefinedMenuItem::separator(app)?)?;
    }
    if !any {
        menu.append(&MenuItem::with_id(app, "dev:none", "No devices connected", false, None::<&str>)?)?;
        menu.append(&PredefinedMenuItem::separator(app)?)?;
    }

    for (route, label, png) in [
        ("/", "Devices", &include_bytes!("../icons/tray/devices.png")[..]),
        ("/games", "Games", &include_bytes!("../icons/tray/games.png")[..]),
        ("/community", "Community", &include_bytes!("../icons/tray/community.png")[..]),
        ("/profiles", "Profiles", &include_bytes!("../icons/tray/profiles.png")[..]),
    ] {
        menu.append(&IconMenuItem::with_id(app, format!("nav:{route}"), label, true, icon(png), None::<&str>)?)?;
    }
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&MenuItem::with_id(app, "quit", "Close OpenGHub", true, None::<&str>)?)?;
    Ok(menu)
}

/// Emitted after artwork was fetched for a device, so the UI rescans.
pub const EVENT_ARTWORK_CHANGED: &str = "artwork-changed";

/// Fetches renders for any connected device that has none — what G HUB does the
/// first time it sees a device. Uses the G HUB depot when a depository has been
/// imported, and otherwise (or when that fails) the product render from
/// Logitech's website. Never retries a product id that already failed this session.
pub fn spawn_artwork_fetch(app: tauri::AppHandle, devices: Vec<state::DeviceSnapshot>) {
    use std::collections::HashSet;
    use std::sync::{Mutex, OnceLock};
    static TRIED: OnceLock<Mutex<HashSet<u16>>> = OnceLock::new();

    tauri::async_runtime::spawn_blocking(move || {
        if !app.state::<Store>().with(|c| c.settings.auto_fetch_artwork) {
            return;
        }
        let have_depot = depot::load_cache().is_ok();
        let have = artwork::scan();
        let tried = TRIED.get_or_init(|| Mutex::new(HashSet::new()));
        let mut fetched_any = false;

        for device in devices.iter().filter(|d| d.online && !d.demo) {
            let mut ids = device.model_ids.clone();
            ids.push(device.product_id);
            if ids.iter().any(|id| have.contains_key(&artwork::key(*id))) {
                continue;
            }
            {
                let mut t = tried.lock().unwrap_or_else(|e| e.into_inner());
                if ids.iter().any(|id| t.contains(id)) {
                    continue;
                }
                t.extend(ids.iter().copied());
            }
            if have_depot {
                match depot::fetch_for_product_ids(&ids) {
                    Ok(d) => {
                        log::info!("fetched artwork for {}", d.display_name);
                        fetched_any = true;
                        continue;
                    }
                    Err(e) => log::warn!("depot artwork for {} not fetched: {e}", device.name),
                }
            }
            match artwork::fetch_from_web(&ids) {
                Ok(Some(pid)) => {
                    log::info!("fetched web render {:04x} for {}", pid, device.name);
                    fetched_any = true;
                }
                Ok(None) => log::info!("no known render for {}", device.name),
                Err(e) => log::warn!("web render for {} not fetched: {e}", device.name),
            }
        }
        if fetched_any {
            let _ = app.emit(EVENT_ARTWORK_CHANGED, ());
        }
    });
}

/// Loads Logitech's application database, then watches for a bound game
/// starting or stopping and switches the active profile to match — G HUB's
/// per-game profiles. Detection reads `/proc`, so it costs a few milliseconds
/// every couple of seconds and works under any compositor.
fn spawn_application_watcher(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        let db = app.state::<std::sync::Arc<apps::AppDatabase>>().inner().clone();
        let loaded = tauri::async_runtime::spawn_blocking({
            let db = db.clone();
            move || db.load()
        })
        .await;
        match loaded {
            Ok(Ok(info)) => log::info!(
                "application database {} ({} apps)",
                info.version,
                info.application_count
            ),
            Ok(Err(e)) => log::warn!("application database unavailable: {e}"),
            Err(e) => log::warn!("application database task failed: {e}"),
        }

        // `None` until the first check, so a game profile left active from
        // before (no game running now) is switched back on start as well.
        let mut last: Option<Option<String>> = None;
        // Per-PID memory of what /proc said, so each tick only reads new processes.
        let mut cache = apps::ProcessCache::default();
        loop {
            tokio::time::sleep(Duration::from_secs(3)).await;
            // Walking /proc is blocking file I/O: keep it off the async workers.
            let mut c = std::mem::take(&mut cache);
            let db2 = db.clone();
            let current = match tauri::async_runtime::spawn_blocking(move || {
                let r = db2.detect_running_cached(&mut c);
                (r, c)
            })
            .await
            {
                Ok((r, c)) => {
                    cache = c;
                    r
                }
                Err(e) => {
                    log::warn!("game detection task failed: {e}");
                    continue;
                }
            };
            if last.as_ref() == Some(&current) {
                continue;
            }
            last = Some(current.clone());
            let _ = app.emit(commands::EVENT_ACTIVE_APPLICATION, &current);

            // Switch profiles to match, if the user has that on. Read in
            // place (no config clone); only the chosen id and name come out.
            let store = app.state::<Store>();
            let switch_to = store.with(|cfg| {
                if !cfg.settings.auto_switch_profiles {
                    return None;
                }
                let persistent = cfg.settings.persistent_profile.as_str();
                let target = match &current {
                    Some(id) => cfg
                        .settings
                        .active_profile_per_app
                        .get(id)
                        .and_then(|pid| cfg.profiles.iter().find(|p| &p.id == pid && !p.disabled))
                        .or_else(|| cfg.profiles.iter().find(|p| !p.disabled && p.application_id.as_deref() == Some(id)))
                        // A disabled game behaves as if it were not running.
                        .or_else(|| cfg.profiles.iter().find(|p| p.id == persistent)),
                    None => cfg.profiles.iter().find(|p| p.id == persistent),
                };
                target.filter(|p| p.id != cfg.active_profile).map(|p| (p.id.clone(), p.name.clone()))
            });
            if let Some((id, name)) = switch_to {
                log::info!("switching to profile '{name}'");
                let _ = store.update(|c| c.active_profile = id);
                let _ = app.emit(commands::EVENT_CONFIG_CHANGED, store.get());
                apply_all_profiles(&app);
            }
        }
    });
}

/// Pushes the active profile's wheel settings to every connected wheel and
/// starts the force-feedback driver when it is enabled. Called after every
/// rescan and profile switch, so a wheel always runs what the profile says.
pub fn apply_wheel_profiles(app: &tauri::AppHandle) {
    let manager = app.state::<DeviceManager>();
    let store = app.state::<Store>();
    let cfg = store.get();
    for id in manager.wheel_ids() {
        let settings = cfg
            .profiles
            .iter()
            .find(|p| p.id == cfg.active_profile)
            .and_then(|p| p.devices.get(&id))
            .and_then(|d| d.wheel.clone())
            .unwrap_or_default();
        if let Err(e) = manager.apply_wheel_settings(&id, &settings) {
            log::warn!("wheel {id}: settings not applied: {e}");
        }
        let was_running = manager.snapshot(&id).and_then(|s| s.wheel).map(|w| w.driver_running).unwrap_or(false);
        match manager.set_wheel_driver(&id, cfg.settings.wheel_driver) {
            Ok(true) if !was_running => log::info!("wheel {id}: force-feedback driver running"),
            Ok(_) => {}
            Err(e) => log::warn!("wheel {id}: force-feedback driver not started: {e}"),
        }
    }
}

/// The settings of one device, with its model's defaults filled in.
pub fn device_settings(cfg: &profiles::Config, snap: &state::DeviceSnapshot) -> profiles::DeviceSettings {
    let ids: Vec<u16> = snap.model_ids.iter().copied().chain([snap.product_id]).collect();
    cfg.settings.device_settings.get(&snap.id).cloned().unwrap_or_default().with_model_defaults(&ids)
}

/// The active profile's part for one device.
fn active_device_profile<'a>(cfg: &'a profiles::Config, id: &str) -> Option<&'a profiles::DeviceProfile> {
    cfg.profiles.iter().find(|p| p.id == cfg.active_profile)?.devices.get(id)
}

/// The connected devices a write should go to; `only` limits it to one.
fn targets(manager: &DeviceManager, only: Option<&str>) -> Vec<state::DeviceSnapshot> {
    let mut list = manager.snapshots();
    list.retain(|s| !s.demo && s.online && only.map_or(true, |o| o == s.id));
    list
}

/// Pushes the active profile to the hardware, apart from what needs the app:
/// lighting, wheels, scripts and Game Mode. `only` limits it to one device.
pub fn apply_hardware(manager: &DeviceManager, cfg: &profiles::Config, only: Option<&str>) {
    write_onboard_modes(manager, cfg, only);
    write_device_settings(manager, cfg, only);
    write_sensitivity(manager, cfg, only);
    write_assignments(manager, cfg, only);
}

pub fn apply_device_settings(app: &tauri::AppHandle, only: Option<&str>) {
    write_device_settings(&app.state::<DeviceManager>(), &app.state::<Store>().get(), only);
}

/// Writes each device's own settings: the MX features, and the power timeouts
/// into the onboard profile.
fn write_device_settings(manager: &DeviceManager, cfg: &profiles::Config, only: Option<&str>) {
    for snap in targets(manager, only) {
        manager.apply_extended_settings(&snap.id, &device_settings(cfg, &snap));
        if !snap.capabilities.onboard_memory {
            continue;
        }
        let Some(ds) = cfg.settings.device_settings.get(&snap.id) else { continue };
        if let Err(e) = manager.write_onboard_power(&snap.id, ds.inactivity_lighting_min, ds.auto_sleep_min) {
            log::warn!("{}: power settings not written: {e}", snap.name);
        }
    }
}

/// DPI and report rate of host-driven devices, which lose both when they
/// power off. In onboard mode the profile in the device has them.
fn write_sensitivity(manager: &DeviceManager, cfg: &profiles::Config, only: Option<&str>) {
    for snap in targets(manager, only) {
        if snap.onboard_mode == Some(true) {
            continue;
        }
        let Some(dp) = active_device_profile(cfg, &snap.id) else { continue };
        let stage = dp.dpi_stages.get(dp.active_stage).or(dp.dpi_stages.last()).copied();
        if let (Some(dpi), Some(now)) = (stage, &snap.dpi) {
            if now.current != dpi {
                if let Err(e) = manager.set_dpi(&snap.id, dpi) {
                    log::warn!("{}: DPI not set: {e}", snap.name);
                }
            }
        }
        if let (Some(hz), Some(now)) = (dp.report_rate_hz, &snap.report_rate) {
            if now.current_hz != hz {
                if let Err(e) = manager.set_report_rate(&snap.id, hz) {
                    log::warn!("{}: report rate not set: {e}", snap.name);
                }
            }
        }
    }
}

/// Pushes the active profile's button assignments to every connected device.
pub fn apply_assignment_profiles(app: &tauri::AppHandle) {
    write_assignments(&app.state::<DeviceManager>(), &app.state::<Store>().get(), None);
}

/// A device's assignments and macros in the active profile, with the
/// left-handed layout worked in.
fn device_assignments(cfg: &profiles::Config, id: &str) -> (Vec<profiles::Assignment>, Vec<profiles::MacroDef>) {
    let dp = active_device_profile(cfg, id);
    let mut assignments = dp.map(|d| d.assignments.clone()).unwrap_or_default();
    // Left-handed layout: swap the two clicks unless the profile says otherwise.
    if cfg.settings.device_settings.get(id).map(|d| d.left_handed).unwrap_or(false) {
        for (control, value, label) in [("button-1", "mouse-right", "Secondary Click"), ("button-2", "mouse-left", "Primary Click")] {
            if !assignments.iter().any(|a| a.control == control) {
                assignments.push(profiles::Assignment {
                    control: control.into(),
                    category: "action".into(),
                    label: label.into(),
                    value: value.into(),
                });
            }
        }
    }
    (assignments, dp.map(|d| d.macros.clone()).unwrap_or_default())
}

fn write_assignments(manager: &DeviceManager, cfg: &profiles::Config, only: Option<&str>) {
    let script = cfg.profiles.iter().find(|p| p.id == cfg.active_profile).and_then(|p| p.script.as_deref());
    let script_active = script.is_some_and(|s| !s.trim().is_empty());
    for snap in targets(manager, only) {
        let (assignments, macros) = device_assignments(cfg, &snap.id);
        match manager.apply_assignments(&snap.id, &assignments, &macros, script_active) {
            Ok(r) if r.software || r.onboard => log::info!(
                "{}: {} assignment(s) applied (software: {}, onboard: {})",
                snap.name,
                assignments.len(),
                r.software,
                r.onboard
            ),
            Ok(_) => {}
            Err(e) => log::debug!("{}: assignments not applied: {e}", snap.name),
        }
    }
}

/// Polls every device with software-mode assignments for button edges and
/// performs the assigned actions. 4 ms keeps click-to-key latency invisible.
fn spawn_button_pump(app: tauri::AppHandle) {
    std::thread::Builder::new()
        .name("button-pump".into())
        .spawn(move || loop {
            // Parked while no device has software-mode assignments.
            app.state::<DeviceManager>().wait_for_plans();
            std::thread::sleep(Duration::from_millis(4));
            // A panic here would silently kill every assignment; keep pumping.
            let tick = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let events = app.state::<DeviceManager>().pump_button_events();
                if events.is_empty() {
                    return;
                }
                let scripting = app.state::<std::sync::Arc<scripting::Scripting>>();
                for ev in events {
                    // MR recording takes the MR key and the G-key it targets.
                    if ev.cid.is_none() && record_edge(&app, &ev) {
                        continue;
                    }
                    if !ev.wheel && ev.cid.is_none() {
                        scripting.mouse_button(ev.button, ev.pressed);
                    }
                    if ev.action.is_some() {
                        perform(&app, ev);
                    }
                }
            }));
            if tick.is_err() {
                log::error!("button pump tick panicked; continuing");
                std::thread::sleep(Duration::from_millis(250));
            }
        })
        .expect("button pump thread");
}

/// Feeds MR and G-key edges to the recorder; true when it used the edge.
fn record_edge(app: &tauri::AppHandle, ev: &state::ButtonEvent) -> bool {
    use recorder::Outcome;
    let manager = app.state::<DeviceManager>();
    let Some(snap) = manager.snapshot(&ev.device_id) else { return false };
    if snap.kind != hidpp::registry::DeviceKind::Keyboard || ev.wheel {
        return false;
    }
    // evdev names the keyboard "Logitech G915 …"; the model token finds it.
    let token = snap.name.split_whitespace().next().unwrap_or(&snap.name).to_string();
    let rec = app.state::<recorder::Recorder>();
    let outcome = if ev.button == state::MR_BUTTON {
        if !ev.pressed {
            return true;
        }
        rec.mr_pressed(&ev.device_id)
    } else {
        rec.gkey(&ev.device_id, ev.button, ev.pressed, &token)
    };
    match outcome {
        Outcome::Ignored => ev.button == state::MR_BUTTON,
        Outcome::Consumed => true,
        Outcome::Armed => {
            manager.set_mr_led(&ev.device_id, true);
            log::info!("{}: MR — press a G-key to record onto", snap.name);
            true
        }
        Outcome::Cancelled => {
            manager.set_mr_led(&ev.device_id, false);
            log::info!("{}: MR recording cancelled", snap.name);
            true
        }
        Outcome::Finished { device, button, steps } => {
            manager.set_mr_led(&device, false);
            bind_recording(app, &device, button, steps);
            true
        }
    }
}

/// Saves an MR recording as a macro and binds it to the G-key, in the M-state
/// the keyboard is in, on the active profile.
fn bind_recording(app: &tauri::AppHandle, device: &str, button: u8, steps: Vec<hidpp::onboard::MacroStep>) {
    if steps.is_empty() {
        log::info!("{device}: MR recording was empty, nothing bound");
        return;
    }
    let manager = app.state::<DeviceManager>();
    let m = manager.m_state(device);
    let control = if m > 1 { format!("button-{}:m{m}", button + 1) } else { format!("button-{}", button + 1) };
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let id = format!("m{stamp}");
    let name = format!("MR G{} (M{m})", button + 1);
    let Ok(mut def) = serde_json::from_value::<profiles::MacroDef>(serde_json::json!({ "id": id, "name": name, "steps": [] })) else {
        return;
    };
    def.steps = steps;
    def.kind = Some("noRepeat".into());
    let store = app.state::<Store>();
    let dev = device.to_string();
    let result = store.update(move |cfg| {
        let active = cfg.active_profile.clone();
        if let Some(p) = cfg.profiles.iter_mut().find(|p| p.id == active) {
            let dp = p.devices.entry(dev.clone()).or_default();
            dp.macros.push(def);
            dp.assignments.retain(|a| a.control != control);
            dp.assignments.push(profiles::Assignment { control, category: "macro".into(), label: name, value: id });
        }
        cfg.propagate_locks(&dev, &active);
    });
    if let Err(e) = result {
        log::warn!("MR recording not saved: {e}");
        return;
    }
    log::info!("{device}: MR recording bound to G{} (M{m})", button + 1);
    apply_assignment_profiles(app);
    let _ = app.emit(commands::EVENT_CONFIG_CHANGED, store.get());
}

/// Watches for devices that arrive, leave, or wake up with their settings
/// gone, and keeps the ones that want it awake.
fn spawn_device_watch(app: tauri::AppHandle) {
    std::thread::Builder::new()
        .name("device-watch".into())
        .spawn(move || {
            let (mut nodes, mut last_look) = (daemon::hidraw_nodes(), std::time::Instant::now());
            loop {
                std::thread::sleep(Duration::from_secs(1));
                let tick = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let manager = app.state::<DeviceManager>();
                    let now = daemon::hidraw_nodes();
                    if nodes != now || last_look.elapsed() >= daemon::ARRIVAL_INTERVAL {
                        nodes = now;
                        last_look = std::time::Instant::now();
                        if manager.devices_changed() {
                            commands::rescan_blocking(&app);
                        }
                    }
                    for id in manager.poll_watch() {
                        log::info!("{id}: back, applying its settings");
                        let _ = manager.refresh_device(&id);
                        let cfg = app.state::<Store>().get();
                        apply_hardware(&manager, &cfg, Some(&id));
                        write_profile_lighting(&app, &id, None);
                        if let Some(snap) = manager.snapshot(&id) {
                            let _ = app.emit(commands::EVENT_DEVICE_UPDATED, snap);
                        }
                    }
                    let cfg = app.state::<Store>().get();
                    manager.keep_alive_tick(|snap| device_settings(&cfg, snap).keep_alive_min.unwrap_or(0));
                }));
                if tick.is_err() {
                    log::error!("device watch tick panicked; continuing");
                }
            }
        })
        .expect("device watch thread");
}

/// Names the button behind an event, so a looping macro can be stopped by it.
pub fn macro_key(ev: &state::ButtonEvent) -> String {
    match ev.cid {
        Some(cid) => format!("{}:{}", ev.device_id, hidpp::features::cid_control_id(cid)),
        None => format!("{}:{}", ev.device_id, ev.button),
    }
}

/// Runs one assignment edge. Keys are held for as long as the button is.
fn perform(app: &tauri::AppHandle, ev: state::ButtonEvent) {
    let Some(action) = ev.action.as_ref() else { return };
    let injector = app.state::<std::sync::Arc<remap::Injector>>().inner().clone();
    match injector.perform(&macro_key(&ev), action, ev.pressed) {
        Ok(true) => {}
        Ok(false) if matches!(action, remap::Action::ProfileNext) => {
            if ev.pressed {
                next_profile(app);
            }
        }
        Ok(false) => dpi_action(app, &ev.device_id, action, ev.pressed),
        Err(e) => log::warn!("assignment on {} failed: {e}", macro_key(&ev)),
    }
}

fn dpi_action(app: &tauri::AppHandle, device_id: &str, action: &remap::Action, pressed: bool) {
    let store = app.state::<Store>();
    let manager = app.state::<DeviceManager>();
    if change_dpi(&manager, &store, device_id, action, pressed) {
        let _ = app.emit(commands::EVENT_CONFIG_CHANGED, store.get());
    }
    if let Some(snap) = manager.snapshot(device_id) {
        let _ = app.emit(commands::EVENT_DEVICE_UPDATED, snap);
    }
}

/// DPI up / down / cycle / default / shift against the profile's stage list,
/// written to the device and saved back so the Sensitivity page follows.
/// True when the saved stage changed.
pub fn change_dpi(manager: &DeviceManager, store: &Store, device_id: &str, action: &remap::Action, pressed: bool) -> bool {
    use remap::Action;
    let cfg = store.get();
    let Some(profile) = cfg.profiles.iter().find(|p| p.id == cfg.active_profile) else { return false };
    let dp = profile.devices.get(device_id).cloned().unwrap_or_default();
    if dp.dpi_stages.is_empty() {
        return false;
    }
    let last = dp.dpi_stages.len() - 1;
    let current = dp.active_stage.min(last);

    // Shift is momentary: jump on press, come back on release, stage unchanged.
    if let Action::DpiShift = action {
        let shift = dp.shift_stage.unwrap_or(0).min(last);
        let target = if pressed { dp.dpi_stages[shift] } else { dp.dpi_stages[current] };
        if let Err(e) = manager.set_dpi(device_id, target) {
            log::warn!("dpi shift failed: {e}");
        }
        return false;
    }
    if !pressed {
        return false;
    }
    let next = match action {
        Action::DpiUp => (current + 1).min(last),
        Action::DpiDown => current.saturating_sub(1),
        Action::DpiCycle => (current + 1) % (last + 1),
        Action::DpiDefault => {
            let default = manager.snapshot(device_id).and_then(|s| s.dpi).map(|d| d.default).unwrap_or(dp.dpi_stages[0]);
            dp.dpi_stages.iter().enumerate().min_by_key(|(_, v)| v.abs_diff(default)).map(|(i, _)| i).unwrap_or(0)
        }
        _ => current,
    };
    if next == current && !matches!(action, Action::DpiDefault) {
        return false;
    }
    if let Err(e) = manager.set_dpi(device_id, dp.dpi_stages[next]) {
        log::warn!("dpi action failed: {e}");
        return false;
    }
    let saved = store.update(|c| {
        if let Some(d) = c.profiles.iter_mut().find(|p| p.id == profile.id).and_then(|p| p.devices.get_mut(device_id)) {
            d.active_stage = next;
        }
    });
    if let Err(e) = saved {
        log::warn!("dpi stage not saved: {e}");
    }
    true
}

/// Makes the next enabled profile the active one, as G HUB's "profile cycle"
/// does. False when there is no other.
pub fn select_next_profile(store: &Store) -> bool {
    let cfg = store.get();
    let enabled: Vec<&profiles::Profile> = cfg.profiles.iter().filter(|p| !p.disabled).collect();
    if enabled.len() < 2 {
        return false;
    }
    let pos = enabled.iter().position(|p| p.id == cfg.active_profile).unwrap_or(0);
    let next = enabled[(pos + 1) % enabled.len()].id.clone();
    if let Err(e) = store.update(|c| c.active_profile = next) {
        log::warn!("active profile not saved: {e}");
    }
    true
}

fn next_profile(app: &tauri::AppHandle) {
    let store = app.state::<Store>();
    if select_next_profile(&store) {
        let _ = app.emit(commands::EVENT_CONFIG_CHANGED, store.get());
        apply_all_profiles(app);
    }
}

/// Everything a profile switch or rescan has to push to the hardware.
pub fn apply_all_profiles(app: &tauri::AppHandle) {
    apply_wheel_profiles(app);
    apply_hardware(&app.state::<DeviceManager>(), &app.state::<Store>().get(), None);
    apply_game_modes(app);
    apply_lighting_profiles(app);
    apply_profile_script(app);
}

/// Game Mode on every keyboard that has it: the active profile's keys are
/// blocked while it is switched on (see `gamemode.rs`).
pub fn apply_game_modes(app: &tauri::AppHandle) {
    let manager = app.state::<DeviceManager>();
    let game_mode = app.state::<gamemode::GameMode>();
    let cfg = app.state::<Store>().get();
    let active = cfg.profiles.iter().find(|p| p.id == cfg.active_profile);
    for snap in manager.snapshots() {
        if snap.demo || snap.kind != hidpp::registry::DeviceKind::Keyboard {
            continue;
        }
        if !snap.online || !cfg.settings.game_mode_devices.contains(&snap.id) {
            game_mode.disable(&snap.id);
            continue;
        }
        let usages = active
            .and_then(|p| p.devices.get(&snap.id))
            .and_then(|d| d.game_mode_keys.clone())
            .unwrap_or_else(|| profiles::GAME_MODE_DEFAULT_KEYS.to_vec());
        // evdev names the keyboard "Logitech G915 …"; the model token finds it.
        let token = snap.name.split_whitespace().next().unwrap_or(&snap.name).to_string();
        let injector = app.state::<std::sync::Arc<remap::Injector>>().inner().clone();
        game_mode.enable(&snap.id, &token, gamemode::codes_for_usages(&usages), injector);
    }
}

/// The channel scripts use to reach the device layer.
pub struct ScriptHost(pub std::sync::mpsc::Sender<scripting::HostRequest>);

/// Runs the active profile's Lua script; stops the previous one when the
/// profile changed or has no script. Restarting the same profile's script is
/// left to `set_profile_script`, so a rescan does not re-run it.
pub fn apply_profile_script(app: &tauri::AppHandle) {
    let cfg = app.state::<Store>().get();
    let scripting = app.state::<std::sync::Arc<scripting::Scripting>>();
    let active = cfg.profiles.iter().find(|p| p.id == cfg.active_profile);
    let source = active.and_then(|p| p.script.as_deref()).filter(|s| !s.trim().is_empty());
    match (source, scripting.active_profile()) {
        (Some(_), Some(running)) if running == cfg.active_profile => {}
        (Some(src), _) => start_script(app, &cfg.active_profile, src),
        (None, Some(_)) => scripting.stop(),
        (None, None) => {}
    }
}

pub fn start_script(app: &tauri::AppHandle, profile_id: &str, source: &str) {
    let scripting = app.state::<std::sync::Arc<scripting::Scripting>>();
    let injector = app.state::<std::sync::Arc<remap::Injector>>().inner().clone();
    let host = app.state::<ScriptHost>().0.clone();
    scripting.start(profile_id, source, injector, host);
}

/// Serves what a script asks of the devices: DPI, backlight, macros. One
/// thread, so a chatty script cannot stall the pump or the UI.
fn spawn_script_host(app: tauri::AppHandle) -> std::sync::mpsc::Sender<scripting::HostRequest> {
    use scripting::HostRequest;
    let (tx, rx) = std::sync::mpsc::channel::<HostRequest>();
    std::thread::Builder::new()
        .name("script-host".into())
        .spawn(move || {
            for req in rx {
                match req {
                    HostRequest::SetDpiIndex(i) => script_set_dpi(&app, None, i),
                    HostRequest::SetDpiTable(table, i) => script_set_dpi(&app, Some(table), i),
                    HostRequest::SetBacklight(rgb) => {
                        let manager = app.state::<DeviceManager>();
                        for snap in manager.snapshots() {
                            if snap.demo || !snap.online || !snap.capabilities.lighting {
                                continue;
                            }
                            let zones = manager.lighting_zones(&snap.id).unwrap_or_default();
                            for z in zones {
                                let _ = manager.set_lighting(&snap.id, z.index, rgb, hidpp::features::LightEffect::Fixed, false);
                            }
                        }
                    }
                    HostRequest::PlayMacro(name) => {
                        let cfg = app.state::<Store>().get();
                        let steps = cfg
                            .profiles
                            .iter()
                            .find(|p| p.id == cfg.active_profile)
                            .and_then(|p| p.devices.values().flat_map(|d| d.macros.iter()).find(|m| m.name.eq_ignore_ascii_case(&name)))
                            .map(|m| m.steps.clone());
                        match steps {
                            Some(steps) => app.state::<std::sync::Arc<remap::Injector>>().inner().play_macro(steps),
                            None => log::warn!("script: no macro named {name:?} in the active profile"),
                        }
                    }
                }
            }
        })
        .expect("script host thread");
    tx
}

/// `SetMouseDPITableIndex` / `SetMouseDPITable` for every mouse in the
/// active profile; the Sensitivity page follows through the config event.
fn script_set_dpi(app: &tauri::AppHandle, table: Option<Vec<u16>>, index: usize) {
    let store = app.state::<Store>();
    let manager = app.state::<DeviceManager>();
    let cfg = store.get();
    let pid = cfg.active_profile.clone();
    let mut changed = false;
    for snap in manager.snapshots() {
        if snap.demo || !snap.online || !snap.capabilities.dpi {
            continue;
        }
        let mut dp = cfg.profiles.iter().find(|p| p.id == pid).and_then(|p| p.devices.get(&snap.id)).cloned().unwrap_or_default();
        if let Some(t) = &table {
            dp.dpi_stages = t.clone();
        }
        if dp.dpi_stages.is_empty() {
            continue;
        }
        let stage = index.min(dp.dpi_stages.len() - 1);
        match manager.set_dpi(&snap.id, dp.dpi_stages[stage]) {
            Ok(_) => {
                let id = snap.id.clone();
                let stages = dp.dpi_stages.clone();
                let _ = store.update(|c| {
                    if let Some(p) = c.profiles.iter_mut().find(|p| p.id == pid) {
                        let d = p.devices.entry(id).or_default();
                        d.dpi_stages = stages;
                        d.active_stage = stage;
                    }
                });
                changed = true;
                if let Some(s) = manager.snapshot(&snap.id) {
                    let _ = app.emit(commands::EVENT_DEVICE_UPDATED, s);
                }
            }
            Err(e) => log::warn!("script: dpi not set on {}: {e}", snap.name),
        }
    }
    if changed {
        let _ = app.emit(commands::EVENT_CONFIG_CHANGED, store.get());
    }
}

/// Puts the devices the user chose into on-board memory mode, with the active
/// profile written into them. Everything else stays host-driven.
fn write_onboard_modes(manager: &DeviceManager, cfg: &profiles::Config, only: Option<&str>) {
    for snap in targets(manager, only) {
        if !snap.capabilities.onboard_memory {
            continue;
        }
        let want = cfg.settings.onboard_mode_devices.contains(&snap.id);
        if want {
            if snap.onboard_mode != Some(true) {
                if let Err(e) = manager.set_onboard_mode(&snap.id, true) {
                    log::warn!("{}: onboard mode not set: {e}", snap.name);
                    continue;
                }
            }
            sync_if_changed(manager, cfg, &snap);
        } else if snap.onboard_mode == Some(true) {
            // Not chosen here (or chosen in G HUB on another OS): host mode
            // while we run, so assignments and scripts see the buttons. Quit
            // hands the device back to its onboard profile.
            if let Err(e) = manager.set_onboard_mode(&snap.id, false) {
                log::warn!("{}: host mode not set: {e}", snap.name);
            }
        }
    }
}

/// Identifies what `sync_onboard` would write for a device.
fn onboard_fingerprint(cfg: &profiles::Config, id: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    // Through `Value`, whose maps are sorted; a HashMap's order is not stable.
    let wanted = (active_device_profile(cfg, id), cfg.settings.device_settings.get(id));
    serde_json::to_value(wanted).map(|v| v.to_string()).unwrap_or_default().hash(&mut h);
    h.finish()
}

fn sync_if_changed(manager: &DeviceManager, cfg: &profiles::Config, snap: &state::DeviceSnapshot) {
    if manager.onboard_pending(&snap.id, onboard_fingerprint(cfg, &snap.id)) {
        if let Err(e) = sync_onboard(manager, cfg, &snap.id) {
            log::warn!("{}: onboard memory not updated: {e}", snap.name);
        }
    }
}

/// Writes what is still missing into every device's onboard profile, so they
/// behave the same once nothing drives them.
pub fn flush_onboard(manager: &DeviceManager, cfg: &profiles::Config) {
    for snap in targets(manager, None) {
        if snap.capabilities.onboard_memory {
            sync_if_changed(manager, cfg, &snap);
        }
    }
}

/// Writes the active profile into a device's onboard profile: DPI ladder,
/// report rate, power timeouts, buttons, macros, and the lighting where its
/// layout is known. Stops at the first failure, since a device that went to
/// sleep would time out on every step.
pub fn sync_onboard(manager: &DeviceManager, cfg: &profiles::Config, id: &str) -> hidpp::Result<()> {
    let Some(dp) = active_device_profile(cfg, id) else { return Ok(()) };
    if !dp.dpi_stages.is_empty() || dp.report_rate_hz.is_some() {
        manager.write_onboard_dpi(id, &dp.dpi_stages, dp.active_stage, dp.shift_stage, dp.report_rate_hz)?;
    }
    if let Some(ds) = cfg.settings.device_settings.get(id) {
        manager.write_onboard_power(id, ds.inactivity_lighting_min, ds.auto_sleep_min)?;
    }
    let (assignments, macros) = device_assignments(cfg, id);
    if !manager.sync_onboard_buttons(id, &assignments, &macros) {
        return Err(hidpp::Error::other("the onboard button table was not written"));
    }
    let mut zones: Vec<(u8, [u8; 3], hidpp::features::LightEffect)> = Vec::new();
    for (zone, l) in &dp.lighting_zones {
        let Ok(z) = zone.parse::<u8>() else { continue };
        let rgb = crate::lightsync::parse_hex(&l.color);
        let fx = match l.effect.as_str() {
            "off" => hidpp::features::LightEffect::Off,
            "breathing" => hidpp::features::LightEffect::Breathing { rate_ms: l.rate_ms, brightness: l.brightness },
            "cycle" => hidpp::features::LightEffect::Cycle { rate_ms: l.rate_ms, brightness: l.brightness },
            // Software effects cannot live on the device; keep a fixed colour.
            _ => hidpp::features::LightEffect::Fixed,
        };
        zones.push((z, rgb, fx));
    }
    if !zones.is_empty() && manager.onboard_leds_writable(id) {
        manager.write_onboard_lighting(id, &zones)?;
    }
    manager.mark_onboard_synced(id, onboard_fingerprint(cfg, id));
    Ok(())
}

/// Installs the active profile's software lighting effects (screen sampler,
/// audio visualizer) for the connected devices; firmware effects are already
/// on the device. The restore token for screen sharing is loaded from settings.
pub fn apply_lighting_profiles(app: &tauri::AppHandle) {
    let manager = app.state::<DeviceManager>();
    let store = app.state::<Store>();
    let sync = app.state::<std::sync::Arc<lightsync::LightSync>>();
    let cfg = store.get();
    if sync.restore_token.lock().is_none() {
        *sync.restore_token.lock() = cfg.settings.screen_restore_token.clone();
    }
    let active = cfg.profiles.iter().find(|p| p.id == cfg.active_profile);
    let mut table = std::collections::HashMap::new();
    for snap in manager.snapshots() {
        // Wheels have no colour zones but their RPM LEDs take software effects.
        if snap.demo || !(snap.capabilities.lighting || snap.capabilities.wheel) {
            continue;
        }
        let animator = app.state::<animation::Animator>();
        let Some(dp) = active.and_then(|p| p.devices.get(&snap.id)) else {
            animator.stop(&snap.id);
            continue;
        };
        // Keyboard animations are played by OpenGHub, frame by frame.
        match (&dp.animation, dp.lighting_zones.values().any(|l| l.effect == "animation")) {
            (Some(anim), true) if snap.online => animator.play(app.clone(), &snap.id, anim.clone()),
            _ => animator.stop(&snap.id),
        }
        // Each profile carries its own lighting, as in G HUB: firmware effects
        // and Freestyle are written here, software effects run below.
        if snap.online && snap.capabilities.lighting && !dp.lighting_zones.is_empty() {
            write_profile_lighting(app, &snap.id, None);
        }
        for (zone, settings) in &dp.lighting_zones {
            if let (Ok(z), Some(fx)) = (zone.parse::<u8>(), settings.software.clone()) {
                if settings.effect == "screen" || settings.effect == "audio" {
                    table.insert((snap.id.clone(), z), fx);
                }
            }
        }
    }
    sync.set_effects(table);
}

/// G HUB's low-battery mode: below the threshold the lighting is dimmed to
/// the configured brightness; once charged past it (with a little
/// hysteresis) the profile's lighting comes back.
fn low_battery_check(app: &tauri::AppHandle, device_id: &str, percentage: u8, dimmed: &mut std::collections::HashSet<String>) {
    let store = app.state::<Store>();
    let cfg = store.get();
    let Some(ds) = cfg.settings.device_settings.get(device_id) else { return };
    if !ds.low_battery_mode {
        if dimmed.remove(device_id) {
            write_profile_lighting(app, device_id, None);
        }
        return;
    }
    let is_dimmed = dimmed.contains(device_id);
    if percentage <= ds.low_battery_threshold && !is_dimmed {
        log::info!("{device_id}: battery {percentage}% — low-battery mode dims the lighting");
        write_profile_lighting(app, device_id, Some(ds.low_battery_brightness));
        dimmed.insert(device_id.to_string());
    } else if percentage > ds.low_battery_threshold.saturating_add(5) && is_dimmed {
        write_profile_lighting(app, device_id, None);
        dimmed.remove(device_id);
    }
}

/// Per-key colours for a game's commands: every key of a command's keystroke
/// in its group's colour. LED ids follow the per-key scheme of the G915 and
/// G815 (usage - 3, modifiers usage - 0x78).
fn command_leds(commands: &apps::ApplicationCommands, overrides: &std::collections::HashMap<String, String>) -> Vec<(u8, [u8; 3])> {
    let colour_of = |tag: &str| match overrides.get(tag) {
        Some(hex) if hex.is_empty() => None, // NO COLOR
        Some(hex) => Some(crate::lightsync::parse_hex(hex)),
        None => commands.category_colors.iter().find(|c| c.tag == tag).map(|c| crate::lightsync::parse_hex(&c.hex)),
    };
    let mut out: Vec<(u8, [u8; 3])> = Vec::new();
    for cmd in &commands.commands {
        let Some(rgb) = colour_of(&cmd.category) else { continue };
        for name in &cmd.keystroke {
            let Some(chord) = keymap::parse_chord(name) else { continue };
            for code in chord.codes {
                let led = if let Some(bit) = keymap::modifier_bit_for_code(code) {
                    Some(0xe0 + bit.trailing_zeros() as u8 - 0x78)
                } else {
                    keymap::usage_for_code(code).map(|u| u - 3)
                };
                if let Some(led) = led {
                    if !out.iter().any(|(l, _)| *l == led) {
                        out.push((led, rgb));
                    }
                }
            }
        }
    }
    out
}

/// Re-applies the active profile's lighting to a device, optionally with the
/// brightness capped (low-battery mode). RAM only.
fn write_profile_lighting(app: &tauri::AppHandle, device_id: &str, cap: Option<u8>) {
    let manager = app.state::<DeviceManager>();
    let cfg = app.state::<Store>().get();
    let Some(dp) = active_device_profile(&cfg, device_id) else { return };
    // The animator owns the keys while an animation runs.
    if dp.lighting_zones.values().any(|l| l.effect == "animation") {
        return;
    }
    // G HUB's Command Lighting: the game's command keys in their group colours.
    if dp.lighting_zones.values().any(|l| l.effect == "commands") {
        let profile = cfg.profiles.iter().find(|p| p.id == cfg.active_profile);
        let db = app.state::<std::sync::Arc<apps::AppDatabase>>();
        let leds = profile
            .and_then(|p| p.application_id.as_deref())
            .and_then(|id| db.commands(id))
            .map(|c| command_leds(&c, &dp.command_colors))
            .unwrap_or_default();
        if let Err(e) = manager.set_per_key(device_id, &leds) {
            log::debug!("{device_id}: command lighting not written: {e}");
        }
        return;
    }
    write_zone_lighting(&manager, &cfg, device_id, cap);
}

/// The lighting that needs nothing but the device. Animations and Command
/// Lighting are left to the app.
pub fn write_zone_lighting(manager: &DeviceManager, cfg: &profiles::Config, device_id: &str, cap: Option<u8>) {
    let Some(dp) = active_device_profile(cfg, device_id) else { return };
    if dp.lighting_zones.values().any(|l| l.effect == "animation" || l.effect == "commands") {
        return;
    }
    // Freestyle is the whole keyboard at once, not one zone.
    if dp.lighting_zones.values().any(|l| l.effect == "freestyle") {
        let scale = cap.unwrap_or(100) as u32;
        let leds: Vec<(u8, [u8; 3])> = dp
            .per_key
            .iter()
            .filter_map(|(led, hex)| {
                let mut rgb = crate::lightsync::parse_hex(hex);
                for c in rgb.iter_mut() {
                    *c = (*c as u32 * scale / 100) as u8;
                }
                Some((led.parse().ok()?, rgb))
            })
            .collect();
        if let Err(e) = manager.set_per_key(device_id, &leds) {
            log::debug!("{device_id}: freestyle not written: {e}");
        }
        return;
    }
    for (zone, l) in &dp.lighting_zones {
        let Ok(z) = zone.parse::<u8>() else { continue };
        let brightness = cap.map(|c| c.min(l.brightness)).unwrap_or(l.brightness);
        let mut rgb = crate::lightsync::parse_hex(&l.color);
        let fx = match l.effect.as_str() {
            "off" => hidpp::features::LightEffect::Off,
            "breathing" => hidpp::features::LightEffect::Breathing { rate_ms: l.rate_ms, brightness },
            "cycle" => hidpp::features::LightEffect::Cycle { rate_ms: l.rate_ms, brightness },
            "wave" => hidpp::features::LightEffect::Wave { rate_ms: l.rate_ms, brightness, direction: l.direction.unwrap_or(1) },
            "ripple" => hidpp::features::LightEffect::Ripple { rate_ms: l.rate_ms },
            _ => {
                // Fixed (and software effects): scale the colour itself.
                for c in rgb.iter_mut() {
                    *c = (*c as u32 * brightness as u32 / 100) as u8;
                }
                hidpp::features::LightEffect::Fixed
            }
        };
        if let Err(e) = manager.set_lighting(device_id, z, rgb, fx, false) {
            log::debug!("{device_id} zone {z}: lighting not written: {e}");
        }
    }
}

/// Streams wheel inputs (steering, pedals, buttons) to the frontend at ~30 Hz
/// while they change, for the Steering Wheel page's live gauge.
fn spawn_wheel_telemetry(app: tauri::AppHandle) {
    std::thread::Builder::new()
        .name("wheel-telemetry".into())
        .spawn(move || {
            let mut last: std::collections::HashMap<String, wheel::WheelState> = Default::default();
            loop {
                let manager = app.state::<DeviceManager>();
                let ids = manager.wheel_ids();
                // No wheel, or the window is hidden (nobody sees the gauges):
                // look again in a second instead of 30 times a second. Readers
                // that need fresh state (calibration, the pump) poll themselves.
                let visible = app
                    .get_webview_window("main")
                    .and_then(|w| w.is_visible().ok())
                    .unwrap_or(true);
                if ids.is_empty() || !visible {
                    std::thread::sleep(Duration::from_secs(1));
                    continue;
                }
                std::thread::sleep(Duration::from_millis(33));
                for id in ids {
                    let Ok(state) = manager.wheel_state(&id) else { continue };
                    if last.get(&id) == Some(&state) {
                        continue;
                    }
                    last.insert(id.clone(), state);
                    let _ = app.emit(
                        commands::EVENT_WHEEL_STATE,
                        commands::WheelStateEvent { device_id: id, state },
                    );
                }
            }
        })
        .expect("telemetry thread");
}

/// Background worker that polls battery-backed devices and pushes the result to
/// the frontend. Runs on a blocking thread because hidapi I/O is synchronous.
fn spawn_battery_poller(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        // Devices currently dimmed by low-battery mode.
        let mut dimmed: std::collections::HashSet<String> = Default::default();
        loop {
            let interval = {
                let store = app.state::<Store>();
                let secs = store.with(|c| c.settings.battery_poll_seconds);
                Duration::from_secs(secs.max(MIN_POLL_SECONDS))
            };
            tokio::time::sleep(interval).await;

            let app_for_poll = app.clone();
            let events = tauri::async_runtime::spawn_blocking(move || {
                let manager = app_for_poll.state::<DeviceManager>();
                manager.poll_batteries()
            })
            .await;

            match events {
                Ok(events) => {
                    let any = !events.is_empty();
                    for (device_id, battery) in events {
                        low_battery_check(&app, &device_id, battery.percentage, &mut dimmed);
                        let _ = app.emit(EVENT_BATTERY, BatteryEvent { device_id, battery });
                    }
                    if any {
                        refresh_tray_menu(&app);
                    }
                }
                Err(e) => log::warn!("battery poll task failed: {e}"),
            }
        }
    });
}
