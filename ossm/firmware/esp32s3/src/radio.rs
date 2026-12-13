use embassy_executor::Spawner;
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::mutex::Mutex;
use esp_hal::peripherals::{BT, WIFI};
use esp_radio::ble::controller::BleConnector;
use esp_radio::esp_now::{EspNowManager, EspNowSender};
use log::info;
#[cfg(feature = "websocket")]
use esp_hal::rng::Rng;
use ossm::motion::MotionLimits;
#[cfg(feature = "websocket")]
use ossm::motion::MotionObserver;
use ossm_m5_remote::RemoteConfig;
use pattern_engine::PatternSender;

use crate::mk_static;

/// What the WiFi telemetry needs besides the radio (`websocket` feature).
#[cfg(feature = "websocket")]
pub struct Telemetry {
    pub motion: MotionObserver,
    pub mode: ble_remote::provisioning::WifiMode,
    pub store: Option<crate::wifi_store::WifiStore>,
    /// The stored WebSocket access key
    pub key: Option<web_telemetry::AccessKey>,
    pub update_interval_secs: f64,
}

pub fn start(
    spawner: &Spawner,
    wifi: WIFI<'static>,
    bt: BT<'static>,
    patterns: &'static PatternSender,
    limits: &MotionLimits,
    #[cfg(feature = "websocket")] telemetry: Option<Telemetry>,
) {
    let radio = &*mk_static!(
        esp_radio::Controller<'static>,
        esp_radio::init().expect("Failed to initialize radio controller")
    );

    let (wifi_controller, interfaces) =
        esp_radio::wifi::new(radio, wifi, Default::default()).unwrap();

    let wifi_controller = mk_static!(esp_radio::wifi::WifiController<'static>, wifi_controller);

    // Station mode. With the `websocket` feature it may join a WiFi network
    // later; ESP-NOW keeps working, but on the channel of that network.
    wifi_controller
        .set_mode(esp_radio::wifi::WifiMode::Sta)
        .unwrap();
    wifi_controller.start().unwrap();

    let esp_now = interfaces.esp_now;
    info!("ESP-NOW version {}", esp_now.version().unwrap());

    let (manager, sender, receiver) = esp_now.split();
    let manager = mk_static!(EspNowManager<'static>, manager);
    let sender = mk_static!(
        Mutex::<NoopRawMutex, EspNowSender<'static>>,
        Mutex::<NoopRawMutex, _>::new(sender)
    );

    #[cfg(feature = "websocket")]
    match telemetry {
        Some(telemetry) => crate::network::start(
            spawner,
            crate::network::Network {
                controller: wifi_controller,
                sta: interfaces.sta,
                esp_now: manager,
                mode: telemetry.mode,
                store: telemetry.store,
                key: telemetry.key,
            },
            telemetry.motion,
            patterns,
            web_telemetry::MachineInfo::new(limits, telemetry.update_interval_secs),
        ),
        None => log::error!("No motion observer, web telemetry not started"),
    }

    let remote_config = RemoteConfig {
        max_velocity_mm_s: limits.max_velocity_mm_s,
        max_travel_mm: limits.max_position_mm - limits.min_position_mm,
    };

    // DEBUG: build-time switches to find what corrupts memory while scanning
    if option_env!("OSSM_DEBUG_NO_ESPNOW").is_some() {
        log::warn!("DEBUG: ESP-NOW remote not started");
    } else {
        ossm_m5_remote::start(spawner, manager, sender, receiver, patterns, remote_config);
    }
    if option_env!("OSSM_DEBUG_NO_BLE").is_some() {
        log::warn!("DEBUG: Bluetooth not started");
        return;
    }

    let connector =
        BleConnector::new(radio, bt, Default::default()).expect("Could not create BleConnector");

    #[cfg(not(feature = "websocket"))]
    ble_remote::start(spawner, connector, patterns);
    // Remotes can change the WiFi settings over an encrypted link
    #[cfg(feature = "websocket")]
    ble_remote::start_with_provisioning(spawner, connector, patterns, &mut RadioRng(Rng::new()));
}

/// The hardware RNG. It is a true random number generator while the radio is
/// on (ESP32-S3 TRM, "Random Number Generator"), which it is here, so it is
/// suitable for the BLE pairing keys.
#[cfg(feature = "websocket")]
struct RadioRng(Rng);

#[cfg(feature = "websocket")]
impl rand_core::RngCore for RadioRng {
    fn next_u32(&mut self) -> u32 {
        self.0.random()
    }

    fn next_u64(&mut self) -> u64 {
        (self.0.random() as u64) << 32 | self.0.random() as u64
    }

    fn fill_bytes(&mut self, dest: &mut [u8]) {
        self.0.read(dest)
    }

    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), rand_core::Error> {
        self.fill_bytes(dest);
        Ok(())
    }
}

#[cfg(feature = "websocket")]
impl rand_core::CryptoRng for RadioRng {}
