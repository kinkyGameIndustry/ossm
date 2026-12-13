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
mod indicator;
mod motor;
#[cfg(feature = "websocket")]
mod network;
mod radio;
#[cfg(feature = "websocket")]
mod wifi_store;

pub use indicator::Config as IndicatorConfig;
pub use motor::Config as MotorConfig;

use core::sync::atomic::{AtomicU8, AtomicU32, AtomicUsize, Ordering};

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
use ossm::platform::{Fault, Hardware, Platform};
use pattern_engine::{PatternObserver, PatternSender};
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
// Core 1's idle loop plans manual moves (Ruckig) and the motion loop's
// interrupt executor, which may plan too, preempts it on the same stack
static APP_CORE_STACK: StaticCell<Stack<65536>> = StaticCell::new();

/// Core 1's stack is filled with this before it starts, so the diagnostics can
/// tell how deep it was ever used (see [`core_1_stack_unused`]).
const STACK_PAINT: u32 = 0x5AA5_C33C;
static CORE_1_STACK: AtomicUsize = AtomicUsize::new(0);
static CORE_1_STACK_WORDS: AtomicUsize = AtomicUsize::new(0);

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
    // esp-hal hands core 1 its start closure (the motion controller included,
    // a few KB) at the very bottom, and keeps a guard word there: skip that
    let start = (0..words / 2).find(|&i| word(i) == STACK_PAINT)?;
    // The stack grows down: untouched words remain at its bottom
    let mut untouched = 0;
    while start + untouched < words && word(start + untouched) == STACK_PAINT {
        untouched += 1;
    }
    Some((untouched * 4, words * 4))
}
static MOTION_READY: Signal<CriticalSectionRawMutex, bool> = Signal::new();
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
async fn motion_task(mut controller: MotionController<'static, board::Board>) {
    let interval_us = (UPDATE_INTERVAL_SECS * 1_000_000.0) as u64;
    let mut ticker = Ticker::every(Duration::from_micros(interval_us));

    loop {
        MOTION_STAGE.store(MotionStage::Updating as u8, Ordering::Relaxed);
        if let Err(e) = controller.update().await {
            log::error!("Motion controller fault: {:?}", e);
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

impl Platform for Esp32s3 {
    type Board = board::Board;

    async fn init(&mut self) -> Result<Hardware<board::Board>, Fault> {
        let config = self.config.take().expect("init runs once");

        ossm::platform::logging::init(log::LevelFilter::Info, |line| {
            esp_println::println!("{}", line);
        });

        ossm::platform::build_info!();

        // Most of the heap lives in the RAM the ROM bootloader used, which is
        // free once the app runs. That leaves room for a main stack that the
        // WiFi and Bluetooth interrupts share: at 23 KB it overflowed into the
        // WiFi supplicant's state while joining a network.
        esp_alloc::heap_allocator!(#[unsafe(link_section = ".dram2_uninit")] size: 72 * 1024);
        esp_alloc::heap_allocator!(size: 48 * 1024);

        let timg0 = TimerGroup::new(config.timg0);
        esp_rtos::start(timg0.timer0);

        let last = diagnostics::last_reset();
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
            let mut store = wifi_store::WifiStore::new(config.flash);
            let mode = network::initial_mode(store.as_mut());
            let key = store.as_mut().and_then(|store| store.load_key());
            self.wifi = Some((mode, store, key));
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

        let second_core = move || {
            let executor = InterruptExecutor::new(sw_int.software_interrupt2);
            let executor = EXECUTOR_CORE_1.init(executor);
            let spawner = executor.start(Priority::Priority2);

            spawner.spawn(motion_task(controller)).unwrap();

            MOTION_READY.signal(true);

            // The rest of core 1's time plans manual moves for the motion
            // loop, which preempts this loop for every tick
            ossm::background::enable();
            loop {
                ossm::background::run_pending();
            }
        };

        esp_rtos::start_second_core(
            cpu_ctrl,
            sw_int.software_interrupt0,
            sw_int.software_interrupt1,
            app_core_stack,
            second_core,
        );

        MOTION_READY.wait().await;

        info!(
            "Motion task started on core 1 at {}ms interval",
            UPDATE_INTERVAL_SECS * 1000.0
        );
    }

    fn start_indicator(&mut self, motion: MotionObserver, patterns: PatternObserver) {
        #[cfg(feature = "websocket")]
        {
            self.motion = Some(motion.clone());
        }
        indicator::start(&self.spawner, self.indicator.take(), motion, patterns);
    }

    fn start_remotes(&mut self, patterns: &'static PatternSender, limits: &MotionLimits) {
        let (wifi, bt) = self.radio.take().expect("start_remotes runs once");
        #[cfg(feature = "websocket")]
        let telemetry = match (self.motion.take(), self.wifi.take()) {
            (Some(motion), Some((mode, store, key))) => Some(radio::Telemetry {
                motion,
                mode,
                store,
                key,
                update_interval_secs: UPDATE_INTERVAL_SECS,
            }),
            _ => None,
        };

        radio::start(
            &self.spawner,
            wifi,
            bt,
            patterns,
            limits,
            #[cfg(feature = "websocket")]
            telemetry,
        );
    }
}
