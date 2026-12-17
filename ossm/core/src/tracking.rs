//! Following-error supervision for boards with absolute position feedback,
//! and what the Torque pattern does when it meets resistance.
//!
//! Only the Torque pattern (moves with an explicit output fraction) is
//! supervised. A resistance event is a position error of at least
//! [`Settings::error_mm`] after which the drive makes no progress for
//! [`Settings::detect_ms`]. Each event starts a cycle:
//!
//! 1. **Give way**: move [`Settings::give_mm`] against the direction of travel.
//! 2. **Hold** the position for [`Settings::hold_ms`].
//! 3. **Retry** towards the original target at [`Settings::retry_speed_mm_s`]
//!    with the [`RetryForce`], never above the Force (Sensation) output.
//!
//! Blocked again, the cycle repeats until [`Settings::attempts`] retries are
//! used, then [`After`] decides. Passing ends the cycle.
use core::cell::Cell;
use embassy_sync::blocking_mutex::{Mutex, raw::CriticalSectionRawMutex};
use embassy_sync::signal::Signal;
use num_traits::float::Float;

/// Initial Torque tuning, expressed as fractions of machine limits. Scale
/// acceleration with available output and speed with its square root so
/// v²/(2a) stays roughly constant. This is not a measured force model.
pub(crate) fn motion_caps(output: f64) -> (f64, f64) {
    // Match whole slider percentages even after a round trip through f32.
    let speed_pct = Float::floor(50.0 * Float::sqrt(output) + 1e-5);
    (speed_pct / 100.0, 0.10 * output)
}

/// Output of a retry, relative to the Force setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RetryForce {
    /// 70% of Force.
    Softer,
    /// Force.
    Same,
    /// From 50% up to Force, in steps.
    Build,
}

impl RetryForce {
    pub fn name(self) -> &'static str {
        match self {
            Self::Softer => "softer",
            Self::Same => "same",
            Self::Build => "build",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        [Self::Softer, Self::Same, Self::Build].into_iter().find(|v| v.name() == name)
    }
}

/// What happens after the last retry was blocked too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum After {
    /// Keep the pattern but turn 5 mm before the blocked point.
    Shorter,
    /// Turn around and continue the pattern.
    Reverse,
    /// Pause the pattern, like the Pause button.
    Pause,
}

impl After {
    pub fn name(self) -> &'static str {
        match self {
            Self::Shorter => "shorter",
            Self::Reverse => "reverse",
            Self::Pause => "pause",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        [Self::Shorter, Self::Reverse, Self::Pause].into_iter().find(|v| v.name() == name)
    }
}

/// `attempts` at this value means: keep trying.
pub const KEEP_TRYING: u8 = 6;
/// A shortened stroke turns this far before the blocked point (mm).
pub const SHORTER_MARGIN_MM: f64 = 5.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// Motor output ceiling for Torque (5–100%).
    pub output_pct: u16,
    /// Acceleration while giving way, retrying and recovering (50–300 mm/s²).
    pub acceleration_mm_s2: u16,
    /// Position error that starts supervision (2–10 mm).
    pub error_mm: u16,
    /// Distance to give way (0–40 mm). 0 stays where pushed.
    pub give_mm: u16,
    /// Time to hold before a retry (0–5000 ms, in steps of 100 ms).
    pub hold_ms: u16,
    /// Retries per resistance event (1–5), [`KEEP_TRYING`] for no limit.
    pub attempts: u8,
    /// Speed while giving way (10–120 mm/s).
    pub give_speed_mm_s: u16,
    /// Speed of a retry, and of recovery and the turn probe (5–60 mm/s).
    pub retry_speed_mm_s: u16,
    pub retry_force: RetryForce,
    pub after: After,
    /// With [`After::Shorter`], move the turn point this much further each
    /// stroke until the full stroke is back (0–10 mm).
    pub creep_mm: u16,
    /// Time without progress that counts as blocked (100–1000 ms).
    pub detect_ms: u16,
}

impl Settings {
    /// The "Balanced" profile of the viewer.
    pub const DEFAULT: Self = Self {
        output_pct: 100,
        acceleration_mm_s2: 100,
        error_mm: 6,
        give_mm: 12,
        hold_ms: 1000,
        attempts: 3,
        give_speed_mm_s: 60,
        retry_speed_mm_s: 25,
        retry_force: RetryForce::Same,
        after: After::Shorter,
        creep_mm: 0,
        detect_ms: 300,
    };

    pub fn valid(self) -> bool {
        (5..=100).contains(&self.output_pct)
            && (50..=300).contains(&self.acceleration_mm_s2)
            && (2..=10).contains(&self.error_mm)
            && self.give_mm <= 40
            && self.hold_ms <= 5000
            && self.hold_ms % 100 == 0
            && (1..=KEEP_TRYING).contains(&self.attempts)
            && (10..=120).contains(&self.give_speed_mm_s)
            && (5..=60).contains(&self.retry_speed_mm_s)
            && self.creep_mm <= 10
            && (100..=1000).contains(&self.detect_ms)
    }
}

/// Some of the settings. Fields left `None` keep their current value.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Update {
    pub output_pct: Option<u16>,
    pub acceleration_mm_s2: Option<u16>,
    pub error_mm: Option<u16>,
    pub give_mm: Option<u16>,
    pub hold_ms: Option<u16>,
    pub attempts: Option<u8>,
    pub give_speed_mm_s: Option<u16>,
    pub retry_speed_mm_s: Option<u16>,
    pub retry_force: Option<RetryForce>,
    pub after: Option<After>,
    pub creep_mm: Option<u16>,
    pub detect_ms: Option<u16>,
}

impl Update {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn apply(&self, mut settings: Settings) -> Settings {
        let s = &mut settings;
        s.output_pct = self.output_pct.unwrap_or(s.output_pct);
        s.acceleration_mm_s2 = self.acceleration_mm_s2.unwrap_or(s.acceleration_mm_s2);
        s.error_mm = self.error_mm.unwrap_or(s.error_mm);
        s.give_mm = self.give_mm.unwrap_or(s.give_mm);
        s.hold_ms = self.hold_ms.unwrap_or(s.hold_ms);
        s.attempts = self.attempts.unwrap_or(s.attempts);
        s.give_speed_mm_s = self.give_speed_mm_s.unwrap_or(s.give_speed_mm_s);
        s.retry_speed_mm_s = self.retry_speed_mm_s.unwrap_or(s.retry_speed_mm_s);
        s.retry_force = self.retry_force.unwrap_or(s.retry_force);
        s.after = self.after.unwrap_or(s.after);
        s.creep_mm = self.creep_mm.unwrap_or(s.creep_mm);
        s.detect_ms = self.detect_ms.unwrap_or(s.detect_ms);
        settings
    }
}

// One machine per controller. Runtime only: every restart begins with the
// defaults. The motion controller reads them every update, so they apply live.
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

/// Where Torque is in its handling of resistance.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    /// Following the pattern (also while a position error is checked).
    #[default]
    Push,
    Give,
    Hold,
    Retry,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Self::Push => "push",
            Self::Give => "give",
            Self::Hold => "hold",
            Self::Retry => "retry",
        }
    }
}

/// Published by the motion controller for telemetry.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Status {
    pub phase: Phase,
    /// Retries started in the current resistance event.
    pub attempt: u8,
    /// Turn point of a shortened stroke (mm, machine coordinates).
    pub limit_mm: Option<f32>,
}

static STATUS: Mutex<CriticalSectionRawMutex, Cell<Status>> = Mutex::new(Cell::new(Status {
    phase: Phase::Push,
    attempt: 0,
    limit_mm: None,
}));

pub fn status() -> Status {
    STATUS.lock(Cell::get)
}

pub(crate) fn publish(status: Status) {
    STATUS.lock(|cell| cell.set(status));
}

/// Raised by the motion controller when Torque pauses itself after the last
/// attempt ([`After::Pause`]). The pattern engine then shows the pattern as
/// paused, so Resume continues it.
static PAUSE_REQUEST: Signal<CriticalSectionRawMutex, ()> = Signal::new();

pub async fn pause_requested() {
    PAUSE_REQUEST.wait().await
}

pub fn clear_pause_request() {
    PAUSE_REQUEST.reset();
}

pub(crate) fn request_pause() {
    PAUSE_REQUEST.signal(());
}

/// Output of a retry as a fraction of Force, `elapsed_us` after it started.
/// Build up rises from 50% by 10% every 400 ms (about 25% per second), so a
/// retry writes the output to the drive at most six times.
pub fn retry_scale(force: RetryForce, elapsed_us: u64) -> f64 {
    match force {
        RetryForce::Softer => 0.7,
        RetryForce::Same => 1.0,
        RetryForce::Build => (0.5 + 0.1 * (elapsed_us / 400_000) as f64).min(1.0),
    }
}

/// A shortened stroke: targets beyond `mm` in direction `dir` turn at `mm`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Limit {
    pub mm: f64,
    pub dir: f64,
}

impl Limit {
    /// Turn [`SHORTER_MARGIN_MM`] before the blocked point, but at least that
    /// far past where the stroke started (as long as the range allows).
    pub fn before(blocked: f64, origin: f64, dir: f64, min: f64, max: f64) -> Self {
        let early = blocked - dir * SHORTER_MARGIN_MM;
        let least = origin + dir * SHORTER_MARGIN_MM;
        let mm = if (early - least) * dir >= 0.0 { early } else { least };
        Self { mm: mm.clamp(min, max), dir }
    }

    pub fn clamp(&self, position: f64) -> f64 {
        if (position - self.mm) * self.dir > 0.0 { self.mm } else { position }
    }

    /// A stroke towards the limit arrived. Creeps further and reports whether
    /// the full stroke (`requested`) is back.
    pub fn arrived(&mut self, requested: f64, creep_mm: u16) -> bool {
        if (requested - self.mm) * self.dir < 0.0 {
            // A stroke that ends before the limit does not use it.
            return false;
        }
        self.mm += self.dir * f64::from(creep_mm);
        (requested - self.mm) * self.dir <= 0.0
    }
}

/// What to do once the drive is blocked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Reaction {
    /// Give way to this position.
    Give(f64),
    /// No room or distance to give way: hold where pushed.
    Hold,
    /// All retries used.
    GiveUp(After),
}

/// One resistance event, from detection until it passes or gives up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Cycle {
    pub phase: Phase,
    /// Retries started.
    pub attempt: u8,
    /// Direction of the blocked travel (+1 extending, -1 retracting).
    pub dir: f64,
    /// Where the stroke started (mm).
    pub origin: f64,
    /// Where it was blocked last (mm).
    pub blocked_mm: f64,
    /// Highest output for this event: the Force at the start, only lowered.
    pub force: f64,
    /// Current output as a fraction of `force`.
    pub scale: f64,
    /// Position held during [`Phase::Hold`].
    pub hold_mm: f64,
    /// When the current phase started (µs).
    pub since_us: u64,
}

impl Cycle {
    pub fn new(dir: f64, origin: f64, position: f64, force: f64, now: u64) -> Self {
        Self {
            phase: Phase::Push,
            attempt: 0,
            dir,
            origin,
            blocked_mm: position,
            force,
            scale: 1.0,
            hold_mm: position,
            since_us: now,
        }
    }

    /// Blocked at `position` while pushing or retrying.
    pub fn blocked(&mut self, settings: &Settings, position: f64, min: f64, max: f64) -> Reaction {
        self.blocked_mm = position;
        let exhausted = self.phase == Phase::Retry
            && settings.attempts < KEEP_TRYING
            && self.attempt >= settings.attempts;
        if exhausted {
            return Reaction::GiveUp(settings.after);
        }
        let goal = (position - self.dir * f64::from(settings.give_mm)).clamp(min, max);
        if (goal - position).abs() < 0.5 { Reaction::Hold } else { Reaction::Give(goal) }
    }

    pub fn enter(&mut self, phase: Phase, position: f64, now: u64) {
        self.phase = phase;
        self.since_us = now;
        self.hold_mm = position;
        self.scale = 1.0;
        if phase == Phase::Retry {
            self.attempt = self.attempt.saturating_add(1);
        }
    }

    /// While holding: follows a push by hand, so it never builds up a
    /// position debt. True once the hold time is over.
    pub fn hold(&mut self, actual: f64, now: u64, hold_ms: u16) -> bool {
        if (self.hold_mm - actual).abs() > 1.0 {
            self.hold_mm = actual;
        }
        now.saturating_sub(self.since_us) >= u64::from(hold_ms) * 1000
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Feedback {
    pub position_mm: f64,
    pub error_mm: f64,
    pub current_a: Option<f32>,
    pub recovering: bool,
}

/// Recoveries take at least this long before they count as timed out (µs).
const MIN_TIMEOUT_US: u64 = 5_000_000;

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
    timeout_us: u64,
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
        let distance = (goal - actual).abs();
        // Twice the time a free move takes, plus a margin. Short moves keep
        // the original five seconds.
        let travel_us = if speed > 0.0 { (2e6 * distance / speed) as u64 } else { 0 };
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
            timeout_us: (travel_us + 2_000_000).max(MIN_TIMEOUT_US),
            best_remaining: distance,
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
        if now - self.start_us >= self.timeout_us {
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
        // A lower speed limit (e.g. less Force) slows down at the
        // acceleration limit instead of in a single step.
        let speed = (self.speed.abs() + self.acceleration * dt)
            .min(self.max_speed)
            .max(self.speed.abs() - self.acceleration * dt)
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

    #[test]
    fn long_slow_retries_do_not_time_out_early() {
        // 100 mm at 5 mm/s takes 20 s
        let mut r = Recovery::new(150.0, 50.0, 5.0, 100.0, 0);
        let mut t = 0;
        loop {
            t += 10_000;
            let actual = r.command;
            match r.advance(actual, t, 300) {
                Step::Follow => {}
                Step::Settled => break,
                other => panic!("{other:?} at {t}"),
            }
        }
        assert!((20_000_000..23_000_000).contains(&t), "{t}");
    }

    #[test]
    fn lower_speed_limit_slows_down_gradually() {
        let mut r = Recovery::new(100.0, 0.0, 60.0, 100.0, 0);
        let mut t = 0;
        for _ in 0..100 {
            t += 10_000;
            r.advance(r.command, t, 300);
        }
        assert!((r.speed - 60.0).abs() < 1e-9);
        r.max_speed = 10.0;
        let mut last = r.speed;
        for _ in 0..60 {
            t += 10_000;
            r.advance(r.command, t, 300);
            assert!(last - r.speed <= 1.0 + 1e-9, "{last} -> {}", r.speed);
            last = r.speed;
        }
        assert!((r.speed - 10.0).abs() < 1e-9);
    }

    #[test]
    fn defaults_are_the_balanced_profile() {
        let s = Settings::DEFAULT;
        assert!(s.valid());
        assert_eq!((s.give_mm, s.hold_ms, s.attempts), (12, 1000, 3));
        assert_eq!((s.give_speed_mm_s, s.retry_speed_mm_s), (60, 25));
        assert_eq!((s.retry_force, s.after, s.creep_mm, s.detect_ms), (RetryForce::Same, After::Shorter, 0, 300));
        assert_eq!((s.output_pct, s.acceleration_mm_s2, s.error_mm), (100, 100, 6));
    }

    #[test]
    fn settings_ranges() {
        let ok = |f: fn(&mut Settings)| {
            let mut s = Settings::DEFAULT;
            f(&mut s);
            s.valid()
        };
        assert!(ok(|s| s.give_mm = 0));
        assert!(ok(|s| s.give_mm = 40));
        assert!(!ok(|s| s.give_mm = 41));
        assert!(ok(|s| s.hold_ms = 0));
        assert!(ok(|s| s.hold_ms = 5000));
        assert!(!ok(|s| s.hold_ms = 5100));
        assert!(!ok(|s| s.hold_ms = 150));
        assert!(!ok(|s| s.attempts = 0));
        assert!(ok(|s| s.attempts = KEEP_TRYING));
        assert!(!ok(|s| s.attempts = 7));
        assert!(!ok(|s| s.give_speed_mm_s = 9));
        assert!(!ok(|s| s.give_speed_mm_s = 121));
        assert!(!ok(|s| s.retry_speed_mm_s = 4));
        assert!(!ok(|s| s.retry_speed_mm_s = 61));
        assert!(!ok(|s| s.creep_mm = 11));
        assert!(!ok(|s| s.detect_ms = 99));
        assert!(!ok(|s| s.detect_ms = 1001));
        assert!(!ok(|s| s.output_pct = 4));
        assert!(!ok(|s| s.error_mm = 11));
        assert!(!ok(|s| s.acceleration_mm_s2 = 301));
    }

    #[test]
    fn updates_change_only_the_given_fields() {
        let update = Update { give_mm: Some(0), after: Some(After::Pause), ..Update::default() };
        let s = update.apply(Settings::DEFAULT);
        assert_eq!(s, Settings { give_mm: 0, after: After::Pause, ..Settings::DEFAULT });
        assert!(Update::default().is_empty());
        assert!(!update.is_empty());
    }

    #[test]
    fn names_round_trip() {
        for v in [RetryForce::Softer, RetryForce::Same, RetryForce::Build] {
            assert_eq!(RetryForce::parse(v.name()), Some(v));
        }
        for v in [After::Shorter, After::Reverse, After::Pause] {
            assert_eq!(After::parse(v.name()), Some(v));
        }
        assert_eq!(After::parse("explode"), None);
    }

    #[test]
    fn retry_force_never_exceeds_force() {
        assert_eq!(retry_scale(RetryForce::Softer, 0), 0.7);
        assert_eq!(retry_scale(RetryForce::Same, 0), 1.0);
        assert_eq!(retry_scale(RetryForce::Build, 0), 0.5);
        assert!((retry_scale(RetryForce::Build, 1_000_000) - 0.7).abs() < 1e-12);
        let mut last = 0.0;
        let mut changes = 0;
        for ms in (0..10_000).step_by(10) {
            for force in [RetryForce::Softer, RetryForce::Same, RetryForce::Build] {
                let scale = retry_scale(force, ms * 1000);
                assert!((0.5..=1.0).contains(&scale));
            }
            let build = retry_scale(RetryForce::Build, ms * 1000);
            assert!(build >= last);
            if build != last {
                changes += 1;
            }
            last = build;
        }
        assert_eq!(last, 1.0);
        // Including the first value: few writes to the drive
        assert_eq!(changes, 6);
    }

    fn balanced() -> Settings {
        Settings::DEFAULT
    }

    #[test]
    fn gives_way_against_the_travel_within_the_range() {
        let s = balanced();
        let mut out = Cycle::new(1.0, 20.0, 60.0, 0.5, 0);
        assert_eq!(out.blocked(&s, 60.0, 0.0, 221.0), Reaction::Give(48.0));
        let mut inward = Cycle::new(-1.0, 200.0, 60.0, 0.5, 0);
        assert_eq!(inward.blocked(&s, 60.0, 0.0, 221.0), Reaction::Give(72.0));
        // Near the end of the range it gives way as far as possible
        assert_eq!(out.blocked(&s, 5.0, 0.0, 221.0), Reaction::Give(0.0));
        assert_eq!(inward.blocked(&s, 215.0, 0.0, 221.0), Reaction::Give(221.0));
        // Nothing left: hold
        assert_eq!(out.blocked(&s, 0.2, 0.0, 221.0), Reaction::Hold);
        let stay = Settings { give_mm: 0, ..s };
        assert_eq!(out.blocked(&stay, 60.0, 0.0, 221.0), Reaction::Hold);
    }

    #[test]
    fn counts_retries_then_gives_up() {
        for attempts in 1..=5 {
            for after in [After::Shorter, After::Reverse, After::Pause] {
                let s = Settings { attempts, after, ..balanced() };
                let mut c = Cycle::new(1.0, 20.0, 60.0, 0.5, 0);
                let mut retries = 0;
                loop {
                    match c.blocked(&s, 60.0, 0.0, 221.0) {
                        Reaction::Give(_) | Reaction::Hold => {
                            c.enter(Phase::Give, 60.0, 0);
                            c.enter(Phase::Hold, 48.0, 0);
                            c.enter(Phase::Retry, 48.0, 0);
                            retries += 1;
                        }
                        Reaction::GiveUp(a) => {
                            assert_eq!(a, after);
                            break;
                        }
                    }
                }
                assert_eq!(retries, attempts);
            }
        }
    }

    #[test]
    fn keep_trying_never_gives_up() {
        let s = Settings { attempts: KEEP_TRYING, ..balanced() };
        let mut c = Cycle::new(1.0, 20.0, 60.0, 0.5, 0);
        for _ in 0..1000 {
            assert!(!matches!(c.blocked(&s, 60.0, 0.0, 221.0), Reaction::GiveUp(_)));
            c.enter(Phase::Retry, 48.0, 0);
        }
        assert_eq!(c.attempt, 255);
        assert!(!matches!(c.blocked(&s, 60.0, 0.0, 221.0), Reaction::GiveUp(_)));
    }

    #[test]
    fn holds_for_the_set_time_and_follows_a_push() {
        let mut c = Cycle::new(1.0, 20.0, 60.0, 0.5, 0);
        c.enter(Phase::Hold, 48.0, 1_000_000);
        assert!(!c.hold(48.0, 1_000_000, 1000));
        assert!(!c.hold(48.5, 1_500_000, 1000));
        assert_eq!(c.hold_mm, 48.0);
        assert!(!c.hold(45.0, 1_990_000, 1000));
        assert_eq!(c.hold_mm, 45.0);
        assert!(c.hold(45.0, 2_000_000, 1000));
        let mut c = Cycle::new(1.0, 20.0, 60.0, 0.5, 0);
        c.enter(Phase::Hold, 48.0, 7);
        assert!(c.hold(48.0, 7, 0));
    }

    #[test]
    fn shorter_stroke_turns_before_the_blocked_point_and_creeps_back() {
        let mut limit = Limit::before(60.0, 20.0, 1.0, 0.0, 221.0);
        assert_eq!(limit.mm, 55.0);
        assert_eq!(limit.clamp(150.0), 55.0);
        assert_eq!(limit.clamp(30.0), 30.0);
        // Without creep the limit stays
        assert!(!limit.arrived(150.0, 0));
        assert_eq!(limit.mm, 55.0);
        // A stroke ending before the limit leaves it alone
        assert!(!limit.arrived(40.0, 3));
        assert_eq!(limit.mm, 55.0);
        let mut strokes = 0;
        while !limit.arrived(70.0, 3) {
            strokes += 1;
            assert!(strokes < 10);
        }
        assert_eq!(strokes, 4);
        // Inward: turn above the blocked point
        let mut inward = Limit::before(60.0, 200.0, -1.0, 0.0, 221.0);
        assert_eq!(inward.mm, 65.0);
        assert_eq!(inward.clamp(10.0), 65.0);
        assert_eq!(inward.clamp(100.0), 100.0);
        assert!(!inward.arrived(10.0, 10));
        assert_eq!(inward.mm, 55.0);
        assert!(inward.arrived(50.0, 10));
        // Blocked right after the start: still a 5 mm stroke
        assert_eq!(Limit::before(22.0, 20.0, 1.0, 0.0, 221.0).mm, 25.0);
        assert_eq!(Limit::before(218.0, 220.0, -1.0, 0.0, 221.0).mm, 215.0);
        assert_eq!(Limit::before(3.0, 1.0, -1.0, 0.0, 221.0).mm, 0.0);
    }
}
