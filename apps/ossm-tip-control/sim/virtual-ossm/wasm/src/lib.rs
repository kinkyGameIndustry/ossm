//! A virtual OSSM: the firmware's motion controller and pattern engine
//! running on the simulated motor, for the test environment.
//!
//! Same wiring as the firmware boot path (`Ossm::run`): motion channels,
//! pattern engine, a motion controller ticking at a fixed interval, and the
//! pattern runner. The JavaScript side (sim/virtual-ossm/server.js) adds the
//! firmware's WebSocket protocol on top.

extern crate alloc;
use alloc::string::String;
use alloc::vec::Vec;

use embassy_sync::pubsub::WaitResult;
use embassy_time::{Delay, Duration, Ticker};
use ossm::fault::Fault;
use ossm::homing::{self, HomingStatus};
use ossm::{
    MechanicalConfig, MotionChannels, MotionLimits, MotionObserver, MotionPhase,
    MotionSampleSubscriber,
};
use pattern_engine::{
    AnyPattern, EnginePhase, PatternEngine, PatternEvent, PatternObserver, PatternSender,
    PatternUpdate, pattern_description, pattern_list,
};
use sim_board::SimBoard;
use sim_motor::SimMotor;
use static_cell::StaticCell;
use wasm_bindgen::prelude::*;

static CHANNELS: StaticCell<MotionChannels> = StaticCell::new();
static ENGINE: StaticCell<PatternEngine> = StaticCell::new();

static MECHANICAL: MechanicalConfig = MechanicalConfig {
    pulley_teeth: 20,
    belt_pitch_mm: 2.0,
    reverse_direction: false,
};

#[wasm_bindgen]
pub struct VirtualOssm {
    motion: MotionObserver,
    engine: PatternObserver,
    patterns: PatternSender,
    samples: MotionSampleSubscriber,
}

#[wasm_bindgen]
impl VirtualOssm {
    /// Boot the machine. Can be called once per WebAssembly instance.
    #[wasm_bindgen(constructor)]
    pub fn new(
        update_interval_ms: f64,
        min_position_mm: f64,
        max_position_mm: f64,
        max_velocity_mm_s: f64,
        max_acceleration_mm_s2: f64,
        max_jerk_mm_s3: f64,
    ) -> Self {
        ossm::logging::init(log::LevelFilter::Info, |line| {
            web_sys::console::log_1(&JsValue::from_str(line));
        });

        let (receiver, motion, sender) = CHANNELS.init(MotionChannels::new()).split();
        let (runner, engine, patterns) = ENGINE.init(PatternEngine::new()).split();
        let samples = motion
            .subscribe_samples()
            .expect("a sample subscriber is free at boot");

        let limits = MotionLimits {
            min_position_mm,
            max_position_mm,
            max_velocity_mm_s,
            max_acceleration_mm_s2,
            max_jerk_mm_s3,
        };
        let update_interval_secs = update_interval_ms / 1000.0;
        let board = SimBoard::new(SimMotor::new(), &MECHANICAL);
        let mut controller = receiver.into_controller(board, limits, update_interval_secs);

        let interval = Duration::from_micros((update_interval_secs * 1_000_000.0) as u64);
        // Manual moves are planned in the background, as on the ESP32-S3.
        // The plan is computed only every fifth tick, which stands in for the
        // ~50 ms a plan takes there between motion loop ticks.
        ossm::background::enable();
        wasm_bindgen_futures::spawn_local(async move {
            let mut ticker = Ticker::every(interval);
            let mut ticks: u32 = 0;
            loop {
                if let Err(e) = controller.update().await {
                    log::error!("Motion controller fault: {:?}", e);
                }
                ticks = ticks.wrapping_add(1);
                if ticks % 5 == 0 {
                    ossm::background::run_pending();
                }
                ticker.next().await;
            }
        });

        wasm_bindgen_futures::spawn_local(async move {
            runner.run(&sender, AnyPattern::all_builtin(), Delay).await
        });

        Self {
            motion,
            engine,
            patterns,
            samples,
        }
    }

    // ---- Commands, as the firmware's remotes send them ----

    pub fn play(&self, index: usize) {
        self.patterns.send(PatternEvent::Play(index));
    }

    pub fn pause(&self) {
        self.patterns.send(PatternEvent::Pause);
    }

    pub fn resume(&self) {
        self.patterns.send(PatternEvent::Resume);
    }

    pub fn stop(&self) {
        self.patterns.send(PatternEvent::Stop);
    }

    pub fn home(&self) {
        self.patterns.send(PatternEvent::Home);
    }

    /// Manual control: move to a position (0..1) and hold it, as the
    /// WebSocket `move` command does. Needs a firmware with manual mode.
    pub fn move_to(&self, position: f64) {
        self.patterns.move_to(position);
    }

    pub fn set_speed(&self, value: f64) {
        let _ = self.patterns.update(PatternUpdate::Speed(value));
    }

    pub fn set_depth(&self, value: f64) {
        let _ = self.patterns.update(PatternUpdate::Depth(value));
    }

    pub fn set_stroke(&self, value: f64) {
        let _ = self.patterns.update(PatternUpdate::Stroke(value));
    }

    pub fn set_sensation(&self, value: f64) {
        let _ = self.patterns.update(PatternUpdate::Sensation(value));
    }

    // ---- Pattern engine ----

    /// The usable range homing measured, [min, max] in mm, or empty before
    pub fn measured_range(&self) -> Vec<f64> {
        match ossm::range::measured() {
            Some((min, max)) => alloc::vec![min, max],
            None => alloc::vec![],
        }
    }

    /// 0 idle, 1 homing, 2 playing, 3 paused, 4 ready, 5 manual
    pub fn engine_phase(&self) -> u8 {
        self.engine.phase().as_u8()
    }

    /// The playing or paused pattern, -1 if none
    pub fn engine_pattern(&self) -> i32 {
        match self.engine.phase() {
            EnginePhase::Playing(idx) | EnginePhase::Paused(idx) => idx as i32,
            _ => -1,
        }
    }

    /// [depth, stroke, speed, sensation]
    pub fn pattern_state(&self) -> Vec<f64> {
        let s = self.engine.state();
        alloc::vec![s.depth, s.stroke, s.speed, s.sensation]
    }

    pub fn pattern_count(&self) -> usize {
        pattern_list().len()
    }

    pub fn pattern_name(&self, index: usize) -> String {
        pattern_list()
            .get(index)
            .map(|p| String::from(p.name))
            .unwrap_or_default()
    }

    pub fn pattern_description(&self, index: usize) -> String {
        pattern_description(index).map(String::from).unwrap_or_default()
    }

    // ---- Motion controller ----

    /// 0 disabled, 1 enabled, 2 ready, 3 moving, 4 stopping, 5 paused
    pub fn motion_phase(&self) -> u8 {
        phase_code(self.motion.state().phase)
    }

    pub fn torque(&self) -> f32 {
        self.motion.state().torque
    }

    /// Motion samples since the last call, flattened:
    /// [t_us, phase, position_mm, velocity_mm_s, acceleration_mm_s2, target_mm] per sample
    pub fn drain_samples(&mut self) -> Vec<f64> {
        let mut out = Vec::new();
        while let Some(result) = self.samples.try_next_message() {
            if let WaitResult::Message(s) = result {
                out.extend_from_slice(&[
                    s.timestamp_us as f64,
                    phase_code(s.phase) as f64,
                    s.position_mm,
                    s.velocity_mm_s,
                    s.acceleration_mm_s2,
                    s.target_mm,
                ]);
            }
        }
        out
    }

    // ---- Machine status ----

    /// 0 not homed, 1 homing, 2 homed, 3 failed
    pub fn homing_status(&self) -> u8 {
        match homing::info().status {
            HomingStatus::NotHomed => 0,
            HomingStatus::Homing => 1,
            HomingStatus::Homed => 2,
            HomingStatus::Failed => 3,
        }
    }

    pub fn homing_count(&self) -> u32 {
        homing::info().count
    }

    pub fn homing_ms(&self) -> u32 {
        homing::info().last_duration_ms
    }

    /// Test hook: raise a firmware fault (1 motor unresponsive, 2 motor power
    /// cycle, 3 board setup) and stop, as the firmware does when it halts.
    pub fn inject_fault(&self, code: u8) {
        let fault = match code {
            2 => Fault::MotorPowerCycle,
            3 => Fault::BoardSetup,
            _ => Fault::MotorUnresponsive,
        };
        ossm::fault::raise(fault);
        self.patterns.send(PatternEvent::Stop);
    }

    /// "" or the firmware's fault name
    pub fn fault(&self) -> String {
        String::from(match ossm::fault::raised() {
            None => "",
            Some(Fault::MotorUnresponsive) => "motor_unresponsive",
            Some(Fault::MotorPowerCycle) => "motor_power_cycle",
            Some(Fault::BoardSetup) => "board_setup",
        })
    }
}

fn phase_code(phase: MotionPhase) -> u8 {
    match phase {
        MotionPhase::Disabled => 0,
        MotionPhase::Enabled => 1,
        MotionPhase::Ready => 2,
        MotionPhase::Moving => 3,
        MotionPhase::Stopping => 4,
        MotionPhase::Paused => 5,
    }
}
