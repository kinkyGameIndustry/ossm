use core::sync::atomic::{AtomicU32, Ordering};

use embassy_futures::select::{self, Either, Either3};
use embassy_time::{Duration, Ticker};
use embedded_hal_async::delay::DelayNs;
use log::info;
use ossm::{MotionCommand, MotionPhase, MotionSender, StateResponse};

use crate::AnyPattern;
use crate::engine::{EnginePhase, PatternEngine};
use crate::input::{PatternEvent, PatternState};
use crate::pattern::{Pattern, PatternCtx};

/// Manual moves use the current speed, but at least this much (a fraction of
/// the max velocity), so the machine still follows while the speed is 0.
/// Kept small so a remote's lower speed (e.g. a comfort limit) is respected.
pub const MANUAL_MIN_SPEED: f64 = 0.02;

/// Default acceleration limit of manual moves, a fraction of the machine
/// maximum. Quick back-and-forth dragging at full acceleration made the belt
/// skip.
pub const MANUAL_ACCELERATION: f64 = 0.1;

/// Lowest manual acceleration limit that can be set (fraction of the max).
const MANUAL_ACCELERATION_MIN: f64 = 0.01;

/// The manual acceleration limit in force (f32 bits), see
/// [`set_manual_acceleration`].
static MANUAL_ACCELERATION_BITS: AtomicU32 = AtomicU32::new(0);

/// Sets the acceleration limit of manual moves (mouse control, depth preview)
/// as a fraction of the machine maximum, 0.01-1. It limits speeding up and
/// braking alike; STOP still brakes as hard as the machine allows.
pub fn set_manual_acceleration(fraction: f64) {
    if !fraction.is_finite() {
        return;
    }
    let fraction = fraction.clamp(MANUAL_ACCELERATION_MIN, 1.0) as f32;
    MANUAL_ACCELERATION_BITS.store(fraction.to_bits(), Ordering::Relaxed);
}

/// The acceleration limit of manual moves (fraction of the machine maximum).
pub fn manual_acceleration() -> f64 {
    match MANUAL_ACCELERATION_BITS.load(Ordering::Relaxed) {
        0 => MANUAL_ACCELERATION,
        bits => f32::from_bits(bits) as f64,
    }
}

/// How often a new manual target is passed on. Each one costs a Ruckig
/// replan (5-15 ms) in the 100 Hz motion loop, see `INPUT_UPDATE_THROTTLE`
/// in `pattern.rs`, which uses the same rate.
const MANUAL_UPDATE_INTERVAL: Duration = Duration::from_millis(100);

/// Shortest duration of a manual move (seconds): a bit longer than the update
/// interval, so the next target arrives while the rod is still moving towards
/// the previous one. Together with the arrival velocity this makes the rod
/// glide along the hand's path, about this much behind it, instead of
/// stopping at every target.
const MANUAL_MOVE_DURATION: f64 = 0.22;

/// Without a new target for this long (seconds) the rod comes to rest at the
/// last one. WiFi regularly delivers a target 100-150 ms late; braking for
/// that made dragging stutter, so one missed update is bridged. Shorter than
/// `MANUAL_MOVE_DURATION`, so the rod is still on its way when this decides.
const MANUAL_REST_AFTER: f64 = 0.15;

/// After this long without a new target (seconds) the hand counts as having
/// paused, so its earlier velocity is no longer used.
const MANUAL_HAND_PAUSE_SECS: f64 = 0.35;

/// How often a pause or resume the motion controller could not take yet is
/// tried again: a pause between two moves (the motor is not moving), or a
/// resume while the motor is still slowing down for the pause.
const PAUSE_RETRY_INTERVAL: Duration = Duration::from_millis(50);

/// What to do once homing is done.
#[derive(Debug, Clone, Copy)]
enum AfterHoming {
    Ready,
    Play(usize),
    Manual,
}

/// Internal runner state.
#[derive(Debug, Clone, Copy)]
enum RunnerState {
    Idle,
    Homing(AfterHoming),
    Ready,
    Playing(usize),
    Manual,
}

impl RunnerState {
    fn as_engine_phase(self) -> EnginePhase {
        match self {
            Self::Idle => EnginePhase::Idle,
            Self::Homing(_) => EnginePhase::Homing,
            Self::Ready => EnginePhase::Ready,
            Self::Playing(idx) => EnginePhase::Playing(idx),
            Self::Manual => EnginePhase::Manual,
        }
    }
}

/// Driver capability for the pattern engine.
///
/// Produced by [`PatternEngine::split`](crate::PatternEngine::split).
/// Drives the engine's main loop via [`run`](Self::run). The loop
/// only returns if the host future is dropped (e.g. a mode switch),
/// at which point the runner is free for another `run` call. Each
/// call starts fresh: events queued while no run was active are
/// discarded, speed is reset to zero, and the engine reports
/// [`EnginePhase::Idle`] both on entry and once the run's future is
/// dropped.
///
/// The runner carries no state of its own; "currently running" is a
/// property of the in-flight future, not the type. Spawning two
/// concurrent `run`s on the same runner would compete for the engine's
/// command channel; by convention only one caller (the active mode, or
/// the firmware boot path) drives a runner at a time.
pub struct PatternRunner {
    engine: &'static PatternEngine,
}

impl PatternRunner {
    pub(crate) fn new(engine: &'static PatternEngine) -> Self {
        Self { engine }
    }

    /// Run the engine forever, processing events and driving patterns.
    ///
    /// `motion` is borrowed for the lifetime of the run. `patterns` is
    /// moved in and lives on the runner's stack frame. `delay` must be
    /// `Clone` so a fresh [`PatternCtx`] can be created each time a
    /// pattern starts (all embassy `Delay` types are `Copy`).
    pub async fn run<const N: usize, D: DelayNs + Clone>(
        &self,
        motion: &MotionSender,
        mut patterns: [AnyPattern; N],
        delay: D,
    ) -> ! {
        let engine = self.engine;
        let pattern_state = &engine.state;
        let mut state = RunnerState::Idle;

        // Events sent while no run was active (e.g. a remote pressing
        // play during another mode) must not replay when this run starts.
        while engine.events.try_receive().is_ok() {}
        // Never resume at a speed set before this run, however it started.
        pattern_state.sender().send_modify(|opt| {
            if let Some(state) = opt {
                state.speed = 0.0;
            }
        });
        store_and_publish(engine, EnginePhase::Idle);
        let _idle_on_drop = IdleOnDrop(engine);

        loop {
            match state {
                RunnerState::Idle | RunnerState::Ready => {
                    let event = next_event(engine).await;
                    handle_event::<N>(engine, motion, event, &mut state).await;
                }
                RunnerState::Homing(mut after) => {
                    if motion.enable().await != StateResponse::Completed {
                        log::error!("Enable failed, returning to idle");
                        set_state(engine, &mut state, RunnerState::Idle);
                        continue;
                    }

                    let home_fut = motion.home();
                    let mut home_fut = core::pin::pin!(home_fut);

                    loop {
                        let result = select::select(home_fut.as_mut(), next_event(engine)).await;

                        match result {
                            Either::First(resp) => {
                                if resp != StateResponse::Completed {
                                    log::error!("Home failed, returning to idle");
                                    set_state(engine, &mut state, RunnerState::Idle);
                                } else {
                                    let next = match after {
                                        AfterHoming::Play(idx) => RunnerState::Playing(idx),
                                        AfterHoming::Ready => RunnerState::Ready,
                                        AfterHoming::Manual => RunnerState::Manual,
                                    };
                                    set_state(engine, &mut state, next);
                                }
                                break;
                            }
                            Either::Second(PatternEvent::Stop | PatternEvent::Pause) => {
                                if motion.disable().await == StateResponse::Fault {
                                    log::error!("Board fault during disable");
                                }
                                set_state(engine, &mut state, RunnerState::Idle);
                                break;
                            }
                            // Dragged while homing: follow once homed
                            Either::Second(PatternEvent::Manual) => after = AfterHoming::Manual,
                            Either::Second(_) => {}
                        }
                    }
                }
                RunnerState::Manual => {
                    state = follow_manual_target::<N>(engine, motion).await;
                }
                RunnerState::Playing(idx) => {
                    let mut ctx = PatternCtx::new(motion, pattern_state, delay.clone());
                    let pattern_fut = core::pin::pin!(patterns[idx].run(&mut ctx));
                    let mut pattern_fut = pattern_fut;
                    let mut paused = false;
                    // A pause (true) or resume (false) the motion controller
                    // could not take yet; tried again until it can. Giving up
                    // instead left the engine idle with the motor still
                    // enabled, so Play had to home again.
                    let mut wanted: Option<bool> = None;
                    let mut retry = Ticker::every(PAUSE_RETRY_INTERVAL);

                    loop {
                        let waiting = wanted.is_some();
                        let result = select::select3(
                            pattern_fut.as_mut(),
                            next_event(engine),
                            async {
                                if waiting {
                                    retry.next().await
                                } else {
                                    core::future::pending::<()>().await
                                }
                            },
                        )
                        .await;

                        match result {
                            Either3::First(_result) => {
                                if matches!(state, RunnerState::Playing(_)) {
                                    state = RunnerState::Idle;
                                    store_and_publish(engine, EnginePhase::Idle);
                                }
                                break;
                            }
                            Either3::Third(()) => match wanted {
                                Some(true) => match motion.state().phase {
                                    MotionPhase::Paused => {
                                        paused = true;
                                        wanted = None;
                                    }
                                    MotionPhase::Moving => {
                                        if motion.pause().await == StateResponse::Completed {
                                            paused = true;
                                            wanted = None;
                                        }
                                    }
                                    // Between moves or slowing down: try again
                                    _ => {}
                                },
                                Some(false) => match motion.state().phase {
                                    MotionPhase::Paused => {
                                        if motion.resume().await == StateResponse::Completed {
                                            paused = false;
                                            wanted = None;
                                        }
                                    }
                                    MotionPhase::Stopping => {}
                                    _ => {
                                        paused = false;
                                        wanted = None;
                                    }
                                },
                                None => {}
                            },
                            Either3::Second(event) => match event {
                                PatternEvent::Pause => {
                                    if !paused && wanted != Some(true) {
                                        match motion.pause().await {
                                            StateResponse::Completed => {
                                                paused = true;
                                                wanted = None;
                                            }
                                            // Not moving right now: pause the next move
                                            StateResponse::InvalidTransition => wanted = Some(true),
                                            _ => {
                                                log::error!("Pause failed, stopping engine");
                                                stop_motor(motion).await;
                                                state = RunnerState::Idle;
                                                store_and_publish(engine, EnginePhase::Idle);
                                                break;
                                            }
                                        }
                                        store_and_publish(engine, EnginePhase::Paused(idx));
                                    }
                                }
                                PatternEvent::Resume => {
                                    if wanted == Some(true) {
                                        // The pause was not taken yet: forget it
                                        wanted = None;
                                    } else if paused {
                                        match motion.resume().await {
                                            StateResponse::Completed => {
                                                paused = false;
                                                wanted = None;
                                            }
                                            // Still slowing down for the pause
                                            StateResponse::InvalidTransition => wanted = Some(false),
                                            _ => {
                                                log::error!("Resume failed, stopping engine");
                                                stop_motor(motion).await;
                                                state = RunnerState::Idle;
                                                store_and_publish(engine, EnginePhase::Idle);
                                                break;
                                            }
                                        }
                                    }
                                    store_and_publish(engine, EnginePhase::Playing(idx));
                                }
                                PatternEvent::Manual => {
                                    // A paused motion controller would not take new moves
                                    if (paused || wanted.is_some())
                                        && !resume_when_paused(motion).await
                                    {
                                        log::error!("Resume failed, stopping engine");
                                        stop_motor(motion).await;
                                        state = RunnerState::Idle;
                                        store_and_publish(engine, EnginePhase::Idle);
                                        break;
                                    }
                                    state = RunnerState::Manual;
                                    store_and_publish(engine, EnginePhase::Manual);
                                    break;
                                }
                                PatternEvent::Play(i) if i == idx => {}
                                PatternEvent::Play(new_idx) if new_idx < N => {
                                    state = RunnerState::Playing(new_idx);
                                    store_and_publish(engine, EnginePhase::Playing(new_idx));
                                    break;
                                }
                                PatternEvent::Stop => {
                                    if motion.disable().await == StateResponse::Fault {
                                        log::error!("Board fault during disable");
                                    }
                                    state = RunnerState::Idle;
                                    store_and_publish(engine, EnginePhase::Idle);
                                    break;
                                }
                                _ => {}
                            },
                        }
                    }
                }
            }
        }
    }
}

/// Publishes [`EnginePhase::Idle`] when a run's future is dropped, so
/// observers don't keep reporting a pattern that is no longer driven.
struct IdleOnDrop(&'static PatternEngine);

impl Drop for IdleOnDrop {
    fn drop(&mut self) {
        store_and_publish(self.0, EnginePhase::Idle);
    }
}

fn set_state(engine: &PatternEngine, current: &mut RunnerState, new_state: RunnerState) {
    *current = new_state;
    let engine_phase = new_state.as_engine_phase();
    info!("Engine phase: {:?}", engine_phase);
    store_and_publish(engine, engine_phase);
}

fn store_and_publish(engine: &PatternEngine, phase: EnginePhase) {
    engine.phase.store(phase.encode(), Ordering::Relaxed);
    engine
        .phase_channel
        .immediate_publisher()
        .publish_immediate(phase);
}

/// Take the next event. A stop also brings speed back to 0, so the next
/// play starts still.
async fn next_event(engine: &PatternEngine) -> PatternEvent {
    let event = engine.events.receive().await;
    if event == PatternEvent::Stop {
        engine.state.sender().send_modify(|state| {
            if let Some(state) = state {
                state.speed = 0.0;
            }
        });
    }
    event
}

async fn handle_event<const N: usize>(
    engine: &PatternEngine,
    motion: &MotionSender,
    event: PatternEvent,
    state: &mut RunnerState,
) {
    match event {
        PatternEvent::Play(idx) if idx < N => match *state {
            RunnerState::Idle => set_state(engine, state, RunnerState::Homing(AfterHoming::Play(idx))),
            RunnerState::Homing(_) => log::warn!("Ignoring Play command while homing"),
            _ => set_state(engine, state, RunnerState::Playing(idx)),
        },
        PatternEvent::Play(_) => {}
        PatternEvent::Stop => {
            if motion.disable().await == StateResponse::Fault {
                log::error!("Board fault during disable");
            }
            set_state(engine, state, RunnerState::Idle);
        }
        PatternEvent::Home => {
            if let RunnerState::Idle = *state {
                set_state(engine, state, RunnerState::Homing(AfterHoming::Ready));
            }
        }
        PatternEvent::Manual => match *state {
            RunnerState::Idle => set_state(engine, state, RunnerState::Homing(AfterHoming::Manual)),
            RunnerState::Ready => set_state(engine, state, RunnerState::Manual),
            _ => {}
        },
        PatternEvent::Pause | PatternEvent::Resume => {
            // Only handled inside the Playing inner loop.
        }
    }
}

/// Moves to the manual target whenever it changes, until another event ends
/// manual control. Returns the state to continue in.
async fn follow_manual_target<const N: usize>(
    engine: &PatternEngine,
    motion: &MotionSender,
) -> RunnerState {
    let Some(mut target) = engine.manual.receiver() else {
        log::error!("Manual target already followed, returning to ready");
        store_and_publish(engine, EnginePhase::Ready);
        return RunnerState::Ready;
    };
    let mut pending = target.try_get();
    let mut throttle = Ticker::every(MANUAL_UPDATE_INTERVAL);
    let mut glide = Glide::default();

    loop {
        match select::select3(target.changed(), next_event(engine), throttle.next()).await {
            Either3::First(position) => pending = Some(position),
            Either3::Second(event) => match event {
                PatternEvent::Play(idx) if idx < N => {
                    set_phase(engine, RunnerState::Playing(idx));
                    return RunnerState::Playing(idx);
                }
                PatternEvent::Stop => {
                    if motion.disable().await == StateResponse::Fault {
                        log::error!("Board fault during disable");
                    }
                    set_phase(engine, RunnerState::Idle);
                    return RunnerState::Idle;
                }
                // Stop following; the last move comes to rest at its target
                PatternEvent::Pause => {
                    if let Some(position) = glide.rest() {
                        send_manual_move(engine, motion, position, 0.0);
                    }
                    set_phase(engine, RunnerState::Ready);
                    return RunnerState::Ready;
                }
                _ => {}
            },
            Either3::Third(()) => {
                let now = embassy_time::Instant::now().as_micros() as f64 / 1e6;
                // Within the set depth and stroke, as patterns are
                let state = engine.state.try_get().unwrap_or(PatternState::DEFAULT);
                let mut pending_target = pending.take().map(|position| within_stroke(&state, position));
                // A smaller depth or stroke also moves a target already reached
                if pending_target.is_none() {
                    if let Some((last, _)) = glide.last {
                        let clamped = within_stroke(&state, last);
                        if (clamped - last).abs() > 1e-6 {
                            pending_target = Some(clamped);
                        }
                    }
                }
                if let Some((position, arrival_velocity)) = glide.next(pending_target, now) {
                    send_manual_move(engine, motion, position, arrival_velocity);
                }
            }
        }
    }
}

/// Keeps a manual target in the range patterns move in: from `depth - stroke`
/// (shallowest) to `depth` (deepest).
fn within_stroke(state: &PatternState, position: f64) -> f64 {
    let depth = state.depth.clamp(0.0, 1.0);
    let stroke = state.stroke.clamp(0.0, depth);
    position.clamp(depth - stroke, depth)
}

fn send_manual_move(engine: &PatternEngine, motion: &MotionSender, position: f64, arrival_velocity: f64) {
    let speed = engine
        .state
        .try_get()
        .map_or(0.0, |state| state.speed)
        .max(MANUAL_MIN_SPEED);
    motion.begin_motion(MotionCommand {
        position,
        speed,
        jerk: 0.5,
        torque: None,
        retarget: true,
        acceleration: Some(manual_acceleration()),
        arrival_velocity,
        min_duration: Some(MANUAL_MOVE_DURATION),
    });
}

/// Turns the stream of manual targets into moves that pass through each target
/// with the hand's velocity, so the rod does not stop at every one.
#[derive(Debug, Default)]
struct Glide {
    /// The last target sent and when (seconds).
    last: Option<(f64, f64)>,
    /// Velocity of the last stretch between two targets (fractions per second).
    stretch: f64,
    /// The last move arrives with velocity, so it needs a stop once the hand
    /// stops.
    moving: bool,
}

impl Glide {
    /// The move to send for this update, if any: target and arrival velocity.
    fn next(&mut self, target: Option<f64>, now: f64) -> Option<(f64, f64)> {
        let interval = MANUAL_UPDATE_INTERVAL.as_micros() as f64 / 1e6;
        let Some(position) = target else {
            // No new target for a while: come to rest at the last one. The
            // velocity of the hand is kept, so after a late target it glides on.
            let waited = self.last.map_or(0.0, |(_, at)| now - at);
            if waited <= MANUAL_REST_AFTER {
                return None;
            }
            return self.rest().map(|position| (position, 0.0));
        };
        // After a real pause of the hand its old velocity no longer counts
        let fresh = self.last.is_some_and(|(_, at)| now - at <= MANUAL_HAND_PAUSE_SECS);
        if !fresh {
            self.stretch = 0.0;
        }
        let stretch = match self.last {
            Some((from, at)) => (position - from) / (now - at).max(interval),
            None => 0.0,
        };
        // Averaged over two stretches, which evens out targets arriving
        // unevenly; at a reversal the rod arrives at rest
        let velocity = if stretch * self.stretch > 0.0 {
            0.5 * (stretch + self.stretch)
        } else {
            0.0
        };
        self.last = Some((position, now));
        self.stretch = stretch;
        self.moving = velocity != 0.0;
        Some((position, velocity))
    }

    /// The target to come to rest at, if the last move arrives with velocity.
    fn rest(&mut self) -> Option<f64> {
        if !self.moving {
            return None;
        }
        self.moving = false;
        self.last.map(|(position, _)| position)
    }
}

/// Switches the motor off, so an idle engine never leaves it enabled.
async fn stop_motor(motion: &MotionSender) {
    if motion.disable().await == StateResponse::Fault {
        log::error!("Board fault during disable");
    }
}

/// Resumes a paused motion controller, waiting up to a second for it to
/// finish slowing down. True once it moves again (or was not paused).
async fn resume_when_paused(motion: &MotionSender) -> bool {
    for _ in 0..20 {
        match motion.state().phase {
            MotionPhase::Paused => return motion.resume().await == StateResponse::Completed,
            MotionPhase::Stopping => embassy_time::Timer::after(PAUSE_RETRY_INTERVAL).await,
            _ => return true,
        }
    }
    false
}

fn set_phase(engine: &PatternEngine, state: RunnerState) {
    let engine_phase = state.as_engine_phase();
    info!("Engine phase: {:?}", engine_phase);
    store_and_publish(engine, engine_phase);
}

#[cfg(test)]
mod glide_tests {
    use super::{Glide, within_stroke};
    use crate::input::PatternState;

    #[test]
    fn manual_targets_stay_within_depth_and_stroke() {
        let state = PatternState { depth: 0.7, stroke: 0.3, ..PatternState::DEFAULT };
        assert_eq!(within_stroke(&state, 0.9), 0.7);
        assert!((within_stroke(&state, 0.1) - 0.4).abs() < 1e-12);
        assert_eq!(within_stroke(&state, 0.5), 0.5);
        // A stroke longer than the depth reaches the shallow end
        let state = PatternState { depth: 0.3, stroke: 0.8, ..PatternState::DEFAULT };
        assert_eq!(within_stroke(&state, 0.0), 0.0);
        assert_eq!(within_stroke(&state, 0.5), 0.3);
    }

    #[test]
    fn steady_hand_passes_through_targets_with_its_velocity() {
        let mut glide = Glide::default();
        assert_eq!(glide.next(Some(0.1), 0.0), Some((0.1, 0.0)));
        let (_, v1) = glide.next(Some(0.12), 0.1).unwrap();
        assert_eq!(v1, 0.0); // the first stretch only measures
        let (_, v2) = glide.next(Some(0.14), 0.2).unwrap();
        assert!((v2 - 0.2).abs() < 1e-9, "{v2}");
    }

    #[test]
    fn reversal_arrives_at_rest() {
        let mut glide = Glide::default();
        glide.next(Some(0.1), 0.0);
        glide.next(Some(0.2), 0.1);
        glide.next(Some(0.3), 0.2);
        assert_eq!(glide.next(Some(0.25), 0.3), Some((0.25, 0.0)));
    }

    #[test]
    fn stopped_hand_comes_to_rest_once() {
        let mut glide = Glide::default();
        glide.next(Some(0.1), 0.0);
        glide.next(Some(0.2), 0.1);
        glide.next(Some(0.3), 0.2);
        assert_eq!(glide.next(None, 0.3), None); // one late update is bridged
        assert_eq!(glide.next(None, 0.4), Some((0.3, 0.0)));
        assert_eq!(glide.next(None, 0.5), None);
    }

    #[test]
    fn one_missed_update_keeps_the_hands_velocity() {
        let mut glide = Glide::default();
        glide.next(Some(0.1), 0.0);
        glide.next(Some(0.12), 0.1);
        glide.next(Some(0.14), 0.2);
        assert_eq!(glide.next(None, 0.3), None);
        let (_, v) = glide.next(Some(0.18), 0.4).unwrap();
        assert!((v - 0.2).abs() < 1e-9, "{v}");
    }

    #[test]
    fn a_real_pause_starts_afresh() {
        let mut glide = Glide::default();
        glide.next(Some(0.1), 0.0);
        glide.next(Some(0.12), 0.1);
        glide.next(Some(0.14), 0.2);
        glide.next(None, 0.3);
        glide.next(None, 0.4);
        assert_eq!(glide.next(Some(0.16), 1.2), Some((0.16, 0.0)));
    }

    #[test]
    fn late_target_is_not_taken_as_a_jump_in_speed() {
        let mut glide = Glide::default();
        glide.next(Some(0.1), 0.0);
        glide.next(Some(0.12), 0.1);
        let (_, v) = glide.next(Some(0.16), 0.3).unwrap();
        assert!((v - 0.2).abs() < 1e-9, "{v}");
    }
}
