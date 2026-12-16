//! Exercise the real motion loop with an independently movable encoder.
use embassy_time::{Duration, MockDriver, Timer};
use ossm::{
    Board, MotionChannels, MotionCommand, MotionLimits, MotionPhase, StateResponse, tracking,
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
    command: Cell<f64>,
    jammed: Cell<bool>,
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
        self.actual.set(0.0);
        Ok(())
    }
    async fn tick(&mut self) -> Result<(), ()> {
        Ok(())
    }
    async fn set_position(&mut self, mm: f64) -> Result<(), ()> {
        self.command.set(mm);
        if !self.jammed.get() {
            self.actual.set(mm);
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
    async fn feedback(&mut self, _: bool) -> Result<Option<(f64, Option<f32>)>, ()> {
        Ok(Some((self.actual.get(), Some(0.3))))
    }
    async fn recovery_limits(&mut self, limits: Option<(f64, f64)>) -> Result<(), ()> {
        self.recovery.set(limits);
        Ok(())
    }
}

#[test]
fn slip_recovery_stop_and_blocked_restart() {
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
    let mut test = pin!(async {
        assert!(tracking::configure(tracking::Settings {
            output_pct: 40,
            ..tracking::Settings::DEFAULT
        }));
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
                torque: None,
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
            assert_eq!(drive.recovery.get(), Some((20.0, 100.0)));
            assert!((drive.command.get() - (goal - 22.1)).abs() < 0.001);
            goal
        };
        let goal = start().await;
        while drive.recovery.get().is_some() {
            let from = drive.command.get();
            Timer::after_millis(10).await;
            assert!((drive.command.get() - from).abs() <= 0.201);
            assert_eq!(drive.torque.get(), 0.4);
        }
        assert!((drive.command.get() - goal).abs() <= 0.25);
        Timer::after_millis(10).await;
        assert!((drive.command.get() - goal).abs() < 0.3);
        assert_eq!(tx.disable().await, StateResponse::Completed);
        start().await;
        assert_eq!(tx.disable().await, StateResponse::Completed);
        assert!(!drive.enabled.get());
        start().await;
        assert_eq!(tx.end_manual().await, StateResponse::Fault);
        assert!(!drive.enabled.get());
        start().await;
        drive.jammed.set(true);
        Timer::after_millis(550).await;
        assert!(!drive.enabled.get());
        assert_eq!(observer.state().phase, MotionPhase::Disabled);
        assert_eq!(ossm::fault::raised(), Some(ossm::fault::Fault::Tracking));
        assert_eq!(tx.enable().await, StateResponse::Fault);
    });
    for _ in 0..2000 {
        assert!(matches!(
            pin!(controller.update()).as_mut().poll(&mut cx),
            std::task::Poll::Ready(Ok(()))
        ));
        if test.as_mut().poll(&mut cx).is_ready() {
            return;
        }
        MockDriver::get().advance(Duration::from_millis(10));
    }
    panic!("tracking test stalled at {:?}", observer.state());
}
