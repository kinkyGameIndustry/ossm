#![no_std]

use core::{
    cell::Cell,
    fmt::Write,
    sync::atomic::{AtomicBool, Ordering},
};

pub mod provisioning;

pub const CONNECTIONS_MAX: usize = 1;
pub const L2CAP_CHANNELS_MAX: usize = 2;
pub const MAX_COMMAND_LENGTH: usize = 64;
pub const MAX_STATE_LENGTH: usize = 128;
pub const MAX_PATTERN_LENGTH: usize = 1024;

use embassy_executor::Spawner;
use embassy_futures::select::{Either, select};
use embassy_time::{Duration, Ticker, Timer};
use esp_radio::ble::controller::BleConnector;
use heapless::String;
use log::{debug, error, info, warn};
use pattern_engine::{
    EnginePhase, PatternEvent, PatternSender, PatternState, PatternUpdate, pattern_description,
    pattern_list,
};
use static_cell::StaticCell;
use trouble_host::prelude::*;

const SERVICE_UUID: Uuid = uuid!("522b443a-4f53-534d-0001-420badbabe69");
const PRIMARY_COMMAND_UUID: Uuid = uuid!("522b443a-4f53-534d-1000-420badbabe69");
const SPEED_KNOB_UUID: Uuid = uuid!("522b443a-4f53-534d-1010-420badbabe69");
const CURRENT_STATE_UUID: Uuid = uuid!("522b443a-4f53-534d-2000-420badbabe69");
const PATTERN_LIST_UUID: Uuid = uuid!("522b443a-4f53-534d-3000-420badbabe69");
const PATTERN_DESCRIPTION_UUID: Uuid = uuid!("522b443a-4f53-534d-3010-420badbabe69");
const WIFI_CONFIG_UUID: Uuid = uuid!("522b443a-4f53-534d-4000-420badbabe69");
const WIFI_STATUS_UUID: Uuid = uuid!("522b443a-4f53-534d-4010-420badbabe69");
const CONTROL_CODE_UUID: Uuid = uuid!("522b443a-4f53-534d-4020-420badbabe69");
const ACCESS_KEY_UUID: Uuid = uuid!("522b443a-4f53-534d-4030-420badbabe69");

static CONNECTED: AtomicBool = AtomicBool::new(false);

macro_rules! mk_static {
    ($t:ty, $val:expr) => {{
        static STATIC_CELL: StaticCell<$t> = StaticCell::new();
        STATIC_CELL.init($val)
    }};
}

#[gatt_server]
struct Server {
    ossm_service: OssmService,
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

fn get_all_patterns_json() -> String<MAX_PATTERN_LENGTH> {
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

type BleStack = trouble_host::Stack<
    'static,
    ExternalController<BleConnector<'static>, 20>,
    DefaultPacketPool,
>;

pub fn start(
    spawner: &Spawner,
    connector: BleConnector<'static>,
    patterns: &'static PatternSender,
) {
    start_with(spawner, connector, patterns, |stack| stack);
}

/// Like [`start`], and lets paired remotes change the WiFi settings, see
/// [`provisioning`]. `rng` seeds the pairing keys and must be cryptographically
/// secure.
#[cfg(feature = "provisioning")]
pub fn start_with_provisioning<R: rand_core::RngCore + rand_core::CryptoRng>(
    spawner: &Spawner,
    connector: BleConnector<'static>,
    patterns: &'static PatternSender,
    rng: &mut R,
) {
    start_with(spawner, connector, patterns, |stack| {
        // "Just works" LE Secure Connections pairing: encrypts the link
        // against eavesdropping. The remote has no way to show or enter a code.
        stack
            .set_random_generator_seed(rng)
            .set_io_capabilities(IoCapabilities::NoInputNoOutput)
    });
}

fn start_with(
    spawner: &Spawner,
    connector: BleConnector<'static>,
    patterns: &'static PatternSender,
    configure: impl FnOnce(BleStack) -> BleStack,
) {
    let bt_controller: ExternalController<_, 20> = ExternalController::new(connector);

    let resources = mk_static!(HostResources<DefaultPacketPool, CONNECTIONS_MAX, L2CAP_CHANNELS_MAX>, HostResources::new());
    let stack = mk_static!(
        BleStack,
        configure(trouble_host::new(bt_controller, resources))
    );

    let Host {
        peripheral, runner, ..
    } = stack.build();

    spawner.must_spawn(ble_runner_task(runner));
    spawner.must_spawn(ble_events_task(stack, peripheral, patterns));

    info!("BLE remote tasks started, waiting for connection...");
}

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
    patterns: &'static PatternSender,
) {
    info!("Starting advertising and GATT service");
    let server = Server::new_with_config(GapConfig::Peripheral(PeripheralConfig {
        name: "OSSM",
        appearance: &appearance::motorized_device::GENERIC_MOTORIZED_DEVICE,
    }))
    .unwrap();

    loop {
        match advertise("OSSM-rs", &mut peripheral).await {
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

                // Only sessions that controlled the machine stop it when they
                // end, so e.g. a remote changing the WiFi settings does not.
                let controlled = Cell::new(false);
                let events = gatt_events_task(&server, &gatt_connection, patterns, &controlled);
                let notify = state_notifications(&server, &gatt_connection, patterns);

                match select(events, notify).await {
                    Either::First(res) => {
                        if let Err(err) = res {
                            error!("[gatt] error in events task: {:?}", err);
                        }
                    }
                    Either::Second(res) => match res {
                        Ok(()) => info!("[gatt] notify task ended cleanly"),
                        Err(err) => error!("[gatt] error in notify task: {:?}", err),
                    },
                }

                if controlled.get() {
                    patterns.send(PatternEvent::Stop);
                    info!("BLE session ended, stopping engine");
                } else {
                    info!("BLE session ended");
                }
            }
            Err(err) => {
                error!("[adv] error: {:?}", err);
            }
        }
    }
}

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
    patterns: &'static PatternSender,
    controlled: &Cell<bool>,
) -> Result<(), Error> {
    let reason = loop {
        match connection.next().await {
            GattConnectionEvent::Disconnected { reason } => break reason,
            GattConnectionEvent::Gatt { event } => {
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
                            let engine_state = patterns.phase();
                            let input = patterns.state();
                            let state_json = state_to_json(engine_state, &input);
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

                        process_command(&command, server, patterns);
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

/// Create an advertiser to use to connect to a BLE Central, and wait for it to connect.
async fn advertise<'values, 'server, C: Controller>(
    name: &'values str,
    peripheral: &mut Peripheral<'values, C, DefaultPacketPool>,
) -> Result<Connection<'values, DefaultPacketPool>, BleHostError<C::Error>> {
    let uuid: [u8; 16] = SERVICE_UUID
        .as_raw()
        .try_into()
        .expect("Service UUID incorrect");

    let mut advertiser_data = [0; 31];
    let len = AdStructure::encode_slice(
        &[
            AdStructure::Flags(LE_GENERAL_DISCOVERABLE | BR_EDR_NOT_SUPPORTED),
            AdStructure::ServiceUuids128(&[uuid]),
            AdStructure::CompleteLocalName(name.as_bytes()),
        ],
        &mut advertiser_data[..],
    )?;
    let advertiser = peripheral
        .advertise(
            &Default::default(),
            Advertisement::ConnectableScannableUndirected {
                adv_data: &advertiser_data[..len],
                scan_data: &[],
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
    patterns: &'static PatternSender,
) -> Result<(), Error> {
    let mut sub = patterns
        .subscribe()
        .expect("No state subscriber slots available");
    let mut heartbeat = Ticker::every(Duration::from_secs(1));
    let mut old_state: (EnginePhase, PatternState) = (EnginePhase::Idle, PatternState::DEFAULT);
    loop {
        let engine_state = match select(sub.next_message_pure(), heartbeat.next()).await {
            Either::First(state) => state,
            Either::Second(_) => patterns.phase(),
        };

        let input = patterns.state();
        if old_state != (engine_state, input) {
            let state_json = state_to_json(engine_state, &input);
            debug!("Notify State: {}", state_json);
            server
                .ossm_service
                .current_state
                .notify(connection, &state_json)
                .await?;
            old_state = (engine_state, input);
        }
    }
}

fn state_to_json(state: EnginePhase, input: &PatternState) -> String<MAX_STATE_LENGTH> {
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
    let speed = (input.speed * 100.0) as u32;
    let stroke = (input.stroke * 100.0) as u32;
    let depth = (input.depth * 100.0) as u32;
    // Map internal -1.0..1.0 back to BLE protocol 0–100.
    let sensation = ((input.sensation + 1.0) * 50.0) as u32;
    let _ = write!(
        out,
        r#"{{"state":"{state_str}","speed":{speed},"stroke":{stroke},"sensation":{sensation},"depth":{depth},"pattern":{idx},"patternName":"{pattern_name}"}}"#,
    );
    out
}

fn process_command(
    command: &String<MAX_COMMAND_LENGTH>,
    server: &Server<'_>,
    patterns: &'static PatternSender,
) {
    info!("BLE Command {}", command);

    let mut split_command = command.split(":");

    let mut fail = false;

    if let Some(cmd) = split_command.next() {
        if let Some(action) = split_command.next() {
            match cmd {
                "set" => {
                    if let Some(value) = split_command.next() {
                        if let Ok(value) = value.parse::<u32>() {
                            let normalized = value as f64 / 100.0;
                            match action {
                                "speed" => patterns.update(PatternUpdate::Speed(normalized)),
                                "stroke" => patterns.update(PatternUpdate::Stroke(normalized)),
                                "depth" => patterns.update(PatternUpdate::Depth(normalized)),
                                // BLE sends 0–100; internal range is -1.0..1.0.
                                "sensation" => patterns.update(PatternUpdate::Sensation(
                                    normalized * 2.0 - 1.0,
                                )),
                                "pattern" => patterns.send(PatternEvent::Play(value as usize)),
                                _ => {
                                    error!("Invalid set command {}", action);
                                    fail = true;
                                }
                            }
                        } else {
                            error!("Could not parse set value");
                            fail = true;
                        };
                    } else {
                        error!("No value after set");
                        fail = true;
                    }
                }
                "go" => match action {
                    "simplePenetration" | "strokeEngine" => patterns.send(PatternEvent::Play(0)),
                    "menu" => patterns.send(PatternEvent::Stop),
                    _ => {
                        error!("Unknown go action: {}", action);
                        fail = true;
                    }
                },
                _ => {
                    error!("Unknown command: {}", cmd);
                    fail = true;
                }
            }
        } else {
            error!("No action in command");
            fail = true;
        }
    } else {
        error!("Invalid command");
        fail = true;
    }

    let mut response_str: String<MAX_COMMAND_LENGTH> = String::new();
    if fail {
        response_str.write_str("fail:").expect("Should always fit");
        if response_str.write_str(command.as_str()).is_err() {
            response_str
                .write_str("overflow")
                .expect("Should always fit");
        }
    } else {
        response_str.write_str("ok:").expect("Should always fit");
        if response_str.write_str(command.as_str()).is_err() {
            response_str
                .write_str("overflow")
                .expect("Should always fit");
        }
    }
    if let Err(err) = server.set(&server.ossm_service.primary_command, &response_str) {
        error!("Failed to write the response to a set command {:?}", err);
    }
}

pub fn is_ble_connected() -> bool {
    CONNECTED.load(Ordering::Acquire)
}
