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

mod json;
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
/// Number of sockets the server needs from the network stack.
pub const SOCKETS: usize = MAX_CLIENTS;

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

/// Start serving on `stack`. Spawns [`MAX_CLIENTS`] connection tasks.
pub fn start(
    spawner: &Spawner,
    stack: Stack<'static>,
    motion: MotionObserver,
    patterns: &'static PatternSender,
    info: MachineInfo,
) {
    for id in 0..MAX_CLIENTS {
        spawner.must_spawn(server::connection_task(
            id,
            stack,
            motion.clone(),
            patterns,
            info,
        ));
    }
    spawner.must_spawn(server::status_task(stack));
    info!("Web telemetry started on port {}", HTTP_PORT);
}
