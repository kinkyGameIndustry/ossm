//! HTTP + WebSocket server streaming real-time motion telemetry.
//!
//! - `GET /`   a built-in live viewer in the style of the web simulator
//! - `GET /ws` (or any path with `Upgrade: websocket`) the telemetry stream
//!
//! The stream is read-only: the machine can not be controlled through it.
//! See `docs/websocket-telemetry.md` for the protocol.
//!
//! The platform brings up the network and hands over an [`embassy_net::Stack`];
//! this crate only serves it.
#![no_std]

extern crate alloc;

pub mod control;
mod json;
pub mod mdns;
mod server;

use embassy_executor::Spawner;
use embassy_net::Stack;
use log::info;
use ossm::{MotionLimits, MotionObserver};
use pattern_engine::PatternSender;

/// Maximum number of simultaneously connected clients (HTTP or WebSocket).
pub const MAX_CLIENTS: usize = 3;
/// TCP port of the server.
pub const HTTP_PORT: u16 = 80;
/// Number of sockets the server needs from the network stack: the clients
/// plus one for mDNS.
pub const SOCKETS: usize = MAX_CLIENTS + 1;

/// The 6 ASCII digits that unlock control over the WebSocket, see [`control`].
pub type ControlCode = [u8; 6];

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

/// Start serving on `stack`. Spawns [`MAX_CLIENTS`] connection tasks, and
/// answers mDNS queries for `<hostname>.local`. With a `control_code`,
/// clients that send it can control the machine (see [`control`]).
pub fn start(
    spawner: &Spawner,
    stack: Stack<'static>,
    motion: MotionObserver,
    patterns: &'static PatternSender,
    info: MachineInfo,
    hostname: &'static str,
    control_code: Option<ControlCode>,
) {
    for id in 0..MAX_CLIENTS {
        spawner.must_spawn(server::connection_task(
            id,
            stack,
            motion.clone(),
            patterns,
            info,
            control_code,
        ));
    }
    spawner.must_spawn(server::status_task(stack));
    spawner.must_spawn(mdns::mdns_task(stack, hostname));
    info!("Web telemetry started on port {}", HTTP_PORT);
}
