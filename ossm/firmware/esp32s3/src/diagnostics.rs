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

/// The last log lines of the current run, kept over a restart (not over a
/// power-on): after a hang the watchdog restarts the chip, and the next start
/// shows what the hung one logged (see [`keep_previous_log`]).
const BOOT_LOG_LEN: usize = 2048;
#[esp_hal::ram(unstable(rtc_fast, persistent))]
static mut BOOT_LOG: [u8; BOOT_LOG_LEN] = [0; BOOT_LOG_LEN];
/// Bytes written so far (the ring wraps)
#[esp_hal::ram(unstable(rtc_fast, persistent))]
static mut BOOT_LOG_WRITTEN: u32 = 0;
static PREVIOUS_LOG: static_cell::StaticCell<[u8; BOOT_LOG_LEN + 64]> = static_cell::StaticCell::new();

/// The last start-up step each core reached (`[core 0, core 1]`), kept over a
/// restart like the log; plain stores, safe anywhere (no log, no LED).
#[esp_hal::ram(unstable(rtc_fast, persistent))]
static mut BOOT_MARKS: [u32; 2] = [0; 2];

/// Records that `core` reached start-up step `step`.
pub fn mark(core: usize, step: u32) {
    // SAFETY: a plain u32 store per core
    unsafe { addr_of_mut!(BOOT_MARKS[core]).write_volatile(step) };
}

/// Appends a log line to the kept log. Both cores log. The access key and the
/// control code stay out: the kept log is sent to every viewer.
pub fn log_line(line: &str) {
    if line.contains("access key") || line.contains("Control code") {
        return;
    }
    critical_section::with(|_| {
        // SAFETY: only accessed in this critical section and in
        // `keep_previous_log`, which runs before logging starts
        unsafe {
            let mut written = addr_of_mut!(BOOT_LOG_WRITTEN).read_volatile();
            let log = &mut *addr_of_mut!(BOOT_LOG);
            for &byte in line.as_bytes().iter().chain(b"\n") {
                log[written as usize % BOOT_LOG_LEN] = byte;
                written = written.wrapping_add(1);
            }
            addr_of_mut!(BOOT_LOG_WRITTEN).write_volatile(written);
        }
    });
}

/// Takes the kept log of the previous run (empty after a power-on, when RTC
/// memory holds noise) and starts a new one. Call before logging starts.
pub fn keep_previous_log() -> &'static str {
    let after_power_on = matches!(
        esp_hal::system::reset_reason(),
        Some(SocResetReason::ChipPowerOn) | None
    );
    let buffer = PREVIOUS_LOG.init([0; BOOT_LOG_LEN + 64]);
    let valid = !after_power_on && read(MAGIC_IDX) == MAGIC;
    // SAFETY: logging has not started, nothing else touches the kept log yet
    let length = unsafe {
        let marks = [addr_of!(BOOT_MARKS[0]).read_volatile(), addr_of!(BOOT_MARKS[1]).read_volatile()];
        addr_of_mut!(BOOT_MARKS).write_volatile([0; 2]);
        let mut used = 0;
        if valid {
            let mut head: heapless::String<64> = heapless::String::new();
            let _ = write!(head, "[start-up steps reached: core 0 {}, core 1 {}]\n", marks[0], marks[1]);
            buffer[..head.len()].copy_from_slice(head.as_bytes());
            used = head.len();
        }
        let written = addr_of_mut!(BOOT_LOG_WRITTEN).read_volatile() as usize;
        let log = &*addr_of!(BOOT_LOG);
        let length = if valid { written.min(BOOT_LOG_LEN) } else { 0 };
        let start = written.wrapping_sub(length);
        for i in 0..length {
            buffer[used + i] = log[(start + i) % BOOT_LOG_LEN];
        }
        addr_of_mut!(BOOT_LOG_WRITTEN).write_volatile(0);
        used + length
    };
    // The ring starts mid-line, maybe mid-character: blank a cut-off
    // character after the steps line, then keep what is valid text
    if let Some(newline) = buffer[..length].iter().position(|&c| c == b'\n') {
        let mut i = newline + 1;
        while i < length && buffer[i] & 0xC0 == 0x80 {
            buffer[i] = b' ';
            i += 1;
        }
    }
    let buffer: &'static [u8] = buffer;
    let text = &buffer[..length];
    match core::str::from_utf8(text) {
        Ok(text) => text,
        Err(error) => core::str::from_utf8(&text[..error.valid_up_to()]).unwrap_or(""),
    }
}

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

        #[cfg(feature = "websocket")]
        web_telemetry::diagnostics::set_core1(
            (crate::CORE_1_STAGE.load(Ordering::Relaxed) as u32) << 28
                | ((crate::MOTION_STAGE.load(Ordering::Relaxed) as u32) & 0xF) << 24
                | (ticks & 0x00FF_FFFF),
        );
        let (main_unused, main_size) = crate::main_stack_unused();
        #[cfg(feature = "websocket")]
        web_telemetry::diagnostics::set_main_stack(main_unused as u32, main_size as u32);
        if checks % LOG_EVERY_CHECKS == 0 {
            info!("Main stack: {} of {} bytes never used", main_unused, main_size);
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

/// Which peripheral interrupts are pending, and to which CPU interrupt
/// each core routes them (`source>core0/core1`), to tell what an "Unhandled
/// interrupt" was. Registers: ESP32-S3 TRM, interrupt matrix (core 0 at
/// 0x600C2000, core 1 at 0x600C2800: 99 map registers, then 4 status words).
fn interrupt_report(out: &mut impl core::fmt::Write) {
    const CORE0: usize = 0x600C_2000;
    const CORE1: usize = 0x600C_2800;
    // SAFETY: plain reads of interrupt matrix registers
    let read = |address: usize| unsafe { (address as *const u32).read_volatile() };
    let _ = write!(out, " [irq");
    for (name, base) in [("c0", CORE0), ("c1", CORE1)] {
        for source in 0..99usize {
            let status = read(base + 99 * 4 + 4 * (source / 32));
            if status & (1 << (source % 32)) != 0 {
                let _ = write!(out, " {}:{}>{}/{}", name, source, read(CORE0 + 4 * source), read(CORE1 + 4 * source));
            }
        }
    }
    // Every source core 1 routes to a level-2 CPU interrupt (19-21), with
    // its handler as the vector table holds it now
    unsafe extern "C" {
        static __INTERRUPTS: [usize; 99];
    }
    let _ = write!(out, " st1={:x}.{:x}.{:x}.{:x}",
        read(CORE1 + 99 * 4), read(CORE1 + 100 * 4), read(CORE1 + 101 * 4), read(CORE1 + 102 * 4));
    let _ = write!(out, " L2c1:");
    for source in 0..99usize {
        let cpu = read(CORE1 + 4 * source);
        if (19..=21).contains(&cpu) {
            // SAFETY: a plain read of the vector table, which esp-hal writes at runtime
            let handler = unsafe { core::ptr::addr_of!(__INTERRUPTS[source]).read_volatile() };
            let _ = write!(out, " {}>{} h={:x}", source, cpu, handler);
        }
    }
    let _ = write!(out, "]");
}

/// Writes to the USB serial port
struct Serial;

impl core::fmt::Write for Serial {
    fn write_str(&mut self, part: &str) -> core::fmt::Result {
        esp_println::print!("{}", part);
        Ok(())
    }
}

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

    // First kept for the next start (RTC memory): printing below takes the
    // serial port's lock, which the other core may hold
    let backtrace = esp_backtrace::Backtrace::capture();
    let mut frames = [0u32; PANIC_FRAMES];
    for (frame, pc) in backtrace.frames().iter().zip(frames.iter_mut()) {
        *pc = frame.program_counter() as u32;
    }
    // SAFETY: the first panic handler owns the panic record (`PANICKING`)
    unsafe {
        addr_of_mut!(PANIC_TEXT_USED).write_volatile(0);
        addr_of_mut!(PANIC_BACKTRACE).write_volatile(frames);
    }
    let _ = write!(PanicText, "{}", info);
    interrupt_report(&mut PanicText);
    write(PANICKED_IDX, 1);

    esp_println::println!("\n====================== PANIC ======================\n{}", info);
    interrupt_report(&mut Serial);
    esp_println::println!("\n\nBacktrace:");
    for frame in backtrace.frames() {
        esp_println::println!("0x{:x}", frame.program_counter());
    }

    // Let the message leave the USB serial port
    esp_hal::delay::Delay::new().delay_millis(500);
    esp_hal::system::software_reset()
}
