use embassy_executor::Spawner;
use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, NoopRawMutex};
use embassy_sync::signal::Signal;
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
use ossm::OssmMode;
use ossm::platform::RemoteHandle;
use ossm_m5_remote::RemoteConfig;

use crate::mk_static;

/// What the WiFi telemetry needs besides the radio (`websocket` feature).
#[cfg(feature = "websocket")]
pub struct Telemetry {
    pub remote: RemoteHandle<OssmMode>,
    pub motion: MotionObserver,
    pub mode: ble_remote::provisioning::WifiMode,
    pub store: Option<crate::wifi_store::WifiStore>,
    /// The stored WebSocket access key
    pub key: Option<web_telemetry::AccessKey>,
    /// The stored control code
    pub code: Option<web_telemetry::ControlCode>,
    pub update_interval_secs: f64,
}

pub fn start(
    spawner: &Spawner,
    wifi: WIFI<'static>,
    bt: BT<'static>,
    radr: RemoteHandle<OssmMode>,
    m5: RemoteHandle<OssmMode>,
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

    // Bluetooth only when no WiFi network is configured: WiFi and Bluetooth
    // share the radio, and with Bluetooth on the websocket's mouse targets
    // arrived about twice as unevenly (median 190 ms apart instead of 100),
    // which made mouse control stutter. Without WiFi, Bluetooth is how a remote
    // or Home Assistant sets it up.
    #[cfg(feature = "websocket")]
    let wifi_configured = telemetry
        .as_ref()
        .is_some_and(|t| matches!(t.mode, ble_remote::provisioning::WifiMode::Home { .. }));
    #[cfg(not(feature = "websocket"))]
    let wifi_configured = false;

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
                code: telemetry.code,
            },
            telemetry.motion,
            mk_static!(RemoteHandle<OssmMode>, telemetry.remote),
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
        ossm_m5_remote::start(spawner, manager, sender, receiver, m5, remote_config);
    }
    if option_env!("OSSM_DEBUG_NO_BLE").is_some() {
        log::warn!("DEBUG: Bluetooth not started");
        return;
    }
    if wifi_configured {
        info!("WiFi is configured: Bluetooth stays off unless it is unreachable");
        spawner.must_spawn(bluetooth_when_needed(*spawner, radio, bt, radr));
        return;
    }
    start_bluetooth(spawner, radio, bt, radr);
}

/// Set by the network when the home WiFi is unreachable: Bluetooth is started
/// (once; it then stays on until the next restart).
pub static BLUETOOTH_NEEDED: Signal<CriticalSectionRawMutex, ()> = Signal::new();

#[embassy_executor::task]
async fn bluetooth_when_needed(
    spawner: Spawner,
    radio: &'static esp_radio::Controller<'static>,
    bt: BT<'static>,
    radr: RemoteHandle<OssmMode>,
) {
    BLUETOOTH_NEEDED.wait().await;
    info!("Starting Bluetooth: the home WiFi is unreachable");
    start_bluetooth(&spawner, radio, bt, radr);
}

static BLUETOOTH_ON: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Whether Bluetooth runs (it takes much of the heap next to WiFi).
pub fn bluetooth_on() -> bool {
    BLUETOOTH_ON.load(core::sync::atomic::Ordering::Acquire)
}

fn start_bluetooth(
    spawner: &Spawner,
    radio: &'static esp_radio::Controller<'static>,
    bt: BT<'static>,
    radr: RemoteHandle<OssmMode>,
) {
    let connector =
        BleConnector::new(radio, bt, Default::default()).expect("Could not create BleConnector");
    BLUETOOTH_ON.store(true, core::sync::atomic::Ordering::Release);

    let mac = esp_hal::efuse::Efuse::mac_address();
    #[cfg(not(feature = "websocket"))]
    ble_remote::start(spawner, connector, radr, mac);
    // Remotes can change the WiFi settings over an encrypted link
    #[cfg(feature = "websocket")]
    ble_remote::start_with_provisioning(spawner, connector, radr, mac, &mut RadioRng(Rng::new()));

    // WiFi and Bluetooth share the radio. Prefer WiFi: the websocket
    // controller's heartbeat must get through, remotes only set things up
    // over Bluetooth. (`coex_preference_set` is in Espressif's coexistence
    // library; 0 = ESP_COEX_PREFER_WIFI.)
    unsafe extern "C" {
        fn coex_preference_set(prefer: u32) -> i32;
    }
    // SAFETY: a plain setting of the coexistence library, which is running
    let result = unsafe { coex_preference_set(0) };
    log::info!("Radio coexistence prefers WiFi ({})", result);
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

