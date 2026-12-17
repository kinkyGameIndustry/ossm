//! The machine side of the M5 remote against the bytes the remote sends.
//!
//! `REMOTE_PACKETS` are what the remote's own code (`OSSM-M5-Remote`,
//! `src/m5_protocol.h`) produces; its host test (`test/run.sh` there) writes
//! them to a file. With `M5_REMOTE_VECTORS=<that file>` these tests also check
//! the live file, and with `OSSM_VECTORS_OUT=<file>` they write what the
//! machine sends, for the remote's test to decode.

use std::collections::BTreeMap;
use std::pin::pin;
use std::task::{Context, Waker};

use embassy_time::{Duration, MockDriver, Ticker, Timer};
use modes::{Modes, OssmMode, RemoteId, Scope, SupervisorCell, patterns};
use ossm::{MechanicalConfig, MotionChannels, MotionLimits};
use ossm_m5_remote::handler::{LinkState, MAX_NO_REMOTE_HEARTBEAT_MS, adds_peer, handle_packet};
use ossm_m5_remote::protocol::{
    M5_ID, M5Command, M5Packet, OSSM_ID, PACKET_SIZE, REMOTE_PATTERNS, RemoteConfig,
    engine_to_remote, remote_to_engine,
};
use pattern_engine::{EnginePhase, PatternEngine, pattern_list};
use sim_board::SimBoard;
use sim_motor::SimMotor;
use zerocopy::IntoBytes;

/// What the remote sends, from its host test (`test/vectors/remote_to_ossm.txt`).
const REMOTE_PACKETS: &str = include_str!("vectors/remote_to_ossm.txt");

/// The remote's own copy of the pattern list (`T_PATTERN_OPTIONS` in its
/// `src/language.h`): must be the engine's list, as the remote selects by index.
const REMOTE_PATTERN_OPTIONS: [&str; 16] = [
    "Simple Stroke",
    "Deeper",
    "Half'n'Half",
    "Hammerjack",
    "Humanize",
    "Insist",
    "Jackhammer",
    "Knot",
    "Pull",
    "Push",
    "Robo Stroke",
    "Stop'n'Go",
    "Stutter",
    "Teasing Pounding",
    "Torque",
    "None",
];

const CONFIG: RemoteConfig = RemoteConfig {
    max_velocity_mm_s: 600.0,
    max_travel_mm: 180.0,
};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

/// `name hex` lines, `#` comments
fn parse_vectors(text: &str) -> BTreeMap<String, Vec<u8>> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (name, bytes) = line.split_once(' ').expect("name hex");
            (name.to_string(), unhex(bytes.trim()))
        })
        .collect()
}

fn remote_packets() -> BTreeMap<String, Vec<u8>> {
    let golden = parse_vectors(REMOTE_PACKETS);
    if let Ok(path) = std::env::var("M5_REMOTE_VECTORS") {
        let live = parse_vectors(&std::fs::read_to_string(&path).expect("M5_REMOTE_VECTORS"));
        assert_eq!(live, golden, "the remote now sends other bytes: update tests/vectors");
    }
    golden
}

fn packet(name: &str) -> M5Packet {
    let packets = remote_packets();
    let bytes = packets.get(name).unwrap_or_else(|| panic!("no vector {name}"));
    assert_eq!(bytes.len(), PACKET_SIZE, "{name}");
    M5Packet::decode(bytes).unwrap_or_else(|| panic!("{name} does not decode"))
}

#[test]
fn layout_matches_the_remote() {
    assert_eq!(core::mem::size_of::<M5Packet>(), 36);
    let p = M5Packet {
        speed: 1.0,
        depth: 2.0,
        stroke: 3.0,
        sensation: 4.0,
        pattern: 5.0,
        rstate: true,
        connected: false,
        heartbeat: true,
        _padding: false,
        command: M5Command::PatternEngine,
        value: -0.5,
        target: M5_ID,
    };
    let b = p.as_bytes();
    // Little endian f32s at 0..20, bools at 20..24, i32 command at 24,
    // f32 value at 28, i32 target at 32: the remote's struct_message
    assert_eq!(&b[0..4], &1.0f32.to_le_bytes());
    assert_eq!(&b[16..20], &5.0f32.to_le_bytes());
    assert_eq!(&b[20..24], &[1, 0, 1, 0]);
    assert_eq!(&b[24..28], &30i32.to_le_bytes());
    assert_eq!(&b[28..32], &(-0.5f32).to_le_bytes());
    assert_eq!(&b[32..36], &99i32.to_le_bytes());
}

#[test]
fn decodes_every_packet_the_remote_sends() {
    let expected: &[(&str, M5Command, f32)] = &[
        ("search", M5Command::Heartbeat, 0.0),
        ("heartbeat", M5Command::Heartbeat, 0.0),
        ("speed_150", M5Command::Speed, 150.0),
        ("speed_600", M5Command::Speed, 600.0),
        ("depth_135", M5Command::Depth, 135.0),
        ("stroke_90", M5Command::Stroke, 90.0),
        ("sensation_-40", M5Command::Sensation, -40.0),
        ("sensation_100", M5Command::Sensation, 100.0),
        ("sensation_-100", M5Command::Sensation, -100.0),
        ("pattern_engine_14", M5Command::PatternEngine, 14.0),
        ("pattern_engine_7", M5Command::PatternEngine, 7.0),
        ("pattern_legacy_2", M5Command::Pattern, 2.0),
        ("on", M5Command::On, 0.0),
        ("off", M5Command::Off, 0.0),
        ("setup_depth", M5Command::SetupDI, 0.0),
    ];
    let packets = remote_packets();
    assert_eq!(packets.len(), expected.len());
    for (name, command, value) in expected {
        let p = packet(name);
        assert_eq!(p.command, *command, "{name}");
        assert_eq!(p.value, *value, "{name}");
        assert_eq!(p.target, OSSM_ID, "{name}");
        assert!(!p._padding && !p.rstate, "{name}");
        assert_eq!(p.heartbeat, *command == M5Command::Heartbeat, "{name}");
    }
}

#[test]
fn rejects_malformed_packets() {
    let good = packet("on").as_bytes().to_vec();
    assert!(M5Packet::decode(&good[..35]).is_none());
    let mut longer = good.clone();
    longer.push(0);
    assert!(M5Packet::decode(&longer).is_none());
    let mut bad_bool = good.clone();
    bad_bool[23] = 2;
    assert!(M5Packet::decode(&bad_bool).is_none());
    let mut unknown = good.clone();
    unknown[24..28].copy_from_slice(&15i32.to_le_bytes());
    assert!(M5Packet::decode(&unknown).is_none());
    // Any alignment: the radio's buffer need not be aligned for f32
    let mut shifted = vec![0u8];
    shifted.extend_from_slice(&good);
    assert_eq!(M5Packet::decode(&shifted[1..]).unwrap().command, M5Command::On);
}

#[test]
fn what_the_machine_sends() {
    let heartbeat = M5Packet::heartbeat(&CONFIG, 0);
    let on = M5Packet::ack(M5Command::On);
    let off = M5Packet::ack(M5Command::Off);
    // Knot is on the original roller (7), Torque is not (0)
    let heartbeat_knot = M5Packet::heartbeat(&CONFIG, 7);
    let heartbeat_torque = M5Packet::heartbeat(&CONFIG, 14);
    assert_eq!(heartbeat_knot.pattern, 7.0);
    assert_eq!(heartbeat_torque.pattern, 0.0);

    let vectors = [
        ("heartbeat", heartbeat),
        ("heartbeat_knot", heartbeat_knot),
        ("ack_on", on),
        ("ack_off", off),
    ];
    // The heartbeat's command marks ossm-rs for the remote: 30, which the
    // original protocol does not have
    assert_eq!(heartbeat.command, M5Command::PatternEngine);
    assert_eq!(heartbeat.command as i32, 30);
    // Checked by hand: 600.0 = 0x44160000, 180.0 = 0x43340000, 7.0 = 0x40e00000,
    // little endian; connected = 1; command 30/11/10; target 99
    let golden = [
        "0000164400003443000000000000000000000000000100001e0000000000000063000000",
        "000016440000344300000000000000000000e040000100001e0000000000000063000000",
        "0000000000000000000000000000000000000000000000000b0000000000000063000000",
        "0000000000000000000000000000000000000000000000000a0000000000000063000000",
    ];
    let mut out = String::from("# What the OSSM sends (ossm-m5-remote tests/m5_remote.rs)\n");
    for (name, packet) in &vectors {
        assert_eq!(packet.target, M5_ID);
        out += &format!("{name} {}\n", hex(packet.as_bytes()));
    }
    if let Ok(path) = std::env::var("OSSM_VECTORS_OUT") {
        std::fs::write(path, &out).unwrap();
    }
    for ((name, packet), expected) in vectors.iter().zip(golden) {
        assert_eq!(hex(packet.as_bytes()), expected, "{name}");
    }
}

#[test]
fn pattern_lists() {
    let names: Vec<_> = pattern_list().iter().map(|meta| meta.name).collect();
    assert_eq!(names, REMOTE_PATTERN_OPTIONS, "update T_PATTERN_OPTIONS in the remote");
    if let Ok(path) = std::env::var("OSSM_PATTERNS_OUT") {
        std::fs::write(path, names.join("\n") + "\n").unwrap();
    }
    // Every name on the original roller exists, both ways
    for (idx, name) in REMOTE_PATTERNS.iter().enumerate() {
        let engine = remote_to_engine(idx as u32).unwrap_or_else(|| panic!("{name}"));
        assert_eq!(pattern_list()[engine].name, *name);
        assert_eq!(engine_to_remote(engine as u32), Some(idx as u32));
    }
    assert_eq!(remote_to_engine(8), None);
}

#[test]
fn pairing() {
    let search = packet("search");
    let heartbeat = packet("heartbeat");
    // A remote searching by broadcast, and one that paired before the
    // machine restarted (it sends to the machine's address)
    assert!(adds_peer(&search, false));
    assert!(adds_peer(&heartbeat, false));
    assert!(!adds_peer(&heartbeat, true));
    // Not for the machine: e.g. the machine's own packet type
    assert!(!adds_peer(&M5Packet::heartbeat(&CONFIG, 0), false));
}

#[test]
fn heartbeat_timeout() {
    with_machine(|m5| async move {
        let link = LinkState::new();
        assert_eq!(link.check_heartbeat(1_000), None);
        assert!(!link.is_connected());
        let heartbeat = packet("heartbeat");
        assert_eq!(handle_packet(m5, &link, &heartbeat, &CONFIG, 5_000).await, None);
        assert_eq!(link.check_heartbeat(5_500), Some(true));
        assert!(link.is_connected());
        assert_eq!(link.check_heartbeat(5_000 + MAX_NO_REMOTE_HEARTBEAT_MS), None);
        assert_eq!(link.check_heartbeat(5_001 + MAX_NO_REMOTE_HEARTBEAT_MS), Some(false));
        assert_eq!(link.check_heartbeat(30_000), None);
        // Commands alone do not keep the link: only heartbeats
        handle_packet(m5, &link, &packet("speed_150"), &CONFIG, 40_000).await;
        assert_eq!(link.check_heartbeat(40_001), None);
    });
}

/// Runs `scenario` against the real supervisor, pattern engine and motion
/// controller on a virtual clock, like the modes crate's tests.
fn with_machine<F, Fut>(scenario: F)
where
    F: FnOnce(&'static modes::RemoteHandle<OssmMode>) -> Fut,
    Fut: core::future::Future<Output = ()>,
{
    // One virtual clock for the whole process: one machine at a time
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (receiver, _observer, motion) = Box::leak(Box::new(MotionChannels::new())).split();
    let (runner, _, sender) = Box::leak(Box::new(PatternEngine::new())).split();
    let board = SimBoard::new(
        SimMotor::new(),
        Box::leak(Box::new(MechanicalConfig::default())),
    );
    let limits = MotionLimits {
        min_position_mm: 10.0,
        max_position_mm: 190.0,
        ..Default::default()
    };
    let mut controller = receiver.into_controller(board, limits, 0.01);
    let modes = Modes::new()
        .mode(OssmMode::Patterns, patterns)
        .start_in(OssmMode::Patterns);
    let (supervisor, remotes) = Box::leak(Box::new(SupervisorCell::new())).init(modes, sender);
    let scope = Scope::new()
        .sends::<modes::PatternInput>()
        .switches_modes();
    let m5: &'static _ = Box::leak(Box::new(remotes.handle(RemoteId::M5, scope)));
    let mut motor = pin!(async {
        let mut tick = Ticker::every(Duration::from_millis(10));
        loop {
            controller.update().await.unwrap();
            tick.next().await;
        }
    });
    let mut run = pin!(supervisor.run(motion, runner));
    let mut scenario = pin!(scenario(m5));
    let mut cx = Context::from_waker(Waker::noop());
    for _ in 0..40000 {
        assert!(motor.as_mut().poll(&mut cx).is_pending());
        assert!(run.as_mut().poll(&mut cx).is_pending());
        if scenario.as_mut().poll(&mut cx).is_ready() {
            return;
        }
        MockDriver::get().advance(Duration::from_millis(5));
    }
    panic!("scenario stalled at {:?}", m5.status());
}

/// A session as the remote drives it: the bytes it sends for each user
/// action, and what the machine does.
#[test]
fn session() {
    with_machine(|m5| async move {
        let link = LinkState::new();
        let wait = |phase: EnginePhase| async move {
            for _ in 0..2000 {
                if m5.status().engine == phase {
                    return;
                }
                Timer::after_millis(10).await;
            }
            panic!("expected {phase:?}, saw {:?}", m5.status());
        };
        let mut now = 1_000;
        let mut send = async |name: &str| {
            now += 100;
            let ack = handle_packet(m5, &link, &packet(name), &CONFIG, now).await;
            Timer::after_millis(20).await;
            ack
        };

        // Found by its search, then the remote sends its settings (sendAllSettings)
        assert_eq!(send("search").await, None);
        assert_eq!(send("pattern_engine_14").await, None);
        assert_eq!(send("depth_135").await, None);
        assert_eq!(send("stroke_90").await, None);
        assert_eq!(send("sensation_-40").await, None);
        assert_eq!(send("speed_150").await, None);
        let state = m5.status().pattern;
        // mm and mm/s from the remote, fractions in the engine
        assert_eq!(
            (state.speed, state.depth, state.stroke, state.sensation),
            (0.25, 0.75, 0.5, -0.4)
        );
        // Selected while off: nothing plays yet
        assert_eq!(link.current_pattern(), 14);
        assert!(!matches!(m5.status().engine, EnginePhase::Playing(_)));

        // Start: plays the selected pattern (Torque) and acks
        assert_eq!(send("on").await, Some(M5Command::On));
        wait(EnginePhase::Playing(14)).await;
        // Another pattern while playing switches at once
        assert_eq!(send("pattern_engine_7").await, None);
        wait(EnginePhase::Playing(7)).await;
        // The original roller's index 2 is Robo Stroke
        assert_eq!(send("pattern_legacy_2").await, None);
        let robo = pattern_list().iter().position(|m| m.name == "Robo Stroke").unwrap();
        wait(EnginePhase::Playing(robo)).await;
        // Full scale
        send("sensation_100").await;
        send("speed_600").await;
        assert_eq!(m5.status().pattern.sensation, 1.0);
        assert_eq!(m5.status().pattern.speed, 1.0);
        send("sensation_-100").await;
        assert_eq!(m5.status().pattern.sensation, -1.0);
        // Not supported by this firmware: no effect, no ack
        let before = m5.status();
        assert_eq!(send("setup_depth").await, None);
        assert_eq!(m5.status(), before);

        // Stop pauses and acks; start resumes
        assert_eq!(send("off").await, Some(M5Command::Off));
        wait(EnginePhase::Paused(robo)).await;
        assert_eq!(send("on").await, Some(M5Command::On));
        wait(EnginePhase::Playing(robo)).await;

        // The remote's heartbeats stop: the machine pauses
        assert_eq!(send("heartbeat").await, None);
        assert_eq!(link.check_heartbeat(now), Some(true));
        assert_eq!(link.check_heartbeat(now + MAX_NO_REMOTE_HEARTBEAT_MS + 1), Some(false));
        m5.lost().await;
        wait(EnginePhase::Paused(robo)).await;
    });
}

/// Packets the remote never sends, but the machine must survive.
#[test]
fn invalid_values() {
    with_machine(|m5| async move {
        let link = LinkState::new();
        let base = packet("pattern_engine_7");
        let with = |command, value: f32, target| M5Packet {
            command,
            value,
            target,
            ..base
        };
        let before = m5.status();
        for p in [
            with(M5Command::PatternEngine, 16.0, OSSM_ID),
            with(M5Command::PatternEngine, 1.5, OSSM_ID),
            with(M5Command::PatternEngine, -1.0, OSSM_ID),
            with(M5Command::PatternEngine, f32::NAN, OSSM_ID),
            with(M5Command::Pattern, 8.0, OSSM_ID),
            with(M5Command::Speed, f32::NAN, OSSM_ID),
            with(M5Command::Depth, f32::INFINITY, OSSM_ID),
            // For another device (the EJECT add-on is 2)
            with(M5Command::Speed, 300.0, 2),
            with(M5Command::On, 0.0, 2),
        ] {
            assert_eq!(handle_packet(m5, &link, &p, &CONFIG, 1).await, None, "{p:?}");
        }
        Timer::after_millis(20).await;
        assert_eq!(m5.status(), before);
        assert_eq!(link.current_pattern(), 0);
        // Out of range values are clamped
        handle_packet(m5, &link, &with(M5Command::Sensation, 250.0, OSSM_ID), &CONFIG, 1).await;
        handle_packet(m5, &link, &with(M5Command::Depth, 400.0, OSSM_ID), &CONFIG, 1).await;
        Timer::after_millis(20).await;
        assert_eq!(m5.status().pattern.sensation, 1.0);
        assert_eq!(m5.status().pattern.depth, 1.0);
    });
}
