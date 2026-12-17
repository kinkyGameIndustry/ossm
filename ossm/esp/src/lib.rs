#![no_std]

pub mod board;
pub mod motor;
pub mod uart;

use esp_hal::clock::{Clocks, CpuClock};

/// The esp-hal configuration every OSSM board starts with: the CPU at its
/// maximum clock (240 MHz on the ESP32-S3; esp-hal defaults to 80 MHz).
/// Peripherals keep their own 80 MHz clock, so RMT, UART and timer timing
/// does not change.
pub fn hal_config() -> esp_hal::Config {
    esp_hal::Config::default().with_cpu_clock(CpuClock::max())
}

/// Log the clocks the chip is running at.
pub fn log_clocks() {
    let clocks = Clocks::get();
    log::info!(
        "CPU clock {} MHz, peripheral clock {} MHz",
        clocks.cpu_clock.as_mhz(),
        clocks.apb_clock.as_mhz()
    );
}

#[cfg(any(feature = "indicator-ws2812b", feature = "indicator-led"))]
pub mod indicator;

#[cfg(feature = "motor-rs485")]
pub mod rs485;
