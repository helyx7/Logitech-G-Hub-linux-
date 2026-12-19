//! HID++ 2.0 transport, packet framing and feature discovery.
//!
//! Logitech peripherals speak a vendor protocol ("HID++") over a dedicated HID
//! interface (usage page `0xFF00`). Two report sizes exist:
//!
//! ```text
//!  short (report id 0x10, 7 bytes):  [0x10, device_index, feature_index, fn|sw_id, p0, p1, p2]
//!  long  (report id 0x11, 20 bytes): [0x11, device_index, feature_index, fn|sw_id, p0 .. p15]
//! ```
//!
//! `feature_index` is *not* the well known feature id (e.g. `0x2201`); it is a
//! per-device index that must be resolved at runtime through the Root feature
//! (`0x0000`), which is guaranteed to live at index `0x00`. See [`Handle::feature_index`].

pub mod features;
pub mod onboard;
pub mod registry;

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use hidapi::{HidApi, HidDevice, HidError};
use serde::{Deserialize, Serialize};

pub const LOGITECH_VID: u16 = 0x046d;

/// Report id / total length of a short HID++ report.
pub const REPORT_ID_SHORT: u8 = 0x10;
pub const SHORT_LEN: usize = 7;
/// Report id / total length of a long HID++ report.
pub const REPORT_ID_LONG: u8 = 0x11;
pub const LONG_LEN: usize = 20;
/// Report id / total length of a very long HID++ report (rarely used, some 0x8071 devices).
pub const REPORT_ID_VERY_LONG: u8 = 0x12;
pub const VERY_LONG_LEN: usize = 64;

/// Device index used for devices we talk to directly over USB/Bluetooth.
pub const DEVICE_INDEX_WIRED: u8 = 0xff;
/// Device index of the receiver itself when going through a Unifying/Lightspeed dongle.
pub const DEVICE_INDEX_RECEIVER: u8 = 0x00;
/// Paired-device indices behind a receiver.
pub const RECEIVER_CHILD_INDICES: [u8; 6] = [0x01, 0x02, 0x03, 0x04, 0x05, 0x06];

/// Software id tag placed in the low nibble of byte 3. The device echoes it back,
/// which lets us tell our own replies apart from unsolicited event notifications
/// (which always carry software id `0`).
pub const SOFTWARE_ID: u8 = 0x0a;

/// Feature index reported by the device when a request failed.
const ERROR_FEATURE_INDEX: u8 = 0xff;
/// HID++ 1.0 style error sub-id.
const ERROR_SUB_ID_V1: u8 = 0x8f;

const IO_TIMEOUT: Duration = Duration::from_millis(1000);
/// How long we keep draining unrelated reports while waiting for our reply.
const EXCHANGE_DEADLINE: Duration = Duration::from_millis(1500);
/// How long discovery waits for a device to prove it is there.
pub const DISCOVERY_DEADLINE: Duration = Duration::from_millis(200);
/// The same over Bluetooth LE, where an idle device may skip connection
/// events for up to half a second before it answers.
const DISCOVERY_DEADLINE_BLE: Duration = Duration::from_millis(800);
/// How long a receiver gets to refuse a slot; it takes 1 to 10 ms.
const REFUSAL_DEADLINE: Duration = Duration::from_millis(25);
/// How long a paired device gets to wake up and answer. An MX Master 4 behind
/// a Bolt receiver takes about 700 ms.
const WAKE_DEADLINE: Duration = Duration::from_millis(1000);
/// Requests kept in flight by `call_batch`. A Bolt receiver refuses some from
/// five on; three is as fast as four.
const BATCH_WINDOW: u8 = 3;
/// How long a batch waits for its next reply before giving up on the rest.
const BATCH_QUIET: Duration = Duration::from_millis(400);
/// Marks our pings; the device echoes it.
const PING_MARKER: u8 = 0x5a;
/// hidapi keeps its global errors in one unguarded string, so opening and
/// enumerating take turns.
pub(crate) static HIDAPI_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("hid error: {0}")]
    Hid(#[from] HidError),
    #[error("device is not connected")]
    NotConnected,
    #[error("timed out waiting for a reply from the device")]
    Timeout,
    #[error("device does not support feature {0:#06x}")]
    UnsupportedFeature(u16),
    #[error("device reported error: {0}")]
    Protocol(ProtocolError),
    #[error("malformed reply from device")]
    Malformed,
    #[error("{0}")]
    Other(String),
}

impl Error {
    pub fn other(msg: impl Into<String>) -> Self {
        Error::Other(msg.into())
    }
}

/// Serialized as a plain string so the Svelte side can render it directly.
impl Serialize for Error {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// HID++ 2.0 error codes (byte 5 of an error reply).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProtocolError(pub u8);

impl ProtocolError {
    /// Returned when a setting is refused, including when the device's onboard
    /// profile owns it and software is not allowed to change it.
    pub const INVALID_ARGUMENT: u8 = 0x02;

    pub const fn is_invalid_argument(self) -> bool {
        self.0 == Self::INVALID_ARGUMENT
    }

    /// The device is still working on the previous request.
    pub const BUSY: u8 = 0x08;

}

impl std::fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self.0 {
            0x00 => "no error",
            0x01 => "unknown",
            0x02 => "invalid argument",
            0x03 => "out of range",
            0x04 => "hardware error",
            0x05 => "logitech internal",
            0x06 => "invalid feature index",
            0x07 => "invalid function id",
            0x08 => "busy",
            0x09 => "unsupported",
            _ => "unspecified",
        };
        write!(f, "{name} ({:#04x})", self.0)
    }
}

// ---------------------------------------------------------------------------
// Packets
// ---------------------------------------------------------------------------

/// Which report size a message uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReportKind {
    Short,
    Long,
    VeryLong,
}

impl ReportKind {
    pub const fn report_id(self) -> u8 {
        match self {
            ReportKind::Short => REPORT_ID_SHORT,
            ReportKind::Long => REPORT_ID_LONG,
            ReportKind::VeryLong => REPORT_ID_VERY_LONG,
        }
    }

    pub const fn len(self) -> usize {
        match self {
            ReportKind::Short => SHORT_LEN,
            ReportKind::Long => LONG_LEN,
            ReportKind::VeryLong => VERY_LONG_LEN,
        }
    }

    pub const fn from_report_id(id: u8) -> Option<Self> {
        match id {
            REPORT_ID_SHORT => Some(ReportKind::Short),
            REPORT_ID_LONG => Some(ReportKind::Long),
            REPORT_ID_VERY_LONG => Some(ReportKind::VeryLong),
            _ => None,
        }
    }

    /// Number of parameter bytes carried after the 4 byte header.
    pub const fn params_len(self) -> usize {
        self.len() - 4
    }
}

/// A single HID++ message, in either direction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub kind: ReportKind,
    pub device_index: u8,
    pub feature_index: u8,
    /// High nibble = function id, low nibble = software id.
    pub func_and_sw: u8,
    pub params: Vec<u8>,
}

impl Packet {
    /// Builds a request. `params` is zero-padded / truncated to the report size.
    pub fn request(
        kind: ReportKind,
        device_index: u8,
        feature_index: u8,
        function_id: u8,
        params: &[u8],
    ) -> Self {
        let mut buf = vec![0u8; kind.params_len()];
        let n = params.len().min(buf.len());
        buf[..n].copy_from_slice(&params[..n]);
        Packet {
            kind,
            device_index,
            feature_index,
            func_and_sw: (function_id << 4) | (SOFTWARE_ID & 0x0f),
            params: buf,
        }
    }

    pub fn parse(raw: &[u8]) -> Option<Self> {
        if raw.len() < 4 {
            return None;
        }
        let kind = ReportKind::from_report_id(raw[0])?;
        // Some kernels hand back fewer bytes than the nominal report size.
        let end = raw.len().min(kind.len());
        Some(Packet {
            kind,
            device_index: raw[1],
            feature_index: raw[2],
            func_and_sw: raw[3],
            params: raw[4..end].to_vec(),
        })
    }

    /// The same request as a long report, parameters zero-padded. HID++ 2.0
    /// devices answer a long request exactly as they answer the short one.
    pub fn into_long(mut self) -> Self {
        self.params.resize(ReportKind::Long.params_len(), 0);
        self.kind = ReportKind::Long;
        self
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = vec![0u8; self.kind.len()];
        out[0] = self.kind.report_id();
        out[1] = self.device_index;
        out[2] = self.feature_index;
        out[3] = self.func_and_sw;
        let n = self.params.len().min(out.len() - 4);
        out[4..4 + n].copy_from_slice(&self.params[..n]);
        out
    }

    pub const fn function_id(&self) -> u8 {
        self.func_and_sw >> 4
    }

    pub const fn software_id(&self) -> u8 {
        self.func_and_sw & 0x0f
    }

    /// An unsolicited event (button press, battery change, …) carries software id 0.
    pub const fn is_notification(&self) -> bool {
        self.software_id() == 0
    }

    /// Error replies shift the whole message one slot left:
    ///
    /// ```text
    /// [0x10, device, 0xff, errored_feature_index, errored_fn|sw, code, 0x00]
    /// ```
    ///
    /// so the feature index we sent lands in `func_and_sw` and the code in
    /// `params[1]`. HID++ 1.0 errors use the same shape under sub-id `0x8f`.
    pub fn as_error(&self) -> Option<ProtocolError> {
        if self.is_error_reply() {
            return Some(ProtocolError(self.param(1)));
        }
        None
    }

    pub const fn is_error_reply(&self) -> bool {
        self.feature_index == ERROR_FEATURE_INDEX || self.feature_index == ERROR_SUB_ID_V1
    }

    /// For an error reply, the feature index of the request that failed.
    pub const fn errored_feature_index(&self) -> u8 {
        self.func_and_sw
    }

    pub fn param(&self, i: usize) -> u8 {
        self.params.get(i).copied().unwrap_or(0)
    }

    /// Big-endian u16 read from two consecutive parameter bytes.
    pub fn param_u16(&self, i: usize) -> u16 {
        u16::from_be_bytes([self.param(i), self.param(i + 1)])
    }
}

// ---------------------------------------------------------------------------
// Device identity
// ---------------------------------------------------------------------------

/// Everything needed to reopen a device later, plus how to address it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DeviceAddress {
    /// hidraw path, e.g. `/dev/hidraw3`. Unique per HID interface.
    pub path: String,
    pub vendor_id: u16,
    pub product_id: u16,
    /// `0xff` when talking straight to the device, `1..=6` behind a receiver.
    pub device_index: u8,
    /// USB port (`1-1`, `3-6`), set only when two receivers of the same model
    /// are attached: their children would otherwise share `046d:c547:1`.
    pub port: Option<String>,
}

impl DeviceAddress {
    /// Stable identifier handed to the frontend. Paths can change across replug,
    /// so we key on PID + index and keep the path as a reopen hint.
    pub fn id(&self) -> String {
        let base = format!("{:04x}:{:04x}:{}", self.vendor_id, self.product_id, self.device_index);
        match &self.port {
            Some(port) => format!("{base}@{port}"),
            None => base,
        }
    }
}

/// The USB port a hidraw node hangs off, e.g. `1-1` for
/// `/sys/…/usb1/1-1/1-1:1.2/0003:046D:C547.0004`: the path component right
/// before the interface (`1-1:1.2`). Stable for as long as the device stays
/// in the same socket.
pub fn usb_port(hidraw_path: &str) -> Option<String> {
    let node = std::path::Path::new(hidraw_path).file_name()?.to_str()?;
    let real = std::fs::canonicalize(format!("/sys/class/hidraw/{node}/device")).ok()?;
    let parts: Vec<&str> = real.iter().filter_map(|c| c.to_str()).collect();
    let iface = parts.iter().position(|c| c.contains(':') && c.contains('.') && c.contains('-'))?;
    parts.get(iface.checked_sub(1)?).map(|s| s.to_string())
}

// ---------------------------------------------------------------------------
// Handle
// ---------------------------------------------------------------------------

/// An opened HID++ endpoint with a cached feature-index table.
pub struct Handle {
    device: HidDevice,
    pub address: DeviceAddress,
    /// feature id -> (index, version)
    feature_cache: HashMap<u16, (u8, u8)>,
    /// Features the device has already told us it does not have. Without this,
    /// every battery poll would re-ask for `0x1004` on a device that only has
    /// `0x1000`, costing a round trip each time.
    unsupported: HashSet<u16>,
    /// Largest report the device accepted so far; long is the safe default.
    pub protocol_version: (u8, u8),
    /// Unsolicited notifications (software id 0) seen while draining or
    /// waiting for a reply — button spy reports, battery events. Consumed by
    /// [`Handle::poll_events`].
    events: std::collections::VecDeque<Packet>,
    /// False when the HID descriptor declares no short (`0x10`) report, as on
    /// Bluetooth Low Energy devices. Short requests are then sent as long ones.
    short_supported: bool,
    /// Effect ids per lighting zone, which never change on a device.
    pub(crate) zone_effects: HashMap<u8, Vec<u8>>,
    /// When the device last sent something on its own. Over Bluetooth that
    /// includes ordinary typing; only the time is kept, never the report.
    pub last_input: Option<Instant>,
}

/// Opens a hidraw node for non-blocking reads.
fn open_hidraw(api: &HidApi, path: &str) -> Result<HidDevice> {
    let cpath = std::ffi::CString::new(path).map_err(|_| Error::other("hid path contained a NUL byte"))?;
    let _turn = HIDAPI_LOCK.lock();
    let device = api.open_path(&cpath)?;
    device.set_blocking_mode(false)?;
    Ok(device)
}

fn ping_request(device_index: u8) -> Packet {
    Packet::request(
        ReportKind::Short,
        device_index,
        features::root::INDEX,
        features::root::FN_GET_PROTOCOL_VERSION,
        &[0x00, 0x00, PING_MARKER],
    )
}

/// The protocol version in a ping reply, or `None` for any other packet.
fn ping_version(reply: &Packet) -> Option<(u8, u8)> {
    let ours = reply.feature_index == features::root::INDEX
        && reply.func_and_sw == (features::root::FN_GET_PROTOCOL_VERSION << 4 | SOFTWARE_ID);
    (ours && reply.param(2) == PING_MARKER).then(|| (reply.param(0), reply.param(1)))
}

/// Pings a receiver's slots and returns the ones that answered, with their
/// protocol version.
///
/// The receiver itself refuses a slot with no reachable device, within a few
/// milliseconds. One that stays silent holds a paired device that is waking
/// up, so only those are waited for, all at the same time.
pub fn ping_slots(api: &HidApi, path: &str, slots: &[u8]) -> Result<Vec<(u8, (u8, u8))>> {
    if slots.is_empty() {
        return Ok(Vec::new());
    }
    let device = open_hidraw(api, path)?;
    let mut pending: Vec<u8> = Vec::new();
    let mut alive = Vec::new();
    for slot in slots {
        // One at a time: receivers drop refusals when asked in a burst.
        device.write(&ping_request(*slot).to_bytes())?;
        pending.push(*slot);
        collect_pings(&device, &mut pending, &mut alive, REFUSAL_DEADLINE, |pending| !pending.contains(slot))?;
    }
    collect_pings(&device, &mut pending, &mut alive, WAKE_DEADLINE, |pending| pending.is_empty())?;
    alive.sort_unstable();
    Ok(alive)
}

/// Reads ping replies until `done` or `limit`, moving the slots that answered
/// from `pending` to `alive` and dropping the refused ones.
fn collect_pings(
    device: &HidDevice,
    pending: &mut Vec<u8>,
    alive: &mut Vec<(u8, (u8, u8))>,
    limit: Duration,
    done: impl Fn(&[u8]) -> bool,
) -> Result<()> {
    let deadline = Instant::now() + limit;
    let mut buf = [0u8; VERY_LONG_LEN];
    while !done(pending) {
        let left = deadline.saturating_duration_since(Instant::now()).as_millis() as i32;
        if left <= 0 {
            break;
        }
        let n = device.read_timeout(&mut buf, left)?;
        let Some(reply) = Packet::parse(&buf[..n]) else { continue };
        if !pending.contains(&reply.device_index) {
            continue;
        }
        if let Some(version) = ping_version(&reply) {
            alive.push((reply.device_index, version));
        } else if !is_ping_refusal(&reply) {
            continue;
        }
        pending.retain(|s| *s != reply.device_index);
    }
    Ok(())
}

/// Which request in flight (function and software id, position) a packet
/// answers, whether with data or with an error.
fn batch_match(reply: &Packet, feature_index: u8, in_flight: &[(u8, usize)]) -> Option<usize> {
    let (index, func_and_sw) = if reply.is_error_reply() {
        (reply.errored_feature_index(), reply.param(0))
    } else {
        (reply.feature_index, reply.func_and_sw)
    };
    in_flight.iter().position(|(f, _)| index == feature_index && *f == func_and_sw)
}

/// An error reply to our own ping, not to another program's request.
fn is_ping_refusal(reply: &Packet) -> bool {
    reply.is_error_reply()
        && reply.errored_feature_index() == features::root::INDEX
        && reply.param(0) == (features::root::FN_GET_PROTOCOL_VERSION << 4 | SOFTWARE_ID)
}

/// Notifications older than this are dropped rather than replayed late.
const MAX_QUEUED_EVENTS: usize = 64;

impl Handle {
    /// Opens the HID++ endpoint described by `address`.
    pub fn open(api: &HidApi, address: DeviceAddress) -> Result<Self> {
        let mut handle = Self::open_silent(api, address)?;
        handle.protocol_version = handle.ping().unwrap_or((0, 0));
        Ok(handle)
    }

    /// Opens an endpoint and proves the device answers, without the long wait
    /// `open` gives a silent one. Fails with [`Error::Timeout`] then.
    pub fn open_for_discovery(api: &HidApi, address: DeviceAddress) -> Result<Self> {
        let mut handle = Self::open_silent(api, address)?;
        handle.protocol_version = handle.ping_fast()?;
        Ok(handle)
    }

    /// Opens an endpoint already known to answer with `version`.
    pub fn open_known(api: &HidApi, address: DeviceAddress, version: (u8, u8)) -> Result<Self> {
        let mut handle = Self::open_silent(api, address)?;
        handle.protocol_version = version;
        Ok(handle)
    }

    /// Opens the node without sending anything.
    fn open_silent(api: &HidApi, address: DeviceAddress) -> Result<Self> {
        let device = open_hidraw(api, &address.path)?;
        // Unknown descriptor (not hidraw, unreadable): keep the old behaviour.
        let short_supported = report_ids(&address.path)
            .map(|ids| ids.contains(&REPORT_ID_SHORT))
            .unwrap_or(true);
        Ok(Handle {
            device,
            address,
            feature_cache: HashMap::new(),
            unsupported: HashSet::new(),
            protocol_version: (0, 0),
            events: std::collections::VecDeque::new(),
            short_supported,
            zone_effects: HashMap::new(),
            last_input: None,
        })
    }

    /// Root feature function 1: returns the HID++ protocol version and proves the
    /// device index is actually alive (a sleeping wireless device will time out).
    pub fn ping(&mut self) -> Result<(u8, u8)> {
        self.ping_within(EXCHANGE_DEADLINE)
    }

    /// [`Handle::ping`] with the short discovery deadline.
    pub fn ping_fast(&mut self) -> Result<(u8, u8)> {
        let ble = !self.short_supported;
        self.ping_within(if ble { DISCOVERY_DEADLINE_BLE } else { DISCOVERY_DEADLINE })
    }

    fn ping_within(&mut self, limit: Duration) -> Result<(u8, u8)> {
        let reply = self.exchange_within(ping_request(self.address.device_index), limit)?;
        ping_version(&reply).ok_or(Error::Malformed)
    }

    /// Writes a request whose reply never comes, such as a host switch.
    pub fn send(&mut self, feature_index: u8, function_id: u8, params: &[u8]) -> Result<()> {
        let kind = if self.short_supported { ReportKind::Short } else { ReportKind::Long };
        let request = Packet::request(kind, self.address.device_index, feature_index, function_id, params);
        self.device.write(&request.to_bytes())?;
        Ok(())
    }

    /// Resolves a feature id to its runtime index, caching the result.
    ///
    /// Returns [`Error::UnsupportedFeature`] when the device answers with index 0,
    /// which is the protocol's way of saying "I don't have that feature".
    pub fn feature_index(&mut self, feature_id: u16) -> Result<u8> {
        if let Some((idx, _)) = self.feature_cache.get(&feature_id) {
            return Ok(*idx);
        }
        if self.unsupported.contains(&feature_id) {
            return Err(Error::UnsupportedFeature(feature_id));
        }
        let [hi, lo] = feature_id.to_be_bytes();
        let reply = self.exchange(Packet::request(
            ReportKind::Short,
            self.address.device_index,
            features::root::INDEX,
            features::root::FN_GET_FEATURE,
            &[hi, lo],
        ))?;
        let index = reply.param(0);
        let version = reply.param(2);
        if index == 0 {
            self.unsupported.insert(feature_id);
            return Err(Error::UnsupportedFeature(feature_id));
        }
        self.feature_cache.insert(feature_id, (index, version));
        Ok(index)
    }

    pub fn feature_version(&mut self, feature_id: u16) -> Result<u8> {
        self.feature_index(feature_id)?;
        Ok(self.feature_cache.get(&feature_id).map(|(_, v)| *v).unwrap_or(0))
    }

    /// Looks up many features at once, so the calls to `feature_index` that
    /// follow find them cached. Whatever goes unanswered is left to those.
    pub fn prefetch_features(&mut self, ids: &[u16]) -> Result<()> {
        let wanted: Vec<u16> = ids
            .iter()
            .copied()
            .filter(|id| !self.feature_cache.contains_key(id) && !self.unsupported.contains(id))
            .collect();
        let params: Vec<Vec<u8>> = wanted.iter().map(|id| id.to_be_bytes().to_vec()).collect();
        let replies = self.call_batch(features::root::INDEX, features::root::FN_GET_FEATURE, &params)?;
        for (id, reply) in wanted.into_iter().zip(replies) {
            match reply {
                Some(r) if r.param(0) != 0 => {
                    self.feature_cache.insert(id, (r.param(0), r.param(2)));
                }
                Some(_) => {
                    self.unsupported.insert(id);
                }
                None => {}
            }
        }
        Ok(())
    }

    /// Sends one request per entry of `params` to the same function, a few at
    /// a time, which saves most of the radio's round trips. For reads only.
    /// `None` marks a request that was refused or not answered.
    fn call_batch(&mut self, feature_index: u8, function_id: u8, params: &[Vec<u8>]) -> Result<Vec<Option<Packet>>> {
        let mut replies: Vec<Option<Packet>> = vec![None; params.len()];
        // Each request in flight has its own software id, to match its reply.
        let mut free: Vec<u8> = (0..BATCH_WINDOW).map(|i| SOFTWARE_ID - i).collect();
        let mut in_flight: Vec<(u8, usize)> = Vec::new();
        let mut next = 0;
        let mut heard = Instant::now();
        let mut buf = [0u8; VERY_LONG_LEN];
        self.drain();
        while next < params.len() || !in_flight.is_empty() {
            while next < params.len() && !free.is_empty() {
                let func_and_sw = function_id << 4 | free.pop().expect("not empty");
                let kind = if self.short_supported { ReportKind::Short } else { ReportKind::Long };
                let mut request = Packet::request(kind, self.address.device_index, feature_index, function_id, &params[next]);
                request.func_and_sw = func_and_sw;
                self.device.write(&request.to_bytes()).map_err(|e| match e {
                    HidError::HidApiError { .. } => Error::NotConnected,
                    other => Error::Hid(other),
                })?;
                in_flight.push((func_and_sw, next));
                next += 1;
            }
            let left = BATCH_QUIET.saturating_sub(heard.elapsed()).as_millis() as i32;
            if left == 0 {
                break;
            }
            let n = self.device.read_timeout(&mut buf, left)?;
            if n == 0 {
                continue;
            }
            let Some(reply) = Packet::parse(&buf[..n]).filter(|p| p.device_index == self.address.device_index) else {
                self.queue_if_event(&buf[..n]);
                continue;
            };
            let Some(at) = batch_match(&reply, feature_index, &in_flight) else {
                self.queue_if_event(&buf[..n]);
                continue;
            };
            let (func_and_sw, request) = in_flight.swap_remove(at);
            if !reply.is_error_reply() {
                replies[request] = Some(reply);
            }
            free.push(func_and_sw & 0x0f);
            heard = Instant::now();
        }
        Ok(replies)
    }

    /// The index of a feature that was already looked up; sends nothing.
    pub fn known_index(&self, feature_id: u16) -> Option<u8> {
        self.feature_cache.get(&feature_id).map(|(index, _)| *index)
    }

    pub fn supports(&mut self, feature_id: u16) -> bool {
        self.feature_index(feature_id).is_ok()
    }

    /// Enumerates every feature the device exposes via the FeatureSet feature (`0x0001`).
    /// Primarily a debugging aid — normal calls go through [`Handle::feature_index`].
    pub fn enumerate_features(&mut self) -> Result<Vec<(u16, u8, u8)>> {
        let idx = self.feature_index(features::feature_set::ID)?;
        let count = self
            .call(idx, features::feature_set::FN_GET_COUNT, &[], ReportKind::Short)?
            .param(0);

        let mut out = Vec::with_capacity(count as usize + 1);
        out.push((features::root::ID, 0u8, 0u8));
        let params: Vec<Vec<u8>> = (1..=count).map(|i| vec![i]).collect();
        let replies = self.call_batch(idx, features::feature_set::FN_GET_FEATURE_ID, &params)?;
        for (i, reply) in (1..=count).zip(replies) {
            let reply = match reply {
                Some(reply) => reply,
                None => self.call(idx, features::feature_set::FN_GET_FEATURE_ID, &[i], ReportKind::Short)?,
            };
            let id = reply.param_u16(0);
            let ftype = reply.param(2);
            let version = reply.param(3);
            self.unsupported.remove(&id);
            self.feature_cache.entry(id).or_insert((i, version));
            out.push((id, i, ftype));
        }
        Ok(out)
    }

    /// Calls `function_id` on an already-resolved feature index.
    pub fn call(
        &mut self,
        feature_index: u8,
        function_id: u8,
        params: &[u8],
        kind: ReportKind,
    ) -> Result<Packet> {
        let request = Packet::request(kind, self.address.device_index, feature_index, function_id, params);
        // A G915 answers "busy" while it commits the previous lighting change;
        // the same request goes through a moment later.
        let mut attempt = 0;
        loop {
            match self.exchange(request.clone()) {
                Err(Error::Protocol(ProtocolError(ProtocolError::BUSY))) if attempt < 20 => {
                    attempt += 1;
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                other => return other,
            }
        }
    }

    /// Resolves the feature id then calls it. The common path.
    pub fn call_feature(
        &mut self,
        feature_id: u16,
        function_id: u8,
        params: &[u8],
        kind: ReportKind,
    ) -> Result<Packet> {
        let index = self.feature_index(feature_id)?;
        self.call(index, function_id, params, kind)
    }

    /// Writes a request and waits for the matching reply.
    ///
    /// Replies are correlated on `(device_index, feature_index, function|software id)`.
    /// Anything else — notifications, traffic for a sibling device on the same
    /// receiver — is discarded, so an idle mouse moving does not desync us.
    pub fn exchange(&mut self, request: Packet) -> Result<Packet> {
        self.exchange_within(request, EXCHANGE_DEADLINE)
    }

    fn exchange_within(&mut self, mut request: Packet, limit: Duration) -> Result<Packet> {
        if request.kind == ReportKind::Short && !self.short_supported {
            request = request.into_long();
        }
        let bytes = request.to_bytes();
        // Drop anything stale that arrived since the last call.
        self.drain();

        // A failed write means the node is gone. The message is localised
        // ("Enheten finns inte" on a Swedish system), so it is not matched.
        self.device.write(&bytes).map_err(|e| match e {
            HidError::HidApiError { .. } => Error::NotConnected,
            other => Error::Hid(other),
        })?;

        let deadline = Instant::now() + limit;
        let mut buf = [0u8; VERY_LONG_LEN];
        while Instant::now() < deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let timeout_ms = remaining.min(IO_TIMEOUT).as_millis() as i32;
            let n = self.device.read_timeout(&mut buf, timeout_ms.max(1))?;
            if n == 0 {
                continue;
            }
            let Some(reply) = Packet::parse(&buf[..n]) else {
                self.last_input = Some(Instant::now());
                continue;
            };
            if reply.device_index != request.device_index {
                continue;
            }
            if reply.is_notification() && !reply.is_error_reply() {
                self.queue_if_event(&buf[..n]);
                continue;
            }
            if let Some(err) = reply.as_error() {
                // Only claim the error if it refers to the request we just sent.
                if reply.errored_feature_index() == request.feature_index
                    || reply.feature_index == ERROR_SUB_ID_V1
                {
                    return Err(Error::Protocol(err));
                }
                continue;
            }
            if reply.feature_index == request.feature_index
                && reply.func_and_sw == request.func_and_sw
            {
                return Ok(reply);
            }
            // Otherwise: a notification or another device's traffic — keep waiting.
        }
        Err(Error::Timeout)
    }

    /// Non-blocking read of one pending notification, if any.
    pub fn poll_notification(&mut self) -> Result<Option<Packet>> {
        let mut buf = [0u8; VERY_LONG_LEN];
        let n = self.device.read_timeout(&mut buf, 0)?;
        if n == 0 {
            return Ok(None);
        }
        Ok(Packet::parse(&buf[..n]).filter(|p| p.is_notification()))
    }

    fn drain(&mut self) {
        let mut buf = [0u8; VERY_LONG_LEN];
        // Bounded so a chatty device can never trap us here.
        for _ in 0..32 {
            match self.device.read_timeout(&mut buf, 0) {
                Ok(0) | Err(_) => break,
                Ok(n) => self.queue_if_event(&buf[..n]),
            }
        }
    }

    /// Keeps a notification for `poll_events`; replies and errors are not events.
    fn queue_if_event(&mut self, raw: &[u8]) {
        let Some(p) = Packet::parse(raw) else {
            // Not HID++: over Bluetooth, a key or pointer report.
            self.last_input = Some(Instant::now());
            return;
        };
        if p.is_notification() && !p.is_error_reply() && p.device_index == self.address.device_index {
            if self.events.len() >= MAX_QUEUED_EVENTS {
                self.events.pop_front();
            }
            self.last_input = Some(Instant::now());
            self.events.push_back(p);
        }
    }

    /// Reads whatever the device has sent on its own and returns every queued
    /// notification. Non-blocking.
    pub fn poll_events(&mut self) -> Vec<Packet> {
        self.drain();
        self.events.drain(..).collect()
    }
}

// ---------------------------------------------------------------------------
// Enumeration
// ---------------------------------------------------------------------------

/// A HID interface that looks like it speaks HID++.
#[derive(Debug, Clone)]
pub struct Endpoint {
    pub address: DeviceAddress,
    /// Product string reported by the HID descriptor, when present.
    pub hid_product: Option<String>,
    pub serial: Option<String>,
    /// True when this endpoint is a Unifying/Lightspeed receiver rather than a
    /// directly attached device.
    pub is_receiver: bool,
    /// True when the device is connected straight over Bluetooth.
    pub bluetooth: bool,
}

/// Vendor usage page Logitech uses for HID++ over USB and receivers.
const USAGE_PAGE_HIDPP: u16 = 0xff00;
/// Vendor usage page / usage Logitech uses for HID++ over Bluetooth Low Energy.
const USAGE_PAGE_HIDPP_BLE: u16 = 0xff43;
const USAGE_HIDPP_BLE: u16 = 0x0202;
/// `BUS_BLUETOOTH` from `linux/input.h`, as it appears in a hidraw uevent's `HID_ID`.
const BUS_BLUETOOTH: u16 = 0x0005;

/// True for a HID interface that carries HID++ traffic.
fn is_hidpp_interface(usage_page: u16, usage: u16, interface_number: i32) -> bool {
    usage_page == USAGE_PAGE_HIDPP
        || (usage_page == USAGE_PAGE_HIDPP_BLE && usage == USAGE_HIDPP_BLE)
        || (usage_page == 0 && (interface_number == 1 || interface_number == 2))
}

/// The bus a hidraw node is on (`0x0003` USB, `0x0005` Bluetooth), from the
/// `HID_ID=0005:0000046D:0000B378` line of its uevent.
fn hidraw_bus(hidraw_path: &str) -> Option<u16> {
    let node = std::path::Path::new(hidraw_path).file_name()?.to_str()?;
    let uevent = std::fs::read_to_string(format!("/sys/class/hidraw/{node}/device/uevent")).ok()?;
    let id = uevent.lines().find_map(|l| l.strip_prefix("HID_ID="))?;
    u16::from_str_radix(id.split(':').next()?, 16).ok()
}

/// True for a sysfs HID device name such as `0003:046D:C547.0010`.
fn is_hid_device_name(name: &str) -> bool {
    let Some((ids, instance)) = name.rsplit_once('.') else { return false };
    let parts: Vec<&str> = ids.split(':').collect();
    parts.len() == 3
        && parts.iter().all(|p| p.len() == 4 && p.chars().all(|c| c.is_ascii_hexdigit()))
        && !instance.is_empty()
        && instance.chars().all(|c| c.is_ascii_hexdigit())
}

/// True when a real sysfs HID device path is nested inside another HID device,
/// e.g. `…/0003:046D:C547.0010/0003:046D:4099.0011`: the node the kernel's
/// `logitech-dj` driver creates for a device paired to a receiver.
fn is_nested_hid_path(real_path: &std::path::Path) -> bool {
    let name_of = |p: Option<&std::path::Path>| p.and_then(|p| p.file_name()).and_then(|n| n.to_str()).map(str::to_owned);
    match (name_of(Some(real_path)), name_of(real_path.parent())) {
        (Some(me), Some(parent)) => is_hid_device_name(&me) && is_hid_device_name(&parent),
        _ => false,
    }
}

/// True for the per-device node of a device paired to a receiver. That node
/// rewrites the device index on the way out but not on replies, so requests on
/// it never match and each one waits out the full timeout. The same device is
/// reached through the receiver's own node instead.
fn is_receiver_child_node(hidraw_path: &str) -> bool {
    let Some(node) = std::path::Path::new(hidraw_path).file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    std::fs::canonicalize(format!("/sys/class/hidraw/{node}/device"))
        .map(|real| is_nested_hid_path(&real))
        .unwrap_or(false)
}

/// Every report id a hidraw node's descriptor declares, or `None` when the
/// descriptor cannot be read.
fn report_ids(hidraw_path: &str) -> Option<HashSet<u8>> {
    let node = std::path::Path::new(hidraw_path).file_name()?.to_str()?;
    let descriptor = std::fs::read(format!("/sys/class/hidraw/{node}/device/report_descriptor")).ok()?;
    Some(parse_report_ids(&descriptor))
}

/// Walks a HID report descriptor item by item and collects its Report ID
/// items (`0x85 <id>`). Walking, rather than searching for the two bytes,
/// keeps data bytes that happen to read `85 10` from counting.
fn parse_report_ids(descriptor: &[u8]) -> HashSet<u8> {
    const LONG_ITEM: u8 = 0xfe;
    const REPORT_ID_ITEM: u8 = 0x85;
    let mut ids = HashSet::new();
    let mut i = 0;
    while i < descriptor.len() {
        let prefix = descriptor[i];
        if prefix == LONG_ITEM {
            // [0xfe, data_size, long_item_tag, data...]
            let size = descriptor.get(i + 1).copied().unwrap_or(0) as usize;
            i += 3 + size;
            continue;
        }
        let size = match prefix & 0x03 {
            3 => 4,
            n => n as usize,
        };
        if prefix == REPORT_ID_ITEM {
            if let Some(id) = descriptor.get(i + 1) {
                ids.insert(*id);
            }
        }
        i += 1 + size;
    }
    ids
}

/// Finds every Logitech HID++ endpoint on the system.
///
/// Logitech devices expose several HID interfaces (mouse, keyboard, consumer
/// control, HID++). Only the vendor one accepts HID++ traffic: usage page
/// `0xFF00` over USB and receivers, `0xFF43` usage `0x0202` over Bluetooth.
/// Backends that do not report usage pages fall back to interface number 1/2.
pub fn enumerate(api: &HidApi) -> Vec<Endpoint> {
    let mut out = Vec::new();
    for info in api.device_list() {
        if info.vendor_id() != LOGITECH_VID {
            continue;
        }
        // Classic wheels have a HID++-shaped interface that never answers;
        // they are driven by `wheel` instead.
        if crate::wheel::is_classic(info.product_id()) {
            continue;
        }
        if !is_hidpp_interface(info.usage_page(), info.usage(), info.interface_number()) {
            continue;
        }
        let Some(path) = info.path().to_str().ok().map(str::to_owned) else {
            continue;
        };
        // A given hidraw node may be listed once per usage; keep the first.
        if out.iter().any(|e: &Endpoint| e.address.path == path) {
            continue;
        }
        if is_receiver_child_node(&path) {
            continue;
        }
        let pid = info.product_id();
        let bluetooth = hidraw_bus(&path) == Some(BUS_BLUETOOTH);
        out.push(Endpoint {
            address: DeviceAddress {
                path,
                vendor_id: info.vendor_id(),
                product_id: pid,
                device_index: DEVICE_INDEX_WIRED,
                port: None,
            },
            hid_product: info.product_string().map(str::to_owned),
            serial: info.serial_number().map(str::to_owned),
            is_receiver: registry::is_receiver(pid),
            bluetooth,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_request_round_trips() {
        let p = Packet::request(ReportKind::Short, 0xff, 0x00, 0x00, &[0x22, 0x01]);
        let bytes = p.to_bytes();
        assert_eq!(bytes.len(), SHORT_LEN);
        assert_eq!(bytes[0], REPORT_ID_SHORT);
        assert_eq!(bytes[3], SOFTWARE_ID); // function 0, software id in low nibble
        assert_eq!(&bytes[4..], &[0x22, 0x01, 0x00]);
        assert_eq!(Packet::parse(&bytes).unwrap(), p);
    }

    #[test]
    fn long_request_is_padded() {
        let p = Packet::request(ReportKind::Long, 0x01, 0x0a, 0x03, &[0x00, 0x1f, 0x40]);
        let bytes = p.to_bytes();
        assert_eq!(bytes.len(), LONG_LEN);
        assert_eq!(bytes[3], (0x03 << 4) | SOFTWARE_ID);
        assert!(bytes[7..].iter().all(|b| *b == 0));
    }

    // HID++ collection of an MX Keys S over Bluetooth (046d:b378): long only.
    const BLE_DESCRIPTOR: [u8; 28] = [
        0x06, 0x43, 0xff, 0x0a, 0x02, 0x02, 0xa1, 0x01, 0x85, 0x11, 0x95, 0x13, 0x75, 0x08,
        0x15, 0x00, 0x26, 0xff, 0x00, 0x09, 0x02, 0x81, 0x00, 0x09, 0x02, 0x91, 0x00, 0xc0,
    ];
    // Short and long HID++ collections of a G502 X PLUS behind its receiver.
    const RECEIVER_DESCRIPTOR: [u8; 38] = [
        0x06, 0x00, 0xff, 0x09, 0x01, 0xa1, 0x01, 0x85, 0x10, 0x75, 0x08, 0x95, 0x06, 0x15,
        0x00, 0x26, 0xff, 0x00, 0x09, 0x01, 0x81, 0x00, 0x09, 0x01, 0x91, 0x00, 0xc0, 0x06,
        0x00, 0xff, 0x09, 0x02, 0xa1, 0x01, 0x85, 0x11, 0x75, 0x08,
    ];

    #[test]
    fn bluetooth_descriptor_has_only_the_long_report() {
        let ids = parse_report_ids(&BLE_DESCRIPTOR);
        assert!(ids.contains(&REPORT_ID_LONG));
        assert!(!ids.contains(&REPORT_ID_SHORT));
    }

    #[test]
    fn receiver_descriptor_has_short_and_long_reports() {
        let ids = parse_report_ids(&RECEIVER_DESCRIPTOR);
        assert!(ids.contains(&REPORT_ID_SHORT));
        assert!(ids.contains(&REPORT_ID_LONG));
    }

    #[test]
    fn report_id_bytes_inside_item_data_are_not_report_ids() {
        // Usage Page 0x1085 (data bytes 85 10), then a real Report ID 0x11.
        let ids = parse_report_ids(&[0x06, 0x85, 0x10, 0x85, 0x11]);
        assert_eq!(ids, HashSet::from([0x11]));
    }

    #[test]
    fn bluetooth_hidpp_interface_is_recognised() {
        assert!(is_hidpp_interface(USAGE_PAGE_HIDPP_BLE, USAGE_HIDPP_BLE, -1));
        assert!(is_hidpp_interface(USAGE_PAGE_HIDPP, 0x0001, 2));
        // The keyboard collection of the same Bluetooth device is not HID++.
        assert!(!is_hidpp_interface(0x0001, 0x0006, -1));
        assert!(!is_hidpp_interface(USAGE_PAGE_HIDPP_BLE, 0x0001, -1));
    }

    #[test]
    fn receiver_child_nodes_are_recognised_by_their_sysfs_path() {
        use std::path::Path;
        // Paths read off a G502 X PLUS behind a c547 receiver and an MX Keys S over Bluetooth.
        let usb = "/sys/devices/pci0000:00/0000:00:14.0/usb1/1-1/1-1.4/1-1.4.3/1-1.4.3:1.2";
        assert!(is_nested_hid_path(Path::new(&format!("{usb}/0003:046D:C547.0010/0003:046D:4099.0011"))));
        assert!(!is_nested_hid_path(Path::new(&format!("{usb}/0003:046D:C547.0010"))));
        assert!(!is_nested_hid_path(Path::new("/sys/devices/virtual/misc/uhid/0005:046D:B378.000D")));
        assert!(is_hid_device_name("0003:046D:C547.0010"));
        assert!(!is_hid_device_name("1-1.4.3:1.2"));
        assert!(!is_hid_device_name("uhid"));
    }

    #[test]
    fn short_request_promoted_to_long_keeps_its_header_and_params() {
        let short = Packet::request(ReportKind::Short, 0xff, 0x00, 0x01, &[0x00, 0x00, 0x5a]);
        let long = short.clone().into_long();
        assert_eq!(long.kind, ReportKind::Long);
        let bytes = long.to_bytes();
        assert_eq!(bytes.len(), LONG_LEN);
        assert_eq!(bytes[0], REPORT_ID_LONG);
        assert_eq!(&bytes[1..7], &short.to_bytes()[1..7]);
        assert!(bytes[7..].iter().all(|b| *b == 0));
    }

    #[test]
    fn function_and_software_id_split() {
        let p = Packet::request(ReportKind::Short, 0xff, 0x05, 0x0b, &[]);
        assert_eq!(p.function_id(), 0x0b);
        assert_eq!(p.software_id(), SOFTWARE_ID);
        assert!(!p.is_notification());
    }

    #[test]
    fn ping_replies_are_told_from_other_traffic() {
        let reply = Packet::parse(&[REPORT_ID_SHORT, 0x02, 0x00, 0x1a, 0x04, 0x05, PING_MARKER]).unwrap();
        assert_eq!(ping_version(&reply), Some((4, 5)));
        // Another program's ping (software id 0xb) and an error are not ours.
        let other = Packet::parse(&[REPORT_ID_SHORT, 0x02, 0x00, 0x1b, 0x04, 0x05, PING_MARKER]).unwrap();
        assert_eq!(ping_version(&other), None);
        let empty_slot = Packet::parse(&[REPORT_ID_SHORT, 0x03, 0x8f, 0x00, 0x1a, 0x08, 0x00]).unwrap();
        assert_eq!(ping_version(&empty_slot), None);
        assert!(is_ping_refusal(&empty_slot));
        // The refusal of another program's ping says nothing about ours.
        let theirs = Packet::parse(&[REPORT_ID_SHORT, 0x03, 0x8f, 0x00, 0x11, 0x08, 0x00]).unwrap();
        assert!(!is_ping_refusal(&theirs));
    }

    #[test]
    fn batched_replies_go_to_their_own_request() {
        let in_flight = [(0x0a, 0), (0x09, 1), (0x08, 2)];
        let hit = |raw: &[u8]| batch_match(&Packet::parse(raw).unwrap(), 0, &in_flight);
        assert_eq!(hit(&[REPORT_ID_SHORT, 0x02, 0x00, 0x08, 0x0d, 0x00, 0x05]), Some(2), "answered out of order");
        assert_eq!(hit(&[REPORT_ID_SHORT, 0x02, 0x8f, 0x00, 0x09, 0x04, 0x00]), Some(1), "refused");
        assert_eq!(hit(&[REPORT_ID_SHORT, 0x02, 0x00, 0x0c, 0x0d, 0x00, 0x05]), None, "another program's");
        assert_eq!(hit(&[REPORT_ID_SHORT, 0x02, 0x07, 0x09, 0x0d, 0x00, 0x05]), None, "another feature");
    }

    #[test]
    fn detects_protocol_errors() {
        // [0x10, dev, 0xff, errored_feature_idx, errored_fn|sw, code, 0]
        let raw = [REPORT_ID_SHORT, 0xff, 0xff, 0x0a, 0x1a, 0x09, 0x00];
        let packet = Packet::parse(&raw).unwrap();
        let err = packet.as_error().unwrap();
        assert_eq!(err, ProtocolError(0x09));
        assert_eq!(err.to_string(), "unsupported (0x09)");
        assert_eq!(packet.errored_feature_index(), 0x0a);

        // A successful reply from the same feature is not mistaken for an error.
        let ok = Packet::parse(&[REPORT_ID_SHORT, 0xff, 0x0a, 0x1a, 0x00, 0x06, 0x40]).unwrap();
        assert!(ok.as_error().is_none());
    }

    #[test]
    fn notifications_have_software_id_zero() {
        let raw = [REPORT_ID_SHORT, 0x01, 0x06, 0x00, 0x50, 0x00, 0x00];
        let p = Packet::parse(&raw).unwrap();
        assert!(p.is_notification());
        assert!(p.as_error().is_none());
    }

    #[test]
    fn parses_truncated_reports() {
        let raw = [REPORT_ID_LONG, 0xff, 0x0a, 0x2a, 0x00, 0x06, 0x40];
        let p = Packet::parse(&raw).unwrap();
        assert_eq!(p.kind, ReportKind::Long);
        assert_eq!(p.param_u16(1), 1600);
    }
}
