//! Exercise the real RTU framing and delays with a deterministic 3 ms exchange.
use core::{
    convert::Infallible,
    pin::pin,
    task::{Context, Waker},
};
use embassy_time::{Duration, Instant, MockDriver};
use embedded_hal_async::delay::DelayNs;
use embedded_io::{ErrorType, Write};
use ossm_core::{ModbusTransport, ReadNonBlocking, Rs485ModbusTransport, UartReconfigure};

struct Clock;
impl DelayNs for Clock {
    async fn delay_ns(&mut self, ns: u32) {
        MockDriver::get().advance(Duration::from_micros(u64::from(ns).div_ceil(1000)));
    }
}

#[derive(Default)]
struct Uart {
    response: Vec<u8>,
    sent: Vec<u64>,
}

impl ErrorType for &mut Uart {
    type Error = Infallible;
}

impl Write for &mut Uart {
    fn write(&mut self, request: &[u8]) -> Result<usize, Self::Error> {
        self.sent.push(Instant::now().as_micros());
        MockDriver::get().advance(Duration::from_micros(3000));
        self.response = match request[1] {
            3 => vec![1, 3, 4, 0x12, 0x34, 0x56, 0x78],
            0x7b => request[..6].to_vec(),
            _ => panic!("unexpected request"),
        };
        let crc = crc::Crc::<u16>::new(&crc::CRC_16_MODBUS).checksum(&self.response);
        self.response.extend_from_slice(&crc.to_le_bytes());
        Ok(request.len())
    }
    fn flush(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}

impl ReadNonBlocking for &mut Uart {
    fn read_nb(&mut self, bytes: &mut [u8]) -> Result<usize, Self::Error> {
        let n = bytes.len().min(self.response.len());
        bytes[..n].copy_from_slice(&self.response[..n]);
        self.response.drain(..n);
        Ok(n)
    }
}

impl UartReconfigure for &mut Uart {
    type Error = Infallible;
    async fn reconfigure_baud(&mut self, _: u32) -> Result<(), Self::Error> {
        Ok(())
    }
}

#[test]
fn feedback_pairs_overlap_the_gap_with_planning_and_idle_time() {
    let mut uart = Uart::default();
    let mut cx = Context::from_waker(Waker::noop());
    let mut bus = Rs485ModbusTransport::new(&mut uart, Clock).with_baudrate(115_200);
    let request = [1, 0x7b, 0, 0, 0, 1];
    let mut reply = [0; 8];
    let run = async {
        for tick in 0..100 {
            let pair = bus.read_feedback_pair(1, 0x16).await.unwrap();
            assert_eq!(pair.as_slice(), &[0x1234, 0x5678]);
            Clock.delay_us(400).await;
            bus.raw_transaction(&request, &mut reply).await.unwrap();
            assert_eq!(Instant::now().as_micros(), tick * 10_000 + 7750);
            Clock.delay_us(2250).await;
        }
        // Regular reads, unpaired commands and fallback baud retain 2 ms.
        bus.read_holding(1, 0x16, 2).await.unwrap();
        bus.raw_transaction(&request, &mut reply).await.unwrap();
        bus.reconfigure_baud(19_200).await.unwrap();
        bus.read_feedback_pair(1, 0x16).await.unwrap();
        bus.raw_transaction(&request, &mut reply).await.unwrap();
    };
    assert!(pin!(run).as_mut().poll(&mut cx).is_ready());
    for (tick, pair) in uart.sent[..200].chunks_exact(2).enumerate() {
        let t = tick as u64 * 10_000;
        assert_eq!(pair, &[t, t + 4750]);
    }
    assert_eq!(
        &uart.sent[200..],
        &[1_000_000, 1_005_000, 1_010_000, 1_015_000]
    );
}
