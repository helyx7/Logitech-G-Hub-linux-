//! Typed wrappers over the individual HID++ 2.0 features.
//!
//! Each submodule holds the feature id, its function ids and a small set of
//! helpers that turn raw [`Packet`] parameters into ordinary Rust values.

use serde::{Deserialize, Serialize};

use super::{Error, Handle, Packet, ReportKind, Result};

// ---------------------------------------------------------------------------
// 0x0000 Root — always at index 0, resolves every other feature.
// ---------------------------------------------------------------------------
pub mod root {
    pub const ID: u16 = 0x0000;
    /// The Root feature is the one feature whose index is fixed by the spec.
    pub const INDEX: u8 = 0x00;
    pub const FN_GET_FEATURE: u8 = 0x00;
    pub const FN_GET_PROTOCOL_VERSION: u8 = 0x01;
}

// ---------------------------------------------------------------------------
// 0x0001 FeatureSet — enumerate everything the device supports.
// ---------------------------------------------------------------------------
pub mod feature_set {
    pub const ID: u16 = 0x0001;
    pub const FN_GET_COUNT: u8 = 0x00;
    pub const FN_GET_FEATURE_ID: u8 = 0x01;
}

// ---------------------------------------------------------------------------
// 0x0003 DeviceInformation / 0x0005 DeviceNameAndType
// ---------------------------------------------------------------------------
pub mod device_name {
    pub const ID: u16 = 0x0005;
    pub const FN_GET_COUNT: u8 = 0x00;
    pub const FN_GET_NAME: u8 = 0x01;
    pub const FN_GET_TYPE: u8 = 0x02;
}

pub mod device_info {
    pub const ID: u16 = 0x0003;
    pub const FN_GET_DEVICE_INFO: u8 = 0x00;
    pub const FN_GET_FW_INFO: u8 = 0x01;
}

/// One firmware entity from `0x0003` `getFwInfo`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FirmwareInfo {
    /// `main`, `bootloader`, `hardware`, `optical sensor`, … as G HUB labels them.
    pub kind: String,
    /// e.g. `MPM17.00_B0008` — prefix, BCD number.revision, build.
    pub version: String,
    pub active: bool,
}

/// Every firmware entity the device lists. Verified on a G502 LIGHTSPEED:
/// `MPM17.00_B0008` (main, active) and `BOT92.00_B0008` (bootloader).
pub fn read_firmware(h: &mut Handle) -> Result<Vec<FirmwareInfo>> {
    let idx = h.feature_index(device_info::ID)?;
    let count = h.call(idx, device_info::FN_GET_DEVICE_INFO, &[], ReportKind::Long)?.param(0);
    let mut out = Vec::new();
    for e in 0..count.min(8) {
        let p = h.call(idx, device_info::FN_GET_FW_INFO, &[e], ReportKind::Long)?;
        let kind = match p.param(0) {
            0 => "main",
            1 => "bootloader",
            2 => "hardware",
            3 => "touchpad",
            4 => "optical sensor",
            5 => "softdevice",
            6 => "RF companion",
            7 => "factory app",
            8 => "RGB custom effect",
            9 => "motor drive",
            _ => "other",
        };
        let prefix: String = (1..4).map(|i| p.param(i)).filter(|c| c.is_ascii_graphic()).map(|c| c as char).collect();
        let version = format!("{prefix}{:02x}.{:02x}_B{:04x}", p.param(4), p.param(5), p.param_u16(6));
        out.push(FirmwareInfo { kind: kind.into(), version, active: p.param(8) & 1 == 1 });
    }
    Ok(out)
}

/// The device's own product ids, from `0x0003` `getDeviceInfo`.
///
/// Reached through a receiver, the USB product id belongs to the *dongle*, not
/// the device — a G502 on a LIGHTSPEED receiver looks like `0xc539`. `modelId`
/// carries the device's real ids instead: up to three big-endian u16s, one per
/// supported transport, e.g. `407f c08d 0000` for the eQuad and USB ids of the
/// same mouse.
pub fn read_model_ids(h: &mut Handle) -> Result<Vec<u16>> {
    let idx = h.feature_index(device_info::ID)?;
    let reply = h.call(idx, device_info::FN_GET_DEVICE_INFO, &[], ReportKind::Long)?;
    // entityCnt(1) + unitId(4) + transport(2), then modelId(6).
    Ok((0..3).map(|i| reply.param_u16(7 + i * 2)).filter(|id| *id != 0).collect())
}

// ---------------------------------------------------------------------------
// Battery: 0x1000 (level/status), 0x1001 (voltage), 0x1004 (unified)
// ---------------------------------------------------------------------------
pub mod battery {
    pub const ID_LEVEL_STATUS: u16 = 0x1000;
    pub const ID_VOLTAGE: u16 = 0x1001;
    pub const ID_UNIFIED: u16 = 0x1004;

    pub const FN_GET_LEVEL_STATUS: u8 = 0x00;
    pub const FN_GET_CAPABILITY: u8 = 0x01;

    pub const FN_VOLTAGE_GET: u8 = 0x00;

    pub const FN_UNIFIED_GET_CAPABILITIES: u8 = 0x00;
    pub const FN_UNIFIED_GET_STATUS: u8 = 0x01;
}

// ---------------------------------------------------------------------------
// 0x2201 AdjustableDPI
// ---------------------------------------------------------------------------
pub mod dpi {
    pub const ID: u16 = 0x2201;
    pub const FN_GET_SENSOR_COUNT: u8 = 0x00;
    pub const FN_GET_SENSOR_DPI_LIST: u8 = 0x01;
    pub const FN_GET_SENSOR_DPI: u8 = 0x02;
    pub const FN_SET_SENSOR_DPI: u8 = 0x03;
}

// ---------------------------------------------------------------------------
// 0x8060 AdjustableReportRate / 0x8061 ExtendedAdjustableReportRate
// ---------------------------------------------------------------------------
pub mod report_rate {
    pub const ID: u16 = 0x8060;
    pub const FN_GET_LIST: u8 = 0x00;
    pub const FN_GET: u8 = 0x01;
    pub const FN_SET: u8 = 0x02;

    pub const ID_EXTENDED: u16 = 0x8061;
    pub const FN_EXT_GET_CAPABILITIES: u8 = 0x00;
    pub const FN_EXT_GET: u8 = 0x01;
    pub const FN_EXT_SET: u8 = 0x02;

    /// 0x8061 encodes rates as an index into this table (divisors of 8 ms).
    pub const EXTENDED_RATES_HZ: [u32; 7] = [125, 250, 500, 1000, 2000, 4000, 8000];
}

// ---------------------------------------------------------------------------
// 0x8100 OnboardProfiles
// ---------------------------------------------------------------------------
pub mod onboard {
    pub const ID: u16 = 0x8100;
    pub const FN_SET_MODE: u8 = 0x01;
    pub const FN_GET_MODE: u8 = 0x02;

    /// The device runs its own stored profile and owns the LEDs.
    pub const MODE_ONBOARD: u8 = 0x01;
    /// Software drives the device; required before `0x8070` writes are visible.
    pub const MODE_HOST: u8 = 0x02;
}

// ---------------------------------------------------------------------------
// 0x8110 Mouse Button Spy — G HUB's software-mode assignments
// ---------------------------------------------------------------------------
pub mod button_spy {
    pub const ID: u16 = 0x8110;
    pub const FN_GET_NB_OF_BUTTONS: u8 = 0x00;
    pub const FN_START_SPY: u8 = 0x01;
    pub const FN_STOP_SPY: u8 = 0x02;
    pub const FN_GET_REMAPPING: u8 = 0x03;
    pub const FN_SET_REMAPPING: u8 = 0x04;
    /// Event 0: a 16-bit big-endian mask of pressed buttons (bit 0 = button 1).
    pub const EVENT_BUTTON_REPORT: u8 = 0x00;
    /// Remapping a button to this makes the device send no HID action for it,
    /// leaving the spy report as the only trace — which is what software
    /// assignments want.
    pub const NO_HID_ACTION: u8 = 0x00;
}

// ---------------------------------------------------------------------------
// 0x8010 GKeys
// ---------------------------------------------------------------------------
pub mod gkeys {
    pub const ID: u16 = 0x8010;
    pub const FN_GET_COUNT: u8 = 0x00;
    /// `[1]` diverts the G-keys: they stop typing and report
    /// `[mask_lo, mask_hi]` (bit 0 = G1) through function 0 instead. `[0]`
    /// gives them back.
    pub const FN_SOFTWARE_CONTROL: u8 = 0x02;
}

// ---------------------------------------------------------------------------
// 0x8030 MR (macro record key)
// ---------------------------------------------------------------------------
pub mod mr {
    pub const ID: u16 = 0x8030;
    /// `[1]` lights the MR LED, `[0]` puts it out. Presses arrive through
    /// function 0 as `[1]` / `[0]` while the G-keys are in software control.
    pub const FN_SET_LED: u8 = 0x00;
}

// ---------------------------------------------------------------------------
// 0x8020 MKeys
// ---------------------------------------------------------------------------
pub mod mkeys {
    pub const ID: u16 = 0x8020;
    /// `[led_mask]`, bit 0 = M1. Presses arrive through function 0 as
    /// `[mask]` while the G-keys are in software control.
    pub const FN_SET_LEDS: u8 = 0x01;
}

// ---------------------------------------------------------------------------
// 0x4522 DisableKeysByUsage (G HUB's Game Mode)
// ---------------------------------------------------------------------------
pub mod disable_keys {
    pub const ID: u16 = 0x4522;
    pub const FN_GET_CAPABILITIES: u8 = 0x00;
    /// `[usage, …]`, HID keyboard usages, up to 16 per call.
    pub const FN_DISABLE: u8 = 0x01;
    pub const FN_ENABLE_ALL: u8 = 0x03;
}

/// Disables exactly `usages` (everything else enabled). Empty re-enables all.
pub fn set_disabled_keys(h: &mut Handle, usages: &[u8]) -> Result<()> {
    let idx = h.feature_index(disable_keys::ID)?;
    h.call(idx, disable_keys::FN_ENABLE_ALL, &[], ReportKind::Long)?;
    for chunk in usages.chunks(16) {
        h.call(idx, disable_keys::FN_DISABLE, chunk, ReportKind::Long)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 0x8081 PerKeyLighting
// ---------------------------------------------------------------------------
pub mod per_key {
    pub const ID: u16 = 0x8081;
    /// Up to four `[led, r, g, b]`, 0xff-terminated when fewer.
    pub const FN_SET_LEDS: u8 = 0x01;
    /// `[r, g, b, led × up to 13]`, 0xff-terminated when fewer.
    pub const FN_SET_LEDS_ONE_COLOUR: u8 = 0x06;
    /// Shows everything sent since the last commit.
    pub const FN_COMMIT: u8 = 0x07;
    pub const LITTLE_MAX: usize = 4;
    pub const BIG_MAX: usize = 13;
}

/// Sets individual LEDs, by the device's own LED ids, and shows them.
///
/// The keyboard's cluster effects are switched off first so the per-key
/// colours are what shows; this is the sequence OpenRGB's G915 direct mode
/// uses. Keys sharing a colour go in one frame, as that is 13 keys a packet.
pub fn write_per_key(h: &mut Handle, leds: &[(u8, [u8; 3])]) -> Result<()> {
    write_per_key_frame(h, leds, true)
}

/// As [`write_per_key`]; `take_over` false skips switching the clusters off,
/// for the frames of an animation after the first.
pub fn write_per_key_frame(h: &mut Handle, leds: &[(u8, [u8; 3])], take_over: bool) -> Result<()> {
    let idx = h.feature_index(per_key::ID)?;
    // Take the LEDs as for any lighting write, with every cluster off.
    if take_over && (h.supports(lighting::ID_RGB_EFFECTS) || h.supports(lighting::ID_COLOR_LED_EFFECTS)) {
        let count = lighting_zone_count(h).unwrap_or(0);
        for z in 0..count {
            let _ = write_lighting(h, z, [0, 0, 0], LightEffect::Off, false);
        }
    }

    let mut by_colour: Vec<([u8; 3], Vec<u8>)> = Vec::new();
    for (led, rgb) in leds {
        match by_colour.iter_mut().find(|(c, _)| c == rgb) {
            Some((_, list)) => list.push(*led),
            None => by_colour.push((*rgb, vec![*led])),
        }
    }
    let mut singles: Vec<(u8, [u8; 3])> = Vec::new();
    for (rgb, list) in &by_colour {
        for chunk in list.chunks(per_key::BIG_MAX) {
            if chunk.len() <= per_key::LITTLE_MAX {
                singles.extend(chunk.iter().map(|l| (*l, *rgb)));
                continue;
            }
            let mut p = Vec::with_capacity(16);
            p.extend_from_slice(rgb);
            p.extend_from_slice(chunk);
            if chunk.len() < per_key::BIG_MAX {
                p.push(0xff);
            }
            h.call(idx, per_key::FN_SET_LEDS_ONE_COLOUR, &p, ReportKind::Long)?;
        }
    }
    for chunk in singles.chunks(per_key::LITTLE_MAX) {
        let mut p = Vec::with_capacity(16);
        for (led, rgb) in chunk {
            p.push(*led);
            p.extend_from_slice(rgb);
        }
        if chunk.len() < per_key::LITTLE_MAX {
            p.push(0xff);
        }
        h.call(idx, per_key::FN_SET_LEDS, &p, ReportKind::Long)?;
    }
    h.call(idx, per_key::FN_COMMIT, &[], ReportKind::Long)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// 0x8070 ColorLedEffects / 0x8071 RGBEffects
// ---------------------------------------------------------------------------
pub mod lighting {
    pub const ID_COLOR_LED_EFFECTS: u16 = 0x8070;
    pub const FN_GET_INFO: u8 = 0x00;
    pub const FN_GET_ZONE_INFO: u8 = 0x01;
    pub const FN_GET_ZONE_EFFECT_INFO: u8 = 0x02;
    pub const FN_SET_ZONE_EFFECT: u8 = 0x03;
    pub const FN_GET_ZONE_EFFECT: u8 = 0x0e;

    /// 0x8071 answers device, zone and effect queries through one `getInfo`
    /// function: `[zone | 0xff, effect | 0xff, 0]`. Its zone reply carries the
    /// location one byte later than 0x8070's (`[zone, 0, loc_be, count]`).
    pub const ID_RGB_EFFECTS: u16 = 0x8071;
    pub const FN_RGB_GET_INFO: u8 = 0x00;
    pub const FN_RGB_SET_CLUSTER_EFFECT: u8 = 0x01;
    pub const FN_RGB_SW_CONTROL: u8 = 0x05;
    /// `manageSwControl` set: `[1, flags, events]`. Flags `0x03` hands both
    /// the RGB and the power management to the host. The events byte matters
    /// over LIGHTSPEED: a G502 X keeps its own effect with `0x07` and obeys
    /// with `0x05` (OpenRGB's generic value), while a G915 only obeys with
    /// `0x07` (OpenRGB's G915 value). Wired, both accept either.
    pub const SW_CONTROL_SET_MOUSE: [u8; 3] = [0x01, 0x03, 0x05];
    pub const SW_CONTROL_SET_KEYBOARD: [u8; 3] = [0x01, 0x03, 0x07];
    /// `rgbPowerMode` (fn 8): `[0]` reads, `[1, mode]` sets. With power
    /// management handed over, a wireless G915 sat in mode 2 and showed only
    /// its logo; mode 1 lights everything.
    pub const FN_RGB_POWER_MODE: u8 = 0x08;
    pub const POWER_MODE_ON: u8 = 0x01;
    /// 0x8040 BrightnessControl, which G915-class keyboards have.
    pub const ID_BRIGHTNESS: u16 = 0x8040;

    /// Effect ids, as reported by `getZoneEffectInfo`. Note breathing is `0x0a`,
    /// not `0x02` — the ids are not contiguous.
    pub const EFFECT_OFF: u8 = 0x00;
    pub const EFFECT_FIXED: u8 = 0x01;
    pub const EFFECT_CYCLE: u8 = 0x03;
    pub const EFFECT_BREATHING: u8 = 0x0a;
    /// Keyboards: a colour wave across the keys (G HUB's COLORWAVE).
    pub const EFFECT_WAVE: u8 = 0x04;
    /// Keyboards: colour spreading from each pressed key (G HUB's RIPPLE).
    pub const EFFECT_RIPPLE: u8 = 0x0b;

    /// Passed as the zone index to mean "every zone on the device".
    pub const ALL_ZONES: u8 = 0xff;

    /// Trailing byte of `setZoneEffect`: 0 applies to RAM only (lost on replug),
    /// 1 also writes the device's flash so it survives a power cycle.
    pub const PERSIST_RAM: u8 = 0x00;
    pub const PERSIST_RAM_AND_FLASH: u8 = 0x01;
}

// ---------------------------------------------------------------------------
// Returned values
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChargeStatus {
    Discharging,
    Charging,
    ChargingFull,
    Full,
    SlowCharging,
    Error,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatteryState {
    /// 0-100. Devices that only report coarse levels are mapped onto this scale.
    pub percentage: u8,
    /// True when the device only reports buckets (critical/low/good/full) and the
    /// percentage above is an approximation.
    pub approximate: bool,
    pub status: ChargeStatus,
    pub voltage_mv: Option<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DpiState {
    pub sensor: u8,
    pub current: u16,
    pub default: u16,
    /// The discrete values a list-type sensor offers. Empty for range sensors,
    /// which are fully described by `min`/`max`/`step` — expanding those into a
    /// list would be thousands of numbers over IPC that nothing reads.
    pub steps: Vec<u16>,
    pub min: u16,
    pub max: u16,
    pub step: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportRateState {
    pub current_hz: u32,
    pub available_hz: Vec<u32>,
    /// True when driven through 0x8061 rather than 0x8060.
    pub extended: bool,
}

// ---------------------------------------------------------------------------
// Implementations
// ---------------------------------------------------------------------------

/// Reads the device's own name via `0x0005`, in 16 byte chunks.
pub fn read_device_name(h: &mut Handle) -> Result<String> {
    let idx = h.feature_index(device_name::ID)?;
    let len = h.call(idx, device_name::FN_GET_COUNT, &[], ReportKind::Short)?.param(0) as usize;
    let mut name = String::with_capacity(len);
    let mut offset = 0usize;
    while offset < len && offset < 64 {
        let chunk = h.call(idx, device_name::FN_GET_NAME, &[offset as u8], ReportKind::Long)?;
        let mut got = 0;
        for b in &chunk.params {
            if *b == 0 || name.len() >= len {
                break;
            }
            name.push(*b as char);
            got += 1;
        }
        if got == 0 {
            break;
        }
        offset += got;
    }
    let name = name.trim().to_string();
    if name.is_empty() {
        Err(Error::Malformed)
    } else {
        Ok(name)
    }
}

/// Device type byte from `0x0005` function 2.
pub fn read_device_type(h: &mut Handle) -> Result<u8> {
    let idx = h.feature_index(device_name::ID)?;
    Ok(h.call(idx, device_name::FN_GET_TYPE, &[], ReportKind::Short)?.param(0))
}

/// Reads battery state, preferring the modern unified feature and degrading to
/// the older level/status and raw voltage features.
pub fn read_battery(h: &mut Handle) -> Result<BatteryState> {
    if let Ok(state) = read_unified_battery(h) {
        return Ok(state);
    }
    if let Ok(state) = read_battery_level_status(h) {
        return Ok(state);
    }
    read_battery_voltage(h)
}

fn read_unified_battery(h: &mut Handle) -> Result<BatteryState> {
    let idx = h.feature_index(battery::ID_UNIFIED)?;
    let caps = h.call(idx, battery::FN_UNIFIED_GET_CAPABILITIES, &[], ReportKind::Short)?;
    // capability flags bit 1 = state-of-charge supported, bit 0 = coarse levels.
    let has_soc = caps.param(1) & 0x02 != 0;
    let status = h.call(idx, battery::FN_UNIFIED_GET_STATUS, &[], ReportKind::Short)?;

    let soc = status.param(0);
    let level_mask = status.param(1);
    let charging = status.param(2);

    let (percentage, approximate) = if has_soc && soc > 0 {
        (soc.min(100), false)
    } else {
        (level_mask_to_percent(level_mask), true)
    };

    Ok(BatteryState {
        percentage,
        approximate,
        status: match charging {
            0 => ChargeStatus::Discharging,
            1 => ChargeStatus::Charging,
            2 => ChargeStatus::ChargingFull,
            3 => ChargeStatus::Full,
            4 => ChargeStatus::SlowCharging,
            5 | 6 => ChargeStatus::Error,
            _ => ChargeStatus::Unknown,
        },
        voltage_mv: None,
    })
}

/// `0x1004` reports coarse levels as a bitmask. Bit 0 is the *lowest* bucket:
/// `1` critical, `2` low, `4` good, `8` full. The percentages are the midpoints
/// Solaar uses, since the device gives us nothing finer.
fn level_mask_to_percent(mask: u8) -> u8 {
    match mask {
        m if m & 0x08 != 0 => 90, // full
        m if m & 0x04 != 0 => 50, // good
        m if m & 0x02 != 0 => 20, // low
        m if m & 0x01 != 0 => 5,  // critical
        _ => 0,
    }
}

fn read_battery_level_status(h: &mut Handle) -> Result<BatteryState> {
    let idx = h.feature_index(battery::ID_LEVEL_STATUS)?;
    let reply = h.call(idx, battery::FN_GET_LEVEL_STATUS, &[], ReportKind::Short)?;
    let level = reply.param(0);
    let status = reply.param(2);
    // Devices with a discrete gauge report the number of levels here; when the
    // level is already a percentage `next_level` is the next step down.
    let capability = h.call(idx, battery::FN_GET_CAPABILITY, &[], ReportKind::Short).ok();
    let levels = capability.as_ref().map(|c| c.param(0)).unwrap_or(0);
    let approximate = levels > 0 && levels <= 8;

    Ok(BatteryState {
        percentage: level.min(100),
        approximate,
        status: match status {
            0 => ChargeStatus::Discharging,
            1 => ChargeStatus::Charging,
            2 => ChargeStatus::ChargingFull,
            3 => ChargeStatus::Full,
            4 => ChargeStatus::SlowCharging,
            5..=7 => ChargeStatus::Error,
            _ => ChargeStatus::Unknown,
        },
        voltage_mv: None,
    })
}

fn read_battery_voltage(h: &mut Handle) -> Result<BatteryState> {
    let idx = h.feature_index(battery::ID_VOLTAGE)?;
    let reply = h.call(idx, battery::FN_VOLTAGE_GET, &[], ReportKind::Short)?;
    let mv = reply.param_u16(0);
    let flags = reply.param(2);
    Ok(BatteryState {
        percentage: voltage_to_percent(mv),
        approximate: true,
        status: if flags & 0x80 != 0 { ChargeStatus::Charging } else { ChargeStatus::Discharging },
        voltage_mv: Some(mv),
    })
}

/// Rough Li-ion discharge curve (3.5 V empty → 4.2 V full), used only when the
/// device exposes nothing better than raw voltage.
fn voltage_to_percent(mv: u16) -> u8 {
    const EMPTY: f32 = 3500.0;
    const FULL: f32 = 4186.0;
    let clamped = (mv as f32).clamp(EMPTY, FULL);
    (((clamped - EMPTY) / (FULL - EMPTY)) * 100.0).round() as u8
}

/// Reads DPI for `sensor`, including the selectable list.
pub fn read_dpi(h: &mut Handle, sensor: u8) -> Result<DpiState> {
    let idx = h.feature_index(dpi::ID)?;
    let current = h.call(idx, dpi::FN_GET_SENSOR_DPI, &[sensor], ReportKind::Short)?;
    let list = h.call(idx, dpi::FN_GET_SENSOR_DPI_LIST, &[sensor], ReportKind::Long)?;
    let (steps, min, max, step) = parse_dpi_list(&list);

    Ok(DpiState {
        sensor,
        current: current.param_u16(1),
        default: current.param_u16(3),
        steps,
        min,
        max,
        step,
    })
}

pub fn sensor_count(h: &mut Handle) -> Result<u8> {
    let idx = h.feature_index(dpi::ID)?;
    Ok(h.call(idx, dpi::FN_GET_SENSOR_COUNT, &[], ReportKind::Short)?.param(0).max(1))
}

/// The DPI list is a sequence of big-endian u16 starting at param 1. A value
/// with the top three bits set (`0xE000`) is not a DPI but the *step size* of a
/// range whose bounds are the preceding and following entries.
fn parse_dpi_list(reply: &Packet) -> (Vec<u16>, u16, u16, u16) {
    let mut values = Vec::new();
    let mut step_marker: Option<u16> = None;
    let mut i = 1;
    while i + 1 < reply.params.len() {
        let raw = reply.param_u16(i);
        i += 2;
        if raw == 0 {
            break;
        }
        if raw & 0xe000 == 0xe000 {
            step_marker = Some(raw & 0x1fff);
        } else {
            values.push(raw);
        }
    }

    if values.is_empty() {
        return (Vec::new(), 0, 0, 0);
    }

    match step_marker {
        // Range form: [min, step-marker, max]. Reported as bounds, not a list.
        Some(step) if step > 0 && values.len() >= 2 => {
            let min = values[0];
            let max = *values.last().unwrap();
            (Vec::new(), min, max, step)
        }
        // Discrete list form.
        _ => {
            let min = *values.iter().min().unwrap();
            let max = *values.iter().max().unwrap();
            values.sort_unstable();
            values.dedup();
            (values, min, max, 0)
        }
    }
}

/// Writes a new DPI, clamped and snapped to what the sensor actually accepts.
pub fn write_dpi(h: &mut Handle, sensor: u8, requested: u16) -> Result<u16> {
    let state = read_dpi(h, sensor)?;
    let target = snap_dpi(&state, requested);
    let [hi, lo] = target.to_be_bytes();
    let idx = h.feature_index(dpi::ID)?;
    with_host_mode(h, |h| {
        h.call(idx, dpi::FN_SET_SENSOR_DPI, &[sensor, hi, lo], ReportKind::Short)
    })?;
    Ok(target)
}

fn snap_dpi(state: &DpiState, requested: u16) -> u16 {
    if state.min == 0 && state.max == 0 {
        return requested;
    }
    let clamped = requested.clamp(state.min, state.max);
    if state.step > 0 {
        // Range sensor: round to the nearest multiple of `step` above `min`.
        let offset = clamped.saturating_sub(state.min);
        let snapped = state.min + ((offset + state.step / 2) / state.step) * state.step;
        return snapped.min(state.max);
    }
    // Discrete sensor: pick the closest offered value.
    state
        .steps
        .iter()
        .copied()
        .min_by_key(|v| v.abs_diff(clamped))
        .unwrap_or(clamped)
}

/// Reads the report rate, preferring `0x8061` (supports 2/4/8 kHz) over `0x8060`.
pub fn read_report_rate(h: &mut Handle) -> Result<ReportRateState> {
    if let Ok(idx) = h.feature_index(report_rate::ID_EXTENDED) {
        // connection type 0 = wired, 1 = wireless; ask about the active one.
        let caps = h.call(idx, report_rate::FN_EXT_GET_CAPABILITIES, &[0], ReportKind::Short)?;
        let mask = caps.param(0);
        let current_idx = h.call(idx, report_rate::FN_EXT_GET, &[], ReportKind::Short)?.param(0);
        let available: Vec<u32> = (0..report_rate::EXTENDED_RATES_HZ.len())
            .filter(|i| mask & (1 << i) != 0)
            .map(|i| report_rate::EXTENDED_RATES_HZ[i])
            .collect();
        let current_hz = report_rate::EXTENDED_RATES_HZ
            .get(current_idx as usize)
            .copied()
            .unwrap_or(1000);
        if !available.is_empty() {
            return Ok(ReportRateState { current_hz, available_hz: available, extended: true });
        }
    }

    let idx = h.feature_index(report_rate::ID)?;
    let mask = h.call(idx, report_rate::FN_GET_LIST, &[], ReportKind::Short)?.param(0);
    let current_ms = h.call(idx, report_rate::FN_GET, &[], ReportKind::Short)?.param(0);
    // Bit N set => a period of (N + 1) ms is supported.
    let mut available: Vec<u32> = (0..8u8)
        .filter(|n| mask & (1 << n) != 0)
        .map(|n| 1000 / (n as u32 + 1))
        .collect();
    available.sort_unstable();
    Ok(ReportRateState {
        current_hz: if current_ms == 0 { 1000 } else { 1000 / current_ms as u32 },
        available_hz: available,
        extended: false,
    })
}

/// Sets the report rate in Hz. Picks the closest supported rate.
pub fn write_report_rate(h: &mut Handle, hz: u32) -> Result<u32> {
    let state = read_report_rate(h)?;
    let target = state
        .available_hz
        .iter()
        .copied()
        .min_by_key(|v| v.abs_diff(hz))
        .ok_or(Error::UnsupportedFeature(report_rate::ID))?;

    if state.extended {
        let index = report_rate::EXTENDED_RATES_HZ
            .iter()
            .position(|r| *r == target)
            .ok_or(Error::Malformed)? as u8;
        let idx = h.feature_index(report_rate::ID_EXTENDED)?;
        with_host_mode(h, |h| h.call(idx, report_rate::FN_EXT_SET, &[index], ReportKind::Short))?;
    } else {
        let period_ms = (1000 / target.max(1)).clamp(1, 8) as u8;
        let idx = h.feature_index(report_rate::ID)?;
        with_host_mode(h, |h| h.call(idx, report_rate::FN_SET, &[period_ms], ReportKind::Short))?;
    }
    Ok(target)
}

/// Number of physical buttons the spy can report.
pub fn spy_button_count(h: &mut Handle) -> Result<u8> {
    let idx = h.feature_index(button_spy::ID)?;
    Ok(h.call(idx, button_spy::FN_GET_NB_OF_BUTTONS, &[], ReportKind::Short)?.param(0))
}

/// Starts (or stops) raw button reporting. Verified on a G502 LIGHTSPEED:
/// reports arrive as long packets, function 0, params `[hi, lo]`.
pub fn set_spy(h: &mut Handle, on: bool) -> Result<()> {
    let idx = h.feature_index(button_spy::ID)?;
    let f = if on { button_spy::FN_START_SPY } else { button_spy::FN_STOP_SPY };
    h.call(idx, f, &[], ReportKind::Short).map(|_| ())
}

/// The device's button → HID action table: entry `i` is what physical button
/// `i + 1` does (its own number = default, 0 = nothing).
pub fn read_remapping(h: &mut Handle) -> Result<[u8; 16]> {
    let idx = h.feature_index(button_spy::ID)?;
    let p = h.call(idx, button_spy::FN_GET_REMAPPING, &[], ReportKind::Long)?;
    let mut out = [0u8; 16];
    for (i, b) in p.params.iter().take(16).enumerate() {
        out[i] = *b;
    }
    Ok(out)
}

pub fn write_remapping(h: &mut Handle, table: &[u8; 16]) -> Result<()> {
    let idx = h.feature_index(button_spy::ID)?;
    h.call(idx, button_spy::FN_SET_REMAPPING, table, ReportKind::Long).map(|_| ())
}

/// Decodes a spy notification into the pressed-button mask, if `packet` is one.
pub fn spy_event_mask(packet: &crate::hidpp::Packet, spy_index: u8) -> Option<u16> {
    if packet.feature_index != spy_index
        || packet.function_id() != button_spy::EVENT_BUTTON_REPORT
        || !packet.is_notification()
    {
        return None;
    }
    Some(u16::from_be_bytes([packet.param(0), packet.param(1)]))
}

/// Reads whether the device is running its onboard profile or is host-driven.
pub fn read_onboard_mode(h: &mut Handle) -> Result<u8> {
    let idx = h.feature_index(onboard::ID)?;
    Ok(h.call(idx, onboard::FN_GET_MODE, &[], ReportKind::Short)?.param(0))
}

/// Switches between onboard and host control.
pub fn write_onboard_mode(h: &mut Handle, mode: u8) -> Result<()> {
    let idx = h.feature_index(onboard::ID)?;
    h.call(idx, onboard::FN_SET_MODE, &[mode], ReportKind::Short)?;
    Ok(())
}

/// Runs a write and, if the device refuses because its onboard profile owns the
/// setting, takes host mode and tries once more.
///
/// A device running its onboard profile rejects `setReportRate` (and others)
/// with "invalid argument", which reads like a bad parameter but is really "not
/// yours to change". Host mode is **not persistent** — the device reverts on
/// reconnect — so this has to be handled per write rather than once at startup.
///
/// The mode is only changed when a write actually fails, so a device that is
/// happy in onboard mode is left alone.
fn with_host_mode<T>(
    h: &mut Handle,
    mut op: impl FnMut(&mut Handle) -> Result<T>,
) -> Result<T> {
    match op(h) {
        Err(Error::Protocol(e)) if e.is_invalid_argument() => {
            if !h.supports(onboard::ID) {
                return Err(Error::Protocol(e));
            }
            // Already host-driven? Then the argument really was invalid.
            if matches!(read_onboard_mode(h), Ok(onboard::MODE_HOST)) {
                return Err(Error::Protocol(e));
            }
            log::info!("device refused the write in onboard mode; taking host mode");
            write_onboard_mode(h, onboard::MODE_HOST)?;
            op(h)
        }
        other => other,
    }
}

/// Which lighting feature a device speaks. Newer devices (G502 X, G915)
/// have only `0x8071`; older ones only `0x8070`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LightingApi {
    ColorLed(u8),
    Rgb(u8),
}

fn lighting_api(h: &mut Handle) -> Result<LightingApi> {
    if h.supports(lighting::ID_COLOR_LED_EFFECTS) {
        Ok(LightingApi::ColorLed(h.feature_index(lighting::ID_COLOR_LED_EFFECTS)?))
    } else {
        Ok(LightingApi::Rgb(h.feature_index(lighting::ID_RGB_EFFECTS)?))
    }
}

/// `(location, effect count)` for one zone.
fn zone_info(h: &mut Handle, api: LightingApi, zone: u8) -> Result<(u16, u8)> {
    match api {
        LightingApi::ColorLed(idx) => {
            let info = h.call(idx, lighting::FN_GET_ZONE_INFO, &[zone], ReportKind::Long)?;
            Ok((info.param_u16(1), info.param(3)))
        }
        LightingApi::Rgb(idx) => {
            let info = h.call(idx, lighting::FN_RGB_GET_INFO, &[zone, 0xff, 0x00], ReportKind::Long)?;
            Ok((info.param_u16(2), info.param(4)))
        }
    }
}

/// Effect id at a zone-local effect index. Both features put it at byte 3.
fn effect_id(h: &mut Handle, api: LightingApi, zone: u8, effect: u8) -> Result<u8> {
    let reply = match api {
        LightingApi::ColorLed(idx) => {
            h.call(idx, lighting::FN_GET_ZONE_EFFECT_INFO, &[zone, effect], ReportKind::Long)?
        }
        LightingApi::Rgb(idx) => {
            h.call(idx, lighting::FN_RGB_GET_INFO, &[zone, effect, 0x00], ReportKind::Long)?
        }
    };
    Ok(reply.param(3))
}

/// Number of addressable lighting zones, via `getInfo` of 0x8070 or 0x8071.
pub fn lighting_zone_count(h: &mut Handle) -> Result<u8> {
    match lighting_api(h)? {
        LightingApi::ColorLed(idx) => {
            Ok(h.call(idx, lighting::FN_GET_INFO, &[0xff, 0x00, 0x00], ReportKind::Long)?.param(0))
        }
        LightingApi::Rgb(idx) => {
            Ok(h.call(idx, lighting::FN_RGB_GET_INFO, &[0xff, 0xff, 0x00], ReportKind::Long)?.param(2))
        }
    }
}

/// What `getZoneInfo` reports about one lighting zone.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZoneInfo {
    pub index: u8,
    /// Raw location code from the device.
    pub location: u16,
    /// Human name for that location — "Primary", "Logo", … — which is what
    /// G HUB shows as its per-zone tabs.
    pub location_name: String,
    /// Effect ids this zone accepts, in advertised order.
    pub effects: Vec<u8>,
}

/// Zone location codes, per the `0x8070` specification.
pub fn zone_location_name(location: u16) -> &'static str {
    match location {
        0x0001 => "Primary",
        0x0002 => "Logo",
        0x0003 => "Left",
        0x0004 => "Right",
        0x0005 => "Combined",
        0x0006 => "Primary 1",
        0x0007 => "Primary 2",
        0x0008 => "Primary 3",
        0x0009 => "Primary 4",
        0x000a => "Primary 5",
        0x000b => "Primary 6",
        _ => "Zone",
    }
}

/// Full description of every lighting zone on the device.
pub fn read_zones(h: &mut Handle) -> Result<Vec<ZoneInfo>> {
    let api = lighting_api(h)?;
    let count = lighting_zone_count(h)?;

    let mut zones = Vec::with_capacity(count as usize);
    for index in 0..count {
        let (location, effect_count) = zone_info(h, api, index)?;

        let mut effects = Vec::with_capacity(effect_count as usize);
        for effect in 0..effect_count.min(16) {
            effects.push(effect_id(h, api, index, effect)?);
        }

        zones.push(ZoneInfo {
            index,
            location,
            location_name: zone_location_name(location).to_string(),
            effects,
        });
    }
    Ok(zones)
}

/// The effect ids one zone actually accepts, from `getZoneEffectInfo`.
///
/// Worth querying rather than assuming: ids are not contiguous (a G502 reports
/// `0x00`, `0x01`, `0x03`, `0x0a`) and sending an unsupported one is rejected
/// with "invalid argument".
pub fn zone_effects(h: &mut Handle, zone: u8) -> Result<Vec<u8>> {
    if let Some(known) = h.zone_effects.get(&zone) {
        return Ok(known.clone());
    }
    let api = lighting_api(h)?;
    let (_, count) = zone_info(h, api, zone)?;

    let mut effects = Vec::with_capacity(count as usize);
    for effect in 0..count.min(16) {
        // The id is a big-endian u16, but every value in use fits in a byte.
        effects.push(effect_id(h, api, zone, effect)?);
    }
    h.zone_effects.insert(zone, effects.clone());
    Ok(effects)
}

/// Reads back the effect currently programmed into a zone, as `(mode, payload)`.
pub fn read_zone_effect(h: &mut Handle, zone: u8) -> Result<(u8, Vec<u8>)> {
    let idx = h.feature_index(lighting::ID_COLOR_LED_EFFECTS)?;
    let reply = h.call(idx, lighting::FN_GET_ZONE_EFFECT, &[zone], ReportKind::Long)?;
    Ok((reply.param(1), reply.params[2..].to_vec()))
}

/// Applies an effect to one zone, or to every zone when `zone` is
/// [`lighting::ALL_ZONES`].
///
/// `setZoneEffect` takes a fixed 13-byte payload:
///
/// ```text
/// [zone, effect_index, <10 bytes of effect-specific union>, persistence]
/// ```
///
/// Byte 1 is the **zone-local effect index**, not the global effect id. A G502
/// advertises ids `0x00, 0x01, 0x03, 0x0a` at indices `0..=3`, and accepts only
/// `0..=3` here — passing the id `0x0a` is rejected as "invalid argument", and
/// passing `0x03` silently selects index 3 (breathing) instead of cycle. So the
/// id is looked up in the zone's advertised list and translated to its index.
pub fn write_lighting(
    h: &mut Handle,
    zone: u8,
    rgb: [u8; 3],
    effect: LightEffect,
    persist: bool,
) -> Result<()> {
    let api = lighting_api(h)?;

    // The device's mode is left alone: one the user keeps in onboard mode must
    // not be pulled out of it by a colour change. `apply_onboard_modes` puts
    // every other device in host mode, which 0x8070 and a G915 need before
    // they show what is written here.

    // 0x8071 devices additionally need the LEDs handed to the host, or they
    // keep running their own effect whatever is written.
    if let LightingApi::Rgb(idx) = api {
        // Keyboards are told apart by their brightness feature.
        let keyboard = h.supports(lighting::ID_BRIGHTNESS);
        let set = if keyboard { lighting::SW_CONTROL_SET_KEYBOARD } else { lighting::SW_CONTROL_SET_MOUSE };
        if let Err(e) = h.call(idx, lighting::FN_RGB_SW_CONTROL, &set, ReportKind::Long) {
            log::warn!("could not take software control of the LEDs: {e}");
        }
        match h.call(idx, lighting::FN_RGB_POWER_MODE, &[0x00], ReportKind::Long) {
            Ok(p) if p.param(1) != lighting::POWER_MODE_ON => {
                if let Err(e) = h.call(idx, lighting::FN_RGB_POWER_MODE, &[0x01, lighting::POWER_MODE_ON], ReportKind::Long) {
                    log::warn!("could not wake the LEDs: {e}");
                }
            }
            _ => {}
        }
        // A brightness of 0 makes every colour black. Wireless G915s come up
        // like that once the host owns power management.
        if keyboard && !matches!(effect, LightEffect::Off) {
            if let Ok(bi) = h.feature_index(lighting::ID_BRIGHTNESS) {
                if matches!(h.call(bi, 0x01, &[], ReportKind::Long), Ok(p) if p.param_u16(0) == 0) {
                    let max = h.call(bi, 0x00, &[], ReportKind::Long).map(|p| p.param_u16(0)).unwrap_or(100).max(1);
                    let _ = h.call(bi, 0x02, &max.to_be_bytes(), ReportKind::Long);
                }
            }
        }
    }

    let zones: Vec<u8> = if zone == lighting::ALL_ZONES {
        let count = lighting_zone_count(h)?;
        if count == 0 {
            return Err(Error::other("device reports no lighting zones"));
        }
        (0..count).collect()
    } else {
        vec![zone]
    };

    let (effect_id, union) = effect.encode(rgb);

    for z in zones {
        // The zone's effect list is ordered, so its position *is* the index the
        // device wants. This also rejects unsupported effects with a message
        // that says which ones exist, rather than a bare "invalid argument".
        let supported = zone_effects(h, z)?;
        let Some(effect_index) = supported.iter().position(|id| *id == effect_id) else {
            return Err(Error::other(format!(
                "zone {z} does not support effect {effect_id:#04x} (supports {})",
                supported.iter().map(|e| format!("{e:#04x}")).collect::<Vec<_>>().join(", ")
            )));
        };

        let mut params = [0u8; 13];
        params[0] = z;
        params[1] = effect_index as u8;
        params[2..12].copy_from_slice(&union);
        params[12] =
            if persist { lighting::PERSIST_RAM_AND_FLASH } else { lighting::PERSIST_RAM };

        match api {
            LightingApi::ColorLed(idx) => {
                h.call(idx, lighting::FN_SET_ZONE_EFFECT, &params, ReportKind::Long)?;
            }
            // Same payload layout, but a trailing 0 is acknowledged and not
            // shown (verified on a G502 X PLUS and a G915), so it is always 1
            // — as OpenRGB sends it. A fixed colour also wants ramp byte 0x02.
            LightingApi::Rgb(idx) => {
                params[12] = lighting::PERSIST_RAM_AND_FLASH;
                if effect_id == lighting::EFFECT_FIXED {
                    params[5] = 0x02;
                }
                h.call(idx, lighting::FN_RGB_SET_CLUSTER_EFFECT, &params, ReportKind::Long)?;
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LightEffect {
    Off,
    Fixed,
    /// `rate_ms` is the full fade cycle; `brightness` 0-100.
    Breathing { rate_ms: u16, brightness: u8 },
    /// Full spectrum sweep; `rate_ms` is one revolution.
    Cycle { rate_ms: u16, brightness: u8 },
    /// Colour wave; `direction` is the device's code (1 = horizontal).
    Wave { rate_ms: u16, brightness: u8, direction: u8 },
    /// Ripple from each key press in the given colour; `rate_ms` 2-200.
    Ripple { rate_ms: u16 },
}

impl LightEffect {
    /// Returns `(effect_id, 10-byte union)`. The id is translated to the zone's
    /// local index by [`write_lighting`]; the union offsets follow the
    /// `hidpp20_internal_led` layout, starting right after the index byte.
    pub fn encode(self, rgb: [u8; 3]) -> (u8, [u8; 10]) {
        let mut p = [0u8; 10];
        match self {
            LightEffect::Off => (lighting::EFFECT_OFF, p),

            // fixed: { r, g, b, ramp, .. }
            LightEffect::Fixed => {
                p[0..3].copy_from_slice(&rgb);
                (lighting::EFFECT_FIXED, p)
            }

            // breathing: { r, g, b, period_be, waveform, intensity, .. }
            LightEffect::Breathing { rate_ms, brightness } => {
                p[0..3].copy_from_slice(&rgb);
                p[3..5].copy_from_slice(&rate_ms.to_be_bytes());
                p[6] = brightness;
                (lighting::EFFECT_BREATHING, p)
            }

            // cycle: { <5 bytes unused>, period_be, intensity, .. }
            LightEffect::Cycle { rate_ms, brightness } => {
                p[5..7].copy_from_slice(&rate_ms.to_be_bytes());
                p[7] = brightness;
                (lighting::EFFECT_CYCLE, p)
            }

            // wave: { <6 unused>, period_lo, direction, intensity, period_hi }
            // (OpenRGB's G915 layout).
            LightEffect::Wave { rate_ms, brightness, direction } => {
                let [hi, lo] = rate_ms.to_be_bytes();
                p[6] = lo;
                p[7] = direction;
                p[8] = brightness;
                p[9] = hi;
                (lighting::EFFECT_WAVE, p)
            }

            // ripple: { r, g, b, <2 unused>, period_ms }
            LightEffect::Ripple { rate_ms } => {
                p[0..3].copy_from_slice(&rgb);
                p[5] = rate_ms.clamp(2, 255) as u8;
                (lighting::EFFECT_RIPPLE, p)
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 0x1B04 ReprogControlsV4 — button and key remapping on MX devices
// ---------------------------------------------------------------------------
pub mod reprog {
    pub const ID: u16 = 0x1b04;
    pub const FN_GET_COUNT: u8 = 0x00;
    pub const FN_GET_CID_INFO: u8 = 0x01;
    pub const FN_GET_CID_REPORTING: u8 = 0x02;
    pub const FN_SET_CID_REPORTING: u8 = 0x03;
    /// Event 0: up to four big-endian control ids currently held, 0-padded.
    pub const EVENT_DIVERTED_BUTTONS: u8 = 0x00;

    /// `getCidInfo` capability flags (byte 4, then byte 8 as the high byte).
    pub const KEY_REPROGRAMMABLE: u16 = 0x0010;
    pub const KEY_DIVERTABLE: u16 = 0x0020;
    pub const KEY_PERSIST_DIVERTABLE: u16 = 0x0040;
    pub const KEY_VIRTUAL: u16 = 0x0080;
    pub const KEY_RAW_XY: u16 = 0x0100;

    /// `setCidReporting` flags. The bit above each one marks it as valid, so
    /// flags that are not marked keep their value.
    pub const MAP_DIVERTED: u8 = 0x01;
    pub const MAP_PERSIST_DIVERTED: u8 = 0x04;
}

/// One control the device lets the host divert or remap.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReprogControl {
    pub cid: u16,
    pub tid: u16,
    /// `cid-XXXX`, the id assignments use.
    pub control_id: String,
    pub label: String,
    pub divertable: bool,
    pub remappable: bool,
    pub raw_xy: bool,
    pub group: u8,
}

/// The assignment control id of a control, e.g. `cid-00c3`.
pub fn cid_control_id(cid: u16) -> String {
    format!("cid-{cid:04x}")
}

/// Names for the controls of the MX Master 4 and MX Keys S.
pub fn cid_label(cid: u16) -> String {
    let name = match cid {
        0x0050 => "Left Click",
        0x0051 => "Right Click",
        0x0052 => "Middle Click",
        0x0053 => "Back",
        0x0056 => "Forward",
        0x005b => "Scroll Left",
        0x005d => "Scroll Right",
        0x006e => "Show Desktop",
        0x006f => "Lock Screen",
        0x00bf => "Print Screen",
        0x00c3 => "Gesture Button",
        0x00c4 => "SmartShift",
        0x00c7 => "Brightness Down",
        0x00c8 => "Brightness Up",
        0x00d1 => "Easy-Switch 1",
        0x00d2 => "Easy-Switch 2",
        0x00d3 => "Easy-Switch 3",
        0x00d7 => "Virtual Gesture Button",
        0x00de => "Fn Lock",
        0x00e0 => "Mission Control",
        0x00e1 => "Launchpad",
        0x00e2 => "Backlight Down",
        0x00e3 => "Backlight Up",
        0x00e4 => "Previous Track",
        0x00e5 => "Play / Pause",
        0x00e6 => "Next Track",
        0x00e7 => "Mute",
        0x00e8 => "Volume Down",
        0x00e9 => "Volume Up",
        0x00ea => "Context Menu",
        0x00fd => "DPI Switch",
        0x0103 => "Dictation",
        0x0108 => "Emoji",
        0x010a => "Screen Capture",
        0x011c => "Mute Microphone",
        0x01a0 => "Haptic Sense Panel",
        _ => return format!("Control {cid:04X}"),
    };
    name.to_string()
}

/// Decodes a `getCidInfo` reply:
/// `[cid_be, tid_be, flags, position, group, group_mask, flags_hi]`.
fn parse_cid_info(p: &Packet) -> ReprogControl {
    let cid = p.param_u16(0);
    let flags = u16::from_be_bytes([p.param(8), p.param(4)]);
    ReprogControl {
        cid,
        tid: p.param_u16(2),
        control_id: cid_control_id(cid),
        label: cid_label(cid),
        divertable: flags & reprog::KEY_DIVERTABLE != 0,
        remappable: flags & reprog::KEY_REPROGRAMMABLE != 0 && p.param(7) != 0,
        raw_xy: flags & reprog::KEY_RAW_XY != 0,
        group: p.param(6),
    }
}

/// Every control the device lists through `0x1B04`.
pub fn read_reprog_controls(h: &mut Handle) -> Result<Vec<ReprogControl>> {
    let idx = h.feature_index(reprog::ID)?;
    let count = h.call(idx, reprog::FN_GET_COUNT, &[], ReportKind::Short)?.param(0);
    (0..count)
        .map(|i| h.call(idx, reprog::FN_GET_CID_INFO, &[i], ReportKind::Long).map(|p| parse_cid_info(&p)))
        .collect()
}

/// `setCidReporting` parameters. `None` leaves a flag as it is; `remap` 0
/// keeps the current mapping.
fn encode_cid_reporting(cid: u16, divert: Option<bool>, persist: Option<bool>, remap: u16) -> [u8; 5] {
    let mut flags = 0u8;
    for (value, bit) in [(divert, reprog::MAP_DIVERTED), (persist, reprog::MAP_PERSIST_DIVERTED)] {
        if let Some(on) = value {
            flags |= bit << 1 | if on { bit } else { 0 };
        }
    }
    let ([ch, cl], [rh, rl]) = (cid.to_be_bytes(), remap.to_be_bytes());
    [ch, cl, flags, rh, rl]
}

/// Diverts a control to the host (its presses then arrive as event 0), or
/// remaps it on the device.
pub fn set_control_reporting(
    h: &mut Handle,
    cid: u16,
    divert: Option<bool>,
    persist: Option<bool>,
    remap: u16,
) -> Result<()> {
    let idx = h.feature_index(reprog::ID)?;
    let params = encode_cid_reporting(cid, divert, persist, remap);
    h.call(idx, reprog::FN_SET_CID_REPORTING, &params, ReportKind::Long).map(|_| ())
}

/// The controls held down, if `packet` is a diverted-buttons event. An empty
/// list means everything was released.
pub fn diverted_controls(packet: &Packet, reprog_index: u8) -> Option<Vec<u16>> {
    if packet.feature_index != reprog_index
        || packet.function_id() != reprog::EVENT_DIVERTED_BUTTONS
        || !packet.is_notification()
    {
        return None;
    }
    Some((0..4).map(|i| packet.param_u16(i * 2)).filter(|cid| *cid != 0).collect())
}

// ---------------------------------------------------------------------------
// 0x2111 SmartShift Enhanced / 0x2121 Hi-Res Wheel / 0x2150 Thumb Wheel
// ---------------------------------------------------------------------------
pub mod smart_shift {
    pub const ID: u16 = 0x2111;
    pub const FN_GET: u8 = 0x01;
    pub const FN_SET: u8 = 0x02;
    pub const MODE_FREESPIN: u8 = 0x01;
    pub const MODE_RATCHET: u8 = 0x02;
    /// As the threshold: the wheel never leaves the ratchet by itself.
    pub const NEVER_DISENGAGE: u8 = 0xff;
    pub const DEFAULT_THRESHOLD: u8 = 10;
}

pub mod hires_wheel {
    pub const ID: u16 = 0x2121;
    pub const FN_GET_MODE: u8 = 0x01;
    pub const FN_SET_MODE: u8 = 0x02;
    pub const HIRES: u8 = 0x02;
    pub const INVERT: u8 = 0x04;
}

pub mod thumb_wheel {
    pub const ID: u16 = 0x2150;
    pub const FN_GET_STATUS: u8 = 0x01;
    pub const FN_SET_REPORTING: u8 = 0x02;
}

/// `[mode, threshold, torque]`; 0 leaves a byte unchanged on the device.
fn encode_smart_shift(mode: Option<&str>, active: Option<bool>, threshold: Option<u8>, current: u8) -> [u8; 3] {
    let mode = match mode {
        Some("freespin") => smart_shift::MODE_FREESPIN,
        Some("ratchet") => smart_shift::MODE_RATCHET,
        _ => 0,
    };
    let threshold = match (active, threshold) {
        (Some(false), _) => smart_shift::NEVER_DISENGAGE,
        (_, Some(t)) => t.clamp(1, 50),
        (Some(true), None) if current == smart_shift::NEVER_DISENGAGE => smart_shift::DEFAULT_THRESHOLD,
        _ => 0,
    };
    [mode, threshold, 0]
}

pub fn write_smart_shift(h: &mut Handle, mode: Option<&str>, active: Option<bool>, threshold: Option<u8>) -> Result<()> {
    let idx = h.feature_index(smart_shift::ID)?;
    let current = h.call(idx, smart_shift::FN_GET, &[], ReportKind::Short)?.param(1);
    let params = encode_smart_shift(mode, active, threshold, current);
    h.call(idx, smart_shift::FN_SET, &params, ReportKind::Short).map(|_| ())
}

/// The wheel mode byte with only the given bits changed, so the diversion
/// bit another program may have set survives.
fn encode_hires_wheel(current: u8, hires: Option<bool>, invert: Option<bool>) -> u8 {
    let mut mode = current;
    for (value, bit) in [(hires, hires_wheel::HIRES), (invert, hires_wheel::INVERT)] {
        match value {
            Some(true) => mode |= bit,
            Some(false) => mode &= !bit,
            None => {}
        }
    }
    mode
}

pub fn write_hires_wheel(h: &mut Handle, hires: Option<bool>, invert: Option<bool>) -> Result<()> {
    let idx = h.feature_index(hires_wheel::ID)?;
    let current = h.call(idx, hires_wheel::FN_GET_MODE, &[], ReportKind::Short)?.param(0);
    let mode = encode_hires_wheel(current, hires, invert);
    if mode == current {
        return Ok(());
    }
    h.call(idx, hires_wheel::FN_SET_MODE, &[mode], ReportKind::Short).map(|_| ())
}

/// `[diverted, inverted]`, keeping the diversion as it is.
fn encode_thumb_wheel(status: &Packet, invert: bool) -> [u8; 2] {
    [status.param(0), invert as u8]
}

pub fn write_thumb_wheel_invert(h: &mut Handle, invert: bool) -> Result<()> {
    let idx = h.feature_index(thumb_wheel::ID)?;
    let status = h.call(idx, thumb_wheel::FN_GET_STATUS, &[], ReportKind::Short)?;
    let params = encode_thumb_wheel(&status, invert);
    h.call(idx, thumb_wheel::FN_SET_REPORTING, &params, ReportKind::Short).map(|_| ())
}

// ---------------------------------------------------------------------------
// 0x19B0 Haptic
// ---------------------------------------------------------------------------
pub mod haptic {
    pub const ID: u16 = 0x19b0;
    pub const FN_GET: u8 = 0x01;
    pub const FN_SET: u8 = 0x02;
    pub const DEFAULT_LEVEL: u8 = 50;
}

/// `[enabled, level]`. Devices with bit 0 of the third status byte set only
/// take 25, 50, 75 and 100.
fn encode_haptic(status: &Packet, enabled: Option<bool>, level: Option<u8>) -> [u8; 2] {
    let was_on = status.param(0) & 1 != 0;
    let on = enabled.unwrap_or(level.map(|l| l > 0).unwrap_or(was_on)) && level != Some(0);
    if !on {
        return [0, haptic::DEFAULT_LEVEL];
    }
    let mut level = level.unwrap_or(status.param(1)).min(100);
    if level == 0 {
        level = haptic::DEFAULT_LEVEL;
    }
    if status.param(2) & 1 != 0 {
        level = level.div_ceil(25) * 25;
    }
    [1, level]
}

pub fn write_haptic(h: &mut Handle, enabled: Option<bool>, level: Option<u8>) -> Result<()> {
    let idx = h.feature_index(haptic::ID)?;
    let status = h.call(idx, haptic::FN_GET, &[], ReportKind::Short)?;
    let params = encode_haptic(&status, enabled, level);
    h.call(idx, haptic::FN_SET, &params, ReportKind::Short).map(|_| ())
}

// ---------------------------------------------------------------------------
// 0x1814 ChangeHost / 0x1815 HostsInfo (Easy-Switch)
// ---------------------------------------------------------------------------
pub mod hosts {
    pub const ID_CHANGE: u16 = 0x1814;
    pub const FN_GET_HOST_INFO: u8 = 0x00;
    pub const FN_SET_CURRENT_HOST: u8 = 0x01;

    pub const ID_INFO: u16 = 0x1815;
    pub const FN_GET_FEATURE_INFO: u8 = 0x00;
    pub const FN_GET_HOST: u8 = 0x01;
    pub const FN_GET_NAME: u8 = 0x03;
    /// Capability bit: host names can be read.
    pub const CAP_NAMES: u8 = 0x01;
    pub const NAME_CHUNK: usize = 14;
}

/// One Easy-Switch slot.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HostSlot {
    pub index: u8,
    pub active: bool,
    pub paired: bool,
    pub name: String,
    pub bus: String,
}

fn host_bus_name(bus: u8) -> &'static str {
    match bus {
        1 => "unifying",
        2 => "usb",
        3 | 4 => "bluetooth",
        5 => "bolt",
        _ => "unknown",
    }
}

/// `getHostInfo`: `[host, status, bus, pages, name_len, name_max]`.
fn parse_host(index: u8, current: u8, info: &Packet) -> (HostSlot, usize) {
    let slot = HostSlot {
        index,
        active: index == current,
        paired: info.param(1) != 0,
        name: String::new(),
        bus: host_bus_name(info.param(2)).into(),
    };
    (slot, info.param(4) as usize)
}

pub fn read_hosts(h: &mut Handle) -> Result<Vec<HostSlot>> {
    let idx = h.feature_index(hosts::ID_INFO)?;
    let info = h.call(idx, hosts::FN_GET_FEATURE_INFO, &[], ReportKind::Short)?;
    // The reply is `[capabilities, _, count, current]`; a short report ends
    // before the last byte, so the current host also has 0x1814 as a source.
    let (caps, count, current) = (info.param(0), info.param(2), current_host(h)?);
    let mut out = Vec::with_capacity(count as usize);
    for host in 0..count.min(8) {
        let reply = h.call(idx, hosts::FN_GET_HOST, &[host], ReportKind::Long)?;
        let (mut slot, len) = parse_host(host, current, &reply);
        if slot.paired && caps & hosts::CAP_NAMES != 0 {
            let mut name = Vec::with_capacity(len);
            while name.len() < len {
                let part = h.call(idx, hosts::FN_GET_NAME, &[host, name.len() as u8], ReportKind::Long)?;
                let take = (len - name.len()).min(hosts::NAME_CHUNK);
                name.extend((0..take).map(|i| part.param(2 + i)));
            }
            slot.name = String::from_utf8_lossy(&name).trim_end_matches('\0').to_string();
        }
        out.push(slot);
    }
    Ok(out)
}

/// The Easy-Switch slot this connection uses.
pub fn current_host(h: &mut Handle) -> Result<u8> {
    let idx = h.feature_index(hosts::ID_CHANGE)?;
    Ok(h.call(idx, hosts::FN_GET_HOST_INFO, &[], ReportKind::Long)?.param(1))
}

/// Moves the device to another paired host. It leaves this machine at once
/// and never answers, so no reply is awaited.
pub fn change_host(h: &mut Handle, host: u8) -> Result<()> {
    let idx = h.feature_index(hosts::ID_CHANGE)?;
    let info = h.call(idx, hosts::FN_GET_HOST_INFO, &[], ReportKind::Long)?;
    if host >= info.param(0) {
        return Err(Error::other(format!("Easy-Switch slot {} does not exist", host as u16 + 1)));
    }
    if host == info.param(1) {
        return Ok(());
    }
    h.send(idx, hosts::FN_SET_CURRENT_HOST, &[host])
}

// ---------------------------------------------------------------------------
// 0x40A3 Fn inversion, kept per Easy-Switch host
// ---------------------------------------------------------------------------
pub mod fn_inversion {
    pub const ID: u16 = 0x40a3;
    pub const FN_GET: u8 = 0x00;
    pub const FN_SET: u8 = 0x01;
    /// Stands for the current host when its number is not known.
    pub const CURRENT_HOST: u8 = 0xff;
}

fn encode_fn_inversion(host: u8, inverted: bool) -> [u8; 2] {
    [host, inverted as u8]
}

/// `[host, inverted, …]`.
fn parse_fn_inversion(reply: &Packet) -> bool {
    reply.param(1) & 1 != 0
}

pub fn write_fn_inversion(h: &mut Handle, inverted: bool) -> Result<()> {
    let idx = h.feature_index(fn_inversion::ID)?;
    let host = current_host(h).unwrap_or(fn_inversion::CURRENT_HOST);
    let now = h.call(idx, fn_inversion::FN_GET, &[host], ReportKind::Long)?;
    if parse_fn_inversion(&now) == inverted {
        return Ok(());
    }
    h.call(idx, fn_inversion::FN_SET, &encode_fn_inversion(host, inverted), ReportKind::Long).map(|_| ())
}

// ---------------------------------------------------------------------------
// 0x1982 Backlight 2
// ---------------------------------------------------------------------------
pub mod backlight {
    pub const ID: u16 = 0x1982;
    pub const FN_GET_CONFIG: u8 = 0x00;
    pub const FN_SET_CONFIG: u8 = 0x01;
    pub const FN_GET_INFO: u8 = 0x02;

    /// Bits 3-4 of the options byte.
    pub const MODE_SHIFT: u8 = 3;
    pub const MODE_AUTO: u8 = 0x01;
    pub const MODE_MANUAL: u8 = 0x03;
    /// `supported` bits.
    pub const SUPPORTS_AUTO: u8 = 0x08;
    pub const SUPPORTS_MANUAL: u8 = 0x20;
    /// Leaves the lighting effect alone.
    pub const KEEP_EFFECT: u8 = 0xff;
    /// Durations count in steps of 5 s, and the firmware stops at 2 hours.
    pub const DURATION_STEP_S: u32 = 5;
    pub const DURATION_MAX: u16 = 1440;
    /// Level and durations exist from this feature version on.
    pub const VERSION_WITH_DURATIONS: u8 = 3;
}

/// What `getBacklightConfig` reports. Little-endian, unlike most of HID++.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Backlight {
    pub enabled: bool,
    pub options: u8,
    pub supported: u8,
    pub level: u8,
    /// Fade-out delays in 5 s steps: hands away, hands near, on USB power.
    pub dho: u16,
    pub dhi: u16,
    pub dpow: u16,
}

/// The backlight part of a device's settings; `None` leaves things alone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BacklightChange<'a> {
    pub enabled: Option<bool>,
    /// `auto` | `manual` | `alwaysOn` | `off`
    pub mode: Option<&'a str>,
    pub level: Option<u8>,
    pub timeout_min: Option<u16>,
}

impl Backlight {
    fn parse(p: &Packet) -> Self {
        let le = |i: usize| u16::from_le_bytes([p.param(i), p.param(i + 1)]);
        Backlight {
            enabled: p.param(0) & 1 != 0,
            options: p.param(1),
            supported: p.param(2),
            level: p.param(5),
            dho: le(6),
            dhi: le(8),
            dpow: le(10),
        }
    }

    pub fn mode(&self) -> u8 {
        (self.options >> backlight::MODE_SHIFT) & 0x03
    }

    /// Applies `change`. `levels` is how many levels the device has (0 when
    /// unknown). A mode the device does not support is left alone.
    fn with(mut self, change: &BacklightChange, levels: u8) -> Self {
        if let Some(on) = change.enabled {
            self.enabled = on;
        }
        let wanted = match change.mode {
            Some("off") => {
                self.enabled = false;
                None
            }
            Some("auto") => Some((backlight::MODE_AUTO, backlight::SUPPORTS_AUTO)),
            Some("manual" | "alwaysOn") => Some((backlight::MODE_MANUAL, backlight::SUPPORTS_MANUAL)),
            _ => None,
        };
        if let Some((mode, needs)) = wanted {
            if self.supported & needs != 0 {
                self.options = self.options & 0x07 | mode << backlight::MODE_SHIFT;
            }
        }
        if let Some(level) = change.level {
            self.level = if levels > 0 { level.min(levels - 1) } else { level };
        }
        let steps = if change.mode == Some("alwaysOn") {
            Some(backlight::DURATION_MAX)
        } else {
            change.timeout_min.filter(|m| *m > 0).map(|m| {
                (m as u32 * 60 / backlight::DURATION_STEP_S).min(backlight::DURATION_MAX as u32) as u16
            })
        };
        if let Some(steps) = steps {
            (self.dho, self.dhi, self.dpow) = (steps, steps, steps);
        }
        self
    }

    /// `setBacklightConfig` parameters. Versions before 3 know neither level
    /// nor durations, so those bytes are not sent to them.
    fn encode(&self, version: u8) -> Vec<u8> {
        let mut out = vec![self.enabled as u8, self.options, backlight::KEEP_EFFECT];
        if version >= backlight::VERSION_WITH_DURATIONS {
            // The level is only accepted in manual mode.
            out.push(if self.mode() == backlight::MODE_MANUAL { self.level } else { 0 });
            for d in [self.dho, self.dhi, self.dpow] {
                out.extend_from_slice(&d.to_le_bytes());
            }
        }
        out
    }
}

pub fn read_backlight(h: &mut Handle) -> Result<Backlight> {
    let idx = h.feature_index(backlight::ID)?;
    Ok(Backlight::parse(&h.call(idx, backlight::FN_GET_CONFIG, &[], ReportKind::Long)?))
}

/// Changes the backlight, writing only when something differs.
pub fn write_backlight(h: &mut Handle, change: &BacklightChange) -> Result<()> {
    let idx = h.feature_index(backlight::ID)?;
    let version = h.feature_version(backlight::ID)?;
    let now = read_backlight(h)?;
    let levels = if change.level.is_some() && version >= backlight::VERSION_WITH_DURATIONS {
        h.call(idx, backlight::FN_GET_INFO, &[], ReportKind::Long)?.param(0)
    } else {
        0
    };
    let next = now.with(change, levels);
    if next == now {
        return Ok(());
    }
    h.call(idx, backlight::FN_SET_CONFIG, &next.encode(version), ReportKind::Long).map(|_| ())
}

/// 0x1D4B WirelessDeviceStatus: the device says it came back and lost its
/// volatile settings.
pub const WIRELESS_STATUS_ID: u16 = 0x1d4b;

/// Every feature a scan asks for, looked up together when a device is opened.
pub const SCANNED: &[u16] = &[
    device_info::ID,
    device_name::ID,
    battery::ID_UNIFIED,
    battery::ID_LEVEL_STATUS,
    battery::ID_VOLTAGE,
    dpi::ID,
    report_rate::ID,
    report_rate::ID_EXTENDED,
    lighting::ID_COLOR_LED_EFFECTS,
    lighting::ID_RGB_EFFECTS,
    per_key::ID,
    onboard::ID,
    button_spy::ID,
    gkeys::ID,
    mkeys::ID,
    reprog::ID,
    backlight::ID,
    fn_inversion::ID,
    smart_shift::ID,
    hires_wheel::ID,
    thumb_wheel::ID,
    haptic::ID,
    hosts::ID_CHANGE,
    hosts::ID_INFO,
    WIRELESS_STATUS_ID,
];

/// `[status, request, reason]`; request 1 asks the host to configure again.
pub fn wants_reconfiguration(packet: &Packet, status_index: u8) -> bool {
    packet.feature_index == status_index
        && packet.is_notification()
        && packet.function_id() == 0
        && packet.param(1) == 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hidpp::{ReportKind, REPORT_ID_LONG};

    fn long_reply(params: &[u8]) -> Packet {
        let mut raw = vec![REPORT_ID_LONG, 0xff, 0x0a, 0x1a];
        raw.extend_from_slice(params);
        raw.resize(super::super::LONG_LEN, 0);
        Packet::parse(&raw).unwrap()
    }

    #[test]
    fn parses_discrete_dpi_list() {
        // sensor 0, then 400/800/1600/3200
        let reply = long_reply(&[0x00, 0x01, 0x90, 0x03, 0x20, 0x06, 0x40, 0x0c, 0x80]);
        let (steps, min, max, step) = parse_dpi_list(&reply);
        assert_eq!(steps, vec![400, 800, 1600, 3200]);
        assert_eq!((min, max, step), (400, 3200, 0));
    }

    #[test]
    fn parses_ranged_dpi_list() {
        // sensor 0, min 200, step marker 0xE032 (50), max 1000
        let reply = long_reply(&[0x00, 0x00, 0xc8, 0xe0, 0x32, 0x03, 0xe8]);
        let (steps, min, max, step) = parse_dpi_list(&reply);
        assert_eq!((min, max, step), (200, 1000, 50));
        // A range is described by its bounds, not enumerated.
        assert!(steps.is_empty());
    }

    #[test]
    fn snaps_to_nearest_offered_value() {
        let discrete = DpiState {
            sensor: 0,
            current: 800,
            default: 800,
            steps: vec![400, 800, 1600, 3200],
            min: 400,
            max: 3200,
            step: 0,
        };
        assert_eq!(snap_dpi(&discrete, 900), 800);
        assert_eq!(snap_dpi(&discrete, 1500), 1600);
        assert_eq!(snap_dpi(&discrete, 60000), 3200);

        let ranged = DpiState {
            sensor: 0,
            current: 1600,
            default: 1600,
            steps: vec![],
            min: 200,
            max: 25600,
            step: 50,
        };
        assert_eq!(snap_dpi(&ranged, 1620), 1600);
        assert_eq!(snap_dpi(&ranged, 1630), 1650);
        assert_eq!(snap_dpi(&ranged, 100), 200);
    }

    #[test]
    fn coarse_battery_levels_are_ordered_low_bit_first() {
        // Bit 0 is critical, bit 3 is full — getting this backwards would show a
        // nearly flat battery as full.
        assert_eq!(level_mask_to_percent(0x08), 90);
        assert_eq!(level_mask_to_percent(0x04), 50);
        assert_eq!(level_mask_to_percent(0x02), 20);
        assert_eq!(level_mask_to_percent(0x01), 5);
        assert_eq!(level_mask_to_percent(0x00), 0);
        // Several bits set: the highest wins.
        assert_eq!(level_mask_to_percent(0x0f), 90);
    }

    #[test]
    fn voltage_curve_endpoints() {
        assert_eq!(voltage_to_percent(3400), 0);
        assert_eq!(voltage_to_percent(4200), 100);
        assert!((45..=55).contains(&voltage_to_percent(3843)));
    }

    #[test]
    fn zone_locations_match_ghub_tab_names() {
        // A G502 reports 0x0001 and 0x0002 for its two zones.
        assert_eq!(zone_location_name(0x0001), "Primary");
        assert_eq!(zone_location_name(0x0002), "Logo");
        assert_eq!(zone_location_name(0x00ff), "Zone");
    }

    #[test]
    fn invalid_argument_is_recognised() {
        use crate::hidpp::ProtocolError;
        // 0x02 is what a device returns when its onboard profile owns a setting.
        assert!(ProtocolError(0x02).is_invalid_argument());
        assert!(!ProtocolError(0x09).is_invalid_argument());
        assert!(!ProtocolError(0x00).is_invalid_argument());
    }

    #[test]
    fn light_effect_encoding() {
        let (id, p) = LightEffect::Fixed.encode([0xff, 0x00, 0x88]);
        assert_eq!(id, lighting::EFFECT_FIXED);
        assert_eq!(p.len(), 10, "the union is 10 bytes after the mode byte");
        assert_eq!(&p[0..3], &[0xff, 0x00, 0x88]);

        // Breathing is 0x0a, not 0x02 — a G502 rejects 0x02 as invalid argument.
        let (id, p) = LightEffect::Breathing { rate_ms: 2000, brightness: 80 }.encode([1, 2, 3]);
        assert_eq!(id, 0x0a);
        assert_eq!(&p[0..3], &[1, 2, 3]);
        assert_eq!(&p[3..5], &2000u16.to_be_bytes());
        assert_eq!(p[6], 80);

        let (id, p) = LightEffect::Cycle { rate_ms: 5000, brightness: 60 }.encode([9, 9, 9]);
        assert_eq!(id, lighting::EFFECT_CYCLE);
        assert_eq!(&p[5..7], &5000u16.to_be_bytes());
        assert_eq!(p[7], 60);
        assert_eq!(&p[0..5], &[0; 5], "cycle ignores the colour");

        let (id, p) = LightEffect::Off.encode([1, 2, 3]);
        assert_eq!(id, lighting::EFFECT_OFF);
        assert_eq!(p, [0u8; 10]);
    }

    #[test]
    fn reprog_controls_parse_and_encode() {
        // Gesture button: divertable, remappable, raw XY in the high flag byte.
        let c = parse_cid_info(&long_reply(&[0x00, 0xc3, 0x00, 0xa9, 0x31, 0x00, 0x02, 0x03, 0x01]));
        assert_eq!((c.cid, c.tid, c.group), (0x00c3, 0x00a9, 2));
        assert_eq!(c.control_id, "cid-00c3");
        assert_eq!(c.label, "Gesture Button");
        assert!(c.divertable && c.remappable && c.raw_xy);
        // Left click: neither.
        let c = parse_cid_info(&long_reply(&[0x00, 0x50, 0x00, 0x38, 0x01, 0x00, 0x01, 0x00, 0x00]));
        assert!(!c.divertable && !c.remappable && !c.raw_xy);
        assert_eq!(cid_label(0x0999), "Control 0999");

        assert_eq!(encode_cid_reporting(0x00c3, Some(true), None, 0), [0x00, 0xc3, 0x03, 0, 0]);
        assert_eq!(encode_cid_reporting(0x00c3, Some(false), None, 0), [0x00, 0xc3, 0x02, 0, 0]);
        assert_eq!(encode_cid_reporting(0x01a0, Some(true), Some(true), 0x0052), [0x01, 0xa0, 0x0f, 0x00, 0x52]);
        assert_eq!(encode_cid_reporting(0x0052, None, None, 0x0053), [0x00, 0x52, 0x00, 0x00, 0x53]);
    }

    #[test]
    fn diverted_button_events_list_held_controls() {
        let event = |p: &[u8], func: u8| {
            let mut raw = vec![REPORT_ID_LONG, 0x02, 0x09, func];
            raw.extend_from_slice(p);
            raw.resize(super::super::LONG_LEN, 0);
            Packet::parse(&raw).unwrap()
        };
        let four = event(&[0x00, 0xc3, 0x00, 0xc4, 0x01, 0xa0, 0x00, 0x53], 0x00);
        assert_eq!(diverted_controls(&four, 9), Some(vec![0x00c3, 0x00c4, 0x01a0, 0x0053]));
        assert_eq!(diverted_controls(&event(&[], 0x00), 9), Some(vec![]), "all released");
        assert_eq!(diverted_controls(&four, 8), None, "another feature");
        assert_eq!(diverted_controls(&event(&[0, 1], 0x10), 9), None, "raw XY event");
        assert_eq!(diverted_controls(&event(&[0, 1], 0x0a), 9), None, "a reply, not an event");
    }

    #[test]
    fn backlight_parses_changes_and_encodes() {
        // Enabled, automatic; supports auto and manual; level 3; 30 s, 60 s, 300 s.
        let reply = long_reply(&[0x01, 0x0b, 0x38, 0x00, 0x00, 0x03, 0x06, 0x00, 0x0c, 0x00, 0x3c, 0x00]);
        let b = Backlight::parse(&reply);
        assert_eq!((b.enabled, b.mode(), b.level), (true, backlight::MODE_AUTO, 3));
        assert_eq!((b.dho, b.dhi, b.dpow), (6, 12, 60));

        // 15 minutes is 180 steps of 5 s; nothing else moves.
        let t = b.with(&BacklightChange { timeout_min: Some(15), ..Default::default() }, 0);
        assert_eq!((t.dho, t.dhi, t.dpow, t.options), (180, 180, 180, 0x0b));
        assert_eq!(t.encode(3), [1, 0x0b, 0xff, 0, 180, 0, 180, 0, 180, 0]);
        assert_eq!(t.encode(2), [1, 0x0b, 0xff], "version 2 has no level or durations");

        // Manual keeps the low option bits; the level is capped to the device's.
        let m = b.with(&BacklightChange { mode: Some("manual"), level: Some(99), ..Default::default() }, 8);
        assert_eq!((m.mode(), m.options & 0x07, m.level), (backlight::MODE_MANUAL, 0x03, 7));
        assert_eq!(m.encode(3)[3], 7);

        let off = b.with(&BacklightChange { mode: Some("off"), ..Default::default() }, 0);
        assert!(!off.enabled);
        let on = b.with(&BacklightChange { mode: Some("alwaysOn"), timeout_min: Some(1), ..Default::default() }, 0);
        assert_eq!((on.mode(), on.dho), (backlight::MODE_MANUAL, backlight::DURATION_MAX));
        // A mode the device lacks is not written.
        let auto_only = Backlight { supported: backlight::SUPPORTS_AUTO, ..b };
        assert_eq!(auto_only.with(&BacklightChange { mode: Some("manual"), ..Default::default() }, 0), auto_only);
        assert_eq!(b.with(&BacklightChange::default(), 0), b);
    }

    #[test]
    fn smart_shift_encoding() {
        assert_eq!(encode_smart_shift(Some("freespin"), None, None, 10), [1, 0, 0]);
        assert_eq!(encode_smart_shift(Some("ratchet"), Some(true), Some(80), 10), [2, 50, 0]);
        assert_eq!(encode_smart_shift(None, None, Some(0), 10), [0, 1, 0]);
        // Off means the ratchet never lets go, whatever the threshold says.
        assert_eq!(encode_smart_shift(None, Some(false), Some(20), 10), [0, 0xff, 0]);
        assert_eq!(encode_smart_shift(None, Some(true), None, 0xff), [0, smart_shift::DEFAULT_THRESHOLD, 0]);
    }

    #[test]
    fn wheel_modes_change_only_their_bits() {
        assert_eq!(encode_hires_wheel(0x01, Some(true), Some(true)), 0x07, "diversion is kept");
        assert_eq!(encode_hires_wheel(0x06, Some(false), None), 0x04);
        assert_eq!(encode_hires_wheel(0x06, None, None), 0x06);
        assert_eq!(encode_thumb_wheel(&long_reply(&[0x01, 0x00]), true), [1, 1]);
        assert_eq!(encode_thumb_wheel(&long_reply(&[0x00, 0x01]), false), [0, 0]);
    }

    #[test]
    fn haptic_encoding() {
        let free = long_reply(&[0x01, 60, 0x00]);
        let four_levels = long_reply(&[0x01, 50, 0x01]);
        assert_eq!(encode_haptic(&free, None, Some(37)), [1, 37]);
        assert_eq!(encode_haptic(&four_levels, None, Some(37)), [1, 50]);
        assert_eq!(encode_haptic(&four_levels, Some(true), Some(255)), [1, 100]);
        assert_eq!(encode_haptic(&free, Some(false), Some(80)), [0, 50]);
        assert_eq!(encode_haptic(&free, None, Some(0)), [0, 50]);
        assert_eq!(encode_haptic(&long_reply(&[0x00, 0, 0]), Some(true), None), [1, 50]);
    }

    #[test]
    fn hosts_and_fn_inversion_parse() {
        let (slot, len) = parse_host(1, 1, &long_reply(&[1, 1, 4, 2, 9, 24]));
        assert_eq!(slot, HostSlot { index: 1, active: true, paired: true, name: String::new(), bus: "bluetooth".into() });
        assert_eq!(len, 9);
        let (slot, _) = parse_host(2, 1, &long_reply(&[2, 0, 0]));
        assert!(!slot.active && !slot.paired);

        assert!(parse_fn_inversion(&long_reply(&[0x00, 0x01])));
        assert!(!parse_fn_inversion(&long_reply(&[0x01, 0x00])));
        assert_eq!(encode_fn_inversion(2, true), [2, 1]);
    }

    #[test]
    fn reconnect_notice_is_recognised() {
        let p = Packet::parse(&[REPORT_ID_LONG, 0x02, 0x05, 0x00, 0x01, 0x01, 0x01]).unwrap();
        assert!(wants_reconfiguration(&p, 5));
        assert!(!wants_reconfiguration(&p, 6));
    }

    #[test]
    fn report_kind_param_lengths() {
        assert_eq!(ReportKind::Short.params_len(), 3);
        assert_eq!(ReportKind::Long.params_len(), 16);
    }
}
