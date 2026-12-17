//! Controlling the machine over the WebSocket.
//!
//! Only clients that passed the encrypted handshake (see [`crate::secure`])
//! get this far. A client unlocks control by sending the control code (6
//! digits, kept by the platform across restarts, readable over an encrypted
//! BLE link, e.g. shown by the M5 remote as a QR code; the controlling client
//! can change it). One client controls at a time. It must send a
//! message at least every [`HEARTBEAT_TIMEOUT`]; if it goes quiet or
//! disconnects, the machine pauses (it stops moving but stays homed).

use core::cell::Cell;
use core::sync::atomic::{AtomicU8, Ordering};

use embassy_sync::blocking_mutex::{Mutex, raw::CriticalSectionRawMutex};
use embassy_time::Duration;

use crate::ControlCode;

type ChangeCode = fn(&ControlCode) -> Result<(), &'static str>;

/// The code that unlocks control, `None` when control is disabled
static CODE: Mutex<CriticalSectionRawMutex, Cell<Option<ControlCode>>> = Mutex::new(Cell::new(None));
static CHANGE_CODE: Mutex<CriticalSectionRawMutex, Cell<Option<ChangeCode>>> = Mutex::new(Cell::new(None));

pub(crate) fn init(code: Option<ControlCode>, change: Option<ChangeCode>) {
    CODE.lock(|cell| cell.set(code));
    CHANGE_CODE.lock(|cell| cell.set(change));
}

/// The current control code, `None` when control is disabled.
pub fn code() -> Option<ControlCode> {
    CODE.lock(|cell| cell.get())
}

/// Whether the controlling client can change the code.
pub fn code_changeable() -> bool {
    code().is_some() && CHANGE_CODE.lock(|cell| cell.get()).is_some()
}

/// Changes the control code: `text` must be 6 digits. The platform stores it.
pub fn change_code(text: &str) -> Result<(), &'static str> {
    let new: ControlCode = text.as_bytes().try_into().map_err(|_| "invalid")?;
    if !new.iter().all(u8::is_ascii_digit) {
        return Err("invalid");
    }
    let change = CHANGE_CODE.lock(|cell| cell.get()).ok_or("unavailable")?;
    if code().is_none() {
        return Err("unavailable");
    }
    change(&new)?;
    CODE.lock(|cell| cell.set(Some(new)));
    Ok(())
}

/// A controlling client that is silent for this long pauses the machine.
pub const HEARTBEAT_TIMEOUT: Duration = Duration::from_millis(2000);
/// Wrong codes before the connection is closed.
pub const MAX_CODE_FAILURES: u8 = 3;

/// The connection that controls the machine: 0 = none, else connection id + 1.
static CONTROLLER: AtomicU8 = AtomicU8::new(0);

/// Take control for connection `id`. False if another connection has it.
pub fn take(id: usize) -> bool {
    let me = id as u8 + 1;
    match CONTROLLER.compare_exchange(0, me, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => true,
        Err(current) => current == me,
    }
}

/// The connection that controls the machine, if any.
pub fn controller() -> Option<usize> {
    match CONTROLLER.load(Ordering::Acquire) {
        0 => None,
        me => Some(me as usize - 1),
    }
}

/// Give up control, if connection `id` has it.
pub fn release(id: usize) {
    let _ = CONTROLLER.compare_exchange(id as u8 + 1, 0, Ordering::AcqRel, Ordering::Acquire);
}

/// Compare without leaking how many leading digits were right.
pub fn code_matches(expected: &[u8], given: &str) -> bool {
    let given = given.as_bytes();
    if expected.is_empty() || expected.len() != given.len() {
        return false;
    }
    expected.iter().zip(given).fold(0u8, |diff, (a, b)| diff | (a ^ b)) == 0
}

/// A message from a client.
#[derive(Debug, PartialEq)]
pub enum Command<'a> {
    Auth(&'a str),
    Ping,
    Play(usize),
    Pause,
    Resume,
    Stop,
    /// Any of: speed, depth, stroke (0..1), sensation (-1..1)
    Set {
        speed: Option<f64>,
        depth: Option<f64>,
        stroke: Option<f64>,
        sensation: Option<f64>,
        /// Acceleration limit of manual moves, fraction of the machine max
        acceleration: Option<f64>,
    },
    /// Move to a position (fraction of the range, 0..1) and hold it
    Move(f64),
    /// Change the control code (6 digits)
    SetCode(&'a str),
    /// Torque settings, any of them (see [`tracking_update`])
    Tracking(ossm::tracking::Update),
    /// Announce a firmware image (see [`crate::update`]): its size in bytes
    /// and its SHA-256
    Update { size: u32, sha256: [u8; 32] },
}

/// Parse a message like `{"type":"play","pattern":3}`. Only flat objects with
/// string and number values are supported.
pub fn parse(text: &str) -> Option<Command<'_>> {
    match string_field(text, "type")? {
        "auth" => Some(Command::Auth(string_field(text, "code")?)),
        "ping" => Some(Command::Ping),
        "play" => {
            let pattern = number_field(text, "pattern")?;
            (0.0..256.0).contains(&pattern)
                .then(|| pattern as usize)
                .filter(|idx| *idx as f64 == pattern)
                .map(Command::Play)
        }
        "pause" => Some(Command::Pause),
        "resume" => Some(Command::Resume),
        "stop" => Some(Command::Stop),
        "tracking" => tracking_update(text).map(Command::Tracking),
        "update" => {
            let size = number_field(text, "size")?;
            let sha256 = crate::update::parse_hex::<32>(string_field(text, "sha256")?)?;
            (size >= 1.0 && size <= u32::MAX as f64 && size as u32 as f64 == size)
                .then(|| Command::Update { size: size as u32, sha256 })
        }
        "code" => Some(Command::SetCode(string_field(text, "code")?)),
        "move" => number_field(text, "position")
            .filter(|position| (0.0..=1.0).contains(position))
            .map(Command::Move),
        "set" => {
            let set = Command::Set {
                speed: number_field(text, "speed"),
                depth: number_field(text, "depth"),
                stroke: number_field(text, "stroke"),
                sensation: number_field(text, "sensation"),
                acceleration: number_field(text, "acceleration"),
            };
            (set != Command::Set { speed: None, depth: None, stroke: None, sensation: None, acceleration: None })
                .then_some(set)
        }
        _ => None,
    }
}

/// The Torque settings in a `tracking` message. Each field is optional, but
/// at least one is needed; a field that is present must be valid. Older
/// clients send `speed` (now `rspeed`) and `stall` (now `detect`).
fn tracking_update(text: &str) -> Option<ossm::tracking::Update> {
    use ossm::tracking::{After, RetryForce, Update};
    // Absent: Ok(None). Present but not a whole number in range: Err.
    let integer = |name, min: u16, max: u16| -> Result<Option<u16>, ()> {
        if raw_field(text, name).is_none() {
            return Ok(None);
        }
        let value = number_field(text, name).ok_or(())?;
        let whole = value == value as u16 as f64 && (f64::from(min)..=f64::from(max)).contains(&value);
        if whole { Ok(Some(value as u16)) } else { Err(()) }
    };
    fn choice<T>(text: &str, name: &str, parse: fn(&str) -> Option<T>) -> Result<Option<T>, ()> {
        if raw_field(text, name).is_none() {
            return Ok(None);
        }
        string_field(text, name).and_then(parse).map(Some).ok_or(())
    }
    let either = |new: Option<u16>, old: Option<u16>| new.or(old);
    let hold_ms = integer("hold", 0, 5000).ok()?;
    if hold_ms.is_some_and(|ms| ms % 100 != 0) {
        return None;
    }
    let update = Update {
        output_pct: integer("output", 5, 100).ok()?,
        acceleration_mm_s2: integer("accel", 50, 300).ok()?,
        error_mm: integer("error", 2, 10).ok()?,
        give_mm: integer("give", 0, 40).ok()?,
        hold_ms,
        attempts: integer("attempts", 1, u16::from(ossm::tracking::KEEP_TRYING)).ok()?.map(|n| n as u8),
        give_speed_mm_s: integer("gspeed", 10, 120).ok()?,
        retry_speed_mm_s: either(integer("rspeed", 5, 60).ok()?, integer("speed", 5, 60).ok()?),
        retry_force: choice(text, "rforce", RetryForce::parse).ok()?,
        after: choice(text, "after", After::parse).ok()?,
        creep_mm: integer("creep", 0, 10).ok()?,
        detect_ms: either(integer("detect", 100, 1000).ok()?, integer("stall", 100, 1000).ok()?),
    };
    (!update.is_empty()).then_some(update)
}

/// The raw value after `"key":`
fn raw_field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let mut rest = text;
    loop {
        let start = rest.find('"')?;
        let after = &rest[start + 1..];
        let end = after.find('"')?;
        let name = &after[..end];
        let tail = after[end + 1..].trim_start();
        if name == key {
            if let Some(value) = tail.strip_prefix(':') {
                return Some(value.trim_start());
            }
        }
        rest = &after[end + 1..];
    }
}

pub(crate) fn string_field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let value = raw_field(text, key)?.strip_prefix('"')?;
    Some(&value[..value.find('"')?])
}

fn number_field(text: &str, key: &str) -> Option<f64> {
    let value = raw_field(text, key)?;
    let end = value
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E')))
        .unwrap_or(value.len());
    let number: f64 = value[..end].parse().ok()?;
    number.is_finite().then_some(number)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_old_five_tracking_limits() {
        use ossm::tracking::Update;
        let config = r#"{"type":"tracking","output":100,"speed":20,"accel":100,"error":6,"stall":500}"#;
        assert_eq!(
            parse(config),
            Some(Command::Tracking(Update {
                output_pct: Some(100),
                retry_speed_mm_s: Some(20),
                acceleration_mm_s2: Some(100),
                error_mm: Some(6),
                detect_ms: Some(500),
                ..Update::default()
            }))
        );
        for (old, bad) in [(":100,", ":101,"), (":20,", ":0,"), (":6,", ":2.5,"), (":500}", ":5000}")] {
            assert_eq!(parse(&config.replacen(old, bad, 1)), None);
        }
    }

    #[test]
    fn parses_resistance_settings() {
        use ossm::tracking::{After, RetryForce, Settings, Update};
        let all = r#"{"type":"tracking","give":25,"hold":2000,"attempts":2,"gspeed":40,"rspeed":15,"rforce":"softer","after":"reverse","creep":0,"detect":350,"output":80,"accel":150,"error":4}"#;
        let Some(Command::Tracking(update)) = parse(all) else { panic!() };
        let soft = update.apply(Settings::DEFAULT);
        assert_eq!(soft, Settings {
            give_mm: 25,
            hold_ms: 2000,
            attempts: 2,
            give_speed_mm_s: 40,
            retry_speed_mm_s: 15,
            retry_force: RetryForce::Softer,
            after: After::Reverse,
            creep_mm: 0,
            detect_ms: 350,
            output_pct: 80,
            acceleration_mm_s2: 150,
            error_mm: 4,
        });
        assert!(soft.valid());
        assert_eq!(
            parse(r#"{"type":"tracking","after":"pause"}"#),
            Some(Command::Tracking(Update { after: Some(After::Pause), ..Update::default() }))
        );
        // The new name wins over the old one
        let Some(Command::Tracking(update)) = parse(r#"{"type":"tracking","rspeed":50,"speed":20}"#) else { panic!() };
        assert_eq!(update.retry_speed_mm_s, Some(50));
        for bad in [
            r#"{"type":"tracking"}"#,
            r#"{"type":"tracking","give":41}"#,
            r#"{"type":"tracking","give":-1}"#,
            r#"{"type":"tracking","hold":150}"#,
            r#"{"type":"tracking","hold":5100}"#,
            r#"{"type":"tracking","attempts":7}"#,
            r#"{"type":"tracking","attempts":0}"#,
            r#"{"type":"tracking","gspeed":9}"#,
            r#"{"type":"tracking","rspeed":61}"#,
            r#"{"type":"tracking","rforce":"harder"}"#,
            r#"{"type":"tracking","after":3}"#,
            r#"{"type":"tracking","creep":11}"#,
            r#"{"type":"tracking","detect":50}"#,
            r#"{"type":"tracking","give":12,"detect":"fast"}"#,
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn parses_commands() {
        assert_eq!(parse(r#"{"type":"auth","code":"042137"}"#), Some(Command::Auth("042137")));
        assert_eq!(parse(r#"{"type":"ping"}"#), Some(Command::Ping));
        assert_eq!(parse(r#"{ "type" : "play" , "pattern" : 7 }"#), Some(Command::Play(7)));
        assert_eq!(parse(r#"{"type":"stop"}"#), Some(Command::Stop));
        assert_eq!(parse(r#"{"type":"move","position":0.25}"#), Some(Command::Move(0.25)));
        assert_eq!(parse(r#"{"type":"move","position":1}"#), Some(Command::Move(1.0)));
        assert_eq!(parse(r#"{"type":"code","code":"271828"}"#), Some(Command::SetCode("271828")));
        assert_eq!(
            parse(r#"{"type":"update","size":1048576,"sha256":"00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff"}"#),
            Some(Command::Update {
                size: 1_048_576,
                sha256: [
                    0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff,
                    0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff,
                ],
            })
        );
        assert_eq!(
            parse(r#"{"type":"set","speed":0.5,"sensation":-0.25}"#),
            Some(Command::Set { speed: Some(0.5), depth: None, stroke: None, sensation: Some(-0.25), acceleration: None })
        );
        assert_eq!(
            parse(r#"{"type":"set","acceleration":0.05}"#),
            Some(Command::Set { speed: None, depth: None, stroke: None, sensation: None, acceleration: Some(0.05) })
        );
    }

    #[test]
    fn rejects_bad_messages() {
        assert_eq!(parse(r#"{"type":"play","pattern":-1}"#), None);
        assert_eq!(parse(r#"{"type":"play","pattern":1.5}"#), None);
        assert_eq!(parse(r#"{"type":"play"}"#), None);
        assert_eq!(parse(r#"{"type":"set"}"#), None);
        assert_eq!(parse(r#"{"type":"set","speed":"fast"}"#), None);
        assert_eq!(parse(r#"{"type":"move","position":1.5}"#), None);
        assert_eq!(parse(r#"{"type":"move","position":-0.1}"#), None);
        assert_eq!(parse(r#"{"type":"move"}"#), None);
        assert_eq!(parse(r#"{"type":"explode"}"#), None);
        assert_eq!(parse(r#"{"type":"update","size":10,"sha256":"00"}"#), None);
        assert_eq!(
            parse(r#"{"type":"update","size":1.5,"sha256":"00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff"}"#),
            None
        );
        assert_eq!(parse("not json"), None);
        // A value that looks like a key does not count
        assert_eq!(parse(r#"{"note":"type","type":"pause"}"#), Some(Command::Pause));
    }

    #[test]
    fn codes() {
        assert!(code_matches(b"123456", "123456"));
        assert!(!code_matches(b"123456", "123457"));
        assert!(!code_matches(b"123456", "12345"));
        assert!(!code_matches(b"", ""));
    }

    #[test]
    fn one_controller() {
        assert!(take(0));
        assert!(take(0));
        assert!(!take(1));
        release(1);
        assert!(!take(1));
        release(0);
        assert!(take(1));
        release(1);
    }
}
