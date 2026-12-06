//! WiFi station + network stack for the web telemetry server (`websocket` feature).

use embassy_executor::Spawner;
use embassy_net::{DhcpConfig, Runner, StackResources};
use embassy_time::{Duration, Timer};
use esp_hal::rng::Rng;
use esp_radio::wifi::{
    AuthMethod, ClientConfig, ModeConfig, WifiController, WifiDevice, WifiEvent, WifiStaState,
};
use log::{error, info, warn};
use ossm::motion::MotionObserver;
use pattern_engine::PatternSender;
use web_telemetry::MachineInfo;

use crate::mk_static;

const WIFI_SSID: &str = env!(
    "OSSM_WIFI_SSID",
    "Set OSSM_WIFI_SSID (e.g. in .env) to build with the `websocket` feature"
);
const WIFI_PASSWORD: &str = env!(
    "OSSM_WIFI_PASSWORD",
    "Set OSSM_WIFI_PASSWORD (empty for an open network) to build with the `websocket` feature"
);
/// Sent to the DHCP server. Many routers make it resolvable, e.g. as `ossm.lan`.
const HOSTNAME: &str = "ossm";

/// Sockets for the telemetry server plus one for DHCP.
const SOCKETS: usize = web_telemetry::SOCKETS + 1;

pub fn client_config() -> ModeConfig {
    let auth_method = if WIFI_PASSWORD.is_empty() {
        AuthMethod::None
    } else {
        AuthMethod::Wpa2Personal
    };

    ModeConfig::Client(
        ClientConfig::default()
            .with_ssid(WIFI_SSID.into())
            .with_password(WIFI_PASSWORD.into())
            .with_auth_method(auth_method),
    )
}

/// Bring up the network on the started WiFi station and start the telemetry server.
pub fn start(
    spawner: &Spawner,
    controller: &'static mut WifiController<'static>,
    sta: WifiDevice<'static>,
    motion: MotionObserver,
    patterns: &'static PatternSender,
    info: MachineInfo,
) {
    let mut dhcp = DhcpConfig::default();
    dhcp.hostname = HOSTNAME.try_into().ok();

    let rng = Rng::new();
    let seed = (rng.random() as u64) << 32 | rng.random() as u64;

    let (stack, runner) = embassy_net::new(
        sta,
        embassy_net::Config::dhcpv4(dhcp),
        mk_static!(StackResources<SOCKETS>, StackResources::new()),
        seed,
    );

    spawner.must_spawn(connection_task(controller));
    spawner.must_spawn(net_task(runner));

    web_telemetry::start(spawner, stack, motion, patterns, info);
}

/// Keeps the WiFi connected and reconnects when the connection drops
#[embassy_executor::task]
async fn connection_task(controller: &'static mut WifiController<'static>) {
    loop {
        if matches!(esp_radio::wifi::sta_state(), WifiStaState::Connected) {
            controller.wait_for_event(WifiEvent::StaDisconnected).await;
            warn!("WiFi disconnected");
            Timer::after(Duration::from_millis(2000)).await;
        }

        info!("Connecting to WiFi '{}'", WIFI_SSID);
        match controller.connect_async().await {
            Ok(()) => info!("WiFi connected"),
            Err(err) => {
                error!("Failed to connect to WiFi: {:?}", err);
                Timer::after(Duration::from_millis(5000)).await;
            }
        }
    }
}

#[embassy_executor::task]
async fn net_task(mut runner: Runner<'static, WifiDevice<'static>>) {
    runner.run().await
}
