//! Device manager: owns the HID handles, caches what we know about each device
//! and keeps the frontend's view of the world in sync.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use hidapi::HidApi;
use parking_lot::{Condvar, Mutex};
use serde::{Deserialize, Serialize};

use crate::hidpp::features::{self, BatteryState, DpiState, ReportRateState};
use crate::hidpp::registry::{self, DeviceKind};
use crate::profiles::{Assignment, MacroDef};
use crate::remap::{self, Action, Plan};
use crate::wheel::{self, WheelHandle, WheelSettings, WheelState};
use crate::hidpp::{self, DeviceAddress, Error, Handle, ReportKind, Result, RECEIVER_CHILD_INDICES};

/// How the device is attached, which is what the card's status row shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Connection {
    Wired,
    Wireless,
    Receiver,
    Bluetooth,
}

/// What a device can actually do — the UI hides tabs it cannot drive.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub dpi: bool,
    pub report_rate: bool,
    pub battery: bool,
    pub lighting: bool,
    pub onboard_memory: bool,
    /// Individually lit keys (0x8081): Freestyle and animations.
    #[serde(default)]
    pub per_key: bool,
    /// Keys the host can disable (0x4522): Game Mode.
    #[serde(default)]
    pub game_mode: bool,
    /// A racing wheel driven through the classic command channel.
    #[serde(default)]
    pub wheel: bool,
    /// G-keys the host can take over (0x8010), as the keyboard counts them.
    /// The Assignments page offers G1..Gn from this when no model table or
    /// G HUB layout knows the keyboard.
    #[serde(default)]
    pub g_keys: u8,
    /// M1-M3 (0x8020): G-key bindings are kept per M-key.
    #[serde(default)]
    pub m_keys: bool,
    /// Buttons and keys the host can take over (0x1B04).
    #[serde(default)]
    pub reprog_controls: bool,
    /// White key backlight (0x1982).
    #[serde(default)]
    pub backlight: bool,
    /// 0x40A3
    #[serde(default)]
    pub fn_inversion: bool,
    /// 0x2111
    #[serde(default)]
    pub smart_shift: bool,
    /// 0x2121
    #[serde(default)]
    pub hires_wheel: bool,
    /// 0x2150
    #[serde(default)]
    pub thumb_wheel: bool,
    /// 0x19B0
    #[serde(default)]
    pub haptic: bool,
    /// Easy-Switch (0x1814 and 0x1815).
    #[serde(default)]
    pub multi_host: bool,
}

/// Static facts about a wheel, for the Steering Wheel page.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WheelInfo {
    pub range_min: u16,
    pub range_max: u16,
    pub rpm_leds: u8,
    pub protocol: String,
    /// The userspace force-feedback driver is running for this wheel.
    pub driver_running: bool,
    /// Whether the wheel's own centre calibration (HID++ 0x812c) exists; the
    /// classic wheels get a software offset instead.
    pub hardware_calibration: bool,
}

/// The full per-device payload sent over IPC.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceSnapshot {
    pub id: String,
    pub name: String,
    pub kind: DeviceKind,
    pub vendor_id: u16,
    pub product_id: u16,
    pub serial: Option<String>,
    /// The device's own product ids from `0x0003`. Behind a receiver these are
    /// the only way to identify the model — `product_id` is the dongle's.
    #[serde(default)]
    pub model_ids: Vec<u16>,
    pub connection: Connection,
    pub online: bool,
    pub capabilities: Capabilities,
    pub battery: Option<BatteryState>,
    pub dpi: Option<DpiState>,
    pub report_rate: Option<ReportRateState>,
    pub lighting_zones: u8,
    /// `Some(true)` when the device runs its onboard profile (0x8100), as
    /// last read; `None` for devices without onboard profiles.
    #[serde(default)]
    pub onboard_mode: Option<bool>,
    /// Firmware entities from `0x0003`, read once at discovery.
    #[serde(default)]
    pub firmware: Vec<features::FirmwareInfo>,
    #[serde(default)]
    pub wheel: Option<WheelInfo>,
    pub protocol_version: String,
    /// Set when this entry is synthesised rather than backed by real hardware.
    pub demo: bool,
    /// Last error seen while talking to the device, surfaced as a card badge.
    pub last_error: Option<String>,
}

impl DeviceSnapshot {
    fn placeholder(address: &DeviceAddress, name: String, kind: DeviceKind) -> Self {
        DeviceSnapshot {
            id: address.id(),
            name,
            kind,
            vendor_id: address.vendor_id,
            product_id: address.product_id,
            serial: None,
            model_ids: Vec::new(),
            connection: Connection::Wired,
            online: false,
            capabilities: Capabilities::default(),
            battery: None,
            dpi: None,
            report_rate: None,
            lighting_zones: 0,
            onboard_mode: None,
            firmware: Vec::new(),
            wheel: None,
            protocol_version: String::new(),
            demo: false,
            last_error: None,
        }
    }

    /// A classic wheel, which has no HID++ address to derive an id from.
    fn wheel_placeholder(handle: &WheelHandle, hid_product: Option<String>) -> Self {
        let mut snap = DeviceSnapshot::placeholder(
            &DeviceAddress {
                path: handle.path.clone(),
                vendor_id: crate::hidpp::LOGITECH_VID,
                product_id: handle.model.product_id,
                device_index: hidpp::DEVICE_INDEX_WIRED,
                port: None,
            },
            hid_product.unwrap_or_else(|| handle.model.name.to_string()),
            DeviceKind::Wheel,
        );
        snap.id = handle.id();
        snap.name = handle.model.name.to_string();
        snap.serial = handle.serial.clone();
        snap.model_ids = vec![handle.model.product_id];
        snap.online = true;
        snap.capabilities.wheel = true;
        snap.protocol_version = "classic".into();
        snap.wheel = Some(WheelInfo {
            range_min: handle.model.range.0,
            range_max: handle.model.range.1,
            rpm_leds: handle.model.rpm_leds,
            protocol: format!("{:?}", handle.model.protocol),
            driver_running: handle.bridge_running(),
            hardware_calibration: false,
        });
        snap
    }
}

/// What `apply_assignments` managed to do for a device.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssignmentReport {
    /// Buttons are being handled by OpenGHub while it runs.
    pub software: bool,
    /// The onboard profile's button table was written too.
    pub onboard: bool,
}

/// A button edge on a device the pump is watching. `action` is `None` for
/// buttons without an assignment; scripts still hear about those.
/// One on-board memory slot (G HUB's ON-BOARD MEMORY SLOTS).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OnboardSlot {
    pub index: u8,
    pub sector: u16,
    /// Can be cycled to and used.
    pub enabled: bool,
    /// The slot the device is running now.
    pub active: bool,
}

/// `ButtonEvent::button` of a keyboard's MR key.
pub const MR_BUTTON: u8 = 0xfe;

#[derive(Debug, Clone)]
pub struct ButtonEvent {
    pub device_id: String,
    pub button: u8,
    pub pressed: bool,
    pub action: Option<Action>,
    /// From a racing wheel (G HUB numbering) rather than a mouse; scripts
    /// only hear about mouse buttons.
    pub wheel: bool,
    /// Set for a diverted `0x1B04` control; `button` is [`CID_BUTTON`] then.
    pub cid: Option<u16>,
}

/// `ButtonEvent::button` of a control that only has a control id.
pub const CID_BUTTON: u8 = 0xff;

/// Why the device list came back empty. The dashboard renders a different
/// message for each, because "no Logitech hardware" and "hardware is there but
/// this user cannot open it" need completely different fixes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EmptyReason {
    /// Nothing Logitech on the bus at all.
    NoHardware,
    /// HID++ endpoints were found but none could be opened — almost always the
    /// hidraw nodes being root-only.
    PermissionDenied { devices: Vec<String> },
    /// Endpoints opened but did not answer a HID++ ping (asleep, or not HID++).
    NoResponse,
    /// hidapi itself would not start.
    HidUnavailable { message: String },
}

/// Owns everything HID-related. Every command goes through a single lock, which
/// serialises access to the hidraw nodes — HID++ is strictly request/response so
/// concurrent writes to one device would interleave replies.
pub struct DeviceManager {
    inner: Mutex<Inner>,
    /// Signalled when `apply_assignments` may have added a plan, so the button
    /// pump can sleep while no device has one (see `wait_for_plans`).
    plans_ready: Condvar,
}

/// Wakes the button pump when dropped; see `DeviceManager::apply_assignments`.
struct WakePump<'a>(&'a Condvar);

impl Drop for WakePump<'_> {
    fn drop(&mut self) {
        self.0.notify_all();
    }
}

struct Inner {
    api: Option<HidApi>,
    handles: HashMap<String, Handle>,
    /// Classic wheels, keyed like `snapshots`.
    wheels: HashMap<String, WheelHandle>,
    /// Software-mode assignment plans per device, plus the `0x8110` feature
    /// index for the mice that report through the spy.
    plans: HashMap<String, Plan>,
    spy_index: HashMap<String, u8>,
    /// Keyboards whose G-keys report through `0x8010` in software mode, with
    /// that feature's index. Needed in host mode, which RGB on a G915 is:
    /// there the keys do nothing unless the host acts on them.
    gkey_index: HashMap<String, u8>,
    /// Per keyboard: the 0x8020 index, the G-key count, the current M-state
    /// (1-3) and the bindings to rebuild its plan from when M1-M3 is pressed.
    mkeys: HashMap<String, MKeys>,
    /// Fingerprint of what was last written to each device's onboard button
    /// table, so profile switches and restarts do not rewrite flash needlessly.
    onboard_written: HashMap<String, u64>,
    /// The profile and settings each device's flash was last synced with.
    onboard_synced: HashMap<String, u64>,
    /// Devices whose onboard memory has a backup, so writes do not dump it
    /// again (256 packets) each time.
    backed_up_devices: HashSet<String>,
    /// Devices with diverted `0x1B04` controls: the feature index and the
    /// controls diverted right now.
    reprog: HashMap<String, (u8, Vec<u16>)>,
    /// Devices that asked to be configured again since the last `poll_watch`.
    reconfigure: HashSet<String>,
    /// Per device: when it was first seen awake, and the last keep-alive.
    keep_alive: HashMap<String, (Instant, Instant)>,
    /// Never show the demo devices (the daemon).
    headless: bool,
    snapshots: HashMap<String, DeviceSnapshot>,
    /// Address id (`046d:c547:1@3-6`) → the device's own id. A device keeps
    /// one id however it is connected, so its profile follows it from cable
    /// to receiver the way G HUB's does.
    aliases: HashMap<String, String>,
    order: Vec<String>,
    /// True when we are showing synthetic devices because no real ones were found.
    demo: bool,
    init_error: Option<String>,
    empty_reason: Option<EmptyReason>,
}

impl Default for DeviceManager {
    fn default() -> Self {
        Self::new()
    }
}

impl DeviceManager {
    pub fn new() -> Self {
        let (api, init_error) = match HidApi::new() {
            Ok(api) => (Some(api), None),
            Err(e) => {
                log::error!("could not initialise hidapi: {e}");
                (None, Some(e.to_string()))
            }
        };
        DeviceManager {
            inner: Mutex::new(Inner {
                api,
                handles: HashMap::new(),
                wheels: HashMap::new(),
                plans: HashMap::new(),
                spy_index: HashMap::new(),
                onboard_written: HashMap::new(),
                onboard_synced: HashMap::new(),
                backed_up_devices: HashSet::new(),
                reprog: HashMap::new(),
                reconfigure: HashSet::new(),
                keep_alive: HashMap::new(),
                headless: false,
                snapshots: HashMap::new(),
                aliases: HashMap::new(),
                gkey_index: HashMap::new(),
                mkeys: HashMap::new(),
                order: Vec::new(),
                demo: false,
                empty_reason: init_error
                    .clone()
                    .map(|message| EmptyReason::HidUnavailable { message }),
                init_error,
            }),
            plans_ready: Condvar::new(),
        }
    }

    /// A manager that reports an empty list instead of demo devices.
    pub fn headless() -> Self {
        let manager = Self::new();
        manager.inner.lock().headless = true;
        manager
    }

    /// Blocks while no device has a software-mode plan, so the button pump
    /// does not wake every few milliseconds for nothing. Re-checks every
    /// couple of seconds as a safety net.
    pub fn wait_for_plans(&self) {
        let mut inner = self.inner.lock();
        while inner.plans.is_empty() {
            self.plans_ready.wait_for(&mut inner, std::time::Duration::from_secs(2));
        }
    }

    /// True when the list currently shown is synthetic.
    pub fn is_demo(&self) -> bool {
        self.inner.lock().demo
    }

    pub fn init_error(&self) -> Option<String> {
        self.inner.lock().init_error.clone()
    }

    /// Why the last scan found nothing, if it found nothing.
    pub fn empty_reason(&self) -> Option<EmptyReason> {
        self.inner.lock().empty_reason.clone()
    }

    /// Rescans the bus, opens anything new and drops anything that went away.
    pub fn refresh(&self) -> Vec<DeviceSnapshot> {
        let mut inner = self.inner.lock();
        inner.refresh();
        inner.ordered_snapshots()
    }

    /// Cached view — cheap, used by polling callers that do not want a rescan.
    pub fn snapshots(&self) -> Vec<DeviceSnapshot> {
        let inner = self.inner.lock();
        if inner.snapshots.is_empty() {
            drop(inner);
            return self.refresh();
        }
        inner.ordered_snapshots()
    }

    pub fn snapshot(&self, id: &str) -> Option<DeviceSnapshot> {
        self.inner.lock().snapshots.get(id).cloned()
    }

    /// Reads a few fields of a snapshot without cloning all of it — for hot
    /// paths such as the lighting loop.
    pub fn with_snapshot<T>(&self, id: &str, f: impl FnOnce(&DeviceSnapshot) -> T) -> Option<T> {
        self.inner.lock().snapshots.get(id).map(f)
    }

    /// Re-reads the live state (battery, DPI, rate) of one device.
    pub fn refresh_device(&self, id: &str) -> Result<DeviceSnapshot> {
        let mut inner = self.inner.lock();
        inner.refresh_one(id)
    }

    /// Runs `f` against an open handle, marking the device offline if it vanished.
    pub fn with_handle<T>(&self, id: &str, f: impl FnOnce(&mut Handle) -> Result<T>) -> Result<T> {
        let mut inner = self.inner.lock();
        inner.with_handle(id, f)
    }

    /// Reads battery for every device that reports one. Used by the background poller.
    pub fn poll_batteries(&self) -> Vec<(String, BatteryState)> {
        let mut inner = self.inner.lock();
        let ids: Vec<String> = inner
            .snapshots
            .values()
            .filter(|s| s.capabilities.battery && s.online)
            .map(|s| s.id.clone())
            .collect();

        let mut out = Vec::new();
        for id in ids {
            if inner.demo {
                if let Some(state) = inner.demo_battery(&id) {
                    out.push((id, state));
                }
                continue;
            }
            match inner.with_handle(&id, features::read_battery) {
                Ok(state) => {
                    if let Some(snap) = inner.snapshots.get_mut(&id) {
                        snap.battery = Some(state.clone());
                        snap.last_error = None;
                    }
                    out.push((id, state));
                }
                Err(Error::NotConnected) | Err(Error::Timeout) => {
                    // Wireless devices sleep; not an error worth surfacing.
                    if let Some(snap) = inner.snapshots.get_mut(&id) {
                        snap.online = false;
                    }
                }
                Err(e) => log::debug!("battery poll failed for {id}: {e}"),
            }
        }
        out
    }

    pub fn set_demo(&self, on: bool) -> Vec<DeviceSnapshot> {
        let mut inner = self.inner.lock();
        inner.demo = on;
        if on {
            inner.load_demo();
        } else {
            inner.snapshots.clear();
            inner.order.clear();
            inner.refresh();
        }
        inner.ordered_snapshots()
    }

    /// Applies a DPI change, updating the cached snapshot on success.
    // -- onboard memory mode ----------------------------------------------------

    /// Runs `f` against the device's enabled onboard profile sector.
    fn with_onboard_profile<T>(
        &self,
        inner: &mut Inner,
        id: &str,
        f: impl FnOnce(&mut Handle, u16, u16, &crate::hidpp::onboard::OnboardInfo) -> Result<T>,
    ) -> Result<T> {
        use crate::hidpp::onboard;
        inner.ensure_backup(id)?;
        inner.with_handle(id, |h| {
            let info = onboard::read_info(h)?;
            let size = info.sector_size as usize;
            let directory = onboard::parse_directory(&onboard::read_sector(h, 0, size, true)?);
            let profile = directory
                .iter()
                .position(|e| e.enabled)
                .ok_or_else(|| Error::other("the device has no enabled onboard profile"))?;
            let sector = directory[profile].sector;
            let macro_sector = onboard::macro_sector_for(&info, profile);
            f(h, sector, macro_sector, &info)
        })
    }

    /// Switches a device between running its onboard profile and being
    /// host-driven. Going onboard hands the buttons back to the device
    /// (identity remap, spy off); the onboard table written by
    /// `apply_assignments` then takes over.
    pub fn set_onboard_mode(&self, id: &str, on: bool) -> Result<bool> {
        let mut inner = self.inner.lock();
        if inner.demo {
            if let Some(s) = inner.snapshots.get_mut(id) {
                s.onboard_mode = Some(on);
            }
            return Ok(on);
        }
        inner.with_handle(id, |h| {
            if !h.supports(features::onboard::ID) {
                return Err(Error::other("this device has no onboard profiles"));
            }
            if on && h.supports(features::button_spy::ID) {
                let mut table = [0u8; 16];
                for (i, v) in table.iter_mut().enumerate() {
                    *v = i as u8 + 1;
                }
                let _ = features::set_spy(h, false);
                let _ = features::write_remapping(h, &table);
            }
            features::write_onboard_mode(h, if on { features::onboard::MODE_ONBOARD } else { features::onboard::MODE_HOST })
        })?;
        if on {
            inner.plans.remove(id);
        }
        if let Some(s) = inner.snapshots.get_mut(id) {
            s.onboard_mode = Some(on);
        }
        Ok(on)
    }

    /// Writes lighting into the onboard profile ("effects on device") and
    /// reloads the profile so it shows at once.
    pub fn write_onboard_lighting(&self, id: &str, zones: &[(u8, [u8; 3], features::LightEffect)]) -> Result<()> {
        use crate::hidpp::onboard;
        let mut inner = self.inner.lock();
        if inner.demo {
            return Ok(());
        }
        let effects: Vec<(u8, u8, [u8; 10])> = zones
            .iter()
            .map(|(z, rgb, fx)| {
                let (id, union) = fx.encode(*rgb);
                (*z, id, union)
            })
            .collect();
        self.with_onboard_profile(&mut inner, id, |h, sector, _, info| onboard::write_leds(h, sector, &effects, info))?;
        inner.with_handle(id, reload_onboard_profile)
    }

    /// Writes the inactivity timeouts (minutes) into the onboard profile.
    pub fn write_onboard_power(&self, id: &str, inactivity_lighting_min: u16, auto_sleep_min: u16) -> Result<()> {
        use crate::hidpp::onboard;
        let mut inner = self.inner.lock();
        if inner.demo {
            return Ok(());
        }
        let secs = |m: u16| if m == 0 { 0xffffu16 } else { (m as u32 * 60).min(0xfffe) as u16 };
        self.with_onboard_profile(&mut inner, id, |h, sector, _, info| {
            onboard::write_power(h, sector, Some(secs(inactivity_lighting_min)), Some(secs(auto_sleep_min)), info)
        })?;
        inner.with_handle(id, reload_onboard_profile)
    }

    /// Writes the DPI ladder and report rate into the onboard profile.
    pub fn write_onboard_dpi(
        &self,
        id: &str,
        stages: &[u16],
        active: usize,
        shift: Option<usize>,
        rate_hz: Option<u32>,
    ) -> Result<()> {
        use crate::hidpp::onboard;
        let mut inner = self.inner.lock();
        if inner.demo {
            return Ok(());
        }
        let default = active.min(4) as u8;
        let shift = shift.unwrap_or(active).min(4) as u8;
        self.with_onboard_profile(&mut inner, id, |h, sector, _, info| {
            onboard::write_dpi_table(h, sector, stages, default, shift, rate_hz, info)
        })?;
        inner.with_handle(id, reload_onboard_profile)?;
        // Refresh what the card shows.
        if let Ok(state) = inner.with_handle(id, |h| features::read_dpi(h, 0)) {
            if let Some(snap) = inner.snapshots.get_mut(id) {
                snap.dpi = Some(state);
            }
        }
        Ok(())
    }

    // -- assignments ----------------------------------------------------------

    /// Applies a profile's button assignments to a device: the software-mode
    /// plan (spy + remapping, or the wheel's button mask) and, where the
    /// device has onboard profiles, the onboard button table too.
    /// `watch_all` keeps the spy on even without assignments, so a running
    /// Lua script sees every button.
    pub fn apply_assignments(
        &self,
        id: &str,
        assignments: &[Assignment],
        macros: &[MacroDef],
        watch_all: bool,
    ) -> Result<AssignmentReport> {
        // Declared before `inner`, so it drops (and wakes the pump) after the
        // lock is released, on every return path.
        let _wake = WakePump(&self.plans_ready);
        let mut inner = self.inner.lock();
        let mut report = AssignmentReport::default();
        let all_assignments = assignments;
        // M2/M3 bindings only exist in software; the plan and the onboard
        // table below see the M1 set.
        let m1: Vec<Assignment> = assignments.iter().filter(|a| remap::m_state(&a.control) == 1).cloned().collect();
        let assignments = &m1[..];
        if inner.demo {
            return Ok(report);
        }

        if inner.reprog_wanted(id) {
            inner.apply_reprog(id, assignments, macros)?;
            report.software = inner.reprog.contains_key(id);
        }

        if inner.wheels.contains_key(id) {
            let plan = Plan::build(assignments, macros, crate::wheel::GHUB_BUTTON_COUNT);
            report.software = !plan.actions.is_empty();
            inner.plans.insert(id.to_string(), plan);
            return Ok(report);
        }

        let (spy, onboard, spy_idx) = inner.with_handle(id, |h| {
            let spy = h.supports(features::button_spy::ID);
            let onboard = h.supports(features::onboard::ID);
            let idx = if spy { h.feature_index(features::button_spy::ID).ok() } else { None };
            Ok((spy, onboard, idx))
        })?;

        // G-keys (G915, G815): divert them to the host and act on them here,
        // with F1..Fn for any key nothing is assigned to — what they type
        // on their own.
        let state = inner.mkeys.get(id).map(|m| m.state).unwrap_or(1);
        let gkeys = inner.with_handle(id, |h| {
            if !h.supports(features::gkeys::ID) {
                return Ok(None);
            }
            let idx = h.feature_index(features::gkeys::ID)?;
            let count = h.call(idx, features::gkeys::FN_GET_COUNT, &[], ReportKind::Long)?.param(0);
            h.call(idx, features::gkeys::FN_SOFTWARE_CONTROL, &[0x01], ReportKind::Long)?;
            let midx = h.feature_index(features::mkeys::ID).ok();
            if let Some(m) = midx {
                let _ = h.call(m, features::mkeys::FN_SET_LEDS, &[1 << (state - 1)], ReportKind::Long);
            }
            let mr = h.feature_index(features::mr::ID).ok();
            Ok(Some((idx, count, midx, mr)))
        });
        match gkeys {
            Ok(Some((idx, count, midx, mr))) => {
                report.software = true;
                inner.gkey_index.insert(id.to_string(), idx);
                inner.plans.insert(id.to_string(), remap::gkey_plan(all_assignments, macros, count, state));
                inner.mkeys.insert(
                    id.to_string(),
                    MKeys { index: midx, mr, count, state, assignments: all_assignments.to_vec(), macros: macros.to_vec() },
                );
            }
            Ok(None) => {}
            Err(e) => log::warn!("{id}: G-keys not taken over: {e}"),
        }

        let onboard_chosen = inner.snapshots.get(id).and_then(|s| s.onboard_mode).unwrap_or(false);
        if spy && !onboard_chosen {
            let count = inner.with_handle(id, features::spy_button_count)?;
            let plan = Plan::build(assignments, macros, count);
            let table = plan.remapping;
            let needs_spy = plan.needs_spy() || watch_all;
            inner.with_handle(id, |h| {
                features::write_remapping(h, &table)?;
                features::set_spy(h, needs_spy)?;
                // Software mode means host mode: otherwise the onboard table
                // would fire alongside the spy and act twice.
                if needs_spy && onboard && !matches!(features::read_onboard_mode(h), Ok(features::onboard::MODE_HOST)) {
                    features::write_onboard_mode(h, features::onboard::MODE_HOST)?;
                }
                Ok(())
            })?;
            report.software = needs_spy;
            if let Some(i) = spy_idx {
                inner.spy_index.insert(id.to_string(), i);
            }
            inner.plans.insert(id.to_string(), plan);
        }

        if onboard {
            report.onboard = inner.write_onboard_buttons(id, assignments, macros);
        }
        Ok(report)
    }

    /// Writes the assignments into the onboard button table, for a device
    /// that will run without OpenGHub. False when that did not work.
    pub fn sync_onboard_buttons(&self, id: &str, assignments: &[Assignment], macros: &[MacroDef]) -> bool {
        let m1: Vec<Assignment> = assignments.iter().filter(|a| remap::m_state(&a.control) == 1).cloned().collect();
        let mut inner = self.inner.lock();
        inner.demo || inner.write_onboard_buttons(id, &m1, macros)
    }

    /// Button edges since the last call, with the action each one maps to.
    /// Cheap when nothing is pressed; meant for a fast polling thread.
    pub fn pump_button_events(&self) -> Vec<ButtonEvent> {
        let mut inner = self.inner.lock();
        let mut out = Vec::new();
        let ids: Vec<String> = inner.plans.keys().cloned().collect();
        for id in ids {
            let mask = if let Some(w) = inner.wheels.get(&id) {
                if !w.bridge_running() {
                    w.poll();
                }
                Some(crate::wheel::ghub_mask(&w.state.lock()))
            } else if let Some(gidx) = inner.gkey_index.get(&id).copied() {
                let Some(events) = inner.take_events(&id) else { continue };
                // M1-M3 switch the G-key bindings, as in G HUB, and light
                // their own LED.
                let mut new_state = None;
                if let Some(mk) = inner.mkeys.get(&id) {
                    // MR goes to the recorder in lib.rs as its own button.
                    for ev in events.iter().filter(|ev| Some(ev.feature_index) == mk.mr && ev.function_id() == 0) {
                        out.push(ButtonEvent {
                            device_id: id.clone(),
                            button: MR_BUTTON,
                            pressed: ev.param(0) & 1 != 0,
                            action: Some(Action::MacroRecord),
                            wheel: false,
                            cid: None,
                        });
                    }
                    for ev in &events {
                        if Some(ev.feature_index) == mk.index && ev.function_id() == 0 && ev.param(0) & 0x07 != 0 {
                            new_state = Some(ev.param(0).trailing_zeros() as u8 + 1);
                        }
                    }
                }
                if let Some(state) = new_state {
                    if let Some(mk) = inner.mkeys.get_mut(&id) {
                        mk.state = state;
                        let plan = remap::gkey_plan(&mk.assignments, &mk.macros, mk.count, state);
                        let midx = mk.index;
                        inner.plans.insert(id.clone(), plan);
                        if let Some(m) = midx {
                            let _ = inner.with_handle(&id, |h| {
                                h.call(m, features::mkeys::FN_SET_LEDS, &[1 << (state - 1)], ReportKind::Long).map(|_| ())
                            });
                        }
                        log::info!("{id}: M{state}");
                    }
                }
                let plan = inner.plans.get_mut(&id).expect("plan");
                for ev in events {
                    // `[mask_lo, mask_hi]`, bit 0 = G1.
                    if ev.feature_index != gidx || ev.function_id() != 0 {
                        continue;
                    }
                    let mask = u16::from_le_bytes([ev.param(0), ev.param(1)]) as u32;
                    for (button, pressed) in plan.transitions(mask) {
                        let action = plan.resolve(button, pressed);
                        out.push(ButtonEvent { device_id: id.clone(), button, pressed, action, wheel: false, cid: None });
                    }
                }
                None
            } else if let Some(spy) = inner.spy_index.get(&id).copied() {
                let Some(events) = inner.take_events(&id) else { continue };
                // Several reports may have queued; replay every edge in order.
                let mut swap: Option<[u8; 16]> = None;
                {
                    let plan = inner.plans.get_mut(&id).expect("plan");
                    for ev in events {
                        if let Some(mask) = features::spy_event_mask(&ev, spy).map(u32::from) {
                            for (button, pressed) in plan.transitions(mask) {
                                let action = plan.resolve(button, pressed);
                                if action == Some(Action::GShift) {
                                    plan.shift_held = pressed;
                                    swap = Some(if pressed { plan.shift_remapping } else { plan.remapping });
                                    continue;
                                }
                                out.push(ButtonEvent { device_id: id.clone(), button, pressed, action, wheel: false, cid: None });
                            }
                        }
                    }
                }
                // G-Shift held: the device loads the layer's table so its own
                // HID actions follow the layer too.
                if let Some(table) = swap {
                    if let Err(e) = inner.with_handle(&id, |h| features::write_remapping(h, &table)) {
                        log::debug!("gshift table swap failed: {e}");
                    }
                }
                None
            } else if let Some((index, _)) = inner.reprog.get(&id) {
                let index = *index;
                let Some(events) = inner.take_events(&id) else { continue };
                let plan = inner.plans.get_mut(&id).expect("plan");
                for held in events.iter().filter_map(|ev| features::diverted_controls(ev, index)) {
                    for (cid, pressed) in plan.cid_transitions(&held) {
                        let action = plan.cid_actions.get(&cid).cloned();
                        out.push(ButtonEvent {
                            device_id: id.clone(),
                            button: CID_BUTTON,
                            pressed,
                            action,
                            wheel: false,
                            cid: Some(cid),
                        });
                    }
                }
                None
            } else {
                None
            };
            if let Some(mask) = mask {
                let plan = inner.plans.get_mut(&id).expect("plan");
                for (button, pressed) in plan.transitions(mask) {
                    let action = plan.resolve(button, pressed);
                    if action == Some(Action::GShift) {
                        plan.shift_held = pressed;
                        continue;
                    }
                    out.push(ButtonEvent { device_id: id.clone(), button, pressed, action, wheel: true, cid: None });
                }
            }
        }
        out
    }

    /// Hands the device back to itself: identity remapping, spy off, onboard
    /// mode — so buttons keep working when OpenGHub is not running.
    pub fn release_devices(&self) {
        let mut inner = self.inner.lock();
        let ids: Vec<String> = inner.handles.keys().cloned().collect();
        for id in ids {
            let diverted = inner.reprog.remove(&id).map(|(_, cids)| cids).unwrap_or_default();
            let _ = inner.with_handle(&id, |h| {
                for cid in &diverted {
                    let _ = features::set_control_reporting(h, *cid, Some(false), None, 0);
                }
                if h.supports(features::button_spy::ID) {
                    let mut table = [0u8; 16];
                    for (i, v) in table.iter_mut().enumerate() {
                        *v = i as u8 + 1;
                    }
                    let _ = features::set_spy(h, false);
                    let _ = features::write_remapping(h, &table);
                }
                // Game Mode must never outlive the app.
                if h.supports(features::disable_keys::ID) {
                    let _ = features::set_disabled_keys(h, &[]);
                }
                if let Ok(idx) = h.feature_index(features::gkeys::ID) {
                    let _ = h.call(idx, features::gkeys::FN_SOFTWARE_CONTROL, &[0x00], ReportKind::Long);
                }
                if h.supports(features::onboard::ID) {
                    let _ = features::write_onboard_mode(h, features::onboard::MODE_ONBOARD);
                }
                Ok(())
            });
        }
        inner.plans.clear();
        inner.gkey_index.clear();
    }

    /// Lets go of every device without changing anything on it, so another
    /// process can take over mid-use. The next `refresh` starts afresh.
    pub fn close_handles(&self) {
        let mut inner = self.inner.lock();
        inner.handles.clear();
        inner.wheels.clear();
        inner.forget_missing(&[]);
        inner.order.clear();
    }

    /// Reads what idle devices sent (the button pump reads the others) and
    /// returns the ones that asked to be configured again.
    pub fn poll_watch(&self) -> Vec<String> {
        let mut inner = self.inner.lock();
        let idle: Vec<String> = inner.handles.keys().filter(|id| !inner.plans.contains_key(*id)).cloned().collect();
        for id in idle {
            inner.take_events(&id);
        }
        inner.reconfigure.drain().collect()
    }

    /// Looks for devices that came or went since the last scan. Only slots
    /// nothing is known about are pinged, so this never keeps a device awake.
    /// The wait for replies happens without the device lock.
    pub fn devices_changed(&self) -> bool {
        let (known, automatic_demo) = {
            let inner = self.inner.lock();
            let known: Vec<(String, u8)> =
                inner.handles.values().map(|h| (h.address.path.clone(), h.address.device_index)).collect();
            (known, inner.demo && inner.empty_reason.is_some())
        };
        let api = {
            let _turn = hidpp::HIDAPI_LOCK.lock();
            HidApi::new()
        };
        let Ok(api) = api else { return false };
        let endpoints = hidpp::enumerate(&api);
        let gone = known.iter().any(|(path, _)| !endpoints.iter().any(|e| e.address.path == *path));
        let came = || {
            endpoints.iter().any(|e| {
                if !e.is_receiver {
                    return !known.iter().any(|(path, _)| *path == e.address.path)
                        && Handle::open_for_discovery(&api, e.address.clone()).is_ok();
                }
                let slots: Vec<u8> = RECEIVER_CHILD_INDICES
                    .into_iter()
                    .filter(|i| !known.iter().any(|(path, index)| *path == e.address.path && index == i))
                    .collect();
                hidpp::ping_slots(&api, &e.address.path, &slots).is_ok_and(|alive| !alive.is_empty())
            })
        };
        let changed = gone || came();
        if changed && automatic_demo {
            // The demo devices were only standing in for missing hardware.
            let mut inner = self.inner.lock();
            inner.demo = false;
            inner.snapshots.clear();
            inner.order.clear();
        }
        changed
    }

    /// Keeps devices awake for a while after their last use. `minutes` says
    /// how long, 0 for not at all.
    pub fn keep_alive_tick(&self, minutes: impl Fn(&DeviceSnapshot) -> u16) {
        let now = Instant::now();
        let mut inner = self.inner.lock();
        let inner = &mut *inner;
        for (id, handle) in inner.handles.iter_mut() {
            let Some(snap) = inner.snapshots.get(id) else { continue };
            let bluetooth_keyboard = snap.kind == DeviceKind::Keyboard && snap.connection == Connection::Bluetooth;
            if !(snap.capabilities.backlight || bluetooth_keyboard) {
                continue;
            }
            let (awake_since, last_sent) = inner.keep_alive.entry(id.clone()).or_insert((now, now));
            // shortcut: behind a receiver only HID++ events count as use,
            // plain typing goes to another node; read evdev when that matters.
            let used = handle.last_input.map_or(*awake_since, |t| t.max(*awake_since));
            if keep_alive_due(now - used, now - *last_sent, minutes(snap)) {
                *last_sent = now;
                // A version query changes nothing; the reply is not awaited.
                if let Err(e) = handle.send(features::root::INDEX, features::root::FN_GET_PROTOCOL_VERSION, &[]) {
                    log::debug!("{id}: keep-alive not sent: {e}");
                }
            }
        }
    }

    // -- MX devices -----------------------------------------------------------

    /// Writes the MX settings the user has chosen (`None` = leave alone). One
    /// setting the device refuses does not stop the others.
    pub fn apply_extended_settings(&self, id: &str, s: &crate::profiles::DeviceSettings) {
        let mut inner = self.inner.lock();
        let Some(caps) = inner.snapshots.get(id).map(|s| s.capabilities.clone()).filter(|_| !inner.demo) else { return };
        let mut run = |what: &str, wanted: bool, f: &dyn Fn(&mut Handle) -> Result<()>| {
            if wanted {
                if let Err(e) = inner.with_handle(id, f) {
                    log::warn!("{id}: {what} not applied: {e}");
                }
            }
        };
        let light = features::BacklightChange {
            enabled: s.backlight_enabled,
            mode: s.backlight_mode.as_deref(),
            level: s.backlight_level,
            timeout_min: s.backlight_timeout_min,
        };
        run("backlight", caps.backlight && light != Default::default(), &|h| features::write_backlight(h, &light));
        if let Some(on) = s.fn_inversion {
            run("Fn inversion", caps.fn_inversion, &|h| features::write_fn_inversion(h, on));
        }
        let (mode, active, threshold) = (s.smart_shift_wheel_mode.as_deref(), s.smart_shift_active, s.smart_shift_threshold);
        run("SmartShift", caps.smart_shift && (mode.is_some() || active.is_some() || threshold.is_some()), &|h| {
            features::write_smart_shift(h, mode, active, threshold)
        });
        run("wheel mode", caps.hires_wheel && (s.hires_wheel.is_some() || s.invert_scroll.is_some()), &|h| {
            features::write_hires_wheel(h, s.hires_wheel, s.invert_scroll)
        });
        if let Some(on) = s.thumb_wheel_invert {
            run("thumb wheel", caps.thumb_wheel, &|h| features::write_thumb_wheel_invert(h, on));
        }
        run("haptic feedback", caps.haptic && (s.haptic_enabled.is_some() || s.haptic_level.is_some()), &|h| {
            features::write_haptic(h, s.haptic_enabled, s.haptic_level)
        });
    }

    /// The controls `0x1B04` lets the host take over.
    pub fn reprog_controls(&self, id: &str) -> Result<Vec<features::ReprogControl>> {
        let mut inner = self.inner.lock();
        if inner.demo {
            return Ok(Vec::new());
        }
        inner.with_handle(id, features::read_reprog_controls)
    }

    pub fn hosts(&self, id: &str) -> Result<Vec<features::HostSlot>> {
        let mut inner = self.inner.lock();
        if inner.demo {
            return Ok(Vec::new());
        }
        inner.with_handle(id, features::read_hosts)
    }

    pub fn change_host(&self, id: &str, host: u8) -> Result<()> {
        let mut inner = self.inner.lock();
        if inner.demo {
            return Ok(());
        }
        inner.with_handle(id, |h| features::change_host(h, host))
    }

    // -- onboard sync bookkeeping ----------------------------------------------

    /// Whether the device's flash still has to take `fingerprint`.
    pub fn onboard_pending(&self, id: &str, fingerprint: u64) -> bool {
        self.inner.lock().onboard_synced.get(id) != Some(&fingerprint)
    }

    pub fn mark_onboard_synced(&self, id: &str, fingerprint: u64) {
        self.inner.lock().onboard_synced.insert(id.to_string(), fingerprint);
    }

    /// Whether the device's profile format has a lighting table we can write.
    pub fn onboard_leds_writable(&self, id: &str) -> bool {
        let mut inner = self.inner.lock();
        inner.with_handle(id, crate::hidpp::onboard::read_info).is_ok_and(|i| crate::hidpp::onboard::leds_writable(&i))
    }

    // -- wheels ---------------------------------------------------------------

    fn with_wheel<T>(&self, id: &str, f: impl FnOnce(&mut WheelHandle) -> Result<T>) -> Result<T> {
        let mut inner = self.inner.lock();
        let handle = inner.wheels.get_mut(id).ok_or(Error::NotConnected)?;
        f(handle)
    }

    pub fn is_wheel(&self, id: &str) -> bool {
        self.inner.lock().wheels.contains_key(id)
    }

    /// Latest input state of a wheel (polled here unless the driver runs).
    pub fn wheel_state(&self, id: &str) -> Result<WheelState> {
        self.with_wheel(id, |w| {
            if !w.bridge_running() {
                w.poll();
            }
            Ok(*w.state.lock())
        })
    }

    pub fn wheel_settings(&self, id: &str) -> Result<WheelSettings> {
        self.with_wheel(id, |w| Ok(w.settings.lock().clone()))
    }

    /// Writes a settings block to the wheel; returns it with the range clamped.
    pub fn apply_wheel_settings(&self, id: &str, settings: &WheelSettings) -> Result<WheelSettings> {
        self.with_wheel(id, |w| {
            w.apply(settings)?;
            Ok(w.settings.lock().clone())
        })
    }

    // -- firmware ---------------------------------------------------------------

    /// Runs a firmware update end to end: bootloader, transfer, restart.
    /// `report(stage, percent)` is called as it goes. The device's handle is
    /// dropped for the duration; a rescan afterwards picks it up again.
    pub fn update_firmware(
        &self,
        id: &str,
        package: &crate::firmware::Package,
        mut report: impl FnMut(&str, u8),
    ) -> Result<()> {
        use crate::firmware;
        if package.image_sha256.is_empty() || package.depot_mac.is_empty() {
            return Err(Error::other("no verified hash for this firmware package; refusing to flash (check for updates again)"));
        }
        let image = std::fs::read(&package.image).map_err(|e| Error::other(format!("cannot read the firmware image: {e}")))?;
        if !crate::depot::sha256_hex(&image).eq_ignore_ascii_case(&package.image_sha256) {
            return Err(Error::other("the cached firmware image is corrupt (hash mismatch); check for updates again"));
        }
        let entity = firmware::image_entity(&image);

        // 1. Into the bootloader. Devices already in it (a previous attempt)
        //    are used as they are.
        report("Restarting into the bootloader", 2);
        let already_bootloader = {
            let inner = self.inner.lock();
            inner.snapshots.get(id).map(|s| package.bootloader_ids.contains(&s.product_id)).unwrap_or(false)
        };
        let mut needs_replug = false;
        if !already_bootloader {
            needs_replug = self.with_handle(id, firmware::enter_bootloader)?;
            let mut inner = self.inner.lock();
            inner.handles.remove(id);
            inner.plans.remove(id);
        }
        if needs_replug {
            report("Unplug the device and plug it back in", 4);
        }

        // 2. Wait for the bootloader to enumerate (it has its own product id).
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(if needs_replug { 120 } else { 30 });
        let mut handle: Option<Handle> = None;
        while std::time::Instant::now() < deadline {
            let found = {
                let mut inner = self.inner.lock();
                let Some(api) = inner.api.as_mut() else { return Err(Error::other("hidapi is not available")) };
                let _ = api.refresh_devices();
                firmware::find_bootloader(api, &package.bootloader_ids).and_then(|ep| Handle::open(api, ep.address).ok())
            };
            if let Some(mut h) = found {
                if h.ping().is_ok() && firmware::bootloader_ready(&mut h) {
                    handle = Some(h);
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        let mut h = handle.ok_or_else(|| Error::other("the bootloader did not appear; the device may need to be unplugged and reconnected, then try again"))?;

        // 3. The image, packet by packet.
        report("Writing firmware", 5);
        firmware::flash(&mut h, &image, |sent, total| {
            let pct = 5 + (sent as u64 * 90 / total.max(1) as u64) as u8;
            report("Writing firmware", pct);
        })?;

        // 4. Start it.
        report("Restarting the device", 97);
        firmware::restart(&mut h, entity)?;
        drop(h);
        std::thread::sleep(std::time::Duration::from_secs(4));
        Ok(())
    }

    pub fn set_wheel_leds(&self, id: &str, mask: u8) -> Result<()> {
        self.with_wheel(id, |w| w.set_leds(mask))
    }

    /// G HUB's "calibrate wheel centre": the current position becomes centre.
    /// Returns the new raw offset; refused beyond `max_degrees` from the
    /// wheel's own centre, like G HUB's restricted calibration.
    pub fn calibrate_wheel_center(&self, id: &str, max_degrees: f32) -> Result<i16> {
        self.with_wheel(id, |w| {
            if !w.bridge_running() {
                w.poll();
            }
            let raw = w.state.lock().steering_raw as i32;
            let offset = raw - 32768;
            let range = w.settings.lock().range_deg as f32;
            let degrees = offset as f32 / 32768.0 * range / 2.0;
            if degrees.abs() > max_degrees {
                return Err(Error::other(format!(
                    "the wheel is {degrees:.1}° from centre; calibration allows at most ±{max_degrees:.0}°"
                )));
            }
            w.settings.lock().center_offset = offset.clamp(-32768, 32767) as i16;
            Ok(offset as i16)
        })
    }

    /// Starts or stops the userspace force-feedback driver for a wheel.
    pub fn set_wheel_driver(&self, id: &str, enabled: bool) -> Result<bool> {
        let mut inner = self.inner.lock();
        let handle = inner.wheels.get_mut(id).ok_or(Error::NotConnected)?;
        if enabled && !handle.bridge_running() {
            let grabs = wheel_evdev_nodes(&handle.path);
            handle.start_bridge(grabs)?;
        } else if !enabled && handle.bridge_running() {
            handle.stop_bridge();
        }
        let running = handle.bridge_running();
        if let Some(info) = inner.snapshots.get_mut(id).and_then(|s| s.wheel.as_mut()) {
            info.driver_running = running;
        }
        Ok(running)
    }

    /// Ids of every connected wheel.
    pub fn wheel_ids(&self) -> Vec<String> {
        self.inner.lock().wheels.keys().cloned().collect()
    }

    pub fn set_dpi(&self, id: &str, dpi: u16) -> Result<DpiState> {
        let mut inner = self.inner.lock();
        if inner.demo {
            return inner.demo_set_dpi(id, dpi);
        }
        let sensor = inner
            .snapshots
            .get(id)
            .and_then(|s| s.dpi.as_ref())
            .map(|d| d.sensor)
            .unwrap_or(0);
        inner.with_handle(id, |h| features::write_dpi(h, sensor, dpi))?;
        let state = inner.with_handle(id, |h| features::read_dpi(h, sensor))?;
        if let Some(snap) = inner.snapshots.get_mut(id) {
            snap.dpi = Some(state.clone());
        }
        Ok(state)
    }

    pub fn set_report_rate(&self, id: &str, hz: u32) -> Result<ReportRateState> {
        let mut inner = self.inner.lock();
        if inner.demo {
            return inner.demo_set_rate(id, hz);
        }
        inner.with_handle(id, |h| features::write_report_rate(h, hz))?;
        let state = inner.with_handle(id, features::read_report_rate)?;
        if let Some(snap) = inner.snapshots.get_mut(id) {
            snap.report_rate = Some(state.clone());
        }
        Ok(state)
    }

    pub fn set_lighting(
        &self,
        id: &str,
        zone: u8,
        rgb: [u8; 3],
        effect: features::LightEffect,
        persist: bool,
    ) -> Result<()> {
        let mut inner = self.inner.lock();
        if inner.demo {
            return Ok(());
        }
        inner.with_handle(id, |h| features::write_lighting(h, zone, rgb, effect, persist))
    }

    /// Full zone description — index, location name and accepted effects.
    pub fn lighting_zones(&self, id: &str) -> Result<Vec<features::ZoneInfo>> {
        let mut inner = self.inner.lock();
        if inner.demo {
            // Mirror a two-zone mouse so the UI is exercisable without hardware.
            let count = inner.snapshots.get(id).map(|s| s.lighting_zones).unwrap_or(0);
            return Ok((0..count)
                .map(|index| features::ZoneInfo {
                    index,
                    location: index as u16 + 1,
                    location_name: features::zone_location_name(index as u16 + 1).to_string(),
                    effects: vec![0x00, 0x01, 0x03, 0x0a],
                })
                .collect());
        }
        inner.with_handle(id, features::read_zones)
    }

    /// Reads every sector of onboard memory and writes it to a timestamped file.
    ///
    /// Always taken before the first write to a device: a bad sector write can
    /// leave an onboard profile unusable, and this is what makes that reversible.
    pub fn backup_onboard(&self, id: &str) -> Result<std::path::PathBuf> {
        let mut inner = self.inner.lock();
        let (name, pid) = inner
            .snapshots
            .get(id)
            .map(|s| (s.name.clone(), s.product_id))
            .unwrap_or_default();
        let backup = inner.with_handle(id, |h| crate::hidpp::onboard::backup(h, &name, pid))?;
        write_backup(&backup)
    }

    /// The device's onboard profiles, decoded.
    pub fn read_onboard_profiles(
        &self,
        id: &str,
    ) -> Result<(crate::hidpp::onboard::OnboardInfo, Vec<crate::hidpp::onboard::Profile>)> {
        use crate::hidpp::onboard;
        let mut inner = self.inner.lock();
        inner.with_handle(id, |h| {
            let info = onboard::read_info(h)?;
            let size = info.sector_size as usize;
            let directory = onboard::parse_directory(&onboard::read_sector(h, 0, size, true)?);

            let mut profiles = Vec::new();
            for entry in directory.iter().filter(|e| e.enabled) {
                let raw = onboard::read_sector(h, entry.sector, size, true)?;
                profiles.push(onboard::parse_profile(entry.sector, &raw, info.button_count)?);
            }
            Ok((info, profiles))
        })
    }

    /// Renders the given macro assignments into the device's onboard memory.
    ///
    /// Rebuilds the macro sector from `assignments` in full, then repoints the
    /// listed buttons. Buttons not mentioned are left exactly as they were.
    pub fn apply_onboard_macros(
        &self,
        id: &str,
        assignments: Vec<crate::hidpp::onboard::MacroAssignment>,
    ) -> Result<()> {
        use crate::hidpp::onboard;
        let mut inner = self.inner.lock();
        if inner.demo {
            return Ok(());
        }
        inner.with_handle(id, |h| {
            let info = onboard::read_info(h)?;
            let size = info.sector_size as usize;
            let directory = onboard::parse_directory(&onboard::read_sector(h, 0, size, true)?);
            let profile = directory
                .iter()
                .position(|e| e.enabled)
                .ok_or_else(|| Error::other("the device has no enabled onboard profile"))?;
            let sector = directory[profile].sector;
            let macro_sector = onboard::macro_sector_for(&info, profile);
            onboard::apply_macros(h, sector, macro_sector, &assignments, &info)
        })
    }

    /// Puts every sector of a backup file back onto the device.
    pub fn restore_onboard(&self, id: &str, path: &std::path::Path) -> Result<usize> {
        use crate::hidpp::onboard;
        let text = std::fs::read_to_string(path)
            .map_err(|e| Error::other(format!("could not read {}: {e}", path.display())))?;
        let backup: onboard::MemoryBackup = serde_json::from_str(&text)
            .map_err(|e| Error::other(format!("{} is not a valid backup: {e}", path.display())))?;

        let mut inner = self.inner.lock();
        let product_id = inner.snapshots.get(id).map(|s| s.product_id).unwrap_or(0);
        if product_id == 0 || backup.product_id != product_id {
            return Err(Error::other(format!(
                "backup is for product id {:04x}, but the connected device is {:04x}; refusing to restore",
                backup.product_id, product_id
            )));
        }
        inner.with_handle(id, |h| {
            let info = onboard::read_info(h)?;
            let b = &backup.info;
            if b.memory_model != info.memory_model
                || b.profile_format != info.profile_format
                || b.macro_format != info.macro_format
                || b.sector_count != info.sector_count
                || b.sector_size != info.sector_size
            {
                return Err(Error::other("backup memory layout does not match the connected device; refusing to restore"));
            }
            if backup.sectors.len() != info.sector_count as usize {
                return Err(Error::other(format!(
                    "backup has {} sectors, the device has {}; refusing to restore",
                    backup.sectors.len(),
                    info.sector_count
                )));
            }
            // Decode and size-check every sector before writing any of them.
            let mut decoded = Vec::with_capacity(backup.sectors.len());
            for (sector, hex) in backup.sectors.iter().enumerate() {
                let bytes = onboard::decode_hex(hex)?;
                if bytes.len() != info.sector_size as usize {
                    return Err(Error::other(format!(
                        "backup sector {sector} is {} bytes, expected {}; refusing to restore",
                        bytes.len(),
                        info.sector_size
                    )));
                }
                decoded.push(bytes);
            }
            let mut written = 0;
            for (sector, bytes) in decoded.iter().enumerate() {
                // Sector 0 is the directory; restoring it last would be safer,
                // but the device rejects an inconsistent directory anyway.
                onboard::write_sector(h, sector as u16, bytes)?;
                written += 1;
            }
            Ok(written)
        })
    }

    /// Per-key colours by LED id (0x8081).
    pub fn set_per_key(&self, id: &str, leds: &[(u8, [u8; 3])]) -> Result<()> {
        self.set_per_key_frame(id, leds, true)
    }

    /// One animation frame; `take_over` only for the first.
    pub fn set_per_key_frame(&self, id: &str, leds: &[(u8, [u8; 3])], take_over: bool) -> Result<()> {
        let mut inner = self.inner.lock();
        if inner.demo {
            return Ok(());
        }
        inner.with_handle(id, |h| features::write_per_key_frame(h, leds, take_over))
    }

    /// G HUB's on-board memory slots: each profile slot, whether it can be
    /// cycled to, and which one the device is running.
    pub fn onboard_slots(&self, id: &str) -> Result<Vec<OnboardSlot>> {
        use crate::hidpp::onboard;
        let mut inner = self.inner.lock();
        inner.with_handle(id, |h| {
            let info = onboard::read_info(h)?;
            let dir = onboard::parse_directory(&onboard::read_sector(h, 0, info.sector_size as usize, true)?);
            let idx = h.feature_index(onboard::ID)?;
            let current = h.call(idx, onboard::FN_GET_CURRENT_PROFILE, &[], ReportKind::Long).map(|p| p.param_u16(0)).ok();
            Ok(dir
                .iter()
                .enumerate()
                .map(|(i, e)| OnboardSlot { index: i as u8, sector: e.sector, enabled: e.enabled, active: current == Some(e.sector) })
                .collect())
        })
    }

    /// Enables or disables one slot in the directory (sector 0). The last
    /// enabled slot cannot be disabled. Backs up first.
    pub fn set_onboard_slot_enabled(&self, id: &str, index: u8, enabled: bool) -> Result<()> {
        use crate::hidpp::onboard;
        let mut inner = self.inner.lock();
        inner.ensure_backup(id)?;
        inner.with_handle(id, |h| {
            let info = onboard::read_info(h)?;
            let size = info.sector_size as usize;
            let mut dir = onboard::read_sector(h, 0, size, true)?;
            let entries = onboard::parse_directory(&dir);
            let at = index as usize;
            if at >= entries.len() {
                return Err(Error::other(format!("slot {} does not exist", index + 1)));
            }
            if !enabled && entries.iter().enumerate().all(|(i, e)| i == at || !e.enabled) {
                return Err(Error::other("at least one on-board slot has to stay enabled"));
            }
            dir[at * 4 + 2] = enabled as u8;
            onboard::write_sector(h, 0, &dir)
        })
    }

    /// Writes DPI, lighting and plain button bindings into one slot.
    /// Buttons not listed, and every macro, stay as they are. Backs up first.
    pub fn write_onboard_slot(
        &self,
        id: &str,
        index: u8,
        dpi: Option<(Vec<u16>, u8, u8, Option<u32>)>,
        leds: &[(u8, u8, [u8; 10])],
        buttons: &[(u8, crate::hidpp::onboard::Button)],
    ) -> Result<()> {
        use crate::hidpp::onboard;
        let mut inner = self.inner.lock();
        if inner.demo {
            return Ok(());
        }
        inner.ensure_backup(id)?;
        inner.with_handle(id, |h| {
            let info = onboard::read_info(h)?;
            let size = info.sector_size as usize;
            let dir = onboard::parse_directory(&onboard::read_sector(h, 0, size, true)?);
            let sector = dir
                .get(index as usize)
                .map(|e| e.sector)
                .ok_or_else(|| Error::other(format!("slot {} does not exist", index + 1)))?;
            if let Some((stages, default, shift, rate)) = &dpi {
                if !stages.is_empty() {
                    onboard::write_dpi_table(h, sector, stages, *default, *shift, *rate, &info)?;
                }
            }
            if !leds.is_empty() && onboard::leds_writable(&info) {
                onboard::write_leds(h, sector, leds, &info)?;
            }
            if !buttons.is_empty() {
                let mut raw = onboard::read_sector(h, sector, size, true)?;
                for (i, b) in buttons {
                    if *i < info.button_count {
                        let at = onboard::button_offset(*i, false);
                        raw[at..at + 4].copy_from_slice(&b.encode());
                    }
                }
                onboard::write_sector(h, sector, &raw)?;
            }
            Ok(())
        })?;
        inner.with_handle(id, reload_onboard_profile)
    }

    /// The MR key's LED, for recording feedback.
    pub fn set_mr_led(&self, id: &str, on: bool) {
        let mut inner = self.inner.lock();
        let Some(mr) = inner.mkeys.get(id).and_then(|m| m.mr) else { return };
        let _ = inner.with_handle(id, |h| h.call(mr, features::mr::FN_SET_LED, &[on as u8], ReportKind::Long).map(|_| ()));
    }

    /// The keyboard's current M-state (1-3), for binding a recording to it.
    pub fn m_state(&self, id: &str) -> u8 {
        self.inner.lock().mkeys.get(id).map(|m| m.state).unwrap_or(1)
    }

    /// Game Mode: disables exactly these HID keyboard usages (0x4522).
    pub fn set_disabled_keys(&self, id: &str, usages: &[u8]) -> Result<()> {
        let mut inner = self.inner.lock();
        if inner.demo {
            return Ok(());
        }
        inner.with_handle(id, |h| features::set_disabled_keys(h, usages))
    }

    pub fn enumerate_features(&self, id: &str) -> Result<Vec<(u16, u8, u8)>> {
        let mut inner = self.inner.lock();
        inner.with_handle(id, |h| h.enumerate_features())
    }
}

impl Inner {
    /// Makes sure a backup of the onboard memory exists before it is written:
    /// one on disk, from any session, is enough.
    fn ensure_backup(&mut self, id: &str) -> Result<()> {
        if self.backed_up_devices.contains(id) {
            return Ok(());
        }
        let product_id = self.snapshots.get(id).map(|s| s.product_id).unwrap_or(0);
        if !has_backup(product_id) {
            let backup = self.with_handle(id, |h| crate::hidpp::onboard::backup(h, id, product_id))?;
            write_backup(&backup)?;
        }
        self.backed_up_devices.insert(id.to_string());
        Ok(())
    }

    /// Writes the whole onboard button table, unless it already holds these
    /// assignments. False when it could not be written.
    fn write_onboard_buttons(&mut self, id: &str, assignments: &[Assignment], macros: &[MacroDef]) -> bool {
        // Flash is written only when the table actually changed.
        let fingerprint = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            serde_json::to_string(assignments).unwrap_or_default().hash(&mut h);
            serde_json::to_string(macros).unwrap_or_default().hash(&mut h);
            h.finish()
        };
        // Every id the device goes by, for its factory table (see below).
        let ids: Vec<u16> = self
            .snapshots
            .get(id)
            .map(|s| s.model_ids.iter().copied().chain([s.product_id]).collect())
            .unwrap_or_default();
        // With nothing assigned the table goes back to the factory one, so a
        // binding removed in OpenGHub leaves the device too. Without a backup
        // to take that table from, nothing is written. (Unchanged sectors are
        // never rewritten, so this costs no flash.)
        let no_factory = assignments.is_empty() && factory_buttons(&ids, 1).is_empty();
        if no_factory || self.onboard_written.get(id) == Some(&fingerprint) {
            return true;
        }
        {
            use crate::hidpp::onboard;
            if let Err(e) = self.ensure_backup(id) {
                log::warn!("{id}: no backup, so the onboard button table was not written: {e}");
                return false;
            }
            let is_mouse = self.snapshots.get(id).map(|s| s.kind == DeviceKind::Mouse).unwrap_or(false);
            let result = self.with_handle(id, |h| {
                let info = onboard::read_info(h)?;
                let size = info.sector_size as usize;
                let directory = onboard::parse_directory(&onboard::read_sector(h, 0, size, true)?);
                let profile = directory
                    .iter()
                    .position(|e| e.enabled)
                    .ok_or_else(|| Error::other("the device has no enabled onboard profile"))?;
                let sector = directory[profile].sector;
                let macro_sector = onboard::macro_sector_for(&info, profile);

                // The whole table is written every time: assigned buttons get
                // their descriptor, every other button its factory default.
                // Writing only the assigned ones let stale bindings pile up
                // across profiles (a left click pointing at a dead macro).
                let count = info.button_count as usize;
                let factory = factory_buttons(&ids, count);
                let mut buttons: Vec<(u8, bool, onboard::Button)> = Vec::new();
                let mut macro_assignments: Vec<onboard::MacroAssignment> = Vec::new();
                let mut covered = vec![false; count];
                let mut covered_shift = vec![false; count];
                for a in assignments {
                    let shifted = a.control.contains(":gshift");
                    let Some(index) = remap::button_index(&a.control) else { continue };
                    let Some(action) = remap::action_for(a, macros) else { continue };
                    if (index as usize) >= count {
                        continue;
                    }
                    let done = if shifted { &mut covered_shift } else { &mut covered };
                    match action {
                        Action::Macro(steps) => {
                            macro_assignments.push(onboard::MacroAssignment { button: index, steps, shifted });
                            done[index as usize] = true;
                        }
                        other => {
                            if let Some(b) = other.onboard_button(None) {
                                buttons.push((index, shifted, b));
                                done[index as usize] = true;
                            }
                        }
                    }
                }
                for (i, done) in covered.iter().enumerate() {
                    if !done {
                        if let Some(b) = factory.get(i) {
                            buttons.push((i as u8, false, *b));
                        }
                    }
                }
                // The G-Shift layer defaults to "unassigned", as the factory table has it.
                for (i, done) in covered_shift.iter().enumerate() {
                    if !done {
                        buttons.push((i as u8, true, onboard::Button::Disabled));
                    }
                }
                // Same guard as the software plan: something must be the left
                // click. Mice only — on a keyboard button 0 is G1, not a click.
                let has_primary = buttons.iter().any(|(_, sh, b)| !sh && matches!(b, onboard::Button::Mouse { mask: 1 }));
                if is_mouse && !has_primary && count > 0 {
                    buttons.retain(|(i, sh, _)| *sh || *i != 0);
                    macro_assignments.retain(|m| m.shifted || m.button != 0);
                    buttons.push((0, false, onboard::Button::Mouse { mask: 1 }));
                }
                onboard::apply_buttons(h, sector, macro_sector, &buttons, &macro_assignments, &info)
            });
            match result {
                Ok(()) => {
                    self.onboard_written.insert(id.to_string(), fingerprint);
                    true
                }
                Err(e) => {
                    log::warn!("{id}: onboard button table not written: {e}");
                    false
                }
            }
        }
    }

    /// Whether assignments on this device go through `0x1B04`. Devices with a
    /// button spy or G-keys report through those.
    fn reprog_wanted(&self, id: &str) -> bool {
        self.snapshots.get(id).is_some_and(|s| s.capabilities.reprog_controls)
            && self.handles.get(id).is_some_and(|h| {
                h.known_index(features::button_spy::ID).is_none() && h.known_index(features::gkeys::ID).is_none()
            })
    }

    /// Diverts the assigned `0x1B04` controls and gives the others back.
    fn apply_reprog(&mut self, id: &str, assignments: &[Assignment], macros: &[MacroDef]) -> Result<()> {
        let mut plan = Plan::build(assignments, macros, 0);
        let before = self.reprog.get(id).map(|(_, cids)| cids.clone()).unwrap_or_default();
        if plan.cid_actions.is_empty() && before.is_empty() {
            return Ok(());
        }
        let wanted: Vec<u16> = plan.cid_actions.keys().copied().collect();
        let (index, diverted) = self.with_handle(id, |h| {
            let index = h.feature_index(features::reprog::ID)?;
            for cid in before.iter().filter(|c| !wanted.contains(c)) {
                features::set_control_reporting(h, *cid, Some(false), None, 0)?;
            }
            let mut diverted = Vec::new();
            for cid in wanted {
                // Refused for controls that cannot be diverted, such as the
                // left click; the rest still work. Sent even when already
                // diverted: the device forgets it when it sleeps.
                match features::set_control_reporting(h, cid, Some(true), None, 0) {
                    Ok(()) => diverted.push(cid),
                    Err(e @ Error::Protocol(_)) => {
                        log::warn!("{id}: {} cannot be reassigned: {e}", features::cid_label(cid));
                    }
                    Err(e) => return Err(e),
                }
            }
            Ok((index, diverted))
        })?;
        if diverted.is_empty() {
            self.reprog.remove(id);
            self.plans.remove(id);
            return Ok(());
        }
        // Keep what is held down, so its release is still seen as one.
        if let Some(old) = self.plans.get(id) {
            plan.cid_pressed = old.cid_pressed.clone();
        }
        self.plans.insert(id.to_string(), plan);
        self.reprog.insert(id.to_string(), (index, diverted));
        Ok(())
    }

    /// Everything a device sent on its own since the last call, after noting
    /// whether it asked to be configured again. `None` without a handle.
    fn take_events(&mut self, id: &str) -> Option<Vec<hidpp::Packet>> {
        let handle = self.handles.get_mut(id)?;
        let events = handle.poll_events();
        // Heard from again after it was given up on: it slept, or was off.
        if let Some(snap) = self.snapshots.get_mut(id).filter(|s| !s.online && !events.is_empty()) {
            snap.online = true;
            self.reconfigure.insert(id.to_string());
        }
        if let Some(status) = handle.known_index(features::WIRELESS_STATUS_ID) {
            if events.iter().any(|ev| features::wants_reconfiguration(ev, status)) {
                self.reconfigure.insert(id.to_string());
            }
        }
        Some(events)
    }

    /// Drops everything kept about devices that are not in `present`.
    fn forget_missing(&mut self, present: &[String]) {
        self.handles.retain(|id, _| present.contains(id));
        self.wheels.retain(|id, _| present.contains(id));
        self.plans.retain(|id, _| present.contains(id));
        self.spy_index.retain(|id, _| present.contains(id));
        self.gkey_index.retain(|id, _| present.contains(id));
        self.onboard_written.retain(|id, _| present.contains(id));
        self.onboard_synced.retain(|id, _| present.contains(id));
        self.reprog.retain(|id, _| present.contains(id));
        self.reconfigure.retain(|id| present.contains(id));
        self.keep_alive.retain(|id, _| present.contains(id));
        self.snapshots.retain(|id, _| present.contains(id));
        self.aliases.retain(|_, id| present.contains(id));
    }

    fn ordered_snapshots(&self) -> Vec<DeviceSnapshot> {
        self.order.iter().filter_map(|id| self.snapshots.get(id).cloned()).collect()
    }

    fn refresh(&mut self) {
        if self.demo {
            self.load_demo();
            return;
        }
        let Some(api) = self.api.as_mut() else {
            return;
        };
        {
            let _turn = hidpp::HIDAPI_LOCK.lock();
            if let Err(e) = api.refresh_devices() {
                log::warn!("hid refresh failed: {e}");
            }
        }

        let endpoints = hidpp::enumerate(api);
        let found_endpoints = !endpoints.is_empty() || !wheel::enumerate(api).is_empty();
        // Names of devices we could see but not open, so the UI can name them.
        let mut unopenable: Vec<String> = Vec::new();
        let mut seen: Vec<String> = Vec::new();

        let mut jobs: Vec<ScanJob> = Vec::with_capacity(endpoints.len());
        for endpoint in &endpoints {
            // Two receivers of one model: tell their children apart by port.
            let twin = endpoint.is_receiver
                && endpoints.iter().filter(|e| e.is_receiver && e.address.product_id == endpoint.address.product_id).count() > 1;
            let port = if twin { hidpp::usb_port(&endpoint.address.path) } else { None };
            let indices = if endpoint.is_receiver { &RECEIVER_CHILD_INDICES[..] } else { &[hidpp::DEVICE_INDEX_WIRED][..] };
            let mut job = ScanJob { endpoint: endpoint.clone(), port, known: HashMap::new(), skip: Vec::new() };
            for index in indices {
                let address = DeviceAddress { device_index: *index, port: job.port.clone(), ..endpoint.address.clone() };
                let address_id = address.id();
                let Some(id) = self.aliases.get(&address_id).cloned() else { continue };
                // Known connection: its handle is reused under the device's id.
                match self.handles.get(&id).map(|h| h.address == address) {
                    Some(true) => {
                        let handle = self.handles.remove(&id).expect("checked");
                        let snapshot = self
                            .snapshots
                            .remove(&id)
                            .unwrap_or_else(|| DeviceSnapshot::placeholder(&address, String::new(), DeviceKind::Other));
                        job.known.insert(*index, (id, handle, snapshot));
                    }
                    Some(false) if self.handles[&id].address.id() != address_id => {
                        self.aliases.remove(&address_id);
                        job.skip.push(*index);
                    }
                    // Same address on another node (replugged), or no handle.
                    _ => {
                        self.handles.remove(&id);
                        self.aliases.remove(&address_id);
                    }
                }
            }
            jobs.push(job);
        }

        // Endpoints are independent, so a slow one does not hold up the rest.
        let shared: &HidApi = api;
        let scans: Vec<Result<Vec<Found>>> = std::thread::scope(|scope| {
            let threads: Vec<_> = jobs.into_iter().map(|job| scope.spawn(move || scan_endpoint(shared, job))).collect();
            threads
                .into_iter()
                .map(|t| t.join().unwrap_or_else(|_| Err(Error::other("the device scan panicked"))))
                .collect()
        });

        for (endpoint, scan) in endpoints.iter().zip(scans) {
            let found = match scan {
                Ok(found) => found,
                Err(err) => {
                    log::debug!("cannot open {}: {err}", endpoint.address.path);
                    let label = endpoint
                        .hid_product
                        .clone()
                        .or_else(|| registry::name_for(endpoint.address.product_id).map(str::to_owned))
                        .unwrap_or_else(|| format!("{:04x}", endpoint.address.product_id));
                    if !unopenable.contains(&label) {
                        unopenable.push(label);
                    }
                    continue;
                }
            };
            for Found { id, handle, mut snapshot } in found {
                let address_id = handle.address.id();
                let id = id.unwrap_or_else(|| {
                    device_identity(&snapshot).filter(|id| !seen.contains(id)).unwrap_or_else(|| address_id.clone())
                });
                if let Some(old) = self.snapshots.remove(&id) {
                    // Same device, new connection: keep what is not re-read.
                    snapshot.onboard_mode = snapshot.onboard_mode.or(old.onboard_mode);
                }
                snapshot.id = id.clone();
                self.aliases.retain(|_, v| *v != id);
                self.aliases.insert(address_id, id.clone());
                self.handles.insert(id.clone(), handle);
                self.snapshots.insert(id.clone(), snapshot);
                seen.push(id);
            }
        }

        // Classic wheels: no HID++, no ping — open the joystick interface.
        for endpoint in wheel::enumerate(api) {
            let id = format!("046d:{:04x}:wheel", endpoint.model.product_id);
            if !self.wheels.contains_key(&id) {
                match WheelHandle::open(api, &endpoint) {
                    Ok(h) => {
                        log::info!("wheel {} on {}", endpoint.model.name, endpoint.path);
                        self.wheels.insert(id.clone(), h);
                    }
                    Err(err) => {
                        log::debug!("cannot open wheel {}: {err}", endpoint.path);
                        let label = endpoint.hid_product.clone().unwrap_or_else(|| endpoint.model.name.to_string());
                        if !unopenable.contains(&label) {
                            unopenable.push(label);
                        }
                        continue;
                    }
                }
            }
            let handle = &self.wheels[&id];
            let mut snapshot = self
                .snapshots
                .remove(&id)
                .unwrap_or_else(|| DeviceSnapshot::wheel_placeholder(handle, endpoint.hid_product.clone()));
            if let Some(info) = snapshot.wheel.as_mut() {
                info.driver_running = handle.bridge_running();
            }
            self.snapshots.insert(id.clone(), snapshot);
            seen.push(id);
        }

        // Drop anything that disappeared, preserving the order of what remains.
        self.forget_missing(&seen);
        self.order = seen;

        if self.order.is_empty() {
            // Nothing usable. Work out *why* — the fix is completely different
            // for "no Logitech gear" versus "gear is there but root-only".
            let reason = if !found_endpoints {
                EmptyReason::NoHardware
            } else if !unopenable.is_empty() {
                EmptyReason::PermissionDenied { devices: unopenable }
            } else {
                EmptyReason::NoResponse
            };
            self.empty_reason = Some(reason.clone());
            if !self.headless {
                log::info!("no HID++ devices available ({reason:?}) — falling back to demo devices");
                self.demo = true;
                self.load_demo();
            }
        } else {
            self.empty_reason = None;
        }
    }

    fn refresh_one(&mut self, id: &str) -> Result<DeviceSnapshot> {
        if self.demo {
            return self.snapshots.get(id).cloned().ok_or(Error::NotConnected);
        }
        let mut snapshot = self.snapshots.get(id).cloned().ok_or(Error::NotConnected)?;
        let handle = self.handles.get_mut(id).ok_or(Error::NotConnected)?;
        read_dynamic_state(handle, &mut snapshot);
        self.snapshots.insert(id.to_string(), snapshot.clone());
        Ok(snapshot)
    }

    fn with_handle<T>(&mut self, id: &str, f: impl FnOnce(&mut Handle) -> Result<T>) -> Result<T> {
        let result = match self.handles.get_mut(id) {
            Some(handle) => f(handle),
            None => Err(Error::NotConnected),
        };
        // Moved between cable and receiver: the old path is gone ("no such
        // device") or answers "busy" for the device that left it. Find the
        // device again — its id does not change — so the next call reaches it.
        if matches!(&result, Err(e) if connection_lost(e)) {
            log::info!("{id}: connection changed, rescanning");
            self.handles.remove(id);
            self.aliases.retain(|_, v| v != id);
            self.refresh();
            if self.handles.contains_key(id) {
                // A new connection starts without our settings.
                self.reconfigure.insert(id.to_string());
            }
            return result;
        }
        if let Err(Error::NotConnected) = result {
            self.handles.remove(id);
            if let Some(snap) = self.snapshots.get_mut(id) {
                snap.online = false;
            }
        }
        if let Err(e) = &result {
            if let Some(snap) = self.snapshots.get_mut(id) {
                snap.last_error = Some(e.to_string());
            }
        }
        result
    }

    // -- demo -------------------------------------------------------------

    fn load_demo(&mut self) {
        if self.order.iter().any(|id| self.snapshots.get(id).map(|s| s.demo).unwrap_or(false)) {
            return; // already populated
        }
        let devices = crate::demo::catalogue();
        self.order = devices.iter().map(|d| d.id.clone()).collect();
        self.snapshots = devices.into_iter().map(|d| (d.id.clone(), d)).collect();
    }

    fn demo_battery(&mut self, id: &str) -> Option<BatteryState> {
        let snap = self.snapshots.get_mut(id)?;
        let battery = snap.battery.as_mut()?;
        // Drift slowly so the UI's live updates are visibly working.
        battery.percentage = match battery.status {
            features::ChargeStatus::Charging => (battery.percentage + 1).min(100),
            _ => battery.percentage.saturating_sub(1).max(1),
        };
        Some(battery.clone())
    }

    fn demo_set_dpi(&mut self, id: &str, dpi: u16) -> Result<DpiState> {
        let snap = self.snapshots.get_mut(id).ok_or(Error::NotConnected)?;
        let state = snap.dpi.as_mut().ok_or(Error::UnsupportedFeature(features::dpi::ID))?;
        state.current = dpi.clamp(state.min.max(1), state.max.max(1));
        Ok(state.clone())
    }

    fn demo_set_rate(&mut self, id: &str, hz: u32) -> Result<ReportRateState> {
        let snap = self.snapshots.get_mut(id).ok_or(Error::NotConnected)?;
        let state = snap
            .report_rate
            .as_mut()
            .ok_or(Error::UnsupportedFeature(features::report_rate::ID))?;
        if let Some(best) = state.available_hz.iter().copied().min_by_key(|v| v.abs_diff(hz)) {
            state.current_hz = best;
        }
        Ok(state.clone())
    }
}

/// Fills in everything about a device: identity first, then live state.
/// The factory button descriptors for a product, read from the oldest backup
/// OpenGHub took of it — the first backup happens before the first write, so
/// it is the table the mouse shipped with. Empty when there is no backup.
/// The button table of the oldest backup of any of `product_ids` — the state
/// before OpenGHub first wrote anything. A device has one id per connection
/// (a G915 is `c33e` wired and `b354` wireless), and the oldest backup may
/// have been taken under either.
pub fn factory_buttons(product_ids: &[u16], count: usize) -> Vec<crate::hidpp::onboard::Button> {
    use crate::hidpp::onboard::{self, Button, BUTTONS_OFFSET};
    let Some(dir) = crate::artwork::dir().parent().map(|d| d.join("backups")) else {
        return vec![];
    };
    // `<pid>-<unix seconds>.json`; the oldest stamp wins across ids.
    let stamp_of = |p: &std::path::Path| -> Option<(u64, u16)> {
        let name = p.file_stem()?.to_str()?;
        let (pid, stamp) = name.split_once('-')?;
        let pid = u16::from_str_radix(pid, 16).ok()?;
        product_ids.contains(&pid).then_some(())?;
        Some((stamp.parse().ok()?, pid))
    };
    let oldest = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter_map(|p| stamp_of(&p).map(|s| (s, p)))
                .min_by_key(|(s, _)| s.0)
                .map(|(_, p)| p)
        })
        .ok()
        .flatten();
    let Some(oldest) = oldest else {
        return vec![];
    };
    let Ok(text) = std::fs::read_to_string(oldest) else {
        return vec![];
    };
    let Ok(backup) = serde_json::from_str::<onboard::MemoryBackup>(&text) else {
        return vec![];
    };
    let unhex = |h: &str| -> Vec<u8> { (0..h.len()).step_by(2).filter_map(|i| u8::from_str_radix(&h[i..i + 2], 16).ok()).collect() };
    let Some(dir_sector) = backup.sectors.first() else {
        return vec![];
    };
    let directory = onboard::parse_directory(&unhex(dir_sector));
    let Some(entry) = directory.iter().find(|e| e.enabled) else {
        return vec![];
    };
    let Some(profile) = backup.sectors.get(entry.sector as usize) else {
        return vec![];
    };
    let bytes = unhex(profile);
    (0..count)
        .filter_map(|i| {
            let at = BUTTONS_OFFSET + i * 4;
            bytes.get(at..at + 4).map(|b| Button::decode([b[0], b[1], b[2], b[3]]))
        })
        .collect()
}

/// Makes the device re-read its profile after a sector write: a round trip
/// through host mode reloads it. Only done when the device is in onboard mode.
fn reload_onboard_profile(h: &mut Handle) -> Result<()> {
    if matches!(features::read_onboard_mode(h), Ok(features::onboard::MODE_ONBOARD)) {
        features::write_onboard_mode(h, features::onboard::MODE_HOST)?;
        features::write_onboard_mode(h, features::onboard::MODE_ONBOARD)?;
    }
    Ok(())
}

/// Whether a readable backup of this product's memory is on disk.
fn has_backup(product_id: u16) -> bool {
    let prefix = format!("{product_id:04x}-");
    let Some(dir) = crate::artwork::dir().parent().map(|d| d.join("backups")) else { return false };
    let Ok(entries) = std::fs::read_dir(dir) else { return false };
    entries.flatten().any(|e| {
        e.file_name().to_str().is_some_and(|n| n.starts_with(&prefix))
            && std::fs::read_to_string(e.path())
                .ok()
                .and_then(|t| serde_json::from_str::<crate::hidpp::onboard::MemoryBackup>(&t).ok())
                .is_some_and(|b| b.sectors.len() == b.info.sector_count as usize)
    })
}

/// Writes an onboard-memory backup to the data directory and returns its path.
pub fn write_backup(backup: &crate::hidpp::onboard::MemoryBackup) -> Result<std::path::PathBuf> {
    let dir = crate::artwork::dir()
        .parent()
        .map(|d| d.join("backups"))
        .ok_or_else(|| Error::other("could not resolve the data directory"))?;
    std::fs::create_dir_all(&dir)
        .map_err(|e| Error::other(format!("could not create {}: {e}", dir.display())))?;
    // Identical to the newest backup of this product: nothing new to keep.
    let prefix = format!("{:04x}-", backup.product_id);
    let newest = std::fs::read_dir(&dir).ok().and_then(|rd| {
        rd.flatten()
            .map(|e| e.path())
            .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(&prefix)))
            .max()
    });
    if let Some(path) = newest {
        let same = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<crate::hidpp::onboard::MemoryBackup>(&t).ok())
            .is_some_and(|old| old.sectors == backup.sectors);
        if same {
            return Ok(path);
        }
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let path = dir.join(format!("{:04x}-{stamp}.json", backup.product_id));
    let json = serde_json::to_string_pretty(backup)
        .map_err(|e| Error::other(format!("could not serialise the backup: {e}")))?;
    std::fs::write(&path, json)
        .map_err(|e| Error::other(format!("could not write {}: {e}", path.display())))?;
    Ok(path)
}

/// The evdev nodes the kernel created for the HID interface behind a hidraw
/// path (`/dev/hidrawN` → `/sys/class/hidraw/hidrawN/device/input/*/event*`).
fn wheel_evdev_nodes(hidraw_path: &str) -> Vec<String> {
    let Some(node) = std::path::Path::new(hidraw_path).file_name().and_then(|n| n.to_str()) else {
        return vec![];
    };
    let input_dir = std::path::PathBuf::from("/sys/class/hidraw").join(node).join("device/input");
    let mut out = Vec::new();
    if let Ok(inputs) = std::fs::read_dir(&input_dir) {
        for input in inputs.flatten() {
            if let Ok(entries) = std::fs::read_dir(input.path()) {
                for e in entries.flatten() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    if name.starts_with("event") {
                        out.push(format!("/dev/input/{name}"));
                    }
                }
            }
        }
    }
    out
}

/// A keyboard's M-key state; see `Inner::mkeys`.
struct MKeys {
    index: Option<u8>,
    /// 0x8030, the MR key.
    mr: Option<u8>,
    count: u8,
    state: u8,
    assignments: Vec<Assignment>,
    macros: Vec<MacroDef>,
}

/// Errors that mean the handle no longer reaches the device.
pub fn connection_lost(e: &Error) -> bool {
    matches!(e, Error::NotConnected | Error::Hid(_))
        || matches!(e, Error::Protocol(p) if p.0 == hidpp::ProtocolError::BUSY)
}

/// A connection-independent id: the device's own highest model id (its wired
/// product id — `c095` for a G502 X PLUS, `c33e` for a G915), in the form a
/// wired connection always had, so existing profiles keep working.
fn device_identity(snapshot: &DeviceSnapshot) -> Option<String> {
    snapshot.model_ids.iter().max().map(|pid| format!("046d:{pid:04x}:255"))
}

/// Whether a device idle for `idle` is due a keep-alive, `since_last` after
/// the previous one. Stops for good once it was idle for `minutes`.
fn keep_alive_due(idle: Duration, since_last: Duration, minutes: u16) -> bool {
    const INTERVAL: Duration = Duration::from_secs(90);
    idle < Duration::from_secs(minutes as u64 * 60) && since_last >= INTERVAL
}

/// Where the last scan is kept, so the window has devices to show at once.
fn snapshot_cache_path() -> Option<std::path::PathBuf> {
    directories::ProjectDirs::from("com", "openghub", "OpenGHub").map(|d| d.cache_dir().join("devices-cache.json"))
}

/// The devices of the last scan; empty when there is no usable cache.
pub fn load_cached_snapshots() -> Vec<DeviceSnapshot> {
    snapshot_cache_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_cached_snapshots(devices: &[DeviceSnapshot]) {
    let Some(path) = snapshot_cache_path() else { return };
    let real: Vec<&DeviceSnapshot> = devices.iter().filter(|d| !d.demo).collect();
    let write = || -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string(&real)?)?;
        std::fs::rename(&tmp, &path)
    };
    if let Err(e) = write() {
        log::debug!("device cache not written: {e}");
    }
}

/// What one endpoint needs scanned, and what is already open on it.
struct ScanJob {
    endpoint: hidpp::Endpoint,
    /// Set when two receivers of one model are attached.
    port: Option<String>,
    /// Device index → the device's id, open handle and last snapshot.
    known: HashMap<u8, (String, Handle, DeviceSnapshot)>,
    /// Slots whose device moved to another connection; left for the next scan.
    skip: Vec<u8>,
}

/// A device that answered.
struct Found {
    /// The id it already had, when the connection was known.
    id: Option<String>,
    handle: Handle,
    snapshot: DeviceSnapshot,
}

/// Scans one endpoint. Fails when the node cannot be opened.
fn scan_endpoint(api: &HidApi, job: ScanJob) -> Result<Vec<Found>> {
    let ScanJob { endpoint, port, mut known, skip } = job;
    let address = |index: u8| DeviceAddress { device_index: index, port: port.clone(), ..endpoint.address.clone() };
    let mut awake: Vec<(Option<(String, DeviceSnapshot)>, Handle)> = Vec::new();

    if endpoint.is_receiver {
        // A receiver is a bridge, not a device: ask its six child slots.
        let slots: Vec<u8> = RECEIVER_CHILD_INDICES.into_iter().filter(|i| !skip.contains(i)).collect();
        for (index, version) in hidpp::ping_slots(api, &endpoint.address.path, &slots)? {
            match known.remove(&index) {
                Some((id, handle, snapshot)) => awake.push((Some((id, snapshot)), handle)),
                None => awake.push((None, Handle::open_known(api, address(index), version)?)),
            }
        }
    } else if !skip.contains(&hidpp::DEVICE_INDEX_WIRED) {
        match known.remove(&hidpp::DEVICE_INDEX_WIRED) {
            Some((id, mut handle, snapshot)) => {
                if handle.ping_fast().is_ok() {
                    awake.push((Some((id, snapshot)), handle));
                }
            }
            None => match Handle::open_for_discovery(api, address(hidpp::DEVICE_INDEX_WIRED)) {
                Ok(handle) => awake.push((None, handle)),
                Err(e @ Error::Hid(_)) => return Err(e),
                Err(e) => log::debug!("{} does not answer: {e}", endpoint.address.path),
            },
        }
    }

    Ok(awake
        .into_iter()
        .map(|(previous, mut handle)| {
            let (id, mut snapshot) = match previous {
                Some((id, snapshot)) => (Some(id), snapshot),
                None => (None, DeviceSnapshot::placeholder(&handle.address, String::new(), DeviceKind::Other)),
            };
            probe(&mut handle, &mut snapshot, &endpoint);
            Found { id, handle, snapshot }
        })
        .collect())
}

fn probe(handle: &mut Handle, snapshot: &mut DeviceSnapshot, endpoint: &hidpp::Endpoint) {
    if let Err(e) = handle.prefetch_features(features::SCANNED) {
        log::debug!("features not looked up ahead: {e}");
    }
    snapshot.model_ids = features::read_model_ids(handle).unwrap_or_default();

    // Through a receiver the address carries the dongle's product id, which
    // identifies neither the model nor its artwork. Prefer what the device says
    // about itself.
    let pid = if endpoint.is_receiver {
        snapshot.model_ids.first().copied().unwrap_or(handle.address.product_id)
    } else {
        handle.address.product_id
    };
    snapshot.product_id = pid;

    if snapshot.name.is_empty() {
        // Curated name first: devices report their full marketing string via
        // 0x0005 ("G502 LIGHTSPEED Wireless Gaming Mouse") where G HUB shows the
        // short form. Unknown hardware still gets a correct name from the device.
        // Try every id the device claims, so a model listed under its wired id
        // is still recognised when it turns up wirelessly.
        snapshot.name = std::iter::once(pid)
            .chain(snapshot.model_ids.iter().copied())
            .find_map(registry::name_for)
            .map(str::to_owned)
            .or_else(|| features::read_device_name(handle).ok())
            .or_else(|| endpoint.hid_product.clone())
            .unwrap_or_else(|| format!("Logitech {pid:04x}"));
    }

    snapshot.kind = features::read_device_type(handle)
        .ok()
        .map(DeviceKind::from_hidpp_type)
        .filter(|k| *k != DeviceKind::Other)
        .or_else(|| {
            std::iter::once(pid)
                .chain(snapshot.model_ids.iter().copied())
                .find_map(registry::kind_for)
        })
        .unwrap_or(DeviceKind::Other);

    snapshot.serial = endpoint.serial.clone();
    snapshot.connection = if endpoint.is_receiver {
        Connection::Receiver
    } else if endpoint.bluetooth {
        Connection::Bluetooth
    } else if handle.address.device_index == hidpp::DEVICE_INDEX_WIRED {
        Connection::Wired
    } else {
        Connection::Wireless
    };
    let (major, minor) = handle.protocol_version;
    snapshot.protocol_version = format!("{major}.{minor}");
    if snapshot.firmware.is_empty() {
        snapshot.firmware = features::read_firmware(handle).unwrap_or_default();
    }
    snapshot.online = true;
    snapshot.demo = false;

    snapshot.capabilities = Capabilities {
        dpi: handle.supports(features::dpi::ID),
        report_rate: handle.supports(features::report_rate::ID)
            || handle.supports(features::report_rate::ID_EXTENDED),
        battery: handle.supports(features::battery::ID_UNIFIED)
            || handle.supports(features::battery::ID_LEVEL_STATUS)
            || handle.supports(features::battery::ID_VOLTAGE),
        lighting: handle.supports(features::lighting::ID_COLOR_LED_EFFECTS)
            || handle.supports(features::lighting::ID_RGB_EFFECTS),
        onboard_memory: handle.supports(0x8100),
        per_key: handle.supports(features::per_key::ID) && snapshot.kind == DeviceKind::Keyboard,
        // Done in software (gamemode.rs), so any keyboard can have it.
        game_mode: snapshot.kind == DeviceKind::Keyboard,
        wheel: false,
        g_keys: read_gkey_count(handle),
        m_keys: handle.supports(features::mkeys::ID),
        reprog_controls: handle.supports(features::reprog::ID),
        backlight: handle.supports(features::backlight::ID),
        fn_inversion: handle.supports(features::fn_inversion::ID),
        smart_shift: handle.supports(features::smart_shift::ID),
        hires_wheel: handle.supports(features::hires_wheel::ID),
        thumb_wheel: handle.supports(features::thumb_wheel::ID),
        haptic: handle.supports(features::haptic::ID),
        multi_host: handle.supports(features::hosts::ID_CHANGE) && handle.supports(features::hosts::ID_INFO),
    };
    // Looked up once here, so `take_events` can recognise its notices.
    handle.supports(features::WIRELESS_STATUS_ID);

    read_dynamic_state(handle, snapshot);
}

/// How many G-keys `0x8010` reports, or 0 without the feature.
fn read_gkey_count(handle: &mut Handle) -> u8 {
    if !handle.supports(features::gkeys::ID) {
        return 0;
    }
    handle
        .feature_index(features::gkeys::ID)
        .and_then(|idx| handle.call(idx, features::gkeys::FN_GET_COUNT, &[], ReportKind::Long))
        .map(|r| r.param(0))
        .unwrap_or_else(|e| {
            log::warn!("G-key count not read: {e}");
            0
        })
}

/// The parts that change while the device is plugged in.
fn read_dynamic_state(handle: &mut Handle, snapshot: &mut DeviceSnapshot) {
    if handle.supports(features::onboard::ID) {
        snapshot.onboard_mode = features::read_onboard_mode(handle).ok().map(|m| m == features::onboard::MODE_ONBOARD);
    }
    snapshot.last_error = None;

    if snapshot.capabilities.battery {
        match features::read_battery(handle) {
            Ok(b) => snapshot.battery = Some(b),
            Err(e) => log::debug!("battery read failed for {}: {e}", snapshot.name),
        }
    }
    if snapshot.capabilities.dpi {
        match features::read_dpi(handle, 0) {
            Ok(d) => snapshot.dpi = Some(d),
            Err(e) => log::debug!("dpi read failed for {}: {e}", snapshot.name),
        }
    }
    if snapshot.capabilities.report_rate {
        match features::read_report_rate(handle) {
            Ok(r) => snapshot.report_rate = Some(r),
            Err(e) => log::debug!("report rate read failed for {}: {e}", snapshot.name),
        }
    }
    if snapshot.capabilities.lighting {
        snapshot.lighting_zones = features::lighting_zone_count(handle).unwrap_or(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_alive_runs_every_ninety_seconds_then_stops() {
        let s = Duration::from_secs;
        assert!(!keep_alive_due(s(10), s(89), 15));
        assert!(keep_alive_due(s(100), s(90), 15));
        assert!(keep_alive_due(s(899), s(90), 15));
        assert!(!keep_alive_due(s(900), s(90), 15), "idle for 15 minutes: let it sleep");
        assert!(!keep_alive_due(s(0), s(1000), 0), "0 switches it off");
    }

    #[test]
    fn snapshots_survive_the_cache_format() {
        let list = crate::demo::catalogue();
        let back: Vec<DeviceSnapshot> = serde_json::from_str(&serde_json::to_string(&list).unwrap()).unwrap();
        assert_eq!(back.len(), list.len());
        assert_eq!(back[0].id, list[0].id);
    }

    #[test]
    fn capabilities_use_the_contract_names() {
        let json = serde_json::to_value(Capabilities::default()).unwrap();
        for key in ["reprogControls", "backlight", "fnInversion", "smartShift", "hiresWheel", "thumbWheel", "haptic", "multiHost"] {
            assert_eq!(json[key], false, "{key}");
        }
    }
}
