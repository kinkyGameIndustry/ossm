//! The machine's health, reported in `status`: free memory, and why it last
//! restarted. The platform fills it in.

use core::cell::Cell;
use core::sync::atomic::{AtomicU32, Ordering};

use embassy_sync::blocking_mutex::{Mutex, raw::CriticalSectionRawMutex};

/// Why the previous run ended, see [`set_last_reset`].
#[derive(Clone, Copy, Debug)]
pub struct LastReset {
    /// e.g. `power on`, `panic`, `watchdog`, `brownout`
    pub reason: &'static str,
    /// How long the previous run lasted, if known
    pub uptime_secs: Option<u32>,
    /// The lowest free heap of the previous run, if known
    pub heap_min: Option<u32>,
    /// After a panic: its message and return addresses (0 = none)
    pub panic: Option<(&'static str, [u32; 8])>,
}

static HEAP_FREE: AtomicU32 = AtomicU32::new(u32::MAX);
static STACK_UNUSED: AtomicU32 = AtomicU32::new(u32::MAX);
static STACK_SIZE: AtomicU32 = AtomicU32::new(0);
static HEAP_MIN: AtomicU32 = AtomicU32::new(u32::MAX);
static LAST_RESET: Mutex<CriticalSectionRawMutex, Cell<Option<LastReset>>> =
    Mutex::new(Cell::new(None));

/// The free heap now and the lowest since the start, in bytes.
pub fn set_heap(free: u32, min: u32) {
    HEAP_FREE.store(free, Ordering::Relaxed);
    HEAP_MIN.store(min, Ordering::Relaxed);
}

/// Of the motion core's stack (bytes): how much was never used since the
/// start, and its size.
pub fn set_stack(unused: u32, size: u32) {
    STACK_UNUSED.store(unused, Ordering::Relaxed);
    STACK_SIZE.store(size, Ordering::Relaxed);
}

/// `(never used, size)`, once the platform reported it
pub(crate) fn stack() -> Option<(u32, u32)> {
    let unused = STACK_UNUSED.load(Ordering::Relaxed);
    (unused != u32::MAX).then(|| (unused, STACK_SIZE.load(Ordering::Relaxed)))
}

pub fn set_last_reset(last: LastReset) {
    LAST_RESET.lock(|cell| cell.set(Some(last)));
}

/// `(free, lowest)`, once the platform reported it
pub(crate) fn heap() -> Option<(u32, u32)> {
    let free = HEAP_FREE.load(Ordering::Relaxed);
    (free != u32::MAX).then(|| (free, HEAP_MIN.load(Ordering::Relaxed)))
}

pub(crate) fn last_reset() -> Option<LastReset> {
    LAST_RESET.lock(|cell| cell.get())
}
