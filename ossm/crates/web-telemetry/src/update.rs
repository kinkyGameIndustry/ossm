//! Firmware updates over the network (OTA).
//!
//! 1. The controlling client announces an image over the encrypted WebSocket:
//!    `{"type":"update","size":<bytes>,"sha256":"<64 hex digits>"}`. The motor
//!    must be off. The machine answers with a one-time token,
//!    `{"type":"update","ok":true,"token":"<32 hex digits>"}`.
//! 2. The client sends the image with `POST /update?token=<token>`, with a
//!    `Content-Length` equal to the announced size. The image itself needs no
//!    encryption: it is accepted only when its SHA-256 matches the one
//!    announced over the authenticated WebSocket.
//! 3. The machine answers `200` with `{"ok":true}` and restarts into the new
//!    firmware. If that one does not start properly (a crash or a hang within
//!    the first 20 s), the machine goes back to the previous firmware.
//!
//! The platform does the flash work, see [`Updater`].

use core::cell::Cell;
use core::fmt::Write as _;

use embassy_sync::blocking_mutex::{Mutex, raw::CriticalSectionRawMutex};
use embassy_time::{Duration, Instant};
use heapless::String;

/// A token must be used within this time.
pub const TOKEN_LIFETIME: Duration = Duration::from_secs(60);

/// What the running firmware is, reported in `hello`.
#[derive(Clone, Copy, Debug)]
pub struct Firmware {
    /// e.g. `2.1.0`
    pub version: &'static str,
    /// The board the firmware is built for, e.g. `waveshare`
    pub variant: &'static str,
    /// The previous start went back to this firmware because an update did
    /// not start properly
    pub rolled_back: bool,
}

/// The platform's flash access for updates. Every function runs on the
/// connection's task and may block it for a while (erasing flash).
#[derive(Clone, Copy)]
pub struct Updater {
    /// Room for an image, in bytes
    pub capacity: u32,
    /// Starts an image of `size` bytes in the free slot.
    pub begin: fn(size: u32) -> Result<(), &'static str>,
    /// Writes the next part of the image. `offset` is a multiple of the part
    /// size (1024); only the last part may be shorter. The first part is
    /// checked: an image for another chip or board is refused.
    pub write: fn(offset: u32, data: &[u8]) -> Result<(), &'static str>,
    /// Makes the written image the one that starts next.
    pub activate: fn() -> Result<(), &'static str>,
    /// Restarts the machine.
    pub restart: fn() -> !,
}

#[derive(Clone, Copy)]
struct Pending {
    token: [u8; 16],
    size: u32,
    sha256: [u8; 32],
    expires: Instant,
}

static FIRMWARE: Mutex<CriticalSectionRawMutex, Cell<Option<Firmware>>> = Mutex::new(Cell::new(None));
static UPDATER: Mutex<CriticalSectionRawMutex, Cell<Option<Updater>>> = Mutex::new(Cell::new(None));
static PENDING: Mutex<CriticalSectionRawMutex, Cell<Option<Pending>>> = Mutex::new(Cell::new(None));

/// Reports the running firmware in `hello`, and enables updates when the
/// platform supports them (`updater`).
pub fn set(firmware: Firmware, updater: Option<Updater>) {
    FIRMWARE.lock(|cell| cell.set(Some(firmware)));
    UPDATER.lock(|cell| cell.set(updater));
}

pub(crate) fn firmware() -> Option<Firmware> {
    FIRMWARE.lock(|cell| cell.get())
}

pub(crate) fn updater() -> Option<Updater> {
    UPDATER.lock(|cell| cell.get())
}

/// Why an announced update was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The firmware can not be updated over the network
    Unavailable,
    /// The image does not fit
    TooLarge,
    /// The motor must be off first
    MotorOn,
    /// The platform can not take an update now, e.g. `unconfirmed`
    Platform(&'static str),
}

impl Refusal {
    pub fn reason(self) -> &'static str {
        match self {
            Refusal::Unavailable => "unavailable",
            Refusal::TooLarge => "too_large",
            Refusal::MotorOn => "motor_on",
            Refusal::Platform(reason) => reason,
        }
    }
}

/// Accepts an announced image: returns the token for the upload. A new
/// announcement replaces an unused token.
pub(crate) fn announce(
    size: u32,
    sha256: [u8; 32],
    motor_off: bool,
    random: fn(&mut [u8]),
) -> Result<String<32>, Refusal> {
    let updater = updater().ok_or(Refusal::Unavailable)?;
    if size == 0 || size > updater.capacity {
        return Err(Refusal::TooLarge);
    }
    if !motor_off {
        return Err(Refusal::MotorOn);
    }
    // Ask the platform now, so a refusal comes before the upload (it is
    // asked again when the upload starts)
    (updater.begin)(size).map_err(Refusal::Platform)?;
    let mut token = [0u8; 16];
    random(&mut token);
    PENDING.lock(|cell| {
        cell.set(Some(Pending {
            token,
            size,
            sha256,
            expires: Instant::now() + TOKEN_LIFETIME,
        }))
    });
    Ok(hex(&token))
}

/// Takes the pending update for `token` (once): its size and SHA-256.
pub(crate) fn redeem(token: &str) -> Option<(u32, [u8; 32])> {
    let given = parse_hex::<16>(token)?;
    PENDING.lock(|cell| {
        let pending = cell.get()?;
        if Instant::now() > pending.expires {
            cell.set(None);
            return None;
        }
        // Compare without leaking how much was right
        let diff = pending.token.iter().zip(given.iter()).fold(0u8, |diff, (a, b)| diff | (a ^ b));
        if diff != 0 {
            return None;
        }
        cell.set(None);
        Some((pending.size, pending.sha256))
    })
}

pub(crate) fn hex<const N: usize>(bytes: &[u8]) -> String<N> {
    let mut out = String::new();
    for byte in bytes {
        let _ = write!(out, "{:02x}", byte);
    }
    out
}

pub(crate) fn parse_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let text = text.as_bytes();
    if text.len() != N * 2 {
        return None;
    }
    let digit = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let mut out = [0u8; N];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = digit(text[2 * i])? << 4 | digit(text[2 * i + 1])?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trip() {
        let bytes = [0x00, 0x7f, 0xab, 0xff];
        let text: String<8> = hex(&bytes);
        assert_eq!(text.as_str(), "007fabff");
        assert_eq!(parse_hex::<4>("007fabff"), Some(bytes));
        assert_eq!(parse_hex::<4>("007FABFF"), Some(bytes));
        assert_eq!(parse_hex::<4>("007fab"), None);
        assert_eq!(parse_hex::<4>("007fabfg"), None);
    }
}
