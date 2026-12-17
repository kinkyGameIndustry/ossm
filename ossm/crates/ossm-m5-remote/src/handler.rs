//! What the machine does with a packet from the M5 remote. No ESP specifics,
//! so a session is simulated on the host (`tests/`).

use core::sync::atomic::{AtomicBool, Ordering};

use log::{info, warn};
use modes::{OssmMode, Rejected, RemoteHandle};
use pattern_engine::{EnginePhase, PatternEvent, PatternUpdate, pattern_list};
use portable_atomic::{AtomicU32, AtomicU64};

use crate::protocol::{
    M5Command, M5Packet, OSSM_ID, RemoteConfig, pattern_index, remote_to_engine, travel_mm,
};

pub type Remote = RemoteHandle<OssmMode>;

/// Without a heartbeat for this long the remote counts as gone (it sends
/// one every 5 s).
pub const MAX_NO_REMOTE_HEARTBEAT_MS: u64 = 10_000;

/// The link to the remotes: when one was last heard and the selected pattern.
pub struct LinkState {
    last_heartbeat_ms: AtomicU64,
    connected: AtomicBool,
    current_pattern: AtomicU32,
}

impl LinkState {
    pub const fn new() -> Self {
        Self {
            last_heartbeat_ms: AtomicU64::new(0),
            connected: AtomicBool::new(false),
            current_pattern: AtomicU32::new(0),
        }
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Acquire)
    }

    pub fn current_pattern(&self) -> u32 {
        self.current_pattern.load(Ordering::Acquire)
    }

    pub fn set_current_pattern(&self, idx: u32) {
        self.current_pattern.store(idx, Ordering::Release);
    }

    /// Call about once a second. `Some(false)` when the heartbeat was just
    /// lost (the machine must pause), `Some(true)` when it just came.
    pub fn check_heartbeat(&self, now_ms: u64) -> Option<bool> {
        let last = self.last_heartbeat_ms.load(Ordering::Acquire);
        let was_connected = self.connected.load(Ordering::Acquire);
        let is_connected =
            last > 0 && now_ms.saturating_sub(last) <= MAX_NO_REMOTE_HEARTBEAT_MS;
        self.connected.store(is_connected, Ordering::Release);
        (was_connected != is_connected).then_some(is_connected)
    }
}

impl Default for LinkState {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether a packet from a sender the machine does not know yet makes it a
/// peer, so the machine answers it (heartbeats and On/Off acks).
///
/// Broadcast or not: a remote that paired before the machine restarted sends
/// to the machine's address directly, and must get its answers again.
pub fn adds_peer(packet: &M5Packet, peer_known: bool) -> bool {
    packet.target == OSSM_ID && !peer_known
}

/// Apply a packet from the remote. Returns the ack to send to the remotes,
/// if any. `now_ms`: a monotonic clock, for the heartbeat.
pub async fn handle_packet(
    remote: &Remote,
    link: &LinkState,
    packet: &M5Packet,
    config: &RemoteConfig,
    now_ms: u64,
) -> Option<M5Command> {
    if packet.target != OSSM_ID {
        return None;
    }
    match packet.command {
        M5Command::On => {
            // The remote treats the ack as the machine's on/off state,
            // so only ack once something is actually playing.
            let current = link.current_pattern() as usize;
            info!("Playing pattern {}", current);
            match turn_on(remote, current).await {
                Ok(()) => return Some(M5Command::On),
                Err(rejected) => info!("Not turning on: {:?}", rejected),
            }
        }
        M5Command::Off => {
            // Stopped either way, so the remote may always show off.
            let _ = remote.send(PatternEvent::Pause).await;
            info!("Paused");
            return Some(M5Command::Off);
        }
        M5Command::Speed => {
            let velocity = (packet.value as f64) / config.max_velocity_mm_s;
            update(remote, PatternUpdate::Speed(velocity)).await;
        }
        M5Command::Depth => {
            let depth = (packet.value as f64) / travel_mm(config);
            update(remote, PatternUpdate::Depth(depth)).await;
        }
        M5Command::Stroke => {
            let stroke = (packet.value as f64) / travel_mm(config);
            update(remote, PatternUpdate::Stroke(stroke)).await;
        }
        M5Command::Sensation => {
            // Remote sends -100..100; pattern engine expects -1.0..1.0
            let sensation = (packet.value as f64) / 100.0;
            update(remote, PatternUpdate::Sensation(sensation)).await;
        }
        M5Command::Pattern => match pattern_index(packet.value).and_then(remote_to_engine) {
            Some(engine_idx) => select_pattern(remote, link, engine_idx).await,
            None => warn!("Unknown remote pattern {}", packet.value),
        },
        M5Command::PatternEngine => match pattern_index(packet.value) {
            Some(idx) if (idx as usize) < pattern_list().len() => {
                select_pattern(remote, link, idx as usize).await
            }
            _ => warn!("Unknown pattern {}", packet.value),
        },
        M5Command::Heartbeat => {
            // Never 0, which means "never heard"
            link.last_heartbeat_ms.store(now_ms.max(1), Ordering::Release);
        }
        // Not supported by this firmware: torque setup, interactive depth
        // setup, reboot and the EJECT add-on
        _ => {}
    }
    None
}

/// Invalid updates like NaN are known here but there is no
/// way to tell the remote, a warn is the best we can do.
async fn update(remote: &Remote, update: PatternUpdate) {
    if remote.send(update).await == Err(Rejected::Invalid) {
        warn!("Ignored M5 update: {:?}", update);
    }
}

/// Enter pattern mode if needed and play `pattern`, resuming it if
/// paused.
async fn turn_on(remote: &Remote, pattern: usize) -> Result<(), Rejected> {
    remote.switch(OssmMode::Patterns).await?;
    remote.send(PatternEvent::Play(pattern)).await
}

async fn select_pattern(remote: &Remote, link: &LinkState, engine_idx: usize) {
    link.set_current_pattern(engine_idx as u32);
    // Both the legacy roller and direct indices select silently while off.
    if matches!(remote.status().engine, EnginePhase::Playing(_)) {
        info!("Switching to pattern {}", pattern_list()[engine_idx].name);
        let _ = remote.send(PatternEvent::Play(engine_idx)).await;
    }
}
