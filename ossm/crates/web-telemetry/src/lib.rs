//! HTTP + WebSocket server streaming real-time motion telemetry.
//!
//! - `GET /`   a built-in live viewer in the style of the web simulator
//! - `GET /ws` (or any path with `Upgrade: websocket`) the telemetry stream
//! - `POST /update` a new firmware image, see [`update`]
//!
//! Every WebSocket client must know the machine's access key: the session is
//! authenticated and encrypted (see [`secure`]). Clients that also know the
//! control code can control the machine (see [`control`]).
//! See `docs/websocket-telemetry.md` for the protocol.
//!
//! The platform brings up the network and hands over an [`embassy_net::Stack`];
//! this crate only serves it.
#![no_std]

extern crate alloc;

pub mod control;
pub mod diagnostics;
mod json;
pub mod mdns;
pub mod secure;
mod server;
pub mod update;

use embassy_executor::Spawner;
use embassy_net::Stack;
use log::info;
use ossm::{MotionLimits, MotionObserver};
type WebRemote = modes::RemoteHandle<modes::OssmMode>;
pub use secure::AccessKey;

/// Maximum number of simultaneously connected WebSocket clients.
pub const MAX_CLIENTS: usize = 3;
/// Simultaneous connections (HTTP or WebSocket). More than [`MAX_CLIENTS`],
/// so a browser can load the viewer while the WebSocket clients are
/// connected, including the page's own connection from before a reload.
pub const CONNECTIONS: usize = MAX_CLIENTS + 2;
/// TCP port of the server.
pub const HTTP_PORT: u16 = 80;
/// Number of sockets the server needs from the network stack: the
/// connections plus one for mDNS.
pub const SOCKETS: usize = CONNECTIONS + 1;

/// The 6 ASCII digits that unlock control over the WebSocket, see [`control`].
pub type ControlCode = [u8; 6];

/// What protects the WebSocket.
#[derive(Clone, Copy)]
pub struct Security {
    /// Clients must know it to connect, see [`secure`].
    pub key: AccessKey,
    /// Unlocks control, see [`control`]. `None` disables control.
    pub control_code: Option<ControlCode>,
    /// Fills a buffer with cryptographically secure random bytes.
    pub random: fn(&mut [u8]),
    /// Stores a new control code chosen by the controlling client (`code`
    /// message). `None`: the code can not be changed.
    pub change_code: Option<fn(&ControlCode) -> Result<(), &'static str>>,
}

/// Machine information sent to clients when they connect.
#[derive(Debug, Clone, Copy)]
pub struct MachineInfo {
    pub min_position_mm: f64,
    pub max_position_mm: f64,
    pub max_velocity_mm_s: f64,
    pub max_acceleration_mm_s2: f64,
    /// Motion controller update rate.
    pub update_interval_secs: f64,
}

impl MachineInfo {
    pub fn new(limits: &MotionLimits, update_interval_secs: f64) -> Self {
        Self {
            min_position_mm: limits.min_position_mm,
            max_position_mm: limits.max_position_mm,
            max_velocity_mm_s: limits.max_velocity_mm_s,
            max_acceleration_mm_s2: limits.max_acceleration_mm_s2,
            update_interval_secs,
        }
    }
}

/// Start serving on `stack`. Spawns [`CONNECTIONS`] connection tasks, and
/// answers mDNS queries for `<hostname>.local`.
pub fn start(
    spawner: &Spawner,
    stack: Stack<'static>,
    motion: MotionObserver,
    remote: &'static WebRemote,
    info: MachineInfo,
    hostname: &'static str,
    security: Security,
) {
    control::init(security.control_code, security.change_code);
    for id in 0..CONNECTIONS {
        spawner.must_spawn(server::connection_task(
            id,
            stack,
            motion.clone(),
            remote,
            info,
            security,
        ));
    }
    spawner.must_spawn(server::status_task(stack));
    spawner.must_spawn(mdns::mdns_task(stack, hostname));
    info!("Web telemetry started on port {}", HTTP_PORT);
}
