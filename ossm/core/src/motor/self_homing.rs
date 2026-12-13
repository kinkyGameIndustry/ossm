use super::Motor;

/// A motor that can home itself without board-level sensors.
///
/// Motors with built-in homing firmware (e.g. the 57AIM's Modbus homing
/// command) implement this. The board delegates homing entirely to the motor.
#[allow(async_fn_in_trait)]
pub trait SelfHoming: Motor {
    /// Run the full homing sequence. Returns when the motor is homed
    /// and ready for position following.
    async fn home(&mut self) -> Result<(), Self::Error>;

    /// Move slowly towards `target_steps` until the motor stops against the
    /// far end, then return to `return_to_steps` and configure the motor for
    /// tracking again. Returns where it stopped, in steps, or `None` if it
    /// reached the target without stopping or cannot do this (the default).
    async fn find_far_end(
        &mut self,
        target_steps: i32,
        return_to_steps: i32,
    ) -> Result<Option<i32>, Self::Error> {
        let _ = (target_steps, return_to_steps);
        Ok(None)
    }
}
