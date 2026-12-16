//! Following-error supervision for boards with absolute position feedback.
use core::cell::Cell;
use embassy_sync::blocking_mutex::{Mutex, raw::CriticalSectionRawMutex};
use num_traits::float::Float;

/// Initial Torque tuning, expressed as fractions of machine limits. Scale
/// acceleration with available output and speed with its square root so
/// v²/(2a) stays roughly constant. This is not a measured force model.
pub(crate) fn motion_caps(output: f64) -> (f64, f64) {
    // Match whole slider percentages even after a round trip through f32.
    let speed_pct = Float::floor(50.0 * Float::sqrt(output) + 1e-5);
    (speed_pct / 100.0, 0.10 * output)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub output_pct: u16,
    pub speed_mm_s: u16,
    pub acceleration_mm_s2: u16,
    pub error_mm: u16,
    pub stall_ms: u16,
}

impl Settings {
    pub const DEFAULT: Self = Self {
        output_pct: 100,
        speed_mm_s: 20,
        acceleration_mm_s2: 100,
        error_mm: 6,
        stall_ms: 500,
    };

    pub fn valid(self) -> bool {
        (5..=100).contains(&self.output_pct)
            && (5..=40).contains(&self.speed_mm_s)
            && (50..=300).contains(&self.acceleration_mm_s2)
            && (2..=10).contains(&self.error_mm)
            && (250..=1000).contains(&self.stall_ms)
    }
}

// One machine per controller. A new configuration takes effect at the next enable.
static SETTINGS: Mutex<CriticalSectionRawMutex, Cell<Settings>> =
    Mutex::new(Cell::new(Settings::DEFAULT));

pub fn settings() -> Settings {
    SETTINGS.lock(Cell::get)
}

pub fn configure(settings: Settings) -> bool {
    if !settings.valid() {
        return false;
    }
    SETTINGS.lock(|cell| cell.set(settings));
    true
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Feedback {
    pub position_mm: f64,
    pub error_mm: f64,
    pub current_a: Option<f32>,
    pub recovering: bool,
}

#[derive(Debug)]
pub(crate) struct Recovery {
    pub goal: f64,
    pub command: f64,
    pub speed: f64,
    pub max_speed: f64,
    pub acceleration: f64,
    pub acceleration_now: f64,
    last_us: u64,
    start_us: u64,
    progress_us: u64,
    best_remaining: f64,
    settled: u8,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Step {
    Follow,
    Settled,
    Turn,
    Timeout,
    Invalid,
}

impl Recovery {
    pub fn new(goal: f64, actual: f64, speed: f64, accel: f64, now: u64) -> Self {
        Self {
            goal,
            command: actual,
            speed: 0.0,
            max_speed: speed,
            acceleration: accel,
            acceleration_now: 0.0,
            last_us: now,
            start_us: now,
            progress_us: now,
            best_remaining: (goal - actual).abs(),
            settled: 0,
        }
    }

    /// The goal is the last setpoint before slipping. The normal planner stays
    /// frozen. Never integrate elapsed backlog or accumulate lead against a load.
    pub fn advance(&mut self, actual: f64, now: u64, stall_ms: u16) -> Step {
        let dt = (now - self.last_us).min(10_000) as f64 / 1e6;
        self.last_us = now;
        let old_speed = self.speed;
        let error = self.goal - actual;
        if error.abs() + 0.2 <= self.best_remaining {
            self.best_remaining = error.abs();
            self.progress_us = now;
        }
        let lag = (self.command - actual).abs();
        if !actual.is_finite() || lag > 30.0 {
            return Step::Invalid;
        }
        if now - self.start_us >= 5_000_000 {
            return Step::Timeout;
        }
        if now - self.progress_us >= u64::from(stall_ms) * 1000 {
            return Step::Turn;
        }
        // Yield to repeated displacement. Rebase the next command without
        // resetting either watchdog or accumulating a demand against the load.
        if lag > 1.0 {
            self.command = actual;
            self.speed = 0.0;
            self.acceleration_now = 0.0;
            self.settled = 0;
            return Step::Follow;
        }
        if error.abs() <= 0.25 && (self.goal - self.command).abs() <= 0.1 {
            self.settled += 1;
            self.acceleration_now = 0.0;
            self.speed = 0.0;
            self.command = self.goal;
            return if self.settled >= 5 {
                Step::Settled
            } else {
                Step::Follow
            };
        }
        self.settled = 0;
        let remaining = self.goal - self.command;
        let braking_speed = Float::sqrt(2.0 * self.acceleration * remaining.abs());
        let speed = (self.speed.abs() + self.acceleration * dt)
            .min(self.max_speed)
            .min(braking_speed);
        let step = (speed * dt).min(remaining.abs()).copysign(remaining);
        if (self.command + step - actual).abs() <= 1.0 {
            self.command += step;
            self.speed = speed.copysign(step);
        } else {
            self.speed = 0.0;
        }
        self.acceleration_now = if dt > 0.0 {
            (self.speed - old_speed) / dt
        } else {
            0.0
        };
        Step::Follow
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn torque_caps_scale_with_output() {
        let cases = [(0, 0), (5, 11), (10, 15), (25, 25), (40, 31), (50, 35), (75, 43), (100, 50)];
        for (pct, speed) in cases {
            let (v, a) = motion_caps(f64::from(pct) / 100.0);
            assert_eq!(v, f64::from(speed) / 100.0);
            assert!((a - f64::from(pct) / 1000.0).abs() < 1e-10);
        }
        let mut last = (0.0, 0.0);
        for sensation in -100..=100 {
            let caps = motion_caps((f64::from(sensation as f32 / 100.0) + 1.0) / 2.0);
            assert!(caps.0 >= last.0 && caps.1 >= last.1);
            last = caps;
        }
    }

    #[test]
    fn recovers_both_ways_without_replaying_the_gap() {
        for sign in [1.0, -1.0] {
            let mut r = Recovery::new(66.3, 66.3 - sign * 22.1, 20.0, 100.0, 0);
            let mut settled = false;
            for i in 1..200 {
                let previous = r.command;
                let speed = r.speed.abs();
                let step = r.advance(previous, i * 10_000, 500);
                assert!(matches!(step, Step::Follow | Step::Settled));
                assert!(r.speed.abs() <= speed + 1.00001);
                assert!(((r.command - previous) * sign) >= -1e-8);
                assert!((r.command - previous).abs() <= 0.20001);
                if step == Step::Settled {
                    settled = true;
                    break;
                }
            }
            assert!(settled);
            assert_eq!(r.command, r.goal);
        }
    }

    #[test]
    fn stuck_motor_never_builds_a_new_position_debt() {
        let mut r = Recovery::new(66.3, 44.2, 20.0, 100.0, 0);
        for i in 1..50 {
            assert_eq!(r.advance(44.2, i * 10_000, 500), Step::Follow);
            assert!(r.command - 44.2 <= 1.0);
        }
        assert_eq!(r.advance(44.2, 500_000, 500), Step::Turn);
    }

    #[test]
    fn second_push_or_late_sample_does_not_accelerate() {
        let mut r = Recovery::new(66.3, 44.2, 20.0, 100.0, 0);
        assert_eq!(r.advance(44.2, 110_000, 500), Step::Follow);
        assert!(r.command < 44.211);
        assert_eq!(r.advance(40.0, 120_000, 500), Step::Follow);
        assert_eq!((r.command, r.speed), (40.0, 0.0));
        assert_eq!(r.advance(38.0, 500_000, 500), Step::Turn);
    }

    #[test]
    fn yielding_cannot_hide_a_timeout_or_invalid_encoder_jump() {
        let mut r = Recovery::new(66.3, 44.2, 20.0, 100.0, 0);
        assert_eq!(r.advance(44.2, 5_000_000, 500), Step::Timeout);
        assert_eq!(r.advance(90.0, 5_010_000, 500), Step::Invalid);
    }
}
