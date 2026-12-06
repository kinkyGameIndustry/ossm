use crate::MotionChannels;
use crate::state::{MotionPhase, MotionSampleSubscriber, MotionState};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::pubsub::{self, Subscriber};

/// Read-only observer of motion state.
///
/// Produced by [`MotionChannels::split`](crate::MotionChannels::split) alongside
/// [`MotionSender`](crate::MotionSender) and
/// [`MotionReceiver`](crate::MotionReceiver). Anyone with a borrow of
/// the observer can read the current motion state and subscribe to
/// phase transitions, but cannot move the motor or service motion
/// commands.
///
/// Not publicly constructible. [`Clone`], since it can only read.
#[derive(Clone)]
pub struct MotionObserver {
    channels: &'static MotionChannels,
}

impl MotionObserver {
    pub(crate) fn new(channels: &'static MotionChannels) -> Self {
        Self { channels }
    }

    /// Read the current motion state (position, velocity, torque, phase).
    pub fn state(&self) -> MotionState {
        self.channels.motion_state.get()
    }

    /// Create an async subscriber that receives [`MotionPhase`] on every
    /// phase transition.
    ///
    /// Returns `Err` if all subscriber slots are in use.
    pub fn subscribe(
        &self,
    ) -> Result<Subscriber<'static, CriticalSectionRawMutex, MotionPhase, 1, 8, 0>, pubsub::Error>
    {
        self.channels.motion_state.phase_subscriber()
    }

    /// Subscribe to the [`MotionSample`](crate::MotionSample) published on
    /// every motion controller update, e.g. for real-time telemetry.
    ///
    /// Returns `Err` if all subscriber slots are in use.
    pub fn subscribe_samples(&self) -> Result<MotionSampleSubscriber, pubsub::Error> {
        self.channels.motion_state.sample_subscriber()
    }
}
