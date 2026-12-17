//! The ESP-NOW packet the M5 remote and the machine exchange.
//!
//! One packet layout in both directions: the remote's `struct_message`
//! (`OSSM-M5-Remote`, `src/m5_protocol.h`), 36 bytes, little endian, C layout.
//! No ESP specifics here, so it is tested on the host (`tests/`).

use pattern_engine::pattern_list;
use zerocopy::{Immutable, IntoBytes, KnownLayout, TryFromBytes};

/// `target` of packets for the machine.
pub const OSSM_ID: i32 = 1;
/// `target` of packets for the remote.
pub const M5_ID: i32 = 99;
/// Size of a packet on air.
pub const PACKET_SIZE: usize = 36;

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, TryFromBytes, IntoBytes, Immutable, KnownLayout)]
#[repr(i32)]
pub enum M5Command {
    Conn = 0,
    Speed = 1,
    Depth = 2,
    Stroke = 3,
    Sensation = 4,
    Pattern = 5,
    TorqueF = 6,
    TorqueR = 7,
    Off = 10,
    On = 11,
    SetupDI = 12,
    SetupDIF = 13,
    Reboot = 14,

    CumSpeed = 20,
    CumTime = 21,
    CumSize = 22,
    CumAccel = 23,

    /// Select a pattern by its pattern engine index (value). Sent by remotes
    /// that know the engine's pattern list.
    PatternEngine = 30,

    Connect = 88,

    #[default]
    Heartbeat = 99,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, TryFromBytes, IntoBytes, Immutable, KnownLayout)]
#[repr(C)]
pub struct M5Packet {
    pub speed: f32,
    pub depth: f32,
    pub stroke: f32,
    pub sensation: f32,
    pub pattern: f32,
    pub rstate: bool,
    pub connected: bool,
    pub heartbeat: bool,
    pub _padding: bool,
    pub command: M5Command,
    pub value: f32,
    pub target: i32,
}

const _: () = assert!(core::mem::size_of::<M5Packet>() == PACKET_SIZE);

impl M5Packet {
    /// A packet as received. `None` for another size, an unknown command or
    /// a bool that is neither 0 nor 1. Copies, so the buffer may have any
    /// alignment.
    pub fn decode(data: &[u8]) -> Option<Self> {
        Self::try_read_from_bytes(data).ok()
    }

    /// The machine's heartbeat, also its answer when a remote pairs:
    /// `speed` = max velocity (mm/s), `depth` = usable travel (mm),
    /// `pattern` = the current pattern on the remote's original roller.
    ///
    /// `command` is [`HEARTBEAT_MARKER`], not `Heartbeat`: it tells the remote
    /// that this is ossm-rs.
    pub fn heartbeat(config: &RemoteConfig, current_engine_pattern: u32) -> Self {
        let remote_idx = engine_to_remote(current_engine_pattern).unwrap_or(0);
        Self {
            command: HEARTBEAT_MARKER,
            connected: true,
            target: M5_ID,
            speed: config.max_velocity_mm_s as f32,
            depth: travel_mm(config) as f32,
            pattern: remote_idx as f32,
            ..Default::default()
        }
    }

    /// Confirms `On` or `Off` to the remote.
    pub fn ack(command: M5Command) -> Self {
        Self {
            target: M5_ID,
            command,
            ..Default::default()
        }
    }
}

/// The command of the machine's heartbeat. The original protocol (OSSM-Stroke
/// and the upstream M5 remote: commands 0-7, 10-14, 20-23, 88, 99) has no 30,
/// so a remote that sees it knows the machine runs ossm-rs and takes
/// [`M5Command::PatternEngine`]; with any other heartbeat it keeps the
/// OSSM-Stroke behaviour. Remotes before 2.3.0 ignore the command of the
/// machine's packets except `On`/`Off`.
pub const HEARTBEAT_MARKER: M5Command = M5Command::PatternEngine;

#[derive(Debug, Clone, Copy)]
pub struct RemoteConfig {
    pub max_velocity_mm_s: f64,
    pub max_travel_mm: f64,
}

/// The usable travel: measured during homing if the board can, else configured.
pub fn travel_mm(config: &RemoteConfig) -> f64 {
    ossm::range::measured().map_or(config.max_travel_mm, |(min, max)| max - min)
}

/// The M5 remote's original pattern roller, in its order. Mapped to the
/// pattern engine by name, so the engine can add and reorder patterns.
/// Remotes that know the engine's list send [`M5Command::PatternEngine`]
/// with the engine index instead.
pub const REMOTE_PATTERNS: [&str; 8] = [
    "Simple Stroke",
    "Teasing Pounding",
    "Robo Stroke",
    "Half'n'Half",
    "Deeper",
    "Stop'n'Go",
    "Insist",
    "Knot",
];

/// Engine index of the pattern at `remote_idx` on the remote's original roller.
pub fn remote_to_engine(remote_idx: u32) -> Option<usize> {
    let name = REMOTE_PATTERNS.get(remote_idx as usize)?;
    pattern_list().iter().position(|meta| meta.name == *name)
}

/// Index on the remote's original roller of the engine pattern at `engine_idx`.
pub fn engine_to_remote(engine_idx: u32) -> Option<u32> {
    let name = pattern_list().get(engine_idx as usize)?.name;
    REMOTE_PATTERNS
        .iter()
        .position(|remote| *remote == name)
        .map(|idx| idx as u32)
}

/// A pattern index sent as `value`: a whole, non-negative number.
pub fn pattern_index(value: f32) -> Option<u32> {
    (value.is_finite() && value >= 0.0 && value == value as u32 as f32).then_some(value as u32)
}
