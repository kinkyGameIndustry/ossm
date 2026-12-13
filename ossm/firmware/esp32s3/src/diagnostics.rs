//! Keeps the machine reachable after a crash, and remembers why it restarted.
//!
//! A panic restarts the chip instead of halting it, and a watchdog restarts
//! it when core 0 stops running. Once a second the uptime and the lowest free
//! heap are written to RTC memory, which survives a restart, so the next
//! start reports how long the previous run lasted and how low the memory got.
//! A panic also keeps its message and backtrace there, so it can be read
//! over WiFi after the restart, without a USB cable.

use core::fmt::Write as _;
use core::ptr::{addr_of, addr_of_mut};
use core::sync::atomic::{AtomicBool, Ordering};

use embassy_time::{Duration, Instant, Timer};
use esp_hal::peripherals::LPWR;
use esp_hal::rtc_cntl::{Rtc, RwdtStage, SocResetReason};
use log::{info, warn};

/// Marks a record written by this firmware (RTC memory holds noise after power-on)
const MAGIC: u32 = 0x0551_D1A6;
/// Core 0 must feed the watchdog within this time
const WATCHDOG_TIMEOUT_SECS: u64 = 10;
const CHECK_INTERVAL: Duration = Duration::from_secs(1);
/// How often the free heap is logged
const LOG_EVERY_CHECKS: u32 = 30;
/// The motion task on core 1 must make progress within this many checks,
/// except while homing (which runs inside one update)
const MOTION_STALL_CHECKS: u32 = 5;

const MAGIC_IDX: usize = 0;
const UPTIME_IDX: usize = 1;
const HEAP_MIN_IDX: usize = 2;
const PANICKED_IDX: usize = 3;

/// `[magic, uptime in s, lowest free heap, panicked]` of the current run
#[esp_hal::ram(unstable(rtc_fast, persistent))]
static mut RECORD: [u32; 4] = [0; 4];

const PANIC_TEXT_LEN: usize = 192;
pub const PANIC_FRAMES: usize = 8;
/// The panic message (with its location), then its length in the last word
#[esp_hal::ram(unstable(rtc_fast, persistent))]
static mut PANIC_TEXT: [u8; PANIC_TEXT_LEN] = [0; PANIC_TEXT_LEN];
#[esp_hal::ram(unstable(rtc_fast, persistent))]
static mut PANIC_TEXT_USED: u32 = 0;
/// Return addresses of the panicking code, 0 = none
#[esp_hal::ram(unstable(rtc_fast, persistent))]
static mut PANIC_BACKTRACE: [u32; PANIC_FRAMES] = [0; PANIC_FRAMES];

fn read(idx: usize) -> u32 {
    // SAFETY: plain u32 accesses; only core 0 and the panic handler write
    unsafe { addr_of_mut!(RECORD[idx]).read_volatile() }
}

fn write(idx: usize, value: u32) {
    // SAFETY: as in `read`
    unsafe { addr_of_mut!(RECORD[idx]).write_volatile(value) }
}

/// Why the previous run ended.
#[derive(Clone, Copy, Debug)]
pub struct LastReset {
    pub reason: &'static str,
    /// How long the previous run lasted, if known
    pub uptime_secs: Option<u32>,
    /// The lowest free heap of the previous run, if known
    pub heap_min: Option<u32>,
    /// After a panic: its message and the return addresses (decode them with
    /// `xtensa-esp32s3-elf-addr2line -e <the firmware ELF>`)
    pub panic: Option<(&'static str, [u32; PANIC_FRAMES])>,
}

/// Reads and resets the record of the previous run. Call once at start.
pub fn last_reset() -> LastReset {
    let reason = esp_hal::system::reset_reason();
    let known = read(MAGIC_IDX) == MAGIC && reason != Some(SocResetReason::ChipPowerOn);
    let reason = match reason {
        _ if known && read(PANICKED_IDX) != 0 => "panic",
        Some(SocResetReason::ChipPowerOn) => "power on",
        Some(SocResetReason::SysBrownOut) => "brownout",
        Some(
            SocResetReason::CoreMwdt0
            | SocResetReason::CoreMwdt1
            | SocResetReason::CoreRtcWdt
            | SocResetReason::CpuMwdt0
            | SocResetReason::CpuMwdt1
            | SocResetReason::CpuRtcWdt
            | SocResetReason::SysRtcWdt
            | SocResetReason::SysSuperWdt,
        ) => "watchdog",
        Some(SocResetReason::CoreSw | SocResetReason::CpuSw) => "software",
        Some(SocResetReason::CoreUsbUart | SocResetReason::CoreUsbJtag) => "usb",
        Some(SocResetReason::CorePwrGlitch | SocResetReason::SysClkGlitch) => "glitch",
        _ => "other",
    };
    let panic = (reason == "panic").then(|| {
        // SAFETY: nothing else runs yet; the panic handler wrote these
        let (text, used, backtrace) =
            unsafe { (&*addr_of!(PANIC_TEXT), addr_of!(PANIC_TEXT_USED).read_volatile(), addr_of!(PANIC_BACKTRACE).read_volatile()) };
        let used = (used as usize).min(PANIC_TEXT_LEN);
        let text = core::str::from_utf8(&text[..used]).unwrap_or("(unreadable)");
        let text: &'static str = alloc::boxed::Box::leak(alloc::string::String::from(text).into_boxed_str());
        (text, backtrace)
    });
    let last = LastReset {
        reason,
        uptime_secs: known.then(|| read(UPTIME_IDX)),
        heap_min: known.then(|| read(HEAP_MIN_IDX)),
        panic,
    };

    write(MAGIC_IDX, MAGIC);
    write(UPTIME_IDX, 0);
    write(HEAP_MIN_IDX, u32::MAX);
    write(PANICKED_IDX, 0);

    match (last.uptime_secs, last.heap_min) {
        (Some(uptime), Some(heap_min)) => warn!(
            "Restarted after {}: previous run lasted {} s, lowest free heap {} bytes",
            reason, uptime, heap_min
        ),
        _ => info!("Started after {}", reason),
    }
    if let Some((text, backtrace)) = last.panic {
        warn!("Previous panic: {} (backtrace {:x?})", text, backtrace);
    }
    last
}

/// Watches core 0 and records the uptime and the free heap.
#[embassy_executor::task]
pub async fn health_task(lpwr: LPWR<'static>) {
    let mut rtc = Rtc::new(lpwr);
    rtc.rwdt.set_timeout(
        RwdtStage::Stage0,
        esp_hal::time::Duration::from_secs(WATCHDOG_TIMEOUT_SECS),
    );
    rtc.rwdt.enable();

    let mut checks = 0u32;
    let mut motion_ticks = 0u32;
    let mut motion_still = 0u32;
    loop {
        rtc.rwdt.feed();

        // The motion task runs on core 1, which the watchdog does not watch
        let ticks = crate::MOTION_TICKS.load(Ordering::Relaxed);
        let homing = ossm::homing::info().status == ossm::homing::HomingStatus::Homing;
        if ticks != motion_ticks || ticks == 0 || homing {
            motion_ticks = ticks;
            motion_still = 0;
        } else {
            motion_still += 1;
            if motion_still >= MOTION_STALL_CHECKS {
                panic!(
                    "Motion task on core 1 stalled for {} s ({:?}, {} updates)",
                    motion_still,
                    crate::MotionStage::current(),
                    ticks
                );
            }
        }

        let free = esp_alloc::HEAP.free() as u32;
        let heap_min = read(HEAP_MIN_IDX).min(free);
        write(HEAP_MIN_IDX, heap_min);
        write(UPTIME_IDX, Instant::now().as_secs() as u32);
        #[cfg(feature = "websocket")]
        web_telemetry::diagnostics::set_heap(free, heap_min);

        // DEBUG: tests the panic record (build with OSSM_DEBUG_PANIC_AFTER_SECS=<s>)
        if let Some(after) = option_env!("OSSM_DEBUG_PANIC_AFTER_SECS").and_then(|s| s.parse::<u64>().ok()) {
            if Instant::now().as_secs() >= after {
                panic!("DEBUG test panic after {} s", after);
            }
        }

        let stack = crate::core_1_stack_unused();
        #[cfg(feature = "websocket")]
        if let Some((unused, size)) = stack {
            web_telemetry::diagnostics::set_stack(unused as u32, size as u32);
        }

        if checks % LOG_EVERY_CHECKS == 0 {
            info!("Heap free {} bytes, lowest {}", free, heap_min);
            if let Some((unused, size)) = stack {
                info!("Core 1 stack: {} of {} bytes never used", unused, size);
            }
        }
        checks = checks.wrapping_add(1);
        Timer::after(CHECK_INTERVAL).await;
    }
}

/// Writes into the panic text in RTC memory, cutting off what does not fit
struct PanicText;

impl core::fmt::Write for PanicText {
    fn write_str(&mut self, part: &str) -> core::fmt::Result {
        // SAFETY: only the panic handler writes, once (see `PANICKING`)
        unsafe {
            let used = addr_of!(PANIC_TEXT_USED).read_volatile() as usize;
            let text = &mut *addr_of_mut!(PANIC_TEXT);
            let n = part.len().min(PANIC_TEXT_LEN - used.min(PANIC_TEXT_LEN));
            // Keep whole UTF-8 characters
            let n = (0..=n).rev().find(|&n| part.is_char_boundary(n)).unwrap_or(0);
            text[used..used + n].copy_from_slice(&part.as_bytes()[..n]);
            addr_of_mut!(PANIC_TEXT_USED).write_volatile((used + n) as u32);
        }
        Ok(())
    }
}

static PANICKING: AtomicBool = AtomicBool::new(false);

/// Shows the panic on the LED, logs it, keeps it for the next start, and
/// restarts, so the machine comes back on the network.
#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    if PANICKING.swap(true, Ordering::AcqRel) {
        // A panic while handling a panic: just restart
        esp_hal::system::software_reset()
    }
    #[cfg(any(feature = "indicator-ws2812b", feature = "indicator-led"))]
    {
        unsafe extern "Rust" {
            fn custom_pre_backtrace();
        }
        // SAFETY: provided by the board's indicator, made for this moment
        unsafe { custom_pre_backtrace() }
    }

    esp_println::println!("\n====================== PANIC ======================\n{}\n\nBacktrace:", info);
    let backtrace = esp_backtrace::Backtrace::capture();
    let mut frames = [0u32; PANIC_FRAMES];
    for (frame, pc) in backtrace.frames().iter().zip(frames.iter_mut()) {
        *pc = frame.program_counter() as u32;
    }
    for frame in backtrace.frames() {
        esp_println::println!("0x{:x}", frame.program_counter());
    }

    // SAFETY: the first panic handler owns the panic record (`PANICKING`)
    unsafe {
        addr_of_mut!(PANIC_TEXT_USED).write_volatile(0);
        addr_of_mut!(PANIC_BACKTRACE).write_volatile(frames);
    }
    let _ = write!(PanicText, "{}", info);
    write(PANICKED_IDX, 1);

    // Let the message leave the USB serial port
    esp_hal::delay::Delay::new().delay_millis(500);
    esp_hal::system::software_reset()
}
