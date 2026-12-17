//! Trajectory plans computed outside the motion loop.
//!
//! A Ruckig plan takes about 19 ms on an ESP32-S3 (its FPU has no double
//! precision). Computed inside the 10 ms motion loop it stalls the loop, so the
//! motor gets no new position for 25-30 ms, about ten times a second while a
//! hand drags the position. That felt like stuttering.
//!
//! For manual moves the motion controller instead hands the plan to a loop of
//! lower priority (on the ESP32-S3: core 1's idle loop, which the motion
//! loop's interrupt executor preempts). The plan starts from where the current
//! trajectory will be a few ticks later, and the controller switches over at
//! that tick. Meanwhile it keeps sending positions of the current trajectory.
//!
//! A platform without such a loop never calls [`enable`], and the controller
//! plans inside the motion loop as before.

use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, Ordering};

use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use rsruckig::prelude::*;

/// A plan to compute.
pub(crate) struct Job {
    pub generation: u32,
    pub input: InputParameter<1>,
    pub delta_time: f64,
}

/// A computed plan. `trajectory` is `None` when Ruckig could not plan it.
pub(crate) struct Done {
    pub generation: u32,
    pub trajectory: Option<Trajectory<1>>,
    /// The input it was planned with (possibly relaxed, see [`relax`])
    pub input: InputParameter<1>,
    /// How long the computation took (µs).
    pub micros: u64,
}

static AVAILABLE: AtomicBool = AtomicBool::new(false);
static JOB: Mutex<CriticalSectionRawMutex, RefCell<Option<Job>>> = Mutex::new(RefCell::new(None));
static DONE: Mutex<CriticalSectionRawMutex, RefCell<Option<Done>>> = Mutex::new(RefCell::new(None));

/// Called once by a platform that calls [`run_pending`] in a loop running at
/// a lower priority than the motion loop.
pub fn enable() {
    AVAILABLE.store(true, Ordering::Release);
}

pub(crate) fn available() -> bool {
    AVAILABLE.load(Ordering::Acquire)
}

/// Queues a plan, replacing one that has not been started yet.
pub(crate) fn submit(job: Job) {
    JOB.lock(|slot| *slot.borrow_mut() = Some(job));
}

/// The computed plan of `generation`, if it is ready. Older results are
/// dropped.
pub(crate) fn take(generation: u32) -> Option<Done> {
    DONE.lock(|slot| {
        let mut slot = slot.borrow_mut();
        match slot.as_ref() {
            Some(done) if done.generation == generation => slot.take(),
            Some(done) if done.generation.wrapping_sub(generation) > u32::MAX / 2 => {
                // Older than the one asked for
                *slot = None;
                None
            }
            _ => None,
        }
    })
}

/// The relax level that still reaches the target, at rest (see [`relax`]).
pub(crate) const RELAX_TO_REST: u8 = 2;

/// Makes a plan that Ruckig failed on easier, one level at a time. rsruckig
/// 2.1.3 fails ("error in step 2") on about 1 in 60 of the plans manual
/// control makes, valid ones included; in a fuzz test of 200,000 plans every
/// one succeeded by level 5. Levels:
/// 1. continuous instead of discrete duration
/// 2. arrive at rest, without a minimum duration
/// 3. brake to a standstill instead of going to the target
/// 4. brake with the machine's full acceleration
/// False when there is no further level.
pub(crate) fn relax(input: &mut InputParameter<1>, level: u8, max_acceleration: f64, max_jerk: f64) -> bool {
    match level {
        1 => input.duration_discretization = DurationDiscretization::Continuous,
        2 => {
            input.target_velocity[0] = 0.0;
            input.minimum_duration = None;
        }
        3 => {
            input.control_interface = ControlInterface::Velocity;
            input.target_velocity[0] = 0.0;
            input.minimum_duration = None;
        }
        4 => {
            input.max_acceleration[0] = max_acceleration;
            input.max_jerk[0] = max_jerk;
        }
        _ => return false,
    }
    true
}

/// Computes the queued plan, if any. True when it did one.
pub fn run_pending() -> bool {
    let Some(job) = JOB.lock(|slot| slot.borrow_mut().take()) else {
        return false;
    };
    let started = embassy_time::Instant::now();
    let mut ruckig = Ruckig::<1, ThrowErrorHandler>::new(None, job.delta_time);
    let mut trajectory = Trajectory::default();
    let mut input = job.input;
    let mut planned = false;
    // Keeps to position control here: braking is left to the motion loop
    for level in 0..=RELAX_TO_REST {
        if level > 0 {
            relax(&mut input, level, 0.0, 0.0);
        }
        planned = matches!(
            ruckig.calculate(&input, &mut trajectory),
            Ok(RuckigResult::Working | RuckigResult::Finished)
        );
        if planned {
            break;
        }
    }
    let done = Done {
        generation: job.generation,
        trajectory: planned.then_some(trajectory),
        input,
        micros: started.elapsed().as_micros(),
    };
    DONE.lock(|slot| *slot.borrow_mut() = Some(done));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The state the motion loop got stuck in on the machine: Ruckig failed on
    /// it ("error in step 2") every tick.
    fn stuck() -> InputParameter<1> {
        let mut input = InputParameter::new(None);
        input.synchronization = Synchronization::None;
        input.duration_discretization = DurationDiscretization::Discrete;
        input.current_position[0] = 96.02;
        input.current_velocity[0] = 228.6;
        input.current_acceleration[0] = 1277.0;
        input.target_position[0] = 126.55;
        input.target_velocity[0] = 0.0;
        input.max_velocity[0] = 200.0;
        input.max_acceleration[0] = 3000.0;
        input.max_jerk[0] = 60000.0;
        input
    }

    fn plans(input: &InputParameter<1>) -> bool {
        let mut ruckig = Ruckig::<1, ThrowErrorHandler>::new(None, 0.01);
        let mut trajectory = Trajectory::default();
        matches!(ruckig.calculate(input, &mut trajectory), Ok(RuckigResult::Working))
    }

    #[test]
    fn a_plan_ruckig_fails_on_succeeds_relaxed() {
        let mut input = stuck();
        assert!(!plans(&input), "rsruckig plans this now: the fallback may no longer be needed");
        let mut level = 0;
        while !plans(&input) {
            level += 1;
            assert!(relax(&mut input, level, 30000.0, 600000.0), "no level left");
        }
        assert!(level <= RELAX_TO_REST, "needed level {level}");
    }

}
