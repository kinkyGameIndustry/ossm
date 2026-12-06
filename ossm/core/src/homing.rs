//! Homing (calibration) progress, for status displays and telemetry.
//!
//! Updated by the [`MotionController`](crate::MotionController): homing finds
//! the machine's zero point, so positions are only meaningful while
//! [`HomingStatus::Homed`]. Disabling the motor loses it again.

use core::sync::atomic::{AtomicU8, AtomicU32, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum HomingStatus {
    /// Not homed since the motor was last enabled.
    NotHomed = 0,
    /// The homing sequence is running.
    Homing = 1,
    /// Homed: positions are relative to the found zero point.
    Homed = 2,
    /// The last homing sequence failed.
    Failed = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HomingInfo {
    pub status: HomingStatus,
    /// Successful homing sequences since boot.
    pub count: u32,
    /// Duration of the last successful homing sequence (ms), 0 before the first.
    pub last_duration_ms: u32,
}

static STATUS: AtomicU8 = AtomicU8::new(HomingStatus::NotHomed as u8);
static COUNT: AtomicU32 = AtomicU32::new(0);
static LAST_DURATION_MS: AtomicU32 = AtomicU32::new(0);

/// The current homing progress.
pub fn info() -> HomingInfo {
    HomingInfo {
        status: match STATUS.load(Ordering::Relaxed) {
            1 => HomingStatus::Homing,
            2 => HomingStatus::Homed,
            3 => HomingStatus::Failed,
            _ => HomingStatus::NotHomed,
        },
        count: COUNT.load(Ordering::Relaxed),
        last_duration_ms: LAST_DURATION_MS.load(Ordering::Relaxed),
    }
}

pub(crate) fn started() {
    STATUS.store(HomingStatus::Homing as u8, Ordering::Relaxed);
}

pub(crate) fn succeeded(duration_ms: u32) {
    LAST_DURATION_MS.store(duration_ms, Ordering::Relaxed);
    COUNT.fetch_add(1, Ordering::Relaxed);
    STATUS.store(HomingStatus::Homed as u8, Ordering::Relaxed);
}

pub(crate) fn failed() {
    STATUS.store(HomingStatus::Failed as u8, Ordering::Relaxed);
}

/// The motor was disabled: the zero point is no longer known. Keeps a failure.
pub(crate) fn lost() {
    let _ = STATUS.compare_exchange(
        HomingStatus::Homed as u8,
        HomingStatus::NotHomed as u8,
        Ordering::Relaxed,
        Ordering::Relaxed,
    );
}
