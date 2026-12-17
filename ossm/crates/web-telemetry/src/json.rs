//! The JSON messages sent to clients.

use alloc::string::String;
use core::fmt::Write;

use ossm::fault::Fault;
use ossm::homing::{HomingInfo, HomingStatus};
use ossm::{MotionPhase, MotionSample, MotionState};
use pattern_engine::{EnginePhase, PatternState, pattern_list};

use crate::MachineInfo;

/// Version of the message format. Incremented on breaking changes.
pub const PROTOCOL_VERSION: u32 = 2;

pub fn hello(info: &MachineInfo, control: bool) -> String {
    let mut out = String::with_capacity(4096);
    let _ = write!(
        out,
        r#"{{"type":"hello","protocol":{},"rateHz":{:.0},"minPosition":{:.1},"maxPosition":{:.1},"maxVelocity":{:.1},"maxAcceleration":{:.1},"control":{},"manual":true,"acceleration":true,"patterns":["#,
        PROTOCOL_VERSION,
        1.0 / info.update_interval_secs,
        info.min_position_mm,
        info.max_position_mm,
        info.max_velocity_mm_s,
        info.max_acceleration_mm_s2,
        control,
    );
    for (idx, pattern) in pattern_list().iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, r#"{{"idx":{},"name":"#, idx);
        push_json_string(&mut out, pattern.name);
        out.push_str(r#","description":"#);
        push_json_string(&mut out, pattern.description);
        out.push('}');
    }
    out.push(']');
    // The controlling client can change the control code (`code` message)
    if crate::control::code_changeable() {
        out.push_str(r#","codeChange":true"#);
    }
    // What runs, and whether it can be updated over the network (see `update`)
    if let Some(firmware) = crate::update::firmware() {
        out.push_str(r#","firmware":{"version":"#);
        push_json_string(&mut out, firmware.version);
        out.push_str(r#","variant":"#);
        push_json_string(&mut out, firmware.variant);
        match crate::update::updater() {
            Some(updater) => {
                let _ = write!(out, r#","update":true,"capacity":{}"#, updater.capacity);
            }
            None => out.push_str(r#","update":false"#),
        }
        let _ = write!(out, r#","rolledBack":{}}}"#, firmware.rolled_back);
    }
    // After a crash: the message and backtrace of the panic, see `status.lastReset`
    if let Some((message, backtrace)) = crate::diagnostics::last_reset().and_then(|last| last.panic) {
        out.push_str(r#","lastPanic":{"message":"#);
        push_json_string(&mut out, message);
        out.push_str(r#","backtrace":["#);
        for (idx, pc) in backtrace.iter().filter(|pc| **pc != 0).enumerate() {
            if idx > 0 {
                out.push(',');
            }
            let _ = write!(out, r#""0x{:08x}""#, pc);
        }
        out.push_str("]}");
    }
    out.push('}');
    out
}

/// `torque`: the motor's current torque limit (0..1)
pub fn motion<const N: usize>(sample: &MotionSample, torque: f32, out: &mut heapless::String<N>) {
    out.clear();
    let _ = write!(
        out,
        r#"{{"type":"motion","t":{},"phase":"{}","position":{:.2},"velocity":{:.1},"acceleration":{:.0},"target":{:.2},"torque":{:.2},"w":{},"busy":{}}}"#,
        sample.timestamp_us,
        motion_phase(sample.phase),
        sample.position_mm,
        sample.velocity_mm_s,
        sample.acceleration_mm_s2,
        sample.target_mm,
        torque,
        sample.wall_us,
        sample.busy_us,
    );
    if let Some(feedback) = sample.feedback {
        out.pop();
        let _ = write!(out, r#","measured":{:.2},"errorMm":{:.2},"recovering":{}"#,
            feedback.position_mm, feedback.error_mm, feedback.recovering);
        if let Some(amps) = feedback.current_a {
            let _ = write!(out, r#","currentA":{:.3}"#, amps);
        }
        let _ = out.push('}');
    }
}

/// Machine status: motor, calibration (homing), faults, connections.
pub struct Status {
    pub motion: MotionState,
    pub homing: HomingInfo,
    pub fault: Option<Fault>,
    pub uptime_ms: u64,
    pub clients: u8,
    /// `free`, `you` or `other`
    pub control: &'static str,
}

/// The parts of [`Status`] that are sent as soon as they change
#[derive(Clone, Copy, PartialEq)]
pub struct StatusKey(MotionPhase, HomingInfo, Option<Fault>, u8, &'static str);

impl Status {
    pub fn key(&self) -> StatusKey {
        StatusKey(self.motion.phase, self.homing, self.fault, self.clients, self.control)
    }
}

pub fn status<const N: usize>(status: &Status, out: &mut heapless::String<N>) {
    out.clear();
    let homing = match status.homing.status {
        HomingStatus::NotHomed => "not_homed",
        HomingStatus::Homing => "homing",
        HomingStatus::Homed => "homed",
        HomingStatus::Failed => "failed",
    };
    let fault = match status.fault {
        None => "null",
        Some(Fault::MotorUnresponsive) => r#""motor_unresponsive""#,
        Some(Fault::MotorPowerCycle) => r#""motor_power_cycle""#,
        Some(Fault::Tracking) => r#""tracking""#,
        Some(Fault::BoardSetup) => r#""board_setup""#,
    };
    let _ = write!(
        out,
        r#"{{"type":"status","motor":"{}","homing":"{}","homingCount":{},"homingMs":{},"fault":{},"torque":{:.2},"uptime":{},"clients":{},"control":"{}"}}"#,
        motion_phase(status.motion.phase),
        homing,
        status.homing.count,
        status.homing.last_duration_ms,
        fault,
        status.motion.torque,
        status.uptime_ms / 1000,
        status.clients,
        status.control,
    );
    // Once homing measured the rail, its usable range replaces the one from `hello`
    if let Some((min, max)) = ossm::range::measured() {
        out.pop();
        let _ = write!(out, r#","minPosition":{:.1},"maxPosition":{:.1}}}"#, min, max);
    }
    if let Some((free, min)) = crate::diagnostics::heap() {
        out.pop();
        let _ = write!(out, r#","heapFree":{},"heapMin":{}}}"#, free, min);
    }
    if let Some((unused, size)) = crate::diagnostics::main_stack() {
        out.pop();
        let _ = write!(out, r#","mainStackUnused":{},"mainStackSize":{}}}"#, unused, size);
    }
    if let Some(packed) = crate::diagnostics::core1() {
        out.pop();
        let _ = write!(
            out,
            r#","core1":{{"stage":{},"motion":{},"ticks":{}}}}}"#,
            packed >> 28,
            (packed >> 24) & 0xF,
            packed & 0x00FF_FFFF
        );
    }
    if let Some((unused, size)) = crate::diagnostics::stack() {
        out.pop();
        let _ = write!(out, r#","stackUnused":{},"stackSize":{}}}"#, unused, size);
    }
    // Why the previous run ended, e.g. after a crash
    if let Some(last) = crate::diagnostics::last_reset() {
        out.pop();
        let _ = write!(out, r#","lastReset":{{"reason":"{}""#, last.reason);
        if let Some(uptime) = last.uptime_secs {
            let _ = write!(out, r#","uptime":{}"#, uptime);
        }
        if let Some(heap_min) = last.heap_min {
            let _ = write!(out, r#","heapMin":{}"#, heap_min);
        }
        let _ = out.push_str("}}");
    }
}

pub fn state<const N: usize>(phase: EnginePhase, state: &PatternState, out: &mut heapless::String<N>) {
    out.clear();
    let (engine, pattern) = match phase {
        EnginePhase::Idle => ("idle", None),
        EnginePhase::Homing => ("homing", None),
        EnginePhase::Ready => ("ready", None),
        EnginePhase::Playing(idx) => ("playing", Some(idx)),
        EnginePhase::Paused(idx) => ("paused", Some(idx)),
        EnginePhase::Manual => ("manual", None),
    };
    let _ = write!(out, r#"{{"type":"state","engine":"{}","pattern":"#, engine);
    let _ = match pattern {
        Some(idx) => write!(out, "{}", idx),
        None => write!(out, "null"),
    };
    let _ = write!(
        out,
        r#","depth":{:.3},"stroke":{:.3},"speed":{:.3},"sensation":{:.3}}}"#,
        state.depth, state.stroke, state.speed, state.sensation,
    );
    out.pop();
    tracking(&ossm::tracking::settings(), &ossm::tracking::status(), out);
    let _ = out.push('}');
}

/// Torque settings and where it is in handling resistance. `speed` and
/// `stall` repeat `rspeed` and `detect` for older clients.
fn tracking<const N: usize>(cfg: &ossm::tracking::Settings, status: &ossm::tracking::Status, out: &mut heapless::String<N>) {
    let _ = write!(out,
        r#","tracking":{{"output":{},"speed":{},"accel":{},"error":{},"stall":{},"give":{},"hold":{},"attempts":{},"gspeed":{},"rspeed":{},"rforce":"{}","after":"{}","creep":{},"detect":{},"phase":"{}","attempt":{},"limit":"#,
        cfg.output_pct, cfg.retry_speed_mm_s, cfg.acceleration_mm_s2, cfg.error_mm, cfg.detect_ms,
        cfg.give_mm, cfg.hold_ms, cfg.attempts, cfg.give_speed_mm_s, cfg.retry_speed_mm_s,
        cfg.retry_force.name(), cfg.after.name(), cfg.creep_mm, cfg.detect_ms,
        status.phase.name(), status.attempt);
    let _ = match status.limit_mm {
        Some(mm) => write!(out, "{:.1}}}", mm),
        None => write!(out, "null}}"),
    };
}

#[cfg(test)]
mod tracking_tests {
    use ossm::tracking::{After, Phase, RetryForce, Settings, Status};

    #[test]
    fn state_reports_settings_and_phase_within_the_message_size() {
        let cfg = Settings { retry_force: RetryForce::Softer, after: After::Reverse, ..Settings::DEFAULT };
        let status = Status { phase: Phase::Retry, attempt: 2, limit_mm: Some(123.4) };
        let mut out: heapless::String<448> = heapless::String::new();
        out.push_str(r#"{"type":"state","engine":"playing","pattern":15,"depth":1.000,"stroke":1.000,"speed":1.000,"sensation":-1.000"#).unwrap();
        super::tracking(&cfg, &status, &mut out);
        out.push('}').unwrap();
        assert_eq!(&out[out.find(",\"tracking\"").unwrap()..],
            r#","tracking":{"output":100,"speed":25,"accel":100,"error":6,"stall":300,"give":12,"hold":1000,"attempts":3,"gspeed":60,"rspeed":25,"rforce":"softer","after":"reverse","creep":0,"detect":300,"phase":"retry","attempt":2,"limit":123.4}}"#);
        // Room left for the largest values
        assert!(out.len() < 400, "{}", out.len());
        out.clear();
        super::tracking(&cfg, &Status::default(), &mut out);
        assert!(out.ends_with(r#""phase":"push","attempt":0,"limit":null}"#), "{out}");
    }
}

fn motion_phase(phase: MotionPhase) -> &'static str {
    match phase {
        MotionPhase::Disabled => "disabled",
        MotionPhase::Enabled => "enabled",
        MotionPhase::Ready => "ready",
        MotionPhase::Moving => "moving",
        MotionPhase::Stopping => "stopping",
        MotionPhase::Paused => "paused",
    }
}

fn push_json_string(out: &mut String, value: &str) {
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Appends `text` as the inside of a JSON string.
pub fn push_escaped<const N: usize>(out: &mut heapless::String<N>, text: &str) {
    for c in text.chars() {
        // Cut off silently when full, like the other messages
        let _ = match c {
            '"' => out.push_str("\\\"").is_ok(),
            '\\' => out.push_str("\\\\").is_ok(),
            '\n' => out.push_str("\\n").is_ok(),
            c if (c as u32) < 0x20 => write!(out, "\\u{:04x}", c as u32).is_ok(),
            c => out.push(c).is_ok(),
        };
    }
}

#[cfg(test)]
mod escape_tests {
    #[test]
    fn escapes_quotes_backslashes_and_control_characters() {
        let mut out: heapless::String<64> = heapless::String::new();
        super::push_escaped(&mut out, "a\"b\\c\nd\te");
        assert_eq!(out.as_str(), r#"a\"b\\c\nd\u0009e"#);
    }
}
