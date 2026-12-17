//! Improv Wi-Fi over BLE (<https://www.improv-wifi.com/ble/>), so Home
//! Assistant (its "Improv via BLE" integration) and other Improv clients can
//! set up the machine's WiFi.
//!
//! The service only changes the WiFi settings (it cannot move the machine).
//! It is authorized while the firmware accepts WiFi settings at all (see
//! [`crate::provisioning::set_allowed`]): shortly after a start and while
//! there is no working home WiFi, and only while the machine stands still.
//!
//! As the spec has it, Improv needs no pairing: the WiFi password goes over
//! an unencrypted link (unlike the OSSM service's WiFi settings). The window
//! above limits when that can happen.

use heapless::{String, Vec};
use trouble_host::prelude::*;

use crate::provisioning::{MAX_PASSWORD_LENGTH, MAX_SSID_LENGTH, WifiMode};

pub const SERVICE_UUID: Uuid = uuid!("00467768-6228-2272-4663-277478268000");
pub const CURRENT_STATE_UUID: Uuid = uuid!("00467768-6228-2272-4663-277478268001");
pub const ERROR_STATE_UUID: Uuid = uuid!("00467768-6228-2272-4663-277478268002");
pub const RPC_COMMAND_UUID: Uuid = uuid!("00467768-6228-2272-4663-277478268003");
pub const RPC_RESULT_UUID: Uuid = uuid!("00467768-6228-2272-4663-277478268004");
pub const CAPABILITIES_UUID: Uuid = uuid!("00467768-6228-2272-4663-277478268005");
/// 16-bit UUID of the advertised service data, as sent (little endian)
pub const SERVICE_DATA_UUID: [u8; 2] = [0x77, 0x46];

pub const STATE_AUTHORIZATION_REQUIRED: u8 = 0x01;
pub const STATE_AUTHORIZED: u8 = 0x02;
pub const STATE_PROVISIONING: u8 = 0x03;
pub const STATE_PROVISIONED: u8 = 0x04;

pub const ERROR_NONE: u8 = 0x00;
pub const ERROR_INVALID_RPC: u8 = 0x01;
pub const ERROR_UNKNOWN_RPC: u8 = 0x02;
pub const ERROR_UNABLE_TO_CONNECT: u8 = 0x03;
pub const ERROR_NOT_AUTHORIZED: u8 = 0x04;

const COMMAND_WIFI_SETTINGS: u8 = 0x01;
const COMMAND_DEVICE_INFO: u8 = 0x03;

/// Supported: device info (bit 1). Not: identify, scan, hostname.
pub const CAPABILITIES: u8 = 0b0000_0010;

/// Largest RPC packet: command, length, up to 255 data bytes, checksum
pub const MAX_RPC_LENGTH: usize = 258;
/// Largest RPC result kept
pub const MAX_RESULT_LENGTH: usize = 128;

/// A complete, valid RPC command.
#[derive(Debug, PartialEq)]
pub enum Rpc {
    WifiSettings(WifiMode),
    DeviceInfo,
}

/// What a write to the RPC command characteristic amounts to.
#[derive(Debug, PartialEq)]
pub enum Received {
    /// More bytes are needed (a client may split a long packet)
    Incomplete,
    Command(Rpc),
    /// An error code for the error state characteristic
    Error(u8),
}

/// Sum of the bytes, keeping the low byte, as the spec's checksum.
pub fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |sum, &b| sum.wrapping_add(b))
}

/// Collects the RPC command packet over one or more writes, and over a long
/// (prepared) write, which a client's Bluetooth stack may use on its own when
/// the packet does not fit one write.
#[derive(Default)]
pub struct Assembler {
    buffer: Vec<u8, MAX_RPC_LENGTH>,
    prepared: Vec<u8, MAX_RPC_LENGTH>,
    prepare_failed: bool,
}

impl Assembler {
    /// Forgets a partly received packet.
    pub fn clear(&mut self) {
        self.buffer.clear();
    }

    /// A part of a long write, at `offset`.
    pub fn prepare(&mut self, offset: u16, data: &[u8]) {
        if offset as usize != self.prepared.len() || self.prepared.extend_from_slice(data).is_err() {
            self.prepare_failed = true;
        }
    }

    /// The end of a long write: `commit` false cancels it. Also called for
    /// long writes to other characteristics, then there is nothing prepared.
    pub fn execute(&mut self, commit: bool) -> Received {
        let prepared = core::mem::take(&mut self.prepared);
        let failed = core::mem::take(&mut self.prepare_failed);
        if !commit || (prepared.is_empty() && !failed) {
            return Received::Incomplete;
        }
        self.buffer.clear();
        if failed {
            return Received::Error(ERROR_INVALID_RPC);
        }
        self.push(&prepared)
    }

    pub fn push(&mut self, data: &[u8]) -> Received {
        if self.buffer.extend_from_slice(data).is_err() {
            self.buffer.clear();
            return Received::Error(ERROR_INVALID_RPC);
        }
        let [command, length, ..] = self.buffer[..] else {
            return Received::Incomplete;
        };
        let total = 2 + length as usize + 1;
        if self.buffer.len() < total {
            return Received::Incomplete;
        }
        if self.buffer.len() > total {
            self.buffer.clear();
            return Received::Error(ERROR_INVALID_RPC);
        }
        let packet = &self.buffer[..total];
        let received = if checksum(&packet[..total - 1]) != packet[total - 1] {
            Received::Error(ERROR_INVALID_RPC)
        } else {
            parse(command, &packet[2..total - 1])
        };
        self.buffer.clear();
        received
    }
}

fn parse(command: u8, data: &[u8]) -> Received {
    match command {
        COMMAND_WIFI_SETTINGS => match wifi_settings(data) {
            Some(mode) => Received::Command(Rpc::WifiSettings(mode)),
            None => Received::Error(ERROR_INVALID_RPC),
        },
        COMMAND_DEVICE_INFO if data.is_empty() => Received::Command(Rpc::DeviceInfo),
        COMMAND_DEVICE_INFO => Received::Error(ERROR_INVALID_RPC),
        _ => Received::Error(ERROR_UNKNOWN_RPC),
    }
}

/// `[ssid length][ssid][password length][password]`
fn wifi_settings(data: &[u8]) -> Option<WifiMode> {
    let (&ssid_length, rest) = data.split_first()?;
    let ssid = rest.get(..ssid_length as usize)?;
    let rest = &rest[ssid_length as usize..];
    let (&password_length, rest) = rest.split_first()?;
    let password = rest.get(..password_length as usize)?;
    if rest.len() != password_length as usize || ssid.is_empty() {
        return None;
    }
    let mut ssid_text: String<MAX_SSID_LENGTH> = String::new();
    ssid_text.push_str(core::str::from_utf8(ssid).ok()?).ok()?;
    let mut password_text: String<MAX_PASSWORD_LENGTH> = String::new();
    password_text.push_str(core::str::from_utf8(password).ok()?).ok()?;
    Some(WifiMode::Home {
        ssid: ssid_text,
        password: password_text,
    })
}

/// An RPC result: `[command][length]([string length][string])*[checksum]`.
/// Strings that do not fit are left out.
pub fn result(command: u8, strings: &[&str]) -> Vec<u8, MAX_RESULT_LENGTH> {
    let mut out: Vec<u8, MAX_RESULT_LENGTH> = Vec::new();
    let _ = out.push(command);
    let _ = out.push(0);
    for text in strings {
        let bytes = text.as_bytes();
        // Room for its length byte and the checksum
        if bytes.len() > 255 || out.len() + 1 + bytes.len() + 1 > MAX_RESULT_LENGTH {
            break;
        }
        let _ = out.push(bytes.len() as u8);
        let _ = out.extend_from_slice(bytes);
    }
    out[1] = (out.len() - 2) as u8;
    let sum = checksum(&out);
    let _ = out.push(sum);
    out
}

/// The result of sending WiFi settings: the page to continue at.
pub fn provisioned_result(url: &str) -> Vec<u8, MAX_RESULT_LENGTH> {
    result(COMMAND_WIFI_SETTINGS, &[url])
}

/// The result of sending WiFi settings when the page's address does not fit
/// the connection's notifications.
pub fn provisioned_result_without_url() -> Vec<u8, MAX_RESULT_LENGTH> {
    result(COMMAND_WIFI_SETTINGS, &[])
}

/// The result of the device info command: firmware name, version, chip,
/// device name.
pub fn device_info_result() -> Vec<u8, MAX_RESULT_LENGTH> {
    result(
        COMMAND_DEVICE_INFO,
        &["OSSM-rs", env!("CARGO_PKG_VERSION"), "ESP32-S3", "OSSM"],
    )
}

/// The service data advertised with the service UUID: state, capabilities,
/// four reserved zero bytes.
pub fn service_data(state: u8) -> [u8; 6] {
    [state, CAPABILITIES, 0, 0, 0, 0]
}

/// The state that follows from the firmware's WiFi state: `status` as in
/// [`crate::provisioning::status`], `allowed` whether settings are accepted.
pub fn state_for(status: &str, allowed: bool) -> u8 {
    if ip_from_status(status).is_some() {
        STATE_PROVISIONED
    } else if allowed {
        STATE_AUTHORIZED
    } else {
        STATE_AUTHORIZATION_REQUIRED
    }
}

/// The address in a `home:<ip>` status, once the home WiFi is connected.
pub fn ip_from_status(status: &str) -> Option<&str> {
    let ip = status.strip_prefix("home:")?;
    ip.starts_with(|c: char| c.is_ascii_digit()).then_some(ip)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(command: u8, data: &[u8]) -> std::vec::Vec<u8> {
        let mut out = std::vec![command, data.len() as u8];
        out.extend_from_slice(data);
        out.push(checksum(&out));
        out
    }

    fn wifi_data(ssid: &str, password: &str) -> std::vec::Vec<u8> {
        let mut out = std::vec![ssid.len() as u8];
        out.extend_from_slice(ssid.as_bytes());
        out.push(password.len() as u8);
        out.extend_from_slice(password.as_bytes());
        out
    }

    #[test]
    fn the_spec_example_is_read() {
        let data = wifi_data("MyWirelessAP", "mysecurepassword");
        assert_eq!(data.len(), 0x1E);
        let mut assembler = Assembler::default();
        let Received::Command(Rpc::WifiSettings(WifiMode::Home { ssid, password })) =
            assembler.push(&packet(0x01, &data))
        else {
            panic!("not read");
        };
        assert_eq!(ssid.as_str(), "MyWirelessAP");
        assert_eq!(password.as_str(), "mysecurepassword");
    }

    #[test]
    fn a_packet_split_over_writes_is_put_together() {
        let bytes = packet(0x01, &wifi_data("home", "secret-password"));
        let mut assembler = Assembler::default();
        assert_eq!(assembler.push(&bytes[..5]), Received::Incomplete);
        assert_eq!(assembler.push(&bytes[5..10]), Received::Incomplete);
        assert!(matches!(assembler.push(&bytes[10..]), Received::Command(Rpc::WifiSettings(_))));
        // Ready for the next packet
        assert_eq!(assembler.push(&packet(0x03, &[])), Received::Command(Rpc::DeviceInfo));
    }

    #[test]
    fn bad_packets_give_their_error() {
        let mut bytes = packet(0x01, &wifi_data("home", "pw"));
        *bytes.last_mut().unwrap() ^= 1;
        let mut assembler = Assembler::default();
        assert_eq!(assembler.push(&bytes), Received::Error(ERROR_INVALID_RPC));
        assert_eq!(assembler.push(&packet(0x04, &[])), Received::Error(ERROR_UNKNOWN_RPC));
        // SSID length past the data
        assert_eq!(assembler.push(&packet(0x01, &[9, b'a'])), Received::Error(ERROR_INVALID_RPC));
        // Bytes after the packet
        let mut bytes = packet(0x03, &[]);
        bytes.push(0);
        assert_eq!(assembler.push(&bytes), Received::Error(ERROR_INVALID_RPC));
        assert_eq!(assembler.push(&packet(0x03, &[1])), Received::Error(ERROR_INVALID_RPC));
        assert_eq!(assembler.push(&packet(0x03, &[])), Received::Command(Rpc::DeviceInfo));
    }

    #[test]
    fn a_long_write_is_read_when_executed() {
        let bytes = packet(0x01, &wifi_data("home", "secret-password"));
        let mut assembler = Assembler::default();
        assembler.prepare(0, &bytes[..18]);
        assembler.prepare(18, &bytes[18..]);
        assert!(matches!(assembler.execute(true), Received::Command(Rpc::WifiSettings(_))));
        // Cancelled, out of order, or for another characteristic
        assembler.prepare(0, &bytes[..18]);
        assert_eq!(assembler.execute(false), Received::Incomplete);
        assembler.prepare(18, &bytes[18..]);
        assert_eq!(assembler.execute(true), Received::Error(ERROR_INVALID_RPC));
        assert_eq!(assembler.execute(true), Received::Incomplete);
        assert_eq!(provisioned_result_without_url().as_slice(), &[0x01, 0x00, 0x01]);
    }

    #[test]
    fn results_are_length_prefixed_strings_with_a_checksum() {
        let out = provisioned_result("http://10.0.1.230/");
        assert_eq!(out[0], 0x01);
        assert_eq!(out[1] as usize, out.len() - 3);
        assert_eq!(out[2] as usize, "http://10.0.1.230/".len());
        assert_eq!(&out[3..out.len() - 1], b"http://10.0.1.230/");
        assert_eq!(out[out.len() - 1], checksum(&out[..out.len() - 1]));
    }

    #[test]
    fn the_state_follows_the_wifi() {
        assert_eq!(state_for("home:10.0.1.230", false), STATE_PROVISIONED);
        assert_eq!(state_for("home:unavailable", true), STATE_AUTHORIZED);
        assert_eq!(state_for("direct", false), STATE_AUTHORIZATION_REQUIRED);
        assert_eq!(ip_from_status("home:connecting"), None);
    }
}
