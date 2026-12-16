#![no_std]

pub use ossm::Rs485ModbusTransport;

use ossm::{Board, MechanicalConfig, Rs485Motor, SelfHoming};

#[derive(Debug)]
pub enum BoardError<E: core::fmt::Debug> {
    Motor(E),
}

/// Generic RS485 board, generic over any [`Rs485Motor`] + [`SelfHoming`] motor.
///
/// This board is a **position follower**. The motion controller calls
/// `set_position(mm)` every tick with the next point on the ruckig
/// trajectory. The board converts mm to steps and sends the command
/// to the motor.
pub struct Rs485Board<M: Rs485Motor + SelfHoming> {
    motor: M,
    mechanical: &'static MechanicalConfig,
}

impl<M: Rs485Motor + SelfHoming> Rs485Board<M> {
    pub fn new(motor: M, mechanical: &'static MechanicalConfig) -> Self {
        Self { motor, mechanical }
    }
}

impl<M: Rs485Motor + SelfHoming> Board for Rs485Board<M> {
    type Error = BoardError<M::Error>;

    async fn enable(&mut self) -> Result<(), Self::Error> {
        self.motor.enable().await.map_err(BoardError::Motor)
    }

    async fn disable(&mut self) -> Result<(), Self::Error> {
        self.motor.disable().await.map_err(BoardError::Motor)
    }

    async fn home(&mut self) -> Result<(), Self::Error> {
        self.motor
            .set_dir_polarity(self.mechanical.reverse_direction)
            .await
            .map_err(BoardError::Motor)?;
        self.motor.home().await.map_err(BoardError::Motor)
    }

    async fn measure_travel_mm(
        &mut self,
        max_travel_mm: f64,
        return_to_mm: f64,
    ) -> Result<Option<f64>, Self::Error> {
        let steps_per_rev = self.motor.steps_per_rev();
        let target = self.mechanical.mm_to_steps(max_travel_mm, steps_per_rev);
        let return_to = self.mechanical.mm_to_steps(return_to_mm, steps_per_rev);
        let far_end = self
            .motor
            .find_far_end(target, return_to)
            .await
            .map_err(BoardError::Motor)?;
        Ok(far_end.map(|steps| self.mechanical.steps_to_mm(steps, steps_per_rev)))
    }

    async fn set_position(&mut self, position_mm: f64) -> Result<(), Self::Error> {
        let steps = self
            .mechanical
            .mm_to_steps(position_mm, self.motor.steps_per_rev());
        self.motor
            .set_absolute_position(steps)
            .await
            .map_err(BoardError::Motor)
    }

    async fn set_torque(&mut self, fraction: f64) -> Result<(), Self::Error> {
        let output = (fraction.clamp(0.0, 1.0) * self.motor.max_output() as f64) as u16;
        self.motor
            .set_max_output(output)
            .await
            .map_err(BoardError::Motor)
    }

    async fn position_mm(&mut self) -> Result<f64, Self::Error> {
        let steps = self
            .motor
            .read_absolute_position()
            .await
            .map_err(BoardError::Motor)?;
        Ok(self
            .mechanical
            .steps_to_mm(steps, self.motor.steps_per_rev()))
    }

    async fn feedback(&mut self, current: bool) -> Result<Option<(f64, Option<f32>)>, Self::Error> {
        let steps = self.motor.read_feedback_position().await.map_err(BoardError::Motor)?;
        let mm = self.mechanical.steps_to_mm(steps, self.motor.steps_per_rev());
        let amps = if current {
            Some(self.motor.read_current_amps().await.map_err(BoardError::Motor)?)
        } else {
            None
        };
        Ok(Some((mm, amps)))
    }

    async fn recovery_limits(&mut self, limits: Option<(f64, f64)>) -> Result<(), Self::Error> {
        let scale = 60.0 / self.mechanical.mm_per_rev() as f64;
        let motor_limits = limits.map(|(speed, accel)| (
            (speed * scale).clamp(1.0, 3000.0) as u16,
            (accel * scale).clamp(1.0, 50000.0) as u16,
        ));
        self.motor.tracking_limits(motor_limits).await.map_err(BoardError::Motor)
    }

    async fn tick(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}
