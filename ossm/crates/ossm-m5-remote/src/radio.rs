//! ESP-NOW tasks: receive packets, pair remotes, send heartbeats and acks.

use embassy_executor::Spawner;
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::mutex::Mutex;
use embassy_time::{Duration, Instant, Ticker};
use esp_radio::esp_now::{EspNowManager, EspNowReceiver, EspNowSender, PeerInfo};
use log::{debug, error, info, warn};
use static_cell::StaticCell;
use zerocopy::IntoBytes;

use crate::LINK;
use crate::handler::{Remote, adds_peer, handle_packet};
use crate::protocol::{M5Command, M5Packet, RemoteConfig};

/// ESP-NOW keeps at most 20 peers.
const MAX_PEERS: usize = 20;

pub fn start(
    spawner: &Spawner,
    manager: &'static EspNowManager<'static>,
    sender: &'static Mutex<NoopRawMutex, EspNowSender<'static>>,
    receiver: EspNowReceiver<'static>,
    remote: Remote,
    config: RemoteConfig,
) {
    static REMOTE: StaticCell<Remote> = StaticCell::new();
    let remote = &*REMOTE.init(remote);
    spawner
        .spawn(receiver_task(manager, sender, receiver, remote, config))
        .unwrap();
    spawner
        .spawn(heartbeat_send_task(manager, sender, config))
        .unwrap();
    spawner.spawn(heartbeat_check_task(remote)).unwrap();

    info!("ESP-NOW remote tasks started, waiting for connection...");
}

#[embassy_executor::task]
async fn receiver_task(
    manager: &'static EspNowManager<'static>,
    sender: &'static Mutex<NoopRawMutex, EspNowSender<'static>>,
    mut receiver: EspNowReceiver<'static>,
    remote: &'static Remote,
    config: RemoteConfig,
) {
    info!("ESP-NOW receiver task started");

    loop {
        let r = receiver.receive_async().await;
        let Some(packet) = M5Packet::decode(r.data()) else {
            error!("Failed to parse M5 packet ({} bytes)", r.data().len());
            continue;
        };

        let now = Instant::now().as_millis();
        if let Some(ack) = handle_packet(remote, &LINK, &packet, &config, now).await {
            send_to_peers(manager, sender, &M5Packet::ack(ack)).await;
        }

        // Pairing: a remote the machine does not know yet (it searches by
        // broadcast, or it paired before the machine restarted) becomes a
        // peer and gets a heartbeat to confirm.
        if adds_peer(&packet, manager.peer_exists(&r.info.src_address)) {
            let peer = PeerInfo {
                interface: esp_radio::esp_now::EspNowWifiInterface::Sta,
                peer_address: r.info.src_address,
                lmk: None,
                channel: None,
                encrypt: false,
            };
            match manager.add_peer(peer) {
                Ok(()) => {
                    info!("Added new peer {:?}", r.info.src_address);
                    let heartbeat = M5Packet::heartbeat(&config, LINK.current_pattern());
                    send(sender, &peer.peer_address, &heartbeat).await;
                }
                Err(err) => warn!("Could not add peer {:?}: {:?}", r.info.src_address, err),
            }
        }
    }
}

#[embassy_executor::task]
async fn heartbeat_send_task(
    manager: &'static EspNowManager<'static>,
    sender: &'static Mutex<NoopRawMutex, EspNowSender<'static>>,
    config: RemoteConfig,
) {
    info!("ESP-NOW heartbeat send task started");

    let mut ticker = Ticker::every(Duration::from_millis(5000));

    loop {
        ticker.next().await;
        let heartbeat = M5Packet::heartbeat(&config, LINK.current_pattern());
        send_to_peers(manager, sender, &heartbeat).await;
    }
}

#[embassy_executor::task]
async fn heartbeat_check_task(remote: &'static Remote) {
    info!("ESP-NOW heartbeat check task started");

    let mut ticker = Ticker::every(Duration::from_millis(1000));

    loop {
        ticker.next().await;
        match LINK.check_heartbeat(Instant::now().as_millis()) {
            Some(false) => {
                info!("Remote disconnected, heartbeat lost");
                remote.lost().await;
            }
            Some(true) => info!("Remote connected"),
            None => {}
        }
    }
}

/// Every paired remote: with two remotes, both see the machine and its
/// on/off state.
async fn send_to_peers(
    manager: &'static EspNowManager<'static>,
    sender: &'static Mutex<NoopRawMutex, EspNowSender<'static>>,
    packet: &M5Packet,
) {
    let mut peers = [[0u8; 6]; MAX_PEERS];
    let mut count = 0;
    // Unicast peers only (ESP-IDF skips the broadcast address)
    let mut next = manager.fetch_peer(true);
    while let Ok(peer) = next {
        if count == MAX_PEERS || peers[..count].contains(&peer.peer_address) {
            break;
        }
        peers[count] = peer.peer_address;
        count += 1;
        next = manager.fetch_peer(false);
    }
    for address in &peers[..count] {
        send(sender, address, packet).await;
    }
}

async fn send(
    sender: &'static Mutex<NoopRawMutex, EspNowSender<'static>>,
    address: &[u8; 6],
    packet: &M5Packet,
) {
    let mut sender = sender.lock().await;
    if let Err(err) = sender.send_async(address, packet.as_bytes()).await {
        // A remote that was switched off stays a peer: no error every 5 s for it
        if packet.command == M5Command::Heartbeat {
            debug!("Could not send heartbeat to {:?}: {}", address, err);
        } else {
            warn!("Could not send {:?} to {:?}: {}", packet.command, address, err);
        }
    }
}
