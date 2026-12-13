//! The position range after homing, when the board measured the rail.
//!
//! The [`MotionController`](crate::MotionController) starts with the range
//! from [`MotionLimits`](crate::MotionLimits). Boards that can find both ends
//! (see [`Board::measure_travel_mm`](crate::Board::measure_travel_mm)) give
//! the real length; the controller then keeps [`TRAVEL_MARGIN_MM`] from both
//! ends and publishes the range here for remotes and telemetry.

use core::sync::atomic::{AtomicU32, Ordering};

/// Distance kept from both ends of a measured rail (mm).
pub const TRAVEL_MARGIN_MM: f64 = 15.0;

// f32 bits; 0 = not measured
static MIN_MM: AtomicU32 = AtomicU32::new(0);
static MAX_MM: AtomicU32 = AtomicU32::new(0);

/// The measured range (min, max in mm), if the rail was measured.
pub fn measured() -> Option<(f64, f64)> {
    let max = f32::from_bits(MAX_MM.load(Ordering::Acquire));
    if max <= 0.0 {
        return None;
    }
    let min = f32::from_bits(MIN_MM.load(Ordering::Acquire));
    Some((min as f64, max as f64))
}

/// The range to use: the measured one, or `fallback` (min, max in mm).
pub fn current(fallback: (f64, f64)) -> (f64, f64) {
    measured().unwrap_or(fallback)
}

pub(crate) fn set(min_mm: f64, max_mm: f64) {
    MIN_MM.store((min_mm as f32).to_bits(), Ordering::Release);
    MAX_MM.store((max_mm as f32).to_bits(), Ordering::Release);
}
