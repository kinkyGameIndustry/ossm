//! Exercise the real motion loop with an independently movable encoder.
use embassy_time::{Duration, MockDriver, Timer};
use ossm::{
    Board, MotionChannels, MotionCommand, MotionLimits, MotionPhase, StateResponse, tracking,
};
use pattern_engine::{
    AnyPattern, EnginePhase, PatternEngine, PatternEvent, PatternUpdate, pattern_list,
};
use std::{
    cell::Cell,
    pin::pin,
    task::{Context, Waker},
};

#[derive(Default)]
struct Drive {
    enabled: Cell<bool>,
    actual: Cell<f64>,
    reads: Cell<usize>,
    current_reads: Cell<usize>,
    command: Cell<f64>,
    jammed: Cell<bool>,
    obstruction: Cell<Option<f64>>,
    torque: Cell<f64>,
    recovery: Cell<Option<(f64, f64)>>,
}

impl Board for &Drive {
    type Error = ();
    async fn enable(&mut self) -> Result<(), ()> {
        self.enabled.set(true);
        Ok(())
    }
    async fn disable(&mut self) -> Result<(), ()> {
        self.enabled.set(false);
        Ok(())
    }
    async fn home(&mut self) -> Result<(), ()> {
        self.recovery.set(None);
        self.actual.set(0.0);
        Ok(())
    }
    async fn tick(&mut self) -> Result<(), ()> {
        Ok(())
    }
    async fn set_position(&mut self, mm: f64) -> Result<(), ()> {
        self.command.set(mm);
        if !self.jammed.get() {
            self.actual
                .set(mm.min(self.obstruction.get().unwrap_or(f64::INFINITY)));
        }
        Ok(())
    }
    async fn set_torque(&mut self, value: f64) -> Result<(), ()> {
        self.torque.set(value);
        Ok(())
    }
    async fn position_mm(&mut self) -> Result<f64, ()> {
        Ok(self.actual.get())
    }
    async fn feedback(&mut self, current: bool) -> Result<Option<(f64, Option<f32>)>, ()> {
        self.reads.set(self.reads.get() + 1);
        if current {
            self.current_reads.set(self.current_reads.get() + 1);
        }
        Ok(Some((self.actual.get(), current.then_some(0.3))))
    }
    async fn recovery_limits(&mut self, limits: Option<(f64, f64)>) -> Result<(), ()> {
        self.recovery.set(limits);
        Ok(())
    }
}

#[test]
fn torque_yields_reverses_and_respects_stop() {
    let (rx, observer, tx) = Box::leak(Box::new(MotionChannels::new())).split();
    let drive = Drive::default();
    let mut controller = rx.into_controller(
        &drive,
        MotionLimits {
            min_position_mm: 0.0,
            max_position_mm: 221.0,
            ..MotionLimits::default()
        },
        0.01,
    );
    let mut cx = Context::from_waker(Waker::noop());
    let (runner, _, patterns) = Box::leak(Box::new(PatternEngine::new())).split();
    let mut engine = pin!(runner.run(&tx, AnyPattern::all_builtin(), embassy_time::Delay));
    let mut test = pin!(async {
        assert!(tracking::configure(tracking::Settings {
            output_pct: 40,
            ..tracking::Settings::DEFAULT
        }));

        // Exercise the real pattern registry. Even with a lowered Torque ceiling,
        // other patterns and drag control must never poll the encoder or inherit it.
        let index = |name| pattern_list().iter().position(|p| p.name == name).unwrap();
        let torque = index("Torque");
        let simple = index("Simple Stroke");
        let sender = &patterns;
        let wait_for = |phase| async move {
            for _ in 0..200 {
                if sender.phase() == phase {
                    return;
                }
                Timer::after_millis(10).await;
            }
            panic!("expected {phase:?}, saw {:?}", sender.phase());
        };
        for (i, pattern) in pattern_list().iter().enumerate() {
            if i == torque {
                continue;
            }
            patterns.update(PatternUpdate::Speed(0.8)).unwrap();
            patterns.send(PatternEvent::Play(i));
            wait_for(EnginePhase::Playing(i)).await;
            Timer::after_millis(800).await;
            assert_eq!(drive.reads.get(), 0, "{}", pattern.name);
            if pattern.name != "None" {
                assert_eq!(drive.torque.get(), 1.0, "{}", pattern.name);
            }
            patterns.send(PatternEvent::Stop);
            wait_for(EnginePhase::Idle).await;
        }
        for manual in [false, true] {
            patterns.update(PatternUpdate::Speed(0.2)).unwrap();
            patterns.send(PatternEvent::Play(torque));
            wait_for(EnginePhase::Playing(torque)).await;
            let before = drive.reads.get();
            Timer::after_millis(250).await;
            assert!(drive.reads.get() > before);
            assert_eq!(drive.torque.get(), 0.4);
            if manual {
                patterns.send(PatternEvent::Pause);
                wait_for(EnginePhase::Paused(torque)).await;
                patterns.move_to(0.3);
                wait_for(EnginePhase::Manual).await;
            } else {
                patterns.send(PatternEvent::Play(simple));
                wait_for(EnginePhase::Playing(simple)).await;
            }
            let reads = drive.reads.get();
            Timer::after_millis(500).await;
            assert_eq!(drive.reads.get(), reads);
            assert_eq!(drive.torque.get(), 1.0);
            assert_eq!(ossm::fault::raised(), None);
            patterns.send(PatternEvent::Stop);
            wait_for(EnginePhase::Idle).await;
        }
        // Ask for full speed independently of the web slider. The 40% drive
        // ceiling wins over 50% Sensation output, even across reversals.
        patterns.update(PatternUpdate::Speed(1.0)).unwrap();
        patterns.send(PatternEvent::Play(torque));
        wait_for(EnginePhase::Playing(torque)).await;
        let mut samples = observer.subscribe_samples().unwrap();
        let initial_reads = drive.current_reads.get();
        let mut moving = 0;
        let mut peak = 0.0_f64;
        for _ in 0..200 {
            Timer::after_millis(10).await;
            let sample = samples.try_next_message_pure().unwrap();
            if sample.phase == MotionPhase::Moving && sample.feedback.is_some() {
                moving += 1;
                peak = peak.max(sample.velocity_mm_s.abs());
                assert!(sample.acceleration_mm_s2.abs() <= 1200.01);
                assert!(!sample.feedback.unwrap().recovering);
                assert_eq!(sample.feedback.unwrap().current_a, None);
            }
        }
        assert!(moving > 170);
        assert!((185.0..=186.01).contains(&peak), "{peak}");
        assert_eq!(drive.current_reads.get(), initial_reads);

        patterns.send(PatternEvent::Pause);
        while observer.state().phase != MotionPhase::Paused {
            Timer::after_millis(10).await;
        }
        Timer::after_millis(250).await;
        assert!(drive.current_reads.get() > initial_reads);
        let paused_reads = drive.current_reads.get();
        patterns.send(PatternEvent::Resume);
        wait_for(EnginePhase::Playing(torque)).await;
        Timer::after_millis(300).await;
        assert_eq!(drive.current_reads.get(), paused_reads);
        let mut latest = None;
        while let Some(sample) = samples.try_next_message_pure() {
            latest = Some(sample);
        }
        assert_eq!(latest.unwrap().feedback.unwrap().current_a, None);

        // Reduce the output while cruising. Decelerate from the actual
        // velocity rather than snapping to 25% in one controller tick.
        let mut previous = loop {
            Timer::after_millis(10).await;
            let sample = samples.try_next_message_pure().unwrap();
            if sample.velocity_mm_s.abs() > 185.0 {
                break sample.velocity_mm_s;
            }
        };
        patterns.update(PatternUpdate::Sensation(-0.5)).unwrap();
        let mut reduced_peak = 0.0_f64;
        for tick in 0..180 {
            Timer::after_millis(10).await;
            let sample = samples.try_next_message_pure().unwrap();
            assert!((sample.velocity_mm_s - previous).abs() <= 12.01, "{tick}: {sample:?}");
            previous = sample.velocity_mm_s;
            if tick > 30 {
                assert_eq!(drive.torque.get(), 0.25);
                assert!(sample.acceleration_mm_s2.abs() <= 750.01, "{tick}: {sample:?}");
                reduced_peak = reduced_peak.max(previous.abs());
            }
        }
        assert!((149.0..=150.01).contains(&reduced_peak), "{reduced_peak}");
        // Also cut output sharply during acceleration, before reaching
        // the lower speed. The old ramp must brake without leaving the stroke.
        loop {
            Timer::after_millis(10).await;
            let sample = samples.try_next_message_pure().unwrap();
            if sample.acceleration_mm_s2 > 500.0 && sample.velocity_mm_s > 0.0 {
                break;
            }
        }
        patterns.update(PatternUpdate::Sensation(-0.9)).unwrap();
        for tick in 0..250 {
            Timer::after_millis(10).await;
            let sample = samples.try_next_message_pure().unwrap();
            assert!((0.0..=110.501).contains(&sample.position_mm), "{tick}: {sample:?}");
            if tick > 40 {
                assert!(sample.velocity_mm_s.abs() <= 66.01, "{tick}: {sample:?}");
                assert!(sample.acceleration_mm_s2.abs() <= 150.01, "{tick}: {sample:?}");
            }
        }
        assert_eq!(patterns.phase(), EnginePhase::Playing(torque));
        patterns.update(PatternUpdate::Sensation(0.0)).unwrap();
        Timer::after_millis(200).await;
        drop(samples);
        patterns.send(PatternEvent::Stop);
        wait_for(EnginePhase::Idle).await;

        // With the default output ceiling, exercise each quarter of the
        // Sensation range and a user speed lower than the dynamic limit.
        assert!(tracking::configure(tracking::Settings::DEFAULT));
        for (sensation, requested, max_speed, max_accel) in [
            (-0.5, 1.0, 150.0, 750.0),
            (0.0, 1.0, 210.0, 1500.0),
            (0.5, 1.0, 258.0, 2250.0),
            (1.0, 1.0, 300.0, 3000.0),
            (1.0, 0.1, 60.0, 3000.0),
        ] {
            patterns.update(PatternUpdate::Sensation(sensation)).unwrap();
            patterns.update(PatternUpdate::Speed(requested)).unwrap();
            patterns.send(PatternEvent::Play(torque));
            wait_for(EnginePhase::Playing(torque)).await;
            let mut samples = observer.subscribe_samples().unwrap();
            let mut peak = 0.0_f64;
            for _ in 0..180 {
                Timer::after_millis(10).await;
                let sample = samples.try_next_message_pure().unwrap();
                if let Some(feedback) = sample.feedback {
                    assert!(!feedback.recovering);
                    assert!(sample.acceleration_mm_s2.abs() <= max_accel + 0.01);
                    peak = peak.max(sample.velocity_mm_s.abs());
                }
            }
            assert!(peak > max_speed * 0.95 && peak <= max_speed + 0.01, "{peak} vs {max_speed}");
            patterns.send(PatternEvent::Stop);
            wait_for(EnginePhase::Idle).await;
        }
        // A single immediate retry, then reverse: the plain reversal of
        // earlier versions (resistance.rs covers the other settings).
        assert!(tracking::configure(tracking::Settings {
            output_pct: 40,
            give_mm: 0,
            hold_ms: 0,
            attempts: 1,
            after: tracking::After::Reverse,
            ..tracking::Settings::DEFAULT
        }));
        patterns.update(PatternUpdate::Sensation(0.0)).unwrap();

        // The real Torque pattern must keep cycling when only one direction
        // is obstructed. The output follows a lower Sensation even mid-recovery.
        patterns.update(PatternUpdate::Speed(0.2)).unwrap();
        drive.obstruction.set(Some(60.0));
        patterns.send(PatternEvent::Play(torque));
        wait_for(EnginePhase::Playing(torque)).await;
        for cycle in 0..2 {
            while drive.recovery.get().is_none() {
                Timer::after_millis(10).await;
            }
            assert_eq!(drive.actual.get(), 60.0);
            if cycle == 0 {
                patterns.update(PatternUpdate::Sensation(-0.5)).unwrap();
            }
            Timer::after_millis(150).await;
            assert_eq!(drive.torque.get(), 0.25);
            while drive.actual.get() > 5.0 {
                assert!(drive.command.get() <= 61.0);
                assert_eq!(drive.torque.get(), 0.25);
                assert_eq!(patterns.phase(), EnginePhase::Playing(torque));
                assert_eq!(ossm::fault::raised(), None);
                Timer::after_millis(10).await;
            }
        }
        // A completely stuck motor gets a single limited return attempt.
        drive.obstruction.set(None);
        while drive.actual.get() < 45.0 {
            Timer::after_millis(10).await;
        }
        drive.jammed.set(true);
        wait_for(EnginePhase::Idle).await;
        assert_eq!(observer.state().phase, MotionPhase::Disabled);
        assert!(!drive.enabled.get());
        assert_eq!(ossm::fault::raised(), None);
        drive.jammed.set(false);
        let start = || async {
            assert_eq!(tx.enable().await, StateResponse::Completed);
            assert_eq!(tx.home().await, StateResponse::Completed);
            while observer.state().phase != MotionPhase::Ready {
                Timer::after_millis(10).await;
            }
            tx.begin_motion(MotionCommand {
                position: 0.8,
                speed: 0.2,
                jerk: 0.5,
                torque: Some(0.7),
                retarget: false,
                acceleration: None,
                arrival_velocity: 0.0,
                min_duration: None,
            });
            while drive.command.get() < 66.3 {
                Timer::after_millis(10).await;
            }
            assert_eq!(drive.torque.get(), 0.4);
            let goal = drive.command.get();
            drive.actual.set(goal - 22.1);
            Timer::after_millis(10).await;
            assert_eq!(drive.recovery.get(), Some((25.0, 100.0)));
            assert!((drive.command.get() - (goal - 22.1)).abs() < 0.001);
            goal
        };
        let goal = start().await;
        while drive.recovery.get().is_some() {
            let from = drive.command.get();
            Timer::after_millis(10).await;
            assert!((drive.command.get() - from).abs() <= 0.251);
            assert_eq!(drive.torque.get(), 0.4);
        }
        assert!((drive.command.get() - goal).abs() <= 0.25);
        Timer::after_millis(10).await;
        assert!((drive.command.get() - goal).abs() < 0.3);
        assert_eq!(tx.disable().await, StateResponse::Completed);
        start().await;
        assert_eq!(tx.disable().await, StateResponse::Completed);
        assert!(!drive.enabled.get());
        // Pausing holds where the rod is, without switching the motor off
        start().await;
        let held = drive.actual.get();
        assert_eq!(tx.pause().await, StateResponse::Completed);
        assert!(drive.enabled.get());
        assert_eq!(observer.state().phase, MotionPhase::Paused);
        assert_eq!(drive.recovery.get(), None);
        Timer::after_millis(100).await;
        assert!((drive.command.get() - held).abs() < 0.01);
        assert_eq!(ossm::fault::raised(), None);
        assert_eq!(tx.disable().await, StateResponse::Completed);
        start().await;
        assert_eq!(tx.end_torque().await, StateResponse::Fault);
        assert!(!drive.enabled.get());
        start().await;
        // Invalid feedback must still latch, unlike ordinary resistance.
        drive.actual.set(500.0);
        Timer::after_millis(10).await;
        assert!(!drive.enabled.get());
        assert_eq!(observer.state().phase, MotionPhase::Disabled);
        assert_eq!(ossm::fault::raised(), Some(ossm::fault::Fault::Tracking));
        assert_eq!(tx.enable().await, StateResponse::Fault);
    });
    for _ in 0..6000 {
        assert!(matches!(
            pin!(controller.update()).as_mut().poll(&mut cx),
            std::task::Poll::Ready(Ok(()))
        ));
        assert!(engine.as_mut().poll(&mut cx).is_pending());
        if test.as_mut().poll(&mut cx).is_ready() {
            return;
        }
        MockDriver::get().advance(Duration::from_millis(10));
    }
    panic!("tracking test stalled at {:?}", observer.state());
}
