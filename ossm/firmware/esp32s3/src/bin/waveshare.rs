#![no_std]
#![no_main]

use {esp_backtrace as _, esp_println as _};
use ossm::{Ossm, OssmMode, SupervisorCell, patterns};

// The project name is the board, so updates over WiFi can check they fit it
esp_bootloader_esp_idf::esp_app_desc!(
    env!("CARGO_PKG_VERSION"),
    env!("CARGO_BIN_NAME"),
    esp_bootloader_esp_idf::BUILD_TIME,
    esp_bootloader_esp_idf::BUILD_DATE,
    esp_bootloader_esp_idf::ESP_IDF_COMPATIBLE_VERSION,
    esp_bootloader_esp_idf::MMU_PAGE_SIZE,
    0,
    u16::MAX
);

static SUPERVISOR: SupervisorCell<OssmMode> = SupervisorCell::new();

#[esp_rtos::main]
async fn main(spawner: embassy_executor::Spawner) {
    let p = esp_hal::init(esp_hal::Config::default());

    let config = esp32s3::Config {
        variant: env!("CARGO_BIN_NAME"),
        indicator: Some(ossm_esp::indicator::led::Config {
            // Use the CAN TX LED
            pin: p.GPIO15.into(),
            on: esp_hal::gpio::Level::Low,
        }),
        motor: esp32s3::MotorConfig {
            uart1: p.UART1,
            uart_tx: p.GPIO17.into(),
            uart_rx: p.GPIO18.into(),
            rs485_de: p.GPIO21.into(),
        },
        wifi: p.WIFI,
        bt: p.BT,
        timg0: p.TIMG0,
        sw_int: p.SW_INTERRUPT,
        cpu_ctrl: p.CPU_CTRL,
        lpwr: p.LPWR,
        #[cfg(feature = "websocket")]
        flash: p.FLASH,
    };

    // Start in pattern mode, matching how the firmware behaved before modes.
    Ossm::new(esp32s3::Esp32s3::new(spawner, config))
        .mode(OssmMode::Patterns, patterns)
        .start_in(OssmMode::Patterns)
        .run(&SUPERVISOR)
        .await
}
