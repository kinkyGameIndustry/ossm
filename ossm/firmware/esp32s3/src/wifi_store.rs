//! Persists the WiFi settings a remote sent, the WebSocket access key and
//! the control code (`websocket` feature).
//!
//! Two records in the last sector of the `nvs` partition. Nothing else uses
//! that partition in this firmware.

use ble_remote::provisioning::{MAX_PASSWORD_LENGTH, MAX_SSID_LENGTH, WifiMode};
use crc::{CRC_32_ISO_HDLC, Crc};
use embedded_storage::{ReadStorage, Storage};
use esp_bootloader_esp_idf::partitions::{
    DataPartitionSubType, PARTITION_TABLE_MAX_LEN, PartitionType, read_partition_table,
};
use heapless::String;
use log::{error, info, warn};

const SECTOR_SIZE: u32 = 4096;
const MAGIC: [u8; 4] = *b"OSWF";
const VERSION: u8 = 1;
const MODE_DIRECT: u8 = 0;
const MODE_HOME: u8 = 1;

// magic, version, mode, ssid length, password length, ssid, password, crc
const CRC_OFFSET: usize = 8 + MAX_SSID_LENGTH + MAX_PASSWORD_LENGTH;
const RECORD_SIZE: usize = CRC_OFFSET + 4;

const CRC: Crc<u32> = Crc::<u32>::new(&CRC_32_ISO_HDLC);

/// The access key record: magic, version, key, crc
const KEY_MAGIC: [u8; 4] = *b"OSKY";
const KEY_RECORD_OFFSET: u32 = 512;
const KEY_CRC_OFFSET: usize = 5 + 32;
const KEY_RECORD_SIZE: usize = KEY_CRC_OFFSET + 4;

/// The control code record: magic, version, 6 ASCII digits, crc
const CODE_MAGIC: [u8; 4] = *b"OSCC";
const CODE_RECORD_OFFSET: u32 = 1024;
const CODE_CRC_OFFSET: usize = 5 + 6;
const CODE_RECORD_SIZE: usize = CODE_CRC_OFFSET + 4;

#[derive(Clone, Copy)]
pub struct WifiStore {
    offset: u32,
}

impl WifiStore {
    /// Find the storage location.
    ///
    /// Must be called before the second core runs: reading the flash while the
    /// other core executes from it is not safe.
    pub fn new() -> Option<Self> {
        let mut table = [0u8; PARTITION_TABLE_MAX_LEN];
        let nvs = crate::flash::with(|flash| {
            read_partition_table(flash, &mut table).ok().and_then(|table| {
                table
                    .find_partition(PartitionType::Data(DataPartitionSubType::Nvs))
                    .ok()
                    .flatten()
                    .map(|nvs| (nvs.offset(), nvs.len()))
            })
        })
        .flatten();
        let (nvs_offset, nvs_len) = match nvs {
            Some(nvs) => nvs,
            None => {
                error!("No nvs partition, WiFi settings from remotes can not be stored");
                return None;
            }
        };

        Some(Self {
            offset: nvs_offset + nvs_len - SECTOR_SIZE,
        })
    }

    /// The stored settings, if any. Same restriction as [`new`](Self::new).
    pub fn load(&mut self) -> Option<WifiMode> {
        let mut record = [0u8; RECORD_SIZE];
        crate::flash::with(|flash| flash.read(self.offset, &mut record))?.ok()?;
        decode(&record)
    }

    /// The stored WebSocket access key, if any. Same restriction as [`new`](Self::new).
    pub fn load_key(&mut self) -> Option<[u8; 32]> {
        let mut record = [0u8; KEY_RECORD_SIZE];
        crate::flash::with(|flash| flash.read(self.offset + KEY_RECORD_OFFSET, &mut record))?.ok()?;
        if record[..4] != KEY_MAGIC || record[4] != VERSION {
            return None;
        }
        let crc = u32::from_le_bytes(record[KEY_CRC_OFFSET..].try_into().ok()?);
        if crc != CRC.checksum(&record[..KEY_CRC_OFFSET]) {
            warn!("Stored access key is corrupt");
            return None;
        }
        record[5..KEY_CRC_OFFSET].try_into().ok()
    }

    /// The stored control code, if any. Same restriction as [`new`](Self::new).
    pub fn load_code(&mut self) -> Option<[u8; 6]> {
        let mut record = [0u8; CODE_RECORD_SIZE];
        crate::flash::with(|flash| flash.read(self.offset + CODE_RECORD_OFFSET, &mut record))?.ok()?;
        if record[..4] != CODE_MAGIC || record[4] != VERSION {
            return None;
        }
        let crc = u32::from_le_bytes(record[CODE_CRC_OFFSET..].try_into().ok()?);
        if crc != CRC.checksum(&record[..CODE_CRC_OFFSET]) {
            warn!("Stored control code is corrupt");
            return None;
        }
        let code: [u8; 6] = record[5..CODE_CRC_OFFSET].try_into().ok()?;
        code.iter().all(u8::is_ascii_digit).then_some(code)
    }

    /// Store the control code. Same restriction as [`save`](Self::save).
    pub fn save_code(&mut self, code: &[u8; 6]) -> bool {
        let mut record = [0u8; CODE_RECORD_SIZE];
        record[..4].copy_from_slice(&CODE_MAGIC);
        record[4] = VERSION;
        record[5..CODE_CRC_OFFSET].copy_from_slice(code);
        let crc = CRC.checksum(&record[..CODE_CRC_OFFSET]);
        record[CODE_CRC_OFFSET..].copy_from_slice(&crc.to_le_bytes());
        let offset = self.offset + CODE_RECORD_OFFSET;
        match crate::flash::with(|flash| flash.write(offset, &record)) {
            Some(Ok(())) => {
                info!("Stored the control code");
                true
            }
            Some(Err(err)) => {
                warn!("Could not store the control code: {:?}", err);
                false
            }
            None => false,
        }
    }

    /// Store the WebSocket access key. Same restriction as [`save`](Self::save).
    pub fn save_key(&mut self, key: &[u8; 32]) -> bool {
        let mut record = [0u8; KEY_RECORD_SIZE];
        record[..4].copy_from_slice(&KEY_MAGIC);
        record[4] = VERSION;
        record[5..KEY_CRC_OFFSET].copy_from_slice(key);
        let crc = CRC.checksum(&record[..KEY_CRC_OFFSET]);
        record[KEY_CRC_OFFSET..].copy_from_slice(&crc.to_le_bytes());
        let offset = self.offset + KEY_RECORD_OFFSET;
        match crate::flash::with(|flash| flash.write(offset, &record)) {
            Some(Ok(())) => {
                info!("Stored the access key");
                true
            }
            Some(Err(err)) => {
                warn!("Could not store the access key: {:?}", err);
                false
            }
            None => false,
        }
    }

    /// Store `mode`.
    ///
    /// Stops the motion core for the duration of the write (tens of ms), so
    /// only call this while the machine is not moving.
    pub fn save(&mut self, mode: &WifiMode) -> bool {
        let record = encode(mode);
        // In a critical section, see `flash::with`
        match crate::flash::with(|flash| flash.write(self.offset, &record)) {
            Some(Ok(())) => {
                info!("Stored WiFi settings");
                true
            }
            Some(Err(err)) => {
                warn!("Could not store WiFi settings: {:?}", err);
                false
            }
            None => false,
        }
    }
}

fn encode(mode: &WifiMode) -> [u8; RECORD_SIZE] {
    let mut record = [0u8; RECORD_SIZE];
    record[..4].copy_from_slice(&MAGIC);
    record[4] = VERSION;
    match mode {
        WifiMode::Direct => record[5] = MODE_DIRECT,
        WifiMode::Home { ssid, password } => {
            record[5] = MODE_HOME;
            record[6] = ssid.len() as u8;
            record[7] = password.len() as u8;
            record[8..8 + ssid.len()].copy_from_slice(ssid.as_bytes());
            let password_start = 8 + MAX_SSID_LENGTH;
            record[password_start..password_start + password.len()]
                .copy_from_slice(password.as_bytes());
        }
    }
    let crc = CRC.checksum(&record[..CRC_OFFSET]);
    record[CRC_OFFSET..].copy_from_slice(&crc.to_le_bytes());
    record
}

fn decode(record: &[u8; RECORD_SIZE]) -> Option<WifiMode> {
    if record[..4] != MAGIC || record[4] != VERSION {
        return None;
    }
    let crc = u32::from_le_bytes(record[CRC_OFFSET..].try_into().ok()?);
    if crc != CRC.checksum(&record[..CRC_OFFSET]) {
        warn!("Stored WiFi settings are corrupt");
        return None;
    }
    match record[5] {
        MODE_DIRECT => Some(WifiMode::Direct),
        MODE_HOME => {
            let ssid_len = record[6] as usize;
            let password_len = record[7] as usize;
            if ssid_len == 0 || ssid_len > MAX_SSID_LENGTH || password_len > MAX_PASSWORD_LENGTH {
                return None;
            }
            let password_start = 8 + MAX_SSID_LENGTH;
            Some(WifiMode::Home {
                ssid: to_string(&record[8..8 + ssid_len])?,
                password: to_string(&record[password_start..password_start + password_len])?,
            })
        }
        _ => None,
    }
}

fn to_string<const N: usize>(bytes: &[u8]) -> Option<String<N>> {
    let mut out = String::new();
    out.push_str(core::str::from_utf8(bytes).ok()?).ok()?;
    Some(out)
}
