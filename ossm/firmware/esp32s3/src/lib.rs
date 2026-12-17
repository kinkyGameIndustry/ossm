#![no_std]
#![deny(
    clippy::mem_forget,
    reason = "mem::forget is generally not safe to do with esp_hal types, especially those \
    holding buffers for the duration of a data transfer."
)]
#![deny(clippy::large_stack_frames)]

#[cfg(not(feature = "motor-rs485"))]
compile_error!(
    "This crate currently requires the motor-rs485 feature. Add --features motor-sim to \
    overlay a simulated motor for bench testing."
);

mod board;
mod diagnostics;
#[cfg(feature = "websocket")]
mod flash;
mod indicator;
mod motor;
#[cfg(feature = "websocket")]
mod network;
#[cfg(feature = "websocket")]
mod ota;
mod radio;
#[cfg(feature = "websocket")]
mod wifi_store;

pub use indicator::Config as IndicatorConfig;
pub use motor::Config as MotorConfig;

use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicUsize, Ordering};

use embassy_executor::Spawner;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Ticker};
use esp_hal::{
    interrupt::{Priority, software::SoftwareInterruptControl},
    peripherals::{BT, CPU_CTRL, LPWR, SW_INTERRUPT, TIMG0, WIFI},
    system::Stack,
    timer::timg::TimerGroup,
};
use esp_rtos::embassy::InterruptExecutor;
use log::info;
use ossm::motion::{MechanicalConfig, MotionController, MotionLimits, MotionObserver};
use ossm::platform::{Fault, Hardware, Platform, RemoteId, Remotes, Scope};
use ossm::{OssmMode, PatternInput};
use pattern_engine::PatternObserver;
use static_cell::StaticCell;

extern crate alloc;

#[macro_export]
macro_rules! mk_static {
    ($t:ty, $val:expr) => {{
        static STATIC_CELL: ::static_cell::StaticCell<$t> = ::static_cell::StaticCell::new();
        STATIC_CELL.init($val)
    }};
}

const UPDATE_INTERVAL_SECS: f64 = 0.01;

static EXECUTOR_CORE_1: StaticCell<InterruptExecutor<2>> = StaticCell::new();
/// The motion controller lives here, not in core 1's start closure: esp-hal
/// copies that closure to the bottom of core 1's stack, where the stack guard
/// word sits 60 bytes up (esp-rtos keeps the word as it finds it, a plain
/// esp-hal start overwrites it). The closure only holds a reference.
static CONTROLLER: StaticCell<MotionController<'static, board::Board>> = StaticCell::new();
// Core 1's idle loop plans manual moves (Ruckig) and the motion loop's
// interrupt executor, which may plan too, preempts it on the same stack
// Measured in soak tests: up to ~30 KB used, the start closure (~10 KB)
// included; the rest is margin
static APP_CORE_STACK: StaticCell<Stack<49152>> = StaticCell::new();

/// The top of the RAM the bootloader frees (`dram2_seg`, up to 0x3FCED710),
/// which core 1's ROM start-up uses as its stack (esp-hal issue #6973).
const RECLAIMED_TOP_START: usize = 0x3FCE_B710;
const RECLAIMED_TOP_SIZE: usize = 0x3FCE_D710 - RECLAIMED_TOP_START;

/// Core 1's stack is filled with this before it starts, so the diagnostics can
/// tell how deep it was ever used (see [`core_1_stack_unused`]).
const STACK_PAINT: u32 = 0x5AA5_C33C;
static CORE_1_STACK: AtomicUsize = AtomicUsize::new(0);
static CORE_1_STACK_WORDS: AtomicUsize = AtomicUsize::new(0);

/// Fills the unused part of the main (core 0) stack with [`STACK_PAINT`], for
/// [`main_stack_unused`]. Called early, while little of it is used.
#[inline(never)]
fn paint_main_stack() {
    unsafe extern "C" {
        static _stack_end_cpu0: u32;
    }
    let end = core::ptr::addr_of!(_stack_end_cpu0) as usize;
    let marker = 0u32;
    // Leave the frames in use now (and this one) alone
    let top = (core::ptr::addr_of!(marker) as usize).saturating_sub(1024) & !3;
    let mut address = (end + 64) & !3; // above esp-hal's stack guard word
    while address < top {
        // SAFETY: below the stack pointer, memory nothing uses yet
        unsafe { (address as *mut u32).write_volatile(STACK_PAINT) };
        address += 4;
    }
}

/// `(bytes of the main stack never used since the start, its size)`.
pub(crate) fn main_stack_unused() -> (usize, usize) {
    unsafe extern "C" {
        static _stack_end_cpu0: u32;
        static _stack_start_cpu0: u32;
    }
    let end = core::ptr::addr_of!(_stack_end_cpu0) as usize;
    let start = core::ptr::addr_of!(_stack_start_cpu0) as usize;
    let mut address = (end + 64) & !3;
    // SAFETY: reads within the main stack
    while address < start && unsafe { (address as *const u32).read_volatile() } == STACK_PAINT {
        address += 4;
    }
    (address - ((end + 64) & !3), start - end)
}

/// `(bytes of core 1's stack never used since the start, its size)`.
pub(crate) fn core_1_stack_unused() -> Option<(usize, usize)> {
    let bottom = CORE_1_STACK.load(Ordering::Relaxed) as *const u32;
    let words = CORE_1_STACK_WORDS.load(Ordering::Relaxed);
    if bottom.is_null() {
        return None;
    }
    // SAFETY: reads within the stack's memory; a word core 1 changes while
    // it is read only makes the count off by one word
    let word = |i: usize| unsafe { bottom.add(i).read_volatile() };
    // esp-hal hands core 1 its start closure at the very bottom and keeps a
    // guard word 60 bytes up: count from just above that
    let start = (16..words / 2).find(|&i| word(i) == STACK_PAINT)?;
    // The stack grows down: untouched words remain at its bottom
    let mut untouched = 0;
    while start + untouched < words && word(start + untouched) == STACK_PAINT {
        untouched += 1;
    }
    Some((untouched * 4, words * 4))
}
static MOTION_READY: Signal<CriticalSectionRawMutex, bool> = Signal::new();
/// Core 1 waits for this before starting the motion loop, so that its first
/// steps (and the wakes they send to core 0) never overlap core 0's start-up.
static CORE_1_GO: AtomicBool = AtomicBool::new(false);

/// Core 1 runs outside esp-rtos. When it wakes a task of core 0 (a signal, a
/// motion sample a websocket waits for), esp-rtos marks the task ready but
/// asks the current core, core 1, to switch tasks, where nothing listens: core
/// 0 only noticed at its next interrupt (and core 1's start-up raced with
/// core 0's). So core 1 raises software interrupt 3 on core 0 after waking
/// things, and this handler makes esp-rtos switch tasks there.
#[esp_hal::handler(priority = Priority::Priority1)]
fn wake_core_0() {
    // SAFETY: only this handler and `nudge_core_0` use software interrupt 3
    unsafe { esp_hal::interrupt::software::SoftwareInterrupt::<'static, 3>::steal() }.reset();
    // esp-rtos's task switch interrupt on the ESP32-S3: CPU interrupt 7
    // (Software0), as `esp_rtos` itself raises it to yield
    // SAFETY: setting a pending CPU interrupt on this core
    unsafe { esp_hal::xtensa_lx::interrupt::set(1 << 7) };
}

/// Lets core 0 run tasks core 1 has just woken (see [`wake_core_0`]).
fn nudge_core_0() {
    // SAFETY: as in `wake_core_0`
    unsafe { esp_hal::interrupt::software::SoftwareInterrupt::<'static, 3>::steal() }.raise();
}
/// How far core 1 got starting up: 1 closure entered, 2 executor started,
/// 3 motion task spawned, 4 ready signalled. Reported in the status.
pub(crate) static CORE_1_STAGE: AtomicU8 = AtomicU8::new(0);
/// Set when the previous start crashed early: the motion core is not started
/// (see `init`). Stage 9 in the status.
static SAFE_MODE: AtomicBool = AtomicBool::new(false);
/// A crash this soon after a start counts as a boot loop (s)
const BOOT_LOOP_SECS: u32 = 20;
/// Motion updates done, watched by [`diagnostics`] to notice a stalled core 1
static MOTION_TICKS: AtomicU32 = AtomicU32::new(0);
/// Where the motion task is: see [`MotionStage`]
static MOTION_STAGE: AtomicU8 = AtomicU8::new(MotionStage::Starting as u8);

#[derive(Clone, Copy, Debug)]
#[repr(u8)]
enum MotionStage {
    Starting,
    /// In `MotionController::update` (motor communication, homing)
    Updating,
    /// Waiting for the next tick
    Waiting,
}

impl MotionStage {
    fn current() -> Self {
        match MOTION_STAGE.load(Ordering::Relaxed) {
            1 => Self::Updating,
            2 => Self::Waiting,
            _ => Self::Starting,
        }
    }
}

pub struct Config {
    /// The board this firmware is built for (the binary's name, e.g.
    /// `waveshare`): firmware updates must be for the same one
    pub variant: &'static str,
    pub motor: MotorConfig,
    pub indicator: Option<IndicatorConfig>,
    pub wifi: WIFI<'static>,
    pub bt: BT<'static>,
    pub timg0: TIMG0<'static>,
    pub sw_int: SW_INTERRUPT<'static>,
    pub cpu_ctrl: CPU_CTRL<'static>,
    /// For the watchdog that restarts the chip when core 0 hangs
    pub lpwr: LPWR<'static>,
    /// Stores WiFi settings sent by remotes (`websocket` feature).
    #[cfg(feature = "websocket")]
    pub flash: esp_hal::peripherals::FLASH<'static>,
}

#[embassy_executor::task]
async fn motion_task(controller: &'static mut MotionController<'static, board::Board>) {
    let interval_us = (UPDATE_INTERVAL_SECS * 1_000_000.0) as u64;
    let mut ticker = Ticker::every(Duration::from_micros(interval_us));

    let mut first = true;
    loop {
        MOTION_STAGE.store(MotionStage::Updating as u8, Ordering::Relaxed);
        if first {
            diagnostics::mark(1, 23);
        }
        if let Err(e) = controller.update().await {
            log::error!("Motion controller fault: {:?}", e);
        }
        // The update published a sample and may have woken tasks on core 0
        nudge_core_0();
        if first {
            diagnostics::mark(1, 24);
            first = false;
        }
        MOTION_STAGE.store(MotionStage::Waiting as u8, Ordering::Relaxed);
        ticker.next().await;
        MOTION_TICKS.fetch_add(1, Ordering::Relaxed);
    }
}

/// OSSM on an ESP32-S3: motion on core 1, the indicator and radios on
/// core 0.
pub struct Esp32s3 {
    spawner: Spawner,
    config: Option<Config>,
    indicator: Option<indicator::Output>,
    core_1: Option<(SW_INTERRUPT<'static>, CPU_CTRL<'static>)>,
    radio: Option<(WIFI<'static>, BT<'static>)>,
    /// Kept from `start_indicator` for the telemetry server, which starts
    /// with the remotes.
    #[cfg(feature = "websocket")]
    motion: Option<MotionObserver>,
    /// WiFi settings loaded in `init`, before the motion core starts.
    #[cfg(feature = "websocket")]
    wifi: Option<(
        ble_remote::provisioning::WifiMode,
        Option<wifi_store::WifiStore>,
        Option<web_telemetry::AccessKey>,
        Option<web_telemetry::ControlCode>,
    )>,
}

impl Esp32s3 {
    pub fn new(spawner: Spawner, config: Config) -> Self {
        Self {
            spawner,
            config: Some(config),
            indicator: None,
            core_1: None,
            radio: None,
            #[cfg(feature = "websocket")]
            motion: None,
            #[cfg(feature = "websocket")]
            wifi: None,
        }
    }
}

impl Esp32s3 {
    /// Shows a start-up problem on the status LED until the normal status
    /// takes over: red = safe mode (motion core not started), orange = the
    /// motion loop did not start in time
    fn boot_stage(&mut self, red: u8, green: u8, blue: u8) {
        #[cfg(feature = "indicator-ws2812b")]
        if let Some(output) = self.indicator.as_mut() {
            let _ = output.apply_color(status_indicator::RGB8::new(red, green, blue));
        }
        #[cfg(not(feature = "indicator-ws2812b"))]
        let _ = (red, green, blue);
    }
}

impl Platform for Esp32s3 {
    type Board = board::Board;
    type Key = OssmMode;

    async fn init(&mut self) -> Result<Hardware<board::Board>, Fault> {
        let config = self.config.take().expect("init runs once");
        paint_main_stack();

        let previous_log = diagnostics::keep_previous_log();
        #[cfg(feature = "websocket")]
        web_telemetry::diagnostics::set_previous_log(previous_log);
        #[cfg(not(feature = "websocket"))]
        let _ = previous_log;
        ossm::platform::logging::init(log::LevelFilter::Info, |line| {
            diagnostics::log_line(line);
            esp_println::println!("{}", line);
        });

        ossm::platform::build_info!();
        ossm_esp::log_clocks();

        // Most of the heap lives in the RAM the ROM bootloader used, which is
        // free once the app runs. That leaves room for a main stack that the
        // WiFi and Bluetooth interrupts share: at 23 KB it overflowed into the
        // WiFi supplicant's state while joining a network.
        // Not its top 8 KB (from 0x3FCEB710): core 1's ROM start-up uses that
        // as its stack when core 1 starts, which corrupted heap objects there
        // (with Bluetooth on, a crash at every boot). esp-hal issue #6973.
        esp_alloc::heap_allocator!(#[unsafe(link_section = ".dram2_uninit")] size: 64 * 1024);
        esp_alloc::heap_allocator!(size: 48 * 1024);

        let timg0 = TimerGroup::new(config.timg0);
        esp_rtos::start(timg0.timer0);

        let last = diagnostics::last_reset();
        // Boot-loop guard: a crash or watchdog reset soon after the previous
        // start means starting the motion core may be what fails. Then it is
        // not started this time (the motor stays off), so the network comes up
        // and the crash it reports (`lastPanic`) can be read.
        let crashed_early = matches!(last.reason, "panic" | "watchdog")
            && last.uptime_secs.is_none_or(|secs| secs < BOOT_LOOP_SECS);
        if crashed_early {
            log::error!("Previous start ended in a {} early: safe mode, motion core not started", last.reason);
            SAFE_MODE.store(true, Ordering::Relaxed);
        }
        #[cfg(feature = "websocket")]
        web_telemetry::diagnostics::set_last_reset(web_telemetry::diagnostics::LastReset {
            reason: last.reason,
            uptime_secs: last.uptime_secs,
            heap_min: last.heap_min,
            panic: last.panic,
        });
        #[cfg(not(feature = "websocket"))]
        let _ = last;
        self.spawner.must_spawn(diagnostics::health_task(config.lpwr));

        self.indicator = indicator::build(config.indicator);
        self.core_1 = Some((config.sw_int, config.cpu_ctrl));
        self.radio = Some((config.wifi, config.bt));

        // Flash can only be read safely before the motion core starts
        #[cfg(feature = "websocket")]
        {
            flash::init(config.flash);
            // May go back to the previous firmware (and restart) when this
            // one is an update that crashed early
            let boot = ota::init(config.variant, crashed_early);
            web_telemetry::update::set(
                web_telemetry::update::Firmware {
                    version: env!("CARGO_PKG_VERSION"),
                    variant: config.variant,
                    rolled_back: boot.rolled_back,
                },
                boot.available.then_some(web_telemetry::update::Updater {
                    capacity: ota::capacity(),
                    begin: ota::begin,
                    write: ota::write,
                    activate: ota::activate,
                    restart: ota::restart,
                }),
            );
            let mut store = wifi_store::WifiStore::new();
            let mode = network::initial_mode(store.as_mut());
            let key = store.as_mut().and_then(|store| store.load_key());
            let code = store.as_mut().and_then(|store| store.load_code());
            self.wifi = Some((mode, store, key, code));
        }

        let motor = motor::build(config.motor).await?;

        static MECHANICAL: MechanicalConfig = MechanicalConfig {
            pulley_teeth: 20,
            belt_pitch_mm: 2.0,
            reverse_direction: false,
        };

        Ok(Hardware {
            board: board::build(motor, &MECHANICAL),
            limits: MotionLimits::default(),
            update_interval_secs: UPDATE_INTERVAL_SECS,
        })
    }

    async fn start_motion(&mut self, controller: MotionController<'static, board::Board>) {
        let (sw_int, cpu_ctrl) = self.core_1.take().expect("start_motion runs once");
        let sw_int = SoftwareInterruptControl::new(sw_int);
        let app_core_stack = APP_CORE_STACK.init(Stack::new());
        let words = app_core_stack.len() / 4;
        let bottom = app_core_stack.bottom();
        for i in 0..words {
            // SAFETY: core 1 has not started, nothing uses this memory yet
            unsafe { bottom.add(i).write_volatile(STACK_PAINT) };
        }
        CORE_1_STACK_WORDS.store(words, Ordering::Relaxed);
        CORE_1_STACK.store(bottom as usize, Ordering::Relaxed);

        if SAFE_MODE.load(Ordering::Relaxed) {
            CORE_1_STAGE.store(9, Ordering::Relaxed);
            self.boot_stage(255, 0, 0); // red: safe mode, motion core not started
            // Keeps the controller from being dropped (it owns the motor)
            core::mem::forget(controller);
            return;
        }
        info!("Starting core 1");
        diagnostics::mark(0, 10);
        let controller = CONTROLLER.init(controller);
        diagnostics::mark(0, 11);
        let mut wake = sw_int.software_interrupt3;
        // Bound and enabled on this core, core 0
        wake.set_interrupt_handler(wake_core_0);

        let second_core = move || {
            diagnostics::mark(1, 20);
            CORE_1_STAGE.store(1, Ordering::Relaxed);
            while !CORE_1_GO.load(Ordering::Acquire) {
                core::hint::spin_loop();
            }
            let executor = InterruptExecutor::new(sw_int.software_interrupt2);
            let executor = EXECUTOR_CORE_1.init(executor);
            let spawner = executor.start(Priority::Priority2);
            CORE_1_STAGE.store(2, Ordering::Relaxed);
            diagnostics::mark(1, 21);

            spawner.spawn(motion_task(controller)).unwrap();
            CORE_1_STAGE.store(3, Ordering::Relaxed);
            diagnostics::mark(1, 22);

            MOTION_READY.signal(true);
            nudge_core_0();
            CORE_1_STAGE.store(4, Ordering::Relaxed);

            // The rest of core 1's time plans manual moves for the motion
            // loop, which preempts this loop for every tick
            ossm::background::enable();
            loop {
                ossm::background::run_pending();
            }
        };

        // Core 1 is started without the esp-rtos scheduler, so it never runs
        // radio threads: with Bluetooth on and core 1 under esp-rtos, memory
        // got corrupted within a second of every start (even with all radio
        // tasks pinned to core 0). Core 1 only runs the motion loop's
        // interrupt executor and planner.
        let _ = (sw_int.software_interrupt0, sw_int.software_interrupt1);
        let mut cpu_control = esp_hal::system::CpuControl::new(cpu_ctrl);
        // The stack guard word esp-hal writes 60 bytes from the bottom of the
        // stack, where the closure waits, must miss the closure
        let closure_size = core::mem::size_of_val(&second_core);
        assert!(closure_size <= 56, "core 1 start closure too big: {} bytes", closure_size);
        diagnostics::mark(0, 12);
        let guard = cpu_control
            .start_app_core(app_core_stack, second_core)
            .expect("core 1 starts");
        diagnostics::mark(0, 13);
        // Dropping the guard would stop core 1 again
        core::mem::forget(guard);
        diagnostics::mark(0, 14);
        info!("Core 1 started (stage {})", CORE_1_STAGE.load(Ordering::Relaxed));

        // Not forever: a core 1 that does not start would leave the machine
        // without network, and so without any way to see why
        CORE_1_GO.store(true, Ordering::Release);
        if embassy_time::with_timeout(Duration::from_secs(3), MOTION_READY.wait()).await.is_err() {
            self.boot_stage(255, 80, 0); // orange: motion loop did not start
            log::error!(
                "Core 1 did not start the motion loop (stage {}), starting the rest anyway",
                CORE_1_STAGE.load(Ordering::Relaxed)
            );
        }

        // Core 1 has started, so its ROM start-up no longer uses the top 8 KB
        // of the reclaimed RAM (see the heap set-up): hand it to the heap.
        // SAFETY: from here on nothing but the heap uses this memory
        unsafe {
            esp_alloc::HEAP.add_region(esp_alloc::HeapRegion::new(
                RECLAIMED_TOP_START as *mut u8,
                RECLAIMED_TOP_SIZE,
                esp_alloc::MemoryCapability::Internal.into(),
            ));
        }

        info!(
            "Motion task started on core 1 at {}ms interval",
            UPDATE_INTERVAL_SECS * 1000.0
        );
    }

    fn start_indicator(&mut self, motion: MotionObserver, patterns: PatternObserver) {
        #[cfg(feature = "websocket")]
        {
            self.motion = Some(motion.clone());
            self.spawner.must_spawn(ota::confirm_task(motion.clone()));
        }
        indicator::start(&self.spawner, self.indicator.take(), motion, patterns);
    }

    /// Starts the network (`websocket` feature), so the fault shows in the
    /// viewer and apps, and firmware updates still work: a motor without
    /// power must not make the machine unreachable.
    fn start_after_fault(&mut self, remotes: Remotes<OssmMode>) {
        #[cfg(feature = "websocket")]
        if self.radio.is_some() && self.wifi.is_some() {
            self.start_remotes(remotes, &MotionLimits::default());
        }
        #[cfg(not(feature = "websocket"))]
        let _ = remotes;
    }

    fn start_remotes(&mut self, remotes: Remotes<OssmMode>, limits: &MotionLimits) {
        let scope = Scope::new().sends::<PatternInput>().switches_modes();
        let (wifi, bt) = self.radio.take().expect("start_remotes runs once");
        #[cfg(feature = "websocket")]
        let telemetry = match (self.motion.take(), self.wifi.take()) {
            (Some(motion), Some((mode, store, key, code))) => Some(radio::Telemetry {
                remote: remotes.handle(RemoteId::Web, scope),
                motion,
                mode,
                store,
                key,
                code,
                update_interval_secs: UPDATE_INTERVAL_SECS,
            }),
            _ => None,
        };

        radio::start(
            &self.spawner,
            wifi,
            bt,
            remotes.handle(RemoteId::Radr, scope),
            remotes.handle(RemoteId::M5, scope),
            limits,
            #[cfg(feature = "websocket")]
            telemetry,
        );
    }
}
