//! WiFi station + network stack for the web telemetry server (`websocket` feature).
//!
//! The WiFi mode comes from, in order:
//! 1. what a remote sent over BLE (stored in flash, see `wifi_store`)
//! 2. `OSSM_WIFI_SSID` / `OSSM_WIFI_PASSWORD` at build time
//! 3. otherwise direct: no WiFi, ESP-NOW on the default channel
//!
//! Remotes may change it for [`PROVISIONING_WINDOW`] after boot, while the
//! machine is not moving.

use core::fmt::Write as _;
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use ble_remote::provisioning::{self, WifiMode};
use embassy_executor::Spawner;
use embassy_futures::select::{Either, select};
use embassy_net::{DhcpConfig, Runner, Stack, StackResources};
use embassy_time::{Duration, Instant, TimeoutError, Timer, with_timeout};
use esp_hal::rng::{Rng, Trng};
use esp_radio::esp_now::EspNowManager;
use esp_radio::wifi::event::{EventExt, StaDisconnected};
use esp_radio::wifi::{
    AuthMethod, ClientConfig, ModeConfig, PowerSaveMode, ScanConfig, WifiController, WifiDevice,
    WifiEvent, WifiStaState,
};
use heapless::String;
use log::{error, info, warn};
use ossm::motion::{MotionObserver, MotionPhase};
use ossm::OssmMode;
use ossm::platform::RemoteHandle;
use web_telemetry::{AccessKey, MachineInfo, Security};

use crate::mk_static;
use crate::wifi_store::WifiStore;

/// How long after boot remotes may change the WiFi settings.
const PROVISIONING_WINDOW: Duration = Duration::from_secs(120);
/// Sent to the DHCP server and answered over mDNS: the viewer is at
/// `http://ossm.local/`.
const HOSTNAME: &str = "ossm";
/// The channel ESP-NOW uses without WiFi, and the M5 remote's default.
const DIRECT_CHANNEL: u8 = 1;
/// How long to try joining the home WiFi before falling back to direct mode.
/// Trying keeps the radio hopping channels, which interrupts ESP-NOW.
const HOME_WIFI_TIMEOUT: Duration = Duration::from_secs(30);
/// How often an unreachable home WiFi is tried again
const HOME_RETRY_INTERVAL: Duration = Duration::from_secs(120);
/// How long one connection attempt may take.
const CONNECT_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(15);
/// How long the scan for the home WiFi may take.
const SCAN_TIMEOUT: Duration = Duration::from_secs(10);

/// Sockets for the telemetry server plus one for DHCP.
const SOCKETS: usize = web_telemetry::SOCKETS + 1;

/// What the connection task is doing: one of the `MODE_*` values.
static MODE: AtomicU8 = AtomicU8::new(MODE_DIRECT);
const MODE_DIRECT: u8 = 0;
/// Joining or connected to the home WiFi.
const MODE_HOME: u8 = 1;
/// The home WiFi was not reachable: direct until the next restart.
const MODE_UNAVAILABLE: u8 = 2;

/// Whether remotes may change the WiFi settings right now.
static SETUP_OPEN: AtomicBool = AtomicBool::new(false);

/// The home WiFi settings came from a remote (Improv or the OSSM service)
/// this run: once on that network, restart without Bluetooth, see
/// [`restart_after_setup_task`].
static REMOTE_SETUP: AtomicBool = AtomicBool::new(false);
/// WiFi settings from a remote wait to be stored (not while moving).
static SETTINGS_UNSAVED: AtomicBool = AtomicBool::new(false);
static RESTART_AFTER_SETUP: embassy_sync::signal::Signal<
    embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex,
    (),
> = embassy_sync::signal::Signal::new();
/// Time for the remote to get the result (the page's address) first
const RESTART_DELAY: Duration = Duration::from_secs(5);

fn home_mode() -> bool {
    MODE.load(Ordering::Acquire) == MODE_HOME
}

/// The mode to start in.
pub fn initial_mode(store: Option<&mut WifiStore>) -> WifiMode {
    if let Some(mode) = store.and_then(|store| store.load()) {
        info!("Using the WiFi settings from a remote");
        return mode;
    }

    match (option_env!("OSSM_WIFI_SSID"), option_env!("OSSM_WIFI_PASSWORD")) {
        (Some(ssid), password) if !ssid.is_empty() => {
            let mut home_ssid = String::new();
            let mut home_password = String::new();
            if home_ssid.push_str(ssid).is_err()
                || home_password.push_str(password.unwrap_or("")).is_err()
            {
                error!("OSSM_WIFI_SSID or OSSM_WIFI_PASSWORD is too long");
                return WifiMode::Direct;
            }
            WifiMode::Home {
                ssid: home_ssid,
                password: home_password,
            }
        }
        _ => WifiMode::Direct,
    }
}

fn client_config(ssid: &str, password: &str) -> ModeConfig {
    let auth_method = if password.is_empty() {
        AuthMethod::None
    } else {
        AuthMethod::Wpa2Personal
    };

    ModeConfig::Client(
        ClientConfig::default()
            .with_ssid(ssid.into())
            .with_password(password.into())
            .with_auth_method(auth_method),
    )
}

pub struct Network {
    pub controller: &'static mut WifiController<'static>,
    pub sta: WifiDevice<'static>,
    pub esp_now: &'static EspNowManager<'static>,
    pub mode: WifiMode,
    pub store: Option<WifiStore>,
    /// The stored WebSocket access key
    pub key: Option<web_telemetry::AccessKey>,
    /// The stored control code
    pub code: Option<web_telemetry::ControlCode>,
}

/// Bring up the network on the started WiFi and start the telemetry server.
pub fn start(
    spawner: &Spawner,
    network: Network,
    motion: MotionObserver,
    remote: &'static RemoteHandle<OssmMode>,
    info: MachineInfo,
) {
    let mut dhcp = DhcpConfig::default();
    dhcp.hostname = HOSTNAME.try_into().ok();

    let rng = Rng::new();
    let seed = (rng.random() as u64) << 32 | rng.random() as u64;

    let (stack, runner) = embassy_net::new(
        network.sta,
        embassy_net::Config::dhcpv4(dhcp),
        mk_static!(StackResources<SOCKETS>, StackResources::new()),
        seed,
    );

    let mut store = network.store;
    let key = access_key(network.key, store.as_mut(), &motion);
    let code = control_code(network.code, store.as_mut(), &motion, &rng);
    // For changing the code later (the store only knows where it writes)
    critical_section::with(|cs| CODE_STORE.borrow(cs).set(store));
    let store = mk_static!(Option<WifiStore>, store);

    spawner.must_spawn(connection_task(
        network.controller,
        network.esp_now,
        network.mode,
        motion.clone(),
        store,
    ));
    spawner.must_spawn(net_task(runner));
    spawner.must_spawn(status_task(stack));
    spawner.must_spawn(restart_after_setup_task(motion.clone()));
    spawner.must_spawn(provisioning_window_task(motion.clone()));
    #[cfg(feature = "indicator-ws2812b")]
    spawner.must_spawn(led_hints_task(stack));

    // Paired remotes read it over BLE (e.g. as a QR code)
    if let Ok(text) = core::str::from_utf8(&code) {
        provisioning::set_control_code(text);
    }
    let key_text = web_telemetry::secure::encode_key(&key);
    provisioning::set_access_key(&key_text);
    // Whoever reads the serial log has the machine at hand anyway
    info!("WebSocket access key: {}", key_text.as_str());
    if let Ok(text) = core::str::from_utf8(&code) {
        info!("Control code: {}", text);
    }

    let security = Security {
        key,
        control_code: Some(code),
        random: fill_random,
        change_code: if fixed_control_code().is_some() { None } else { Some(change_code) },
    };
    web_telemetry::start(spawner, stack, motion, remote, info, HOSTNAME, security);
}

/// The WebSocket access key: `OSSM_WS_KEY` from the build, else the stored
/// one, else a new random key that is stored for the next starts.
fn access_key(
    stored: Option<AccessKey>,
    store: Option<&mut WifiStore>,
    motion: &MotionObserver,
) -> AccessKey {
    if let Some(text) = option_env!("OSSM_WS_KEY").filter(|text| !text.is_empty()) {
        match web_telemetry::secure::decode_key(text) {
            Some(key) => return key,
            None => error!("OSSM_WS_KEY is not 32 bytes in base64url, ignoring it"),
        }
    }
    if let Some(key) = stored {
        return key;
    }

    let mut key = [0u8; 32];
    match Trng::try_new() {
        Ok(trng) => trng.read(&mut key),
        Err(_) => {
            // Not expected: the radio is running, which feeds the generator
            warn!("No true random source, the access key is only kept until restart");
            Rng::new().read(&mut key);
            return key;
        }
    }
    match store {
        // Writing parks the motion core, see `WifiStore::save`
        Some(store) if !is_moving(motion) => {
            store.save_key(&key);
        }
        _ => warn!("Could not store the new access key, a new one is made at the next start"),
    }
    key
}

/// Cryptographically secure random bytes for the WebSocket handshake
fn fill_random(buf: &mut [u8]) {
    match Trng::try_new() {
        Ok(trng) => trng.read(buf),
        Err(_) => Rng::new().read(buf),
    }
}

/// Applies the WiFi mode, keeps the WiFi connected and switches modes when a
/// remote sends new settings.
#[embassy_executor::task]
async fn connection_task(
    controller: &'static mut WifiController<'static>,
    esp_now: &'static EspNowManager<'static>,
    mut mode: WifiMode,
    motion: MotionObserver,
    store: &'static mut Option<WifiStore>,
) {
    let mut unsaved: Option<WifiMode> = None;
    log_disconnect_reasons();
    // The driver's default modem sleep only wakes at the router's beacons
    // (about every 100 ms): replies, and with them the live telemetry, then
    // arrive in bursts.
    if let Err(err) = controller.set_power_saving(PowerSaveMode::None) {
        warn!("Could not turn off WiFi power saving: {:?}", err);
    }

    loop {
        let next = match &mode {
            WifiMode::Direct => {
                MODE.store(MODE_DIRECT, Ordering::Release);
                provisioning::set_status("direct");
                info!("WiFi: direct mode, ESP-NOW on channel {}", DIRECT_CHANNEL);
                wait_for_new_mode(&mode, &mut unsaved, store, &motion).await
            }
            WifiMode::Home { ssid, password } => {
                MODE.store(MODE_HOME, Ordering::Release);
                provisioning::set_status("home:connecting");
                if let Err(err) = controller.set_config(&client_config(ssid, password)) {
                    error!("Invalid WiFi configuration: {:?}", err);
                }
                match select(
                    stay_connected(controller, ssid),
                    wait_for_new_mode(&mode, &mut unsaved, store, &motion),
                )
                .await
                {
                    // The home WiFi is not reachable: work directly (the stored
                    // mode stays home WiFi), with Bluetooth on so a remote or
                    // Home Assistant can set up another network, and try the
                    // home WiFi again now and then
                    Either::First(()) => {
                        let _ = controller.disconnect_async().await;
                        warn!(
                            "WiFi '{}' not reachable: direct mode and Bluetooth, trying it again every {}s",
                            ssid,
                            HOME_RETRY_INTERVAL.as_secs()
                        );
                        MODE.store(MODE_UNAVAILABLE, Ordering::Release);
                        provisioning::set_status("home:unavailable");
                        if let Err(err) = esp_now.set_channel(DIRECT_CHANNEL) {
                            warn!("Could not set the ESP-NOW channel: {:?}", err);
                        }
                        crate::radio::BLUETOOTH_NEEDED.signal(());
                        match select(
                            wait_for_new_mode(&mode, &mut unsaved, store, &motion),
                            retry_home(controller, ssid, esp_now, &motion),
                        )
                        .await
                        {
                            Either::First(next) => {
                                // A retry may still be connecting in the driver:
                                // stop it, or it could move ESP-NOW to the
                                // router's channel after all
                                let _ = controller.disconnect();
                                next
                            }
                            // Reachable again: carry on with the home WiFi
                            Either::Second(()) => mode.clone(),
                        }
                    }
                    Either::Second(next) => {
                        let _ = controller.disconnect_async().await;
                        next
                    }
                }
            }
        };

        if next == WifiMode::Direct {
            // Back to the channel the remote uses without WiFi
            if let Err(err) = esp_now.set_channel(DIRECT_CHANNEL) {
                warn!("Could not set the ESP-NOW channel: {:?}", err);
            }
        }
        mode = next;
    }
}

/// While the home WiFi is unreachable: tries it again every
/// [`HOME_RETRY_INTERVAL`] while the machine stands still (joining moves
/// ESP-NOW to the network's channel). Returns once connected.
async fn retry_home(
    controller: &mut WifiController<'static>,
    ssid: &str,
    esp_now: &EspNowManager<'static>,
    motion: &MotionObserver,
) {
    loop {
        Timer::after(HOME_RETRY_INTERVAL).await;
        if is_moving(motion) {
            continue;
        }
        info!("Trying WiFi '{}' again", ssid);
        match with_timeout(CONNECT_ATTEMPT_TIMEOUT, controller.connect_async()).await {
            Ok(Ok(())) => {
                info!("WiFi '{}' reachable again", ssid);
                return;
            }
            _ => {
                // Also stops an attempt the driver is still making
                let _ = controller.disconnect();
                let _ = controller.disconnect_async().await;
                if let Err(err) = esp_now.set_channel(DIRECT_CHANNEL) {
                    warn!("Could not set the ESP-NOW channel: {:?}", err);
                }
            }
        }
    }
}

/// Waits for settings from a remote that differ from `current`. Meanwhile
/// stores settings that could not be stored yet, once the machine stands still.
async fn wait_for_new_mode(
    current: &WifiMode,
    unsaved: &mut Option<WifiMode>,
    store: &mut Option<WifiStore>,
    motion: &MotionObserver,
) -> WifiMode {
    loop {
        if let Some(pending) = unsaved.take() {
            if is_moving(motion) {
                *unsaved = Some(pending);
            } else if let Some(store) = store.as_mut() {
                // Retried on the next round if it fails
                if !store.save(&pending) {
                    *unsaved = Some(pending);
                }
            }
        }
        SETTINGS_UNSAVED.store(unsaved.is_some(), Ordering::Release);

        let request = if unsaved.is_some() {
            // Check again soon whether it can be stored
            match select(provisioning::REQUEST.wait(), Timer::after_millis(500)).await {
                Either::First(request) => request,
                Either::Second(()) => continue,
            }
        } else {
            provisioning::REQUEST.wait().await
        };

        // The same network again while it is unreachable (e.g. Improv after
        // the router came back): try it now instead of at the next retry
        let retry = &request == current && MODE.load(Ordering::Acquire) == MODE_UNAVAILABLE;
        if &request != current || retry {
            let home = matches!(request, WifiMode::Home { .. });
            if home {
                // At once, so Improv does not take the old network's
                // address for the new one's
                provisioning::start_attempt();
            }
            REMOTE_SETUP.store(home, Ordering::Release);
            if !retry {
                *unsaved = Some(request.clone());
                SETTINGS_UNSAVED.store(true, Ordering::Release);
            }
            return request;
        }
    }
}

/// Keeps the WiFi connected. Returns when it could not (re)connect within
/// [`HOME_WIFI_TIMEOUT`]: at the start, or after the connection was lost (a
/// router that restarts is usually back within that time).
async fn stay_connected(controller: &mut WifiController<'static>, ssid: &str) {
    let mut give_up_at = Instant::now() + HOME_WIFI_TIMEOUT;

    log_access_points(controller, ssid).await;

    loop {
        if Instant::now() >= give_up_at {
            return;
        }

        if matches!(esp_radio::wifi::sta_state(), WifiStaState::Connected) {
            controller.wait_for_event(WifiEvent::StaDisconnected).await;
            warn!("WiFi disconnected");
            provisioning::set_status("home:connecting");
            give_up_at = Instant::now() + HOME_WIFI_TIMEOUT;
            Timer::after(Duration::from_millis(2000)).await;
        }

        info!("Connecting to WiFi '{}'", ssid);
        // `connect_async` waits for a connected or disconnected event, which
        // never comes if the driver rejects the attempt: limit the wait so the
        // fallback to direct mode still happens.
        match with_timeout(CONNECT_ATTEMPT_TIMEOUT, controller.connect_async()).await {
            Ok(Ok(())) => {
                info!("WiFi connected");
            }
            Ok(Err(err)) => {
                error!("Failed to connect to WiFi: {:?}", err);
                Timer::after(Duration::from_millis(5000)).await;
            }
            Err(TimeoutError) => {
                error!(
                    "No answer from the WiFi driver within {}s, trying again",
                    CONNECT_ATTEMPT_TIMEOUT.as_secs()
                );
                let _ = controller.disconnect();
                Timer::after(Duration::from_millis(1000)).await;
            }
        }
    }
}

/// Logs the access points with this SSID, so a log shows whether the network
/// is in range and which channel and security it uses.
async fn log_access_points(controller: &mut WifiController<'static>, ssid: &str) {
    let config = ScanConfig::default().with_ssid(ssid);
    match with_timeout(SCAN_TIMEOUT, controller.scan_with_config_async(config)).await {
        Ok(Ok(found)) if found.is_empty() => warn!(
            "WiFi '{}' not found (it must be a 2.4 GHz network in range)",
            ssid
        ),
        Ok(Ok(found)) => {
            for ap in found.iter() {
                info!(
                    "Found WiFi '{}' on channel {}, signal {} dBm, security {:?}",
                    ap.ssid, ap.channel, ap.signal_strength, ap.auth_method
                );
            }
        }
        Ok(Err(err)) => warn!("WiFi scan failed: {:?}", err),
        Err(TimeoutError) => warn!("WiFi scan did not finish"),
    }
}

/// Logs why the station lost or could not make a connection (ESP-IDF
/// `wifi_err_reason_t`, e.g. 15 = wrong password, 201 = network not found).
fn log_disconnect_reasons() {
    StaDisconnected::update_handler(|event| {
        warn!("WiFi disconnect reason {}", event.reason());
    });
}

fn is_moving(motion: &MotionObserver) -> bool {
    matches!(
        motion.state().phase,
        MotionPhase::Moving | MotionPhase::Stopping
    )
}

/// Remotes may change the WiFi settings shortly after boot, and whenever
/// there is no working home WiFi (none set up, or unreachable), while the
/// machine is not moving (switching modes moves ESP-NOW to another channel).
#[embassy_executor::task]
async fn provisioning_window_task(motion: MotionObserver) {
    let boot_window_end = Instant::now() + PROVISIONING_WINDOW;
    info!(
        "Remotes can change the WiFi settings for the next {}s, and while there is no home WiFi",
        PROVISIONING_WINDOW.as_secs()
    );
    let mut was_open = None;
    loop {
        let no_home_wifi = MODE.load(Ordering::Acquire) != MODE_HOME;
        let open = Instant::now() < boot_window_end || no_home_wifi;
        let allowed = open && !is_moving(&motion);
        provisioning::set_allowed(allowed);
        SETUP_OPEN.store(allowed, Ordering::Release);
        if was_open != Some(open) {
            if open {
                info!("WiFi settings can be changed");
            } else {
                info!("WiFi settings locked while the home WiFi works");
            }
            was_open = Some(open);
        }
        Timer::after_millis(200).await;
    }
}

/// After a remote set up the home WiFi over Bluetooth and the machine got on
/// it: restarts, so the home WiFi is used without Bluetooth (which stays on
/// until a restart and takes much of the heap). Waits until the motor is off,
/// so it never interrupts homing or a session, and the settings are stored.
#[embassy_executor::task]
async fn restart_after_setup_task(motion: MotionObserver) {
    RESTART_AFTER_SETUP.wait().await;
    info!(
        "Home WiFi set up over Bluetooth: restarting without Bluetooth in {}s (once the motor is off)",
        RESTART_DELAY.as_secs()
    );
    Timer::after(RESTART_DELAY).await;
    loop {
        let motor_off = matches!(motion.state().phase, MotionPhase::Disabled);
        if motor_off && home_mode() && !SETTINGS_UNSAVED.load(Ordering::Acquire) {
            break;
        }
        Timer::after_millis(500).await;
    }
    info!("Restarting to turn Bluetooth off");
    // Let the log line leave
    Timer::after_millis(200).await;
    esp_hal::system::software_reset()
}

/// Reports the IP address to remotes
#[embassy_executor::task]
async fn status_task(stack: Stack<'static>) {
    loop {
        stack.wait_config_up().await;
        crate::ota::set_online(true);
        if let Some(config) = stack.config_v4() {
            if home_mode() {
                let mut status: String<32> = String::new();
                let _ = write!(status, "home:{}", config.address.address());
                provisioning::set_status(&status);
                if REMOTE_SETUP.swap(false, Ordering::AcqRel) && crate::radio::bluetooth_on() {
                    RESTART_AFTER_SETUP.signal(());
                }
            }
        }
        stack.wait_config_down().await;
        crate::ota::set_online(false);
    }
}

/// Shows the WiFi link, the setup window and app control on the status LED.
/// Runs on core 0 next to the indicator; the LED policy decides how much of
/// it to show (never over an active machine state or a fault).
#[cfg(feature = "indicator-ws2812b")]
#[embassy_executor::task]
async fn led_hints_task(stack: Stack<'static>) {
    use status_indicator::hints::{self, Hints, Link};

    loop {
        let link = match MODE.load(Ordering::Acquire) {
            MODE_HOME
                if stack.is_config_up()
                    && matches!(esp_radio::wifi::sta_state(), WifiStaState::Connected) =>
            {
                Link::Connected
            }
            MODE_HOME => Link::Connecting,
            MODE_UNAVAILABLE => Link::Unavailable,
            _ => Link::Off,
        };
        hints::set(Hints {
            link,
            setup_open: SETUP_OPEN.load(Ordering::Acquire),
            app_control: web_telemetry::control::controller().is_some(),
        });
        Timer::after_millis(100).await;
    }
}

#[embassy_executor::task]
async fn net_task(mut runner: Runner<'static, WifiDevice<'static>>) {
    runner.run().await
}

/// Where a changed control code is stored, see [`change_code`]
static CODE_STORE: critical_section::Mutex<core::cell::Cell<Option<WifiStore>>> =
    critical_section::Mutex::new(core::cell::Cell::new(None));

/// The control code: `OSSM_CONTROL_CODE` from the build, else the stored one,
/// else a private initial PIN or a random one. It stays the same across restarts
/// and firmware updates, until a controlling client changes it.
fn control_code(
    stored: Option<web_telemetry::ControlCode>,
    store: Option<&mut WifiStore>,
    motion: &MotionObserver,
    rng: &Rng,
) -> web_telemetry::ControlCode {
    if let Some(code) = fixed_control_code() {
        return code;
    }
    if let Some(code) = stored {
        return code;
    }
    // A private OTA can seed an empty slot with the previous fixed PIN.
    // Once stored, a PIN set by the owner always wins over this initial value.
    let code = option_env!("OSSM_INITIAL_CONTROL_CODE")
        .and_then(|text| web_telemetry::ControlCode::try_from(text.as_bytes()).ok())
        .filter(|code| code.iter().all(u8::is_ascii_digit))
        .unwrap_or_else(|| random_code(rng));
    match store {
        // Writing parks the motion core, see `WifiStore::save`
        Some(store) if !is_moving(motion) => {
            store.save_code(&code);
        }
        _ => warn!("Could not store the initial control code"),
    }
    code
}

/// Stores a control code a controlling client chose (`web_telemetry`'s
/// `code` message) and gives it to the Bluetooth service.
fn change_code(code: &web_telemetry::ControlCode) -> Result<(), &'static str> {
    if fixed_control_code().is_some() {
        return Err("fixed");
    }
    let mut store = critical_section::with(|cs| CODE_STORE.borrow(cs).get()).ok_or("store_failed")?;
    if !store.save_code(code) {
        return Err("store_failed");
    }
    if let Ok(text) = core::str::from_utf8(code) {
        provisioning::set_control_code(text);
    }
    info!("Control code changed by the controlling client");
    Ok(())
}

/// A fixed control code from `OSSM_CONTROL_CODE` (6 digits) at build time,
/// for machines whose serial log and Bluetooth are out of reach.
fn fixed_control_code() -> Option<web_telemetry::ControlCode> {
    let text = option_env!("OSSM_CONTROL_CODE")?;
    match <web_telemetry::ControlCode>::try_from(text.as_bytes()) {
        Ok(code) if code.iter().all(u8::is_ascii_digit) => Some(code),
        _ => {
            error!("OSSM_CONTROL_CODE is not 6 digits, using a random code");
            None
        }
    }
}

/// A random 6 digit code that unlocks control over the WebSocket.
fn random_code(rng: &Rng) -> web_telemetry::ControlCode {
    // Rejection sampling, so every code is equally likely
    let value = loop {
        let value = rng.random();
        if value < u32::MAX - u32::MAX % 1_000_000 {
            break value % 1_000_000;
        }
    };
    let mut code = [b'0'; 6];
    let mut rest = value;
    for digit in code.iter_mut().rev() {
        *digit = b'0' + (rest % 10) as u8;
        rest /= 10;
    }
    code
}
