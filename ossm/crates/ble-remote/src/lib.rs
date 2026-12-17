#![no_std]
// Without an ESP chip feature (`radio`) only the protocol builds, for the host
// tests; the GATT handling is then unused.
#![cfg_attr(not(feature = "radio"), allow(dead_code, unused_imports))]

#[cfg(test)]
extern crate std;

use core::{
    cell::Cell,
    fmt::Write,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

pub mod improv;
pub mod provisioning;

pub const CONNECTIONS_MAX: usize = 1;
pub const L2CAP_CHANNELS_MAX: usize = 2;
pub const MAX_COMMAND_LENGTH: usize = 64;
pub const MAX_STATE_LENGTH: usize = 128;
pub const MAX_PATTERN_LENGTH: usize = 1024;

#[cfg(feature = "radio")]
use embassy_executor::Spawner;
use core::cell::RefCell;

use embassy_futures::select::{Either, Either3, select, select3};
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Ticker, Timer};
#[cfg(feature = "radio")]
use esp_radio::ble::controller::BleConnector;
use heapless::String;
use log::{debug, error, info, warn};
use modes::{ModeKey, OssmMode, Rejected, RemoteHandle, Status};
use pattern_engine::{EnginePhase, PatternEvent, PatternUpdate, pattern_description, pattern_list};
use static_cell::StaticCell;
use trouble_host::att::{AttClient, AttReq};
use trouble_host::prelude::*;

pub const SERVICE_UUID: Uuid = uuid!("522b443a-4f53-534d-0001-420badbabe69");
pub const PRIMARY_COMMAND_UUID: Uuid = uuid!("522b443a-4f53-534d-1000-420badbabe69");
pub const SPEED_KNOB_UUID: Uuid = uuid!("522b443a-4f53-534d-1010-420badbabe69");
pub const CURRENT_STATE_UUID: Uuid = uuid!("522b443a-4f53-534d-2000-420badbabe69");
pub const PATTERN_LIST_UUID: Uuid = uuid!("522b443a-4f53-534d-3000-420badbabe69");
pub const PATTERN_DESCRIPTION_UUID: Uuid = uuid!("522b443a-4f53-534d-3010-420badbabe69");
pub const WIFI_CONFIG_UUID: Uuid = uuid!("522b443a-4f53-534d-4000-420badbabe69");
pub const WIFI_STATUS_UUID: Uuid = uuid!("522b443a-4f53-534d-4010-420badbabe69");
pub const CONTROL_CODE_UUID: Uuid = uuid!("522b443a-4f53-534d-4020-420badbabe69");
pub const ACCESS_KEY_UUID: Uuid = uuid!("522b443a-4f53-534d-4030-420badbabe69");

const IMPROV_SERVICE_UUID: Uuid = improv::SERVICE_UUID;
const IMPROV_CURRENT_STATE_UUID: Uuid = improv::CURRENT_STATE_UUID;
const IMPROV_ERROR_STATE_UUID: Uuid = improv::ERROR_STATE_UUID;
const IMPROV_RPC_COMMAND_UUID: Uuid = improv::RPC_COMMAND_UUID;
const IMPROV_RPC_RESULT_UUID: Uuid = improv::RPC_RESULT_UUID;
const IMPROV_CAPABILITIES_UUID: Uuid = improv::CAPABILITIES_UUID;
/// How long a WiFi connection attempt for an Improv client may take: the
/// firmware gives up on a network after 30 s
const IMPROV_CONNECT_TIMEOUT: Duration = Duration::from_secs(45);

static CONNECTED: AtomicBool = AtomicBool::new(false);
/// Pattern `go:strokeEngine` plays when nothing is playing: the last one
/// pattern mode accepted from `set:pattern`.
static LAST_PATTERN: AtomicUsize = AtomicUsize::new(0);

type Remote = RemoteHandle<OssmMode>;

#[cfg(feature = "radio")]
macro_rules! mk_static {
    ($t:ty, $val:expr) => {{
        static STATIC_CELL: StaticCell<$t> = StaticCell::new();
        STATIC_CELL.init($val)
    }};
}

#[gatt_server]
struct Server {
    ossm_service: OssmService,
    improv_service: ImprovService,
}

/// Improv Wi-Fi, for Home Assistant, see [`improv`].
#[gatt_service(uuid = IMPROV_SERVICE_UUID)]
struct ImprovService {
    #[characteristic(uuid = IMPROV_CURRENT_STATE_UUID, read, notify)]
    current_state: u8,

    #[characteristic(uuid = IMPROV_ERROR_STATE_UUID, read, notify)]
    error_state: u8,

    /// Packets may come in several writes, see `improv::Assembler`
    #[characteristic(uuid = IMPROV_RPC_COMMAND_UUID, write)]
    rpc_command: heapless::Vec<u8, 128>,

    #[characteristic(uuid = IMPROV_RPC_RESULT_UUID, read, notify)]
    rpc_result: heapless::Vec<u8, { improv::MAX_RESULT_LENGTH }>,

    #[characteristic(uuid = IMPROV_CAPABILITIES_UUID, read)]
    capabilities: u8,
}

#[gatt_service(uuid = SERVICE_UUID)]
struct OssmService {
    #[characteristic(uuid = PRIMARY_COMMAND_UUID, read, write)]
    primary_command: String<MAX_COMMAND_LENGTH>,

    #[characteristic(uuid = SPEED_KNOB_UUID, read, write)]
    speed_knob: String<16>,

    #[characteristic(uuid = CURRENT_STATE_UUID, read, notify)]
    current_state: String<MAX_STATE_LENGTH>,

    #[characteristic(uuid = PATTERN_LIST_UUID, read)]
    pattern_list: String<MAX_PATTERN_LENGTH>,

    #[characteristic(uuid = PATTERN_DESCRIPTION_UUID, read, write)]
    pattern_description: String<MAX_PATTERN_LENGTH>,

    /// WiFi settings from a remote, see `provisioning`. Write only.
    #[characteristic(uuid = WIFI_CONFIG_UUID, write)]
    wifi_config: heapless::Vec<u8, { provisioning::MAX_PAYLOAD_LENGTH }>,

    /// WiFi connection status, see `provisioning::set_status`.
    #[characteristic(uuid = WIFI_STATUS_UUID, read)]
    wifi_status: String<{ provisioning::MAX_STATUS_LENGTH }>,

    /// Code that unlocks control over the WebSocket. Encrypted link only.
    #[characteristic(uuid = CONTROL_CODE_UUID, read)]
    control_code: String<8>,

    /// Key every WebSocket client needs. Encrypted link only.
    #[characteristic(uuid = ACCESS_KEY_UUID, read)]
    access_key: String<{ provisioning::ACCESS_KEY_LENGTH }>,
}

/// The pattern list characteristic: `[{"name":"Simple Stroke","idx":0},...]`
/// in the engine's order (remotes select by `idx`).
pub fn get_all_patterns_json() -> String<MAX_PATTERN_LENGTH> {
    let mut output: String<MAX_PATTERN_LENGTH> = String::new();
    output.write_char('[').ok();
    for (i, meta) in pattern_list().iter().enumerate() {
        let rollback = output.len();
        let sep = if i > 0 { "," } else { "" };
        if write!(output, r#"{sep}{{"name":"{}","idx":{i}}}"#, meta.name).is_err()
            || output.len() + 1 > output.capacity()
        {
            output.truncate(rollback);
            error!("Pattern list truncated at index {i}");
            break;
        }
    }
    output.write_char(']').ok();
    output
}

fn get_pattern_description(index: usize) -> String<MAX_PATTERN_LENGTH> {
    let mut output = String::new();

    let description = pattern_description(index).unwrap_or("Invalid pattern index");

    if output.push_str(description).is_err() {
        output
            .push_str("Pattern Description Too Long")
            .expect("Always fits");
    }

    output
}

#[cfg(feature = "radio")]
type BleStack = trouble_host::Stack<
    'static,
    ExternalController<BleConnector<'static>, 20>,
    DefaultPacketPool,
>;

/// Bumped whenever the GATT services change. Without a Service Changed
/// characteristic (trouble-host has none) clients may keep the services they
/// found at an address forever, so each layout gets its own address.
const GATT_LAYOUT: u8 = 2;

/// A random static address that stays the same for this chip (`mac`) and
/// GATT layout.
fn stable_address(mac: [u8; 6]) -> Address {
    // Least significant byte first; a static address has the top two bits set
    let mut address = [mac[5], mac[4], mac[3], mac[2], mac[1], mac[0]];
    address[0] ^= GATT_LAYOUT;
    address[5] |= 0xC0;
    Address::random(address)
}

/// `mac`: the chip's MAC address, see [`stable_address`].
#[cfg(feature = "radio")]
pub fn start(
    spawner: &Spawner,
    connector: BleConnector<'static>,
    remote: Remote,
    mac: [u8; 6],
) {
    start_with(spawner, connector, remote, mac, |stack| stack);
}

/// Like [`start`], and lets paired remotes change the WiFi settings, see
/// [`provisioning`]. `rng` seeds the pairing keys and must be cryptographically
/// secure.
#[cfg(all(feature = "radio", feature = "provisioning"))]
pub fn start_with_provisioning<R: rand_core::RngCore + rand_core::CryptoRng>(
    spawner: &Spawner,
    connector: BleConnector<'static>,
    remote: Remote,
    mac: [u8; 6],
    rng: &mut R,
) {
    start_with(spawner, connector, remote, mac, |stack| {
        // "Just works" LE Secure Connections pairing: encrypts the link
        // against eavesdropping. The remote has no way to show or enter a code.
        stack
            .set_random_generator_seed(rng)
            .set_io_capabilities(IoCapabilities::NoInputNoOutput)
    });
}

#[cfg(feature = "radio")]
fn start_with(
    spawner: &Spawner,
    connector: BleConnector<'static>,
    remote: Remote,
    mac: [u8; 6],
    configure: impl FnOnce(BleStack) -> BleStack,
) {
    let remote = &*mk_static!(Remote, remote);
    let bt_controller: ExternalController<_, 20> = ExternalController::new(connector);

    let resources = mk_static!(HostResources<DefaultPacketPool, CONNECTIONS_MAX, L2CAP_CHANNELS_MAX>, HostResources::new());
    let stack = mk_static!(
        BleStack,
        configure(trouble_host::new(bt_controller, resources).set_random_address(stable_address(mac)))
    );

    let Host {
        peripheral, runner, ..
    } = stack.build();

    spawner.must_spawn(ble_runner_task(runner));
    spawner.must_spawn(ble_events_task(stack, peripheral, remote));

    info!("BLE remote tasks started, waiting for connection...");
}

#[cfg(feature = "radio")]
#[embassy_executor::task]
pub async fn ble_events_task(
    stack: &'static Stack<
        'static,
        ExternalController<BleConnector<'static>, 20>,
        DefaultPacketPool,
    >,
    mut peripheral: Peripheral<
        'static,
        ExternalController<BleConnector<'static>, 20>,
        DefaultPacketPool,
    >,
    remote: &'static Remote,
) {
    info!("Starting advertising and GATT service");
    let server = Server::new_with_config(GapConfig::Peripheral(PeripheralConfig {
        name: "OSSM",
        appearance: &appearance::motorized_device::GENERIC_MOTORIZED_DEVICE,
    }))
    .unwrap();

    loop {
        match advertise_improv_state(&mut peripheral).await {
            Ok(connection) => {
                CONNECTED.store(true, Ordering::Release);
                info!("BLE Connected");

                Timer::after_millis(100).await;

                if let Err(err) = connection.set_phy(stack, PhyKind::Le2M).await {
                    warn!("Failed to set 2M PHY, continuing with default: {:?}", err);
                }

                // Not the fastest interval (7.5 ms): the radio is shared with
                // WiFi, and at 7.5 ms a BLE connection left WiFi so little air
                // time that the websocket controller's heartbeat (2 s) missed
                // and the machine paused. Remotes use BLE for settings, not for
                // fast motion (the M5 moves over ESP-NOW).
                let connect_params = ConnectParams {
                    min_connection_interval: Duration::from_millis(15),
                    max_connection_interval: Duration::from_millis(30),
                    supervision_timeout: Duration::from_millis(2000),
                    ..Default::default()
                };
                match connection
                    .update_connection_params(stack, &connect_params)
                    .await
                {
                    Ok(()) => info!("Connection interval set to 15-30 ms"),
                    Err(err) => warn!(
                        "Failed to update connection params, continuing with defaults: {:?}",
                        err
                    ),
                }

                Timer::after_millis(100).await;

                match connection.read_phy(stack).await {
                    Ok(phy) => info!("PHY {:?} MTU {:?}", phy, connection.att_mtu()),
                    Err(err) => warn!(
                        "Could not read PHY: {:?}, MTU {:?}",
                        err,
                        connection.att_mtu()
                    ),
                };

                let gatt_connection = connection
                    .with_attribute_server(&server)
                    .expect("Could not transform connection into GATT connection");

                // Improv starts from the machine's WiFi state
                let _ = server.set(&server.improv_service.current_state, &improv_state());
                let _ = server.set(&server.improv_service.error_state, &improv::ERROR_NONE);
                let _ = server.set(&server.improv_service.capabilities, &improv::CAPABILITIES);
                let _ = server.set(&server.improv_service.rpc_result, &heapless::Vec::new());

                // A provisioning-only disconnect must not interrupt another controller.
                let controlled = Cell::new(false);
                let improv_assembler = RefCell::new(improv::Assembler::default());
                let improv_connecting: Signal<NoopRawMutex, u32> = Signal::new();
                let events = gatt_events_task(
                    &server,
                    &gatt_connection,
                    remote,
                    &controlled,
                    &improv_assembler,
                    &improv_connecting,
                );
                let notify = state_notifications(&server, &gatt_connection, remote);
                let improv = improv_progress(&server, &gatt_connection, &improv_connecting);

                match select3(events, notify, improv).await {
                    Either3::First(res) => {
                        if let Err(err) = res {
                            error!("[gatt] error in events task: {:?}", err);
                        }
                    }
                    Either3::Second(res) => match res {
                        Ok(()) => info!("[gatt] notify task ended cleanly"),
                        Err(err) => error!("[gatt] error in notify task: {:?}", err),
                    },
                    Either3::Third(res) => {
                        if let Err(err) = res {
                            error!("[improv] error: {:?}", err);
                        }
                    }
                }

                if controlled.get() {
                    remote.lost().await;
                }
                info!("BLE session ended");
            }
            Err(err) => {
                error!("[adv] error: {:?}", err);
            }
        }
    }
}

#[cfg(feature = "radio")]
#[embassy_executor::task]
pub async fn ble_runner_task(
    mut runner: Runner<'static, ExternalController<BleConnector<'static>, 20>, DefaultPacketPool>,
) {
    loop {
        if let Err(err) = runner.run().await {
            error!("[ble_task] error: {:?}", err);
        }
    }
}

async fn gatt_events_task<P: PacketPool>(
    server: &Server<'_>,
    connection: &GattConnection<'_, '_, P>,
    remote: &'static Remote,
    controlled: &Cell<bool>,
    improv_assembler: &RefCell<improv::Assembler>,
    improv_connecting: &Signal<NoopRawMutex, u32>,
) -> Result<(), Error> {
    let rpc_command = server.improv_service.rpc_command.handle;
    let mut last_improv_write = Instant::now();
    let reason = loop {
        match connection.next().await {
            GattConnectionEvent::Disconnected { reason } => break reason,
            GattConnectionEvent::Gatt { event } => {
                // Improv: a write to the RPC command (no pairing: Improv can
                // only change the WiFi settings, and only while allowed)
                let improv_write = match &event {
                    GattEvent::Write(write_event) if write_event.handle() == rpc_command => {
                        let mut assembler = improv_assembler.borrow_mut();
                        // A packet's parts come right after each other
                        if last_improv_write.elapsed() > Duration::from_secs(3) {
                            assembler.clear();
                        }
                        last_improv_write = Instant::now();
                        Some(assembler.push(write_event.data()))
                    }
                    // A long write (the stack stores its parts itself)
                    GattEvent::Other(other) => match other.payload().incoming() {
                        AttClient::Request(AttReq::PrepareWrite {
                            handle,
                            offset,
                            value,
                        }) if handle == rpc_command => {
                            improv_assembler.borrow_mut().prepare(offset, value);
                            None
                        }
                        AttClient::Request(AttReq::ExecuteWrite { flags }) => {
                            Some(improv_assembler.borrow_mut().execute(flags == 1))
                        }
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(received) = improv_write {
                    match event.accept() {
                        Ok(reply) => reply.send().await,
                        Err(e) => error!("[gatt] error sending response: {:?}", e),
                    }
                    handle_improv(server, connection, received, improv_connecting).await?;
                    continue;
                }
                // Improv state reads follow the machine's WiFi state
                if let GattEvent::Read(read) = &event {
                    if read.handle() == server.improv_service.current_state.handle {
                        let current: u8 = server.get(&server.improv_service.current_state)?;
                        if current != improv::STATE_PROVISIONING {
                            server.set(&server.improv_service.current_state, &improv_state())?;
                        }
                    }
                }
                // WiFi settings are validated before accepting, so a rejected
                // write is never stored
                let wifi_verdict = match &event {
                    GattEvent::Write(write_event)
                        if write_event.handle() == server.ossm_service.wifi_config.handle =>
                    {
                        Some(provisioning::validate(connection.raw(), write_event.data()))
                    }
                    _ => None,
                };
                // The secrets are only readable on an encrypted link
                let secret_read = match &event {
                    GattEvent::Read(read) => {
                        let handle = read.handle();
                        handle == server.ossm_service.control_code.handle
                            || handle == server.ossm_service.access_key.handle
                    }
                    _ => false,
                };
                if secret_read {
                    let reply = if provisioning::encrypted(connection.raw()) {
                        server.set(&server.ossm_service.control_code, &provisioning::control_code())?;
                        server.set(&server.ossm_service.access_key, &provisioning::access_key())?;
                        event.accept()
                    } else {
                        event.reject(AttErrorCode::INSUFFICIENT_ENCRYPTION)
                    };
                    match reply {
                        Ok(reply) => reply.send().await,
                        Err(e) => error!("[gatt] error sending response: {:?}", e),
                    }
                    continue;
                }

                if let Some(verdict) = wifi_verdict {
                    let reply = match &verdict {
                        Ok(_) => event.accept(),
                        Err(code) => {
                            warn!("Rejected WiFi settings: {:?}", code);
                            event.reject(*code)
                        }
                    };
                    match reply {
                        Ok(reply) => reply.send().await,
                        Err(e) => error!("[gatt] error sending response: {:?}", e),
                    }
                    if let Ok(mode) = verdict {
                        info!("Received WiFi settings from a remote");
                        provisioning::REQUEST.signal(mode);
                    }
                    continue;
                }

                let mut write = false;
                let mut event_handle = 0;
                match &event {
                    GattEvent::Read(event) => {
                        if event.handle() == server.ossm_service.current_state.handle {
                            let state_json = state_to_json(&remote.status());
                            debug!("Read State: {}", state_json);
                            server.set(&server.ossm_service.current_state, &state_json)?;
                        }
                        if event.handle() == server.ossm_service.pattern_list.handle {
                            let patterns = get_all_patterns_json();
                            server.set(&server.ossm_service.pattern_list, &patterns)?;
                        }
                        if event.handle() == server.ossm_service.wifi_status.handle {
                            server.set(&server.ossm_service.wifi_status, &provisioning::status())?;
                        }
                    }
                    GattEvent::Write(event) => {
                        write = true;
                        event_handle = event.handle();
                    }
                    GattEvent::Other(_) => {}
                };
                // This step is also performed at drop(), but writing it explicitly is necessary
                // in order to ensure reply is sent.
                match event.accept() {
                    Ok(reply) => reply.send().await,
                    Err(e) => {
                        error!("[gatt] error sending response: {:?}", e);
                    }
                };

                // This is here because the event needs to be accepted before the data can be accessed
                if write {
                    if event_handle == server.ossm_service.primary_command.handle {
                        controlled.set(true);
                        let command: String<MAX_COMMAND_LENGTH> =
                            server.get(&server.ossm_service.primary_command)?;

                        process_command(&command, server, remote).await;
                    }
                    if event_handle == server.ossm_service.pattern_description.handle {
                        let command: String<MAX_PATTERN_LENGTH> =
                            server.get(&server.ossm_service.pattern_description)?;

                        let description = if let Ok(index) = command.parse::<usize>() {
                            get_pattern_description(index)
                        } else {
                            let mut description: String<MAX_PATTERN_LENGTH> = String::new();
                            description
                                .push_str("Could not parse pattern index")
                                .expect("Always fits");
                            description
                        };

                        server.set(&server.ossm_service.pattern_description, &description)?;
                    }
                }
            }
            GattConnectionEvent::PhyUpdated { .. }
            | GattConnectionEvent::ConnectionParamsUpdated { .. }
            | GattConnectionEvent::RequestConnectionParams { .. }
            | GattConnectionEvent::DataLengthUpdated { .. } => {}
            #[cfg(feature = "provisioning")]
            GattConnectionEvent::PairingComplete { security_level, .. } => {
                info!("[gatt] paired: {:?}", security_level)
            }
            #[cfg(feature = "provisioning")]
            GattConnectionEvent::PairingFailed(err) => warn!("[gatt] pairing failed: {:?}", err),
            // Pass key events: not used, there is no display or keyboard
            #[allow(unreachable_patterns)]
            _ => {}
        }
    };
    CONNECTED.store(false, Ordering::Release);
    info!("[gatt] disconnected: {:?}", reason);
    Ok(())
}

/// The Improv state that follows from the machine's WiFi state.
fn improv_state() -> u8 {
    improv::state_for(&provisioning::status(), provisioning::allowed())
}

/// Room for a notification's value on `connection`.
fn notify_room<P: PacketPool>(connection: &GattConnection<'_, '_, P>) -> usize {
    (connection.raw().att_mtu() as usize).saturating_sub(3)
}

/// Acts on a write to the Improv RPC command.
async fn handle_improv<P: PacketPool>(
    server: &Server<'_>,
    connection: &GattConnection<'_, '_, P>,
    received: improv::Received,
    improv_connecting: &Signal<NoopRawMutex, u32>,
) -> Result<(), Error> {
    let improv_service = &server.improv_service;
    match received {
        improv::Received::Incomplete => {}
        improv::Received::Error(code) => {
            warn!("[improv] error {}", code);
            improv_service.error_state.notify(connection, &code).await?;
        }
        improv::Received::Command(improv::Rpc::DeviceInfo) => {
            let result = improv::device_info_result();
            if result.len() > notify_room(connection) {
                // Clients read each notification as a whole result
                warn!("[improv] device info does not fit MTU {}", connection.raw().att_mtu());
                improv_service
                    .error_state
                    .notify(connection, &improv::ERROR_UNKNOWN_RPC)
                    .await?;
                return Ok(());
            }
            improv_service.error_state.notify(connection, &improv::ERROR_NONE).await?;
            improv_service.rpc_result.notify(connection, &result).await?;
        }
        improv::Received::Command(improv::Rpc::WifiSettings(mode)) => {
            let current: u8 = server.get(&improv_service.current_state)?;
            if current == improv::STATE_PROVISIONING {
                warn!("[improv] WiFi settings while still connecting: ignored");
                return Ok(());
            }
            if !provisioning::allowed() {
                warn!("[improv] WiFi settings while not allowed");
                improv_service
                    .error_state
                    .notify(connection, &improv::ERROR_NOT_AUTHORIZED)
                    .await?;
                improv_service.current_state.notify(connection, &improv_state()).await?;
                return Ok(());
            }
            info!("[improv] Received WiFi settings");
            improv_service.error_state.notify(connection, &improv::ERROR_NONE).await?;
            improv_service
                .current_state
                .notify(connection, &improv::STATE_PROVISIONING)
                .await?;
            // The machine may have started moving meanwhile
            if !provisioning::allowed() {
                warn!("[improv] WiFi settings no longer allowed");
                improv_service
                    .error_state
                    .notify(connection, &improv::ERROR_NOT_AUTHORIZED)
                    .await?;
                improv_service.current_state.notify(connection, &improv_state()).await?;
                return Ok(());
            }
            improv_connecting.signal(provisioning::attempts());
            provisioning::REQUEST.signal(mode);
        }
    }
    Ok(())
}

/// Keeps a connected Improv client's state up to date, and after it sent WiFi
/// settings reports whether the machine got on that network (with its
/// address as the page to continue at), or not.
async fn improv_progress<P: PacketPool>(
    server: &Server<'_>,
    connection: &GattConnection<'_, '_, P>,
    improv_connecting: &Signal<NoopRawMutex, u32>,
) -> Result<(), Error> {
    let improv_service = &server.improv_service;
    let mut shown: u8 = server.get(&improv_service.current_state)?;
    loop {
        match select(improv_connecting.wait(), Timer::after_millis(500)).await {
            Either::First(attempts_before) => {
                shown = improv_outcome(server, connection, attempts_before).await?;
            }
            Either::Second(()) => {
                let state = improv_state();
                if state != shown {
                    improv_service.current_state.notify(connection, &state).await?;
                    shown = state;
                }
            }
        }
    }
}

/// Waits for the outcome of the WiFi settings just sent; returns the state
/// shown after it.
async fn improv_outcome<P: PacketPool>(
    server: &Server<'_>,
    connection: &GattConnection<'_, '_, P>,
    attempts_before: u32,
) -> Result<u8, Error> {
    let improv_service = &server.improv_service;
    let started = Instant::now();
    loop {
        Timer::after_millis(250).await;
        let status = provisioning::status();
        // Settings equal to the working ones start no attempt: the machine
        // is on that network already
        let new_attempt = provisioning::attempts() != attempts_before;
        if let Some(ip) = improv::ip_from_status(&status) {
            if new_attempt || started.elapsed() >= Duration::from_secs(2) {
                let mut url: String<40> = String::new();
                let _ = write!(url, "http://{}/", ip);
                info!("[improv] Connected, continue at {}", url);
                let mut result = improv::provisioned_result(&url);
                if result.len() > notify_room(connection) {
                    warn!("[improv] address does not fit MTU {}", connection.raw().att_mtu());
                    result = improv::provisioned_result_without_url();
                }
                improv_service.rpc_result.notify(connection, &result).await?;
                improv_service
                    .current_state
                    .notify(connection, &improv::STATE_PROVISIONED)
                    .await?;
                return Ok(improv::STATE_PROVISIONED);
            }
        }
        let failed = new_attempt && status.as_str() == "home:unavailable";
        if failed || started.elapsed() >= IMPROV_CONNECT_TIMEOUT {
            warn!("[improv] Could not connect");
            improv_service
                .error_state
                .notify(connection, &improv::ERROR_UNABLE_TO_CONNECT)
                .await?;
            let state = improv_state();
            improv_service.current_state.notify(connection, &state).await?;
            return Ok(state);
        }
    }
}

/// Advertises until a remote connects, again whenever the Improv state
/// changes (Improv clients read it from the advertisement).
async fn advertise_improv_state<'values, C: Controller>(
    peripheral: &mut Peripheral<'values, C, DefaultPacketPool>,
) -> Result<Connection<'values, DefaultPacketPool>, BleHostError<C::Error>> {
    loop {
        let state = improv_state();
        let changed = async {
            loop {
                Timer::after_millis(500).await;
                if cfg!(feature = "provisioning") && improv_state() != state {
                    break;
                }
            }
        };
        match select(advertise("OSSM-rs", &mut *peripheral, state), changed).await {
            Either::First(result) => return result,
            Either::Second(()) => info!("[improv] state {}: advertising it", improv_state()),
        }
    }
}

/// Create an advertiser to use to connect to a BLE Central, and wait for it to connect.
async fn advertise<'values, 'server, C: Controller>(
    name: &'values str,
    peripheral: &mut Peripheral<'values, C, DefaultPacketPool>,
    improv_state: u8,
) -> Result<Connection<'values, DefaultPacketPool>, BleHostError<C::Error>> {
    let uuid: [u8; 16] = SERVICE_UUID
        .as_raw()
        .try_into()
        .expect("Service UUID incorrect");

    let improv_uuid: [u8; 16] = IMPROV_SERVICE_UUID
        .as_raw()
        .try_into()
        .expect("Improv service UUID incorrect");
    let improv_data = improv::service_data(improv_state);

    // Improv needs its service UUID and service data together in the primary
    // advertisement (31 bytes, exactly full); the OSSM service and the name
    // go in the scan response, which remotes get as they scan actively.
    // Without WiFi settings from remotes (`provisioning`) there is no Improv.
    let flags = AdStructure::Flags(LE_GENERAL_DISCOVERABLE | BR_EDR_NOT_SUPPORTED);
    let improv_structures = [
        flags,
        AdStructure::ServiceUuids128(&[improv_uuid]),
        AdStructure::ServiceData16 {
            uuid: improv::SERVICE_DATA_UUID,
            data: &improv_data,
        },
    ];
    let structures: &[AdStructure] = if cfg!(feature = "provisioning") {
        &improv_structures
    } else {
        &improv_structures[..1]
    };
    let mut advertiser_data = [0; 31];
    let len = AdStructure::encode_slice(structures, &mut advertiser_data[..])?;
    let mut scan_data = [0; 31];
    let scan_len = AdStructure::encode_slice(
        &[
            AdStructure::ServiceUuids128(&[uuid]),
            AdStructure::CompleteLocalName(name.as_bytes()),
        ],
        &mut scan_data[..],
    )?;
    let advertiser = peripheral
        .advertise(
            &Default::default(),
            Advertisement::ConnectableScannableUndirected {
                adv_data: &advertiser_data[..len],
                scan_data: &scan_data[..scan_len],
            },
        )
        .await?;
    info!("[adv] advertising");
    let conn = advertiser.accept().await?;
    info!("[adv] connection established");
    Ok(conn)
}

async fn state_notifications<P: PacketPool>(
    server: &Server<'_>,
    connection: &GattConnection<'_, '_, P>,
    remote: &'static Remote,
) -> Result<(), Error> {
    let mut sub = remote
        .subscribe_engine()
        .expect("No state subscriber slots available");
    let mut heartbeat = Ticker::every(Duration::from_secs(1));
    let mut old_status: Option<Status<OssmMode>> = None;
    loop {
        // Engine transitions wake us early; mode changes that don't touch
        // the engine show up on the heartbeat.
        select(sub.next_message_pure(), heartbeat.next()).await;

        let status = remote.status();
        if old_status != Some(status) {
            let state_json = state_to_json(&status);
            debug!("Notify State: {}", state_json);
            server
                .ossm_service
                .current_state
                .notify(connection, &state_json)
                .await?;
            old_status = Some(status);
        }
    }
}

fn state_to_json(status: &Status<OssmMode>) -> String<MAX_STATE_LENGTH> {
    let state = status.engine;
    let pattern = &status.pattern;
    let pattern_name = match state {
        EnginePhase::Playing(idx) | EnginePhase::Paused(idx) => pattern_list()
            .get(idx)
            .map(|m| m.name)
            .unwrap_or(""),
        _ => "",
    };
    let mut out: String<MAX_STATE_LENGTH> = String::new();
    let state_str = match state {
        EnginePhase::Idle => "idle",
        EnginePhase::Homing => "homing",
        EnginePhase::Ready => "ready",
        EnginePhase::Playing(_) => "playing",
        EnginePhase::Paused(_) => "paused",
        EnginePhase::Manual => "manual",
    };
    let idx = match state {
        EnginePhase::Playing(i) | EnginePhase::Paused(i) => i,
        _ => 0,
    };
    let speed = (pattern.speed * 100.0) as u32;
    let stroke = (pattern.stroke * 100.0) as u32;
    let depth = (pattern.depth * 100.0) as u32;
    // Map internal -1.0..1.0 back to BLE protocol 0–100.
    let sensation = ((pattern.sensation + 1.0) * 50.0) as u32;
    let _ = write!(
        out,
        r#"{{"state":"{state_str}","speed":{speed},"stroke":{stroke},"sensation":{sensation},"depth":{depth},"pattern":{idx},"patternName":"{pattern_name}"}}"#,
    );
    out
}

/// How the RADR app's commands map onto modes. The app never reads the
/// `ok:`/`fail:` reply, so replies are kept honest for remotes that do:
/// `ok:` when the command was applied or is meaningless in the current
/// mode, `fail:` when it would need motion the current mode refuses.
async fn process_command(
    command: &String<MAX_COMMAND_LENGTH>,
    server: &Server<'_>,
    remote: &'static Remote,
) {
    info!("BLE Command {}", command);

    let ok = match parse_command(command) {
        Some(parsed) => apply_command(parsed, remote).await,
        None => false,
    };

    let mut response_str: String<MAX_COMMAND_LENGTH> = String::new();
    let prefix = if ok { "ok:" } else { "fail:" };
    response_str.write_str(prefix).expect("Should always fit");
    if response_str.write_str(command.as_str()).is_err() {
        response_str
            .write_str("overflow")
            .expect("Should always fit");
    }
    if let Err(err) = server.set(&server.ossm_service.primary_command, &response_str) {
        error!("Failed to write the response to a set command {:?}", err);
    }
}

#[derive(Debug, Clone, Copy)]
enum BleCommand {
    /// `go:strokeEngine` or `go:simplePenetration`.
    StartPatterns,
    /// `go:menu`.
    Menu,
    SetPattern(usize),
    /// `set:speed|stroke|depth|sensation`.
    Update(PatternUpdate),
}

fn parse_command(command: &str) -> Option<BleCommand> {
    let mut parts = command.split(':');
    let (cmd, action) = (parts.next()?, parts.next());
    let Some(action) = action else {
        error!("No action in command");
        return None;
    };
    match cmd {
        "set" => {
            let Some(value) = parts.next() else {
                error!("No value after set");
                return None;
            };
            let Ok(value) = value.parse::<u32>() else {
                error!("Could not parse set value");
                return None;
            };
            let normalized = value as f64 / 100.0;
            Some(match action {
                "speed" => BleCommand::Update(PatternUpdate::Speed(normalized)),
                "stroke" => BleCommand::Update(PatternUpdate::Stroke(normalized)),
                "depth" => BleCommand::Update(PatternUpdate::Depth(normalized)),
                // BLE sends 0–100; internal range is -1.0..1.0.
                "sensation" => BleCommand::Update(PatternUpdate::Sensation(normalized * 2.0 - 1.0)),
                "pattern" => BleCommand::SetPattern(value as usize),
                _ => {
                    error!("Invalid set command {}", action);
                    return None;
                }
            })
        }
        "go" => match action {
            "simplePenetration" | "strokeEngine" => Some(BleCommand::StartPatterns),
            "menu" => Some(BleCommand::Menu),
            _ => {
                error!("Unknown go action: {}", action);
                None
            }
        },
        _ => {
            error!("Unknown command: {}", cmd);
            None
        }
    }
}

/// Returns whether to reply `ok:`.
async fn apply_command(command: BleCommand, remote: &'static Remote) -> bool {
    let mode = remote.status().mode;
    match command {
        BleCommand::StartPatterns => start_patterns(remote).await,
        BleCommand::Menu => match mode {
            ModeKey::Custom(OssmMode::Patterns) => remote.switch(ModeKey::Idle).await.is_ok(),
            // Already stopped.
            ModeKey::Idle => true,
        },
        BleCommand::SetPattern(idx) => match remote.send(PatternEvent::Play(idx)).await {
            Ok(()) => {
                LAST_PATTERN.store(idx, Ordering::Relaxed);
                true
            }
            // The app only picks patterns while playing; outside pattern
            // mode there is nothing to change.
            Err(Rejected::NotAccepted) => true,
            Err(
                Rejected::NotAllowed
                | Rejected::Superseded
                | Rejected::TimedOut
                | Rejected::Invalid,
            ) => false,
        },
        BleCommand::Update(update) => match remote.send(update).await {
            Ok(()) => true,
            // Values sent outside pattern mode are dropped: pattern mode
            // starts at speed 0, so a dropped value can't make it faster.
            Err(Rejected::NotAccepted) => true,
            Err(
                Rejected::NotAllowed
                | Rejected::Superseded
                | Rejected::TimedOut
                | Rejected::Invalid,
            ) => false,
        },
    }
}

/// Enter pattern mode and make sure a pattern is playing, without
/// restarting one that already is. The app sends this twice on every
/// connect and every resume.
async fn start_patterns(remote: &'static Remote) -> bool {
    if remote.switch(OssmMode::Patterns).await.is_err() {
        return false;
    }
    match remote.status().engine {
        EnginePhase::Playing(_) | EnginePhase::Paused(_) | EnginePhase::Homing | EnginePhase::Manual => true,
        EnginePhase::Idle | EnginePhase::Ready => {
            let idx = LAST_PATTERN.load(Ordering::Relaxed);
            remote.send(PatternEvent::Play(idx)).await.is_ok()
        }
    }
}

pub fn is_ble_connected() -> bool {
    CONNECTED.load(Ordering::Acquire)
}
