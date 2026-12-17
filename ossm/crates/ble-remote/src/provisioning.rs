//! WiFi settings sent by a remote over BLE (the `provisioning` feature).
//!
//! A remote (e.g. the M5 remote) writes the [`WifiMode`] to the WiFi config
//! characteristic. The firmware receives it through [`REQUEST`] and reports
//! its connection in the WiFi status characteristic via [`set_status`].
//!
//! Writes are only accepted on an encrypted link (LE Secure Connections
//! pairing) and while the firmware allows it ([`set_allowed`]), e.g. shortly
//! after boot and while the machine is not moving.
//!
//! Payload: `[version = 1][mode][ssid_len][ssid][password_len][password]`,
//! mode 0 = direct (no WiFi), 1 = home WiFi.

use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use heapless::String;
use trouble_host::prelude::*;

pub const MAX_SSID_LENGTH: usize = 32;
pub const MAX_PASSWORD_LENGTH: usize = 64;
/// Largest valid payload
pub const MAX_PAYLOAD_LENGTH: usize = 4 + MAX_SSID_LENGTH + MAX_PASSWORD_LENGTH;
pub const MAX_STATUS_LENGTH: usize = 64;

const PAYLOAD_VERSION: u8 = 1;
const MODE_DIRECT: u8 = 0;
const MODE_HOME: u8 = 1;

/// How the machine connects to its remotes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WifiMode {
    /// No WiFi: ESP-NOW on the default channel, talking directly to the remote.
    Direct,
    /// Join the home WiFi (the remote follows its channel).
    Home {
        ssid: String<MAX_SSID_LENGTH>,
        password: String<MAX_PASSWORD_LENGTH>,
    },
}

/// The latest accepted WiFi settings, for the firmware to apply.
pub static REQUEST: Signal<CriticalSectionRawMutex, WifiMode> = Signal::new();

static ALLOWED: AtomicBool = AtomicBool::new(false);
static CONTROL_CODE: Mutex<CriticalSectionRawMutex, RefCell<String<8>>> =
    Mutex::new(RefCell::new(String::new()));

/// The code that unlocks control over the WebSocket, readable by paired
/// remotes only (e.g. to show it as a QR code). Empty: control is disabled.
pub fn set_control_code(code: &str) {
    CONTROL_CODE.lock(|cell| {
        let mut value = cell.borrow_mut();
        value.clear();
        let _ = value.push_str(code);
    });
}

pub(crate) fn control_code() -> String<8> {
    CONTROL_CODE.lock(|cell| cell.borrow().clone())
}

/// Length of the access key as text (base64url, 32 bytes).
pub const ACCESS_KEY_LENGTH: usize = 43;
static ACCESS_KEY: Mutex<CriticalSectionRawMutex, RefCell<String<ACCESS_KEY_LENGTH>>> =
    Mutex::new(RefCell::new(String::new()));

/// The key every WebSocket client needs, readable by paired remotes only
/// (e.g. to show the viewer address with it as a QR code).
pub fn set_access_key(key: &str) {
    ACCESS_KEY.lock(|cell| {
        let mut value = cell.borrow_mut();
        value.clear();
        let _ = value.push_str(key);
    });
}

pub(crate) fn access_key() -> String<ACCESS_KEY_LENGTH> {
    ACCESS_KEY.lock(|cell| cell.borrow().clone())
}

/// Whether the link is encrypted (paired).
pub(crate) fn encrypted<P: PacketPool>(connection: &Connection<'_, P>) -> bool {
    connection
        .security_level()
        .map(|level| level.encrypted())
        .unwrap_or(false)
}
static STATUS: Mutex<CriticalSectionRawMutex, RefCell<String<MAX_STATUS_LENGTH>>> =
    Mutex::new(RefCell::new(String::new()));

/// Whether remotes may change the WiFi settings right now.
pub fn set_allowed(allowed: bool) {
    ALLOWED.store(allowed, Ordering::Release);
}

pub(crate) fn allowed() -> bool {
    ALLOWED.load(Ordering::Acquire)
}

static ATTEMPTS: AtomicU32 = AtomicU32::new(0);

/// The firmware took new home WiFi settings and starts connecting: Improv
/// then knows the `home:` status that follows is about those settings.
pub fn start_attempt() {
    ATTEMPTS.fetch_add(1, Ordering::AcqRel);
    set_status("home:connecting");
}

pub(crate) fn attempts() -> u32 {
    ATTEMPTS.load(Ordering::Acquire)
}

/// The connection status shown to remotes, e.g. `direct`, `home:connecting`
/// or `home:192.168.1.42`.
pub fn set_status(status: &str) {
    STATUS.lock(|cell| {
        let mut value = cell.borrow_mut();
        value.clear();
        let _ = value.push_str(&status[..status.len().min(MAX_STATUS_LENGTH)]);
    });
}

pub(crate) fn status() -> String<MAX_STATUS_LENGTH> {
    STATUS.lock(|cell| cell.borrow().clone())
}

/// Check a write to the WiFi config characteristic.
pub(crate) fn validate<P: PacketPool>(
    connection: &Connection<'_, P>,
    data: &[u8],
) -> Result<WifiMode, AttErrorCode> {
    // Checked first, so the remote knows it has to pair
    if !encrypted(connection) {
        return Err(AttErrorCode::INSUFFICIENT_ENCRYPTION);
    }
    if !ALLOWED.load(Ordering::Acquire) {
        return Err(AttErrorCode::WRITE_NOT_PERMITTED);
    }
    parse(data).ok_or(AttErrorCode::VALUE_NOT_ALLOWED)
}

/// Decode a payload, see the module docs.
pub fn parse(data: &[u8]) -> Option<WifiMode> {
    let (&version, rest) = data.split_first()?;
    if version != PAYLOAD_VERSION {
        return None;
    }
    let (&mode, rest) = rest.split_first()?;
    match mode {
        MODE_DIRECT if rest.is_empty() => Some(WifiMode::Direct),
        MODE_HOME => {
            let (ssid, rest) = take_string::<MAX_SSID_LENGTH>(rest)?;
            let (password, rest) = take_string::<MAX_PASSWORD_LENGTH>(rest)?;
            if ssid.is_empty() || !rest.is_empty() {
                return None;
            }
            Some(WifiMode::Home { ssid, password })
        }
        _ => None,
    }
}

/// Encode a payload, see the module docs.
pub fn encode(mode: &WifiMode, out: &mut heapless::Vec<u8, MAX_PAYLOAD_LENGTH>) {
    out.clear();
    let _ = out.push(PAYLOAD_VERSION);
    match mode {
        WifiMode::Direct => {
            let _ = out.push(MODE_DIRECT);
        }
        WifiMode::Home { ssid, password } => {
            let _ = out.push(MODE_HOME);
            for value in [ssid.as_bytes(), password.as_bytes()] {
                let _ = out.push(value.len() as u8);
                let _ = out.extend_from_slice(value);
            }
        }
    }
}

fn take_string<const N: usize>(data: &[u8]) -> Option<(String<N>, &[u8])> {
    let (&len, rest) = data.split_first()?;
    let len = len as usize;
    if len > N || rest.len() < len {
        return None;
    }
    let value = core::str::from_utf8(&rest[..len]).ok()?;
    let mut out = String::new();
    out.push_str(value).ok()?;
    Some((out, &rest[len..]))
}
