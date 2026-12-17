//! The flash, shared by the WiFi settings and firmware updates (`websocket`
//! feature).

use core::cell::RefCell;

use critical_section::Mutex;
use esp_hal::peripherals::FLASH;
use esp_storage::FlashStorage;

static FLASH_STORAGE: Mutex<RefCell<Option<FlashStorage<'static>>>> = Mutex::new(RefCell::new(None));

/// Takes the flash. Call once, before the motion core starts.
pub fn init(flash: FLASH<'static>) {
    // Writes park the motion core, see `with`
    let storage = FlashStorage::new(flash).multicore_auto_park();
    critical_section::with(|cs| FLASH_STORAGE.borrow_ref_mut(cs).replace(storage));
}

/// Runs `f` with the flash, inside a critical section. `None` before [`init`].
///
/// Erasing and writing park the motion core for the duration (tens of ms per
/// 4 KB sector), so only do that while the machine is not moving. Taking the
/// critical section first means the motion core is never parked while it
/// holds it, so this core can not deadlock on it. Reading is only safe before
/// the motion core starts: it does not park the other core.
pub fn with<R>(f: impl FnOnce(&mut FlashStorage<'static>) -> R) -> Option<R> {
    critical_section::with(|cs| FLASH_STORAGE.borrow_ref_mut(cs).as_mut().map(f))
}
