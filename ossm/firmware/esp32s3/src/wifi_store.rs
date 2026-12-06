//! Persists the WiFi settings a remote sent and the WebSocket access key
//! (`websocket` feature).
//!
//! Two records in the last sector of the `nvs` partition. Nothing else uses
//! that partition in this firmware.

use ble_remote::provisioning::{MAX_PASSWORD_LENGTH, MAX_SSID_LENGTH, WifiMode};
use crc::{CRC_32_ISO_HDLC, Crc};
use embedded_storage::{ReadStorage, Storage};
use esp_bootloader_esp_idf::partitions::{
    DataPartitionSubType, PARTITION_TABLE_MAX_LEN, PartitionType, read_partition_table,
};
use esp_hal::peripherals::FLASH;
use esp_storage::FlashStorage;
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

pub struct WifiStore {
    flash: FlashStorage<'static>,
    offset: u32,
}

impl WifiStore {
    /// Find the storage location.
    ///
    /// Must be called before the second core runs: reading the flash while the
    /// other core executes from it is not safe.
    pub fn new(flash: FLASH<'static>) -> Option<Self> {
        // Writes park the motion core, see `save`
        let mut flash = FlashStorage::new(flash).multicore_auto_park();

        let mut table = [0u8; PARTITION_TABLE_MAX_LEN];
        let nvs = match read_partition_table(&mut flash, &mut table)
            .ok()
            .and_then(|table| {
                table
                    .find_partition(PartitionType::Data(DataPartitionSubType::Nvs))
                    .ok()
                    .flatten()
            }) {
            Some(nvs) => nvs,
            None => {
                error!("No nvs partition, WiFi settings from remotes can not be stored");
                return None;
            }
        };

        Some(Self {
            offset: nvs.offset() + nvs.len() - SECTOR_SIZE,
            flash,
        })
    }

    /// The stored settings, if any. Same restriction as [`new`](Self::new).
    pub fn load(&mut self) -> Option<WifiMode> {
        let mut record = [0u8; RECORD_SIZE];
        self.flash.read(self.offset, &mut record).ok()?;
        decode(&record)
    }

    /// The stored WebSocket access key, if any. Same restriction as [`new`](Self::new).
    pub fn load_key(&mut self) -> Option<[u8; 32]> {
        let mut record = [0u8; KEY_RECORD_SIZE];
        self.flash.read(self.offset + KEY_RECORD_OFFSET, &mut record).ok()?;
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

    /// Store the WebSocket access key. Same restriction as [`save`](Self::save).
    pub fn save_key(&mut self, key: &[u8; 32]) -> bool {
        let mut record = [0u8; KEY_RECORD_SIZE];
        record[..4].copy_from_slice(&KEY_MAGIC);
        record[4] = VERSION;
        record[5..KEY_CRC_OFFSET].copy_from_slice(key);
        let crc = CRC.checksum(&record[..KEY_CRC_OFFSET]);
        record[KEY_CRC_OFFSET..].copy_from_slice(&crc.to_le_bytes());
        let offset = self.offset + KEY_RECORD_OFFSET;
        match critical_section::with(|_| self.flash.write(offset, &record)) {
            Ok(()) => {
                info!("Stored the access key");
                true
            }
            Err(err) => {
                warn!("Could not store the access key: {:?}", err);
                false
            }
        }
    }

    /// Store `mode`.
    ///
    /// Stops the motion core for the duration of the write (tens of ms), so
    /// only call this while the machine is not moving.
    pub fn save(&mut self, mode: &WifiMode) -> bool {
        let record = encode(mode);
        // Take the critical section first: the motion core is then parked while
        // it can not be holding it, so this core can not deadlock on it.
        let result =
            critical_section::with(|_| self.flash.write(self.offset, &record));
        match result {
            Ok(()) => {
                info!("Stored WiFi settings");
                true
            }
            Err(err) => {
                warn!("Could not store WiFi settings: {:?}", err);
                false
            }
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
