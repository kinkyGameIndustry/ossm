use embassy_time::Delay;
use esp_hal::gpio::AnyPin;
use esp_hal::peripherals::UART1;
use esp_hal::uart::{Config as UartConfig, Uart};
use m57aim_motor::{
    provision, Modbus, Motor57AIM, Motor57AIMConfig, DEFAULT_DEVICE_ADDR, TARGET_BAUD_RATE,
};
use ossm::fault::Fault;
use rs485_board::Rs485ModbusTransport;

use crate::uart::NonBlockingUart;

pub struct Config {
    pub uart1: UART1<'static>,
    pub uart_tx: AnyPin<'static>,
    pub uart_rx: AnyPin<'static>,
    pub rs485_de: AnyPin<'static>,
}

/// Waits by busy-looping instead of with an embassy timer.
///
/// While it waits for a reply, the RS485 transport polls the UART every
/// 20 µs. With a timer for each poll, the motion task on core 1 scheduled
/// thousands of timer wakeups per second, and after 15 to 25 minutes of
/// playing a wakeup got lost: the motion task stopped for good while core 0
/// kept running. Core 1 only runs the motion task, so busy-waiting there
/// takes time from nothing else.
#[derive(Clone, Copy, Default)]
pub struct BusyDelay;

impl embedded_hal_async::delay::DelayNs for BusyDelay {
    async fn delay_ns(&mut self, ns: u32) {
        esp_hal::delay::Delay::new().delay_nanos(ns);
    }
}

pub type Transport = Rs485ModbusTransport<NonBlockingUart<'static>, BusyDelay>;
pub type Motor = Motor57AIM<Modbus<Transport>, Delay>;

pub async fn build(config: Config) -> Result<Motor, Fault> {
    let uart_config = UartConfig::default().with_baudrate(TARGET_BAUD_RATE.as_int());
    let uart = Uart::new(config.uart1, uart_config)
        .map_err(|_| Fault::BoardSetup)?
        .with_tx(config.uart_tx)
        .with_rx(config.uart_rx);

    // Safety: `enable_uart1_rs485` requires UART1 to be initialised; `Uart::new`
    // above satisfies that, and we own `config.uart1` so no other code is
    // touching UART1 registers concurrently.
    unsafe { crate::rs485::enable_uart1_rs485(config.rs485_de) };

    let transport = Rs485ModbusTransport::new(NonBlockingUart(uart), BusyDelay)
        .with_baudrate(TARGET_BAUD_RATE.as_int());
    provision(
        transport,
        DEFAULT_DEVICE_ADDR,
        Motor57AIMConfig::default(),
        Delay,
    )
    .await
}
