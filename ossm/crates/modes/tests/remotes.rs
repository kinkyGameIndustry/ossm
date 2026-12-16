use std::pin::pin;
use std::task::{Context, Waker};

use embassy_time::{Duration, MockDriver, Ticker, Timer};
use modes::{
    ModeKey, Modes, OssmMode, PatternAction, PatternInput, Rejected, RemoteId, Scope,
    SupervisorCell, patterns,
};
use ossm::{MechanicalConfig, MotionChannels, MotionLimits, MotionPhase};
use pattern_engine::{EnginePhase, PatternEngine, PatternEvent, PatternUpdate};
use sim_board::SimBoard;
use sim_motor::SimMotor;

// Drive the real supervisor, pattern engine and motion controller on one virtual clock.
#[test]
fn shared_controls_and_disconnects() {
    let (receiver, observer, motion) = Box::leak(Box::new(MotionChannels::new())).split();
    let (runner, _, sender) = Box::leak(Box::new(PatternEngine::new())).split();
    let board = SimBoard::new(
        SimMotor::new(),
        Box::leak(Box::new(MechanicalConfig::default())),
    );
    let limits = MotionLimits {
        min_position_mm: 10.0,
        max_position_mm: 240.0,
        ..Default::default()
    };
    let mut controller = receiver.into_controller(board, limits, 0.01);
    let modes = Modes::new()
        .mode(OssmMode::Patterns, patterns)
        .start_in(OssmMode::Patterns);
    let (supervisor, remotes) = Box::leak(Box::new(SupervisorCell::new())).init(modes, sender);
    let scope = Scope::new().sends::<PatternInput>().switches_modes();
    let web = remotes.handle(RemoteId::Web, scope);
    let ble = remotes.handle(RemoteId::Radr, scope);
    let m5 = remotes.handle(RemoteId::M5, scope);
    let mut motor = pin!(async {
        let mut tick = Ticker::every(Duration::from_millis(10));
        loop {
            controller.update().await.unwrap();
            tick.next().await;
        }
    });
    let mut run = pin!(supervisor.run(motion, runner));
    let mut scenario = pin!(async {
        let denied = remotes.handle(RemoteId::Web, Scope::new());
        assert_eq!(
            denied.send(PatternEvent::Play(0)).await,
            Err(Rejected::NotAllowed)
        );
        assert_eq!(
            denied.switch(ModeKey::Idle).await,
            Err(Rejected::NotAllowed)
        );
        web.send(PatternUpdate::Speed(0.2)).await.unwrap();
        m5.send(PatternUpdate::Depth(0.7)).await.unwrap();
        ble.send(PatternUpdate::Stroke(0.3)).await.unwrap();
        assert_eq!(
            web.send(PatternUpdate::Speed(f64::NAN)).await,
            Err(Rejected::Invalid)
        );
        assert_eq!(
            web.send(PatternAction::Move(f64::INFINITY)).await,
            Err(Rejected::Invalid)
        );
        assert_eq!(
            ble.send(PatternEvent::Play(usize::MAX)).await,
            Err(Rejected::Invalid)
        );
        Timer::after_millis(20).await;
        assert_eq!(web.status(), ble.status());
        assert_eq!(web.status(), m5.status());
        let state = web.status().pattern;
        assert_eq!((state.speed, state.depth, state.stroke), (0.2, 0.7, 0.3));

        let web_ref = &web;
        let wait = |phase| async move {
            for _ in 0..2000 {
                if web_ref.status().engine == phase {
                    return;
                }
                Timer::after_millis(10).await;
            }
            panic!("expected {phase:?}, saw {:?}", web_ref.status());
        };
        m5.send(PatternEvent::Play(0)).await.unwrap();
        wait(EnginePhase::Playing(0)).await;
        Timer::after_millis(500).await;
        // Both radios can lose their connection in the same scheduler tick.
        embassy_futures::join::join(ble.lost(), m5.lost()).await;
        wait(EnginePhase::Paused(0)).await;
        web.send(PatternEvent::Pause).await.unwrap();
        web.send(PatternEvent::Resume).await.unwrap();
        wait(EnginePhase::Playing(0)).await;
        m5.lost().await;
        wait(EnginePhase::Paused(0)).await;
        web.send(PatternEvent::Play(1)).await.unwrap();
        wait(EnginePhase::Playing(1)).await;
        web.send(PatternAction::Move(0.6)).await.unwrap();
        wait(EnginePhase::Manual).await;
        Timer::after_millis(300).await;
        web.lost().await;
        wait(EnginePhase::Ready).await;
        m5.send(PatternEvent::Stop).await.unwrap();
        wait(EnginePhase::Idle).await;
        assert_eq!(observer.state().phase, MotionPhase::Disabled);
        assert_eq!(ble.status().pattern.speed, 0.0);
        ble.switch(ModeKey::Idle).await.unwrap();
        assert_eq!(
            web.send(PatternEvent::Play(0)).await,
            Err(Rejected::NotAccepted)
        );
        web.switch(OssmMode::Patterns).await.unwrap();
        m5.send(PatternUpdate::Depth(0.9)).await.unwrap();
        Timer::after_millis(20).await;
        assert_eq!(web.status().pattern.speed, 0.0);
        assert_eq!(web.status().pattern.depth, 0.9);
    });
    let mut cx = Context::from_waker(Waker::noop());
    for _ in 0..20000 {
        assert!(motor.as_mut().poll(&mut cx).is_pending());
        assert!(run.as_mut().poll(&mut cx).is_pending());
        if scenario.as_mut().poll(&mut cx).is_ready() {
            return;
        }
        MockDriver::get().advance(Duration::from_millis(5));
    }
    panic!("scenario stalled at {:?}", web.status());
}
