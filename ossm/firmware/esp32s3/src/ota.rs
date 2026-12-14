//! Firmware updates over WiFi (`websocket` feature), see
//! `web_telemetry::update` for the protocol.
//!
//! The flash has two app slots, `ota_0` and `ota_1`, and an `otadata`
//! partition that tells the bootloader which one to start (ESP-IDF format: two
//! 32 byte entries in separate sectors; the valid one with the highest
//! sequence number wins, slot = (sequence - 1) % 2). An update is written to
//! the slot that is not running, and selected with the state `New`.
//!
//! Going back when an update does not work:
//! - At its first start the new firmware marks itself `PendingVerify`. Once
//!   it has run for [`CONFIRM_AFTER_SECS`] and is on the network (so it can
//!   be updated again), and the machine is not moving, it marks itself
//!   `Valid`. A motor fault does not count against it: that is the hardware
//!   (e.g. the motor's power is off), not the firmware.
//! - A start after a crash or watchdog reset within the first 20 s of an
//!   unconfirmed firmware selects the previous slot again and restarts. That
//!   firmware then reports `rolledBack` in `hello`, once.
//! - A bootloader built with rollback support also goes back on its own,
//!   after any restart before `Valid`; this works with either.

use core::cell::Cell;
use core::sync::atomic::{AtomicBool, Ordering};

use critical_section::Mutex;
use embassy_time::{Duration, Instant, Timer};
use embedded_storage::nor_flash::NorFlash;
use esp_bootloader_esp_idf::partitions::{
    AppPartitionSubType, DataPartitionSubType, PARTITION_TABLE_MAX_LEN, PartitionType, read_partition_table,
};
use log::{error, info, warn};
use ossm::motion::{MotionObserver, MotionPhase};

/// An unconfirmed update is confirmed after running this long (the same time
/// that counts a crash as a boot loop, `BOOT_LOOP_SECS`)
pub const CONFIRM_AFTER_SECS: u64 = 20;

const SECTOR: u32 = 4096;
const ENTRY_SIZE: usize = 32;
const SEQ_UNSET: u32 = u32::MAX;

const STATE_NEW: u32 = 0;
const STATE_PENDING_VERIFY: u32 = 1;
const STATE_VALID: u32 = 2;
const STATE_INVALID: u32 = 3;
const STATE_ABORTED: u32 = 4;

/// In the (bootloader-unused) label of an entry selected by going back
const ROLLED_BACK_LABEL: &[u8] = b"ossm:rolled-back";

/// The ESP32-S3's chip id in an image header
const CHIP_ID_ESP32S3: u16 = 9;
const IMAGE_MAGIC: u8 = 0xE9;
const APP_DESC_MAGIC: u32 = 0xABCD_5432;
/// Where the app descriptor starts: after the image header (24 bytes) and the
/// first segment's header (8 bytes)
const APP_DESC_OFFSET: usize = 32;
/// The oldest firmware that can be installed over WiFi: older ones can not
/// update themselves, and have no way back without a USB cable
const MIN_VERSION: (u32, u32) = (2, 1);

#[derive(Clone, Copy, Debug)]
struct Entry {
    seq: u32,
    label: [u8; 20],
    state: u32,
    /// The sequence number is set and its CRC matches
    valid: bool,
}

impl Entry {
    fn parse(raw: &[u8; ENTRY_SIZE]) -> Self {
        let word = |at: usize| u32::from_le_bytes(raw[at..at + 4].try_into().unwrap_or([0xFF; 4]));
        let seq = word(0);
        let mut label = [0u8; 20];
        label.copy_from_slice(&raw[4..24]);
        Self {
            seq,
            label,
            state: word(24),
            valid: seq != SEQ_UNSET && word(28) == crc(seq),
        }
    }

    fn new(seq: u32, state: u32, label: &[u8]) -> Self {
        let mut padded = [0xFFu8; 20];
        let n = label.len().min(20);
        padded[..n].copy_from_slice(&label[..n]);
        Self {
            seq,
            label: padded,
            state,
            valid: true,
        }
    }

    fn raw(&self) -> [u8; ENTRY_SIZE] {
        let mut raw = [0xFFu8; ENTRY_SIZE];
        raw[0..4].copy_from_slice(&self.seq.to_le_bytes());
        raw[4..24].copy_from_slice(&self.label);
        raw[24..28].copy_from_slice(&self.state.to_le_bytes());
        raw[28..32].copy_from_slice(&crc(self.seq).to_le_bytes());
        raw
    }

    /// The slot this entry selects
    fn slot(&self) -> usize {
        (self.seq.wrapping_sub(1) % 2) as usize
    }

    fn rolled_back(&self) -> bool {
        self.label.starts_with(ROLLED_BACK_LABEL)
    }
}

/// The CRC the bootloader checks: CRC-32 (reflected, polynomial 0x04C11DB7)
/// of the sequence number, initial value 0, final XOR 0xFFFFFFFF
fn crc(seq: u32) -> u32 {
    let mut crc = 0u32;
    for byte in seq.to_le_bytes() {
        crc ^= byte as u32;
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 != 0 { 0xEDB8_8320 } else { 0 };
        }
    }
    !crc
}

#[derive(Clone, Copy, Debug)]
struct Layout {
    otadata: u32,
    /// `(offset, size)` of `ota_0` and `ota_1`
    slots: [(u32, u32); 2],
    /// The slot that runs now
    booted: usize,
    /// The other slot holds firmware to go back to (read at the start: reading
    /// flash later is not safe)
    other_has_image: bool,
}

#[derive(Clone, Copy)]
struct Writing {
    slot: usize,
    size: u32,
    written: u32,
    /// Erased up to here (relative to the slot)
    erased: u32,
}

static LAYOUT: Mutex<Cell<Option<Layout>>> = Mutex::new(Cell::new(None));
/// The two otadata entries as they are in flash
static ENTRIES: Mutex<Cell<Option<[Entry; 2]>>> = Mutex::new(Cell::new(None));
static WRITING: Mutex<Cell<Option<Writing>>> = Mutex::new(Cell::new(None));
/// This firmware is an update that still has to prove it works
static UNCONFIRMED: AtomicBool = AtomicBool::new(false);
/// The network is up (set by `network`): an update that gets here can be
/// replaced over WiFi again
static ONLINE: AtomicBool = AtomicBool::new(false);
/// The variant this firmware is built for: updates must be for the same one
static VARIANT: Mutex<Cell<&'static str>> = Mutex::new(Cell::new(""));

/// What [`init`] found.
pub struct Boot {
    /// Updates over WiFi work with this partition table
    pub available: bool,
    /// This start went back to this firmware after an update that did not work
    pub rolled_back: bool,
}

/// Reads the partition table and the otadata, and handles a new update: marks
/// it as being tried, or goes back when it crashed early (`crashed_early`;
/// then this restarts). Call before the motion core starts: it reads flash.
pub fn init(variant: &'static str, crashed_early: bool) -> Boot {
    critical_section::with(|cs| VARIANT.borrow(cs).set(variant));
    let Some(layout) = read_layout() else {
        warn!("No OTA partitions: firmware updates over WiFi need a one-time USB flash of this firmware");
        return Boot { available: false, rolled_back: false };
    };
    critical_section::with(|cs| LAYOUT.borrow(cs).set(Some(layout)));
    let Some(mut entries) = read_entries(&layout) else {
        error!("Could not read otadata");
        return Boot { available: false, rolled_back: false };
    };
    critical_section::with(|cs| ENTRIES.borrow(cs).set(Some(entries)));
    info!("Running from ota_{}", layout.booted);

    let mut rolled_back = false;
    match selected(&entries) {
        Some(index) if entries[index].slot() == layout.booted => {
            let entry = entries[index];
            if entry.rolled_back() {
                // Report once, then clear the mark
                rolled_back = true;
                let cleared = Entry::new(entry.seq, entry.state, &[]);
                if write_entry(&layout, index, &cleared) {
                    entries[index] = cleared;
                }
            }
            if matches!(entry.state, STATE_NEW | STATE_PENDING_VERIFY) {
                if crashed_early {
                    error!("This firmware update crashed soon after starting: going back to the previous firmware");
                    roll_back(&layout, &entries);
                }
                if entry.state == STATE_NEW {
                    let pending = Entry::new(entry.seq, STATE_PENDING_VERIFY, &entry.label);
                    write_entry(&layout, index, &pending);
                }
                info!("New firmware: confirmed after {} s without a crash", CONFIRM_AFTER_SECS);
                UNCONFIRMED.store(true, Ordering::Relaxed);
            }
        }
        // The bootloader went back on its own: the update did not start
        Some(index) if entries[index].state == STATE_ABORTED => {
            warn!("The last firmware update did not start: the bootloader went back to this firmware");
            rolled_back = true;
            let invalid = Entry::new(entries[index].seq, STATE_INVALID, &entries[index].label);
            write_entry(&layout, index, &invalid);
        }
        _ => {}
    }
    critical_section::with(|cs| ENTRIES.borrow(cs).set(read_entries(&layout)));
    Boot { available: true, rolled_back }
}

fn read_layout() -> Option<Layout> {
    let mut table = [0u8; PARTITION_TABLE_MAX_LEN];
    crate::flash::with(|flash| {
        let table = read_partition_table(flash, &mut table).ok()?;
        let find = |kind| {
            table
                .find_partition(kind)
                .ok()
                .flatten()
                .map(|part| (part.offset(), part.len()))
        };
        let otadata = find(PartitionType::Data(DataPartitionSubType::Ota))?;
        let slots = [
            find(PartitionType::App(AppPartitionSubType::Ota0))?,
            find(PartitionType::App(AppPartitionSubType::Ota1))?,
        ];
        let booted = table.booted_partition().ok().flatten()?.offset();
        let booted = slots.iter().position(|(offset, _)| *offset == booted)?;
        let mut first = [0u8; 4];
        let other_has_image = embedded_storage::ReadStorage::read(flash, slots[1 - booted].0, &mut first).is_ok()
            && first[0] == IMAGE_MAGIC;
        (otadata.1 == 2 * SECTOR).then_some(Layout {
            otadata: otadata.0,
            slots,
            booted,
            other_has_image,
        })
    })
    .flatten()
}

fn read_entries(layout: &Layout) -> Option<[Entry; 2]> {
    crate::flash::with(|flash| {
        let mut entries = [Entry::parse(&[0xFF; ENTRY_SIZE]); 2];
        for (index, entry) in entries.iter_mut().enumerate() {
            let mut raw = [0u8; ENTRY_SIZE];
            embedded_storage::ReadStorage::read(flash, layout.otadata + index as u32 * SECTOR, &mut raw).ok()?;
            *entry = Entry::parse(&raw);
        }
        Some(entries)
    })
    .flatten()
}

/// The entry the bootloader follows: the valid one with the highest sequence
/// number (a bootloader with rollback also skips invalid and aborted ones,
/// which only matters for the slot that runs: that one it did not skip)
fn selected(entries: &[Entry; 2]) -> Option<usize> {
    match (entries[0].valid, entries[1].valid) {
        (true, true) if entries[1].seq > entries[0].seq => Some(1),
        (true, _) => Some(0),
        (false, true) => Some(1),
        (false, false) => None,
    }
}

/// Writes `entry` to otadata sector `index`.
fn write_entry(layout: &Layout, index: usize, entry: &Entry) -> bool {
    #[repr(C, align(4))]
    struct Aligned([u8; ENTRY_SIZE]);
    let raw = Aligned(entry.raw());
    let at = layout.otadata + index as u32 * SECTOR;
    let result = crate::flash::with(|flash| {
        flash.erase(at, at + SECTOR)?;
        flash.write(at, &raw.0)
    });
    let ok = matches!(result, Some(Ok(())));
    if !ok {
        error!("Could not write otadata: {:?}", result);
    }
    ok
}

/// Selects `slot` with `state` in the otadata sector that the bootloader does
/// not follow now, so a failed write leaves the current selection.
fn select(layout: &Layout, entries: &[Entry; 2], slot: usize, state: u32, label: &[u8]) -> bool {
    let current = selected(entries);
    let mut seq = current.map(|index| entries[index].seq).unwrap_or(0).wrapping_add(1);
    if (seq.wrapping_sub(1) % 2) as usize != slot {
        seq = seq.wrapping_add(1);
    }
    let index = match current {
        Some(index) => 1 - index,
        None => 0,
    };
    write_entry(layout, index, &Entry::new(seq, state, label))
}

/// Selects the other slot again and restarts. Does nothing when that slot
/// holds no firmware.
fn roll_back(layout: &Layout, entries: &[Entry; 2]) {
    let other = 1 - layout.booted;
    if !layout.other_has_image {
        error!("No previous firmware in ota_{}: staying on this one", other);
        return;
    }
    if select(layout, entries, other, STATE_VALID, ROLLED_BACK_LABEL) {
        error!("Going back to the firmware in ota_{}", other);
        esp_hal::delay::Delay::new().delay_millis(200);
        esp_hal::system::software_reset();
    }
}

/// Whether the network is up, see [`ONLINE`].
pub fn set_online(online: bool) {
    ONLINE.store(online, Ordering::Relaxed);
}

/// Confirms an update once it has run long enough without a crash, is on the
/// network and the machine is not moving (writing otadata briefly pauses the
/// motion core).
#[embassy_executor::task]
pub async fn confirm_task(motion: MotionObserver) {
    if !UNCONFIRMED.load(Ordering::Relaxed) {
        return;
    }
    Timer::at(Instant::from_secs(CONFIRM_AFTER_SECS)).await;
    let Some(layout) = critical_section::with(|cs| LAYOUT.borrow(cs).get()) else {
        return;
    };
    let mut waiting_for_network = false;
    loop {
        let online = ONLINE.load(Ordering::Relaxed);
        if !online && !waiting_for_network {
            waiting_for_network = true;
            info!("Firmware update: confirmed once on the network");
        }
        if online && !matches!(motion.state().phase, MotionPhase::Moving | MotionPhase::Stopping) {
            break;
        }
        Timer::after(Duration::from_secs(1)).await;
    }
    let Some(entries) = critical_section::with(|cs| ENTRIES.borrow(cs).get()) else {
        return;
    };
    if let Some(index) = selected(&entries).filter(|index| entries[*index].slot() == layout.booted) {
        let entry = entries[index];
        let valid = Entry::new(entry.seq, STATE_VALID, &entry.label);
        if write_entry(&layout, index, &valid) {
            let mut entries = entries;
            entries[index] = valid;
            critical_section::with(|cs| ENTRIES.borrow(cs).set(Some(entries)));
            UNCONFIRMED.store(false, Ordering::Relaxed);
            info!("Firmware update confirmed");
        }
    }
}

/// The room for an update: the size of the slot that does not run.
pub fn capacity() -> u32 {
    critical_section::with(|cs| LAYOUT.borrow(cs).get())
        .map(|layout| layout.slots[1 - layout.booted].1)
        .unwrap_or(0)
}

/// See `web_telemetry::update::Updater::begin`.
pub fn begin(size: u32) -> Result<(), &'static str> {
    let layout = critical_section::with(|cs| LAYOUT.borrow(cs).get()).ok_or("unavailable")?;
    if UNCONFIRMED.load(Ordering::Relaxed) {
        // The running firmware is still on trial: the other slot holds the
        // way back
        return Err("unconfirmed");
    }
    let slot = 1 - layout.booted;
    if size > layout.slots[slot].1 {
        return Err("too_large");
    }
    critical_section::with(|cs| {
        WRITING.borrow(cs).set(Some(Writing {
            slot,
            size,
            written: 0,
            erased: 0,
        }))
    });
    info!("Writing a firmware update of {} bytes to ota_{}", size, slot);
    Ok(())
}

/// See `web_telemetry::update::Updater::write`.
pub fn write(offset: u32, data: &[u8]) -> Result<(), &'static str> {
    let layout = critical_section::with(|cs| LAYOUT.borrow(cs).get()).ok_or("unavailable")?;
    let mut writing = critical_section::with(|cs| WRITING.borrow(cs).get()).ok_or("not_started")?;
    if offset != writing.written || offset + data.len() as u32 > writing.size {
        return Err("out_of_order");
    }
    if offset == 0 {
        check_image(data)?;
    }
    let base = layout.slots[writing.slot].0;

    // Erase sector by sector, so the other tasks get a turn in between
    let end = offset + data.len() as u32;
    while writing.erased < end {
        let at = base + writing.erased;
        crate::flash::with(|flash| flash.erase(at, at + SECTOR))
            .ok_or("unavailable")?
            .map_err(|_| "erase_failed")?;
        writing.erased += SECTOR;
    }

    // Writes need whole words from a word-aligned buffer
    #[repr(C, align(4))]
    struct Aligned([u8; 1024]);
    let mut buffer = Aligned([0xFF; 1024]);
    for (index, chunk) in data.chunks(buffer.0.len()).enumerate() {
        let padded = chunk.len().next_multiple_of(4);
        buffer.0[..chunk.len()].copy_from_slice(chunk);
        buffer.0[chunk.len()..padded].fill(0xFF);
        let at = base + offset + (index * buffer.0.len()) as u32;
        crate::flash::with(|flash| flash.write(at, &buffer.0[..padded]))
            .ok_or("unavailable")?
            .map_err(|_| "write_failed")?;
    }
    writing.written = end;
    critical_section::with(|cs| WRITING.borrow(cs).set(Some(writing)));
    Ok(())
}

/// Refuses images for another chip or board, and firmware too old to update
/// itself.
fn check_image(first: &[u8]) -> Result<(), &'static str> {
    if first.len() < APP_DESC_OFFSET + 80 || first[0] != IMAGE_MAGIC {
        return Err("not_firmware");
    }
    if u16::from_le_bytes([first[12], first[13]]) != CHIP_ID_ESP32S3 {
        return Err("wrong_chip");
    }
    let desc = &first[APP_DESC_OFFSET..];
    if u32::from_le_bytes([desc[0], desc[1], desc[2], desc[3]]) != APP_DESC_MAGIC {
        return Err("not_firmware");
    }
    fn text(field: &[u8]) -> &str {
        let end = field.iter().position(|&c| c == 0).unwrap_or(field.len());
        core::str::from_utf8(&field[..end]).unwrap_or("")
    }
    let version = text(&desc[16..48]);
    let project = text(&desc[48..80]);
    let variant = critical_section::with(|cs| VARIANT.borrow(cs).get());
    if project != variant {
        warn!("Firmware update is for {:?}, this board runs {:?}", project, variant);
        return Err("wrong_board");
    }
    let mut parts = version.split('.').map(|part| part.parse::<u32>().ok());
    let (major, minor) = (parts.next().flatten(), parts.next().flatten());
    match (major, minor) {
        (Some(major), Some(minor)) if (major, minor) >= MIN_VERSION => {}
        _ => {
            warn!("Firmware update {:?} is too old to update itself", version);
            return Err("too_old");
        }
    }
    info!("Firmware update: {} {}", project, version);
    Ok(())
}

/// See `web_telemetry::update::Updater::activate`.
pub fn activate() -> Result<(), &'static str> {
    let layout = critical_section::with(|cs| LAYOUT.borrow(cs).get()).ok_or("unavailable")?;
    let writing = critical_section::with(|cs| WRITING.borrow(cs).take()).ok_or("not_started")?;
    if writing.written != writing.size {
        return Err("incomplete");
    }
    let entries = critical_section::with(|cs| ENTRIES.borrow(cs).get()).ok_or("unavailable")?;
    if !select(&layout, &entries, writing.slot, STATE_NEW, &[]) {
        return Err("otadata_failed");
    }
    info!("Firmware update in ota_{} starts next", writing.slot);
    Ok(())
}

/// See `web_telemetry::update::Updater::restart`.
pub fn restart() -> ! {
    esp_hal::system::software_reset()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_matches_the_bootloader() {
        // Entries written by ESP-IDF (see esp-bootloader-esp-idf's tests)
        assert_eq!(crc(1).to_le_bytes(), [154, 152, 67, 71]);
        assert_eq!(crc(2).to_le_bytes(), [116, 55, 246, 85]);
        assert_eq!(crc(3).to_le_bytes(), [17, 80, 74, 237]);
    }
}
