//! Torque meeting resistance: give way, hold, retry and what happens after
//! the last attempt. Drives the real motion loop, pattern engine and Torque
//! pattern against a simulated obstacle.
use embassy_time::{Duration, Instant, MockDriver, Timer};
use ossm::{
    Board, MotionChannels, MotionLimits, MotionPhase,
    tracking::{self, After, Phase, RetryForce, Settings},
};
use pattern_engine::{AnyPattern, EnginePhase, PatternEngine, PatternEvent, PatternUpdate, pattern_list};
use std::{
    cell::Cell,
    pin::pin,
    task::{Context, Waker},
};

#[derive(Default)]
struct Drive {
    enabled: Cell<bool>,
    actual: Cell<f64>,
    command: Cell<f64>,
    jammed: Cell<bool>,
    /// Blocks extending beyond this position (mm).
    wall: Cell<Option<f64>>,
    /// Blocks retracting below this position (mm).
    floor: Cell<Option<f64>>,
    torque: Cell<f64>,
    torque_writes: Cell<usize>,
    recovery: Cell<Option<(f64, f64)>>,
    reads: Cell<usize>,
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
            let mm = mm.min(self.wall.get().unwrap_or(f64::INFINITY));
            self.actual.set(mm.max(self.floor.get().unwrap_or(f64::NEG_INFINITY)));
        }
        Ok(())
    }
    async fn set_torque(&mut self, value: f64) -> Result<(), ()> {
        self.torque.set(value);
        self.torque_writes.set(self.torque_writes.get() + 1);
        Ok(())
    }
    async fn position_mm(&mut self) -> Result<f64, ()> {
        Ok(self.actual.get())
    }
    async fn feedback(&mut self, current: bool) -> Result<Option<(f64, Option<f32>)>, ()> {
        self.reads.set(self.reads.get() + 1);
        Ok(Some((self.actual.get(), current.then_some(0.3))))
    }
    async fn recovery_limits(&mut self, limits: Option<(f64, f64)>) -> Result<(), ()> {
        self.recovery.set(limits);
        Ok(())
    }
}

fn phase() -> Phase {
    tracking::status().phase
}

#[test]
fn torque_handles_resistance() {
    let (rx, observer, tx) = Box::leak(Box::new(MotionChannels::new())).split();
    let drive = Drive::default();
    let mut controller = rx.into_controller(
        &drive,
        MotionLimits { min_position_mm: 0.0, max_position_mm: 221.0, ..MotionLimits::default() },
        0.01,
    );
    let mut cx = Context::from_waker(Waker::noop());
    let (runner, _, patterns) = Box::leak(Box::new(PatternEngine::new())).split();
    let mut engine = pin!(runner.run(&tx, AnyPattern::all_builtin(), embassy_time::Delay));
    let mut test = pin!(async {
        let torque = pattern_list().iter().position(|p| p.name == "Torque").unwrap();
        let sender = &patterns;
        let wait_for = |phase| async move {
            for _ in 0..500 {
                if sender.phase() == phase {
                    return;
                }
                Timer::after_millis(10).await;
            }
            panic!("expected {phase:?}, saw {:?}", sender.phase());
        };
        let wait_phase = |wanted: Phase, ms: u64| async move {
            for _ in 0..ms / 10 {
                if phase() == wanted {
                    return;
                }
                Timer::after_millis(10).await;
            }
            panic!("expected {wanted:?}, saw {:?}", tracking::status());
        };
        let configure = |settings: Settings| assert!(tracking::configure(settings));
        // Default depth 0.5 and stroke 0.5: strokes between 0 and 110.5 mm
        let start = || async {
            patterns.update(PatternUpdate::Speed(0.2)).unwrap();
            patterns.update(PatternUpdate::Sensation(0.0)).unwrap();
            patterns.send(PatternEvent::Play(torque));
            wait_for(EnginePhase::Playing(torque)).await;
        };
        let stop = || async {
            patterns.send(PatternEvent::Stop);
            wait_for(EnginePhase::Idle).await;
            drive.wall.set(None);
            drive.floor.set(None);
            drive.jammed.set(false);
            assert_eq!(tracking::status(), tracking::Status::default());
            assert_eq!(ossm::fault::raised(), None);
        };

        // ---- Balanced (the defaults): give way 12 mm at 60 mm/s, hold 1 s,
        // three retries, then a shorter stroke.
        assert_eq!(tracking::settings(), Settings::DEFAULT);
        drive.wall.set(Some(60.0));
        start().await;
        let mut retries = 0;
        for attempt in 1..=3u8 {
            wait_phase(Phase::Give, 4000).await;
            assert!((drive.actual.get() - 60.0).abs() < 1e-9);
            assert_eq!(drive.recovery.get(), Some((60.0, 100.0)));
            assert_eq!(drive.torque.get(), 0.5);
            // Moves back, never faster than 60 mm/s
            let mut last = drive.command.get();
            while phase() == Phase::Give {
                Timer::after_millis(10).await;
                let now = drive.command.get();
                assert!(now <= last + 1e-9 && last - now <= 0.6001, "{last} -> {now}");
                last = now;
            }
            assert_eq!(phase(), Phase::Hold);
            assert!((drive.actual.get() - 48.0).abs() < 0.3, "{}", drive.actual.get());
            let held = Instant::now();
            wait_phase(Phase::Retry, 1500).await;
            let hold_ms = held.elapsed().as_millis();
            assert!((990..=1030).contains(&hold_ms), "{hold_ms}");
            assert_eq!(tracking::status().attempt, attempt);
            assert_eq!(drive.recovery.get(), Some((25.0, 100.0)));
            assert_eq!(drive.torque.get(), 0.5);
            assert_eq!(patterns.phase(), EnginePhase::Playing(torque));
            retries += 1;
        }
        assert_eq!(retries, 3);
        wait_phase(Phase::Push, 4000).await;
        let limit = tracking::status().limit_mm.expect("shorter stroke");
        assert!((limit - 55.0).abs() < 0.01, "{limit}");
        // The pattern goes on, turning 5 mm before the obstacle
        while drive.command.get() > 50.0 {
            Timer::after_millis(10).await;
        }
        let mut outward_peak = 0.0_f64;
        let mut inward_low = f64::MAX;
        for _ in 0..600 {
            Timer::after_millis(10).await;
            outward_peak = outward_peak.max(drive.command.get());
            inward_low = inward_low.min(drive.command.get());
            assert_eq!(phase(), Phase::Push);
            assert!(drive.enabled.get());
        }
        assert!((54.9..=55.01).contains(&outward_peak), "{outward_peak}");
        assert!(inward_low < 0.5, "{inward_low}");
        assert_eq!(drive.recovery.get(), None);
        stop().await;

        // ---- Creep: the turn point moves on each stroke until the full
        // stroke is back. Give 0 stays where pushed.
        configure(Settings { give_mm: 0, hold_ms: 0, attempts: 1, creep_mm: 10, ..Settings::DEFAULT });
        drive.wall.set(Some(60.0));
        start().await;
        wait_phase(Phase::Hold, 4000).await;
        assert!((drive.actual.get() - 60.0).abs() < 1e-9);
        wait_phase(Phase::Retry, 100).await;
        wait_phase(Phase::Push, 4000).await;
        assert_eq!(tracking::status().limit_mm, Some(55.0));
        drive.wall.set(None);
        let mut limits = vec![55.0];
        while let Some(limit) = tracking::status().limit_mm {
            if *limits.last().unwrap() != limit {
                limits.push(limit);
            }
            Timer::after_millis(10).await;
        }
        assert_eq!(limits, [55.0, 65.0, 75.0, 85.0, 95.0, 105.0]);
        let mut peak = 0.0_f64;
        for _ in 0..300 {
            Timer::after_millis(10).await;
            peak = peak.max(drive.command.get());
        }
        assert!((peak - 110.5).abs() < 0.01, "{peak}");
        stop().await;

        // ---- Inward resistance is handled the same way, mirrored.
        configure(Settings { hold_ms: 200, attempts: 2, ..Settings::DEFAULT });
        start().await;
        while drive.actual.get() < 100.0 {
            Timer::after_millis(10).await;
        }
        drive.floor.set(Some(50.0));
        for _ in 0..2 {
            wait_phase(Phase::Give, 4000).await;
            assert!((drive.actual.get() - 50.0).abs() < 1e-9);
            wait_phase(Phase::Hold, 2000).await;
            assert!((drive.actual.get() - 62.0).abs() < 0.3, "{}", drive.actual.get());
            wait_phase(Phase::Retry, 500).await;
        }
        wait_phase(Phase::Push, 4000).await;
        assert_eq!(tracking::status().limit_mm, Some(55.0));
        while drive.command.get() < 60.0 {
            Timer::after_millis(10).await;
        }
        let mut low = f64::MAX;
        let mut high = 0.0_f64;
        for _ in 0..500 {
            Timer::after_millis(10).await;
            low = low.min(drive.command.get());
            high = high.max(drive.command.get());
        }
        assert!((54.99..=55.1).contains(&low), "{low}");
        assert!((high - 110.5).abs() < 0.01, "{high}");
        stop().await;

        // ---- Reverse: no limit, the next stroke meets the obstacle again and
        // starts a new event.
        configure(Settings { give_mm: 5, hold_ms: 0, attempts: 1, after: After::Reverse, ..Settings::DEFAULT });
        drive.wall.set(Some(60.0));
        start().await;
        wait_phase(Phase::Retry, 4000).await;
        assert_eq!(tracking::status().attempt, 1);
        wait_phase(Phase::Push, 4000).await;
        assert_eq!(tracking::status().limit_mm, None);
        // Reversed: retracts to the other end
        while drive.command.get() > 1.0 {
            assert_eq!(phase(), Phase::Push);
            Timer::after_millis(10).await;
        }
        wait_phase(Phase::Give, 4000).await;
        assert_eq!(tracking::status().attempt, 0);
        stop().await;

        // ---- Pause: the pattern pauses like the Pause button, Resume goes on.
        configure(Settings { give_mm: 5, hold_ms: 0, attempts: 1, after: After::Pause, ..Settings::DEFAULT });
        drive.wall.set(Some(60.0));
        start().await;
        wait_for(EnginePhase::Paused(torque)).await;
        assert_eq!(observer.state().phase, MotionPhase::Paused);
        assert!(drive.enabled.get());
        assert_eq!(drive.recovery.get(), None);
        assert_eq!(phase(), Phase::Push);
        let at = drive.command.get();
        Timer::after_millis(500).await;
        assert_eq!(drive.command.get(), at);
        assert_eq!(patterns.phase(), EnginePhase::Paused(torque));
        drive.wall.set(None);
        patterns.send(PatternEvent::Resume);
        wait_for(EnginePhase::Playing(torque)).await;
        let mut peak = 0.0_f64;
        for _ in 0..200 {
            Timer::after_millis(10).await;
            peak = peak.max(drive.command.get());
        }
        assert!((peak - 110.5).abs() < 0.01, "{peak}");
        stop().await;

        // ---- Retry force: softer is 70% of Force; build up steps from 50%
        // to Force and never above it, also when Force is lowered meanwhile.
        configure(Settings { give_mm: 5, hold_ms: 0, attempts: 2, retry_force: RetryForce::Softer, ..Settings::DEFAULT });
        drive.wall.set(Some(60.0));
        start().await;
        wait_phase(Phase::Retry, 4000).await;
        assert!((drive.torque.get() - 0.35).abs() < 1e-9, "{}", drive.torque.get());
        wait_phase(Phase::Give, 4000).await;
        assert_eq!(drive.torque.get(), 0.5);
        stop().await;

        configure(Settings {
            give_mm: 5,
            hold_ms: 0,
            attempts: 1,
            retry_speed_mm_s: 5,
            detect_ms: 1000,
            retry_force: RetryForce::Build,
            ..Settings::DEFAULT
        });
        drive.wall.set(Some(100.0));
        start().await;
        wait_phase(Phase::Retry, 4000).await;
        // The retry travels 5 mm at 5 mm/s before it meets the obstacle
        // again, and needs 1 s more to count as blocked
        let writes = drive.torque_writes.get();
        let mut seen = vec![drive.torque.get()];
        while phase() == Phase::Retry {
            Timer::after_millis(10).await;
            let torque = drive.torque.get();
            assert!(torque <= 0.5 + 1e-9);
            if torque != *seen.last().unwrap() {
                seen.push(torque);
            }
        }
        assert_eq!(seen.len(), 6, "{seen:?}");
        for (i, torque) in seen.iter().enumerate() {
            assert!((torque - 0.5 * (0.5 + 0.1 * i as f64)).abs() < 1e-9, "{seen:?}");
        }
        assert!(drive.torque_writes.get() - writes <= 6);
        stop().await;

        // Lower Force mid-retry: the output follows it down at once.
        configure(Settings { give_mm: 5, hold_ms: 0, attempts: 1, retry_speed_mm_s: 5, detect_ms: 1000, ..Settings::DEFAULT });
        drive.wall.set(Some(100.0));
        start().await;
        wait_phase(Phase::Retry, 4000).await;
        assert_eq!(drive.torque.get(), 0.5);
        patterns.update(PatternUpdate::Sensation(-0.5)).unwrap();
        Timer::after_millis(150).await;
        assert_eq!(phase(), Phase::Retry);
        assert_eq!(drive.torque.get(), 0.25);
        patterns.update(PatternUpdate::Sensation(0.5)).unwrap();
        Timer::after_millis(150).await;
        assert_eq!(drive.torque.get(), 0.25);
        stop().await;

        // ---- Keep trying never gives up.
        configure(Settings { give_mm: 3, hold_ms: 0, attempts: tracking::KEEP_TRYING, ..Settings::DEFAULT });
        drive.wall.set(Some(60.0));
        start().await;
        while tracking::status().attempt < 8 {
            assert_eq!(tracking::status().limit_mm, None);
            assert_eq!(patterns.phase(), EnginePhase::Playing(torque));
            Timer::after_millis(10).await;
        }
        stop().await;

        // ---- Stop and Pause end any phase at once.
        configure(Settings::DEFAULT);
        drive.wall.set(Some(60.0));
        start().await;
        wait_phase(Phase::Hold, 4000).await;
        patterns.send(PatternEvent::Stop);
        wait_for(EnginePhase::Idle).await;
        assert!(!drive.enabled.get());
        assert_eq!(phase(), Phase::Push);
        stop().await;
        // Restarts without a reboot
        start().await;
        Timer::after_millis(300).await;
        assert!(drive.enabled.get());
        assert_eq!(ossm::fault::raised(), None);
        stop().await;

        drive.wall.set(Some(60.0));
        start().await;
        wait_phase(Phase::Give, 4000).await;
        Timer::after_millis(50).await;
        patterns.send(PatternEvent::Pause);
        wait_for(EnginePhase::Paused(torque)).await;
        assert_eq!(observer.state().phase, MotionPhase::Paused);
        assert_eq!(phase(), Phase::Push);
        assert!(drive.enabled.get());
        let at = drive.command.get();
        assert!(at < 60.0 && at > 48.0, "{at}");
        Timer::after_millis(300).await;
        assert_eq!(drive.command.get(), at);
        drive.wall.set(None);
        patterns.send(PatternEvent::Resume);
        wait_for(EnginePhase::Playing(torque)).await;
        let mut peak = 0.0_f64;
        for _ in 0..200 {
            Timer::after_millis(10).await;
            peak = peak.max(drive.command.get());
        }
        assert!((peak - 110.5).abs() < 0.01, "{peak}");
        stop().await;

        // ---- Blocked in both directions: the motor switches off, without a
        // fault, and Start works again.
        drive.wall.set(Some(60.0));
        start().await;
        wait_phase(Phase::Give, 4000).await;
        drive.jammed.set(true);
        wait_for(EnginePhase::Idle).await;
        assert_eq!(observer.state().phase, MotionPhase::Disabled);
        assert!(!drive.enabled.get());
        assert_eq!(ossm::fault::raised(), None);
        stop().await;
        start().await;
        Timer::after_millis(300).await;
        assert!(drive.enabled.get());
        stop().await;

        // ---- Settings apply live, also mid-pattern.
        drive.wall.set(Some(60.0));
        start().await;
        configure(Settings { give_mm: 20, ..Settings::DEFAULT });
        wait_phase(Phase::Hold, 4000).await;
        assert!((drive.actual.get() - 40.0).abs() < 0.3, "{}", drive.actual.get());
        stop().await;

        // ---- Other patterns never read the encoder or limit the output,
        // whatever the Torque settings.
        configure(Settings { output_pct: 20, give_mm: 40, attempts: 1, after: After::Pause, ..Settings::DEFAULT });
        for (i, pattern) in pattern_list().iter().enumerate() {
            if i == torque || pattern.name == "None" {
                continue;
            }
            let reads = drive.reads.get();
            patterns.update(PatternUpdate::Speed(0.5)).unwrap();
            patterns.send(PatternEvent::Play(i));
            wait_for(EnginePhase::Playing(i)).await;
            Timer::after_millis(500).await;
            assert_eq!(drive.reads.get(), reads, "{}", pattern.name);
            assert_eq!(drive.torque.get(), 1.0, "{}", pattern.name);
            assert_eq!(drive.recovery.get(), None, "{}", pattern.name);
            assert_eq!(phase(), Phase::Push);
            patterns.send(PatternEvent::Stop);
            wait_for(EnginePhase::Idle).await;
        }
        configure(Settings::DEFAULT);
    });
    for _ in 0..200_000 {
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
    panic!("resistance test stalled at {:?} {:?}", observer.state(), tracking::status());
}
