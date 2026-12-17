use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_sync::signal::Signal;

pub(crate) type MoveChannel = Channel<CriticalSectionRawMutex, MotionCommand, 1>;
pub(crate) type StateChannel = Channel<CriticalSectionRawMutex, StateCommand, 1>;
pub(crate) type StateResponseSignal = Signal<CriticalSectionRawMutex, StateResponse>;
pub(crate) type MoveResponseSignal = Signal<CriticalSectionRawMutex, Result<(), Cancelled>>;

#[derive(Debug, Clone, Copy)]
pub struct MotionCommand {
    /// Target position as a fraction of the machine range (0.0–1.0).
    pub position: f64,
    /// Velocity as a fraction of max velocity (0.0–1.0).
    pub speed: f64,
    /// Jerk modifies motion profile between smooth and choppy (0.0-1.0)
    pub jerk: f64,
    /// Torque limit as a fraction (0.0–1.0). `None` uses the motor default.
    pub torque: Option<f64>,
    /// Replace the target of a move in progress right away, however little of
    /// it is left. Manual control (a finger or mouse dragging the position)
    /// needs this: its moves are short, and otherwise a new target would wait
    /// until the current move has finished, which makes following stutter.
    pub retarget: bool,
    /// Acceleration limit as a fraction of the machine's (0.0–1.0). `None`
    /// uses the machine maximum. Manual control uses less: following quick
    /// back-and-forth hand movements at full acceleration can make the belt
    /// skip. An explicit limit is also reached quickly (see `motion.rs`),
    /// instead of with the speed-based jerk of patterns.
    pub acceleration: Option<f64>,
    /// Velocity at the target, signed, in position fractions per second
    /// (capped at `speed`). 0 stops there. Manual control passes the hand's
    /// velocity, so the rod glides through a stream of targets instead of
    /// stopping at each one.
    pub arrival_velocity: f64,
    /// Shortest time the move may take (seconds). Manual control makes each
    /// move last a little longer than the interval between its targets, so
    /// the next target always arrives before the rod has to slow down.
    pub min_duration: Option<f64>,
}

impl MotionCommand {
    pub fn clamped(self) -> Self {
        Self {
            position: self.position.clamp(0.0, 1.0),
            speed: self.speed.clamp(0.0, 1.0),
            jerk: self.jerk.clamp(0.0, 1.0),
            torque: self.torque.map(|t| t.clamp(0.0, 1.0)),
            retarget: self.retarget,
            acceleration: self.acceleration.map(|a| a.clamp(0.0, 1.0)),
            arrival_velocity: if self.arrival_velocity.is_finite() { self.arrival_velocity.clamp(-10.0, 10.0) } else { 0.0 },
            min_duration: self.min_duration.filter(|d| d.is_finite()).map(|d| d.clamp(0.0, 1.0)),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum StateCommand {
    Enable,
    Disable,
    Home,
    Pause,
    EndTorque,
    Resume,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StateResponse {
    Completed,
    InvalidTransition,
    /// A board-level fault occurred while processing the command.
    Fault,
}

/// Returned when an in-flight move is cancelled by a state command (e.g. disable, home).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cancelled;
